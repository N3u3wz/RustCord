//! In-memory client state: guilds, channels, bounded message caches,
//! permissions and typing indicators.

use crate::box_map::BoxMap;
use crate::channels::Channels;
use crate::ui::typing_style::TypingStyle;
use discord::model::{
    channel_kind, moment_ms, permissions, read, read_list, Activity, Channel, DisplayNameStyle, Guild, Id, LocalMeta, Message, Presence, Reaction,
    ReactionEmoji, Relationship, Role, User,
};
use discord::settings_proto::{CustomStatus, Folder};
use serde::Deserialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const MAX_MESSAGES_PER_CHANNEL: usize = 300;
/// How far past [`MAX_MESSAGES_PER_CHANNEL`] a channel you left may be
/// before it is trimmed back (see `Store::compact_unviewed`).
const COMPACT_SLACK: usize = 100;
/// A channel no pane has drawn for this long counts as left.
const UNVIEWED: Duration = Duration::from_secs(10);

/// A page of messages (any order) merged into a sorted list in one pass:
/// one inserted at a time, an older page moved the whole list along for
/// each of its 50 messages. A message both have is the page's copy with
/// the list's local plugin state (MessageLogger history) kept.
fn merge_page(list: Vec<Message>, mut page: Vec<Message>) -> Vec<Message> {
    page.sort_unstable_by_key(|m| m.id);
    page.dedup_by_key(|m| m.id);
    // Most pages are older than everything loaded, or the first.
    if list.first().is_none_or(|first| page.last().is_some_and(|last| last.id < first.id)) {
        page.extend(list);
        return page;
    }
    let mut out = Vec::with_capacity(list.len() + page.len());
    let (mut old, mut new) = (list.into_iter().peekable(), page.into_iter().peekable());
    loop {
        match (old.peek(), new.peek()) {
            (Some(a), Some(b)) if a.id < b.id => out.extend(old.next()),
            (Some(a), Some(b)) if a.id == b.id => {
                let meta = old.next().map(|m| m.meta).unwrap_or_default();
                out.extend(new.next().map(|mut m| {
                    m.meta = LocalMeta { answered: false, ..meta };
                    m
                }));
            }
            (_, Some(_)) => out.extend(new.next()),
            (Some(_), None) => out.extend(old.next()),
            (None, None) => return out,
        }
    }
}

/// A message only RustCord holds (unsent, failed, or kept by MessageLogger
/// after a delete or edit): never dropped from memory to save room.
fn keep_message(m: &Message) -> bool {
    unsent(m) || m.meta.deleted || !m.meta.edit_history.is_empty()
}

fn unsent(m: &Message) -> bool {
    m.meta.pending || m.meta.failed
}

/// The gateway or a page told of it, and so of those before it as well.
fn told_of(m: &Message) -> bool {
    m.in_history() && !m.meta.answered
}

/// The first possible message id of today (local midnight): messages from
/// today that are loaded are never trimmed from memory.
pub fn today_start_id() -> Id {
    use chrono::TimeZone;
    let today = chrono::Local::now().date_naive();
    let midnight = today.and_hms_opt(0, 0, 0).and_then(|t| chrono::Local.from_local_datetime(&t).earliest());
    Id::from_timestamp_ms(midnight.map_or(0, |m| m.timestamp_millis().max(0) as u64))
}
/// Channels whose messages stay in memory at once (least recently viewed
/// go first; their newest page is still on disk, see `cache`).
pub const MAX_LOADED_CHANNELS: usize = 40;
const TYPING_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Default)]
pub struct ChannelMessages {
    /// Sorted oldest → newest.
    pub list: Vec<Message>,
    pub loaded: bool,
    /// The page on its way, by its number (see [`Store::page_asked`]).
    awaited: Option<(u64, Page)>,
    pub has_more: bool,
    /// Loaded before a reconnect, up to this message (0: there was none):
    /// what came meanwhile is missing after it. The newest page is asked for
    /// when the channel is viewed.
    pub stale: Option<Id>,
    /// Showing the page cached on disk, up to this message (0: there is none),
    /// and what came in since, until the fresh one arrives.
    pub from_cache: Option<Id>,
    pub error: Option<String>,
    /// Last time the channel was opened (or prefetched).
    pub viewed: Option<Instant>,
    /// The list stops short of the newest message: a jump far back (a
    /// search hit, a pin, an old reply), Discord web's `hasMoreAfter`. Newer
    /// pages load as you scroll down, live messages aren't added meanwhile
    /// (Discord web's aren't either), and Jump To Present goes back.
    pub newer: bool,
    /// The newest messages from before such a jump, for Jump To Present
    /// while nothing has arrived since (Discord web's cached present).
    pub present: Vec<Message>,
    /// What arrived meanwhile, since the page on its way was asked for: it goes
    /// under that one, if that reaches the newest message.
    passed: Vec<Message>,
    /// Messages only RustCord has (see `keep_message`) from where the list
    /// doesn't reach: back in their places with the pages they belong to.
    apart: Vec<Message>,
}

impl ChannelMessages {
    /// Whether a page is on its way.
    pub fn loading(&self) -> bool {
        self.awaited.is_some()
    }

    /// Where a message you sent may wait for Discord's answer.
    pub fn unsent_mut(&mut self) -> impl Iterator<Item = &mut Message> {
        self.list.iter_mut().chain(&mut self.apart).filter(|m| unsent(m))
    }

    /// As while its first page loads, for a chat that waits for its newest
    /// messages before it shows any.
    pub fn without_messages(&self) -> Self {
        Self { awaited: self.awaited, ..Default::default() }
    }

    /// Show the page cached on disk, above what has come in already.
    fn show_cached(&mut self, page: Vec<Message>) {
        self.from_cache = Some(page.last().map_or(Id(0), |m| m.id));
        self.list = merge_page(page, std::mem::take(&mut self.list));
        self.loaded = true;
        self.has_more = true;
    }

    /// Put a page into the list: all there is between two messages, with what
    /// only RustCord has from there. `gone` has left the list, as others after
    /// it aren't loaded: unsent messages go to its end, and what else only
    /// RustCord has waits for the page it's from.
    fn put_page(&mut self, mut page: Vec<Message>, from: Id, to: Id, gone: Vec<Message>) {
        // (What came in since the list was last whole is as the gateway told of
        // it: edited or deleted since the page was made, maybe.)
        if let Some(known) = self.from_cache.or(self.stale) {
            page.retain(|p| match self.list.binary_search_by_key(&p.id, |m| m.id) {
                Ok(i) if p.id > known => {
                    self.list[i].meta.answered = false;
                    false
                }
                _ => true,
            });
        }
        let (waiting, logged): (Vec<_>, Vec<_>) = gone.into_iter().filter(keep_message).partition(unsent);
        let apart = merge_page(std::mem::take(&mut self.apart), logged);
        let (mut back, apart) = apart.into_iter().partition(|m| (from..=to).contains(&m.id));
        self.apart = apart;
        drop_deleted(&mut back, &page, from, to);
        self.list = merge_page(std::mem::take(&mut self.list), merge_page(back, page));
        for mut m in waiting {
            m.id = self.list.last().map_or(m.id, |last| m.id.max(Id(last.id.0 + 1)));
            self.list.push(m);
        }
    }

    /// A page that reaches the newest message, with what has arrived since it
    /// was asked for.
    fn up_to_now(&mut self, mut page: Vec<Message>) -> Vec<Message> {
        page.retain(|m| self.passed.binary_search_by_key(&m.id, |p| p.id).is_err());
        page.append(&mut self.passed);
        page
    }
}

/// The oldest and the newest message of a page.
fn ends(page: &[Message]) -> (Option<Id>, Option<Id>) {
    let ids = || page.iter().map(|m| m.id);
    (ids().min(), ids().max())
}

/// `page` is all there is between two messages: others in `list` from there
/// have been deleted meanwhile. (An empty one may only mean that you can't read
/// the history.)
fn drop_deleted(list: &mut Vec<Message>, page: &[Message], from: Id, to: Id) {
    if page.is_empty() {
        return;
    }
    let gone = |m: &Message| (from..=to).contains(&m.id) && m.in_history() && !m.meta.deleted && !page.iter().any(|p| p.id == m.id);
    list.retain(|m| !gone(m));
}

/// Messages a history page asks for, as Discord web asks: the newest, older
/// or newer than one, or around one (a jump).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Latest,
    Before(Id),
    After(Id),
    Around(Id),
}

/// How many messages Discord web asks for around a jump's target.
pub const JUMP_PAGE: usize = 30;
/// How many of the newest messages stay at hand during a jump far back, for
/// Jump To Present.
const PRESENT_KEPT: usize = 50;

impl Page {
    /// How many messages Discord web asks for in this page: for the newest
    /// ones about a window full, by its `height`, the text size and whether
    /// messages are compact, and twice that as you scroll on (never more than
    /// 30). RustCord asked for 50 every time.
    pub fn size(self, height: f32, compact: bool, text: f32) -> usize {
        let row = if compact { 65.0 } else { 91.0 } * (text / 16.0);
        let view = ((height - 145.0).max(400.0) / row).ceil();
        let newest = ((view * 1.05).ceil() as usize).clamp(10, 30);
        match self {
            Self::Latest => newest,
            Self::Before(_) | Self::After(_) => (newest * 2).min(30),
            Self::Around(_) => JUMP_PAGE,
        }
    }
}

pub struct GuildState {
    pub guild: Guild,
    pub channels: Vec<Id>,
}

/// A server's scheduled event, kept up to date from the gateway the way
/// Discord web keeps it (READY / GUILD_CREATE, then GUILD_SCHEDULED_EVENT_*).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScheduledEvent {
    pub id: Id,
    pub channel_id: Option<Id>,
    pub creator_id: Option<Id>,
    pub name: String,
    pub description: String,
    pub start: Option<chrono::DateTime<chrono::Utc>>,
    pub end: Option<chrono::DateTime<chrono::Utc>>,
    /// 1 scheduled, 2 happening now (ended and canceled ones aren't kept).
    pub status: u8,
    /// 1 stage, 2 voice, 3 somewhere else.
    pub entity_type: u8,
    /// Where an event somewhere else is.
    pub location: String,
    /// The cover's hash.
    pub image: Option<String>,
    /// How it repeats (Discord's `recurrence_rule`), if it does.
    pub recurrence: Option<Value>,
}

impl ScheduledEvent {
    /// The event and its server, from Discord's object.
    fn parse(v: &Value) -> Option<(Id, ScheduledEvent)> {
        let time = |k: &str| v[k].as_str().and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()).map(|t| t.to_utc());
        let event = ScheduledEvent {
            id: Id::from_value(&v["id"])?,
            channel_id: Id::from_value(&v["channel_id"]),
            creator_id: Id::from_value(&v["creator_id"]),
            name: v["name"].as_str().unwrap_or_default().to_string(),
            description: v["description"].as_str().unwrap_or_default().to_string(),
            start: time("scheduled_start_time"),
            end: time("scheduled_end_time"),
            status: v["status"].as_u64().unwrap_or(1) as u8,
            entity_type: v["entity_type"].as_u64().unwrap_or(0) as u8,
            location: v["entity_metadata"]["location"].as_str().unwrap_or_default().to_string(),
            image: v["image"].as_str().map(String::from),
            recurrence: v["recurrence_rule"].is_object().then(|| v["recurrence_rule"].clone()),
        };
        Some((Id::from_value(&v["guild_id"])?, event))
    }

    pub fn live(&self) -> bool {
        self.status == 2
    }
}

#[derive(Clone)]
pub enum ChannelRow {
    Category { id: Id, name: Arc<str> },
    /// Discord's "Pinned Channels" header, above the channels you pinned
    /// to the top ("Pin Channel to Top"); they leave their category for it.
    Pinned,
    /// Discord's "Suggested" header, in a server where you pick your
    /// channels: above those you didn't pick but want now ([`Store::suggested`]).
    Suggested,
    /// Where the voice channels you didn't pick start, at the end of such a
    /// server's list. `all`: every one of them shows, under their categories'
    /// names (`bare`: the first ones have none); otherwise only those with
    /// someone in them ("Active Now").
    VoicePart { all: bool, bare: bool },
    /// A category's name within that part.
    VoiceCategory { id: Id, name: Arc<str> },
    /// The button at its end: "Show All", or "Hide Voice Channels".
    VoiceButton { all: bool },
    /// `own`: in its own place, not under one of the headers above.
    Channel { id: Id, name: Arc<str>, kind: u8, parent: Option<Id>, own: bool },
    /// A thread you've joined, under its channel. `category`: the channel's
    /// category (rows fold away with it).
    Thread { id: Id, name: Arc<str>, category: Option<Id> },
}

pub struct Typist {
    pub user: Id,
    pub name: String,
    pub since: Instant,
    /// Their own typing indicator (Nitro), which comes with each event.
    pub style: Option<TypingStyle>,
}

/// One row of a server's member list (Discord's lazy member list).
#[derive(Clone, Debug)]
pub enum ListItem {
    /// A role group ("online"/"offline" or a role id) and how many are in it.
    Group { id: String, count: u32 },
    Member {
        user: User,
        nick: Option<String>,
        roles: Vec<Id>,
        styles: Option<DisplayNameStyle>,
        presence: Presence,
        /// When they started boosting the server (ISO 8601), if they do.
        boosting_since: Option<String>,
    },
}

#[derive(Clone, Debug, Default)]
pub struct MemberList {
    pub items: Vec<Option<ListItem>>,
    pub member_count: u32,
    pub online_count: u32,
    /// Group sizes ("online", "offline", role ids). Discord sends these in
    /// the update's `groups`; the group rows themselves don't carry them.
    pub group_counts: HashMap<String, u32>,
}

/// What RustCord knows of someone's membership in a server (for name colours,
/// nicknames and role icons in chat).
#[derive(Clone, Debug, Default)]
pub struct MemberInfo {
    pub nick: Option<String>,
    pub roles: Vec<Id>,
    /// The display name style they set for this server.
    pub styles: Option<DisplayNameStyle>,
    /// Whether this member still needs to complete membership screening.
    pub pending: bool,
    /// Guild member flags bitfield.
    pub flags: u64,
    /// When RustCord last heard something new about them.
    pub changed: Option<Instant>,
    /// When it last heard of them at all.
    pub heard: Option<Instant>,
}

impl MemberInfo {
    /// Of a member object, in whatever names the member.
    fn read(m: &Value) -> Self {
        Self {
            nick: m["nick"].as_str().map(String::from),
            roles: ids(&m["roles"]),
            styles: member_styles(m),
            pending: m["pending"].as_bool().unwrap_or(false),
            flags: m["flags"].as_u64().unwrap_or(0),
            ..Default::default()
        }
    }

    /// Whether `now` says nothing new. (Not everything that has a member
    /// tells their style.)
    pub(crate) fn same(&self, now: &Self) -> bool {
        self.nick == now.nick
            && self.roles == now.roles
            && self.pending == now.pending
            && self.flags == now.flags
            && (now.styles.is_none() || self.styles == now.styles)
    }
}

/// A member object's own display name style (`display_name_styles`).
fn member_styles(member: &Value) -> Option<DisplayNameStyle> {
    DisplayNameStyle::deserialize(&member["display_name_styles"]).ok()
}

fn parse_list_item(v: &Value) -> Option<ListItem> {
    if let Some(g) = v.get("group") {
        return Some(ListItem::Group {
            id: g["id"].as_str().map(String::from).or_else(|| Id::from_value(&g["id"]).map(|i| i.to_string()))?,
            count: g["count"].as_u64().unwrap_or(0) as u32,
        });
    }
    let m = v.get("member")?;
    let user = read::<User>(&m["user"])?;
    let presence = m.get("presence").and_then(parse_presence).map(|(_, p)| p).unwrap_or_default();
    Some(ListItem::Member {
        user,
        nick: m["nick"].as_str().map(String::from),
        roles: ids(&m["roles"]),
        styles: member_styles(m),
        presence,
        boosting_since: m["premium_since"].as_str().map(String::from),
    })
}

/// A member list row's member, as the shared member cache keeps them.
fn list_member(item: &Option<ListItem>) -> Option<(Id, MemberInfo)> {
    match item {
        Some(ListItem::Member { user, nick, roles, styles, .. }) => Some((user.id, MemberInfo { nick: nick.clone(), roles: roles.clone(), styles: styles.clone(), ..Default::default() })),
        _ => None,
    }
}

/// Discord's member list id for a channel: "everyone" when @everyone can see
/// it, else a murmur3 hash of the view-channel overwrites. Ported from Serein
/// (crates/model/src/permissions.rs, MIT OR Apache-2.0), which follows
/// discord.py-self.
pub fn member_list_id(everyone: u64, overwrites: &[discord::model::PermissionOverwrite]) -> String {
    let view = permissions::VIEW_CHANNEL;
    if everyone & view != 0 && !overwrites.iter().any(|o| o.deny_bits() & view != 0) {
        return "everyone".into();
    }
    let mut entries: Vec<String> = overwrites
        .iter()
        .filter_map(|o| {
            if o.allow_bits() & view != 0 {
                Some(format!("allow:{}", o.id))
            } else if o.deny_bits() & view != 0 {
                Some(format!("deny:{}", o.id))
            } else {
                None
            }
        })
        .collect();
    entries.sort();
    murmur3(entries.join(",").as_bytes()).to_string()
}

/// murmur3 (x86, 32-bit, seed 0), as Discord hashes member list ids and
/// experiment names.
pub fn murmur3(bytes: &[u8]) -> u32 {
    let mix = |n: u32| n.wrapping_mul(0xcc9e2d51).rotate_left(15).wrapping_mul(0x1b873593);
    let mut hash = 0u32;
    let chunks = bytes.chunks_exact(4);
    let remainder = chunks.remainder();
    for part in chunks {
        hash ^= mix(u32::from_le_bytes([part[0], part[1], part[2], part[3]]));
        hash = hash.rotate_left(13).wrapping_mul(5).wrapping_add(0xe6546b64);
    }
    let tail = remainder.iter().enumerate().fold(0u32, |n, (i, b)| n | (u32::from(*b) << (i * 8)));
    if !remainder.is_empty() {
        hash ^= mix(tail);
    }
    hash ^= bytes.len() as u32;
    hash ^= hash >> 16;
    hash = hash.wrapping_mul(0x85ebca6b);
    hash ^= hash >> 13;
    hash = hash.wrapping_mul(0xc2b2ae35);
    hash ^ (hash >> 16)
}

/// Where you've read up to in a channel, and unread mentions.
#[derive(Clone, Copy, Debug, Default)]
pub struct ReadState {
    pub last_read: Option<Id>,
    pub mentions: u32,
    /// The day you last opened it (`discord::http::viewed_day`; 0: not known).
    pub viewed: u16,
    /// What kind of channel Discord has noted it as (see [`ReadMark::flags`]).
    pub flags: Option<u8>,
    /// Its newest pin when you last looked at them, in ms (0: you never did).
    pub pins_seen: u64,
}

/// A channel read up to its newest message, to tell Discord.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadMark {
    pub msg: Id,
    /// You had unread mentions there.
    pub mentioned: bool,
    /// The day you last opened it (0: not known).
    pub viewed: u16,
    /// What kind of channel it is (2 a thread, 1 a server's, 0 any other),
    /// where Discord has that noted differently or not at all.
    pub flags: Option<u8>,
}

/// What there is to see in a forum.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ForumNews {
    /// Posts made since you last looked at it that you haven't opened.
    pub new: u32,
    /// Posts with messages since then that you haven't read.
    pub active: u32,
}

/// A server's notification settings beyond the level and mute.
#[derive(Clone, Debug)]
pub struct GuildNotify {
    pub suppress_everyone: bool,
    pub suppress_roles: bool,
    /// Highlights: 0 Discord's default, 1 off, 2 on.
    pub highlights: u8,
    /// "Mute New Events".
    pub mute_events: bool,
    pub mobile_push: bool,
    pub flags: u64,
    /// When a timed server mute ends (ISO 8601).
    pub mute_until: Option<String>,
}

/// One server's notification settings as RustCord shows them, kept while a
/// change is on its way so it can be put back if Discord refuses it.
#[derive(Clone, Debug)]
pub struct NotifySnapshot {
    guild: Id,
    muted: bool,
    hide_muted: bool,
    level: Option<u8>,
    notify: Option<GuildNotify>,
    /// Each of its channels: (channel, flags, muted, mute end, level).
    channels: Vec<(Id, Option<u64>, bool, Option<String>, Option<u8>)>,
}

impl Default for GuildNotify {
    /// Discord's defaults for a server you never changed anything in.
    fn default() -> Self {
        Self { suppress_everyone: false, suppress_roles: false, highlights: 0, mute_events: false, mobile_push: true, flags: 0, mute_until: None }
    }
}

impl GuildNotify {
    /// Server flag: only opted-in channels show ("Show All Channels" off).
    pub const OPT_IN_CHANNELS_ON: u64 = 1 << 14;
    /// Channel override flag: this channel (or category) is opted in.
    pub const CHANNEL_OPT_IN: u64 = 1 << 12;
}

/// Someone Discord suggests you add (Friends → Suggestions).
#[derive(Clone)]
pub struct FriendSuggestion {
    pub user: User,
    /// The first reason's name: what you call them (a contact's name), if any.
    pub name: Option<String>,
}

/// The part of a server's channel list a channel is in.
#[derive(Clone, Copy, PartialEq)]
enum Place {
    /// Its category's, or above the categories when it has none.
    Own,
    Pinned,
    /// [`ChannelRow::Suggested`]. `must`: it always shows there; the others
    /// fill it up to five.
    Suggested { must: bool },
    /// [`ChannelRow::VoicePart`]. `shown`: it's listed there now.
    Voice { shown: bool },
}

/// What determines a row's place in the list, before sorting. A thread
/// uses its last message for ordering. An ordinary channel never does.
#[derive(Clone, Copy, PartialEq)]
struct RowShape {
    id: Id,
    kind: u8,
    parent: Option<Id>,
    position: i32,
    place: Place,
    show_empty: bool,
    thread_order: Option<Id>,
}

struct CachedChannel {
    shape: RowShape,
    name: Arc<str>,
}

struct ChannelList {
    /// The [`Store::version`] it was last found right for.
    version: u64,
    /// [`Store::all_voice`] for it.
    all_voice: bool,
    inputs: Vec<CachedChannel>,
    rows: Rc<[ChannelRow]>,
}

/// What was worked out from the store, for the [`Store::version`] it had then.
type Memo<T> = std::cell::RefCell<Option<(u64, T)>>;

/// A folder of the server list (its ID, name and colour) with its servers, or
/// a server on its own (without an ID).
pub type RailRow = (Option<u64>, Option<String>, Option<u32>, Vec<Id>);

#[derive(Default)]
pub struct Store {
    /// Goes up when anything in here may have changed since the last frame
    /// (0: not drawing, as in tests). What every frame needs, but takes going
    /// through thousands of channels to find out, is kept until then.
    /// (Something changed during a frame shows from the next one.)
    pub version: u64,
    dm_memo: Memo<Rc<[Id]>>,
    mentions_memo: Memo<Rc<HashMap<Id, u32>>>,
    requests_memo: Memo<usize>,
    rail_memo: Memo<Rc<[RailRow]>>,
    channel_rows_memo: std::cell::RefCell<HashMap<Id, ChannelList>>,
    /// Whether each guild has unread channels, before server mutes.
    unread_memo: std::cell::RefCell<(u64, HashMap<Id, bool>)>,
    /// What is new in the forums of each server.
    forum_memo: std::cell::RefCell<(u64, HashMap<Id, HashMap<Id, ForumNews>>)>,
    /// The forum you have open, and how far you had read it when you opened it.
    forum_seen: Option<(Id, Id)>,
    /// You have just opened it: Discord hasn't been told yet.
    pub forum_fresh: bool,
    pub me: Option<User>,
    /// Rencord's ShowHiddenChannels is on: channels you can't see stay in
    /// the channel list, locked.
    pub show_hidden: bool,
    /// Gateway session (button / select interactions need it).
    pub session_id: Option<String>,
    pub guild_order: Vec<Id>,
    pub guilds: HashMap<Id, GuildState>,
    /// Goes up whenever a server's emoji list is replaced (a renamed emoji
    /// or one that stopped being available counts the same), so the emoji
    /// picker knows to look again.
    pub emoji_rev: u64,
    pub channels: Channels,
    pub messages: HashMap<Id, ChannelMessages>,
    /// Messages only this computer has (see [`Store::insert_note`]) for chats
    /// whose newest messages aren't shown right now.
    notes: HashMap<Id, Vec<Message>>,
    /// Your own role ids per guild, for permission checks.
    pub my_roles: HashMap<Id, Vec<Id>>,
    /// "View Server As Role": the servers you look at as someone who has only
    /// these roles (and @everyone). Permissions there are worked out for them.
    view_as: HashMap<Id, Vec<Id>>,
    /// Servers you're in only as a lurker (Discover's preview mode). As in
    /// Discord's client, there you may only see channels and read history.
    pub lurking: HashSet<Id>,
    /// Servers Discord says are down for now (their channels aren't known).
    pub unavailable_guilds: HashSet<Id>,
    /// Whether you are in these servers and no others right now: Discord has listed them, and the
    /// connection has held since. (Until then they are the ones from before.)
    pub servers_known: bool,
    pub users: BoxMap<Id, User>,
    pub typing: HashMap<Id, Vec<Typist>>,
    pub read_states: HashMap<Id, ReadState>,
    /// The messages that pinged you since you connected, in channels you
    /// haven't read since: which of a channel's mentions an ack leaves.
    fresh_pings: HashMap<Id, Vec<Id>>,
    pub muted_guilds: HashSet<Id>,
    pub muted_channels: HashSet<Id>,
    /// When a timed channel mute ends (RFC 3339), for "Muted until …".
    pub channel_mute_until: HashMap<Id, String>,
    /// Threads you are a member of (Discord lists these under their channel).
    pub joined_threads: HashSet<Id>,
    /// Your thread membership settings (Discord keeps them on the member,
    /// not in the server's settings): its notification flags (2 all, 4
    /// @mentions, 8 nothing) and a mute, with when it ends.
    pub thread_flags: HashMap<Id, u64>,
    pub thread_mutes: HashMap<Id, Option<String>>,
    /// DMs pinned to the top of the list. Discord keeps this as the FAVORITED flag
    /// (2048) of the DM's channel override in the private ("@me") notification settings.
    pub pinned_dms: HashSet<Id>,
    /// Those overrides' flags, so pinning changes one bit and keeps the rest.
    pub dm_flags: HashMap<Id, u64>,
    /// Servers where muted channels are hidden from the list.
    pub hide_muted: HashSet<Id>,
    /// The channel or thread you have open: its channel is always listed.
    pub open_channel: Option<Id>,
    /// Servers whose voice channels you didn't pick all show ("Show All" /
    /// "Hide Voice Channels", see [`ChannelRow::VoicePart`]).
    pub all_voice: HashSet<Id>,
    /// When you last cleared a server's "Suggested" channels (Unix ms).
    pub suggested_cleared: HashMap<Id, u64>,
    /// Notification level per server: 0 all, 1 @mentions, 2 nothing.
    pub notify_level: HashMap<Id, u8>,
    /// Each server's default notification level (0 all, 1 only @mentions).
    pub default_notify: HashMap<Id, u8>,
    /// Per-channel notification overrides (0 all, 1 @mentions, 2 nothing; absent = category / server default).
    pub channel_notify: HashMap<Id, u8>,
    /// The rest of each server's notification settings (the server menus' toggles).
    pub guild_notify: HashMap<Id, GuildNotify>,
    /// Flags of each server channel's notification override (opted in, favourited…).
    pub channel_flags: HashMap<Id, u64>,
    pub presences: crate::statuses::Statuses,
    pub relationships: HashMap<Id, Relationship>,
    /// Discord's friend suggestions (Friends → Suggestions), by the suggested person.
    pub friend_suggestions: HashMap<Id, FriendSuggestion>,
    /// Games messages mentioned (`<@$id>`) and "@game" found: name and icon
    /// hash, for notifications and replies that don't carry them.
    pub games: HashMap<Id, (String, Option<String>)>,
    /// How many there are: READY's count until the list arrives (Discord
    /// web's FriendSuggestionStore).
    pub friend_suggestion_count: usize,
    pub folders: Vec<Folder>,
    /// Pinned DMs and the Favourites server (account settings).
    pub favorites: discord::settings_proto::Favorites,
    /// Your own status as others see it (it turns "idle" while you're away)
    /// and custom status.
    pub my_status: String,
    pub my_custom: Option<CustomStatus>,
    /// The status picked in your settings ("" until they arrive): what a
    /// change of custom status keeps.
    pub chosen_status: String,
    /// Your own activities (see `own_activities`): Discord sends no presence
    /// updates about yourself, only your sessions.
    pub my_activities: Vec<Activity>,
    /// Lazy member lists by (guild, list id).
    pub member_lists: HashMap<(Id, String), MemberList>,
    /// DMs you've closed that a search found something in, kept apart from the
    /// ones in your list (see [`Self::known_channel`]).
    closed_dms: HashMap<Id, Channel>,
    /// Known server members by (guild, user).
    pub members: HashMap<(Id, Id), MemberInfo>,
    /// The ones last heard of before this session began: RustCord wasn't told
    /// what changed about them since.
    pub(crate) old_members: HashSet<(Id, Id)>,
    /// Members' role changes that Discord hasn't answered yet.
    pub(crate) role_changes: HashMap<(Id, Id), crate::role_changes::RoleChanges>,
    /// Who Discord said isn't in a server when asked by ID, as (guild, user).
    pub absent: HashSet<(Id, Id)>,
    /// When a member's timeout ends (unix seconds), by (guild, user), for
    /// Rencord's ShowTimeoutDuration. May be over: compare with the time.
    pub timeouts: HashMap<(Id, Id), i64>,
    /// Members already asked for (op 8), so RustCord doesn't ask twice.
    pub members_requested: HashSet<(Id, Id)>,
    /// Who's in which voice channel: channel → users.
    pub voice: HashMap<Id, Vec<Id>>,
    voice_at: VoicePlaces,
    /// Voice channels' statuses ("Set a channel status"), by server then
    /// channel, from CHANNEL_INFO and VOICE_CHANNEL_STATUS_UPDATE (Discord's
    /// ChannelStatusStore): as Discord sent it, and as shown (custom emoji
    /// as `:name:`).
    pub voice_status: HashMap<Id, HashMap<Id, (String, String)>>,
    /// When the calls going on in voice channels began (Unix seconds), by
    /// server then channel, from CHANNEL_INFO and
    /// VOICE_CHANNEL_START_TIME_UPDATE: the speaker icon turns green and the
    /// row counts how long, as in Discord.
    pub voice_started: HashMap<Id, HashMap<Id, u64>>,
    /// Servers whose statuses and start times were asked for (gateway op 43)
    /// on this connection; READY, RESUMED and the server's GUILD_CREATE or
    /// GUILD_DELETE clear it, as in Discord.
    pub channel_info_asked: HashSet<Id>,
    /// Mute / deafen / stream flags of everyone in voice, by (channel, user):
    /// see [`Self::voice_flags_in`].
    pub voice_flags: HashMap<(Id, Id), VoiceFlags>,
    /// Live Stages, by their stage channel (Discord's StageInstanceStore).
    pub stage_instances: HashMap<Id, StageInstance>,
    /// You as a member of each server: rules screening, join time, flags.
    pub my_member: HashMap<Id, MyMember>,
    /// Your account's email and phone checks; None until a live READY (the
    /// saved one leaves them out).
    pub account_checks: Option<AccountChecks>,
    /// Your account's own flags (`flags`: Discord's private ones too), and
    /// what Discord wants done before the account goes on. Only from a live
    /// READY: see `ui/account_alerts.rs`.
    pub own_flags: u64,
    pub required_action: Option<String>,
    /// What Discord knows of your age, for the sensitive content filters.
    pub age: crate::sensitive::Age,
    /// Your email address (for "We have sent you a new verification
    /// email to …"); kept in memory only.
    pub account_email: Option<String>,
    /// Your account has two-factor authentication on (Discord then asks for
    /// it instead of an emailed code, e.g. to transfer a server).
    pub account_mfa: bool,
    /// Your applications to join servers, by server (Discord's
    /// UserGuildJoinRequestStore).
    pub join_requests: HashMap<Id, JoinRequest>,
    /// The servers you applied to without being in them: their name and
    /// pictures (Discord's join request guilds, from
    /// /users/@me/join-request-guilds, a verification form or an invite).
    pub join_request_guilds: HashMap<Id, JoinGuild>,
    /// /users/@me/join-request-guilds has answered since READY.
    pub join_request_guilds_fetched: bool,
    /// Moderator-visible guild member join requests / applicants, by guild.
    pub guild_applicants: HashMap<Id, GuildApplicants>,
    /// Each server's scheduled events that haven't ended: live ones first,
    /// then by start (Discord web's order).
    pub events: HashMap<Id, Vec<ScheduledEvent>>,
    /// How many are interested in an event, once Discord has said.
    pub event_counts: HashMap<Id, u64>,
    /// Events this account said it's interested in (the whole series).
    pub my_rsvps: HashSet<Id>,
    /// Servers whose own RSVPs were asked for this connection (Discord web
    /// asks once per server).
    pub rsvps_asked: HashSet<Id>,
    /// Bumped on every change to `events` or `event_counts`.
    pub events_version: u64,
    /// The account's experiment variants, from READY.
    pub apex: crate::apex::Experiments,
}

/// See [`Store::guild_voice_users`].
#[derive(Default)]
pub struct GuildVoiceUsers {
    pub stage: Vec<Id>,
    pub voice: Vec<Id>,
    pub streaming: Vec<Id>,
}

/// Where each person is in voice, per server (`None`: DM and group calls).
/// Discord keeps one voice state per server, so a bot can be in several
/// servers' calls at once.
#[derive(Default)]
struct VoicePlaces(HashMap<Id, Vec<(Option<Id>, Id)>>);

impl VoicePlaces {
    /// `user` is now in `channel` of `guild` (`None`: they left). Where they
    /// were there before.
    fn put(&mut self, guild: Option<Id>, user: Id, channel: Option<Id>) -> Option<Id> {
        let places = self.0.entry(user).or_default();
        let at = places.iter().position(|(g, _)| *g == guild);
        let before = at.map(|i| places[i].1);
        match (at, channel) {
            (Some(i), Some(channel)) => places[i].1 = channel,
            (Some(i), None) => drop(places.remove(i)),
            (None, Some(channel)) => places.push((guild, channel)),
            (None, None) => {}
        }
        if places.is_empty() {
            self.0.remove(&user);
        }
        before
    }

    fn of(&self, user: Id) -> &[(Option<Id>, Id)] {
        self.0.get(&user).map_or(&[], Vec::as_slice)
    }

    /// `channel` is gone.
    fn forget(&mut self, channel: Id) {
        self.0.retain(|_, places| {
            places.retain(|(_, c)| *c != channel);
            !places.is_empty()
        });
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct VoiceFlags {
    pub muted: bool,
    pub deafened: bool,
    /// Muted / deafened by a moderator (Discord draws those red).
    pub server_muted: bool,
    /// The moderator flags on their own (the context menu's Server Mute / Server Deafen).
    pub server_mute: bool,
    pub server_deaf: bool,
    pub streaming: bool,
    pub video: bool,
    /// A Stage's audience (not a speaker), and when they raised their hand
    /// (Unix ms; 0: hand down). Not suppressed with a raised hand: invited.
    pub suppress: bool,
    pub hand_at: i64,
    /// They keep it to themselves: not under their name in lists.
    pub hidden: bool,
}

/// You as a member of one server, as Discord's send checks read it.
#[derive(Clone, Copy, Debug, Default)]
pub struct MyMember {
    /// Still to pass the server's rules screening.
    pub pending: bool,
    /// When you joined, in Unix ms (0 when Discord didn't say).
    pub joined_ms: i64,
    /// Member flags (BYPASSES_VERIFICATION is 4).
    pub flags: u64,
}

impl MyMember {
    fn from_member(m: &Value) -> Self {
        let joined_ms = m["joined_at"].as_str().and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()).map_or(0, |t| t.timestamp_millis());
        MyMember { pending: m["pending"].as_bool().unwrap_or(false), joined_ms, flags: m["flags"].as_u64().unwrap_or(0) }
    }
}

/// Your account's checks (READY's and USER_UPDATE's own user).
#[derive(Clone, Copy, Debug, Default)]
pub struct AccountChecks {
    /// The email address is verified.
    pub verified: bool,
    /// An email or a phone number is set (Discord's "claimed" account).
    pub claimed: bool,
    /// A phone number is set (Discord counts that as phone-verified).
    pub phone: bool,
}

impl AccountChecks {
    pub fn from_user(u: &Value) -> Option<Self> {
        // The saved READY strips these; without them nothing is known.
        u.get("verified")?;
        let set = |k: &str| u[k].as_str().is_some_and(|s| !s.is_empty());
        Some(AccountChecks { verified: u["verified"].as_bool().unwrap_or(false), claimed: set("email") || set("phone"), phone: set("phone") })
    }
}

/// Your application to join a server.
#[derive(Clone, Debug, Default)]
pub struct JoinRequest {
    pub id: Option<Id>,
    /// STARTED, SUBMITTED, REJECTED or APPROVED.
    pub status: String,
    pub rejection_reason: Option<String>,
    /// You saw the answer (`last_seen`).
    pub seen: bool,
}

impl JoinRequest {
    pub fn from_value(v: &Value) -> Self {
        JoinRequest {
            id: Id::from_value(&v["join_request_id"]).or_else(|| Id::from_value(&v["id"])),
            status: v["application_status"].as_str().unwrap_or("STARTED").to_string(),
            rejection_reason: v["rejection_reason"].as_str().filter(|s| !s.is_empty()).map(String::from),
            seen: !v["last_seen"].is_null(),
        }
    }

    /// An approval you already saw: Discord forgets those.
    fn done(&self) -> bool {
        self.status == "APPROVED" && self.seen
    }
}

/// A moderator-visible applicant join request for a guild.
#[derive(Clone, Debug)]
pub struct Applicant {
    pub id: Id,
    pub user_id: Id,
    pub user: Option<User>,
    /// SUBMITTED, APPROVED, or REJECTED.
    pub status: String,
    pub created_at: Option<String>,
    pub rejection_reason: Option<String>,
    pub form_responses: Vec<(String, String)>,
    pub interview_channel_id: Option<Id>,
}

impl Applicant {
    pub fn from_value(v: &Value) -> Option<Self> {
        let id = Id::from_value(&v["join_request_id"]).or_else(|| Id::from_value(&v["id"]))?;
        let user_id = Id::from_value(&v["user_id"]).or_else(|| Id::from_value(&v["user"]["id"]))?;
        let user = User::deserialize(&v["user"]).ok().filter(|u| u.id.0 != 0);
        let status = v["application_status"].as_str().unwrap_or("SUBMITTED").to_string();
        let created_at = v["created_at"].as_str().map(String::from);
        let rejection_reason = v["rejection_reason"].as_str().filter(|s| !s.is_empty()).map(String::from);
        let interview_channel_id = Id::from_value(&v["interview_channel_id"]);
        let form_responses = v["form_responses"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|item| {
                        let q = item["label"].as_str().or_else(|| item["description"].as_str()).unwrap_or("Response").to_string();
                        let a = if let Some(s) = item["response"].as_str() {
                            s.to_string()
                        } else if let Some(b) = item["response"].as_bool() {
                            if b { "Accepted".to_string() } else { "Declined".to_string() }
                        } else if let Some(list) = item["response"].as_array() {
                            list.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", ")
                        } else {
                            return None;
                        };
                        Some((q, a))
                    })
                    .collect()
            })
            .unwrap_or_default();
        Some(Self { id, user_id, user, status, created_at, rejection_reason, form_responses, interview_channel_id })
    }
}

/// Cached moderator applicant list for a single guild.
#[derive(Clone, Debug, Default)]
pub struct GuildApplicants {
    pub items: Vec<Applicant>,
    pub total: Option<u64>,
    pub fetched_status: Option<String>,
}

/// A server you applied to, as much as Discord tells someone outside it.
#[derive(Clone, Debug, Default)]
pub struct JoinGuild {
    pub name: String,
    pub icon: Option<String>,
    pub splash: Option<String>,
    pub features: Vec<String>,
}

impl JoinGuild {
    pub fn from_value(v: &Value) -> Self {
        let text = |k: &str| v[k].as_str().filter(|s| !s.is_empty()).map(String::from);
        JoinGuild {
            name: v["name"].as_str().unwrap_or_default().to_string(),
            icon: text("icon"),
            splash: text("splash"),
            features: v["features"].as_array().into_iter().flatten().filter_map(|f| f.as_str().map(String::from)).collect(),
        }
    }

    pub fn has_feature(&self, name: &str) -> bool {
        self.features.iter().any(|f| f == name)
    }
}

/// Why you can't talk in a server yet, in the order Discord web checks
/// (`GuildVerificationStore` and the channel text area's notice).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SendGate {
    /// No email or phone on the account.
    NotClaimed,
    /// Rules screening (or a join application) to fill in.
    Screening,
    /// A join application waiting for the server's answer.
    Submitted,
    /// A join application the server turned down.
    Rejected,
    /// The server's verification role is missing.
    MissingRole(Id),
    /// The server wants a verified phone.
    Phone,
    /// The server wants a verified email.
    Email,
    /// Not a member long enough yet: until this Unix ms.
    NewMember(i64),
    /// The account isn't old enough yet: until this Unix ms.
    NewAccount(i64),
}

/// Discord's ACCOUNT_AGE and MEMBER_AGE, in minutes.
pub const ACCOUNT_AGE_MINUTES: i64 = 5;
pub const MEMBER_AGE_MINUTES: i64 = 10;

/// A live Stage (`stage_instance`): its topic and who can find it.
#[derive(Clone, Debug, Default)]
pub struct StageInstance {
    pub guild: Option<Id>,
    pub topic: String,
    pub privacy_level: u8,
}

/// Where someone stands on a Stage, as Discord web reads a voice state
/// (module 105530).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StageRole {
    Audience,
    /// Raised their hand.
    Requested,
    /// A moderator asked them to speak; they haven't answered yet.
    Invited,
    Speaker,
}

impl VoiceFlags {
    pub fn stage_role(&self) -> StageRole {
        match (self.suppress, self.hand_at != 0) {
            (true, true) => StageRole::Requested,
            (true, false) => StageRole::Audience,
            (false, true) => StageRole::Invited,
            (false, false) => StageRole::Speaker,
        }
    }
}

fn parse_presence(v: &Value) -> Option<(Id, Presence)> {
    let id = Id::from_value(&v["user"]["id"]).or_else(|| Id::from_value(&v["user_id"]))?;
    let status = v["status"].as_str().unwrap_or("offline").to_string();
    // Dev aid: RUSTCORD_TRACE_USER=<id> logs every presence seen for that user.
    static TRACE: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    if *TRACE.get_or_init(|| crate::diagnostics::dev_var("RUSTCORD_TRACE_USER").ok().and_then(|s| s.parse().ok())) == Some(id.0) {
        log::info!("presence for {id}: {v}");
    }
    let activities = parse_activities(&v["activities"]);
    let client_status = discord::model::ClientStatus::deserialize(&v["client_status"]).unwrap_or_default();
    Some((id, Presence { status, activities, client_status }))
}

/// A presence's or session's activities. One odd activity mustn't drop the rest.
fn parse_activities(v: &Value) -> Vec<Activity> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| match Activity::deserialize(x) {
                    Ok(a) => Some(a),
                    Err(e) => {
                        log::debug!("skipped activity ({e}): {x}");
                        None
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Your own activities from your sessions (READY's `sessions`, then each
/// SESSIONS_REPLACE), the way Discord web's SelfPresenceStore builds them:
/// this session's own (the games and Spotify RustCord shares; none while
/// you're invisible), then the first other active session's (say, the
/// desktop app you're playing on) but its custom status; one per type,
/// application and name, ordered as Discord orders activities, and a single
/// game.
fn own_activities(sessions: &[Value], mine: Option<&str>, invisible: bool) -> Vec<Activity> {
    let local = sessions.iter().find(|s| mine.is_some() && s["session_id"].as_str() == mine).filter(|_| !invisible);
    let remote = sessions.iter().find(|s| s["active"].as_bool() == Some(true) && s["session_id"].as_str() != mine);
    let mut all: Vec<Activity> = local.map(|s| parse_activities(&s["activities"])).unwrap_or_default();
    all.extend(remote.map(|s| parse_activities(&s["activities"])).unwrap_or_default().into_iter().filter(|a| a.kind != 4));
    // Custom status, competing, streaming, playing, then the rest.
    let rank = |a: &Activity| match a.kind {
        4 => 0,
        5 => 1,
        1 => 2,
        0 => 3,
        _ => 4,
    };
    all.sort_by_key(rank);
    let mut seen = HashSet::new();
    all.retain(|a| seen.insert((a.kind, a.application_id, a.name.clone())));
    let mut game = false;
    all.retain(|a| a.kind != 0 || !std::mem::replace(&mut game, true));
    all
}

/// Accepts `{entries: [...]}` or a bare array.
/// A versioned READY list's entries (`{version, partial, entries}`), or a plain list.
pub(crate) fn entries(v: &Value) -> Vec<Value> {
    v.get("entries")
        .and_then(Value::as_array)
        .or_else(|| v.as_array())
        .cloned()
        .unwrap_or_default()
}

fn ids(v: &Value) -> Vec<Id> {
    v.as_array()
        .map(|a| a.iter().filter_map(Id::from_value).collect())
        .unwrap_or_default()
}

/// Discord web's order of a server's events: live ones first, then by start.
fn sort_events(list: &mut [ScheduledEvent]) {
    list.sort_by_key(|e| (!e.live(), e.start, e.id));
}

/// Discord's channel-override flag FAVORITED: on a DM, "pinned".
pub const DM_PINNED: u64 = 2048;

/// A voice channel status as text: custom emoji (`<:name:id>`, `<a:name:id>`)
/// become `:name:`.
fn plain_voice_status(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let tail = &rest[start..];
        let emoji = tail.find('>').and_then(|end| {
            let inner = tail[1..end].strip_prefix('a').unwrap_or(&tail[1..end]);
            let (name, id) = inner.strip_prefix(':')?.split_once(':')?;
            (!name.is_empty() && !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())).then_some((name, end))
        });
        match emoji {
            Some((name, end)) => {
                out.push(':');
                out.push_str(name);
                out.push(':');
                rest = &tail[end + 1..];
            }
            None => {
                out.push('<');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// A timed mute whose end time (RFC 3339, from Discord) has passed.
fn mute_ran_out(end: Option<&String>) -> bool {
    end.and_then(|e| chrono::DateTime::parse_from_rfc3339(e).ok()).is_some_and(|t| t < chrono::Utc::now())
}

/// How high a role stands in its server: by position, and of roles that
/// share one (bots leave many like that) the older is higher, as on Discord.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct RoleRank(pub i64, std::cmp::Reverse<Id>);

impl RoleRank {
    /// Above every role.
    pub const OWNER: Self = Self(i64::MAX, std::cmp::Reverse(Id(0)));
    /// No role: above none.
    pub const NONE: Self = Self(0, std::cmp::Reverse(Id(u64::MAX)));

    pub fn new(position: i64, id: Id) -> Self {
        Self(position, std::cmp::Reverse(id))
    }

    pub fn of(role: &discord::model::Role) -> Self {
        Self::new(role.position as i64, role.id)
    }

    /// The highest of the roles in `ids`.
    pub fn highest(roles: &[discord::model::Role], ids: &[Id]) -> Self {
        roles.iter().filter(|r| ids.contains(&r.id)).map(Self::of).max().unwrap_or(Self::NONE)
    }
}

impl Store {
    pub fn me_id(&self) -> Option<Id> {
        self.me.as_ref().map(|u| u.id)
    }

    // ---- READY / guilds / channels -------------------------------------

    pub fn load_ready(&mut self, d: &Value) {
        let reconnect = self.me.is_some();
        self.channel_info_asked.clear();
        self.channel_rows_memo.get_mut().clear();
        self.unread_memo.get_mut().1.clear();
        self.forum_memo.get_mut().1.clear();
        self.me = read(&d["user"]);
        self.account_checks = AccountChecks::from_user(&d["user"]);
        // (What the saved READY says of these may long be settled.)
        let live = self.account_checks.is_some();
        self.own_flags = d["user"]["flags"].as_u64().filter(|_| live).unwrap_or(0);
        self.required_action = d["required_action"].as_str().filter(|_| live).map(String::from);
        self.age = crate::sensitive::Age::from_ready(d);
        self.account_email = d["user"]["email"].as_str().map(String::from);
        self.account_mfa = d["user"]["mfa_enabled"].as_bool().unwrap_or(false);
        self.friend_suggestions.clear();
        self.friend_suggestion_count = d["friend_suggestion_count"].as_u64().unwrap_or(0) as usize;
        self.my_member.clear();
        // (Discord web forgets them; RustCord shows them till it hears anew.)
        self.old_members = self.members.keys().copied().collect();
        self.role_changes_told();
        self.members_requested.clear();
        self.absent.clear();
        self.join_requests.clear();
        self.join_request_guilds.clear();
        self.join_request_guilds_fetched = false;
        self.guild_applicants.clear();
        for r in d["guild_join_requests"].as_array().into_iter().flatten() {
            self.join_request_update(r);
        }
        if let Some(locale) = d["user"]["locale"].as_str() {
            discord::http::set_account_locale(locale);
            crate::i18n::set_locale(locale);
        }
        // (Requests wait for the first one: none is from before that.)
        let had_session = std::mem::replace(&mut self.session_id, d["session_id"].as_str().map(str::to_string)).is_some();
        let me = self.me_id();
        self.apex = crate::apex::Experiments::from_ready(&d["apex_experiments"], me);

        // The compact READY lists everyone once; DMs, friends and members
        // then name them by ID.
        for u in d["users"].as_array().into_iter().flatten() {
            if let Some(u) = read::<User>(u) {
                self.users.insert(u.id, u);
            }
        }

        self.guild_order.clear();
        self.guilds.clear();
        self.channels.clear();
        self.my_roles.clear();
        self.events.clear();
        self.event_counts.clear();
        self.events_version += 1;
        self.lurking.clear();
        self.unavailable_guilds.clear();
        // Before the servers: their threads carry your membership (`member`).
        self.joined_threads.clear();
        self.thread_flags.clear();
        self.thread_mutes.clear();

        let merged = d["merged_members"].as_array();
        if let Some(guilds) = d["guilds"].as_array() {
            for (i, g) in guilds.iter().enumerate() {
                let Some(gid) = self.upsert_guild(g) else { continue };
                let members = merged.and_then(|m| m.get(i)).and_then(Value::as_array);
                if let (Some(members), Some(me)) = (members, me) {
                    for m in members {
                        let uid = Id::from_value(&m["user_id"]).or_else(|| Id::from_value(&m["user"]["id"]));
                        if uid == Some(me) {
                            self.my_roles.insert(gid, ids(&m["roles"]));
                            self.my_member.insert(gid, MyMember::from_member(m));
                            self.note_timeout(gid, me, m);
                        }
                    }
                }
            }
        }

        // (A server you view as other roles may be gone by now, or one of them.)
        let guilds = &self.guilds;
        self.view_as.retain(|g, viewed| {
            let Some(gs) = guilds.get(g) else { return false };
            viewed.retain(|v| gs.guild.roles.iter().any(|r| r.id == *v));
            true
        });

        for c in d["private_channels"].as_array().into_iter().flatten() {
            self.add_private_channel(c);
        }

        // Servers in Discord's order: the ones in no folder yet (new ones) on
        // top, then the order of your folders. That comes from the classic
        // READY's settings, or from the account settings (all that READY has
        // with capabilities, and already taken from it: see `folders`).
        let in_folders: Vec<Id> = match d["user_settings"]["guild_folders"].as_array() {
            Some(folders) => folders.iter().flat_map(|f| ids(&f["guild_ids"])).collect(),
            None => self.folders.iter().flat_map(|f| f.guild_ids.iter().copied()).collect(),
        };
        let mut order: Vec<Id> = self.guild_order.iter().copied().filter(|g| !in_folders.contains(g)).collect();
        for id in in_folders {
            if self.guilds.contains_key(&id) && !order.contains(&id) {
                order.push(id);
            }
        }
        self.guild_order = order;

        // Read states: unread markers and mention counts. Only channels'
        // (type 0); the others are for events, the inbox, onboarding…
        self.read_states.clear();
        self.fresh_pings.clear();
        for e in entries(&d["read_state"]) {
            if e["read_state_type"].as_u64().or_else(|| e["type"].as_u64()).unwrap_or(0) != 0 {
                continue;
            }
            let Some(ch) = Id::from_value(&e["id"]) else { continue };
            let last_read = Id::from_value(&e["last_message_id"]).filter(|id| id.0 != 0);
            let mentions = e["mention_count"].as_u64().or_else(|| e["badge_count"].as_u64()).unwrap_or(0) as u32;
            let viewed = e["last_viewed"].as_u64().and_then(|d| u16::try_from(d).ok()).unwrap_or(0);
            let flags = e["flags"].as_u64().and_then(|f| u8::try_from(f).ok());
            let pins_seen = moment_ms(&e["last_pin_timestamp"]);
            self.read_states.insert(ch, ReadState { last_read, mentions, viewed, flags, pins_seen });
        }

        // Muted servers / channels.
        self.muted_guilds.clear();
        self.muted_channels.clear();
        self.channel_mute_until.clear();
        self.hide_muted.clear();
        self.notify_level.clear();
        self.guild_notify.clear();
        self.channel_notify.clear();
        self.channel_flags.clear();
        self.pinned_dms.clear();
        self.dm_flags.clear();
        for s in entries(&d["user_guild_settings"]) {
            self.apply_guild_settings(&s);
        }

        self.presences.clear();
        self.voice.clear();
        self.voice_at.0.clear();
        self.voice_flags.clear();
        self.stage_instances.clear();
        if let Some(guilds) = d["guilds"].as_array() {
            for g in guilds {
                let gid = Id::from_value(&g["id"]);
                for vs in g["voice_states"].as_array().into_iter().flatten() {
                    self.voice_state_in(gid, vs);
                }
                for p in g["presences"].as_array().into_iter().flatten() {
                    self.put_presence(gid, p);
                }
            }
        }
        let friends = d["merged_presences"]["friends"].as_array().or_else(|| d["presences"].as_array());
        for p in friends.into_iter().flatten() {
            self.put_presence(None, p);
        }

        self.relationships.clear();
        for r in d["relationships"].as_array().into_iter().flatten() {
            if let Some(mut rel) = read::<Relationship>(r) {
                if rel.user.is_none() {
                    rel.user = self.users.get(&rel.id).cloned();
                }
                if let Some(u) = &rel.user {
                    self.users.insert(u.id, u.clone());
                }
                self.relationships.insert(rel.id, rel);
            }
        }

        // Your own status from the sessions list (what other clients show you as).
        if let Some(s) = d["sessions"].as_array().and_then(|a| a.first()) {
            if let Some(st) = s["status"].as_str() {
                self.my_status = st.to_string();
            }
        }
        if self.my_status.is_empty() {
            self.my_status = "online".into();
        }
        let sessions = d["sessions"].as_array().map_or(&[][..], Vec::as_slice);
        self.my_activities = own_activities(sessions, self.session_id.as_deref(), self.my_status == "invisible");

        if reconnect {
            for cm in self.messages.values_mut() {
                match cm.stale {
                    // (Not opened since the last one: messages are missing
                    // after what came in between as well.)
                    Some(known) => {
                        let since = cm.list.split_off(cm.list.partition_point(|m| m.id <= known));
                        cm.put_page(Vec::new(), known, known, since);
                    }
                    None => cm.stale = Some(cm.list.iter().rev().find(|m| told_of(m)).map_or(Id(0), |m| m.id)),
                }
                cm.from_cache = cm.from_cache.and(cm.stale);
                // (What arrived while disconnected isn't in these. A page on its
                // way is asked for again, unless it's one of older messages.)
                cm.present.clear();
                if had_session {
                    cm.awaited = cm.awaited.filter(|(_, page)| matches!(page, Page::Before(_)));
                }
            }
        }
    }

    /// A DM or group DM as READY lists it: with its people, or (the compact
    /// READY) their IDs, the people themselves being in READY's `users`.
    pub fn add_private_channel(&mut self, c: &Value) {
        let Some(mut ch) = read::<Channel>(c) else { return };
        if ch.recipients.is_empty() {
            ch.recipients = ids(&c["recipient_ids"]).into_iter().filter_map(|id| self.users.get(&id).cloned()).collect();
        }
        self.without_me(&mut ch);
        self.channels.insert(ch.id, ch);
    }

    /// Takes you out of a DM's or group DM's people: `recipients` are the
    /// others, and a DM is with the first of them. (A DM with nobody else in
    /// it keeps you.)
    fn without_me(&self, ch: &mut Channel) {
        let Some(me) = self.me_id() else { return };
        if ch.kind == channel_kind::GROUP_DM || ch.recipients.iter().any(|u| u.id != me) {
            ch.recipients.retain(|u| u.id != me);
        }
    }

    /// Insert or replace a guild from a READY / GUILD_CREATE payload.
    /// GUILD_UPDATE: name / icon / owner changed (channels and roles come
    /// in their own events, so only these are taken).
    pub fn guild_update(&mut self, d: &Value) {
        let Some(gs) = Id::from_value(&d["id"]).and_then(|id| self.guilds.get_mut(&id)) else { return };
        if let Some(n) = d["name"].as_str() {
            gs.guild.name = n.to_string();
        }
        if d.get("icon").is_some() {
            gs.guild.icon = d["icon"].as_str().map(String::from);
        }
        if let Some(o) = Id::from_value(&d["owner_id"]) {
            gs.guild.owner_id = Some(o);
        }
        gs.guild.apply_extras(d);
    }

    /// GUILD_EMOJIS_UPDATE: the server's full emoji list.
    pub fn guild_emojis_update(&mut self, d: &Value) {
        let Some(gs) = Id::from_value(&d["guild_id"]).and_then(|id| self.guilds.get_mut(&id)) else { return };
        if let Some(list) = read_list(&d["emojis"]) {
            gs.guild.emojis = list;
            self.emoji_rev += 1;
        }
    }

    /// GUILD_STICKERS_UPDATE: the server's full sticker list.
    pub fn guild_stickers_update(&mut self, d: &Value) {
        let Some(gs) = Id::from_value(&d["guild_id"]).and_then(|id| self.guilds.get_mut(&id)) else { return };
        if let Some(list) = read_list(&d["stickers"]) {
            gs.guild.stickers = list;
        }
    }

    /// MESSAGE_POLL_VOTE_ADD / _REMOVE.
    /// MESSAGE_REACTION_ADD_MANY / MESSAGE_POLL_VOTE_ADD_MANY: a burst of
    /// reactions (or votes) on one message that Discord sends as one event,
    /// each `{users: [ids], emoji | answer_id}`. Taken one by one.
    pub fn add_many(&mut self, event: &str, v: &Value) {
        let (list, what) = if event == "MESSAGE_POLL_VOTE_ADD_MANY" { (&v["votes"], "answer_id") } else { (&v["reactions"], "emoji") };
        for entry in list.as_array().into_iter().flatten() {
            for user in entry["users"].as_array().into_iter().flatten() {
                let one = serde_json::json!({ "channel_id": v["channel_id"], "message_id": v["message_id"], "user_id": user, what: entry[what], "burst": entry["burst"], "type": entry["type"] });
                match what {
                    "answer_id" => self.poll_vote_event(true, &one),
                    _ => self.reaction_event("MESSAGE_REACTION_ADD", &one),
                }
            }
        }
    }

    /// PASSIVE_UPDATE_V2: what changed in a server that isn't open, gathered
    /// into one event: channels' newest messages (what makes them unread),
    /// who is in voice now and who left, and the members involved.
    pub fn passive_update(&mut self, d: &Value) {
        let Some(guild) = Id::from_value(&d["guild_id"]) else { return };
        for c in d["updated_channels"].as_array().into_iter().flatten() {
            let (Some(id), Some(last)) = (Id::from_value(&c["id"]), Id::from_value(&c["last_message_id"])) else { continue };
            if let Some(ch) = self.channels.get_mut(&id) {
                ch.last_message_id = Some(last);
            }
        }
        for m in d["updated_members"].as_array().into_iter().flatten() {
            self.remember_member(guild, m);
            if let Ok(u) = User::deserialize(&m["user"]) {
                self.users.entry(u.id).or_insert(u);
            }
        }
        for vs in d["updated_voice_states"].as_array().into_iter().flatten() {
            self.voice_state_in(Some(guild), vs);
        }
        // Left voice in this server (they may still be in a call elsewhere).
        for user in ids(&d["removed_voice_states"]) {
            if let Some(channel) = self.voice_at.put(Some(guild), user, None) {
                self.leave_voice_channel(channel, user);
            }
        }
    }

    pub fn poll_vote_event(&mut self, add: bool, v: &Value) {
        let (Some(ch), Some(mid)) = (Id::from_value(&v["channel_id"]), Id::from_value(&v["message_id"])) else { return };
        let Some(answer) = v["answer_id"].as_u64() else { return };
        let mine = self.me_id().is_some() && Id::from_value(&v["user_id"]) == self.me_id();
        if let Some(poll) = self.message_mut(ch, mid).and_then(|m| m.poll.as_mut()) {
            poll.apply_vote(answer as u32, add, mine);
        }
    }

    pub fn upsert_guild(&mut self, g: &Value) -> Option<Id> {
        let id = Id::from_value(&g["id"])?;
        let mut guild = read::<Guild>(g).unwrap_or_default();
        // Boost count etc. sit next to `properties` on user READY guilds.
        guild.apply_extras(g);
        if let Some(n) = g["default_message_notifications"].as_u64().or_else(|| g["properties"]["default_message_notifications"].as_u64()) {
            self.default_notify.insert(id, n as u8);
        }
        if let Some(p) = g.get("properties") {
            if let Some(n) = p["name"].as_str() {
                guild.name = n.to_string();
            }
            guild.icon = p["icon"].as_str().map(String::from);
            guild.owner_id = Id::from_value(&p["owner_id"]);
            guild.apply_extras(p);
        }
        if guild.unavailable && guild.name.is_empty() {
            self.unavailable_guilds.insert(id);
            return None;
        }
        self.unavailable_guilds.remove(&id);
        guild.id = id;

        let mut channel_ids = Vec::new();
        for mut c in std::mem::take(&mut guild.channels) {
            c.guild_id = Some(id);
            channel_ids.push(c.id);
            self.channels.insert(c.id, c);
        }
        // Active threads you're in come with the server.
        for t in g["threads"].as_array().into_iter().flatten() {
            if let Some(mut c) = read::<Channel>(t) {
                c.guild_id = Some(id);
                if t["member"].is_object() {
                    self.thread_member(c.id, &t["member"]);
                }
                channel_ids.push(c.id);
                self.channels.insert(c.id, c);
            }
        }
        // Your roles here (classic READY / GUILD_CREATE list your own member),
        // needed to hide channels you can't see.
        if let Some(me) = self.me_id() {
            for m in g["members"].as_array().into_iter().flatten() {
                let uid = Id::from_value(&m["user"]["id"]).or_else(|| Id::from_value(&m["user_id"]));
                if uid == Some(me) {
                    self.my_roles.insert(id, ids(&m["roles"]));
                    self.note_timeout(id, me, m);
                    self.my_member.insert(id, MyMember::from_member(m));
                }
            }
        }
        self.guilds.insert(id, GuildState { guild, channels: channel_ids });
        self.emoji_rev += 1;
        self.set_guild_events(id, &g["guild_scheduled_events"]);
        if let Some(list) = g["stage_instances"].as_array() {
            self.stage_instances.retain(|_, s| s.guild != Some(id));
            for s in list {
                self.stage_instance_update(s);
            }
        }
        // A server not seen before goes in front of the others, as in
        // Discord's client (so of those in no folder, the last listed is first).
        if !self.guild_order.contains(&id) {
            self.guild_order.insert(0, id);
        }
        Some(id)
    }

    pub fn remove_guild(&mut self, id: Id) {
        self.channel_rows_memo.get_mut().remove(&id);
        if let Some(g) = self.guilds.remove(&id) {
            for c in g.channels {
                self.channels.remove(&c);
            }
        }
        self.guild_order.retain(|g| *g != id);
        self.my_roles.remove(&id);
        self.view_as.remove(&id);
        self.my_member.remove(&id);
        self.join_requests.remove(&id);
        self.voice_status.remove(&id);
        self.voice_started.remove(&id);
        self.stage_instances.retain(|_, s| s.guild != Some(id));
        self.lurking.remove(&id);
        self.unavailable_guilds.remove(&id);
        // Its members and member lists: kept for good before, a server left.
        self.members.retain(|(g, _), _| *g != id);
        self.old_members.retain(|(g, _)| *g != id);
        self.role_changes.retain(|(g, _), _| *g != id);
        self.members_requested.retain(|(g, _)| *g != id);
        self.absent.retain(|(g, _)| *g != id);
        self.member_lists.retain(|(g, _), _| *g != id);
        self.presences.forget(Some(id));
        if self.events.remove(&id).is_some() {
            self.events_version += 1;
        }
    }

    // ---- Scheduled events ----------------------------------------------

    /// A server's events as READY / GUILD_CREATE list them, in place of
    /// those known.
    fn set_guild_events(&mut self, guild: Id, list: &Value) {
        let mut events: Vec<ScheduledEvent> = list
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| {
                self.event_creator(v);
                ScheduledEvent::parse(v).map(|(_, e)| e)
            })
            .filter(|e| matches!(e.status, 1 | 2))
            .collect();
        let had = self.events.contains_key(&guild);
        if events.is_empty() {
            self.events.remove(&guild);
        } else {
            sort_events(&mut events);
            self.events.insert(guild, events);
        }
        if had || self.events.contains_key(&guild) {
            self.events_version += 1;
        }
    }

    /// The event's creator, when the event comes with them.
    fn event_creator(&mut self, v: &Value) {
        if v["creator"].is_object() {
            if let Ok(u) = User::deserialize(&v["creator"]) {
                self.users.entry(u.id).or_insert(u);
            }
        }
    }

    /// GUILD_SCHEDULED_EVENT_CREATE / _UPDATE (and Create Event's answer):
    /// the event as it is now. One that ended or was canceled goes.
    pub fn scheduled_event_upsert(&mut self, v: &Value) {
        let Some((guild, event)) = ScheduledEvent::parse(v) else { return };
        self.event_creator(v);
        let list = self.events.entry(guild).or_default();
        list.retain(|e| e.id != event.id);
        if matches!(event.status, 1 | 2) {
            list.push(event);
            sort_events(list);
        } else if list.is_empty() {
            self.events.remove(&guild);
        }
        self.events_version += 1;
    }

    /// GUILD_SCHEDULED_EVENT_DELETE.
    pub fn scheduled_event_delete(&mut self, v: &Value) {
        let (Some(guild), Some(id)) = (Id::from_value(&v["guild_id"]), Id::from_value(&v["id"])) else { return };
        if let Some(list) = self.events.get_mut(&guild) {
            list.retain(|e| e.id != id);
            if list.is_empty() {
                self.events.remove(&guild);
            }
        }
        self.event_counts.remove(&id);
        self.events_version += 1;
    }

    /// GUILD_SCHEDULED_EVENT_USER_ADD / _REMOVE: someone said they're
    /// interested, or took it back. As in Discord web, the count moves by one
    /// (from 0 if not known yet); a recurrence's own answers leave it be.
    pub fn scheduled_event_user(&mut self, v: &Value, add: bool) {
        let Some(event) = Id::from_value(&v["guild_scheduled_event_id"]) else { return };
        if !v["guild_scheduled_event_exception_id"].is_null() {
            return;
        }
        let interested = v["response"].as_u64() == Some(1);
        if interested && self.me_id().is_some() && Id::from_value(&v["user_id"]) == self.me_id() {
            if add {
                self.my_rsvps.insert(event);
            } else {
                self.my_rsvps.remove(&event);
            }
        }
        let n = self.event_counts.get(&event).copied().unwrap_or(0);
        let n = if add == interested { n + 1 } else { n.saturating_sub(1) };
        self.event_counts.insert(event, n);
        self.events_version += 1;
    }

    /// How many are interested, from GET …/users/counts.
    pub fn set_event_count(&mut self, event: Id, n: u64) {
        if self.event_counts.insert(event, n) != Some(n) {
            self.events_version += 1;
        }
    }

    /// Whether one of a server's events is on now.
    pub fn event_on(&self, guild: Id) -> bool {
        self.guild_events(guild).iter().any(|e| e.status == 2)
    }

    /// A server's events that haven't ended (live first, then soonest).
    pub fn guild_events(&self, guild: Id) -> &[ScheduledEvent] {
        self.events.get(&guild).map_or(&[], Vec::as_slice)
    }

    /// CHANNEL_UPDATE. A DM's comes with everyone in it, you too (the same
    /// event goes to all of them), so the people already known stay, as in
    /// Discord web: CHANNEL_RECIPIENT_ADD / _REMOVE say who joins and leaves.
    pub fn channel_update(&mut self, v: &Value) {
        let known = Id::from_value(&v["id"])
            .and_then(|id| self.channels.get_mut(&id))
            .filter(|c| c.guild_id.is_none())
            .map(|c| (c.id, std::mem::take(&mut c.recipients)))
            .filter(|(_, people)| !people.is_empty());
        self.upsert_channel(v);
        if let Some((id, people)) = known {
            if let Some(c) = self.channels.get_mut(&id) {
                c.recipients = people;
            }
        }
    }

    pub fn upsert_channel(&mut self, v: &Value) {
        let Some(mut ch) = read::<Channel>(v) else { return };
        self.without_me(&mut ch);
        // A thread sent with your membership of it: you're in it.
        if v["member"].is_object() && channel_kind::is_thread(ch.kind) {
            self.thread_member(ch.id, &v["member"]);
        }
        if let Some(gid) = ch.guild_id {
            if let Some(g) = self.guilds.get_mut(&gid) {
                if !g.channels.contains(&ch.id) {
                    g.channels.push(ch.id);
                }
            }
        }
        self.channels.insert(ch.id, ch);
    }

    /// The channels a search answer came with. Archived threads, which nothing
    /// else sends, join the others; DMs you've closed stay closed.
    pub fn learn_found(&mut self, channels: Vec<Channel>) {
        for mut c in channels {
            if self.channels.contains_key(&c.id) {
                continue;
            }
            if channel_kind::is_thread(c.kind) {
                c.guild_id = c.guild_id.or_else(|| self.channels.get(&c.parent_id?)?.guild_id);
                self.channels.insert(c.id, c);
            } else if c.guild_id.is_none() {
                self.without_me(&mut c);
                self.closed_dms.insert(c.id, c);
            }
        }
    }

    /// A channel, or a DM you've closed that a search found something in.
    pub fn known_channel(&self, id: Id) -> Option<&Channel> {
        self.channels.get(&id).or_else(|| self.closed_dms.get(&id))
    }

    /// Who a DM you've closed is with, if `id` is one.
    pub fn closed_dm_with(&self, id: Id) -> Option<Id> {
        let dm = self.closed_dms.get(&id).filter(|c| c.kind == channel_kind::DM && !self.channels.contains_key(&id))?;
        dm.recipients.first().map(|u| u.id)
    }

    /// The DM with someone that you've closed, if RustCord has come across it.
    pub fn closed_dm_of(&self, user: Id) -> Option<Id> {
        self.closed_dms.values().find(|c| c.kind == channel_kind::DM && c.recipients.first().is_some_and(|u| u.id == user)).map(|c| c.id)
    }

    /// CHANNEL_RECIPIENT_ADD / CHANNEL_RECIPIENT_REMOVE: someone joined or
    /// left a group DM (`{channel_id, user}`).
    pub fn group_recipient(&mut self, v: &Value, added: bool) {
        let (Some(channel), Ok(user)) = (Id::from_value(&v["channel_id"]), User::deserialize(&v["user"])) else { return };
        let Some(ch) = self.channels.get_mut(&channel) else { return };
        ch.recipients.retain(|u| u.id != user.id);
        if added && Some(user.id) != self.me.as_ref().map(|m| m.id) {
            ch.recipients.push(user);
        }
    }

    /// Drop a channel and its cached per-channel state (messages, read state,
    /// DM pin, typing, voice roster) from the local store.
    pub fn remove_channel_by_id(&mut self, id: Id) {
        if let Some(ch) = self.channels.remove(&id) {
            if let Some(g) = ch.guild_id.and_then(|g| self.guilds.get_mut(&g)) {
                g.channels.retain(|c| *c != id);
            }
        }
        self.messages.remove(&id);
        self.left_thread(id);
        self.pinned_dms.remove(&id);
        self.dm_flags.remove(&id);
        self.read_states.remove(&id);
        self.fresh_pings.remove(&id);
        self.typing.remove(&id);
        self.voice.remove(&id);
        self.voice_at.forget(id);
        self.voice_flags.retain(|(ch, _), _| *ch != id);
    }

    /// THREAD_LIST_SYNC: the active threads of a server (or of the channels
    /// named), and which of them you're in.
    pub fn thread_list_sync(&mut self, v: &Value) {
        let gid = Id::from_value(&v["guild_id"]);
        for t in v["threads"].as_array().into_iter().flatten() {
            let mut t = t.clone();
            if let (Some(g), Some(o)) = (gid, t.as_object_mut()) {
                o.entry("guild_id").or_insert_with(|| Value::String(g.to_string()));
            }
            self.upsert_channel(&t);
            self.post_made(&t);
        }
        for m in v["members"].as_array().into_iter().flatten() {
            if let Some(id) = Id::from_value(&m["id"]) {
                self.thread_member(id, m);
            }
        }
    }

    /// A thread the gateway named. A forum's newest post is what makes the
    /// forum unread; your own doesn't.
    pub fn post_made(&mut self, v: &Value) {
        let Some(post) = Id::from_value(&v["id"]) else { return };
        let Some(forum) = Id::from_value(&v["parent_id"]).and_then(|p| self.channels.get_mut(&p)).filter(|c| channel_kind::is_forum(c.kind)) else { return };
        if forum.last_message_id.is_some_and(|newest| newest >= post) {
            return;
        }
        forum.last_message_id = Some(post);
        let forum = forum.id;
        if self.me_id().is_some_and(|me| Id::from_value(&v["owner_id"]) == Some(me)) {
            let read = &mut self.read_states.entry(forum).or_default().last_read;
            *read = Some(read.map_or(post, |r| r.max(post)));
        }
    }

    /// THREAD_MEMBERS_UPDATE: people joined or left a thread; RustCord only
    /// tracks your own.
    pub fn thread_members_update(&mut self, v: &Value) {
        let (Some(id), Some(me)) = (Id::from_value(&v["id"]), self.me_id()) else { return };
        if let Some(m) = v["added_members"].as_array().into_iter().flatten().find(|m| Id::from_value(&m["user_id"]) == Some(me)) {
            self.thread_member(id, m);
        }
        if v["removed_member_ids"].as_array().into_iter().flatten().any(|u| Id::from_value(u) == Some(me)) {
            self.left_thread(id);
        }
    }

    /// Your membership of thread `id` (a thread member object: READY,
    /// THREAD_MEMBER_UPDATE, …): joined, with its notification flags and mute.
    pub fn thread_member(&mut self, id: Id, m: &Value) {
        self.joined_threads.insert(id);
        if let Some(flags) = m["flags"].as_u64() {
            self.thread_flags.insert(id, flags);
        }
        if let Some(muted) = m["muted"].as_bool() {
            if muted {
                self.thread_mutes.insert(id, m["mute_config"]["end_time"].as_str().map(String::from));
            } else {
                self.thread_mutes.remove(&id);
            }
        }
    }

    /// You left thread `id` (or it's gone): its member settings go with you.
    pub fn left_thread(&mut self, id: Id) {
        self.joined_threads.remove(&id);
        self.thread_flags.remove(&id);
        self.thread_mutes.remove(&id);
    }

    /// A joined thread's own notification level from its member flags (0
    /// all, 1 @mentions, 2 nothing), as Discord web reads them.
    pub fn thread_level(&self, id: Id) -> Option<u8> {
        let flags = *self.thread_flags.get(&id)?;
        [(2, 0), (4, 1), (8, 2)].into_iter().find(|(bit, _)| flags & bit != 0).map(|(_, level)| level)
    }

    /// Is joined thread `id` muted by its own member settings (not run out)?
    pub fn thread_muted(&self, id: Id) -> bool {
        self.thread_mutes.get(&id).is_some_and(|end| !mute_ran_out(end.as_ref()))
    }

    /// Is this channel, category, DM or thread muted by itself (its category
    /// doesn't count), and not with a timed mute that has run out?
    pub fn muted_itself(&self, id: Id) -> bool {
        self.thread_muted(id) || (self.muted_channels.contains(&id) && !mute_ran_out(self.channel_mute_until.get(&id)))
    }

    /// A channel RustCord can open: one it knows, of a kind Discord's channel
    /// list shows (so not the server hub), or a thread.
    pub fn can_open(&self, id: Id) -> bool {
        self.channels.get(&id).is_some_and(|c| {
            c.guild_id.is_none() || ((channel_kind::is_listed(c.kind) || channel_kind::is_thread(c.kind)) && c.flags & Channel::FLAG_OBFUSCATED == 0)
        })
    }


    /// A channel RustCord may open by itself (a server's last or first
    /// channel): one you can see. While your roles there aren't known, locked
    /// channels (hidden from @everyone, like moderator rooms) don't count.
    pub fn can_open_unasked(&self, id: Id) -> bool {
        self.can_open(id)
            && self.channels.get(&id).is_some_and(|c| match c.guild_id {
                None => true,
                Some(g) => match self.base_perms(g) {
                    Some(base) => self.channel_perms_from(c, base).is_some_and(|p| p & permissions::VIEW_CHANNEL != 0),
                    None => !self.is_private(c),
                },
            })
    }

    /// A channel you may not see, so the client shows it locked: Discord sent
    /// it obfuscated (name blanked, flag 1 << 17), or its permission
    /// overwrites deny you VIEW_CHANNEL. Ported from Vencord's
    /// ShowHiddenChannels: the row stays in the list with a lock, the chat
    /// area shows a lock screen and nothing is fetched or joined.
    pub fn is_hidden(&self, c: &Channel) -> bool {
        if c.guild_id.is_none() {
            return false;
        }
        c.flags & Channel::FLAG_OBFUSCATED != 0
            || self.channel_perms(c).is_some_and(|p| p & permissions::VIEW_CHANNEL == 0)
    }

    pub fn upsert_role(&mut self, v: &Value) {
        let (Some(gid), Some(role)) = (Id::from_value(&v["guild_id"]), read::<Role>(&v["role"])) else { return };
        if let Some(g) = self.guilds.get_mut(&gid) {
            g.guild.roles.retain(|r| r.id != role.id);
            g.guild.roles.push(role);
        }
    }

    pub fn remove_role(&mut self, v: &Value) {
        let (Some(gid), Some(rid)) = (Id::from_value(&v["guild_id"]), Id::from_value(&v["role_id"])) else { return };
        if let Some(g) = self.guilds.get_mut(&gid) {
            g.guild.roles.retain(|r| r.id != rid);
        }
        self.drop_role(gid, rid);
    }

    pub fn member_update(&mut self, v: &Value) {
        let me = self.me_id();
        if Id::from_value(&v["user"]["id"]) == me && me.is_some() {
            if let Some(gid) = Id::from_value(&v["guild_id"]) {
                self.my_roles.insert(gid, ids(&v["roles"]));
                self.my_member.insert(gid, MyMember::from_member(v));
            }
        }
    }

    // ---- permissions ----------------------------------------------------

    /// The roles you view this server as (besides @everyone), while you do.
    pub fn viewed_roles(&self, gid: Id) -> Option<&[Id]> {
        self.view_as.get(&gid).map(Vec::as_slice)
    }

    /// View a server as someone with only these roles, or as yourself again.
    pub fn set_view_as(&mut self, gid: Id, roles: Option<Vec<Id>>) {
        match roles {
            Some(roles) => drop(self.view_as.insert(gid, roles)),
            None => drop(self.view_as.remove(&gid)),
        }
        // (The channels to choose from change at once, not next frame.)
        self.version += u64::from(self.version != 0);
    }

    /// Someone you view a server as loses a role that is gone.
    pub(crate) fn drop_viewed_role(&mut self, gid: Id, role: Id) {
        if let Some(roles) = self.view_as.get_mut(&gid) {
            roles.retain(|r| *r != role);
        }
    }

    /// The roles permissions are worked out from: yours, or the viewed ones.
    fn perm_roles(&self, gid: Id) -> Option<&[Id]> {
        // (A lurker has no member, so no roles: @everyone's alone.)
        self.viewed_roles(gid).or_else(|| self.my_roles.get(&gid).map(Vec::as_slice)).or_else(|| self.lurking.contains(&gid).then_some(&[][..]))
    }

    /// Whether `channel` (or thread) is in a server you only preview. Discord's
    /// client sends nothing from there: no reactions, poll votes or app
    /// buttons until you join.
    pub fn lurking_in(&self, channel: Id) -> bool {
        self.channels.get(&channel).and_then(|c| c.guild_id).is_some_and(|g| self.lurking.contains(&g))
    }

    /// What a lurker, or someone timed out, keeps of any permissions
    /// (Discord's client masks them to View Channel and Read Message History
    /// in a server you preview).
    fn lurker_mask(&self, gid: Id, perms: u64) -> u64 {
        const READ_MESSAGE_HISTORY: u64 = 1 << 16;
        if self.lurking.contains(&gid) {
            perms & (permissions::VIEW_CHANNEL | READ_MESSAGE_HISTORY)
        } else if perms & permissions::ADMINISTRATOR == 0 && self.viewed_roles(gid).is_none() && self.my_timeout(gid).is_some() {
            // Timed out: nothing but looking (and your nickname), as in
            // Discord's client.
            perms & (permissions::VIEW_CHANNEL | READ_MESSAGE_HISTORY | permissions::CHANGE_NICKNAME)
        } else {
            perms
        }
    }

    /// When your own timeout in `gid` ends (unix seconds), while it lasts.
    pub fn my_timeout(&self, gid: Id) -> Option<i64> {
        // (The clock is read only for a server that has timed you out: this is
        // asked for every channel's permissions.)
        self.timeouts.get(&(gid, self.me_id()?)).copied().filter(|until| *until > chrono::Utc::now().timestamp())
    }

    /// Whether you may join a voice channel. Unknown data errs on yes.
    pub fn can_connect(&self, ch: &Channel) -> bool {
        self.channel_perms(ch).is_none_or(|p| p & permissions::CONNECT != 0)
    }

    /// Whether a voice channel has all the people it takes. Those who may
    /// move members get in anyway, as in Discord.
    pub fn voice_full(&self, ch: &Channel) -> bool {
        // (10000 is a Stage's "no limit".)
        (1..10_000).contains(&ch.user_limit)
            && self.voice.get(&ch.id).is_some_and(|u| u.len() >= ch.user_limit as usize)
            && !self.channel_perms(ch).is_some_and(|p| p & permissions::MOVE_MEMBERS != 0)
    }

    /// Whether Discord draws a padlock on the channel's icon: @everyone can't
    /// see it, or can't join it (a voice channel).
    pub fn draws_lock(&self, ch: &Channel) -> bool {
        self.is_private(ch) || channel_kind::is_voice(ch.kind) && !self.everyone_connects(ch)
    }

    /// Whether @everyone may join a voice channel.
    fn everyone_connects(&self, ch: &Channel) -> bool {
        let Some(gid) = ch.guild_id else { return true };
        let Some(role) = self.guilds.get(&gid).and_then(|g| g.guild.roles.iter().find(|r| r.id == gid)) else { return true };
        let mut perms = role.permission_bits();
        if perms & permissions::ADMINISTRATOR != 0 {
            return true;
        }
        if let Some(o) = ch.permission_overwrites.iter().find(|o| o.id == gid && !o.is_member()) {
            perms = perms & !o.deny_bits() | o.allow_bits();
        }
        perms & permissions::CONNECT != 0
    }

    /// Your server-wide permissions (all of them for the owner / admins).
    pub fn guild_perms(&self, gid: Id) -> u64 {
        let (Some(g), Some(me)) = (self.guilds.get(&gid), self.me_id()) else { return 0 };
        if g.guild.owner_id == Some(me) && self.viewed_roles(gid).is_none() {
            return u64::MAX;
        }
        let mine = self.perm_roles(gid);
        let perms = g
            .guild
            .roles
            .iter()
            .filter(|r| r.id == gid || mine.is_some_and(|m| m.contains(&r.id)))
            .fold(0, |p, r| p | r.permission_bits());
        let perms = if perms & permissions::ADMINISTRATOR != 0 { u64::MAX } else { perms };
        self.lurker_mask(gid, perms)
    }

    pub fn has_perm(&self, gid: Id, perm: u64) -> bool {
        self.guild_perms(gid) & perm != 0
    }

    /// Who gets the crown in the server's member list: the owner, unless a
    /// role with Administrator is shown separately (hoisted), whether or not
    /// anyone has it. That is Discord's rule.
    pub fn crowned_owner(&self, gid: Id) -> Option<Id> {
        let g = self.guilds.get(&gid)?;
        let hoisted_admin = g.guild.roles.iter().any(|r| r.hoist && r.permission_bits() & permissions::ADMINISTRATOR != 0);
        g.guild.owner_id.filter(|_| !hoisted_admin)
    }

    /// Where your highest role stands (roles below it are ones you can
    /// manage), or that of whom you view the server as.
    pub fn my_top_role(&self, gid: Id) -> RoleRank {
        match (self.viewed_roles(gid), self.guilds.get(&gid)) {
            (Some(viewed), Some(g)) => RoleRank::highest(&g.guild.roles, viewed),
            _ => self.own_top_role(gid),
        }
    }

    /// Where your own highest role stands, whoever you view the server as.
    pub fn own_top_role(&self, gid: Id) -> RoleRank {
        let Some(g) = self.guilds.get(&gid) else { return RoleRank::NONE };
        if g.guild.owner_id.is_some() && g.guild.owner_id == self.me_id() {
            return RoleRank::OWNER;
        }
        self.my_roles.get(&gid).map_or(RoleRank::NONE, |mine| RoleRank::highest(&g.guild.roles, mine))
    }

    /// Hidden from @everyone (Discord draws a lock on its #).
    pub fn is_private(&self, ch: &Channel) -> bool {
        let Some(g) = ch.guild_id else { return false };
        ch.permission_overwrites.iter().any(|o| o.id == g && !o.is_member() && o.deny_bits() & permissions::VIEW_CHANNEL != 0)
    }

    /// Whether you can see a channel. Unknown data errs on showing it.
    pub fn can_view(&self, ch: &Channel) -> bool {
        self.channel_perms(ch).map_or(true, |p| p & permissions::VIEW_CHANNEL != 0)
    }

    /// Bypass Slowmode in a channel (Administrator includes it). Unknown
    /// permissions: no, so the countdown shows.
    pub fn bypasses_slowmode(&self, ch: &Channel) -> bool {
        const BYPASS_SLOWMODE: u64 = 1 << 52;
        self.channel_perms(ch).is_some_and(|p| p & BYPASS_SLOWMODE != 0)
    }

    /// Whether you may post in a channel (DMs: yes). Unknown data errs on yes.
    pub fn can_send(&self, ch: &Channel) -> bool {
        const SEND_IN_THREADS: u64 = 1 << 38;
        let thread = channel_kind::is_thread(ch.kind);
        let need = if thread { SEND_IN_THREADS } else { permissions::SEND_MESSAGES };
        self.channel_perms(ch).is_none_or(|p| {
            p & need != 0 && (!thread || !ch.locked() || p & permissions::MANAGE_THREADS != 0)
        })
    }

    /// Whether `channel` is an archived thread you may reopen (a locked one
    /// only with Manage Threads).
    pub fn reopens(&self, channel: Id) -> bool {
        self.channels.get(&channel).filter(|c| channel_kind::is_thread(c.kind) && c.archived()).is_some_and(|c| {
            !c.locked() || self.channel_perms(c).is_some_and(|p| p & permissions::MANAGE_THREADS != 0)
        })
    }

    /// Whether you may add new reactions in a channel (Discord's
    /// `disableReactionCreates`, web module 707985): in DMs and group DMs
    /// (not Discord's own system DM) and where you have Add Reactions; never
    /// on media posts, nor in an archived thread you couldn't reopen (locked,
    /// or no Send Messages in Threads). Reacting with a reaction already on a
    /// message needs no permission. Unknown permissions err on yes.
    pub fn can_add_reactions(&self, ch: &Channel) -> bool {
        const SEND_IN_THREADS: u64 = 1 << 38;
        if ch.kind == channel_kind::MEDIA_THREAD {
            return false;
        }
        if ch.guild_id.is_none() {
            return !(ch.kind == channel_kind::DM && ch.recipients.first().is_some_and(|u| u.system));
        }
        let perms = self.channel_perms(ch);
        let has = |bit: u64| perms.is_none_or(|p| p & bit != 0);
        if channel_kind::is_thread(ch.kind) && ch.archived() && (ch.locked() || !has(SEND_IN_THREADS)) {
            return false;
        }
        has(permissions::ADD_REACTIONS)
    }

    /// Your permissions in a server channel, overwrites applied (Discord's
    /// algorithm: @everyone, roles, member). None for DMs or when RustCord doesn't
    /// know enough yet.
    pub fn channel_perms(&self, ch: &Channel) -> Option<u64> {
        let base = self.base_perms(ch.guild_id?)?;
        self.channel_perms_from(ch, base)
    }

    /// Whether you have `perm` (one of them, if several) in this channel. It
    /// counts what the channel itself gives and takes: a bot that lets people
    /// make a voice channel of their own gives them rights in that one only.
    /// What you may do in the whole server decides while RustCord doesn't
    /// know enough. Never in a DM.
    pub fn allowed_in(&self, channel: Id, perm: u64) -> bool {
        let Some(ch) = self.channels.get(&channel) else { return false };
        match self.channel_perms(ch) {
            Some(perms) => perms & perm != 0,
            None => ch.guild_id.is_some_and(|g| self.has_perm(g, perm)),
        }
    }

    /// [`channel_perms`] with the server-wide part ([`base_perms`]) given.
    pub fn channel_perms_from(&self, ch: &Channel, base: u64) -> Option<u64> {
        let perms = self.overwritten_perms(ch, base)?;
        Some(self.lurker_mask(ch.guild_id?, perms))
    }

    /// Your server-wide permissions before any channel overwrite (@everyone
    /// plus your roles), `u64::MAX` for the owner and administrators. None
    /// when RustCord doesn't know enough yet. The same for every channel of a
    /// server, so callers scanning many channels compute it once.
    pub fn base_perms(&self, gid: Id) -> Option<u64> {
        let (g, me) = (self.guilds.get(&gid)?, self.me_id()?);
        if g.guild.owner_id == Some(me) && self.viewed_roles(gid).is_none() {
            return Some(u64::MAX);
        }
        let my_roles = self.perm_roles(gid)?;
        let mut perms = 0;
        for r in &g.guild.roles {
            if r.id == gid || my_roles.contains(&r.id) {
                perms |= r.permission_bits();
            }
        }
        if perms & permissions::ADMINISTRATOR != 0 {
            return Some(self.lurker_mask(gid, u64::MAX));
        }
        Some(self.lurker_mask(gid, perms))
    }

    /// `base` with the channel's (or a thread's parent's) overwrites applied.
    fn overwritten_perms(&self, ch: &Channel, base: u64) -> Option<u64> {
        if base == u64::MAX {
            return Some(u64::MAX);
        }
        let gid = ch.guild_id?;
        let me = self.me_id()?;
        let my_roles = self.perm_roles(gid)?;
        // Threads follow their parent channel's overwrites.
        let ch = match ch.parent_id.filter(|_| channel_kind::is_thread(ch.kind)).and_then(|p| self.channels.get(&p)) {
            Some(parent) => parent,
            None => ch,
        };
        let mut perms = base;

        let ows = &ch.permission_overwrites;
        if ows.is_empty() {
            return Some(perms);
        }
        if let Some(o) = ows.iter().find(|o| o.id == gid && !o.is_member()) {
            perms &= !o.deny_bits();
            perms |= o.allow_bits();
        }
        let (mut allow, mut deny) = (0u64, 0u64);
        for o in ows.iter().filter(|o| !o.is_member() && o.id != gid && my_roles.contains(&o.id)) {
            allow |= o.allow_bits();
            deny |= o.deny_bits();
        }
        perms &= !deny;
        perms |= allow;
        // (Whom you view it as isn't you: your own overwrite doesn't count.)
        let own = self.viewed_roles(gid).is_none();
        if let Some(o) = ows.iter().find(|o| own && o.is_member() && o.id == me) {
            perms &= !o.deny_bits();
            perms |= o.allow_bits();
        }
        Some(perms)
    }

    // ---- lookups ----------------------------------------------------------

    /// Did you block this person, do you ignore them?
    pub fn shunned(&self, user: Id) -> (bool, bool) {
        self.relationships.get(&user).map_or((false, false), |r| (r.kind == 2, r.user_ignored))
    }

    /// The person a direct message is with, when they aren't your friend.
    pub fn dm_with_stranger(&self, channel: Id) -> Option<Id> {
        let dm = self.channels.get(&channel).filter(|c| c.kind == channel_kind::DM)?;
        let user = dm.recipients.first()?.id;
        self.relationships.get(&user).is_none_or(|r| r.kind != 1).then_some(user)
    }

    pub fn channel_name(&self, id: Id) -> String {
        self.channels.get(&id).map(|c| self.label(c)).unwrap_or_else(|| "unknown".into())
    }

    /// (A DM's people by their names as Streamer Mode leaves them, as in
    /// Discord's channel names.)
    pub fn channel_label(c: &Channel) -> String {
        Self::label_with(c, crate::streamer::name)
    }

    /// A channel's name as you see it: [`Self::channel_label`], with your
    /// friend nicknames in place of the names of the people in a DM or an
    /// unnamed group (Discord's channel name: the DM list, the chat header,
    /// "Message @…").
    pub fn label<'a>(&'a self, c: &'a Channel) -> String {
        Self::label_with(c, |u| discord::looks::name(u.id).or_else(|| self.friend_nickname(u.id)).map_or_else(|| crate::streamer::name(u), std::borrow::Cow::Borrowed))
    }

    fn label_with<'a>(c: &'a Channel, name: impl Fn(&'a User) -> std::borrow::Cow<'a, str>) -> String {
        if let Some(n) = c.name.as_deref().filter(|n| !n.is_empty()) {
            return n.to_string();
        }
        let names: Vec<std::borrow::Cow<str>> = c.recipients.iter().map(name).collect();
        if names.is_empty() {
            crate::i18n::tr("Unnamed").into()
        } else {
            names.join(", ")
        }
    }

    /// Your private name for someone (Discord's "Friend Nickname"), shown
    /// instead of theirs in DMs, group DMs and the Friends list.
    pub fn friend_nickname(&self, user: Id) -> Option<&str> {
        self.relationships.get(&user)?.nickname.as_deref().filter(|n| !n.is_empty())
    }

    /// A DM or group DM: where friend nicknames are used.
    pub fn is_dm_channel(&self, channel: Id) -> bool {
        self.channels.get(&channel).is_some_and(|c| matches!(c.kind, channel_kind::DM | channel_kind::GROUP_DM))
    }

    /// Someone's nickname where they're seen (Discord's
    /// NicknameUtils.getNickname): their server nickname in `guild`, else,
    /// in a DM or group DM, your friend nickname for them. A name you gave
    /// them with Customise Look goes before both.
    pub fn nick_in(&self, guild: Option<Id>, channel: Option<Id>, user: Id) -> Option<String> {
        if let Some(own) = discord::looks::name(user) {
            return Some(own.to_owned());
        }
        if let Some(g) = guild {
            return self.members.get(&(g, user)).and_then(|m| m.nick.clone()).filter(|n| !n.is_empty());
        }
        channel.filter(|c| self.is_dm_channel(*c)).and_then(|_| self.friend_nickname(user)).map(String::from)
    }

    /// [`Self::nick_in`], else their display name (NicknameUtils.getName:
    /// cut short by Streamer Mode when it's only their username).
    pub fn name_in(&self, guild: Option<Id>, channel: Option<Id>, user: &User) -> String {
        self.nick_in(guild, channel, user.id).unwrap_or_else(|| crate::streamer::name(user).into_owned())
    }

    pub fn role_name(&self, guild: Option<Id>, role: Id) -> Option<String> {
        let g = self.guilds.get(&guild?)?;
        g.guild.roles.iter().find(|r| r.id == role).map(|r| r.name.clone())
    }

    /// Visible channel rows for a guild's sidebar, in Discord's order.
    ///
    /// Callers that only read the rows can use [`Self::channel_rows_shared`].
    pub fn channel_rows(&self, gid: Id) -> Vec<ChannelRow> {
        self.channel_rows_shared(gid).to_vec()
    }

    /// [`Self::channel_rows`] as a shared slice, no copy of the rows.
    pub fn channel_rows_shared(&self, gid: Id) -> Rc<[ChannelRow]> {
        let version = self.version;
        let all_voice = self.all_voice.contains(&gid);
        if let Some(list) = self.channel_rows_memo.borrow_mut().get_mut(&gid).filter(|l| l.all_voice == all_voice) {
            if version != 0 && list.version == version {
                return list.rows.clone();
            }
            // Compare borrowed names and unsorted inputs directly. A cache
            // hit needs no allocation, sorting, or per-channel string hash.
            let previous = list.inputs.iter().map(|c| (c.shape, std::borrow::Cow::Borrowed(c.name.as_ref())));
            if self.channel_inputs(gid).eq(previous) {
                list.version = version;
                return list.rows.clone();
            }
        }
        let inputs: Vec<_> = self.channel_inputs(gid).map(|(shape, name)| CachedChannel { shape, name: name.into() }).collect();
        let rows: Rc<[ChannelRow]> = Self::build_channel_rows(&inputs, all_voice).into();
        self.channel_rows_memo.borrow_mut().insert(gid, ChannelList { version, all_voice, inputs, rows: rows.clone() });
        rows
    }

    /// What `find` finds out, or found when last asked, if nothing has
    /// changed since (see [`Self::version`]).
    fn kept<T: Clone>(&self, memo: &Memo<T>, find: impl FnOnce() -> T) -> T {
        if self.version == 0 {
            return find();
        }
        if let Some((_, kept)) = memo.borrow().as_ref().filter(|(version, _)| *version == self.version) {
            return kept.clone();
        }
        let found = find();
        *memo.borrow_mut() = Some((self.version, found.clone()));
        found
    }

    // Use the same label in the cache key and the row. An unnamed channel's
    // fallback follows language and Streamer Mode. Discord blanks the names
    // of obfuscated channels that ShowHiddenChannels puts back in the list.
    fn sidebar_label(c: &Channel) -> std::borrow::Cow<'_, str> {
        if let Some(name) = c.name.as_deref().filter(|n| !n.is_empty()) {
            return name.into();
        }
        if c.flags & Channel::FLAG_OBFUSCATED != 0 && channel_kind::is_listed(c.kind) {
            return if c.kind == channel_kind::GUILD_CATEGORY { "Hidden category" } else { "Hidden channel" }.into();
        }
        Self::channel_label(c).into()
    }

    /// "Show All Channels" off in a Community server: your channel list holds
    /// only the channels and categories you picked. (A server that is no
    /// Community has no such choice, whatever is left of one: as in Discord,
    /// all its channels show.)
    pub fn picks_channels(&self, gid: Id) -> bool {
        self.guild_notify.get(&gid).is_some_and(|n| n.flags & GuildNotify::OPT_IN_CHANNELS_ON != 0)
            && self.guilds.get(&gid).is_some_and(|g| g.guild.has_feature("COMMUNITY"))
    }

    /// With "Show All Channels" off: did you pick this channel, or its category?
    pub fn channel_picked(&self, c: &Channel) -> bool {
        let picked = |id: Id| self.channel_flags.get(&id).is_some_and(|f| f & GuildNotify::CHANNEL_OPT_IN != 0);
        picked(c.id) || c.parent_id.is_some_and(picked)
    }

    /// Read less than three days ago (and since its server's suggestions
    /// were last cleared), by the last message read.
    fn read_lately(&self, gid: Id, ch: Id) -> bool {
        const DAYS: u64 = 3 * 24 * 60 * 60 * 1000;
        let Some(read) = self.read_states.get(&ch).and_then(|r| r.last_read).map(Id::timestamp_ms) else { return false };
        let now = chrono::Utc::now().timestamp_millis() as u64;
        read + DAYS > now && read > self.suggested_cleared.get(&gid).copied().unwrap_or(0) && self.channels.get(&ch).is_some_and(|c| c.last_message_id.is_some())
    }

    /// A server's new channels among those you didn't pick, newest first: not
    /// a week old, younger than your membership, never opened.
    fn new_channels(&self, gid: Id) -> Vec<Id> {
        const WEEK: u64 = 7 * 24 * 60 * 60 * 1000;
        let Some(joined) = self.my_member.get(&gid).map(|m| m.joined_ms.max(0) as u64).filter(|j| *j > 0) else { return Vec::new() };
        let now = chrono::Utc::now().timestamp_millis() as u64;
        let since = joined.max(now.saturating_sub(WEEK)).max(self.suggested_cleared.get(&gid).copied().unwrap_or(0));
        let mut new: Vec<Id> = self
            .guild_channel_ids(gid)
            .filter(|id| id.timestamp_ms() > since && self.read_states.get(id).is_none_or(|r| r.last_read.is_none()))
            .filter(|id| self.channels.get(id).is_some_and(|c| channel_kind::is_listed(c.kind) && c.kind != channel_kind::GUILD_CATEGORY && !self.channel_picked(c)))
            .collect();
        new.sort_unstable_by_key(|id| std::cmp::Reverse(*id));
        new
    }

    /// A thread its server's channel list shows: one you're in that isn't archived.
    fn thread_listed(&self, t: &Channel) -> bool {
        !t.archived() && self.joined_threads.contains(&t.id) && t.parent_id.is_some_and(|p| self.channels.contains_key(&p))
    }

    /// Filter before comparing. Permission changes matter when they change
    /// which channels are visible or whether an empty category is shown.
    ///
    /// Which channels show, and where, follows Discord's own rules (its
    /// channel list module, read on 2026-12-27). The channel that is open, the
    /// one you're in a call in, one that mentions you and one with news in a
    /// thread you joined always show. "Hide Muted Channels" hides those muted
    /// themselves: a muted category stays, with its channels.
    fn channel_inputs(&self, gid: Id) -> impl Iterator<Item = (RowShape, std::borrow::Cow<'_, str>)> {
        let hide_muted = self.hide_muted.contains(&gid);
        let opt_in = self.picks_channels(gid);
        let all_voice = self.all_voice.contains(&gid);
        let open = self.open_channel;
        let open_parent = open.and_then(|id| self.channels.get(&id)).filter(|c| channel_kind::is_thread(c.kind)).and_then(|c| c.parent_id);
        let me = self.me.as_ref().map(|m| m.id);
        let in_use = move |c: &Channel| self.voice.get(&c.id).is_some_and(|users| !users.is_empty());
        let in_call = move |c: &Channel| me.is_some_and(|me| self.voice.get(&c.id).is_some_and(|users| users.contains(&me)));
        // Channels with something new in a thread you joined: whether it's a
        // mention. (Only these servers' lists ask.)
        let mut thread_news: HashMap<Id, bool> = HashMap::new();
        if hide_muted || opt_in {
            for t in self.joined_threads.iter().filter_map(|id| self.channels.get(id)).filter(|t| t.guild_id == Some(gid) && !t.archived()) {
                let (Some(parent), mentioned) = (t.parent_id, self.mentions(t.id) > 0) else { continue };
                if mentioned || self.is_unread(t.id) || (opt_in && self.read_lately(gid, t.id)) {
                    *thread_news.entry(parent).or_default() |= mentioned;
                }
            }
        }
        let new = if opt_in { self.new_channels(gid) } else { Vec::new() };
        // Should a channel you didn't pick be suggested, and always?
        let suggested = {
            let thread_news = thread_news.clone();
            move |c: &Channel| {
                let thread = thread_news.get(&c.id).copied();
                if Some(c.id) == open || Some(c.id) == open_parent || self.mentions(c.id) > 0 || thread == Some(true) {
                    return Some(true);
                }
                if thread.is_some() {
                    return Some(false);
                }
                if self.muted_itself(c.id) || c.parent_id.is_some_and(|p| self.muted_itself(p)) {
                    return None;
                }
                let nth = new.iter().position(|id| *id == c.id);
                (nth.is_some_and(|n| n < 2) || self.read_lately(gid, c.id)).then_some(nth.is_some() && new.len() <= 2)
            }
        };
        let base = self.base_perms(gid);
        let channels = self.guild_channel_ids(gid).filter_map(move |id| {
            let c = self.channels.get(&id)?;
            let category = c.kind == channel_kind::GUILD_CATEGORY;
            if !channel_kind::is_listed(c.kind) || (!self.show_hidden && c.flags & Channel::FLAG_OBFUSCATED != 0) {
                return None;
            }
            let picked = !opt_in || self.channel_picked(c);
            let place = if category {
                Place::Own
            } else if self.is_pinned_channel(id) {
                Place::Pinned
            } else if picked {
                Place::Own
            } else if channel_kind::is_voice(c.kind) && (all_voice || in_use(c)) {
                Place::Voice { shown: true }
            } else if let Some(must) = suggested(c) {
                Place::Suggested { must }
            } else if channel_kind::is_voice(c.kind) {
                Place::Voice { shown: false }
            } else {
                return None;
            };
            if hide_muted && !category && place == Place::Own && self.muted_itself(id)
                && !(Some(id) == open || Some(id) == open_parent || self.mentions(id) > 0 || in_call(c) || thread_news.contains_key(&id))
            {
                return None;
            }
            let perms = if !category && c.permission_overwrites.is_empty() && c.guild_id == Some(gid) {
                base
            } else {
                base.and_then(|b| self.channel_perms_from(c, b))
            };
            // (Someone may be in a call they were let into and may not see.)
            if !category && !self.show_hidden && !in_call(c) && perms.is_some_and(|p| p & permissions::VIEW_CHANNEL == 0) {
                return None;
            }
            let manage = permissions::VIEW_CHANNEL | permissions::MANAGE_CHANNELS;
            let shape = RowShape {
                id, kind: c.kind, parent: c.parent_id, position: c.position, place,
                show_empty: category && picked && perms.is_some_and(|p| p & manage == manage),
                thread_order: None,
            };
            Some((shape, Self::sidebar_label(c)))
        });
        let threads = self.joined_threads.iter().filter_map(move |id| {
            let t = self.channels.get(id)?;
            if t.guild_id != Some(gid) || !self.thread_listed(t) {
                return None;
            }
            // (Muted ones go with "Hide Muted Channels" too.)
            if hide_muted && self.thread_muted(t.id) && self.mentions(t.id) == 0 && Some(t.id) != open && t.parent_id != open {
                return None;
            }
            let shape = RowShape {
                id: t.id, kind: t.kind, parent: t.parent_id, position: 0, place: Place::Own, show_empty: false,
                thread_order: Some(t.last_message_id.unwrap_or(t.id)),
            };
            Some((shape, Self::sidebar_label(t)))
        });
        channels.chain(threads)
    }

    fn build_channel_rows(inputs: &[CachedChannel], all_voice: bool) -> Vec<ChannelRow> {
        let (mut pins, mut top, mut cats) = (Vec::new(), Vec::new(), Vec::new());
        let (mut suggested, mut voice, mut voice_left) = (Vec::new(), Vec::new(), false);
        let mut children: HashMap<Id, Vec<&CachedChannel>> = HashMap::new();
        let mut threads: HashMap<Id, Vec<&CachedChannel>> = HashMap::new();
        for c in inputs {
            let s = c.shape;
            if s.thread_order.is_some() {
                if let Some(parent) = s.parent {
                    threads.entry(parent).or_default().push(c);
                }
            } else if s.kind == channel_kind::GUILD_CATEGORY {
                cats.push(c);
            } else {
                match (s.place, s.parent) {
                    (Place::Pinned, _) => pins.push(c),
                    (Place::Suggested { .. }, _) => suggested.push(c),
                    (Place::Voice { shown }, _) => {
                        voice_left = true;
                        if shown {
                            voice.push(c);
                        }
                    }
                    (Place::Own, Some(parent)) => children.entry(parent).or_default().push(c),
                    (Place::Own, None) => top.push(c),
                }
            }
        }
        // Five suggestions at most, by their place in the server, besides
        // those that always show.
        suggested.sort_by_key(|c| (c.shape.position, c.shape.id));
        let mut nth = 0;
        suggested.retain(|c| {
            nth += 1;
            nth <= 5 || matches!(c.shape.place, Place::Suggested { must: true })
        });
        for list in threads.values_mut() {
            list.sort_by_key(|t| std::cmp::Reverse(t.shape.thread_order));
        }
        // In a category that isn't listed (deleted, or one Discord doesn't let
        // you see): with those in none, as in Discord.
        let listed: HashSet<Id> = cats.iter().map(|c| c.shape.id).collect();
        let astray: Vec<Id> = children.keys().copied().filter(|id| !listed.contains(id)).collect();
        for id in astray {
            top.extend(children.remove(&id).into_iter().flatten());
        }
        let mut rows = Vec::with_capacity(inputs.len());
        let append = |rows: &mut Vec<ChannelRow>, mut group: Vec<&CachedChannel>| {
            group.sort_by_key(|c| (channel_kind::is_voice(c.shape.kind), c.shape.position, c.shape.id));
            for c in group {
                let RowShape { id, kind, parent, place, .. } = c.shape;
                // Only what is in its category folds with it.
                let own = place == Place::Own;
                let parent = parent.filter(|_| own);
                rows.push(ChannelRow::Channel { id, name: c.name.clone(), kind, parent, own });
                if let Some(list) = threads.get(&id) {
                    rows.extend(list.iter().map(|t| ChannelRow::Thread { id: t.shape.id, name: t.name.clone(), category: parent }));
                }
            }
        };
        if !pins.is_empty() {
            rows.push(ChannelRow::Pinned);
            append(&mut rows, pins);
        }
        if !suggested.is_empty() {
            rows.push(ChannelRow::Suggested);
            append(&mut rows, suggested);
        }
        append(&mut rows, top);
        cats.sort_by_key(|c| (c.shape.position, c.shape.id));
        // The voice channels you didn't pick, in their categories' order.
        let mut voice_groups: Vec<(Option<&CachedChannel>, Vec<&CachedChannel>)> = Vec::new();
        if voice_left {
            for cat in std::iter::once(None).chain(cats.iter().copied().map(Some)) {
                let group: Vec<_> = voice.iter().copied().filter(|c| match (c.shape.parent, cat) {
                    (Some(parent), Some(cat)) => parent == cat.shape.id,
                    // (A category that isn't there any more counts as none.)
                    (parent, None) => !parent.is_some_and(|p| cats.iter().any(|c| c.shape.id == p)),
                    (None, Some(_)) => false,
                }).collect();
                if !group.is_empty() {
                    voice_groups.push((cat, group));
                }
            }
        }
        for cat in cats {
            let id = cat.shape.id;
            let group = children.remove(&id).unwrap_or_default();
            if !group.is_empty() || cat.shape.show_empty {
                rows.push(ChannelRow::Category { id, name: cat.name.clone() });
                append(&mut rows, group);
            }
        }
        if voice_left {
            // (While none of them is in use there's only the button.)
            if let Some((cat, _)) = voice_groups.first() {
                rows.push(ChannelRow::VoicePart { all: all_voice, bare: cat.is_none() });
            }
            for (cat, group) in voice_groups {
                if let Some(cat) = cat.filter(|_| all_voice) {
                    rows.push(ChannelRow::VoiceCategory { id: cat.shape.id, name: cat.name.clone() });
                }
                append(&mut rows, group);
            }
            rows.push(ChannelRow::VoiceButton { all: all_voice });
        }
        rows
    }

    /// A server channel pinned to the top of its channel list (the
    /// FAVORITED flag on its notification override, as Discord stores it).
    pub fn is_pinned_channel(&self, id: Id) -> bool {
        self.channel_flags.get(&id).is_some_and(|f| f & DM_PINNED != 0)
    }

    /// DMs and group DMs, most recently active first. Kept while nothing
    /// changes (see [`Self::version`]): the rail, the DM list and its pinned
    /// group each ask in every frame, and it goes through every channel of
    /// every server.
    pub fn dm_list(&self) -> Rc<[Id]> {
        self.kept(&self.dm_memo, || self.dm_list_now().into())
    }

    /// Message requests, spam left out. (Kept, as [`Self::dm_list`] is.)
    pub fn message_requests(&self) -> usize {
        self.kept(&self.requests_memo, || self.channels.private().filter(|c| c.is_message_request && !c.is_spam).count())
    }

    /// The server list's rows: folders from settings-proto if RustCord has
    /// them, else READY's order. (Kept, as [`Self::dm_list`] is.)
    pub fn rail_rows(&self) -> Rc<[RailRow]> {
        self.kept(&self.rail_memo, || {
            let folders: Vec<RailRow> = self
                .folders
                .iter()
                .map(|f| (f.id, f.name.clone(), f.color, f.guild_ids.iter().copied().filter(|g| self.guilds.contains_key(g)).collect::<Vec<Id>>()))
                .filter(|l| !l.3.is_empty())
                .collect();
            let placed: HashSet<Id> = folders.iter().flat_map(|l| l.3.iter().copied()).collect();
            // Newly joined servers (not in any folder yet) go on top, like Discord.
            let loose = self.guild_order.iter().copied().filter(|g| !placed.contains(g)).map(|g| (None, None, None, vec![g]));
            loose.chain(folders).collect()
        })
    }

    fn dm_list_now(&self) -> Vec<Id> {
        let mut dms: Vec<&Channel> = self
            .channels
            .private()
            .filter(|c| c.guild_id.is_none() && !c.is_message_request && matches!(c.kind, channel_kind::DM | channel_kind::GROUP_DM))
            .collect();
        dms.sort_by_key(|c| std::cmp::Reverse(c.last_message_id.unwrap_or(c.id)));
        dms.into_iter().map(|c| c.id).collect()
    }

    /// Favourites you can still open (the Favourites server): server
    /// channels you can see, DMs and group DMs, and Favorites categories.
    pub fn favorite_channels(&self) -> Vec<&discord::settings_proto::Favorite> {
        self.favorites
            .channels
            .iter()
            .filter(|f| f.category || self.channels.get(&f.id).is_some_and(|c| c.guild_id.is_none() || self.can_view(c)))
            .collect()
    }

    /// A channel or DM in Favorites (not a Favorites category).
    pub fn is_favorite(&self, id: Id) -> bool {
        self.favorites.channels.iter().any(|f| f.id == id && !f.category)
    }

    /// Discord's rule: shown when turned on, else while there are any.
    pub fn has_favorites_server(&self) -> bool {
        self.favorites.guild_visible.unwrap_or(!self.favorites.channels.is_empty())
    }

    /// The channel an invite from `wanted` is for: that one (its channel, for
    /// a thread), or the first in the list you may invite people to when you
    /// may not there. Discord refuses invites to threads, and to channels
    /// where you have no Create Invite.
    pub fn invitable(&self, wanted: Id) -> Id {
        let Some(c) = self.channels.get(&wanted) else { return wanted };
        let Some(guild) = c.guild_id else { return wanted };
        let home = Some(c).filter(|c| channel_kind::is_thread(c.kind)).and_then(|c| self.channels.get(&c.parent_id?)).unwrap_or(c);
        let need = permissions::VIEW_CHANNEL | permissions::CREATE_INSTANT_INVITE;
        let may = |c: &Channel| self.channel_perms(c).is_none_or(|p| p & need == need);
        if may(home) {
            return home.id;
        }
        let first = self.channel_rows(guild).into_iter().find_map(|r| match r {
            ChannelRow::Channel { id, .. } => self.channels.get(&id).filter(|c| !channel_kind::is_thread(c.kind) && may(c)).map(|c| c.id),
            _ => None,
        });
        first.unwrap_or(home.id)
    }

    pub fn first_text_channel(&self, guild: Option<Id>) -> Option<Id> {
        if guild == Some(crate::app::FAVORITES) {
            return self
                .favorite_channels()
                .into_iter()
                .find(|f| !f.category && self.channels.get(&f.id).is_some_and(|c| channel_kind::is_text(c.kind)))
                .map(|f| f.id);
        }
        match guild {
            None => self.dm_list().first().copied(),
            // (Not one that is only pinned or suggested, if there's another.)
            Some(g) => {
                let rows = self.channel_rows_shared(g);
                let first = |any: bool| {
                    rows.iter().find_map(|r| match r {
                        ChannelRow::Channel { id, kind, own, .. } if (any || *own) && channel_kind::is_text(*kind) && self.can_open_unasked(*id) => Some(*id),
                        _ => None,
                    })
                };
                first(false).or_else(|| first(true))
            }
        }
    }

    // ---- read states ------------------------------------------------------

    /// New messages since you last read the channel?
    pub fn is_unread(&self, ch: Id) -> bool {
        let Some(c) = self.channels.get(&ch) else { return false };
        // (Permissions only matter for a channel without a read state.)
        let base = if self.read_states.contains_key(&ch) { None } else { c.guild_id.and_then(|g| self.base_perms(g)) };
        self.is_unread_with(c, base)
    }

    /// [`Self::row_unread_with`] for one channel.
    pub fn row_unread(&self, ch: Id) -> bool {
        self.channels.get(&ch).is_some_and(|c| self.row_unread_with(c, c.guild_id.and_then(|g| self.base_perms(g))))
    }

    /// [`is_unread`] with the server's [`base_perms`] already known.
    pub(crate) fn is_unread_with(&self, c: &Channel, base: Option<u64>) -> bool {
        self.has_news(c, base) && !self.channel_muted(c.id) && self.news_count(c)
    }

    /// Does the channel's row in the list show it as unread? As on Discord a
    /// muted category only dims its own name: the channels in it keep theirs.
    pub(crate) fn row_unread_with(&self, c: &Channel, base: Option<u64>) -> bool {
        self.has_news(c, base) && !self.row_muted(c.id) && self.news_count(c)
    }

    /// Does the channel's row look muted: it is muted itself, or (a thread)
    /// its channel is?
    pub fn row_muted(&self, id: Id) -> bool {
        self.muted_itself(id)
            || self.channels.get(&id).filter(|c| channel_kind::is_thread(c.kind)).and_then(|c| c.parent_id).is_some_and(|p| self.muted_itself(p))
    }

    /// Messages you haven't read, muted or not.
    pub(crate) fn has_news(&self, c: &Channel, base: Option<u64>) -> bool {
        // (A forum's is its newest post.)
        let Some(last) = c.last_message_id else { return false };
        let forum = channel_kind::is_forum(c.kind);
        if !channel_kind::is_text(c.kind) && !forum {
            return false;
        }
        // A thread you never joined isn't yours to read, nor is one archived:
        // as in Discord, it doesn't light up its server (the list doesn't
        // even show it).
        if channel_kind::is_thread(c.kind) && !self.thread_listed(c) {
            return false;
        }
        match self.read_states.get(&c.id) {
            Some(rs) => rs.last_read.is_none_or(|r| last > r),
            // No read state at all: Discord treats DMs as read, guild channels
            // as unread (when you can see them; unknown data errs on showing).
            None => {
                c.guild_id.is_some_and(|g| !forum || last > self.joined_at(g))
                    && match base {
                        Some(b) => self.channel_perms_from(c, b).map_or(true, |p| p & permissions::VIEW_CHANNEL != 0),
                        None => true,
                    }
            }
        }
    }

    /// The newest message there can have been in a server when you joined it.
    fn joined_at(&self, guild: Id) -> Id {
        Id::from_timestamp_ms(self.my_member.get(&guild).map_or(0, |m| m.joined_ms.max(0) as u64))
    }

    /// The person opened `channel`. In a forum, what they hadn't seen by then
    /// stays new until they leave it, although looking at it reads it.
    pub fn channel_opened(&mut self, channel: Option<Id>) {
        self.open_channel = channel;
        self.forum_fresh = true;
        self.forum_seen = channel.and_then(|id| self.channels.get(&id)).filter(|c| channel_kind::is_forum(c.kind)).and_then(|c| {
            let read = self.read_states.get(&c.id).and_then(|r| r.last_read);
            Some((c.id, read.or_else(|| c.guild_id.map(|g| self.joined_at(g)))?))
        });
    }

    /// A forum post with messages you haven't read. One you never opened has,
    /// as on Discord; a closed one never does.
    pub fn post_unread(&self, post: &Channel) -> bool {
        !post.archived() && post.last_message_id.is_some_and(|last| self.read_states.get(&post.id).and_then(|r| r.last_read).is_none_or(|r| last > r))
    }

    /// You have opened the post `id` before. (A mention in it alone makes a
    /// read state too.)
    fn post_opened(&self, id: Id) -> bool {
        self.read_states.get(&id).is_some_and(|r| r.last_read.is_some())
    }

    /// A post made since you last looked at its forum that you haven't
    /// opened: Discord's "NEW".
    pub fn post_is_new(&self, post: &Channel) -> bool {
        let Some(forum) = post.parent_id.filter(|_| !post.archived() && !self.post_opened(post.id)) else { return false };
        let joined = post.guild_id.map_or(Id(0), |g| self.joined_at(g));
        let seen = match self.forum_seen {
            Some((open, seen)) if open == forum => seen,
            _ => self.read_states.get(&forum).and_then(|r| r.last_read).unwrap_or(joined),
        };
        post.id > seen.max(joined)
    }

    /// What the row of `forum` says beside its name.
    pub fn forum_news(&self, forum: &Channel) -> ForumNews {
        let Some(guild) = forum.guild_id.filter(|_| channel_kind::is_forum(forum.kind)) else { return ForumNews::default() };
        // (Drawn every frame, and a server can have a thousand posts.)
        let mut memo = self.forum_memo.borrow_mut();
        if memo.0 != self.version || self.version == 0 {
            *memo = (self.version, HashMap::new());
        }
        memo.1.entry(guild).or_insert_with(|| self.count_forum_news(guild)).get(&forum.id).copied().unwrap_or_default()
    }

    /// The forums of a server with something new in them.
    fn count_forum_news(&self, guild: Id) -> HashMap<Id, ForumNews> {
        let mut found: HashMap<Id, ForumNews> = HashMap::new();
        for post in self.guild_channel_ids(guild).filter_map(|id| self.channels.get(&id)).filter(|c| channel_kind::is_thread(c.kind)) {
            let Some(forum) = post.parent_id.filter(|p| self.channels.get(p).is_some_and(|p| channel_kind::is_forum(p.kind))) else { continue };
            let joined = self.joined_threads.contains(&post.id);
            // (Posts with news count once the forum was read at all, a muted
            // one you're in doesn't.)
            let since = self.read_states.get(&forum).and_then(|r| r.last_read);
            let active = since.is_some_and(|s| post.last_message_id > Some(s)) && self.post_unread(post) && !(joined && self.muted_itself(post.id));
            let new = !joined && self.post_is_new(post);
            if active || new {
                let news = found.entry(forum).or_default();
                news.active += u32::from(active);
                news.new += u32::from(new);
            }
        }
        found
    }

    /// In a server where you pick your channels, Discord counts as unread
    /// only what is less than a week old, in a channel you picked, read
    /// lately or are mentioned in.
    fn news_count(&self, c: &Channel) -> bool {
        const WEEK: u64 = 7 * 24 * 60 * 60 * 1000;
        let Some(gid) = c.guild_id.filter(|g| self.picks_channels(*g)) else { return true };
        let recent = c.last_message_id.is_some_and(|m| m.timestamp_ms() + WEEK > chrono::Utc::now().timestamp_millis() as u64);
        let place = c.parent_id.filter(|_| channel_kind::is_thread(c.kind)).and_then(|p| self.channels.get(&p)).unwrap_or(c);
        recent && (self.channel_picked(place) || self.mentions(c.id) > 0 || self.read_lately(gid, c.id))
    }

    /// Something was pinned in the channel since you last looked at its pins
    /// (Discord's `hasUnreadPins`).
    pub fn new_pins(&self, ch: Id) -> bool {
        let Some(c) = self.channels.get(&ch) else { return false };
        let yours = !channel_kind::is_thread(c.kind) || self.joined_threads.contains(&c.id) && !c.archived();
        yours && c.last_pin > self.read_states.get(&ch).map_or(0, |r| r.pins_seen) && self.news_count(c)
    }

    /// CHANNEL_PINS_UPDATE: something was pinned or unpinned in the channel;
    /// `at` is its newest pin's time.
    pub fn pins_changed(&mut self, ch: Id, at: &Value) {
        if let Some(c) = self.channels.get_mut(&ch) {
            c.last_pin = moment_ms(at);
        }
    }

    /// You've looked at the channel's pins, here or elsewhere
    /// (CHANNEL_PINS_ACK, which names the newest one's time).
    pub fn pins_seen(&mut self, ch: Id, at: &Value) {
        let newest = self.channels.get(&ch).map_or(0, |c| c.last_pin);
        let seen = Some(moment_ms(at)).filter(|t| *t > 0).unwrap_or(newest);
        self.read_states.entry(ch).or_default().pins_seen = seen;
    }

    pub fn mentions(&self, ch: Id) -> u32 {
        self.read_states.get(&ch).map_or(0, |r| r.mentions)
    }

    fn guild_channel_ids(&self, gid: Id) -> impl Iterator<Item = Id> + '_ {
        self.guilds.get(&gid).into_iter().flat_map(|g| g.channels.iter().copied())
    }

    /// The folder a server is in, if any.
    pub fn folder_of(&self, guild: Id) -> Option<u64> {
        self.folders.iter().find(|f| f.guild_ids.contains(&guild)).and_then(|f| f.id)
    }

    /// Drawn for every server every frame: the result is kept while nothing
    /// changes (see [`Self::version`]), so a server with many channels isn't
    /// scanned for every call.
    pub fn guild_unread(&self, gid: Id) -> bool {
        !self.guild_muted(gid) && self.guild_has_unread(gid)
    }

    /// Any unread channel in the server, muted server or not: what its "Mark
    /// as Read" clears (the channel list shows them even when it's muted).
    pub fn guild_has_unread(&self, gid: Id) -> bool {
        if self.version != 0 {
            let mut memo = self.unread_memo.borrow_mut();
            if memo.0 != self.version {
                memo.0 = self.version;
                memo.1.clear();
            } else if let Some(&has) = memo.1.get(&gid) {
                return has;
            }
        }
        let base = self.base_perms(gid);
        let has = self.guild_channel_ids(gid).any(|c| self.channels.get(&c).is_some_and(|c| self.is_unread_with(c, base)));
        if self.version != 0 {
            self.unread_memo.borrow_mut().1.insert(gid, has);
        }
        has
    }

    /// The servers Rencord's Read All marks as read: every one with something
    /// unread or a mention, muted or not, as Vencord's ReadAllNotificationsButton
    /// does (it acks every server's unread channels).
    pub fn guilds_to_read(&self) -> Vec<Id> {
        self.guilds.keys().copied().filter(|&g| self.guild_has_unread(g) || self.guild_mentions(g) > 0).collect()
    }

    /// The server's red number, counted as Discord counts it
    /// ([`Self::countable_mentions`]).
    pub fn guild_mentions(&self, gid: Id) -> u32 {
        let base = self.base_perms(gid);
        self.guild_channel_ids(gid).filter_map(|c| self.channels.get(&c)).map(|c| self.countable_mentions(c, base)).sum()
    }

    /// Your mentions in every server and DM: the taskbar badge's number, as
    /// Discord totals it. A channel RustCord doesn't know doesn't count.
    pub fn badge_mentions(&self) -> u32 {
        let mut bases: HashMap<Id, Option<u64>> = HashMap::new();
        self.read_states
            .iter()
            .filter(|(_, r)| r.mentions > 0)
            .filter_map(|(id, _)| self.channels.get(id))
            .map(|c| {
                let base = c.guild_id.and_then(|g| *bases.entry(g).or_insert_with(|| self.base_perms(g)));
                self.countable_mentions(c, base)
            })
            .sum()
    }

    /// A channel's mentions as Discord's red numbers count them (web's
    /// GuildReadStateStore): none from a server's resource channel, or from a
    /// server channel you can't open (View Channel, and Connect for a voice
    /// channel), nor from a thread you aren't in or an archived one. Muting a
    /// channel or server, and "Show All Channels", leave out only channels
    /// without mentions, so neither hides any here. What counts has a row in
    /// its server's list, so that you can find it.
    /// (`base`: the server-wide permissions, from `base_perms`.)
    fn countable_mentions(&self, c: &Channel, base: Option<u64>) -> u32 {
        const GUILD_RESOURCE_CHANNEL: u32 = 1 << 7;
        let n = self.mentions(c.id);
        if n == 0 || c.flags & GUILD_RESOURCE_CHANNEL != 0 {
            return 0;
        }
        if c.guild_id.is_none() {
            return n;
        }
        let listed = if channel_kind::is_thread(c.kind) { self.thread_listed(c) } else { channel_kind::is_listed(c.kind) && c.flags & Channel::FLAG_OBFUSCATED == 0 };
        if !listed {
            return 0;
        }
        let needed = if channel_kind::is_voice(c.kind) { permissions::VIEW_CHANNEL | permissions::CONNECT } else { permissions::VIEW_CHANNEL };
        let allowed = base.and_then(|b| self.channel_perms_from(c, b)).is_none_or(|p| p & needed == needed);
        if allowed {
            n
        } else {
            0
        }
    }

    /// Each server's red number for the rail (drawn every frame), counted as
    /// [`Self::guild_mentions`] counts it, but from the few channels that have
    /// mentions rather than by looking up each of every server's channels
    /// (thousands of lookups on a big account). Counts what a server lists
    /// among its channels, like `guild_channel_ids`. (Kept, as
    /// [`Self::dm_list`] is.)
    pub fn mentions_by_guild(&self) -> Rc<HashMap<Id, u32>> {
        self.kept(&self.mentions_memo, || self.mentions_by_guild_now().into())
    }

    fn mentions_by_guild_now(&self) -> HashMap<Id, u32> {
        let mut out = HashMap::new();
        let mut bases: HashMap<Id, Option<u64>> = HashMap::new();
        for (ch, _) in self.read_states.iter().filter(|(_, rs)| rs.mentions > 0) {
            let Some(c) = self.channels.get(ch) else { continue };
            let Some(gid) = c.guild_id else { continue };
            if !self.guilds.get(&gid).is_some_and(|g| g.channels.contains(ch)) {
                continue;
            }
            let base = *bases.entry(gid).or_insert_with(|| self.base_perms(gid));
            let n = self.countable_mentions(c, base);
            if n > 0 {
                *out.entry(gid).or_default() += n;
            }
        }
        out
    }

    /// CHANNEL_INFO (the answer to op 43): every voice channel's status and
    /// call start time in one server, replacing what was known there.
    pub fn channel_info(&mut self, d: &Value) {
        let Some(g) = Id::from_value(&d["guild_id"]) else { return };
        let (mut status, mut started) = (HashMap::new(), HashMap::new());
        for c in d["channels"].as_array().into_iter().flatten() {
            let Some(id) = Id::from_value(&c["id"]) else { continue };
            if let Some(text) = c["status"].as_str().filter(|s| !s.is_empty()) {
                status.insert(id, (text.to_string(), plain_voice_status(text)));
            }
            if let Some(at) = c["voice_start_time"].as_f64() {
                started.insert(id, at as u64);
            }
        }
        self.voice_status.insert(g, status);
        self.voice_started.insert(g, started);
    }

    /// VOICE_CHANNEL_STATUS_UPDATE: a voice channel's status set or cleared.
    pub fn voice_status_update(&mut self, d: &Value) {
        let (Some(g), Some(id)) = (Id::from_value(&d["guild_id"]), Id::from_value(&d["id"])) else { return };
        let statuses = self.voice_status.entry(g).or_default();
        match d["status"].as_str().filter(|s| !s.is_empty()) {
            Some(text) => statuses.insert(id, (text.to_string(), plain_voice_status(text))),
            None => statuses.remove(&id),
        };
    }

    /// VOICE_CHANNEL_START_TIME_UPDATE: a call in a voice channel began or ended.
    pub fn voice_start_time_update(&mut self, d: &Value) {
        let (Some(g), Some(id)) = (Id::from_value(&d["guild_id"]), Id::from_value(&d["id"])) else { return };
        let started = self.voice_started.entry(g).or_default();
        match d["voice_start_time"].as_f64() {
            Some(at) => started.insert(id, at as u64),
            None => started.remove(&id),
        };
    }

    /// A voice channel's status as shown, if it has one.
    pub fn voice_status_of(&self, c: &Channel) -> Option<&str> {
        self.voice_status_entry(c).map(|(_, shown)| shown.as_str())
    }

    /// A voice channel's status as Discord sent it (what its editor starts from).
    pub fn voice_status_raw(&self, c: &Channel) -> Option<&str> {
        self.voice_status_entry(c).map(|(raw, _)| raw.as_str())
    }

    fn voice_status_entry(&self, c: &Channel) -> Option<&(String, String)> {
        let g = c.guild_id.filter(|_| c.kind == channel_kind::GUILD_VOICE)?;
        self.voice_status.get(&g)?.get(&c.id)
    }

    /// When the call going on in a voice channel began (Unix seconds).
    pub fn voice_started_at(&self, c: &Channel) -> Option<u64> {
        let g = c.guild_id.filter(|_| c.kind == channel_kind::GUILD_VOICE)?;
        self.voice_started.get(&g)?.get(&c.id).copied()
    }

    /// Mark a channel read locally. Returns what to tell Discord, if it changed.
    pub fn mark_read(&mut self, ch: Id) -> Option<ReadMark> {
        let c = self.channels.get(&ch)?;
        let last = c.last_message_id?;
        let kind = if channel_kind::is_thread(c.kind) { 2 } else { u8::from(c.guild_id.is_some()) };
        let rs = self.read_states.entry(ch).or_default();
        if rs.last_read.is_some_and(|r| r >= last) && rs.mentions == 0 {
            return None;
        }
        let mark = ReadMark { msg: last, mentioned: rs.mentions > 0, viewed: rs.viewed, flags: Some(kind).filter(|k| rs.flags != Some(*k)) };
        rs.last_read = Some(last);
        rs.mentions = 0;
        self.fresh_pings.remove(&ch);
        self.version += u64::from(self.version != 0);
        Some(mark)
    }

    /// Mark a forum read up to `now`: looking at it does that, whatever its
    /// posts still hold unread.
    pub fn mark_forum_read(&mut self, forum: Id, now: Id) -> Option<ReadMark> {
        let c = self.channels.get(&forum).filter(|c| channel_kind::is_forum(c.kind))?;
        if !self.has_news(c, None) && self.forum_news(c).active == 0 && self.mentions(forum) == 0 {
            return None;
        }
        // (Or further, where this computer's clock is behind Discord's: what
        // is there has been seen.)
        let posts = c.guild_id.into_iter().flat_map(|g| self.guild_channel_ids(g)).filter_map(|id| self.channels.get(&id)).filter(|p| p.parent_id == Some(forum));
        let now = posts.filter_map(|p| p.last_message_id).chain(c.last_message_id).fold(now, Id::max);
        let rs = self.read_states.entry(forum).or_default();
        let mark = ReadMark { msg: now, mentioned: rs.mentions > 0, viewed: rs.viewed, flags: Some(1).filter(|k| rs.flags != Some(*k)) };
        rs.last_read = Some(now.max(rs.last_read.unwrap_or(now)));
        rs.mentions = 0;
        self.fresh_pings.remove(&forum);
        self.version += u64::from(self.version != 0);
        Some(mark)
    }

    /// The forum of `post`, if it still counts as unread although every open
    /// post in it was opened or was there when you last looked.
    pub fn forum_done(&self, post: Id) -> Option<Id> {
        let forum = self.channels.get(&post).filter(|c| channel_kind::is_thread(c.kind))?.parent_id?;
        let c = self.channels.get(&forum).filter(|c| channel_kind::is_forum(c.kind) && self.has_news(c, None))?;
        // (A forum can have a newer post than the ones told of so far.)
        c.last_message_id.filter(|newest| self.channels.contains_key(newest))?;
        let read = self.read_states.get(&forum)?.last_read?;
        let done = |p: &Channel| p.parent_id != Some(forum) || p.archived() || p.id <= read || self.post_opened(p.id);
        self.guild_channel_ids(c.guild_id?).filter_map(|id| self.channels.get(&id)).filter(|p| channel_kind::is_thread(p.kind)).all(done).then_some(forum)
    }

    /// You opened a channel, on this `day`.
    pub fn note_viewed(&mut self, ch: Id, day: u16) {
        if let Some(rs) = self.read_states.get_mut(&ch) {
            rs.viewed = day;
        }
    }

    /// Mark unread from `msg` (inclusive).
    pub fn mark_unread_from(&mut self, ch: Id, msg: Id) {
        let rs = self.read_states.entry(ch).or_default();
        rs.last_read = Some(Id(msg.0.saturating_sub(1)));
        self.version += u64::from(self.version != 0);
    }

    /// `msg` pinged you in `ch`: one more on its red number.
    pub fn pinged(&mut self, ch: Id, msg: Id) {
        self.read_states.entry(ch).or_default().mentions += 1;
        self.fresh_pings.entry(ch).or_default().push(msg);
    }

    /// Does `m` ping you, as Discord counts it (the red badge, "Only
    /// @mentions"): every message in a DM you haven't muted, a direct @mention,
    /// and @everyone / @here or one of your roles unless the server's
    /// "Suppress …" setting is on.
    pub fn pings_me(&self, m: &Message) -> bool {
        let Some(me) = self.me_id() else { return false };
        if m.author.id == me {
            return false;
        }
        let direct = m.mentions.iter().any(|u| u.id == me);
        // A DM or group DM: every message, unless it's muted (then only real
        // mentions), as in Discord's read states.
        let Some(g) = m.guild_id else { return direct || m.mention_everyone || !self.channel_muted(m.channel_id) };
        let n = self.guild_notify.get(&g);
        direct
            || (m.mention_everyone && !n.is_some_and(|n| n.suppress_everyone))
            || (!n.is_some_and(|n| n.suppress_roles) && self.my_roles.get(&g).is_some_and(|r| m.mention_roles.iter().any(|id| r.contains(id))))
    }

    /// Whether `m` alerts you (sound, notification), from your notification
    /// settings as Discord applies them: nothing from muted channels, categories
    /// or servers; in a server, the level from [`notify_level_for`].
    pub fn should_alert(&self, m: &Message) -> bool {
        if self.me_id().is_none_or(|me| m.author.id == me) {
            return false;
        }
        if self.channel_muted(m.channel_id) || m.guild_id.is_some_and(|g| self.guild_muted(g)) {
            return false;
        }
        if m.guild_id.is_none() {
            return true;
        }
        match self.notify_level_for(m.channel_id) {
            0 => true,
            1 => self.pings_me(m),
            _ => false,
        }
    }

    /// The notification level for `ch` (0 all messages, 1 only @mentions,
    /// 2 nothing), worked out as Discord does: the channel's own override, then
    /// its category's (a thread: its channel's, then that category's), then the
    /// server's setting, then the server's default. A thread you haven't joined
    /// alerts at most for @mentions.
    pub fn notify_level_for(&self, ch: Id) -> u8 {
        if let Some(level) = self.thread_level(ch) {
            return level;
        }
        let c = self.channels.get(&ch);
        let parent = c.and_then(|c| c.parent_id);
        let grand = parent.and_then(|p| self.channels.get(&p)).and_then(|p| p.parent_id);
        let own = [Some(ch), parent, grand].into_iter().flatten().find_map(|id| self.channel_notify.get(&id).copied().filter(|n| *n <= 2));
        let g = c.and_then(|c| c.guild_id);
        let level = own
            .or_else(|| g.and_then(|g| self.notify_level.get(&g).copied().filter(|n| *n <= 2)))
            .or_else(|| g.and_then(|g| self.default_notify.get(&g).copied().filter(|n| *n <= 1)))
            .unwrap_or(1);
        let unjoined_thread = c.is_some_and(|c| channel_kind::is_thread(c.kind)) && !self.joined_threads.contains(&ch);
        if unjoined_thread {
            level.max(1)
        } else {
            level
        }
    }

    /// Is `ch` muted: by itself, through its category, or (a thread) through
    /// its channel or that channel's category? A timed mute that has run out
    /// doesn't count (Discord checks the end time itself).
    pub fn channel_muted(&self, ch: Id) -> bool {
        let muted = |id: Id| self.muted_channels.contains(&id) && !mute_ran_out(self.channel_mute_until.get(&id));
        let parent = self.channels.get(&ch).and_then(|c| c.parent_id);
        let grand = parent.and_then(|p| self.channels.get(&p)).and_then(|p| p.parent_id);
        self.thread_muted(ch) || [Some(ch), parent, grand].into_iter().flatten().any(muted)
    }

    /// Is the server muted (and not a timed mute that has run out)?
    pub fn guild_muted(&self, g: Id) -> bool {
        self.muted_guilds.contains(&g) && !mute_ran_out(self.guild_notify.get(&g).and_then(|n| n.mute_until.as_ref()))
    }

    pub fn message_ack(&mut self, v: &Value) {
        let Some(ch) = Id::from_value(&v["channel_id"]) else { return };
        let rs = self.read_states.entry(ch).or_default();
        let id = Id::from_value(&v["message_id"]);
        // Like Discord's ReadStateStore: only a manual ack ("Mark Unread",
        // here or on another device) moves the marker back. Otherwise an
        // ack's echo arriving after a newer one (RustCord's: acks go out while
        // messages keep coming) made a channel you were reading unread again.
        let manual = v["manual"].as_bool().unwrap_or(false);
        if !manual && id.is_some_and(|id| rs.last_read.is_some_and(|r| id < r)) {
            return;
        }
        rs.last_read = id.or(rs.last_read);
        // What pinged you after the message acked still counts. (You are told
        // of your own acks too, up to seconds after you read the channel.)
        let pings = self.fresh_pings.entry(ch).or_default();
        pings.retain(|p| id.is_some_and(|id| *p > id));
        // (Discord may say how many are left: for a manual ack that is it, else
        // newer ones may have come since.)
        let left = v["mention_count"].as_u64().map(|n| n as u32);
        rs.mentions = match left.filter(|_| manual) {
            Some(n) => n,
            None => left.unwrap_or(0).max(pings.len() as u32),
        };
        if pings.is_empty() {
            self.fresh_pings.remove(&ch);
        }
    }

    pub fn apply_guild_settings(&mut self, s: &Value) {
        let guild = Id::from_value(&s["guild_id"]);
        // The list is whole: a channel no longer in it (unmuted on another
        // device) is back to its defaults.
        if s["channel_overrides"].is_array() {
            let had: Vec<Id> = match guild {
                Some(g) => self.guilds.get(&g).map(|g| g.channels.clone()).unwrap_or_default(),
                None => self.dm_flags.keys().copied().collect(),
            };
            for ch in had {
                self.muted_channels.remove(&ch);
                self.channel_mute_until.remove(&ch);
                self.channel_notify.remove(&ch);
                self.channel_flags.remove(&ch);
                self.dm_flags.remove(&ch);
                self.pinned_dms.remove(&ch);
            }
        }
        let Some(gid) = guild else {
            // The private settings (no server): which DMs are pinned or muted.
            for o in s["channel_overrides"].as_array().into_iter().flatten() {
                if let Some(ch) = Id::from_value(&o["channel_id"]) {
                    if o["muted"].as_bool() == Some(true) {
                        self.muted_channels.insert(ch);
                    } else {
                        self.muted_channels.remove(&ch);
                    }
                    match o["mute_config"]["end_time"].as_str() {
                        Some(end) => self.channel_mute_until.insert(ch, end.to_string()),
                        None => self.channel_mute_until.remove(&ch),
                    };
                    let flags = o["flags"].as_u64().unwrap_or(0);
                    self.dm_flags.insert(ch, flags);
                    if flags & DM_PINNED != 0 {
                        self.pinned_dms.insert(ch);
                    } else {
                        self.pinned_dms.remove(&ch);
                    }
                }
            }
            return;
        };
        if s["muted"].as_bool() == Some(true) {
            self.muted_guilds.insert(gid);
        } else {
            self.muted_guilds.remove(&gid);
        }
        if s["hide_muted_channels"].as_bool() == Some(true) {
            self.hide_muted.insert(gid);
        } else {
            self.hide_muted.remove(&gid);
        }
        if let Some(n) = s["message_notifications"].as_u64() {
            self.notify_level.insert(gid, n as u8);
        }
        self.guild_notify.insert(
            gid,
            GuildNotify {
                suppress_everyone: s["suppress_everyone"].as_bool().unwrap_or(false),
                suppress_roles: s["suppress_roles"].as_bool().unwrap_or(false),
                highlights: s["notify_highlights"].as_u64().unwrap_or(0) as u8,
                mute_events: s["mute_scheduled_events"].as_bool().unwrap_or(false),
                mobile_push: s["mobile_push"].as_bool().unwrap_or(true),
                flags: s["flags"].as_u64().unwrap_or(0),
                mute_until: s["mute_config"]["end_time"].as_str().map(String::from),
            },
        );
        for o in s["channel_overrides"].as_array().into_iter().flatten() {
            if let Some(ch) = Id::from_value(&o["channel_id"]) {
                self.channel_flags.insert(ch, o["flags"].as_u64().unwrap_or(0));
                if o["muted"].as_bool() == Some(true) {
                    self.muted_channels.insert(ch);
                } else {
                    self.muted_channels.remove(&ch);
                }
                match o["mute_config"]["end_time"].as_str() {
                    Some(end) => self.channel_mute_until.insert(ch, end.to_string()),
                    None => self.channel_mute_until.remove(&ch),
                };
                match o["message_notifications"].as_u64() {
                    Some(n @ 0..=2) => {
                        self.channel_notify.insert(ch, n as u8);
                    }
                    _ => {
                        self.channel_notify.remove(&ch);
                    }
                }
            }
        }
    }

    /// A copy of `guild`'s notification settings, to put back with
    /// [`Self::restore_notify`].
    pub fn notify_snapshot(&self, guild: Id) -> NotifySnapshot {
        let channels = self.guilds.get(&guild).map(|g| g.channels.as_slice()).unwrap_or_default();
        NotifySnapshot {
            guild,
            muted: self.muted_guilds.contains(&guild),
            hide_muted: self.hide_muted.contains(&guild),
            level: self.notify_level.get(&guild).copied(),
            notify: self.guild_notify.get(&guild).cloned(),
            channels: channels
                .iter()
                .map(|c| (*c, self.channel_flags.get(c).copied(), self.muted_channels.contains(c), self.channel_mute_until.get(c).cloned(), self.channel_notify.get(c).copied()))
                .collect(),
        }
    }

    /// Put a server's notification settings back as they were.
    pub fn restore_notify(&mut self, s: NotifySnapshot) {
        fn put<K: std::hash::Hash + Eq, V>(map: &mut HashMap<K, V>, k: K, v: Option<V>) {
            match v {
                Some(v) => map.insert(k, v),
                None => map.remove(&k),
            };
        }
        fn mark(set: &mut HashSet<Id>, id: Id, on: bool) {
            if on {
                set.insert(id);
            } else {
                set.remove(&id);
            }
        }
        let g = s.guild;
        mark(&mut self.muted_guilds, g, s.muted);
        mark(&mut self.hide_muted, g, s.hide_muted);
        put(&mut self.notify_level, g, s.level);
        put(&mut self.guild_notify, g, s.notify);
        for (c, flags, muted, until, level) in s.channels {
            put(&mut self.channel_flags, c, flags);
            mark(&mut self.muted_channels, c, muted);
            put(&mut self.channel_mute_until, c, until);
            put(&mut self.channel_notify, c, level);
        }
    }

    /// Show a friend-list change before Discord makes it: accepting a
    /// request makes a friend, adding someone sends a request, and removing
    /// drops whatever there was. Gives back what was there, for
    /// [`Self::restore_relationship`].
    pub fn my_relationship(&mut self, user: Id, add: bool) -> Option<Relationship> {
        let before = self.relationships.get(&user).cloned();
        if !add {
            self.relationships.remove(&user);
            return before;
        }
        match before.as_ref().map(|r| r.kind) {
            // Their request, accepted.
            Some(3) => {
                if let Some(r) = self.relationships.get_mut(&user) {
                    r.kind = 1;
                    r.since = Some(chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
                }
            }
            // A new request from you.
            None => {
                let rel = Relationship { id: user, kind: 4, user: self.users.get(&user).cloned(), ..Default::default() };
                self.relationships.insert(user, rel);
            }
            _ => {}
        }
        before
    }

    /// Put a friend-list entry back as it was before [`Self::my_relationship`].
    pub fn restore_relationship(&mut self, user: Id, before: Option<Relationship>) {
        match before {
            Some(r) => self.relationships.insert(user, r),
            None => self.relationships.remove(&user),
        };
    }

    // ---- member list & voice ----------------------------------------------

    /// The member list id for a guild channel.
    pub fn list_id_for(&self, channel: Id) -> Option<(Id, String)> {
        let c = self.channels.get(&self.member_list_channel(channel))?;
        let gid = c.guild_id?;
        let everyone = self.guilds.get(&gid)?.guild.roles.iter().find(|r| r.id == gid).map(Role::permission_bits).unwrap_or(0);
        Some((gid, member_list_id(everyone, &c.permission_overwrites)))
    }

    /// The channel whose member list `channel` shows: a thread (a forum post
    /// too) shows its parent's, the channel its permissions come from (#264:
    /// the thread's own came up empty).
    pub fn member_list_channel(&self, channel: Id) -> Id {
        self.channels.get(&channel).filter(|c| channel_kind::is_thread(c.kind)).and_then(|c| c.parent_id).unwrap_or(channel)
    }

    /// GUILD_MEMBER_LIST_UPDATE: SYNC / INSERT / UPDATE / DELETE / INVALIDATE.
    pub fn member_list_update(&mut self, v: &Value) {
        let Some(gid) = Id::from_value(&v["guild_id"]) else { return };
        let Some(list_id) = v["id"].as_str() else { return };
        let mut fresh = Vec::new();
        // Members this update brings: only theirs go into the shared member
        // cache. The rest of the list is as old as the op that brought it,
        // and copying it back each time undid newer GUILD_MEMBER_UPDATEs.
        let mut fresh_members = Vec::new();
        let list = self.member_lists.entry((gid, list_id.to_string())).or_default();
        if let Some(n) = v["member_count"].as_u64() {
            list.member_count = n as u32;
        }
        if let Some(n) = v["online_count"].as_u64() {
            list.online_count = n as u32;
        }
        if let Some(groups) = v["groups"].as_array() {
            list.group_counts = groups
                .iter()
                .filter_map(|g| {
                    let id = g["id"].as_str().map(String::from).or_else(|| Id::from_value(&g["id"]).map(|i| i.to_string()))?;
                    Some((id, g["count"].as_u64().unwrap_or(0) as u32))
                })
                .collect();
        }
        // A list has a row per member and per group heading; an index past
        // that (plus slack for counts that lag behind) is not one to grow to.
        let max_len = list.member_count as usize + list.group_counts.len() + 1024;
        let index = |v: &Value| v.as_u64().map_or(0, |n| n.min(max_len as u64) as usize);
        for op in v["ops"].as_array().into_iter().flatten() {
            match op["op"].as_str().unwrap_or("") {
                "SYNC" => {
                    let start = index(&op["range"][0]);
                    for (i, item) in op["items"].as_array().into_iter().flatten().enumerate() {
                        let idx = start + i;
                        if idx >= max_len {
                            break;
                        }
                        if list.items.len() <= idx {
                            list.items.resize(idx + 1, None);
                        }
                        list.items[idx] = parse_list_item(item);
                        fresh_members.extend(list_member(&list.items[idx]));
                        fresh.push(item);
                    }
                }
                "INSERT" => {
                    let idx = index(&op["index"]).min(list.items.len());
                    list.items.insert(idx, parse_list_item(&op["item"]));
                    fresh_members.extend(list_member(&list.items[idx]));
                    fresh.push(&op["item"]);
                }
                "UPDATE" => {
                    let idx = index(&op["index"]);
                    if idx >= max_len {
                        continue;
                    }
                    if list.items.len() <= idx {
                        list.items.resize(idx + 1, None);
                    }
                    list.items[idx] = parse_list_item(&op["item"]);
                    fresh_members.extend(list_member(&list.items[idx]));
                    fresh.push(&op["item"]);
                }
                "DELETE" => {
                    let idx = index(&op["index"]);
                    if idx < list.items.len() {
                        list.items.remove(idx);
                    }
                }
                "INVALIDATE" => {
                    let (a, b) = (index(&op["range"][0]), index(&op["range"][1]));
                    for slot in list.items.iter_mut().take(b.saturating_add(1)).skip(a) {
                        *slot = None;
                    }
                }
                _ => {}
            }
        }
        for m in fresh.into_iter().filter_map(|item| item.get("member")) {
            if let Ok(u) = User::deserialize(&m["user"]) {
                self.users.entry(u.id).or_insert(u);
            }
            if m["presence"].is_object() {
                self.put_presence(Some(gid), &m["presence"]);
            }
        }
        for (uid, info) in fresh_members {
            self.keep_member(gid, uid, info);
        }
    }

    /// Remember a member object (`{user, nick, roles}`) from any event.
    pub fn remember_member(&mut self, guild: Id, m: &Value) {
        let Some(uid) = Id::from_value(&m["user"]["id"]).or_else(|| Id::from_value(&m["user_id"])) else { return };
        self.note_timeout(guild, uid, m);
        self.absent.remove(&(guild, uid));
        self.keep_member(guild, uid, MemberInfo::read(m));
    }

    /// Remember a member object from the answer to a request made at `asked`:
    /// what was heard since is newer.
    pub fn remember_answered_member(&mut self, guild: Id, m: &Value, asked: Instant) {
        let Some(user) = read::<User>(&m["user"]) else { return };
        let uid = user.id;
        self.users.entry(uid).or_insert(user);
        if !self.told_since(guild, uid, asked) {
            self.note_timeout(guild, uid, m);
            self.absent.remove(&(guild, uid));
            self.keep_answered_member(guild, uid, MemberInfo::read(m));
        }
    }

    /// Discord's answer to a new nickname: that alone, as what the gateway
    /// says of the rest may be newer.
    pub fn remember_nickname(&mut self, guild: Id, m: &Value) {
        let user = Id::from_value(&m["user"]["id"]);
        match user.and_then(|user| self.members.get_mut(&(guild, user))) {
            Some(known) => known.nick = m["nick"].as_str().map(String::from),
            None => self.remember_answered_member(guild, m, Instant::now()),
        }
    }

    /// A fetched profile's member of `guild`: the newest RustCord has of them
    /// then (the gateway keeps it current from there).
    pub fn remember_profile_member(&mut self, guild: Id, user: Id, m: &discord::model::ProfileMember) {
        self.keep_answered_member(guild, user, MemberInfo { nick: m.nick.clone(), roles: m.roles.clone(), styles: m.display_name_styles.clone(), ..Default::default() });
    }

    /// Whether something new was heard about a member after `asked`: an answer
    /// to what was asked for then may be older.
    pub fn told_since(&self, guild: Id, user: Id, asked: Instant) -> bool {
        self.members.get(&(guild, user)).and_then(|m| m.changed).is_some_and(|at| at > asked)
    }

    pub(crate) fn member_changed(&mut self, guild: Id, user: Id) {
        if let Some(m) = self.members.get_mut(&(guild, user)) {
            m.changed = Some(Instant::now());
        }
    }

    /// Keep a member object's timeout. One that doesn't mention it changes
    /// nothing; `null` ends it.
    fn note_timeout(&mut self, guild: Id, user: Id, m: &Value) {
        let Some(until) = m.get("communication_disabled_until") else { return };
        match until.as_str().and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()) {
            Some(t) => self.timeouts.insert((guild, user), t.timestamp()),
            None => self.timeouts.remove(&(guild, user)),
        };
    }

    /// Seconds left of `user`'s timeout in `guild` at `now` (unix), if any.
    pub fn timeout_left(&self, guild: Option<Id>, user: Id, now: i64) -> Option<i64> {
        self.timeouts.get(&(guild?, user)).map(|until| until - now).filter(|left| *left > 0)
    }

    /// The display name style `user` set for `guild`, when they set one.
    pub fn member_style(&self, guild: Option<Id>, user: Id) -> Option<&DisplayNameStyle> {
        self.members.get(&(guild?, user))?.styles.as_ref()
    }

    /// Whether RustCord has this session's word on a member.
    pub fn knows_member(&self, guild: Id, user: Id) -> bool {
        self.members.contains_key(&(guild, user)) && !self.old_members.contains(&(guild, user))
    }

    /// Authors in a server's messages RustCord has no member info for yet.
    pub fn unknown_members(&self, guild: Id, msgs: &[Message]) -> Vec<Id> {
        let mut out: Vec<Id> = msgs
            .iter()
            .filter(|m| m.member.is_none() && !m.author.bot && !self.knows_member(guild, m.author.id))
            .map(|m| m.author.id)
            .collect();
        out.sort();
        out.dedup();
        out.retain(|u| !self.members_requested.contains(&(guild, *u)));
        out
    }

    /// The voice channel `user` is in (in servers you share), if any.
    pub fn voice_channel_of(&self, user: Id) -> Option<Id> {
        self.voice_at.of(user).first().map(|(_, channel)| *channel)
    }

    /// The voice channel (or call) the line under `user`'s name tells of: one
    /// you can see, unless they keep it to themselves. With `guild`, that
    /// server's only.
    pub fn seen_in_voice(&self, user: Id, guild: Option<Id>) -> Option<(&Channel, VoiceFlags)> {
        self.voice_at.of(user).iter().filter(|(g, _)| guild.is_none() || *g == guild).find_map(|(_, id)| {
            let (channel, flags) = (self.channels.get(id)?, self.voice_flags.get(&(*id, user)).copied().unwrap_or_default());
            (!flags.hidden && (channel.guild_id.is_none() || self.can_view(channel))).then_some((channel, flags))
        })
    }

    /// A voice state (VOICE_STATE_UPDATE): where someone is, and their
    /// mute / deafen / stream / camera flags.
    pub fn voice_state_update(&mut self, v: &Value) {
        self.voice_state_in(Id::from_value(&v["guild_id"]), v);
    }

    /// A voice state of `guild` (READY and READY_SUPPLEMENTAL list them per
    /// server, without the server's id; `None` for a DM or group call, or to
    /// go by the channel's server). Like Discord's VoiceStateStore, it moves
    /// the person within that server only: a bot can be in a call in each
    /// server, and leaving one doesn't take it out of the others.
    pub fn voice_state_in(&mut self, guild: Option<Id>, v: &Value) {
        let Some(user) = Id::from_value(&v["user_id"]) else { return };
        let channel = Id::from_value(&v["channel_id"]);
        let guild = guild.or_else(|| channel.and_then(|c| self.channels.get(&c)).and_then(|c| c.guild_id));
        let before = self.voice_at.put(guild, user, channel);
        if before != channel {
            if let Some(old) = before {
                self.leave_voice_channel(old, user);
            }
        }
        if let Some(ch) = channel {
            let list = self.voice.entry(ch).or_default();
            if !list.contains(&user) {
                list.push(user);
            }
            let flag = |k: &str| v[k].as_bool().unwrap_or(false);
            self.voice_flags.insert(
                (ch, user),
                VoiceFlags {
                    muted: flag("self_mute") || flag("mute"),
                    deafened: flag("self_deaf") || flag("deaf"),
                    server_muted: flag("mute") || flag("deaf"),
                    server_mute: flag("mute"),
                    server_deaf: flag("deaf"),
                    streaming: flag("self_stream"),
                    video: flag("self_video"),
                    suppress: flag("suppress"),
                    hidden: v["discoverable"].as_bool() == Some(false),
                    hand_at: v["request_to_speak_timestamp"].as_str().and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()).map_or(0, |t| t.timestamp_millis().max(1)),
                },
            );
        }
        let member = &v["member"];
        if let Ok(m) = User::deserialize(&member["user"]) {
            if !m.username.is_empty() {
                if let Some(g) = Id::from_value(&v["guild_id"]) {
                    self.keep_member(g, m.id, MemberInfo::read(member));
                }
                self.users.insert(m.id, m);
            }
        }
    }

    /// USER_UPDATE for your own account (a change made on another device).
    pub fn own_user_update(&mut self, v: &Value) {
        if Id::from_value(&v["id"]).is_none() || Id::from_value(&v["id"]) != self.me_id() {
            return;
        }
        if let Ok(u) = User::deserialize(v) {
            self.users.insert(u.id, u.clone());
            self.me = Some(u);
        }
        if let Some(c) = AccountChecks::from_user(v) {
            self.account_checks = Some(c);
            self.account_email = v["email"].as_str().map(String::from);
            self.account_mfa = v["mfa_enabled"].as_bool().unwrap_or(false);
        }
        if let Some(flags) = v["flags"].as_u64() {
            self.own_flags = flags;
        }
    }

    /// A join request of yours (READY's `guild_join_requests`, the
    /// GUILD_JOIN_REQUEST_* events' `request`, or a PUT's answer).
    /// Non-`@me` requests update the moderator-visible applicant queue.
    pub fn join_request_update(&mut self, v: &Value) {
        let Some(g) = Id::from_value(&v["guild_id"]) else { return };
        if Id::from_value(&v["user_id"]).is_some_and(|u| Some(u) != self.me_id()) {
            self.applicant_update(g, v);
            return;
        }
        let r = JoinRequest::from_value(v);
        if r.done() {
            self.join_requests.remove(&g);
        } else {
            self.join_requests.insert(g, r);
        }
    }

    /// Update a guild's moderator-visible applicant entry from a gateway
    /// event or HTTP response.
    pub fn applicant_update(&mut self, guild: Id, v: &Value) {
        let Some(app) = Applicant::from_value(v) else { return };
        let bucket = self.guild_applicants.entry(guild).or_default();
        if let Some(slot) = bucket.items.iter_mut().find(|a| a.id == app.id || a.user_id == app.user_id) {
            *slot = app;
        } else {
            bucket.items.insert(0, app);
        }
        bucket.total = Some(bucket.items.iter().filter(|a| a.status == "SUBMITTED").count() as u64);
    }

    /// Remove a deleted applicant entry from a guild's moderator queue.
    pub fn applicant_delete(&mut self, guild: Id, request_or_user: Id) {
        if let Some(bucket) = self.guild_applicants.get_mut(&guild) {
            bucket.items.retain(|a| a.id != request_or_user && a.user_id != request_or_user);
            bucket.total = Some(bucket.items.iter().filter(|a| a.status == "SUBMITTED").count() as u64);
        }
    }

    /// Count of submitted (pending approval) applicants currently known for `guild`.
    pub fn pending_applicant_count(&self, guild: Id) -> usize {
        self.guild_applicants
            .get(&guild)
            .map_or(0, |b| b.items.iter().filter(|a| a.status == "SUBMITTED").count())
    }

    /// A server you applied to (an entry of /users/@me/join-request-guilds,
    /// a verification form's or an invite's `guild`).
    pub fn join_request_guild_update(&mut self, v: &Value) {
        if let Some(g) = Id::from_value(&v["id"]) {
            self.join_request_guilds.insert(g, JoinGuild::from_value(v));
        }
    }

    /// The servers you applied to and aren't in (Discord's pending
    /// applications folder), oldest application first.
    pub fn pending_applications(&self) -> Vec<Id> {
        let mut ids: Vec<(Id, Id)> = self.join_requests.iter().filter(|(g, _)| !self.guilds.contains_key(g)).map(|(g, r)| (r.id.unwrap_or(*g), *g)).collect();
        ids.sort_unstable();
        ids.into_iter().map(|(_, g)| g).collect()
    }

    /// Whether `gid` holds you at its rules screening (Discord web's
    /// `isPending` with MEMBER_VERIFICATION_GATE_ENABLED): sending, reacting
    /// and joining voice open the form instead.
    pub fn screening(&self, gid: Id) -> bool {
        self.my_member.get(&gid).is_some_and(|m| m.pending) && self.guilds.get(&gid).is_some_and(|g| g.guild.has_feature("MEMBER_VERIFICATION_GATE_ENABLED"))
    }

    /// Why you can't talk in `gid` yet, if anything stops you: Discord
    /// web's GuildVerificationStore check, then its text area notice order.
    pub fn send_gate(&self, gid: Id, now_ms: i64) -> Option<SendGate> {
        let g = &self.guilds.get(&gid)?.guild;
        let me = self.me.as_ref()?;
        let mine = self.my_member.get(&gid);
        let level = g.verification_level;
        let role_gate = g.verification_role_id;
        let mut gates = Vec::new();
        let checked = (level > 0 || role_gate.is_some()) && g.owner_id != Some(me.id) && !mine.is_some_and(|m| m.flags & 4 != 0);
        if let (true, Some(account)) = (checked, self.account_checks) {
            let missing_role = role_gate.filter(|r| mine.is_some() && !self.my_roles.get(&gid).is_some_and(|mine| mine.contains(r)));
            if level > 0 && !account.phone {
                // Members holding a role of their own skip the checks, except
                // where a verification role or onboarding (for members who
                // joined after 2 December 2022) decides instead.
                const ONBOARDING_CUTOFF_MS: i64 = 1_669_939_200_000;
                let exempt = mine.is_some_and(|m| {
                    let onboarding = g.has_feature("GUILD_ONBOARDING_EVER_ENABLED") && m.joined_ms >= ONBOARDING_CUTOFF_MS;
                    let own_role = self.my_roles.get(&gid).is_some_and(|roles| roles.iter().any(|r| g.roles.iter().any(|gr| gr.id == *r && !gr.managed)));
                    role_gate.is_none() && !onboarding && own_role
                });
                if !exempt {
                    let staff = me.public_flags & 1 != 0;
                    let account_deadline = me.id.timestamp_ms() as i64 + ACCOUNT_AGE_MINUTES * 60_000;
                    let member_deadline = mine.map_or(0, |m| m.joined_ms) + MEMBER_AGE_MINUTES * 60_000;
                    if !account.claimed {
                        gates.push(SendGate::NotClaimed);
                    }
                    if !staff {
                        if level >= 4 {
                            gates.push(SendGate::Phone);
                        }
                        if !account.verified {
                            gates.push(SendGate::Email);
                        }
                        if level >= 3 && mine.is_some_and(|m| m.joined_ms > 0) && member_deadline > now_ms {
                            gates.push(SendGate::NewMember(member_deadline));
                        }
                        if level >= 2 && account_deadline > now_ms {
                            gates.push(SendGate::NewAccount(account_deadline));
                        }
                    }
                }
            }
            if let Some(r) = missing_role {
                gates.push(SendGate::MissingRole(r));
            }
        }
        if gates.first() == Some(&SendGate::NotClaimed) {
            return Some(SendGate::NotClaimed);
        }
        if self.screening(gid) {
            return Some(match self.join_requests.get(&gid).map(|r| r.status.as_str()) {
                Some("SUBMITTED") => SendGate::Submitted,
                Some("REJECTED") => SendGate::Rejected,
                _ => SendGate::Screening,
            });
        }
        // The notice's order: role, phone, email, member age, account age.
        let rank = |g: &SendGate| match g {
            SendGate::MissingRole(_) => 0,
            SendGate::Phone => 1,
            SendGate::Email => 2,
            SendGate::NewMember(_) => 3,
            SendGate::NewAccount(_) => 4,
            _ => 5,
        };
        gates.into_iter().min_by_key(rank)
    }

    /// STAGE_INSTANCE_CREATE / _UPDATE (and a server's `stage_instances`).
    pub fn stage_instance_update(&mut self, v: &Value) {
        let Some(channel) = Id::from_value(&v["channel_id"]) else { return };
        let topic = v["topic"].as_str().unwrap_or_default().to_string();
        let privacy_level = v["privacy_level"].as_u64().unwrap_or(2) as u8;
        self.stage_instances.insert(channel, StageInstance { guild: Id::from_value(&v["guild_id"]), topic, privacy_level });
    }

    /// STAGE_INSTANCE_DELETE: the Stage ended.
    pub fn stage_instance_delete(&mut self, v: &Value) {
        if let Some(channel) = Id::from_value(&v["channel_id"]) {
            self.stage_instances.remove(&channel);
        }
    }

    /// Takes `user` out of a voice channel's list, with their flags there.
    fn leave_voice_channel(&mut self, channel: Id, user: Id) {
        if let Some(list) = self.voice.get_mut(&channel) {
            list.retain(|u| *u != user);
            if list.is_empty() {
                self.voice.remove(&channel);
            }
        }
        self.voice_flags.remove(&(channel, user));
    }

    /// Mute / deafen / stream / camera flags of `user` in `channel` (all off
    /// when they aren't there).
    pub fn voice_flags_in(&self, channel: Id, user: Id) -> VoiceFlags {
        self.voice_flags.get(&(channel, user)).copied().unwrap_or_default()
    }

    /// Who is in a voice channel, in Discord's order: whoever is live first,
    /// then by the name shown for them (its SortedVoiceStateStore).
    pub fn voice_order(&self, channel: Id) -> Vec<Id> {
        let mut users = self.voice.get(&channel).cloned().unwrap_or_default();
        if users.len() > 1 {
            let guild = self.channels.get(&channel).and_then(|c| c.guild_id);
            users.sort_by_cached_key(|u| {
                let name = self.users.get(u).map(|user| self.name_in(guild, Some(channel), user).to_lowercase());
                (!self.voice_flags_in(channel, *u).streaming, name.unwrap_or_else(|| "...".into()), *u)
            });
        }
        users
    }

    /// People in voice channels of `guild` RustCord has no user / member info for.
    pub fn unknown_voice_members(&self, guild: Id) -> Vec<Id> {
        let gs = match self.guilds.get(&guild) {
            Some(gs) => gs,
            None => return Vec::new(),
        };
        let mut out: Vec<Id> = gs
            .channels
            .iter()
            .filter_map(|c| self.voice.get(c))
            .flatten()
            .copied()
            .filter(|u| (!self.users.contains_key(u) || !self.members.contains_key(&(guild, *u))) && !self.members_requested.contains(&(guild, *u)))
            .collect();
        out.sort();
        out.dedup();
        out
    }

    // ---- presence & friends -----------------------------------------------

    /// A PRESENCE_UPDATE, or a presence another event brought: `from` a
    /// server, or (`None`) as your friend.
    pub fn presence_update(&mut self, from: Option<Id>, v: &Value) {
        if let Ok(u) = User::deserialize(&v["user"]) {
            if !u.username.is_empty() && Some(u.id) != self.me_id() {
                self.users.insert(u.id, u);
            }
        }
        self.put_presence(from, v);
    }

    fn put_presence(&mut self, from: Option<Id>, v: &Value) {
        if let Some((id, p)) = parse_presence(v).filter(|(id, _)| Some(*id) != self.me_id()) {
            self.presences.put(id, from, v["processed_at_timestamp"].as_u64(), p);
        }
    }

    /// PRESENCES_REPLACE: all your friends' statuses.
    pub fn presences_replace(&mut self, v: &Value) {
        self.presences.forget(None);
        for p in v.as_array().into_iter().flatten() {
            self.presence_update(None, p);
        }
    }

    /// `status_of`, but "mobile" when they're online only on their phone
    /// (what the status dot draws).
    pub fn dot_status(&self, user: Id) -> &str {
        match self.presences.get(&user) {
            Some(p) if Some(user) != self.me_id() && p.on_mobile() => "mobile",
            _ => self.status_of(user),
        }
    }

    pub fn status_of(&self, user: Id) -> &str {
        if Some(user) == self.me_id() {
            return if self.my_status == "invisible" { "offline" } else { &self.my_status };
        }
        self.presences.get(&user).map_or("offline", |p| p.status.as_str())
    }

    /// RELATIONSHIP_ADD / RELATIONSHIP_UPDATE. An update replaces the
    /// nickname (one it lacks is gone, as in Discord's store); the user,
    /// `since` and `user_ignored` it leaves out stay as they were.
    pub fn relationship_add(&mut self, v: &Value) {
        if let Some(mut rel) = read::<Relationship>(v) {
            if let Some(u) = &rel.user {
                self.users.insert(u.id, u.clone());
            }
            if let Some(old) = self.relationships.get(&rel.id) {
                if rel.user.is_none() {
                    rel.user = old.user.clone();
                }
                if v.get("since").is_none() {
                    rel.since = old.since.clone();
                }
                if v.get("user_ignored").is_none() {
                    rel.user_ignored = old.user_ignored;
                }
            }
            self.relationships.insert(rel.id, rel);
        }
    }

    /// One of GET /friend-suggestions's entries, or FRIEND_SUGGESTION_CREATE's.
    /// False when it's someone already suggested (or unreadable).
    pub fn friend_suggestion_add(&mut self, v: &Value) -> bool {
        let Ok(user) = User::deserialize(&v["suggested_user"]) else { return false };
        if self.friend_suggestions.contains_key(&user.id) {
            return false;
        }
        let name = v["reasons"].get(0).and_then(|r| r["name"].as_str()).filter(|n| !n.is_empty()).map(String::from);
        self.users.entry(user.id).or_insert_with(|| user.clone());
        self.friend_suggestions.insert(user.id, FriendSuggestion { user, name });
        true
    }

    /// GET /friend-suggestions answered: the list replaces what was there.
    pub fn load_friend_suggestions(&mut self, list: &Value) {
        self.friend_suggestions.clear();
        for s in list.as_array().into_iter().flatten() {
            self.friend_suggestion_add(s);
        }
        self.friend_suggestion_count = self.friend_suggestions.len();
    }

    /// FRIEND_SUGGESTION_DELETE (or an ignored suggestion).
    pub fn friend_suggestion_remove(&mut self, user: Id) {
        self.friend_suggestions.remove(&user);
        self.friend_suggestion_count = self.friend_suggestion_count.saturating_sub(1);
    }

    pub fn relationship_remove(&mut self, v: &Value) {
        if let Some(id) = Id::from_value(&v["id"]) {
            self.relationships.remove(&id);
        }
    }

    /// The servers with someone in one of their voice channels (for the
    /// rail, which asks once a frame rather than once per server).
    pub fn guilds_in_voice(&self) -> std::collections::HashSet<Id> {
        self.voice.iter().filter(|(_, users)| !users.is_empty()).filter_map(|(c, _)| self.channels.get(c)?.guild_id).collect()
    }

    /// Who is in a server's voice and stage channels, for its rail tooltip:
    /// (on stage, in voice, streaming), channels in list order. Like
    /// Discord's tooltip, someone streaming is counted only as streaming.
    pub fn guild_voice_users(&self, guild: Id) -> GuildVoiceUsers {
        let mut channels: Vec<&Channel> = self
            .voice
            .iter()
            .filter(|(_, users)| !users.is_empty())
            .filter_map(|(c, _)| self.channels.get(c))
            .filter(|c| c.guild_id == Some(guild))
            .collect();
        channels.sort_by_key(|c| (c.position, c.id));
        let mut out = GuildVoiceUsers::default();
        for c in channels {
            for &u in self.voice.get(&c.id).into_iter().flatten() {
                if self.voice_flags_in(c.id, u).streaming {
                    out.streaming.push(u);
                } else if c.kind == channel_kind::GUILD_STAGE_VOICE {
                    out.stage.push(u);
                } else {
                    out.voice.push(u);
                }
            }
        }
        out
    }

    /// Friend requests you've received, without Discord's "Other requests".
    pub fn incoming_requests(&self) -> usize {
        self.relationships.values().filter(|r| r.kind == 3 && !r.is_other_request()).count()
    }

    pub fn sessions_replace(&mut self, v: &Value) {
        let list = v.as_array();
        let all = list.and_then(|a| a.iter().find(|s| s["session_id"] == "all")).or_else(|| list.and_then(|a| a.first()));
        if let Some(st) = all.and_then(|s| s["status"].as_str()) {
            self.my_status = st.to_string();
        }
        self.my_activities = own_activities(list.map_or(&[][..], Vec::as_slice), self.session_id.as_deref(), self.my_status == "invisible");
    }

    /// What someone is doing; for you, `my_activities`.
    pub fn activities_of(&self, user: Id) -> &[Activity] {
        if Some(user) == self.me_id() {
            return &self.my_activities;
        }
        self.presences.get(&user).map_or(&[][..], |p| p.activities.as_slice())
    }

    // ---- messages ---------------------------------------------------------

    /// Note that `channel` is being viewed, and keep the number of channels
    /// held in memory bounded by dropping the least recently viewed ones
    /// (their newest page stays on disk). Channels with unsent messages or
    /// with MessageLogger history are kept.
    pub fn touch_messages(&mut self, channel: Id) {
        let now = Instant::now();
        self.messages.entry(channel).or_default().viewed = Some(now);
        if self.messages.len() <= MAX_LOADED_CHANNELS {
            return;
        }
        let mut victims: Vec<(Instant, Id)> = self
            .messages
            .iter()
            .filter(|(id, cm)| **id != channel && !cm.loading() && cm.apart.is_empty() && !cm.list.iter().any(keep_message))
            .map(|(id, cm)| (cm.viewed.unwrap_or(now), *id))
            .collect();
        victims.sort();
        for (_, id) in victims.into_iter().take(self.messages.len() - MAX_LOADED_CHANNELS) {
            self.messages.remove(&id);
        }
    }

    /// Channels not drawn for [`UNVIEWED`] that history was scrolled back in keep
    /// only their newest [`MAX_MESSAGES_PER_CHANNEL`] (more come back a page
    /// at a time if you scroll up there again). Scrolling back used to keep
    /// every page loaded for as long as the channel stayed in memory. Kept
    /// all the same: today's messages, everything from `anchor` on (where
    /// you left the channel: going back there would otherwise page through
    /// history to find it again) and from the oldest unsent or
    /// MessageLogger-kept message on. Only channels [`COMPACT_SLACK`] over
    /// the cap are looked at, so this is next to free when called often.
    pub fn compact_unviewed(&mut self, anchor: impl Fn(Id) -> Option<Id>) {
        let today = today_start_id();
        let now = Instant::now();
        for (&id, cm) in self.messages.iter_mut() {
            // (Any pane drawing a channel marks it viewed each frame: the main
            // chat, a thread or call chat beside it, a DM preview.)
            let shown = cm.viewed.is_some_and(|v| now.saturating_duration_since(v) < UNVIEWED);
            if shown || cm.loading() || cm.list.len() <= MAX_MESSAGES_PER_CHANNEL + COMPACT_SLACK {
                continue;
            }
            let mut cut = (cm.list.len() - MAX_MESSAGES_PER_CHANNEL).min(cm.list.partition_point(|m| m.id < today));
            if let Some(a) = anchor(id) {
                cut = cut.min(cm.list.partition_point(|m| m.id < a));
            }
            if let Some(k) = cm.list.iter().position(keep_message) {
                cut = cut.min(k);
            }
            if cut > 0 {
                cm.list.drain(..cut);
                cm.has_more = true;
            }
        }
    }

    pub fn message(&self, channel: Id, id: Id) -> Option<&Message> {
        let list = &self.messages.get(&channel)?.list;
        list.binary_search_by_key(&id, |m| m.id).ok().map(|i| &list[i])
    }

    pub fn message_mut(&mut self, channel: Id, id: Id) -> Option<&mut Message> {
        let cm = self.messages.get_mut(&channel)?;
        // (Or one that isn't shown now: newer than the history a jump loaded.)
        [&mut cm.list, &mut cm.present, &mut cm.passed].into_iter().find_map(|list| {
            let i = list.binary_search_by_key(&id, |m| m.id).ok()?;
            Some(&mut list[i])
        })
    }

    pub fn remove_message(&mut self, channel: Id, id: Id) {
        if let Some(cm) = self.messages.get_mut(&channel) {
            for list in [&mut cm.list, &mut cm.present, &mut cm.passed] {
                list.retain(|m| m.id != id);
            }
        }
    }

    /// `channel` holds messages kept after they were deleted, or earlier
    /// versions of edited ones (MessageLogger's).
    pub fn has_logged(&self, channel: Id) -> bool {
        let logged = |m: &Message| m.meta.deleted || !m.meta.edit_history.is_empty();
        self.messages.get(&channel).is_some_and(|cm| cm.list.iter().chain(&cm.apart).any(logged))
    }

    pub fn forget_logged(&mut self, channel: Id) {
        if let Some(cm) = self.messages.get_mut(&channel) {
            for list in [&mut cm.list, &mut cm.apart] {
                list.retain(|m| !m.meta.deleted);
                for m in list {
                    m.meta.edit_history.clear();
                }
            }
        }
    }

    /// Insert a live message. Ignored (returns false) where the list isn't
    /// loaded up to it, so RustCord never shows a channel with a gap.
    pub fn insert_message(&mut self, mut m: Message) -> bool {
        // Messages from channels that aren't open are dropped (and their
        // authors not remembered): on a big account that's most traffic.
        let Some(cm) = self.messages.get_mut(&m.channel_id).filter(|cm| cm.loaded || cm.loading()) else { return false };
        if !cm.loaded {
            // (Its first page is on its way, and may not have this one.)
            cm.show_cached(Vec::new());
        }
        self.keep_thread(&mut m);
        self.keep_resolved(&mut m);
        let Some(cm) = self.messages.get_mut(&m.channel_id) else { return false };
        // Replace RustCord's optimistic copy when the gateway echoes it back.
        if let Some(nonce) = m.nonce_string() {
            for list in [&mut cm.list, &mut cm.apart] {
                list.retain(|x| !(unsent(x) && x.author.id == m.author.id && x.nonce_string().as_deref() == Some(nonce.as_str())));
            }
        }
        // Reading history a jump left short of the present: a new message
        // isn't put after it (it would look like the next one), and the
        // present kept for Jump To Present is out of date now. (One you send
        // from there is with the newest messages once you go to them.)
        if cm.newer && unsent(&m) {
            cm.apart = merge_page(std::mem::take(&mut cm.apart), vec![m]);
            return true;
        }
        if cm.newer && cm.list.binary_search_by_key(&m.id, |x| x.id).is_err() {
            cm.present.clear();
            if cm.loading() {
                self.users.insert(m.author.id, m.author.clone());
                cm.passed = merge_page(std::mem::take(&mut cm.passed), vec![m]);
            }
            return false;
        }
        self.users.insert(m.author.id, m.author.clone());
        // (Told of late, from before what's loaded: it comes with its page.)
        let first = cm.list.iter().find(|x| x.in_history()).map(|x| x.id);
        if cm.has_more && cm.from_cache.is_none() && first.is_some_and(|first| m.id < first) {
            return false;
        }
        match cm.list.binary_search_by_key(&m.id, |x| x.id) {
            Ok(i) => {
                // (Discord's answer brought it already: its pictures aren't
                // loaded again for addresses signed anew.)
                let known = std::mem::replace(&mut cm.list[i], m);
                let files = |m: &Message| m.attachments.iter().map(|a| a.id).collect::<Vec<_>>();
                if files(&known) == files(&cm.list[i]) {
                    cm.list[i].attachments = known.attachments;
                }
            }
            Err(i) => cm.list.insert(i, m),
        }
        // Bounded, but today's messages always stay, and so does anything
        // from the oldest unsent or MessageLogger-kept message on. Not in a
        // channel on screen: you may be reading what scrolling back loaded
        // (`compact_unviewed` trims it once you have left).
        let shown = cm.viewed.is_some_and(|v| v.elapsed() < UNVIEWED);
        if cm.list.len() > MAX_MESSAGES_PER_CHANNEL && !shown {
            let today = today_start_id();
            let older = cm.list.partition_point(|m| m.id < today);
            let kept = cm.list.iter().position(keep_message).unwrap_or(usize::MAX);
            let extra = (cm.list.len() - MAX_MESSAGES_PER_CHANNEL).min(older).min(kept);
            if extra > 0 {
                cm.list.drain(..extra);
                cm.has_more = true;
            }
        }
        true
    }

    /// Discord's answer to a message you sent: it takes the place of RustCord's
    /// copy, unless the gateway was first. (After a lost connection it may never
    /// tell of it.)
    pub fn message_sent(&mut self, mut m: Message) {
        let waits = |x: &Message| unsent(x) && x.nonce_string() == m.nonce_string();
        if self.messages.get(&m.channel_id).is_some_and(|cm| cm.list.iter().chain(&cm.apart).any(waits)) {
            m.meta.answered = true;
            self.insert_message(m);
        }
    }

    /// The page cached on disk, shown until the fresh one arrives. False: that
    /// was faster.
    pub fn add_cached(&mut self, channel: Id, page: Vec<Message>) -> bool {
        let waits = |cm: &&mut ChannelMessages| !cm.loaded || cm.from_cache == Some(Id(0));
        let Some(cm) = self.messages.get_mut(&channel).filter(waits) else { return false };
        cm.show_cached(page);
        true
    }

    /// Whether there are newer messages than a chat's copy from last time has
    /// (or its list from before the connection was lost).
    pub fn is_behind(&self, channel: Id) -> bool {
        let known = self.messages.get(&channel).and_then(|cm| cm.from_cache.or(cm.stale));
        let last = self.channels.get(&channel).and_then(|c| c.last_message_id);
        known.zip(last).is_some_and(|(known, last)| last > known)
    }

    /// A page of a channel's messages is asked for: the number its answer has.
    /// Only that one is waited for, no longer one asked for before.
    pub fn page_asked(&mut self, channel: Id, page: Page) -> u64 {
        static ASKED: AtomicU64 = AtomicU64::new(0);
        let number = ASKED.fetch_add(1, Ordering::Relaxed);
        let cm = self.messages.entry(channel).or_default();
        (cm.awaited, cm.error) = (Some((number, page)), None);
        cm.passed.clear();
        number
    }

    /// Whether a page that comes, or fails to, is the one its channel waits for.
    /// (If not, the list it was asked for has changed meanwhile.)
    pub fn page_came(&mut self, channel: Id, number: u64) -> bool {
        self.messages.get_mut(&channel).is_some_and(|cm| cm.awaited.take_if(|(asked, _)| *asked == number).is_some())
    }

    /// Note the games `games` names (at most a few hundred are kept).
    pub fn learn_games(&mut self, games: &[discord::model::GameMention]) {
        if games.is_empty() {
            return;
        }
        if self.games.len() > 500 {
            self.games.clear();
        }
        for g in games {
            self.games.insert(g.id, (g.name.clone(), g.icon.clone()));
        }
    }

    /// A thread started from a message comes with it (archived ones too, which
    /// nothing else sends): keep it with the channels, for the message's
    /// thread card.
    fn keep_thread(&mut self, m: &mut Message) {
        m.show_thread_starter();
        if let Some(t) = m.thread.take() {
            self.channels.insert(t.id, *t);
        }
    }

    /// The people an app's menus name come with the message they are in.
    fn keep_resolved(&mut self, m: &mut Message) {
        if let Some(named) = m.resolved.take() {
            self.learn_resolved(m.channel_id, &named);
        }
    }

    /// Remember the people that the menus of a message or a form in `channel`
    /// name (its `resolved`), if they aren't known: a pick that isn't shown
    /// would be taken back with your next one.
    pub fn learn_resolved(&mut self, channel: Id, named: &Value) {
        let Some(users) = named["users"].as_object() else { return };
        let (me, guild) = (self.me_id(), self.channels.get(&channel).and_then(|c| c.guild_id));
        for (id, user) in users {
            let Some(user) = read::<User>(user).filter(|u| Some(u.id) != me) else { continue };
            let new_here = guild.filter(|g| !self.members.contains_key(&(*g, user.id)) && !self.absent.contains(&(*g, user.id)));
            if let (Some(guild), Some(member)) = (new_here, named["members"][id].as_object()) {
                let mut member = member.clone();
                member.insert("user_id".into(), Value::from(id.as_str()));
                self.remember_member(guild, &Value::Object(member));
            }
            self.users.entry(user.id).or_insert(user);
        }
    }

    /// The authors, threads and games a REST page brings.
    fn learn_page(&mut self, msgs: &mut [Message]) {
        for m in msgs.iter_mut() {
            self.users.insert(m.author.id, m.author.clone());
            self.keep_thread(m);
            self.keep_resolved(m);
        }
        for m in msgs.iter() {
            self.learn_games(&m.mention_games);
        }
    }

    /// A page of history (newest-first, as Discord sends it) put where it
    /// belongs: the newest or an older page, a newer one (below what a jump
    /// loaded), or the page around a jump's target. `size`: how many messages
    /// it was asked to have (fewer: there are no more that way).
    pub fn add_page(&mut self, channel: Id, page: Page, size: usize, msgs: Vec<Message>) {
        match page {
            Page::Latest => self.add_history(channel, None, size, msgs),
            Page::Before(b) => self.add_history(channel, Some(b), size, msgs),
            Page::After(a) => self.add_newer(channel, a, size, msgs),
            Page::Around(target) => self.add_around(channel, target, msgs),
        }
        self.place_notes(channel);
    }

    /// A message of this computer's own ("Only you can see this") for the end
    /// of a chat. If you're reading further back there, or the chat isn't
    /// loaded, it waits until its newest messages are shown.
    pub fn insert_note(&mut self, m: Message) {
        let channel = m.channel_id;
        self.notes.entry(channel).or_default().push(m);
        self.place_notes(channel);
    }

    fn place_notes(&mut self, channel: Id) {
        let Some(waiting) = self.notes.remove(&channel) else { return };
        let first = |cm: &ChannelMessages| cm.list.iter().find(|m| m.in_history()).map(|m| m.id);
        // (From before what is loaded, one would hide that messages are
        // missing between the two: it waits for that page.)
        let fits = |cm: &ChannelMessages, note: &Message| match first(cm) {
            Some(first) => note.id > first || !cm.has_more,
            None => !cm.loading(),
        };
        let shown = self.messages.get_mut(&channel).filter(|cm| cm.loaded && cm.from_cache.is_none() && !cm.newer && cm.stale.is_none());
        let rest = match shown {
            Some(cm) => {
                let (placed, rest) = waiting.into_iter().partition(|note| fits(cm, note));
                cm.list = merge_page(std::mem::take(&mut cm.list), placed);
                rest
            }
            None => waiting,
        };
        if !rest.is_empty() {
            self.notes.insert(channel, rest);
        }
    }

    /// The page around a jump's target. If it reaches the newest message, or
    /// what's loaded, it joins that; otherwise it replaces it (the newest kept aside
    /// for Jump To Present). Older and newer messages are left for later as
    /// Discord web decides: by where the target falls in the page.
    fn add_around(&mut self, channel: Id, target: Id, mut msgs: Vec<Message>) {
        self.learn_page(&mut msgs);
        let last = self.channels.get(&channel).and_then(|c| c.last_message_id);
        let cm = self.messages.entry(channel).or_default();
        // (Nothing around it: what's loaded stays, or the newest page is next.)
        let (Some(page_first), Some(page_last)) = ends(&msgs) else { return };
        let (half, first_after) = (JUMP_PAGE / 2, JUMP_PAGE / 2 + JUMP_PAGE % 2);
        let mut ids: Vec<Id> = msgs.iter().map(|m| m.id).chain([target]).collect();
        ids.sort_unstable();
        ids.dedup();
        let at = ids.binary_search(&target).unwrap_or(0);
        let older = at + 1 >= first_after;
        // (A chat's own id stands for its first message, see `jump_to_top`:
        // often no message has it, and then there is one fewer after it.)
        let newer = (msgs.len().saturating_sub(at) >= half || target == channel) && Some(page_last) != last;
        if !newer {
            msgs = cm.up_to_now(msgs);
        }
        let (from, to) = (if older { page_first } else { Id(0) }, if newer { page_last } else { Id(u64::MAX) });
        // It joins what's loaded when that reaches the newest message and
        // the two meet. (Not a list with messages missing, from before a
        // reconnect, or one the page goes on after: the connection was lost
        // without a word.)
        let reaches_newest = cm.loaded && cm.from_cache.is_none() && !cm.newer;
        let meets = cm.list.iter().find(|m| told_of(m)).is_some_and(|first| page_last >= first.id) && cm.list.iter().rev().find(|m| told_of(m)).is_some_and(|end| page_first <= end.id);
        let joins = meets && reaches_newest && cm.stale.is_none();
        if joins {
            if cm.list.first().is_none_or(|f| page_first < f.id) {
                cm.has_more = older;
            }
            cm.put_page(msgs, from, to, Vec::new());
        } else {
            if newer && reaches_newest && cm.stale.is_none() {
                let sent = cm.list.iter().filter(|m| !unsent(m));
                let n = sent.clone().count();
                cm.present = sent.skip(n.saturating_sub(PRESENT_KEPT)).cloned().collect();
            }
            if !newer {
                cm.present.clear();
            }
            // (With what came in since the list was last whole, if that goes
            // under it. Before one you sent, others may be missing.)
            let known = cm.from_cache.or(cm.stale);
            let follows = |m: &Message| if m.meta.answered { m.id > page_first } else { known.is_some_and(|known| m.id > known) };
            let came_in = |m: &Message| !newer && !unsent(m) && follows(m);
            let (live, gone) = std::mem::take(&mut cm.list).into_iter().partition(came_in);
            cm.list = live;
            cm.put_page(msgs, from, to, gone);
            cm.has_more = older;
            cm.newer = newer;
        }
        cm.loaded = true;
        (cm.stale, cm.from_cache) = (None, None);
    }

    /// A page of messages after the newest a jump loaded. Once one comes back
    /// short (or with the channel's newest), the list reaches the present.
    fn add_newer(&mut self, channel: Id, after: Id, size: usize, mut msgs: Vec<Message>) {
        self.learn_page(&mut msgs);
        let last = self.channels.get(&channel).and_then(|c| c.last_message_id);
        let Some(cm) = self.messages.get_mut(&channel).filter(|cm| cm.newer) else { return };
        let (empty, full) = (msgs.is_empty(), msgs.len() >= size);
        if !full {
            msgs = cm.up_to_now(msgs);
        }
        let newest = ends(&msgs).1;
        // (Not once a page came back empty: the newest may have been deleted.)
        cm.newer = !empty && (newest < last || full && last.is_none());
        cm.put_page(msgs, after, newest.filter(|_| full).unwrap_or(Id(u64::MAX)), Vec::new());
        if !cm.newer {
            cm.present.clear();
        }
    }

    /// Jump To Present from history a jump left short of it: the newest
    /// messages kept aside, if nothing has arrived since. False: they have
    /// to be asked for (the list is emptied for them). A page on its way isn't
    /// waited for any more, unless it's the one that has them.
    pub fn back_to_present(&mut self, channel: Id) -> bool {
        let Some(cm) = self.messages.get_mut(&channel).filter(|cm| cm.newer) else { return true };
        cm.awaited = cm.awaited.filter(|(_, page)| *page == Page::Latest);
        cm.newer = false;
        cm.has_more = true;
        let (gone, present) = (std::mem::take(&mut cm.list), std::mem::take(&mut cm.present));
        let Some(first) = present.first().map(|m| m.id) else {
            // (Nothing is read before they are there.)
            cm.from_cache = Some(Id(0));
            let arrived = std::mem::take(&mut cm.passed);
            cm.put_page(if cm.loading() { arrived } else { Vec::new() }, Id(u64::MAX), Id(u64::MAX), gone);
            return cm.loading();
        };
        cm.put_page(present, first, Id(u64::MAX), gone);
        self.place_notes(channel);
        true
    }

    /// Merge a REST page (newest-first) into the cache.
    pub fn add_history(&mut self, channel: Id, before: Option<Id>, size: usize, mut msgs: Vec<Message>) {
        self.learn_page(&mut msgs);
        let cm = self.messages.entry(channel).or_default();
        // An older page, but the list starts with another message by now (the
        // first one was deleted).
        if before.is_some() && cm.list.first().map(|m| m.id) != before {
            return;
        }
        // The newest page while a jump has the list further back: it's the
        // present to go back to, not part of what's shown.
        if before.is_none() && cm.newer {
            cm.present = cm.up_to_now(msgs);
            cm.present.sort_unstable_by_key(|m| m.id);
            cm.stale = None;
            return;
        }
        let full = msgs.len() >= size;
        let (oldest, newest) = ends(&msgs);
        // (A page that isn't full has the channel's first message.)
        let from = oldest.filter(|_| full).unwrap_or_default();
        let mut gone = Vec::new();
        if let (None, Some(cached)) = (before, cm.from_cache) {
            // The disk-cached page is replaced by the real one (it may have
            // messages deleted since). What has come in stays.
            let came_in = |m: &Message| !unsent(m) && m.id > if m.meta.answered { cached.max(from) } else { cached };
            (cm.list, gone) = std::mem::take(&mut cm.list).into_iter().partition(came_in);
            cm.loaded = false;
        } else if before.is_none() && cm.loaded {
            // The newest page after a while offline: if more was missed than
            // it holds, what was loaded before no longer joins on, and goes
            // (Discord web starts the list again). What came in since does.
            let known = cm.stale.or_else(|| cm.list.iter().rev().find(|m| told_of(m)).map(|m| m.id));
            if full && known.is_none_or(|known| from > known) {
                let since = cm.stale.and_then(|known| cm.list.iter().find(|m| told_of(m) && m.id > known));
                let first = since.map_or(from, |m| m.id.min(from));
                gone = std::mem::take(&mut cm.list);
                cm.list = gone.split_off(gone.partition_point(|m| m.id < first));
                cm.has_more = true;
            } else if cm.stale.is_some() {
                drop_deleted(&mut cm.list, &msgs, from, newest.unwrap_or_default());
            }
        }
        if before.is_some() || !cm.loaded || !full {
            cm.has_more = full;
        }
        cm.put_page(msgs, from, before.unwrap_or(Id(u64::MAX)), gone);
        cm.loaded = true;
        if before.is_none() {
            (cm.stale, cm.from_cache) = (None, None);
        }
    }

    /// Name colour from the highest coloured role, like Discord.
    pub fn role_color(&self, guild: Option<Id>, roles: &[Id]) -> Option<u32> {
        let g = self.guilds.get(&guild?)?;
        g.guild
            .roles
            .iter()
            .filter(|r| r.shown_color() != 0 && roles.contains(&r.id))
            .max_by_key(|r| r.position)
            .map(|r| crate::ui::custom_color(r.shown_color()))
    }

    /// The gradient (or holographic) colours of the role that colours the
    /// name (the one [`Self::role_color`] takes). Discord paints them only
    /// in servers with Enhanced Role Styles (ENHANCED_ROLE_COLORS); elsewhere
    /// the name keeps the first colour.
    pub fn role_gradient(&self, guild: Option<Id>, roles: &[Id]) -> Option<discord::model::RoleColors> {
        let g = &self.guilds.get(&guild?)?.guild;
        if !g.has_feature("ENHANCED_ROLE_COLORS") {
            return None;
        }
        g.roles.iter().filter(|r| r.shown_color() != 0 && roles.contains(&r.id)).max_by_key(|r| r.position)?.gradient()
    }

    /// Role icon (image or Unicode emoji) of the highest role that has one.
    pub fn role_icon(&self, guild: Option<Id>, roles: &[Id]) -> Option<String> {
        let g = self.guilds.get(&guild?)?;
        let role = g
            .guild
            .roles
            .iter()
            .filter(|r| roles.contains(&r.id) && (r.icon.is_some() || r.unicode_emoji.is_some()))
            .max_by_key(|r| r.position)?;
        role.icon_url()
            .or_else(|| role.unicode_emoji.as_deref().map(crate::emoji::twemoji_url))
    }

    // ---- reactions --------------------------------------------------------

    pub fn reaction_event(&mut self, event: &str, v: &Value) {
        let (Some(ch), Some(mid)) = (Id::from_value(&v["channel_id"]), Id::from_value(&v["message_id"])) else { return };
        let mine = self.reaction_is_mine(v);
        if let Some(m) = self.message_mut(ch, mid) {
            apply_reaction_event(m, event, v, mine);
        }
    }

    /// Whether a reaction event is about your own reaction.
    pub fn reaction_is_mine(&self, v: &Value) -> bool {
        self.me_id().is_some() && Id::from_value(&v["user_id"]) == self.me_id()
    }

    /// Your reaction added or taken away at once, before Discord answers
    /// (its echo then changes nothing, since yours count once).
    pub fn my_reaction(&mut self, channel: Id, msg: Id, emoji: ReactionEmoji, add: bool, burst: bool) {
        if let Some(m) = self.message_mut(channel, msg) {
            count_reaction(m, emoji, add, true, burst);
        }
    }

    // ---- typing -----------------------------------------------------------

    pub fn typing_start(&mut self, v: &Value) {
        let (Some(ch), Some(user)) = (Id::from_value(&v["channel_id"]), Id::from_value(&v["user_id"])) else { return };
        if Some(user) == self.me_id() {
            return;
        }
        let friend_nick = self.is_dm_channel(ch).then(|| self.friend_nickname(user)).flatten();
        // (Their name as Streamer Mode leaves it, as Discord's typing line does.)
        let member_user = User::deserialize(&v["member"]["user"]).ok().filter(|u| !u.username.is_empty());
        let name = v["member"]["nick"]
            .as_str()
            .or(friend_nick)
            .map(String::from)
            .or_else(|| member_user.as_ref().map(|u| crate::streamer::name(u).into_owned()))
            .or_else(|| self.users.get(&user).map(|u| crate::streamer::name(u).into_owned()))
            .unwrap_or_else(|| crate::i18n::tr("Someone").into());
        let style = TypingStyle::from_value(&v["typing_indicator_style"]);
        let list = self.typing.entry(ch).or_default();
        list.retain(|t| t.user != user);
        list.push(Typist { user, name, since: Instant::now(), style });
    }

    pub fn typing_stop(&mut self, channel: Id, user: Id) {
        if let Some(list) = self.typing.get_mut(&channel) {
            list.retain(|t| t.user != user);
        }
    }

    /// The typing indicator of the one person who types in `channel`, if
    /// they've styled theirs. (Several share Discord's own.)
    pub fn typing_style(&self, channel: Id) -> Option<&TypingStyle> {
        let mut typing = self.typing.get(&channel)?.iter().filter(|t| t.since.elapsed() < TYPING_TIMEOUT);
        let one = typing.next()?;
        one.style.as_ref().filter(|_| typing.next().is_none())
    }

    pub fn typing_names(&self, channel: Id) -> Vec<String> {
        self.typing_users(channel).into_iter().map(|(_, name)| name).collect()
    }

    /// Who is typing in `channel` right now: (user, shown name), in the order
    /// the typing events came.
    pub fn typing_users(&self, channel: Id) -> Vec<(Id, String)> {
        self.typing
            .get(&channel)
            .map(|l| {
                l.iter()
                    .filter(|t| t.since.elapsed() < TYPING_TIMEOUT)
                    .map(|t| (t.user, t.name.clone()))
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// A reaction event (`event`, Discord's payload `v`) on one copy of its
/// message: the chat's, or a forum card's.
pub fn apply_reaction_event(m: &mut Message, event: &str, v: &Value, mine: bool) {
    let emoji = ReactionEmoji::deserialize(&v["emoji"]).unwrap_or_default();
    let burst = v["burst"] == true || v["type"] == 1;
    match event {
        "MESSAGE_REACTION_ADD" => {
            count_reaction(m, emoji.clone(), true, mine, burst);
            // A Super Reaction brings its colours.
            let colors = v["burst_colors"].as_array().map(|a| a.iter().filter_map(|c| c.as_str().map(String::from)).collect::<Vec<_>>());
            if let (true, Some(colors), Some(r)) = (burst, colors.filter(|c| !c.is_empty()), m.reactions.iter_mut().find(|r| r.emoji.same(&emoji))) {
                r.burst_colors = colors;
            }
        }
        "MESSAGE_REACTION_REMOVE" => count_reaction(m, emoji, false, mine, burst),
        "MESSAGE_REACTION_REMOVE_ALL" => m.reactions.clear(),
        "MESSAGE_REACTION_REMOVE_EMOJI" => m.reactions.retain(|r| !r.emoji.same(&emoji)),
        _ => {}
    }
}

/// One reaction added to or taken from `m` (`mine`: yours, which counts
/// once however often it's reported).
pub(crate) fn count_reaction(m: &mut Message, emoji: ReactionEmoji, add: bool, mine: bool, burst: bool) {
    let pos = m.reactions.iter().position(|r| r.emoji.same(&emoji));
    match (add, pos) {
        (true, Some(i)) => {
            let r = &mut m.reactions[i];
            let me = if burst { &mut r.me_burst } else { &mut r.me };
            if !(mine && *me) {
                r.count += 1;
                *me |= mine;
                r.count_details.burst += u32::from(burst);
                r.count_details.normal = r.normal_count();
            }
        }
        (true, None) => m.reactions.push(Reaction {
            count: 1, me: mine && !burst, me_burst: mine && burst, emoji, burst_colors: Vec::new(),
            count_details: discord::model::ReactionCounts { normal: u32::from(!burst), burst: u32::from(burst) },
        }),
        (false, Some(i)) => {
            let r = &mut m.reactions[i];
            let count = if burst { r.count_details.burst } else { r.normal_count() };
            let me = if burst { &mut r.me_burst } else { &mut r.me };
            if count == 0 || (mine && !*me) {
                return;
            }
            *me &= !mine;
            r.count = r.count.saturating_sub(1);
            r.count_details.burst -= u32::from(burst);
            r.count_details.normal = r.normal_count();
            if r.count == 0 {
                m.reactions.remove(i);
            }
        }
        (false, None) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_reaction_event_counts_on_any_copy_of_the_message() {
        // (A forum card keeps its own copy of a post's first message.)
        let mut m = Message { id: Id(5), channel_id: Id(5), ..Default::default() };
        let from = |user: &str| json!({"channel_id": "5", "message_id": "5", "user_id": user, "emoji": {"id": null, "name": "\u{2705}"}});
        apply_reaction_event(&mut m, "MESSAGE_REACTION_ADD", &from("9"), false);
        apply_reaction_event(&mut m, "MESSAGE_REACTION_ADD", &from("10"), true);
        // (Yours, reported twice, counts once.)
        apply_reaction_event(&mut m, "MESSAGE_REACTION_ADD", &from("10"), true);
        assert_eq!((m.reactions.len(), m.reactions[0].count, m.reactions[0].me), (1, 2, true));
        apply_reaction_event(&mut m, "MESSAGE_REACTION_REMOVE", &from("9"), false);
        assert_eq!(m.reactions[0].count, 1);
        apply_reaction_event(&mut m, "MESSAGE_REACTION_REMOVE_ALL", &json!({}), false);
        assert!(m.reactions.is_empty());
    }

    #[test]
    fn roles_that_share_a_position_rank_by_age() {
        let gid = Id(500);
        let role = |id: &str, name: &str, position: u32| json!({ "id": id, "name": name, "permissions": "0", "position": position });
        let roles = json!([role("500", "@everyone", 0), role("600", "Admin", 1), role("601", "Newer", 1), role("599", "Older", 1), role("602", "Higher", 2)]);
        let roles: Vec<discord::model::Role> = serde_json::from_value(roles).unwrap();
        let top = RoleRank::highest(&roles, &[Id(600)]);
        let below: Vec<&str> = roles.iter().filter(|r| r.id != gid && RoleRank::of(r) < top).map(|r| r.name.as_str()).collect();
        assert_eq!(below, ["Newer"]);
        assert!(roles.iter().all(|r| RoleRank::of(r) < RoleRank::OWNER && RoleRank::of(r) > RoleRank::NONE));
        assert_eq!(RoleRank::highest(&roles, &[]), RoleRank::NONE);
    }

    #[test]
    fn late_echo_replaces_only_the_matching_failed_send() {
        let mut store = Store::default();
        let ch = Id(7);
        store.messages.entry(ch).or_default().loaded = true;
        let mut failed = Message { channel_id: ch, id: Id(1), nonce: Some(json!("451")), ..Default::default() };
        failed.author.id = Id(13);
        failed.meta.failed = true;
        store.insert_message(failed.clone());
        let mut echo = failed;
        echo.meta = Default::default();
        echo.id = Id(2);
        echo.nonce = Some(json!(451));
        echo.author.id = Id(14);
        store.insert_message(echo.clone());
        assert!(store.message(ch, Id(1)).is_some());
        echo.id = Id(3);
        echo.author.id = Id(13);
        store.insert_message(echo);
        assert!(store.message(ch, Id(1)).is_none());
        assert_eq!(store.messages[&ch].list.len(), 2);
    }

    fn rows(store: &Store, gid: Id) -> Vec<String> {
        store
            .channel_rows(gid)
            .into_iter()
            .map(|r| match r {
                ChannelRow::Category { name, .. } => format!("[{name}]"),
                ChannelRow::Pinned => "[Pinned Channels]".to_string(),
                ChannelRow::Suggested => "[Suggested]".to_string(),
                ChannelRow::VoicePart { all, bare } => format!("--{}", if !all { " Active Now" } else if bare { " gap" } else { "" }),
                ChannelRow::VoiceCategory { name, .. } => format!("({name})"),
                ChannelRow::VoiceButton { all } => format!("<{}>", if all { "Hide Voice Channels" } else { "Show All" }),
                ChannelRow::Channel { name, .. } => name.to_string(),
                ChannelRow::Thread { name, .. } => format!("  {name}"),
            })
            .collect()
    }

    /// Discord refuses invites to threads, and to channels where you may
    /// not invite.
    #[test]
    fn an_invite_goes_to_a_channel_you_may_invite_to() {
        let mut store = Store::default();
        store.me = Some(discord::model::User { id: Id(1), ..Default::default() });
        let invite = permissions::CREATE_INSTANT_INVITE;
        let gid = store
            .upsert_guild(&json!({
                "id": "500", "name": "Server",
                "roles": [{ "id": "500", "name": "@everyone", "permissions": (permissions::VIEW_CHANNEL | invite).to_string(), "position": 0 }],
                "channels": [
                    { "id": "10", "type": 0, "name": "rules", "position": 0,
                      "permission_overwrites": [{ "id": "500", "type": 0, "allow": "0", "deny": invite.to_string() }] },
                    { "id": "11", "type": 0, "name": "general", "position": 1 },
                ],
                "threads": [{ "id": "12", "type": 11, "name": "a thread", "parent_id": "11", "guild_id": "500" }],
            }))
            .unwrap();
        store.my_roles.insert(gid, vec![]);
        assert_eq!(store.invitable(Id(11)), Id(11));
        assert_eq!(store.invitable(Id(12)), Id(11), "a thread's channel");
        assert_eq!(store.invitable(Id(10)), Id(11), "not in #rules");
        assert_eq!(store.invitable(Id(77)), Id(77), "one RustCord doesn't know");
    }

    /// Opening a server by itself never lands in a channel you can't see:
    /// with your roles unknown, locked channels are skipped; once known, a
    /// locked channel your role is let into counts again.
    #[test]
    fn a_server_opens_in_a_channel_you_can_see() {
        let mut store = Store::default();
        store.me = Some(discord::model::User { id: Id(1), ..Default::default() });
        let view = permissions::VIEW_CHANNEL.to_string();
        let gid = store
            .upsert_guild(&json!({
                "id": "500", "name": "Server",
                "roles": [
                    { "id": "500", "name": "@everyone", "permissions": view, "position": 0 },
                    { "id": "600", "name": "Mods", "permissions": "0", "position": 1 },
                ],
                "channels": [
                    { "id": "10", "type": 0, "name": "mod-chat", "position": 0,
                      "permission_overwrites": [
                          { "id": "500", "type": 0, "allow": "0", "deny": view },
                          { "id": "600", "type": 0, "allow": view, "deny": "0" },
                      ] },
                    { "id": "11", "type": 0, "name": "general", "position": 1 },
                ],
            }))
            .unwrap();
        assert_eq!(store.first_text_channel(Some(gid)), Some(Id(11)), "roles unknown: the locked room is skipped");
        store.my_roles.insert(gid, vec![]);
        assert_eq!(store.first_text_channel(Some(gid)), Some(Id(11)));
        assert!(!store.can_open_unasked(Id(10)));
        store.my_roles.insert(gid, vec![Id(600)]);
        assert!(store.can_open_unasked(Id(10)), "a moderator may be put back in it");
    }

    /// ShowHiddenChannels: a channel whose overwrites deny you View Channel
    /// stays in the list in its place (with its name, unless Discord sent it
    /// blanked), and opening the server still lands in a channel you can see.
    #[test]
    fn hidden_channels_stay_listed_locked() {
        let mut store = Store::default();
        store.me = Some(discord::model::User { id: Id(1), ..Default::default() });
        let view = permissions::VIEW_CHANNEL.to_string();
        let gid = store
            .upsert_guild(&json!({
                "id": "500", "name": "Server",
                "roles": [{ "id": "500", "name": "@everyone", "permissions": view, "position": 0 }],
                "channels": [
                    { "id": "10", "type": 4, "name": "Staff", "position": 0 },
                    { "id": "11", "type": 0, "name": "mod-chat", "parent_id": "10", "position": 0,
                      "permission_overwrites": [{ "id": "500", "type": 0, "allow": "0", "deny": view }] },
                    { "id": "12", "type": 0, "name": "", "parent_id": "10", "position": 1, "flags": 131072 },
                    { "id": "13", "type": 0, "name": "general", "position": 1 },
                ],
            }))
            .unwrap();
        store.my_roles.insert(gid, vec![]);
        assert!(store.is_hidden(&store.channels[&Id(11)]), "denied View Channel");
        assert!(store.is_hidden(&store.channels[&Id(12)]), "sent blanked");
        assert!(!store.is_hidden(&store.channels[&Id(13)]));
        // Off (Discord's list): neither is there, nor their category.
        assert_eq!(rows(&store, gid), ["general"]);
        store.show_hidden = true;
        assert_eq!(rows(&store, gid), ["general", "[Staff]", "mod-chat", "Hidden channel"]);
        assert_eq!(store.first_text_channel(Some(gid)), Some(Id(13)));
    }

    /// A category with nothing in it shows only to those who can manage
    /// its channels (on Discord too): a category you just made appears.
    #[test]
    fn empty_categories_show_to_channel_managers() {
        let mut store = Store { me: Some(discord::model::User { id: Id(1), ..Default::default() }), ..Default::default() };
        let view = permissions::VIEW_CHANNEL.to_string();
        let manage = (permissions::VIEW_CHANNEL | permissions::MANAGE_CHANNELS).to_string();
        let gid = store
            .upsert_guild(&json!({
                "id": "500", "name": "Server",
                "roles": [
                    { "id": "500", "name": "@everyone", "permissions": view, "position": 0 },
                    { "id": "600", "name": "Admins", "permissions": manage, "position": 1 },
                ],
                "channels": [{ "id": "13", "type": 0, "name": "general", "position": 0 }],
            }))
            .unwrap();
        store.my_roles.insert(gid, vec![]);
        // CHANNEL_CREATE for a new, empty category.
        store.upsert_channel(&json!({ "id": "20", "type": 4, "name": "New Category", "guild_id": "500", "position": 1 }));
        assert_eq!(rows(&store, gid), ["general"], "a member doesn't see it");
        store.my_roles.insert(gid, vec![Id(600)]);
        assert_eq!(rows(&store, gid), ["general", "[New Category]"], "whoever made it does");
    }

    /// What a search answer brings along: threads join the other channels,
    /// a DM you've closed stays out of the list until you open it again.
    #[test]
    fn a_search_brings_threads_and_closed_dms() {
        let mut store = Store::default();
        store.load_ready(&json!({
            "user": { "id": "1", "username": "me" }, "users": [{ "id": "2", "username": "pat" }],
            "private_channels": [{ "id": "100", "type": 1, "recipient_ids": ["2"] }],
        }));
        store.upsert_channel(&json!({ "id": "20", "type": 0, "name": "general", "guild_id": "10" }));
        let found = json!([
            { "id": "21", "type": 11, "name": "old thread", "parent_id": "20", "thread_metadata": { "archived": true } },
            { "id": "102", "type": 1, "recipients": [{ "id": "1", "username": "me" }, { "id": "3", "username": "sam" }] },
            // (Known already: what the search says of it is older.)
            { "id": "100", "type": 1, "recipients": [] },
        ]);
        store.learn_found(serde_json::from_value(found).unwrap());
        assert_eq!(store.channels[&Id(21)].guild_id, Some(Id(10)), "the thread's server is its channel's");
        assert!(!store.channels.contains_key(&Id(102)));
        assert_eq!(store.known_channel(Id(102)).map(|c| c.recipients.len()), Some(1), "without you");
        assert_eq!(store.closed_dm_with(Id(102)), Some(Id(3)));
        assert_eq!(store.closed_dm_with(Id(100)), None, "that one is open");
        assert_eq!(store.channels[&Id(100)].recipients.len(), 1);
        // Opened again: no longer a closed one.
        store.upsert_channel(&json!({ "id": "102", "type": 1, "recipients": [{ "id": "3", "username": "sam" }] }));
        assert_eq!(store.closed_dm_with(Id(102)), None);
    }

    /// Discord's CHANNEL_UPDATE for a DM lists both people, you first or
    /// second: the DM stays with the other one, whatever way it arrives.
    #[test]
    fn a_dm_is_never_with_yourself() {
        let me = json!({ "id": "1", "username": "me" });
        let pat = json!({ "id": "2", "username": "pat" });
        let sam = json!({ "id": "3", "username": "sam" });
        let people = |store: &Store, id: u64| store.channels[&Id(id)].recipients.iter().map(|u| u.id.0).collect::<Vec<_>>();
        let mut store = Store::default();
        store.load_ready(&json!({
            "user": me, "users": [me, pat, sam],
            "private_channels": [
                { "id": "100", "type": 1, "recipient_ids": ["2"] },
                { "id": "101", "type": 3, "recipient_ids": ["1", "2", "3"] },
            ],
        }));
        assert_eq!(people(&store, 101), [2, 3]);

        // A known DM: its people stay, the rest is taken.
        store.channel_update(&json!({ "id": "100", "type": 1, "recipients": [me, pat], "last_message_id": "900" }));
        assert_eq!(people(&store, 100), [2]);
        assert_eq!(store.channel_name(Id(100)), "pat");
        assert_eq!(store.channels[&Id(100)].last_message_id, Some(Id(900)));
        // Without its people, too.
        store.channel_update(&json!({ "id": "100", "type": 1 }));
        assert_eq!(people(&store, 100), [2]);

        // A group: renamed, then someone leaves it.
        store.channel_update(&json!({ "id": "101", "type": 3, "name": "Trio", "recipients": [me, pat, sam] }));
        assert_eq!((people(&store, 101), store.channel_name(Id(101))), (vec![2, 3], "Trio".to_string()));
        store.group_recipient(&json!({ "channel_id": "101", "user": sam }), false);
        assert_eq!(people(&store, 101), [2]);

        // One not known yet, by either event.
        store.channel_update(&json!({ "id": "102", "type": 1, "recipients": [me, sam] }));
        store.upsert_channel(&json!({ "id": "103", "type": 1, "recipients": [pat, me] }));
        assert_eq!((people(&store, 102), people(&store, 103)), (vec![3], vec![2]));
    }

    /// A friend nickname names them in DMs and group DMs (channel names,
    /// authors, typing) and never in a server, where the server nickname rules.
    #[test]
    fn friend_nicknames_show_only_in_dms() {
        let mut store = Store::default();
        store.me = Some(discord::model::User { id: Id(1), ..Default::default() });
        store.relationship_add(&json!({ "id": "2", "type": 1, "nickname": "Bestie", "user": { "id": "2", "username": "pat", "global_name": "Pat" } }));
        store.relationship_add(&json!({ "id": "3", "type": 1, "nickname": null, "user": { "id": "3", "username": "sam" } }));
        store.add_private_channel(&json!({ "id": "100", "type": 1, "recipient_ids": ["2"] }));
        store.add_private_channel(&json!({ "id": "101", "type": 3, "recipient_ids": ["2", "3"] }));
        let gid = store
            .upsert_guild(&json!({ "id": "500", "name": "Server", "channels": [{ "id": "10", "type": 0, "name": "general", "position": 0 }] }))
            .unwrap();
        let pat = store.users[&Id(2)].clone();

        assert_eq!(store.channel_name(Id(100)), "Bestie");
        assert_eq!(store.channel_name(Id(101)), "Bestie, sam");
        assert_eq!(Store::channel_label(&store.channels[&Id(100)]), "Pat", "the plain label ignores nicknames");
        assert_eq!(store.name_in(None, Some(Id(100)), &pat), "Bestie");
        assert_eq!(store.name_in(Some(gid), Some(Id(10)), &pat), "Pat", "not in a server");
        store.typing_start(&json!({ "channel_id": "100", "user_id": "2" }));
        store.typing_start(&json!({ "channel_id": "10", "user_id": "2", "member": { "user": { "id": "2", "username": "pat", "global_name": "Pat" } } }));
        assert_eq!(store.typing_names(Id(100)), ["Bestie"]);
        assert_eq!(store.typing_names(Id(10)), ["Pat"]);

        // Their own typing indicator shows while nobody else types.
        assert_eq!(store.typing_style(Id(100)), None);
        store.typing_start(&json!({ "channel_id": "100", "user_id": "2", "typing_indicator_style": { "emojis": [], "typing_suggestion": 4 } }));
        assert_eq!(store.typing_style(Id(100)).map(TypingStyle::verb), Some(" is barking…"));
        store.typing_start(&json!({ "channel_id": "100", "user_id": "3" }));
        assert_eq!(store.typing_style(Id(100)), None);
        store.typing_stop(Id(100), Id(3));
        assert!(store.typing_style(Id(100)).is_some());

        // RELATIONSHIP_UPDATE carries no user: the nickname goes, the user stays.
        store.relationship_add(&json!({ "id": "2", "type": 1, "nickname": null }));
        assert_eq!(store.channel_name(Id(100)), "Pat");
        assert!(store.relationships[&Id(2)].user.is_some());
    }

    /// "Add Reaction" follows Discord's rule: DMs yes (not Discord's system
    /// DM), server channels with Add Reactions, archived threads only when
    /// they could be unarchived, media posts never.
    #[test]
    fn reactions_follow_the_permission() {
        let mut store = Store::default();
        store.me = Some(discord::model::User { id: Id(1), ..Default::default() });
        let everyone = (permissions::VIEW_CHANNEL | permissions::SEND_MESSAGES | (1 << 6) | (1 << 38)).to_string();
        let gid = store
            .upsert_guild(&json!({
                "id": "500", "name": "Server",
                "roles": [{ "id": "500", "name": "@everyone", "permissions": everyone, "position": 0 }],
                "channels": [
                    { "id": "10", "type": 0, "name": "general", "position": 0 },
                    { "id": "11", "type": 0, "name": "no-reactions", "position": 1,
                      "permission_overwrites": [{ "id": "500", "type": 0, "allow": "0", "deny": "64" }] },
                ],
            }))
            .unwrap();
        store.my_roles.insert(gid, vec![]);
        for (id, kind, archived, locked) in [(20, 11, false, false), (21, 11, true, false), (22, 11, true, true), (23, 19, false, false)] {
            store.upsert_channel(&json!({ "id": id.to_string(), "type": kind, "guild_id": "500", "parent_id": "10", "name": "thread",
                                          "thread_metadata": { "archived": archived, "locked": locked } }));
        }
        store.add_private_channel(&json!({ "id": "100", "type": 1, "recipients": [{ "id": "2", "username": "pat" }] }));
        store.add_private_channel(&json!({ "id": "101", "type": 1, "recipients": [{ "id": "3", "username": "Discord", "system": true }] }));
        let can = |id: u64| store.can_add_reactions(&store.channels[&Id(id)]);
        assert!(can(10));
        assert!(!can(11), "Add Reactions denied");
        assert!(can(20) && can(21), "open, or archived but could be reopened");
        assert!(!can(22), "archived and locked");
        assert!(store.can_send(&store.channels[&Id(20)]));
        assert!(!store.can_send(&store.channels[&Id(22)]));
        assert!(!can(23), "media post");
        assert!(can(100));
        assert!(!can(101), "Discord's system DM");
    }

    /// A server's tag comes in its READY `properties.profile` and goes away
    /// on a GUILD_UPDATE with `profile: null`; it needs the GUILD_TAGS feature.
    #[test]
    fn server_tag_follows_the_guild_object() {
        let mut store = Store::default();
        let gid = store
            .upsert_guild(&json!({
                "id": "500",
                "properties": { "name": "Server", "features": ["GUILD_TAGS"], "profile": { "tag": "SOL", "badge": "abc" } },
            }))
            .unwrap();
        let tag = store.guilds[&gid].guild.tag().map(|(t, b)| (t.to_string(), b));
        assert_eq!(tag, Some(("SOL".into(), Some("https://cdn.discordapp.com/guild-tag-badges/500/abc.png?size=32".into()))));
        store.guild_update(&json!({ "id": "500", "features": [] }));
        assert!(store.guilds[&gid].guild.tag().is_none());
        store.guild_update(&json!({ "id": "500", "features": ["GUILD_TAGS"], "profile": null }));
        assert!(store.guilds[&gid].guild.tag().is_none());
    }

    /// Discord's channel list leaves out the server hub (type 20), channels
    /// sent blanked (unless ShowHiddenChannels is on), and kinds it doesn't
    /// know; joined threads sit under their channel, archived ones don't.
    #[test]
    fn channel_list_matches_discord() {
        let mut store = Store::default();
        let gid = store
            .upsert_guild(&json!({
                "id": "500", "name": "Server",
                "channels": [
                    { "id": "10", "type": 20, "name": "server-hub", "position": 0, "flags": 0 },
                    { "id": "11", "type": 0, "name": "general", "position": 1 },
                    { "id": "12", "type": 15, "name": "help", "position": 2, "available_tags": null, "flags": null },
                    { "id": "13", "type": 0, "name": "___hidden___", "position": 3, "flags": 131072 },
                    { "id": "14", "type": 99, "name": "from-the-future", "position": 4 },
                ],
                "threads": [
                    { "id": "20", "type": 11, "name": "older", "parent_id": "11", "last_message_id": "30", "member": {} },
                    { "id": "21", "type": 11, "name": "newer", "parent_id": "11", "last_message_id": "40", "member": {} },
                    { "id": "22", "type": 11, "name": "archived", "parent_id": "11", "member": {}, "thread_metadata": { "archived": true } },
                    { "id": "23", "type": 11, "name": "a post", "parent_id": "12", "member": {} },
                ],
            }))
            .unwrap();
        assert_eq!(rows(&store, gid), ["general", "  newer", "  older", "help", "  a post"]);
        assert_eq!(store.first_text_channel(Some(gid)), Some(Id(11)));
        assert!(!store.can_open(Id(10)), "the server hub can't be opened");
        assert!(!store.can_open(Id(13)), "a channel sent blanked can't open by itself");
        assert!(store.is_hidden(&store.channels[&Id(13)]));
        assert!(store.can_open(Id(12)) && store.can_open(Id(20)));
        store.show_hidden = true;
        assert_eq!(rows(&store, gid), ["general", "  newer", "  older", "help", "  a post", "___hidden___"]);
        assert_eq!(store.first_text_channel(Some(gid)), Some(Id(11)), "and still not opened by itself");
        store.show_hidden = false;

        // Leaving a thread, or its deletion, takes it off the list.
        store.me = Some(User { id: Id(7), ..Default::default() });
        store.thread_members_update(&json!({ "id": "21", "guild_id": "500", "removed_member_ids": ["7"] }));
        store.remove_channel_by_id(Id(23));
        assert_eq!(rows(&store, gid), ["general", "  older", "help"]);
        store.thread_list_sync(&json!({ "guild_id": "500", "threads": [{ "id": "24", "type": 11, "name": "synced", "parent_id": "12" }], "members": [{ "id": "24", "user_id": "7" }] }));
        assert_eq!(rows(&store, gid), ["general", "  older", "help", "  synced"]);
    }

    /// READY's threads say which ones you're in (`member`), as Discord's
    /// JoinedThreadsStore reads them on CONNECTION_OPEN; the rest of READY
    /// (server settings included) mustn't drop them, and the next READY
    /// starts over.
    #[test]
    fn threads_you_are_in_from_ready_stay_listed() {
        let ready = |member: bool| {
            let mut joined = json!({ "id": "20", "type": 11, "name": "added by a bot", "parent_id": "11" });
            if member {
                joined["member"] = json!({ "flags": 1, "muted": false, "join_timestamp": "2026-12-06T05:00:00+00:00" });
            }
            json!({
                "user": { "id": "1", "username": "me" },
                "guilds": [{
                    "id": "500", "properties": { "name": "S" }, "roles": [],
                    "channels": [{ "id": "11", "type": 0, "name": "general", "position": 0 }],
                    "threads": [joined, { "id": "21", "type": 11, "name": "not yours", "parent_id": "11" }],
                }],
                "user_guild_settings": { "version": 1, "partial": false, "entries": [{ "guild_id": "500", "muted": false }] },
            })
        };
        let mut store = Store::default();
        store.load_ready(&ready(true));
        assert!(store.joined_threads.contains(&Id(20)) && !store.joined_threads.contains(&Id(21)));
        assert_eq!(rows(&store, Id(500)), ["general", "  added by a bot"]);
        store.load_ready(&ready(false));
        assert!(store.joined_threads.is_empty(), "a new READY replaces the old memberships");
        assert_eq!(rows(&store, Id(500)), ["general"]);
    }

    /// A server out of reach is one of yours until you leave it, or a new session no longer
    /// lists it.
    #[test]
    fn a_server_out_of_reach_goes_when_you_do() {
        let ready = |servers: Value| json!({ "user": { "id": "1", "username": "me" }, "guilds": servers });
        let out = || json!([{ "id": "500", "unavailable": true }]);
        let mut store = Store::default();
        store.load_ready(&ready(out()));
        assert!(store.unavailable_guilds.contains(&Id(500)));
        store.load_ready(&ready(json!([])));
        assert!(store.unavailable_guilds.is_empty());
        store.load_ready(&ready(out()));
        store.remove_guild(Id(500));
        assert!(store.unavailable_guilds.is_empty());
    }

    /// `gateway::parse_ready` keeps guild `threads` for live `READY` and cached
    /// snapshots so `load_ready` lists joined threads under their channel.
    #[test]
    fn threads_from_parsed_ready_stay_listed() {
        let raw = json!({
            "user": { "id": "1", "username": "me" },
            "guilds": [{
                "id": "500", "properties": { "name": "S" }, "roles": [],
                "channels": [{ "id": "11", "type": 0, "name": "general", "position": 0 }],
                "threads": [
                    {
                        "id": "20", "type": 11, "name": "active thread", "parent_id": "11",
                        "thread_metadata": { "archived": false },
                        "member": { "flags": 1, "muted": false, "join_timestamp": "2026-12-06T05:00:00+00:00" },
                    },
                    { "id": "21", "type": 11, "name": "not joined", "parent_id": "11" },
                ],
            }],
        });
        let parsed = discord::gateway::parse_ready(&raw.to_string()).unwrap();
        let snapshot = discord::gateway::parse_ready(&parsed.to_string()).unwrap();
        let mut store = Store::default();
        store.load_ready(&snapshot);
        assert!(store.joined_threads.contains(&Id(20)) && !store.joined_threads.contains(&Id(21)));
        assert_eq!(rows(&store, Id(500)), ["general", "  active thread"]);
    }

    /// Your own activities come from your sessions, as in Discord web (no
    /// presence update is sent about yourself): what this session shares,
    /// then the other active session's (its custom status aside), one game.
    #[test]
    fn your_own_activities_come_from_your_sessions() {
        let mut store = Store::default();
        let game = |id: &str, name: &str| json!({ "type": 0, "name": name, "application_id": id });
        let custom = json!({ "type": 4, "name": "Custom Status", "state": "hi" });
        let spotify = json!({ "type": 2, "name": "Spotify", "details": "Song" });
        store.load_ready(&json!({
            "user": { "id": "1", "username": "me" },
            "session_id": "mine",
            "sessions": [
                { "session_id": "all", "status": "online", "activities": [game("9", "Everything")] },
                { "session_id": "mine", "status": "online", "activities": [custom.clone(), spotify.clone()] },
            ],
        }));
        let names = |store: &Store| store.activities_of(Id(1)).iter().map(|a| a.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&store), ["Custom Status", "Spotify"], "not the combined \"all\" session");

        // The desktop app plays a game; RustCord's own Rich Presence has one too.
        store.sessions_replace(&json!([
            { "session_id": "all", "status": "dnd", "activities": [] },
            { "session_id": "mine", "status": "dnd", "activities": [custom.clone(), game("7", "Mine"), spotify.clone()] },
            { "session_id": "phone", "status": "dnd", "activities": [] },
            { "session_id": "desktop", "status": "dnd", "active": true, "activities": [{ "type": 4, "name": "Custom Status", "state": "other" }, game("8", "Theirs"), spotify] },
        ]));
        assert_eq!(names(&store), ["Custom Status", "Mine", "Spotify"], "one game, the same song once, their custom status left out");

        // Invisible: only the other session's.
        store.sessions_replace(&json!([
            { "session_id": "all", "status": "invisible" },
            { "session_id": "mine", "status": "invisible", "activities": [game("7", "Mine")] },
            { "session_id": "desktop", "status": "invisible", "active": true, "activities": [game("8", "Theirs")] },
        ]));
        assert_eq!(names(&store), ["Theirs"]);
        store.sessions_replace(&json!([{ "session_id": "all", "status": "online" }]));
        assert!(store.activities_of(Id(1)).is_empty(), "the game ended");
        assert!(store.activities_of(Id(2)).is_empty());
    }

    #[test]
    fn viewing_as_a_role_swaps_your_permissions_for_that_roles() {
        let gid = Id(500);
        let view = permissions::VIEW_CHANNEL;
        let mut store = Store { me: Some(serde_json::from_value(json!({ "id": "7", "username": "me" })).unwrap()), ..Store::default() };
        let guild = json!({ "id": "500", "name": "g", "owner_id": "7", "roles": [
            { "id": "500", "name": "@everyone", "permissions": "0", "position": 0 },
            { "id": "600", "name": "mods", "permissions": view.to_string(), "position": 1 },
        ] });
        store.guilds.insert(gid, GuildState { guild: serde_json::from_value(guild).unwrap(), channels: vec![] });
        store.my_roles.insert(gid, vec![]);
        // Your own member overwrite must not leak into the preview.
        let ch: Channel = serde_json::from_value(json!({ "id": "20", "guild_id": "500", "type": 0, "permission_overwrites": [
            { "id": "7", "type": 1, "allow": view.to_string(), "deny": "0" },
        ] }))
        .unwrap();

        store.set_view_as(gid, Some(vec![]));
        assert_eq!(store.base_perms(gid), Some(0));
        assert_eq!(store.guild_perms(gid), 0);
        assert!(!store.can_view(&ch));
        assert_eq!(store.my_top_role(gid), RoleRank::NONE, "an owner's rights stay out of it too");

        store.set_view_as(gid, Some(vec![Id(600)]));
        assert!(store.can_view(&ch));
        assert_eq!(store.my_top_role(gid), RoleRank::new(1, Id(600)));
        assert_eq!(store.own_top_role(gid), RoleRank::OWNER);

        // A role that is gone only leaves the ones you view the server as.
        store.remove_role(&json!({ "guild_id": "500", "role_id": "600" }));
        assert_eq!(store.viewed_roles(gid), Some(&[][..]));
        assert!(!store.can_view(&ch));

        store.set_view_as(gid, None);
        assert_eq!(store.guild_perms(gid), u64::MAX);
        assert_eq!(store.my_top_role(gid), RoleRank::OWNER);
    }

    #[test]
    fn several_roles_viewed_at_once_add_up() {
        let (gid, other) = (Id(500), Id(501));
        let (view, send) = (permissions::VIEW_CHANNEL, permissions::SEND_MESSAGES);
        let mut store = Store { me: Some(serde_json::from_value(json!({ "id": "7", "username": "me" })).unwrap()), ..Store::default() };
        for g in [gid, other] {
            let guild = json!({ "id": g.to_string(), "name": "g", "owner_id": "7", "roles": [
                { "id": g.to_string(), "name": "@everyone", "permissions": "0", "position": 0 },
                { "id": "600", "name": "readers", "permissions": view.to_string(), "position": 1 },
                { "id": "601", "name": "writers", "permissions": send.to_string(), "position": 2 },
            ] });
            store.guilds.insert(g, GuildState { guild: serde_json::from_value(guild).unwrap(), channels: vec![] });
        }
        store.set_view_as(gid, Some(vec![Id(600)]));
        assert_eq!(store.guild_perms(gid), view);
        store.set_view_as(gid, Some(vec![Id(600), Id(601)]));
        assert_eq!(store.guild_perms(gid), view | send);
        assert_eq!(store.my_top_role(gid), RoleRank::new(2, Id(601)));
        assert_eq!(store.guild_perms(other), u64::MAX, "another server stays as it is for you");
    }

    /// A preview outlives a new session, but not what it was of.
    #[test]
    fn a_new_session_ends_the_preview_of_what_is_gone() {
        let (here, gone) = (Id(500), Id(501));
        let role = |id: u64| json!({ "id": id.to_string(), "name": "r", "permissions": "0", "position": 1 });
        let guild = |id: Id, roles: Vec<Value>| json!({ "id": id.to_string(), "properties": { "name": "S", "owner_id": "1" }, "roles": roles, "channels": [] });
        let ready = |guilds: Vec<Value>| json!({ "user": { "id": "1", "username": "me" }, "guilds": guilds });
        let mut store = Store::default();
        store.load_ready(&ready(vec![guild(here, vec![role(600), role(601)]), guild(gone, vec![])]));
        store.set_view_as(here, Some(vec![Id(600), Id(601)]));
        store.set_view_as(gone, Some(vec![]));
        store.load_ready(&ready(vec![guild(here, vec![role(601)])]));
        assert_eq!(store.viewed_roles(here), Some(&[Id(601)][..]));
        assert_eq!(store.viewed_roles(gone), None);
    }

    /// An app's menu can have people picked that you never met.
    #[test]
    fn the_people_an_apps_menu_names_are_known() {
        let (gid, ch) = (Id(500), Id(20));
        let mut store = Store { me: read(&json!({ "id": "7", "username": "me" })), ..Store::default() };
        store.channels.insert(ch, read(&json!({ "id": "20", "guild_id": "500", "type": 0 })).unwrap());
        let message = |id: u64, who: u64| {
            let who = who.to_string();
            let user = |name: &str| json!({ "id": who, "username": name });
            let m = json!({ "id": id.to_string(), "channel_id": "20", "author": { "id": "9", "username": "bot" },
                "resolved": { "users": { &who: user("ferris") }, "members": { &who: { "nick": "Crab", "roles": ["600"] } } } });
            read::<Message>(&m).unwrap()
        };
        store.add_page(ch, Page::Latest, 50, vec![message(1, 40)]);
        store.insert_message(message(2, 41));
        store.insert_message(message(3, 7));
        for who in [Id(40), Id(41)] {
            assert_eq!(store.users[&who].username, "ferris");
            assert_eq!(store.members[&(gid, who)].nick.as_deref(), Some("Crab"));
        }
        assert!(!store.users.contains_key(&Id(7)), "not what it says of yourself");
        // What was heard of someone before is newer than an old message.
        store.remember_member(gid, &json!({ "user": { "id": "42" }, "nick": "Captain", "roles": [] }));
        store.users.insert(Id(42), read(&json!({ "id": "42", "username": "clippy" })).unwrap());
        store.insert_message(message(4, 42));
        assert_eq!(store.users[&Id(42)].username, "clippy");
        assert_eq!(store.members[&(gid, Id(42))].nick.as_deref(), Some("Captain"));
        assert!(store.messages[&ch].list.iter().all(|m| m.resolved.is_none()), "kept once");
    }

    #[test]
    fn a_lurker_may_only_see_and_read() {
        let gid = Id(500);
        let (view, send) = (permissions::VIEW_CHANNEL, permissions::SEND_MESSAGES);
        let mut store = Store { me: Some(serde_json::from_value(json!({ "id": "7", "username": "me" })).unwrap()), ..Store::default() };
        let everyone = (view | send | 1 << 6).to_string();
        let guild = json!({ "id": "500", "name": "g", "owner_id": "1", "roles": [{ "id": "500", "name": "@everyone", "permissions": everyone, "position": 0 }] });
        store.guilds.insert(gid, GuildState { guild: serde_json::from_value(guild).unwrap(), channels: vec![] });
        let open: Channel = serde_json::from_value(json!({ "id": "20", "guild_id": "500", "type": 0 })).unwrap();
        let hidden: Channel = serde_json::from_value(json!({ "id": "21", "guild_id": "500", "type": 0, "permission_overwrites": [
            { "id": "500", "type": 0, "allow": "0", "deny": view.to_string() },
        ] }))
        .unwrap();
        // Previewing (no member, so no roles of your own): @everyone's, masked.
        store.lurking.insert(gid);
        assert!(store.can_view(&open) && !store.can_view(&hidden));
        assert!(!store.can_send(&open) && !store.can_add_reactions(&open));
        // Joined: your roles count again, and nothing is masked.
        store.lurking.remove(&gid);
        store.my_roles.insert(gid, vec![]);
        assert!(store.can_send(&open));
    }

    /// Discord's crown rule: the owner has it unless a role with
    /// Administrator is displayed separately, even one nobody has.
    #[test]
    fn the_owner_loses_the_crown_to_a_hoisted_admin_role() {
        let crowned = |roles: serde_json::Value| {
            let mut store = Store::default();
            store.load_ready(&json!({
                "user": { "id": "1", "username": "me" },
                "guilds": [{ "id": "500", "properties": { "name": "S", "owner_id": "2" }, "roles": roles, "channels": [] }],
            }));
            store.crowned_owner(Id(500))
        };
        let admin = (1u64 << 3).to_string();
        assert_eq!(crowned(json!([])), Some(Id(2)));
        assert_eq!(crowned(json!([{ "id": "7", "name": "Mods", "hoist": true, "permissions": "8192" }])), Some(Id(2)), "hoisted, not admin");
        assert_eq!(crowned(json!([{ "id": "7", "name": "Admin", "hoist": false, "permissions": admin }])), Some(Id(2)), "admin, not hoisted");
        assert_eq!(crowned(json!([{ "id": "7", "name": "Admin", "hoist": true, "permissions": admin }])), None);
    }

    /// The compact READY (IDENTIFY with capabilities): everyone once in
    /// `users` and named by ID elsewhere, your own members in `merged_members`,
    /// a server's details under `properties`, read states that aren't
    /// channels, and no settings but the account's own (already in `folders`).
    #[test]
    fn the_compact_ready_loads_like_the_classic_one() {
        let mut store = Store::default();
        store.folders = vec![discord::settings_proto::Folder { guild_ids: vec![Id(600)], ..Default::default() }];
        let third = json!({ "id": "700", "properties": { "name": "Third" }, "roles": [], "channels": [] });
        store.load_ready(&json!({
            "user": { "id": "1", "username": "me" },
            "users": [{ "id": "2", "username": "friend" }, { "id": "3", "username": "stranger" }],
            "guilds": [
                { "id": "500", "properties": { "name": "First", "owner_id": "2" }, "roles": [], "channels": [{ "id": "10", "type": 0, "name": "general" }] },
                { "id": "600", "properties": { "name": "Second" }, "roles": [], "channels": [] },
                third,
            ],
            "merged_members": [[{ "user_id": "1", "roles": ["700"] }], [{ "user_id": "1", "roles": [] }], []],
            "private_channels": [{ "id": "20", "type": 1, "recipient_ids": ["2"] }],
            "relationships": [{ "id": "2", "type": 1, "user_id": "2" }],
            "read_state": { "version": 3, "partial": false, "entries": [
                { "id": "10", "read_state_type": 0, "last_message_id": "99", "mention_count": 2 },
                // A server's events: not a channel.
                { "id": "500", "read_state_type": 1, "last_acked_id": 0, "badge_count": 4 },
            ] },
            "user_guild_settings": { "version": 1, "partial": false, "entries": [{ "guild_id": "600", "muted": true }] },
        }));
        assert_eq!(store.guild_order, [Id(700), Id(500), Id(600)], "servers in no folder on top (the last listed first), then the folders'");
        assert_eq!(store.guilds[&Id(500)].guild.name, "First");
        assert_eq!(store.guilds[&Id(500)].guild.owner_id, Some(Id(2)));
        assert_eq!(store.my_roles[&Id(500)], [Id(700)]);
        assert_eq!(store.channels[&Id(20)].recipients[0].username, "friend");
        assert_eq!(store.relationships[&Id(2)].user.as_ref().map(|u| u.username.as_str()), Some("friend"));
        assert_eq!(store.read_states[&Id(10)].mentions, 2);
        assert!(!store.read_states.contains_key(&Id(500)));
        assert!(store.muted_guilds.contains(&Id(600)));
    }

    /// PASSIVE_UPDATE_V2 carries a closed server's news in one event.
    #[test]
    fn a_passive_update_moves_unread_marks_and_voice() {
        let mut store = Store::default();
        store.upsert_guild(&json!({ "id": "500", "name": "S", "channels": [
            { "id": "10", "type": 0, "name": "general", "last_message_id": "5" },
            { "id": "11", "type": 2, "name": "Voice" },
        ] }));
        store.upsert_guild(&json!({ "id": "600", "name": "T", "channels": [{ "id": "12", "type": 2, "name": "Voice" }] }));
        store.voice_state_update(&json!({ "user_id": "2", "channel_id": "11" }));
        store.voice_state_update(&json!({ "user_id": "3", "channel_id": "12" }));
        store.passive_update(&json!({
            "guild_id": "500",
            "updated_channels": [{ "id": "10", "last_message_id": "9" }],
            "updated_voice_states": [{ "user_id": "4", "channel_id": "11", "self_mute": true }],
            // 3 is in the other server's call, which this event isn't about.
            "removed_voice_states": ["2", "3"],
            "updated_members": [{ "user": { "id": "4", "username": "four" }, "nick": "Four", "roles": [] }],
        }));
        assert_eq!(store.channels[&Id(10)].last_message_id, Some(Id(9)));
        assert_eq!(store.voice[&Id(11)], [Id(4)]);
        assert_eq!(store.voice[&Id(12)], [Id(3)]);
        assert!(store.voice_flags_in(Id(11), Id(4)).muted);
        assert!(!store.voice_flags.contains_key(&(Id(11), Id(2))) && store.voice_flags.contains_key(&(Id(12), Id(3))));
        assert_eq!(store.members[&(Id(500), Id(4))].nick.as_deref(), Some("Four"));
        assert_eq!(store.users[&Id(4)].username, "four");
    }

    /// A bot can be in a call in every server at once, as Discord keeps one
    /// voice state per server: each server's call lists it with its own
    /// flags, and it leaving one server's call leaves the others alone.
    #[test]
    fn a_bot_is_in_a_call_in_each_server() {
        let mut store = Store::default();
        store.upsert_guild(&json!({ "id": "500", "name": "S", "channels": [{ "id": "11", "type": 2, "name": "Lofi" }] }));
        store.upsert_guild(&json!({ "id": "600", "name": "T", "channels": [
            { "id": "12", "type": 2, "name": "Music" },
            { "id": "13", "type": 2, "name": "Chill" },
        ] }));
        // READY_SUPPLEMENTAL: per server, without the server's id.
        store.voice_state_in(Some(Id(500)), &json!({ "user_id": "7", "channel_id": "11", "self_deaf": true }));
        store.voice_state_in(Some(Id(600)), &json!({ "user_id": "7", "channel_id": "12", "mute": true }));
        assert_eq!(store.voice[&Id(11)], [Id(7)]);
        assert_eq!(store.voice[&Id(12)], [Id(7)]);
        assert!(store.voice_flags_in(Id(11), Id(7)).deafened && !store.voice_flags_in(Id(11), Id(7)).server_mute);
        assert!(store.voice_flags_in(Id(12), Id(7)).server_mute && !store.voice_flags_in(Id(12), Id(7)).deafened);

        // Moving within a server moves it there only.
        store.voice_state_update(&json!({ "guild_id": "600", "user_id": "7", "channel_id": "13" }));
        assert!(!store.voice.contains_key(&Id(12)) && !store.voice_flags.contains_key(&(Id(12), Id(7))));
        assert_eq!(store.voice[&Id(13)], [Id(7)]);
        assert_eq!(store.voice[&Id(11)], [Id(7)]);

        // Leaving one server's call.
        store.voice_state_update(&json!({ "guild_id": "600", "user_id": "7", "channel_id": null }));
        assert!(!store.voice.contains_key(&Id(13)));
        assert_eq!(store.voice[&Id(11)], [Id(7)]);
        assert!(store.voice_flags_in(Id(11), Id(7)).deafened);

        // And the other one, in a passive update.
        store.passive_update(&json!({ "guild_id": "500", "removed_voice_states": ["7"] }));
        assert!(store.voice.is_empty() && store.voice_flags.is_empty());
    }

    /// Someone who went offline in one server and is online in another's
    /// member list was shown as offline: the list's word counted for nothing
    /// once a PRESENCE_UPDATE had come.
    #[test]
    fn a_member_list_tells_that_someone_is_back_online() {
        let mut store = Store::default();
        let presence = |status: &str, at: u64| json!({ "user": { "id": "1" }, "status": status, "activities": [], "client_status": {}, "processed_at_timestamp": at });
        let list = |op: &str, status: &str, at: u64| {
            let item = json!({ "member": { "user": { "id": "1", "username": "alice" }, "roles": [], "presence": presence(status, at) } });
            json!({ "guild_id": "600", "id": "everyone", "member_count": 1, "online_count": 1,
                "ops": [if op == "SYNC" { json!({ "op": "SYNC", "range": [0, 99], "items": [item] }) } else { json!({ "op": op, "index": 0, "item": item }) }] })
        };
        store.presence_update(Some(Id(500)), &presence("online", 5));
        store.presence_update(Some(Id(500)), &presence("offline", 7));
        assert_eq!(store.status_of(Id(1)), "offline");
        store.member_list_update(&list("SYNC", "online", 9));
        assert_eq!(store.status_of(Id(1)), "online");
        store.member_list_update(&list("UPDATE", "idle", 11));
        assert_eq!(store.status_of(Id(1)), "idle");
        // A friend's status, all sent anew, and a server that's gone.
        store.presences_replace(&json!([presence("dnd", 12)]));
        assert_eq!(store.status_of(Id(1)), "dnd");
        store.presences_replace(&json!([]));
        assert_eq!(store.status_of(Id(1)), "idle");
        store.remove_guild(Id(600));
        assert_eq!(store.status_of(Id(1)), "offline");
    }

    /// A Stage's voice states read as Discord web reads them, and its
    /// instances come and go with the gateway.
    #[test]
    fn stage_roles_and_instances() {
        let mut store = Store::default();
        let state = |user: u64, suppress: bool, hand: Option<&str>| json!({ "guild_id": "1", "channel_id": "5", "user_id": user.to_string(), "suppress": suppress, "request_to_speak_timestamp": hand });
        store.voice_state_update(&state(10, true, None));
        store.voice_state_update(&state(11, true, Some("2026-12-14T08:00:00.000Z")));
        store.voice_state_update(&state(12, false, Some("2026-12-14T08:01:00.000Z")));
        store.voice_state_update(&state(13, false, None));
        let role = |s: &Store, u: u64| s.voice_flags_in(Id(5), Id(u)).stage_role();
        assert_eq!(role(&store, 10), StageRole::Audience);
        assert_eq!(role(&store, 11), StageRole::Requested);
        assert_eq!(role(&store, 12), StageRole::Invited);
        assert_eq!(role(&store, 13), StageRole::Speaker);
        assert!(store.voice_flags_in(Id(5), Id(11)).hand_at < store.voice_flags_in(Id(5), Id(12)).hand_at);
        store.stage_instance_update(&json!({ "id": "7", "guild_id": "1", "channel_id": "5", "topic": "Q&A", "privacy_level": 2 }));
        assert_eq!(store.stage_instances.get(&Id(5)).map(|s| s.topic.as_str()), Some("Q&A"));
        store.stage_instance_delete(&json!({ "id": "7", "guild_id": "1", "channel_id": "5" }));
        assert!(store.stage_instances.is_empty());
    }

    /// Discord web's send checks, in its notice order.
    #[test]
    fn send_gates_follow_discord() {
        let mut store = Store::default();
        // An account made at 2026-12-14 00:00 UTC (id from its time).
        let made = 1_765_670_400_000_u64;
        let me = Id((made - 1_420_070_400_000) << 22);
        store.me = Some(User { id: me, username: "me".into(), ..Default::default() });
        store.account_checks = Some(AccountChecks { verified: true, claimed: true, phone: false });
        store.upsert_guild(&json!({ "id": "500", "name": "S", "owner_id": "1", "verification_level": 3, "features": ["MEMBER_VERIFICATION_GATE_ENABLED"],
            "roles": [{ "id": "500", "name": "@everyone" }, { "id": "600", "name": "Bot", "managed": true }, { "id": "700", "name": "Fan" }] }));
        let joined = made as i64 + 60 * 60_000;
        let member = |pending: bool, roles: &[&str]| json!({ "guild_id": "500", "user": { "id": me.to_string() }, "roles": roles, "pending": pending, "joined_at": chrono::DateTime::from_timestamp_millis(joined).unwrap().to_rfc3339() });
        store.member_update(&member(true, &[]));
        let g = Id(500);
        assert_eq!(store.send_gate(g, joined), Some(SendGate::Screening));
        store.join_request_update(&json!({ "guild_id": "500", "user_id": me.to_string(), "application_status": "SUBMITTED" }));
        assert_eq!(store.send_gate(g, joined), Some(SendGate::Submitted));
        store.member_update(&member(false, &[]));
        // Ten minutes from joining; the account's five are long gone.
        assert_eq!(store.send_gate(g, joined + 1000), Some(SendGate::NewMember(joined + 10 * 60_000)));
        assert_eq!(store.send_gate(g, joined + 10 * 60_000), None);
        // A role of your own skips the checks; a bot's managed one doesn't.
        store.member_update(&member(false, &["600"]));
        assert!(store.send_gate(g, joined + 1000).is_some());
        store.member_update(&member(false, &["700"]));
        assert_eq!(store.send_gate(g, joined + 1000), None);
        // An unverified email comes before the wait; no email at all first.
        store.member_update(&member(false, &[]));
        store.account_checks = Some(AccountChecks { verified: false, claimed: true, phone: false });
        assert_eq!(store.send_gate(g, joined + 1000), Some(SendGate::Email));
        store.account_checks = Some(AccountChecks { verified: false, claimed: false, phone: false });
        assert_eq!(store.send_gate(g, joined + 1000), Some(SendGate::NotClaimed));
        // A phone number passes it all; so does owning the server.
        store.account_checks = Some(AccountChecks { verified: false, claimed: true, phone: true });
        assert_eq!(store.send_gate(g, joined + 1000), None);
        store.account_checks = Some(AccountChecks { verified: false, claimed: false, phone: false });
        store.guild_update(&json!({ "id": "500", "owner_id": me.to_string() }));
        assert_eq!(store.send_gate(g, joined + 1000), None);
    }

    /// A thread you never joined doesn't light up its server; one you're in does.
    #[test]
    fn only_joined_threads_make_a_server_unread() {
        let mut store = Store::default();
        store.upsert_guild(&json!({ "id": "500", "name": "S",
            "channels": [{ "id": "10", "type": 0, "name": "general", "last_message_id": "5" }],
            "threads": [{ "id": "20", "type": 11, "name": "t", "parent_id": "10", "last_message_id": "9" }],
        }));
        store.read_states.insert(Id(10), ReadState { last_read: Some(Id(5)), ..Default::default() });
        assert!(!store.guild_unread(Id(500)));
        store.upsert_channel(&json!({ "id": "20", "type": 11, "name": "t", "guild_id": "500", "parent_id": "10", "last_message_id": "9", "member": {} }));
        assert!(store.guild_unread(Id(500)));
    }

    /// A forum is unread from its newest post on, and says how many are new to
    /// you. Looking at it reads it, but they stay marked until you leave.
    #[test]
    fn a_forum_counts_its_new_posts() {
        const FORUM: Id = Id(10);
        let at = |ms: u64| Id::from_timestamp_ms(1_800_000_000_000 + ms);
        let post = |id: Id, owner: &str| json!({ "id": id.to_string(), "type": 11, "name": "p", "guild_id": "500", "parent_id": "10", "owner_id": owner, "last_message_id": id.to_string() });
        let news = |s: &Store| s.forum_news(&s.channels[&FORUM]);
        let mut store = Store { me: Some(User { id: Id(1), ..Default::default() }), ..Default::default() };
        store.upsert_guild(&json!({ "id": "500", "name": "S", "channels": [{ "id": "10", "type": 15, "name": "ideas", "last_message_id": at(2).to_string() }] }));
        store.read_states.insert(FORUM, ReadState { last_read: Some(at(5)), ..Default::default() });
        assert!(!store.guild_unread(Id(500)));

        store.thread_list_sync(&json!({ "guild_id": "500", "threads": [post(at(2), "2"), post(at(10), "2"), post(at(11), "2")] }));
        assert_eq!(news(&store), ForumNews { new: 2, active: 2 });
        assert!(store.is_unread(FORUM) && store.guild_unread(Id(500)));
        // Opened one by one, the forum is read with the last of them.
        store.mark_read(at(10)).unwrap();
        assert_eq!((news(&store), store.forum_done(at(10))), (ForumNews { new: 1, active: 1 }, None));
        store.mark_read(at(11)).unwrap();
        assert_eq!((news(&store), store.forum_done(at(11))), (ForumNews::default(), Some(FORUM)));
        assert_eq!(store.mark_read(FORUM).unwrap().msg, at(11));
        assert!(!store.is_unread(FORUM) && store.forum_done(at(11)).is_none());

        // Looking at the forum: what was new stays so until you leave.
        store.upsert_channel(&post(at(20), "2"));
        store.post_made(&post(at(20), "2"));
        store.channel_opened(Some(FORUM));
        assert_eq!(store.mark_forum_read(FORUM, at(30)).unwrap().msg, at(30));
        assert!(!store.is_unread(FORUM) && store.mark_forum_read(FORUM, at(31)).is_none());
        assert!(store.post_is_new(&store.channels[&at(20)]) && store.post_unread(&store.channels[&at(20)]) && !store.post_is_new(&store.channels[&at(2)]));
        assert_eq!(news(&store), ForumNews { new: 1, active: 0 });
        store.channel_opened(None);
        assert_eq!(news(&store), ForumNews::default());

        // An old post goes on: said in grey, the forum itself isn't unread.
        store.channels.get_mut(&at(2)).unwrap().last_message_id = Some(at(40));
        assert_eq!(news(&store), ForumNews { new: 0, active: 1 });
        assert!(!store.is_unread(FORUM));
        store.mark_forum_read(FORUM, at(50)).unwrap();
        // Your own post isn't news.
        store.post_made(&post(at(60), "1"));
        assert!(!store.is_unread(FORUM));

        // Never looked at: what was made since you joined the server.
        store.read_states.remove(&FORUM);
        store.my_member.insert(Id(500), MyMember { joined_ms: 1_800_000_000_015, ..Default::default() });
        assert_eq!(news(&store), ForumNews { new: 1, active: 0 });
        assert!(store.is_unread(FORUM));
        store.my_member.get_mut(&Id(500)).unwrap().joined_ms += 1000;
        assert!(!store.is_unread(FORUM));
    }

    /// Notification settings decide alerts as in Discord: the channel's level,
    /// else its category's, else the server's (then its default); Suppress
    /// @everyone stops those pings; a muted category mutes its channels, a timed
    /// mute that ran out doesn't count, and a DM muted in Discord stays quiet.
    #[test]
    fn notification_settings_decide_alerts_like_discord() {
        let mut store = Store::default();
        store.me = Some(User { id: Id(1), ..Default::default() });
        store.upsert_guild(&json!({ "id": "500", "name": "S", "default_message_notifications": 1, "channels": [
            { "id": "30", "type": 4, "name": "cat" },
            { "id": "10", "type": 0, "name": "a", "parent_id": "30" },
            { "id": "11", "type": 0, "name": "b" },
        ] }));
        let msg = |ch: &str, everyone: bool, mention_me: bool| {
            Message::deserialize(&json!({
                "id": "99", "channel_id": ch, "guild_id": if ch == "40" { Value::Null } else { json!("500") },
                "author": { "id": "2", "username": "a" }, "content": "hi", "timestamp": "2026-01-01T00:00:00+00:00",
                "mention_everyone": everyone, "mentions": if mention_me { json!([{ "id": "1", "username": "me" }]) } else { json!([]) },
            }))
            .unwrap()
        };
        // The server's default: only @mentions.
        assert!(!store.should_alert(&msg("11", false, false)));
        assert!(store.should_alert(&msg("11", false, true)));
        // "All Messages" on the category reaches its channel, not the other one.
        store.apply_guild_settings(&json!({ "guild_id": "500", "message_notifications": 3, "channel_overrides": [{ "channel_id": "30", "message_notifications": 0 }] }));
        assert!(store.should_alert(&msg("10", false, false)));
        assert!(!store.should_alert(&msg("11", false, false)));
        // @everyone pings until the server suppresses it.
        assert!(store.should_alert(&msg("11", true, false)));
        store.apply_guild_settings(&json!({ "guild_id": "500", "suppress_everyone": true, "channel_overrides": [] }));
        assert!(!store.pings_me(&msg("11", true, false)) && !store.should_alert(&msg("11", true, false)));
        // A muted category mutes its channel; once its timed mute has run out, it doesn't.
        store.apply_guild_settings(&json!({ "guild_id": "500", "channel_overrides": [{ "channel_id": "30", "muted": true, "mute_config": { "end_time": "2999-01-01T00:00:00+00:00" } }] }));
        assert!(store.channel_muted(Id(10)) && !store.should_alert(&msg("10", false, true)));
        store.apply_guild_settings(&json!({ "guild_id": "500", "channel_overrides": [{ "channel_id": "30", "muted": true, "mute_config": { "end_time": "2000-01-01T00:00:00+00:00" } }] }));
        assert!(!store.channel_muted(Id(10)));
        // A DM pings you with every message until it is muted in Discord's
        // private settings; then only a real mention counts, and nothing alerts.
        assert!(store.pings_me(&msg("40", false, false)));
        store.apply_guild_settings(&json!({ "guild_id": null, "channel_overrides": [{ "channel_id": "40", "muted": true }] }));
        assert!(!store.should_alert(&msg("40", false, false)));
        assert!(!store.pings_me(&msg("40", false, false)) && store.pings_me(&msg("40", false, true)));
    }

    /// Unmuted on another device, a channel is only missing from the settings
    /// Discord sends, for a server and for DMs.
    #[test]
    fn a_channel_unmuted_on_another_device_is_unmuted_here() {
        let mut store = Store::default();
        store.upsert_guild(&json!({ "id": "500", "name": "S", "channels": [
            { "id": "10", "type": 0, "name": "a" },
            { "id": "11", "type": 0, "name": "b" },
        ] }));
        let muted = |id: &str| json!({ "channel_id": id, "muted": true, "message_notifications": 2 });
        store.apply_guild_settings(&json!({ "guild_id": "500", "channel_overrides": [muted("10"), muted("11")] }));
        store.apply_guild_settings(&json!({ "guild_id": null, "channel_overrides": [muted("40")] }));
        store.apply_guild_settings(&json!({ "guild_id": "500", "channel_overrides": [muted("11")] }));
        assert!(!store.channel_muted(Id(10)) && !store.channel_notify.contains_key(&Id(10)));
        assert!(store.channel_muted(Id(11)), "still in the list");
        assert!(store.muted_channels.contains(&Id(40)), "a server's settings leave DMs alone");
        store.apply_guild_settings(&json!({ "guild_id": null, "channel_overrides": [] }));
        assert!(!store.muted_channels.contains(&Id(40)));
        assert!(store.channel_muted(Id(11)), "and the other way round");
        // Settings without the list say nothing about channels.
        store.apply_guild_settings(&json!({ "guild_id": "500", "muted": false }));
        assert!(store.channel_muted(Id(11)));
    }

    /// Voice channel statuses and calls, as Discord's stores keep them.
    #[test]
    fn people_in_a_voice_channel_are_listed_by_name() {
        let (mut store, _) = listed_server();
        let channel = Id(13);
        for (id, name, nick, live) in [(1, "zoe", None, false), (2, "ben", Some("Yan"), false), (3, "Anna", None, false), (4, "carl", None, true), (5, "anna", None, false)] {
            store.voice_state_update(&json!({
                "guild_id": "500", "channel_id": "13", "user_id": id.to_string(), "self_stream": live,
                "member": { "nick": nick, "roles": [], "user": { "id": id.to_string(), "username": name } },
            }));
        }
        assert_eq!(store.voice_order(channel), [4, 3, 5, 2, 1].map(Id), "live first, then by name or nickname, the same name by ID");
        assert!(store.voice_order(Id(14)).is_empty());
    }

    #[test]
    fn voice_channel_statuses_and_calls() {
        let mut store = Store::default();
        store.upsert_guild(&json!({ "id": "500", "name": "S", "channels": [
            { "id": "11", "type": 2, "name": "Voice" },
            { "id": "12", "type": 2, "name": "Other" },
        ] }));
        let voice = |store: &Store, id: u64| store.channels[&Id(id)].clone();
        store.channel_info(&json!({ "guild_id": "500", "channels": [
            { "id": "11", "status": "gaming <:pog:123> <3", "voice_start_time": 1_764_900_000 },
            { "id": "12", "status": null, "voice_start_time": null },
        ] }));
        assert_eq!(store.voice_status_of(&voice(&store, 11)), Some("gaming :pog: <3"));
        assert_eq!(store.voice_status_raw(&voice(&store, 11)), Some("gaming <:pog:123> <3"));
        assert_eq!(store.voice_started_at(&voice(&store, 11)), Some(1_764_900_000));
        assert_eq!(store.voice_started_at(&voice(&store, 12)), None);
        store.voice_start_time_update(&json!({ "id": "12", "guild_id": "500", "voice_start_time": 1_764_900_060 }));
        assert_eq!(store.voice_started_at(&voice(&store, 12)), Some(1_764_900_060));
        store.voice_status_update(&json!({ "id": "11", "guild_id": "500", "status": "" }));
        store.voice_status_update(&json!({ "id": "12", "guild_id": "500", "status": "<a:dance:9>" }));
        assert_eq!(store.voice_status_of(&voice(&store, 11)), None);
        assert_eq!(store.voice_status_of(&voice(&store, 12)), Some(":dance:"));
        store.voice_start_time_update(&json!({ "id": "11", "guild_id": "500", "voice_start_time": null }));
        assert_eq!(store.voice_started_at(&voice(&store, 11)), None);
        // A new CHANNEL_INFO replaces that server's.
        store.channel_info(&json!({ "guild_id": "500", "channels": [] }));
        assert_eq!(store.voice_status_of(&voice(&store, 12)), None);
    }

    /// A muted server shows no unread dot, yet its unread channels can be marked read.
    #[test]
    fn a_muted_server_can_still_be_marked_read() {
        let mut store = Store::default();
        store.upsert_guild(&json!({ "id": "500", "name": "S",
            "channels": [{ "id": "10", "type": 0, "name": "general", "last_message_id": "9" }],
        }));
        store.read_states.insert(Id(10), ReadState { last_read: Some(Id(5)), ..Default::default() });
        store.apply_guild_settings(&json!({ "guild_id": "500", "muted": true, "channel_overrides": [] }));
        assert!(!store.guild_unread(Id(500)));
        assert!(store.guild_has_unread(Id(500)));
        // Read All takes it too: Vencord's marks muted servers as well.
        assert_eq!(store.guilds_to_read(), vec![Id(500)]);
        store.mark_read(Id(10));
        assert!(store.guilds_to_read().is_empty());
    }

    /// A burst of reactions sent as one event counts each person once.
    #[test]
    fn reactions_sent_together_are_each_counted() {
        let mut store = Store::default();
        store.me = Some(User { id: Id(1), ..Default::default() });
        let message = json!({ "id": "30", "channel_id": "10", "author": { "id": "2", "username": "a" }, "content": "hi", "timestamp": "2026-01-01T00:00:00+00:00" });
        store.messages.entry(Id(10)).or_default().loaded = true;
        store.insert_message(Message::deserialize(&message).unwrap());
        store.add_many("MESSAGE_REACTION_ADD_MANY", &json!({
            "channel_id": "10", "message_id": "30",
            "reactions": [{ "users": ["1", "2", "3"], "emoji": { "id": null, "name": "+1" } }, { "users": ["2"], "emoji": { "id": "77", "name": "wave" } }],
        }));
        let reactions = &store.message(Id(10), Id(30)).unwrap().reactions;
        assert_eq!(reactions.iter().map(|r| (r.count, r.me)).collect::<Vec<_>>(), [(3, true), (1, false)]);
    }

    /// An ack's late echo doesn't make a channel you've read unread again;
    /// a manual one ("Mark Unread") still moves the marker back.
    #[test]
    fn late_ack_echo_keeps_channel_read() {
        let mut store = Store::default();
        let ch = Id(11);
        store.message_ack(&json!({ "channel_id": "11", "message_id": "50", "mention_count": 0 }));
        store.message_ack(&json!({ "channel_id": "11", "message_id": "40", "mention_count": 2 }));
        assert_eq!(store.read_states[&ch].last_read, Some(Id(50)));
        assert_eq!(store.read_states[&ch].mentions, 0);
        store.message_ack(&json!({ "channel_id": "11", "message_id": "60", "mention_count": 0 }));
        assert_eq!(store.read_states[&ch].last_read, Some(Id(60)));
        store.message_ack(&json!({ "channel_id": "11", "message_id": "30", "mention_count": 1, "manual": true }));
        assert_eq!(store.read_states[&ch].last_read, Some(Id(30)));
        assert_eq!(store.read_states[&ch].mentions, 1);
    }

    /// What a read mark says: the newest message, whether you were mentioned,
    /// the day you opened the channel, and its kind where Discord has none noted.
    #[test]
    fn read_marks_say_what_discord_webs_say() {
        let mut store = Store::default();
        store.load_ready(&json!({
            "read_state": { "version": 1, "partial": false, "entries": [
                { "id": "10", "last_message_id": "5", "mention_count": 0, "last_viewed": 4000, "flags": 1 },
                { "id": "11", "last_message_id": "5", "mention_count": 2 },
            ] },
        }));
        for (id, kind) in [(10, 0), (11, 0), (12, 1)] {
            let guild_id = Some(Id(500)).filter(|_| kind == 0);
            store.channels.insert(Id(id), Channel { id: Id(id), kind, guild_id, last_message_id: Some(Id(9)), ..Default::default() });
        }
        assert_eq!(store.mark_read(Id(10)), Some(ReadMark { msg: Id(9), mentioned: false, viewed: 4000, flags: None }));
        assert_eq!(store.mark_read(Id(10)), None, "read already");
        store.note_viewed(Id(11), 4017);
        assert_eq!(store.mark_read(Id(11)), Some(ReadMark { msg: Id(9), mentioned: true, viewed: 4017, flags: Some(1) }));
        // A DM Discord sent no read state for.
        assert_eq!(store.mark_read(Id(12)), Some(ReadMark { msg: Id(9), mentioned: false, viewed: 0, flags: Some(0) }));
    }

    #[test]
    fn leaving_group_dm_removes_channel_and_state() {
        let mut store = Store::default();
        store.me = Some(User { id: Id(1), ..Default::default() });
        store.add_private_channel(&json!({
            "id": "30", "type": 1, "last_message_id": "100",
            "recipients": [{ "id": "2", "username": "ferris" }]
        }));
        store.add_private_channel(&json!({
            "id": "31", "type": 3, "name": "crab rave", "last_message_id": "200",
            "recipients": [{ "id": "2", "username": "ferris" }, { "id": "3", "username": "corro" }]
        }));
        let group = Id(31);
        store.pinned_dms.insert(group);
        store.dm_flags.insert(group, DM_PINNED);
        store.messages.entry(group).or_default().loaded = true;
        store.message_ack(&json!({ "channel_id": "31", "message_id": "150", "mention_count": 2, "manual": true }));
        store.typing_start(&json!({ "channel_id": "31", "user_id": "2" }));
        store.voice_state_update(&json!({ "user_id": "2", "channel_id": "31" }));

        assert_eq!(&store.dm_list()[..], [Id(31), Id(30)]);
        store.remove_channel_by_id(group);
        assert!(!store.channels.contains_key(&group));
        assert_eq!(&store.dm_list()[..], [Id(30)]);
        assert!(!store.pinned_dms.contains(&group));
        assert!(!store.dm_flags.contains_key(&group));
        assert!(!store.messages.contains_key(&group));
        assert!(!store.read_states.contains_key(&group));
        assert!(!store.typing.contains_key(&group));
        assert!(!store.voice.contains_key(&group));

        // Idempotent if CHANNEL_DELETE arrives after local removal.
        store.remove_channel_by_id(Id(31));
        assert_eq!(&store.dm_list()[..], [Id(30)]);
    }

    /// The red numbers count mentions the way Discord's do: not from a channel
    /// you can't open (a voice channel needs Connect too), a server's resource
    /// channel, or one RustCord doesn't know; DMs too. Muting and "Show All
    /// Channels" hide none.
    #[test]
    fn badges_count_mentions_like_discord() {
        let mut store = Store::default();
        let (view, connect) = (permissions::VIEW_CHANNEL, 1u64 << 20);
        store.load_ready(&json!({
            "user": { "id": "1", "username": "me" },
            "users": [{ "id": "2", "username": "friend" }],
            "guilds": [{ "id": "500", "properties": { "name": "S", "owner_id": "2" }, "roles": [{ "id": "500", "name": "@everyone", "permissions": (view | connect).to_string(), "position": 0 }], "channels": [
                { "id": "10", "type": 0, "name": "general" },
                { "id": "11", "type": 0, "name": "staff", "permission_overwrites": [{ "id": "500", "type": 0, "allow": "0", "deny": view.to_string() }] },
                { "id": "12", "type": 2, "name": "locked-voice", "permission_overwrites": [{ "id": "500", "type": 0, "allow": "0", "deny": connect.to_string() }] },
                { "id": "13", "type": 2, "name": "voice" },
                { "id": "14", "type": 0, "name": "rules", "flags": 128 },
                { "id": "15", "type": 0, "name": "muted" },
            ] }],
            "merged_members": [[{ "user_id": "1", "roles": [] }]],
            "private_channels": [{ "id": "20", "type": 1, "recipient_ids": ["2"] }],
            "read_state": { "version": 3, "partial": false, "entries": [
                { "id": "10", "read_state_type": 0, "last_message_id": "9", "mention_count": 1 },
                { "id": "11", "read_state_type": 0, "last_message_id": "9", "mention_count": 3 },
                { "id": "12", "read_state_type": 0, "last_message_id": "9", "mention_count": 4 },
                { "id": "13", "read_state_type": 0, "last_message_id": "9", "mention_count": 1 },
                { "id": "14", "read_state_type": 0, "last_message_id": "9", "mention_count": 6 },
                { "id": "15", "read_state_type": 0, "last_message_id": "9", "mention_count": 2 },
                { "id": "20", "read_state_type": 0, "last_message_id": "9", "mention_count": 2 },
                { "id": "30", "read_state_type": 0, "last_message_id": "9", "mention_count": 5 },
            ] },
            "user_guild_settings": { "version": 1, "partial": false, "entries": [{
                "guild_id": "500", "muted": true, "flags": GuildNotify::OPT_IN_CHANNELS_ON,
                "channel_overrides": [{ "channel_id": "15", "muted": true }],
            }] },
        }));
        assert_eq!(store.guild_mentions(Id(500)), 4, "general 1, voice 1, the muted channel's 2");
        assert_eq!(store.badge_mentions(), 6, "the server's 4 and the DM's 2");
    }

    #[test]
    fn a_super_reaction_is_independent_of_the_normal_one() {
        let mut store = Store::default();
        store.me = Some(User { id: Id(1), ..Default::default() });
        store.add_history(Id(9), None, 50, vec![Message { id: Id(50), channel_id: Id(9), ..Default::default() }]);
        let mut event = json!({"channel_id":"9", "message_id":"50", "user_id":"1", "emoji":{"name":"wave"}});
        store.reaction_event("MESSAGE_REACTION_ADD", &event);
        event["type"] = json!(1);
        store.reaction_event("MESSAGE_REACTION_ADD", &event);
        let r = &store.message(Id(9), Id(50)).unwrap().reactions[0];
        assert_eq!((r.normal_count(), r.count_details.burst, r.me, r.me_burst), (1, 1, true, true));
        store.reaction_event("MESSAGE_REACTION_REMOVE", &event);
        let r = &store.message(Id(9), Id(50)).unwrap().reactions[0];
        assert_eq!((r.count, r.count_details.burst, r.me, r.me_burst), (1, 0, true, false));
    }

    #[test]
    fn your_reaction_shows_before_discord_answers() {
        let mut store = Store::default();
        store.me = Some(User { id: Id(1), ..Default::default() });
        let msg = Message { id: Id(50), channel_id: Id(9), ..Default::default() };
        store.add_history(Id(9), None, 50, vec![msg]);
        let crab = ReactionEmoji { name: Some("🦀".into()), ..Default::default() };
        let from = |user: &str| json!({ "channel_id": "9", "message_id": "50", "user_id": user, "emoji": { "name": "🦀" } });
        let shown = |store: &Store| store.message(Id(9), Id(50)).map(|m| m.reactions.iter().map(|r| (r.count, r.me)).collect::<Vec<_>>());

        store.my_reaction(Id(9), Id(50), crab.clone(), true, false);
        assert_eq!(shown(&store), Some(vec![(1, true)]), "shown at once");
        store.reaction_event("MESSAGE_REACTION_ADD", &from("1"));
        assert_eq!(shown(&store), Some(vec![(1, true)]), "the echo changes nothing");
        // Someone else reacts too, then Discord refuses yours: theirs stays.
        store.reaction_event("MESSAGE_REACTION_ADD", &from("2"));
        store.my_reaction(Id(9), Id(50), crab.clone(), false, false);
        assert_eq!(shown(&store), Some(vec![(1, false)]));
        store.reaction_event("MESSAGE_REACTION_REMOVE", &from("1"));
        assert_eq!(shown(&store), Some(vec![(1, false)]), "a second removal of yours changes nothing");
    }

    #[test]
    fn only_a_dm_with_someone_who_is_not_a_friend_is_one_with_a_stranger() {
        let mut store = Store::default();
        let person = |id: &str| json!({ "id": id, "username": format!("u{id}") });
        store.relationship_add(&json!({ "id": "7", "type": 1, "user": person("7") }));
        store.relationship_add(&json!({ "id": "8", "type": 3, "user": person("8") }));
        for (channel, kind, people) in [(70, 1, vec!["7"]), (80, 1, vec!["8"]), (90, 1, vec!["9"]), (95, 3, vec!["8", "9"])] {
            let people: Vec<Value> = people.into_iter().map(person).collect();
            store.channels.insert(Id(channel), serde_json::from_value(json!({ "id": channel.to_string(), "type": kind, "recipients": people })).unwrap());
        }
        assert_eq!(store.dm_with_stranger(Id(70)), None, "a friend");
        assert_eq!(store.dm_with_stranger(Id(80)), Some(Id(8)), "someone who asked to be one");
        assert_eq!(store.dm_with_stranger(Id(90)), Some(Id(9)));
        assert_eq!(store.dm_with_stranger(Id(95)), None, "a group");
        assert_eq!(store.dm_with_stranger(Id(1)), None, "no such channel");
    }

    #[test]
    fn requests_kept_apart_are_not_counted() {
        let mut store = Store::default();
        for (id, more) in [("7", json!({})), ("8", json!({ "is_spam_request": true })), ("9", json!({ "user_ignored": true }))] {
            let mut request = json!({ "id": id, "type": 3, "user": { "id": id, "username": "someone" } });
            request.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            store.relationship_add(&request);
        }
        assert_eq!(store.incoming_requests(), 1);
        // Accepted, it's a friend like any other.
        store.my_relationship(Id(8), true);
        assert!(!store.relationships[&Id(8)].is_other_request());
    }

    #[test]
    fn friend_changes_show_before_discord_answers() {
        let mut store = Store::default();
        store.relationship_add(&json!({ "id": "7", "type": 3, "user": { "id": "7", "username": "corro" } }));
        store.users.insert(Id(8), User { id: Id(8), ..Default::default() });
        let kind = |store: &Store, id: u64| store.relationships.get(&Id(id)).map(|r| r.kind);

        // Accepting their request makes a friend at once; refused, it's a request again.
        let before = store.my_relationship(Id(7), true);
        assert_eq!(kind(&store, 7), Some(1));
        store.restore_relationship(Id(7), before);
        assert_eq!(kind(&store, 7), Some(3));
        // Adding someone shows your request (with who it's to); refused, nothing.
        let before = store.my_relationship(Id(8), true);
        assert_eq!(kind(&store, 8), Some(4));
        assert!(store.relationships[&Id(8)].user.is_some());
        store.restore_relationship(Id(8), before);
        assert_eq!(kind(&store, 8), None);
        // Declining goes at once, and comes back if refused.
        let before = store.my_relationship(Id(7), false);
        assert_eq!(kind(&store, 7), None);
        store.restore_relationship(Id(7), before);
        assert_eq!(kind(&store, 7), Some(3));
    }

    #[test]
    fn a_refused_notification_change_goes_back() {
        let mut store = Store::default();
        store.upsert_guild(&json!({ "id": "500", "name": "Server", "channels": [{ "id": "10", "type": 0, "name": "general", "position": 0 }] }));
        store.apply_guild_settings(&json!({ "guild_id": "500", "message_notifications": 1, "channel_overrides": [{ "channel_id": "10", "message_notifications": 2 }] }));
        let before = store.notify_snapshot(Id(500));

        // What a mute and a channel change do to the store, shown at once.
        store.muted_guilds.insert(Id(500));
        store.notify_level.insert(Id(500), 2);
        store.muted_channels.insert(Id(10));
        store.channel_notify.remove(&Id(10));
        store.restore_notify(before);

        assert!(!store.muted_guilds.contains(&Id(500)));
        assert_eq!(store.notify_level.get(&Id(500)), Some(&1));
        assert!(!store.muted_channels.contains(&Id(10)));
        assert_eq!(store.channel_notify.get(&Id(10)), Some(&2));
    }

    #[test]
    fn scheduled_events_follow_the_gateway() {
        let mut store = Store::default();
        let event = |id: &str, status: u8, start: &str| {
            json!({ "id": id, "guild_id": "500", "name": format!("Event {id}"), "status": status, "entity_type": 3,
                    "entity_metadata": { "location": "Park" }, "scheduled_start_time": start, "creator": { "id": "7", "username": "host" } })
        };
        store.upsert_guild(&json!({ "id": "500", "name": "S", "guild_scheduled_events": [
            event("1", 1, "2030-01-02T10:00:00+00:00"), event("2", 2, "2030-01-03T10:00:00+00:00"), event("3", 3, "2030-01-01T10:00:00+00:00"),
        ] }));
        // Live first, then by start; ended ones aren't kept.
        let ids: Vec<u64> = store.guild_events(Id(500)).iter().map(|e| e.id.0).collect();
        assert_eq!(ids, [2, 1]);
        assert_eq!(store.guild_events(Id(500))[1].location, "Park");
        assert!(store.users.contains_key(&Id(7)));

        // Interested: +1 from nothing known, then back; a recurrence's answer leaves it.
        let user = |response: u8| json!({ "guild_id": "500", "guild_scheduled_event_id": "1", "user_id": "8", "response": response });
        store.scheduled_event_user(&user(1), true);
        assert_eq!(store.event_counts.get(&Id(1)), Some(&1));
        let mut exception = user(1);
        exception["guild_scheduled_event_exception_id"] = json!("99");
        store.scheduled_event_user(&exception, true);
        assert_eq!(store.event_counts.get(&Id(1)), Some(&1));
        store.scheduled_event_user(&user(1), false);
        assert_eq!(store.event_counts.get(&Id(1)), Some(&0));

        // Started, then ended: it moves to the front, then goes.
        store.scheduled_event_upsert(&event("1", 2, "2030-01-02T10:00:00+00:00"));
        assert_eq!(store.guild_events(Id(500))[0].id, Id(1));
        store.scheduled_event_upsert(&event("1", 3, "2030-01-02T10:00:00+00:00"));
        store.scheduled_event_delete(&json!({ "id": "2", "guild_id": "500" }));
        assert!(store.guild_events(Id(500)).is_empty());
        assert!(!store.events.contains_key(&Id(500)));
    }

    fn page(ids: &[u64]) -> Vec<Message> {
        ids.iter().map(|&i| Message { id: Id(i), content: format!("v{i}"), ..Default::default() }).collect()
    }

    #[test]
    fn pages_merge_in_one_pass_and_keep_local_state() {
        // An older page, newest first as Discord sends it.
        let list = merge_page(page(&[10, 11, 12]), page(&[9, 8, 7]));
        assert_eq!(list.iter().map(|m| m.id.0).collect::<Vec<_>>(), [7, 8, 9, 10, 11, 12]);
        // A refetch overlapping what is loaded: the fresh copy, the old local state.
        let mut list = list;
        list[3].meta.deleted = true;
        let mut fresh = page(&[13, 10, 6]);
        fresh[1].content = "edited".into();
        let list = merge_page(list, fresh);
        assert_eq!(list.iter().map(|m| m.id.0).collect::<Vec<_>>(), [6, 7, 8, 9, 10, 11, 12, 13]);
        assert!(list[4].meta.deleted && list[4].content == "edited");
    }

    /// Newest first, as Discord sends a page.
    fn rpage(ids: impl DoubleEndedIterator<Item = u64>) -> Vec<Message> {
        page(&ids.rev().collect::<Vec<_>>())
    }

    /// A page that was asked for comes.
    fn comes(store: &mut Store, ch: Id, page: Page, size: usize, msgs: Vec<Message>) {
        let number = store.page_asked(ch, page);
        assert!(store.page_came(ch, number));
        store.add_page(ch, page, size, msgs);
    }

    #[test]
    fn a_jump_far_back_reads_there_and_comes_back_as_discord_web_does() {
        let ch = Id(9);
        let mut store = Store::default();
        store.channels.insert(ch, Channel { id: ch, last_message_id: Some(Id(1000)), ..Default::default() });
        store.add_history(ch, None, 50, rpage(951..=1000));
        // The page around 500: 15 on each side, so older and newer both wait.
        store.add_page(ch, Page::Around(Id(500)), 30, rpage(485..=514));
        let cm = &store.messages[&ch];
        assert_eq!((cm.list[0].id, cm.list.last().unwrap().id, cm.has_more, cm.newer), (Id(485), Id(514), true, true));
        assert_eq!((cm.present.len(), cm.present[0].id), (50, Id(951)), "the newest kept aside");
        // A live message isn't put after it, and the kept present is out of date.
        let live = Message { id: Id(1001), channel_id: ch, ..Default::default() };
        assert!(!store.insert_message(live));
        assert!(store.messages[&ch].present.is_empty());
        // Scrolling down: a full page after it, then a short one with the newest.
        comes(&mut store, ch, Page::After(Id(514)), 50, rpage(515..=564));
        assert!(store.messages[&ch].newer);
        store.channels.get_mut(&ch).unwrap().last_message_id = Some(Id(570));
        comes(&mut store, ch, Page::After(Id(564)), 50, rpage(565..=570));
        let cm = &store.messages[&ch];
        assert_eq!((cm.list.len(), cm.newer), (86, false), "back at the present");
        // Jump back again, then Jump To Present with nothing new: no request.
        store.add_page(ch, Page::Around(Id(100)), 30, rpage(85..=114));
        assert!(store.back_to_present(ch));
        let cm = &store.messages[&ch];
        assert_eq!((cm.list[0].id, cm.list.last().unwrap().id, cm.newer, cm.has_more), (Id(521), Id(570), false, true));
        // A page for the list as it was isn't waited for. (A deleted message
        // MessageLogger keeps isn't forgotten there.)
        store.add_page(ch, Page::Around(Id(100)), 30, rpage(85..=114));
        store.message_mut(ch, Id(90)).unwrap().meta.deleted = true;
        let older = store.page_asked(ch, Page::Before(Id(85)));
        assert!(!store.insert_message(Message { id: Id(571), channel_id: ch, ..Default::default() }));
        assert!(!store.back_to_present(ch) && store.has_logged(ch));
        assert!(!store.page_came(ch, older) && !store.messages[&ch].loading());
        // Nor is the newest page asked for twice, whatever arrives meanwhile.
        comes(&mut store, ch, Page::Latest, 50, rpage(522..=571));
        store.add_page(ch, Page::Around(Id(100)), 30, rpage(85..=114));
        store.messages.get_mut(&ch).unwrap().present.clear();
        let newest = store.page_asked(ch, Page::Latest);
        store.insert_message(Message { id: Id(572), channel_id: ch, ..Default::default() });
        assert!(store.back_to_present(ch) && store.page_came(ch, newest));
        assert_eq!(listed(&store, ch), [572]);
        store.add_page(ch, Page::Latest, 50, rpage(522..=571));
        assert_eq!(listed(&store, ch), (522..=572).collect::<Vec<_>>());
        assert!(!store.messages[&ch].newer);
    }

    #[test]
    fn a_chats_own_id_brings_its_first_messages() {
        let ch = Id(9);
        let mut store = Store::default();
        store.channels.insert(ch, Channel { id: ch, last_message_id: Some(Id(1000)), ..Default::default() });
        store.add_history(ch, None, 50, rpage(951..=1000));
        // Discord sends those after the id it was asked for: none is before.
        store.add_page(ch, Page::Around(ch), 30, rpage(10..=23));
        let cm = &store.messages[&ch];
        assert_eq!((cm.list[0].id, cm.list.len(), cm.has_more, cm.newer), (Id(10), 14, false, true));
        assert!(store.back_to_present(ch));
        // All there is, but the newest was deleted: the next page says so.
        store.channels.get_mut(&ch).unwrap().last_message_id = Some(Id(30));
        store.add_page(ch, Page::Around(ch), 30, rpage(10..=23));
        comes(&mut store, ch, Page::After(Id(23)), 50, Vec::new());
        let cm = &store.messages[&ch];
        assert_eq!((cm.list.len(), cm.has_more, cm.newer), (14, false, false));
    }

    #[test]
    fn only_the_page_asked_for_last_is_waited_for() {
        let ch = Id(9);
        let mut store = Store::default();
        let first = store.page_asked(ch, Page::Latest);
        let second = store.page_asked(ch, Page::Around(Id(5)));
        assert!(!store.page_came(ch, first) && store.messages[&ch].loading());
        assert!(!store.page_came(Id(8), second), "that's another channel");
        assert!(store.page_came(ch, second) && !store.messages[&ch].loading());
        assert!(!store.page_came(ch, second), "it's there");
    }

    #[test]
    fn a_message_that_arrives_during_a_jump_isnt_left_out() {
        let ch = Id(9);
        let live = |id| Message { id: Id(id), channel_id: ch, ..Default::default() };
        let mut store = Store::default();
        store.channels.insert(ch, Channel { id: ch, last_message_id: Some(Id(1000)), ..Default::default() });
        // Messages arrive (the channel's last one being `last` then) while a
        // page is on its way that was made before them.
        let arrive = |store: &mut Store, page, ids: &[u64]| {
            store.page_asked(ch, page);
            for &id in ids {
                assert!(!store.insert_message(live(id)));
                store.channels.get_mut(&ch).unwrap().last_message_id = Some(Id(id));
            }
        };
        store.add_page(ch, Page::Latest, 50, rpage(951..=1000));
        store.add_page(ch, Page::Around(Id(500)), 30, rpage(485..=514));
        // A jump to one near the newest: they follow the page around it.
        arrive(&mut store, Page::Around(Id(995)), &[1001, 1002]);
        store.add_page(ch, Page::Around(Id(995)), 30, rpage(980..=1000));
        assert_eq!(listed(&store, ch), (980..=1002).collect::<Vec<_>>());
        assert!(!store.messages[&ch].newer, "nothing is left to ask for");
        // The last page of newer ones, a full one, and one without any. What
        // happens to them meanwhile isn't lost either.
        store.add_page(ch, Page::Around(Id(500)), 30, rpage(485..=514));
        arrive(&mut store, Page::After(Id(514)), &[1003]);
        store.add_page(ch, Page::After(Id(514)), 50, rpage(515..=564));
        assert_eq!(listed(&store, ch).last(), Some(&564));
        arrive(&mut store, Page::After(Id(564)), &[1004, 1005, 1006]);
        store.remove_message(ch, Id(1004));
        store.message_mut(ch, Id(1005)).unwrap().content = "edited".into();
        store.add_page(ch, Page::After(Id(564)), 50, page(&[1005, 565]));
        assert_eq!(listed(&store, ch), (485..=565).chain([1005, 1006]).collect::<Vec<_>>());
        assert!(store.message(ch, Id(1005)).unwrap().content == "edited" && !store.messages[&ch].newer);
        store.add_page(ch, Page::Around(Id(100)), 30, rpage(85..=114));
        arrive(&mut store, Page::After(Id(114)), &[1007]);
        store.add_page(ch, Page::After(Id(114)), 50, Vec::new());
        assert_eq!(listed(&store, ch), (85..=114).chain([1007]).collect::<Vec<_>>());
        assert!(!store.messages[&ch].newer);
        // The newest page, for the way back from a jump.
        store.add_page(ch, Page::Around(Id(20)), 30, rpage(5..=34));
        arrive(&mut store, Page::Latest, &[1008]);
        store.add_page(ch, Page::Latest, 50, rpage(958..=1007));
        store.remove_message(ch, Id(1000));
        assert!(store.back_to_present(ch));
        assert_eq!(listed(&store, ch), (958..=1008).filter(|id| *id != 1000).collect::<Vec<_>>());
    }

    #[test]
    fn a_message_sent_while_offline_doesnt_hide_what_was_missed() {
        let ch = Id(9);
        let mine = |id, pending| Message { id: Id(id), channel_id: ch, nonce: Some(json!("a")), meta: LocalMeta { pending, ..Default::default() }, ..Default::default() };
        let ready = |store: &mut Store| {
            store.me = Some(User::default());
            store.load_ready(&json!({}));
        };
        // 1 to 10 are there, then the connection is lost, and yours is the 45th.
        let sent = || {
            let mut store = Store::default();
            store.add_page(ch, Page::Latest, 10, rpage(1..=10));
            store.insert_message(mine(12, true));
            store.message_sent(mine(45, false));
            assert_eq!(listed(&store, ch), (1..=10).chain([45]).collect::<Vec<_>>());
            store
        };
        let back = |size, newest: std::ops::RangeInclusive<u64>| {
            let mut store = sent();
            ready(&mut store);
            assert_eq!(store.messages[&ch].stale, Some(Id(10)));
            store.add_page(ch, Page::Latest, size, rpage(newest));
            store
        };
        // More was missed than a page holds, it being in the page or before it.
        assert_eq!(listed(&back(10, 41..=50), ch), (41..=50).collect::<Vec<_>>());
        assert_eq!(listed(&back(10, 51..=60), ch), (51..=60).collect::<Vec<_>>());
        // Or less: everything is there.
        assert_eq!(listed(&back(50, 1..=46), ch), (1..=46).collect::<Vec<_>>());
        // It's like the others once a page has it, or the gateway tells of it.
        let mut store = back(10, 36..=45);
        ready(&mut store);
        assert_eq!(store.messages[&ch].stale, Some(Id(45)));
        let mut store = sent();
        (11..=45).for_each(|id| assert!(store.insert_message(Message { id: Id(id), channel_id: ch, ..Default::default() })));
        assert_eq!(listed(&store, ch), (1..=45).collect::<Vec<_>>());
        ready(&mut store);
        assert_eq!(store.messages[&ch].stale, Some(Id(45)));
        // A jump, or a page, before RustCord knows that the connection was lost.
        let mut store = sent();
        store.add_page(ch, Page::Around(Id(40)), 30, rpage(25..=44));
        assert_eq!(listed(&store, ch), (25..=45).collect::<Vec<_>>());
        ready(&mut store);
        assert_eq!(store.messages[&ch].stale, Some(Id(44)));
        let mut store = sent();
        store.add_page(ch, Page::Latest, 10, rpage(36..=45));
        assert_eq!(listed(&store, ch), (36..=45).collect::<Vec<_>>());
        // In a chat that had only shown its cached page.
        let mut store = Store::default();
        store.page_asked(ch, Page::Latest);
        store.insert_message(mine(12, true));
        store.message_sent(mine(45, false));
        store.add_page(ch, Page::Latest, 10, rpage(91..=100));
        assert_eq!(listed(&store, ch), (91..=100).collect::<Vec<_>>());
    }

    #[test]
    fn a_message_sent_from_old_history_is_with_the_newest_ones() {
        let ch = Id(9);
        let mine = |id, pending| Message { id: Id(id), channel_id: ch, nonce: Some(json!("a")), meta: LocalMeta { pending, ..Default::default() }, ..Default::default() };
        let reading = || {
            let mut store = Store::default();
            store.add_page(ch, Page::Latest, 50, rpage(951..=1000));
            store.add_page(ch, Page::Around(Id(500)), 30, rpage(485..=514));
            assert!(store.insert_message(mine(1100, true)));
            assert_eq!(listed(&store, ch), (485..=514).collect::<Vec<_>>());
            store
        };
        // Still on its way: the last one once you go down.
        let mut store = reading();
        assert!(store.back_to_present(ch));
        assert_eq!(listed(&store, ch), (951..=1000).chain([1100]).collect::<Vec<_>>());
        // Discord has it, as the gateway tells or in its answer: it isn't there twice.
        let told: [fn(&mut Store, Message); 2] = [|store, m| _ = store.insert_message(m), Store::message_sent];
        for tell in told {
            let mut store = reading();
            tell(&mut store, mine(1001, false));
            assert!(store.messages.get_mut(&ch).unwrap().unsent_mut().next().is_none());
            assert!(!store.back_to_present(ch), "the newest page is asked for");
            store.add_page(ch, Page::Latest, 50, rpage(952..=1001));
            assert_eq!(listed(&store, ch), (952..=1001).collect::<Vec<_>>());
        }
    }

    #[test]
    fn a_copy_from_last_time_is_behind_once_people_have_written() {
        let ch = Id(9);
        let mut store = Store::default();
        store.channels.insert(ch, Channel { id: ch, last_message_id: Some(Id(50)), ..Default::default() });
        store.page_asked(ch, Page::Latest);
        assert!(!store.is_behind(ch), "there is no copy yet");
        store.add_cached(ch, page(&(41..=50).collect::<Vec<_>>()));
        assert!(!store.is_behind(ch));
        store.channels.get_mut(&ch).unwrap().last_message_id = Some(Id(51));
        assert!(store.is_behind(ch));
        store.add_page(ch, Page::Latest, 10, rpage(42..=51));
        assert!(!store.is_behind(ch));
        // From before the connection was lost.
        store.messages.get_mut(&ch).unwrap().stale = Some(Id(51));
        assert!(!store.is_behind(ch));
        store.channels.get_mut(&ch).unwrap().last_message_id = Some(Id(60));
        assert!(store.is_behind(ch));
    }

    #[test]
    fn a_note_only_you_see_waits_for_the_newest_messages() {
        let ch = Id(9);
        // (Discord's messages have even ids here, the notes odd ones.)
        let even = |ids: std::ops::RangeInclusive<u64>| rpage(ids.map(|n| n * 2));
        let note = |id| Message { id: Id(id), channel_id: ch, flags: 1 << 6, ..Default::default() };
        let ends = |store: &Store| {
            let list = &store.messages[&ch].list;
            (list[0].id.0, list[list.len() - 1].id.0)
        };
        let mut store = Store::default();
        store.channels.insert(ch, Channel { id: ch, last_message_id: Some(Id(2000)), ..Default::default() });
        // Not loaded yet: it comes with the newest page.
        store.insert_note(note(2001));
        store.add_page(ch, Page::Latest, 50, even(951..=1000));
        assert_eq!(ends(&store), (1902, 2001));
        // Reading further back: it doesn't go under that, nor costs the way back a request.
        store.add_page(ch, Page::Around(Id(1000)), 30, even(485..=514));
        store.insert_note(note(2003));
        assert_eq!(ends(&store), (970, 1028));
        assert!(store.back_to_present(ch));
        assert_eq!(ends(&store).1, 2003);
        // More was missed since than a page holds: it waits for the page it belongs to.
        store.add_page(ch, Page::Around(Id(1000)), 30, even(485..=514));
        store.insert_note(note(2005));
        store.insert_message(Message { id: Id(2010), channel_id: ch, ..Default::default() });
        assert!(!store.back_to_present(ch));
        store.add_page(ch, Page::Latest, 50, even(1051..=1100));
        assert_eq!(ends(&store), (2102, 2200));
        store.add_page(ch, Page::Before(Id(2102)), 50, even(1001..=1050));
        assert_eq!(ends(&store), (2002, 2200));
        assert_eq!(store.messages[&ch].list.iter().filter(|m| m.is_ephemeral()).map(|m| m.id.0).collect::<Vec<_>>(), [2005]);
        // After a lost connection: with the page loaded anew, which may replace the list.
        store.messages.get_mut(&ch).unwrap().stale = Some(Id(2200));
        store.insert_note(note(2203));
        assert_eq!(ends(&store).1, 2200);
        store.add_page(ch, Page::Latest, 50, even(1052..=1101));
        assert_eq!(ends(&store).1, 2203);
        // Nor does one hide that messages are missing between what was loaded and a page.
        store.insert_note(note(2301));
        store.add_page(ch, Page::Latest, 50, even(1121..=1170));
        assert_eq!(ends(&store), (2242, 2340));
    }

    #[test]
    fn what_you_missed_is_others_messages_discord_has() {
        let since = crate::app::NewSince { channel: Id(9), last_read: Id(10), bar: true, read: None };
        let by = |id, author, flags| Message { id: Id(id), author: User { id: Id(author), ..Default::default() }, flags, ..Default::default() };
        assert!(since.missed(&by(11, 2, 0), Some(Id(1))));
        for not in [by(10, 2, 0), by(11, 1, 0), by(11, 2, 1 << 6)] {
            assert!(!since.missed(&not, Some(Id(1))));
        }
    }

    #[test]
    fn a_jump_near_the_newest_joins_what_is_loaded() {
        let ch = Id(9);
        let mut store = Store::default();
        store.channels.insert(ch, Channel { id: ch, last_message_id: Some(Id(1000)), ..Default::default() });
        store.add_history(ch, None, 50, rpage(951..=1000));
        // Around 940: it meets what's loaded, so it joins on.
        store.add_page(ch, Page::Around(Id(940)), 30, rpage(925..=954));
        let cm = &store.messages[&ch];
        assert_eq!((cm.list[0].id, cm.list.len(), cm.newer, cm.has_more), (Id(925), 76, false, true));
        // Near the channel's start: nothing older to ask for.
        let mut store = Store::default();
        store.add_page(ch, Page::Around(Id(3)), 30, rpage(1..=17));
        assert!(!store.messages[&ch].has_more);
    }

    #[test]
    fn pages_are_as_big_as_discord_webs() {
        // 1440 px high: (1440 - 145) / 91 is 15 rows, and 5 % more is 16.
        assert_eq!(Page::Latest.size(1440.0, false, 16.0), 16);
        assert_eq!(Page::Before(Id(1)).size(1440.0, false, 16.0), 30);
        // A small window: never fewer than 10, and 20 as you scroll on.
        assert_eq!(Page::Latest.size(500.0, false, 24.0), 10);
        assert_eq!(Page::After(Id(1)).size(500.0, false, 24.0), 20);
        // Compact messages are lower, so more of them fit; 30 at the most.
        assert_eq!(Page::Latest.size(1440.0, true, 16.0), 21);
        assert_eq!(Page::Latest.size(4000.0, true, 12.0), 30);
        assert_eq!(Page::Around(Id(1)).size(500.0, false, 16.0), 30);
    }

    #[test]
    fn a_full_page_after_a_long_time_offline_leaves_no_hole_in_the_list() {
        let ch = Id(9);
        let mut store = Store::default();
        store.add_history(ch, None, 16, rpage(1..=16));
        // A few were missed: they join on.
        store.add_history(ch, None, 16, rpage(5..=20));
        assert_eq!(store.messages[&ch].list.len(), 20);
        // More than a page: what was there before can't be joined.
        store.add_history(ch, None, 16, rpage(101..=116));
        let cm = &store.messages[&ch];
        assert_eq!((cm.list[0].id, cm.list.len(), cm.has_more), (Id(101), 16, true));
    }

    /// The channel's messages, by number.
    fn listed(store: &Store, ch: Id) -> Vec<u64> {
        store.messages[&ch].list.iter().map(|m| m.id.0).collect()
    }

    #[test]
    fn what_comes_in_after_a_reconnect_doesnt_hide_what_was_missed() {
        let ch = Id(9);
        let live = |id| Message { id: Id(id), channel_id: ch, ..Default::default() };
        let offline = |store: &mut Store| {
            store.me = Some(User::default());
            store.load_ready(&json!({}));
        };
        let mut store = Store::default();
        store.add_page(ch, Page::Latest, 10, rpage(1..=10));
        // Thirty messages later the connection is back, and two come in.
        offline(&mut store);
        store.insert_message(live(41));
        store.insert_message(live(42));
        store.add_page(ch, Page::Latest, 10, rpage(33..=42));
        assert_eq!(listed(&store, ch), (33..=42).collect::<Vec<_>>());
        assert!(store.messages[&ch].has_more);
        store.add_page(ch, Page::Before(Id(33)), 20, rpage(13..=32));
        assert_eq!(listed(&store, ch), (13..=42).collect::<Vec<_>>());
        // More came in since than a page has: they join on as well.
        offline(&mut store);
        (61..=75).for_each(|id| assert!(store.insert_message(live(id))));
        store.add_page(ch, Page::Latest, 10, rpage(66..=75));
        assert_eq!(listed(&store, ch), (61..=75).collect::<Vec<_>>());
        // Nothing missed but that one was deleted.
        offline(&mut store);
        store.add_page(ch, Page::Latest, 10, page(&[76, 75, 74, 73, 71, 70, 69, 68, 67, 66]));
        assert_eq!(listed(&store, ch), (61..=76).filter(|id| *id != 72).collect::<Vec<_>>());
        // Two connections lost before it's opened: what's missing starts at the first.
        offline(&mut store);
        store.insert_message(live(101));
        offline(&mut store);
        store.insert_message(live(151));
        store.add_page(ch, Page::Latest, 10, rpage(142..=151));
        assert_eq!(listed(&store, ch), (142..=151).collect::<Vec<_>>());
        // A channel that had no messages, and has many now.
        let mut store = Store::default();
        store.add_page(ch, Page::Latest, 10, Vec::new());
        offline(&mut store);
        store.add_page(ch, Page::Latest, 10, rpage(11..=20));
        assert!(store.messages[&ch].has_more);
    }

    #[test]
    fn a_message_that_comes_in_while_a_chat_loads_isnt_lost() {
        let ch = Id(9);
        let live = |id| Message { id: Id(id), channel_id: ch, ..Default::default() };
        let opening = || {
            let mut store = Store::default();
            store.page_asked(ch, Page::Latest);
            store
        };
        // The page was made just before it.
        let mut store = opening();
        store.insert_message(live(41));
        store.add_page(ch, Page::Latest, 10, rpage(31..=40));
        assert_eq!(listed(&store, ch), (31..=41).collect::<Vec<_>>());
        assert!(store.messages[&ch].from_cache.is_none() && store.messages[&ch].has_more);
        // Last time's page is shown meanwhile, and one is deleted again.
        let mut store = opening();
        store.insert_message(live(41));
        assert!(store.add_cached(ch, page(&[11, 12, 13])));
        store.insert_message(live(42));
        store.insert_message(live(43));
        store.remove_message(ch, Id(42));
        assert_eq!(listed(&store, ch), [11, 12, 13, 41, 43]);
        store.add_page(ch, Page::Latest, 10, rpage(32..=41));
        assert_eq!(listed(&store, ch), (32..=41).chain([43]).collect::<Vec<_>>());
        assert!(!store.add_cached(ch, page(&[11])), "that was faster");
        // Its newest messages, deleted since, aren't taken for new ones.
        let mut store = opening();
        store.add_cached(ch, page(&[11, 12, 13]));
        store.insert_message(live(14));
        store.add_page(ch, Page::Latest, 10, rpage(2..=11));
        assert_eq!(listed(&store, ch), (2..=11).chain([14]).collect::<Vec<_>>());
        // A jump into it, near the newest message or far from it.
        let mut store = opening();
        store.insert_message(live(41));
        store.add_page(ch, Page::Around(Id(38)), 30, rpage(24..=40));
        assert_eq!(listed(&store, ch), (24..=41).collect::<Vec<_>>());
        let mut store = opening();
        store.insert_message(live(400));
        store.add_page(ch, Page::Around(Id(100)), 30, rpage(85..=114));
        assert_eq!(listed(&store, ch), (85..=114).collect::<Vec<_>>());
        // One you send at once shows, and stays.
        let mut store = opening();
        let nonce = Some(json!("a"));
        store.insert_message(Message { nonce: nonce.clone(), meta: LocalMeta { pending: true, ..Default::default() }, ..live(45) });
        store.insert_message(Message { nonce, ..live(41) });
        store.add_page(ch, Page::Latest, 10, rpage(31..=40));
        assert_eq!(listed(&store, ch), (31..=41).collect::<Vec<_>>());
        // With the PC's clock behind, it doesn't hide that others are missing.
        let mut store = opening();
        store.insert_message(Message { nonce: Some(json!("a")), meta: LocalMeta { pending: true, ..Default::default() }, ..live(5) });
        store.add_page(ch, Page::Latest, 10, rpage(31..=40));
        assert_eq!(listed(&store, ch), (31..=41).collect::<Vec<_>>());
        // The page has it, but not what the gateway told of it since.
        let mut store = opening();
        store.insert_message(live(39));
        store.insert_message(live(40));
        store.message_mut(ch, Id(39)).unwrap().content = "edited".into();
        store.message_mut(ch, Id(40)).unwrap().meta.deleted = true;
        store.add_page(ch, Page::Latest, 10, rpage(31..=40));
        assert_eq!(listed(&store, ch), (31..=40).collect::<Vec<_>>());
        assert!(store.message(ch, Id(39)).unwrap().content == "edited" && store.message(ch, Id(40)).unwrap().meta.deleted);
        // A chat nobody opened keeps nothing.
        let mut store = Store::default();
        store.messages.entry(ch).or_default();
        assert!(!store.insert_message(live(41)) && store.messages[&ch].list.is_empty());
    }

    #[test]
    fn a_page_asked_for_before_the_connection_was_lost_isnt_taken() {
        let ch = Id(9);
        // Whether a page still is to come after another READY.
        let waits = |store: &mut Store, page| {
            let number = store.page_asked(ch, page);
            store.me = Some(User::default());
            store.load_ready(&json!({ "session_id": "s" }));
            assert!(store.messages[&ch].stale.is_some());
            store.page_came(ch, number)
        };
        // As RustCord starts: requests go out with the first READY.
        let mut store = Store::default();
        assert!(waits(&mut store, Page::Latest));
        store.add_page(ch, Page::Latest, 10, rpage(31..=40));
        // An older page is the same after another.
        assert!(waits(&mut store, Page::Before(Id(31))));
        store.add_page(ch, Page::Before(Id(31)), 20, rpage(11..=30));
        // The others aren't: what's needed is asked for again.
        for page in [Page::Latest, Page::Around(Id(35)), Page::After(Id(40))] {
            assert!(!waits(&mut store, page));
        }
        // A chat that was just opening then: what came in before is apart from
        // what comes after.
        let mut store = Store::default();
        let live = |id| Message { id: Id(id), channel_id: ch, ..Default::default() };
        store.session_id = Some("s".into());
        store.page_asked(ch, Page::Latest);
        store.insert_message(live(41));
        assert!(!waits(&mut store, Page::Latest));
        store.page_asked(ch, Page::Latest);
        store.insert_message(live(101));
        store.add_page(ch, Page::Latest, 10, rpage(91..=100));
        assert_eq!(listed(&store, ch), (91..=101).collect::<Vec<_>>());
    }

    #[test]
    fn unsent_messages_stay_below_the_newest() {
        let ch = Id(9);
        let with = |id, nonce: &str, meta| Message { id: Id(id), channel_id: ch, nonce: Some(json!(nonce)), meta, ..Default::default() };
        let sent = |id, nonce| with(id, nonce, LocalMeta::default());
        let mut store = Store::default();
        store.add_page(ch, Page::Latest, 10, rpage(1..=10));
        store.insert_message(with(11, "a", LocalMeta { pending: true, ..Default::default() }));
        store.insert_message(with(12, "b", LocalMeta { failed: true, ..Default::default() }));
        // Many messages were missed: neither hides that above them.
        store.me = Some(User::default());
        store.load_ready(&json!({}));
        store.add_page(ch, Page::Latest, 10, rpage(41..=50));
        assert_eq!(listed(&store, ch), (41..=52).collect::<Vec<_>>());
        // Discord has the first one from back then: it comes with its page.
        store.message_sent(sent(13, "a"));
        assert_eq!(listed(&store, ch), (41..=50).chain([52]).collect::<Vec<_>>());
        store.message_sent(sent(60, "b"));
        assert_eq!(listed(&store, ch), (41..=50).chain([60]).collect::<Vec<_>>());
        // The gateway told of it: nothing changes with the answer.
        store.message_mut(ch, Id(60)).unwrap().content = "edited".into();
        store.message_sent(sent(60, "b"));
        assert_eq!(store.message(ch, Id(60)).unwrap().content, "edited");
        // Sent, and then back in the history: it isn't waiting any more there.
        store.insert_message(with(61, "c", LocalMeta { pending: true, ..Default::default() }));
        store.add_page(ch, Page::Around(Id(20)), 30, rpage(5..=34));
        assert_eq!(listed(&store, ch), (5..=34).chain([61]).collect::<Vec<_>>());
        assert!(!store.insert_message(sent(62, "c")));
        assert_eq!(listed(&store, ch), (5..=34).collect::<Vec<_>>());
    }

    #[test]
    fn a_chat_with_every_message_deleted_isnt_asked_for_again_and_again() {
        let ch = Id(9);
        let mut store = Store::default();
        store.add_page(ch, Page::Latest, 10, rpage(1..=10));
        (1..=10).for_each(|id| store.remove_message(ch, Id(id)));
        assert!(store.messages[&ch].has_more);
        store.add_page(ch, Page::Latest, 10, Vec::new());
        assert!(!store.messages[&ch].has_more);
    }

    #[test]
    fn a_jump_after_a_reconnect_leaves_no_hole_either() {
        let ch = Id(9);
        let mut store = Store::default();
        store.channels.insert(ch, Channel { id: ch, last_message_id: Some(Id(300)), ..Default::default() });
        store.add_page(ch, Page::Latest, 10, rpage(91..=100));
        store.me = Some(User::default());
        store.load_ready(&json!({}));
        store.channels.insert(ch, Channel { id: ch, last_message_id: Some(Id(300)), ..Default::default() });
        store.insert_message(Message { id: Id(300), channel_id: ch, ..Default::default() });
        store.add_page(ch, Page::Around(Id(200)), 30, rpage(185..=214));
        assert_eq!(listed(&store, ch), (185..=214).collect::<Vec<_>>());
        let cm = &store.messages[&ch];
        assert!(cm.newer && cm.has_more && cm.stale.is_none() && cm.present.is_empty());
        // Nothing around it: all stays, for the newest page to come.
        let mut store = Store::default();
        store.add_page(ch, Page::Around(Id(200)), 30, Vec::new());
        assert!(!store.messages[&ch].loaded);
        store.add_page(ch, Page::Latest, 10, rpage(91..=100));
        store.add_page(ch, Page::Around(Id(200)), 30, Vec::new());
        assert!(store.messages[&ch].has_more);
        assert_eq!(listed(&store, ch).len(), 10);
    }

    #[test]
    fn messages_only_rustcord_has_come_back_with_their_page() {
        let ch = Id(9);
        let mut store = Store::default();
        store.add_page(ch, Page::Latest, 10, rpage(1..=10));
        for (id, edited) in [(4, false), (6, true), (8, true)] {
            let m = store.message_mut(ch, Id(id)).unwrap();
            m.meta.deleted = !edited;
            m.meta.edit_history.extend(edited.then(|| discord::model::PastEdit { content: String::new(), timestamp: None }));
        }
        store.add_page(ch, Page::Latest, 10, rpage(41..=50));
        assert_eq!(listed(&store, ch), (41..=50).collect::<Vec<_>>(), "no gap in between that nobody would see");
        assert!(store.has_logged(ch));
        store.add_page(ch, Page::Before(Id(41)), 20, rpage(21..=40));
        assert_eq!(listed(&store, ch).len(), 30);
        // The deleted one is missing in it, and the one edited last was deleted since.
        store.add_page(ch, Page::Before(Id(21)), 20, rpage(1..=20).into_iter().filter(|m| m.id != Id(4) && m.id != Id(8)).collect());
        assert_eq!(listed(&store, ch), (1..=50).filter(|id| *id != 8).collect::<Vec<_>>());
        assert!(store.message(ch, Id(4)).unwrap().meta.deleted);
        assert_eq!(store.message(ch, Id(6)).unwrap().meta.edit_history.len(), 1);
        store.forget_logged(ch);
        assert!(!store.has_logged(ch));
        // One that came in between two lost connections, and an empty page (as
        // where you can't read the history) that says nothing about it.
        let edited = |store: &mut Store, id| store.message_mut(ch, Id(id)).unwrap().meta.edit_history.push(discord::model::PastEdit { content: String::new(), timestamp: None });
        let offline = |store: &mut Store| {
            store.me = Some(User::default());
            store.load_ready(&json!({}));
        };
        offline(&mut store);
        store.insert_message(Message { id: Id(80), channel_id: ch, ..Default::default() });
        edited(&mut store, 80);
        offline(&mut store);
        assert_eq!(listed(&store, ch).last(), Some(&50));
        store.add_page(ch, Page::Latest, 10, rpage(101..=110));
        store.add_page(ch, Page::Before(Id(101)), 30, Vec::new());
        assert_eq!(listed(&store, ch), [80].into_iter().chain(101..=110).collect::<Vec<_>>());
        // Nor does a jump far back forget it.
        store.add_page(ch, Page::Around(Id(20)), 30, rpage(5..=34));
        assert!(store.has_logged(ch) && store.message(ch, Id(80)).is_none());
        assert!(store.back_to_present(ch));
        assert_eq!(listed(&store, ch), [80].into_iter().chain(101..=110).collect::<Vec<_>>());
    }

    #[test]
    fn channels_left_are_trimmed_back_but_not_past_where_you_were() {
        let mut store = Store::default();
        let n = (MAX_MESSAGES_PER_CHANNEL + COMPACT_SLACK + 50) as u64;
        // (Ids from long ago: none of them are today's.)
        for ch in [1, 2, 3] {
            let cm = store.messages.entry(Id(ch)).or_default();
            cm.list = page(&(1..=n).collect::<Vec<_>>());
        }
        store.messages.get_mut(&Id(1)).unwrap().viewed = Some(Instant::now());
        store.compact_unviewed(|c| (c == Id(3)).then_some(Id(20)));
        assert_eq!(store.messages[&Id(1)].list.len(), n as usize, "a channel on screen is left alone");
        let two = &store.messages[&Id(2)];
        assert_eq!((two.list.len(), two.list[0].id, two.has_more), (MAX_MESSAGES_PER_CHANNEL, Id(n - 299), true));
        assert_eq!(store.messages[&Id(3)].list[0].id, Id(20), "kept from where you left it");
    }

    /// A member list update writes the members it brings into the member
    /// cache, not the whole list again: Alice's newer nick (from a
    /// GUILD_MEMBER_UPDATE) stays when an op about Bob comes in.
    #[test]
    fn member_list_ops_leave_newer_members_alone() {
        let mut store = Store::default();
        let member = |id: &str, nick: &str| json!({ "member": { "user": { "id": id, "username": nick }, "nick": nick, "roles": [] } });
        store.member_list_update(&json!({
            "guild_id": "500", "id": "everyone", "member_count": 2, "online_count": 2,
            "ops": [{ "op": "SYNC", "range": [0, 99], "items": [member("1", "old alice"), member("2", "bob")] }],
        }));
        assert_eq!(store.members[&(Id(500), Id(1))].nick.as_deref(), Some("old alice"));
        store.remember_member(Id(500), &json!({ "user": { "id": "1" }, "nick": "alice", "roles": [] }));
        store.member_list_update(&json!({
            "guild_id": "500", "id": "everyone",
            "ops": [{ "op": "UPDATE", "index": 1, "item": member("2", "bobby") }],
        }));
        assert_eq!(store.members[&(Id(500), Id(1))].nick.as_deref(), Some("alice"));
        assert_eq!(store.members[&(Id(500), Id(2))].nick.as_deref(), Some("bobby"));
    }

    /// Which voice channels let you in, which have a padlock, and what your
    /// own timeout leaves you.
    #[test]
    fn voice_channels_that_wont_let_you_in() {
        let (view, connect, send) = (permissions::VIEW_CHANNEL, permissions::CONNECT, permissions::SEND_MESSAGES);
        let deny = |bits: u64| json!([{ "id": "500", "type": 0, "allow": "0", "deny": bits.to_string() }]);
        let ready = |until: Value| {
            let mut store = Store::default();
            store.load_ready(&json!({
                "user": { "id": "1", "username": "me" },
                "guilds": [{
                    "id": "500", "name": "Server", "owner_id": "9",
                    "roles": [
                        { "id": "500", "name": "@everyone", "permissions": (view | connect | send).to_string(), "position": 0 },
                        { "id": "600", "name": "Mover", "permissions": permissions::MOVE_MEMBERS.to_string(), "position": 1 },
                    ],
                    "channels": [
                        { "id": "10", "type": 2, "name": "Open", "user_limit": 1 },
                        { "id": "11", "type": 2, "name": "Locked", "permission_overwrites": deny(connect) },
                        { "id": "12", "type": 0, "name": "general" },
                    ],
                }],
                "merged_members": [[{ "user_id": "1", "roles": [], "communication_disabled_until": until }]],
            }));
            store
        };
        let mut store = ready(Value::Null);
        let ch = |store: &Store, id: u64| store.channels[&Id(id)].clone();
        assert!(store.can_connect(&ch(&store, 10)) && !store.draws_lock(&ch(&store, 10)));
        assert!(!store.can_connect(&ch(&store, 11)) && store.draws_lock(&ch(&store, 11)));
        assert!(!store.draws_lock(&ch(&store, 12)), "a text channel needs no Connect");
        // Full, but for those who may move members.
        assert!(!store.voice_full(&ch(&store, 10)));
        store.voice_state_in(Some(Id(500)), &json!({ "user_id": "2", "channel_id": "10" }));
        assert!(store.voice_full(&ch(&store, 10)));
        store.my_roles.insert(Id(500), vec![Id(600)]);
        assert!(!store.voice_full(&ch(&store, 10)));
        // Timed out: looking is all that's left, until it ends.
        let at = |minutes: i64| json!((chrono::Utc::now() + chrono::Duration::minutes(minutes)).to_rfc3339());
        let store = ready(at(5));
        assert!(store.my_timeout(Id(500)).is_some());
        assert_eq!(store.channel_perms(&ch(&store, 12)), Some(view));
        assert!(!store.can_send(&ch(&store, 12)) && !store.can_connect(&ch(&store, 10)));
        assert!(ready(at(-5)).can_send(&ch(&store, 12)));
    }

    /// A right somebody has in one channel counts there, and only there.
    #[test]
    fn a_channel_of_your_own_gives_rights_of_its_own() {
        let (see, mute, deafen) = (permissions::VIEW_CHANNEL | permissions::CONNECT, permissions::MUTE_MEMBERS, permissions::DEAFEN_MEMBERS);
        let mut store = Store::default();
        store.load_ready(&json!({
            "user": { "id": "1", "username": "me" },
            "guilds": [{
                "id": "500", "name": "Server", "owner_id": "9",
                "roles": [{ "id": "500", "name": "@everyone", "permissions": see.to_string(), "position": 0 }],
                "channels": [
                    { "id": "10", "type": 2, "name": "Everybody's" },
                    { "id": "11", "type": 2, "name": "Mine", "permission_overwrites": [{ "id": "1", "type": 1, "allow": mute.to_string(), "deny": "0" }] },
                ],
            }],
            "merged_members": [[{ "user_id": "1", "roles": [] }]],
        }));
        let (everybodys, mine) = (Id(10), Id(11));
        assert!(!store.has_perm(Id(500), mute));
        assert!(store.allowed_in(mine, mute) && !store.allowed_in(everybodys, mute));
        assert!(!store.allowed_in(mine, deafen) && store.allowed_in(mine, mute | deafen));
        assert!(!store.allowed_in(Id(99), mute), "a channel RustCord doesn't know");
    }

    /// A timeout comes with any member object, ends with `null` or by itself,
    /// and one that doesn't mention it changes nothing.
    #[test]
    fn a_members_timeout_is_followed() {
        let mut store = Store::default();
        let (g, u) = (Id(500), Id(1));
        store.remember_member(g, &json!({ "user": { "id": "1" }, "roles": [], "communication_disabled_until": "2026-12-19T12:00:00+00:00" }));
        let end = chrono::DateTime::parse_from_rfc3339("2026-12-19T12:00:00Z").unwrap().timestamp();
        assert_eq!(store.timeout_left(Some(g), u, end - 90), Some(90));
        assert_eq!(store.timeout_left(Some(g), u, end), None, "over");
        assert_eq!(store.timeout_left(None, u, end - 90), None, "no server, no timeout");
        store.remember_member(g, &json!({ "user": { "id": "1" }, "roles": [] }));
        assert_eq!(store.timeout_left(Some(g), u, end - 90), Some(90));
        store.remember_member(g, &json!({ "user": { "id": "1" }, "roles": [], "communication_disabled_until": null }));
        assert_eq!(store.timeout_left(Some(g), u, end - 90), None);
    }

    #[test]
    fn channel_rows_cache_follows_channel_changes() {
        let mut store = Store::default();
        store.me = Some(User { id: Id(1), ..Default::default() });
        let gid = store
            .upsert_guild(&json!({
                "id": "500", "name": "Server", "owner_id": "1",
                "channels": [
                    { "id": "10", "type": 0, "name": "general", "position": 0 },
                    { "id": "30", "type": 4, "name": "Admin", "position": 2 },
                    { "id": "11", "type": 0, "name": "staff", "position": 1, "parent_id": "30" },
                ],
            }))
            .unwrap();
        let first = store.channel_rows_shared(gid);
        assert!(Rc::ptr_eq(&first, &store.channel_rows_shared(gid)), "an unchanged guild reuses its cached rows");
        assert_eq!(rows(&store, gid), ["general", "[Admin]", "staff"]);

        // A renamed channel rebuilds the rows.
        store.channels.get_mut(&Id(10)).unwrap().name = Some("lobby".into());
        let renamed = store.channel_rows_shared(gid);
        assert!(!Rc::ptr_eq(&first, &renamed));
        assert_eq!(rows(&store, gid), ["lobby", "[Admin]", "staff"]);

        // Pinning moves a channel to the pinned section.
        store.channel_flags.insert(Id(11), DM_PINNED);
        let pinned = store.channel_rows_shared(gid);
        assert!(!Rc::ptr_eq(&renamed, &pinned));
        assert_eq!(rows(&store, gid), ["[Pinned Channels]", "staff", "lobby", "[Admin]"]);

        // Hiding muted channels drops it from the list.
        store.muted_channels.insert(Id(10));
        store.hide_muted.insert(gid);
        let hidden = store.channel_rows_shared(gid);
        assert!(!Rc::ptr_eq(&pinned, &hidden));
        assert_eq!(rows(&store, gid), ["[Pinned Channels]", "staff", "[Admin]"]);
    }

    /// A server with two categories, for the channel list's tests.
    fn listed_server() -> (Store, Id) {
        let mut store = Store::default();
        store.me = Some(discord::model::User { id: Id(1), ..Default::default() });
        let gid = store
            .upsert_guild(&json!({
                "id": "500", "name": "Server", "features": ["COMMUNITY"], "owner_id": "1",
                "roles": [{ "id": "500", "name": "@everyone", "permissions": permissions::VIEW_CHANNEL.to_string(), "position": 0 }],
                "channels": [
                    { "id": "10", "type": 0, "name": "rules", "position": 0 },
                    { "id": "30", "type": 4, "name": "Social", "position": 1 },
                    { "id": "11", "type": 0, "name": "general", "position": 1, "parent_id": "30" },
                    { "id": "12", "type": 0, "name": "pets", "position": 2, "parent_id": "30" },
                    { "id": "13", "type": 2, "name": "hang out", "position": 3, "parent_id": "30" },
                    { "id": "40", "type": 4, "name": "Gaming", "position": 2 },
                    { "id": "14", "type": 2, "name": "couch", "position": 1, "parent_id": "40" },
                ],
            }))
            .unwrap();
        (store, gid)
    }

    /// Discord's "Hide Muted Channels": a muted category stays, with every
    /// channel that isn't muted itself (whole categories were gone once), and
    /// so does a muted channel that is open or mentions you.
    #[test]
    fn hide_muted_channels_leaves_a_muted_categorys_channels() {
        let (mut store, gid) = listed_server();
        store.hide_muted.insert(gid);
        store.muted_channels.extend([Id(30), Id(12)]);
        assert_eq!(rows(&store, gid), ["rules", "[Social]", "general", "hang out", "[Gaming]", "couch"]);
        store.open_channel = Some(Id(12));
        assert_eq!(rows(&store, gid), ["rules", "[Social]", "general", "pets", "hang out", "[Gaming]", "couch"]);
        store.open_channel = None;
        store.read_states.entry(Id(12)).or_default().mentions = 1;
        assert!(rows(&store, gid).contains(&"pets".to_string()));
        store.read_states.clear();
        // A timed mute that has run out hides nothing.
        store.channel_mute_until.insert(Id(12), "2020-01-01T00:00:00+00:00".into());
        assert!(rows(&store, gid).contains(&"pets".to_string()));
        store.channel_mute_until.insert(Id(12), "2999-01-01T00:00:00+00:00".into());
        assert!(!rows(&store, gid).contains(&"pets".to_string()));
    }

    /// Where you pick your channels: the voice channels you didn't pick are
    /// at the end, those with someone in them until "Show All"; a text channel
    /// you didn't pick is suggested while it's open, mentions you or was read
    /// lately.
    #[test]
    fn channels_you_did_not_pick_are_still_reachable() {
        let (mut store, gid) = listed_server();
        store.guild_notify.entry(gid).or_default().flags = GuildNotify::OPT_IN_CHANNELS_ON;
        store.channel_flags.insert(Id(11), GuildNotify::CHANNEL_OPT_IN);
        assert_eq!(rows(&store, gid), ["[Social]", "general", "<Show All>"]);
        store.voice.insert(Id(14), vec![Id(7)]);
        assert_eq!(rows(&store, gid), ["[Social]", "general", "-- Active Now", "couch", "<Show All>"]);
        store.all_voice.insert(gid);
        assert_eq!(rows(&store, gid), ["[Social]", "general", "--", "(Social)", "hang out", "(Gaming)", "couch", "<Hide Voice Channels>"]);
        store.all_voice.clear();
        store.voice.clear();
        // Opened (from a link, say): it has a place in the list while it's open.
        store.open_channel = Some(Id(12));
        assert_eq!(rows(&store, gid), ["[Suggested]", "pets", "[Social]", "general", "<Show All>"]);
        assert_eq!(store.first_text_channel(Some(gid)), Some(Id(11)), "a suggestion isn't the server's first channel");
        store.open_channel = None;
        // Read less than three days ago, until the suggestions are cleared.
        let now = chrono::Utc::now().timestamp_millis() as u64;
        store.channels.get_mut(&Id(12)).unwrap().last_message_id = Some(Id::from_timestamp_ms(now - 1000));
        store.read_states.insert(Id(12), ReadState { last_read: Some(Id::from_timestamp_ms(now - 1000)), ..Default::default() });
        assert_eq!(rows(&store, gid)[..2], ["[Suggested]", "pets"]);
        store.suggested_cleared.insert(gid, now);
        assert_eq!(rows(&store, gid)[0], "[Social]");
        // Picking its category puts it there.
        store.channel_flags.insert(Id(30), GuildNotify::CHANNEL_OPT_IN);
        assert_eq!(rows(&store, gid), ["[Social]", "general", "pets", "hang out", "<Show All>"]);
    }

    /// A server with a ping in every kind of place its list may leave out.
    fn pinged_server() -> (Store, Id) {
        let mut store = Store::default();
        store.me = Some(User { id: Id(1), ..Default::default() });
        let thread = |id: &str, name: &str, parent: &str, archived: bool| json!({
            "id": id, "type": 11, "name": name, "parent_id": parent, "last_message_id": "90", "thread_metadata": { "archived": archived }
        });
        let gid = store.upsert_guild(&json!({
            "id": "500", "name": "Server", "owner_id": "2",
            "roles": [{ "id": "500", "name": "@everyone", "permissions": (permissions::VIEW_CHANNEL | permissions::CONNECT).to_string(), "position": 0 }],
            "channels": [
                { "id": "30", "type": 4, "name": "Topics", "position": 1 },
                { "id": "10", "type": 0, "name": "general" },
                { "id": "11", "type": 0, "name": "memes", "parent_id": "30" },
                { "id": "12", "type": 0, "name": "art", "parent_id": "30" }
            ],
            "threads": [thread("20", "joined", "12", false), thread("21", "not joined", "12", false), thread("22", "archived", "10", true)]
        })).unwrap();
        store.my_roles.insert(gid, vec![]);
        store.joined_threads.extend([Id(20), Id(22)]);
        (store, gid)
    }

    fn ping(store: &mut Store, id: u64, mentions: u32) {
        store.read_states.entry(Id(id)).or_default().mentions = mentions;
    }

    /// The server's red number, and the numbers on its list's rows: together
    /// they always say the same, or you can't find what pinged you.
    fn red_numbers(store: &Store, gid: Id) -> (u32, u32) {
        let rows = store.channel_rows(gid);
        let total = rows.iter().map(|r| if let ChannelRow::Channel { id, .. } | ChannelRow::Thread { id, .. } = r { store.mentions(*id) } else { 0 }).sum();
        assert_eq!(store.mentions_by_guild().get(&gid).copied().unwrap_or(0), store.guild_mentions(gid));
        assert_eq!(store.badge_mentions(), store.guild_mentions(gid));
        (store.guild_mentions(gid), total)
    }

    /// A ping (an @everyone) in a thread you never joined, or one archived
    /// since, has no row to show it: it doesn't count, as in Discord.
    #[test]
    fn pings_in_threads_that_are_not_listed_do_not_count() {
        let (mut store, gid) = pinged_server();
        ping(&mut store, 21, 3);
        ping(&mut store, 22, 4);
        assert_eq!(red_numbers(&store, gid), (0, 0));
        assert!(!store.is_unread(Id(22)), "nor does an archived one light up the server");
        store.joined_threads.insert(Id(21));
        assert_eq!(red_numbers(&store, gid), (3, 3));
        // Nor one whose channel isn't known, or a kind the list doesn't show.
        store.upsert_channel(&json!({ "id": "23", "guild_id": "500", "type": 11, "name": "lost", "parent_id": "77", "member": {} }));
        store.upsert_channel(&json!({ "id": "14", "guild_id": "500", "type": 99, "name": "new kind" }));
        ping(&mut store, 23, 5);
        ping(&mut store, 14, 6);
        assert_eq!(red_numbers(&store, gid), (3, 3));
    }

    /// A channel in a category that is gone, or that Discord hides from you,
    /// was listed nowhere.
    #[test]
    fn a_channel_whose_category_is_not_listed_shows_on_top() {
        let (mut store, gid) = pinged_server();
        store.joined_threads.clear();
        ping(&mut store, 11, 1);
        assert_eq!(rows(&store, gid), ["general", "[Topics]", "memes", "art"]);
        store.channels.get_mut(&Id(30)).unwrap().flags = Channel::FLAG_OBFUSCATED;
        assert_eq!(rows(&store, gid), ["general", "memes", "art"]);
        assert_eq!(red_numbers(&store, gid), (1, 1));
        store.remove_channel_by_id(Id(30));
        assert_eq!(rows(&store, gid), ["general", "memes", "art"]);
    }

    /// You read a channel and leave it; Discord is told moments later, and
    /// answers. A ping that came in between lost its red number to that answer.
    #[test]
    fn a_ping_after_reading_outlives_the_answer_to_the_ack() {
        let (mut store, gid) = pinged_server();
        let ch = Id(10);
        let ack = |id: &str| json!({ "channel_id": "10", "message_id": id });
        store.channels.get_mut(&ch).unwrap().last_message_id = Some(Id(100));
        assert_eq!(store.mark_read(ch).map(|m| m.msg), Some(Id(100)));
        store.channels.get_mut(&ch).unwrap().last_message_id = Some(Id(102));
        store.pinged(ch, Id(101));
        store.pinged(ch, Id(102));
        store.message_ack(&ack("100"));
        assert_eq!(red_numbers(&store, gid), (2, 2));
        // Read as far as the first of them on another device, then to the end.
        store.message_ack(&ack("101"));
        assert_eq!(red_numbers(&store, gid), (1, 1));
        store.message_ack(&ack("102"));
        assert_eq!(red_numbers(&store, gid), (0, 0));
        assert!(!store.is_unread(ch) && store.fresh_pings.is_empty());
        // Read here: an ack from before doesn't bring any of them back.
        store.pinged(ch, Id(103));
        store.channels.get_mut(&ch).unwrap().last_message_id = Some(Id(103));
        store.mark_read(ch);
        store.message_ack(&ack("103"));
        assert_eq!(store.mentions(ch), 0);
    }

    /// A muted category only dims its name: the channels in it keep their
    /// unread look, and the server doesn't light up for them.
    #[test]
    fn channels_in_a_muted_category_still_look_unread() {
        let (mut store, gid) = listed_server();
        store.channels.get_mut(&Id(11)).unwrap().last_message_id = Some(Id(99));
        store.muted_channels.insert(Id(30));
        assert!(store.row_unread(Id(11)) && !store.row_muted(Id(11)));
        assert!(!store.is_unread(Id(11)) && !store.guild_has_unread(gid));
        store.muted_channels.insert(Id(11));
        assert!(!store.row_unread(Id(11)) && store.row_muted(Id(11)));
    }

    /// In a server where you pick your channels, the others don't light it up.
    #[test]
    fn channels_you_did_not_pick_do_not_light_up_the_server() {
        let (mut store, gid) = listed_server();
        store.guild_notify.entry(gid).or_default().flags = GuildNotify::OPT_IN_CHANNELS_ON;
        let now = chrono::Utc::now().timestamp_millis() as u64;
        store.channels.get_mut(&Id(12)).unwrap().last_message_id = Some(Id::from_timestamp_ms(now - 1000));
        assert!(!store.guild_has_unread(gid));
        store.channel_flags.insert(Id(12), GuildNotify::CHANNEL_OPT_IN);
        assert!(store.guild_has_unread(gid));
        // Nor does what is more than a week old.
        store.channels.get_mut(&Id(12)).unwrap().last_message_id = Some(Id::from_timestamp_ms(now - 8 * 24 * 60 * 60 * 1000));
        assert!(!store.guild_has_unread(gid));
    }

    #[test]
    fn channel_rows_cache_tracks_membership_and_thread_order() {
        let mut store = Store::default();
        let gid = store.upsert_guild(&json!({"id":"500", "name":"Server", "channels":[]})).unwrap();
        assert!(store.channel_rows_shared(gid).is_empty());
        store.upsert_channel(&json!({"id":"10", "guild_id":"500", "type":0, "name":"general"}));
        let first = store.channel_rows_shared(gid);
        assert_eq!(first.len(), 1);
        store.channels.get_mut(&Id(10)).unwrap().last_message_id = Some(Id(99));
        assert!(Rc::ptr_eq(&first, &store.channel_rows_shared(gid)));
        for id in [20, 21] {
            store.upsert_channel(&json!({"id":id.to_string(), "guild_id":"500", "parent_id":"10", "type":11, "name":"thread"}));
            store.joined_threads.insert(Id(id));
        }
        assert!(matches!(store.channel_rows_shared(gid)[1], ChannelRow::Thread { id: Id(21), .. }));
        store.channels.get_mut(&Id(20)).unwrap().last_message_id = Some(Id(100));
        assert!(matches!(store.channel_rows_shared(gid)[1], ChannelRow::Thread { id: Id(20), .. }));
        store.joined_threads.remove(&Id(21));
        assert_eq!(store.channel_rows_shared(gid).len(), 2);
        store.channels.get_mut(&Id(10)).unwrap().flags |= Channel::FLAG_OBFUSCATED;
        assert!(store.channel_rows_shared(gid).is_empty());
        store.show_hidden = true;
        assert_eq!(store.channel_rows_shared(gid).len(), 2);
        store.remove_channel_by_id(Id(10));
        assert!(store.channel_rows_shared(gid).is_empty());
    }

    #[test]
    fn channel_rows_cache_tracks_overwrites_and_category_opt_in() {
        let mut store = Store::default();
        store.me = Some(User { id: Id(1), ..Default::default() });
        let gid = store.upsert_guild(&json!({
            "id":"500", "name":"Server", "owner_id":"2", "features":["COMMUNITY"],
            "roles":[{"id":"500", "name":"@everyone", "permissions":"1024", "position":0}],
            "channels":[
                {"id":"30", "type":4, "name":"Category"},
                {"id":"10", "type":0, "name":"general", "parent_id":"30",
                    "permission_overwrites":[{"id":"9", "type":0, "deny":"1024", "allow":"0"}]}
            ]
        })).unwrap();
        store.my_roles.insert(gid, vec![]);
        assert_eq!(rows(&store, gid), ["[Category]", "general"]);
        store.my_roles.insert(gid, vec![Id(9)]);
        assert!(store.channel_rows_shared(gid).is_empty());
        store.channels.get_mut(&Id(10)).unwrap().permission_overwrites.clear();
        assert_eq!(rows(&store, gid), ["[Category]", "general"]);
        store.guild_notify.entry(gid).or_default().flags = GuildNotify::OPT_IN_CHANNELS_ON;
        assert!(store.channel_rows_shared(gid).is_empty());
        store.channel_flags.insert(Id(30), GuildNotify::CHANNEL_OPT_IN);
        assert_eq!(rows(&store, gid), ["[Category]", "general"]);
    }

    /// #687: someone joins a "Join to Create" channel, and a bot makes one for
    /// them, which nobody can have picked.
    #[test]
    fn a_voice_channel_in_use_shows_among_picked_channels() {
        let mut store = Store::default();
        store.me = Some(User { id: Id(1), ..Default::default() });
        let gid = store.upsert_guild(&json!({
            "id":"500", "name":"Server", "owner_id":"2", "features":["COMMUNITY"],
            "roles":[{"id":"500", "name":"@everyone", "permissions":"1024", "position":0}],
            "channels":[
                {"id":"30", "type":4, "name":"Rooms"},
                {"id":"10", "type":0, "name":"general"},
                {"id":"11", "type":0, "name":"memes"},
                {"id":"12", "type":2, "name":"Join to Create", "parent_id":"30"}
            ]
        })).unwrap();
        store.my_roles.insert(gid, vec![]);
        store.guild_notify.entry(gid).or_default().flags = GuildNotify::OPT_IN_CHANNELS_ON;
        store.channel_flags.insert(Id(10), GuildNotify::CHANNEL_OPT_IN);
        assert_eq!(rows(&store, gid), ["general", "<Show All>"]);
        store.upsert_channel(&json!({"id":"13", "guild_id":"500", "type":2, "name":"Corro's room", "parent_id":"30"}));
        assert_eq!(rows(&store, gid), ["general", "<Show All>"]);
        store.voice_state_update(&json!({"guild_id":"500", "channel_id":"13", "user_id":"7"}));
        assert_eq!(rows(&store, gid), ["general", "-- Active Now", "Corro's room", "<Show All>"]);
        store.voice_state_update(&json!({"guild_id":"500", "channel_id":null, "user_id":"7"}));
        assert_eq!(rows(&store, gid), ["general", "<Show All>"]);

        // No Community (any more): there's no switch to show the rest with.
        store.guilds.get_mut(&gid).unwrap().guild.features = Some(vec![]);
        assert_eq!(rows(&store, gid), ["general", "memes", "[Rooms]", "Join to Create", "Corro's room"]);
    }

    #[test]
    fn channel_rows_cache_follows_permissions() {
        let mut store = Store::default();
        store.me = Some(User { id: Id(1), ..Default::default() });
        let view = permissions::VIEW_CHANNEL;
        let gid = store
            .upsert_guild(&json!({
                "id": "500", "name": "Server", "owner_id": "2",
                "roles": [
                    { "id": "500", "name": "@everyone", "permissions": view.to_string(), "position": 0 },
                ],
                "channels": [{ "id": "10", "type": 0, "name": "general", "position": 0 }],
            }))
            .unwrap();
        store.my_roles.insert(gid, vec![]);
        let seen = store.channel_rows_shared(gid);
        assert_eq!(rows(&store, gid), ["general"]);

        store.guilds.get_mut(&gid).unwrap().guild.roles[0].permissions = "0".into();
        let hidden = store.channel_rows_shared(gid);
        assert!(!Rc::ptr_eq(&seen, &hidden));
        assert!(hidden.is_empty(), "VIEW_CHANNEL gone: the channel leaves the list");
    }

    #[test]
    fn sums_are_kept_until_the_store_changes() {
        let mut store = Store::default();
        store.me = Some(User { id: Id(1), ..Default::default() });
        store.add_private_channel(&json!({ "id": "30", "type": 3, "last_message_id": "100", "recipients": [] }));
        store.upsert_guild(&json!({ "id": "500", "name": "S", "channels": [
            { "id": "10", "type": 0, "name": "general", "last_message_id": "5" },
        ] }));
        store.version = 7;
        let dms = store.dm_list();
        assert_eq!(&dms[..], [Id(30)]);
        assert!(Rc::ptr_eq(&dms, &store.dm_list()), "dm_list shares its memo");
        assert!(store.guild_unread(Id(500)));
        assert_eq!((store.message_requests(), store.mentions_by_guild().get(&Id(500))), (0, None));
        let list = store.channel_rows_shared(Id(500));
        store.read_states.insert(Id(10), ReadState { last_read: Some(Id(5)), mentions: 2, ..Default::default() });
        store.channels.get_mut(&Id(30)).unwrap().is_message_request = true;
        store.channels.get_mut(&Id(10)).unwrap().name = Some("lounge".into());
        assert!(store.guild_unread(Id(500)), "the guild's unread answer is kept");
        assert_eq!((store.message_requests(), store.mentions_by_guild().get(&Id(500))), (0, None));
        assert!(Rc::ptr_eq(&list, &store.channel_rows_shared(Id(500))));

        store.version = 8;
        assert!(store.dm_list().is_empty(), "the next version is worked out anew");
        assert!(!store.guild_unread(Id(500)), "and sees the read state");
        assert_eq!((store.message_requests(), store.mentions_by_guild().get(&Id(500))), (1, Some(&2)));
        assert_eq!(rows(&store, Id(500)), ["lounge"]);

        // Reading a channel shows at once.
        store.mark_read(Id(10));
        assert_eq!(store.mentions_by_guild().get(&Id(500)), None);
        store.mark_unread_from(Id(10), Id(5));
        assert!(store.guild_unread(Id(500)));
    }
}
