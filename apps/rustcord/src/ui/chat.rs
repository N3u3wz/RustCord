//! The chat area: header, message list, composer and message context menu.

use super::button::{Button, Look, Size};
use super::{format_timestamp, format_unix, human_size, paint_avatar, short_time};
use super::chat_placeholder::Placeholder;
use super::emoji_frecency::{QuickPlace, QuickReaction};
use super::system_lines;
use eframe::egui::epaint::text::BidiMode;
use crate::app::{ContextMenu, EditState, RustCord};
use crate::dates::{Format, Relative, Shown};
use crate::emoji::twemoji_url;
use crate::features::PickerTarget;
use crate::markdown::{self, Block, Inline, LineKind, Style};
use crate::mcp::arrow::{self, Place};
use crate::store::Store;
use crate::style::{bold, bold_font, icon, icon_font};
use discord::http::ProfilePlace;
use discord::model::{channel_kind, Attachment, Channel, DeletedStyle, Id, Message, Reaction, ReactionEmoji, StickerItem, User};
use std::collections::HashMap;
use eframe::egui::{
    self, pos2, vec2, Align, Align2, CentralPanel, Color32, CursorIcon, FontId, Frame, Key, Label, Layout,
    Margin, Modifiers, Order, Pos2, Rect, Response, RichText, Rounding, ScrollArea, Sense, Shape, Stroke, TextEdit,
    TopBottomPanel, Ui,
};

/// The setup steps of a new server's welcome (Discord's channel welcome).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WelcomeStep {
    Invite,
    Personalize,
    Message,
    AddApp,
    Boost,
}

/// Whether a server has apps yet, for "Add your first app" (asked once).
fn welcome_apps_tag(g: Id) -> String {
    format!("welcome:apps:{g}")
}

pub enum UiAction {
    /// The DM start header's Add Friend / Accept (true), Remove Friend / Unblock (false).
    Relationship { user: Id, add: bool },
    Block(Id),
    /// The window of a violation, from its notice in Discord's official DM.
    OpenViolation(u64),
    /// "Wave to …" in a new DM: Wumpus's wave sticker, sent as Discord's greeting.
    Wave(Id),
    /// "Wave to say hi!" under a join message: a waving sticker as a reply to it.
    Greet { channel: Id, msg: Id },
    OpenContext { channel: Id, msg: Id, pos: Pos2 },
    /// An invite card's Join (under message `msg` in `channel`).
    InviteJoin { key: String, msg: Id, channel: Id },
    /// An invite card's Go to Server / Joined / Send a Message.
    InviteGo(String),
    /// A gift card's Accept / Open Gift: the gift window.
    GiftOpen { code: String, channel: Id, custom: bool },
    /// Your own gift that doesn't work: Settings → Gift Inventory.
    GiftInventory,
    Reveal(Id, usize),
    LoadOlder(Id),
    /// The next page below history a jump loaded.
    LoadNewer(Id),
    /// The page around the message you were reading here (channel, message).
    LoadPlace(Id, Id),
    /// Back to the newest messages (Discord's Jump To Present).
    JumpToPresent(Id),
    /// To a chat's very first message (the arrow in its corner).
    JumpToTop(Id),
    /// Not to the message far up after all, which still waits for its turn.
    StopJump(Id),
    Retry(Id),
    RetrySend(Id, Id),
    DiscardSend(Id, Id),
    RemoveAttachment(Id, Id, Id),
    SaveEdit,
    CancelEdit,
    SelectChannel(Id),
    GuildPage(Id, super::guild_pages::GuildPage),
    /// `burst`: the Super Reaction; `location`: see `react_from`.
    React { channel: Id, msg: Id, emoji: ReactionEmoji, burst: bool, location: &'static str },
    Reply { channel: Id, msg: Id },
    StartEdit { channel: Id, msg: Id },
    Forward { channel: Id, msg: Id },
    /// The hover bar's Delete (Shift held): no question asked.
    Delete { channel: Id, msg: Id },
    /// Pin or unpin (asked first unless Shift is held).
    Pin { channel: Id, msg: Id },
    /// Bookmark the message (`save`) or remove its bookmark.
    Bookmark { channel: Id, msg: Id, save: bool },
    CreateThread { channel: Id, msg: Id },
    CopyMessageLink { channel: Id, msg: Id },
    /// With Shift held, as Discord: "channel-message".
    CopyMessageId { channel: Id, msg: Id },
    /// A plugin's message action, from its hover bar button.
    RunPlugin { channel: Id, msg: Id, plugin: usize, action: &'static str },
    /// Hide the Translate plugin's translation of a message.
    DismissTranslation(Id),
    VisibleText(Id, Vec<Id>),
    OpenPicker { channel: Id, msg: Id, pos: Pos2 },
    OpenProfile { user: Box<User>, guild: Option<Id>, pos: Pos2 },
    /// The full profile, opened on one of its tabs (`profile::TAB_*`).
    OpenFullProfile { user: Box<User>, tab: u8 },
    /// A server message's author was right-clicked: the member menu.
    MemberMenu { guild: Id, user: Box<User>, pos: Pos2 },
    /// Open an image / GIF in the in-app viewer.
    View(crate::features::MediaView),
    /// A message's pictures in the viewer, open on the one clicked.
    ViewMany(crate::features::Viewer),
    ExpandCode(String, String),
    /// A GIF's star in a message: favourite it (`add`), or unfavourite it.
    FavoriteGif { gif: discord::settings_proto::FavoriteGif, add: bool },
    /// The pointer reached a GIF's star: load the favourites if they aren't yet.
    LoadFavoriteGifs,
    /// A server tag was clicked: show that server's card.
    OpenTag { guild: Id, pos: Pos2 },
    /// A sticker in a message was clicked: its popout (pack or server).
    /// `fake`: drawn by FakeNitro from a link or a GIF.
    OpenSticker { sticker: discord::model::StickerItem, channel: Id, message: Id, anchor: Rect, fake: bool },
    /// An emoji in a message clicked: its popout.
    OpenEmoji { emoji: super::emoji_popout::Clicked, message: Id, anchor: Rect },
    /// A role's mention: who has it (None: @everyone).
    OpenRole { guild: Id, role: Option<Id>, anchor: Rect },
    AudioToggle(String),
    AudioSeek(String, f32),
    /// Play a track that isn't playing yet from this far in.
    AudioFrom(String, f32),
    /// Mute / unmute one audio file's (or voice message's) player.
    AudioMute(String),
    /// Its volume slider moved (`done`: let go, so it's saved).
    AudioVolume { url: String, level: f32, done: bool },
    /// Play / pause the inline video at this URL (starting it if needed).
    VideoToggle(String),
    VideoSeek(String, f32),
    VideoMute,
    /// The video's volume slider moved (`done`: let go, so it's saved).
    VideoVolume { volume: f32, done: bool },
    VideoFullscreen,
    /// Open the provider's player (YouTube, Spotify…) over an embed.
    PlayEmbed { key: crate::embed_view::Key, channel: Id, src: String, bg: Color32 },
    /// The ✕ beside an embed: remove all embeds from the message.
    SuppressEmbeds { channel: Id, msg: Id },
    /// A reaction's tooltip was clicked: open the Reactions dialog on it.
    OpenReactions { channel: Id, msg: Id, emoji: ReactionEmoji },
    /// A reaction is hovered: find out who reacted.
    FetchReactors { channel: Id, msg: Id, emoji: ReactionEmoji, count: u32, burst: bool },
    /// A `</command:id>` mention was clicked: put it in the message box.
    UseCommand(String),
    /// A link in an embed or a bot's link button was clicked (see `leaving::open_link`).
    OpenUrl(String),
    /// A text attachment's preview wants its file (the first 50 KB).
    FetchTextPreview(String),
    /// A Spotify link's card wants its player page (`spotify_card`).
    FetchSpotifyPage(String),
    /// "View whole file" on a text attachment's preview.
    TextPreviewFull(Attachment, super::text_preview::View),
    /// "Join" on someone's Spotify invite: listen along with them.
    ListenAlong(Id),
    /// "Join" on a friend's game invite.
    JoinGame(Box<crate::game_join::Wish>),
    /// "Invite to Join" on someone's request to join your game (of this
    /// activity), in this channel.
    InviteToGame(Id, Box<discord::model::Activity>),
    /// "Connect Spotify": Settings, Connections.
    OpenConnections,
    /// A bot button / select menu was used.
    Interact { channel: Id, msg: Id, component_type: u8, custom_id: String, values: Option<Vec<discord::model::SelectOption>> },
    /// Open a message's select menu, or close it if it is the open one (its
    /// [`RustCord::open_select`]).
    OpenSelect(egui::Id),
    CloseSelect(egui::Id),
    /// "Dismiss message" on a reply only you can see.
    Dismiss { channel: Id, msg: Id },
    /// Vote in a poll (an empty list takes your votes back).
    PollVote { channel: Id, msg: Id, answers: Vec<u32> },
    OpenVotes { channel: Id, msg: Id, answer: Option<u32> },
    /// An AutoMod alert's buttons: lift the mention-raid restrictions
    /// (true) or open the server's settings (false).
    AutoMod { guild: Id, clear_raid: bool },
    /// Scroll the chat to a message (a closed poll's "View Poll").
    JumpTo { channel: Id, msg: Id },
    /// "pinned messages" in a pin notice: open that channel's pins popout.
    OpenPins(Id),
    /// A step of a new server's welcome list (see `guild_welcome`).
    WelcomeStep(Id, WelcomeStep),
    /// That list wants to know whether the server has apps yet.
    WelcomeApps(Id),
    /// "Add members or roles" and "Edit Channel" at a channel's start.
    LetIn(Id),
    ChannelSettings(Id),
    /// The new-messages bar: jump up to the first message you missed.
    JumpToNew(Id),
    /// The new-messages bar's "Mark As Read".
    MarkRead(Id),
    /// Scrolled up to the NEW line: the bar has done its job.
    HideNewBar(Id),
    /// Open a thread (fetched first if RustCord doesn't know it yet).
    OpenThread(Id),
    /// A forum post's Follow / Following.
    FollowPost { post: Id, follow: bool },
    ThreadMenu(Id, Pos2),
    /// Alt + click on a message: unread from it ("Mark Unread").
    MarkUnreadFrom { channel: Id, msg: Id },
    /// Rencord's MessageSelect: check a message off (or un-check it).
    PickMessage { channel: Id, msg: Id },
    /// No more of the checked messages are deleted.
    StopDeleting,
}

/// The message the chat should scroll to next frame (egui temp data per channel).
fn jump_id(ch: Id) -> egui::Id {
    egui::Id::new(("jump_to", ch.0))
}

/// That a chat is going to its very top: until when it scrolls there (the
/// seconds egui counts), without end while its first messages are still to come.
pub(crate) fn to_top_id(ch: Id) -> egui::Id {
    egui::Id::new(("to_top", ch.0))
}

/// Where the arrow to a chat's top is, while it shows.
fn top_arrow_id(ch: Id) -> egui::Id {
    egui::Id::new(("top_arrow", ch.0))
}

/// That arrow's size, and how long it stays after you scrolled, in seconds.
const TOP_ARROW: f32 = 36.0;
const TOP_ARROW_STAYS: f64 = 3.0;

/// Pages the chat still has to move (up positive), and the pass they were asked in.
fn pages_id(ch: Id) -> egui::Id {
    egui::Id::new(("chat_pages", ch.0))
}

/// Page Up / Page Down (Discord's SCROLL_UP / SCROLL_DOWN): the chat moves
/// `pages` pages (up positive) of 90% of its height when it's next laid out.
pub(super) fn page_chat(ctx: &egui::Context, ch: Id, pages: f32) {
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| {
        let (had, at) = d.get_temp::<(f32, u64)>(pages_id(ch)).unwrap_or_default();
        d.insert_temp(pages_id(ch), (if at == pass { had } else { 0.0 } + pages, pass));
    });
}

/// Whether to ask for older messages, with the view near the top of what's
/// loaded. After a page that added nothing to see (every message in it hidden
/// or folded away, `unseen`) only once you scroll on, as in Discord web:
/// a chat full of people you've blocked is no reason to go through it all.
fn older_wanted(ui: &Ui, ch: Id, cm: &crate::store::ChannelMessages, scrolling: bool, unseen: &dyn Fn(&Message) -> bool) -> bool {
    let asked_id = egui::Id::new(("older_asked", ch.0));
    let Some(first) = cm.list.first().map(|m| m.id) else { return true };
    let asked = ui.data(|d| d.get_temp::<Id>(asked_id));
    let nothing_came = asked.is_some_and(|a| first < a && cm.list.iter().take_while(|m| m.id < a).all(unseen));
    if nothing_came && !scrolling {
        return false;
    }
    ui.data_mut(|d| d.insert_temp(asked_id, first));
    true
}

/// You are scrolling, by wheel, by key or by the bar.
fn scrolls(ui: &Ui) -> bool {
    use egui::Key;
    let keys = [Key::PageUp, Key::PageDown, Key::Home, Key::End, Key::ArrowUp, Key::ArrowDown];
    ui.input(|i| i.smooth_scroll_delta.y != 0.0 || i.pointer.primary_down() || keys.iter().any(|k| i.key_down(*k)))
}

/// How far below the top of a view `view` high a message `height` high goes
/// when you jump to it (as in Discord web): in the middle, 8 px lower, but a
/// tall one with its first line in sight, `edge` from the top.
fn jump_offset(view: f32, height: f32, edge: f32) -> f32 {
    ((view - height) / 2.0 + 8.0).max(edge)
}

/// Since when a chat is in view (the seconds egui counts), and whether any
/// of its messages have shown since.
#[derive(Clone, Copy)]
struct InView {
    pass: u64,
    since: f64,
    shown: bool,
    /// Since when it shows what it shows: its messages fade in when it's opened, or when they
    /// take the stand-ins' place.
    fresh: f64,
}

/// How long a chat that has just been opened waits for its newest messages
/// before it shows the ones it had.
const WAIT_FOR_NEWEST: f64 = 1.0;

fn message_scroll_area(ch: Id, follow_bottom: bool) -> ScrollArea {
    crate::ui::scroll::vertical()
        .id_salt(("messages", ch.0))
        // Room for the bar is always kept, as on Discord. A bar that came and
        // went changed the width of the pictures, with that the chat's height,
        // and so whether the bar was needed: a post that just fits shook.
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
        .stick_to_bottom(follow_bottom)
        .animated(follow_bottom)
        .auto_shrink([false, false])
}

/// The chat's scroll bar: 8 px wide in a gutter of 16.
fn chat_bar() -> egui::style::ScrollStyle {
    egui::style::ScrollStyle { bar_width: 8.0, handle_min_length: 40.0, bar_inner_margin: 4.0, bar_outer_margin: 4.0, ..egui::style::ScrollStyle::solid() }
}

/// Body text size (Discord uses 16px).
/// The chat text size (Discord's 16 px unless changed in Accessibility).
fn text_px() -> f32 {
    super::chat_text()
}

/// `code` laid out in 14 px monospace with Discord's highlight.js colours
/// for `lang`, wrapped at `wrap` (None: one row per line).
pub(super) fn code_job(t: &crate::style::Theme, lang: &str, code: &str, line_height: f32, wrap: Option<f32>) -> egui::text::LayoutJob {
    use crate::highlight::Tok;
    if lang.trim().eq_ignore_ascii_case("ansi") {
        return crate::ansi::job(t, code, line_height, wrap);
    }
    let s = &t.syntax;
    let font = FontId::monospace(14.0);
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = wrap.unwrap_or(f32::INFINITY);
    let push = |job: &mut egui::text::LayoutJob, text: &str, color: Color32| {
        if !text.is_empty() {
            job.append(text, 0.0, egui::TextFormat { font_id: font.clone(), color, line_height: Some(line_height), ..Default::default() });
        }
    };
    let mut at = 0;
    for (start, end, tok) in crate::highlight::highlight(lang, code) {
        push(&mut job, &code[at..start], s.code);
        let color = match tok {
            Tok::Keyword | Tok::Section => s.keyword,
            Tok::Type | Tok::BuiltIn => s.r#type,
            Tok::Title => s.title,
            Tok::Attr => s.attribute,
            Tok::Meta => s.decorator,
            Tok::Number => s.number,
            Tok::Str => s.string,
            Tok::Comment => s.comment,
            Tok::Addition => s.addition,
            Tok::Deletion => s.deletion,
            Tok::Literal | Tok::Plain => s.code,
        };
        push(&mut job, &code[start..end], color);
        at = end;
    }
    push(&mut job, &code[at..], s.code);
    job
}

/// Discord's code background: its blurple at 12 %.
pub(super) fn code_fill() -> Color32 {
    crate::style::rgba(130, 142, 236, 32)
}

/// Discord's system messages (joins, pins, boosts, thread and poll notices):
/// an icon in the avatar gutter, one muted line with the time after it.
pub(super) fn is_system(m: &Message) -> bool {
    match m.kind {
        0 | 19 | 20 | 23 | 24 => false,
        // Always a notice, whatever its text holds (a name, a count, a time).
        1..=12 | 14..=18 | 22 | 27..=32 | 36..=39 | 46 | 52..=54 | FRIEND_REQUEST_ACCEPTED => true,
        // A thread's first message shows the one it was started from.
        Message::THREAD_STARTER => m.content.is_empty() && m.attachments.is_empty() && m.embeds.is_empty() && m.sticker_items.is_empty() && m.components.is_empty() && m.poll.is_none(),
        25 => m.role_subscription_data.is_some(),
        44 => m.purchase_notification.is_some(),
        69 => m.guild_space_data.is_some(),
        33 | 34 | 49 => m.application.is_some(),
        _ => m.content.is_empty() && m.embeds.is_empty() && m.attachments.is_empty() && m.components.is_empty(),
    }
}

/// Discord's FRIEND_REQUEST_ACCEPTED message (type 67), the first thing in a
/// DM once a request is accepted: written by whoever accepted it, with the
/// note the request came with as its text.
const FRIEND_REQUEST_ACCEPTED: u8 = 67;

/// Wumpus waving (a Lottie sticker): what Discord's "Wave to …" sends.
pub(super) const WAVE_STICKER: Id = Id(749_054_660_769_218_631);
/// The stickers "Wave to say hi!" sends (Discord's list), and their formats.
const GREETINGS: [(Id, u8); 6] = [
    (WAVE_STICKER, 3),
    (Id(751_606_379_340_365_864), 3),
    (Id(754_108_890_559_283_200), 3),
    (Id(781_291_131_828_699_156), 2),
    (Id(816_087_792_291_282_944), 3),
    (Id(819_128_604_311_027_752), 3),
];

/// The greeting `me` gets for the join message `msg`, picked as Discord does.
fn greeting_for(me: Id, msg: Id) -> (Id, u8) {
    GREETINGS[((me.timestamp_ms() + msg.timestamp_ms()) % GREETINGS.len() as u64) as usize]
}

/// Channel flag: the DM holds only system messages (Discord's
/// HAS_ONLY_SYSTEM_MESSAGES), e.g. just the accepted friend request.
pub(super) const HAS_ONLY_SYSTEM_MESSAGES: u32 = 1 << 23;

/// RepeatCounter's "×3", centred on `at`.
fn repeat_chip(ui: &Ui, t: &crate::style::Theme, at: egui::Pos2, n: usize) {
    let galley = ui.painter().layout_no_wrap(format!("×{n}"), bold_font(11.0), t.header_primary);
    ui.painter().rect_filled(Rect::from_center_size(at, repeat_chip_size(ui, n)), 4.0, crate::style::overlay(0.16));
    ui.painter().galley(at - galley.size() / 2.0, galley, t.header_primary);
}

fn repeat_chip_size(ui: &Ui, n: usize) -> egui::Vec2 {
    vec2(ui.painter().layout_no_wrap(format!("×{n}"), bold_font(11.0), Color32::PLACEHOLDER).size().x + 8.0, 16.0)
}

/// The icon Discord shows in the gutter of a system message.
fn system_icon(ui: &Ui, t: &crate::style::Theme, kind: u8, rect: Rect) {
    let c = rect.center();
    let p = ui.painter();
    let green = Color32::from_rgb(0x23, 0xa5, 0x5a);
    match kind {
        // Joined / added: Discord's green arrow.
        1 | 7 | 12 | 33 | 49 | 52 => {
            let s = Stroke::new(2.0_f32, green);
            p.line_segment([c - vec2(7.0, 0.0), c + vec2(7.0, 0.0)], s);
            p.line_segment([c + vec2(2.0, -5.0), c + vec2(7.0, 0.0)], s);
            p.line_segment([c + vec2(2.0, 5.0), c + vec2(7.0, 0.0)], s);
        }
        // A call: Discord's phone, green (red for one you missed).
        3 | MISSED_CALL => {
            let color = if kind == MISSED_CALL { t.danger } else { green };
            p.text(c, Align2::CENTER_CENTER, icon::PHONE_CALL, icon_font(18.0), color);
        }
        // Removed / left: the red one, pointing back.
        2 | 34 | 53 | 54 => {
            let s = Stroke::new(2.0_f32, t.danger);
            p.line_segment([c - vec2(7.0, 0.0), c + vec2(7.0, 0.0)], s);
            p.line_segment([c + vec2(-2.0, -5.0), c - vec2(7.0, 0.0)], s);
            p.line_segment([c + vec2(-2.0, 5.0), c - vec2(7.0, 0.0)], s);
        }
        4 | 5 => {
            p.text(c, Align2::CENTER_CENTER, icon::EDIT, icon_font(16.0), t.text_muted);
        }
        6 => {
            p.text(c, Align2::CENTER_CENTER, icon::PIN, icon_font(16.0), t.text_muted);
        }
        27..=31 => {
            p.text(c, Align2::CENTER_CENTER, icon::STAGE, icon_font(18.0), t.text_muted);
        }
        36..=39 => {
            p.text(c, Align2::CENTER_CENTER, icon::SHIELD, icon_font(16.0), t.text_muted);
        }
        25 | 32 => {
            p.text(c, Align2::CENTER_CENTER, icon::CROWN, icon_font(16.0), t.text_muted);
        }
        44 => {
            p.text(c, Align2::CENTER_CENTER, icon::SHOP, icon_font(16.0), t.text_muted);
        }
        // News from the server hub (its game leaderboard, its music).
        69 => {
            p.text(c, Align2::CENTER_CENTER, icon::CROWN, icon_font(16.0), Color32::from_rgb(0xf0, 0xb2, 0x32));
        }
        8..=11 => {
            p.text(c, Align2::CENTER_CENTER, icon::NITRO, icon_font(16.0), Color32::from_rgb(0xff, 0x73, 0xfa));
        }
        18 => {
            p.text(c, Align2::CENTER_CENTER, icon::THREAD, icon_font(18.0), t.text_muted);
        }
        // A friend request accepted: Discord's UserCheckIcon (18 px) in
        // --status-positive.
        FRIEND_REQUEST_ACCEPTED => {
            egui::Image::new(egui::ImageSource::Bytes { uri: "bytes://user-check.svg".into(), bytes: egui::load::Bytes::Static(super::profile::USER_CHECK_SVG.as_bytes()) })
                .tint(green)
                .paint_at(ui, Rect::from_center_size(c, vec2(18.0, 18.0)));
        }
        // Poll results: Discord's three bars.
        46 => {
            for (i, w) in [12.0_f32, 8.0, 10.0].iter().enumerate() {
                let y = c.y - 5.0 + i as f32 * 5.0;
                p.rect_filled(Rect::from_min_size(pos2(c.x - 7.0, y - 1.0), vec2(*w, 2.0)), 1.0, t.text_muted);
            }
        }
        _ => {
            p.circle_filled(c, 2.0, t.text_muted);
        }
    }
}

/// "6d ago" as Discord's thread cards put it.
fn short_ago(ms: u64) -> String {
    let now = chrono::Utc::now().timestamp_millis().max(0) as u64;
    let mins = now.saturating_sub(ms) / 60_000;
    match mins {
        0 => crate::i18n::tr("just now").into(),
        1..=59 => crate::i18n::trf("{mins}m ago", &[("mins", &mins)]),
        60..=1439 => crate::i18n::trf("{hours}h ago", &[("hours", &(mins / 60))]),
        1440..=43_199 => crate::i18n::trf("{days}d ago", &[("days", &(mins / 1440))]),
        _ => crate::i18n::tr("30d+ ago").into(),
    }
}

/// Regular (non-system) messages.
fn is_regular(m: &Message) -> bool {
    matches!(m.kind, 0 | 19)
}

/// Whether `m` starts a group of its own (avatar, name and time) below the one
/// `first` started. Discord's rule: the seven minutes count from the group's
/// first message, and a silent message never goes under one that wasn't. (A new
/// day, the NEW line and a post's first message end a group too.)
fn starts_group(first: &Message, m: &Message) -> bool {
    const HAS_THREAD: u64 = 1 << 5;
    const SILENT: u64 = 1 << 12;
    // What people and bots write; every other kind is a notice from Discord.
    let written = |m: &Message| matches!(m.kind, 0 | 19 | 20 | 23 | 26 | 41 | 45 | 47 | 68);
    let silent = |m: &Message| m.flags & SILENT != 0;
    if m.flags & HAS_THREAD != 0 || matches!(m.kind, 20 | 23) {
        return true;
    }
    if m.kind != 0 {
        // Notices stand close together; a reply always has its own header.
        return !is_system(m) || written(first);
    }
    !written(first)
        || first.author.id != m.author.id
        // (A webhook can speak under many names.)
        || (m.webhook_id.is_some() && first.author.username != m.author.username)
        || first.is_ephemeral() != m.is_ephemeral()
        || m.id.timestamp_ms().abs_diff(first.id.timestamp_ms()) >= 7 * 60_000
        || (silent(m) && !silent(first))
        || (silent(first) && !silent(m) && (m.mention_everyone || !m.mentions.is_empty() || !m.mention_roles.is_empty()))
}

/// Discord offers Edit only on your own text messages: not on system messages
/// ("started a call"), forwards or polls.
pub(super) fn editable(m: &Message) -> bool {
    is_regular(m) && !m.is_forward() && !m.is_voice_message() && m.poll.is_none()
}

/// Width of an emoji picture in the message box.
const COMPOSER_EMOJI: f32 = 22.0;
/// Temp data: the open composer's (channel, expression picker anchor, pass).
pub(super) const EXPRESSION_ANCHOR: &str = "composer_expression_anchor";

/// `text` with each custom emoji (`<:name:id>`) as `:name:`.
pub(super) fn emoji_names(text: &str) -> String {
    if !text.contains('<') {
        return text.to_owned();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        if let Some((n, ..)) = custom_emoji_parts(&chars[i..]) {
            out.push(':');
            out.extend(chars[i..i + n].iter().skip_while(|c| **c != ':').skip(1).take_while(|c| **c != ':'));
            out.push(':');
            i += n;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

/// `<:name:id>` / `<a:name:id>` at the start of `chars`: (length, ID, animated).
pub(super) fn custom_emoji_parts(chars: &[char]) -> Option<(usize, Id, bool)> {
    let end = chars.iter().take(100).position(|c| *c == '>')?;
    let inner: String = chars.get(1..end)?.iter().collect();
    let (animated, rest) = match inner.strip_prefix("a:") {
        Some(r) => (true, r),
        None => (false, inner.strip_prefix(':')?),
    };
    let (name, id) = rest.split_once(':')?;
    if name.is_empty() || !name.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '~') {
        return None;
    }
    let id: u64 = id.parse().ok()?;
    Some((end + 1, Id(id), animated))
}

/// Emoji in message-box text: (first char, char count). Only where they are:
/// their pictures are asked for as they're painted ([`composer_emoji_picture`]).
fn composer_emoji_spans(text: &str) -> Vec<(usize, usize)> {
    // (The legacy chat input shows what you typed, as text.)
    if super::LEGACY_INPUT.load(std::sync::atomic::Ordering::Relaxed) {
        return Vec::new();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '<' {
            if let Some((n, ..)) = custom_emoji_parts(&chars[i..]) {
                out.push((i, n));
                i += n;
                continue;
            }
        }
        if let Some(n) = crate::emoji::emoji_len(&chars, i) {
            out.push((i, n));
            i += n;
            continue;
        }
        i += 1;
    }
    out
}

/// The picture of an emoji in message-box text; a moving one's as it is now.
/// That asks egui for the time, so never from inside a question to egui.
fn composer_emoji_picture(emoji: &[char]) -> String {
    match custom_emoji_parts(emoji) {
        Some((_, id, animated)) => super::emoji_img(id, animated, 48),
        None => twemoji_url(&emoji.iter().collect::<String>()),
    }
}

/// Which side of the line a paragraph starts from (mirrors quotes for RTL).
fn block_is_rtl(block: &Block) -> bool {
    match block {
        Block::Line { inlines, .. } => inlines
            .iter()
            .find_map(|item| match item {
                Inline::Text(s, _) | Inline::Link { text: s, .. } if s.chars().any(char::is_alphabetic) => {
                    egui::epaint::text::plaintext_levels(s).map(|(rtl, _)| rtl)
                }
                _ => None,
            })
            .unwrap_or(false),
        Block::Code { .. } => false,
    }
}

/// The selection on the message box's right-to-left rows. egui highlights a
/// row's selection from the first selected character's x to the last one's,
/// which is backwards (so nothing) where the row runs right to left; this
/// fills the span those characters cover instead. Rows egui already
/// highlighted, and rows selected from end to end, are left to egui.
fn paint_rtl_selection(ui: &Ui, slot: egui::layers::ShapeIdx, out: &egui::text_edit::TextEditOutput) {
    let Some(range) = out.state.cursor.char_range() else { return };
    let (first, last) = (range.primary.index.min(range.secondary.index), range.primary.index.max(range.secondary.index));
    if first == last {
        return;
    }
    let fill = ui.visuals().selection.bg_fill;
    let clip = out.response.rect.intersect(ui.clip_rect());
    let mut shapes = Vec::new();
    let mut row_start = 0;
    for row in &out.galley.rows {
        let row_end = row_start + row.glyphs.len();
        let whole_row = first < row_start && last > row_end;
        if !whole_row && first < row_end && last > row_start && row.glyphs.iter().any(|g| g.is_rtl()) {
            let a = first.saturating_sub(row_start);
            let b = (last - row_start).min(row.glyphs.len());
            if a < b && row.x_offset(a) >= row.x_offset(b) {
                for (x0, x1) in super::selection::row_spans(row, a..b) {
                    let rect = Rect::from_min_max(
                        pos2(out.galley_pos.x + x0, out.galley_pos.y + row.rect.min.y),
                        pos2(out.galley_pos.x + x1, out.galley_pos.y + row.rect.max.y),
                    )
                    .intersect(clip);
                    if rect.is_positive() {
                        shapes.push(Shape::rect_filled(rect, 0.0, fill));
                    }
                }
            }
        }
        row_start = row_end + usize::from(row.ends_with_newline);
    }
    if !shapes.is_empty() {
        ui.painter().set(slot, Shape::Vec(shapes));
    }
}

/// The message box gives up buttons before its text gets narrower than this.
const COMPOSER_TEXT_MIN: f32 = 120.0;
/// Around the text you type, inside the message box's field.
const COMPOSER_MARGIN: egui::Vec2 = vec2(4.0, 17.0);

/// A mention pill's padding left and right of its name (Discord's `0 2px`).
const PILL_PAD: f32 = 2.0;

/// The mention pills in message-box text (see [`super::mentions::pill_spans`]),
/// less any with an edge inside one of the `emoji`.
fn composer_pills(text: &str, picked: &[crate::features::PickedMention], emoji: &[(usize, usize)]) -> Vec<(usize, usize, u32)> {
    let mut pills = super::mentions::pill_spans(text, picked);
    let inside = |i: usize| emoji.iter().any(|&(s, n)| s < i && i < s + n);
    pills.retain(|&(s, n, _)| !inside(s) && !inside(s + n));
    pills
}

/// What the keyboard treats as one thing in message-box text: emoji and
/// mention pills, as (first char, chars), in order.
fn composer_atoms(text: &str, picked: &[crate::features::PickedMention]) -> Vec<(usize, usize)> {
    let emoji = composer_emoji_spans(text);
    let mut atoms: Vec<(usize, usize)> = composer_pills(text, picked, &emoji).iter().map(|&(s, n, _)| (s, n)).collect();
    atoms.extend(emoji);
    // (A pill before an emoji in it, so the whole pill is what's found.)
    atoms.sort_unstable_by_key(|&(s, n)| (s, std::cmp::Reverse(n)));
    atoms
}

/// [`composer_atoms`] and the mentions written out (`<@id>`), which Discord's
/// box shows as pills.
fn keyboard_atoms(text: &str, picked: &[crate::features::PickedMention]) -> Vec<(usize, usize)> {
    let mut atoms = composer_atoms(text, picked);
    if text.contains('<') && !super::LEGACY_INPUT.load(std::sync::atomic::Ordering::Relaxed) {
        let chars: Vec<char> = text.chars().collect();
        atoms.extend((0..chars.len()).filter_map(|i| Some((i, written_mention(&chars[i..])?))));
        atoms.sort_unstable_by_key(|&(s, n)| (s, std::cmp::Reverse(n)));
    }
    atoms
}

/// How long the mention at the start of `chars` is: `<@id>`, `<@!id>`, `<@&id>` or `<#id>`.
fn written_mention(chars: &[char]) -> Option<usize> {
    let before = match chars {
        ['<', '@', '!' | '&', ..] => 3,
        ['<', '@' | '#', ..] => 2,
        _ => return None,
    };
    let digits = chars[before..].iter().take_while(|c| c.is_ascii_digit()).count();
    ((1..=20).contains(&digits) && chars.get(before + digits) == Some(&'>')).then_some(before + digits + 1)
}

/// An emoji or a mention is one thing to the keyboard, like Discord:
/// Backspace / Delete beside one removes all of it (an emoji is `<:name:id>`,
/// or several code points, underneath), not one character of it, and Ctrl
/// with them takes the text up to it, never a piece of it. For the focused
/// box `id`, before it draws; returns where its caret was.
fn delete_whole_atom(ui: &Ui, id: egui::Id, text: &mut String, picked: &[crate::features::PickedMention]) -> Option<egui::text::CCursorRange> {
    let caret = TextEdit::load_state(ui.ctx(), id).and_then(|s| s.cursor.char_range())?;
    if caret.primary.index != caret.secondary.index {
        return Some(caret);
    }
    let was = caret.primary.index;
    if let Some(at) = ui.input_mut(|i| take_deletions(&mut i.events, text, picked, was)) {
        if let Some(mut st) = TextEdit::load_state(ui.ctx(), id) {
            st.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(at))));
            st.store(ui.ctx(), id);
        }
    }
    Some(caret)
}

/// Does the deletions among `events` that need [`atom_deletion`], with the
/// caret at `at`: where it is afterwards, or None when the text box's own
/// rule does for all of them.
fn take_deletions(events: &mut Vec<egui::Event>, text: &mut String, picked: &[crate::features::PickedMention], mut at: usize) -> Option<usize> {
    use egui::text_selection::text_cursor_state::{ccursor_next_word, ccursor_previous_word};
    // (backwards, by word), with the keys egui's text box has for them. Ctrl, or ⌥ on
    // macOS, for a word; ⌘ takes the whole line, which has no piece of an emoji.
    let deletion = |event: &egui::Event| match event {
        egui::Event::Key { key: Key::Backspace, pressed: true, modifiers: m, .. } if !m.mac_cmd => Some((true, m.ctrl || m.alt)),
        egui::Event::Key { key: Key::Delete, pressed: true, modifiers: m, .. } if !m.mac_cmd => Some((false, m.ctrl || m.alt)),
        egui::Event::Key { key: Key::W, pressed: true, modifiers: m, .. } if m.ctrl => Some((true, true)),
        egui::Event::Key { key: Key::H, pressed: true, modifiers: m, .. } if m.ctrl => Some((true, false)),
        _ => None,
    };
    let edits = |event: &egui::Event| matches!(event, egui::Event::Text(_) | egui::Event::Paste(_) | egui::Event::Cut | egui::Event::Ime(_) | egui::Event::Key { pressed: true, .. });
    // A slow frame has several, and the later ones must not reach into an emoji either.
    let several = events.iter().filter(|e| deletion(e).is_some()).count() > 1;
    let mut taken = false;
    // (Those after something typed are the text box's: they take that away again.)
    while let Some((n, (back, word))) = events.iter().position(edits).and_then(|n| Some((n, deletion(&events[n])?))) {
        let own = || {
            let caret = egui::text::CCursor::new(at);
            match (back, word) {
                (true, true) => ccursor_previous_word(text, caret).index..at,
                (true, false) => at.saturating_sub(1)..at,
                (false, true) => at..ccursor_next_word(text, caret).index,
                (false, false) => at..at + 1,
            }
        };
        let gone = atom_deletion(text, &keyboard_atoms(text, picked), at, back, word);
        let Some(gone) = gone.or_else(|| several.then(own)) else { break };
        text.replace_range(char_to_byte(text, gone.start)..char_to_byte(text, gone.end), "");
        events.remove(n);
        at = gone.start;
        taken = true;
    }
    taken.then_some(at)
}

/// The characters Backspace (`back`) or Delete removes at `at` because of one
/// of the `atoms`: the atom beside the caret, or, by `word`, the text up to
/// the next atom when the word would reach into it. None where the text box's
/// own rule is right.
fn atom_deletion(text: &str, atoms: &[(usize, usize)], at: usize, back: bool, word: bool) -> Option<std::ops::Range<usize>> {
    use egui::text_selection::text_cursor_state::{ccursor_next_word, ccursor_previous_word};
    let atoms = || atoms.iter().filter(|(_, n)| *n > 1);
    if let Some(&(s, n)) = atoms().find(|(s, n)| if back { *s < at && at <= s + n } else { *s <= at && at < s + n }) {
        return Some(s..s + n);
    }
    let caret = egui::text::CCursor::new(at);
    if !word {
        None
    } else if back {
        let edge = atoms().map(|(s, n)| s + n).filter(|e| *e < at).max()?;
        (ccursor_previous_word(text, caret).index < edge).then_some(edge..at)
    } else {
        let edge = atoms().map(|(s, _)| *s).filter(|s| *s > at).min()?;
        (ccursor_next_word(text, caret).index > edge).then_some(at..edge)
    }
}

#[test]
fn deleting_by_word_never_cuts_an_emoji() {
    let text = "hi <:crab:123> yes, <:crab:123>!";
    let atoms = keyboard_atoms(text, &[]);
    assert_eq!(atoms, [(3, 11), (20, 11)]);
    let gone = |at: usize, back: bool, word: bool| atom_deletion(text, &atoms, at, back, word);
    // Beside one: all of it, with Ctrl or without.
    assert_eq!((gone(14, true, true), gone(14, true, false)), (Some(3..14), Some(3..14)));
    assert_eq!((gone(3, false, true), gone(3, false, false)), (Some(3..14), Some(3..14)));
    // Only a space, or an exclamation mark, between: that, and the emoji stays.
    assert_eq!(gone(15, true, true), Some(14..15));
    assert_eq!(gone(32, true, true), Some(31..32));
    assert_eq!(gone(2, false, true), Some(2..3));
    // A word between: the text box takes the word by itself.
    assert_eq!(gone(18, true, true), None);
    assert_eq!(gone(15, true, false), None);
    assert_eq!(gone(0, false, true), None);
    assert_eq!(gone(14, false, true), None);
}

#[test]
fn a_mention_written_out_goes_whole() {
    let deleted = |text: &str, keys: &[(Key, Modifiers)]| {
        let at = text.chars().position(|c| c == '|').unwrap();
        let mut text = text.replace('|', "");
        let mut events: Vec<egui::Event> = keys.iter().map(|&(key, modifiers)| egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }).collect();
        let at = take_deletions(&mut events, &mut text, &[], at);
        if let Some(at) = at {
            text.insert(char_to_byte(&text, at), '|');
        }
        (text, events.len())
    };
    let (back, delete) = ((Key::Backspace, Modifiers::NONE), (Key::Delete, Modifiers::NONE));
    let ctrl_back = (Key::Backspace, Modifiers::CTRL);
    for mention in ["<@123>", "<@!123>", "<@&123>", "<#123>", "<:crab:123>"] {
        assert_eq!(deleted(&format!("hi {mention}|"), &[back]), ("hi |".into(), 0));
        assert_eq!(deleted(&format!("hi {mention}|"), &[ctrl_back]), ("hi |".into(), 0));
        assert_eq!(deleted(&format!("hi {mention}|"), &[(Key::W, Modifiers::CTRL)]), ("hi |".into(), 0));
        assert_eq!(deleted(&format!("hi {mention}|"), &[(Key::H, Modifiers::CTRL)]), ("hi |".into(), 0));
        assert_eq!(deleted(&format!("|{mention} hi"), &[delete]), ("| hi".into(), 0));
        // Several in one frame.
        assert_eq!(deleted(&format!("a {mention}b|"), &[back, back, back]), ("a|".into(), 0));
        assert_eq!(deleted(&format!("a {mention} b|"), &[ctrl_back, ctrl_back]), (format!("a {mention}|"), 0));
        assert_eq!(deleted(&format!("a {mention} b|"), &[ctrl_back, ctrl_back, ctrl_back]), ("a |".into(), 0));
    }
    // Text, and what only looks like one: the text box's own rule.
    for text in ["hi|", "<@>|", "<@12a>|", "< @123>|", "<@123|"] {
        assert_eq!(deleted(text, &[back]), (text.replace('|', ""), 1));
    }
    assert_eq!(deleted("|", &[back, back]), ("|".into(), 0));
    assert_eq!(deleted("|", &[delete, delete]), ("|".into(), 0));
}

/// The caret never rests inside an emoji or a mention: an arrow key steps
/// over it (`before`: where the caret was), a click lands on its nearer
/// side, and a selection has all of it or nothing.
fn keep_caret_off_atoms(ui: &Ui, id: egui::Id, out: &mut egui::text_edit::TextEditOutput, text: &str, picked: &[crate::features::PickedMention], before: Option<usize>) {
    let Some(r) = out.state.cursor.char_range() else { return };
    let was = (r.primary.index, r.secondary.index);
    // (Only keys go by direction. A drag would jump between a pill's two
    // sides, as `before` is where the last frame left the caret.)
    let before = before.filter(|_| !ui.input(|i| i.pointer.primary_down()));
    let to = off_atoms(was, &keyboard_atoms(text, picked), before);
    if to == was {
        return;
    }
    let keep = |old: egui::text::CCursor, new: usize| if old.index == new { old } else { egui::text::CCursor::new(new) };
    out.state.cursor.set_char_range(Some(egui::text::CCursorRange { primary: keep(r.primary, to.0), secondary: keep(r.secondary, to.1) }));
    out.state.clone().store(ui.ctx(), id);
    ui.ctx().request_repaint();
}

/// Where a selection's (primary, secondary) end goes: see [`keep_caret_off_atoms`].
fn off_atoms((p, q): (usize, usize), atoms: &[(usize, usize)], before: Option<usize>) -> (usize, usize) {
    let around = |i: usize| atoms.iter().find(|(s, n)| *s < i && i < s + n).map(|(s, n)| (*s, s + n));
    let primary = match (around(p), before) {
        (None, _) => p,
        // (A double-click on a word of a pill.)
        (Some((start, end)), _) if p != q && around(q) == Some((start, end)) => if p > q { end } else { start },
        (Some((start, end)), Some(o)) if o >= end => start,
        (Some((start, end)), Some(o)) if o <= start => end,
        (Some((start, end)), _) => if p - start < end - p { start } else { end },
    };
    let secondary = match around(q) {
        _ if p == q => primary,
        None => q,
        Some((start, end)) => if q < p { start } else { end },
    };
    (primary, secondary)
}

#[test]
fn the_caret_stays_out_of_an_emoji() {
    let atoms = [(3, 11)];
    // An arrow key goes over it, with Shift too; a click to its nearer side.
    assert_eq!(off_atoms((4, 4), &atoms, Some(3)), (14, 14));
    assert_eq!(off_atoms((13, 13), &atoms, Some(14)), (3, 3));
    assert_eq!(off_atoms((4, 3), &atoms, Some(3)), (14, 3));
    assert_eq!(off_atoms((13, 3), &atoms, Some(14)), (3, 3));
    assert_eq!(off_atoms((5, 5), &atoms, None), (3, 3));
    assert_eq!(off_atoms((12, 12), &atoms, None), (14, 14));
    // A double-click on a word in it, or a selection that starts in it: all of it.
    for before in [None, Some(0), Some(3), Some(14), Some(20)] {
        assert_eq!(off_atoms((9, 5), &atoms, before), (14, 3));
        assert_eq!(off_atoms((14, 5), &atoms, before), (14, 3));
        assert_eq!(off_atoms((20, 5), &atoms, before), (20, 3));
        assert_eq!(off_atoms((0, 5), &atoms, before), (0, 14));
        assert_eq!(off_atoms((20, 1), &atoms, before), (20, 1));
    }
}

/// A pill's colours: its role colour (`color`, 0 for none) on a tint of it,
/// else Discord's mention blue on the accent, as [`role_chip`] draws them.
pub(super) fn pill_colors(t: &crate::style::Theme, color: u32) -> (Color32, Color32) {
    let a = |c: Color32, alpha: f32| crate::style::rgba(c.r(), c.g(), c.b(), (alpha * 255.0).round() as u8);
    if color != 0 {
        let c = Color32::from_rgb((color >> 16) as u8, (color >> 8) as u8, color as u8);
        return (c, a(c, 0.1));
    }
    let fg = t.brand_shade(if t.gradient.is_some() { Color32::from_rgb(187, 200, 255) } else { Color32::from_rgb(169, 187, 255) });
    (fg, a(t.accent, 0.24))
}

/// Character offsets, like the emoji and mention runs. Keep the marker
/// editable and don't style examples inside fenced code.
fn subtext_runs(text: &str) -> Vec<std::ops::Range<usize>> {
    let mut runs = Vec::new();
    if !text.contains("-# ") {
        return runs;
    }
    let mut start = 0;
    let mut fenced = false;
    for line in text.split_inclusive('\n') {
        let end = start + line.chars().count();
        if !fenced && line.starts_with("-# ") {
            runs.push(start..end);
        }
        fenced ^= line.matches("```").count() % 2 != 0;
        start = end;
    }
    runs
}

#[test]
fn subtext_only_at_line_starts_outside_code() {
    assert_eq!(subtext_runs("é -# x\n-# 🎵\na\n```\n-# b\n```\n-# "), [7..12, 27..30]);
}

/// Message-box layout: normal text; each emoji as one character as wide as
/// its picture (painted on top by [`paint_composer_emoji`]), so the caret and
/// a selection go around it; and each mention pill in its colour, with room
/// for its padding (its background is painted by [`paint_composer_pills`]).
/// Pills are drawn here even when `color` is transparent for typing effects:
/// nobody types one.
fn composer_layout(ui: &Ui, t: &crate::style::Theme, text: &str, picked: &[crate::features::PickedMention], font: FontId, color: Color32, wrap: f32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = wrap;
    job.bidi = BidiMode::Start;
    let normal = egui::TextFormat::simple(font.clone(), color);
    let row_h = ui.fonts(|f| f.row_height(&font));
    let picture = egui::TextFormat { line_height: Some(row_h), picture: COMPOSER_EMOJI, ..egui::TextFormat::simple(font.clone(), Color32::TRANSPARENT) };
    let chars: Vec<char> = text.chars().collect();
    let emoji = composer_emoji_spans(text);
    let pills = composer_pills(text, picked, &emoji);
    // Runs end at every emoji's and pill's edges.
    let mut cuts: Vec<usize> = emoji.iter().map(|&(s, n)| [s, s + n]).chain(pills.iter().map(|&(s, n, _)| [s, s + n])).flatten().collect();
    let small = subtext_runs(text);
    cuts.extend(small.iter().flat_map(|r| [r.start, r.end]));
    // ("@silent" at the start, in the colour of a link.)
    let silent = if discord::model::silent_text(text).is_some() { "@silent".len() } else { 0 };
    cuts.push(silent);
    let mut small = small.iter().peekable();
    cuts.push(chars.len());
    cuts.sort_unstable();
    cuts.dedup();
    let pad = |i: usize| pills.iter().filter(|&&(s, n, _)| s == i || s + n == i).count() as f32 * PILL_PAD;
    let mut i = 0;
    for end in cuts {
        if end <= i {
            continue;
        }
        let run: String = chars[i..end].iter().collect();
        if emoji.iter().any(|&(s, _)| s == i) {
            job.append(&run, pad(i), picture.clone());
        } else if let Some(&(_, _, c)) = pills.iter().find(|&&(s, n, _)| s <= i && i < s + n) {
            let format = egui::TextFormat { isolate: true, font_id: crate::style::medium(font.size), color: pill_colors(t, c).0, line_height: Some(row_h), ..Default::default() };
            job.append(&run, pad(i), format);
        } else {
            while small.peek().is_some_and(|r| r.end <= i) {
                small.next();
            }
            let mut style = normal.clone();
            if small.peek().is_some_and(|r| r.contains(&i)) {
                style.font_id.size *= 0.875;
                if color != Color32::TRANSPARENT {
                    style.color = t.text_muted;
                }
            }
            if i < silent && color != Color32::TRANSPARENT {
                style.color = t.text_link;
            }
            job.append(&run, pad(i), style);
        }
        i = end;
    }
    if job.sections.is_empty() {
        job.append("", 0.0, normal);
    }
    job
}

/// The backgrounds of the message box's mention pills, into `slot` (behind
/// the text): on each row a pill is on, from its padding left of its first
/// character to its padding right of its last, with Discord's 3 px corners.
fn paint_composer_pills(ui: &Ui, t: &crate::style::Theme, slot: egui::layers::ShapeIdx, out: &egui::text_edit::TextEditOutput, text: &str, picked: &[crate::features::PickedMention]) {
    let pills = composer_pills(text, picked, &composer_emoji_spans(text));
    if pills.is_empty() {
        return;
    }
    let mut shapes = Vec::new();
    let mut row_start = 0;
    for row in &out.galley.rows {
        let row_end = row_start + row.glyphs.len();
        for &(s, n, color) in &pills {
            let (a, b) = (s.max(row_start), (s + n).min(row_end));
            if a >= b {
                continue;
            }
            let (x0, x1) = row.glyphs[a - row_start..b - row_start].iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(x0, x1), g| (x0.min(g.pos.x), x1.max(g.pos.x + g.advance_width)));
            let rect = Rect::from_min_max(pos2(x0 - PILL_PAD, row.rect.min.y), pos2(x1 + PILL_PAD, row.rect.max.y)).translate(out.galley_pos.to_vec2());
            shapes.push(Shape::rect_filled(rect, 3.0, pill_colors(t, color).1));
        }
        row_start = row_end + usize::from(row.ends_with_newline);
    }
    if !shapes.is_empty() {
        ui.painter().with_clip_rect(out.text_clip_rect.intersect(ui.clip_rect())).set(slot, Shape::Vec(shapes));
    }
}

/// `text` with the code of every server invite link replaced by dots.
pub(super) fn mask_invites(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    loop {
        let hit = ["discord.gg/", "discord.com/invite/", "discordapp.com/invite/"].iter().filter_map(|p| rest.find(p).map(|i| i + p.len())).min();
        let Some(i) = hit else { break };
        out.push_str(&rest[..i]);
        let code = rest[i..].find(|c: char| !(c.is_ascii_alphanumeric() || c == '-')).unwrap_or(rest.len() - i);
        if code > 0 {
            out.push_str("\u{2022}\u{2022}\u{2022}");
        }
        rest = &rest[i + code..];
    }
    out.push_str(rest);
    out
}

/// Byte offset of the `ci`-th character of `s` (its length past the end).
fn char_to_byte(s: &str, ci: usize) -> usize {
    s.char_indices().nth(ci).map_or(s.len(), |(i, _)| i)
}

/// The spell checker's red wavy underlines (Chrome's look: a 1 px wave, 4 px
/// long and 2 px tall, just under the baseline) below each misspelled word.
fn paint_misspellings(ui: &Ui, out: &egui::text_edit::TextEditOutput, text: &str, ranges: &[std::ops::Range<usize>]) {
    if ranges.is_empty() {
        return;
    }
    let painter = ui.painter().with_clip_rect(out.text_clip_rect.intersect(ui.clip_rect()));
    let red = Color32::from_rgb(240, 71, 71);
    for r in ranges {
        let (a, b) = (text[..r.start].chars().count(), text[..r.end].chars().count());
        let mut row_start = 0usize;
        for row in &out.galley.rows {
            let row_end = row_start + row.glyphs.len();
            if a < row_end && b > row_start {
                let lo = a.saturating_sub(row_start);
                let hi = (b - row_start).min(row.glyphs.len());
                let y = out.galley_pos.y + row.rect.bottom() - 2.0;
                for (span_l, span_r) in super::selection::row_spans(row, lo..hi) {
                    let (x0, x1) = (out.galley_pos.x + span_l, out.galley_pos.x + span_r);
                    let mut points = Vec::new();
                    let mut x = x0;
                    let mut up = false;
                    while x <= x1 {
                        points.push(pos2(x, y + if up { -1.0 } else { 1.0 }));
                        up = !up;
                        x += 2.0;
                    }
                    if points.len() > 1 {
                        painter.add(egui::Shape::line(points, Stroke::new(1.0_f32, red)));
                    }
                }
            }
            row_start = row_end + usize::from(row.ends_with_newline);
        }
    }
}

/// Paint the emoji pictures over the room [`composer_layout`] left.
/// `shift`: how far the character at an index is moved right now (typing effects).
fn paint_composer_emoji(ui: &Ui, galley: &egui::Galley, galley_pos: Pos2, clip: Rect, text: &str, shift: &dyn Fn(usize) -> egui::Vec2) {
    let spans = composer_emoji_spans(text);
    if spans.is_empty() {
        return;
    }
    // Char index → (glyph x, row rect), in galley coordinates.
    let mut glyphs: Vec<(f32, Rect)> = Vec::new();
    for row in &galley.rows {
        for g in &row.glyphs {
            glyphs.push((g.pos.x, row.rect));
        }
        if row.ends_with_newline {
            glyphs.push((row.rect.right(), row.rect));
        }
    }
    let painter = ui.painter().with_clip_rect(clip.intersect(ui.clip_rect()));
    let chars: Vec<char> = text.chars().collect();
    for (start, n) in spans {
        let Some(&(x, row)) = glyphs.get(start) else { continue };
        let size = COMPOSER_EMOJI - 2.0;
        let r = Rect::from_min_size(galley_pos + vec2(x + 1.0, row.center().y - size / 2.0) + shift(start), vec2(size, size));
        if !painter.clip_rect().intersects(r) {
            continue;
        }
        let url = composer_emoji_picture(&chars[start..start + n]);
        if let Ok(egui::load::TexturePoll::Ready { texture }) = egui::Image::new(url).load_for_size(ui.ctx(), r.size()) {
            painter.image(texture.id, super::contained(r, texture.size), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        }
    }
}

/// The message is just a link to a GIF / image that Discord shows as media:
/// Discord hides the link text then.
pub(super) fn link_only_media(m: &Message) -> bool {
    let c = m.content.trim();
    let single_url = (c.starts_with("https://") || c.starts_with("http://")) && !c.contains(char::is_whitespace);
    single_url && m.embeds.iter().any(|e| matches!(e.kind.as_deref(), Some("gifv" | "image")))
}

/// A lone link Discord would show as media, judged by the link itself: the
/// GIF services' pages and direct picture / clip files. (For a quoted
/// message whose embed isn't known here, e.g. one that was still unfurling.)
fn media_link(content: &str) -> bool {
    let c = content.trim();
    if !(c.starts_with("https://") || c.starts_with("http://")) || c.contains(char::is_whitespace) {
        return false;
    }
    let rest = c.split_once("://").map_or("", |(_, r)| r);
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let host = host.trim_start_matches("www.").to_ascii_lowercase();
    let path = path.split(['?', '#']).next().unwrap_or("").to_ascii_lowercase();
    let gif_page = match host.as_str() {
        "tenor.com" => path.starts_with("view/") || path.contains("/view/"),
        "giphy.com" => path.starts_with("gifs/") || path.starts_with("clips/"),
        "klipy.com" => path.starts_with("gifs/") || path.starts_with("gif/") || path.starts_with("clips/"),
        "media.tenor.com" | "c.tenor.com" | "media.giphy.com" | "i.giphy.com" | "static.klipy.com" | "i.imgur.com" => true,
        h => h.starts_with("media") && h.ends_with(".giphy.com"),
    };
    gif_page || [".gif", ".gifv", ".png", ".jpg", ".jpeg", ".webp", ".avif"].iter().any(|e| path.ends_with(e))
}

/// Discord's voice message waveform width for a message `secs` long: from 40 px at half a
/// second to 294 px at 45 seconds, cut to whole 6 px bar steps (less the last gap).
fn waveform_width(secs: f32) -> f32 {
    let w = if secs <= 0.5 { 40.0 } else if secs >= 45.0 { 294.0 } else { (secs - 0.5) / 44.5 * 254.0 + 40.0 };
    6.0 * ((w + 4.0) / 6.0).floor() - 4.0
}

/// Voice message waveforms as bar heights, by attachment URL and bar count: each one is
/// decoded once instead of every frame. The last 64 are kept.
#[derive(Clone, Default)]
struct Waveforms(std::collections::VecDeque<(egui::Id, std::sync::Arc<[f32]>)>);

fn waveform_cached(ui: &Ui, url: &str, waveform: &str, count: usize) -> std::sync::Arc<[f32]> {
    let key = egui::Id::new((url, count));
    ui.data_mut(|d| {
        let cache = d.get_temp_mut_or_default::<Waveforms>(egui::Id::new("voice_waveforms"));
        if let Some((_, bars)) = cache.0.iter().find(|(k, _)| *k == key) {
            return bars.clone();
        }
        let bars: std::sync::Arc<[f32]> = crate::audio::waveform_bars(waveform, count).into();
        if cache.0.len() == 64 {
            cache.0.pop_front();
        }
        cache.0.push_back((key, bars.clone()));
        bars
    })
}

/// A disc with a top-to-bottom gradient (Discord's play buttons). A plain anti-aliased disc
/// underneath smooths the gradient mesh's hard rim.
fn gradient_disc(painter: &egui::Painter, center: Pos2, radius: f32, top: Color32, bottom: Color32) {
    const STEPS: u32 = 24;
    painter.circle_filled(center, radius, top.lerp_to_gamma(bottom, 0.5));
    let at = |y: f32| top.lerp_to_gamma(bottom, ((y - center.y) / (2.0 * radius) + 0.5).clamp(0.0, 1.0));
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(center, at(center.y));
    for i in 0..STEPS {
        let angle = i as f32 / STEPS as f32 * std::f32::consts::TAU;
        let p = center + (radius - 0.5) * vec2(angle.cos(), angle.sin());
        mesh.colored_vertex(p, at(p.y));
    }
    for i in 0..STEPS {
        mesh.add_triangle(0, 1 + i, 1 + (i + 1) % STEPS);
    }
    painter.add(Shape::mesh(mesh));
}

/// What a reply's quoted line says in place of text, like Discord: nothing
/// to quote but a sticker or an attachment / media link.
pub(super) fn reply_placeholder(r: &Message) -> Option<&'static str> {
    if r.is_voice_message() {
        return Some(crate::i18n::tr("Click to see voice message"));
    }
    if !r.content.trim().is_empty() && !link_only_media(r) && !media_link(&r.content) {
        return None;
    }
    if r.poll.is_some() {
        return None;
    }
    Some(crate::i18n::tr(if !r.sticker_items.is_empty() {
        "Click to see sticker"
    } else if r.interaction_metadata.is_some() {
        "Click to see command"
    } else if r.is_components_v2() {
        "Click to see message"
    } else {
        "Click to see attachment"
    }))
}

/// `who` is the author as the channel names them (server or friend nickname).
/// Notes in the log, once each, which of Discord's message types RustCord
/// can't draw yet (the number says what to add).
fn note_unknown_kind(kind: u8) {
    static SEEN: std::sync::Mutex<Vec<u8>> = std::sync::Mutex::new(Vec::new());
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if !seen.contains(&kind) {
        seen.push(kind);
        log::info!("chat: messages of type {kind} can't be shown yet");
    }
}

/// How long a call lasted, the way Discord says it ("a few seconds", "5 minutes").
pub(crate) fn lasted(secs: i64) -> String {
    let minutes = (secs as f64 / 60.0).round() as i64;
    let hours = (secs as f64 / 3600.0).round() as i64;
    match secs {
        ..=44 => crate::i18n::tr("a few seconds").into(),
        45..=89 => crate::i18n::tr("a minute").into(),
        90..=2_699 => crate::i18n::trf("{minutes} minutes", &[("minutes", &minutes)]),
        2_700..=5_399 => crate::i18n::tr("an hour").into(),
        5_400..=79_199 => crate::i18n::trf("{hours} hours", &[("hours", &hours)]),
        79_200..=129_599 => crate::i18n::tr("a day").into(),
        _ => crate::i18n::trf("{days} days", &[("days", &((secs as f64 / 86_400.0).round() as i64))]),
    }
}

/// A DM call's line, and whether it is one you missed: "X started a call." while it
/// runs, then "X started a call that lasted …" or "You missed a call from X that lasted …".
fn call_text(m: &Message, who: &str, me: Option<Id>) -> (String, bool) {
    let seconds = m.call.as_ref().and_then(|c| c.ended_timestamp.as_deref()).and_then(|end| {
        let start = chrono::DateTime::parse_from_rfc3339(&m.timestamp).ok()?;
        let end = chrono::DateTime::parse_from_rfc3339(end).ok()?;
        Some((end - start).num_seconds().max(0))
    });
    let missed = Some(m.author.id) != me && m.call.as_ref().is_some_and(|c| me.is_some_and(|me| !c.participants.contains(&me)));
    match seconds {
        None => (crate::i18n::trf("{who} started a call.", &[("who", &who)]), false),
        Some(s) if missed => (crate::i18n::trf("You missed a call from {who} that lasted {duration}.", &[("who", &who), ("duration", &lasted(s))]), true),
        Some(s) => (crate::i18n::trf("{who} started a call that lasted {duration}.", &[("who", &who), ("duration", &lasted(s))]), false),
    }
}

/// `system_icon`'s kind for a missed call (no Discord message type uses it).
const MISSED_CALL: u8 = 253;

/// Discord's NEW line colour (--background-feedback-notification).
const NEW_RED: Color32 = Color32::from_rgb(210, 45, 57);
/// The height of the date over a day's first message, and where in it the
/// line is.
const DATE_LINE: f32 = 36.0;
/// The space right of a message's text.
pub(in crate::ui) const TEXT_RIGHT: f32 = 24.0;
const DATE_LINE_AT: f32 = 24.0;
/// Discord's ChatCheckIcon (Mark As Read), in white.
const CHAT_CHECK_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none"><path fill="#fff" d="M12.66 21.98c.4-.03.56-.51.28-.8l-.06-.06a3 3 0 1 1 4.24-4.24l.53.52c.2.2.5.2.7 0l2.53-2.52a3 3 0 0 1 .64-.5c.14-.07.24-.2.27-.34a10 10 0 1 0-18.24 3.32c.13.19.11.44-.04.61l-2.06 2.37A1 1 0 0 0 2.2 22H12c.22 0 .44 0 .66-.02Z"/><path fill="#fff" d="M23.7 17.7a1 1 0 0 0-1.4-1.4L18 20.58l-2.3-2.3a1 1 0 0 0-1.4 1.42l3 3a1 1 0 0 0 1.4 0l5-5Z"/></svg>"##;

/// Why a run of messages is folded into one row, as Discord web does: their
/// author is someone you blocked or ignored, or a suspended account whose
/// messages Discord hides (those can't be opened).
#[derive(Clone, Copy, PartialEq)]
enum Fold {
    Filtered(Id),
    Blocked,
    Ignored,
    Suspended,
}

/// Message flag: from a suspended account (Discord's HIDDEN_SUSPENDED_USER).
const HIDDEN_SUSPENDED_USER: u64 = 1 << 17;

fn fold_of(m: &Message, relationships: &HashMap<Id, discord::model::Relationship>) -> Option<Fold> {
    if is_system(m) {
        return None;
    }
    if m.flags & HIDDEN_SUSPENDED_USER != 0 {
        return Some(Fold::Suspended);
    }
    match relationships.get(&m.author.id) {
        Some(r) if r.kind == 2 => Some(Fold::Blocked),
        Some(r) if r.user_ignored => Some(Fold::Ignored),
        _ => None,
    }
}

/// A folded run being laid out: the slot its background goes in (while it
/// is open) and where it starts.
struct FoldRun {
    kind: Fold,
    open: bool,
    bg: egui::layers::ShapeIdx,
    top: f32,
}

impl FoldRun {
    /// An open run gets Discord's hover colour behind it, bar and messages.
    fn close(self, ui: &Ui, fill: Color32) {
        if self.open {
            let r = ui.max_rect();
            ui.painter().set(self.bg, Shape::rect_filled(Rect::from_x_y_ranges(r.x_range(), self.top..=ui.cursor().top()), 0.0, fill));
        }
    }
}

/// The red NEW line (no date on it) at `y`, across the message list.
fn new_line(ui: &Ui, y: f32) {
    let r = ui.max_rect();
    let right = r.right() - 14.0;
    ui.painter().rect_filled(Rect::from_x_y_ranges((r.left() + 16.0)..=right, y..=y + 1.0), 0.0, NEW_RED);
    new_pill(ui.painter(), right, y);
}

/// Discord's red "NEW" tag at the right end of the line at `y`: a 13 px
/// pill with an arrow-shaped cap on its left.
fn new_pill(painter: &egui::Painter, right: f32, y: f32) {
    let galley = painter.layout_no_wrap(crate::i18n::tr("NEW").into(), bold_font(10.0), Color32::WHITE);
    let w = 1.0 + galley.size().x + 4.0;
    let pill = Rect::from_min_max(pos2(right - w, y - 7.0), pos2(right, y + 6.0));
    painter.rect_filled(pill, Rounding { nw: 0.0, sw: 0.0, ne: 4.0, se: 4.0 }, NEW_RED);
    // The cap: Discord's 8×13 arrow (path + its 1 px stroke).
    let (x0, y0) = (pill.left() - 8.0, pill.top());
    let cap = [(8.5, 0.0), (6.9, 0.3), (5.4, 1.2), (0.2, 6.5), (5.4, 11.8), (6.9, 12.7), (8.5, 13.0)];
    painter.add(Shape::convex_polygon(cap.iter().map(|&(x, yy)| pos2(x0 + x, y0 + yy)).collect(), NEW_RED, Stroke::NONE));
    painter.galley(pos2(pill.left() + 1.0, pill.center().y - galley.size().y / 2.0), galley, Color32::WHITE);
}

/// A reaction's emoji as a picture, `size` px at most.
fn reaction_picture(emoji: &ReactionEmoji, size: u32) -> Option<String> {
    match (emoji.id, emoji.name.as_deref()) {
        (Some(id), _) => Some(super::emoji_img(id, emoji.animated, size)),
        (None, Some(name)) => Some(twemoji_url(name)),
        _ => None,
    }
}

/// Where the "who reacted" lookup for a reaction is kept (a changed count
/// asks again).
fn reactors_tag(msg: Id, emoji: &ReactionEmoji, count: u32, burst: bool) -> String {
    format!("rx:{msg}:{}:{}:{count}:{burst}", emoji.id.map_or(0, |i| i.0), emoji.name.as_deref().unwrap_or(""))
}

fn local_day(ts: &str) -> Option<chrono::NaiveDate> {
    chrono::DateTime::parse_from_rfc3339(ts).ok().and_then(|d| crate::dates::local_date(d.timestamp()))
}

/// What an image attachment shows at most `max_w` wide, and at what size:
/// a right-sized copy from Discord's media proxy, a GIF's original file (so
/// it plays), or the bytes of one being sent.
fn attachment_picture(a: &Attachment, max_w: f32) -> (String, egui::Vec2) {
    let (w, h) = fit(a.width.unwrap_or(550) as f32, a.height.unwrap_or(350) as f32, max_w, 350.0);
    (picture_url(a, w, h), vec2(w, h))
}

/// An image attachment's address for drawing it at about `w` × `h`: a copy
/// Discord's media proxy makes at that size, with all its frames for one that
/// moves; a GIF's original (so it plays); a file being sent, its own bytes.
pub(super) fn picture_url(a: &Attachment, w: f32, h: f32) -> String {
    let base = if a.proxy_url.is_empty() { &a.url } else { &a.proxy_url };
    if base.starts_with("bytes://") {
        base.clone()
    } else if is_gif_attachment(a) {
        a.url.clone()
    } else {
        let base = super::gif_star::proxied_src(base, moves(a));
        let transcode = super::embeds::is_discord_proxy(&base)
            && (super::embeds::needs_webp(&a.filename, a.content_type.as_deref(), moves(a)) || super::embeds::needs_webp(&base, a.content_type.as_deref(), moves(a)));
        let format = if transcode { "format=webp&" } else { "" };
        super::embeds::append_query(&base, &format!("{format}width={}&height={}", w as u32, h as u32))
    }
}

/// Discord found a picture that isn't a GIF to be animated: a WebP, an APNG.
fn moves(a: &Attachment) -> bool {
    a.flags & super::gif_star::ANIMATED != 0 && !is_gif_attachment(a)
}

/// The viewer for an image attachment, at a size that fits a big window.
pub(super) fn attachment_view(a: &Attachment) -> crate::features::MediaView {
    let natural = (a.width.unwrap_or(1200) as f32, a.height.unwrap_or(800) as f32);
    let (vw, vh) = fit(natural.0, natural.1, 1600.0, 1000.0);
    let image = if is_gif_attachment(a) { a.url.clone() } else { picture_url(a, vw, vh) };
    // The strip's thumbnail: a still the size of its 40 px cell.
    let (tw, th) = cover(natural.0, natural.1, vec2(40.0, 40.0));
    let base = if a.proxy_url.is_empty() { &a.url } else { &a.proxy_url };
    let thumb = if (is_gif_attachment(a) || moves(a)) && !base.starts_with("bytes://") {
        format!("{base}{}width={}&height={}", if base.contains('?') { '&' } else { '?' }, tw as u32, th as u32)
    } else {
        picture_url(a, tw, th)
    };
    let file = crate::features::MediaFile { id: a.id, name: a.filename.clone(), bytes: a.size, alt: a.description.clone().filter(|d| !d.is_empty()), thumb };
    crate::features::MediaView { image, video: None, link: a.url.clone(), size: Some(natural), file: Some(file) }
}

/// A picture or a video: what goes in Discord's media mosaic.
fn is_visual(a: &Attachment) -> bool {
    a.is_image() || (crate::video_player::is_video(&a.filename, a.content_type.as_deref()) && a.width.is_some())
}

/// The size of the copy of a `w` × `h` picture that covers `cell` (no larger than the picture).
pub(super) fn cover(w: f32, h: f32, cell: egui::Vec2) -> (f32, f32) {
    let scale = (cell.x / w.max(1.0)).max(cell.y / h.max(1.0)).min(1.0);
    (w * scale, h * scale)
}

fn is_gif_attachment(a: &Attachment) -> bool {
    a.content_type.as_deref() == Some("image/gif") || a.filename.to_ascii_lowercase().ends_with(".gif")
}

/// Start decoding a message's pictures before its row comes into view (in
/// the background; the row draws them once there). Not GIFs, which play
/// from their own file, nor spoilers, nor what the content filters cover
/// (`mask`, `valid`: see `crate::sensitive`).
fn decode_ahead(ctx: &egui::Context, m: &Message, max_w: f32, mask: u8, valid: i64, no_mosaic: bool) {
    // In a mosaic, each picture at the size that covers its cell.
    let visual: Vec<&Attachment> = m.attachments.iter().filter(|a| is_visual(a)).collect();
    let cells = if visual.len() >= 2 && !no_mosaic {
        let sizes: Vec<(f32, f32)> = visual.iter().map(|a| (a.width.unwrap_or(550) as f32, a.height.unwrap_or(350) as f32)).collect();
        visual.iter().map(|a| a.id).zip(mosaic(&sizes, max_w).0.into_iter().zip(sizes)).collect()
    } else {
        std::collections::HashMap::new()
    };
    for a in m.attachments.iter().filter(|a| a.is_image() && !is_gif_attachment(a) && !moves(a) && !a.filename.starts_with("SPOILER_") && crate::sensitive::attachment(a, mask, valid) == crate::sensitive::Scan::Clear) {
        let url = match cells.get(&a.id) {
            Some((cell, (w, h))) => {
                let (cw, ch) = cover(*w, *h, cell.size());
                picture_url(a, cw, ch)
            }
            None => attachment_picture(a, max_w).0,
        };
        if url.starts_with("https://") {
            let _ = ctx.try_load_image(&url, egui::load::SizeHint::default());
        }
    }
}

pub(super) fn fit(w: f32, h: f32, max_w: f32, max_h: f32) -> (f32, f32) {
    let scale = (max_w / w).min(max_h / h).min(1.0);
    ((w * scale).max(1.0), (h * scale).max(1.0))
}

/// Discord's media mosaic (its `MediaMosaic`): where each of a message's
/// pictures and videos goes, on a `max_w` column with 4 px gaps, and the
/// height it takes. `sizes`: each item's own width and height.
/// - 2: side by side, as tall as the taller fits in a square (280 at most);
/// - 3: one big on the left (two thirds), two stacked on the right, 350 tall;
/// - 4: two by two, 173 px rows;
/// - 5 to 10: rows of three squares, after one full-width item (280 tall at
///   most) or two side by side when the rest isn't rows of three.
pub(super) fn mosaic(sizes: &[(f32, f32)], max_w: f32) -> (Vec<Rect>, f32) {
    const GAP: f32 = 4.0;
    let half = (max_w - GAP) / 2.0;
    let pair = |sizes: &[(f32, f32)], out: &mut Vec<Rect>| -> f32 {
        let h = sizes.iter().map(|&(w, h)| fit(w, h, half, half).1).fold(0.0, f32::max).min(280.0);
        out.push(Rect::from_min_size(Pos2::ZERO, vec2(half, h)));
        out.push(Rect::from_min_size(pos2(half + GAP, 0.0), vec2(half, h)));
        h
    };
    let mut out = Vec::new();
    let height = match sizes.len() {
        0 => 0.0,
        1 => {
            let (w, h) = fit(sizes[0].0, sizes[0].1, max_w, 350.0);
            out.push(Rect::from_min_size(Pos2::ZERO, vec2(w, h)));
            h
        }
        2 => pair(sizes, &mut out),
        3 => {
            let (big, small, row) = ((max_w - GAP) * 2.0 / 3.0, (max_w - GAP) / 3.0, (350.0 - GAP) / 2.0);
            out.push(Rect::from_min_size(Pos2::ZERO, vec2(big, 350.0)));
            out.push(Rect::from_min_size(pos2(big + GAP, 0.0), vec2(small, row)));
            out.push(Rect::from_min_size(pos2(big + GAP, row + GAP), vec2(small, row)));
            350.0
        }
        4 => {
            let row = (350.0 - GAP) / 2.0;
            for i in 0..4 {
                out.push(Rect::from_min_size(pos2((i % 2) as f32 * (half + GAP), (i / 2) as f32 * (row + GAP)), vec2(half, row)));
            }
            350.0
        }
        n => {
            let lead = n % 3;
            let top = match lead {
                1 => {
                    let (w, h) = sizes[0];
                    let h = (max_w * h / w.max(1.0)).min(280.0);
                    out.push(Rect::from_min_size(Pos2::ZERO, vec2(max_w, h)));
                    h + GAP
                }
                2 => pair(&sizes[..2], &mut out) + GAP,
                _ => 0.0,
            };
            let cell = (max_w - 2.0 * GAP) / 3.0;
            for i in 0..n - lead {
                out.push(Rect::from_min_size(pos2((i % 3) as f32 * (cell + GAP), top + (i / 3) as f32 * (cell + GAP)), vec2(cell, cell)));
            }
            let rows = ((n - lead) / 3) as f32;
            top + rows * cell + (rows - 1.0) * GAP
        }
    };
    (out, height)
}

/// Discord's mention: medium weight, 3 px corners, 2 px of padding each
/// side. Blurple at 24 % (solid, white text when hovered); a role mention
/// takes the role's colour at 10 % (30 % hovered).
fn mention_chip(ui: &mut Ui, t: &crate::style::Theme, text: String, size: f32, role: Option<Color32>) -> Response {
    mention_chip_with(ui, t, None, text, size, role, true)
}

/// [`mention_chip`] with an icon before the text (channel mentions), and
/// `interactive` off for mentions that do nothing when clicked (roles,
/// @everyone): those don't light up or show a hand.
fn mention_chip_with(ui: &mut Ui, t: &crate::style::Theme, glyph: Option<&str>, text: String, size: f32, role: Option<Color32>, interactive: bool) -> Response {
    role_chip(ui, t, glyph, text, size, role, None, interactive)
}

/// Whether the pointer was over message `id` last frame (the row's size
/// isn't known until it's laid out).
fn message_hovered(ui: &Ui, id: Id) -> bool {
    let frame = ui.ctx().cumulative_pass_nr();
    ui.data(|d| d.get_temp::<(Id, u64)>(egui::Id::new("chat_hover_msg"))).is_some_and(|(hovered, f)| hovered == id && f + 2 >= frame)
}

/// [`mention_chip_with`], and a role's gradient colours over its text when
/// it has them (Discord: tinted by the first colour, the name in the
/// gradient, sliding while hovered).
#[allow(clippy::too_many_arguments)]
fn role_chip(ui: &mut Ui, t: &crate::style::Theme, glyph: Option<&str>, text: String, size: f32, role: Option<Color32>, gradient: Option<super::role_style::RoleGradient>, interactive: bool) -> Response {
    let fg = role.unwrap_or_else(|| t.brand_shade(if t.gradient.is_some() { Color32::from_rgb(187, 200, 255) } else { Color32::from_rgb(169, 187, 255) }));
    let font = crate::style::medium(size);
    let mut job = egui::text::LayoutJob::simple(text.clone(), font.clone(), fg, f32::INFINITY);
    job.bidi = BidiMode::Plaintext;
    let galley = ui.painter().layout_job(job);
    // A channel's name is drawn as the channel list draws it: its emoji as
    // pictures and its "┃" / "」" separators the way Discord shows them.
    // (Measured with a painter that draws nothing.)
    let text_w = if glyph.is_some() { super::paint_text_emoji(ui, &ui.painter().with_clip_rect(Rect::NOTHING), Pos2::ZERO, &text, font.clone(), fg).width() } else { galley.size().x };
    // Discord's channel icon: 1 em wide, a little gap before the name.
    let icon_w = if glyph.is_some() { size + 2.0 } else { 0.0 };
    // (In 14 px text the chip stays inside the 18 px line.)
    let h = if size < text_px() { galley.size().y.min((size * 9.0 / 7.0).round()) } else { galley.size().y };
    let (rect, resp) = ui.allocate_exact_size(vec2(icon_w + text_w + 4.0, h), if interactive { Sense::click() } else { Sense::hover() });
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let hovered = interactive && resp.hovered();
    let a = |c: Color32, alpha: f32| crate::style::rgba(c.r(), c.g(), c.b(), (alpha * 255.0).round() as u8);
    let (bg, fg) = match role {
        Some(c) => (a(c, if hovered { 0.3 } else { 0.1 }), c),
        None if hovered => (t.accent, Color32::WHITE),
        None => (a(t.accent, 0.24), fg),
    };
    ui.painter().rect_filled(rect, 3.0, bg);
    if let Some(g) = glyph {
        ui.painter().text(pos2(rect.left() + 2.0 + size / 2.0, rect.center().y), Align2::CENTER_CENTER, g, icon_font(size * 0.9), fg);
        super::paint_emoji_line(ui, ui.painter(), pos2(rect.left() + 2.0 + icon_w, rect.center().y), &text, font, fg, false, Some(rect.right() - 2.0));
    } else if let Some(g) = gradient {
        let over = resp.hovered();
        super::role_style::paint(ui.painter(), pos2(rect.left() + 2.0 + icon_w, rect.center().y - galley.size().y / 2.0), &galley, g, over, over);
    } else {
        ui.painter().galley_with_override_text_color(pos2(rect.left() + 2.0 + icon_w, rect.center().y - galley.size().y / 2.0), galley, fg);
    }
    if interactive {
        resp.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        resp
    }
}

/// One piece of a channel or message link drawn as a mention.
pub(super) enum LinkPiece {
    /// A server: its icon and name.
    Server(Option<String>, String),
    /// A channel: its icon and name (in italics when it's unknown).
    Channel(&'static str, String, bool),
    /// A message: Discord's chat bubble.
    Message,
}

/// A channel or message link as Discord draws one: a mention whose pieces
/// (where it is, then what) are parted by a small chevron.
fn link_chip(ui: &mut Ui, t: &crate::style::Theme, pieces: &[LinkPiece], size: f32) -> Response {
    let fg = t.brand_shade(if t.gradient.is_some() { Color32::from_rgb(187, 200, 255) } else { Color32::from_rgb(169, 187, 255) });
    let font = crate::style::medium(size);
    let italic = FontId::new(size, crate::style::markup_family(false, true));
    let measure = |s: &str, f: &FontId| super::paint_text_emoji(ui, &ui.painter().with_clip_rect(Rect::NOTHING), Pos2::ZERO, s, f.clone(), fg).width();
    let icon_w = size + 2.0;
    let widths: Vec<f32> = pieces
        .iter()
        .map(|p| match p {
            LinkPiece::Server(_, name) => icon_w + measure(name, &font),
            LinkPiece::Channel(_, name, it) => icon_w + measure(name, if *it { &italic } else { &font }),
            LinkPiece::Message => size,
        })
        .collect();
    let sep = size * 0.9;
    let h = ui.painter().layout_no_wrap("A".into(), font.clone(), fg).size().y;
    let h = if size < text_px() { h.min((size * 9.0 / 7.0).round()) } else { h };
    let w = widths.iter().sum::<f32>() + sep * pieces.len().saturating_sub(1) as f32 + 4.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(w, h), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    let (bg, fg) = if resp.hovered() { (t.accent, Color32::WHITE) } else { (crate::style::rgba(t.accent.r(), t.accent.g(), t.accent.b(), 61), fg) };
    let p = ui.painter();
    p.rect_filled(rect, 3.0, bg);
    let (mut x, y) = (rect.left() + 2.0, rect.center().y);
    for (i, (piece, w)) in pieces.iter().zip(&widths).enumerate() {
        if i > 0 {
            p.text(pos2(x + sep / 2.0, y), Align2::CENTER_CENTER, icon::CHEVRON_SMALL_RIGHT, icon_font(size * 0.8), fg);
            x += sep;
        }
        match piece {
            LinkPiece::Server(icon_url, name) => {
                let r = Rect::from_center_size(pos2(x + size / 2.0, y), vec2(size * 0.9, size * 0.9));
                match icon_url {
                    Some(u) => egui::Image::new(u.as_str()).rounding(r.width() / 2.0).show_loading_spinner(false).paint_at(ui, r),
                    None => {
                        p.circle_filled(r.center(), r.width() / 2.0, t.bg_tertiary);
                        p.with_clip_rect(r).text(r.center(), Align2::CENTER_CENTER, super::acronym(name), crate::style::medium(size * 0.45), t.text_normal);
                    }
                }
                super::paint_text_emoji(ui, p, pos2(x + icon_w, y), name, font.clone(), fg);
            }
            LinkPiece::Channel(glyph, name, it) => {
                p.text(pos2(x + size / 2.0, y), Align2::CENTER_CENTER, *glyph, icon_font(size * 0.9), fg);
                super::paint_text_emoji(ui, p, pos2(x + icon_w, y), name, if *it { italic.clone() } else { font.clone() }, fg);
            }
            LinkPiece::Message => {
                p.text(pos2(x + size / 2.0, y), Align2::CENTER_CENTER, icon::CHAT, icon_font(size * 0.9), fg);
            }
        }
        x += w;
    }
    resp
}

/// A game mention (`<@$id>`), as Discord draws one: a mention with the
/// game's icon (16 px, 4 px corners, 3 px before the name), "@game Name"
/// on hover. (Discord opens the game's page on a click, which RustCord
/// doesn't have.)
fn game_chip(ui: &mut Ui, t: &crate::style::Theme, name: &str, icon: Option<String>, size: f32) -> Response {
    let fg = t.brand_shade(if t.gradient.is_some() { Color32::from_rgb(187, 200, 255) } else { Color32::from_rgb(169, 187, 255) });
    let galley = ui.painter().layout_no_wrap(name.to_string(), crate::style::medium(size), fg);
    let h = if size < text_px() { galley.size().y.min((size * 9.0 / 7.0).round()) } else { galley.size().y };
    let (rect, resp) = ui.allocate_exact_size(vec2(2.0 + size + 3.0 + galley.size().x + 2.0, h), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 3.0, crate::style::rgba(t.accent.r(), t.accent.g(), t.accent.b(), 61));
    let pic = Rect::from_min_size(pos2(rect.left() + 2.0, rect.center().y - size / 2.0), vec2(size, size));
    match icon {
        Some(url) => {
            egui::Image::new(url).rounding(4.0).show_loading_spinner(false).paint_at(ui, pic);
        }
        None => {
            p.text(pic.center(), Align2::CENTER_CENTER, icon::GAME_CONTROLLER, icon_font(size * 0.9), fg);
        }
    }
    p.galley_with_override_text_color(pos2(pic.right() + 3.0, rect.center().y - galley.size().y / 2.0), galley, fg);
    resp.on_hover_text(format!("@game {name}"))
}

/// An emoji in a line of text. Discord's 22 px emoji sit inside the 22 px
/// line without making it taller, so the widget is only as tall as the text
/// and the picture overhangs it; jumbo emoji (emoji-only messages) take
/// their full size.
fn inline_emoji(ui: &mut Ui, url: String, text_size: f32, emoji_size: f32) -> Response {
    if emoji_size > text_size * 1.5 {
        let (rect, resp) = ui.allocate_exact_size(vec2(emoji_size, emoji_size), Sense::click());
        super::paint_contained(ui, rect, egui::Image::new(url));
        return resp;
    }
    let row_h = ui.fonts(|f| f.row_height(&FontId::proportional(text_size)));
    let (rect, resp) = ui.allocate_exact_size(vec2(emoji_size, row_h.min(emoji_size)), Sense::click());
    super::paint_contained(ui, Rect::from_center_size(rect.center(), vec2(emoji_size, emoji_size)), egui::Image::new(url));
    resp
}

/// A spoilered file that isn't a picture (Discord's spoilerContainer): its
/// box in the spoiler grey with the "SPOILER" tag; a click shows it.
fn spoiler_cover(ui: &mut Ui, t: &crate::style::Theme, a: &Attachment, size: egui::Vec2, actions: &mut Vec<UiAction>) {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    let (hidden, hover, _) = spoiler_colors(t);
    ui.painter().rect_filled(rect, 8.0, if resp.hovered() { hover } else { hidden });
    super::embeds::spoiler_tag(ui, rect, resp.hovered());
    if resp.clicked() {
        actions.push(UiAction::Reveal(a.id, 0));
    }
}

/// Discord's spoiler colours: (hidden, hidden + hovered, revealed).
pub(super) fn spoiler_colors(t: &crate::style::Theme) -> (Color32, Color32, Color32) {
    let (mut hidden, mut hover) = (Color32::from_rgb(103, 102, 112), Color32::from_rgb(132, 133, 141));
    if t.gradient.is_some() {
        // A client theme mixes its dark base in (color-mix … 66 %).
        hidden = hidden.lerp_to_gamma(t.overlays.color, 0.4);
        hover = hover.lerp_to_gamma(t.overlays.color, 0.4);
    }
    (hidden, hover, crate::style::rgba(151, 151, 159, 31))
}

/// The boxes over a line's hidden text, or behind it once it is open: one for
/// each row of a spoiler, whatever is in it (words, a mention, an emoji).
#[derive(Default)]
struct Covers {
    /// Where they are drawn: before the first text they are for.
    slot: Option<egui::layers::ShapeIdx>,
    /// Which spoiler, its box in one row, and whether that is hidden.
    boxes: Vec<(usize, Rect, bool)>,
    pointed: Option<usize>,
}

impl Covers {
    /// A piece of a spoiler is about to be drawn.
    fn before(&mut self, ui: &Ui) {
        self.slot.get_or_insert_with(|| ui.painter().add(Shape::Noop));
    }

    /// It was drawn (or would have been) at `rect`.
    fn add(&mut self, spoiler: usize, rect: Rect, hidden: bool) {
        // (Not where there is nothing, as at the end of a row.)
        if rect.width() <= 0.5 {
            return;
        }
        let rect = rect.expand2(vec2(0.0, 1.0));
        match self.boxes.last_mut() {
            Some((last, there, _)) if *last == spoiler && (there.center().y - rect.center().y).abs() < rect.height() / 3.0 => *there = there.union(rect),
            _ => self.boxes.push((spoiler, rect, hidden)),
        }
    }

    fn add_rows(&mut self, spoiler: usize, pos: Pos2, galley: &egui::Galley, hidden: bool) {
        for row in &galley.rows {
            self.add(spoiler, row.rect.translate(pos.to_vec2()), hidden);
        }
    }

    /// A hidden piece: pointed at, the whole spoiler lights up, and a click
    /// opens it.
    fn cover(&mut self, r: Response, message: Id, spoiler: usize, actions: &mut Vec<UiAction>) {
        let r = r.on_hover_cursor(CursorIcon::PointingHand);
        if r.hovered() {
            self.pointed = Some(spoiler);
        }
        if r.clicked() {
            actions.push(UiAction::Reveal(message, spoiler));
        }
    }

    fn paint(self, ui: &Ui, t: &crate::style::Theme) {
        let Some(slot) = self.slot else { return };
        let (hidden, pointed, open) = spoiler_colors(t);
        let shapes = self.boxes.into_iter().map(|(spoiler, rect, covered)| {
            let color = match covered {
                true if self.pointed == Some(spoiler) => pointed,
                true => hidden,
                false => open,
            };
            Shape::rect_filled(rect, 4.0, color)
        });
        ui.painter().set(slot, Shape::Vec(shapes.collect()));
    }
}

/// Discord's box in place of the composer on a message request: "Accept the
/// request to send a message…" with Decline / Accept DM. Some(accepted).
pub(super) fn request_bar(ui: &mut Ui, t: &crate::style::Theme) -> Option<bool> {
    let mut answer = None;
    Frame::none()
        .fill(Color32::from_black_alpha(31))
        .stroke(Stroke::new(1.0_f32, crate::style::overlay(0.2)))
        .rounding(8.0)
        .inner_margin(Margin::same(12.0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if Button::primary("Accept DM").size(Size::Sm).show(ui, t).clicked() {
                        answer = Some(true);
                    }
                    if Button::secondary("Decline").size(Size::Sm).show(ui, t).clicked() {
                        answer = Some(false);
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(Label::new(RichText::new(crate::i18n::tr("Accept the request to send a message, view attachments and use links.")).size(15.0).color(t.text_muted)).wrap());
                    });
                });
            });
        });
    answer
}

/// A context-menu row with just a label (the message box's Cut / Copy /
/// Paste); greyed out and inert when `enabled` is false.
/// A Discord-style context menu row: icon, label, optional submenu chevron.
fn menu_row(ui: &mut Ui, t: &crate::style::Theme, glyph: &str, label: &str, danger: bool, chevron: bool) -> Response {
    super::ctx_row(ui, t, Some(glyph), label, chevron.then_some(icon::CHEVRON), danger, true)
}

/// A 32×32 icon button in the channel header toolbar.
pub(super) fn header_icon(ui: &mut Ui, t: &crate::style::Theme, glyph: &str, active: bool, tip: &str) -> Response {
    // Discord: 32 px buttons, 20 px icons in --text-muted (white when on / hovered).
    let (r, b) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::click());
    let b = b.on_hover_cursor(egui::CursorIcon::PointingHand);
    super::a11y(&b, egui::WidgetType::Button, tip);
    let c = if active || b.hovered() { t.header_primary } else { t.text_muted };
    super::paint_icon(ui.painter(), Rect::from_center_size(r.center(), vec2(20.0, 20.0)), glyph, c);
    b.on_hover_text(tip)
}

/// A header button that can't be used here, greyed out.
fn header_icon_off(ui: &mut Ui, t: &crate::style::Theme, glyph: &str, why: &str) {
    let (r, b) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::hover());
    super::paint_icon(ui.painter(), Rect::from_center_size(r.center(), vec2(20.0, 20.0)), glyph, t.text_muted.gamma_multiply(0.5));
    b.on_hover_text(why);
}

/// Discord's mark for something new on a header button: an 8 px dot at its
/// icon's bottom right, with a gap around it.
fn header_dot(ui: &Ui, t: &crate::style::Theme, button: Rect) {
    let c = button.center() + vec2(5.0, 5.0);
    ui.painter().circle_filled(c, 6.0, t.page(t.bg_primary));
    ui.painter().circle_filled(c, 4.0, t.accent);
}

fn menu_separator(ui: &mut Ui, t: &crate::style::Theme) {
    super::ctx_separator(ui, t);
}

#[derive(Clone, Copy)]
pub(super) enum UploadAction {
    /// AnonymiseFileNames: rename this file or keep its name.
    Anonymise,
    Compress,
    CancelCompression,
    Spoiler,
    Modify,
    Preview,
    Remove,
}

/// `anonymise`: with AnonymiseFileNames on, whether this file gets a new name
/// (its button shows it).
fn upload_tile(ui: &mut Ui, t: &crate::style::Theme, u: &crate::features::PendingUpload, compression: Option<crate::compress::Control>, anonymise: Option<bool>) -> Option<UploadAction> {
    let (rect, _) = ui.allocate_exact_size(vec2(176.0, 168.0), Sense::hover());
    let (fill, border) = if u.is_image {
        (t.bg_secondary.lerp_to_gamma(Color32::WHITE, 0.06), t.bg_secondary.lerp_to_gamma(t.text_normal, 0.32))
    } else {
        (t.bg_secondary, t.bg_tertiary)
    };
    ui.painter().rect(rect, 8.0, fill, Stroke::new(1.0_f32, border));
    let preview = Rect::from_min_size(rect.min + vec2(8.0, 8.0), vec2(160.0, 108.0));
    if u.spoiler {
        ui.painter().rect_filled(preview, 4.0, spoiler_colors(t).0);
        ui.painter().text(preview.center(), Align2::CENTER_CENTER, crate::i18n::tr("Spoiler"), bold_font(15.0), Color32::WHITE);
    } else if let (true, discord::model::UploadData::Memory(bytes)) = (u.is_image, &u.data) {
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(preview)
                .layout(Layout::centered_and_justified(egui::Direction::TopDown)),
        );
        child.add(
            egui::Image::from_bytes(u.uri.clone(), egui::load::Bytes::Shared(bytes.clone()))
                .max_size(preview.size())
                .rounding(4.0),
        );
    } else {
        ui.painter().rect_filled(preview, 4.0, t.bg_secondary_alt);
        ui.painter().text(preview.center(), Align2::CENTER_CENTER, icon::FILE, icon_font(48.0), t.text_muted);
    }
    let painter = ui.painter_at(rect.shrink(8.0));
    painter.text(
        pos2(rect.left() + 8.0, preview.bottom() + 8.0),
        Align2::LEFT_TOP,
        &u.name,
        bold_font(13.0),
        t.header_primary,
    );
    painter.text(
        pos2(rect.left() + 8.0, preview.bottom() + 26.0),
        Align2::LEFT_TOP,
        human_size(u.size),
        FontId::proportional(12.0),
        t.text_muted,
    );
    let eye = if u.spoiler { icon::EYE_SLASH } else { "\u{E7B3}" };
    let actions = [
        (UploadAction::Anonymise, "\u{E8B9}", if anonymise == Some(true) { "Anonymise file name: on" } else { "Anonymise file name: off" }),
        (UploadAction::Spoiler, eye, "Spoiler Attachment"),
        (UploadAction::Modify, icon::EDIT, "Modify Attachment"),
        (UploadAction::Remove, icon::DELETE, "Remove Attachment"),
    ];
    // (AnonymiseFileNames' button only while it is on.)
    let actions = &actions[usize::from(anonymise.is_none())..];
    let width = actions.len() as f32 * 32.0;
    let bar = Rect::from_min_size(pos2(rect.right() + 6.0 - width, rect.top() - 10.0), vec2(width, 32.0));
    ui.painter().rect(bar, 6.0, t.bg_primary, Stroke::new(1.0_f32, t.bg_tertiary));
    let previewed = u.is_image && compression.is_none() && ui.interact(preview, egui::Id::new(("preview_upload", &u.uri)), Sense::click())
        .on_hover_cursor(CursorIcon::ZoomIn).on_hover_text(crate::i18n::tr("Preview")).clicked();
    let mut picked = compression.and_then(|c| compression_overlay(ui, t, &u.uri, preview, c));
    for (i, &(action, glyph, label)) in actions.iter().enumerate() {
        let cell = Rect::from_min_size(bar.min + vec2(i as f32 * 32.0, 0.0), vec2(32.0, 32.0));
        let r = ui.interact(cell, egui::Id::new(("upload_action", &u.uri, action as u8)), Sense::click());
        let danger = matches!(action, UploadAction::Remove);
        let color = if r.hovered() {
            ui.painter().rect_filled(cell, 6.0, if danger { t.danger } else { t.bg_hover });
            Color32::WHITE
        } else if danger {
            t.danger
        } else if matches!(action, UploadAction::Anonymise) && anonymise == Some(true) {
            // (Renamed: lit up, like a switch that is on.)
            t.accent
        } else {
            t.interactive_normal
        };
        ui.painter().text(cell.center(), Align2::CENTER_CENTER, glyph, icon_font(16.0), color);
        if matches!(action, UploadAction::Anonymise) && anonymise == Some(false) {
            // Keeping its name: the picture struck through.
            ui.painter().line_segment([cell.center() + vec2(-8.0, 8.0), cell.center() + vec2(8.0, -8.0)], Stroke::new(2.0_f32, color));
        }
        super::a11y(&r, egui::WidgetType::Button, crate::i18n::tr(label));
        if r.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(crate::i18n::tr(label)).clicked() {
            picked = Some(action);
        }
    }
    picked.or_else(|| previewed.then_some(UploadAction::Preview))
}

/// CompressToFit over an attachment's preview: "Compressing…" with how far
/// along it is and a Cancel button, or "Compress to fit" after a cancel.
fn compression_overlay(ui: &mut Ui, t: &crate::style::Theme, uri: &str, preview: Rect, control: crate::compress::Control) -> Option<UploadAction> {
    use crate::compress::Control;
    let id = egui::Id::new(("upload_compress", uri));
    let button = |ui: &mut Ui, look: Look, label: &str, center_y: f32| {
        let b = Button::new(look, label).size(Size::Sm);
        let w = b.measure(ui).min(preview.width() - 16.0);
        b.show_at(ui, t, Rect::from_center_size(pos2(preview.center().x, center_y), vec2(w, Size::Sm.height())), id).clicked()
    };
    let percent = match control {
        Control::Offer => return button(ui, Look::Primary, "Compress to fit", preview.bottom() - 24.0).then_some(UploadAction::Compress),
        Control::Queued => None,
        Control::Running(p) => Some(p),
    };
    let painter = ui.painter_at(preview);
    painter.rect_filled(preview, 4.0, Color32::from_black_alpha(170));
    let label = match percent {
        Some(p) => crate::i18n::trf("Compressing… {percent}%", &[("percent", &p)]),
        None => crate::i18n::tr("Compressing…").to_owned(),
    };
    painter.text(pos2(preview.center().x, preview.top() + 28.0), Align2::CENTER_CENTER, label, bold_font(13.0), Color32::WHITE);
    let track = Rect::from_min_size(pos2(preview.left() + 16.0, preview.top() + 44.0), vec2(preview.width() - 32.0, 4.0));
    painter.rect_filled(track, 2.0, Color32::from_white_alpha(48));
    if let Some(p) = percent {
        let done = Rect::from_min_size(track.min, vec2(track.width() * f32::from(p) / 100.0, track.height()));
        painter.rect_filled(done, 2.0, t.accent);
    }
    button(ui, Look::Secondary, "Cancel", preview.bottom() - 26.0).then_some(UploadAction::CancelCompression)
}

impl RustCord {
    /// AnonymiseFileNames, while it is on: whether files are renamed unless
    /// their own button says otherwise.
    fn anonymise_by_default(&self) -> Option<bool> {
        self.rencord.enabled("AnonymiseFileNames").map(|e| e.settings.bool("anonymiseByDefault"))
    }

    /// The files waiting to go with a channel's next message, as tiles above
    /// its message box (the New Post form of a forum has one too); returns
    /// the tile button clicked.
    pub(super) fn upload_tray(&self, ui: &mut Ui, t: &crate::style::Theme, ch: Id) -> Option<(usize, UploadAction)> {
        let list = self.uploads.get(&ch).filter(|l| !l.is_empty())?;
        let anonymise = self.anonymise_by_default();
        let mut clicked = None;
        crate::ui::scroll::horizontal().id_salt(("uploads", ch.0)).show(ui, |ui| {
            ui.vertical(|ui| {
                ui.add_space(20.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 16.0;
                    ui.add_space(12.0);
                    for (i, u) in list.iter().enumerate() {
                        let compression = self.compression_control(ch, u);
                        if compression == Some(crate::compress::Control::Queued) {
                            // (Started on a coming frame.)
                            ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
                        }
                        if let Some(action) = upload_tile(ui, t, u, compression, anonymise.map(|d| u.anonymise.unwrap_or(d))) {
                            clicked = Some((i, action));
                        }
                    }
                });
                ui.add_space(10.0);
            });
        });
        let y = ui.cursor().top();
        ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0_f32, t.bg_hover));
        clicked
    }

    pub(super) fn apply_upload_action(&mut self, ctx: &egui::Context, ch: Id, (i, action): (usize, UploadAction)) {
        let anonymise = self.anonymise_by_default().unwrap_or(true);
        let Some(u) = self.uploads.get_mut(&ch).and_then(|list| list.get_mut(i)) else { return };
        match action {
            UploadAction::Anonymise => u.anonymise = Some(!u.anonymise.unwrap_or(anonymise)),
            UploadAction::Compress => self.compress_upload(ch, i),
            UploadAction::CancelCompression => self.cancel_compression(ch, i),
            UploadAction::Remove => self.remove_upload(ch, i),
            UploadAction::Spoiler => u.spoiler = !u.spoiler,
            UploadAction::Preview => {
                if let discord::model::UploadData::Memory(bytes) = &u.data {
                    ctx.include_bytes(u.uri.clone(), egui::load::Bytes::Shared(bytes.clone()));
                    self.viewer = Some(crate::features::MediaView {
                        image: u.uri.clone(), link: u.uri.clone(), video: None, file: None, size: None,
                    }.into());
                }
            }
            UploadAction::Modify => {
                let picture = super::picture_editor::Editor::open(ctx, u);
                if picture.is_none() {
                    ctx.memory_mut(|m| m.request_focus(egui::Id::new(("upload_name", &u.uri))));
                }
                self.compose.upload_edit = Some(crate::features::UploadEdit {
                    picture, channel: ch, uri: u.uri.clone(), name: u.name.clone(),
                    description: u.description.clone(), spoiler: u.spoiler,
                });
            }
        }
    }
}

/// In a compact row, how wide the name may be from `left` (what remains of
/// the row after its time and avatar): the message text keeps 100 px and
/// the 24 px right gap beside it.
fn compact_name_room(left: f32) -> f32 {
    (left - 24.0 - 100.0).max(0.0)
}

/// In a compact row, how wide the message text may be from `left` (what
/// remains after the time, name and badges): the 24 px right gap stays
/// free, and the text never runs past the row's edge (a narrow panel used
/// to force 100 px and cut the text off).
fn compact_text_room(left: f32) -> f32 {
    (left - 24.0).max(0.0)
}

/// The tint behind a message row, by priority: picked, deleted overlay,
/// replying, a mention, an ephemeral reply, then hover or keyboard focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RowTint {
    Picked,
    Deleted,
    Replying,
    Mentioned,
    Ephemeral,
    Hover,
    Plain,
}

fn row_tint(picked: bool, deleted_overlay: bool, replying: bool, mentions_me: bool, ephemeral: bool, hovered: bool) -> RowTint {
    if picked {
        return RowTint::Picked;
    }
    if deleted_overlay {
        return RowTint::Deleted;
    }
    if replying {
        return RowTint::Replying;
    }
    if mentions_me {
        return RowTint::Mentioned;
    }
    if ephemeral {
        return RowTint::Ephemeral;
    }
    if hovered {
        return RowTint::Hover;
    }
    RowTint::Plain
}

impl RustCord {
    /// The header's member list button (Ctrl + U too): a thread's roster, a
    /// server's or group's member list, or a DM's profile panel (only where
    /// Discord offers it).
    pub(super) fn toggle_member_list(&mut self, ch: Id) {
        let Some(kind) = self.store.channels.get(&ch).map(|c| (c.kind, c.guild_id.is_some())) else { return };
        let slide = |on: bool, ctx: &egui::Context| {
            if on {
                super::motion::start(ctx, super::members_slide());
            }
        };
        match kind {
            (k, true) if channel_kind::is_thread(k) => return self.toggle_thread_roster(ch),
            (_, true) => {
                self.prefs.show_members = !self.prefs.show_members;
                slide(self.prefs.show_members, &self.ctx);
            }
            (channel_kind::GROUP_DM, _) => {
                self.prefs.show_group_members = !self.prefs.show_group_members;
                slide(self.prefs.show_group_members, &self.ctx);
            }
            (channel_kind::DM, _) if super::dm_profile_fits(&self.ctx) => self.prefs.show_dm_profile = !self.prefs.show_dm_profile,
            _ => return,
        }
        self.save_prefs();
    }

    /// The header's pin button (Ctrl + P too): the pins popout open or shut.
    /// Forums have posts, not messages: nothing to pin.
    pub(super) fn toggle_pins(&mut self, ch: Id) {
        if self.pins.as_ref().is_some_and(|p| p.0 == ch) {
            self.pins = None;
        } else if self.store.channels.get(&ch).is_some_and(|c| !channel_kind::is_forum(c.kind)) {
            self.open_pins(ch);
        }
    }

    /// The new messages bar's jump (Shift + Page Up too): the first message
    /// you missed; if that's older than what's loaded, the last one you read
    /// (older pages load until it is).
    pub(super) fn jump_to_new(&mut self, ch: Id) {
        let Some(n) = self.new_since.filter(|n| n.channel == ch) else { return };
        self.new_since = Some(crate::app::NewSince { bar: false, ..n });
        let me = self.store.me_id();
        let first = self.store.messages.get(&ch).and_then(|cm| {
            let more = cm.has_more && cm.list.first().is_some_and(|m| m.id > n.last_read);
            (!more).then(|| cm.list.iter().find(|m| n.missed(m, me)).map(|m| m.id)).flatten()
        });
        self.jump_to_message(ch, first.unwrap_or(n.last_read), 0);
    }

    pub fn chat_ui(&mut self, ui: &mut Ui) {
        super::nitro_home::let_go_unless_shown(ui.ctx());
        super::nitro_subscriber::let_go_unless_shown(ui.ctx());
        // A thread RustCord had to fetch before opening it.
        match self.api_take("open-thread") {
            Some(Ok(v)) => {
                self.store.upsert_channel(&v);
                if let Some(id) = Id::from_value(&v["id"]) {
                    self.open_thread(id);
                }
            }
            Some(Err(e)) => self.toast(crate::i18n::trf("Couldn't open the thread: {error}", &[("error", &e)]), true),
            None => {}
        }
        // Pages fade in as they take each other's place. (A chat's messages do so by themselves,
        // under a header that stays as it is.)
        let home = self.current_guild.is_none() && (self.friends_open || self.current_channel.is_none());
        let forum = self.current_channel.filter(|_| !home).and_then(|c| self.store.channels.get(&c)).is_some_and(|c| channel_kind::is_forum(c.kind));
        let page = (self.discover.is_some(), home, self.requests_open, self.store_page.map(|p| p as u8), self.current_channel.filter(|_| forum));
        if self.discover.is_some() || home || forum {
            super::motion::page(ui, "main", page);
        }
        if self.discover.is_some() {
            self.discover_ui(ui);
            return;
        }
        let t = self.theme.clone();
        if home {
            if self.requests_open {
                self.message_requests_ui(ui);
            } else if let Some(page) = self.store_page {
                match page {
                    crate::features::StorePage::Nitro => self.nitro_ui(ui),
                    crate::features::StorePage::Shop => self.shop_ui(ui),
                    crate::features::StorePage::Quests => self.quests_ui(ui),
                }
            } else {
                self.friends_ui(ui);
            }
            return;
        }
        let Some(ch) = self.current_channel else {
            if self.current_guild == Some(crate::app::FAVORITES) {
                self.favorites_empty_page(ui);
                return;
            }
            ui.centered_and_justified(|ui| {
                ui.label(RichText::new(crate::i18n::tr("Pick a channel to start chatting.")).size(16.0).color(t.text_muted));
            });
            return;
        };
        let Some(channel) = self.store.channels.get(&ch).cloned() else { return };
        // Opened from Favorites: its Favorites nickname, and where it's from.
        let via_favorites = self.current_guild == Some(crate::app::FAVORITES);
        let name = if via_favorites { self.favorite_name(&channel) } else { self.store.label(&channel) };
        // A hidden channel (ShowHiddenChannels port): header and everything
        // after it — search, call buttons, message list, composer — are
        // replaced by the lock screen, so nothing reaches Discord for it.
        if self.store.is_hidden(&channel) {
            self.hidden_lock_screen(ui, &channel);
            return;
        }
        let covered = self.chat_covered(ch);
        if !covered {
            self.message_select_input(ch);
            self.message_keys(ch);
        }

        let (mut open_pins, mut toggle_members, mut do_search, mut toggle_profile) = (false, false, false, false);
        // The search box, for the list under it.
        let mut search_bar: Option<Rect> = None;
        // Someone's name or face at the top of a DM with them.
        let mut open_person = false;
        // The voice channel they're in, from the line after it.
        let mut go_voice: Option<Id> = None;
        let mut open_notify: Option<Rect> = None;
        let mut show_setup: Option<bool> = None;
        let mut edit_group = false;
        let mut title_menu: Option<egui::Pos2> = None;
        let (mut start_call, mut start_video, mut toggle_group_members, mut open_invite) = (false, false, false, false);
        // Shift held on a call button: join without ringing anyone (inverted when
        // "Silent Calls by Default" is enabled).
        let ring = self.voice_ui.prefs.should_ring(ui.input(|i| i.modifiers.shift));
        let mut silent_call_override: Option<bool> = None;
        let mut open_threads: Option<Pos2> = None;
        let mut go_parent: Option<Id> = None;
        let mut jump_to_server = false;
        let is_forum = channel_kind::is_forum(channel.kind);
        let thread = channel_kind::is_thread(channel.kind);
        let is_dm = channel.kind == channel_kind::DM;
        let is_group = channel.kind == channel_kind::GROUP_DM;
        // Calls and adding people: DMs and group DMs with people (not Discord's system DM).
        let with_people = channel.guild_id.is_none() && !channel.recipients.first().is_some_and(|u| u.system);
        // Discord: "Search <server>", and in a DM the other person's username.
        let place = match channel.guild_id.and_then(|g| self.store.guilds.get(&g)) {
            Some(g) => g.guild.name.clone(),
            None => channel.recipients.first().filter(|_| is_dm).map_or_else(|| name.clone(), |u| crate::streamer::username(u).into_owned()),
        };
        let header = TopBottomPanel::top("chat_header")
            .exact_height(super::HEADER)
            // Discord: 15 px in on the left, 8 px on the right.
            .frame(Frame::none().fill(t.page(t.bg_primary)).inner_margin(Margin { left: 15.0, right: 8.0, top: 0.0, bottom: 0.0 }))
            .show_inside(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    // Discord's search box: clamp(64px, 100cqi - 320px, 244px), so a
                    // narrow chat (search results open) shrinks it before the title.
                    let search_w = (ui.available_width() - 320.0).clamp(64.0, 244.0);
                    // The title gets what the buttons leave (their width as last
                    // frame laid them out) and is cut there: like Discord's, it
                    // gives way first, and the buttons never draw over it.
                    let buttons_id = egui::Id::new("chat_header_buttons_w");
                    let buttons_w: f32 = ui.ctx().data(|d| d.get_temp(buttons_id)).unwrap_or(176.0);
                    let left_w = (ui.available_width() - buttons_w - search_w - 8.0).max(0.0);
                    ui.scope(|ui| {
                        ui.set_max_width(left_w);
                        ui.set_clip_rect(ui.clip_rect().intersect(ui.max_rect()));
                        // From Favorites: the server's picture (or acronym) and "›"
                        // first, like Discord's breadcrumb.
                        if let Some(g) = channel.guild_id.filter(|_| via_favorites).and_then(|g| self.store.guilds.get(&g)) {
                            let (r, _) = ui.allocate_exact_size(vec2(20.0, 24.0), Sense::hover());
                            let r = Rect::from_center_size(r.center(), vec2(20.0, 20.0));
                            match g.guild.icon_url(32) {
                                Some(url) => paint_avatar(ui, r, Some(url), &g.guild.name),
                                None => {
                                    ui.painter().with_clip_rect(r).text(r.center(), Align2::CENTER_CENTER, super::acronym(&g.guild.name), crate::style::medium(8.0), t.text_muted);
                                }
                            }
                            ui.add_space(6.0);
                            ui.label(RichText::new(icon::CHEVRON).font(icon_font(9.0)).color(t.text_muted));
                            ui.add_space(6.0);
                        }
                        if channel.guild_id.is_some() {
                            let (r, _) = ui.allocate_exact_size(vec2(21.0, 24.0), Sense::hover());
                            let r = Rect::from_min_size(pos2(r.left(), r.top()), vec2(20.0, 24.0));
                            let g = super::channel_icon(channel.kind);
                            let g = if self.store.draws_lock(&channel) { super::locked_icon(g) } else { g };
                            super::paint_icon(ui.painter(), Rect::from_center_size(r.center(), vec2(20.0, 20.0)), g, t.channel_default);
                        } else {
                            // Discord: a 20 px avatar 16 px in, its status dot cut into
                            // the bottom-right corner.
                            ui.add_space(1.0);
                            let (r, _) = ui.allocate_exact_size(vec2(20.0, 24.0), Sense::hover());
                            let r = Rect::from_center_size(r.center(), vec2(20.0, 20.0));
                            let other = channel.recipients.first().filter(|_| is_dm);
                            if other.is_some() {
                                let face = ui.interact(r, egui::Id::new("dm_header_face"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
                                open_person |= face.clicked();
                            }
                            let picture = match other {
                                Some(u) => Some(u.avatar_or_default(48)),
                                None if is_group => Some(super::group_dm_icon(ui.ctx(), &channel, 48)),
                                None => None,
                            };
                            paint_avatar(ui, r, picture, &name);
                            if let Some(u) = other {
                                super::paint_status_dot(ui, r.right_bottom() - vec2(3.0, 3.0), 3.0, self.store.dot_status(u.id), t.bg_primary);
                            }
                        }
                        // A thread: its channel first ("resources ›"), which takes you back.
                        if let Some(parent) = channel.parent_id.filter(|_| channel_kind::is_thread(channel.kind)).and_then(|p| self.store.channels.get(&p)) {
                            let label = Label::new(RichText::new(Store::channel_label(parent)).font(crate::style::medium(16.0)).color(t.text_muted)).selectable(false).sense(Sense::click());
                            if ui.add(label).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                                go_parent = Some(parent.id);
                            }
                            ui.add_space(4.0);
                            ui.label(RichText::new(icon::CHEVRON).font(icon_font(9.0)).color(t.text_muted));
                            ui.add_space(4.0);
                        }
                        // Name with its emoji drawn as pictures (e.g. "🧽 | queue").
                        let y = ui.max_rect().center().y;
                        let x = ui.cursor().min.x;
                        let painter = ui.painter().clone();
                        let r = super::paint_text_emoji(ui, &painter, pos2(x, y), &name, crate::style::medium(16.0), t.header_primary);
                        let (_, title) = ui.allocate_exact_size(vec2(r.width(), 24.0), Sense::click());
                        // A server channel's title: its menu, with Copy Topic.
                        if channel.guild_id.is_some() && title.secondary_clicked() {
                            title_menu = title.interact_pointer_pos();
                        }
                        if is_group {
                            edit_group = title.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(crate::i18n::tr("Change group name and icon")).clicked();
                        } else if is_dm {
                            // Their name (and face) opens their profile, as in Discord.
                            super::a11y(&title, egui::WidgetType::Button, &name);
                            open_person |= title.on_hover_cursor(CursorIcon::PointingHand).clicked();
                        }
                        // A DM: what the other person is doing and their custom
                        // status, 16 px after the name; being in voice opens the
                        // channel (shaded while hovered: 4 x 2 px round it, 8 px
                        // corners).
                        let person = channel.recipients.first().filter(|_| is_dm);
                        let line = person.and_then(|u| self.store.presences.get(&u.id).and_then(|p| super::SubLine::under(&self.store, u, p, None)));
                        if let (Some(u), Some(line)) = (person, line) {
                            ui.add_space(16.0);
                            let size = super::LineSize::LARGE;
                            let (r, row) = ui.allocate_exact_size(vec2(ui.available_width().max(0.0), 22.0), Sense::hover());
                            let shade = ui.painter().add(Shape::Noop);
                            let doing = line.paint_within(ui, &ui.painter_at(r), pos2(r.left() + 4.0, r.center().y), r.width() - 8.0, t.text_normal, size);
                            line.tip(ui, doing, &row);
                            if let Some(voice) = super::InVoice::of(&self.store, u.id, None).filter(|_| doing.width() > 0.0) {
                                let around = Rect::from_x_y_ranges(doing.left() - 4.0..=doing.right() + 4.0, r.y_range());
                                let b = ui.interact(around, egui::Id::new("dm_header_voice"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
                                super::a11y(&b, egui::WidgetType::Button, &line);
                                if b.hovered() {
                                    ui.painter().set(shade, Shape::rect_filled(around, 8.0, t.bg_hover));
                                }
                                if b.clicked() {
                                    go_voice = Some(voice.channel);
                                }
                            }
                        }
                        // From Favorites: "Jump" to it in its own server (no topic).
                        if via_favorites && channel.guild_id.is_some() {
                            ui.add_space(12.0);
                            let jump = super::button::Button::secondary("Jump").size(super::button::Size::Xs);
                            if jump.show(ui, &t).clicked() {
                                jump_to_server = true;
                            }
                        }
                        // An announcement channel: Discord's Follow, after the topic.
                        let follow = (!via_favorites && self.followable(&channel)).then(|| super::button::Button::secondary("Follow").size(super::button::Size::Sm));
                        let follow_w = follow.map_or(0.0, |b| b.measure(ui) + 16.0);
                        // (A forum's topic is its post guidelines, which Discord
                        // shows above the posts, not here.)
                        if let Some(topic) = channel.topic.as_deref().filter(|s| !s.is_empty() && !via_favorites && !is_forum) {
                            ui.add_space(6.0);
                            ui.label(RichText::new("|").color(t.channel_default));
                            // Its emoji as pictures, custom (Nitro) ones too, like Discord's header.
                            let (y, x) = (ui.max_rect().center().y, ui.cursor().min.x);
                            let painter = ui.painter().clone();
                            let (r, cut) = super::paint_topic(ui, &painter, pos2(x, y), topic, FontId::proportional(13.0), t.text_muted, (ui.available_width() - follow_w).max(0.0));
                            // A click opens it in full (Discord's Channel Topic).
                            let resp = ui.allocate_exact_size(vec2(r.width(), 24.0), Sense::click()).1.on_hover_cursor(egui::CursorIcon::PointingHand);
                            if resp.clicked() {
                                self.topic_dialog = Some(ch);
                            }
                            if cut {
                                resp.on_hover_text(topic);
                            }
                        }
                        if let Some(follow) = follow {
                            ui.add_space(8.0);
                            if follow.show(ui, &t).clicked() {
                                self.open_follow(ch);
                            }
                        }
                    });
                    let right = ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        // Search box: Discord's 244 × 32 (narrower in a narrow chat).
                        let (sr, _) = ui.allocate_exact_size(vec2(search_w, 32.0), Sense::hover());
                        let hint = if self.cross_dm_search(ch) {
                            crate::i18n::tr("Search in DMs").to_string()
                        } else {
                            crate::i18n::trf("Search {place}", &[("place", &place)])
                        };
                        do_search = self.search_field(ui, sr, ch, &hint);
                        ui.add_space(4.0);
                        search_bar = Some(sr);
                        self.translation_header(ui, ch);

                        if channel.guild_id.is_some() {
                            if thread {
                                self.thread_options(ui, ch);
                            }
                            let on = if thread { self.thread_roster_open(ch) } else { self.prefs.show_members };
                            let r = header_icon(ui, &t, icon::PEOPLE, on, if on { crate::i18n::tr("Hide Member List") } else { crate::i18n::tr("Show Member List") });
                            toggle_members = r.clicked();
                        } else if is_group {
                            let on = self.prefs.show_group_members;
                            toggle_group_members = header_icon(ui, &t, icon::PEOPLE, on, if on { crate::i18n::tr("Hide Member List") } else { crate::i18n::tr("Show Member List") }).clicked();
                        } else if is_dm {
                            // Discord offers the profile panel only in a window at
                            // least 1132 px wide (greyed out, "(Unavailable)", below).
                            if super::dm_profile_fits(ui.ctx()) {
                                let on = self.prefs.show_dm_profile;
                                let r = header_icon(ui, &t, icon::USER_CIRCLE, on, if on { crate::i18n::tr("Hide User Profile") } else { crate::i18n::tr("Show User Profile") });
                                toggle_profile = r.clicked();
                            } else {
                                header_icon_off(ui, &t, icon::USER_CIRCLE, crate::i18n::tr("Show User Profile (Unavailable)"));
                            }
                        }
                        // Discord: "Invite to Group DM", or in a DM "Add Friends to DM"
                        // (a new group with them); not with bots.
                        if with_people && (is_group || channel.recipients.first().is_some_and(|u| !u.bot)) {
                            let tip = if is_group { crate::i18n::tr("Invite to Group DM") } else { crate::i18n::tr("Add Friends to DM") };
                            open_invite = header_icon(ui, &t, icon::GROUP_PLUS, self.group_invite_open(ch), tip).clicked();
                        }
                        // (A forum has posts, not messages: nothing to pin.)
                        if !is_forum {
                            let r = header_icon(ui, &t, icon::PIN, self.pins.is_some(), crate::i18n::tr("Pinned Messages"));
                            if self.store.new_pins(ch) {
                                header_dot(ui, &t, r.rect);
                            }
                            // Where the pins popout hangs (also when a pin notice opens it).
                            ui.ctx().data_mut(|d| d.insert_temp(super::members::pins_button_id(), r.rect));
                            open_pins = r.clicked();
                        }
                        // DMs and group DMs: Discord's "Start Video Call" and "Start
                        // Voice Call" (joins the call; Discord rings the others); not
                        // with bots.
                        if with_people && (is_group || channel.recipients.first().is_some_and(|u| !u.bot)) {
                            let in_call = self.voice.as_ref().is_some_and(|v| v.channel == ch);
                            let running = !in_call && self.dm_call_running(ch);
                            if channel.recipients.first().is_some_and(|u| is_dm && self.store.shunned(u.id).0) {
                                let why = crate::i18n::tr("You cannot call a user you have blocked");
                                header_icon_off(ui, &t, crate::camera::CAMERA, why);
                                header_icon_off(ui, &t, icon::PHONE_CALL, why);
                            } else {
                                let shift_hint = if self.voice_ui.prefs.silent_calls_default {
                                    "Shift+Click to Ring"
                                } else {
                                    "Shift+Click for Silent Call"
                                };
                                if !cfg!(target_os = "macos") || self.prefs.experiments.macos_cameras {
                                    let filming = in_call && self.camera.on.is_some();
                                    let tip = if running {
                                        crate::i18n::tr("Join Video Call").to_string()
                                    } else {
                                        format!("{} ({})", crate::i18n::tr("Start Video Call"), crate::i18n::tr(shift_hint))
                                    };
                                    let vresp = header_icon(ui, &t, crate::camera::CAMERA, filming, &tip);
                                    start_video = vresp.clicked();
                                    if !running {
                                        vresp.context_menu(|ui| {
                                            if ui.button(crate::i18n::tr("Start Video Call")).clicked() {
                                                silent_call_override = Some(true);
                                                start_video = true;
                                                ui.close_menu();
                                            }
                                            if ui.button(crate::i18n::tr("Start Silent Video Call")).clicked() {
                                                silent_call_override = Some(false);
                                                start_video = true;
                                                ui.close_menu();
                                            }
                                        });
                                    }
                                }
                                let tip = match (in_call, running) {
                                    (true, _) => crate::i18n::tr("Show Call").to_string(),
                                    (_, true) => crate::i18n::tr("Join Voice Call").to_string(),
                                    _ => format!("{} ({})", crate::i18n::tr("Start Voice Call"), crate::i18n::tr(shift_hint)),
                                };
                                let cresp = header_icon(ui, &t, icon::PHONE_CALL, in_call, &tip);
                                start_call = cresp.clicked();
                                if !in_call && !running {
                                    cresp.context_menu(|ui| {
                                        if ui.button(crate::i18n::tr("Start Voice Call")).clicked() {
                                            silent_call_override = Some(true);
                                            start_call = true;
                                            ui.close_menu();
                                        }
                                        if ui.button(crate::i18n::tr("Start Silent Call")).clicked() {
                                            silent_call_override = Some(false);
                                            start_call = true;
                                            ui.close_menu();
                                        }
                                    });
                                }
                            }
                        }
                        // Discord's bell: mute the channel, or change its notifications
                        // (not in a server you only preview, where Discord has none).
                        if let Some(g) = channel.guild_id {
                            if !self.store.lurking.contains(&g) {
                                let kind = super::voice_menu::VoiceMenuKind::Notify(ch);
                                let muted = self.store.muted_itself(ch);
                                let r = header_icon(ui, &t, if muted { icon::BELL_SLASH } else { icon::BELL }, self.voice_menu_open(kind), crate::i18n::tr("Notification Settings"));
                                if r.clicked() {
                                    open_notify = Some(r.rect);
                                }
                            }
                            // A new forum's "Get Started" list, put away or brought back.
                            if let Some(shown) = is_forum.then(|| self.forum_setup_toggle(&channel)).flatten() {
                                let tip = crate::i18n::tr(if shown { "Hide Get Started list" } else { "Show Get Started list" });
                                if header_icon(ui, &t, icon::CIRCLE_INFO, shown, tip).clicked() {
                                    show_setup = Some(!shown);
                                }
                            }
                            // (Right to left: Threads sits before the bell.)
                            if !channel_kind::is_thread(channel.kind) && !is_forum {
                                let r = header_icon(ui, &t, icon::THREADS, self.threads_popout.is_some(), crate::i18n::tr("Threads"));
                                if r.clicked() {
                                    open_threads = Some(r.rect.right_bottom() + vec2(0.0, 8.0));
                                }
                            }
                        }
                    });
                    let buttons = (right.response.rect.width() - search_w).max(0.0);
                    if (buttons - buttons_w).abs() > 0.5 {
                        ui.ctx().data_mut(|d| d.insert_temp(buttons_id, buttons));
                        ui.ctx().request_discard("the chat header's buttons changed");
                    }
                });
            });
        if thread {
            self.thread_header_menu(ui, ch, header.response.rect);
        }
        if let Some(rect) = open_notify {
            self.toggle_voice_menu(super::voice_menu::VoiceMenuKind::Notify(ch), rect);
        }
        if let Some(show) = show_setup {
            self.forum_setup_show(ch, show);
        }
        if toggle_members || toggle_group_members {
            self.toggle_member_list(ch);
        }
        if edit_group {
            self.open_group_edit(ch);
        }
        if let Some(person) = channel.recipients.first().filter(|_| open_person) {
            self.open_full_profile(person.clone(), None);
        }
        if let Some(at) = title_menu {
            self.open_channel_title_menu(ch, at);
        }
        if open_invite {
            if self.group_invite_open(ch) {
                self.group_invite = None;
            } else {
                self.open_group_invite(ch);
            }
        }
        let call_ring = silent_call_override.unwrap_or(ring);
        if start_video {
            self.start_dm_video_call(ch, call_ring);
        }
        if jump_to_server {
            self.go_to_server(ch);
            return;
        }
        if let Some(parent) = go_parent {
            self.select_channel(Some(parent));
            return;
        }
        if start_call {
            self.start_dm_call(ch, call_ring);
        }
        if let Some(at) = open_threads {
            if self.threads_popout.take().is_none() {
                self.open_threads_popout(ch, at);
            }
        }
        if toggle_profile {
            self.toggle_member_list(ch);
        }
        if let Some(voice) = go_voice {
            self.current_guild = self.store.channels.get(&voice).and_then(|c| c.guild_id);
            self.select_channel(Some(voice));
        }
        if open_pins {
            self.toggle_pins(ch);
        }
        if let Some(bar) = search_bar {
            self.search_suggest_ui(ui.ctx(), bar, ch);
        }
        if std::mem::take(&mut self.search_suggest.run) || do_search {
            self.search_now(ch);
        }
        // Member list / DM profile: under the header, right of the chat and composer.
        self.chat_side_panel(ui);
        // A call in this DM: Discord's call area above the messages.
        if channel.guild_id.is_none() && self.dm_call_visible(ch) {
            let watching = self.voice.as_ref().is_some_and(|v| v.channel == ch) && self.watching.iter().any(|w| w.channel == ch);
            let available = ui.available_height();
            let video = watching || self.dm_call_has_video(ch);
            let default = if watching {
                let max_h = (available - 150.0).max(320.0);
                (available * 0.68).clamp(320.0, max_h)
            } else if video {
                (available * 0.55).clamp(300.0, 520.0)
            } else {
                (available * 0.42).clamp(200.0, 300.0)
            };
            let saved = if video { self.prefs.dm_video_height } else { self.prefs.dm_call_height };
            let height = super::call::dm_call_height(saved, default, available);
            let area = TopBottomPanel::top("dm_call_area")
                .show_separator_line(false)
                .exact_height(height)
                .frame(Frame::none().fill(self.theme.call_bg))
                .show_inside(ui, |ui| self.dm_call_panel(ui, ch))
                .response
                .rect;
            // As in Discord, its bottom edge drags (#382); the height is kept.
            let edge = Rect::from_min_max(pos2(area.left(), area.bottom() - 6.0), pos2(area.right(), area.bottom() + 2.0));
            let drag = ui.interact(edge, egui::Id::new("dm_call_resize"), Sense::drag()).on_hover_cursor(CursorIcon::ResizeVertical);
            if drag.dragged() {
                let to = Some(super::call::dm_call_height(Some(height + drag.drag_delta().y), default, available).round());
                *(if video { &mut self.prefs.dm_video_height } else { &mut self.prefs.dm_call_height }) = to;
            }
            if drag.drag_stopped() {
                crate::features::save_prefs(self.config_dir.as_deref(), &self.prefs);
            }
        }

        if covered {
            self.chat_cover_ui(ui, &t, ch);
            return;
        }
        // Forum and media channels: their posts.
        if channel_kind::is_forum(channel.kind) {
            self.forum_ui(ui, &channel);
            return;
        }
        if !channel_kind::is_text(channel.kind) {
            CentralPanel::default().frame(Frame::none().fill(t.page(t.bg_primary))).show_inside(ui, |ui| {
                ui.centered_and_justified(|ui| {
                    let what = if channel_kind::is_voice(channel.kind) { crate::i18n::tr("Voice channels aren't supported in RustCord yet.") } else { crate::i18n::tr("This kind of channel isn't supported in RustCord yet.") };
                    ui.label(RichText::new(what).size(16.0).color(t.text_muted));
                });
            });
            return;
        }

        self.ensure_loaded(ch);

        let system_dm = channel.kind == channel_kind::DM && channel.recipients.first().is_some_and(|u| u.system);
        if channel.is_message_request {
            // A message request: accept or decline before you can reply.
            let mut answer = None;
            TopBottomPanel::bottom("request_bar")
                .show_separator_line(false)
                .frame(Frame::none().fill(t.page(t.bg_primary)).inner_margin(Margin { left: 16.0, right: 16.0, top: 4.0, bottom: 16.0 }))
                .show_inside(ui, |ui| answer = request_bar(ui, &t));
            if let Some(accept) = answer {
                self.answer_request(ch, accept);
                return;
            }
        } else if system_dm {
            // Discord's official-notifications DM can't be replied to.
            let title = crate::i18n::tr("This chat is reserved for official Discord notifications.");
            let subtitle = crate::i18n::tr("Discord will never ask you for your password or account token.");
            if chat_blocker(ui, &t, "system_notice", Some(icon::SHIELD), title, Some(subtitle), crate::i18n::tr("Learn More")) {
                ui.ctx().open_url(egui::OpenUrl::new_tab("https://support.discord.com/hc/en-us/articles/360036118732"));
            }
        } else if let Some(other) = (channel.kind == channel_kind::DM).then(|| channel.recipients.first()).flatten().filter(|u| self.store.relationships.get(&u.id).is_some_and(|r| r.kind == 2)).map(|u| u.id) {
            // A DM with someone you blocked: Discord's notice instead of the box.
            let title = crate::i18n::tr("You cannot send messages to a user you have blocked.");
            if chat_blocker(ui, &t, "blocked_notice", None, title, None, crate::i18n::tr("Unblock")) {
                self.set_blocked(other, false, "DM Channel");
            }
        } else if !self.store.can_send(&channel) && self.followable(&channel) && channel.guild_id.is_none_or(|g| self.held_by_timeout(g).is_none()) {
            // A server's announcement channel you can't post in: Discord's Follow.
            let title = crate::i18n::tr("Follow to get this channel's updates in your own server.");
            if chat_blocker(ui, &t, "follow_notice", None, title, None, crate::i18n::tr("Follow")) {
                self.open_follow(ch);
            }
        } else if !self.send_blocker(ui, &t, &channel, "chat") {
            TopBottomPanel::bottom("composer")
                .show_separator_line(false)
                // Discord: the box 8 px from the sides and the bottom.
                .frame(Frame::none().fill(t.page(t.bg_primary)).inner_margin(Margin { left: 8.0, right: 8.0, top: 2.0, bottom: 8.0 }))
                .show_inside(ui, |ui| {
                    super::gray_text(ui, true);
                    self.composer(ui, ch, &channel, &name);
                    super::gray_text(ui, false);
                });
        }

        CentralPanel::default().frame(Frame::none().fill(t.page(t.bg_primary))).show_inside(ui, |ui| {
            let mut actions = Vec::new();
            self.edit_mention_keys(ui, ch);
            let mut editing = self.editing.take();
            super::gray_text(ui, true);
            self.message_list(ui, &channel, &name, &mut editing, &mut actions);
            super::gray_text(ui, false);
            self.editing = editing;
            self.track_edit_mention(ui.ctx(), ch);
            for a in actions {
                self.apply_action(a);
            }
        });
    }

    /// Opens a thread as Discord does (web module 747926): with "Open threads
    /// in split view" on (its default), beside its channel, which opens
    /// first if it isn't the open one; with it off, in the chat's place.
    pub(crate) fn open_thread(&mut self, id: Id) {
        let Some(c) = self.store.channels.get(&id) else { return };
        self.current_guild = c.guild_id;
        let split = self.account_proto.bool(&[6, 3]).unwrap_or(true);
        match c.parent_id.filter(|p| split && self.store.channels.contains_key(p)) {
            Some(parent) => {
                self.select_channel(Some(parent));
                self.thread_panel = Some(id);
                // (Discord web asks for scans of a thread opened beside a channel.)
                self.ask_loaded_scans(id);
            }
            None => self.select_channel(Some(id)),
        }
    }

    /// The thread open beside the open channel, if any.
    pub(crate) fn split_thread(&self) -> Option<Id> {
        self.thread_panel.filter(|th| self.store.channels.get(th).is_some_and(|c| c.parent_id.is_some() && c.parent_id == self.current_channel))
    }

    /// The chat of a voice channel beside its call (Discord's chat bubble), or
    /// of a thread beside its channel: header with ×, the messages, and the
    /// message box. Returns true when it should close.
    pub(super) fn voice_chat_panel(&mut self, ui: &mut Ui, ch: Id) -> bool {
        let t = self.theme.clone();
        let Some(channel) = self.store.channels.get(&ch).cloned() else { return true };
        let name = self.store.label(&channel);
        let thread = channel_kind::is_thread(channel.kind);
        // (A forum post's panel: just its title, More and Close, as Discord's.)
        let post = thread && self.is_post(ch);
        let mut close = false;
        // Discord's chat background: under a colour theme, its gradient.
        if !super::paint_theme_surface(ui.ctx(), ui.painter(), ui.max_rect(), 0.0, super::surface::CHAT, &t) {
            ui.painter().rect_filled(ui.max_rect(), 0.0, t.bg_primary);
        }
        let header = TopBottomPanel::top("vc_chat_header")
            .exact_height(if post { super::HEADER } else { 44.0 })
            .frame(Frame::none().fill(t.page(t.bg_primary)).inner_margin(Margin { left: if post { 16.0 } else { 14.0 }, right: 14.0, top: 0.0, bottom: 0.0 }))
            .show_inside(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    let title = if post {
                        Label::new(RichText::new(&name).font(crate::style::medium(16.0)).color(t.header_primary)).truncate()
                    } else {
                        ui.label(RichText::new(if thread { icon::THREAD } else { icon::CHAT }).font(icon_font(16.0)).color(t.interactive_normal));
                        Label::new(bold(&name).size(15.0).color(t.header_primary)).truncate()
                    };
                    if thread {
                        // On the left, as Discord's (add_sized would centre it).
                        let width = (ui.available_width() - if post { 80.0 } else { 122.0 }).max(0.0);
                        ui.allocate_ui_with_layout(vec2(width, 24.0), Layout::left_to_right(Align::Center), |ui| {
                            ui.set_min_width(width);
                            ui.add(title);
                        });
                    } else {
                        ui.add(title);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let (r, resp) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::click());
                        let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                        if resp.hovered() {
                            ui.painter().rect_filled(r, 6.0, t.bg_hover);
                        }
                        ui.painter().text(r.center(), Align2::CENTER_CENTER, icon::CLOSE, icon_font(12.0), t.interactive_normal);
                        close = resp.on_hover_text(crate::i18n::tr(if thread { "Close Thread" } else { "Close Chat" })).clicked();
                        if thread {
                            self.thread_options(ui, ch);
                        }
                        if thread && !post {
                            let on = self.thread_roster_open(ch);
                            if header_icon(ui, &t, icon::PEOPLE, on, crate::i18n::tr(if on { "Hide Member List" } else { "Show Member List" })).clicked() {
                                self.toggle_thread_roster(ch);
                            }
                        }
                    });
                });
            });
        if thread {
            self.thread_header_menu(ui, ch, header.response.rect);
            if !post && self.thread_roster_open(ch) {
                self.thread_roster_ui(ui, ch);
                return close;
            }
        }
        if self.chat_covered(ch) {
            self.chat_cover_ui(ui, &t, ch);
            return close;
        }
        self.ensure_loaded(ch);
        if !self.send_blocker(ui, &t, &channel, "side") {
            TopBottomPanel::bottom("vc_chat_composer")
                .show_separator_line(false)
                .frame(Frame::none().fill(t.page(t.bg_primary)).inner_margin(Margin { left: 10.0, right: 10.0, top: 2.0, bottom: 8.0 }))
                .show_inside(ui, |ui| {
                    super::gray_text(ui, true);
                    self.composer(ui, ch, &channel, &name);
                    super::gray_text(ui, false);
                });
        }
        CentralPanel::default().frame(Frame::none().fill(t.page(t.bg_primary))).show_inside(ui, |ui| {
            let mut actions = Vec::new();
            self.edit_mention_keys(ui, ch);
            let mut editing = self.editing.take();
            super::gray_text(ui, true);
            self.message_list(ui, &channel, &name, &mut editing, &mut actions);
            super::gray_text(ui, false);
            self.editing = editing;
            self.track_edit_mention(ui.ctx(), ch);
            for a in actions {
                self.apply_action(a);
            }
        });
        close
    }

    /// Rencord's MessageSelect, before the chat is drawn: whether Ctrl/Cmd + Shift
    /// is picking messages, and Ctrl/Cmd + C / Esc on the picked ones.
    fn message_select_input(&mut self, ch: Id) {
        if self.rencord.enabled(rencord::plugins::message_select::ID).is_none() {
            self.picking = false;
            self.picked_msgs.1.clear();
            return;
        }
        if self.picked_msgs.0 != ch {
            self.picked_msgs = (ch, Default::default());
        }
        self.picking = self.ctx.input(|i| i.modifiers.command && i.modifiers.shift && !i.modifiers.alt);
        // (Esc closes the menu or the question about them first.)
        if self.picked_msgs.1.is_empty() || self.context_menu.is_some() || self.picked.asks() {
            return;
        }
        // Taken out of the input, so a text selection or the message box
        // doesn't copy over RustCord's.
        let (copy, clear) = self.ctx.input_mut(|i| {
            let before = i.events.len();
            i.events.retain(|e| !matches!(e, egui::Event::Copy));
            (i.events.len() != before, i.consume_key(Modifiers::NONE, Key::Escape))
        });
        if copy {
            self.copy_picked(ch);
        }
        if clear {
            self.picked_msgs.1.clear();
        }
    }

    /// The checked messages to the clipboard, oldest first.
    fn copy_picked(&mut self, ch: Id) {
        let Some(plugin) = self.rencord.enabled(rencord::plugins::message_select::ID) else { return };
        let picked: Vec<(String, String)> = self
            .store
            .messages
            .get(&ch)
            .map(|cm| {
                cm.list
                    .iter()
                    .filter(|m| self.picked_msgs.1.contains_key(&m.id))
                    .map(|m| {
                        let mut text = match self.system_line(m) {
                            Some(line) => system_lines::spoken(&line, &self.author_name(m)),
                            None => m.content.clone(),
                        };
                        for a in &m.attachments {
                            if !text.is_empty() {
                                text.push('\n');
                            }
                            text.push_str(&a.url);
                        }
                        (self.author_name(m), text)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let n = picked.len();
        self.ctx.copy_text(rencord::plugins::message_select::format(&plugin.settings, picked.iter().map(|(a, t)| (a.as_str(), t.as_str()))));
        self.toast_success(if n == 1 { crate::i18n::tr("Copied 1 message").to_string() } else { crate::i18n::trf("Copied {n} messages", &[("n", &n)]) });
        self.picked_msgs.1.clear();
    }

    pub(super) fn apply_action(&mut self, action: UiAction) {
        match action {
            UiAction::OpenContext { channel, msg, pos } => {
                super::claim_menu_media(&self.ctx);
                self.context_menu = Some(ContextMenu { channel, msg, pos, opened_frame: self.ctx.cumulative_pass_nr() })
            }
            UiAction::Reveal(id, k) => {
                self.reveal(id, k);
                if self.revealed.contains(&(id, k)) {
                    self.reveal_others(id, k);
                }
            }
            UiAction::LoadOlder(ch) => self.load_older(ch),
            UiAction::LoadNewer(ch) => self.load_newer(ch),
            UiAction::LoadPlace(ch, msg) => self.load_place(ch, msg),
            UiAction::JumpToPresent(ch) => self.scroll_to_present(ch),
            UiAction::JumpToTop(ch) => self.jump_to_top(ch),
            UiAction::StopJump(ch) => self.pending_jump = self.pending_jump.filter(|(c, ..)| *c != ch),
            UiAction::PickMessage { channel, msg } => self.pick_message(channel, msg),
            UiAction::StopDeleting => self.picked.stop(),
            UiAction::Relationship { user, add } => self.relationship(user, add, "DM Channel"),
            UiAction::Block(user) => self.set_blocked(user, true, "DM Channel"),
            UiAction::OpenViolation(id) => self.open_violation(id),
            UiAction::Retry(ch) => self.retry_load(ch),
            UiAction::RetrySend(ch, msg) => self.retry_message(ch, msg),
            UiAction::DiscardSend(ch, msg) => {
                if self.store.message(ch, msg).is_some_and(|m| m.meta.failed) {
                    self.delete_message(ch, msg);
                }
            }
            UiAction::RemoveAttachment(ch, msg, attachment) => self.compose.remove_attachment = Some((ch, msg, attachment)),
            UiAction::SaveEdit => self.save_edit(),
            UiAction::CancelEdit => self.editing = None,
            UiAction::JumpTo { channel, msg } => self.jump_to_message(channel, msg, 0),
            UiAction::OpenPins(ch) => self.open_pins(ch),
            UiAction::WelcomeApps(g) => self.api_get_once(&welcome_apps_tag(g), format!("/guilds/{g}/integrations?include_applications=true&include_role_connections_metadata=true")),
            UiAction::LetIn(channel) => self.open_channel_access(channel),
            UiAction::ChannelSettings(channel) => self.open_channel_settings(channel),
            UiAction::WelcomeStep(g, step) => match step {
                WelcomeStep::Invite => {
                    if let Some(ch) = self.current_channel {
                        self.open_invite(ch, "Channel Welcome CTA");
                    }
                }
                WelcomeStep::Personalize => self.open_server_settings(g),
                WelcomeStep::Message => self.compose.focus_composer = true,
                WelcomeStep::AddApp => self.open_app_directory(Some(g)),
                WelcomeStep::Boost => self.open_guild_page(g, super::guild_pages::GuildPage::Boosts),
            },
            UiAction::Wave(ch) => {
                let tag = format!("greet:{ch}");
                if self.dev_wave.is_some() {
                    self.toast(crate::i18n::tr("Wave (test): nothing sent."), false);
                } else if !self.api_pending.contains(&tag) {
                    self.api(&tag, reqwest::Method::POST, format!("/channels/{ch}/greet"), Some(serde_json::json!({ "sticker_ids": [WAVE_STICKER.to_string()] })));
                }
            }
            UiAction::Greet { channel, msg } => {
                let tag = format!("greet:{msg}");
                if let Some(me) = self.store.me_id().filter(|_| !self.api_pending.contains(&tag)) {
                    let guild = self.store.channels.get(&channel).and_then(|c| c.guild_id);
                    let body = serde_json::json!({
                        "sticker_ids": [greeting_for(me, msg).0.to_string()],
                        "message_reference": { "guild_id": guild.map(|g| g.to_string()), "channel_id": channel.to_string(), "message_id": msg.to_string() },
                    });
                    self.api(&tag, reqwest::Method::POST, format!("/channels/{channel}/greet"), Some(body));
                }
            }
            UiAction::JumpToNew(ch) => self.jump_to_new(ch),
            UiAction::MarkRead(ch) => self.mark_channel_read(ch),
            UiAction::MarkUnreadFrom { channel, msg } => self.mark_unread(channel, msg),
            UiAction::Delete { channel, msg } => {
                if let Some(m) = self.store.message(channel, msg).cloned() {
                    self.ask_delete(m);
                }
            }
            UiAction::Pin { channel, msg } => {
                if let Some(m) = self.store.message(channel, msg).cloned() {
                    let pin = !m.pinned;
                    self.ask_pin(m, pin);
                }
            }
            UiAction::Bookmark { channel, msg, save: true } => self.save_message(channel, msg, None, crate::saved::Source::Toolbar),
            UiAction::Bookmark { channel, msg, save: false } => self.unsave_message(channel, msg),
            UiAction::CreateThread { channel, msg } => {
                if let Some(m) = self.store.message(channel, msg).cloned() {
                    self.start_thread_from(&m, "Message");
                }
            }
            UiAction::CopyMessageLink { channel, msg } => self.copy_link(channel, msg),
            UiAction::CopyMessageId { channel, msg } => {
                let text = if self.ctx.input(|i| i.modifiers.shift) { format!("{channel}-{msg}") } else { msg.to_string() };
                self.ctx.copy_text(text);
            }
            UiAction::RunPlugin { channel, msg, plugin, action } => self.run_plugin_action(channel, msg, plugin, action),
            UiAction::VisibleText(ch, ids) => self.translate_visible(ch, ids),
            UiAction::DismissTranslation(msg) => self.translator.dismiss(msg),
            UiAction::HideNewBar(ch) => {
                if let Some(n) = self.new_since.as_mut().filter(|n| n.channel == ch) {
                    n.bar = false;
                }
            }
            UiAction::ThreadMenu(id, pos) => self.open_thread_menu(id, pos),
            UiAction::FollowPost { post, follow } => self.follow_post(post, follow),
            UiAction::OpenThread(id) => {
                if self.store.channels.contains_key(&id) {
                    self.open_thread(id);
                } else {
                    self.api("open-thread", reqwest::Method::GET, format!("/channels/{id}"), None);
                }
            }
            UiAction::SelectChannel(ch) => {
                if let Some(c) = self.store.channels.get(&ch) {
                    self.current_guild = c.guild_id;
                    self.select_channel(Some(ch));
                }
            }
            // A Super Reaction needs Nitro: without, Discord's upsell.
            UiAction::React { burst: true, .. } if !self.has_nitro() => super::super_reactions::open_upsell(&self.ctx),
            UiAction::React { channel, msg, emoji, burst, location } => {
                let name = emoji.name.clone().filter(|_| emoji.id.is_none());
                if self.toggle_reaction(channel, msg, emoji, burst, location) {
                    if let Some(name) = name {
                        self.use_emoji(&name);
                    }
                }
            }
            UiAction::Reply { channel, msg } => self.start_reply(channel, msg),
            UiAction::StartEdit { channel, msg } => self.start_edit(channel, msg),
            UiAction::Forward { channel, msg } => self.start_forward(channel, msg),
            UiAction::AudioToggle(url) => self.audio_toggle(&url),
            UiAction::AudioSeek(url, f) => self.audio.seek(&url, f),
            UiAction::AudioFrom(url, f) => {
                self.audio.start_at = Some((url.clone(), f));
                self.audio_toggle(&url);
            }
            UiAction::AudioMute(url) => {
                self.audio.toggle_mute(&url);
                self.remember_media_volume(true);
            }
            UiAction::AudioVolume { url, level, done } => {
                self.audio.set_level(&url, level);
                self.remember_media_volume(done);
            }
            UiAction::VideoToggle(url) => match self.video_player.as_mut().filter(|p| p.url == url) {
                Some(p) => p.toggle(),
                None => {
                    // One thing plays at a time, like Discord.
                    if let Some(v) = &mut self.embed_view {
                        v.stop();
                    }
                    self.video_channel = self.current_channel;
                    self.video_player = Some(crate::video_player::VideoPlayer::start(&self.ctx, url, self.prefs.media_muted, self.prefs.media_volume));
                }
            },
            UiAction::VideoSeek(url, f) => {
                let free = self.quest_video_free();
                if let Some(p) = self.video_player.as_mut().filter(|p| p.url == url) {
                    // (A quest's goes no further than it was watched.)
                    let watched = self.quest_video.as_ref().filter(|v| !free && v.url == url).zip(p.state().duration);
                    p.seek(watched.map_or(f, |(v, length)| v.allowed(f, length)));
                }
            }
            UiAction::VideoMute => {
                if let Some(p) = &mut self.video_player {
                    p.toggle_mute();
                    self.prefs.media_muted = p.muted;
                    self.audio.remembered.muted = p.muted;
                    if !p.muted {
                        self.prefs.media_volume = p.volume;
                        self.audio.remembered.level = p.volume;
                    }
                    self.save_prefs();
                }
            }
            UiAction::VideoVolume { volume, done } => {
                if let Some(p) = &mut self.video_player {
                    p.set_volume(volume);
                }
                // The next video starts at it too (a slider at the bottom is a mute, not a volume).
                if volume > 0.0 {
                    self.prefs.media_volume = volume.clamp(0.0, 1.0);
                }
                self.prefs.media_muted = volume <= 0.0;
                self.audio.remembered = crate::audio::MediaVolume { level: self.prefs.media_volume, muted: self.prefs.media_muted };
                if done {
                    self.save_prefs();
                }
            }
            UiAction::VideoFullscreen => {
                if let Some(p) = &mut self.video_player {
                    p.fullscreen = !p.fullscreen;
                }
            }
            UiAction::PlayEmbed { key, channel, src, bg } => {
                // (The webview is kept: the new player loads in it.)
                if let Some(v) = &mut self.embed_view {
                    v.stop();
                }
                self.video_player = None;
                self.embed_request = Some(crate::app::EmbedRequest { key, channel, src, bg, at: std::time::Instant::now() });
            }
            UiAction::SuppressEmbeds { channel, msg } => {
                // Discord asks first, unless Shift is held.
                if self.ctx.input(|i| i.modifiers.shift) {
                    self.suppress_embeds(channel, msg);
                } else {
                    self.message_confirm = Some((channel, msg, super::reactions::MessageConfirm::SuppressEmbeds));
                }
            }
            UiAction::OpenReactions { channel, msg, emoji } => self.open_reactions(channel, msg, Some(&emoji)),
            UiAction::FetchReactors { channel, msg, emoji, count, burst } => {
                // (Discord web doesn't ask who reacted in a server you only preview.)
                if self.store.lurking_in(channel) {
                    return;
                }
                let tag = reactors_tag(msg, &emoji, count, burst);
                if !self.api_busy(&tag) && self.api_result(&tag).is_none() {
                    self.api(&tag, reqwest::Method::GET, format!("/channels/{channel}/messages/{msg}/reactions/{}?limit=3&type={}", emoji.api_path(), u8::from(burst)), None);
                }
            }
            UiAction::GuildPage(guild, page) => self.open_guild_page(guild, page),
            UiAction::UseCommand(name) => {
                if let Some(ch) = self.viewport_channel() {
                    // (With the space, the one command by that name is picked.)
                    self.drafts.insert(ch, format!("/{name} "));
                    self.compose.focus_composer = true;
                }
            }
            UiAction::OpenUrl(url) => super::leaving::open_link(&self.ctx, &url),
            UiAction::FetchTextPreview(url) => self.fetch_text_preview(url),
            UiAction::FetchSpotifyPage(src) => self.fetch_spotify_page(src),
            UiAction::TextPreviewFull(a, view) => self.open_text_preview(a, view),
            UiAction::ListenAlong(user) => {
                if !self.listen_along.as_ref().is_some_and(|(u, _)| *u == user) {
                    self.toggle_listen_along(user);
                }
            }
            UiAction::JoinGame(wish) => self.join_game(*wish),
            UiAction::InviteToGame(channel, a) => self.send_activity_invite(channel, discord::model::message_activity::JOIN, &a),
            UiAction::OpenConnections => {
                self.settings_open = true;
                self.settings_tab = crate::app::SettingsTab::Connections;
            }
            UiAction::InviteJoin { key, msg, channel } => self.join_invite(&key, Some((msg, channel)), None),
            UiAction::InviteGo(key) => self.go_to_invite(&key),
            UiAction::GiftOpen { code, channel, custom } => self.open_gift(code, channel, custom),
            UiAction::GiftInventory => self.open_gift_inventory(),
            UiAction::PollVote { channel, msg, answers } => self.vote_poll(channel, msg, answers),
            UiAction::OpenVotes { channel, msg, answer } => self.open_votes(channel, msg, answer),
            UiAction::AutoMod { guild, clear_raid: true } => {
                self.api("automod_clear_raid", reqwest::Method::POST, format!("/guilds/{guild}/auto-moderation/clear-mention-raid"), None);
            }
            UiAction::AutoMod { guild, clear_raid: false } => self.open_server_settings(guild),
            UiAction::Interact { channel, msg, component_type, custom_id, values } => self.start_interaction(channel, msg, component_type, custom_id, values),
            UiAction::OpenSelect(menu) => self.open_select = Some(menu),
            UiAction::CloseSelect(menu) => self.open_select = self.open_select.filter(|open| *open != menu),
            UiAction::Dismiss { channel, msg } => {
                self.store.remove_message(channel, msg);
            }
            UiAction::OpenPicker { channel, msg, pos } => self.open_emoji_picker(PickerTarget::React { channel, msg }, pos),
            UiAction::MemberMenu { guild, user, pos } => self.open_member_menu(guild, *user, pos),
            UiAction::OpenProfile { user, guild, pos } => {
                // Clicking the same person again closes it, like Discord.
                if self.profile.as_ref().is_some_and(|p| p.user.id == user.id) {
                    self.profile = None;
                } else {
                    self.open_profile(*user, guild, pos);
                }
            }
            UiAction::OpenFullProfile { user, tab } => self.open_full_profile_on(*user, None, tab),
            UiAction::View(v) => self.viewer = Some(v.into()),
            UiAction::FavoriteGif { gif, add } => self.favorite_gif(gif, add),
            UiAction::LoadFavoriteGifs => {
                if self.compose.frecency.is_none() {
                    self.want_frecency();
                }
            }
            UiAction::ViewMany(v) => self.viewer = Some(v),
            UiAction::ExpandCode(lang, code) => self.text_previews.code = Some(super::code_view::Code::new(lang, code)),
            UiAction::OpenTag { guild, pos } => self.open_tag_popout(guild, pos),
            UiAction::OpenSticker { sticker, channel, message, anchor, fake } => self.open_sticker_popout(sticker, channel, message, anchor, fake),
            UiAction::OpenEmoji { emoji, message, anchor } => self.open_emoji_popout(emoji, message, anchor),
            UiAction::OpenRole { guild, role, anchor } => self.open_role_popout(guild, role, anchor),
        }
    }

    // ---- message list ---------------------------------------------------

    /// The lock screen a hidden channel opens to (ShowHiddenChannels, as
    /// Vencord's HiddenChannelLockScreen): what kind of channel it is, plus
    /// what Discord still sends with it (slowmode, voice bitrate).
    fn hidden_lock_screen(&self, ui: &mut Ui, channel: &Channel) {
        let t = &self.theme;
        let title = if channel_kind::is_voice(channel.kind) {
            "This is a hidden voice channel"
        } else if channel_kind::is_forum(channel.kind) {
            "This is a hidden forum channel"
        } else if channel.kind == channel_kind::GUILD_ANNOUNCEMENT {
            "This is a hidden announcement channel"
        } else {
            "This is a hidden text channel"
        };
        let mut lines = vec![crate::i18n::tr("You can't see the messages of this channel.").to_string()];
        if channel.rate_limit_per_user > 0 {
            lines.push(crate::i18n::trf("Slowmode: {n} s", &[("n", &channel.rate_limit_per_user)]));
        }
        if let Some(bitrate) = channel.bitrate.filter(|_| channel_kind::is_voice(channel.kind)) {
            lines.push(crate::i18n::trf("Bitrate: {n} kbps", &[("n", &(bitrate / 1000))]));
        }
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() / 2.0 - 120.0).max(24.0));
            let (r, _) = ui.allocate_exact_size(vec2(64.0, 64.0), Sense::hover());
            super::paint_icon(ui.painter(), r, super::locked_icon(super::channel_icon(channel.kind)), t.text_muted);
            ui.add_space(16.0);
            ui.label(RichText::new(crate::i18n::tr(title)).font(bold_font(20.0)).color(t.header_primary));
            ui.add_space(8.0);
            for line in &lines {
                ui.label(RichText::new(line).size(14.0).color(t.text_muted));
            }
        });
    }

    /// The start of a DM, as Discord shows it: avatar, name, username, "This is the
    /// beginning…", then mutual servers and Add Friend / Block.
    fn dm_welcome(&self, ui: &mut Ui, channel: &Channel, name: &str, actions: &mut Vec<UiAction>) {
        let t = &self.theme;
        let user = channel.recipients.first();
        ui.add_space(16.0);
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let (rect, _) = ui.allocate_exact_size(vec2(80.0, 80.0), Sense::hover());
                paint_avatar(ui, rect, user.map(|u| u.avatar_or_default(160)), name);
                ui.add_space(8.0);
                ui.label(bold(name).size(32.0).color(t.header_primary));
                if let Some(u) = user {
                    ui.add_space(4.0);
                    ui.label(RichText::new(crate::streamer::username(u)).font(crate::style::medium(24.0)).color(t.header_primary));
                }
                ui.add_space(14.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.label(RichText::new(crate::i18n::tr("This is the beginning of your direct message history with ")).size(text_px()).color(t.header_primary));
                    ui.label(bold(name).size(text_px()).color(t.header_primary));
                    ui.label(RichText::new(".").size(text_px()).color(t.header_primary));
                });
                let Some(u) = user.filter(|u| !u.system) else { return };
                ui.add_space(10.0);
                // Friendship: 1 friend, 2 blocked, 3 incoming request, 4 outgoing.
                let relation = self.store.relationships.get(&u.id).map(|r| r.kind);
                let asked = relation == Some(3);
                let small = |look: Look, label| Button::new(look, label).size(Size::Sm);
                let (brand, grey) = (Look::Primary, Look::Secondary);
                // Blocking asks twice (Discord asks in a dialog).
                let block = |ui: &mut Ui, actions: &mut Vec<UiAction>| {
                    let sure_id = egui::Id::new(("dm_block_sure", u.id.0));
                    let now = ui.input(|i| i.time);
                    let sure = ui.data(|d| d.get_temp::<f64>(sure_id)).is_some_and(|at| now - at < 4.0);
                    if small(if sure { Look::Critical } else { grey }, if sure { "Click again to block" } else { "Block" }).show(ui, t).clicked() {
                        if sure {
                            ui.data_mut(|d| d.remove::<f64>(sure_id));
                            actions.push(UiAction::Block(u.id));
                        } else {
                            ui.data_mut(|d| d.insert_temp(sure_id, now));
                        }
                    }
                };
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.spacing_mut().button_padding = vec2(12.0, 4.0);
                    // Mutual servers: up to three icons and the count, or "No servers in
                    // common", then Discord's divider dot (4 px, --border-strong, 4 px
                    // either side of it).
                    self.profiles_wanted.borrow_mut().push((u.id, None, ProfilePlace::DmStart));
                    let profile = self.profiles.get(&(u.id, None)).and_then(|r| r.as_ref().ok());
                    let mutual = profile.map(|p| p.shared_guilds().to_vec()).unwrap_or_default();
                    let divider = |ui: &mut Ui| {
                        // (Nothing follows it when they asked: the answers have a row below.)
                        if asked {
                            return;
                        }
                        let (d, _) = ui.allocate_exact_size(vec2(12.0, 32.0), Sense::hover());
                        ui.painter().circle_filled(d.center(), 2.0, crate::style::rgba(151, 151, 159, 112));
                    };
                    if mutual.is_empty() && profile.is_some() {
                        let g = ui.painter().layout_no_wrap(crate::i18n::tr("No servers in common").into(), FontId::proportional(14.0), t.text_normal);
                        let (r, _) = ui.allocate_exact_size(vec2(g.size().x, 32.0), Sense::hover());
                        ui.painter().galley(pos2(r.left(), r.center().y - g.size().y / 2.0), g, t.text_normal);
                        divider(ui);
                    }
                    if !mutual.is_empty() {
                        let icons: Vec<(Option<String>, String)> =
                            mutual.iter().filter_map(|m| self.store.guilds.get(&m.id)).take(3).map(|g| (g.guild.icon_url(64), g.guild.name.clone())).collect();
                        let label = if mutual.len() == 1 { crate::i18n::tr("1 Mutual Server").to_string() } else { crate::i18n::trf("{n} Mutual Servers", &[("n", &mutual.len())]) };
                        let galley = ui.painter().layout_no_wrap(label, FontId::proportional(14.0), t.header_secondary);
                        let icons_w = if icons.is_empty() { 0.0 } else { 24.0 + (icons.len() - 1) as f32 * 18.0 + 6.0 };
                        let (r, resp) = ui.allocate_exact_size(vec2(icons_w + galley.size().x, 32.0), Sense::click());
                        for (i, (url, guild)) in icons.iter().enumerate() {
                            let a = Rect::from_min_size(pos2(r.left() + i as f32 * 18.0, r.center().y - 12.0), vec2(24.0, 24.0));
                            paint_avatar(ui, a, url.clone(), guild);
                        }
                        let pos = pos2(r.left() + icons_w, r.center().y - galley.size().y / 2.0);
                        let text = Rect::from_min_size(pos, galley.size());
                        ui.painter().galley(pos, galley, t.header_secondary);
                        if resp.hovered() {
                            ui.painter().hline(text.x_range(), text.bottom() - 1.0, Stroke::new(1.0_f32, t.header_secondary));
                        }
                        // Discord web's DM intro opens the full profile on Mutual Servers.
                        if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                            actions.push(UiAction::OpenFullProfile { user: Box::new(u.clone()), tab: super::profile::TAB_SERVERS });
                        }
                        divider(ui);
                    }
                    if asked {
                        return;
                    }
                    match relation {
                        Some(1) => {
                            if small(grey, "Remove Friend").show(ui, t).clicked() {
                                actions.push(UiAction::Relationship { user: u.id, add: false });
                            }
                        }
                        Some(2) => {}
                        Some(4) => {
                            let _ = small(brand, "Friend Request Sent").enabled(false).show(ui, t);
                        }
                        _ => {
                            if small(brand, "Add Friend").show(ui, t).clicked() {
                                actions.push(UiAction::Relationship { user: u.id, add: true });
                            }
                        }
                    }
                    if relation == Some(2) {
                        if small(grey, "Unblock").show(ui, t).clicked() {
                            actions.push(UiAction::Relationship { user: u.id, add: false });
                        }
                    } else {
                        block(ui, actions);
                    }
                });
                // Their friend request: that they sent one, 4 px above the answers to it.
                if asked {
                    ui.add_space(8.0);
                    ui.label(RichText::new(crate::i18n::trf("{username} sent you a friend request.", &[("username", &name)])).size(14.0).color(t.text_normal));
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let live = !self.relationship_pending(u.id);
                        for (look, label, add) in [(brand, "Accept Request", true), (grey, "Ignore Request", false)] {
                            if small(look, label).enabled(live).show(ui, t).clicked() {
                                actions.push(UiAction::Relationship { user: u.id, add });
                            }
                        }
                        block(ui, actions);
                    });
                }
            });
        });
        ui.add_space(12.0);
    }

    /// Whether a DM gets Discord's "Wave to …" under its messages, and in which
    /// form (`true`: the small pill, once they've written something). Discord's
    /// rule: a one-to-one DM (no bots, not Discord's system account, not a
    /// message request, not someone you blocked) whose history is short (all of
    /// it loaded and under 25 messages, or flagged as only system messages)
    /// and where you haven't written anything yet besides accepting the request.
    fn wave_state(&self, channel: &Channel, cm: &crate::store::ChannelMessages) -> Option<bool> {
        if let Some((_, compact)) = self.dev_wave.filter(|w| w.0 == channel.id) {
            return Some(compact);
        }
        if channel.kind != channel_kind::DM || channel.is_message_request || !cm.loaded {
            return None;
        }
        let other = channel.recipients.first()?;
        if other.system || channel.recipients.iter().any(|u| u.bot) || self.store.relationships.get(&other.id).is_some_and(|r| r.kind == 2) {
            return None;
        }
        let short = channel.flags & HAS_ONLY_SYSTEM_MESSAGES != 0 || (!cm.has_more && cm.list.len() < 25);
        let me = self.store.me_id()?;
        if !short || cm.list.iter().any(|m| m.author.id == me && m.kind != FRIEND_REQUEST_ACCEPTED) {
            return None;
        }
        Some(cm.list.iter().any(|m| m.author.id != me && !m.meta.pending && !m.meta.failed && !is_system(m)))
    }

    /// Discord's "👋 Wave" on a DM's row in the list (in place of its ✕): a
    /// DM under 21 days old with a friend you don't ignore, holding nothing
    /// yet (or only the accepted friend request), and nothing written by you.
    pub(super) fn dm_row_wave(&self, c: &Channel) -> bool {
        if self.dev_wave.is_some_and(|w| w.0 == c.id) {
            return true;
        }
        if c.kind != channel_kind::DM {
            return false;
        }
        let Some(other) = c.recipients.first() else { return false };
        if other.system || c.recipients.iter().any(|u| u.bot) || !self.store.relationships.get(&other.id).is_some_and(|r| r.kind == 1 && !r.user_ignored) {
            return false;
        }
        let now = chrono::Utc::now().timestamp_millis().max(0) as u64;
        if now.saturating_sub(c.id.timestamp_ms()) > 21 * 24 * 3_600_000 {
            return false;
        }
        let msgs = self.store.messages.get(&c.id).map(|cm| cm.list.as_slice()).unwrap_or(&[]);
        let quiet = c.flags & HAS_ONLY_SYSTEM_MESSAGES != 0 || c.last_message_id.is_none() || (msgs.len() == 1 && msgs[0].kind == FRIEND_REQUEST_ACCEPTED);
        let me = self.store.me_id();
        quiet && !msgs.iter().any(|m| Some(m.author.id) == me && m.kind != FRIEND_REQUEST_ACCEPTED)
    }

    /// Discord's "Wave to …" (measured 2026-11-23). Before they've written:
    /// a 232 px column 20 px in, the 160 px wave sticker, 24 px, then a 40 px
    /// brand button across it. After: a pill 16 px in (12 px padding, a 24 px
    /// sticker, the 16 px medium label 8 px either side) on --background-base-lowest,
    /// --background-mod-normal when hovered. Both 20 px under the last message.
    fn wave_prompt(&self, ui: &mut Ui, channel: &Channel, compact: bool, actions: &mut Vec<UiAction>) {
        let t = &self.theme;
        let ch = channel.id;
        let tag = format!("greet:{ch}");
        let busy = self.api_pending.contains(&tag);
        let error = self.api_results.get(&tag).and_then(|r| r.as_ref().err());
        let name = if channel.recipients.is_empty() { crate::i18n::tr("your mate").to_string() } else { self.store.label(channel) };
        let label = crate::i18n::trf("Wave to {name}", &[("name", &name)]);
        let font = crate::style::medium(16.0);
        // Discord's "Play sticker animations": 0 always, 1 on hover, 2 never.
        let sticker_anim = super::sticker_animation();
        ui.add_space(20.0);
        let left = ui.max_rect().left();
        let clicked;
        if compact {
            let g = ui.painter().layout_no_wrap(label, font, t.header_primary);
            let w = 12.0 + 24.0 + 8.0 + g.size().x + 8.0 + 12.0;
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 48.0), Sense::hover());
            let pill = Rect::from_min_size(pos2(left + 16.0, row.top()), vec2(w, 48.0));
            let resp = ui.interact(pill, egui::Id::new(("wave_pill", ch.0)), Sense::click());
            let resp = if busy { resp } else { resp.on_hover_cursor(CursorIcon::PointingHand) };
            ui.painter().rect_filled(pill, 24.0, if resp.hovered() && !busy { t.bg_selected } else { t.bg_tertiary });
            let s = Rect::from_min_size(pos2(pill.left() + 12.0, pill.top() + 12.0), vec2(24.0, 24.0));
            super::expression::paint_sticker(ui, s, WAVE_STICKER, 3, sticker_anim == 0 || (sticker_anim == 1 && resp.hovered()), None);
            ui.painter().galley(pos2(s.right() + 8.0, pill.center().y - g.size().y / 2.0), g, t.header_primary);
            clicked = resp.clicked();
        } else {
            let (col, _) = ui.allocate_exact_size(vec2(ui.available_width(), 160.0 + 24.0 + 40.0), Sense::hover());
            let x0 = left + 20.0;
            let s = Rect::from_min_size(pos2(x0 + (232.0 - 160.0) / 2.0, col.top()), vec2(160.0, 160.0));
            let b = Rect::from_min_size(pos2(x0, s.bottom() + 24.0), vec2(232.0, 40.0));
            let resp = ui.interact(b, egui::Id::new(("wave_button", ch.0)), Sense::click());
            let resp = if busy { resp } else { resp.on_hover_cursor(CursorIcon::PointingHand) };
            let sticker_hover = eframe::pointer_over(ui, s);
            super::expression::paint_sticker(ui, s, WAVE_STICKER, 3, sticker_anim == 0 || (sticker_anim == 1 && sticker_hover), None);
            let fill = if busy { t.accent.gamma_multiply(0.5) } else if resp.hovered() { t.accent_hover() } else { t.accent };
            ui.painter().rect(b, 8.0, fill, Stroke::new(1.0_f32, crate::style::rgba(255, 255, 255, 20)));
            ui.painter().text(b.center(), Align2::CENTER_CENTER, label, font, Color32::WHITE);
            clicked = resp.clicked();
        }
        if let Some(e) = error {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.add_space(if compact { 16.0 } else { 20.0 });
                ui.label(RichText::new(e).size(14.0).color(t.danger));
            });
        }
        // (The pill has no margin under it; the big one has 20 px.)
        if !compact {
            ui.add_space(20.0);
        }
        if clicked && !busy {
            actions.push(UiAction::Wave(ch));
        }
    }

    /// Discord's "Wave to say hi!" under a join message (measured
    /// 2026-12-21: 40 px, a 24 px sticker 4 px before the 16 px medium
    /// label): where you can talk, for people, unless the server has it off.
    fn greet_button(&self, ui: &mut Ui, m: &Message, actions: &mut Vec<UiAction>) {
        const NO_JOIN_REPLIES: u64 = 1 << 3;
        let Some(channel) = self.store.channels.get(&m.channel_id) else { return };
        let Some(guild) = channel.guild_id.and_then(|g| self.store.guilds.get(&g)) else { return };
        let Some(me) = self.store.me_id() else { return };
        let waiting = self.store.my_member.get(&guild.guild.id).is_some_and(|m| m.pending);
        if m.author.bot || waiting || guild.guild.system_channel_flags & NO_JOIN_REPLIES != 0 || !self.store.can_send(channel) {
            return;
        }
        let t = &self.theme;
        let tag = format!("greet:{}", m.id);
        let busy = self.api_pending.contains(&tag);
        let label = ui.painter().layout_no_wrap(crate::i18n::tr("Wave to say hi!").into(), crate::style::medium(16.0), t.header_primary);
        let (r, resp) = ui.allocate_exact_size(vec2(16.0 + 24.0 + 4.0 + label.size().x + 16.0, 40.0), Sense::click());
        let resp = if busy { resp } else { resp.on_hover_cursor(CursorIcon::PointingHand) };
        super::a11y(&resp, egui::WidgetType::Button, crate::i18n::tr("Wave to say hi!"));
        if ui.is_rect_visible(r) {
            let fill = if resp.hovered() && !busy { t.controls.hover } else { crate::style::overlay(0.12) };
            ui.painter().rect(r, 8.0, fill, Stroke::new(1.0_f32, t.controls.border));
            let (sticker, format) = greeting_for(me, m.id);
            let s = Rect::from_min_size(pos2(r.left() + 16.0, r.center().y - 12.0), vec2(24.0, 24.0));
            let play = super::sticker_animation();
            super::expression::paint_sticker(ui, s, sticker, format, play == 0 || (play == 1 && resp.hovered()), None);
            let color = if busy { t.text_muted } else { t.header_primary };
            ui.painter().galley_with_override_text_color(pos2(s.right() + 4.0, r.center().y - label.size().y / 2.0), label, color);
        }
        if let Some(Err(e)) = self.api_results.get(&tag) {
            ui.label(RichText::new(e).size(14.0).color(t.danger));
        }
        ui.add_space(2.0);
        if resp.clicked() && !busy {
            actions.push(UiAction::Greet { channel: m.channel_id, msg: m.id });
        }
    }

    /// The start of a server's first channel, as Discord shows it: "Welcome
    /// to {server}", and for a server under 30 days old the setup steps the
    /// person may take (invite, icon, first message, an app, Boosts), each
    /// ticked once done.
    fn guild_welcome(&self, ui: &mut Ui, channel: &Channel, actions: &mut Vec<UiAction>) {
        let t = &self.theme;
        let Some(g) = channel.guild_id else { return };
        let Some(gs) = self.store.guilds.get(&g) else { return };
        let guild = &gs.guild;
        let me = self.store.me_id();
        let old = chrono::Utc::now().timestamp_millis() as u64 - g.timestamp_ms().min(chrono::Utc::now().timestamp_millis() as u64) > 30 * 86_400_000;
        let mut steps: Vec<(WelcomeStep, &str, &str, bool)> = Vec::new();
        if !old {
            let perms = self.store.channel_perms(channel).unwrap_or(0);
            let manage = self.store.has_perm(g, discord::model::permissions::MANAGE_GUILD);
            let loaded = |pred: &dyn Fn(&Message) -> bool| gs.channels.iter().any(|c| self.store.messages.get(c).is_some_and(|cm| cm.list.iter().any(pred)));
            if perms & discord::model::permissions::CREATE_INSTANT_INVITE != 0 {
                let populated = guild.member_count.unwrap_or(0) > 1 || loaded(&|m: &Message| m.kind == 7);
                steps.push((WelcomeStep::Invite, "https://discord.com/assets/ea08bfae3e0ab96d.svg", "Invite your friends", populated));
            }
            if manage {
                steps.push((WelcomeStep::Personalize, "https://discord.com/assets/428a003b3c729aa6.svg", "Personalize your server with an icon", guild.icon.is_some()));
            }
            if perms & discord::model::permissions::SEND_MESSAGES != 0 {
                let messaged = loaded(&|m: &Message| Some(m.author.id) == me && matches!(m.kind, 0 | 19 | 20 | 23));
                steps.push((WelcomeStep::Message, "https://discord.com/assets/2ed198e767bd5423.svg", "Send your first message", messaged));
            }
            if manage {
                let tag = welcome_apps_tag(g);
                let apps = match self.api_result(&tag) {
                    Some(Ok(v)) => v.as_array().is_some_and(|a| !a.is_empty()),
                    Some(Err(_)) => false,
                    None => {
                        actions.push(UiAction::WelcomeApps(g));
                        false
                    }
                };
                steps.push((WelcomeStep::AddApp, "https://discord.com/assets/261f952bf028fa34.svg", "Add your first app", apps));
            }
            if self.store.has_perm(g, discord::model::permissions::ADMINISTRATOR) {
                let boosted = guild.premium_subscription_count.unwrap_or(0) > 0;
                steps.push((WelcomeStep::Boost, "https://cdn.discordapp.com/assets/content/bc3217e772906510d881b75ebefea754b9c3ba903ddf6f994e46e5c5a85770a3.svg", "Unlock perks for everyone with Boosts", boosted));
            }
        }
        let lead = if old {
            "This is the beginning of this server."
        } else if guild.owner_id.is_some() && guild.owner_id == me {
            "This is your brand new, shiny server."
        } else {
            "This is a brand new, shiny server."
        };
        ui.add_space(16.0);
        let width = 400.0_f32.min(ui.available_width() - 32.0);
        let left = ui.max_rect().center().x - width / 2.0;
        let mut column = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_size(pos2(left, ui.cursor().top()), vec2(width, f32::INFINITY))));
        let ui2 = &mut column;
        ui2.spacing_mut().item_spacing.y = 0.0;
        for line in [crate::i18n::tr("Welcome to").to_string(), guild.name.clone()] {
            let g = ui2.painter().layout(line, crate::style::medium(32.0), t.header_primary, width);
            let (r, _) = ui2.allocate_exact_size(vec2(width, g.size().y.max(40.0)), Sense::hover());
            ui2.painter().galley(pos2(r.left(), r.center().y - g.size().y / 2.0), g, t.header_primary);
        }
        ui2.add_space(8.0);
        // The lead, then (with steps) "Here are some steps…" and its guide link.
        let mut job = egui::text::LayoutJob::default();
        job.wrap.max_width = width;
        let normal = egui::TextFormat { font_id: FontId::proportional(14.0), color: t.text_normal, line_height: Some(18.0), ..Default::default() };
        job.append(crate::i18n::tr(lead), 0.0, normal.clone());
        let mut link_range = None;
        if !steps.is_empty() {
            let sentence = crate::i18n::tr("Here are some steps to help you get started. For more, check out our {link}.");
            let (pre, post) = sentence.split_once("{link}").unwrap_or((sentence, ""));
            job.append(" ", 0.0, normal.clone());
            job.append(pre, 0.0, normal.clone());
            let start = job.sections.len();
            job.append(crate::i18n::tr("Getting Started guide"), 0.0, egui::TextFormat { color: t.text_link, ..normal.clone() });
            link_range = Some(start);
            job.append(post, 0.0, normal);
        }
        let galley = ui2.painter().layout_job(job);
        let (r, _) = ui2.allocate_exact_size(vec2(width, galley.size().y), Sense::hover());
        if let Some(section) = link_range {
            // The guide link: its own glyph rows, clickable.
            let rects: Vec<Rect> = galley.rows.iter().flat_map(|row| row.glyphs.iter().filter(|gl| gl.section_index as usize == section).map(move |gl| Rect::from_min_size(r.min + gl.pos.to_vec2() - vec2(0.0, gl.font_ascent), vec2(gl.advance_width, gl.font_height)))).collect();
            if let Some(hit) = rects.iter().copied().reduce(|a, b| a.union(b)) {
                let resp = ui2.interact(hit, egui::Id::new(("welcome_guide", g.0)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
                if resp.hovered() {
                    for rr in &rects {
                        ui2.painter().hline(rr.x_range(), rr.bottom() - 1.0, Stroke::new(1.0_f32, t.text_link));
                    }
                }
                if resp.clicked() {
                    let url = format!("https://support.discord.com/hc/{}/articles/360045138571", crate::i18n::locale().to_lowercase());
                    ui2.ctx().open_url(egui::OpenUrl::new_tab(url));
                }
            }
        }
        ui2.painter().galley(r.min, galley, t.text_normal);
        ui2.add_space(if steps.is_empty() { 0.0 } else { 12.0 });
        for (step, icon_url, label, done) in steps {
            ui2.add_space(8.0);
            let (card, resp) = ui2.allocate_exact_size(vec2(width, 58.0), Sense::click());
            let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
            ui2.painter().rect_filled(card, 8.0, crate::style::rgba(151, 151, 159, if resp.hovered() { 31 } else { 20 }));
            egui::Image::new(icon_url).show_loading_spinner(false).paint_at(ui2, Rect::from_min_size(pos2(card.left() + 17.0, card.center().y - 12.0), vec2(24.0, 24.0)));
            let text_r = Rect::from_min_max(pos2(card.left() + 53.0, card.top()), pos2(card.right() - 57.0, card.bottom()));
            ui2.painter_at(text_r).text(pos2(text_r.left(), card.center().y), Align2::LEFT_CENTER, crate::i18n::tr(label), bold_font(14.0), t.header_primary);
            let mark = Rect::from_min_size(pos2(card.right() - 41.0, card.center().y - 12.0), vec2(24.0, 24.0));
            if done {
                ui2.painter().circle_filled(mark.center(), 12.0, Color32::from_rgb(61, 158, 96));
                ui2.painter().text(mark.center(), Align2::CENTER_CENTER, icon::CHECK, icon_font(14.0), Color32::WHITE);
            } else {
                ui2.painter().text(mark.center(), Align2::CENTER_CENTER, icon::CHEVRON, icon_font(14.0), t.interactive_normal);
            }
            if resp.clicked() {
                actions.push(UiAction::WelcomeStep(g, step));
            }
        }
        ui2.add_space(16.0);
        let used = column.min_rect().height();
        ui.allocate_exact_size(vec2(ui.available_width(), used), Sense::hover());
    }

    /// The start of a group DM.
    fn group_start(&self, ui: &mut Ui, channel: &Channel, name: &str) {
        let t = &self.theme;
        ui.add_space(24.0);
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            ui.vertical(|ui| {
                ui.set_max_width(ui.available_width() - 16.0);
                ui.spacing_mut().item_spacing.y = 6.0;
                let (rect, _) = ui.allocate_exact_size(vec2(80.0, 80.0), Sense::hover());
                paint_avatar(ui, rect, Some(super::group_dm_icon(ui.ctx(), channel, 160)), name);
                ui.label(bold(name).size(32.0).color(t.header_primary));
                let about = crate::i18n::trf("Welcome to the beginning of the {name} group.", &[("name", &name)]);
                ui.label(RichText::new(about).size(text_px()).color(t.header_secondary));
            });
        });
        ui.add_space(16.0);
        let y = ui.cursor().top();
        let x = ui.max_rect().x_range();
        ui.painter().hline((x.min + 16.0)..=(x.max - 16.0), y, Stroke::new(1.0_f32, t.bg_hover));
        ui.add_space(4.0);
    }

    /// A forum post's head, as Discord draws it over the first message
    /// (web module 730276): a chat bubble, the title, "Original message was
    /// deleted" when it was, and the post's tags.
    fn post_header(&self, ui: &mut Ui, channel: &Channel, name: &str, first_gone: bool) {
        let t = &self.theme;
        let left = ui.max_rect().left() + 16.0;
        let width = (ui.max_rect().width() - 32.0).max(0.0);
        ui.add_space(16.0);
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 64.0), Sense::hover());
        super::paint_icon(ui.painter(), Rect::from_center_size(pos2(left + 32.0, r.center().y), vec2(40.0, 40.0)), icon::CHAT, t.interactive_normal);
        ui.add_space(8.0);
        // Laid out by hand: a wrapping Label in a row ignores the space before
        // it and starts at the panel's edge.
        let title = ui.painter().layout(name.to_string(), crate::style::medium(32.0), t.header_primary, width);
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), title.size().y), Sense::hover());
        ui.painter().galley(pos2(left, r.top()), title, t.header_primary);
        if first_gone {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.add_space(16.0);
                ui.label(RichText::new(crate::i18n::tr("Original message was deleted")).size(14.0).color(t.text_muted));
            });
        }
        let forum = channel.parent_id.and_then(|p| self.store.channels.get(&p));
        let tags: Vec<_> = channel.applied_tags.iter().filter_map(|id| forum.and_then(|f| f.available_tags.iter().find(|g| g.id == *id))).collect();
        if !tags.is_empty() {
            ui.add_space(6.0);
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
            let clip = ui.painter_at(r);
            super::forum::paint_card_tags(ui, &clip, t, &tags, pos2(left, r.top()), false, usize::MAX);
        }
        ui.add_space(8.0);
    }

    /// Discord's "OP" beside the name of a forum post's author (a bot's APP
    /// tag takes its place).
    fn op_badge(&self, ui: &mut Ui, m: &Message) {
        if m.author.bot || m.author.system || !self.store.channels.get(&m.channel_id).is_some_and(|c| c.owner_id == Some(m.author.id)) || !self.is_post(m.channel_id) {
            return;
        }
        // (Discord's inverted brand colours.)
        let ink = Color32::from_rgb(70, 84, 192);
        let g = ui.painter().layout_no_wrap(crate::i18n::tr("OP").to_string(), bold_font(12.0), ink);
        let (r, resp) = ui.allocate_exact_size(vec2(g.size().x + 8.0, 15.0), Sense::hover());
        ui.painter().rect_filled(r, 4.0, Color32::from_rgb(199, 210, 255));
        ui.painter().galley(r.center() - g.size() / 2.0, g, ink);
        resp.on_hover_text(crate::i18n::tr("Original Poster"));
    }

    pub(super) fn message_list(
        &self,
        ui: &mut Ui,
        channel: &Channel,
        name: &str,
        editing: &mut Option<EditState>,
        actions: &mut Vec<UiAction>,
    ) {
        let ch = channel.id;
        let t = &self.theme;
        // The chat keeps Discord's corners under every UI theme.
        super::ui_theme::keep_as_is(ui);
        let Some(cm) = self.store.messages.get(&ch) else { return };
        // Just opened, and people have written since its copy from last time:
        // that would show for a moment and then be pushed up (or, where you
        // had scrolled up, jump there). The stand-ins show until the newest
        // messages are here.
        let (pass, time, in_view_id) = (ui.ctx().cumulative_pass_nr(), ui.input(|i| i.time), egui::Id::new(("chat_in_view", ch.0)));
        let was = ui.data(|d| d.get_temp::<InView>(in_view_id)).filter(|v| v.pass + 1 >= pass);
        let mut in_view = was.unwrap_or(InView { pass, since: time, shown: false, fresh: time });
        let goes_back = self.scroll_restore.get().is_some_and(|r| r.0 == ch);
        let outdated = if goes_back { cm.from_cache.is_some() } else { self.store.is_behind(ch) };
        let waits = !in_view.shown && outdated && cm.loading() && self.conn == crate::app::ConnState::Online && time - in_view.since < WAIT_FOR_NEWEST;
        in_view.pass = pass;
        if cm.loaded && !waits && !in_view.shown {
            (in_view.shown, in_view.fresh) = (true, time);
        }
        ui.data_mut(|d| d.insert_temp(in_view_id, in_view));
        super::motion::fade_in(ui, in_view.fresh);
        let without;
        let cm = if waits {
            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(WAIT_FOR_NEWEST - (time - in_view.since) + 0.01));
            without = cm.without_messages();
            &without
        } else {
            cm
        };
        // Rencord's FakeMessage: its fakes are merged for drawing only, never
        // written into the store or sent anywhere.
        let fakes = self.rencord.fake_messages(ch);
        let merged: Vec<&Message> = if fakes.is_empty() {
            cm.list.iter().collect()
        } else {
            let mut all: Vec<&Message> = cm.list.iter().collect();
            all.extend(fakes.iter());
            all.sort_by_key(|m| m.id);
            all
        };
        // Last frame's toolbar position; the hovered row re-registers it below.
        let prev_toolbar = self.hover_toolbar.take();
        self.msg_focus.begin_list(ch);
        self.blur_pictures(Some(ch));
        // Heights of message rows from earlier frames, so rows far outside
        // the view are skipped (just their space reserved) instead of being
        // laid out and re-parsed every frame.
        let heights_id = egui::Id::new(("message_heights", ch.0));
        let me = self.store.me_id();
        let list_rect = ui.max_rect();
        // A forum post: its title on top, its bar under the first message.
        let post = channel_kind::is_thread(channel.kind) && self.is_post(ch);
        let last_id = cm.list.last().map(|m| m.id);
        // Messages you missed: the first gets the red NEW line (as does a
        // "Mark Unread" spot), and the blue bar counts them.
        let new_since = self.new_since.filter(|n| n.channel == ch);
        // Rencord's NoBlockedMessages: messages from people you've blocked
        // (and, if set, ignored) aren't shown, and don't count as missed.
        let hide = self.rencord.enabled("NoBlockedMessages").map(|e| e.settings.bool("alsoHideIgnored"));
        let relationships = &self.store.relationships;
        let filter = self.rencord.enabled("MessageFilter").and_then(rencord::plugins::message_filter::rules);
        let guild = self.store.channels.get(&ch).and_then(|c| c.guild_id);
        let filtered = |m: &Message, hide| filter.is_some_and(|f| f.hide == hide && f.matches(m, m.guild_id.or(guild)));
        let folded = |m: &Message| fold_of(m, relationships).or_else(|| filtered(m, false).then_some(Fold::Filtered(m.id)));
        let hidden = |m: &Message| filtered(m, true) || hide.is_some_and(|ignored_too| relationships.get(&m.author.id).is_some_and(|r| r.kind == 2 || (ignored_too && r.user_ignored)));
        let first_new = new_since.and_then(|n| cm.list.iter().find(|m| n.missed(m, me) && !hidden(m)).map(|m| m.id));
        let mut bar_done = false;
        let anchor_id = egui::Id::new(("message_anchor", ch.0));
        // A jump (reply, new-messages bar) or putting the chat back where you
        // were: egui's stick-to-bottom would undo the scroll, so it's off for
        // those frames.
        let jump_pending = ui.data(|d| d.get_temp::<(Id, f64, bool)>(jump_id(ch))).is_some_and(|j| !j.2);
        let restoring = self.scroll_restore.get().filter(|r| r.0 == ch);
        if jump_pending && restoring.is_some() {
            self.scroll_restore.set(None);
        }
        let restoring = restoring.filter(|_| !jump_pending);
        // Put back only once the live messages (not the cached copy shown
        // while connecting) include that message; until then the chat stays
        // at the bottom.
        let restore_ready = restoring.is_some_and(|r| cm.from_cache.is_none() && cm.list.binary_search_by_key(&r.1, |m| m.id).is_ok());
        // Discord's chat scrollbar: a 16 px gutter holding an 8 px rounded track
        // (faint, only over a client theme) and a thumb that shows while the
        // pointer is over the chat. The style is put back for the messages.
        let mut list_style = (**ui.style()).clone();
        let scrolls_id = egui::Id::new(("chat_scrolls", ch.0));
        // The chat draws its own selection (selection.rs), across every piece
        // of a message and from the empty space beside it.
        list_style.interaction.selectable_labels = false;
        {
            let hovered = eframe::pointer_over(ui, ui.max_rect());
            // (Nothing to scroll: the bar's place stays empty.)
            let scrolls = ui.data(|d| d.get_temp::<bool>(scrolls_id)).unwrap_or(false);
            let thumb = if scrolls { t.scrollbar_thumb() } else { Color32::TRANSPARENT };
            let style = ui.style_mut();
            style.spacing.scroll = chat_bar();
            style.visuals.extreme_bg_color = if t.layered() && scrolls { crate::style::overlay(0.08) } else { Color32::TRANSPARENT };
            for w in [&mut style.visuals.widgets.inactive, &mut style.visuals.widgets.hovered, &mut style.visuals.widgets.active] {
                w.rounding = Rounding::same(4.0);
                w.bg_fill = thumb;
            }
            if !hovered {
                style.visuals.widgets.inactive.bg_fill = Color32::TRANSPARENT;
            }
        }
        // Discord's stand-ins for the history above (see chat_placeholder),
        // made once per channel for this window and text size.
        let font = text_px();
        let spacing = f32::from_bits(super::GROUP_SPACING.load(std::sync::atomic::Ordering::Relaxed));
        let window_h = ui.ctx().screen_rect().height();
        let placeholder_id = egui::Id::new(("history_placeholder", ch.0));
        let placeholder = match ui.data(|d| d.get_temp::<std::sync::Arc<Placeholder>>(placeholder_id)) {
            Some(p) if p.fits(font, spacing) => p,
            _ => {
                let p = std::sync::Arc::new(Placeholder::generate(ch.0, window_h, font, spacing));
                ui.data_mut(|d| d.insert_temp(placeholder_id, p.clone()));
                p
            }
        };
        let shine = (!super::REDUCED_MOTION.load(std::sync::atomic::Ordering::Relaxed)).then(|| ui.input(|i| i.time));
        // Messages arriving and deleted ones fading out (see message_motion).
        let gone = {
            let mut motion = self.message_motion.borrow_mut();
            let now = ui.input(|i| i.time);
            motion.note_list(ch, &cm.list, cm.loaded && cm.from_cache.is_none(), ui.ctx().cumulative_pass_nr(), now);
            motion.gone_rows(ch, now)
        };
        // How far older messages added above moved what you were reading:
        // put straight back into the scroll position (see below).
        let mut keep_place = 0.0f32;
        // Messages below the view, for Jump To Present (see below).
        let mut below = 0usize;
        // Going to the chat's top, and whether you scroll in it (see `top_arrow`).
        let to_top = ui.data(|d| d.get_temp::<f64>(to_top_id(ch))).filter(|until| until.is_finite());
        let mut scrolled = false;
        // (History a jump loaded doesn't follow the bottom: newer pages are
        // put below it as you scroll down to them. Nor does a pass that
        // scrolls to a message focused with the keyboard.)
        super::selection::begin_frame(ui.ctx());
        // Whether the stand-ins above the oldest message are in view.
        let mut stand_ins = false;
        let scroll = message_scroll_area(ch, !restore_ready && !jump_pending && to_top.is_none() && !cm.newer && !self.msg_focus.reveal.get())
            .show_viewport(ui, |ui, viewport| {
                ui.set_style(list_style.clone());
                ui.set_width(ui.available_width());
                let width = ui.available_width().round();
                let origin = ui.max_rect().top();
                let watching = self.translator.conversation.watching(ch);
                let scrolling = scrolls(ui);
                let mut visible = Vec::new();
                // Taken out and put back at the end of the list: one map for
                // the channel, not a copy of it every frame.
                let (cached_w, mut heights) = ui
                    .data_mut(|d| d.remove_temp::<(f32, std::sync::Arc<HashMap<Id, f32>>)>(heights_id))
                    .map(|(w, h)| (w, std::sync::Arc::try_unwrap(h).unwrap_or_else(|h| (*h).clone())))
                    .unwrap_or_default();
                if cached_w != width {
                    heights.clear();
                }
                let near = viewport.expand2(vec2(0.0, 600.0));
                // While the view moves, pictures one more view past that in its
                // direction start decoding (in the background, no layout), so
                // they're ready when they arrive; their files were already
                // asked for when their rows were first laid out.
                let view_top_id = egui::Id::new(("message_view_top", ch.0));
                let last_top = ui.data(|d| d.get_temp::<f32>(view_top_id));
                ui.data_mut(|d| d.insert_temp(view_top_id, viewport.top()));
                // (A post is read downwards, any other chat upwards.)
                let moved = last_top.map_or(0.0, |was| viewport.top() - was);
                scrolled = scrolling && (moved < -0.5 || moved > 0.5 && channel_kind::is_thread(channel.kind));
                let picture_w_id = egui::Id::new(("message_picture_w", ch.0));
                let picture_w = ui.data(|d| d.get_temp::<f32>(picture_w_id));
                let ahead = match (last_top, picture_w) {
                    (Some(was), Some(_)) if viewport.top() > was + 0.5 => Some(near.bottom()..near.bottom() + viewport.height()),
                    (Some(was), Some(_)) if viewport.top() < was - 0.5 => Some(near.top() - viewport.height()..near.top()),
                    _ => None,
                };
                ui.add_space(8.0);
                // Discord anchors a short conversation to the bottom, above the message
                // box: leave the room it didn't fill last frame above it.
                let fill_id = egui::Id::new(("message_fill", ch.0));
                // (Not measured yet: a full view of room, so the first frame already has
                // the messages at the bottom instead of jumping down a frame later.)
                let content_h = ui.data(|d| d.get_temp::<f32>(fill_id)).unwrap_or(0.0);
                let fill = (viewport.height() - content_h).floor().max(0.0);
                if fill > 0.0 && !cm.has_more {
                    ui.add_space(fill);
                }
                let content_top = ui.cursor().top();

                if cm.has_more && cm.loaded {
                    // Like Discord: stand-in messages above the oldest one
                    // (then 16 px), and older ones load as you near them; they
                    // fill in below the stand-ins, and what you were reading
                    // stays where it is.
                    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), placeholder.height), Sense::hover());
                    stand_ins = placeholder.paint(ui, r.min, r.width(), t.text_normal, shine);
                    if stand_ins && shine.is_some() && super::animating() {
                        ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
                    }
                    ui.add_space(16.0);
                    // (With unread messages not before you see the stand-ins,
                    // nor where a jump has just taken you: that is one page,
                    // not three.)
                    let near = if new_since.is_some() || cm.newer && !scrolling { -18.0 } else { 500.0 };
                    if !cm.loading() && cm.error.is_none() && !jump_pending && viewport.top() < placeholder.height + near && older_wanted(ui, ch, cm, scrolling, &|m| hidden(m) || folded(m).is_some()) {
                        actions.push(UiAction::LoadOlder(ch));
                    }
                } else if cm.loaded && channel.kind == channel_kind::DM {
                    self.dm_welcome(ui, channel, name, actions);
                } else if cm.loaded && channel.guild_id.is_some_and(|g| self.store.first_text_channel(Some(g)) == Some(ch)) {
                    self.guild_welcome(ui, channel, actions);
                } else if cm.loaded && post {
                    let first_gone = cm.list.first().is_none_or(|m| m.id != ch);
                    self.post_header(ui, channel, name, first_gone);
                } else if cm.loaded && channel.guild_id.is_some() {
                    self.channel_start(ui, channel, actions);
                } else if cm.loaded {
                    self.group_start(ui, channel, name);
                }

                if let Some(err) = &cm.error {
                    ui.vertical_centered(|ui| {
                        ui.colored_label(t.danger, crate::i18n::trf("Couldn't load messages: {error}", &[("error", &err)]));
                        if Button::secondary("Retry").size(Size::Sm).show(ui, t).clicked() {
                            actions.push(UiAction::Retry(ch));
                        }
                    });
                } else if !cm.loaded && cm.loading() {
                    // Discord's loading look: its stand-in messages, ending at the bottom.
                    // (They come in softly, a moment late: messages that are
                    // here at once don't follow a flash of them.)
                    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), (viewport.height() - 24.0).max(0.0)), Sense::hover());
                    let painter_clip = ui.clip_rect().intersect(r);
                    let mut clipped = ui.new_child(egui::UiBuilder::new().max_rect(r));
                    clipped.set_clip_rect(painter_clip);
                    let soft = ((time - in_view.since - 0.08) / 0.15).clamp(0.0, 1.0) as f32;
                    let ink = t.text_normal.gamma_multiply(soft);
                    if soft < 1.0 {
                        ui.ctx().request_repaint();
                    }
                    if soft > 0.0 && placeholder.paint(&clipped, pos2(r.left(), r.bottom() - placeholder.height), r.width(), ink, shine) && shine.is_some() && super::animating() {
                        ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
                    }
                }

                let marker = self.unread_marker.get(&ch).copied().or(first_new);
                // What you're reading stays put when rows above it change
                // (older pages, images loading): (message, its own top) last frame.
                let anchor: Option<(Id, f32)> = ui.data(|d| d.get_temp(anchor_id));
                let mut shift = 0.0f32;
                let mut new_anchor: Option<(Id, f32)> = None;
                // Where the first missed message starts (its NEW line), from the list's top.
                let mut line_at: Option<f32> = None;
                // Where the view's top goes when putting the chat back.
                let mut restore_to: Option<f32> = None;
                // A jump: scroll there once, and tint the row for a moment.
                // (message, when it was scrolled to, scrolled yet)
                let jump: Option<(Id, f64, bool)> = ui.data(|d| d.get_temp(jump_id(ch)));
                let now = ui.input(|i| i.time);
                let mut jumped = false;
                let mut jump_anchor: Option<(Id, f32)> = None;
                // The message the group so far started with.
                let mut group: Option<&Message> = None;
                // The previous row's day, so each row's time is parsed and
                // moved to local time once a frame, not twice.
                let mut prev_day: Option<Option<chrono::NaiveDate>> = None;
                // Rows start on whole points from the top of the list and take whole
                // points, so a row lays out the same at every scroll position and the
                // list's height never depends on where it is scrolled to. Pinned to the
                // bottom, egui derives the scroll position from that height every frame;
                // a height that moved with it made the rows (names, times) jitter.
                pad_to_whole(ui, origin);
                #[cfg(any(debug_assertions, feature = "dev-hooks"))]
                crate::dev_watch::size(format!("what is above the messages of {ch}"), ui.cursor().top() - content_top);
                // The messages, with the deleted ones still fading in their places.
                let (mut live, mut leaving) = (merged.into_iter().peekable(), gone.iter().peekable());
                let rows = std::iter::from_fn(|| match (live.peek(), leaving.peek()) {
                    (Some(m), Some((g, _))) if g.id < m.id => leaving.next().map(|(g, look)| (g, Some(*look))),
                    (Some(_), _) => live.next().map(|m| (m, None)),
                    (None, _) => leaving.next().map(|(g, look)| (g, Some(*look))),
                });
                let mut moving = false;
                let mut fold: Option<FoldRun> = None;
                // Every message shown, drawn or out of sight, for the text selection.
                let mut listed: Vec<(u64, u64)> = Vec::new();
                self.picture_w.set(0.0);
                for (m, gone_look) in rows {
                    if hidden(m) {
                        continue;
                    }
                    let toolbar = post && m.id == ch && gone_look.is_none();
                    let day = local_day(&m.timestamp);
                    let mut new_day = prev_day != Some(day);
                    let mut unread_here = marker == Some(m.id);
                    // A run from someone you blocked or ignored: one row, the
                    // messages under it only once it's opened (Discord web).
                    let fold_here = if gone_look.is_none() && !m.meta.fake { folded(m) } else { None };
                    if fold.as_ref().is_some_and(|f| Some(f.kind) != fold_here) {
                        if let Some(f) = fold.take() {
                            f.close(ui, t.bg_message_hover);
                        }
                        group = None;
                    }
                    if let Some(kind) = fold_here {
                        if fold.is_none() {
                            let (mut count, mut has_jump, mut has_marker) = (0usize, false, false);
                            let at = cm.list.partition_point(|x| x.id < m.id);
                            for x in cm.list[at..].iter().filter(|x| !hidden(x)).take_while(|x| folded(x) == Some(kind)) {
                                count += 1;
                                has_jump |= jump.is_some_and(|j| j.0 == x.id);
                                has_marker |= marker == Some(x.id);
                            }
                            let can_open = kind != Fold::Suspended;
                            let open_id = egui::Id::new(("message_fold", ch.0, m.id.0));
                            // (Opened for a jump to a message inside it, as on Discord.)
                            let open = can_open && ((has_jump && !matches!(kind, Fold::Filtered(_))) || ui.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(false));
                            let top = ui.cursor().top();
                            let bg = ui.painter().add(Shape::Noop);
                            let dated = new_day && day.is_some();
                            if dated {
                                self.divider(ui, &crate::dates::cached_iso(&m.timestamp, Shown::Format(Format::LongDate)), unread_here);
                            }
                            let bar_top = ui.cursor().top();
                            if self.fold_bar(ui, kind, count, open, can_open) {
                                ui.data_mut(|d| d.insert_temp(open_id, !open));
                            }
                            // The NEW line above the row when what you missed is folded in it.
                            if (unread_here && !dated) || (has_marker && !open && !unread_here) {
                                new_line(ui, bar_top + 8.0);
                            }
                            new_day = false;
                            unread_here = false;
                            fold = Some(FoldRun { kind, open, bg, top });
                            group = None;
                        }
                        if !fold.as_ref().is_some_and(|f| f.open) {
                            prev_day = Some(day);
                            continue;
                        }
                    }
                    if gone_look.is_none() {
                        listed.push((m.id.0, super::selection::edition(m)));
                    }
                    let grouped = !new_day && !unread_here && group.is_some_and(|first| !starts_group(first, m));
                    // (The post's bar ends the first message's group.)
                    let group_after = if toolbar { None } else if grouped { group } else { Some(m) };
                    let y = ui.cursor().top() - origin;
                    // The message's own top: the date line over it goes once
                    // older messages of its day are there.
                    let own = if new_day && day.is_some() { y + DATE_LINE + ui.spacing().item_spacing.y } else { y };
                    if y >= viewport.bottom() && gone_look.is_none() {
                        below += 1;
                    }
                    if gone_look.is_none() {
                        self.msg_focus.laid_out(m.id);
                    }
                    // Keyboard focus moved here: into sight with its toolbar
                    // (16 px above it) and ring, scrolling no more than that.
                    if self.msg_focus.take_reveal(m.id) {
                        let h = heights.get(&m.id).copied().unwrap_or(60.0);
                        let x = ui.max_rect().left();
                        ui.scroll_to_rect(Rect::from_min_max(pos2(x, origin + y - 20.0), pos2(x + 1.0, origin + y + h + 6.0)), None);
                    }
                    if let Some((_, was)) = anchor.filter(|(id, _)| *id == m.id) {
                        shift = own - was;
                    }
                    if new_anchor.is_none() || y <= viewport.top() {
                        new_anchor = Some((m.id, own));
                    }
                    if first_new == Some(m.id) {
                        line_at = Some(y + if new_day && day.is_some() { DATE_LINE_AT } else { 8.0 });
                    }
                    if let Some((_, _, off, _)) = restoring.filter(|r| restore_ready && r.1 == m.id) {
                        restore_to = Some(own + off);
                        jump_anchor = Some((m.id, own));
                    }
                    let editing_this = editing.as_ref().is_some_and(|e| e.msg == m.id);
                    let jump_here = jump.is_some_and(|(id, at, done)| id == m.id && (!done || now - at < 2.0));
                    // The message jumped to is the one that stays put, for as
                    // long as it's in sight.
                    if jump_here && (jump_pending || (own >= viewport.top() && own < viewport.bottom())) {
                        jump_anchor = Some((m.id, own));
                    }
                    if let Some(&h) = heights.get(&m.id).filter(|_| !editing_this && !jump_here) {
                        if y + h < near.top() || y > near.bottom() {
                            if let (Some(band), Some(w)) = (&ahead, picture_w) {
                                if y + h > band.start && y < band.end {
                                    decode_ahead(ui.ctx(), m, w, self.sensitive_mask(m), self.store.age.scan_version, self.rencord.enabled(rencord::plugins::no_mosaic::ID).is_some());
                                }
                            }
                            if gone_look.is_some() {
                                // Deleted out of sight: just gone.
                                continue;
                            }
                            // Exactly the height it took when laid out (no item spacing on
                            // top, which `allocate_space` would add).
                            ui.add_space(h);
                            group = group_after;
                            prev_day = Some(day);
                            continue;
                        }
                    }
                    // Moving in or out: how much of it shows, and its full
                    // height as last laid out (a deleted one's from before).
                    let look = match gone_look {
                        Some(look) => Some((look, heights.get(&m.id).copied().unwrap_or(0.0))),
                        None => self.message_motion.borrow().arrival(m, now),
                    };
                    let start = ui.cursor().top();
                    // Where the message itself starts, under the date line.
                    let mut own_top = start;
                    let dated = new_day && day.is_some();
                    // Discord's "LL": "December 5, 2026".
                    let date = || crate::dates::cached_iso(&m.timestamp, Shown::Format(Format::LongDate));
                    if let Some((look, full)) = look {
                        // Laid out whole, in a child cut to the share of its
                        // height it has room for, and only that room taken.
                        moving = true;
                        let mut row = ui.new_child(egui::UiBuilder::new().max_rect(ui.cursor()).layout(*ui.layout()));
                        let clip = ui.clip_rect();
                        row.set_clip_rect(clip.intersect(Rect::from_x_y_ranges(clip.x_range(), start..=start + (full * look.room).round())));
                        row.multiply_opacity(look.alpha);
                        if dated {
                            self.divider(&mut row, &date(), unread_here);
                        }
                        self.message_row(&mut row, m, grouped, unread_here && !dated, me, prev_toolbar, editing, actions);
                        if toolbar {
                            self.post_toolbar(&mut row, channel, m, last_id == Some(m.id), actions);
                        }
                        let full = row.cursor().top() - start;
                        if gone_look.is_none() {
                            self.message_motion.borrow_mut().measured(m, full);
                        }
                        ui.add_space((full * look.room).round());
                    } else {
                        if dated {
                            self.divider(ui, &date(), unread_here);
                            own_top = ui.cursor().top();
                        }
                        self.message_row(ui, m, grouped, unread_here && !dated, me, prev_toolbar, editing, actions);
                        if toolbar {
                            self.post_toolbar(ui, channel, m, last_id == Some(m.id), actions);
                        }
                    }
                    pad_to_whole(ui, origin);
                    if watching && visible.len() < 96 && start - origin < viewport.bottom() && ui.cursor().top() - origin > viewport.top()
                        && !m.content.is_empty() && !m.meta.deleted && !m.meta.pending && !m.meta.failed && matches!(m.kind, 0 | 19)
                        && editing.as_ref().is_none_or(|e| e.msg != m.id) {
                        visible.push(m.id);
                    }
                    if jump_here {
                        if jump_pending {
                            // (Only now is its height known.)
                            let edge = if new_since.is_none() { 16.0 } else if post { 64.0 } else { 32.0 };
                            let top = own_top - jump_offset(viewport.height(), ui.cursor().top() - own_top, edge);
                            ui.scroll_to_rect(Rect::from_min_size(pos2(ui.max_rect().left(), top), vec2(1.0, viewport.height())), Some(Align::Center));
                            jumped = true;
                        }
                        // Discord's brief highlight on the message you jumped to.
                        let since = jump.filter(|j| j.2).map_or(0.0, |(_, at, _)| now - at);
                        let fade = (1.0 - since / 2.0).clamp(0.0, 1.0) as f32;
                        let r = Rect::from_min_max(pos2(ui.max_rect().left(), own_top), pos2(ui.max_rect().right(), ui.cursor().top()));
                        ui.painter().rect_filled(r, 0.0, t.accent.gamma_multiply(0.18 * fade));
                        ui.ctx().request_repaint();
                    }
                    // (A moving row's height isn't its own yet; a deleted one's
                    // stays what it was, for its room closing.)
                    if look.is_none() {
                        let height = ui.cursor().top() - start;
                        #[cfg(any(debug_assertions, feature = "dev-hooks"))]
                        crate::dev_watch::row(&m.content, heights.get(&m.id).copied(), height);
                        heights.insert(m.id, height);
                    }
                    group = group_after;
                    prev_day = Some(day);
                }
                if let Some(f) = fold.take() {
                    f.close(ui, t.bg_message_hover);
                }
                if moving {
                    ui.ctx().request_repaint();
                }
                // (The widest, as a forward's pictures sit in a narrower box.)
                if self.picture_w.get() > 0.0 {
                    ui.data_mut(|d| d.insert_temp(picture_w_id, self.picture_w.get()));
                }
                if let Some(compact) = self.wave_state(channel, cm) {
                    self.wave_prompt(ui, channel, compact, actions);
                }
                if cm.newer && cm.loaded {
                    // Below history a jump loaded: stand-ins for what's newer,
                    // which loads as you near them (Discord web's hasMoreAfter).
                    ui.add_space(16.0);
                    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), placeholder.height), Sense::hover());
                    if placeholder.paint(ui, r.min, r.width(), t.text_normal, shine) && shine.is_some() && super::animating() {
                        ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
                    }
                    if !cm.loading() && cm.error.is_none() && !jump_pending && viewport.bottom() > r.top() - origin - if scrolling { 500.0 } else { -18.0 } {
                        actions.push(UiAction::LoadNewer(ch));
                    }
                }
                // Discord keeps ~30 px between the last message and the box.
                ui.add_space(23.0);
                ui.data_mut(|d| d.insert_temp(heights_id, (width, std::sync::Arc::new(heights))));
                let at_bottom = viewport.bottom() >= ui.cursor().top() - origin - 2.0;
                // For auto_ack: scrolled up, the channel isn't read yet (as in Discord).
                ui.data_mut(|d| d.insert_temp(egui::Id::new(("chat_at_bottom", ch.0)), at_bottom));
                // Page Up / Page Down (asked this pass or the last), animated
                // as Discord's are unless motion is reduced.
                if let Some((pages, at)) = ui.data(|d| d.get_temp::<(f32, u64)>(pages_id(ch))) {
                    ui.data_mut(|d| d.remove::<(f32, u64)>(pages_id(ch)));
                    if at + 1 >= ui.ctx().cumulative_pass_nr() {
                        let delta = vec2(0.0, pages * viewport.height() * 0.9);
                        if super::REDUCED_MOTION.load(std::sync::atomic::Ordering::Relaxed) {
                            ui.scroll_with_delta_animation(delta, egui::style::ScrollAnimation::none());
                        } else {
                            ui.scroll_with_delta(delta);
                        }
                    }
                }
                // A message you just sent (or Jump To Present): down to it, wherever
                // you'd scrolled (Discord does). For a second, since rows that were far
                // out of view grow to their real height once they're laid out, after
                // the first jump.
                let sent = egui::Id::new(("sent_to_bottom", ch.0));
                if let Some(until) = ui.data(|d| d.get_temp::<f64>(sent)) {
                    if ui.input(|i| i.time) > until {
                        ui.data_mut(|d| d.remove::<f64>(sent));
                    } else {
                        if !at_bottom {
                            ui.scroll_to_cursor(Some(egui::Align::BOTTOM));
                        }
                        ui.ctx().request_repaint();
                    }
                }
                // To its very top: most of a long way at once, the rest scrolls.
                // (Until you scroll down yourself.)
                if let Some(until) = to_top {
                    let (up, turned) = (viewport.top(), ui.input(|i| i.smooth_scroll_delta.y < 0.0));
                    if up <= 1.0 || turned || ui.input(|i| i.time) > until {
                        ui.data_mut(|d| d.remove::<f64>(to_top_id(ch)));
                    } else {
                        let far = up - 1.5 * viewport.height();
                        let none = egui::style::ScrollAnimation::none();
                        if super::motion::enabled() && far <= 0.0 {
                            ui.scroll_to_rect_animation(Rect::from_min_size(pos2(ui.max_rect().left(), origin), vec2(1.0, 1.0)), Some(Align::TOP), egui::style::ScrollAnimation::default());
                        } else {
                            ui.scroll_with_delta_animation(vec2(0.0, if super::motion::enabled() { far } else { up }), none);
                        }
                        ui.ctx().request_repaint();
                    }
                }
                // (The wheel moves the chat under the arrow, too.)
                if ui.data(|d| d.get_temp::<bool>(top_arrow_id(ch).with("over"))).is_some() {
                    ui.scroll_with_delta_animation(vec2(0.0, ui.input(|i| i.smooth_scroll_delta.y)), egui::style::ScrollAnimation::none());
                }
                if let Some((_, msg, off, pages)) = restoring {
                    if let Some(target) = restore_to {
                        log::info!("nav: {ch} back at {msg} (view top {:.0} -> {target:.0})", viewport.top());
                        ui.scroll_with_delta_animation(vec2(0.0, -(target - viewport.top())), egui::style::ScrollAnimation::none());
                        self.scroll_restore.set(None);
                        ui.ctx().request_repaint();
                    } else if restore_ready {
                        // Folded away since, or hidden by a filter: the one
                        // shown after it.
                        let after = listed.iter().map(|(id, _)| Id(*id)).find(|id| *id > msg);
                        self.scroll_restore.set(after.map(|m| (ch, m, 0.0, 2)));
                        ui.ctx().request_repaint();
                    } else if cm.loaded && !cm.loading() && cm.from_cache.is_none() {
                        // Not loaded: the page around it, as for a jump. Not in
                        // that either (deleted): the message after it.
                        let after = cm.list.iter().find(|m| m.id > msg).map(|m| m.id);
                        match pages {
                            0 if cm.has_more && after.is_some() && after == cm.list.first().map(|m| m.id) => {
                                actions.push(UiAction::LoadPlace(ch, msg));
                                self.scroll_restore.set(Some((ch, msg, off, 1)));
                            }
                            1 if after.is_some() => self.scroll_restore.set(after.map(|m| (ch, m, 0.0, 2))),
                            _ => {
                                log::info!("nav: {ch}: message {msg} not found ({} loaded, more {})", cm.list.len(), cm.has_more);
                                self.scroll_restore.set(None);
                            }
                        }
                    }
                } else if !jump_pending && jump.is_none() && cm.loaded && cm.from_cache.is_none() {
                    // Remember where you are in this chat for coming back to it
                    // this session; at the bottom, or on the way down to it,
                    // there's nothing to keep.
                    let down = at_bottom || ui.data(|d| d.get_temp::<f64>(sent)).is_some();
                    let now = new_anchor.filter(|_| !down).map(|(id, y)| (id, viewport.top() - y));
                    let mut marks = self.scroll_marks.borrow_mut();
                    let was = marks.get(&ch).copied();
                    let moved = match (was, now) {
                        (Some((m1, o1)), Some((m2, o2))) => m1 != m2 || (o1 - o2).abs() > 1.0,
                        (None, None) => false,
                        _ => true,
                    };
                    if moved {
                        match now {
                            Some((m, o)) => {
                                marks.insert(ch, (m, o));
                            }
                            None => {
                                marks.remove(&ch);
                            }
                        }
                    }
                }
                if shift.abs() > 0.5 && !at_bottom && !jump_pending && restoring.is_none() {
                    keep_place = shift;
                }
                if let Some(a) = jump_anchor.or(new_anchor) {
                    ui.data_mut(|d| d.insert_temp(anchor_id, a));
                }
                // Scrolled up to (or past) the NEW line, or reading with all you
                // missed in view: the bar has done its job.
                if line_at.is_some_and(|y| y >= viewport.top() + 34.0) && (!at_bottom || self.reading(ch)) && new_since.is_some_and(|n| n.bar) {
                    bar_done = true;
                    actions.push(UiAction::HideNewBar(ch));
                }
                // (Not there to jump to, hidden by a filter: the chat follows
                // its bottom again.)
                if jump.is_some_and(|(_, at, done)| done && now - at >= 2.0) || (jump_pending && !jumped && cm.loaded) {
                    ui.data_mut(|d| d.remove::<(Id, f64, bool)>(jump_id(ch)));
                } else if jumped {
                    // Scroll once: later frames only fade the highlight.
                    if let Some((id, _, _)) = jump {
                        ui.data_mut(|d| d.insert_temp(jump_id(ch), (id, now, true)));
                    }
                }
                let content_h = ui.cursor().top() - content_top + 8.0;
                #[cfg(any(debug_assertions, feature = "dev-hooks"))]
                crate::dev_watch::size(format!("the whole chat of {ch}"), content_h);
                let before = ui.data(|d| d.get_temp::<f32>(fill_id));
                ui.data_mut(|d| d.insert_temp(fill_id, content_h));
                // The chat's height changed (first open, the live messages replacing the
                // saved copy, a new message) while it shows its bottom: egui only moves
                // the scroll position after this frame, so the frame would be drawn at
                // the old position and the chat would visibly jump. Lay it out again
                // instead of showing that frame.
                let at_bottom = before.is_none_or(|h| viewport.bottom() >= h + fill - 12.0);
                if at_bottom && before.is_none_or(|h| (h - content_h).abs() > 0.5) {
                    ui.ctx().request_discard("chat height changed");
                }
                if watching {
                    actions.push(UiAction::VisibleText(ch, visible));
                }
                let edit_box = editing.as_ref().filter(|e| e.channel == ch).and_then(|e| e.rect);
                super::selection::finish(ui, ch.0, list_rect, edit_box, &listed);
            });
        self.blur_pictures(None);
        let scrolls = scroll.content_size.y > scroll.inner_rect.height() + 0.5;
        ui.data_mut(|d| d.insert_temp(scrolls_id, scrolls));
        // Rows above what you're reading changed height (older messages
        // added, a picture loaded): move the scroll position by as much, now,
        // and lay the frame out again so it's never drawn shifted. (Asking
        // egui to scroll instead only took effect a frame later, and a wheel
        // scroll in progress cancelled it: the chat leapt up by a page.)
        if keep_place != 0.0 {
            let mut state = scroll.state;
            state.offset.y = (state.offset.y + keep_place).max(0.0);
            state.store(ui.ctx(), scroll.id);
            ui.ctx().request_discard("kept the chat in place");
        }

        if let Some(n) = new_since.filter(|n| n.bar && !bar_done) {
            let count = cm.list.iter().filter(|m| n.missed(m, me) && !hidden(m)).count();
            // More missed than is loaded: "50+ new messages".
            let more = cm.has_more && cm.list.first().is_some_and(|m| m.id > n.last_read);
            let since = first_new.filter(|_| !more).unwrap_or(n.last_read);
            if count > 0 {
                self.new_messages_bar(ui, list_rect, ch, since.timestamp_ms(), count, more, actions);
            }
        }
        let far = scroll.state.offset.y > 1.5 * scroll.inner_rect.height() || cm.has_more;
        let on_the_way = to_top.is_some() || self.pending_jump.is_some_and(|(c, ..)| c == ch);
        self.top_arrow(ui, list_rect, ch, cm.loaded && far && !on_the_way, scrolled, actions);
        // Discord keeps a window of messages loaded and lets go of the newest
        // once you've scrolled up past two 50-message pages; from then on it
        // offers the way back down. (Not while already on the way.)
        let going_down = ui.data(|d| d.get_temp::<f64>(egui::Id::new(("sent_to_bottom", ch.0)))).is_some();
        // And while something you sent is below the view (`show_sent`), until you're there.
        let sent_id = egui::Id::new(("sent_below", ch.0));
        let sent = ui.data(|d| d.get_temp::<bool>(sent_id)).is_some();
        if sent && (going_down || !cm.newer && ui.data(|d| d.get_temp::<bool>(egui::Id::new(("chat_at_bottom", ch.0)))) != Some(false)) {
            ui.data_mut(|d| d.remove::<bool>(sent_id));
        }
        // Older messages that wait for their turn say when they come (those
        // further up than the view are fetched ahead of it, and say nothing).
        let jumping = self.pending_jump.is_some_and(|(c, ..)| c == ch);
        let wait = discord::ratelimit::history_wait(ch).filter(|(left, whole)| (jumping || stand_ins) && cm.loading() && *whole >= std::time::Duration::from_secs(1) && !left.is_zero());
        if let Some((left, _)) = wait {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(left.subsec_millis() as u64 + 10));
            let seconds = left.as_secs() + 1;
            let why = crate::i18n::tr("RustCord leaves a moment between its requests for old messages, so that Discord doesn't take you for a bot.");
            if jumping {
                let says = crate::i18n::trf("That message is far up. It opens in {seconds} s.", &[("seconds", &seconds)]);
                if self.chat_bar(ui, list_rect, ch, &says, Some("Cancel"), Some(why)) {
                    actions.push(UiAction::StopJump(ch));
                }
            } else {
                self.chat_bar(ui, list_rect, ch, &crate::i18n::trf("More messages in {seconds} s.", &[("seconds", &seconds)]), None, Some(why));
            }
        // The checked messages go one at a time: how far that is, and its end.
        } else if let Some((done, all)) = self.picked.progress(ch) {
            let says = crate::i18n::trf("Deleting messages: {done} of {all}", &[("done", &done), ("all", &all)]);
            if self.chat_bar(ui, list_rect, ch, &says, Some("Stop"), None) {
                actions.push(UiAction::StopDeleting);
            }
        // (Always for history a jump loaded: the newest messages aren't below it.)
        } else if (below > 100 || cm.newer || sent) && !going_down {
            let says = if sent { "New messages below" } else { "You're Viewing Older Messages" };
            if self.chat_bar(ui, list_rect, ch, crate::i18n::tr(says), Some("Jump To Present"), None) {
                actions.push(UiAction::JumpToPresent(ch));
            }
        }
    }

    /// The arrow to a chat's very first message, in its top right corner. (Not
    /// in Discord.) It shows as you scroll `far` below that, and goes a moment
    /// after; the buttons over a message up there make room for it.
    fn top_arrow(&self, ui: &Ui, area: Rect, ch: Id, far: bool, scrolled: bool, actions: &mut Vec<UiAction>) {
        let (t, ctx, id) = (&self.theme, ui.ctx(), top_arrow_id(ch));
        let (since_id, over_id) = (id.with("since"), id.with("over"));
        let now = ui.input(|i| i.time);
        if scrolled {
            ctx.data_mut(|d| d.insert_temp(since_id, now));
        }
        let stays = ctx.data(|d| d.get_temp::<f64>(since_id)).map_or(0.0, |since| since + TOP_ARROW_STAYS - now);
        let over = ctx.data(|d| d.get_temp::<bool>(over_id)).is_some();
        let shown = far && (stays > 0.0 || over);
        if shown && stays > 0.0 {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(stays));
        }
        let seen = super::motion::follow(ctx, id.with("seen"), shown, 0.15);
        if seen <= 0.0 {
            ctx.data_mut(|d| {
                d.remove::<Rect>(id);
                d.remove::<bool>(over_id);
            });
            return;
        }
        // 12 px from the scroll bar and the top, or from the bar over new messages.
        let bar = if self.new_since.is_some_and(|n| n.channel == ch && n.bar) { 34.0 } else { 0.0 };
        let rect = Rect::from_min_size(pos2(area.right() - 28.0 - TOP_ARROW, area.top() + 12.0 + bar), vec2(TOP_ARROW, TOP_ARROW));
        ctx.data_mut(|d| d.insert_temp(id, rect));
        let resp = egui::Area::new(id.with("area"))
            .order(Order::Middle)
            .fixed_pos(rect.min)
            .interactable(shown)
            .show(ctx, |ui| {
                ui.set_opacity(seen);
                let (r, resp) = ui.allocate_exact_size(rect.size(), Sense::click());
                super::a11y(&resp, egui::WidgetType::Button, crate::i18n::tr("Jump to Top"));
                let r = r.translate(vec2(0.0, if resp.is_pointer_button_down_on() { 1.0 } else { 0.0 }));
                // (As the bar at the bottom that takes you back down.)
                let p = ui.painter();
                p.add(egui::epaint::Shadow { offset: vec2(0.0, 4.0), blur: 8.0, spread: 0.0, color: Color32::from_black_alpha(41) }.as_shape(r, 12.0));
                p.rect(r, 12.0, super::profile::surface_highest(t), Stroke::new(1.0_f32, super::modal_border(t)));
                if resp.hovered() {
                    p.rect_filled(r, 12.0, t.controls.hover);
                }
                let ink = if resp.hovered() { t.interactive_hover } else { t.interactive_normal };
                super::sidebar::paint_icon_turned(p, r.center(), icon::ARROW_RIGHT, 1.0, 3.0, ink);
                resp.on_hover_cursor(CursorIcon::PointingHand)
            })
            .inner;
        let clicked = resp.clicked();
        ctx.data_mut(|d| {
            if resp.contains_pointer() && !clicked {
                d.insert_temp(over_id, true);
            } else {
                d.remove::<bool>(over_id);
            }
            if clicked {
                d.remove::<f64>(since_id);
            }
        });
        if clicked {
            actions.push(UiAction::JumpToTop(ch));
        } else if shown {
            resp.on_hover_text(crate::i18n::tr("Jump to Top"));
        }
    }

    /// Discord's "You're Viewing Older Messages" bar floating over the bottom
    /// of the chat: what it `says`, and its `button` (the whole bar is one);
    /// `why` shows on pointing at it. Returns true when clicked.
    fn chat_bar(&self, ui: &Ui, area: Rect, ch: Id, says: &str, button: Option<&'static str>, why: Option<&str>) -> bool {
        let t = &self.theme;
        let label = ui.painter().layout_no_wrap(button.map(crate::i18n::tr).unwrap_or_default().into(), crate::style::medium(14.0), Color32::WHITE);
        // A primary "sm" button: 32 tall, 12 px in from its 1 px border, 60 wide at least.
        let button = if button.is_some() { vec2((label.size().x + 26.0).max(60.0).round(), 32.0) } else { vec2(0.0, 32.0) };
        // 1 px border, 12 px padding, 8 above and below; the text has 4 px
        // before it and 12 after (cut short with … when the chat is narrow).
        // At least 284 wide. (Without a button: the text in the middle.)
        let (around, least) = if button.x > 0.0 { (1.0 + 12.0 + 4.0 + 12.0 + button.x + 12.0 + 1.0, 284.0) } else { (2.0 * (1.0 + 12.0 + 4.0), 0.0) };
        let most = (area.width() - 16.0).max(around);
        let lay_out = |text: String| {
            let mut job = egui::text::LayoutJob::single_section(text, egui::TextFormat { font_id: crate::style::medium(14.0), color: t.text_normal, ..Default::default() });
            job.wrap = egui::text::TextWrapping { max_width: most - around, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
            ui.fonts(|f| f.layout_job(job))
        };
        // (As wide as with zeros for its digits: a bar that counts keeps its size.)
        let room = lay_out(says.chars().map(|c| if c.is_ascii_digit() { '0' } else { c }).collect()).size().x;
        let text = lay_out(says.to_owned());
        let size = vec2((around + room).max(least).min(most).round(), 1.0 + 8.0 + button.y + 8.0 + 1.0);
        // 28 px above the chat's bottom, plus an 8 px margin (7 while pressed).
        let bottom = area.bottom() - 36.0;
        let rect = Rect::from_min_size(pos2((area.center().x - size.x / 2.0).round(), bottom - size.y), size);
        egui::Area::new(egui::Id::new(("jump_to_present", ch.0))).order(Order::Middle).fixed_pos(rect.min).show(ui.ctx(), |ui| {
            let (r, mut resp) = ui.allocate_exact_size(size, if button.x > 0.0 { Sense::click() } else { Sense::hover() });
            if let Some(why) = why {
                resp = resp.on_hover_text(why);
            }
            if button.x > 0.0 {
                resp = resp.on_hover_cursor(CursorIcon::PointingHand);
            }
            let r = r.translate(vec2(0.0, if resp.is_pointer_button_down_on() { 1.0 } else { 0.0 }));
            let b = Rect::from_min_size(pos2(r.right() - 13.0 - button.x, r.top() + 9.0), button);
            let p = ui.painter();
            // --shadow-medium, --radius-lg corners, --border-normal.
            p.add(egui::epaint::Shadow { offset: vec2(0.0, 4.0), blur: 8.0, spread: 0.0, color: Color32::from_black_alpha(41) }.as_shape(r, 16.0));
            p.rect(r, 16.0, super::profile::surface_highest(t), Stroke::new(1.0_f32, super::modal_border(t)));
            let [rest, hover, pressed] = t.accent_fills();
            let fill = if resp.is_pointer_button_down_on() {
                pressed
            } else if eframe::pointer_over(ui, b) {
                hover
            } else {
                rest
            };
            if button.x > 0.0 {
                p.rect_filled(b, 8.0, fill);
                p.galley(b.center() - label.size() / 2.0, label, Color32::WHITE);
            }
            let left = if button.x > 0.0 { r.left() + 17.0 } else { (r.center().x - room / 2.0).round() };
            p.galley(pos2(left, r.center().y - text.size().y / 2.0), text, t.text_normal);
            resp.clicked()
        })
        .inner
    }

    /// Discord's day divider: a hairline 24 px under the last message with the
    /// date on it. Over the first message you missed it's red, with NEW.
    fn divider(&self, ui: &mut Ui, label: &str, unread: bool) {
        let t = &self.theme;
        let (whole, _) = ui.allocate_exact_size(vec2(ui.available_width(), DATE_LINE), Sense::hover());
        let (left, right, y) = (whole.left() + 16.0, whole.right() - 14.0, whole.top() + DATE_LINE_AT);
        let (text, line) = if unread { (NEW_RED, NEW_RED) } else { (t.text_muted, t.bg_hover) };
        let galley = ui.painter().layout_no_wrap(label.to_string(), bold_font(12.0), text);
        let (w, c) = (galley.size().x, (left + right) / 2.0);
        // 1 px rows (crisp), with the label's 4 px of padding around it.
        ui.painter().rect_filled(Rect::from_x_y_ranges(left..=(c - w / 2.0 - 4.0), y..=y + 1.0), 0.0, line);
        ui.painter().rect_filled(Rect::from_x_y_ranges((c + w / 2.0 + 4.0)..=right, y..=y + 1.0), 0.0, line);
        ui.painter().galley(pos2(c - w / 2.0, y + 0.5 - galley.size().y / 2.0), galley, text);
        if unread {
            new_pill(ui.painter(), right, y);
        }
    }

    /// Discord's blue bar over the top of the chat: "N new messages since
    /// TIME" (click to jump up to them) and "Mark As Read".
    #[allow(clippy::too_many_arguments)]
    fn new_messages_bar(&self, ui: &mut Ui, area: Rect, ch: Id, since_ms: u64, count: usize, more: bool, actions: &mut Vec<UiAction>) {
        let Some(since) = chrono::DateTime::from_timestamp_millis(since_ms as i64).map(|d| d.with_timezone(&chrono::Local)) else {
            return;
        };
        // Discord's sentences: "since 5:51 PM", and "on December 5, 2026"
        // when that isn't today.
        let unix = since.timestamp();
        let time = crate::dates::cached(unix, Shown::Format(Format::ClockTime));
        let text = if since.date_naive() == chrono::Local::now().date_naive() {
            match (more, count) {
                (true, _) => crate::i18n::trf("{count}+ new messages since {time}", &[("count", &count), ("time", &time)]),
                (false, 1) => crate::i18n::trf("1 new message since {time}", &[("time", &time)]),
                _ => crate::i18n::trf("{count} new messages since {time}", &[("count", &count), ("time", &time)]),
            }
        } else {
            let date = crate::dates::cached(unix, Shown::Format(Format::LongDate));
            let values: [(&str, &dyn std::fmt::Display); 3] = [("count", &count), ("time", &time), ("date", &date)];
            match (more, count) {
                (true, _) => crate::i18n::trf("{count}+ new messages since {time} on {date}", &values),
                (false, 1) => crate::i18n::trf("1 new message since {time} on {date}", &values[1..]),
                _ => crate::i18n::trf("{count} new messages since {time} on {date}", &values),
            }
        };
        // 8 px in from the left, 16 from the right (the scrollbar), 32 tall
        // plus a 1 px border, flush with the top.
        let rect = Rect::from_min_max(pos2(area.left() + 8.0, area.top()), pos2(area.right() - 16.0, area.top() + 34.0));
        egui::Area::new(egui::Id::new(("new_messages_bar", ch.0)))
            .order(Order::Middle)
            .fixed_pos(rect.min)
            .show(ui.ctx(), |ui| {
                let (r, _) = ui.allocate_exact_size(rect.size(), Sense::hover());
                let rounding = Rounding { nw: 0.0, ne: 0.0, sw: 8.0, se: 8.0 };
                let label = ui.painter().layout_no_wrap(
                    crate::i18n::tr("Mark As Read").into(),
                    bold_font(13.33),
                    Color32::WHITE,
                );
                // "Mark As Read" + Discord's chat-check icon on the right
                // (padding 4/8, 8 px gap, 16 px icon), 16 px from the edge.
                let alt_w = 8.0 + label.size().x + 8.0 + 16.0 + 8.0;
                let alt = Rect::from_center_size(pos2(r.right() - 17.0 - alt_w / 2.0, r.center().y), vec2(alt_w, 26.0));
                let alt_resp = ui.interact(alt, ui.id().with("mark_read"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
                let main = Rect::from_min_max(pos2(r.left() + 17.0, r.top() + 1.0), pos2(alt.left(), r.bottom() - 1.0));
                let main_resp = ui.interact(main, ui.id().with("jump"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
                let pressed = main_resp.is_pointer_button_down_on() || alt_resp.is_pointer_button_down_on();
                let dy = if pressed { 1.0 } else { 0.0 };
                let p = ui.painter();
                if !pressed {
                    // --elevation-low: a soft edge under the bar.
                    p.rect_filled(r.translate(vec2(0.0, 2.0)), rounding, Color32::from_black_alpha(10));
                    p.rect_filled(r.translate(vec2(0.0, 1.0)), rounding, Color32::from_black_alpha(51));
                }
                p.rect_filled(r, rounding, self.theme.accent);
                p.rect_stroke(r.shrink(0.5), rounding, Stroke::new(1.0_f32, crate::style::rgba(151, 151, 159, 31)));
                if alt_resp.hovered() {
                    p.rect_filled(alt.translate(vec2(0.0, dy)), 8.0, crate::style::rgba(151, 151, 159, 41));
                }
                let label_h = label.size().y;
                p.galley(pos2(alt.left() + 8.0, alt.center().y - label_h / 2.0 + dy), label, Color32::WHITE);
                let icon = Rect::from_min_size(pos2(alt.right() - 24.0, alt.center().y - 9.0 + dy), vec2(16.0, 16.0));
                egui::Image::new(egui::ImageSource::Bytes {
                    uri: "bytes://chat-check.svg".into(),
                    bytes: egui::load::Bytes::Static(CHAT_CHECK_SVG.as_bytes()),
                })
                .paint_at(ui, icon);
                // The count, cut short with … when the chat is narrow.
                let mut job = egui::text::LayoutJob::single_section(
                    text,
                    egui::TextFormat { font_id: crate::style::medium(13.33), color: Color32::WHITE, ..Default::default() },
                );
                job.wrap = egui::text::TextWrapping { max_width: (main.width() - 12.0).max(0.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
                let galley = ui.fonts(|f| f.layout_job(job));
                ui.painter().galley(pos2(main.left() + 4.0, r.center().y - galley.size().y / 2.0 + dy), galley, Color32::WHITE);
                if main_resp.clicked() {
                    actions.push(UiAction::JumpToNew(ch));
                }
                if alt_resp.clicked() {
                    actions.push(UiAction::MarkRead(ch));
                }
            });
    }

    /// Discord's action bar on the hovered message (its MessageHoverBar).
    /// Holding Shift expands it, as in Discord: Copy Message ID (Developer
    /// Mode), Copy Link, Mark Unread, Bookmark, Pin and Create Thread come in
    /// front, the frequent reactions go, and where you may delete the message
    /// a red Delete takes the place of "More". Shift + click on Delete or Pin
    /// skips the question, and on Reply leaves the ping off. True when one of
    /// its buttons took this frame's right-click from the message.
    fn hover_toolbar_ui(&self, ui: &mut Ui, m: &Message, rect: Rect, me: Option<Id>, actions: &mut Vec<UiAction>) -> bool {
        enum Tool<'a> {
            Plugin(usize, &'a rencord::MessageAction),
            CopyId,
            CopyLink,
            MarkUnread,
            Bookmark(bool),
            Pin(bool),
            Thread,
            React(&'a QuickReaction),
            Separator,
            AddReaction,
            Reply,
            Edit,
            Forward,
            ViewThread,
            Delete,
            More,
        }
        const HAS_THREAD: u64 = 1 << 5;
        // (Discord has none on what only you can see.)
        if m.is_ephemeral() && !m.meta.failed {
            return false;
        }
        let mut took_right_click = false;
        let t = &self.theme;
        let (ch, id) = (m.channel_id, m.id);
        let live = m.is_live();
        let mine = Some(m.author.id) == me && !m.meta.fake;
        let can_edit = live && mine && editable(m);
        let can_reply = self.can_reply(ch);
        let can_delete = self.can_delete(m);
        // Not with the keyboard in charge, nor while this message's emoji
        // picker or menu is open (Discord's isExpanded).
        let all_buttons = self.rencord.enabled(rencord::plugins::show_all_message_buttons::ID).is_some();
        let expanded = (ui.input(|i| i.modifiers.shift) || all_buttons)
            && !self.msg_focus.keyboard
            && !self.context_menu.is_some_and(|c| c.msg == id)
            && !self.emoji_picker.as_ref().is_some_and(|p| matches!(p.target, PickerTarget::React { msg, .. } if msg == id));
        let quick = self.quick_reactions(ch, QuickPlace::HoverBar);
        // Plugins' buttons (Vencord's message popover buttons) come first.
        let plugin_buttons: Vec<(usize, rencord::MessageAction)> = if live { self.rencord.message_actions(m).into_iter().filter(|(_, a)| a.hover_bar.is_some() && (a.hover_bar != Some(rencord::ActionIcon::Mention) || self.store.channels.get(&ch).is_some_and(|c| self.store.can_send(c)))).collect() } else { Vec::new() };
        let mut tools: Vec<Tool> = plugin_buttons.iter().map(|(plugin, action)| Tool::Plugin(*plugin, action)).collect();
        if live {
            if expanded {
                if self.developer_mode() {
                    tools.push(Tool::CopyId);
                }
                tools.push(Tool::CopyLink);
                tools.push(Tool::MarkUnread);
                if self.saved.loaded && self.saved.get(ch, id).is_none_or(|s| s.due_at.is_none()) {
                    tools.push(Tool::Bookmark(self.saved.is_bookmarked(id)));
                }
                if self.can_pin(ch) {
                    tools.push(Tool::Pin(m.pinned));
                }
                if self.can_create_thread(m) {
                    tools.push(Tool::Thread);
                }
                // Your own message's Reply moves up here (Edit has its place).
                if can_edit && can_reply {
                    tools.push(Tool::Reply);
                }
            }
            if self.can_add_reactions(ch) {
                if !expanded {
                    tools.extend(quick.iter().map(Tool::React));
                    tools.push(Tool::Separator);
                }
                tools.push(Tool::AddReaction);
            }
            if can_edit {
                tools.push(Tool::Edit);
            } else if can_reply {
                tools.push(Tool::Reply);
            }
            tools.push(Tool::Forward);
            if m.flags & HAS_THREAD != 0 && !self.can_create_thread(m) {
                tools.push(Tool::ViewThread);
            }
        }
        if expanded && can_delete {
            tools.push(Tool::Delete);
            if all_buttons { tools.push(Tool::More); }
        } else {
            tools.push(Tool::More);
        }

        // Discord's hover bar: 28 px buttons (a 20 px icon, 2 px padding) in
        // a 2 px padded, 1 px bordered popover 25 px above the message.
        const CELL: f32 = 28.0;
        const INSET: f32 = 3.0;
        // Discord's separator: 1 × 24 px with 4 px either side.
        const SEPARATOR: f32 = 9.0;
        let clip = ui.clip_rect();
        let bar_width = |tools: &[Tool]| tools.iter().map(|tool| if matches!(tool, Tool::Separator) { SEPARATOR } else { CELL }).sum::<f32>() + 2.0 * INSET;
        // Too wide for the list (a narrow window, Shift's extra buttons):
        // the first buttons go (More, last, still has them all).
        while tools.len() > 1 && bar_width(&tools) > clip.width() - 4.0 {
            tools.remove(0);
            while tools.len() > 1 && matches!(tools[0], Tool::Separator) {
                tools.remove(0);
            }
        }
        let widths: Vec<f32> = tools.iter().map(|tool| if matches!(tool, Tool::Separator) { SEPARATOR } else { CELL }).collect();
        let width = bar_width(&tools);
        // Inside the list, also for a row cut off at its bottom.
        let top = (rect.top() - 25.0).min(clip.bottom() - CELL - 2.0 * INSET - 2.0).max(clip.top() + 2.0);
        // From the visible edge of the list: a row can reach past it (under
        // the scrollbar, or wider than a narrow window), which cut the bar's
        // last buttons off.
        let right = rect.right().min(clip.right());
        let at = |right: f32| Rect::from_min_size(pos2((right - 16.0 - width).max(clip.left()), top), vec2(width, CELL + 2.0 * INSET));
        // (Beside the arrow to the chat's top, where that is in its place.)
        let bar = match ui.data(|d| d.get_temp::<Rect>(top_arrow_id(ch))) {
            Some(arrow) if arrow.expand(4.0).intersects(at(right)) => at(arrow.left() + 8.0),
            _ => at(right),
        };
        self.hover_toolbar.set(Some((id, bar)));

        // --shadow-low and --border-muted, --shadow-medium and
        // --border-subtle while the pointer is on it.
        let over = eframe::pointer_over(ui, bar);
        let (offset, blur, alpha) = if over { (4.0, 8.0, 41) } else { (1.0, 4.0, 36) };
        let shadow = egui::epaint::Shadow { offset: vec2(0.0, offset), blur, spread: 0.0, color: Color32::from_black_alpha(alpha) };
        ui.painter().add(shadow.as_shape(bar, 8.0));
        let edge = if over { t.border_subtle } else { t.border_subtle.gamma_multiply(0.32) };
        ui.painter().rect(bar.shrink(0.5), 8.0, t.surface_high, Stroke::new(1.0_f32, edge));

        let mut x = bar.left() + INSET;
        for (tool, w) in tools.iter().zip(widths) {
            let cell = Rect::from_min_size(pos2(x, bar.top() + INSET), vec2(w, CELL));
            x += w;
            if matches!(tool, Tool::Separator) {
                let line = Rect::from_center_size(cell.center(), vec2(1.0, CELL - 4.0));
                ui.painter().rect_filled(line, 0.5, t.border_subtle);
                continue;
            }
            // Ids by what the button is, not where: the bar changes as Shift
            // goes up and down, and a press begun on one button mustn't end
            // as a click on another.
            let key = match tool {
                Tool::React(q) => egui::Id::new(("message_toolbar", id.0, "react", q.emoji.id, &q.name)),
                Tool::Plugin(plugin, action) => egui::Id::new(("message_toolbar", id.0, "plugin", *plugin, action.id)),
                Tool::CopyId => egui::Id::new(("message_toolbar", id.0, "copy-id")),
                Tool::CopyLink => egui::Id::new(("message_toolbar", id.0, "copy-link")),
                Tool::MarkUnread => egui::Id::new(("message_toolbar", id.0, "mark-unread")),
                Tool::Bookmark(_) => egui::Id::new(("message_toolbar", id.0, "bookmark")),
                Tool::Pin(_) => egui::Id::new(("message_toolbar", id.0, "pin")),
                Tool::Thread => egui::Id::new(("message_toolbar", id.0, "thread")),
                Tool::AddReaction => egui::Id::new(("message_toolbar", id.0, "add-reaction")),
                Tool::Reply => egui::Id::new(("message_toolbar", id.0, "reply")),
                Tool::Edit => egui::Id::new(("message_toolbar", id.0, "edit")),
                Tool::Forward => egui::Id::new(("message_toolbar", id.0, "forward")),
                Tool::ViewThread => egui::Id::new(("message_toolbar", id.0, "view-thread")),
                Tool::Delete => egui::Id::new(("message_toolbar", id.0, "delete")),
                Tool::More | Tool::Separator => egui::Id::new(("message_toolbar", id.0, "more")),
            };
            let r = ui.interact(cell, key, Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            if r.is_pointer_button_down_on() {
                ui.painter().rect_filled(cell, 6.0, t.controls.active);
            } else if r.hovered() {
                ui.painter().rect_filled(cell, 6.0, t.bg_hover);
            }
            // The icon grows to 110 % under the pointer, back to 100 % pressed.
            let grow = ui.ctx().animate_bool_with_time_and_easing(key.with("grow"), r.hovered() && !r.is_pointer_button_down_on(), 0.4, egui::emath::easing::cubic_out);
            let size = 20.0 + 2.0 * grow;
            let glyph = |g: &str| {
                let c = if r.hovered() { t.interactive_hover } else { t.interactive_normal };
                ui.painter().text(cell.center(), Align2::CENTER_CENTER, g, icon_font(size), c);
            };
            let (tip, action) = match tool {
                Tool::Plugin(plugin, action) => {
                    glyph(plugin_icon(action.hover_bar));
                    (action.label.as_str(), UiAction::RunPlugin { channel: ch, msg: id, plugin: *plugin, action: action.id })
                }
                Tool::React(q) => {
                    egui::Image::new(q.picture()).paint_at(ui, Rect::from_center_size(cell.center(), vec2(size, size)));
                    // (A click takes your reaction back, if you gave it.)
                    let given = m.reactions.iter().any(|r| r.me && r.emoji.same(&q.emoji));
                    let r = r.on_hover_ui(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.label(RichText::new(format!(":{}:", q.name)).font(crate::style::medium(14.0)).color(t.header_primary));
                        ui.label(RichText::new(crate::i18n::tr(if given { "Click to remove" } else { "Click to react" })).size(12.0).color(t.text_normal));
                    });
                    if r.clicked() {
                        actions.push(UiAction::React { channel: ch, msg: id, emoji: q.emoji.clone(), burst: false, location: crate::backend::react_from::HOVER_BAR });
                    }
                    continue;
                }
                Tool::CopyId => {
                    glyph(icon::ID);
                    ("Copy Message ID", UiAction::CopyMessageId { channel: ch, msg: id })
                }
                Tool::CopyLink => {
                    glyph(icon::LINK);
                    ("Copy Link", UiAction::CopyMessageLink { channel: ch, msg: id })
                }
                Tool::MarkUnread => {
                    glyph(icon::UNREAD);
                    ("Mark Unread", UiAction::MarkUnreadFrom { channel: ch, msg: id })
                }
                Tool::Bookmark(saved) => {
                    glyph(if *saved { icon::BOOKMARKED } else { icon::BOOKMARK });
                    (if *saved { "Remove Bookmark" } else { "Bookmark Message" }, UiAction::Bookmark { channel: ch, msg: id, save: !*saved })
                }
                Tool::Pin(pinned) => {
                    glyph(if *pinned { icon::UNPIN } else { icon::PIN });
                    (if *pinned { "Unpin Message" } else { "Pin Message" }, UiAction::Pin { channel: ch, msg: id })
                }
                Tool::Thread => {
                    glyph(icon::THREAD);
                    ("Create Thread", UiAction::CreateThread { channel: ch, msg: id })
                }
                Tool::Separator => continue,
                Tool::AddReaction => {
                    glyph(icon::EMOJI);
                    ("Add Reaction", UiAction::OpenPicker { channel: ch, msg: id, pos: cell.left_bottom() + vec2(-360.0, 4.0) })
                }
                Tool::Reply => {
                    glyph(icon::REPLY);
                    ("Reply", UiAction::Reply { channel: ch, msg: id })
                }
                Tool::Edit => {
                    glyph(icon::EDIT);
                    ("Edit", UiAction::StartEdit { channel: ch, msg: id })
                }
                Tool::Forward => {
                    glyph(icon::FORWARD);
                    ("Forward", UiAction::Forward { channel: ch, msg: id })
                }
                Tool::ViewThread => {
                    glyph(icon::THREAD);
                    ("View Thread", UiAction::OpenThread(id))
                }
                Tool::Delete => {
                    // --control-critical-secondary-text, the same hovered.
                    ui.painter().text(cell.center(), Align2::CENTER_CENTER, icon::DELETE, icon_font(size), t.controls.critical_text);
                    ("Delete", UiAction::Delete { channel: ch, msg: id })
                }
                Tool::More => {
                    glyph(icon::MORE);
                    ("More", UiAction::OpenContext { channel: ch, msg: id, pos: cell.left_bottom() + vec2(-200.0, 4.0) })
                }
            };
            // (ViewRaw's right-click, as Vencord's: the text alone.)
            let raw = matches!(tool, Tool::Plugin(_, a) if a.hover_bar == Some(rencord::ActionIcon::Raw));
            let r = r.on_hover_ui(|ui| {
                ui.label(crate::i18n::tr(tip));
                if raw {
                    ui.label(RichText::new(crate::i18n::tr("Right-click to copy its text")).size(12.0).color(t.text_muted));
                }
            });
            if raw && r.secondary_clicked() {
                ui.ctx().copy_text(m.text_to_copy().unwrap_or_default());
                took_right_click = true;
            }
            if r.clicked() {
                actions.push(action);
            }
        }
        took_right_click
    }

    /// The Translate plugin under a message. In the text's place (`below`
    /// off), a note: the translate icon, what it was translated from, and
    /// "Show original". Under it (Vencord's accessory), the translation in
    /// muted text, then that note with "Dismiss". While it's on its way,
    /// how far it's got.
    fn translation_ui(&self, ui: &mut Ui, m: &Message, state: &crate::translate::State, below: bool, actions: &mut Vec<UiAction>) {
        use crate::translate::State;
        let t = &self.theme;
        let note = |text: &str, color: Color32| RichText::new(text).family(crate::style::markup_family(false, true)).size(text_px()).color(color);
        let language = |tag: &str| crate::i18n::tr(crate::translate::name(tag)).to_string();
        let footer = |ui: &mut Ui, text: String, color: Color32, actions: &mut Vec<UiAction>| {
            let replaced = !below && matches!(state, State::Done { .. });
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                if replaced {
                    ui.label(RichText::new(icon::LANGUAGE).font(icon_font(16.0)).color(color));
                    ui.add_space(4.0);
                }
                ui.label(note(&format!("({text} - "), color));
                let link = crate::i18n::tr(if replaced { "Show original" } else { "Dismiss" });
                let r = ui.add(Label::new(note(link, t.text_link)).sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand);
                if r.hovered() {
                    ui.painter().hline(r.rect.x_range(), r.rect.bottom() - 2.0, Stroke::new(1.0_f32, t.text_link));
                }
                if r.clicked() {
                    actions.push(UiAction::DismissTranslation(m.id));
                }
                ui.label(note(")", color));
            });
        };
        // Vencord's margin-top: 0.5em.
        ui.add_space(4.0);
        match state {
            State::Done { from, .. } if !below => {
                footer(ui, crate::i18n::trf("translated from {language}", &[("language", &language(from))]), t.text_muted, actions);
            }
            State::Done { text, from } => {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.label(RichText::new(icon::LANGUAGE).font(icon_font(16.0)).color(t.text_muted));
                    ui.vertical(|ui| self.render_markdown(ui, m, text, t.text_muted, false, actions));
                });
                footer(ui, crate::i18n::trf("translated from {language}", &[("language", &language(from))]), t.text_muted, actions);
            }
            State::Working | State::Downloading { .. } => {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.add(egui::Spinner::new().size(14.0).color(t.text_muted));
                    let text = match state {
                        State::Downloading { language: l, done, total } => {
                            let mb = |b: &u64| format!("{:.1}", *b as f64 / 1_048_576.0);
                            crate::i18n::trf("Downloading {language} ({done} of {total} MB, once)…", &[("language", &language(l)), ("done", &mb(done)), ("total", &mb(total))])
                        }
                        _ => crate::i18n::tr("Translating…").to_string(),
                    };
                    ui.label(note(&text, t.text_muted));
                });
            }
            State::Same(tag) => footer(ui, crate::i18n::trf("already in {language}", &[("language", &language(tag))]), t.text_muted, actions),
            State::Failed(e) => footer(ui, crate::i18n::trf("couldn't translate it: {e}", &[("e", e)]), t.danger, actions),
        }
    }

    /// Discord's audio attachment card: file row + play/seek/time/mute bar.
    /// An audio file's or voice message's speaker: Discord's icon for the
    /// player's volume (crossed out when muted or at 0, the low speaker
    /// under half), a click mutes this player alone, and hovering shows the
    /// volume slider above it.
    fn media_volume_button(&self, ui: &mut Ui, url: &str, button: Rect, resp: &egui::Response, size: f32, color: Color32, actions: &mut Vec<UiAction>) {
        let v = self.audio.volume(url);
        let glyph = if v.silent() {
            icon::MUTE
        } else if v.level < 0.5 {
            icon::SPEAKER_LOW
        } else {
            icon::SPEAK
        };
        ui.painter().text(button.center(), Align2::CENTER_CENTER, glyph, icon_font(size), color);
        if resp.clicked() {
            actions.push(UiAction::AudioMute(url.to_string()));
        }
        super::a11y(resp, egui::WidgetType::Button, crate::i18n::tr(if v.muted { "Unmute" } else { "Mute" }));
        // Over the messages around it: on a layer of its own.
        // (Ids from where it is drawn: the same file can show in the chat and
        // the search results at once.)
        let id = resp.id.with("media_volume");
        let on = resp.hovered();
        let accent = self.theme.accent;
        let level = if v.muted { 0.0 } else { v.level };
        let area = egui::Area::new(id).order(egui::Order::Foreground).fixed_pos(pos2(button.center().x - 7.0, button.top() - 88.0)).interactable(true).show(ui.ctx(), |ui| {
            let painter = ui.painter().clone();
            super::embeds::media_volume_slider(ui, &painter, id, button, on, level, accent, true)
        });
        if let Some((level, done)) = area.inner {
            actions.push(UiAction::AudioVolume { url: url.to_string(), level, done });
        }
    }

    fn audio_card(&self, ui: &mut Ui, a: &Attachment, actions: &mut Vec<UiAction>) {
        let t = &self.theme;
        let st = self.audio.state(&a.url);
        // Discord's audio card: 432 px wide, 16 px padding, a 24 × 40 icon
        // beside the name and size, then a 32 px control bar (black 40 %).
        Frame::none()
            .fill(if t.layered() { t.bg_hover } else { t.bg_secondary })
            .rounding(8.0)
            .stroke(Stroke::new(1.0_f32, t.border_subtle))
            .inner_margin(16.0)
            .show(ui, |ui| {
                ui.set_width((ui.available_width() - 2.0).min(398.0));
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let (r, _) = ui.allocate_exact_size(vec2(24.0, 40.0), Sense::hover());
                    ui.painter().text(r.center(), Align2::CENTER_CENTER, icon::AUDIO, icon_font(26.0), t.interactive_normal);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.add(egui::Hyperlink::from_label_and_url(RichText::new(&a.filename).size(16.0).color(t.text_link), &a.url)).on_hover_cursor(CursorIcon::PointingHand);
                        ui.label(RichText::new(human_size(a.size)).size(12.0).color(t.text_muted));
                    });
                });
                ui.add_space(4.0);
                let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
                ui.painter().rect_filled(bar, 8.0, Color32::from_black_alpha(102));

                // Play / pause.
                let play = Rect::from_center_size(pos2(bar.left() + 20.0, bar.center().y), vec2(28.0, 28.0));
                let pr = ui.interact(play, ui.id().with(("audio_play", &a.url)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                if st.loading {
                    egui::Spinner::new().size(16.0).paint_at(ui, Rect::from_center_size(play.center(), vec2(16.0, 16.0)));
                } else {
                    let g = if st.playing { icon::PAUSE } else { icon::PLAY };
                    let c = if pr.hovered() { t.header_primary } else { t.interactive_normal };
                    ui.painter().text(play.center(), Align2::CENTER_CENTER, g, icon_font(16.0), c);
                }
                if pr.on_hover_text(if st.playing { crate::i18n::tr("Pause") } else { crate::i18n::tr("Play") }).clicked() {
                    actions.push(UiAction::AudioToggle(a.url.clone()));
                }

                // Time.
                let total = st.duration.map(crate::audio::fmt_time).unwrap_or_else(|| "-:--".into());
                let time = format!("{}/{}", crate::audio::fmt_time(st.position), total);
                let galley = ui.painter().layout_no_wrap(time, egui::FontId::monospace(12.0), t.header_primary);
                let tw = galley.size().x;
                ui.painter().galley(pos2(play.right() + 8.0, bar.center().y - galley.size().y / 2.0), galley, t.header_primary);

                // Mute, with Discord's volume slider over it.
                let vol = Rect::from_center_size(pos2(bar.right() - 20.0, bar.center().y), vec2(28.0, 28.0));
                let vr = ui.interact(vol, ui.id().with(("audio_vol", &a.url)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                self.media_volume_button(ui, &a.url, vol, &vr, 16.0, if vr.hovered() { t.header_primary } else { t.interactive_normal }, actions);

                // Seek bar. click or drag, the knob follows the pointer while dragging and the seek happens on release
                let rail = Rect::from_min_max(
                    pos2(play.right() + 18.0 + tw, bar.center().y - 3.0),
                    pos2(vol.left() - 10.0, bar.center().y + 3.0),
                );
                if rail.width() > 20.0 {
                    let sr = ui.interact(rail.expand2(vec2(0.0, 8.0)), ui.id().with(("audio_seek", &a.url)), Sense::click_and_drag());
                    let at = |x: f32| ((x - rail.left()) / rail.width()).clamp(0.0, 1.0);
                    let frac = match st.duration {
                        Some(d) if d.as_secs_f32() > 0.0 => (st.position.as_secs_f32() / d.as_secs_f32()).clamp(0.0, 1.0),
                        _ => 0.0,
                    };
                    let shown = match sr.interact_pointer_pos().filter(|_| sr.dragged()) {
                        Some(p) => at(p.x),
                        None => frac,
                    };
                    ui.painter().rect_filled(rail, 3.0, crate::style::rgba(255, 255, 255, 77));
                    let filled = Rect::from_min_max(rail.min, pos2(rail.left() + rail.width() * shown, rail.max.y));
                    ui.painter().rect_filled(filled, 3.0, t.accent);
                    if sr.hovered() || sr.dragged() {
                        ui.painter().circle_filled(pos2(filled.right(), rail.center().y), 6.0, Color32::WHITE);
                    }
                    if sr.clicked() || sr.drag_stopped() {
                        if let Some(p) = sr.interact_pointer_pos().or_else(|| ui.input(|i| i.pointer.latest_pos())) {
                            actions.push(UiAction::AudioSeek(a.url.clone(), at(p.x)));
                        }
                    }
                    sr.on_hover_cursor(CursorIcon::PointingHand);
                }
            });
    }

    /// Discord's voice message card: the play button, the waveform (press or drag to seek),
    /// the time and mute, in a 48 px pill (12 px padding and gaps). The waveform grows with
    /// the message's length; while the message plays the card turns blurple.
    fn voice_message_card(&self, ui: &mut Ui, a: &Attachment, waveform: &str, secs: f32, actions: &mut Vec<UiAction>) {
        let t = &self.theme;
        let st = self.audio.state(&a.url);
        // Started: playing, or paused partway (an ended track is back at the start).
        let started = st.playing || !st.position.is_zero();
        let length = st.duration.map_or(secs, |d| d.as_secs_f32()).max(0.0);
        let time_font = FontId::proportional(14.0);
        let (digit, colon) = ui.fonts(|f| (f.glyph_width(&time_font, '0'), f.glyph_width(&time_font, ':')));
        // Room for the length's digits, so the time doesn't shift the button beside it.
        let minutes = length.ceil() as u64 / 60;
        let time_w = digit * (minutes.max(1).ilog10() + 3) as f32 + colon;
        let fixed = 52.0 + 12.0 + time_w + 12.0 + 24.0 + 12.0;
        let width = (fixed + waveform_width(length)).min(ui.available_width() - 2.0);
        let (card, _) = ui.allocate_exact_size(vec2(width, 48.0), Sense::hover());
        // Discord's brand shades (--brand-NNN) in this theme's accent.
        let shade = |rgb: u32| t.brand_shade(Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8));
        let lit = ui.ctx().animate_bool_with_time(egui::Id::new(("voice_lit", &a.url)), st.playing, 0.2);
        ui.painter().rect(
            card,
            24.0,
            t.bg_hover.lerp_to_gamma(shade(0x505cdc), lit),
            Stroke::new(1.0_f32, t.border_subtle.lerp_to_gamma(t.accent_alpha(153), lit)),
        );

        // Play / pause: a blurple gradient, white while playing.
        let play = Rect::from_min_size(pos2(card.left() + 8.0, card.center().y - 16.0), vec2(32.0, 32.0));
        let pr = ui.interact(play, ui.id().with(("voice_play", &a.url)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        let pressed = pr.is_pointer_button_down_on();
        let radius = if pressed { 14.0 } else { 16.0 };
        let icon_colour = if st.playing {
            ui.painter().circle_filled(play.center(), radius, if pressed { shade(0x949cf7) } else { Color32::WHITE });
            t.accent
        } else {
            let (top, bottom) = match (t.light, pr.hovered() && !pressed) {
                (false, false) => (shade(0x6571f3), shade(0x4752c4)),
                (false, true) => (shade(0x7984f5), shade(0x6571f3)),
                (true, false) => (shade(0x7984f5), t.accent),
                (true, true) => (shade(0x949cf7), shade(0x7984f5)),
            };
            let dim = |c: Color32| if pressed { c.lerp_to_gamma(Color32::BLACK, 0.2) } else { c };
            gradient_disc(ui.painter(), play.center(), radius, dim(top), dim(bottom));
            if pressed { shade(0x949cf7) } else { Color32::WHITE }
        };
        if st.loading {
            egui::Spinner::new().size(16.0).color(icon_colour).paint_at(ui, Rect::from_center_size(play.center(), vec2(16.0, 16.0)));
        } else {
            let glyph = if st.playing { icon::PAUSE } else { icon::PLAY };
            ui.painter().text(play.center(), Align2::CENTER_CENTER, glyph, icon_font(if pressed { 14.0 } else { 16.0 }), icon_colour);
        }
        if pr.clicked() {
            actions.push(UiAction::AudioToggle(a.url.clone()));
        }

        // Mute.
        let vol = Rect::from_min_size(pos2(card.right() - 36.0, card.center().y - 12.0), vec2(24.0, 24.0));
        let vr = ui.interact(vol, ui.id().with(("voice_vol", &a.url)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        let rest = t.interactive_normal.lerp_to_gamma(shade(0xdee0fc), lit);
        let hover = t.interactive_hover.lerp_to_gamma(Color32::WHITE, lit);
        self.media_volume_button(ui, &a.url, vol, &vr, 18.0, if vr.hovered() { hover } else { rest }, actions);

        // The waveform, with a 32 px tall hit area: press or drag to seek.
        let wave = Rect::from_min_max(pos2(play.right() + 12.0, card.center().y - 16.0), pos2(vol.left() - 24.0 - time_w, card.center().y + 16.0));
        let sr = ui.interact(wave, ui.id().with(("voice_seek", &a.url)), Sense::click_and_drag()).on_hover_cursor(CursorIcon::PointingHand);
        let at = |x: f32| ((x - wave.left()) / wave.width().max(1.0)).clamp(0.0, 1.0);
        let dragging = sr.interact_pointer_pos().filter(|_| sr.dragged()).map(|p| at(p.x));
        let progress = match dragging {
            Some(f) => f,
            None if length > 0.0 => st.position.as_secs_f32() / length,
            None => 0.0,
        };
        let started = started || dragging.is_some();

        // Time: the length, or what is left once it has started (whole seconds, rounded up).
        let left = if started { (length - progress * length).max(0.0) } else { length };
        let time = crate::audio::fmt_time(std::time::Duration::from_secs(left.ceil() as u64));
        let time_colour = t.interactive_normal.lerp_to_gamma(Color32::WHITE, lit);
        ui.painter().text(pos2(wave.right() + 12.0, card.center().y), Align2::LEFT_CENTER, time, time_font, time_colour);

        // Bars: 2 px wide every 6 px, 22 px tall at full loudness. Before it starts every bar
        // is grey; then the played ones are bright and the rest faint (white over pale
        // blurple while playing).
        let count = ((wave.width() + 4.0) / 6.0).floor().max(0.0) as usize;
        let bars = waveform_cached(ui, &a.url, waveform, count);
        let played_bars = (progress * count as f32).round() as usize;
        let (bright, faint) = if st.playing {
            (Color32::WHITE, shade(0x707bf4))
        } else {
            (t.interactive_active, crate::style::overlay(0.08))
        };
        for (i, level) in bars.iter().enumerate() {
            let colour = match (started, i < played_bars) {
                (false, _) => t.interactive_normal,
                (true, true) => bright,
                (true, false) => faint,
            };
            let bar = Rect::from_center_size(pos2(wave.left() + i as f32 * 6.0 + 1.0, wave.center().y), vec2(2.0, 22.0 * level + 2.0));
            ui.painter().rect_filled(bar, 1.0, colour);
        }
        if sr.clicked() || sr.drag_stopped() {
            if let Some(p) = sr.interact_pointer_pos().or_else(|| ui.input(|i| i.pointer.latest_pos())) {
                // Seeking needs the track open; one that isn't starts from there.
                actions.push(if st.duration.is_some() { UiAction::AudioSeek(a.url.clone(), at(p.x)) } else { UiAction::AudioFrom(a.url.clone(), at(p.x)) });
            }
        }
    }

    /// Image attachments (up to 550×350, like Discord), audio players and
    /// file cards. `from`: the message they are in (channel, message);
    /// `mask`: the harms the content filters cover there.
    pub(super) fn attachments_ui(&self, ui: &mut Ui, attachments: &[Attachment], mask: u8, from: (Id, Id), actions: &mut Vec<UiAction>) {
        let t = &self.theme;
        // A click opens the viewer with every picture of the message, as
        // Discord's does (those still under a spoiler or a cover stay out).
        let open = |a: &Attachment| {
            let shown: Vec<&Attachment> = attachments
                .iter()
                .filter(|x| x.is_image() && !(x.filename.starts_with("SPOILER_") && !self.spoiler_shown((x.id, 0))) && !self.attachment_cover(x, mask).hides())
                .collect();
            let index = shown.iter().position(|x| x.id == a.id).unwrap_or(0);
            let items = if shown.is_empty() { vec![attachment_view(a)] } else { shown.into_iter().map(attachment_view).collect() };
            UiAction::ViewMany(crate::features::Viewer { items, index, from: Some(from) })
        };
        // Narrower than Discord's 550 px where the column is (a pin's card).
        let max_w = ui.available_width().clamp(160.0, 550.0);
        self.picture_w.set(self.picture_w.get().max(max_w));
        // Two or more pictures and videos: Discord's mosaic, before the rest.
        let visual: Vec<&Attachment> = attachments.iter().filter(|a| is_visual(a)).collect();
        let mosaic = visual.len() >= 2 && self.rencord.enabled(rencord::plugins::no_mosaic::ID).is_none();
        if mosaic {
            self.mosaic_ui(ui, &visual, mask, max_w, &open, actions);
        }
        for a in attachments.iter().filter(|a| !(mosaic && is_visual(a))) {
            let pictured = a.is_image() || crate::video_player::is_video(&a.filename, a.content_type.as_deref());
            if !pictured && a.filename.starts_with("SPOILER_") && !self.spoiler_shown((a.id, 0)) {
                // Discord draws the file (a text preview, a player, a card) under
                // the spoiler: here it is laid out, never painted, for its size.
                let mut hidden = ui.new_child(egui::UiBuilder::new().max_rect(ui.available_rect_before_wrap()).layout(*ui.layout()).invisible().disabled());
                self.attachment_ui(&mut hidden, a, super::sensitive::Cover::CLEAR, max_w, &open, &mut Vec::new());
                let size = hidden.min_rect().size();
                spoiler_cover(ui, t, a, size, actions);
            } else if pictured && self.revealed.contains(&(a.id, 0)) {
                let r = ui.scope(|ui| self.attachment_ui(ui, a, self.attachment_cover(a, mask), max_w, &open, actions)).response.rect;
                self.spoiler_eye(ui, r, (a.id, 0), !a.is_image(), actions);
            } else {
                self.attachment_ui(ui, a, self.attachment_cover(a, mask), max_w, &open, actions);
            }
        }
    }

    /// One attachment outside the mosaic: a picture, a video, a voice message,
    /// an audio player, a text preview or a file card. `cover`: the content
    /// filters' say on it.
    fn attachment_ui(&self, ui: &mut Ui, a: &Attachment, cover: super::sensitive::Cover, max_w: f32, open: &dyn Fn(&Attachment) -> UiAction, actions: &mut Vec<UiAction>) {
        let t = &self.theme;
        let video = crate::video_player::is_video(&a.filename, a.content_type.as_deref()) && a.width.is_some();
        let proxy = if a.proxy_url.is_empty() { &a.url } else { &a.proxy_url };
        if cover.hides() && (video || a.is_image()) {
            // Discord's cover: nothing of the picture is fetched under it.
            let (w, h) = fit(a.width.unwrap_or(550) as f32, a.height.unwrap_or(350) as f32, max_w, 350.0);
            self.covered_box(ui, vec2(w, h), 8.0, &cover, true, actions);
        } else if cover.shown {
            // Shown with the eye: drawn as ever, the eye over it to cover it again.
            let r = ui.scope(|ui| self.attachment_ui(ui, a, super::sensitive::Cover::CLEAR, max_w, open, actions)).response.rect;
            self.sensitive_eye(ui, r, &cover.on_video(video), actions);
        } else if (video || a.is_image()) && a.filename.starts_with("SPOILER_") && !self.spoiler_shown((a.id, 0)) {
            // Discord blurs it under a "SPOILER" tag until clicked.
            let (w, h) = fit(a.width.unwrap_or(550) as f32, a.height.unwrap_or(350) as f32, max_w, 350.0);
            let (rect, resp) = ui.allocate_exact_size(vec2(w, h), Sense::click());
            ui.painter().rect_filled(rect, 8.0, spoiler_colors(t).0);
            if proxy.contains("discordapp.") {
                egui::Image::new(super::embeds::blurred(proxy)).rounding(8.0).paint_at(ui, rect);
            }
            super::embeds::spoiler_tag(ui, rect, resp.hovered());
            if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                actions.push(UiAction::Reveal(a.id, 0));
            }
        } else if video {
            // Discord's player; the poster is a still from its media proxy.
            let (w, h) = fit(a.width.unwrap_or(550) as f32, a.height.unwrap_or(350) as f32, max_w, 350.0);
            let poster = format!("{proxy}{}format=webp&width={}&height={}", if proxy.contains('?') { '&' } else { '?' }, w as u32, h as u32);
            let rect = self.video_box(ui, &a.url, Some(&poster), vec2(w.max(150.0), h.max(80.0)), 8.0, actions);
            self.video_save_button(ui, rect, &a.url);
        } else if let (Some(waveform), Some(secs)) = (&a.waveform, a.duration_secs) {
            self.voice_message_card(ui, a, waveform, secs, actions);
        } else if crate::audio::is_audio(&a.filename, a.content_type.as_deref()) {
            self.audio_card(ui, a, actions);
        } else if a.is_image() {
            let base = if a.proxy_url.is_empty() { &a.url } else { &a.proxy_url };
            let (url, size) = attachment_picture(a, max_w);
            let r = super::media_image(ui, &url, size, 8.0, a.placeholder.as_deref());
            super::note_media(ui, &r, if base.starts_with("bytes://") { base } else { &a.url }, &a.url);
            // Discord's "ALT" tag: the picture's description on hover.
            super::embeds::paint_alt_badge(ui, r.rect, a.description.as_deref(), ui.id().with(("alt", a.id)));
            if r.clicked() {
                actions.push(open(a));
            }
            self.gif_star(ui, r.rect, r.id, || super::gif_star::StarGif::of_attachment(a), actions);
            let r = r.on_hover_cursor(CursorIcon::PointingHand);
            if let Some(tip) = self.filename_tip(a) {
                r.on_hover_text(tip);
            }
        } else if super::text_preview::previewable(a) && self.text_preview_ui(ui, a, actions) {
            // Discord's plaintext preview (a file card when it can't be read).
        } else {
            // Discord's file card: 432 px wide, 16 px padding, a 30 × 40
            // icon, the name (16 px link) over its size (12 px muted).
            Frame::none()
                .fill(if t.layered() { t.bg_hover } else { t.surface_high })
                .rounding(8.0)
                .stroke(Stroke::new(1.0_f32, t.border_subtle))
                .inner_margin(16.0)
                .show(ui, |ui| {
                    ui.set_width((ui.available_width() - 2.0).min(398.0));
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let (r, _) = ui.allocate_exact_size(vec2(30.0, 40.0), Sense::hover());
                        ui.painter().text(r.center(), Align2::CENTER_CENTER, icon::FILE, icon_font(32.0), t.interactive_normal);
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            ui.add(egui::Hyperlink::from_label_and_url(RichText::new(&a.filename).size(16.0).color(t.text_link), &a.url)).on_hover_cursor(CursorIcon::PointingHand);
                            ui.label(RichText::new(human_size(a.size)).size(12.0).color(t.text_muted));
                        });
                    });
                });
        }
    }

    /// Over a video attachment while the pointer is on it: Discord's Download
    /// button, 4 px in from its top right corner (a 20 px icon on
    /// --background-base-low, 5 px corners), which saves the file. A
    /// right-click on the video gives its menu Save Video.
    pub(super) fn video_save_button(&self, ui: &mut Ui, video: Rect, url: &str) {
        let t = &self.theme;
        super::note_video(ui, video, url);
        let button = Rect::from_min_size(pos2(video.right() - 4.0 - 32.0, video.top() + 4.0), vec2(32.0, 32.0));
        if video.width() < 80.0 || !eframe::pointer_over(ui, video) {
            return;
        }
        let r = ui.interact(button, ui.id().with(("video_save", url)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        let painter = ui.painter();
        painter.rect_filled(button, 5.0, t.bg_secondary_alt);
        if r.hovered() {
            painter.rect_filled(button, 5.0, t.bg_hover);
        }
        let c = if r.hovered() { t.interactive_hover } else { t.interactive_normal };
        painter.text(button.center(), Align2::CENTER_CENTER, icon::DOWNLOAD, icon_font(20.0), c);
        if r.on_hover_text(crate::i18n::tr("Download")).clicked() {
            crate::media_copy::save_video(ui.ctx(), url);
        }
    }

    /// Two or more pictures and videos as Discord's mosaic (see [`mosaic`]),
    /// each cropped to fill its cell.
    fn mosaic_ui(&self, ui: &mut Ui, items: &[&Attachment], mask: u8, max_w: f32, open: &dyn Fn(&Attachment) -> UiAction, actions: &mut Vec<UiAction>) {
        let t = &self.theme;
        let sizes: Vec<(f32, f32)> = items.iter().map(|a| (a.width.unwrap_or(550) as f32, a.height.unwrap_or(350) as f32)).collect();
        let (cells, height) = mosaic(&sizes, max_w);
        let (area, area_resp) = ui.allocate_exact_size(vec2(max_w, height), Sense::hover());
        // Cells take their ids from this mosaic's own (one per message on screen: the
        // same message can show in the chat and the pins at once) and their place in it.
        let scope = area_resp.id.with("mosaic");
        let corners = [area.left_top(), area.right_top(), area.left_bottom(), area.right_bottom()];
        for (i, ((a, cell), &(iw, ih))) in items.iter().zip(cells).zip(&sizes).enumerate() {
            let rect = cell.translate(area.min.to_vec2());
            // 8 px at the mosaic's own corners, 2 px between its cells (Discord's).
            let round = |p: Pos2| if corners.iter().any(|c| (*c - p).length() < 1.0) { 8.0 } else { 2.0 };
            let rounding = egui::Rounding { nw: round(rect.left_top()), ne: round(rect.right_top()), sw: round(rect.left_bottom()), se: round(rect.right_bottom()) };
            let proxy = if a.proxy_url.is_empty() { &a.url } else { &a.proxy_url };
            let resp = ui.interact(rect, scope.with((i, a.id)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
            let sens = self.attachment_cover(a, mask);
            if sens.hides() {
                // (A cell's cover has the warning without its words.)
                self.paint_sensitive(ui, rect, rounding, &sens, false, actions);
            } else if a.filename.starts_with("SPOILER_") && !self.spoiler_shown((a.id, 0)) {
                ui.painter().rect_filled(rect, rounding, spoiler_colors(t).0);
                if proxy.contains("discordapp.") {
                    egui::Image::new(super::embeds::blurred(proxy)).rounding(rounding).paint_at(ui, rect);
                }
                super::embeds::spoiler_tag(ui, rect, resp.hovered());
                if resp.clicked() {
                    actions.push(UiAction::Reveal(a.id, 0));
                }
            } else if crate::video_player::is_video(&a.filename, a.content_type.as_deref()) {
                let poster = format!("{proxy}{}format=webp&width={}&height={}", if proxy.contains('?') { '&' } else { '?' }, rect.width() as u32, rect.height() as u32);
                let mut cell_ui = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                self.video_box(&mut cell_ui, &a.url, Some(&poster), rect.size(), 2.0, actions);
                self.video_save_button(ui, rect, &a.url);
            } else {
                // The copy that covers the cell, cropped to it.
                let (cw, ch) = cover(iw, ih, rect.size());
                ui.painter().rect_filled(rect, rounding, crate::style::overlay(0.06));
                if !super::vencord_extras::cover_blurred(ui, rect, rounding, a.placeholder.as_deref()) {
                    super::paint_cover(ui, rect, &super::chat_anim(ui, rect, &picture_url(a, cw, ch)), rounding);
                }
                super::note_media(ui, &resp, if proxy.starts_with("bytes://") { proxy } else { &a.url }, &a.url);
                if resp.clicked() {
                    actions.push(open(a));
                }
                if let Some(tip) = self.filename_tip(a) {
                    resp.clone().on_hover_text(tip);
                }
                self.gif_star(ui, rect, resp.id, || super::gif_star::StarGif::of_attachment(a), actions);
            }
            if sens.shown {
                self.sensitive_eye(ui, rect, &sens, actions);
            } else {
                self.spoiler_eye(ui, rect, (a.id, 0), !a.is_image(), actions);
            }
        }
    }

    /// Discord's reaction: 1 px border, 8 px corners, 2 × 6 px padding, a
    /// 20 px emoji and the count (14 px semibold) 6 px after it.
    /// A reaction's pill; `pop`: a new one on its way in (Phoenix: the pill
    /// shows, then its emoji, then its count as it widens for it).
    /// One reaction chip: the plain reactions, or (`burst`) the Super
    /// Reactions in the emoji's colours with Discord's glow.
    fn reaction_chip(&self, ui: &mut Ui, r: &Reaction, burst: bool, pop: Option<super::message_motion::Pop>) -> Response {
        let font = bold_font(14.0);
        let (count, me) = if burst { (r.count_details.burst, r.me_burst) } else { (r.normal_count(), r.me) };
        let galley = ui.painter().layout_no_wrap(count.to_string(), font, Color32::PLACEHOLDER);
        let p = pop.unwrap_or(super::message_motion::Pop::SHOWN);
        if pop.is_some() {
            ui.ctx().request_repaint();
        }
        let size = vec2(1.0 + 6.0 + 20.0 + 6.0 + ((galley.size().x + 6.0) * p.count).round() + 1.0, 30.0);
        let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
        let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
        let grey = |a: u8| crate::style::rgba(151, 151, 159, a);
        let (mut fill, mut border, mut text_color) = if me {
            let t = &self.theme;
            (t.accent_alpha(61), t.accent, t.brand_shade(Color32::from_rgb(185, 200, 255)))
        } else if resp.hovered() {
            (grey(41), grey(10), Color32::from_rgb(251, 251, 251))
        } else {
            (grey(31), Color32::TRANSPARENT, Color32::from_rgb(171, 172, 178))
        };
        let look = burst.then(|| super::super_reactions::burst_look(&r.burst_colors)).flatten();
        if let Some(look) = look {
            fill = look.background.gamma_multiply(look.opacity);
            border = if me { look.background } else { border };
            text_color = look.accent;
            // Discord's glow: a 16 px blur of the accent behind the emoji.
            let glow = egui::epaint::Shadow { offset: vec2(0.0, 0.0), blur: 16.0, spread: 0.0, color: look.accent.gamma_multiply(p.pill) };
            ui.painter().add(glow.as_shape(Rect::from_center_size(pos2(rect.left() + 17.0, rect.center().y), vec2(16.0, 16.0)), 8.0));
        }
        ui.painter().rect(rect, 8.0, fill.gamma_multiply(p.pill), Stroke::new(1.0_f32, border.gamma_multiply(p.pill)));
        let icon = Rect::from_center_size(pos2(rect.left() + 17.0, rect.center().y), vec2(20.0, 20.0));
        let tint = Color32::WHITE.gamma_multiply(p.emoji);
        match (r.emoji.id, r.emoji.name.as_deref()) {
            (Some(id), _) => super::paint_contained(ui, icon, egui::Image::new(super::emoji_img(id, r.emoji.animated, 48)).tint(tint)),
            (None, Some(name)) => egui::Image::new(twemoji_url(name)).tint(tint).paint_at(ui, icon),
            _ => {}
        }
        let text_pos = pos2(icon.right() + 6.0, rect.center().y - galley.size().y / 2.0);
        // (Cut to the pill while it widens for the count.)
        ui.painter().with_clip_rect(rect.intersect(ui.clip_rect())).galley_with_override_text_color(text_pos, galley, text_color.gamma_multiply(p.count));
        resp.on_hover_cursor(CursorIcon::PointingHand)
    }

    /// Discord's reaction tooltip: the emoji, big, and who reacted with it
    /// ("Ana, Ben and 3 others reacted with :tada:"). `place`: the part of the
    /// window the message is drawn in.
    fn reactors_tooltip(&self, chip: Response, place: egui::Id, m: &Message, r: &Reaction, burst: bool, actions: &mut Vec<UiAction>) {
        let t = &self.theme;
        let name = r.emoji.name.clone().unwrap_or_default();
        let label = match r.emoji.id {
            Some(_) => format!(":{name}:"),
            None => crate::emoji::shortcode_of(&name).map(|n| format!(":{n}:")).unwrap_or_else(|| name.clone()),
        };
        // It stays while the pointer is on the reaction or on the card itself
        // (and the gap between), so the card can be clicked.
        let tip_id = place.with(("reactors_tip", m.id.0, &label, burst));
        let was: Option<Rect> = chip.ctx.data(|d| d.get_temp(tip_id));
        let pointer = chip.ctx.input(|i| i.pointer.hover_pos());
        let on_tip = was.zip(pointer).is_some_and(|(r, p)| r.expand2(vec2(0.0, 10.0)).contains(p));
        if !(chip.hovered() || on_tip) || self.context_menu.is_some() || self.reactions_dialog.is_some() {
            chip.ctx.data_mut(|d| d.remove::<Rect>(tip_id));
            return;
        }
        // (Who reacted is only worked out for the reaction under the pointer.)
        let guild = self.guild_of(m);
        let count = if burst { r.count_details.burst } else { r.normal_count() };
        let names: Option<Vec<String>> = match self.api_result(&reactors_tag(m.id, &r.emoji, count, burst)) {
            Some(Ok(v)) => v.as_array().map(|users| {
                users
                    .iter()
                    .filter_map(|u| {
                        let id = u["id"].as_str().and_then(|s| s.parse::<u64>().ok()).map(Id);
                        let nick = id.and_then(|id| self.store.nick_in(guild, None, id));
                        nick.or_else(|| u["global_name"].as_str().map(str::to_string)).or_else(|| u["username"].as_str().map(str::to_string))
                    })
                    .collect()
            }),
            _ => None,
        };
        let text = match names.as_deref() {
            Some([]) | None => label.clone(),
            Some(n) => super::super_reactions::reactors_line(&label, n, (count as usize).saturating_sub(n.len()), burst),
        };
        let image = reaction_picture(&r.emoji, 96);
        // Discord's card: surface-high, 4 px corners, 16 px padding, at most
        // 288 px wide, a 32 px emoji and the text 12 px after it; centred
        // above the reaction.
        let ctx = chip.ctx.clone();
        // The chat only receives wheel input when it's the top layer under the pointer.
        let scrolling = ctx.input(|i| i.raw_scroll_delta.y != 0.0 || i.smooth_scroll_delta.y != 0.0);
        let area = egui::Area::new(tip_id)
            .order(egui::Order::Tooltip)
            .interactable(!scrolling)
            .pivot(Align2::CENTER_BOTTOM)
            .fixed_pos(chip.rect.center_top() - vec2(0.0, 8.0))
            .constrain(true)
            .show(&ctx, |ui| {
                Frame::none()
                    .fill(if t.gradient.is_some() { t.bg_floating } else { t.surface_high })
                    .stroke(Stroke::new(1.0_f32, t.border_subtle))
                    .rounding(4.0)
                    .inner_margin(Margin::same(16.0))
                    .shadow(egui::epaint::Shadow { offset: vec2(0.0, 8.0), blur: 16.0, spread: 0.0, color: Color32::from_black_alpha(60) })
                    .show(ui, |ui| {
                        ui.set_max_width(256.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 12.0;
                            if let Some(url) = &image {
                                ui.add(egui::Image::new(url.as_str()).fit_to_exact_size(vec2(32.0, 32.0)));
                            }
                            ui.add(Label::new(RichText::new(&text).font(crate::style::medium(14.0)).color(t.text_normal)).wrap());
                        });
                    });
                // Clicking the card lists everyone (Discord's Reactions dialog).
                ui.interact(ui.min_rect(), tip_id.with("click"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand).clicked()
            });
        let rect = area.response.rect;
        ctx.data_mut(|d| d.insert_temp(tip_id, rect));
        if area.inner {
            actions.push(UiAction::OpenReactions { channel: m.channel_id, msg: m.id, emoji: r.emoji.clone() });
        }
    }

    /// How Discord web shows a link to a channel or message in `m`: where it
    /// is and what (a channel in this server: "#channel", "#channel › 💬"
    /// for a message in it; in another server, the server first; a post in a
    /// forum, the forum and the post). None: as a plain link (a server
    /// RustCord doesn't know, a category).
    pub(super) fn link_pieces(&self, m: &Message, guild: Option<Id>, channel: Id, message: Option<Id>) -> Option<Vec<LinkPiece>> {
        let here = self.guild_of(m);
        let server = |g: Id| self.store.guilds.get(&g).map(|s| LinkPiece::Server(s.guild.icon_url(32), s.guild.name.chars().take(32).collect()));
        let named = |c: &Channel| LinkPiece::Channel(super::channel_icon(c.kind), self.store.label(c), false);
        let Some(c) = self.store.channels.get(&channel) else {
            // Unknown to RustCord: "unknown", after its server if it's another one.
            let unknown = LinkPiece::Channel(icon::HASH, crate::i18n::tr("Unknown").to_lowercase(), true);
            return Some(guild.filter(|g| Some(*g) != here).and_then(server).into_iter().chain([unknown]).collect());
        };
        if self.store.is_hidden(c) {
            return Some(vec![LinkPiece::Channel(icon::LOCK, crate::i18n::tr("No Access").to_string(), false)]);
        }
        if c.kind == channel_kind::GUILD_CATEGORY {
            return None;
        }
        let Some(g) = c.guild_id else {
            // A DM: its name, then the message.
            return matches!(c.kind, channel_kind::DM | channel_kind::GROUP_DM).then(|| vec![named(c), LinkPiece::Message]);
        };
        let home = server(g)?;
        let parent = c.parent_id.and_then(|p| self.store.channels.get(&p));
        let post = channel_kind::is_thread(c.kind) && parent.is_some_and(|p| matches!(p.kind, channel_kind::GUILD_FORUM | channel_kind::GUILD_MEDIA));
        Some(match (Some(g) == here, message.is_some()) {
            (true, true) if post => vec![named(parent?), named(c)],
            (true, true) => vec![named(c), LinkPiece::Message],
            (true, false) => vec![named(c)],
            (false, true) => vec![home, if post { named(c) } else { LinkPiece::Message }],
            (false, false) => vec![home, named(c)],
        })
    }

    /// The message's server (history messages don't say; their channel does).
    pub(super) fn guild_of(&self, m: &Message) -> Option<Id> {
        m.guild_id.or_else(|| self.store.channels.get(&m.channel_id).and_then(|c| c.guild_id))
    }

    /// What RustCord knows of the author in this server now. Member updates
    /// (a role given, a nickname changed) keep it current, as they keep
    /// Discord's member store, which colours and names every message; the
    /// copy a message came with is the author as they were when they sent it.
    fn live_member(&self, m: &Message) -> Option<&crate::store::MemberInfo> {
        self.store.members.get(&(self.guild_of(m)?, m.author.id))
    }

    /// The author's roles here: as they are now, else as the message has them.
    fn author_role_ids<'a>(&'a self, m: &'a Message) -> &'a [Id] {
        match self.live_member(m) {
            Some(info) => &info.roles,
            None => m.member.as_ref().map_or(&[], |mem| mem.roles.as_slice()),
        }
    }

    /// `base` in the author's display-name font: the one they set for this
    /// server when they did, else their own.
    pub(super) fn author_font(&self, m: &Message, base: FontId) -> FontId {
        if !super::NAME_STYLES.load(std::sync::atomic::Ordering::Relaxed) {
            return base;
        }
        let own = match self.live_member(m) {
            Some(info) => info.styles.as_ref(),
            None => m.member.as_ref().and_then(|mem| mem.display_name_styles.as_ref()),
        };
        // The server's font replaces the author's own, so it's read straight
        // off the style instead of cloning the whole user into `name_font`.
        match own {
            Some(style) => match crate::style::dns_family(style.font_id) {
                Some(family) => FontId::new(base.size, family),
                None => base,
            },
            None => super::name_font(&m.author, base),
        }
    }

    /// A system message's line ("X started a call."), with
    /// [`system_lines::WHO`] where the author's name goes.
    pub(super) fn system_line(&self, m: &Message) -> Option<String> {
        if !is_system(m) || matches!(m.kind, 18 | 46 | FRIEND_REQUEST_ACCEPTED) {
            return None;
        }
        if m.kind == 3 {
            return Some(call_text(m, &system_lines::WHO.to_string(), self.store.me_id()).0);
        }
        let guild = self.guild_of(m);
        let place = system_lines::Place {
            server: guild.and_then(|g| self.store.guilds.get(&g)).map_or("", |g| g.guild.name.as_str()),
            channel: self.store.channels.get(&m.channel_id).map(|c| c.kind),
            name_of: &|id| self.user_name(m, id),
        };
        system_lines::line(m, &place).or_else(|| {
            note_unknown_kind(m.kind);
            Some(crate::i18n::trf("{who} did something RustCord can't display yet.", &[("who", &system_lines::WHO)]))
        })
    }

    /// The same line with the author's name in it.
    pub(crate) fn system_words(&self, m: &Message) -> Option<String> {
        self.system_line(m).map(|line| line.replace(system_lines::WHO, &self.author_name(m)))
    }

    /// The message header's name, and with Rencord's ShowMeYourName
    /// (Vencord's) the other name in brackets after it.
    fn header_names(&self, m: &Message) -> (String, Option<String>) {
        let name = self.author_name(m);
        match self.rencord.enabled(rencord::plugins::ui_plugins::SHOW_ME_YOUR_NAME_ID) {
            Some(p) => rencord::plugins::ui_plugins::shown_names(&p.settings.text("mode"), &name, &crate::streamer::username(&m.author)),
            None => (name, None),
        }
    }

    /// Server nickname in a server, friend nickname in a DM, else display
    /// name (cut short by Streamer Mode when it's only the username).
    pub(crate) fn author_name(&self, m: &Message) -> String {
        if let Some(own) = discord::looks::name(m.author.id) {
            return own.to_owned();
        }
        let nick = match self.live_member(m) {
            Some(info) => info.nick.clone(),
            None => m.member.as_ref().and_then(|mem| mem.nick.clone()).or_else(|| self.store.nick_in(self.guild_of(m), Some(m.channel_id), m.author.id)),
        };
        nick.filter(|n| !n.is_empty()).unwrap_or_else(|| crate::streamer::name(&m.author).into_owned())
    }

    /// `<@id>`, `<#id>`, `<@&id>` and `<:emoji:id>` as plain text: @name,
    /// #channel, @role, :emoji:.
    pub(crate) fn plain_mentions(&self, m: &Message, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(start) = rest.find('<') {
            out.push_str(&rest[..start]);
            let tail = &rest[start..];
            let Some(end) = tail.find('>') else {
                out.push_str(tail);
                return out;
            };
            let inner = &tail[1..end];
            let id = |s: &str| s.parse::<u64>().ok().map(Id);
            let replaced = if let Some(r) = inner.strip_prefix("@&") {
                id(r).map(|r| format!("@{}", self.store.role_name(self.guild_of(m), r).unwrap_or_else(|| "deleted-role".into())))
            } else if let Some(g) = inner.strip_prefix("@$") {
                id(g).map(|g| format!("@{}", self.game_named(m, g).0))
            } else if let Some(u) = inner.strip_prefix("@!").or_else(|| inner.strip_prefix('@')) {
                id(u).map(|u| format!("@{}", self.user_name(m, u)))
            } else if let Some(c) = inner.strip_prefix('#') {
                id(c).map(|c| format!("#{}", self.store.channel_name(c)))
            } else {
                None
            };
            match replaced {
                Some(r) => out.push_str(&r),
                None => out.push_str(&tail[..=end]),
            }
            rest = &tail[end + 1..];
        }
        out.push_str(rest);
        emoji_names(&out)
    }

    /// Is this spoiler open: clicked, or "Show spoiler content" says so
    /// (always, or on servers you moderate).
    pub(super) fn spoiler_shown(&self, key: (Id, usize)) -> bool {
        self.revealed.contains(&key) || self.spoilers_open()
    }

    /// "Show spoiler content" opens every spoiler here.
    pub(super) fn spoilers_open(&self) -> bool {
        match super::SPOILERS.load(std::sync::atomic::Ordering::Relaxed) {
            2 => true,
            1 => self.current_guild.is_some_and(|g| self.store.has_perm(g, 1 << 13)),
            _ => false,
        }
    }

    /// The author's role colour as a dot beside the name (Accessibility →
    /// Role Colours → "Show role colours next to names"), after Rencord's
    /// StaffTag.
    fn role_dot(&self, ui: &mut Ui, m: &Message) {
        if let Some(staff) = self.staff_tag(self.guild_of(m), Some(m.channel_id), &m.author, self.author_role_ids(m)) {
            ui.add(Label::new(RichText::new(staff.icon).font(icon_font(14.0)).color(staff.color)).selectable(false)).on_hover_text(staff.label);
        }
        if let Some(plugin) = self.rencord.enabled(rencord::plugins::message_latency::ID) {
            if let Some(ms) = rencord::plugins::message_latency::delay(m, self.store.me_id(), &plugin.settings) {
                let label = if plugin.settings.bool("showMillis") { format!("{ms} ms") } else { format!("{:.1} s", ms as f64 / 1000.0) };
                ui.label(RichText::new(label).size(11.0).color(self.theme.text_muted))
                    .on_hover_text(crate::i18n::tr("How long this message took to reach Discord"));
            }
        }
        if let Some(n) = self.said_times(m) {
            let size = repeat_chip_size(ui, n);
            let (r, resp) = ui.allocate_exact_size(size, Sense::hover());
            repeat_chip(ui, &self.theme, r.center(), n);
            resp.on_hover_text(crate::i18n::trf("Said {n} times", &[("n", &n)]));
        }
        if !self.role_colours_shown(1) {
            return;
        }
        let plugin = self.rencord.enabled(rencord::plugins::better_role_dot::ID);
        if let Some(c) = self.store.role_color(self.guild_of(m), self.author_role_ids(m)) {
            let (r, hit) = ui.allocate_exact_size(vec2(10.0, 10.0), if plugin.is_some() { Sense::click() } else { Sense::hover() });
            ui.painter().circle_filled(r.center(), 5.0, Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8));
            if plugin.is_some() && hit.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(crate::i18n::tr("Copy role colour")).clicked() {
                ui.ctx().copy_text(rencord::plugins::better_role_dot::hex_colour(c));
            }
        }
    }

    /// Rencord's RepeatCounter: how many times the author has said this by
    /// now, where that's worth showing.
    fn said_times(&self, m: &Message) -> Option<usize> {
        use rencord::plugins::repeat_counter as repeats;
        let plugin = self.rencord.enabled(repeats::ID)?;
        if is_system(m) {
            return None;
        }
        let list = &self.store.messages.get(&m.channel_id)?.list;
        let before = list.iter().rev().skip_while(|o| o.id != m.id).skip(1);
        let n = repeats::times(m, before, plugin.settings.text(repeats::COUNTS) == "row");
        (n as f64 >= plugin.settings.number(repeats::FROM).max(2.0)).then_some(n)
    }

    /// Whether role colours show this way: 0 in names, 1 as dots beside them.
    /// It's the Role Colours setting's choice, or both with Rencord's
    /// BetterRoleDot set so (unless they're off).
    fn role_colours_shown(&self, way: u8) -> bool {
        let mode = super::ROLE_COLORS.load(std::sync::atomic::Ordering::Relaxed);
        mode == way || (mode <= 1 && self.rencord.enabled(rencord::plugins::better_role_dot::ID).is_some_and(|p| p.settings.bool("bothStyles")))
    }

    pub(super) fn name_color(&self, m: &Message) -> Color32 {
        // Discord's chat: the role colour, else plain white (a Nitro name
        // style only lends its font here; its colours are for profiles).
        self.role_name_color(m).unwrap_or(self.theme.header_primary)
    }

    /// The author's role colour, unless they have none or role colours are
    /// switched off (the forum cards' "Author:" keeps its own colour then).
    pub(super) fn role_name_color(&self, m: &Message) -> Option<Color32> {
        // (A colour you gave them yourself shows whatever roles do.)
        if let Some(own) = discord::looks::color(m.author.id) {
            return Some(crate::style::rgb(own));
        }
        let guild = self.guild_of(m);
        let role = if self.role_colours_shown(0) { self.store.role_color(guild, self.author_role_ids(m)).map(crate::style::rgb) } else { None };
        self.irc_color(m.author.id, role.is_some(), guild.is_none(), false).or(role)
    }

    /// The author's gradient or holographic role colours, when their colour
    /// role has them (see `role_style`); None where [`Self::role_name_color`] is.
    pub(super) fn name_gradient(&self, m: &Message) -> Option<super::role_style::RoleGradient> {
        if !self.role_colours_shown(0) || discord::looks::color(m.author.id).is_some() {
            return None;
        }
        // (Borrowed: this runs for every name every frame.)
        let roles = match self.live_member(m) {
            Some(info) => info.roles.as_slice(),
            None => m.member.as_ref().map_or(&[][..], |mem| mem.roles.as_slice()),
        };
        let gradient = self.store.role_gradient(self.guild_of(m), roles)?;
        if self.irc_color(m.author.id, true, false, false).is_some() {
            return None;
        }
        super::role_style::RoleGradient::new(gradient, self.theme.light)
    }

    /// The author's name as a label, in their gradient role colours when they
    /// have them: like Discord's, it slides and glows while the message is
    /// hovered (last frame's hover, as the avatar's). `selectable` replaces
    /// the label's own choice.
    pub(super) fn name_label(&self, ui: &mut Ui, m: &Message, label: Label, selectable: Option<bool>) -> Response {
        let g = self.name_gradient(m);
        let hovered = g.is_some() && message_hovered(ui, m.id);
        super::role_style::label(ui, label, selectable, g, hovered)
    }

    /// Chat Message Display → Compact: the time, the name and the text on one
    /// line, with no avatar column (a small avatar with "Show user avatars").
    fn compact_row(&self, ui: &mut Ui, m: &Message, color: Color32, forced: bool, editing: &mut Option<EditState>, actions: &mut Vec<UiAction>) {
        let t = &self.theme;
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.add_space(8.0);
            let line = (text_px() * 1.375).round();
            let (time, _) = ui.allocate_exact_size(vec2(54.0, line), Sense::hover());
            let clock = super::short_time(&m.timestamp);
            let drawn = ui.painter().text(time.right_center(), Align2::RIGHT_CENTER, &clock, FontId::proportional(11.0), t.text_muted);
            super::selection::whole(ui, drawn, format!("[{clock}] "), egui::Id::new(("selected_time", m.id.0)), m.id.0, super::selection::BESIDE);
            let open_profile = |resp: &Response, actions: &mut Vec<UiAction>| {
                if m.kind == 24 {
                    return;
                }
                if super::pressed_with_mouse(resp) {
                    self.profiles_wanted.borrow_mut().push((m.author.id, self.guild_of(m), ProfilePlace::Card));
                }
                if resp.clicked() {
                    let at = resp.interact_pointer_pos().unwrap_or(resp.rect.right_top());
                    actions.push(UiAction::OpenProfile { user: Box::new(m.author.clone()), guild: self.guild_of(m), pos: at + vec2(12.0, -40.0) });
                }
                self.author_menu(m, self.guild_of(m), resp, actions);
            };
            if is_system(m) {
                let (rect, _) = ui.allocate_exact_size(vec2(20.0, line), Sense::hover());
                let kind = if m.kind == 3 && call_text(m, "", self.store.me_id()).1 { MISSED_CALL } else { m.kind };
                system_icon(ui, t, kind, rect);
            } else {
                if super::COMPACT_AVATARS.load(std::sync::atomic::Ordering::Relaxed) {
                    let (rect, resp) = ui.allocate_exact_size(vec2(16.0, line), Sense::click());
                    paint_avatar(ui, Rect::from_center_size(rect.center(), vec2(16.0, 16.0)), Some(m.author.avatar_or_default(32)), m.display_name());
                    open_profile(&resp.on_hover_cursor(CursorIcon::PointingHand), actions);
                }
                self.timed_out_icon(ui, m);
                let name_font = self.author_font(m, crate::style::medium(text_px()));
                let (shown, also) = self.header_names(m);
                let name_room = compact_name_room(ui.available_width());
                let name = ui
                    .allocate_ui_with_layout(vec2(name_room, line), Layout::left_to_right(Align::Center), |ui| {
                        self.name_label(ui, m, Label::new(RichText::new(shown.as_str()).font(name_font).color(self.name_color(m))).truncate().sense(Sense::click()), Some(false))
                    })
                    .inner
                    .on_hover_cursor(CursorIcon::PointingHand);
                super::selection::whole(ui, name.rect, format!("{shown}: "), egui::Id::new(("selected_author", m.id.0)), m.id.0, super::selection::BESIDE);
                open_profile(&name, actions);
                if let Some(also) = also {
                    // (Cut short like the name, or left out where there's no room.)
                    let room = compact_name_room(ui.available_width());
                    if room >= 32.0 {
                        ui.allocate_ui_with_layout(vec2(room, line), Layout::left_to_right(Align::Center), |ui| {
                            ui.add(Label::new(RichText::new(format!("({also})")).size(text_px() * 0.85).color(t.text_muted)).truncate());
                        });
                    }
                }
                self.role_dot(ui, m);
                super::bot_badge(ui, t, &m.author);
                self.op_badge(ui, m);
                if let Some(e) = self.rencord.enabled("PlatformIndicators").filter(|e| e.settings.bool("messages")) {
                    if let Some(p) = self.store.presences.get(&m.author.id) {
                        super::platform_indicators_ui(ui, &p.client_status, e.settings.bool("colorMobileIndicator"), t.text_muted);
                    }
                }
                self.timeout_mark(ui, m);
            }
            ui.vertical(|ui| {
                ui.set_max_width(compact_text_room(ui.available_width()));
                ui.spacing_mut().item_spacing.y = 3.0;
                self.message_body(ui, m, color, forced, editing, actions);
            });
        });
    }

    /// Whether a message shows that its author is timed out: only to those who
    /// could have done it, as in Discord.
    fn shows_timed_out(&self, m: &Message) -> bool {
        let Some(g) = self.guild_of(m) else { return false };
        // (In this order: hardly anyone is timed out, and this runs for every
        // message drawn.)
        self.store.timeout_left(Some(g), m.author.id, chrono::Utc::now().timestamp()).is_some()
            && self.store.guild_perms(g) & super::guild_pages::MODERATE_MEMBERS != 0
            && self.mod_outranks(g, m.author.id)
    }

    /// Discord's red clock before the name of someone timed out. (Not beside
    /// the ShowTimeoutDuration plugin's own.)
    fn timed_out_icon(&self, ui: &mut Ui, m: &Message) {
        if !self.shows_timed_out(m) || self.rencord.enabled(rencord::plugins::vencord_ui::SHOW_TIMEOUT_DURATION_ID).is_some() {
            return;
        }
        ui.add(egui::Image::new(super::gate::clock_warning(&self.theme)).fit_to_exact_size(vec2(12.0, 12.0)))
            .on_hover_text(crate::i18n::tr("This is only visible to moderators and indicates this user is timed out."));
    }

    /// Rencord's ShowTimeoutDuration: a clock beside the name of someone in a
    /// timeout, and how long it still lasts.
    fn timeout_mark(&self, ui: &mut Ui, m: &Message) {
        let Some(plugin) = self.rencord.enabled(rencord::plugins::vencord_ui::SHOW_TIMEOUT_DURATION_ID) else { return };
        let Some(left) = self.store.timeout_left(self.guild_of(m), m.author.id, chrono::Utc::now().timestamp()) else { return };
        let time = rencord::plugins::vencord_ui::time_left(left);
        let inline = plugin.settings.text("displayStyle") != "tooltip";
        let mut job = egui::text::LayoutJob::default();
        let format = |font| egui::TextFormat { font_id: font, color: self.theme.danger, valign: Align::Center, ..Default::default() };
        job.append(icon::TIMER, 0.0, format(icon_font(14.0)));
        if inline {
            job.append(&time, 3.0, format(crate::style::medium(12.0)));
        }
        ui.add(Label::new(job).selectable(false)).on_hover_text(crate::i18n::trf("Timed out for another {time}", &[("time", &time)]));
        // The time counts down: by the second in the last hour, else by the minute.
        ui.ctx().request_repaint_after(std::time::Duration::from_secs(if left < 3600 { 1 } else { 60 }));
    }

    /// Rencord's ImageFilename: what a picture's hover says, if anything.
    fn filename_tip<'a>(&self, a: &'a Attachment) -> Option<&'a str> {
        let plugin = self.rencord.enabled(rencord::plugins::vencord_ui::IMAGE_FILENAME_ID)?;
        let tip = if plugin.settings.bool("showFullUrl") { &a.url } else { &a.filename };
        (!tip.is_empty()).then_some(tip.as_str())
    }

    /// Discord's row for a folded run: the reason's icon in the avatar
    /// column, "3 blocked messages — Show". True when Show / Hide is clicked.
    fn fold_bar(&self, ui: &mut Ui, kind: Fold, count: usize, open: bool, can_open: bool) -> bool {
        let t = &self.theme;
        let pad = if super::COMPACT.load(std::sync::atomic::Ordering::Relaxed) { 1.0 } else { 2.0 };
        ui.add_space(pad + f32::from_bits(super::GROUP_SPACING.load(std::sync::atomic::Ordering::Relaxed)));
        let px = text_px();
        let line = (px * 1.375).round();
        let left = ui.max_rect().left();
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), line + 2.0 * pad), Sense::hover());
        let hovered = resp.hovered();
        let p = ui.painter();
        if hovered && !open {
            p.rect_filled(rect, 0.0, t.bg_message_hover);
        }
        let y = rect.top() + pad + line / 2.0;
        let (glyph, size) = match kind {
            Fold::Blocked => (icon::DENY, 16.0),
            Fold::Ignored | Fold::Filtered(_) => (icon::EYE_SLASH, 16.0),
            Fold::Suspended => (icon::CHAT_X, 18.0),
        };
        p.text(pos2(left + 36.0, y), Align2::CENTER_CENTER, glyph, icon_font(size), if hovered && can_open { t.danger } else { t.text_muted });
        let key = match kind {
            Fold::Filtered(_) => "Filtered message",
            Fold::Blocked => "{count} blocked messages",
            Fold::Ignored => "{count} ignored messages",
            Fold::Suspended => "{count} messages removed from a suspended account.",
        };
        let font = egui::FontId::proportional(px);
        let text = p.layout_no_wrap(crate::i18n::trf(key, &[("count", &count)]), font.clone(), if can_open { t.text_normal } else { t.channel_default });
        let mut x = left + 72.0;
        let h = text.size().y;
        x += text.size().x;
        p.galley(pos2(left + 72.0, y - h / 2.0), text, t.text_normal);
        if !can_open {
            return false;
        }
        let dash = p.layout_no_wrap(" \u{2014} ".into(), font.clone(), t.text_normal);
        let dash_w = dash.size().x;
        p.galley(pos2(x, y - h / 2.0), dash, t.text_normal);
        x += dash_w;
        let word = crate::i18n::tr(if open { "Hide" } else { "Show" });
        let word_galley = p.layout_no_wrap(word.into(), font, Color32::WHITE);
        let word_rect = Rect::from_min_size(pos2(x, y - h / 2.0), word_galley.size());
        let r = ui.interact(word_rect, ui.id().with(("fold_toggle", rect.top() as i32)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        super::a11y(&r, egui::WidgetType::Button, word);
        let color = if hovered { t.text_link } else { t.text_muted };
        let p = ui.painter();
        p.galley_with_override_text_color(word_rect.min, word_galley, color);
        if r.hovered() {
            p.hline(word_rect.x_range(), word_rect.bottom() - 1.0, Stroke::new(1.0_f32, color));
        }
        r.clicked()
    }

    /// `new_above`: Discord's NEW line goes in the gap above it.
    #[allow(clippy::too_many_arguments)]
    fn message_row(
        &self,
        ui: &mut Ui,
        m: &Message,
        grouped: bool,
        new_above: bool,
        me: Option<Id>,
        prev_toolbar: Option<(Id, Rect)>,
        editing: &mut Option<EditState>,
        actions: &mut Vec<UiAction>,
    ) {
        let t = &self.theme;
        let top = ui.cursor().top();
        let bg = ui.painter().add(Shape::Noop);
        // The NEW line, in the gap above the group: over the hover background,
        // under the message's toolbar (which sticks out over it).
        if new_above {
            new_line(ui, top + 8.0);
        }
        // Discord: each message padded 2 px top and bottom, 17 px more above
        // a group (the trailing gap below is the list's 3 px item spacing).
        // (The 16 px is Accessibility → Space Between Message Groups.)
        let compact = super::COMPACT.load(std::sync::atomic::Ordering::Relaxed);
        let pad = if compact { 1.0 } else { 2.0 };
        ui.add_space(if grouped { pad } else { pad + f32::from_bits(super::GROUP_SPACING.load(std::sync::atomic::Ordering::Relaxed)) });
        // (Compact: every message has its time and name, grouped or not.)
        let grouped = grouped && !compact;
        let left = ui.max_rect().left();
        self.message_shown(ui, m, grouped, compact, editing, actions);

        // Hover background, deleted overlay, hover time and toolbar.
        let rect = Rect::from_min_max(pos2(left, top), pos2(ui.max_rect().right(), ui.cursor().top()));
        arrow::drawn(ui, Place::Message(m.id), rect);
        // The toolbar sticks out above its message, so while the pointer is on
        // last frame's toolbar, its message keeps the hover.
        let pointer = ui.input(|i| i.pointer.hover_pos());
        let on_toolbar = match (prev_toolbar, pointer) {
            (Some((_, bar)), Some(p)) => bar.contains(p),
            _ => false,
        };
        let hovered = self.context_menu.is_none()
            && if on_toolbar {
                prev_toolbar.is_some_and(|(id, _)| id == m.id)
            } else {
                eframe::pointer_over(ui, rect)
            };
        // Focused with the keyboard: Discord draws it as hovered, ringed.
        let focused = self.msg_focus.on(m);
        // Highlighted like Discord: you, @everyone / @here, or one of your roles.
        // (A message loaded from history carries no guild_id: from its channel.)
        let my_roles = self.guild_of(m).and_then(|g| self.store.my_roles.get(&g));
        let mentions_me = me.is_some_and(|me| m.mentions.iter().any(|u| u.id == me))
            || m.mention_everyone
            || my_roles.is_some_and(|r| m.mention_roles.iter().any(|id| r.contains(id)));
        // Rencord's MessageSelect: a circle beside the message while Ctrl +
        // Shift is held (and on the checked ones after), the row one big button.
        let picked = self.picked_msgs.0 == m.channel_id && self.picked_msgs.1.contains_key(&m.id);
        if self.picking {
            // Added last, so it's above the row's own links, names and pictures.
            let pick = ui.interact(rect, egui::Id::new(("pick_msg", m.id)), Sense::click_and_drag()).on_hover_cursor(CursorIcon::PointingHand);
            if pick.clicked() {
                actions.push(UiAction::PickMessage { channel: m.channel_id, msg: m.id });
            }
        }
        self.message_click(ui, m, hovered && !on_toolbar, actions);
        if self.picking || picked {
            // On the first line; on a message taller than the view, it stays
            // in sight while the message does.
            let first = top + if grouped { 13.0 } else { 29.0 };
            let y = first.max(ui.clip_rect().top() + 16.0).min((rect.bottom() - 13.0).max(first));
            let c = pos2(rect.right() - 28.0, y);
            if picked {
                ui.painter().circle_filled(c, 10.0, t.accent);
                let tick = vec![c + vec2(-4.5, 0.5), c + vec2(-1.5, 3.5), c + vec2(4.5, -3.0)];
                ui.painter().add(Shape::line(tick, Stroke::new(2.0_f32, Color32::WHITE)));
            } else {
                let ring = if hovered { t.header_primary } else { t.interactive_muted };
                ui.painter().circle_stroke(c, 9.0, Stroke::new(2.0_f32, ring));
            }
        }
        let replying = self.reply.as_ref().is_some_and(|r| r.channel == m.channel_id && r.msg == m.id);
        let tint = row_tint(
            picked,
            m.meta.deleted && m.meta.deleted_style == DeletedStyle::Overlay || self.picked.leaves(m.channel_id, m.id),
            replying,
            mentions_me,
            m.is_ephemeral(),
            hovered || focused,
        );
        let fill = match tint {
            // (A reply only you see stands out in the same colour, without the bar.)
            RowTint::Picked | RowTint::Replying | RowTint::Ephemeral => t.accent.gamma_multiply(0.12),
            RowTint::Deleted => t.danger.gamma_multiply(0.15),
            RowTint::Mentioned => t.bg_mentioned,
            RowTint::Hover => t.bg_message_hover,
            RowTint::Plain => t.bg_message,
        };
        ui.painter().set(bg, Shape::rect_filled(rect, 0.0, fill));
        // The left bar is only for the message you're replying to and real mentions.
        if replying || mentions_me {
            let bar = if replying { t.accent } else { Color32::from_rgb(0xf0, 0xb2, 0x32) };
            ui.painter().rect_filled(Rect::from_min_size(rect.min, vec2(2.0, rect.height())), 0.0, bar);
        }
        if focused {
            super::message_keys::MessageFocus::paint_ring(ui, rect);
        }

        // (Under the author's first message there's no name to put it beside:
        // it stands where the time shows on hover.)
        if grouped && !(hovered || focused) {
            if let Some(n) = self.said_times(m) {
                repeat_chip(ui, t, pos2(rect.left() + 36.0, top + 12.0), n);
            }
        }
        if hovered || focused {
            let frame = ui.ctx().cumulative_pass_nr();
            ui.data_mut(|d| d.insert_temp(egui::Id::new("chat_hover_msg"), (m.id, frame)));
            if grouped && !is_system(m) {
                let at = ui.painter().text(
                    pos2(rect.left() + 36.0, top + 12.0),
                    Align2::CENTER_CENTER,
                    short_time(&m.timestamp),
                    FontId::proportional(10.5),
                    t.text_muted,
                );
                whole_date(ui.interact(at, egui::Id::new(("gutter_time", m.id.0)), Sense::hover()), m);
            }
            // Painted + interacted by hand: `ui.put` would move the layout
            // cursor back up and make the following messages overlap.
            // (Not while picking messages: it would sit on the circle.)
            let taken = !self.picking && !picked && self.hover_toolbar_ui(ui, m, rect, me, actions);
            // (Not when the author's name / avatar took it for the member menu.)
            if hovered && !taken && ui.input(|i| i.pointer.secondary_clicked()) && !actions.iter().any(|a| matches!(a, UiAction::MemberMenu { .. } | UiAction::ThreadMenu(..))) {
                let pos = ui.input(|i| i.pointer.interact_pos()).unwrap_or(rect.center());
                actions.push(UiAction::OpenContext { channel: m.channel_id, msg: m.id, pos });
            }
            // Discord's Alt + click: unread from this message. Not on what takes
            // clicks itself (links, buttons, names, pictures: the pointing hand),
            // nor with Ctrl (AltGr) or Shift held.
            let alt_click = hovered && ui.input(|i| {
                let k = i.modifiers;
                i.pointer.primary_clicked() && k.alt && !k.ctrl && !k.shift && !k.command
            });
            if alt_click && !on_toolbar && m.is_live() && ui.ctx().output(|o| o.cursor_icon) != CursorIcon::PointingHand {
                actions.push(UiAction::MarkUnreadFrom { channel: m.channel_id, msg: m.id });
            }
        }
    }

    /// A message as the chat shows it, without what the chat puts round it
    /// (the gap above, the hover colour, the toolbar): a reply's quote, the
    /// avatar, name and time unless it's `grouped` with the one above, what
    /// was written and everything that came with it.
    pub(super) fn message_shown(&self, ui: &mut Ui, m: &Message, grouped: bool, compact: bool, editing: &mut Option<EditState>, actions: &mut Vec<UiAction>) {
        let t = &self.theme;
        // (In a list, that is: of a covered chat itself nothing is drawn.)
        if self.chat_covered(m.channel_id) {
            return super::chat_cover::covered_message(ui, t);
        }
        let full_w = ui.available_width();
        let left = ui.max_rect().left();

        let deleted_text = m.meta.deleted && m.meta.deleted_style == DeletedStyle::Text;
        let (color, forced) = if deleted_text || m.meta.failed {
            (t.danger, true)
        } else if m.meta.pending {
            (t.text_muted, true)
        } else {
            (t.text_normal, false)
        };

        // Reply preview, joined to the avatar by Discord's curved "spine".
        if m.kind == 19 {
            let row = super::within_width(ui, |ui| ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.add_space(if compact { 64.0 } else { 72.0 });
                // (A reply only you can see names its message without carrying it.)
                let referenced = m.referenced_message.as_deref().or_else(|| m.message_reference.as_ref().and_then(|x| x.message_id).and_then(|id| self.store.message(m.channel_id, id)));
                match referenced {
                    Some(r) => {
                        if compact || self.store.shunned(r.author.id).0 {
                            super::quote_line::reply_badge(ui, t);
                        } else {
                            let (rect, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                            paint_avatar(ui, rect, Some(r.author.avatar_or_default(32)), r.display_name());
                        }
                        // "@name" only when the reply pinged its author, like Discord.
                        let pinged = m.mentions.iter().any(|u| u.id == r.author.id);
                        let rname = self.author_name(r);
                        let label = if pinged { format!("@{rname}") } else { rname };
                        let label = Label::new(RichText::new(label).font(self.author_font(r, crate::style::medium(14.0))).color(self.name_color(r).gamma_multiply(0.64))).sense(Sense::click());
                        // (Dimmed like the plain colour; it slides while the reply is hovered.)
                        let gradient = self.name_gradient(r).map(|g| g.faded(0.64));
                        let name = super::role_style::label(ui, label, Some(false), gradient, gradient.is_some() && message_hovered(ui, m.id))
                            .on_hover_cursor(CursorIcon::PointingHand);
                        if name.clicked() {
                            let at = name.interact_pointer_pos().unwrap_or(name.rect.right_top());
                            actions.push(UiAction::OpenProfile { user: Box::new(r.author.clone()), guild: self.guild_of(m), pos: at + vec2(12.0, -40.0) });
                        }
                        if let Some((tag, badge)) = r.author.server_tag() {
                            if let (Some(pos), Some(guild)) = (self.tag_chip(ui, &tag, badge), r.author.server_tag_guild()) {
                                actions.push(UiAction::OpenTag { guild, pos });
                            }
                        }
                        // Rencord's ReplyTimestamp: when the quoted message was sent.
                        if self.rencord.enabled(rencord::plugins::vencord_ui::REPLY_TIMESTAMP_ID).is_some() && !r.timestamp.is_empty() {
                            ui.add(Label::new(RichText::new(&*format_timestamp(&r.timestamp)).font(crate::style::medium(12.0)).color(t.text_muted)).selectable(false));
                        }
                        // Clicked, it jumps to the original (and flashes it).
                        if self.reply_quote(ui, r).clicked() {
                            let target = m.message_reference.as_ref().and_then(|x| x.message_id).unwrap_or(r.id);
                            actions.push(UiAction::JumpTo { channel: m.channel_id, msg: target });
                        }
                    }
                    None => {
                        super::quote_line::reply_badge(ui, t);
                        ui.label(RichText::new(crate::i18n::tr("Original message was deleted")).family(crate::style::markup_family(false, true)).size(14.0).color(t.text_muted));
                    }
                }
            }));
            if !compact {
                reply_spine(ui, left, row.response.rect, t.interactive_muted);
            }
        } else if let Some((user, name)) = m.interaction_metadata.as_ref().filter(|_| matches!(m.kind, 20 | 23)).and_then(|i| Some((i.user.as_ref()?, i.name.as_deref()?))) {
            // A command's answer: Discord's "VR used /remind" above it, where a
            // reply's quote would be, joined by the same spine.
            let row = super::within_width(ui, |ui| ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.add_space(if compact { 64.0 } else { 72.0 });
                ui.set_height(18.0);
                let (rect, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                paint_avatar(ui, rect, Some(user.avatar_or_default(32)), user.display_name());
                let guild = self.guild_of(m);
                let member = guild.and_then(|g| self.store.members.get(&(g, user.id)));
                let shown = self
                    .store
                    .nick_in(guild, Some(m.channel_id), user.id)
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| crate::streamer::name(user).into_owned());
                let role = member.filter(|_| super::ROLE_COLORS.load(std::sync::atomic::Ordering::Relaxed) == 0).and_then(|i| self.store.role_color(guild, &i.roles));
                let name_color = role.map_or(t.header_primary, |c| Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8));
                // (A context menu command goes by its name alone.)
                let command = if m.kind == 20 { format!("/{name}") } else { name.to_string() };
                for piece in placeholders(&crate::i18n::tr("{user} used {command}")) {
                    match piece {
                        Ok("user") => {
                            let label = Label::new(RichText::new(&shown).font(crate::style::medium(14.0)).color(name_color.gamma_multiply(0.64))).selectable(false).sense(Sense::click());
                            let r = ui.add(label).on_hover_cursor(CursorIcon::PointingHand);
                            if r.clicked() {
                                let at = r.interact_pointer_pos().unwrap_or(r.rect.right_top());
                                actions.push(UiAction::OpenProfile { user: Box::new(user.clone()), guild, pos: at + vec2(12.0, -40.0) });
                            }
                        }
                        Ok(_) => {
                            let label = Label::new(RichText::new(&command).font(crate::style::medium(14.0)).color(t.text_link.gamma_multiply(0.64))).selectable(false).sense(Sense::click());
                            let r = ui.add(label).on_hover_cursor(CursorIcon::PointingHand);
                            if r.hovered() {
                                ui.painter().hline(r.rect.x_range(), r.rect.bottom() - 2.0, Stroke::new(1.0_f32, t.text_link.gamma_multiply(0.64)));
                            }
                            if r.clicked() && m.kind == 20 {
                                actions.push(UiAction::UseCommand(name.to_string()));
                            }
                        }
                        Err(text) => {
                            let text = text.trim();
                            if !text.is_empty() {
                                ui.add(Label::new(RichText::new(text).size(14.0).color(t.text_normal)).selectable(false));
                            }
                        }
                    }
                }
            }));
            if !compact {
                reply_spine(ui, left, row.response.rect, t.interactive_muted);
            }
        }

        if compact {
            super::within_width(ui, |ui| self.compact_row(ui, m, color, forced, editing, actions));
        } else {
        // (The avatar column's middle: a grouped message has no avatar, but
        // its thread still gets the spine.)
        let (mut avatar, mut spine_x, mut thread_card) = (None, None, None);
        super::within_width(ui, |ui| ui.horizontal_top(|ui| {
            ui.add_space(16.0);
            let open_profile = |resp: &Response, actions: &mut Vec<UiAction>| {
                // AutoMod alerts come from Discord's system "user": no profile.
                if m.kind == 24 {
                    return;
                }
                // Pressing a name / avatar fetches the profile ahead of the click.
                if super::pressed_with_mouse(resp) {
                    self.profiles_wanted.borrow_mut().push((m.author.id, self.guild_of(m), ProfilePlace::Card));
                }
                if resp.clicked() {
                    let at = resp.interact_pointer_pos().unwrap_or(resp.rect.right_top());
                    actions.push(UiAction::OpenProfile { user: Box::new(m.author.clone()), guild: self.guild_of(m), pos: at + vec2(12.0, -40.0) });
                }
                self.author_menu(m, self.guild_of(m), resp, actions);
            };
            let system = is_system(m);
            if system {
                // The gutter icon, level with the 22 px line.
                let (rect, _) = ui.allocate_exact_size(vec2(40.0, 22.0), Sense::hover());
                let kind = if m.kind == 3 && call_text(m, "", self.store.me_id()).1 { MISSED_CALL } else { m.kind };
                system_icon(ui, t, kind, rect);
            } else if grouped {
                let (gutter, _) = ui.allocate_exact_size(vec2(40.0, 1.0), Sense::hover());
                spine_x = Some(gutter.center().x);
            } else {
                let (rect, resp) = ui.allocate_exact_size(vec2(40.0, 40.0), Sense::click());
                avatar = Some(rect);
                spine_x = Some(rect.center().x);
                // Like Discord: an animated avatar and decoration play while the
                // message is hovered (last frame's hover: the row's size isn't
                // known until it's laid out).
                let frame = ui.ctx().cumulative_pass_nr();
                let playing = ui.data(|d| d.get_temp::<(Id, u64)>(egui::Id::new("chat_hover_msg"))).is_some_and(|(id, f)| id == m.id && f + 2 >= frame);
                let mut dimmed = ui.new_child(egui::UiBuilder::new().max_rect(rect));
                if self.shows_timed_out(m) {
                    dimmed.multiply_opacity(0.5);
                }
                paint_avatar(&dimmed, rect, Some(super::avatar_uri(&m.author, 80, playing)), m.display_name());
                if let Some(deco) = super::decoration_uri(&m.author, playing) {
                    egui::Image::new(deco).paint_at(&dimmed, rect.expand(rect.width() * 0.1));
                }
                super::a11y(&resp, egui::WidgetType::Button, m.display_name());
                open_profile(&resp.on_hover_cursor(CursorIcon::PointingHand), actions);
            }
            // Discord's text starts 72 px in: 16 + 40 + 16 (the row's 8 px item
            // spacing is half of that last gap).
            ui.add_space(16.0 - ui.spacing().item_spacing.x);
            ui.vertical(|ui| {
                ui.set_max_width((full_w - 72.0 - TEXT_RIGHT).max(100.0));
                ui.spacing_mut().item_spacing.y = 3.0;
                if !grouped && !system {
                    let time = RichText::new(&*format_timestamp(&m.timestamp)).font(crate::style::medium(12.0)).color(t.text_muted);
                    let time_below = super::within_width(ui, |ui| ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        self.timed_out_icon(ui, m);
                        // Their Nitro display-name font (Discord's chat shows the font
                        // with the role colour; the effects are for profiles).
                        let name_font = self.author_font(m, crate::style::medium(text_px()));
                        let (shown, also) = self.header_names(m);
                        // (In the chat it's selected along with the messages.)
                        let selectable = super::selection::collecting(ui.ctx()).then_some(false);
                        let name = self
                            .name_label(ui, m, Label::new(RichText::new(shown.as_str()).font(name_font).color(self.name_color(m))).truncate().sense(Sense::click()), selectable)
                            .on_hover_cursor(CursorIcon::PointingHand);
                        super::selection::whole(ui, name.rect, shown, egui::Id::new(("selected_author", m.id.0)), m.id.0, super::selection::HEADER);
                        open_profile(&name, actions);
                        if let Some(also) = also {
                            ui.label(RichText::new(format!("({also})")).size(text_px() * 0.85).color(self.theme.text_muted));
                        }
                        self.role_dot(ui, m);
                        if let Some((tag, badge)) = m.author.server_tag() {
                            if let (Some(pos), Some(guild)) = (self.tag_chip(ui, &tag, badge), m.author.server_tag_guild()) {
                                actions.push(UiAction::OpenTag { guild, pos });
                            }
                        }
                        if let Some(url) = self.store.role_icon(self.guild_of(m), self.author_role_ids(m)) {
                            ui.add(egui::Image::new(url).fit_to_exact_size(vec2(20.0, 20.0)));
                        }
                        super::bot_badge(ui, t, &m.author);
                        self.op_badge(ui, m);
                        if let Some(e) = self.rencord.enabled("PlatformIndicators").filter(|e| e.settings.bool("messages")) {
                            if let Some(p) = self.store.presences.get(&m.author.id) {
                                super::platform_indicators_ui(ui, &p.client_status, e.settings.bool("colorMobileIndicator"), t.text_muted);
                            }
                        }
                        self.timeout_mark(ui, m);
                        ui.add_space(2.0);
                        // No room left for the time (a narrow panel): it goes on
                        // the next line, as Discord's wraps.
                        let width = ui.painter().layout_no_wrap(time.text().to_owned(), crate::style::medium(12.0), t.text_muted).size().x;
                        let below = width > ui.available_width();
                        if !below {
                            message_time(ui, m, time.clone(), t.text_muted);
                        }
                        below
                    }).inner);
                    if time_below {
                        ui.horizontal(|ui| message_time(ui, m, time, t.text_muted));
                    }
                    // Discord's header line is 22 px: the text follows 2 px sooner.
                    ui.add_space(-2.0);
                }
                thread_card = self.message_body(ui, m, color, forced, editing, actions);
            });
        }));
        // Discord's spine down into the thread's card: from where the
        // message's accessories begin, below the avatar if there is one.
        if let (Some(x0), Some((accessories_top, card))) = (spine_x, thread_card) {
            let top = avatar.map_or(accessories_top, |av: Rect| accessories_top.max(av.bottom() + 4.0));
            let middle = card.center().y;
            super::spine::bend(ui, pos2(x0, top.min(middle - 7.0)), pos2(card.left() - 4.0, middle), self.theme.interactive_muted);
        }
        }
    }

    /// AutoMod's messages (type 24), drawn like Discord's: a raid alert card
    /// ("Unusual Mention Activity Detected", what it did, Remove
    /// Restrictions / Configure Settings), or "AutoMod has blocked a message"
    /// with the blocked text and the rule. False if it isn't one RustCord knows.
    fn automod_ui(&self, ui: &mut Ui, m: &Message, actions: &mut Vec<UiAction>) -> bool {
        let t = &self.theme;
        let Some(e) = m.embeds.first() else { return false };
        let field = |name: &str| e.fields.iter().find(|f| f.name == name).map(|f| f.value.as_str()).filter(|v| !v.is_empty());
        let guild = self.guild_of(m);
        let card = |ui: &mut Ui, add: &mut dyn FnMut(&mut Ui)| {
            Frame::none().fill(t.bg_secondary).stroke(Stroke::new(1.0_f32, t.border_subtle)).rounding(8.0).inner_margin(Margin::same(12.0)).show(ui, |ui| {
                ui.set_max_width(ui.available_width().min(520.0));
                ui.spacing_mut().item_spacing.y = 4.0;
                add(ui);
            });
        };
        match e.kind.as_deref() {
            Some("auto_moderation_notification") => {
                let kind = field("notification_type").unwrap_or("");
                let (title, body) = match kind {
                    "mention_raid" => (crate::i18n::tr("Unusual Mention Activity Detected"), crate::i18n::tr("We're restricting some messages due to a potential mention raid.")),
                    "raid" | "join_raid" => (crate::i18n::tr("Unusual Join Activity Detected"), crate::i18n::tr("We've noticed a lot of new members joining at once. This may be a raid.")),
                    "dm_raid" => (crate::i18n::tr("Unusual DM Activity Detected"), crate::i18n::tr("We've noticed members of this server sending a lot of DMs. This may be spam.")),
                    "activity_alerts_enabled" => (crate::i18n::tr("Activity Alerts Enabled"), crate::i18n::tr("AutoMod will post here when it notices unusual activity in the server.")),
                    "interaction_blocked" => (crate::i18n::tr("Interaction Blocked"), crate::i18n::tr("AutoMod blocked an app's response in this server.")),
                    _ => (crate::i18n::tr("AutoMod Alert"), ""),
                };
                let when = field("raid_datetime")
                    .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                    .or_else(|| chrono::DateTime::parse_from_rfc3339(&m.timestamp).ok())
                    .map(|d| super::relative_time(d.timestamp() - chrono::Utc::now().timestamp()));
                card(ui, &mut |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let (r, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
                        // Discord's ⊘ "restricted" mark.
                        ui.painter().circle_stroke(r.center(), 6.5, Stroke::new(2.0_f32, t.danger));
                        ui.painter().line_segment([r.center() + vec2(-4.5, 4.5), r.center() + vec2(4.5, -4.5)], Stroke::new(2.0_f32, t.danger));
                        ui.label(bold(title).size(15.0).color(t.header_primary));
                    });
                    if let Some(w) = &when {
                        ui.label(RichText::new(w).size(12.0).color(t.text_muted));
                    }
                    if !body.is_empty() {
                        ui.label(RichText::new(body).size(14.0).color(t.text_normal));
                    } else if !kind.is_empty() {
                        ui.label(RichText::new(kind.replace('_', " ")).size(14.0).color(t.text_normal));
                    }
                    let manage = guild.is_some_and(|g| self.store.has_perm(g, discord::model::permissions::MANAGE_GUILD));
                    if let (Some(g), true) = (guild, manage) {
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            let button = |ui: &mut Ui, label: &str| Button::secondary(label).size(Size::Sm).show(ui, t);
                            if kind == "mention_raid" && button(ui, crate::i18n::tr("Remove Restrictions")).clicked() {
                                actions.push(UiAction::AutoMod { guild: g, clear_raid: true });
                            }
                            if button(ui, crate::i18n::tr("Configure Settings")).clicked() {
                                actions.push(UiAction::AutoMod { guild: g, clear_raid: false });
                            }
                        });
                    }
                });
                true
            }
            Some("auto_moderation_message") => {
                let channel = field("channel_id").and_then(|c| c.parse::<u64>().ok()).and_then(|c| self.store.channels.get(&Id(c)));
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.label(RichText::new(icon::SHIELD).font(icon_font(14.0)).color(t.text_muted));
                    let text = match channel {
                        Some(c) => crate::i18n::trf("AutoMod has blocked a message in #{channel}", &[("channel", &Store::channel_label(c))]),
                        None => crate::i18n::tr("AutoMod has blocked a message").to_string(),
                    };
                    ui.label(RichText::new(text).size(14.0).color(t.text_muted));
                });
                card(ui, &mut |ui| {
                    if let Some(d) = e.description.as_deref().filter(|d| !d.is_empty()) {
                        self.render_markdown(ui, m, d, t.text_normal, false, actions);
                    }
                    let mut facts = Vec::new();
                    if let Some(r) = field("rule_name") {
                        facts.push(crate::i18n::trf("Rule: {rule}", &[("rule", &r)]));
                    }
                    if let Some(k) = field("keyword") {
                        facts.push(crate::i18n::trf("Keyword: {keyword}", &[("keyword", &k)]));
                    }
                    if let Some(s) = field("timeout_duration").and_then(|s| s.parse::<u64>().ok()) {
                        facts.push(crate::i18n::trf("Timed out for {duration}", &[("duration", &if s >= 3600 { format!("{}h", s / 3600) } else { format!("{}m", (s / 60).max(1)) })]));
                    }
                    if !facts.is_empty() {
                        ui.add_space(4.0);
                        ui.label(RichText::new(facts.join("  •  ")).size(12.5).color(t.text_muted));
                    }
                });
                true
            }
            _ => false,
        }
    }

    /// A message's content and accessories; the card of a thread started
    /// from it comes back with where the accessories begin, for the spine
    /// joining it to the avatar column.
    fn message_body(
        &self,
        ui: &mut Ui,
        m: &Message,
        color: Color32,
        forced: bool,
        editing: &mut Option<EditState>,
        actions: &mut Vec<UiAction>,
    ) -> Option<(f32, Rect)> {
        let t = &self.theme;
        if m.loading() {
            answer_awaited(ui, t, m);
            return None;
        }
        // FakeNitro: links to emoji and stickers drawn as them.
        let mut fake = self.fake_nitro_view(m);
        let translation = self.translator.get(m.id, &m.content);

        if let Some(es) = editing.as_mut().filter(|e| e.msg == m.id) {
            let id = super::mentions::edit_id(m.id);
            let has_focus = ui.memory(|mem| mem.has_focus(id));
            let save = has_focus && self.compose.remove_attachment.is_none() && ui.input_mut(|i| !i.modifiers.shift && i.consume_key(Modifiers::NONE, Key::Enter));
            let mut cancel = self.compose.remove_attachment.is_none() && ui.input(|i| i.key_pressed(Key::Escape));
            // Emoji show as pictures and mentions as pills, as in the message box.
            let picked = &self.compose.picked;
            let frame = Frame::none()
                .fill(t.input_bg)
                .rounding(8.0)
                .inner_margin(Margin::symmetric(12.0, 8.0))
                .show(ui, |ui| {
                    let caret_before = if has_focus { delete_whole_atom(ui, id, &mut es.text, picked) } else { None };
                    let mut layouter = |ui: &Ui, text: &str, wrap: f32| {
                        let job = composer_layout(ui, t, text, picked, FontId::proportional(text_px()), t.text_normal, wrap);
                        ui.fonts(|f| f.layout_job(job))
                    };
                    let pills = ui.painter().add(Shape::Noop);
                    let rtl_selection = ui.painter().add(Shape::Noop);
                    let mut out = TextEdit::multiline(&mut es.text)
                        .id(id)
                        .frame(false)
                        .desired_rows(1)
                        .desired_width(f32::INFINITY)
                        .font(FontId::proportional(text_px()))
                        .layouter(&mut layouter)
                        .show(ui);
                    super::slash::keep_keys(ui, id);
                    paint_composer_pills(ui, t, pills, &out, &es.text, picked);
                    paint_rtl_selection(ui, rtl_selection, &out);
                    keep_caret_off_atoms(ui, id, &mut out, &es.text, picked, caret_before.map(|r| r.primary.index));
                    paint_composer_emoji(ui, &out.galley, out.galley_pos, out.text_clip_rect, &es.text, &|_| egui::Vec2::ZERO);
                    super::format_bar::floating(ui, &out, id, &mut es.text, usize::MAX);
                    if es.focus {
                        out.response.request_focus();
                        es.focus = false;
                    }
                });
            es.rect = Some(frame.response.rect);
            let mut save_click = false;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                ui.label(RichText::new(crate::i18n::tr("escape to")).size(11.5).color(t.text_muted));
                cancel |= ui.link(RichText::new(crate::i18n::tr("cancel")).size(11.5)).on_hover_cursor(egui::CursorIcon::PointingHand).clicked();
                ui.label(RichText::new(crate::i18n::tr("• enter to")).size(11.5).color(t.text_muted));
                save_click = ui.link(RichText::new(crate::i18n::tr("save")).size(11.5)).on_hover_cursor(egui::CursorIcon::PointingHand).clicked();
            });
            if save || save_click {
                actions.push(UiAction::SaveEdit);
            } else if cancel {
                actions.push(UiAction::CancelEdit);
            }
        } else {
            if m.meta.edits_inline {
                for past in &m.meta.edit_history {
                    self.edited_suffix.set(true);
                    self.render_markdown(ui, m, &past.content, t.text_muted, true, actions);
                    if self.edited_suffix.take() {
                        ui.label(RichText::new(crate::i18n::tr("(edited)")).size(10.5).color(t.text_muted));
                    }
                }
            }
            if m.kind == 24 && self.automod_ui(ui, m, actions) {
                return None;
            }
            let mut edited_shown = false;
            if matches!(m.kind, 18 | 46 | FRIEND_REQUEST_ACCEPTED) {
                self.rich_system_message(ui, m, actions);
            } else if m.kind == 6 {
                self.pin_notice(ui, m, actions);
            } else if let Some(sys) = self.system_line(m) {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    match sys.split_once(system_lines::WHO) {
                        Some((start, rest)) => {
                            if !start.is_empty() {
                                ui.label(RichText::new(start).size(text_px()).color(t.text_muted));
                            }
                            // The name opens their profile, as in a normal message
                            // ("X joined the server", "X boosted…", "X started a call").
                            let name = self
                                .name_label(
                                    ui,
                                    m,
                                    Label::new(RichText::new(self.author_name(m)).font(self.author_font(m, crate::style::medium(text_px()))).color(self.name_color(m))).sense(Sense::click()),
                                    Some(false),
                                )
                                .on_hover_cursor(CursorIcon::PointingHand);
                            if name.hovered() {
                                let y = name.rect.bottom() - 2.0;
                                ui.painter().hline(name.rect.x_range(), y, Stroke::new(1.0_f32, self.name_color(m)));
                            }
                            if name.clicked() && m.kind != 24 {
                                let at = name.interact_pointer_pos().unwrap_or(name.rect.left_bottom());
                                actions.push(UiAction::OpenProfile { user: Box::new(m.author.clone()), guild: self.guild_of(m), pos: at + vec2(12.0, -40.0) });
                            }
                            ui.label(RichText::new(rest).size(text_px()).color(t.text_muted));
                        }
                        None => {
                            ui.label(RichText::new(&sys).size(text_px()).color(t.text_muted));
                        }
                    }
                    ui.add_space(4.0);
                    ui.label(RichText::new(&*format_timestamp(&m.timestamp)).font(crate::style::medium(12.0)).color(t.text_muted));
                });
                if m.kind == 7 {
                    self.greet_button(ui, m, actions);
                }
            } else if !m.content.is_empty() && (fake.as_ref().is_some_and(|f| f.text.is_some()) || !link_only_media(m) || self.rencord.enabled(rencord::plugins::image_link::ID).is_some()) {
                // "(edited)" goes at the end of the text, when it ends in a line of text.
                self.edited_suffix.set(m.edited_timestamp.is_some());
                let fake_text = fake.as_mut().and_then(|f| f.text.take());
                match translation {
                    // The Translate plugin's translation, in the text's place.
                    Some((crate::translate::State::Done { text, .. }, false)) => self.render_markdown(ui, m, text, color, forced, actions),
                    _ => {
                        *self.fake_nitro_text.borrow_mut() = fake_text;
                        self.render_markdown(ui, m, &m.content, color, forced, actions);
                    }
                }
                edited_shown = m.edited_timestamp.is_some() && !self.edited_suffix.take();
            }
            if let Some((state, below)) = translation {
                self.translation_ui(ui, m, state, below, actions);
            }

            // Forwarded message: a bar beside "Forwarded", all it holds and
            // where it's from.
            if m.is_forward() {
                for (i, held) in m.message_snapshots.iter().enumerate() {
                    let s = &held.message;
                    let inner = ui.horizontal_top(|ui| {
                        ui.add_space(16.0);
                        ui.vertical(|ui| {
                            ui.set_max_width(ui.available_width().min(560.0));
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                ui.label(RichText::new(icon::FORWARD).font(icon_font(16.0)).color(t.text_muted));
                                ui.label(RichText::new(crate::i18n::tr("Forwarded")).family(crate::style::markup_family(false, true)).size(14.0).color(t.text_muted));
                            });
                            if !s.content.is_empty() && !link_only_media(s) {
                                self.render_markdown(ui, s, &s.content, t.text_normal, false, actions);
                            }
                            // (Discord forwards one message.)
                            if let (0, (_, Some(keys))) = (i, self.invites.of(m)) {
                                self.invite_cards(ui, m, &keys, actions);
                            }
                            self.attachments_ui(ui, &s.attachments, self.sensitive_mask(m), (m.channel_id, m.id), actions);
                            for sticker in &s.sticker_items {
                                self.sticker_ui(ui, s, sticker, false, actions);
                            }
                            self.embeds_ui(ui, s, actions);
                            self.components_ui(ui, s, &s.components, actions);
                            // Discord's: the time today, "Yesterday at …", a weekday within the week.
                            let when = crate::dates::cached_iso(&s.timestamp, Shown::Relative(Relative::Recent));
                            super::forward_source::show(ui, t, &self.store, m.message_reference.as_ref(), self.guild_of(m), &when);
                        });
                    });
                    let r = inner.response.rect;
                    ui.painter().rect_filled(Rect::from_min_size(r.min, vec2(4.0, r.height())), 2.0, t.border_subtle);
                }
            }
            if m.meta.uploading > 0 {
                ui.horizontal(|ui| {
                    ui.spinner();
                    let n = m.meta.uploading;
                    ui.label(RichText::new(if n == 1 { crate::i18n::tr("Uploading 1 file…").to_string() } else { crate::i18n::trf("Uploading {n} files…", &[("n", &n)]) }).color(t.text_muted));
                });
            }
            if let Some(out) = m.meta.outgoing.as_deref().filter(|_| m.meta.failed) {
                for file in &out.uploads {
                    ui.add(Label::new(RichText::new(&file.filename).color(t.danger)).truncate());
                }
            }

            // (Without text, "(edited)" goes under the embeds and buttons.)
            let edited = !edited_shown && ((m.edited_timestamp.is_some() && !m.content.is_empty()) || !m.meta.edit_history.is_empty());
            if edited || m.meta.deleted || m.meta.failed {
                ui.horizontal_wrapped(|ui| {
                    if edited {
                        self.edited_label(ui, m);
                    }
                    if m.meta.deleted {
                        ui.label(RichText::new(crate::i18n::tr("(deleted)")).size(10.5).color(t.danger));
                    }
                    if m.meta.failed {
                        ui.label(RichText::new(crate::i18n::tr("Message Failed to Send")).size(11.5).color(t.danger));
                        if m.meta.outgoing.is_some() && ui.link(crate::i18n::tr("Retry")).clicked() {
                            actions.push(UiAction::RetrySend(m.channel_id, m.id));
                        }
                        if ui.link(crate::i18n::tr("Delete")).clicked() {
                            actions.push(UiAction::DiscardSend(m.channel_id, m.id));
                        }
                    }
                });
            }
        }

        // Discord's thread spine starts where the accessories do.
        let accessories_top = ui.cursor().top();
        // Invite cards come before attachments, as on Discord web.
        if let (Some(keys), _) = self.invites.of(m) {
            self.invite_cards(ui, m, &keys, actions);
        }
        if let Some(codes) = self.invites.gifts_of(m) {
            self.gift_cards(ui, m, &codes, actions);
        }
        // (FakeNitro draws GIF uploads that are stickers as stickers.)
        let sticker_files = fake.as_ref().map(|f| &f.sticker_files).filter(|s| !s.is_empty());
        if editing.as_ref().is_some_and(|e| e.msg == m.id && e.channel == m.channel_id) && Some(m.author.id) == self.store.me_id() {
            let busy = self.compose.removing.iter().any(|(_, _, msg, _)| *msg == m.id);
            for a in m.attachments.iter().filter(|a| !sticker_files.is_some_and(|s| s.contains(&a.id))) {
                ui.push_id(("edit_attachment", a.id), |ui| {
                    ui.horizontal_top(|ui| {
                        let (rect, r) = ui.allocate_exact_size(vec2(28.0, 28.0), if busy { Sense::hover() } else { Sense::click() });
                        let hovered = !busy && r.hovered();
                        ui.painter().rect_filled(rect, 6.0, if hovered { t.danger } else { t.bg_secondary });
                        super::paint_icon(ui.painter(), rect.shrink(7.0), icon::CLOSE, if hovered { Color32::WHITE } else { t.interactive_normal });
                        if !busy {
                            super::a11y(&r, egui::WidgetType::Button, crate::i18n::trf("Remove Attachment {name}", &[("name", &a.filename)]));
                            if r.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(crate::i18n::tr("Remove Attachment")).clicked() {
                                actions.push(UiAction::RemoveAttachment(m.channel_id, m.id, a.id));
                            }
                        }
                        ui.vertical(|ui| self.attachments_ui(ui, std::slice::from_ref(a), self.sensitive_mask(m), (m.channel_id, m.id), actions));
                    });
                });
            }
        } else {
            match sticker_files {
                Some(s) => {
                    let files: Vec<Attachment> = m.attachments.iter().filter(|a| !s.contains(&a.id)).cloned().collect();
                    self.attachments_ui(ui, &files, self.sensitive_mask(m), (m.channel_id, m.id), actions);
                }
                None => self.attachments_ui(ui, &m.attachments, self.sensitive_mask(m), (m.channel_id, m.id), actions),
            }
        }

        // Stickers (and FakeNitro's, after them).
        let fake_stickers = fake.as_ref().map_or(&[][..], |f| f.stickers.as_slice());
        for (s, faked) in m.sticker_items.iter().map(|s| (s, false)).chain(fake_stickers.iter().map(|s| (s, true))) {
            self.sticker_ui(ui, m, s, faked, actions);
        }

        // Poll.
        if let Some(poll) = &m.poll {
            ui.add_space(4.0);
            self.poll_ui(ui, m, poll, actions);
        }

        // Embeds (a poll result's data embed is drawn as its card instead).
        self.embeds_ui(ui, m, actions);

        // A game or Spotify invite.
        self.activity_invite_ui(ui, m, actions);

        // Buttons, select menus and Components V2 layout.
        self.components_ui(ui, m, &m.components, actions);

        // Reactions (a new one pops in: see message_motion).
        let reactions_shown = self.discord_setting("render_reactions", true);
        let (now, popping) = (ui.input(|i| i.time), reactions_shown && super::message_motion::live());
        if popping {
            let keys = m.reactions.iter().map(|r| super::message_motion::emoji_key(&r.emoji));
            self.message_motion.borrow_mut().note_reactions(m.id, keys, ui.ctx().cumulative_pass_nr(), now);
        }
        // (A forum post's first message has its reactions on the post's bar.)
        let on_bar = m.id == m.channel_id && self.is_post(m.channel_id);
        if !m.reactions.is_empty() && reactions_shown && !on_bar {
            ui.add_space(2.0);
            // (The message so far, as wide as the chat.)
            let message = ui.min_rect().with_max_x(ui.max_rect().right());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                // As Discord: a reaction's Super Reactions get their own
                // chip, before the plain ones.
                let chips = m.reactions.iter().flat_map(|r| [(r, true), (r, false)]).filter(|(r, burst)| if *burst { r.count_details.burst > 0 } else { r.normal_count() > 0 });
                for (r, burst) in chips {
                    let pop = popping.then(|| self.message_motion.borrow().pop(m.id, super::message_motion::emoji_key(&r.emoji), now)).flatten();
                    let chip = self.reaction_chip(ui, r, burst, pop);
                    if burst && popping {
                        let playing = self.message_motion.borrow_mut().bursting(m.id, super::message_motion::emoji_key(&r.emoji), chip.hovered(), now);
                        if let (Some(t), Some(picture)) = (playing, reaction_picture(&r.emoji, 48)) {
                            let emoji = Rect::from_center_size(pos2(chip.rect.left() + 17.0, chip.rect.center().y), vec2(20.0, 20.0));
                            super::super_reactions::paint_burst(ui, emoji, &picture, &r.burst_colors, t);
                        }
                    }
                    if chip.secondary_clicked() {
                        let frame = ui.ctx().cumulative_pass_nr();
                        ui.data_mut(|d| d.insert_temp(egui::Id::new("reaction_context"), (m.id, frame, r.emoji.clone())));
                    }
                    if chip.clicked() {
                        actions.push(UiAction::React { channel: m.channel_id, msg: m.id, emoji: r.emoji.clone(), burst, location: crate::backend::react_from::INLINE });
                    }
                    let count = if burst { r.count_details.burst } else { r.normal_count() };
                    if chip.hovered() {
                        actions.push(UiAction::FetchReactors { channel: m.channel_id, msg: m.id, emoji: r.emoji.clone(), count, burst });
                    }
                    self.reactors_tooltip(chip, ui.id(), m, r, burst, actions);
                }
                // Discord's "Add Reaction" smiley after the last one, while
                // the pointer is on the message. Its place is always kept, so
                // nothing moves as it comes and goes.
                if self.can_add_reactions(m.channel_id) {
                    let (r, b) = ui.allocate_exact_size(vec2(26.0, 30.0), Sense::click());
                    if self.context_menu.is_none() && (b.has_focus() || eframe::pointer_over(ui, message.with_max_y(ui.min_rect().bottom() + 2.0))) {
                        ui.painter().text(r.center(), Align2::CENTER_CENTER, icon::EMOJI, icon_font(16.0), if b.hovered() { t.interactive_hover } else { t.interactive_normal });
                        if b.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(crate::i18n::tr("Add Reaction")).clicked() {
                            actions.push(UiAction::OpenPicker { channel: m.channel_id, msg: m.id, pos: r.right_top() });
                        }
                    }
                }
            });
        }

        // The thread started from this message (it has the message's id).
        const HAS_THREAD: u64 = 1 << 5;
        let thread = (m.flags & HAS_THREAD != 0).then(|| self.store.channels.get(&m.id)).flatten().filter(|c| channel_kind::is_thread(c.kind))?;
        ui.add_space(4.0);
        Some((accessories_top, self.thread_card(ui, Some(thread.id), &Store::channel_label(thread), actions)))
    }

    /// A sticker under `m`; `faked`: one of FakeNitro's.
    fn sticker_ui(&self, ui: &mut Ui, m: &Message, s: &StickerItem, faked: bool, actions: &mut Vec<UiAction>) {
        let t = &self.theme;
        let (rect, resp) = ui.allocate_exact_size(vec2(160.0, 160.0), egui::Sense::click());
        let open = self.sticker_popout.as_ref().is_some_and(|p| p.sticker.id == s.id && p.message == m.id);
        if open {
            // Where it is this frame: the popout follows it while scrolling.
            let frame = ui.ctx().cumulative_pass_nr();
            ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new("sticker_popout_anchor"), (rect, frame)));
        }
        if ui.is_rect_visible(rect) {
            // Discord's "Play sticker animations": 0 always, 1 on hover, 2
            // never. "On hover" stickers also play while their popout is
            // open (Discord's isInteracting), and `paint_sticker` stops them
            // when RustCord isn't focused.
            let play = match super::sticker_animation() {
                0 => true,
                1 => resp.hovered() || open,
                _ => false,
            };
            super::expression::paint_sticker(ui, rect, s.id, s.format_type, play, None);
        }
        let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
        // Discord's tooltip: the small sticker icon and the name, above it;
        // hidden while the popout is open.
        let resp = if open {
            resp
        } else {
            resp.on_hover_ui_at_pointer(|ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.label(RichText::new(icon::STICKER_SMALL).font(icon_font(14.0)).color(t.header_primary));
                    ui.label(RichText::new(&s.name).size(14.0).color(t.header_primary));
                });
            })
        };
        if resp.clicked() {
            actions.push(UiAction::OpenSticker { sticker: s.clone(), channel: m.channel_id, message: m.id, anchor: rect, fake: faked });
        }
    }

    /// A forum post's bar under its first message (Discord's forum toolbar,
    /// web module 730276): the forum's reaction (or the post's reactions)
    /// and React to Post on the left, Follow and Copy Link on the right;
    /// then, under a post nobody has answered yet, "Start the conversation!".
    fn post_toolbar(&self, ui: &mut Ui, channel: &Channel, m: &Message, last: bool, actions: &mut Vec<UiAction>) {
        use crate::backend::react_from::FORUM_TOOLBAR;
        use crate::style::overlay;
        let t = &self.theme;
        let ch = channel.id;
        ui.add_space(8.0);
        ui.painter().hline(ui.max_rect().x_range(), ui.cursor().top() + 0.5, Stroke::new(1.0_f32, t.border_subtle));
        ui.add_space(9.0);
        // Discord's toolbar buttons: 32 px high, the "mod" grey, an icon and
        // maybe a label.
        let button = |ui: &mut Ui, glyph: &str, label: Option<&str>, tip: &str| {
            let galley = label.map(|s| ui.painter().layout_no_wrap(s.to_string(), crate::style::medium(14.0), t.interactive_active));
            let w = galley.as_ref().map_or(32.0, |g| 34.0 + g.size().x + 10.0);
            let (r, resp) = ui.allocate_exact_size(vec2(w, 32.0), Sense::click());
            let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
            ui.painter().rect_filled(r, 8.0, overlay(if resp.hovered() { 0.2 } else { 0.12 }));
            let at = if galley.is_some() { pos2(r.left() + 18.0, r.center().y) } else { r.center() };
            super::paint_icon(ui.painter(), Rect::from_center_size(at, vec2(16.0, 16.0)), glyph, t.interactive_active);
            if let Some(g) = galley {
                ui.painter().galley(pos2(r.left() + 34.0, r.center().y - g.size().y / 2.0), g, t.interactive_active);
            }
            super::a11y(&resp, egui::WidgetType::Button, label.unwrap_or(tip));
            if tip.is_empty() {
                resp
            } else {
                resp.on_hover_text(tip)
            }
        };
        let can_react = self.can_add_reactions(ch);
        let reactions_shown = self.discord_setting("render_reactions", true);
        let following = self.store.joined_threads.contains(&ch);
        let lurking = channel.guild_id.is_some_and(|g| self.store.lurking.contains(&g));
        // Copy Link says "Copied" for two seconds (no toast, as in Discord).
        let copied_id = egui::Id::new(("post_link_copied", ch.0));
        let now = ui.input(|i| i.time);
        let copied = ui.data(|d| d.get_temp::<f64>(copied_id)).is_some_and(|at| {
            let left = 2.0 - (now - at);
            if left > 0.0 {
                ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(left));
            }
            left > 0.0
        });
        ui.horizontal(|ui| {
            ui.set_height(32.0);
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.add_space(13.0);
            if m.reactions.is_empty() {
                // The forum's reaction, ready to use (no count yet).
                let forum = channel.parent_id.and_then(|p| self.store.channels.get(&p));
                if let Some(emoji) = forum.and_then(|f| self.forum_reaction(f)).filter(|_| can_react) {
                    let (r, resp) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::click());
                    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
                    ui.painter().rect_filled(r, 8.0, overlay(if resp.hovered() { 0.2 } else { 0.12 }));
                    let url = match emoji.id {
                        Some(id) => super::emoji_img(id, emoji.animated, 48),
                        None => twemoji_url(emoji.name.as_deref().unwrap_or_default()),
                    };
                    super::paint_contained(ui, Rect::from_center_size(r.center(), vec2(20.0, 20.0)), egui::Image::new(url));
                    if resp.clicked() {
                        actions.push(UiAction::React { channel: ch, msg: m.id, emoji, burst: false, location: FORUM_TOOLBAR });
                    }
                }
            } else if reactions_shown {
                // As many as fit beside the buttons (Discord's arithmetic).
                let most = ((ui.available_width() - 280.0) / 58.0).floor().max(1.0) as usize;
                let chips = m.reactions.iter().flat_map(|r| [(r, true), (r, false)]).filter(|(r, burst)| if *burst { r.count_details.burst > 0 } else { r.normal_count() > 0 });
                for (r, burst) in chips.take(most) {
                    let chip = self.reaction_chip(ui, r, burst, None);
                    if chip.clicked() {
                        actions.push(UiAction::React { channel: ch, msg: m.id, emoji: r.emoji.clone(), burst, location: FORUM_TOOLBAR });
                    }
                    if chip.hovered() {
                        let count = if burst { r.count_details.burst } else { r.normal_count() };
                        actions.push(UiAction::FetchReactors { channel: ch, msg: m.id, emoji: r.emoji.clone(), count, burst });
                    }
                    self.reactors_tooltip(chip, ui.id(), m, r, burst, actions);
                }
            }
            if can_react {
                let label = m.reactions.is_empty().then(|| crate::i18n::tr("React to Post"));
                let resp = button(ui, icon::EMOJI, label, if label.is_some() { "" } else { crate::i18n::tr("Add Reaction") });
                if resp.clicked() {
                    actions.push(UiAction::OpenPicker { channel: ch, msg: m.id, pos: resp.rect.left_bottom() + vec2(0.0, 4.0) });
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.add_space(8.0);
                let (glyph, label) = if copied { (icon::CHECK, Some(crate::i18n::tr("Copied"))) } else { (icon::LINK, None) };
                if button(ui, glyph, label, crate::i18n::tr("Copy Link")).clicked() {
                    if let Some(g) = channel.guild_id {
                        ui.ctx().copy_text(format!("https://discord.com/channels/{g}/{ch}"));
                        ui.data_mut(|d| d.insert_temp(copied_id, now));
                    }
                }
                // (Not in a server you only preview.)
                if !lurking {
                    let (glyph, label, tip) = if following {
                        (icon::CHECK, "Following", "")
                    } else {
                        (icon::BELL, "Follow", crate::i18n::tr("Add this post to your channel list and receive notifications about it."))
                    };
                    if button(ui, glyph, Some(crate::i18n::tr(label)), tip).clicked() {
                        actions.push(UiAction::FollowPost { post: ch, follow: !following });
                    }
                }
            });
        });
        ui.add_space(8.0);
        // Nobody has answered yet: Discord's nudge, pointing at the message
        // box (not for the post's author, nor over a draft).
        let draft = self.drafts.get(&ch).is_some_and(|d| !d.trim().is_empty());
        if last && !draft && !channel.locked() && channel.owner_id != self.store.me_id() && self.store.can_send(channel) {
            ui.add_space(14.0);
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 72.0), Sense::hover());
            let card = Rect::from_min_size(pos2(r.left() + 16.0, r.top()), vec2((r.width() - 32.0).clamp(0.0, 448.0), 64.0));
            let fill = overlay(0.16);
            let p = ui.painter();
            p.rect_filled(card, 12.0, fill);
            let tip = card.left() + 110.0;
            p.add(Shape::convex_polygon(vec![pos2(tip - 8.0, card.bottom()), pos2(tip + 8.0, card.bottom()), pos2(tip, card.bottom() + 8.0)], fill, Stroke::NONE));
            egui::Image::new(twemoji_url("\u{1F44B}")).paint_at(ui, Rect::from_center_size(pos2(card.left() + 32.0, card.center().y), vec2(32.0, 32.0)));
            let clip = ui.painter_at(card);
            let x = card.left() + 67.0;
            clip.text(pos2(x, card.center().y - 10.0), Align2::LEFT_CENTER, crate::i18n::tr("Start the conversation!"), bold_font(16.0), t.header_primary);
            clip.text(pos2(x, card.center().y + 10.0), Align2::LEFT_CENTER, crate::i18n::tr("Be the first to share what you think!"), FontId::proportional(14.0), t.text_normal);
            ui.add_space(8.0);
        }
    }

    /// The forum's reaction for its posts, as a reaction (a server emoji
    /// gets its name, which the request carries).
    fn forum_reaction(&self, forum: &Channel) -> Option<ReactionEmoji> {
        let d = forum.default_reaction_emoji.as_ref()?;
        match d.emoji_id {
            Some(id) => {
                let known = forum.guild_id.and_then(|g| self.store.guilds.get(&g)).and_then(|g| g.guild.emojis.iter().find(|e| e.id == Some(id)));
                Some(ReactionEmoji { id: Some(id), name: known.and_then(|e| e.name.clone()), animated: known.is_some_and(|e| e.animated) })
            }
            None => d.emoji_name.as_deref().filter(|n| !n.is_empty()).map(ReactionEmoji::unicode),
        }
    }

    /// A thread's card (Discord: mod-subtle fill, 4 px corners, 8 px padding;
    /// name + "N Messages ›", then its latest news); opens the thread.
    fn thread_card(&self, ui: &mut Ui, thread: Option<Id>, name: &str, actions: &mut Vec<UiAction>) -> Rect {
        let t = &self.theme;
        let known = thread.and_then(|id| self.store.channels.get(&id));
        let cta = match known.and_then(|c| c.message_count) {
            Some(1) => crate::i18n::tr("1 Message ›").to_string(),
            Some(n) if n > 0 => crate::i18n::trf("{n} Messages ›", &[("n", &n)]),
            _ => crate::i18n::tr("See Thread ›").to_string(),
        };
        let last = known.and_then(|c| c.last_message_id).or(thread).map(|id| id.timestamp_ms());
        let semibold = bold_font(14.0);
        let g_name = ui.painter().layout_no_wrap(name.to_string(), semibold.clone(), t.header_primary);
        let g_cta = ui.painter().layout_no_wrap(cta, semibold, t.text_link);
        let g_body = ui.painter().layout_no_wrap(crate::i18n::tr("There are no recent messages in this thread.").into(), egui::FontId::proportional(14.0), t.text_normal);
        let g_ago = ui.painter().layout_no_wrap(last.map(short_ago).unwrap_or_default(), egui::FontId::proportional(14.0), t.text_muted);
        let inner_w = (g_name.size().x + 8.0 + g_cta.size().x).max(g_body.size().x + 8.0 + g_ago.size().x);
        let (card, resp) = ui.allocate_exact_size(vec2((inner_w + 18.0).min(ui.available_width()), 56.0), Sense::click());
        ui.painter().rect_filled(card, 4.0, crate::style::rgba(151, 151, 159, if resp.hovered() { 41 } else { 31 }));
        let p = ui.painter_at(card);
        let (x, y1, y2) = (card.left() + 9.0, card.top() + 9.0, card.top() + 29.0);
        let name_w = g_name.size().x;
        p.galley(pos2(x, y1 + (18.0 - g_name.size().y) / 2.0), g_name, t.header_primary);
        p.galley(pos2(x + name_w + 8.0, y1 + (18.0 - g_cta.size().y) / 2.0), g_cta, t.text_link);
        let body_w = g_body.size().x;
        p.galley(pos2(x, y2 + (18.0 - g_body.size().y) / 2.0), g_body, t.text_normal);
        p.galley(pos2(x + body_w + 8.0, y2 + (18.0 - g_ago.size().y) / 2.0), g_ago, t.text_muted);
        if let Some(id) = thread {
            if resp.secondary_clicked() {
                actions.push(UiAction::ThreadMenu(id, resp.interact_pointer_pos().unwrap_or(card.center())));
            }
            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                actions.push(UiAction::OpenThread(id));
            }
        }
        card
    }

    // ---- markdown -------------------------------------------------------

    fn render_markdown(&self, ui: &mut Ui, m: &Message, text: &str, color: Color32, forced: bool, actions: &mut Vec<UiAction>) {
        self.render_markdown_with(ui, m, text, text_px(), color, forced, actions);
    }

    /// Markdown at a different base size (profile bios use 14px).
    pub(crate) fn render_markdown_sized(&self, ui: &mut Ui, m: &Message, text: &str, base: f32, color: Color32, actions: &mut Vec<UiAction>) {
        self.markdown_layout(ui, m, text, base, color, false, BidiMode::LeftToRight, actions);
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_markdown_with(&self, ui: &mut Ui, m: &Message, text: &str, base: f32, color: Color32, forced: bool, actions: &mut Vec<UiAction>) {
        self.markdown_layout(ui, m, text, base, color, forced, BidiMode::Plaintext, actions);
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_embed_markdown(&self, ui: &mut Ui, m: &Message, text: &str, base: f32, color: Color32, forced: bool, actions: &mut Vec<UiAction>) {
        self.markdown_layout(ui, m, text, base, color, forced, BidiMode::Start, actions);
    }

    #[allow(clippy::too_many_arguments)]
    fn markdown_layout(&self, ui: &mut Ui, m: &Message, text: &str, base: f32, color: Color32, forced: bool, bidi: BidiMode, actions: &mut Vec<UiAction>) {
        // Discord's 14 px text (embeds, bios) sits on exact 18 px lines with
        // 18 px emoji: the rows get that height themselves, with no gaps
        // between them.
        if base < text_px() {
            let lh = (base * 9.0 / 7.0).round();
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                self.render_blocks(&self.theme, ui, m, text, base, Some(lh), None, color, forced, bidi, actions);
            });
        } else {
            self.render_blocks(&self.theme, ui, m, text, base, None, None, color, forced, bidi, actions);
        }
    }

    /// A profile bio as Discord sets it: 14 px text on 18 px lines, with its
    /// emoji at 1.375 em (19.25 px; a line holding one grows to fit it), in the colours of
    /// its card's theme `t`.
    pub(crate) fn render_bio(&self, t: &crate::style::Theme, ui: &mut Ui, m: &Message, text: &str, actions: &mut Vec<UiAction>) {
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            self.render_blocks(t, ui, m, text, 14.0, Some(18.0), Some(19.25), t.text_normal, false, BidiMode::LeftToRight, actions);
        });
    }

    /// [`Self::render_markdown_with`]'s blocks; `lh` is the fixed line height
    /// of small text.
    #[allow(clippy::too_many_arguments)]
    fn render_blocks(&self, t: &crate::style::Theme, ui: &mut Ui, m: &Message, text: &str, base: f32, lh: Option<f32>, emoji: Option<f32>, color: Color32, forced: bool, bidi: BidiMode, actions: &mut Vec<UiAction>) {
        let cached = self.parsed(m, text);
        // FakeNitro: its links drawn as the emoji (kept until the end, for
        // their tooltips). Its view is laid over a copy of the cached blocks,
        // which stay as parsed.
        let fake = self.fake_nitro_text.borrow_mut().take();
        let blocks: std::borrow::Cow<'_, [Block]> = match fake {
            Some(mut f) => {
                let blocks = self.fake_nitro_blocks((*cached).clone(), &mut f);
                *self.fake_nitro_text.borrow_mut() = Some(f);
                std::borrow::Cow::Owned(blocks)
            }
            None => std::borrow::Cow::Borrowed(cached.as_slice()),
        };
        // Emoji-only messages are shown "jumbo", like Discord.
        let emoji_size = match emoji {
            Some(px) => px,
            None if markdown::is_emoji_only(&blocks) => 48.0,
            None => lh.unwrap_or((base * 1.375).round()),
        };
        let is_quote = |b: Option<&Block>| matches!(b, Some(Block::Line { quote: true, .. } | Block::Code { quote: true, .. }));
        // "(edited)" asked for: passed on to the last line when that's text;
        // otherwise set again after the blocks (not before: an earlier line
        // would take it), for the caller to put it on its own line.
        let edited = self.edited_suffix.take();
        let last = blocks.len().saturating_sub(1);
        // (By where it's drawn: a message can be in the chat and in a search's
        // results at once.)
        let render_key = ui.id().with((m.id.0, text)).value();
        let edited_inline = edited && matches!(blocks.last(), Some(Block::Line { inlines, .. }) if !inlines.is_empty());
        // Discord: a quote's text is a shade quieter than the message's.
        let quote_color = if forced || color != t.text_normal { color } else { t.header_secondary };
        for (block_index, block) in blocks.iter().enumerate() {
            let first_block = block_index == 0;
            if edited_inline && block_index == last {
                self.edited_suffix.set(true);
            }
            if !is_quote(Some(block)) {
                self.render_block(t, ui, m, block, block_index, render_key, first_block, base, emoji_size, lh, color, forced, bidi, actions);
                continue;
            }
            // Discord's quote: one 4 px bar (rgb 108,108,118, round ends) down
            // all of it, text 12 px after it, 22 px lines, 4 px above and below.
            // (Its first and last lines round the bar's ends: read off the
            // neighbouring blocks, not a vector built every frame.)
            let quote_first = !is_quote(block_index.checked_sub(1).and_then(|j| blocks.get(j)));
            let quote_last = !is_quote(blocks.get(block_index + 1));
            ui.add_space(if quote_first { 4.0 } else { -ui.spacing().item_spacing.y });
            let line = lh.unwrap_or((base * 1.375).round());
            let (blank, text) = match block {
                Block::Line { kind, inlines, .. } => (inlines.is_empty(), *kind == LineKind::Normal),
                Block::Code { .. } => (false, false),
            };
            let rtl_quote = bidi != BidiMode::LeftToRight && block_is_rtl(block);
            let content = |ui: &mut Ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                if rtl_quote {
                    let mut draw = |ui: &mut Ui| self.render_block(t, ui, m, block, block_index, render_key, quote_first, base, emoji_size, lh, quote_color, forced, bidi, actions);
                    if text && !blank {
                        draw(ui);
                    } else if !blank {
                        ui.vertical(draw);
                    }
                    ui.add_space(12.0);
                    let (bar, _) = ui.allocate_exact_size(vec2(4.0, line), Sense::hover());
                    bar
                } else {
                    let (bar, _) = ui.allocate_exact_size(vec2(4.0, line), Sense::hover());
                    ui.add_space(12.0);
                    let mut draw = |ui: &mut Ui| self.render_block(t, ui, m, block, block_index, render_key, quote_first, base, emoji_size, lh, quote_color, forced, bidi, actions);
                    if text && !blank {
                        draw(ui);
                    } else if !blank {
                        ui.vertical(draw);
                    }
                    bar
                }
            };
            let row = if text { ui.horizontal(content) } else { ui.horizontal_top(content) };
            let bar = Rect::from_min_max(row.inner.min, pos2(row.inner.right(), row.response.rect.bottom()));
            let ends = |round: bool| if round { 2.0 } else { 0.0 };
            let rounding = Rounding { nw: ends(quote_first), ne: ends(quote_first), sw: ends(quote_last), se: ends(quote_last) };
            ui.painter().rect_filled(bar, rounding, Color32::from_rgb(108, 108, 118));
            if quote_last {
                ui.add_space(4.0);
            }
        }
        if edited && !edited_inline {
            self.edited_suffix.set(true);
        }
        self.fake_nitro_text.borrow_mut().take();
    }

    /// One line or code block of a message (what's round a quote's is drawn
    /// by [`Self::render_blocks`]); `first`: the first of the message or quote.
    #[allow(clippy::too_many_arguments)]
    fn render_block(&self, t: &crate::style::Theme, ui: &mut Ui, m: &Message, block: &Block, block_index: usize, render_key: u64, first_block: bool, base: f32, emoji_size: f32, lh: Option<f32>, color: Color32, forced: bool, bidi: BidiMode, actions: &mut Vec<UiAction>) {
        match block {
            Block::Code { code, lang, spoiler, .. } => {
                // In a spoiler you haven't opened: covered, as large as it is.
                if let Some(k) = spoiler.filter(|k| !self.spoiler_shown((m.id, *k))) {
                    let width = ((ui.available_width() + 16.0) * 0.9).min(ui.ctx().screen_rect().width() * 0.5) - 16.0;
                    let height = ui.fonts(|f| f.layout_job(code_job(t, lang, code, 18.0, Some(width)))).size().y;
                    ui.add_space(5.0);
                    let (r, cover) = ui.allocate_exact_size(vec2(width + 14.0, height + 14.0), Sense::click());
                    let cover = cover.on_hover_cursor(CursorIcon::PointingHand);
                    let (hidden, hover, _) = spoiler_colors(t);
                    ui.painter().rect_filled(r, 4.0, if cover.hovered() { hover } else { hidden });
                    if cover.clicked() {
                        actions.push(UiAction::Reveal(m.id, k));
                    }
                    return;
                }
                // Discord: 6 px above the box (one is the row gap), 18 px
                // lines, nothing below.
                ui.add_space(5.0);
                let block = Frame::none()
                    .fill(code_fill())
                    .stroke(Stroke::new(1.0_f32, crate::style::overlay(0.2)))
                    .rounding(4.0)
                    .inner_margin(7.0)
                    .show(ui, |ui| {
                        // Discord's box: 90 % of the text column, at most half
                        // the window (50vw), border and padding included.
                        ui.set_width(((ui.available_width() + 16.0) * 0.9).min(ui.ctx().screen_rect().width() * 0.5) - 16.0);
                        let job = code_job(t, lang, code, 18.0, Some(ui.available_width()));
                        let id = egui::Id::new(("message_code", render_key, block_index));
                        super::selection::text_label(ui, job, id, m.id.0, None, true);
                    })
                    .response
                    .rect;
                // Hovered, Discord's Copy in the corner; and a long block
                // opens in a window with line numbers.
                if eframe::pointer_over(ui, block) {
                    let mut corner = block.right_top() + vec2(-20.0, 20.0);
                    let long = code.bytes().filter(|b| *b == b'\n').count() >= super::code_view::LONG_LINES;
                    for (glyph, name) in [(icon::COPY, "Copy"), (icon::ZOOM_IN, "Expand")].into_iter().take(1 + usize::from(long)) {
                        let r = Rect::from_center_size(corner, vec2(28.0, 28.0));
                        let b = ui.interact(r, egui::Id::new(("message_code_button", render_key, block_index, name)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                        super::a11y(&b, egui::WidgetType::Button, crate::i18n::tr(name));
                        ui.painter().rect(r, 6.0, if b.hovered() { t.bg_selected } else { t.surface_high }, Stroke::new(1.0_f32, t.border_subtle));
                        super::paint_icon(ui.painter(), Rect::from_center_size(corner, vec2(16.0, 16.0)), glyph, if b.hovered() { t.interactive_hover } else { t.interactive_normal });
                        if b.on_hover_text(crate::i18n::tr(name)).clicked() {
                            if name == "Copy" {
                                ui.ctx().copy_text(code.clone());
                            } else {
                                actions.push(UiAction::ExpandCode(lang.clone(), code.clone()));
                            }
                        }
                        corner.x -= 32.0;
                    }
                }
            }
            Block::Line { kind, inlines, .. } => {
                let kind = *kind;
                if inlines.is_empty() {
                    // A blank line is a full (empty) line in Discord.
                    ui.add_space(lh.unwrap_or((base * 1.15).round()));
                    return;
                }
                let heading = matches!(kind, LineKind::Heading(_));
                // Discord: h1 8 px above, h2 / h3 16 px (8 when first), all
                // 8 px below; here less the taller rows' own leading.
                if let LineKind::Heading(level) = kind {
                    ui.add_space(match (first_block, level) {
                        (true, _) => 8.0,
                        (false, 1) => 8.0,
                        (false, 2) => 6.0,
                        (false, _) => 9.0,
                    });
                }
                // (Only body lines are tight; headings keep their own height.)
                let lh = lh.filter(|_| matches!(kind, LineKind::Normal | LineKind::Bullet(_) | LineKind::Numbered(..)));
                let (size, color) = match kind {
                    LineKind::Heading(1) => (24.0, if forced { color } else { t.header_primary }),
                    LineKind::Heading(2) => (20.0, if forced { color } else { t.header_primary }),
                    LineKind::Heading(_) => (text_px(), if forced { color } else { t.header_primary }),
                    LineKind::Subtext => (text_px() * 0.875, if forced { color } else { t.text_muted }),
                    _ => (base, color),
                };
                match kind {
                    // Discord's lists: 16px in per level, the marker hanging left
                    // of the text, 4px between items.
                    LineKind::Bullet(depth) | LineKind::Numbered(_, depth) => {
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            let indent = 16.0 * (depth as f32 + 1.0);
                            let (slot, _) = ui.allocate_exact_size(vec2(indent, lh.unwrap_or(size + 6.0)), Sense::hover());
                            // The browser's list markers, as Discord shows them:
                            // a disc, then a ring, then a square, 13 px left of the text.
                            let mc = pos2(slot.right() - 13.0, slot.center().y);
                            match kind {
                                LineKind::Numbered(n, _) => {
                                    let g = ui.painter().layout_no_wrap(format!("{n}."), FontId::proportional(size), color);
                                    ui.painter().galley(pos2(slot.right() - g.size().x - 6.0, slot.top() + 1.0), g, color);
                                }
                                _ if depth == 0 => {
                                    ui.painter().circle_filled(mc, 2.6, color);
                                }
                                _ if depth == 1 => {
                                    ui.painter().circle_stroke(mc, 2.3, Stroke::new(1.0_f32, color));
                                }
                                _ => {
                                    ui.painter().rect_filled(Rect::from_center_size(mc, vec2(4.6, 4.6)), 0.0, color);
                                }
                            }
                            self.inline_row(t, ui, m, block_index, render_key, inlines, size, emoji_size, lh, color, forced, heading, bidi, actions);
                        });
                        // Discord: 22 px lines, 26 px apart.
                        ui.add_space(if lh.is_some() { 4.0 } else { 1.0 });
                    }
                    _ => self.inline_row(t, ui, m, block_index, render_key, inlines, size, emoji_size, lh, color, forced, heading, bidi, actions),
                }
                if heading {
                    ui.add_space(6.0);
                }
            }
        }
    }

    /// `text` of `m` as blocks: parsed once per message and content, then lent
    /// to every frame (see `super::chat_cache`).
    fn parsed(&self, m: &Message, text: &str) -> std::rc::Rc<Vec<Block>> {
        // Streamer Mode → Hide invite links.
        let masked = super::HIDE_INVITES.load(std::sync::atomic::Ordering::Relaxed).then(|| mask_invites(text));
        self.chat_cache.borrow_mut().blocks(m.id, masked.as_deref().unwrap_or(text))
    }

    /// How wide `text` would be on unbroken lines (its widest line), as
    /// [`Self::render_markdown_with`] draws it: what CSS calls max-content.
    /// Embeds size their field columns with it.
    pub(super) fn markdown_width(&self, ui: &Ui, m: &Message, text: &str, base: f32, strong: bool) -> f32 {
        let emoji = if base < text_px() { (base * 9.0 / 7.0).round() } else { (base * 1.375).round() };
        let mut widest: f32 = 0.0;
        for block in self.parsed(m, text).iter() {
            let Block::Line { kind, quote, inlines } = block else { return f32::INFINITY };
            let indent = match kind {
                LineKind::Bullet(d) | LineKind::Numbered(_, d) => 16.0 * (*d as f32 + 1.0),
                _ => 0.0,
            } + if *quote { 16.0 } else { 0.0 };
            let size = match kind {
                LineKind::Heading(1) => 24.0,
                LineKind::Heading(2) => 20.0,
                LineKind::Heading(_) => text_px(),
                _ => base,
            };
            let strong = strong || matches!(kind, LineKind::Heading(_));
            widest = widest.max(indent + inlines.iter().map(|i| self.inline_width(ui, m, i, size, emoji, strong)).sum::<f32>());
        }
        widest
    }

    /// How wide `inline` is drawn in text of `size` px, on one line.
    fn inline_width(&self, ui: &Ui, m: &Message, inline: &Inline, size: f32, emoji: f32, strong: bool) -> f32 {
        let measure = |s: &str, font: FontId| ui.fonts(|f| f.layout_no_wrap(s.replace(['\u{FE0E}', '\u{FE0F}'], ""), font, Color32::WHITE).size().x);
        let chip = |s: String| measure(&s, crate::style::medium(size)) + 4.0;
        match inline {
            Inline::Covered(_, inner) => self.inline_width(ui, m, inner, size, emoji, strong),
            Inline::Text(s, st) if st.code => measure(s, FontId::monospace((size * 0.85).round())) + 6.0,
            Inline::Text(s, st) => {
                let bold = st.bold || strong;
                let family = if bold && !st.italic && self.markup_semibold.get() { egui::FontFamily::Name(crate::style::BOLD.into()) } else { crate::style::markup_family(bold, st.italic) };
                measure(s, FontId::new(size, family))
            }
            Inline::Link { text, style, .. } => measure(text, FontId::new(size, crate::style::markup_family(style.bold, style.italic))),
            Inline::User(id) => chip(format!("@{}", self.user_name(m, *id))),
            Inline::Channel(id) => chip(self.store.channel_name(*id)) + size + 2.0,
            Inline::Role(id) => chip(format!("@{}", self.store.role_name(self.guild_of(m), *id).unwrap_or_else(|| "deleted-role".into()))),
            Inline::Game(id) => measure(&self.game_named(m, *id).0, crate::style::medium(size)) + size + 7.0,
            Inline::Everyone(word) => chip(word.to_string()),
            Inline::Command(name) => chip(format!("/{name}")),
            Inline::Nav(label) => chip(crate::i18n::tr(label).to_string()),
            // (Near enough: the names in it, an icon each and the chevrons.)
            Inline::ChannelLink { guild, channel, message, url } => match self.link_pieces(m, *guild, *channel, *message) {
                Some(pieces) => {
                    let pieces = pieces.iter().map(|p| match p {
                        LinkPiece::Server(_, s) | LinkPiece::Channel(_, s, _) => measure(s, crate::style::medium(size)) + size + 2.0,
                        LinkPiece::Message => size,
                    });
                    let count = pieces.len();
                    pieces.sum::<f32>() + size * 0.9 * count.saturating_sub(1) as f32 + 4.0
                }
                None => measure(url, FontId::proportional(size)),
            },
            Inline::Emoji { .. } | Inline::Unicode { .. } => emoji,
            Inline::Timestamp { unix, style } => measure(&format_unix(*unix, *style), FontId::proportional(size)) + 4.0,
        }
    }

    /// A mentioned game's name and icon: from the message, else from what
    /// RustCord has seen of it ("unknown-game", as Discord says, if nothing).
    pub(super) fn game_named(&self, m: &Message, id: Id) -> (String, Option<String>) {
        if let Some(g) = m.mention_games.iter().find(|g| g.id == id) {
            return (g.name.clone(), g.icon_url(32));
        }
        match self.store.games.get(&id) {
            Some((name, icon)) => (name.clone(), discord::model::GameMention { id, name: String::new(), icon: icon.clone() }.icon_url(32)),
            None => ("unknown-game".into(), None),
        }
    }

    /// A mentioned user as this channel names them.
    pub(super) fn user_name(&self, m: &Message, id: Id) -> String {
        m.mentions
            .iter()
            .find(|u| u.id == id)
            .or_else(|| self.store.users.get(&id))
            .map(|u| self.store.name_in(self.guild_of(m), Some(m.channel_id), u))
            .unwrap_or_else(|| "unknown-user".into())
    }

    /// Discord's "(edited)" mark; with MessageLogger's earlier versions on hover.
    fn edited_label(&self, ui: &mut Ui, m: &Message) {
        let r = ui.label(RichText::new("(edited)").size(10.5).color(self.theme.text_muted));
        if !m.meta.edits_inline && !m.meta.edit_history.is_empty() {
            r.on_hover_ui(|ui| {
                ui.label(RichText::new(crate::i18n::tr("Previous versions (MessageLogger)")).strong());
                for past in &m.meta.edit_history {
                    ui.label(&past.content);
                }
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn inline_row(
        &self,
        t: &crate::style::Theme,
        ui: &mut Ui,
        m: &Message,
        block_index: usize,
        render_key: u64,
        inlines: &[Inline],
        size: f32,
        emoji_size: f32,
        lh: Option<f32>,
        color: Color32,
        forced: bool,
        heading: bool,
        bidi: BidiMode,
        actions: &mut Vec<UiAction>,
    ) {
        let row = ui.horizontal_wrapped(|ui| {
            // Lines 22 px apart at Discord's 16 px (its 1.375 line height).
            ui.spacing_mut().item_spacing = vec2(0.0, if lh.is_some() { 0.0 } else if size >= text_px() { 3.0 } else { 2.0 });
            // The line all of them are on, for selecting text (`selection.rs`).
            let line = egui::Id::new((render_key, block_index)).value();
            // (Big emoji stand on their own: a spoiler of them is as high as they are.)
            let row_height = |ui: &Ui| match lh {
                _ if emoji_size > size * 1.5 => emoji_size,
                Some(height) => height,
                None => ui.fonts(|f| f.row_height(&FontId::proportional(size))),
            };
            let text_style = |text: &String, st: &Style| {
                let strong = st.bold || heading;
                let c = if strong && !forced { t.header_primary } else { color };
                // Discord: bold and headings in gg sans 700, italics in the italic face.
                let family = if strong && !st.italic && self.markup_semibold.get() {
                    egui::FontFamily::Name(crate::style::BOLD.into())
                } else {
                    crate::style::markup_family(strong, st.italic)
                };
                // (A text-style selector left on its own has no glyph.)
                let shown: std::borrow::Cow<str> = if text.contains(['\u{FE0E}', '\u{FE0F}']) { text.replace(['\u{FE0E}', '\u{FE0F}'], "").into() } else { text.as_str().into() };
                let mut rt = RichText::new(shown).family(family).size(size).color(c).line_height(lh);
                if st.underline {
                    rt = rt.underline();
                }
                if st.strike {
                    rt = rt.strikethrough();
                }
                rt
            };
            let link_style = |text: &String, style: &Style| {
                let mut rt = RichText::new(text).family(crate::style::markup_family(style.bold, style.italic)).size(size).color(t.text_link).line_height(lh);
                if style.underline || super::UNDERLINE_LINKS.load(std::sync::atomic::Ordering::Relaxed) {
                    rt = rt.underline();
                }
                rt
            };
            // A browser wraps the paragraph before putting each row in visual
            // order. Let epaint do both, with one neutral gap per widget. Keep
            // registering the pieces in reading order for selection and copy.
            let mixed = bidi != BidiMode::LeftToRight && inlines.iter().any(|inline| match inline {
                Inline::Text(s, _) | Inline::Link { text: s, .. } => egui::epaint::text::has_right_to_left(s),
                _ => false,
            });
            let mut pieces = Vec::new();
            if mixed {
                let mut job = egui::text::LayoutJob::default();
                job.wrap.max_width = ui.available_width();
                job.bidi = bidi;
                let gap = |width: f32| egui::TextFormat {
                    picture: width, line_height: Some(row_height(ui)), ..egui::TextFormat::simple(FontId::proportional(size), Color32::TRANSPARENT)
                };
                for inline in inlines {
                    let rt = match inline {
                        Inline::Text(s, st) if st.code && st.spoiler.is_none() => {
                            RichText::new(s).font(FontId::monospace((size * 0.85).round())).line_height(Some(row_height(ui))).color(color)
                        }
                        Inline::Text(s, st) => text_style(s, st),
                        Inline::Link { text, style, .. } => link_style(text, style),
                        _ => {
                            job.append("\u{FFFC}", 0.0, gap(self.inline_width(ui, m, inline, size, emoji_size, heading)));
                            continue;
                        }
                    };
                    rt.append_to(&mut job, ui.style(), egui::FontSelection::Default, Align::Center);
                }
                if self.edited_suffix.take() {
                    let w = ui.painter().layout_no_wrap("(edited)".into(), FontId::proportional(10.5), t.text_muted).size().x;
                    job.append("\u{FFFC}", 0.0, gap(w + 4.0));
                }
                let galley = ui.painter().layout_job(job);
                let spacing = ui.spacing().item_spacing.y;
                let height = galley.size().y + spacing * galley.rows.len().saturating_sub(1) as f32;
                let (area, _) = ui.allocate_exact_size(vec2(galley.size().x, height), Sense::hover());
                for (n, row) in galley.rows.iter().enumerate() {
                    let y = area.top() + row.min_y() + n as f32 * spacing;
                    for run in row.glyphs.chunk_by(|a, b| a.section_index == b.section_index && a.bidi_level == b.bidi_level) {
                        let g = &run[0];
                        let index = g.section_index as usize;
                        let (x, width, piece) = if galley.job.sections[index].format.picture > 0.0 {
                            (g.pos.x, g.advance_width, None)
                        } else {
                            let (x, part) = galley.inline_piece(run);
                            (x, part.size().x, Some(part))
                        };
                        let rect = Rect::from_min_size(pos2(area.left() + x, y), vec2(width, row.height()));
                        pieces.push((index, rect, piece));
                    }
                }
            }
            let mut covers = Covers::default();
            for inline_index in 0..if mixed { pieces.len() } else { inlines.len() } {
                let id = egui::Id::new(("message_inline", render_key, block_index, inline_index));
                let mut child;
                let (ui, inline, piece) = if let Some((index, rect, piece)) = pieces.get(inline_index) {
                    child = ui.new_child(egui::UiBuilder::new().id_salt(id).max_rect(*rect).layout(Layout::left_to_right(Align::Center)));
                    let Some(inline) = inlines.get(*index) else {
                        child.add_space(2.0);
                        self.edited_label(&mut child, m);
                        continue;
                    };
                    (&mut child, inline, piece.clone())
                } else {
                    (&mut *ui, &inlines[inline_index], None)
                };
                // A mention, an emoji or a time in a spoiler: covered like its
                // text, or on the same faint tint once that is open.
                let mut open = None;
                let inline = match inline {
                    Inline::Covered(k, inner) => {
                        covers.before(ui);
                        if !self.spoiler_shown((m.id, *k)) {
                            let width = self.inline_width(ui, m, inner, size, emoji_size, heading);
                            let (rect, r) = ui.allocate_exact_size(vec2(width, row_height(ui)), Sense::click());
                            covers.add(*k, rect, true);
                            covers.cover(r, m.id, *k, actions);
                            continue;
                        }
                        open = Some(*k);
                        &**inner
                    }
                    other => other,
                };
                let drawn = std::cell::Cell::new(Rect::NOTHING);
                let whole = |ui: &Ui, rect: Rect, text: String| {
                    drawn.set(rect);
                    super::selection::whole(ui, rect, text, id, m.id.0, line);
                };
                match inline {
                    Inline::Covered(..) => {}
                    Inline::Text(text, st) => {
                        let c = if (st.bold || heading) && !forced { t.header_primary } else { color };
                        if st.code && st.spoiler.is_none() {
                            if let Some(galley) = piece {
                                let (r, _) = ui.allocate_exact_size(galley.size(), Sense::hover());
                                ui.painter().rect(r.expand(1.0), 4.0, code_fill(), Stroke::new(1.0_f32, crate::style::overlay(0.2)));
                                super::selection::drawn_text(ui, r.min, &galley, false, id, m.id.0, line);
                                ui.painter().galley(r.min, galley, c);
                                continue;
                            }
                            // Discord's inline code: a rounded chip, 85% size,
                            // broken at spaces onto the next line like Discord's
                            // (each piece one measured widget, so rows wrap).
                            let mono = FontId::monospace((size * 0.85).round());
                            let width_of = |ui: &Ui, s: &str| ui.fonts(|f| f.layout_no_wrap(s.to_string(), mono.clone(), c).size().x) + 6.0;
                            let mut rest = text.as_str();
                            let mut first = true;
                            while !rest.is_empty() {
                                if !first {
                                    rest = rest.trim_start();
                                    if rest.is_empty() {
                                        break;
                                    }
                                }
                                let (room, full) = (ui.available_size_before_wrap().x, ui.max_rect().width());
                                let fit_in = |limit: f32| -> Option<usize> {
                                    if width_of(ui, rest) <= limit {
                                        return Some(rest.len());
                                    }
                                    // The last space the row still reaches: widths only grow
                                    // with the cut, so it is searched for, not tried one by one
                                    // (a long span of short words is measured ~10 times, not ~1000).
                                    let spaces: Vec<usize> = rest.char_indices().filter(|&(i, ch)| ch == ' ' && i > 0).map(|(i, _)| i).collect();
                                    let fitting = spaces.partition_point(|&i| width_of(ui, &rest[..i]) <= limit);
                                    fitting.checked_sub(1).map(|k| spaces[k])
                                };
                                let cut = fit_in(room).or_else(|| fit_in(full)).unwrap_or_else(|| rest.find(' ').filter(|&i| i > 0).unwrap_or(rest.len()));
                                let galley = ui.fonts(|f| f.layout_no_wrap(rest[..cut].trim_end().to_string(), mono.clone(), c));
                                // (Discord's chip makes a small-text line 1 px taller.)
                                let chip_h = lh.map_or(galley.size().y + 2.0, |h| h + 1.0);
                                let (r, _) = ui.allocate_exact_size(vec2(galley.size().x + 6.0, chip_h), Sense::hover());
                                let r = Rect::from_center_size(r.center(), vec2(r.width(), galley.size().y + 2.0));
                                ui.painter().rect(r, 4.0, code_fill(), Stroke::new(1.0_f32, crate::style::overlay(0.2)));
                                let at = pos2(r.left() + 3.0, r.center().y - galley.size().y / 2.0);
                                let more = rest[cut..].starts_with(' ');
                                super::selection::drawn_text(ui, at, &galley, more, id.with(rest.len()), m.id.0, line);
                                ui.painter().galley(at, galley, c);
                                rest = &rest[cut..];
                                first = false;
                            }
                            continue;
                        }
                        let rt = piece.map(egui::WidgetText::Galley).unwrap_or_else(|| text_style(text, st).into());
                        if let Some(k) = st.spoiler {
                            // Discord's spoiler: a 4 px rounded box per line
                            // (solid while hidden, a faint tint once revealed).
                            covers.before(ui);
                            let hidden = !self.spoiler_shown((m.id, k));
                            let (pos, galley, r) = Label::new(rt).selectable(false).sense(if hidden { Sense::click() } else { Sense::hover() }).layout_in_ui(ui);
                            covers.add_rows(k, pos, &galley, hidden);
                            if hidden {
                                covers.cover(r, m.id, k, actions);
                            } else {
                                super::selection::drawn_text(ui, pos, &galley, false, id, m.id.0, line);
                                ui.painter().galley(pos, galley, c);
                            }
                            continue;
                        }
                        super::selection::text_label(ui, rt, id, m.id.0, Some(line), false);
                    }
                    // A link inside a hidden spoiler is hidden with it.
                    Inline::Link { text, style: Style { spoiler: Some(k), .. }, .. } if !self.spoiler_shown((m.id, *k)) => {
                        covers.before(ui);
                        let rt = piece.map(egui::WidgetText::Galley).unwrap_or_else(|| RichText::new(text).size(size).line_height(lh).into());
                        let (pos, galley, r) = Label::new(rt).selectable(false).sense(Sense::click()).layout_in_ui(ui);
                        covers.add_rows(*k, pos, &galley, true);
                        covers.cover(r, m.id, *k, actions);
                    }
                    Inline::Link { text, url, style } => {
                        let rt = piece.map(egui::WidgetText::Galley).unwrap_or_else(|| link_style(text, style).into());
                        if style.spoiler.is_some() {
                            covers.before(ui);
                        }
                        let (pos, galley, r) = super::selection::link_drawn(ui, rt, id, m.id.0, line);
                        if let Some(k) = style.spoiler {
                            covers.add_rows(k, pos, &galley, false);
                        }
                        let r = r.on_hover_text(url);
                        super::note_link(ui, &r, url);
                        if super::leaving::link_clicked(&r, url) {
                            // (Bios are drawn as a message without an ID.)
                            super::leaving::open_message_link(ui.ctx(), url, Some(m.id).filter(|id| id.0 != 0));
                        }
                    }
                    Inline::User(user_id) => {
                        let name = format!("@{}", self.user_name(m, *user_id));
                        let chip = mention_chip(ui, t, name.clone(), size, self.role_color_in(self.guild_of(m), *user_id, "chatMentions"));
                        whole(ui, chip.rect, name);
                        let user = m.mentions.iter().find(|u| u.id == *user_id).or_else(|| self.store.users.get(user_id));
                        // Discord opens the profile beside the mention itself.
                        if let (true, Some(user)) = (chip.clicked(), user) {
                            actions.push(UiAction::OpenProfile { user: Box::new(user.clone()), guild: self.guild_of(m), pos: chip.rect.right_top() + vec2(8.0, 0.0) });
                        }
                    }
                    Inline::ChannelLink { guild, channel, message, url } => match self.link_pieces(m, *guild, *channel, *message) {
                        Some(pieces) => {
                            let r = link_chip(ui, t, &pieces, size).on_hover_text(url);
                            whole(ui, r.rect, url.to_string());
                            if r.clicked() {
                                super::leaving::open_message_link(ui.ctx(), url, Some(m.id).filter(|id| id.0 != 0));
                            }
                        }
                        None => {
                            let r = super::selection::link(ui, RichText::new(url).size(size).color(t.text_link).line_height(lh), id, m.id.0, line).on_hover_text(url);
                            super::note_link(ui, &r, url);
                            if super::leaving::link_clicked(&r, url) {
                                super::leaving::open_message_link(ui.ctx(), url, Some(m.id).filter(|id| id.0 != 0));
                            }
                        }
                    },
                    Inline::Channel(channel) => {
                        // Discord: the channel's icon (#, a speaker, a forum's,
                        // a thread's, ...) and its name; one you can't see is
                        // "# unknown" and inert.
                        let known = self.store.channels.get(channel);
                        let glyph = known.map_or(icon::HASH, |c| super::channel_icon(c.kind));
                        let name = self.store.channel_name(*channel);
                        let copied = format!("#{name}");
                        let chip = mention_chip_with(ui, t, Some(glyph), name, size, None, known.is_some());
                        whole(ui, chip.rect, copied);
                        if chip.clicked() {
                            actions.push(UiAction::SelectChannel(*channel));
                        }
                    }
                    Inline::Role(role) => {
                        let guild = self.guild_of(m);
                        let known = self.store.role_name(guild, *role);
                        let clickable = known.is_some();
                        let name = known.unwrap_or_else(|| "deleted-role".into());
                        // Coloured roles tint their mention.
                        let rc = self.store.role_color(guild, &[*role]).filter(|c| *c != 0).map(|c| Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8));
                        let gradient = self.store.role_gradient(guild, &[*role]).and_then(|c| super::role_style::RoleGradient::new(c, t.light));
                        let r = role_chip(ui, t, None, format!("@{name}"), size, rc, gradient, clickable);
                        whole(ui, r.rect, format!("@{name}"));
                        if let Some(guild) = guild.filter(|_| clickable && r.clicked()) {
                            actions.push(UiAction::OpenRole { guild, role: Some(*role), anchor: r.rect });
                        }
                    }
                    Inline::Game(game) => {
                        let (name, icon) = self.game_named(m, *game);
                        drawn.set(game_chip(ui, t, &name, icon, size).rect);
                    }
                    Inline::Everyone(word) => {
                        let guild = self.guild_of(m).filter(|_| *word == "@everyone");
                        let r = mention_chip_with(ui, t, None, word.to_string(), size, None, guild.is_some());
                        whole(ui, r.rect, word.to_string());
                        if let Some(guild) = guild.filter(|_| r.clicked()) {
                            actions.push(UiAction::OpenRole { guild, role: None, anchor: r.rect });
                        }
                    }
                    Inline::Command(name) => {
                        let chip = mention_chip(ui, t, format!("/{name}"), size, None);
                        drawn.set(chip.rect);
                        if chip.clicked() {
                            actions.push(UiAction::UseCommand(name.clone()));
                        }
                    }
                    Inline::Nav(label) => {
                        let target = self.guild_of(m).and_then(|g| super::onboarding::mention(&self.store, g, label).map(|p| (g, p)));
                        let chip = mention_chip_with(ui, t, None, crate::i18n::tr(label).to_string(), size, None, target.is_some());
                        drawn.set(chip.rect);
                        if chip.clicked() {
                            if let Some((g, page)) = target {
                                actions.push(UiAction::GuildPage(g, page));
                            }
                        }
                    }
                    Inline::Emoji { name, id: emoji, animated } => {
                        let url = super::emoji_img(*emoji, *animated, 96);
                        let fake = self.fake_nitro_text.borrow().as_ref().is_some_and(|f| f.faked.contains(emoji));
                        let tip = if fake { format!(":{name}:\n{}", crate::i18n::tr(super::fake_nitro::EMOJI_NOTICE)) } else { format!(":{name}:") };
                        let r = inline_emoji(ui, url, size, emoji_size).on_hover_text(tip);
                        whole(ui, r.rect, format!(":{name}:"));
                        let clicked = super::emoji_popout::Clicked::Custom { id: *emoji, name: name.clone(), animated: *animated };
                        self.emoji_clickable(&r, clicked, m.id, actions);
                    }
                    Inline::Unicode { seq, style } => {
                        if style.spoiler.is_some() {
                            covers.before(ui);
                        }
                        if let Some(k) = style.spoiler.filter(|k| !self.spoiler_shown((m.id, *k))) {
                            let (rect, r) = ui.allocate_exact_size(vec2(emoji_size, row_height(ui)), Sense::click());
                            covers.add(k, rect, true);
                            covers.cover(r, m.id, k, actions);
                        } else {
                            open = style.spoiler;
                            let r = inline_emoji(ui, twemoji_url(seq), size, emoji_size);
                            whole(ui, r.rect, seq.to_string());
                            self.emoji_clickable(&r, super::emoji_popout::Clicked::Unicode(seq.clone()), m.id, actions);
                        }
                    }
                    Inline::Timestamp { unix, style } => {
                        // Discord: --background-mod-subtle, 3 px corners, 2 px padding.
                        let galley = ui.painter().layout_no_wrap(format_unix(*unix, *style).to_string(), FontId::proportional(size), color);
                        let (rect, r) = ui.allocate_exact_size(vec2(galley.size().x + 4.0, galley.size().y), Sense::hover());
                        drawn.set(rect);
                        ui.painter().rect_filled(rect, 3.0, crate::style::rgba(151, 151, 159, 31));
                        super::selection::drawn_text(ui, pos2(rect.left() + 2.0, rect.top()), &galley, false, id, m.id.0, line);
                        ui.painter().galley(pos2(rect.left() + 2.0, rect.top()), galley, color);
                        // Discord's tooltip: the full date ("Saturday, December 5, 2026 at 5:51 PM").
                        if crate::dates::local(*unix).is_some() {
                            r.on_hover_ui(|ui| {
                                ui.label(&*crate::dates::cached(*unix, Shown::Format(Format::FullDateTime)));
                            });
                        }
                    }
                }
                if let Some(k) = open.filter(|_| drawn.get().is_positive()) {
                    let drawn = drawn.get();
                    // (As high as the text beside it.)
                    covers.add(k, Rect::from_center_size(drawn.center(), vec2(drawn.width(), drawn.height().min(row_height(ui)))), false);
                }
            }
            covers.paint(ui, t);
            // Discord's "(edited)": after the message's last line of text.
            if self.edited_suffix.take() {
                ui.add_space(4.0);
                self.edited_label(ui, m);
            }
        });
        // More than one row: the text wrapped (an embed then takes its full width).
        if row.response.rect.height() > lh.unwrap_or(size * 1.375) * 1.5 {
            self.markup_wrapped.set(true);
        }
    }

    // ---- composer -------------------------------------------------------

    /// Whether typing or pasting now goes back into the message box of `ch`:
    /// it was clicked away from, nothing else has the keyboard, and no window
    /// (Settings, a dialog) covers it: typed behind one, Enter sent it unseen.
    fn back_in_composer(&self, ui: &Ui, ch: Id) -> bool {
        self.compose.blurred == Some(ch)
            && self.editing.is_none()
            && self.compose.upload_edit.is_none()
            && ui.memory(|m| m.focused().is_none())
            && !super::shortcuts::other_dialog_up(ui.ctx())
    }

    /// Escape with nothing to end in the message box. As in Discord, what you
    /// look at is read (bar and NEW line go) and the chat goes down to its
    /// newest message; or, with nothing unread, the thread beside it closes.
    fn escape_chat(&mut self, ch: Id) {
        let mut news = false;
        for open in [self.viewport_channel(), self.split_thread()].into_iter().flatten() {
            if self.new_since.is_some_and(|n| n.channel == open) || self.unread_marker.contains_key(&open) {
                self.mark_channel_read(open);
                news = true;
            }
            news |= self.store.messages.get(&open).is_some_and(|cm| cm.newer);
        }
        if self.over_chat() {
            return;
        }
        if !news && self.split_thread().is_some() {
            self.thread_panel = None;
        } else {
            self.scroll_to_present(ch);
        }
    }

    pub(super) fn composer(&mut self, ui: &mut Ui, ch: Id, channel: &Channel, name: &str) {
        let t = self.theme.clone();
        super::ui_theme::keep_as_is(ui);
        // Where the composer's stack starts (the reply / command / schedule
        // bars sit on top of the box): "… is typing…" goes above all of it.
        let stack_top = ui.cursor().top();

        // Discord's reply bar (measured in its web app, 2026-11-17): 32 px on
        // top of the box, "Replying to" in 14 px with the name in semibold and
        // its role colour, 16 px in; on the right "@ ON" / "@ OFF" (not for
        // your own messages) and a round ✕ in a 40 px button.
        let mut cancel_reply = false;
        let reply_info = self.reply.as_ref().filter(|r| r.channel == ch).map(|r| {
            let m = self.store.message(ch, r.msg);
            let mine = m.is_some_and(|m| Some(m.author.id) == self.store.me_id());
            (r.author.clone(), m.map_or(t.header_primary, |m| self.name_color(m)), r.mention, mine)
        });
        if let Some((author, name_color, mention, mine)) = reply_info {
            let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
            let p = ui.painter().clone();
            p.rect_filled(bar, Rounding { nw: 8.0, ne: 8.0, sw: 0.0, se: 0.0 }, super::box_bar(&t, t.bg_secondary));
            let mid = bar.center().y;
            let close = Rect::from_min_size(pos2(bar.right() - 44.0, bar.top()), vec2(40.0, 32.0));
            let close_resp = ui.interact(close, ui.id().with(("reply_close", ch.0)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            let cc = if close_resp.hovered() { t.interactive_hover } else { t.header_secondary };
            p.circle_filled(close.center(), 8.0, cc);
            let x = Stroke::new(1.6_f32, t.bg_secondary);
            p.line_segment([close.center() + vec2(-3.0, -3.0), close.center() + vec2(3.0, 3.0)], x);
            p.line_segment([close.center() + vec2(-3.0, 3.0), close.center() + vec2(3.0, -3.0)], x);
            if close_resp.on_hover_text(crate::i18n::tr("Cancel reply")).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                cancel_reply = true;
            }
            let mut text_right = close.left();
            if !mine {
                let (label, color) = if mention { ("@ ON", t.text_link) } else { ("@ OFF", t.text_muted) };
                let font = bold_font(14.0);
                let w = ui.fonts(|f| f.layout_no_wrap(label.to_string(), font.clone(), color).size().x) + 24.0;
                let mr = Rect::from_min_size(pos2(close.left() - w, bar.top()), vec2(w, 32.0));
                let resp = ui.interact(mr, ui.id().with(("reply_mention", ch.0)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                p.text(mr.center(), Align2::CENTER_CENTER, label, font, color);
                // (The line between the two buttons.)
                p.vline(mr.right(), (bar.top() + 8.0)..=(bar.bottom() - 8.0), Stroke::new(1.0_f32, t.border_subtle));
                let tip = if mention { crate::i18n::tr("Click to disable pinging the original author.") } else { crate::i18n::tr("Click to enable pinging the original author.") };
                if resp.on_hover_text(tip).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    if let Some(r) = self.reply.as_mut() {
                        r.mention = !r.mention;
                    }
                }
                text_right = mr.left();
            }
            let tp = p.with_clip_rect(Rect::from_min_max(bar.min, pos2(text_right - 8.0, bar.bottom())));
            let lead = tp.text(pos2(bar.left() + 16.0, mid), Align2::LEFT_CENTER, crate::i18n::tr("Replying to "), FontId::proportional(14.0), t.text_normal);
            super::paint_text_emoji(ui, &tp, pos2(lead.right(), mid), &author, bold_font(14.0), name_color);
        }

        self.command_bar(ui, ch);
        self.schedule_bar(ui, ch);
        self.translate_bar(ui, ch);

        let id = egui::Id::new(("composer", ch.0));
        if std::mem::take(&mut self.compose.focus_composer) {
            ui.memory_mut(|m| m.request_focus(id));
        }
        // (While a command is filled in, its pills have the keyboard: see slash.rs.)
        let commanding = self.compose.command.as_ref().is_some_and(|d| d.channel == ch);
        let focused = self.compose.upload_edit.is_none() && self.compose.remove_attachment.is_none() && !commanding && ui.memory(|m| m.has_focus(id));
        // VoiceMessages: while its button is held, the keyboard leaves the draft alone.
        let recording = self.voice_message_frame(ui, ch);
        let focused = focused && !recording;
        // An input method's Enter picks its word; it doesn't send (#383).
        // (Only this composer's state changes: a thread's is drawn beside it.)
        let was_composing = self.compose.ime_channel == Some(ch);
        let composing = focused && ui.input_mut(|i| i.focused && filter_ime_enter(&mut i.events, was_composing));
        if composing {
            self.compose.ime_channel = Some(ch);
        } else if was_composing {
            self.compose.ime_channel = None;
        }
        // While the command list is up, arrows move in it and Enter/Tab pick.
        let listing = {
            let d = self.drafts.get(&ch).map(String::as_str).unwrap_or("");
            d.starts_with('/') && self.slash_listing(ch, d) && self.compose.command.is_none() && self.compose.apps_dismissed.as_ref().map_or(true, |(c, x)| *c != ch || x != d)
        };
        if focused && listing {
            ui.input_mut(|i| {
                if i.consume_key(Modifiers::NONE, Key::ArrowDown) {
                    self.compose.apps_nav += 1;
                    self.compose.apps_scroll = true;
                }
                if i.consume_key(Modifiers::NONE, Key::ArrowUp) {
                    self.compose.apps_nav -= 1;
                    self.compose.apps_scroll = true;
                }
                if i.consume_key(Modifiers::NONE, Key::Tab) || i.consume_key(Modifiers::NONE, Key::Enter) {
                    self.compose.apps_pick = true;
                }
            });
        }
        // Likewise the "@" member list (it takes Escape too).
        if focused && !listing {
            self.mention_keys(ui, ch);
            self.quick_reply_keys(ui, ch);
        }
        // Discord: Tab in the message box turns keyboard navigation on and
        // stays in the box (which keeps Tab to itself: `lock_focus` below).
        if focused {
            let tab = ui.input_mut(|i| {
                let mut on = false;
                i.events.retain(|e| match e {
                    egui::Event::Key { key: Key::Tab, pressed, modifiers, .. } => {
                        on |= *pressed && !(modifiers.ctrl || modifiers.alt || modifiers.command);
                        false
                    }
                    _ => true,
                });
                on
            });
            if tab {
                self.msg_focus.keyboard = true;
            }
        }
        // Shift + Enter is a new line (egui's `consume_key` ignores an extra
        // Shift, so it has to be ruled out here). With "Send with Ctrl + Enter"
        // on, only Ctrl (Cmd) + Enter sends and a plain Enter is a new line.
        let send = focused
            && ui.input_mut(|i| {
                if self.prefs.ctrl_enter_send {
                    !i.modifiers.shift && i.consume_key(Modifiers::COMMAND, Key::Enter)
                } else {
                    !i.modifiers.shift && i.consume_key(Modifiers::NONE, Key::Enter)
                }
            });
        // Appearance → Chat Box → "Show send message button".
        let mut send_clicked = false;
        // (With a menu, popout or dialog up, Escape just closes that.)
        let escape = ui.input(|i| i.key_pressed(Key::Escape)) && (focused || self.compose.keys_free && self.back_in_composer(ui, ch));
        if escape && !super::shortcuts::popout_up(ui.ctx()) {
            if self.msg_focus.keyboard {
                // Discord: in keyboard mode, Escape just ends it.
                self.msg_focus.keyboard = false;
            } else if self.reply.is_some() {
                cancel_reply = true;
            } else {
                self.escape_chat(ch);
            }
        }
        if cancel_reply {
            self.reply = None;
        }

        let mut draft = self.drafts.remove(&ch).unwrap_or_default();
        // Ctrl+V with files or a picture on the clipboard: they become uploads,
        // like Discord (and any text that came with them isn't pasted too).
        // egui-winit already supplies the plain text, including for Ctrl+Shift+V.
        // (Clicked away from the box, with nothing else focused: as below.)
        let back_in = !recording && !commanding && self.back_in_composer(ui, ch);
        if (focused || back_in) && ui.input(crate::clipboard::pasted) {
            if let Some(clip) = crate::clipboard::read_attachments() {
                ui.input_mut(|i| i.events.retain(|e| !matches!(e, egui::Event::Paste(_))));
                if back_in {
                    self.compose.blurred = None;
                    ui.memory_mut(|m| m.request_focus(id));
                }
                self.add_clip(ch, clip);
            }
        }
        // Pasted text too long for one message becomes message.txt, as in Discord.
        // (Not one of FakeMessage's commands: a file would really be sent.)
        if focused && self.may_attach(ch) && !self.fake_typing(&draft) {
            let fakes = self.rencord.enabled(rencord::plugins::fake_message::ID).is_some();
            let long: Vec<String> = ui.input_mut(|i| {
                let mut long = Vec::new();
                i.events.retain(|e| match e {
                    egui::Event::Paste(text) if pasted_as_file(text) && !(fakes && rencord::plugins::fake_message::looks_like_command(text)) => {
                        long.push(text.replace("\r\n", "\n"));
                        false
                    }
                    _ => true,
                });
                long
            });
            for text in long {
                self.add_upload_bytes(ch, "message.txt".into(), text.into_bytes());
            }
        }
        let caret_before = if focused { delete_whole_atom(ui, id, &mut draft, &self.compose.picked) } else { TextEdit::load_state(ui.ctx(), id).and_then(|s| s.cursor.char_range()) };
        // egui moves the caret on a right-click; keep a selection for Cut / Copy.
        let kept_selection = ui
            .input(|i| i.pointer.button_pressed(egui::PointerButton::Secondary))
            .then(|| TextEdit::load_state(ui.ctx(), id).and_then(|s| s.cursor.char_range()))
            .flatten()
            .filter(|r| r.primary.index != r.secondary.index);
        // ↑ in the empty box: your last message to edit, or in keyboard mode
        // (Discord) the newest message focused.
        let up = focused && draft.is_empty() && ui.input(|i| i.key_pressed(Key::ArrowUp));
        let edit_last = up && !self.msg_focus.keyboard;
        let focus_messages = up && self.msg_focus.keyboard;
        // (Discord quotes a thread's name; a forum post's box asks for a
        // message "in" it.)
        let placeholder = if channel_kind::is_thread(channel.kind) {
            let key = if self.is_post(ch) { "Send a message in \"{name}\"" } else { "Message \"{name}\"" };
            crate::i18n::trf(key, &[("name", &name)])
        } else if channel.guild_id.is_some() {
            crate::i18n::trf("Message #{name}", &[("name", &name)])
        } else {
            crate::i18n::trf("Message @{name}", &[("name", &name)])
        };

        let has_uploads = self.uploads.get(&ch).is_some_and(|u| !u.is_empty());
        let mic = self.voice_message_button_shown(ch, channel, has_uploads);
        let translate = self.translate_button_shown();
        let plugin_buttons = self.plugin_buttons(&draft);
        let (mut plus, mut emoji_at, mut upload_action, mut gif_at) = (None, None, None, None);
        let (mut gift, mut files, mut sticker_at) = (false, false, None);
        // The GIF / sticker / emoji buttons (clicks there toggle the picker).
        let mut expr_buttons = Rect::NOTHING;
        let mut typed_colon: Option<usize> = None;
        let replying = self.reply.as_ref().is_some_and(|r| r.channel == ch);
        // What an AI app types here before it sends it (crate::mcp::hand)
        // shows in the empty box, in the placeholder's place.
        let yours = !draft.is_empty() || has_uploads || replying || commanding || recording;
        let theirs = self.mcp.hand.writes(ch, yours);
        let mut misspelled: Vec<std::ops::Range<usize>> = Vec::new();
        let mut clicked_word: Option<std::ops::Range<usize>> = None;
        let mut apps = false;
        let mut command_send = false;
        // Discord: 56 px inside a 1 px border, 8 px corners; over a client theme
        // the gradient with its 50 % black overlay (like the user panel).
        let themed = t.layered();
        let bg_slot = ui.painter().add(egui::Shape::Noop);
        let resp = Frame::none()
            .fill(if themed { Color32::TRANSPARENT } else { t.input_bg })
            .stroke(Stroke::new(1.0_f32, t.border_subtle))
            .rounding(if replying || commanding { Rounding { nw: 0.0, ne: 0.0, sw: 8.0, se: 8.0 } } else { Rounding::same(8.0) })
            .inner_margin(Margin { left: 1.0, right: 1.0, top: 1.0, bottom: 1.0 })
            .show(ui, |ui| {
                // Pending uploads tray.
                upload_action = self.upload_tray(ui, &t, ch);
                // Discord condenses the right-hand buttons when the box is 450 px
                // wide or less: GIF and sticker go (the emoji picker has their tabs).
                let condensed = ui.available_width() + 2.0 <= 450.0;
                // As the text grows, the buttons stay by its first line, as in
                // Discord. (A command's fields are centred in their row.)
                let command = self.compose.command.as_ref().is_some_and(|d| d.channel == ch);
                let row = |ui: &mut Ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    // A slash command being filled in takes the row (slash.rs).
                    if let Some(row) = self.command_composer(ui, ch) {
                        emoji_at = row.emoji_at;
                        expr_buttons = row.emoji_button;
                        command_send = row.send;
                        if let Some(text) = row.text {
                            draft = text;
                        }
                        return row.edit;
                    }
                    // "+" upload button: a plain 20 px plus in a 32 px button, 12 px in.
                    ui.add_space(11.0);
                    let (row, b) = ui.allocate_exact_size(vec2(32.0, 56.0), Sense::click());
                    let r = Rect::from_center_size(row.center(), vec2(32.0, 32.0));
                    let open = self.compose.plus_menu.is_some_and(|(c, _, _)| c == ch);
                    let c = if b.hovered() || open { t.interactive_hover } else { t.interactive_normal };
                    ui.painter().text(r.center(), Align2::CENTER_CENTER, icon::ADD, icon_font(16.0), c);
                    let b = b.on_hover_cursor(egui::CursorIcon::PointingHand);
                    if b.double_clicked() {
                        files = true;
                    } else if b.clicked() {
                        plus = Some(r);
                    }
                    ui.add_space(16.0);
                    let fake_w = self.fake_chat_buttons(ui, ch);
                    if fake_w > 0.0 {
                        ui.add_space(4.0);
                    }

                    // Gift, GIF, sticker, emoji and Apps sit on the right: 32 px
                    // buttons 8 px apart, 12 px from the edge.
                    // (In the narrowest panels Translate and then Gift go too:
                    // the text needs their room.)
                    let mic_room = if mic { super::voice_message::ROOM } else { 0.0 };
                    // (Each can be switched off in Settings → Messaging.)
                    let show = self.prefs.box_buttons;
                    let (gifs, stickers) = (show.gif && !condensed, show.sticker && !condensed);
                    let mut buttons = [gifs, stickers, show.emoji, show.apps, self.prefs.send_button].into_iter().filter(|shown| *shown).count() as f32;
                    let mut fits = |wanted: bool| {
                        let fits = wanted && ui.available_width() - ((buttons + 1.0) * 40.0 + 12.0) - mic_room >= COMPOSER_TEXT_MIN;
                        buttons += if fits { 1.0 } else { 0.0 };
                        fits
                    };
                    let gifts = fits(show.gift);
                    let translate = fits(translate);
                    let plugin_buttons: Vec<_> = plugin_buttons.iter().copied().filter(|_| fits(true)).collect();
                    let w = (ui.available_width() - (buttons * 40.0 + 12.0) - mic_room).max(60.0);
                    // Emoji show as pictures while you type, like Discord: the
                    // layouter leaves room for each and the images go on top.
                    // (With typing effects the letters are laid out invisible and
                    // painted below, moved and coloured.)
                    let mut fx_style = super::typing_fx::Style::from_prefs(&self.prefs);
                    if self.prefs.legacy_chat_input {
                        (fx_style.anim, fx_style.color) = (0, 0);
                    }
                    let text_color = if fx_style.active() { Color32::TRANSPARENT } else { t.text_normal };
                    let picked = &self.compose.picked;
                    let mut layouter = |ui: &Ui, text: &str, wrap: f32| {
                        let job = composer_layout(ui, &t, text, picked, FontId::proportional(text_px()), text_color, wrap);
                        ui.fonts(|f| f.layout_job(job))
                    };
                    // Typing or pasting with nothing else focused goes back into
                    // the message box (even after clicking in the chat), as in
                    // Discord; focused before the box reads this frame's input.
                    if self.back_in_composer(ui, ch) && ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Text(_) | egui::Event::Paste(_)))) {
                        self.compose.blurred = None;
                        ui.memory_mut(|m| m.request_focus(id));
                    }
                    // (As wide as the text field lays your own text out.)
                    let theirs = theirs.as_deref().map(|text| {
                        let job = composer_layout(ui, &t, text, &[], FontId::proportional(text_px()), t.text_normal, w - 8.0);
                        (text, ui.fonts(|f| f.layout_job(job)))
                    });
                    // (Recording a voice message: the text and the buttons up to Apps are
                    // hidden, and out of reach.)
                    let clip = ui.clip_rect();
                    if recording {
                        ui.set_clip_rect(Rect::NOTHING);
                    }
                    // Behind the text: the mention pills' backgrounds, and the
                    // selection on right-to-left rows (below).
                    let pill_backgrounds = ui.painter().add(Shape::Noop);
                    let rtl_selection = ui.painter().add(Shape::Noop);
                    // Discord's box grows up to half the window's height, then
                    // scrolls (its --custom-channel-textarea-text-area-max-height).
                    let cap = (ui.ctx().screen_rect().height() * 0.5).max(56.0);
                    // (The bottom panel is as tall as the box was, so the box asks
                    // for its room, or it would never grow; top down, or the row
                    // would centre the text in all of it.)
                    let scrolled = ui.vertical(|ui| crate::ui::scroll::vertical().id_salt(("composer_scroll", ch.0)).max_height(cap).min_scrolled_height(cap).auto_shrink([true, true]).show(ui, |ui| {
                        if theirs.is_some() {
                            // (Theirs is painted below, and is the one that moves.)
                            ui.visuals_mut().text_cursor.stroke = Stroke::NONE;
                        }
                        TextEdit::multiline(&mut draft)
                            .id(id)
                            .frame(false)
                            .desired_rows(1)
                            .desired_width(w)
                            .font(FontId::proportional(text_px()))
                            .text_color(t.text_normal)
                            .margin(COMPOSER_MARGIN)
                            .min_size(vec2(0.0, theirs.as_ref().map_or(0.0, |(_, galley)| galley.size().y + 2.0 * COMPOSER_MARGIN.y)))
                            .layouter(&mut layouter)
                            .lock_focus(true)
                            .show(ui)
                    })).inner;
                    let mut out = scrolled.inner;
                    // (The text field answers with its rect without the margins.)
                    let whole = out.response.rect.expand2(COMPOSER_MARGIN);
                    super::slash::keep_keys(ui, id);
                    // What is drawn over the text (emoji, pills, the spell checker's
                    // lines) stays inside the part of it in view.
                    let field_clip = ui.clip_rect();
                    ui.set_clip_rect(field_clip.intersect(scrolled.inner_rect));
                    if let Some(range) = kept_selection.filter(|_| out.response.hovered()) {
                        out.state.cursor.set_char_range(Some(range));
                        out.state.clone().store(ui.ctx(), id);
                    }
                    paint_composer_pills(ui, &t, pill_backgrounds, &out, &draft, &self.compose.picked);
                    paint_rtl_selection(ui, rtl_selection, &out);
                    keep_caret_off_atoms(ui, id, &mut out, &draft, &self.compose.picked, caret_before.map(|r| r.primary.index));
                    let fx_state = fx_style.active().then(|| super::typing_fx::state(ui.ctx(), id));
                    let fx_guard = fx_state.as_ref().map(|s| {
                        let mut st = s.lock().unwrap_or_else(|e| e.into_inner());
                        st.update(&draft, ui.input(|i| i.time));
                        st
                    });
                    let fx = fx_guard.as_deref().map(|state| super::typing_fx::Fx { style: fx_style, state, now: ui.input(|i| i.time), motion: super::animating() });
                    if let Some(fx) = &fx {
                        // (Emoji are pictures, and pills are drawn by the layout.)
                        let skip = composer_atoms(&draft, &self.compose.picked);
                        // (The whole box, margins included: letters hop above their line.)
                        let painter = ui.painter().with_clip_rect(whole.intersect(ui.clip_rect()));
                        fx.paint(&painter, &out.galley, out.galley_pos, &skip, t.text_normal);
                        if fx.moving() {
                            ui.ctx().request_repaint();
                        } else if fx.cycling() && !draft.is_empty() && out.response.has_focus() {
                            ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
                        }
                    }
                    // (An emoji in a pill stays still with it.)
                    let pills = if fx.is_some() { composer_pills(&draft, &self.compose.picked, &composer_emoji_spans(&draft)) } else { Vec::new() };
                    let in_pill = |i: usize| pills.iter().any(|&(s, n, _)| s <= i && i < s + n);
                    paint_composer_emoji(ui, &out.galley, out.galley_pos, out.text_clip_rect, &draft, &|i| fx.as_ref().filter(|_| !in_pill(i)).map_or(egui::Vec2::ZERO, |f| f.transform(i).0));
                    drop(fx);
                    drop(fx_guard);
                    if let Some((text, galley)) = &theirs {
                        let view = whole.intersect(ui.clip_rect());
                        // (Of more than the box shows, its end.)
                        let over = (out.galley_pos.y + galley.size().y + COMPOSER_MARGIN.y - view.bottom()).max(0.0);
                        let at = out.galley_pos - vec2(0.0, over);
                        ui.painter().with_clip_rect(view).galley(at, galley.clone(), t.text_normal);
                        paint_composer_emoji(ui, galley, at, view, text, &|_| egui::Vec2::ZERO);
                        self.mcp.hand.caret = Some(galley.pos_from_cursor(&galley.end()).translate(at.to_vec2()));
                    } else if draft.is_empty() {
                        // The placeholder, with any emoji in the channel's name drawn
                        // as pictures (a plain hint showed them as boxes).
                        let hint = if t.light { t.text_muted } else { crate::style::rgba(240, 240, 245, 102) };
                        let clip = ui.painter().with_clip_rect(out.response.rect.intersect(ui.clip_rect()));
                        // Too long for the box: cut with "…" like Discord's placeholder.
                        let room = out.response.rect.right() - out.galley_pos.x - 4.0;
                        let width = |s: &str| ui.fonts(|f| f.layout_no_wrap(s.to_string(), FontId::proportional(text_px()), hint).size().x);
                        let mut shown = placeholder.clone();
                        if width(&shown) > room {
                            let chars: Vec<char> = placeholder.chars().collect();
                            let (mut lo, mut hi) = (0usize, chars.len());
                            while lo < hi {
                                let mid = (lo + hi + 1) / 2;
                                let s: String = chars[..mid].iter().collect::<String>() + "…";
                                if width(&s) <= room { lo = mid } else { hi = mid - 1 }
                            }
                            shown = chars[..lo].iter().collect::<String>().trim_end().to_string() + "…";
                        }
                        super::paint_text_emoji(ui, &clip, pos2(out.galley_pos.x, out.response.rect.center().y), &shown, FontId::proportional(text_px()), hint);
                    }
                    // Spell checking: a red wavy line under each misspelled word
                    // (not the one still being typed).
                    let caret = out.cursor_range.filter(|_| out.response.has_focus()).map(|c| char_to_byte(&draft, c.primary.ccursor.index));
                    misspelled = crate::spellcheck::misspelled(&draft, caret);
                    paint_misspellings(ui, &out, &draft, &misspelled);
                    if out.response.secondary_clicked() {
                        // Which word the right-click landed on (for the menu's corrections).
                        clicked_word = out.response.interact_pointer_pos().and_then(|p| {
                            let at = char_to_byte(&draft, out.galley.cursor_from_pos(p - out.galley_pos).ccursor.index);
                            // (Checked without the "word being typed" exception: the
                            // right-click itself has just put the caret in this word,
                            // which used to hide it from the menu's corrections.)
                            crate::spellcheck::misspelled(&draft, None).into_iter().find(|r| at >= r.start && at <= r.end)
                        });
                    }
                    if out.response.changed() {
                        typed_colon = out.cursor_range.map(|c| c.primary.ccursor.index);
                    }
                    // Discord's formatting bar over a mouse selection (last: it can change the draft).
                    if super::format_bar::floating(ui, &out, id, &mut draft, usize::MAX) {
                        ui.ctx().request_repaint();
                    }
                    ui.set_clip_rect(field_clip);
                    let mut edit = out.response;
                    // (What anchors to the box, the pickers for one, goes by the part in view.)
                    edit.rect = edit.rect.intersect(scrolled.inner_rect);

                    // One of the right-hand buttons: 32 px wide, the full row tall.
                    let mut first = true;
                    let mut button = |ui: &mut Ui| {
                        if !std::mem::take(&mut first) {
                            ui.add_space(8.0);
                        }
                        let (r, b) = ui.allocate_exact_size(vec2(32.0, 56.0), Sense::click());
                        (r, b.on_hover_cursor(egui::CursorIcon::PointingHand))
                    };

                    // The plugins' buttons (Vencord's chat bar buttons come first).
                    for button in plugin_buttons {
                        self.plugin_button(ui, ch, button, &draft);
                    }
                    if translate {
                        self.translate_button(ui, ch);
                    }

                    // Gift button: a gift box (opens Nitro gifting).
                    if gifts {
                        let (r, b) = button(ui);
                        let c = if b.hovered() { t.interactive_hover } else { t.interactive_normal };
                        super::compose_tools::paint_gift(ui.painter(), r.center(), c);
                        gift = b.on_hover_text(crate::i18n::tr("Send a gift")).clicked();
                    }

                    if gifs {
                        // GIF button: Discord's outlined "GIF" glyph.
                        let (r, b) = button(ui);
                        expr_buttons = expr_buttons.union(r);
                        let open = self.expression_open(ch, crate::features::ExpressionTab::Gifs);
                        let c = if b.hovered() || open { t.interactive_hover } else { t.interactive_normal };
                        // Just after a GIF became a favourite: Discord's pulse, and
                        // "Added to Favorites" over it while there are at most two.
                        let added = super::gif_star::since_added(ui.ctx());
                        super::gif_star::paint_gif_button(ui, r.center(), c, added);
                        let few = self.compose.frecency.as_ref().is_some_and(|f| f.favorite_gifs.len() <= 2);
                        let b = if added.is_some() && few {
                            egui::show_tooltip_for(ui.ctx(), ui.layer_id(), b.id, &r, |ui| ui.label(crate::i18n::tr("Added to Favourites")));
                            b
                        } else {
                            b.on_hover_text(crate::i18n::tr("Open GIF picker"))
                        };
                        if b.clicked() {
                            gif_at = Some(r.right_top());
                        }
                    }

                    if stickers {
                        let (r, b) = button(ui);
                        expr_buttons = expr_buttons.union(r);
                        let open = self.expression_open(ch, crate::features::ExpressionTab::Stickers);
                        let c = if b.hovered() || open { t.interactive_hover } else { t.interactive_normal };
                        super::compose_tools::paint_sticker(ui.painter(), r.center(), c);
                        if b.on_hover_text(crate::i18n::tr("Open sticker picker")).clicked() {
                            sticker_at = Some(r.right_top());
                        }
                    }

                    if show.emoji {
                        let (r, b) = button(ui);
                        expr_buttons = expr_buttons.union(r);
                        let open = self.expression_open(ch, crate::features::ExpressionTab::Emoji);
                        let c = if b.hovered() || open { t.interactive_hover } else { t.interactive_normal };
                        ui.painter().text(r.center(), Align2::CENTER_CENTER, icon::EMOJI, icon_font(20.0), c);
                        if b.on_hover_text(crate::i18n::tr("Select emoji")).clicked() {
                            emoji_at = Some(r.right_top());
                        }
                    }

                    // Apps button (Discord's app launcher: the command list).
                    if show.apps {
                        let (r, b) = button(ui);
                        let c = if b.hovered() { t.interactive_hover } else { t.interactive_normal };
                        super::compose_tools::paint_apps(ui.painter(), r.center(), c);
                        apps = b.on_hover_text(crate::i18n::tr("Apps")).clicked();
                    }
                    if recording {
                        // The strip takes the text's place (with its margins, the row's full
                        // height) and the buttons up to here, which stay hidden, as on mobile.
                        ui.set_clip_rect(clip);
                        self.voice_message_strip(ui, edit.rect.expand2(COMPOSER_MARGIN).with_max_x(ui.cursor().left()));
                    }
                    if mic {
                        self.voice_message_button(ui, ch);
                    }
                    if self.prefs.send_button {
                        let (r, b) = button(ui);
                        // (Attachments alone can be sent too, #385.)
                        let ready = !draft.trim().is_empty() || has_uploads;
                        let sq = Rect::from_center_size(r.center(), vec2(32.0, 32.0));
                        ui.painter().rect_filled(sq, 8.0, if !ready { t.accent.gamma_multiply(0.4) } else if b.hovered() { t.accent_hover() } else { t.accent });
                        let c = r.center();
                        let plane = [c + vec2(-7.0, -7.0), c + vec2(8.0, 0.0), c + vec2(-7.0, 7.0), c + vec2(-4.0, 0.0)];
                        let ink = if ready { Color32::WHITE } else { crate::style::rgba(255, 255, 255, 120) };
                        ui.painter().add(Shape::convex_polygon(vec![plane[0], plane[1], plane[3]], ink, Stroke::NONE));
                        ui.painter().add(Shape::convex_polygon(vec![plane[3], plane[1], plane[2]], ink, Stroke::NONE));
                        send_clicked = b.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(crate::i18n::tr("Send Message")).clicked() && ready;
                    }
                    ui.add_space(12.0);
                    edit
                };
                if command { ui.horizontal(row).inner } else { ui.horizontal_top(row).inner }
            });
        let composer_frame = resp.response.rect;
        if !yours {
            arrow::drawn(ui, Place::Box(ch), composer_frame);
        }
        let resp = resp.inner;
        // Right-click: Discord's menu (see message_box.rs).
        if resp.secondary_clicked() {
            let at = resp.interact_pointer_pos().unwrap_or(resp.rect.center());
            self.compose.text_menu = Some((ch, at, ui.ctx().cumulative_pass_nr()));
            self.compose.text_menu_word = clicked_word.map(|r| {
                let word = draft[r.clone()].to_string();
                crate::spellcheck::request_suggestions(&word);
                (r, word)
            });
            ui.memory_mut(|m| m.request_focus(id));
        }
        self.composer_menu(ui.ctx(), ch, id, &mut draft);
        if let Some(shapes) = super::theme_surface_shapes(ui.ctx(), composer_frame, 8.0, super::surface::INPUT, &t) {
            ui.painter().set(bg_slot, egui::Shape::Vec(shapes));
        }
        if apps {
            draft = "/".into();
            self.compose.apps_dismissed = None;
            ui.memory_mut(|m| m.request_focus(id));
        }

        // With a split thread open there are two message boxes: the one in
        // use says where the lists go and what "@" is being typed (the
        // channel's, drawn last, wrote over the thread's).
        if ui.memory(|m| m.has_focus(id)) {
            self.compose.composer_owner = Some(ch);
        }
        let other = self.compose.composer_owner.filter(|&o| o != ch && (Some(o) == self.current_channel || Some(o) == self.split_thread()));
        if other.is_none() {
            self.compose.composer_rect = Some((ch, composer_frame));
            // (A message being edited has the list then.)
            if self.focused_edit(ui.ctx()).is_none() {
                // (FakeMessage's commands: Discord isn't asked for the member they name.)
                self.track_mention(ui.ctx(), ch, id, if self.fake_typing(&draft) { "" } else { &draft });
            }
        }
        if resp.changed() && draft.is_empty() {
            self.typing_signal.emptied(ch);
        } else if resp.changed() && crate::typing_signal::says_something(&draft) && !self.fake_typing(&draft) {
            self.typing_signal.typed(ch, std::time::Instant::now());
        }
        // Typing the closing ':' of :name: turns it into the emoji right away.
        if let Some(cursor) = typed_colon {
            let count = draft.chars().count();
            if cursor > 0 && draft.chars().nth(cursor - 1) == Some(':') {
                let expanded = self.expand_shortcodes(&draft, ch);
                if expanded != draft {
                    let new_cursor = (cursor + expanded.chars().count()).saturating_sub(count);
                    draft = expanded;
                    if let Some(mut state) = TextEdit::load_state(ui.ctx(), id) {
                        let cc = egui::text::CCursor::new(new_cursor);
                        state.cursor.set_char_range(Some(egui::text::CCursorRange::one(cc)));
                        state.store(ui.ctx(), id);
                    }
                }
            }
        }
        let send = send || send_clicked;
        if command_send {
            self.submit_command(ch);
        } else if send {
            let text = draft.trim().to_string();
            // "/fakemessage" and "/fakecall" (FakeMessage) are commands of
            // their own: nothing goes to Discord, slowmode or translate.
            if let Some(done) = self.fake_command(ch, &text) {
                if done {
                    draft.clear();
                }
            } else if let Some((len, limit)) = over_limit(&text, self.store.me.as_ref().and_then(|u| u.premium_type)) {
                // Without Nitro Discord offers the message as a file instead
                // (beside a Nitro ad RustCord leaves out); with it, only the alert.
                let upload = (limit < 4000 && self.may_attach(ch)).then_some(ch);
                self.compose.too_long = Some((len, limit, upload));
            } else if self.hold_for_translation(ch, &text) {
                // (Auto Translate: the translation goes in the box first, see translate_send.)
            } else if self.compose.schedule.is_some_and(|(c, _)| c == ch) {
                if self.compressing(ch) {
                    self.toast(crate::i18n::tr("Wait for compression to finish."), true);
                } else if !text.is_empty() || has_uploads {
                    draft.clear();
                    self.send_scheduled(ch, text);
                }
            } else if (!text.is_empty() || has_uploads) && self.slowmode_holds(ch) {
                // (Slowmode: kept in the box.)
            } else if self.compressing(ch) {
                // (CompressToFit: the files aren't ready to go yet.)
                self.toast(crate::i18n::tr("Wait for compression to finish."), true);
            } else if !text.is_empty() || has_uploads {
                draft.clear();
                // "+:name:" and "s/old/new/" do what they say instead of being sent.
                if !self.typed_shortcut(ch, &text) {
                    self.send_message(ch, text);
                }
            }
        }
        // A changed draft goes to nav.json (2 s after the last change).
        let hash = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            draft.hash(&mut h);
            h.finish()
        };
        if self.draft_seen.0 == ch && self.draft_seen.1 != hash {
            self.nav_dirty.set(Some(std::time::Instant::now()));
        }
        self.draft_seen = (ch, hash);
        self.drafts.insert(ch, draft);
        if let Some(action) = upload_action {
            self.apply_upload_action(ui.ctx(), ch, action);
        }
        if let Some(r) = plus {
            self.toggle_plus_menu(ch, r);
        }
        // Twice on the "+" goes straight to the files, as on Discord.
        if files {
            self.compose.plus_menu = None;
            if self.may_attach(ch) {
                self.pick_files(ch);
            }
        }
        if gift {
            self.open_store_page(crate::features::StorePage::Nitro);
        }
        // GIF / sticker / emoji: one expression picker over the composer's
        // right edge, on that tab (again on the open tab closes it).
        // (While one is open, the buttons that toggle it are its own box's.)
        if self.compose.expression.as_ref().is_none_or(|p| p.channel == ch) {
            self.compose.expression_buttons = Some(expr_buttons);
        }
        let expr_anchor = composer_frame.right_top();
        // (For Ctrl + E / G / S, and a sign the box takes uploads: Ctrl + Shift + U.)
        // (The pass read first: the context is locked inside data_mut.)
        let pass = ui.ctx().cumulative_pass_nr();
        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(EXPRESSION_ANCHOR), (ch, expr_anchor, pass)));
        for (wanted, tab) in [
            (gif_at, crate::features::ExpressionTab::Gifs),
            (sticker_at, crate::features::ExpressionTab::Stickers),
            (emoji_at, crate::features::ExpressionTab::Emoji),
        ] {
            if wanted.is_some() {
                self.toggle_expression(ch, tab, expr_anchor);
            }
        }

        if focus_messages {
            self.focus_newest_message(ch);
            ui.memory_mut(|m| m.surrender_focus(id));
        }
        if edit_last {
            let me = self.store.me_id();
            let last = self.store.messages.get(&ch).and_then(|cm| {
                cm.list
                    .iter()
                    .rev()
                    .find(|m| Some(m.author.id) == me && m.is_live() && editable(m))
                    .map(|m| m.id)
            });
            if let Some(msg) = last {
                self.start_edit(ch, msg);
            }
        }

        // Clicking anywhere off the message box lets go of it: it stops taking what
        // you type until you click it again or open another channel.
        let pressed_off = ui.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !composer_frame.contains(p)));
        if pressed_off {
            self.compose.blurred = Some(ch);
            ui.memory_mut(|m| {
                if m.has_focus(id) {
                    m.surrender_focus(id);
                }
            });
        } else if ui.memory(|m| m.has_focus(id)) || self.compose.blurred.is_some_and(|c| c != ch) {
            self.compose.blurred = None;
        }
        // Otherwise keep the composer focused, like Discord, unless something else wants focus.
        let free = ui.memory(|m| m.focused().is_none());
        if !ui.input(|i| i.key_pressed(Key::Escape)) {
            self.compose.keys_free = free;
        }
        let nothing_focused = free && self.compose.blurred != Some(ch);
        let overlay = self.settings_open
            || self.shortcuts_open
            || self.server_settings_is_open()
            || self.full_profile.is_some()
            || self.quest_video.is_some()
            || self.compose.poll.is_some()
            || self.compose.upload_edit.is_some()
            || self.compose.remove_attachment.is_some()
            || self.compose.schedule_dialog.is_some()
            || self.compose.expression.is_some()
            || self.emoji_picker.is_some()
            || self.compose.new_thread.is_some()
            || self.thread_dialog_open()
            || self.compose.too_long.is_some()
            || self.christmas
            || self.new_year.up()
            || self.whats_new
            || super::translate_send::modal_open(ui.ctx());
        if nothing_focused && !overlay && self.editing.is_none() && self.context_menu.is_none() && self.msg_focus.msg.is_none() && !super::shortcuts::other_dialog_up(ui.ctx()) {
            ui.memory_mut(|m| m.request_focus(id));
        }

        // Discord: "… is typing…" in the 24 px just above the box (over the
        // chat's bottom edge), names in semibold, after three bouncing dots.
        // With a "Replying to" bar (or a command / schedule bar) on the box,
        // the line moves up above that bar instead of drawing through it.
        let band_bottom = stack_top.min(composer_frame.top());
        let band = Rect::from_min_max(pos2(composer_frame.left(), band_bottom - 24.0), pos2(composer_frame.right(), band_bottom));
        let right = self.slowmode_timer(ui, ch, band);
        self.character_counter(ui, ch, band, right);
        let names = self.store.typing_names(ch);
        if !names.is_empty() {
            let p = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Middle, egui::Id::new(("typing", ch.0)))).with_clip_rect(band);
            // (The place for what keeps it readable over messages, see below.)
            let under = p.with_clip_rect(band.expand2(vec2(8.0, 8.0)));
            let fade = under.add(egui::Shape::Noop);
            // The dots bounce only while the window animates (focused, and
            // without Reduced Motion): in the background they stand still and
            // the window stays idle.
            let still = self.rencord.enabled(rencord::plugins::no_typing_animation::ID).is_some();
            let moves = super::animating() && !still;
            // Somebody's own typing indicator: their emojis, centred over the
            // message box's 40 px button, and their word for "typing".
            let style = self.store.typing_style(ch);
            let is_typing = crate::i18n::tr(style.map_or(" is typing…", |s| s.verb()));
            let text_left = match style.filter(|s| s.has_emojis()) {
                Some(style) => {
                    super::typing_style::paint(ui, &p, pos2(band.left() + 16.0 + 20.0, band.center().y), style, moves);
                    band.left() + 16.0 + 40.0 + 16.0
                }
                None => {
                    super::typing_dots::paint(&p, pos2(band.left() + 16.0 + 4.0, band.center().y), t.text_normal, moves);
                    band.left() + 16.0 + 24.0
                }
            };
            // Rencord's TypingTweaks (Vencord's): avatars and role colours
            // beside the names, and when several people type, who they are.
            let text_right = if let Some(plugin) = self.rencord.enabled(rencord::plugins::ui_plugins::TYPING_TWEAKS_ID) {
                let show_avatars = plugin.settings.bool("showAvatars");
                let show_colors = plugin.settings.bool("showRoleColors");
                let alternative = plugin.settings.bool("alternativeFormatting");
                let guild = self.store.channels.get(&ch).and_then(|c| c.guild_id);
                let colors_on = show_colors && super::ROLE_COLORS.load(std::sync::atomic::Ordering::Relaxed) == 0;
                let rows: Vec<TypingRow> = self
                    .store
                    .typing_users(ch)
                    .into_iter()
                    .map(|(user, name)| {
                        let user_data = self.store.users.get(&user);
                        let avatar = user_data.map(|u| super::avatar_uri(u, 32, false));
                        let color = guild
                            .filter(|_| colors_on)
                            .and_then(|g| Some((g, self.store.members.get(&(g, user))?)))
                            .and_then(|(g, m)| self.store.role_color(Some(g), &m.roles))
                            .map_or(t.header_primary, |c| Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8));
                        TypingRow { avatar, name, color }
                    })
                    .collect();
                let n = rows.len();
                let y = band.center().y;
                let mut x = text_left;
                if n <= 2 {
                    for (i, row) in rows.iter().enumerate() {
                        if i > 0 {
                            paint_typing_word(&p, y, &mut x, crate::i18n::tr(" and "), t.text_muted);
                        }
                        paint_typing_row(&p, ui.ctx(), show_avatars, y, &mut x, row);
                    }
                    paint_typing_word(&p, y, &mut x, if n == 1 { is_typing } else { crate::i18n::tr(" are typing…") }, t.text_muted);
                } else if alternative {
                    // Vencord's: the first two, and how many more.
                    paint_typing_row(&p, ui.ctx(), show_avatars, y, &mut x, &rows[0]);
                    paint_typing_word(&p, y, &mut x, ", ", t.text_muted);
                    paint_typing_row(&p, ui.ctx(), show_avatars, y, &mut x, &rows[1]);
                    let tail = crate::i18n::trf(" and {count} others are typing…", &[("count", &(n - 2))]);
                    paint_typing_word(&p, y, &mut x, &tail, t.text_muted);
                } else {
                    paint_typing_word(&p, y, &mut x, crate::i18n::tr("Several people are typing…"), t.text_muted);
                }
                x
            } else {
                let bold = bold_font(12.0);
                let plain = crate::style::medium(12.0);
                let mut job = egui::text::LayoutJob::default();
                let mut push = |s: &str, strong: bool| {
                    let (font, color) = if strong { (bold.clone(), t.text_normal) } else { (plain.clone(), t.text_muted) };
                    job.append(s, 0.0, egui::TextFormat { font_id: font, color, ..Default::default() });
                };
                match names.len() {
                    1 => {
                        push(&names[0], true);
                        push(is_typing, false);
                    }
                    2 => {
                        push(&names[0], true);
                        push(crate::i18n::tr(" and "), false);
                        push(&names[1], true);
                        push(crate::i18n::tr(" are typing…"), false);
                    }
                    _ => push(crate::i18n::tr("Several people are typing…"), false),
                }
                let galley = p.layout_job(job);
                let right = text_left + galley.size().x;
                p.galley(pos2(text_left, band.center().y - galley.size().y / 2.0), galley, t.text_normal);
                right
            };
            // Scrolled up, messages reach down behind it: they fade away under
            // the line, so that it can be read. (Not with a theme's gradient or
            // a see-through window, which have no one colour to fade into.)
            let page = t.page(t.bg_primary);
            let scrolled_up = ui.data(|d| d.get_temp::<bool>(egui::Id::new(("chat_at_bottom", ch.0)))) == Some(false);
            if scrolled_up && page.is_opaque() {
                under.set(fade, fade_under(band, text_right, page));
            }
        }
    }

    /// Discord's slowmode timer at the right end of the typing line: the
    /// wait left after your last message, "Slowmode is enabled." when there
    /// is none, or "Slowmode Immune"; the interval in its tooltip. Returns
    /// where it begins: what else goes on the line ends there.
    fn slowmode_timer(&mut self, ui: &mut Ui, ch: Id, band: Rect) -> f32 {
        let end = band.right() - 16.0;
        let Some(channel) = self.store.channels.get(&ch) else { return end };
        let interval = channel.rate_limit_per_user;
        if interval == 0 {
            return end;
        }
        let t = &self.theme;
        let immune = self.store.bypasses_slowmode(channel);
        let left = (!immune).then(|| self.slowmode_left(ch)).flatten();
        let label = match left {
            _ if immune => crate::i18n::tr("Slowmode Immune").to_string(),
            Some(d) => {
                let s = d.as_secs();
                if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
            }
            None => crate::i18n::tr("Slowmode is enabled.").to_string(),
        };
        let flash = self.slowmode_flash.filter(|(c, at)| *c == ch && at.elapsed().as_secs_f32() < 1.0);
        let color = if flash.is_some() { t.danger } else { t.text_muted };
        let p = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Middle, egui::Id::new(("slowmode", ch.0)))).with_clip_rect(band);
        let galley = p.layout_no_wrap(label, crate::style::medium(12.0), color);
        // (Right-aligned, 16 px in; a 12 px timer, 4 px, the text.)
        let right = band.right() - 16.0;
        let text_left = right - galley.size().x;
        let y = band.center().y;
        p.text(pos2(text_left - 4.0 - 6.0, y), Align2::CENTER_CENTER, icon::TIMER, icon_font(12.0), color);
        p.galley(pos2(text_left, y - galley.size().y / 2.0), galley, color);
        let hit = Rect::from_min_max(pos2(text_left - 22.0, band.top()), pos2(right, band.bottom()));
        let tip = match interval {
            s if s >= 3600 && s % 3600 == 0 => crate::i18n::trf("Slowmode is enabled. Members can send one message every {hours} hours", &[("hours", &(s / 3600))]),
            s if s >= 60 && s % 60 == 0 => crate::i18n::trf("Slowmode is enabled. Members can send one message every {minutes} minutes", &[("minutes", &(s / 60))]),
            s => crate::i18n::trf("Slowmode is enabled. Members can send one message every {seconds} seconds.", &[("seconds", &s)]),
        };
        tip_over_chat(ui, egui::Id::new(("slowmode_tip", ch.0)), hit, t, &tip);
        // Ticks once a second while it counts (and once more when the red fades).
        if let Some(d) = left.filter(|_| self.slowmode_counts(ch)) {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(u64::from(d.subsec_millis()) + 1));
        }
        if let Some((_, at)) = flash {
            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f32((1.0 - at.elapsed().as_secs_f32()).max(0.0)));
        } else if self.slowmode_flash.is_some_and(|(c, _)| c == ch) {
            self.slowmode_flash = None;
        }
        hit.left() - 12.0
    }

    /// Rencord's CharacterCounter: the message's length and Discord's limit,
    /// ending at `right` on the typing line. Nothing for an empty box.
    fn character_counter(&self, ui: &Ui, ch: Id, band: Rect, right: f32) {
        use rencord::plugins::vencord_ui::{fill, Fill, CHARACTER_COUNTER_ID};
        let Some(plugin) = self.rencord.enabled(CHARACTER_COUNTER_ID) else { return };
        let Some(text) = self.drafts.get(&ch).map(|d| d.trim()).filter(|d| !d.is_empty()) else { return };
        let (len, limit) = message_length(text, self.store.me.as_ref().and_then(|u| u.premium_type));
        let t = &self.theme;
        let color = match fill(len, limit) {
            _ if !plugin.settings.bool("colorEffects") => t.text_muted,
            Fill::Low => t.text_muted,
            Fill::Half => Color32::from_rgb(0xf0, 0xb2, 0x32),
            Fill::High => Color32::from_rgb(0xf2, 0x7b, 0x32),
            Fill::Full => t.danger,
        };
        let p = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Middle, egui::Id::new(("character_counter", ch.0)))).with_clip_rect(band);
        p.text(pos2(right, band.center().y), Align2::RIGHT_CENTER, format!("{len}/{limit}"), crate::style::medium(12.0), color);
    }

    // ---- context menu -------------------------------------------------------

    pub fn context_menu_ui(&mut self, ctx: &egui::Context) {
        // Copy Image / Save Image finishing in the background.
        for (text, error) in crate::media_copy::poll(ctx) {
            if error {
                self.toast_failure(text);
            } else {
                self.toast_success(text);
            }
        }
        let Some(cm) = self.context_menu else { return };
        let media = super::menu_media(ctx);
        let video = super::menu_video(ctx).filter(|_| media.is_none());
        // Opened on a link in the text: its Copy Link / Open Link (the browser).
        let text_link = super::menu_link(ctx).filter(|_| media.is_none() && video.is_none());
        let Some(m) = self.store.message(cm.channel, cm.msg).cloned().or_else(|| self.rencord.fake_message(cm.channel, cm.msg)) else {
            self.context_menu = None;
            return;
        };
        let t = self.theme.clone();
        let mine = Some(m.author.id) == self.store.me_id() && !m.meta.fake;
        let live = m.is_live();
        // (Everyone's but your own and Discord's system messages.)
        let reportable = live && !mine && !m.author.system && m.kind != 67;
        let can_pin = self.can_pin(cm.channel);
        let can_react = self.can_add_reactions(cm.channel);
        let moderates = self.can_manage_messages(cm.channel);
        // (A checked message's menu is about all the checked ones.)
        let picked = self.picked_with(cm.channel, cm.msg);
        let clicked_emoji = ctx.data(|d| d.get_temp::<(Id, u64, ReactionEmoji)>(egui::Id::new("reaction_context")))
            .filter(|(id, frame, emoji)| *id == cm.msg && *frame == cm.opened_frame && m.reactions.iter().any(|r| r.emoji.same(emoji)))
            .map(|(_, _, emoji)| emoji);
        let can_thread = self.can_create_thread(&m);
        let plugin_actions = self.rencord.message_actions(&m);
        let speaking = self.is_speaking_message(cm.msg);
        let quick = self.quick_reactions(cm.channel, QuickPlace::Menu);
        // Bookmarks and reminders, as Discord web offers them: not in a
        // server channel whose history you can't read (unless already saved).
        let saved = self.saved.get(cm.channel, cm.msg).cloned();
        let bookmarked = self.saved.is_bookmarked(cm.msg);
        let private = self.store.channels.get(&cm.channel).is_some_and(|c| c.guild_id.is_none());
        const READ_MESSAGE_HISTORY: u64 = 1 << 16;
        let can_save = live
            && self.saved.loaded
            && (saved.is_some() || bookmarked || private || self.store.channels.get(&cm.channel).and_then(|c| self.store.channel_perms(c)).is_none_or(|p| p & READ_MESSAGE_HISTORY != 0));
        let reminder_due = saved.as_ref().and_then(|s| s.due_at);
        let remind_sub_id = egui::Id::new("msg_remind_sub");
        let (mut remind_open, last_sub): (bool, Rect) = ctx.data(|d| d.get_temp(remind_sub_id)).unwrap_or((false, Rect::NOTHING));
        let mut remind_row = Rect::NOTHING;
        // "Add Reaction" ▸: more of them, by name.
        let react_sub_id = egui::Id::new("msg_react_sub");
        let (mut react_open, last_react): (bool, Rect) = ctx.data(|d| d.get_temp::<(u64, bool, Rect)>(react_sub_id)).filter(|(opened, ..)| *opened == cm.opened_frame).map_or((false, Rect::NOTHING), |(_, open, rect)| (open, rect));
        let mut react_row = Rect::NOTHING;
        // "Apps" ▸: the apps' message commands (Discord leaves it out of
        // channels without text, and media posts).
        let apps_sub_id = egui::Id::new("msg_apps_sub");
        // (Kept for this menu only: a new one starts with it closed.)
        let (mut apps_open, last_apps): (bool, Vec<Rect>) = ctx.data(|d| d.get_temp::<(u64, bool, Vec<Rect>)>(apps_sub_id)).filter(|(opened, ..)| *opened == cm.opened_frame).map(|(_, open, rects)| (open, rects)).unwrap_or_default();
        let mut apps_row = Rect::NOTHING;
        let apps_here = live && self.store.channels.get(&cm.channel).is_some_and(|c| channel_kind::is_text(c.kind) && c.kind != channel_kind::GUILD_MEDIA);

        enum Choice {
            StopSpeaking,
            React(ReactionEmoji),
            AddReaction(Pos2),
            Edit,
            Reply,
            Forward,
            CreateThread,
            CopyText,
            CopyPicked,
            DeletePicked,
            Reactions,
            ClearReactions(Option<ReactionEmoji>),
            EndPoll,
            Pin,
            MarkUnread,
            CopyLink,
            Speak,
            Report,
            Delete,
            CopyId,
            Plugin(usize, &'static str),
            CopyImage,
            CopyPictureText,
            SaveImage,
            SaveVoice,
            SaveVideo,
            CopyMediaLink,
            OpenMediaLink,
            CopyTextLink,
            OpenTextLink,
            Bookmark(bool),
            RemindAt(i64),
            RemindComplete,
            RemindCustom,
        }
        let mut choice = None;

        let area = egui::Area::new(egui::Id::new("message_context_menu"))
            .order(Order::Foreground)
            .fixed_pos(cm.pos)
            .constrain_to(ctx.screen_rect().shrink(8.0))
            .show(ctx, |ui| {
                super::scroll::menu(ui, super::ctx_menu_frame(&t), |ui| {
                    super::menu_width(ui, if moderates && clicked_emoji.is_some() { 264.0 } else { 204.0 });
                    ui.spacing_mut().item_spacing.y = 1.0;
                    if live {
                        // Frequently used reactions and "Add Reaction", where you
                        // may add new ones (Discord leaves both out elsewhere).
                        if can_react {
                            if !quick.is_empty() {
                                // (Four side by side, 46.5 px each in a menu 204 px wide.)
                                let each = (ui.available_width() - 3.0 * 6.0) / 4.0;
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    for q in quick.iter() {
                                        let (r, b) = ui.allocate_exact_size(vec2(each, 44.0), Sense::click());
                                        let b = b.on_hover_cursor(egui::CursorIcon::PointingHand);
                                        ui.painter().rect_filled(r, 8.0, if b.hovered() { t.bg_hover } else { t.bg_secondary });
                                        let s = if b.hovered() { 26.0 } else { 24.0 };
                                        egui::Image::new(q.picture()).paint_at(ui, Rect::from_center_size(r.center(), vec2(s, s)));
                                        if b.on_hover_text(format!(":{}:", q.name)).clicked() {
                                            choice = Some(Choice::React(q.emoji.clone()));
                                        }
                                    }
                                });
                                ui.add_space(6.0);
                            }
                            let r = menu_row(ui, &t, icon::EMOJI, "Add Reaction", false, true);
                            react_row = r.rect;
                            if r.clicked() {
                                choice = Some(Choice::AddReaction(r.rect.right_top()));
                            }
                            menu_separator(ui, &t);
                        }
                        if mine && editable(&m) && menu_row(ui, &t, icon::EDIT, "Edit Message", false, false).clicked() {
                            choice = Some(Choice::Edit);
                        }
                        if self.can_reply(cm.channel) && menu_row(ui, &t, icon::REPLY, "Reply", false, false).clicked() {
                            choice = Some(Choice::Reply);
                        }
                        if menu_row(ui, &t, icon::FORWARD, "Forward", false, false).clicked() {
                            choice = Some(Choice::Forward);
                        }
                        if can_thread && menu_row(ui, &t, icon::THREAD, "Create Thread", false, false).clicked() {
                            choice = Some(Choice::CreateThread);
                        }
                        menu_separator(ui, &t);
                    }
                    if let Some((_, n)) = &picked {
                        if menu_row(ui, &t, icon::COPY, &crate::i18n::trf("Copy {n} Messages", &[("n", n)]), false, false).clicked() {
                            choice = Some(Choice::CopyPicked);
                        }
                    } else if m.text_to_copy().is_some() && menu_row(ui, &t, icon::COPY, "Copy Text", false, false).clicked() {
                        choice = Some(Choice::CopyText);
                    }
                    if !m.reactions.is_empty() && menu_row(ui, &t, icon::EMOJI, "View Reactions", false, false).clicked() {
                        choice = Some(Choice::Reactions);
                    }
                    if live && mine && !self.store.lurking_in(cm.channel) && m.poll.as_ref().is_some_and(|poll| !super::compose_tools::poll_closed(poll))
                        && menu_row(ui, &t, icon::CLOSE, "End Poll Now", true, false).clicked()
                    {
                        choice = Some(Choice::EndPoll);
                    }
                    if live && moderates && !m.reactions.is_empty() {
                        if let Some(emoji) = &clicked_emoji {
                            if menu_row(ui, &t, icon::DELETE, "Remove Reactions for Emoji", true, false).clicked() {
                                choice = Some(Choice::ClearReactions(Some(emoji.clone())));
                            }
                        }
                        if menu_row(ui, &t, icon::DELETE, "Remove All Reactions", true, false).clicked() {
                            choice = Some(Choice::ClearReactions(None));
                        }
                    }
                    if live {
                        let (glyph, label) = if m.pinned { (icon::UNPIN, "Unpin Message") } else { (icon::PIN, "Pin Message") };
                        if can_pin && menu_row(ui, &t, glyph, label, false, false).clicked() {
                            choice = Some(Choice::Pin);
                        }
                        if can_save {
                            if reminder_due.is_none() {
                                let (glyph, label) = if bookmarked { (icon::BOOKMARKED, "Remove Bookmark") } else { (icon::BOOKMARK, "Bookmark Message") };
                                if menu_row(ui, &t, glyph, label, false, false).clicked() {
                                    choice = Some(Choice::Bookmark(!bookmarked));
                                }
                            }
                            let label = if reminder_due.is_some() { "Edit Reminder" } else { "Create Reminder" };
                            let r = menu_row(ui, &t, icon::CLOCK, label, false, true);
                            remind_row = r.rect;
                        }
                        if apps_here {
                            apps_row = menu_row(ui, &t, icon::APPS, "Apps", false, true).rect;
                        }
                        if menu_row(ui, &t, icon::UNREAD, "Mark Unread", false, false).clicked() {
                            choice = Some(Choice::MarkUnread);
                        }
                        if menu_row(ui, &t, icon::LINK, "Copy Message Link", false, false).clicked() {
                            choice = Some(Choice::CopyLink);
                        }
                        // (Discord web: none for a message without text.)
                        if !m.content.is_empty() && menu_row(ui, &t, icon::SPEAK, if speaking { "Stop Speaking Message" } else { "Speak Message" }, false, false).clicked() {
                            choice = Some(if speaking { Choice::StopSpeaking } else { Choice::Speak });
                        }
                    }
                    let deletable = m.meta.failed || m.meta.pending && mine || self.can_delete(&m);
                    let leaving = picked.as_ref().map_or(0, |(deletable, _)| deletable.len());
                    if reportable || deletable || leaving > 0 {
                        menu_separator(ui, &t);
                    }
                    if reportable && menu_row(ui, &t, icon::SHIELD, "Report Message", true, false).clicked() {
                        choice = Some(Choice::Report);
                    }
                    if leaving > 0 {
                        if menu_row(ui, &t, icon::DELETE, &super::picked_messages::delete_label(leaving), true, false).clicked() {
                            choice = Some(Choice::DeletePicked);
                        }
                    } else if deletable && menu_row(ui, &t, icon::DELETE, "Delete Message", true, false).clicked() {
                        choice = Some(Choice::Delete);
                    }
                    if !plugin_actions.is_empty() {
                        menu_separator(ui, &t);
                        ui.label(bold("  RENCORD").size(10.5).color(t.text_muted));
                        for (plugin, action) in &plugin_actions {
                            if menu_row(ui, &t, plugin_icon(action.hover_bar), &action.label, action.danger, false).clicked() {
                                choice = Some(Choice::Plugin(*plugin, action.id));
                            }
                        }
                    }
                    // On a picture, like Discord: the image itself, then its link.
                    if media.is_some() {
                        menu_separator(ui, &t);
                        if menu_row(ui, &t, icon::COPY, "Copy Image", false, false).clicked() {
                            choice = Some(Choice::CopyImage);
                        }
                        if menu_row(ui, &t, icon::COPY, "Copy Text From Image", false, false).clicked() {
                            choice = Some(Choice::CopyPictureText);
                        }
                        if menu_row(ui, &t, icon::DOWNLOAD, "Save Image", false, false).clicked() {
                            choice = Some(Choice::SaveImage);
                        }
                        menu_separator(ui, &t);
                        if menu_row(ui, &t, icon::LINK, "Copy Link", false, false).clicked() {
                            choice = Some(Choice::CopyMediaLink);
                        }
                        if menu_row(ui, &t, icon::OPEN_EXTERNAL, "Open Link", false, false).clicked() {
                            choice = Some(Choice::OpenMediaLink);
                        }
                    }
                    // On a video: its file, then its link.
                    if video.is_some() {
                        menu_separator(ui, &t);
                        if menu_row(ui, &t, icon::DOWNLOAD, "Save Video", false, false).clicked() {
                            choice = Some(Choice::SaveVideo);
                        }
                        menu_separator(ui, &t);
                        if menu_row(ui, &t, icon::LINK, "Copy Link", false, false).clicked() {
                            choice = Some(Choice::CopyTextLink);
                        }
                        if menu_row(ui, &t, icon::OPEN_EXTERNAL, "Open Link", false, false).clicked() {
                            choice = Some(Choice::OpenTextLink);
                        }
                    }
                    // A voice message: Discord's "Save File", the recording itself.
                    if m.is_voice_message() && !m.attachments.is_empty() {
                        menu_separator(ui, &t);
                        if menu_row(ui, &t, icon::DOWNLOAD, "Save File", false, false).clicked() {
                            choice = Some(Choice::SaveVoice);
                        }
                    }
                    if text_link.is_some() {
                        menu_separator(ui, &t);
                        if menu_row(ui, &t, icon::LINK, "Copy Link", false, false).clicked() {
                            choice = Some(Choice::CopyTextLink);
                        }
                        if menu_row(ui, &t, icon::OPEN_EXTERNAL, "Open Link", false, false).clicked() {
                            choice = Some(Choice::OpenTextLink);
                        }
                    }
                    menu_separator(ui, &t);
                    if menu_row(ui, &t, icon::ID, "Copy Message ID", false, false).clicked() {
                        choice = Some(Choice::CopyId);
                    }
                });
            });

        // "Create Reminder" ▸: open while the pointer is on its row or the
        // submenu (or crossing the gap between them).
        let pointer = ctx.input(|i| i.pointer.hover_pos());
        if let Some(p) = pointer {
            let bridge = Rect::from_min_max(pos2(remind_row.right() - 4.0, remind_row.top()), pos2(last_sub.left() + 4.0, remind_row.bottom()));
            remind_open = remind_row.contains(p) || last_sub.contains(p) || (remind_open && bridge.contains(p));
        }
        let mut sub_rect = Rect::NOTHING;
        if remind_open && remind_row.is_positive() {
            let now = chrono::Local::now();
            let sub = egui::Area::new(egui::Id::new("message_remind_menu")).order(Order::Foreground).fixed_pos(pos2(remind_row.right() + 12.0, remind_row.top() - 8.0)).constrain(true).show(ctx, |ui| {
                ui.ctx().move_to_top(ui.layer_id());
                super::ctx_menu_frame(&t).show(ui, |ui| {
                    super::menu_width(ui, 188.0);
                    ui.spacing_mut().item_spacing.y = 1.0;
                    let header = |ui: &mut Ui, text: &str| {
                        ui.add_space(4.0);
                        ui.label(RichText::new(text).font(bold_font(12.0)).color(t.text_muted));
                        ui.add_space(2.0);
                    };
                    if let Some(due) = reminder_due {
                        let (text, _) = super::inbox::due_text(due, chrono::Utc::now(), true);
                        header(ui, &text);
                        if menu_row(ui, &t, icon::CHECK, "Mark Complete", false, false).clicked() {
                            choice = Some(Choice::RemindComplete);
                        }
                        menu_separator(ui, &t);
                        header(ui, crate::i18n::tr("Edit Reminder"));
                    }
                    for (label, at) in crate::saved::reminder_presets(now) {
                        if super::ctx_row(ui, &t, None, crate::i18n::tr(label), None, false, true).clicked() {
                            choice = Some(Choice::RemindAt(at.timestamp()));
                        }
                    }
                    menu_separator(ui, &t);
                    if super::ctx_row(ui, &t, None, crate::i18n::tr("Custom..."), None, false, true).clicked() {
                        choice = Some(Choice::RemindCustom);
                    }
                });
            });
            sub_rect = sub.response.rect;
        }
        ctx.data_mut(|d| d.insert_temp(remind_sub_id, (remind_open, sub_rect)));
        // "Add Reaction" ▸ the same way.
        if let Some(p) = pointer {
            let bridge = Rect::from_min_max(pos2(react_row.right() - 4.0, react_row.top()), pos2(last_react.left() + 4.0, react_row.bottom()));
            react_open = react_row.contains(p) || last_react.contains(p) || (react_open && bridge.contains(p));
        }
        let mut react_rect = Rect::NOTHING;
        if react_open && react_row.is_positive() {
            let more = self.quick_reactions(cm.channel, QuickPlace::Submenu);
            let sub = egui::Area::new(egui::Id::new("message_react_menu")).order(Order::Foreground).fixed_pos(pos2(react_row.right() + 12.0, react_row.top() - 8.0)).constrain(true).show(ctx, |ui| {
                ui.ctx().move_to_top(ui.layer_id());
                super::ctx_menu_frame(&t).show(ui, |ui| {
                    super::menu_width(ui, 188.0);
                    ui.spacing_mut().item_spacing.y = 1.0;
                    for q in more.iter() {
                        let r = menu_row(ui, &t, "", &format!(":{}:", q.name), false, false);
                        egui::Image::new(q.picture()).paint_at(ui, Rect::from_center_size(pos2(r.rect.left() + 18.0, r.rect.center().y), vec2(18.0, 18.0)));
                        if r.clicked() {
                            choice = Some(Choice::React(q.emoji.clone()));
                        }
                    }
                    if !more.is_empty() {
                        menu_separator(ui, &t);
                    }
                    if menu_row(ui, &t, icon::EMOJI, "View More", false, false).clicked() {
                        choice = Some(Choice::AddReaction(react_row.right_top()));
                    }
                });
            });
            react_rect = sub.response.rect;
        }
        ctx.data_mut(|d| d.insert_temp(react_sub_id, (cm.opened_frame, react_open, react_rect)));
        // "Apps" ▸ the same way; each app's own submenu counts as part of it.
        if let Some(p) = pointer {
            let first = last_apps.first().copied().unwrap_or(Rect::NOTHING);
            let bridge = Rect::from_min_max(pos2(apps_row.right() - 4.0, apps_row.top()), pos2(first.left() + 4.0, apps_row.bottom()));
            apps_open = apps_row.contains(p) || last_apps.iter().any(|r| r.contains(p)) || (apps_open && bridge.contains(p));
        }
        let mut apps_rects = Vec::new();
        let mut app_command = None;
        if apps_open && apps_row.is_positive() && !remind_open {
            // Opening now: no app's submenu is open yet.
            if last_apps.is_empty() {
                ctx.data_mut(|d| d.remove::<Vec<usize>>(super::guild_menu::sub_path_id()));
            }
            let commands = self.context_commands(cm.channel, super::context_apps::MESSAGE_COMMAND);
            app_command = super::context_apps::apps_menu(ctx, &t, egui::Id::new("message_apps_menu"), pos2(apps_row.right() + 12.0, apps_row.top() - 8.0), &commands, &mut apps_rects);
        } else if !last_apps.is_empty() {
            ctx.data_mut(|d| d.remove::<Vec<usize>>(super::guild_menu::sub_path_id()));
        }
        ctx.data_mut(|d| d.insert_temp(apps_sub_id, (cm.opened_frame, apps_open && apps_row.is_positive(), apps_rects.clone())));
        if let Some(cmd) = app_command {
            self.context_menu = None;
            ctx.data_mut(|d| d.remove::<Vec<usize>>(super::guild_menu::sub_path_id()));
            self.run_context_command(cm.channel, &cmd, cm.msg);
            return;
        }
        let clicked_away = area.response.clicked_elsewhere() && ctx.cumulative_pass_nr() > cm.opened_frame + 1 && !ctx.input(|i| i.pointer.interact_pos().is_some_and(|p| sub_rect.contains(p) || react_rect.contains(p) || apps_rects.iter().any(|r| r.contains(p))));
        let (c, id) = (cm.channel, cm.msg);
        if let Some(choice) = choice {
            self.context_menu = None;
            match choice {
                Choice::React(e) => {
                    if let (None, Some(name)) = (e.id, &e.name) {
                        self.use_emoji(name);
                    }
                    self.add_reaction(c, id, e, crate::backend::react_from::CONTEXT_MENU, false);
                }
                Choice::AddReaction(at) => self.open_emoji_picker(PickerTarget::React { channel: c, msg: id }, at + vec2(8.0, 0.0)),
                Choice::Edit => self.start_edit(c, id),
                Choice::Reply => self.start_reply(c, id),
                Choice::Forward => self.start_forward(c, id),
                Choice::CreateThread => self.start_thread_from(&m, "Message"),
                Choice::CopyText => ctx.copy_text(m.text_to_copy().unwrap_or_default()),
                Choice::CopyPicked => self.copy_picked(c),
                Choice::DeletePicked => self.ask_delete_picked(c, id),
                Choice::Reactions => self.open_reactions(c, id, clicked_emoji.as_ref()),
                Choice::ClearReactions(emoji) => self.message_confirm = Some((c, id, super::reactions::MessageConfirm::Clear(emoji))),
                Choice::EndPoll => self.message_confirm = Some((c, id, super::reactions::MessageConfirm::EndPoll)),
                Choice::Pin => self.ask_pin(m.clone(), !m.pinned),
                Choice::MarkUnread => self.mark_unread(c, id),
                Choice::CopyLink => self.copy_link(c, id),
                Choice::Speak => self.speak(c, id),
                Choice::StopSpeaking => self.stop_speaking(),
                Choice::Report => self.open_report(super::report::About::Message(Box::new(m.clone()))),
                Choice::Delete => self.ask_delete(m.clone()),
                Choice::CopyId => ctx.copy_text(m.id.to_string()),
                Choice::Plugin(p, a) => self.run_plugin_action(c, id, p, a),
                Choice::CopyImage => {
                    if let Some((image, _)) = &media {
                        crate::media_copy::request(image, crate::media_copy::Kind::Copy);
                    }
                }
                Choice::CopyPictureText => {
                    if let Some((image, _)) = &media {
                        crate::media_copy::request(image, crate::media_copy::Kind::Text);
                    }
                }
                Choice::SaveImage => {
                    if let Some((image, _)) = &media {
                        crate::media_copy::request(image, crate::media_copy::Kind::Save);
                    }
                }
                Choice::SaveVoice => {
                    if let Some(a) = m.attachments.first() {
                        crate::media_copy::request(&a.url, crate::media_copy::Kind::SaveVoice);
                    }
                }
                Choice::SaveVideo => {
                    if let Some(url) = &video {
                        crate::media_copy::save_video(ctx, url);
                    }
                }
                Choice::CopyMediaLink => {
                    if let Some((_, link)) = &media {
                        ctx.copy_text(link.clone());
                    }
                }
                Choice::OpenMediaLink => {
                    if let Some((_, link)) = &media {
                        ctx.open_url(egui::OpenUrl::new_tab(link));
                    }
                }
                // (A video's link too.)
                Choice::CopyTextLink => {
                    if let Some(link) = text_link.as_ref().or(video.as_ref()) {
                        ctx.copy_text(link.clone());
                    }
                }
                // (The browser, as Discord's "Open Link" does, even for an
                // invite or a Discord link a click follows in RustCord.)
                Choice::OpenTextLink => {
                    if let Some(link) = text_link.as_ref().or(video.as_ref()) {
                        ctx.open_url(egui::OpenUrl::new_tab(link));
                    }
                }
                Choice::Bookmark(true) => self.save_message(c, id, None, crate::saved::Source::ContextMenu),
                Choice::Bookmark(false) | Choice::RemindComplete => self.unsave_message(c, id),
                Choice::RemindAt(ts) => {
                    if let Some(due) = chrono::DateTime::from_timestamp(ts, 0) {
                        self.save_message(c, id, Some(due), crate::saved::Source::ContextMenu);
                    }
                }
                Choice::RemindCustom => self.open_schedule_dialog(c, chrono::Local::now(), crate::features::SchedulePurpose::Reminder(id)),
            }
            ctx.data_mut(|d| d.remove::<(bool, Rect)>(remind_sub_id));
        } else if clicked_away || ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.context_menu = None;
            ctx.data_mut(|d| d.remove::<(bool, Rect)>(remind_sub_id));
        }
    }
}

impl RustCord {
    /// Whether you may delete `m` at Discord: your own, or anyone's as a
    /// moderator (AutoMod's only as one), but no notices of calls and groups
    /// and the like (its MessageTypesSets.UNDELETABLE).
    pub(super) fn can_delete(&self, m: &Message) -> bool {
        const AUTOMOD: u8 = 24;
        let mine = Some(m.author.id) == self.store.me_id() && m.kind != AUTOMOD;
        m.is_live() && (mine || self.can_manage_messages(m.channel_id)) && !matches!(m.kind, 1..=5 | 21 | 35 | 56 | 57 | 64 | 68)
    }

    /// "Create Thread", as Discord web decides it: a user's message (not a
    /// system one) without a thread yet, in a server text or announcement
    /// channel where you may create public threads and read its history.
    pub(super) fn can_create_thread(&self, m: &Message) -> bool {
        const THREAD_PERMS: u64 = 1 << 35 | 1 << 16;
        const HAS_THREAD: u64 = 1 << 5;
        matches!(m.kind, 0 | 19 | 20 | 23 | 26 | 41 | 45 | 47 | 68)
            && m.flags & HAS_THREAD == 0
            && self
                .store
                .channels
                .get(&m.channel_id)
                .filter(|c| matches!(c.kind, channel_kind::GUILD_TEXT | channel_kind::GUILD_ANNOUNCEMENT))
                .and_then(|c| Some((c.guild_id?, self.store.channel_perms(c))))
                .is_some_and(|(g, p)| p.unwrap_or_else(|| self.store.guild_perms(g)) & THREAD_PERMS == THREAD_PERMS)
    }

    /// The new-thread panel for a thread from `m`. `location` is what
    /// Discord sends for where it was started ("Message", or "Message
    /// Shortcut" for the T key).
    pub(super) fn start_thread_from(&mut self, m: &Message, location: &'static str) {
        let default_name = self.default_thread_name(m);
        // The panel shows beside its channel, in search's place.
        self.stop_search_players();
        self.search = None;
        if self.current_channel != Some(m.channel_id) {
            self.select_channel(Some(m.channel_id));
        }
        self.compose.new_thread = Some(crate::features::ThreadDraft {
            channel: m.channel_id,
            name: String::new(),
            message: String::new(),
            private: false,
            from: Some((m.id, default_name)),
            location,
        });
    }
}

/// Move the cursor down to the next whole point below `origin` (the list's top).
fn pad_to_whole(ui: &mut Ui, origin: f32) {
    let used = ui.cursor().top() - origin;
    let gap = used.ceil() - used;
    if gap > 0.0 {
        ui.add_space(gap);
    }
}

impl RustCord {
    /// Discord's richer system messages: "X started a thread: **name**" with the
    /// thread's card, and a closed poll's result ("X's poll **question** has
    /// closed.", the winning answer and "View Poll").
    fn rich_system_message(&self, ui: &mut Ui, m: &Message, actions: &mut Vec<UiAction>) {
        let t = &self.theme;
        match m.kind {
            // "You accepted KEUPL’s friend request. They said: note" (or "KEUPL
            // accepted your friend request. You said: note"), as Discord words
            // it: the name is the other person in the DM and opens their
            // profile; name and note are medium text-strong, the rest muted.
            FRIEND_REQUEST_ACCEPTED => {
                let mine = Some(m.author.id) == self.store.me_id();
                let dm = self.store.channels.get(&m.channel_id).filter(|c| c.kind == channel_kind::DM);
                let other = dm.and_then(|c| c.recipients.first()).cloned().or_else(|| (!mine).then(|| m.author.clone()));
                let name = match (dm, &other) {
                    (Some(c), _) => self.store.label(c),
                    (None, Some(u)) => crate::streamer::name(u).into_owned(),
                    (None, None) => crate::i18n::tr("Someone").to_string(),
                };
                let note = m.content.trim();
                let muted = |ui: &mut Ui, s: &str| {
                    ui.label(RichText::new(s).size(text_px()).color(t.text_muted));
                };
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    if mine {
                        muted(ui, crate::i18n::tr("You accepted "));
                    }
                    let r = ui
                        .add(Label::new(RichText::new(&name).font(crate::style::medium(text_px())).color(t.header_primary)).selectable(false).sense(Sense::click()))
                        .on_hover_cursor(CursorIcon::PointingHand);
                    if r.hovered() {
                        ui.painter().hline(r.rect.x_range(), r.rect.bottom() - 2.0, Stroke::new(1.0_f32, t.header_primary));
                    }
                    if let (true, Some(u)) = (super::pressed_with_mouse(&r), &other) {
                        self.profiles_wanted.borrow_mut().push((u.id, None, ProfilePlace::Card));
                    }
                    if r.clicked() {
                        if let Some(u) = &other {
                            let at = r.interact_pointer_pos().unwrap_or(r.rect.left_bottom());
                            actions.push(UiAction::OpenProfile { user: Box::new(u.clone()), guild: None, pos: at + vec2(12.0, -40.0) });
                        }
                    }
                    match (mine, note.is_empty()) {
                        (true, true) => muted(ui, crate::i18n::tr("’s friend request.")),
                        (true, false) => muted(ui, crate::i18n::tr("’s friend request. They said: ")),
                        (false, true) => muted(ui, crate::i18n::tr(" accepted your friend request.")),
                        (false, false) => muted(ui, crate::i18n::tr(" accepted your friend request. You said: ")),
                    }
                    if !note.is_empty() {
                        ui.label(RichText::new(note).font(crate::style::medium(text_px())).color(t.header_primary));
                    }
                    ui.add_space(4.0);
                    ui.label(RichText::new(&*format_timestamp(&m.timestamp)).font(crate::style::medium(12.0)).color(t.text_muted));
                });
            }
            18 => {
                let thread = m.message_reference.as_ref().and_then(|r| r.channel_id);
                let name = if m.content.is_empty() { crate::i18n::tr("a thread").to_string() } else { m.content.clone() };
                // "VR started a thread: Name. See all threads." + the time.
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    self.name_label(ui, m, Label::new(RichText::new(self.author_name(m)).font(self.author_font(m, crate::style::medium(text_px()))).color(self.name_color(m))), None);
                    ui.label(RichText::new(crate::i18n::tr(" started a thread: ")).size(text_px()).color(t.text_muted));
                    let r = ui.add(Label::new(RichText::new(&name).font(crate::style::medium(text_px())).color(t.header_primary)).selectable(false).sense(Sense::click()));
                    if r.hovered() {
                        ui.painter().hline(r.rect.x_range(), r.rect.bottom() - 2.0, Stroke::new(1.0_f32, t.header_primary));
                    }
                    if let Some(id) = thread {
                        if r.secondary_clicked() {
                            actions.push(UiAction::ThreadMenu(id, r.interact_pointer_pos().unwrap_or(r.rect.center())));
                        }
                        if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                            actions.push(UiAction::OpenThread(id));
                        }
                    }
                    ui.label(RichText::new(crate::i18n::tr(". See all ")).size(text_px()).color(t.text_muted));
                    ui.label(RichText::new(crate::i18n::tr("threads")).font(crate::style::medium(text_px())).color(t.header_primary));
                    ui.label(RichText::new(".").size(text_px()).color(t.text_muted));
                    ui.add_space(4.0);
                    ui.label(RichText::new(&*format_timestamp(&m.timestamp)).font(crate::style::medium(12.0)).color(t.text_muted));
                });
                ui.add_space(-1.0);
                self.thread_card(ui, thread, &name, actions);
            }
            46 => {
                let e = m.embeds.iter().find(|e| e.kind.as_deref() == Some("poll_result"));
                let field = |k: &str| e.and_then(|e| e.fields.iter().find(|f| f.name == k)).map(|f| f.value.clone());
                let question = field("poll_question_text").unwrap_or_else(|| crate::i18n::tr("A poll").into());
                let total: u32 = field("total_votes").and_then(|v| v.parse().ok()).unwrap_or(0);
                let votes: u32 = field("victor_answer_votes").and_then(|v| v.parse().ok()).unwrap_or(0);
                let winner = field("victor_answer_text");
                let emoji = field("victor_answer_emoji_name");
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    self.name_label(ui, m, Label::new(RichText::new(self.author_name(m)).font(self.author_font(m, crate::style::medium(text_px()))).color(self.name_color(m))), None);
                    ui.label(RichText::new(crate::i18n::tr("’s poll ")).size(text_px()).color(t.text_muted));
                    ui.label(RichText::new(&question).font(crate::style::medium(text_px())).color(t.header_primary));
                    ui.label(RichText::new(crate::i18n::tr(" has closed.")).size(text_px()).color(t.text_muted));
                    ui.add_space(4.0);
                    ui.label(RichText::new(&*format_timestamp(&m.timestamp)).font(crate::style::medium(12.0)).color(t.text_muted));
                });
                ui.add_space(1.0);
                let (card, _) = ui.allocate_exact_size(vec2(ui.available_width().min(380.0), 56.0), Sense::hover());
                ui.painter().rect_filled(card, 8.0, t.bg_secondary);
                ui.painter().rect_stroke(card, 8.0, Stroke::new(1.0_f32, t.border_subtle));
                let p = ui.painter_at(card.shrink2(vec2(12.0, 0.0)));
                let won = winner.is_some() && votes > 0;
                let (line1, line2) = match &winner {
                    Some(w) if votes > 0 => {
                        let pct = if total > 0 { (votes as f32 / total as f32 * 100.0).round() as u32 } else { 0 };
                        let text = match &emoji {
                            Some(e) => format!("{e} {w}"),
                            None => w.clone(),
                        };
                        (text, crate::i18n::trf("Winning answer • {pct}%", &[("pct", &pct)]))
                    }
                    _ => (crate::i18n::tr("There was no winner").to_string(), if total == 1 { crate::i18n::tr("1 vote").to_string() } else { crate::i18n::trf("{total} votes", &[("total", &total)]) }),
                };
                let r = super::paint_text_emoji(ui, &p, pos2(card.left() + 14.0, card.top() + 19.0), &line1, bold_font(14.0), t.header_primary);
                if won {
                    let c = pos2(r.right() + 10.0, card.top() + 19.0);
                    p.circle_filled(c, 7.0, Color32::from_rgb(0x23, 0xa5, 0x5a));
                    p.text(c, Align2::CENTER_CENTER, icon::CHECK, icon_font(8.0), Color32::WHITE);
                }
                p.text(pos2(card.left() + 14.0, card.top() + 38.0), Align2::LEFT_CENTER, line2, egui::FontId::proportional(12.5), t.text_muted);
                if let Some(poll_msg) = m.message_reference.as_ref().and_then(|r| r.message_id) {
                    let b = Rect::from_min_size(pos2(card.right() - 98.0, card.center().y - 16.0), vec2(86.0, 32.0));
                    let br = ui.interact(b, ui.id().with(("view_poll", m.id.0)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                    ui.painter().rect_filled(b, 8.0, if br.hovered() { crate::style::overlay(0.24) } else { crate::style::overlay(0.14) });
                    ui.painter().text(b.center(), Align2::CENTER_CENTER, crate::i18n::tr("View Poll"), bold_font(14.0), t.header_primary);
                    if br.clicked() {
                        actions.push(UiAction::JumpTo { channel: m.channel_id, msg: poll_msg });
                    }
                }
            }
            _ => {}
        }
    }
}

/// A tooltip for something the message box paints above itself, over the
/// chat. A widget there would never be hovered: the box's panel clips it, and
/// the messages, laid out after it, lie on top.
fn tip_over_chat(ui: &Ui, id: egui::Id, rect: Rect, t: &crate::style::Theme, text: &str) {
    if ui.ctx().rect_contains_pointer(ui.layer_id(), rect) {
        super::badges::text_tooltip_above(ui, rect, t, id, text);
    }
}

/// Discord's chat blocker (web module 786051), in place of the message box:
/// a bordered bar with an icon, a title (and a line under it) and a button
/// on the right. True when the button is clicked.
fn chat_blocker(ui: &mut Ui, t: &crate::style::Theme, id: &'static str, glyph: Option<&str>, title: &str, subtitle: Option<&str>, button: &str) -> bool {
    let mut clicked = false;
    TopBottomPanel::bottom(id)
        .show_separator_line(false)
        .frame(Frame::none().fill(t.page(t.bg_primary)).inner_margin(Margin { left: 16.0, right: 16.0, top: 4.0, bottom: 12.0 }))
        .show_inside(ui, |ui| {
            Frame::none()
                .fill(t.input_bg)
                .stroke(Stroke::new(1.0_f32, t.border_subtle))
                .rounding(8.0)
                .inner_margin(Margin::symmetric(14.0, 10.0))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        if let Some(glyph) = glyph {
                            ui.label(RichText::new(glyph).font(icon_font(24.0)).color(t.interactive_normal));
                        }
                        ui.vertical(|ui| {
                            ui.label(bold(title).size(14.0).color(t.header_primary));
                            if let Some(subtitle) = subtitle {
                                ui.label(RichText::new(subtitle).size(12.0).color(t.text_muted));
                            }
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            clicked = Button::secondary(button).size(Size::Sm).show(ui, t).clicked();
                        });
                    });
                });
        });
    clicked
}

/// Discord's curved "spine" from the avatar column up to a reply's quote
/// (or a command's "used" line) in `row`.
fn reply_spine(ui: &Ui, left: f32, row: Rect, color: Color32) {
    super::spine::bend(ui, pos2(left + 36.0, row.bottom() + 4.0), pos2(left + 68.0, row.center().y), color);
}

/// A translated line in its pieces: `Ok(name)` for each `{name}`, `Err(text)`
/// for the text between them (each language puts them in its own order).
fn placeholders(text: &str) -> Vec<Result<&str, &str>> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        let Some(close) = rest[open..].find('}') else { break };
        if open > 0 {
            out.push(Err(&rest[..open]));
        }
        out.push(Ok(&rest[open + 1..open + close]));
        rest = &rest[open + close + 1..];
    }
    if !rest.is_empty() {
        out.push(Err(rest));
    }
    out
}

/// `text`'s length and Discord's message limit. Discord web allows 4,000
/// with Nitro (premium type 2; Classic and Basic don't get it) and 2,000
/// otherwise, and counts as JavaScript does: UTF-16 units, so an emoji
/// outside the basic plane counts as 2.
fn message_length(text: &str, premium_type: Option<u8>) -> (usize, usize) {
    (text.encode_utf16().count(), if premium_type == Some(2) { 4000 } else { 2000 })
}

/// [`message_length`] when `text` is over the limit.
pub(crate) fn over_limit(text: &str, premium_type: Option<u8>) -> Option<(usize, usize)> {
    Some(message_length(text, premium_type)).filter(|(len, limit)| len > limit)
}

/// Drop this frame's Enter presses while an input method composes a word, or
/// commits one (the Enter that confirms it). `composing`: it was composing
/// at the end of the last frame; returns whether it still is.
fn filter_ime_enter(events: &mut Vec<egui::Event>, mut composing: bool) -> bool {
    use egui::{Event, ImeEvent};
    let mut confirming = composing;
    for event in events.iter() {
        match event {
            Event::Ime(ImeEvent::Preedit(text)) => {
                composing = !text.is_empty();
                confirming |= composing;
            }
            Event::Ime(ImeEvent::Commit(_)) => {
                confirming = true;
                composing = false;
            }
            Event::Ime(ImeEvent::Disabled) => composing = false,
            _ => {}
        }
    }
    if confirming {
        events.retain(|e| !matches!(e, Event::Key { key: Key::Enter, pressed: true, .. }));
    }
    composing
}

/// "… is thinking...", or that nothing came of it: an app has fifteen minutes.
fn answer_awaited(ui: &mut Ui, t: &crate::style::Theme, m: &Message) {
    let now = chrono::Utc::now().timestamp_millis().max(0) as u64;
    let left = (m.id.timestamp_ms() + 900_000).saturating_sub(now);
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        if left > 0 && !m.meta.command_failed {
            let (r, _) = ui.allocate_exact_size(vec2(26.0, text_px()), Sense::hover());
            if ui.is_rect_visible(r) {
                super::interactions::loading_dots(ui, r.center(), t.text_muted);
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(left));
            }
            let text = crate::i18n::trf("{applicationName} is thinking...", &[("applicationName", &m.author.username)]);
            ui.label(RichText::new(text).size(text_px()).color(t.text_muted));
        } else {
            let (r, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover());
            ui.painter().circle_filled(r.center(), 7.0, t.danger);
            ui.painter().text(r.center(), Align2::CENTER_CENTER, "!", crate::style::bold_font(12.0), t.bg_primary);
            let error = if m.meta.command_failed { "This interaction failed" } else { "The application did not respond" };
            ui.label(RichText::new(crate::i18n::tr(error)).size(text_px()).color(t.danger));
        }
    });
}

/// The time in a message's header, with the whole date under the pointer, and
/// Discord's bell when the message came silently.
fn message_time(ui: &mut Ui, m: &Message, time: RichText, color: Color32) {
    // (As Discord's is copied: "Ferris — 5:51 PM".)
    let words = format!(" — {}", time.text());
    let label = Label::new(time);
    let shown = ui.add(if super::selection::collecting(ui.ctx()) { label.selectable(false) } else { label });
    super::selection::whole(ui, shown.rect, words, egui::Id::new(("selected_time", m.id.0)), m.id.0, super::selection::HEADER);
    whole_date(shown, m);
    if m.flags & (1 << 12) != 0 {
        super::message_box::silent_bell(ui, color);
    }
}

/// "Sunday, December 27, 2026 at 5:51 PM", as Discord shows it for the times
/// beside messages.
fn whole_date(time: Response, m: &Message) {
    time.on_hover_ui(|ui| {
        ui.label(&*crate::dates::cached_iso(&m.timestamp, Shown::Format(Format::FullDateTime)));
    });
}

/// A plugin message action's icon (the Rencord puzzle piece if it has none).
fn plugin_icon(icon: Option<rencord::ActionIcon>) -> &'static str {
    match icon {
        Some(rencord::ActionIcon::Translate) => icon::LANGUAGE,
        Some(rencord::ActionIcon::Mention) => icon::USER,
        Some(rencord::ActionIcon::Raw) => icon::CODE,
        None => icon::PLUGIN,
    }
}

/// Pasted text that Discord attaches as message.txt instead of putting in
/// the message box: over 4,000 characters (its `uploadPromptCharacterCount`,
/// the same with or without Nitro), counted as JavaScript counts them.
pub(super) fn pasted_as_file(text: &str) -> bool {
    const UPLOAD_PROMPT_CHARACTERS: usize = 4000;
    // A CRLF pair reaches the page as one "\n".
    text.encode_utf16().count() - text.matches("\r\n").count() > UPLOAD_PROMPT_CHARACTERS
}

impl RustCord {
    /// Discord's "Your message is too long." alert (its en-US strings), shown
    /// instead of sending. The same modal as "Accept friend request?" (398 px,
    /// 20 px title 24 px in, 16/20 text under it, a 40 px close button), with
    /// one "Okay" button across. Enter, Esc, ✕ or a click on the dim closes it.
    /// (Discord web without Nitro offers Nitro here instead; RustCord shows
    /// the same alert to everyone.)
    pub fn channel_topic_ui(&mut self, ctx: &egui::Context) {
        let Some(ch) = self.topic_dialog else { return };
        let Some(channel) = self.store.channels.get(&ch).filter(|c| c.topic.as_deref().is_some_and(|s| !s.is_empty())).cloned() else {
            self.topic_dialog = None;
            return;
        };
        let t = self.theme.clone();
        let name = format!("#{}", channel.name.as_deref().unwrap_or_default());
        let fake = Message { guild_id: channel.guild_id, channel_id: ch, ..Default::default() };
        let mut actions = Vec::new();
        let closed = super::guild_menu::dialog(ctx, &t, "Channel Topic", Some(&name), 352.0, |ui| {
            crate::ui::scroll::vertical().max_height((ctx.screen_rect().height() - 240.0).max(160.0)).auto_shrink([false, true]).show(ui, |ui| {
                self.render_markdown_sized(ui, &fake, channel.topic.as_deref().unwrap_or_default(), 16.0, t.text_normal, &mut actions);
            });
        });
        for a in actions {
            if let UiAction::Reveal(id, k) = a {
                self.reveal(id, k);
            }
        }
        if closed {
            self.topic_dialog = None;
        }
    }

    /// Without Nitro it is Discord's "Your message is too long..." instead,
    /// with "Upload as File" (the message as message.txt, the box emptied)
    /// and without the Nitro ad beside it.
    pub fn message_too_long_ui(&mut self, ctx: &egui::Context) {
        let Some((len, limit, upload)) = self.compose.too_long else { return };
        let t = self.theme.clone();
        const W: f32 = 398.0;
        let ok_id = egui::Id::new("too_long_ok");
        let ok_pressed = ctx.memory(|m| m.has_focus(ok_id)) && ctx.input(|i| i.key_pressed(Key::Enter));
        let mut close = ctx.input(|i| i.key_pressed(Key::Escape));
        let mut as_file = false;
        close |= super::guild_pages::modal_frame(ctx, &t, "too_long", W, |ui| {
            let (title, text, button) = match upload {
                Some(_) => ("Your message is too long...", crate::i18n::trf("You\u{2019}ve hit the {limit} character count limit.", &[("limit", &limit)]), "Upload as File"),
                None => (
                    "Your message is too long.",
                    crate::i18n::trf("Please make your message of {len} characters shorter. We\u{2019}ve set the limit at {limit} characters to be courteous to others.", &[("len", &len), ("limit", &limit)]),
                    "Okay",
                ),
            };
            let mut job = egui::text::LayoutJob::single_section(
                text,
                egui::TextFormat { font_id: FontId::proportional(16.0), color: t.header_secondary, line_height: Some(20.0), ..Default::default() },
            );
            job.wrap.max_width = W - 48.0;
            let body = ui.fonts(|f| f.layout_job(job));
            let h = 24.0 + 24.0 + 8.0 + body.size().y + 8.0 + 16.0 + 40.0 + 8.0 + 16.0;
            let (r, _) = ui.allocate_exact_size(vec2(W, h), Sense::hover());
            ui.painter().text(pos2(r.left() + 24.0, r.top() + 36.0), Align2::LEFT_CENTER, crate::i18n::tr(title), bold_font(20.0), t.header_primary);
            let x = Rect::from_min_size(pos2(r.right() - 8.0 - 40.0, r.top() + 8.0), vec2(40.0, 40.0));
            let xr = ui.interact(x, egui::Id::new("too_long_close"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
            if xr.hovered() {
                ui.painter().rect_filled(x, 8.0, t.bg_hover);
            }
            ui.painter().text(x.center(), Align2::CENTER_CENTER, icon::CLOSE, icon_font(14.0), if xr.hovered() { t.header_primary } else { t.interactive_normal });
            ui.painter().galley(pos2(r.left() + 24.0, r.top() + 56.0), body, t.header_secondary);
            let ok = Rect::from_min_size(pos2(r.left() + 24.0, r.bottom() - 24.0 - 40.0), vec2(W - 48.0, 40.0));
            let okr = ui.interact(ok, ok_id, Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
            let fill = if okr.hovered() { t.accent_hover() } else { t.accent };
            ui.painter().rect(ok, 8.0, fill, Stroke::new(1.0_f32, crate::style::rgba(255, 255, 255, 20)));
            ui.painter().text(ok.center(), Align2::CENTER_CENTER, crate::i18n::tr(button), crate::style::medium(16.0), Color32::WHITE);
            close |= xr.clicked();
            as_file = okr.clicked() || ok_pressed;
        });
        if as_file {
            close = true;
            if let Some(ch) = upload {
                let text = self.drafts.get(&ch).map(|d| d.trim().to_string()).unwrap_or_default();
                if !text.is_empty() {
                    self.add_upload_bytes(ch, "message.txt".into(), text.into_bytes());
                    self.drafts.insert(ch, String::new());
                }
            }
        }
        if close {
            ctx.memory_mut(|m| m.surrender_focus(ok_id));
            self.compose.too_long = None;
            // Back to the message box, which still holds the message (or
            // its file).
            self.compose.blurred = None;
            self.compose.focus_composer = true;
        } else {
            ctx.memory_mut(|m| m.request_focus(ok_id));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Where a tip for something above the message box's panel, over messages
    /// that take clicks, shows with the pointer at `pointer`.
    fn tip_at(pointer: egui::Pos2) -> Option<Rect> {
        let ctx = egui::Context::default();
        crate::style::install_fonts(&ctx);
        let t = crate::style::Theme::default();
        let mut shown = None;
        // (A widget is hovered from the frame after it is laid out.)
        for frame in 0..4 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 300.0))),
                time: Some(f64::from(frame)),
                events: if frame == 0 { vec![egui::Event::PointerMoved(pointer)] } else { Vec::new() },
                ..Default::default()
            };
            let out = ctx.run(input, |ctx| {
                TopBottomPanel::bottom("box").exact_height(50.0).show(ctx, |ui| {
                    let band = Rect::from_min_max(pos2(300.0, 226.0), pos2(400.0, 250.0));
                    tip_over_chat(ui, egui::Id::new("tip"), band, &t, "one message every 10 seconds");
                });
                CentralPanel::default().show(ctx, |ui| ui.allocate_response(ui.available_size(), Sense::click()));
            });
            shown = out.shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text().contains("every 10 seconds") => Some(t.visual_bounding_rect()),
                _ => None,
            });
        }
        shown
    }

    #[test]
    fn a_tip_above_the_message_box_shows_over_the_messages() {
        let tip = tip_at(pos2(350.0, 238.0)).expect("shown");
        assert!(tip.bottom() < 226.0 && tip.right() < 392.0, "above it, inside the window: {tip:?}");
        assert!(tip_at(pos2(100.0, 238.0)).is_none(), "beside it");
        assert!(tip_at(pos2(350.0, 275.0)).is_none(), "on the message box");
    }

    #[test]
    fn compact_rows_keep_their_text_inside_a_narrow_panel() {
        // A voice chat panel at its narrowest (300 px, 284 inside the
        // scrollbar): the time and small avatar leave 194 px. The name takes
        // what is left once the message keeps 100 px and the 24 px gap.
        let left = 194.0;
        let name = super::compact_name_room(left);
        assert!((name + 100.0 + 24.0 - left).abs() < 0.01, "{name}");
        // Whatever the badges leave, the text stays inside the row instead of
        // keeping a 100 px minimum past its edge.
        for left in [194.0, 90.0, 40.0, 10.0] {
            let text = super::compact_text_room(left);
            assert!(text <= left, "{text} is wider than {left}");
            assert!(text >= 0.0);
        }
        assert_eq!(super::compact_text_room(90.0), 66.0);
    }

    /// Runs frames of a 400 x 300 window, each laid out as often as egui
    /// does it, and gives what the last pass of each says: what is seen.
    fn frames<T, F: Copy>(frames: &[F], mut show: impl FnMut(&egui::Context, F) -> T) -> Vec<T> {
        let ctx = egui::Context::default();
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 300.0));
        let seen = frames.iter().enumerate().map(|(n, frame)| {
            let input = egui::RawInput { screen_rect: Some(screen), time: Some(n as f64 / 60.0), ..Default::default() };
            let mut seen = None;
            let _ = ctx.run(input, |ctx| seen = Some(show(ctx, *frame)));
            seen.expect("shown")
        });
        seen.collect()
    }

    #[test]
    fn a_chat_is_in_its_place_in_every_frame() {
        // Another chat with another message box: a draft of several lines, a
        // notice. Messages come, and go. Its end is always on the box.
        let steps: Vec<(usize, f32)> = [(50, 40.0), (50, 120.0), (50, 40.0), (50, 41.0), (61, 40.0), (20, 40.0), (20, 90.0), (60, 20.0)].into_iter().flat_map(|step| [step; 2]).collect();
        let seen = frames(&steps, |ctx, (rows, boxed)| {
            let frame = Frame::none();
            let top = TopBottomPanel::bottom("box").show_separator_line(false).frame(frame).show(ctx, |ui| ui.allocate_space(vec2(10.0, boxed))).response.rect.top();
            let end = CentralPanel::default().frame(frame).show(ctx, |ui| {
                message_scroll_area(Id(1), true).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    (0..rows).map(|_| ui.allocate_space(vec2(10.0, 30.0)).1.bottom()).last()
                })
            });
            (top, end.inner.inner.expect("rows"))
        });
        for (n, ((top, end), (_, boxed))) in seen.iter().zip(&steps).enumerate() {
            assert!((top - (300.0 - boxed)).abs() < 0.1, "the box in frame {n}: {top}");
            assert!((end - top).abs() < 0.1, "the chat in frame {n}: it ends at {end}, the box starts at {top}");
        }
    }

    #[test]
    fn a_chat_goes_back_to_where_it_was_at_once() {
        // `None`: it stays. Some: it goes there without an animation.
        let steps = [None, Some(300.0), None, Some(900.0), None];
        let seen = frames(&steps, |ctx, to| {
            CentralPanel::default().frame(Frame::none()).show(ctx, |ui| {
                message_scroll_area(Id(1), to.is_none()).show_viewport(ui, |ui, view| {
                    ui.allocate_space(vec2(10.0, 2_000.0));
                    if let Some(to) = to {
                        ui.scroll_with_delta_animation(vec2(0.0, view.top() - to), egui::style::ScrollAnimation::none());
                    }
                    view.top()
                })
            }).inner.inner
        });
        assert_eq!(seen, [1_700.0, 300.0, 300.0, 900.0, 900.0]);
    }

    #[test]
    fn a_menu_is_in_its_place_in_its_first_frame() {
        // At the window's lower edge, then with more in it: it moves up to fit.
        let steps = [(60.0, false), (60.0, false), (140.0, false), (30.0, true)];
        let seen = frames(&steps, |ctx, (height, above)| {
            let pivot = if above { Align2::LEFT_BOTTOM } else { Align2::LEFT_TOP };
            let area = egui::Area::new(egui::Id::new("menu")).fixed_pos(pos2(20.0, 280.0)).pivot(pivot);
            area.show(ctx, |ui| (ui.is_visible(), ui.allocate_space(vec2(50.0, height)).1)).inner
        });
        let places: Vec<(bool, f32, f32)> = seen.iter().map(|(visible, r)| (*visible, r.top(), r.bottom())).collect();
        assert_eq!(places, [(true, 240.0, 300.0), (true, 240.0, 300.0), (true, 160.0, 300.0), (true, 250.0, 280.0)]);
    }

    #[test]
    fn a_jump_lands_in_the_middle_with_the_first_line_in_sight() {
        // As Discord's website: `min(top - view / 2 + height / 2 - 8, top - edge)`.
        assert_eq!(jump_offset(600.0, 40.0, 16.0), 288.0);
        assert_eq!(jump_offset(600.0, 400.0, 16.0), 108.0);
        // As high as the view, and higher: its first line stays in sight.
        for height in [590.0, 600.0, 2_000.0] {
            assert_eq!(jump_offset(600.0, height, 16.0), 16.0, "{height}");
            assert_eq!(jump_offset(600.0, height, 32.0), 32.0, "{height}");
        }
    }

    #[test]
    fn messages_are_grouped_as_on_discords_website() {
        let minutes = |n: u64| Id(((1_000 + n) * 60_000) << 22);
        let by = |author: u64, at: u64| Message {
            id: minutes(at),
            author: discord::model::User { id: Id(author), username: "a".into(), ..Default::default() },
            ..Default::default()
        };
        let first = by(1, 0);
        assert!(!starts_group(&first, &by(1, 6)));
        // Counted from the group's first message, however much came between.
        assert!(starts_group(&first, &by(1, 7)));
        assert!(starts_group(&first, &by(2, 1)));
        // A reply and a message with a thread have their own header.
        assert!(starts_group(&first, &Message { kind: 19, ..by(1, 1) }));
        assert!(starts_group(&first, &Message { flags: 1 << 5, ..by(1, 1) }));
        assert!(!starts_group(&Message { kind: 19, ..first.clone() }, &by(1, 1)));
        // Notices stand together, apart from what people write.
        let joined = |at| Message { kind: 7, ..by(3, at) };
        assert!(starts_group(&first, &joined(1)));
        assert!(!starts_group(&joined(1), &Message { kind: 7, ..by(4, 60) }));
        assert!(starts_group(&joined(1), &by(3, 1)));
        // One webhook, two names.
        let hook = |name: &str, at| {
            let mut m = Message { webhook_id: Some(Id(9)), ..by(9, at) };
            m.author.username = name.into();
            m
        };
        assert!(starts_group(&hook("Ada", 0), &hook("Bob", 1)));
        assert!(!starts_group(&hook("Ada", 0), &hook("Ada", 1)));
        // A silent message isn't put under one that notified; after a silent
        // one, only a message that pings someone stands out.
        let silent = |at| Message { flags: 1 << 12, ..by(1, at) };
        assert!(starts_group(&first, &silent(1)));
        assert!(!starts_group(&silent(0), &silent(1)));
        assert!(!starts_group(&silent(0), &by(1, 1)));
        assert!(starts_group(&silent(0), &Message { mention_everyone: true, ..by(1, 1) }));
    }

    #[test]
    fn ephemeral_message_tint_keeps_its_priority() {
        // An ephemeral reply stands out even when not hovered, and stays
        // highlighted while hovered.
        assert_eq!(super::row_tint(false, false, false, false, true, false), super::RowTint::Ephemeral);
        assert_eq!(super::row_tint(false, false, false, false, true, true), super::RowTint::Ephemeral);
        assert_eq!(super::row_tint(false, false, false, false, false, false), super::RowTint::Plain);
        assert_eq!(super::row_tint(false, false, false, false, false, true), super::RowTint::Hover);
        // Mentions, replies, deleted overlays and picked messages still win.
        assert_eq!(super::row_tint(false, false, false, true, true, false), super::RowTint::Mentioned);
        assert_eq!(super::row_tint(false, false, true, false, true, false), super::RowTint::Replying);
        assert_eq!(super::row_tint(false, true, true, true, true, false), super::RowTint::Deleted);
        assert_eq!(super::row_tint(true, true, true, true, true, false), super::RowTint::Picked);
    }

    #[test]
    fn a_greeting_is_always_the_same_for_a_join() {
        use super::{greeting_for, Id, GREETINGS};
        let me = Id(1_126_160_979_865_120_818);
        let picks: Vec<_> = (0..6u64).map(|ms| greeting_for(me, Id((1_000_000 + ms) << 22))).collect();
        assert_eq!(picks[2], greeting_for(me, Id((1_000_002 << 22) | 7)), "by the millisecond, as Discord picks it");
        assert!(GREETINGS.iter().all(|g| picks.contains(g)));
    }

    #[test]
    fn a_name_has_its_emoji_in_words() {
        assert_eq!(super::emoji_names("hi <:cry:1126160979865120818><a:pog:1126160979865120819> <b"), "hi :cry::pog: <b");
    }

    #[test]
    fn pictures_lay_out_like_discords_mosaic() {
        let shot = (1920.0, 1080.0);
        let cells = |n: usize| mosaic(&vec![shot; n], 550.0);
        let r = |x: f32, y: f32, w: f32, h: f32| Rect::from_min_size(pos2(x, y), vec2(w, h));
        // Four: two by two, 273 x 173 (as measured on Discord's own screen).
        let (four, h) = cells(4);
        assert_eq!(h, 350.0);
        assert_eq!(four, vec![r(0.0, 0.0, 273.0, 173.0), r(277.0, 0.0, 273.0, 173.0), r(0.0, 177.0, 273.0, 173.0), r(277.0, 177.0, 273.0, 173.0)]);
        // Two: side by side, as tall as a 16:9 picture 273 wide, or a tall one in a 273 square.
        let (two, h) = cells(2);
        assert_eq!(two[1], r(277.0, 0.0, 273.0, h));
        assert!((h - 153.5625).abs() < 0.01, "{h}");
        assert_eq!(mosaic(&[shot, (1080.0, 1920.0)], 550.0).1, 273.0);
        // Three: 364 on the left, two 182 x 173 on the right.
        let (three, h) = cells(3);
        assert_eq!(h, 350.0);
        assert_eq!(three[0], r(0.0, 0.0, 364.0, 350.0));
        assert_eq!(three[2], r(368.0, 177.0, 182.0, 173.0));
        // Five: two side by side, then three squares.
        let (five, _) = cells(5);
        let square = (550.0 - 8.0) / 3.0;
        assert_eq!(five[1].width(), 273.0);
        assert_eq!(five[2], r(0.0, five[0].height() + 4.0, square, square));
        // Seven: one full width (280 tall at most), then two rows of three.
        let (seven, h) = cells(7);
        assert_eq!(seven[0], r(0.0, 0.0, 550.0, 280.0));
        assert_eq!(seven.len(), 7);
        assert!((h - (280.0 + 4.0 + 2.0 * square + 4.0)).abs() < 0.01, "{h}");
        // Nine: three rows of three.
        assert_eq!(cells(9).0[8], r(2.0 * (square + 4.0), 2.0 * (square + 4.0), square, square));
    }

    #[test]
    fn enter_confirms_the_ime_before_it_sends() {
        use egui::{Event, ImeEvent};
        let enter = Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
        let preedit = Event::Ime(ImeEvent::Preedit("ㄓ".into()));
        let commit = Event::Ime(ImeEvent::Commit("中".into()));
        let mut events = vec![preedit.clone()];
        let composing = filter_ime_enter(&mut events, false);
        let mut events = vec![enter.clone()];
        let composing = filter_ime_enter(&mut events, composing);
        assert!(events.is_empty());
        let mut events = vec![enter.clone(), commit.clone(), Event::Ime(ImeEvent::Disabled)];
        assert!(!filter_ime_enter(&mut events, composing));
        assert_eq!(events, [commit.clone(), Event::Ime(ImeEvent::Disabled)]);
        let mut events = vec![enter.clone()];
        assert!(!filter_ime_enter(&mut events, false));
        assert_eq!(events, [enter.clone()]);
        let mut events = vec![preedit.clone(), commit.clone(), enter];
        assert!(!filter_ime_enter(&mut events, false));
        assert_eq!(events, [preedit, commit]);
        assert!(!filter_ime_enter(&mut vec![Event::Ime(ImeEvent::Disabled)], true));
    }

    #[test]
    fn a_translated_line_comes_apart_at_its_placeholders() {
        assert_eq!(placeholders("{user} used {command}"), [Ok("user"), Err(" used "), Ok("command")]);
        assert_eq!(placeholders("{user}が{command}を使用しました"), [Ok("user"), Err("が"), Ok("command"), Err("を使用しました")]);
        assert_eq!(placeholders("{user} hat {command} verwendet"), [Ok("user"), Err(" hat "), Ok("command"), Err(" verwendet")]);
        assert_eq!(placeholders("no braces"), [Err("no braces")]);
    }

    #[test]
    fn messages_over_discords_limit_are_held_back() {
        assert_eq!(over_limit(&"a".repeat(2000), None), None);
        assert_eq!(over_limit(&"a".repeat(2001), None), Some((2001, 2000)));
        // Only Nitro raises it; Classic (1) and Basic (3) keep 2,000.
        assert_eq!(over_limit(&"a".repeat(4000), Some(2)), None);
        assert_eq!(over_limit(&"a".repeat(2001), Some(1)), Some((2001, 2000)));
        assert_eq!(over_limit(&"a".repeat(2001), Some(3)), Some((2001, 2000)));
        // Counted as JavaScript counts: 1,001 emoji are 2,002 units.
        assert_eq!(over_limit(&"😀".repeat(1001), None), Some((2002, 2000)));
    }

    #[test]
    fn pastes_over_four_thousand_characters_become_a_file() {
        assert!(!pasted_as_file(&"a".repeat(4000)));
        assert!(pasted_as_file(&"a".repeat(4001)));
        // 2,001 emoji are 4,002 units; Windows line ends count once.
        assert!(pasted_as_file(&"😀".repeat(2001)));
        assert!(!pasted_as_file(&"a\r\n".repeat(2000)));
        assert!(pasted_as_file(&"ab\r\n".repeat(2000)));
    }

    /// In 0.4.62 to 0.4.67 this froze RustCord: to find the emoji in the text, the picture a
    /// moving one shows right now was asked for too, inside the question to egui for the keys.
    /// (egui says so in tests: see `Asking` in its context.rs.)
    #[test]
    fn backspace_in_a_message_with_a_moving_emoji() {
        let ctx = crate::video::context_for_tests();
        let id = egui::Id::new("message box");
        let press = |text: &str, at: usize, key: Key| {
            let mut text = text.to_owned();
            let mut state = egui::text_edit::TextEditState::default();
            state.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(at))));
            state.store(&ctx, id);
            let events = vec![egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }];
            let mut left = 0;
            let _ = ctx.run(egui::RawInput { events, ..Default::default() }, |ctx| {
                CentralPanel::default().show(ctx, |ui| delete_whole_atom(ui, id, &mut text, &[]));
                left = ctx.input(|i| i.events.len());
            });
            let at = TextEdit::load_state(&ctx, id).and_then(|s| s.cursor.char_range()).unwrap().primary.index;
            (text, at, left)
        };
        let text = "hi <a:party:123> yes";
        // Beside the emoji: all of it goes.
        assert_eq!(press(text, 16, Key::Backspace), ("hi  yes".into(), 3, 0));
        assert_eq!(press(text, 3, Key::Delete), ("hi  yes".into(), 3, 0));
        // Anywhere else: the text box's own rule, so the key is still there for it.
        assert_eq!(press(text, 20, Key::Backspace), (text.into(), 20, 1));
        assert_eq!(press(text, 2, Key::Backspace), (text.into(), 2, 1));
        // And it is a moving one that the text has.
        let emoji: Vec<char> = text.chars().skip(3).take(13).collect();
        assert_eq!(custom_emoji_parts(&emoji), Some((13, Id(123), true)));
        assert!(composer_emoji_picture(&emoji).contains("/emojis/123"));
    }

    #[test]
    fn a_chat_that_just_fits_does_not_shake() {
        let ctx = egui::Context::default();
        let mut widths = Vec::new();
        for frame in 0..90 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 392.0))),
                time: Some(frame as f64 / 60.0),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                CentralPanel::default().frame(Frame::none()).show(ctx, |ui| {
                    ui.style_mut().spacing.scroll = chat_bar();
                    message_scroll_area(Id(1), true).show(ui, |ui| {
                        // A picture as wide as the chat: it fits beside a bar only.
                        let width = ui.available_width();
                        ui.allocate_exact_size(vec2(width, width), Sense::hover());
                        widths.push(width);
                    });
                });
            });
        }
        assert!(widths[2..].iter().all(|w| *w == widths[2]), "{widths:?}");
    }

    #[test]
    fn a_jump_from_the_bottom_keeps_the_target_in_view() {
        let ctx = egui::Context::default();
        let mut offset = 0.0;
        for frame in 0..6 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(500.0, 300.0))),
                time: Some(frame as f64 / 60.0),
                ..Default::default()
            };
            let jump = frame == 3;
            let _ = ctx.run(input, |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    let list = message_scroll_area(Id(1), !jump).show(ui, |ui| {
                        ui.add_space(300.0);
                        if jump {
                            let row = Rect::from_min_size(ui.cursor().min, vec2(1.0, 30.0));
                            ui.scroll_to_rect(row, Some(Align::Center));
                        }
                        ui.add_space(2100.0);
                    });
                    offset = list.state.offset.y;
                });
            });
            if frame == 2 {
                assert!(offset > 2000.0);
            }
        }
        assert!((60.0..300.0).contains(&offset), "offset after jumping: {offset}");
    }

    #[test]
    fn unsupported_image_attachments_ask_discord_proxy_for_webp() {
        let avif = Attachment {
            filename: "photo.avif".into(),
            url: "https://cdn.discordapp.com/attachments/1/2/photo.avif?ex=1&is=2&hm=3&".into(),
            proxy_url: "https://media.discordapp.net/attachments/1/2/photo.avif?ex=1&is=2&hm=3&".into(),
            content_type: Some("image/avif".into()),
            width: Some(1000),
            height: Some(800),
            ..Default::default()
        };
        let u = picture_url(&avif, 400.0, 320.0);
        assert!(u.contains("format=webp"), "AVIF attachment must ask proxy for WebP: {u}");
        assert!(!u.contains("&&"), "trailing & must not become &&: {u}");

        let heic = Attachment {
            filename: "IMG_0001.HEIC".into(),
            url: "https://cdn.discordapp.com/attachments/1/2/IMG_0001.HEIC?ex=1".into(),
            proxy_url: "https://media.discordapp.net/attachments/1/2/IMG_0001.HEIC?ex=1".into(),
            content_type: Some("image/heic".into()),
            width: Some(1000),
            height: Some(800),
            ..Default::default()
        };
        assert!(picture_url(&heic, 400.0, 320.0).contains("format=webp"));

        let png = Attachment {
            filename: "shot.png".into(),
            url: "https://cdn.discordapp.com/attachments/1/2/shot.png?ex=1&".into(),
            proxy_url: "https://media.discordapp.net/attachments/1/2/shot.png?ex=1&".into(),
            content_type: Some("image/png".into()),
            width: Some(1000),
            height: Some(800),
            ..Default::default()
        };
        assert_eq!(picture_url(&png, 400.0, 320.0), "https://media.discordapp.net/attachments/1/2/shot.png?ex=1&width=400&height=320");
    }
}

/// The page's colour behind the "… is typing…" line in `band`, whose text ends
/// at `right`: soft at the top and past the text.
fn fade_under(band: Rect, right: f32, page: Color32) -> egui::Shape {
    let mut mesh = egui::Mesh::default();
    let (columns, rows) = ([band.left() - 8.0, right + 8.0, right + 48.0], [band.top() - 8.0, band.top() + 4.0, band.bottom()]);
    for (i, y) in rows.iter().enumerate() {
        for (j, x) in columns.iter().enumerate() {
            let clear = i == 0 || j == 2;
            mesh.colored_vertex(pos2(*x, *y), if clear { Color32::TRANSPARENT } else { page.gamma_multiply(0.92) });
        }
    }
    for i in 0..2u32 {
        for j in 0..2u32 {
            let at = i * 3 + j;
            mesh.add_triangle(at, at + 1, at + 3);
            mesh.add_triangle(at + 1, at + 3, at + 4);
        }
    }
    egui::Shape::mesh(mesh)
}

/// One typist in the "… is typing…" line painted with Rencord's TypingTweaks:
/// their avatar (if known), name and colour.
struct TypingRow {
    avatar: Option<String>,
    name: String,
    color: Color32,
}

fn paint_typing_word(p: &egui::Painter, y: f32, x: &mut f32, text: &str, color: Color32) {
    if text.is_empty() {
        return;
    }
    let g = p.layout_no_wrap(text.to_string(), crate::style::medium(12.0), color);
    p.galley(pos2(*x, y - g.size().y / 2.0), g.clone(), color);
    *x += g.size().x;
}

fn paint_typing_row(p: &egui::Painter, ctx: &egui::Context, avatars: bool, y: f32, x: &mut f32, row: &TypingRow) {
    if avatars {
        let rect = Rect::from_center_size(pos2(*x + 8.0, y), vec2(16.0, 16.0));
        let mut painted = false;
        if let Some(url) = row.avatar.as_deref() {
            if let Ok(egui::load::TexturePoll::Ready { texture }) = egui::Image::new(url).load_for_size(ctx, rect.size()) {
                let options = egui::widgets::ImageOptions { rounding: (rect.width() / 2.0).into(), ..Default::default() };
                egui::widgets::paint_texture_at(p, rect, &options, &texture);
                painted = true;
            }
        }
        if !painted {
            p.circle_filled(rect.center(), rect.width() / 2.0, crate::style::color_for(&row.name));
            let initial: String = row.name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
            p.text(rect.center(), Align2::CENTER_CENTER, initial, FontId::proportional(rect.width() * 0.55), Color32::WHITE);
        }
        *x += 16.0 + 4.0;
    }
    let g = p.layout_no_wrap(row.name.clone(), bold_font(12.0), row.color);
    p.galley(pos2(*x, y - g.size().y / 2.0), g.clone(), row.color);
    *x += g.size().x;
}
