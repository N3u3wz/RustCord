//! Message actions and popups state: emoji picker, forwarding, uploads,
//! pins, Mark Unread, Copy Link, Speak, and user profiles.

use crate::app::RustCord;
use crate::backend::Command;
use discord::http::ProfilePlace;
use discord::model::{ForwardOnly, Id, MessageReference, OutgoingMessage, ReactionEmoji, User};
use eframe::egui::{self, Pos2};
use std::path::{Path, PathBuf};

/// Discord's "Pin It. Pin It Good." / "Unpin Message" question about a
/// message (a copy: one from the pins popout may not be loaded in the chat).
pub struct PinConfirm {
    pub message: discord::model::Message,
    /// Pin it (true) or remove the pin.
    pub pin: bool,
    /// Discord's "Delete Message" question instead (same card).
    pub delete: bool,
}

const MAX_UPLOADS: usize = 10;

pub enum PickerTarget {
    React { channel: Id, msg: Id },
    /// A reaction to someone's custom status (it goes to your DM with them).
    StatusReact { user: Id, source: crate::ui::ReplySource, status: String },
    Insert { channel: Id },
    /// The emoji beside one of the poll draft's answers.
    PollAnswer(usize),
    /// A field of a forum's Channel Settings, or a role's icon in Server
    /// Settings (the server's own emoji only).
    Settings { channel: Id, slot: EmojiSlot },
    /// Into the bio on Settings → Profiles, at the caret.
    ProfileBio,
    /// Into the name in the Create Channel dialog, at the caret (Unicode
    /// emoji only: a channel's name takes no others).
    NewChannelName,
    /// Into the optional message on the Forward dialog, at the caret.
    ForwardNote { channel: Option<Id> },
    /// The emoji of the "Set a custom status" dialog.
    CustomStatus,
}

/// Where a Channel Settings pick goes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EmojiSlot {
    /// Into the post guidelines, at the caret.
    Guidelines,
    /// The forum's default reaction.
    Reaction,
    /// The tag being created or edited.
    Tag,
    /// Server Profile: the emoji in one of five trait slots.
    /// Discord takes only Unicode emoji there.
    Trait(usize),
    /// Server Settings: the icon of the role being edited.
    RoleIcon,
    /// Into the channel's name, at the caret. Unicode emoji only.
    ChannelName,
}

impl EmojiSlot {
    /// Whether only Unicode emoji go there.
    pub fn unicode_only(self) -> bool {
        matches!(self, Self::Trait(_) | Self::ChannelName)
    }
}

impl EmojiSlot {
    /// Where the pick waits (egui temp data) for the settings screen.
    pub fn pick_id() -> egui::Id {
        egui::Id::new("settings_emoji_pick")
    }
}

impl PickerTarget {
    /// The channel the emoji goes to (a poll's: the poll draft's).
    pub fn channel(&self, poll: Option<&PollDraft>) -> Option<Id> {
        match self {
            Self::React { channel, .. } | Self::Insert { channel } | Self::Settings { channel, .. } => Some(*channel),
            Self::PollAnswer(_) => poll.map(|p| p.channel),
            Self::ForwardNote { channel } => *channel,
            Self::StatusReact { .. } | Self::ProfileBio | Self::NewChannelName | Self::CustomStatus => None,
        }
    }
}

/// Whether a server emoji can be used in a message, reaction or poll.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum EmojiAccess {
    Usable,
    /// Needs Nitro: shown with a lock, can't be picked.
    Locked,
    /// The channel forbids other servers' emoji: not offered at all.
    Hidden,
}

/// The current account's emoji rules in one channel, worked out once per
/// frame. Discord's `getEmojiUnavailableReason` (web module 690521) for
/// chat and reactions: without Nitro, emoji from other servers (all of them
/// in DMs) and animated emoji anywhere are locked; integration (`managed`)
/// emoji work in other servers. A server channel without Use External Emojis
/// hides other servers' emoji, Nitro or not.
#[derive(Clone, Copy, Hash, PartialEq, Eq)]
pub struct EmojiRules {
    /// The channel's server.
    pub here: Option<Id>,
    pub nitro: bool,
    /// Other servers' emoji are allowed in this channel.
    pub external: bool,
    /// FakeNitro's emoji bypass, for a message: every server emoji can be
    /// picked, unavailable ones too (the ones you can't use go out as links).
    pub fake: bool,
}

impl EmojiRules {
    pub fn access(&self, from: Id, animated: bool, managed: bool) -> EmojiAccess {
        let own = self.here == Some(from);
        if self.fake {
            EmojiAccess::Usable
        } else if !own && !self.external {
            EmojiAccess::Hidden
        } else if !self.nitro && ((!own && !managed) || animated) {
            EmojiAccess::Locked
        } else {
            EmojiAccess::Usable
        }
    }
}

/// Something picked from the message box's "@" or "#" list, as it went in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PickedMention {
    /// '@' or '#'.
    pub sigil: char,
    /// The name after the sigil.
    pub name: String,
    /// A person: who (the name becomes `<@id>`).
    pub user: Option<Id>,
    /// A role's colour (its pill takes it); 0 for none.
    pub color: u32,
}

/// What the composer's "+" menu, sticker picker and app launcher have open.
#[derive(Default)]
pub struct ComposeTools {
    /// "+" menu: (channel, the button's rect, frame opened).
    pub plus_menu: Option<(Id, egui::Rect, u64)>,
    /// The message box's right-click menu: (channel, where, frame opened).
    pub text_menu: Option<(Id, egui::Pos2, u64)>,
    /// The misspelled word that menu was opened on: its byte range in the
    /// draft and the word (suggestions go at the top of the menu).
    pub text_menu_word: Option<(std::ops::Range<usize>, String)>,
    /// The composer whose input method is composing a word (preedit text
    /// showing): its Enter confirms the word instead of sending (#383).
    pub ime_channel: Option<Id>,
    pub upload_edit: Option<UploadEdit>,
    /// Channel, message and attachment awaiting confirmation.
    pub remove_attachment: Option<(Id, Id, Id)>,
    /// In-flight attachment edits, one per message.
    pub removing: Vec<(String, Id, Id, Id)>,
    pub poll: Option<PollDraft>,
    pub new_thread: Option<ThreadDraft>,
    /// The New Thread panel's message, kept as it was when "thread:create"
    /// went out (with the channel it was for): it starts the thread once
    /// Discord has made it, whatever the panel holds by then.
    pub thread_sent: Option<(Id, String)>,
    /// The composer's next message goes out at this time instead of now.
    pub schedule: Option<(Id, chrono::DateTime<chrono::Local>)>,
    pub schedule_dialog: Option<ScheduleDraft>,
    pub command: Option<CommandDraft>,
    /// The suggestion list of a slash command being filled in.
    pub command_pick: CommandPick,
    /// What apps suggested for options that ask them (autocomplete).
    pub command_auto: CommandAuto,
    /// What "/gif" and "/sticker" have found.
    pub command_media: crate::ui::command_media::CommandMedia,
    /// Where the bar above the composer was drawn this frame (the list goes
    /// above it).
    pub command_bar_rect: Option<egui::Rect>,
    /// Commands with files, waiting for them to be stored: the store
    /// request's tag and the interaction to send then.
    pub command_files: Vec<(String, serde_json::Value)>,
    /// A new forum post waiting for its files to be stored: the forum and
    /// the post to make then.
    pub post_files: Option<(Id, serde_json::Value)>,
    /// The composer's rect this frame (the command list sits above it).
    pub composer_rect: Option<(Id, egui::Rect)>,
    /// The message box last in use when two are drawn (a channel's and its
    /// split thread's): only it tells where lists and pickers go.
    pub composer_owner: Option<Id>,
    /// Escape closed the command list for this draft.
    pub apps_dismissed: Option<(Id, String)>,
    /// The draft the command list was up for last frame (see `slash_listing`).
    pub apps_listing: Option<(Id, String)>,
    pub(crate) command_picker: Option<crate::ui::compose_tools::CommandPicker>,
    /// Highlighted command, pending arrow presses, Enter/Tab pressed.
    pub apps_sel: usize,
    pub apps_nav: i32,
    pub apps_pick: bool,
    pub apps_scroll: bool,
    /// The "@word" at the caret this frame (the member list sits above the box).
    pub mention: Option<MentionQuery>,
    /// Rows in that list last frame (arrows / Enter / Tab go to it when > 0).
    pub mention_rows: usize,
    /// Highlighted row, pending arrow presses, Enter/Tab pressed.
    pub mention_sel: usize,
    pub mention_nav: i32,
    pub mention_pick: bool,
    /// Scroll the highlighted row into sight (arrows, or a new query).
    pub mention_follow: bool,
    /// Escape closed the list for the "@" at this (channel, position).
    pub mention_dismissed: Option<(Id, usize)>,
    /// The last (server, text) Discord was asked to find members for.
    pub mention_searched: Option<(Id, String)>,
    /// "@game": Discord's game search, and the games picked.
    pub games: crate::ui::game_mentions::GameSearch,
    /// What was picked from the "@" and "#" lists this session, as it went in
    /// the box: the box shows each as Discord's mention pill, and a person's
    /// name there (display name, or Streamer Mode's "a…") becomes their mention
    /// when the message goes.
    pub picked: Vec<PickedMention>,
    /// Put the cursor in the composer next frame.
    pub focus_composer: bool,
    /// You clicked away from this channel's message box: it stays without the
    /// cursor until you click it again, type, or change channel.
    pub blurred: Option<Id>,
    /// Nothing had the keyboard as the last frame ended (egui lets go of a
    /// text box on Escape before anything can ask whose key it was).
    pub keys_free: bool,
    /// Discord's "Your message is too long." alert: (the message's length,
    /// the limit, and the channel whose message "Upload as File" turns into
    /// message.txt, offered without Nitro where files may be attached).
    pub too_long: Option<(usize, usize, Option<Id>)>,
    /// The expression picker (GIFs / Stickers / Emoji tabs) over the composer.
    pub expression: Option<ExpressionPicker>,
    /// The composer's GIF, sticker and emoji buttons this frame: a click
    /// there toggles the picker instead of closing it.
    pub expression_buttons: Option<egui::Rect>,
    /// Discord's frecency settings (favourite GIFs, sticker use), and when
    /// they were fetched.
    pub frecency: Option<discord::settings_proto::Frecency>,
    pub frecency_at: Option<std::time::Instant>,
    /// A favourites change waiting for Discord, and whether it was already retried.
    pub frecency_patch: Option<(crate::ui::expression_favorites::FavEdit, bool)>,
    /// A GIF's star clicked while the favourites were loading or being
    /// saved (the GIF, and whether to add it): made once they're in.
    pub gif_waiting: Option<(discord::settings_proto::FavoriteGif, bool)>,
    /// Emoji uses Discord hasn't been told about yet (see `emoji_frecency`),
    /// when to tell it, and how many the request on its way carries.
    pub emoji_pending: Vec<crate::ui::emoji_frecency::PendingUse>,
    pub emoji_sync_at: Option<std::time::Instant>,
    pub emoji_sent: usize,
    /// Stickers sent from RustCord, newest first (None until read from disk).
    pub recent_stickers: Option<Vec<Id>>,
}

/// An "@word" being typed in a message box: where it is (in characters,
/// from the "@" to the caret) and the word so far.
#[derive(Clone, Debug, PartialEq)]
pub struct MentionQuery {
    pub channel: Id,
    /// The message whose edit box it's typed in, else the message box.
    pub edit: Option<Id>,
    /// '@' (members and roles), '#' (channels), ':' (emoji), or 'T' / 'G'
    /// for the words after "@time " / "@game " (`start` is that "@").
    pub sigil: char,
    pub start: usize,
    pub end: usize,
    pub query: String,
}

/// Discord's "Create a Poll" dialog.
pub struct PollDraft {
    pub channel: Id,
    pub question: String,
    /// (text, emoji: unicode or "<:name:id>").
    pub answers: Vec<(String, Option<PickedEmoji>)>,
    pub hours: u32,
    pub multi: bool,
}

/// The "New Thread" side panel.
pub struct ThreadDraft {
    pub channel: Id,
    pub name: String,
    pub message: String,
    pub private: bool,
    /// The message it starts from ("Create Thread" on a message), and the
    /// name Discord gives such a thread when none is typed (shown in the
    /// empty name box).
    pub from: Option<(Id, String)>,
    /// Where it was started, as Discord web names it in the request
    /// ("Plus Button", "Thread Browser Toolbar", "Message").
    pub location: &'static str,
}

/// The request tag for a channel's older threads (the channel id follows).
pub const OLDER_THREADS_TAG: &str = "threads:older:";

/// A channel's older (archived) threads, the Threads popout's last section,
/// asked for once per channel as Discord web does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OlderThreads {
    Loading,
    /// The newest 25 by latest activity are in the store. `until`: while
    /// Discord has more, the last one's latest activity (its last message
    /// id). The list stops there, as Discord web's does, so a thread known
    /// from elsewhere doesn't show past a gap.
    Loaded { until: Option<Id> },
}

/// "Schedule Message → Custom…": a date and a quarter hour.
pub struct ScheduleDraft {
    pub channel: Id,
    pub date: chrono::NaiveDate,
    /// Minutes after midnight, in 15-minute steps.
    pub minutes: u32,
    pub purpose: SchedulePurpose,
}

/// What the date-and-time dialog is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SchedulePurpose {
    /// "Schedule Message" (the composer's Custom…).
    Compose,
    /// "Set Custom Reminder" for this message (in `channel`).
    Reminder(Id),
    /// "Update Scheduled Message": this scheduled message's new time.
    Reschedule(Id),
}

/// A slash command being filled in, in the composer as Discord shows it:
/// its name, then a pill per option (see `ui/slash.rs`).
pub struct CommandDraft {
    pub channel: Id,
    /// The command as the index gave it, and its app.
    pub cmd: serde_json::Value,
    pub app_name: String,
    /// The app's icon, shown where the "+" button was.
    pub app_icon: Option<String>,
    /// The chosen subcommand path ("group sub"), if it has those.
    pub path: Vec<String>,
    /// The option pills, in the order they were added (the required ones
    /// first, as Discord starts them).
    pub options: Vec<CommandOption>,
    /// What's typed after the last pill: the start of an option to add.
    pub tail: String,
    /// The pill the caret is in (None: after the pills), as of last frame.
    pub at: Option<usize>,
    /// Put the caret at the end of this pill (Some(None): after the pills)
    /// on the next frame.
    pub focus: Option<Option<usize>>,
    /// Ctrl+A was pressed: all of it is selected, the command's name too.
    pub all: bool,
    /// Sending was stopped by this option (its name) and message.
    pub error: Option<(String, String)>,
}

/// One option pill of a slash command being filled in.
#[derive(Default)]
pub struct CommandOption {
    pub name: String,
    /// What's typed in the pill.
    pub text: String,
    /// The people, roles and channels picked into the text: "@" or "#", the
    /// name that stands there and the mention it goes out as.
    pub named: Vec<(char, String, String)>,
    /// What a pick from the suggestions stands for. Typed text goes with it.
    pub pick: Option<OptionPick>,
    /// Why the option's value can't be sent (checked when the caret leaves it).
    pub error: Option<String>,
}

/// A suggestion picked for a command option: the value sent (a member's,
/// role's or channel's ID, a choice's value, a file's path), and how the
/// pill shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct OptionPick {
    pub value: serde_json::Value,
    pub label: String,
    pub kind: PickKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PickKind {
    /// A mention chip: "@name" for a member or role, "#name" for a channel.
    Mention,
    /// A choice, shown as its name.
    Choice,
    /// A file, its name in the brand colour.
    File,
    /// Pasted pictures and drops without a path stay in memory until sent.
    Bytes(std::sync::Arc<[u8]>),
}

/// The suggestion list of a slash command being filled in: where it is (an
/// option's name, or "" after the pills), the text it was made for, the row
/// highlighted and the keys pressed since the last frame.
#[derive(Default)]
pub struct CommandPick {
    pub field: String,
    pub text: String,
    /// The highlighted row (None: none yet, as in Discord's option list).
    pub sel: Option<usize>,
    pub nav: i32,
    /// Enter or Tab picks the highlighted row (`insert`: it was Tab).
    pub pick: bool,
    pub insert: bool,
    /// A GIF or sticker picked for "/gif" or "/sticker".
    pub done: Option<crate::ui::command_media::MediaPick>,
    pub follow: bool,
    /// Rows the list showed last frame (keys go to it while there are some).
    pub rows: usize,
    /// The text the list was closed at (Escape, or a pick); it stays closed
    /// until the text changes.
    pub closed: Option<String>,
    /// Where the list (or the upload box) was last frame: a press there takes
    /// the focus from the field, which keeps its place until the press ends,
    /// so the click still picks.
    pub list: Option<egui::Rect>,
}

/// Suggestions an app gave for the options of the command being filled in,
/// kept per option as Discord's web client keeps them.
#[derive(Default)]
pub struct CommandAuto {
    /// The command they're for: another one starts afresh.
    pub command: String,
    pub options: std::collections::HashMap<String, OptionAuto>,
}

/// One option's suggestions (see [`CommandAuto`]).
#[derive(Default)]
pub struct OptionAuto {
    /// The other options' values they were asked with: a change starts afresh.
    pub context: String,
    /// The app's answers by what was typed: (name shown, value).
    pub answers: std::collections::HashMap<String, Vec<(String, serde_json::Value)>>,
    /// The last answer the list showed (typing one of its names exactly
    /// sends its value).
    pub shown: Option<Vec<(String, serde_json::Value)>>,
    /// The request out: its nonce, its query and when it went.
    pub pending: Option<(String, String, std::time::Instant)>,
    /// The query the app didn't answer.
    pub failed: Option<String>,
    /// The text typed and when it last changed.
    pub typed: Option<(String, std::time::Instant)>,
    /// When the typed text is to be asked about (see slash.rs).
    pub due: Option<std::time::Instant>,
}

pub struct EmojiPicker {
    pub target: PickerTarget,
    pub pos: Pos2,
    pub search: String,
    pub opened_frame: u64,
    /// Reacting: the Super Reaction switch beside the search box is on.
    pub burst: bool,
}

pub struct ForwardState {
    /// Text to send instead of forwarding a message ("Share Profile": the
    /// profile's link).
    pub share: Option<String>,
    pub channel: Id,
    pub msg: Id,
    /// Only this attachment (Forward in the media viewer).
    pub only: Option<Id>,
    pub search: String,
    pub note: String,
    pub target: Option<Id>,
}

/// The Forward dialog's optional message box (the emoji picker inserts at
/// its caret).
pub fn forward_note_id() -> egui::Id {
    egui::Id::new("forward_note")
}

pub struct UploadEdit {
    pub(crate) picture: Option<crate::ui::picture_editor::Editor>,
    pub channel: Id,
    pub uri: String,
    pub name: String,
    pub description: String,
    pub spoiler: bool,
}

pub struct PendingUpload {
    pub name: String,
    pub description: String,
    pub spoiler: bool,
    /// AnonymiseFileNames' button on the attachment: rename it or keep its
    /// name (None: the plugin's default).
    pub anonymise: Option<bool>,
    /// Pictures are in memory (for the preview); other files stay on disk
    /// until they are sent.
    pub data: discord::model::UploadData,
    pub size: u64,
    pub is_image: bool,
    /// `bytes://` URI so egui can preview it.
    pub uri: String,
}

impl PendingUpload {
    /// The file as it is sent (the data is shared, not copied).
    pub fn to_upload(&self) -> discord::model::Upload {
        discord::model::Upload {
            filename: if self.spoiler { format!("SPOILER_{}", self.name) } else { self.name.clone() },
            description: (!self.description.is_empty()).then(|| self.description.clone()),
            data: self.data.clone(),
            anonymise: self.anonymise,
        }
    }
}

pub struct ProfilePopout {
    pub user: User,
    pub guild: Option<Id>,
    pub pos: Pos2,
    pub opened_frame: u64,
    /// "Message @user" box at the bottom of the card.
    pub dm_draft: String,
}

/// The big profile window (click an avatar in a profile card): card on the
/// left, Activity / Mutual Friends / Mutual Servers tabs on the right.
pub struct FullProfile {
    pub user: User,
    pub guild: Option<Id>,
    /// 0 Activity, 1 Mutual Friends, 2 Mutual Servers.
    pub tab: u8,
    pub opened_frame: u64,
}

/// Home's other pages (left of the DM list).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum StorePage {
    Nitro,
    Shop,
    Quests,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum FriendsTab {
    #[default]
    Online,
    All,
    Pending,
    /// Discord's friend suggestions (there only while it has some).
    Suggestions,
    Blocked,
    AddFriend,
}

/// Your own profile card + account menu (status, custom status, copy ID).
pub struct AccountMenu {
    pub pos: Pos2,
    pub opened_frame: u64,
    /// Status flyout (Online / Idle / DND / Invisible).
    pub status_open: bool,
    /// "Switch Accounts" flyout.
    pub switch_open: bool,
    /// The "N Orbs" row's wallet flyout.
    pub orbs_open: bool,
}

/// Dialogs opened from the server menu and channel gear.
#[derive(Clone, Debug)]
pub enum ServerDialog {
    EditChannel { channel: Id, name: String, topic: String, slowmode: u32, nsfw: bool, confirm_delete: bool },
    /// Create Channel, Create Category and Duplicate Channel.
    CreateChannel(crate::ui::create_channel::NewChannel),
    /// "Add members or roles" to a private channel.
    Access(crate::ui::channel_access::ChannelAccess),
    LeaveServer { guild: Id },
    /// The channel menu's "Delete Channel" confirmation.
    DeleteChannel { channel: Id, category: bool },
}

/// What "Add a Server" asks Discord for.
#[derive(Clone, Debug)]
pub enum AddServerRequest {
    /// `POST /guilds` with this body.
    Create(serde_json::Value),
    /// Accept invite `code`; `input` is what was typed.
    Join { code: String, input: String, session: Option<String> },
    /// Join from an invite card or the invite window (`key` as
    /// `invites::invite_keys` gives it): the card's `invite_instance_id` and
    /// where the click came from (`X-Context-Properties`, in Discord's order).
    Accept { key: String, session: Option<String>, instance: Option<String>, context: Vec<(String, serde_json::Value)> },
}

/// An image (or GIF clip) open in the in-app media viewer.
#[derive(Clone, Debug)]
pub struct MediaView {
    /// What to draw (already sized / animated as needed).
    pub image: String,
    /// GIF embed clip to play instead, when there is one.
    pub video: Option<String>,
    /// Original file, for "Open in Browser" / "Copy Link".
    pub link: String,
    /// Natural size, if known.
    pub size: Option<(f32, f32)>,
    /// The attachment it is, for "View Details", "Copy Attachment ID" and
    /// Forward (an embed's picture or an avatar has none).
    pub file: Option<MediaFile>,
}

/// An attachment's details in the media viewer's "View Details".
#[derive(Clone, Debug)]
pub struct MediaFile {
    pub id: Id,
    pub name: String,
    pub bytes: u64,
    pub alt: Option<String>,
    /// The viewer strip's 40 px thumbnail.
    pub thumb: String,
}

/// Discord's media viewer: the pictures of one message (or a lone picture,
/// an avatar), which one is shown, and the message they are from (its
/// author and time at the top; Forward).
#[derive(Clone, Debug)]
pub struct Viewer {
    pub items: Vec<MediaView>,
    pub index: usize,
    /// (channel, message).
    pub from: Option<(Id, Id)>,
}

impl Viewer {
    pub fn current(&self) -> &MediaView {
        &self.items[self.index.min(self.items.len() - 1)]
    }
}

impl From<MediaView> for Viewer {
    fn from(v: MediaView) -> Self {
        Viewer { items: vec![v], index: 0, from: None }
    }
}

/// The expression picker's GIF tab: Discord's own GIF search.
pub struct GifPicker {
    pub channel: Id,
    pub search: String,
    /// What the shown results are for: None = trending.
    pub query: Option<String>,
    /// None while loading.
    pub results: Option<Result<Vec<discord::model::Gif>, String>>,
    /// When the search box last changed (searches are debounced).
    pub edited: Option<std::time::Instant>,
    /// Every clip and still the picker has shown: let go when it closes.
    pub shown: std::collections::HashSet<String>,
    /// The list drawn last: its page, and what was searched for.
    pub place: Option<(GifPage, String)>,
}

impl GifPicker {
    /// The list about to be drawn is the one at `place`. True if the last one
    /// wasn't: it starts at its top, as every list does once the picker opens.
    pub fn goes_to(&mut self, place: (GifPage, String)) -> bool {
        let another = self.place.as_ref() != Some(&place);
        self.place = Some(place);
        another
    }
}

/// Something chosen in the emoji picker.
#[derive(Clone)]
pub enum PickedEmoji {
    Unicode(String),
    Custom { id: Id, name: String, animated: bool },
}

fn frequent_path(dir: Option<&Path>) -> Option<PathBuf> {
    dir.map(|d| d.join("frequent-emoji.json"))
}

pub fn load_frequent(dir: Option<&Path>) -> Vec<String> {
    frequent_path(dir)
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| crate::emoji_data::DEFAULT_FREQUENT.iter().map(|s| s.to_string()).collect())
}

/// Settings → Account: the change being made (username, email, password,
/// logging a device out). What you type lives here only until it's sent or
/// you cancel.
#[derive(Default)]
pub struct AccountEdit {
    /// 0 nothing, 1 username, 2 email, 3 password, 4 log a device out,
    /// 5 log every other device out.
    pub kind: u8,
    /// The new value (username, email or password).
    pub value: String,
    pub password: String,
    pub confirm: String,
    /// Email: the code Discord mailed you, and what it was exchanged for.
    pub code: String,
    pub email_sent: bool,
    pub email_token: Option<String>,
    /// The device being logged out (its session hash; for 5, all of them,
    /// comma-separated) and its name.
    pub device: String,
    pub device_name: String,
    /// Which request the answer in flight belongs to.
    pub step: u8,
    pub error: Option<String>,
}

/// RustCord-only preferences (Discord keeps these per device too).
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct LocalPrefs {
    /// "Don't show this again" in the warning before logging in (`ui/lock_window.rs`).
    pub login_warning_hidden: bool,
    /// Call window's outer position and inner size in egui points.
    pub call_window: Option<[f32; 4]>,
    /// UI zoom (1.0 = 100%).
    pub zoom: f32,
    pub reduced_motion: bool,
    /// Process Viewer → High Performance Mode: nothing animates (Reduced
    /// Motion, and menus don't ease in), animated emoji stay still, stickers
    /// move only when pointed at, and players load only when pressed (no
    /// Spotify player pages, no webview made ahead on a hover). Your Discord
    /// settings themselves stay as they are.
    pub high_performance: bool,
    /// The same by itself while the PC runs on its battery.
    pub battery_saver: bool,
    /// Settings → System → Game Mode: what the window shows while a game is open.
    pub game_mode: crate::hibernate::GameMode,
    /// Games with a Game Mode of their own.
    pub game_modes: Vec<crate::hibernate::ForGame>,
    /// ... and whether pictures are let go while RustCord is minimized or in the tray.
    pub tray_saves_memory: bool,
    /// Activity Privacy → "Listening to SoundCloud": what SoundCloud plays
    /// in a browser shows in your presence (`crate::soundcloud`). On by default.
    pub soundcloud_status: bool,
    /// Settings → Language & Time → Time format: 1 12-hour, 2 24-hour, else
    /// Auto (the language's own clock, Discord's default). None until chosen.
    pub time_format: Option<u8>,
    /// The 24-hour switch from before Auto existed: read, no longer written.
    #[serde(skip_serializing)]
    pub hour24: bool,
    /// Server list + channel list width (Discord: 375 by default, dragged
    /// between 264 and 432).
    pub sidebar_width: f32,
    /// The DM call area's height, once its bottom edge has been dragged
    /// (#382); None: as tall as it starts.
    pub dm_call_height: Option<f32>,
    /// The same while somebody in it shares their screen or a camera: that
    /// needs more room than the round pictures of a voice call, which a low
    /// area would leave tiny.
    pub dm_video_height: Option<f32>,
    /// How wide a call's text chat is, dragged by its edge (Discord: 480 by
    /// default).
    pub call_chat_width: f32,
    /// Your Discord "Play sticker animations" setting as last seen (0 always,
    /// 1 on hover, 2 never), used from launch until your settings arrive:
    /// before, stickers played for the first seconds and then stopped.
    pub animate_stickers: u8,
    /// The other two animation choices, also remembered until Discord replies.
    pub animate_emoji: bool,
    pub gif_auto_play: bool,
    /// The Nitro colour theme RustCord shows: None = your account's (as set in
    /// Discord), "none" = Discord's plain colours, "preset:<id>" = one of
    /// Discord's gradient presets, "rgb" = plain colours with an accent that
    /// goes round the hue wheel (RustCord's own, see `rgb.rs`).
    pub theme_color: Option<String>,
    /// "own" there: these colours. The accent and the picture behind
    /// RustCord go with any colour theme.
    pub own_colors: crate::ui::own_look::OwnColors,
    pub own_accent: Option<[u8; 3]>,
    /// Single colours of your own, by part (`theme_builder`).
    pub own_parts: crate::ui::theme_builder::Palette,
    /// The installed font RustCord writes with; empty for its own.
    pub own_font: String,
    pub background: Option<crate::ui::own_look::Background>,
    /// Underline misspelled words in the message box (Discord's "Spellcheck").
    pub spellcheck: bool,
    /// Self mute / deafen, kept across restarts like Discord's client.
    pub self_mute: bool,
    pub self_deaf: bool,
    /// The panels on the right of a chat, shown or hidden with the header's
    /// button and kept across restarts like Discord's client (#430): the
    /// member list in servers, the one in group DMs (Discord keeps the two
    /// apart) and the profile in 1:1 DMs.
    pub show_members: bool,
    pub show_group_members: bool,
    pub show_dm_profile: bool,
    /// Which side of the chat the member list is on (see `ui::layout`).
    pub member_list_side: crate::ui::layout::Side,
    /// The rows above your direct messages that show.
    pub home_rows: crate::ui::home_rows::HomeRows,
    /// Tell the RustCord registry you use RustCord (the RustCord badge on
    /// your profile, as other RustCord users see it).
    pub share_rustcord: bool,
    /// The one-time notice offering the RustCord badge (`share_rustcord`)
    /// was answered: turned on, or dismissed.
    pub badge_offered: bool,
    /// "Coming from Vencord?" on Rencord Plugins was answered (`ui::vencord_import`).
    pub vencord_offered: bool,
    /// Settings → RAM Leaderboard: the accounts that joined it on this PC.
    pub ram_board: Vec<crate::ram_board::Own>,
    /// The Christmas 2026 greeting was closed (`ui::christmas`).
    pub christmas_2026_seen: bool,
    /// The greeting for 2027 was closed (`ui::new_year`).
    pub new_year_2027_seen: bool,
    /// "Show what's new after an update" (Settings → About), and the version
    /// whose "What's New" window was last due here.
    pub show_whats_new: bool,
    pub whats_new_seen: String,
    /// "Announce new versions" (Settings → About), and the version whose bar
    /// you closed.
    pub announce_updates: bool,
    pub update_dismissed: String,
    /// "Show RustCord team messages" (Settings → About), and when the newest
    /// one read and the last one you closed were sent (`team_message`).
    pub team_messages: bool,
    pub team_message_seen: u64,
    pub team_message_closed: u64,
    /// The servers one of them has invited you to, or that you were in by then: none of them
    /// does again, whether you said no or joined.
    pub team_questions: Vec<Id>,
    /// Settings → Team Messages: how long the next one stays up, as it was
    /// last picked or typed.
    pub team_message_for: String,
    /// The bar's colour the last time one was sent or tried out (`team_message::BarColor`).
    pub team_message_color: String,
    /// The emoji picker's skin tone: 0 none, 1 light … 5 dark.
    pub skin_tone: u8,
    /// Closing the window keeps RustCord running in the notification area:
    /// Discord's "Minimize to Tray", on out of the box as in Discord. (0.4.40
    /// had it off as `close_to_tray`; a new name, so the default reaches
    /// everyone that file already says "off" for.)
    pub minimize_to_tray: bool,
    /// Windows' own title bar and frame instead of RustCord's (Windows).
    /// None until chosen: RustCord's, unless the start-up check found the
    /// graphics driver drawing the frameless window out of place (see
    /// window_frame.rs), which makes it Some(true).
    pub windows_title_bar: Option<bool>,
    /// OpenGL draws the windows, not Direct3D (Windows): for a graphics
    /// driver that gets Direct3D wrong. Read as RustCord starts.
    pub opengl: bool,
    /// RustCord's own Minimize, Maximize and Close in the title bar (Linux).
    /// None until chosen: shown, unless a tiling window manager arranges the
    /// window (see window_buttons.rs).
    pub window_buttons: Option<bool>,
    /// Capture method and graphics driver last seen drawing the frameless
    /// window in place. A change to either triggers a new check.
    pub frame_checked: String,
    /// Discord's "Start Minimized": started at sign-in, RustCord goes
    /// straight to the tray (Windows and Linux, see autostart.rs). Kept while opening
    /// at sign-in is off, for when it's on again.
    pub start_minimized: bool,
    /// Linux: text in the font picked in the desktop's settings instead of
    /// Discord's.
    pub desktop_font: bool,
    // ---- Notifications ----
    /// Desktop notifications for DMs and mentions while you're elsewhere.
    pub desktop_notifications: bool,
    /// The red badge on the taskbar button (mention count, or a dot for unreads).
    pub unread_badge: bool,
    /// Windows: flash the taskbar button when a DM or mention notification
    /// arrives while RustCord isn't the window in use (Discord's "Enable
    /// Taskbar Flashing", on by default as there).
    pub taskbar_flashing: bool,
    /// Sounds: a new DM or mention, one in the channel you're reading, an incoming call.
    pub sound_message: bool,
    pub sound_current_channel: bool,
    pub expression_picker_width: f32,
    pub sound_ring: bool,
    /// "Disable All Notification Sounds" (voice chimes included).
    pub sounds_off: bool,
    /// Notification Volume (0–100): message sounds, rings and call sounds, on top of the
    /// output volume; voices in a call are left alone.
    pub notification_volume: f32,
    /// Sounds of your own for new messages (see ui/notify_sounds.rs).
    pub message_sounds: Vec<crate::ui::notify_sounds::MessageSound>,
    /// Quiet Mode: nothing is heard or shown here, your status stays.
    pub quiet: crate::quiet::Quiet,
    /// Where the media players' volume slider starts (0–1) and whether they
    /// start muted: the last ones set in a video, audio file or voice
    /// message (Discord web's `MediaPlayerVolume`).
    pub media_volume: f32,
    pub media_muted: bool,
    /// Call sounds switched off one by one (Discord's names: "mute", "user_join"…).
    pub muted_cues: Vec<String>,
    // ---- Appearance ----
    /// Follow Windows' light / dark mode.
    pub theme_follow_device: bool,
    /// The theme to go back to in dark mode while following Windows.
    pub theme_dark: String,
    /// The whole-UI theme (Settings → Appearance → UI Themes): Classic is
    /// Discord's own look.
    pub ui_theme: crate::ui::ui_theme::UiTheme,
    /// The app icon picked in Settings → Appearance → App Icon.
    pub app_icon: crate::ui::app_icon::AppIcon,
    /// The Home button shows it too.
    pub home_shows_icon: bool,
    /// The friends list's order, and your own labels for friends.
    pub friend_order: crate::ui::friend_list_tools::FriendOrder,
    pub friend_labels: Vec<crate::ui::friend_list_tools::FriendLabel>,
    /// Names, name colours and pictures of your own for people, by user id.
    pub looks: std::collections::BTreeMap<u64, crate::ui::person_look::PersonLook>,
    /// Settings → System → Window Layouts.
    pub window_layouts: Vec<crate::ui::window_layouts::WindowLayout>,
    /// Icons of your own for server folders, by folder id (see `ui::folder_icon`).
    pub folder_icons: std::collections::BTreeMap<u64, String>,
    /// Whose pictures emoji are drawn with.
    pub emoji_style: crate::emoji::Style,
    /// The ring around people while they talk (see `ui::speaking_ring`).
    pub speaking_shape: u8,
    pub speaking_thickness: u8,
    pub speaking_color: Option<[u8; 3]>,
    /// How see-through the see-through window's panels are, 0 (solid) to 100 %.
    pub glass_transparency: f32,
    /// An Acrylic see-through window stays see-through while another window
    /// is active (Windows turns its own see-through windows solid then).
    pub glass_unfocused: bool,
    /// What shows through the window under a theme made for a see-through
    /// window (Settings → Themes); the macOS UI theme's is always Acrylic.
    pub see_through_material: crate::backdrop::Material,
    /// Appearance → Window Transparency: how far any colour theme lets what
    /// is behind the window show through, 0 (off) to 100 %, and whether that
    /// is blurred.
    pub window_transparency: f32,
    pub window_blur: bool,
    /// Windows' lighter blur instead of its strong one.
    pub window_blur_soft: bool,
    /// `discord://` links open in RustCord, and what the system opened them
    /// with before (see `deep_links`).
    pub discord_links: bool,
    pub discord_links_before: Option<String>,
    /// The message box's buttons that show.
    pub box_buttons: BoxButtons,
    /// Write the theme you pick to your Discord account too.
    pub sync_theme: bool,
    /// A send button in the message box.
    pub send_button: bool,
    /// Scrolled up in a chat, sending a message takes you down to it. Off, you
    /// stay where you read, and a button below says there is something new.
    pub send_goes_down: bool,
    /// Ctrl + Enter (Cmd + Enter on a Mac) sends and Enter is a new line, so
    /// the Enter that confirms an IME candidate can never send by mistake.
    pub ctrl_enter_send: bool,
    pub streamer_mode: bool,
    /// Streamer Mode while you share your screen (Rencord's
    /// StreamerModeOnStream); your own setting above stays as it is.
    #[serde(skip)]
    pub streamer_mode_for_stream: bool,
    /// The statuses Rencord's AutoDNDWhilePlaying puts back after a game, by account.
    pub auto_status: Vec<(Id, rencord::plugins::auto_dnd_while_playing::Changed)>,
    /// Discord's "Automatically enable Streamer Mode if OBS or XSplit are
    /// running" (its `autoToggle`, on by default): only while Detect
    /// Running Games is on, the one time RustCord looks at the programs.
    pub streamer_auto: bool,
    pub streamer_hide_personal: bool,
    pub streamer_hide_invites: bool,
    pub streamer_no_sounds: bool,
    pub streamer_no_notifications: bool,
    // ---- Accessibility ----
    /// Chat text size in px (Discord: 12–24, 16 by default).
    pub chat_font_size: f32,
    /// Space above a group of messages in px (Discord: 0–24, 16 by default).
    pub group_spacing: f32,
    /// How round the corners of boxes and buttons are, in percent of Discord's.
    pub corners: u8,
    pub underline_links: bool,
    /// Colour saturation of the interface, 0–1.
    pub saturation: f32,
    /// Role colours: 0 in names, 1 a dot next to names, 2 not shown.
    pub role_colors: u8,
    /// ✓ / ✕ drawn in switches.
    pub switch_icons: bool,
    /// Reduced motion follows Windows' "Animation effects".
    pub reduced_motion_sync: bool,
    /// People's Nitro display-name fonts (Accessibility → Display Name Styles).
    pub name_styles: bool,
    /// Popouts, menus and dialogs ease in and out (see `ui/motion.rs`).
    pub open_animations: bool,
    // ---- Typing effects (RustCord's own; see ui/typing_fx.rs) ----
    /// How the message box's letters move as you type: 0 off, 1 bounce, 2 wave,
    /// 3 ripple, 4 shake, 5 pop, 6 drop.
    pub typing_animation: u8,
    /// The message box's text colour: 0 the theme's, 1 solid, 2 gradient, 3 animated.
    pub typing_color_mode: u8,
    /// Animated colours: 0 rainbow, 1 flowing gradient, 2 pulse.
    pub typing_color_anim: u8,
    pub typing_color_a: [u8; 3],
    pub typing_color_b: [u8; 3],
    // ---- More of Discord's own switches ----
    /// Chat Message Display → Compact: time, name and text on one line.
    pub compact_chat: bool,
    /// Small avatars beside names in Compact.
    pub compact_avatars: bool,
    /// Other people's profiles in their own colours (their Nitro profile theme).
    pub profile_themes: bool,
    /// What people wear: see [`crate::ui::Worn`].
    pub show_banners: bool,
    pub show_decorations: bool,
    pub show_nameplates: bool,
    pub show_effects: bool,
    pub show_frames: bool,
    /// The processor, memory and graphics card RustCord uses, in the title bar.
    pub usage_in_title: bool,
    /// Discord's "Apply theme to other users' profiles": a themed profile is
    /// drawn on your theme (dark or light) instead of the one its colour picks.
    pub profile_theme_sync: bool,
    /// Saturation also greys role colours.
    pub saturation_custom: bool,
    pub high_contrast: bool,
    /// High contrast follows Windows' contrast themes.
    pub contrast_sync: bool,
    /// Speak Message speed, as Windows counts it: -10 (slowest) to 10.
    pub tts_rate: i32,
    /// "Speak all messages out loud": 0 never, 1 only in the selected
    /// channel, 2 in every channel (Discord's ttsType, per device).
    pub tts_notifications: u8,
    /// The "ALT" tag on pictures that have a description.
    pub image_descriptions: bool,
    /// A plain message box: no emoji pictures, no typing effects.
    pub legacy_chat_input: bool,
    pub debug_logging: bool,
    /// List rows (channels, DMs, members): 0 compact, 1 default, 2 spacious.
    pub ui_density: u8,
    /// How long toasts stay at least, in seconds: 3 to 20, 3 by default, as
    /// Discord's Accessibility setting (older settings' 30 and 60 count as 20).
    pub toast_seconds: u32,
    /// Settings → Experimental.
    pub experiments: Experiments,
    /// Sites whose links open without "Leaving RustCord" (their subdomains too).
    pub trusted_domains: Vec<String>,
    /// When looking up a message's invite last failed (Unix ms, the last
    /// hour): like Discord web (`MessageInviteFailedLookups`), no more
    /// lookups once there are 100.
    pub invite_lookup_failures: Vec<i64>,
    /// Each forum's Sort & View choices, by channel id.
    pub forum_views: std::collections::HashMap<String, ForumView>,
    /// Forums whose "Get Started" checklist you dismissed.
    pub forum_setup_hidden: Vec<String>,
    /// When the warnings about people you blocked or ignored in voice were
    /// last answered.
    pub voice_warnings: crate::ui::voice_warning::Dismissed,
    /// Settings → Keybinds → Default Keybinds: RustCord's own shortcuts that
    /// were changed from their built-in combinations, by shortcut id.
    pub keybinds: crate::keybinds::KeybindOverrides,
}

/// What you picked in a forum's Sort & View menu (None: the forum's default).
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ForumView {
    pub by_creation: Option<bool>,
    pub gallery: Option<bool>,
    pub match_all: Option<bool>,
}

/// Settings → Experimental: RustCord features still being tried out.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Experiments {
    /// Warn when what you do looks like spam or a bot to Discord (on by default).
    pub spam_warnings: bool,
    /// Record every request RustCord sends (the Request Log window).
    pub request_log: bool,
    /// The Spotify controller, from when it was an experiment: switched on
    /// then, the SpotifyControls plugin is switched on in its place once
    /// (see `RustCord::new`), and this goes back to false.
    pub spotify_player: bool,
    /// Send your emoji use to Discord (Frequently Used, as in Discord's apps).
    #[serde(default)]
    pub emoji_sync: bool,
    /// Cameras on macOS (AVFoundation), not yet tried on a real Mac.
    pub macos_cameras: bool,
    /// Detect the game being played from the running programs (`crate::games`).
    pub game_detection: bool,
    /// Tell Discord which detected game runs and for how long, for Recent
    /// Activity on your profile (`crate::play_time::Reports`).
    pub game_reports: bool,
}

impl Default for Experiments {
    fn default() -> Self {
        Self { spam_warnings: true, request_log: false, spotify_player: false, emoji_sync: false, macos_cameras: false, game_detection: false, game_reports: false }
    }
}

impl LocalPrefs {
    /// The clock Time format picks (a 24-hour switch turned on before Auto
    /// existed still counts).
    pub fn clock(&self) -> crate::dates::Clock {
        match self.time_format {
            Some(v) => crate::dates::Clock::from_u8(v),
            None if self.hour24 => crate::dates::Clock::H23,
            None => crate::dates::Clock::Auto,
        }
    }

    /// Streamer Mode is on.
    pub fn streaming(&self) -> bool {
        self.streamer_mode || self.streamer_mode_for_stream
    }

    /// Streamer Mode is on and hiding this.
    pub fn streaming_hides(&self, what: fn(&LocalPrefs) -> bool) -> bool {
        self.streaming() && what(self)
    }

    /// May a sound play at all (notification sounds and call chimes)?
    pub fn sounds_allowed(&self) -> bool {
        !self.sounds_off && !self.streaming_hides(|p| p.streamer_no_sounds)
    }

    /// Notification Volume as a gain (0.0–1.0).
    pub fn notification_gain(&self) -> f32 {
        (self.notification_volume / 100.0).clamp(0.0, 1.0)
    }
}

impl Default for LocalPrefs {
    fn default() -> Self {
        Self { login_warning_hidden: false, call_window: None, zoom: 1.0, reduced_motion: false, high_performance: false, battery_saver: false, game_mode: crate::hibernate::GameMode::Off, game_modes: Vec::new(), tray_saves_memory: false, soundcloud_status: true, time_format: None, hour24: false, sidebar_width: crate::ui::SIDEBAR_DEFAULT, call_chat_width: 480.0, dm_call_height: None, dm_video_height: None, theme_color: None, own_colors: Default::default(), own_accent: None, own_parts: Default::default(), own_font: String::new(), background: None,
            spellcheck: true,
            self_mute: false,
            self_deaf: false,
            show_members: true,
            show_group_members: true,
            show_dm_profile: true,
            member_list_side: Default::default(),
            home_rows: Default::default(),
            // Off until switched on: it contacts RustCord's own server.
            share_rustcord: false,
            badge_offered: false,
            vencord_offered: false,
            ram_board: Default::default(),
            christmas_2026_seen: false,
            new_year_2027_seen: false,
            show_whats_new: true,
            whats_new_seen: String::new(),
            announce_updates: true,
            update_dismissed: String::new(),
            team_messages: true,
            team_message_seen: 0,
            team_message_closed: 0,
            team_questions: Vec::new(),
            team_message_for: "1 hour".into(),
            team_message_color: "Blurple".into(),
            skin_tone: 0,
            minimize_to_tray: true,
            windows_title_bar: None,
            opengl: false,
            window_buttons: None,
            frame_checked: String::new(),
            start_minimized: false,
            desktop_font: false,
            desktop_notifications: true,
            unread_badge: true,
            taskbar_flashing: true,
            message_sounds: Vec::new(),
            quiet: Default::default(),
            sound_message: true,
            sound_current_channel: false,
            expression_picker_width: 498.0,
            sound_ring: true,
            sounds_off: false,
            notification_volume: 100.0,
            media_volume: 1.0,
            media_muted: false,
            muted_cues: Vec::new(),
            theme_follow_device: false,
            theme_dark: String::new(),
            ui_theme: Default::default(),
            app_icon: Default::default(),
            home_shows_icon: true,
            friend_order: Default::default(),
            friend_labels: Vec::new(),
            looks: Default::default(),
            window_layouts: Vec::new(),
            folder_icons: Default::default(),
            emoji_style: Default::default(),
            speaking_shape: 0,
            speaking_thickness: 1,
            speaking_color: None,
            glass_transparency: crate::ui::ui_theme::TRANSPARENCY,
            glass_unfocused: false,
            see_through_material: Default::default(),
            window_transparency: 0.0,
            window_blur: true,
            window_blur_soft: false,
            discord_links: false,
            discord_links_before: None,
            box_buttons: BoxButtons::default(),
            sync_theme: true,
            send_button: false,
            send_goes_down: false,
            ctrl_enter_send: false,
            streamer_mode: false,
            streamer_mode_for_stream: false,
            auto_status: Vec::new(),
            streamer_auto: true,
            streamer_hide_personal: true,
            streamer_hide_invites: true,
            streamer_no_sounds: true,
            streamer_no_notifications: true,
            chat_font_size: 16.0,
            group_spacing: 16.0,
            corners: 100,
            underline_links: false,
            saturation: 1.0,
            role_colors: 0,
            switch_icons: false,
            reduced_motion_sync: false,
            name_styles: true,
            open_animations: true,
            typing_animation: 0,
            typing_color_mode: 0,
            typing_color_anim: 0,
            typing_color_a: [88, 101, 242],
            typing_color_b: [235, 69, 158],
            compact_chat: false,
            compact_avatars: false,
            profile_themes: true,
            show_banners: true,
            show_decorations: true,
            show_nameplates: true,
            show_effects: true,
            show_frames: true,
            usage_in_title: false,
            profile_theme_sync: false,
            saturation_custom: false,
            high_contrast: false,
            contrast_sync: false,
            tts_rate: 0,
            tts_notifications: 0,
            image_descriptions: true,
            legacy_chat_input: false,
            debug_logging: false,
            ui_density: 1,
            toast_seconds: crate::ui::toast::DEFAULT_SECONDS,
            animate_stickers: 0,
            animate_emoji: true,
            gif_auto_play: true,
            experiments: Experiments::default(),
            trusted_domains: Vec::new(),
            invite_lookup_failures: Vec::new(),
            forum_views: Default::default(),
            forum_setup_hidden: Vec::new(),
            voice_warnings: Default::default(),
            keybinds: Default::default(),
        }
    }
}

/// The Nitro client theme saved on your Discord account (settings-proto):
/// a gradient preset, or your own colours with their angle and base mix.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AccountTheme {
    pub colors: Vec<String>,
    pub angle: f32,
    pub base_mix: Option<f32>,
    pub preset: Option<u32>,
}

/// The preferences as this process last read or wrote them. A save writes
/// only what changed since, on top of the file as it is now, so another
/// RustCord (a second window, an older one still running) can't put back
/// settings it loaded before you changed them.
static PREFS_SEEN: std::sync::Mutex<Option<serde_json::Value>> = std::sync::Mutex::new(None);

pub fn load_prefs(dir: Option<&Path>) -> LocalPrefs {
    let saved = dir.and_then(|d| std::fs::read_to_string(d.join("prefs.json")).ok());
    let mut prefs: LocalPrefs = saved.as_deref().and_then(|s| serde_json::from_str(s).ok()).unwrap_or_default();
    if let (Ok(mut seen), Ok(v)) = (PREFS_SEEN.lock(), serde_json::to_value(&prefs)) {
        *seen = Some(v);
    }
    // Nothing is new on a first install.
    if saved.is_none() {
        prefs.whats_new_seen = crate::ui::whats_new::VERSION.into();
    }
    // (Settings from before 0.4.68: every later version writes this one too.)
    if saved.is_some_and(|s| !s.contains("\"team_message_color\"")) {
        crate::ui::team_message::take_over_answer(&mut prefs);
    }
    prefs
}

/// The buttons at the right end of the message box, each shown unless it is
/// switched off (Settings → Messaging).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BoxButtons {
    pub gift: bool,
    pub gif: bool,
    pub sticker: bool,
    pub emoji: bool,
    pub apps: bool,
}

impl Default for BoxButtons {
    fn default() -> Self {
        Self { gift: true, gif: true, sticker: true, emoji: true, apps: true }
    }
}

/// The preferences that decide how the window is made, read before it is (the
/// rest are read later, with the app). They only count on Windows.
#[derive(Default, serde::Deserialize)]
#[serde(default)]
pub struct WindowPrefs {
    /// "Use Windows' Title Bar".
    windows_title_bar: Option<bool>,
    /// "Draw with OpenGL".
    opengl: bool,
}

impl WindowPrefs {
    pub fn load(dir: Option<&Path>) -> Self {
        dir.and_then(|d| std::fs::read_to_string(d.join("prefs.json")).ok()).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    pub fn windows_title_bar(&self) -> bool {
        cfg!(windows) && self.windows_title_bar == Some(true)
    }

    pub fn opengl(&self) -> bool {
        cfg!(windows) && self.opengl
    }
}

/// Whether "Window Transparency" is on, read before the window is made: off
/// Windows only a window made transparent can be see-through.
#[cfg(not(windows))]
pub fn window_transparency_on(dir: Option<&Path>) -> bool {
    dir.and_then(|d| std::fs::read_to_string(d.join("prefs.json")).ok())
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .is_some_and(|v| v["window_transparency"].as_f64().is_some_and(|p| p > 0.0))
}

/// The saved App Icon, read before the window is made.
#[cfg(not(any(windows, target_os = "macos")))]
pub fn saved_app_icon(dir: Option<&Path>) -> crate::ui::app_icon::AppIcon {
    #[derive(Default, serde::Deserialize)]
    #[serde(default)]
    struct Saved {
        app_icon: crate::ui::app_icon::AppIcon,
    }
    dir.and_then(|d| std::fs::read_to_string(d.join("prefs.json")).ok())
        .and_then(|s| serde_json::from_str::<Saved>(&s).ok())
        .map(|s| s.app_icon)
        .unwrap_or_default()
}

pub fn save_prefs(dir: Option<&Path>, prefs: &LocalPrefs) {
    let Some(d) = dir else { return };
    let Ok(now) = serde_json::to_value(prefs) else { return };
    let f = d.join("prefs.json");
    let Ok(mut seen) = PREFS_SEEN.lock() else { return };
    let on_disk = std::fs::read_to_string(&f).ok().and_then(|s| serde_json::from_str(&s).ok());
    let merged = merge_changed(on_disk, seen.as_ref(), &now);
    let _ = std::fs::create_dir_all(d);
    if let Ok(s) = serde_json::to_string_pretty(&merged) {
        // Written whole then renamed, so a crash never leaves half a file.
        let tmp = f.with_extension("json.tmp");
        if std::fs::write(&tmp, s).is_ok() && std::fs::rename(&tmp, &f).is_ok() {
            *seen = Some(now);
        }
    }
}

/// `on_disk` with the fields of `now` that differ from `seen` (all of `now`
/// when there's no file or nothing was seen yet).
fn merge_changed(on_disk: Option<serde_json::Value>, seen: Option<&serde_json::Value>, now: &serde_json::Value) -> serde_json::Value {
    let (Some(serde_json::Value::Object(mut disk)), Some(serde_json::Value::Object(seen)), serde_json::Value::Object(now)) = (on_disk, seen, now)
    else {
        return now.clone();
    };
    for (key, value) in now {
        if seen.get(key) != Some(value) || !disk.contains_key(key) {
            disk.insert(key.clone(), value.clone());
        }
    }
    serde_json::Value::Object(disk)
}

/// Where you were, kept across restarts: the open server and channel, each
/// server's last channel and how far its channel list was scrolled, and the
/// categories you folded (`nav.json` beside `prefs.json`). Chat scroll
/// positions are kept only while RustCord runs.
/// A pinned chat tab shown in the title bar next to the back/forward arrows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ChatTab {
    pub channel: Id,
    pub guild: Option<Id>,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct NavState {
    /// The open server (None = Home), and channel.
    pub guild: Option<Id>,
    pub channel: Option<Id>,
    /// (server or None for Home, its last channel).
    pub last_channel: Vec<(Option<Id>, Id)>,
    /// Categories folded / unfolded here (see `RustCord::collapsed`).
    pub collapsed: Vec<Id>,
    /// Voice channels with "Hide Names" on (see `RustCord::voice_names_hidden`).
    pub voice_names_hidden: Vec<Id>,
    /// Channels whose threads are folded away (see `RustCord::threads_hidden`).
    pub threads_hidden: Vec<Id>,
    /// Servers with "Hide Voice Channels" at the end of the list, not "Show
    /// All" (see `RustCord::voice_all_shown`).
    pub voice_all_shown: Vec<Id>,
    /// (server or None for Home, its channel list's scroll offset in points).
    pub channel_scroll: Vec<(Option<Id>, f32)>,
    /// The quick switcher's "Previous Channels", newest first.
    pub channel_history: Vec<Id>,
    /// Searches made, per server (or DM), newest first (Discord web keeps
    /// them in its local storage).
    pub search_history: Vec<(Id, Vec<String>)>,
    /// What was typed in each channel's message box and not sent (Discord
    /// web's DraftStore, kept per account across restarts too).
    pub drafts: Vec<(Id, String)>,
    /// Chat tabs pinned to the title bar next to back/forward arrows.
    pub chat_tabs: Vec<ChatTab>,
}

/// The file an account's place is kept in: `nav.json` in its config folder,
/// or RUSTCORD_DEV_NAV's file (test windows, so they never touch yours).
pub fn nav_file(account: Option<Id>) -> Option<PathBuf> {
    crate::diagnostics::dev_var_os("RUSTCORD_DEV_NAV").map(PathBuf::from).or_else(|| crate::accounts::config_folder(account?).map(|d| d.join("nav.json")))
}

/// None when there's no saved place yet (first run).
pub fn load_nav(file: Option<&Path>) -> Option<NavState> {
    file.and_then(|f| std::fs::read_to_string(f).ok()).and_then(|s| serde_json::from_str(&s).ok())
}

pub fn save_nav(file: Option<&Path>, nav: &NavState) {
    if let Some(f) = file {
        write_json(f, nav);
    }
}

/// Write a small JSON file whole, then rename it into place, so a crash
/// never leaves half a file.
pub fn write_json<T: serde::Serialize>(file: &Path, value: &T) {
    if let Some(d) = file.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let Ok(s) = serde_json::to_string(value) {
        let tmp = file.with_extension("json.tmp");
        if std::fs::write(&tmp, s).is_ok() {
            let _ = std::fs::rename(&tmp, file);
        }
    }
}

pub fn apply_zoom(ctx: &egui::Context, zoom: f32) {
    // Dev aid: RUSTCORD_DEV_ZOOM=1 shows this window at that zoom whatever the
    // saved one (pixel comparisons with Discord; nothing is written).
    let zoom = crate::diagnostics::dev_var("RUSTCORD_DEV_ZOOM").ok().and_then(|z| z.parse().ok()).unwrap_or(zoom);
    if (ctx.zoom_factor() - zoom).abs() > 0.001 {
        ctx.set_zoom_factor(zoom);
    }
}

/// The zoom keys are RustCord's alone (`ui::shortcuts`), which keeps each
/// zoom in prefs.json. egui's own keyboard zoom also took the ones RustCord
/// leaves alone, with Alt held (AltGr, Ctrl + Alt): that zoom showed, also
/// in Settings, and was gone at the next start.
pub fn own_zoom_keys(ctx: &egui::Context) {
    ctx.options_mut(|o| o.zoom_with_keyboard = false);
}

pub fn apply_prefs(prefs: &LocalPrefs) {
    use std::sync::atomic::Ordering::Relaxed;
    crate::ui::person_look::apply(&prefs.looks);
    let reduced = if prefs.reduced_motion_sync { !crate::tray::system_animations() } else { prefs.reduced_motion };
    let high_performance = prefs.high_performance || crate::battery::saving();
    crate::ui::HIGH_PERFORMANCE.store(high_performance, Relaxed);
    crate::ui::REDUCED_MOTION.store(reduced || high_performance, Relaxed);
    crate::ui::motion::ENABLED.store(prefs.open_animations && !high_performance, Relaxed);
    crate::ui::CHAT_TEXT.store(prefs.chat_font_size.clamp(12.0, 24.0).to_bits(), Relaxed);
    crate::ui::GROUP_SPACING.store(prefs.group_spacing.clamp(0.0, 24.0).to_bits(), Relaxed);
    eframe::egui::epaint::tessellator::CORNERS.store(prefs.corners.min(200), Relaxed);
    crate::ui::UNDERLINE_LINKS.store(prefs.underline_links, Relaxed);
    crate::ui::SWITCH_ICONS.store(prefs.switch_icons, Relaxed);
    crate::ui::ROLE_COLORS.store(prefs.role_colors, Relaxed);
    crate::ui::NAME_STYLES.store(prefs.name_styles, Relaxed);
    discord::reqlog::set_enabled(prefs.experiments.request_log);
    voice::set_macos_cameras(prefs.experiments.macos_cameras);
    crate::ui::COMPACT.store(prefs.compact_chat, Relaxed);
    crate::ui::DENSITY.store(prefs.ui_density.min(2), Relaxed);
    crate::ui::COMPACT_AVATARS.store(prefs.compact_avatars, Relaxed);
    crate::ui::PROFILE_THEMES.store(prefs.profile_themes, Relaxed);
    {
        use crate::ui::Worn;
        Worn::Banner.show(prefs.show_banners);
        Worn::Decoration.show(prefs.show_decorations);
        Worn::Nameplate.show(prefs.show_nameplates);
        Worn::Effect.show(prefs.show_effects);
        Worn::Frame.show(prefs.show_frames);
    }
    crate::ui::profile_theme::SYNCED.store(prefs.profile_theme_sync, Relaxed);
    crate::ui::CUSTOM_SATURATION.store(if prefs.saturation_custom { prefs.saturation.clamp(0.0, 1.0) } else { 1.0 }.to_bits(), Relaxed);
    crate::ui::HIDE_INVITES.store(prefs.streaming_hides(|p| p.streamer_hide_invites), Relaxed);
    crate::streamer::set_hides_personal(prefs.streaming_hides(|p| p.streamer_hide_personal));
    crate::ui::IMAGE_ALT.store(prefs.image_descriptions, Relaxed);
    crate::ui::LEGACY_INPUT.store(prefs.legacy_chat_input, Relaxed);
    crate::diagnostics::set_debug(prefs.debug_logging);
    crate::dates::set_clock(prefs.clock());
    crate::spellcheck::ENABLED.store(prefs.spellcheck, Relaxed);
    crate::ui::ANIMATE_EMOJI.store(prefs.animate_emoji && !high_performance, Relaxed);
    crate::ui::GIF_AUTO_PLAY.store(prefs.gif_auto_play, Relaxed);
    crate::ui::STICKER_ANIM.store(sticker_animation(prefs.animate_stickers, high_performance), Relaxed);
    crate::ui::speaking_ring::set(prefs.speaking_shape, prefs.speaking_color, prefs.speaking_thickness);
}

/// Discord's "Play sticker animations" (0 always, 1 on hover, 2 never) as
/// RustCord follows it: High Performance Mode plays them on hover at most.
pub fn sticker_animation(setting: u8, high_performance: bool) -> u8 {
    setting.min(2).max(u8::from(high_performance))
}

/// Server folders left open last time (Discord remembers them too).
pub fn load_open_folders(dir: Option<&Path>) -> std::collections::HashSet<u64> {
    dir.and_then(|d| std::fs::read_to_string(d.join("open-folders.json")).ok())
        .and_then(|s| serde_json::from_str::<Vec<u64>>(&s).ok())
        .map(|v| v.into_iter().collect())
        .unwrap_or_default()
}

pub fn save_open_folders(dir: Option<&Path>, open: &std::collections::HashSet<u64>) {
    let Some(d) = dir else { return };
    let mut v: Vec<u64> = open.iter().copied().collect();
    v.sort_unstable();
    let _ = std::fs::create_dir_all(d);
    if let Ok(s) = serde_json::to_string(&v) {
        let _ = std::fs::write(d.join("open-folders.json"), s);
    }
}

fn is_image_name(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    [".png", ".jpg", ".jpeg", ".gif", ".webp", ".bmp"].iter().any(|e| n.ends_with(e))
}

/// Your status as it was before changes still on their way to Discord.
pub struct StatusUndo {
    status: String,
    chosen: String,
    custom: Option<discord::settings_proto::CustomStatus>,
    /// Changes sent and not answered yet.
    on_way: u32,
}

impl RustCord {
    fn frame(&self) -> u64 {
        self.ctx.cumulative_pass_nr()
    }

    // ---- emoji ------------------------------------------------------------

    /// Remember an emoji as recently used (Unicode emoji only).
    pub fn use_emoji(&mut self, emoji: &str) {
        self.frequent.retain(|e| e != emoji);
        self.frequent.insert(0, emoji.to_string());
        self.frequent.truncate(24);
        if let Some(path) = frequent_path(self.config_dir.as_deref()) {
            if let Ok(json) = serde_json::to_string(&self.frequent) {
                let _ = std::fs::write(path, json);
            }
        }
    }

    /// The emoji rules for `channel` (see [`EmojiRules`]).
    pub fn emoji_rules(&self, channel: Option<Id>) -> EmojiRules {
        let ch = channel.and_then(|c| self.store.channels.get(&c));
        let here = ch.and_then(|c| c.guild_id);
        let external = match ch.filter(|c| c.guild_id.is_some()) {
            Some(c) => self.store.channel_perms(c).map_or(true, |p| p & discord::model::permissions::USE_EXTERNAL_EMOJIS != 0),
            None => true,
        };
        EmojiRules { here, nitro: self.has_nitro(), external, fake: false }
    }

    /// [`Self::emoji_rules`] for what goes into a message, where FakeNitro's
    /// emoji bypass (when it's on) lets every server emoji be picked.
    pub fn message_emoji_rules(&self, channel: Option<Id>) -> EmojiRules {
        let fake = self.fake_nitro().is_some_and(|o| o.emoji_bypass);
        EmojiRules { fake, ..self.emoji_rules(channel) }
    }

    /// FakeNitro's settings, while it's on.
    pub fn fake_nitro(&self) -> Option<rencord::plugins::fake_nitro::Options> {
        self.rencord.enabled(rencord::plugins::fake_nitro::ID).map(|p| rencord::plugins::fake_nitro::Options::new(&p.settings))
    }

    /// MicSoundboard's settings, while it's on.
    pub fn mic_soundboard(&self) -> Option<rencord::plugins::mic_soundboard::Options> {
        self.rencord.enabled(rencord::plugins::mic_soundboard::ID).map(|p| rencord::plugins::mic_soundboard::Options::new(&p.settings))
    }

    /// Whether the server emoji `id` can be used in `channel`. An emoji not
    /// found in any server you're in can't be.
    pub fn custom_emoji_access(&self, id: Id, channel: Option<Id>) -> EmojiAccess {
        let rules = self.emoji_rules(channel);
        self.store
            .guilds
            .iter()
            .find_map(|(gid, g)| g.guild.emojis.iter().find(|e| e.id == Some(id)).map(|e| rules.access(*gid, e.animated, e.managed)))
            .unwrap_or(EmojiAccess::Locked)
    }

    pub fn open_emoji_picker(&mut self, target: PickerTarget, pos: Pos2) {
        self.emoji_picker = Some(EmojiPicker {
            target,
            pos,
            search: String::new(),
            opened_frame: self.frame(),
            burst: false,
        });
    }

    /// Apply a pick: react, or insert into the composer.
    pub fn pick_emoji(&mut self, picked: PickedEmoji, keep_open: bool) {
        let Some(picker) = self.emoji_picker.as_ref() else { return };
        let burst = picker.burst;
        // (The pickers don't offer these; a Nitro-locked emoji would reach
        // Discord as plain ":name:" text. With FakeNitro a message's go out
        // as links: see `fake_nitro_emojis`. A forum's settings check theirs
        // below: the server's own, which need no Nitro there.)
        if let PickedEmoji::Custom { id, .. } = &picked {
            let faked = matches!(picker.target, PickerTarget::Insert { .. } | PickerTarget::ForwardNote { .. }) && self.message_emoji_rules(None).fake;
            let settings = matches!(picker.target, PickerTarget::Settings { .. });
            if !faked && !settings && self.custom_emoji_access(*id, picker.target.channel(self.compose.poll.as_ref())) != EmojiAccess::Usable {
                return;
            }
        }
        match (&picker.target, &picked) {
            (PickerTarget::React { channel, msg }, PickedEmoji::Unicode(e)) => {
                let (c, m) = (*channel, *msg);
                self.add_reaction(c, m, ReactionEmoji::unicode(e), crate::backend::react_from::PICKER, burst);
            }
            (PickerTarget::React { channel, msg }, PickedEmoji::Custom { id, name, animated }) => {
                let (c, m) = (*channel, *msg);
                self.add_reaction(c, m, ReactionEmoji { id: Some(*id), name: Some(name.clone()), animated: *animated }, crate::backend::react_from::PICKER, burst);
            }
            (PickerTarget::StatusReact { user, source, status }, _) => {
                let (user, source, status) = (*user, *source, status.clone());
                let emoji = match &picked {
                    PickedEmoji::Unicode(e) => e.clone(),
                    PickedEmoji::Custom { id, name, animated } => format!("<{}:{name}:{id}>", if *animated { "a" } else { "" }),
                };
                self.emoji_picker = None;
                self.status_interaction(user, source, &status, false, &emoji);
                return;
            }
            (PickerTarget::Settings { channel, slot }, _) => {
                // Discord offers a server's own emoji here, and Unicode ones
                // (an own one that stopped being available isn't one).
                if slot.unicode_only() && matches!(picked, PickedEmoji::Custom { .. }) {
                    return;
                }
                if let PickedEmoji::Custom { id, .. } = &picked {
                    let guild = self.store.channels.get(channel).and_then(|c| c.guild_id);
                    let own = guild
                        .and_then(|g| self.store.guilds.get(&g))
                        .is_some_and(|g| g.guild.emojis.iter().any(|e| e.id == Some(*id) && e.available != Some(false)));
                    if !own {
                        self.toast(crate::i18n::tr("Only this server's emoji can be used here."), true);
                        return;
                    }
                }
                let slot = *slot;
                self.ctx.data_mut(|d| d.insert_temp(EmojiSlot::pick_id(), (slot, picked.clone())));
                self.emoji_picker = None;
                return;
            }
            (PickerTarget::PollAnswer(i), _) => {
                let i = *i;
                if let Some(a) = self.compose.poll.as_mut().and_then(|p| p.answers.get_mut(i)) {
                    a.1 = Some(picked.clone());
                }
                self.emoji_picker = None;
                return;
            }
            (PickerTarget::CustomStatus, _) => {
                if let Some(new) = self.custom_status_dialog.as_mut() {
                    (new.emoji_id, new.emoji_name) = match &picked {
                        PickedEmoji::Unicode(e) => (None, Some(e.clone())),
                        PickedEmoji::Custom { id, name, .. } => (Some(*id), Some(name.clone())),
                    };
                }
            }
            (PickerTarget::ProfileBio, _) => {
                let text = match &picked {
                    PickedEmoji::Unicode(e) => e.clone(),
                    PickedEmoji::Custom { id, name, animated } => format!("<{}:{name}:{id}>", if *animated { "a" } else { "" }),
                };
                let (ctx, id) = (self.ctx.clone(), crate::ui::profile_editor::bio_id());
                let limit = self.bio_limit();
                let mut st = egui::TextEdit::load_state(&ctx, id).unwrap_or_default();
                let bio = &mut self.profile_editor.draft.bio;
                let len = bio.chars().count();
                if len + text.chars().count() <= limit {
                    let at = st.cursor.char_range().map_or(len, |r| r.primary.index.min(len));
                    let byte = bio.char_indices().nth(at).map_or(bio.len(), |(b, _)| b);
                    bio.insert_str(byte, &text);
                    st.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(at + text.chars().count()))));
                    st.store(&ctx, id);
                }
            }
            (PickerTarget::NewChannelName, PickedEmoji::Unicode(e)) => {
                let ctx = self.ctx.clone();
                if let Some(ServerDialog::CreateChannel(new)) = self.server_dialog.as_mut() {
                    crate::ui::insert_at_caret(&ctx, crate::ui::new_channel_name_id(), &mut new.name, e, 100);
                    ctx.memory_mut(|m| m.request_focus(crate::ui::new_channel_name_id()));
                }
            }
            (PickerTarget::NewChannelName, PickedEmoji::Custom { .. }) => return,
            (PickerTarget::ForwardNote { .. }, _) => {
                let text = match &picked {
                    PickedEmoji::Unicode(e) => e.clone(),
                    PickedEmoji::Custom { id, name, animated } => format!("<{}:{name}:{id}>", if *animated { "a" } else { "" }),
                };
                let ctx = self.ctx.clone();
                if let Some(f) = self.forward.as_mut() {
                    crate::ui::insert_at_caret(&ctx, forward_note_id(), &mut f.note, &text, 2000);
                    ctx.memory_mut(|m| m.request_focus(forward_note_id()));
                }
            }
            (PickerTarget::Insert { channel }, _) => {
                // The composer draws <:name:id> tokens as the emoji image, like Discord.
                let text = match &picked {
                    PickedEmoji::Unicode(e) => e.clone(),
                    PickedEmoji::Custom { id, name, animated } => format!("<{}:{name}:{id}>", if *animated { "a" } else { "" }),
                };
                // While a command is filled in: into the pill the caret is in
                // (or after the pills).
                if let Some(d) = self.compose.command.as_mut().filter(|d| d.channel == *channel) {
                    match d.at.and_then(|i| d.options.get_mut(i)) {
                        Some(opt) => {
                            opt.text.push_str(&text);
                            opt.pick = None;
                        }
                        None => d.tail.push_str(&text),
                    }
                    d.focus = Some(d.at);
                } else {
                    // At the message box's caret, which moves past it, as in Discord
                    // (at the end when the box has no caret yet).
                    let (ctx, id) = (self.ctx.clone(), egui::Id::new(("composer", channel.0)));
                    let mut st = egui::TextEdit::load_state(&ctx, id).unwrap_or_default();
                    let draft = self.drafts.entry(*channel).or_default();
                    let len = draft.chars().count();
                    let at = st.cursor.char_range().map_or(len, |r| r.primary.index.min(len));
                    let byte = draft.char_indices().nth(at).map_or(draft.len(), |(b, _)| b);
                    draft.insert_str(byte, &text);
                    st.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(at + text.chars().count()))));
                    st.store(&ctx, id);
                }
            }
        }
        if let PickedEmoji::Unicode(e) = &picked {
            self.use_emoji(e);
        }
        if !keep_open || matches!(self.emoji_picker.as_ref().map(|p| &p.target), Some(PickerTarget::CustomStatus)) {
            self.emoji_picker = None;
        }
    }

    /// Add your reaction (never removes; the picker and menu always add).
    /// Not in a server you only preview (they're hidden there, as in Discord).
    /// `burst`: as a Super Reaction (Nitro's; without, Discord's upsell).
    pub fn add_reaction(&mut self, channel: Id, msg: Id, emoji: ReactionEmoji, location: &'static str, burst: bool) {
        if self.join_first(channel, crate::ui::discover::JoinAsk::React) {
            return;
        }
        if burst && !self.has_nitro() {
            crate::ui::super_reactions::open_upsell(&self.ctx);
            return;
        }
        let emoji = crate::app::as_discord_spells(emoji);
        let (already, other) = self.my_reactions_with(channel, msg, &emoji, burst);
        if other {
            crate::ui::super_reactions::open_both_kinds_refused(&self.ctx);
        } else if !already {
            self.track_reaction(&emoji);
            // Shown at once; taken back if Discord refuses (ReactFailed).
            self.show_my_reaction(channel, msg, &emoji, true, burst);
            self.send_in(channel, Command::React { channel, msg, emoji, add: true, burst, location });
        }
    }

    /// Whether you reacted to the message with `emoji` (a Super Reaction
    /// when `burst`), and whether with the other kind.
    pub fn my_reactions_with(&self, channel: Id, msg: Id, emoji: &ReactionEmoji, burst: bool) -> (bool, bool) {
        let r = self.any_copy(channel, msg).and_then(|m| m.reactions.iter().find(|r| r.emoji.same(emoji)));
        r.map_or((false, false), |r| if burst { (r.me_burst, r.me) } else { (r.me, r.me_burst) })
    }

    /// What goes to Discord for what was `typed`: emoticons (unless you
    /// switched that off) and `:name:`s as emoji, "@name"s as mentions.
    pub fn outgoing_text(&self, typed: &str, channel: Id) -> String {
        // ("@silent" is for Discord, not someone of that name.)
        if let Some(said) = discord::model::silent_text(typed) {
            return format!("@silent {}", self.outgoing_text(said, channel));
        }
        // (Discord's TextAndImagesSettings.convert_emoticons.)
        let typed = if self.account_proto.bool(&[6, 21]).unwrap_or(true) { crate::emoji::emoticons(typed) } else { typed.into() };
        self.resolve_mentions(&self.expand_shortcodes(&typed, channel), channel)
    }

    /// Turn `:name:` into `<:name:id>` (server emoji you may use in
    /// `channel`, its server first) or the Unicode emoji (`:smile:` → 😄),
    /// like Discord does when you send. A Nitro-locked emoji stays `:name:`
    /// text. Text inside `code` is left alone.
    pub fn expand_shortcodes(&self, text: &str, channel: Id) -> String {
        let rules = self.message_emoji_rules(Some(channel));
        let mut guilds = self.store.guild_order.clone();
        if let Some(g) = rules.here {
            guilds.retain(|x| *x != g);
            guilds.insert(0, g);
        }
        let lookup = |name: &str| -> Option<String> {
            for g in &guilds {
                let found = self.store.guilds.get(g).and_then(|gs| {
                    gs.guild.emojis.iter().find(|e| {
                        e.name.as_deref() == Some(name)
                            && e.id.is_some()
                            && (e.available != Some(false) || rules.fake)
                            && rules.access(*g, e.animated, e.managed) == EmojiAccess::Usable
                    })
                });
                if let Some(e) = found {
                    return Some(format!("<{}:{}:{}>", if e.animated { "a" } else { "" }, name, e.id.unwrap_or_default()));
                }
            }
            crate::emoji::by_any_name(name)
                .map(str::to_string)
                .or_else(|| crate::emoji::from_shortcode(name))
                .map(|e| crate::emoji::in_chosen_tone(&e).into_owned())
        };
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(i) = rest.find([':', '`', '<']) {
            out.push_str(&rest[..i]);
            let c = rest.as_bytes()[i];
            rest = &rest[i..];
            if c == b'`' {
                // (Backticks that open no code are text like any other.)
                let len = crate::markdown::code_len(rest).unwrap_or_else(|| rest.len() - rest.trim_start_matches('`').len());
                out.push_str(&rest[..len]);
                rest = &rest[len..];
                continue;
            }
            if c == b'<' {
                // Skip existing <...> tokens untouched.
                match rest.find('>') {
                    Some(end) if end < 120 => {
                        out.push_str(&rest[..=end]);
                        rest = &rest[end + 1..];
                    }
                    _ => {
                        out.push('<');
                        rest = &rest[1..];
                    }
                }
                continue;
            }
            // ':' — try to read ":name:"
            let after = &rest[1..];
            let len = after.find(':').filter(|&l| (2..=32).contains(&l));
            match len {
                Some(l) if after[..l].chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-') => {
                    match lookup(&after[..l]) {
                        Some(rep) => {
                            out.push_str(&rep);
                            rest = &after[l + 1..];
                        }
                        None => {
                            out.push(':');
                            rest = after;
                        }
                    }
                }
                _ => {
                    out.push(':');
                    rest = after;
                }
            }
        }
        out.push_str(rest);
        out
    }

    // ---- uploads ----------------------------------------------------------

    /// A file for the next message. How big it may be is Discord's call
    /// (Nitro, server boosts, rollouts): it says so when the message is sent.
    pub fn add_upload(&mut self, channel: Id, name: String, data: discord::model::UploadData, size: u64) {
        // Like Discord: no files where you can't attach them (the message
        // would be refused with "Missing Permissions" once sent).
        if !self.may_attach(channel) {
            self.toast(crate::i18n::tr("You don't have permission to attach files"), true);
            return;
        }
        let list = self.uploads.entry(channel).or_default();
        if list.len() >= MAX_UPLOADS {
            self.toast(crate::i18n::tr("You can upload up to 10 files at once."), true);
            return;
        }
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        list.push(PendingUpload {
            uri: format!("bytes://upload/{n}/{name}"),
            is_image: is_image_name(&name),
            spoiler: name.starts_with("SPOILER_"),
            name: name.trim_start_matches("SPOILER_").to_owned(),
            description: String::new(),
            anonymise: None,
            data,
            size,
        });
    }

    /// Files may be attached in `channel`: always in DMs, in a server with
    /// Attach Files.
    pub fn may_attach(&self, channel: Id) -> bool {
        let perms = self.store.channels.get(&channel).and_then(|c| self.store.channel_perms(c));
        perms.is_none_or(|p| p & discord::model::permissions::ATTACH_FILES != 0)
    }

    /// Bytes already in memory (a pasted picture).
    pub fn add_upload_bytes(&mut self, channel: Id, name: String, bytes: Vec<u8>) {
        let size = bytes.len() as u64;
        self.add_upload(channel, name, discord::model::UploadData::Memory(bytes.into()), size);
    }

    /// Files or a picture pasted into the message box: uploads, like Discord.
    pub fn add_clip(&mut self, channel: Id, clip: crate::clipboard::Clip) {
        match clip {
            crate::clipboard::Clip::Files(paths) => self.add_upload_paths(channel, paths),
            crate::clipboard::Clip::Image(png) => self.add_upload_bytes(channel, "image.png".into(), png),
            crate::clipboard::Clip::Text(_) => {}
        }
    }

    pub fn add_upload_paths(&mut self, channel: Id, paths: Vec<PathBuf>) {
        for path in paths {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
            // Pictures are read for their preview; anything else is read
            // while it's sent.
            let read = if is_image_name(&name) {
                std::fs::read(&path).map(|b| (b.len() as u64, discord::model::UploadData::Memory(b.into())))
            } else {
                std::fs::metadata(&path).map(|m| (m.len(), discord::model::UploadData::Disk(path.clone())))
            };
            match read {
                Ok((size, data)) => self.add_upload(channel, name, data, size),
                Err(e) => self.toast(crate::i18n::trf("Couldn't read {name}: {e}", &[("name", &name), ("e", &e)]), true),
            }
        }
    }

    /// Native file dialog (the composer's "+" button).
    pub fn pick_files(&mut self, channel: Id) {
        if let Some(paths) = crate::file_dialog::new().set_title(crate::i18n::tr("Upload a file")).pick_files() {
            self.add_upload_paths(channel, paths);
        }
    }

    /// Every file waiting in `channel` goes (a new forum post made or given up).
    pub fn drop_uploads(&mut self, channel: Id) {
        for u in self.uploads.remove(&channel).into_iter().flatten() {
            self.ctx.forget_image(&u.uri);
        }
    }

    pub fn remove_upload(&mut self, channel: Id, index: usize) {
        if let Some(list) = self.uploads.get_mut(&channel) {
            if index < list.len() {
                let u = list.remove(index);
                self.ctx.forget_image(&u.uri);
            }
        }
    }

    // ---- audio ------------------------------------------------------------

    /// The volume the next media player opens with into prefs (written to
    /// disk when `save`: a slider let go, a mute clicked).
    pub fn remember_media_volume(&mut self, save: bool) {
        let v = self.audio.remembered;
        self.prefs.media_volume = v.level;
        self.prefs.media_muted = v.muted;
        if save {
            self.save_prefs();
        }
    }

    pub fn audio_toggle(&mut self, url: &str) {
        match self.audio.toggle(url) {
            Ok(Some(download)) => self.backend.send(Command::FetchBytes(download)),
            Ok(None) => {}
            Err(e) => self.toast(e, true),
        }
    }

    // ---- message actions --------------------------------------------------

    pub fn start_forward(&mut self, channel: Id, msg: Id) {
        self.forward = Some(ForwardState { share: None, channel, msg, only: None, search: String::new(), note: String::new(), target: None });
    }

    /// The media viewer's Forward: one picture of a message (Discord's
    /// `forward_only.attachment_ids`).
    pub fn start_forward_attachment(&mut self, channel: Id, msg: Id, attachment: Id) {
        self.forward = Some(ForwardState { share: None, channel, msg, only: Some(attachment), search: String::new(), note: String::new(), target: None });
    }

    /// "Share Profile": pick where their profile link goes.
    pub fn start_share(&mut self, link: String) {
        self.forward = Some(ForwardState { share: Some(link), channel: Id(0), msg: Id(0), only: None, search: String::new(), note: String::new(), target: None });
    }

    pub fn send_forward(&mut self) {
        let Some(f) = self.forward.take() else { return };
        let Some(target) = f.target else { return };
        let guild_id = self.store.channels.get(&f.channel).and_then(|c| c.guild_id);
        let nonce = || crate::app::new_nonce().to_string();
        let message = match &f.share {
            Some(text) => OutgoingMessage { channel_id: target, content: text.clone(), nonce: nonce(), ..Default::default() },
            None => OutgoingMessage {
                channel_id: target,
                nonce: nonce(),
                message_reference: Some(MessageReference { kind: 1, message_id: f.msg, channel_id: f.channel, guild_id, forward_only: f.only.map(|a| ForwardOnly { attachment_ids: vec![a] }) }),
                ..Default::default()
            },
        };
        self.backend.send(Command::Send(message));
        if !f.note.trim().is_empty() {
            let (text, flags) = discord::model::message_text(f.note.trim());
            let mut note = OutgoingMessage { channel_id: target, content: text.to_string(), flags, nonce: nonce(), location: Some("forwarding"), ..Default::default() };
            if self.rencord.before_send(&mut note) {
                self.backend.send(Command::Send(note));
            }
        }
        self.toast_success(crate::i18n::tr("Message forwarded!"));
        self.notify_plugin_failure();
    }

    pub fn destination_name(&self, channel: Id) -> String {
        match self.store.channels.get(&channel) {
            Some(c) if c.guild_id.is_some() => format!("#{}", crate::store::Store::channel_label(c)),
            Some(c) => self.store.label(c),
            None => crate::i18n::tr("channel").into(),
        }
    }

    /// Whether `channel`'s messages offer "Add Reaction" and the quick
    /// reactions (see [`crate::store::Store::can_add_reactions`]).
    pub fn can_add_reactions(&self, channel: Id) -> bool {
        self.store.channels.get(&channel).is_none_or(|c| self.store.can_add_reactions(c))
    }

    /// Whether you may pin and unpin in `channel`: always in DMs and group
    /// DMs; in a server with Manage Messages or Discord's newer Pin Messages
    /// (the channel's overwrites applied when RustCord knows them).
    pub fn can_pin(&self, channel: Id) -> bool {
        const MANAGE_MESSAGES: u64 = 1 << 13;
        const PIN_MESSAGES: u64 = 1 << 51;
        self.store.channels.get(&channel).is_some_and(|c| c.guild_id.is_none()) || self.store.allowed_in(channel, MANAGE_MESSAGES | PIN_MESSAGES)
    }

    /// Pin (or unpin) `message` once you've confirmed it, like Discord — or
    /// at once with Shift held.
    pub fn ask_pin(&mut self, message: discord::model::Message, pin: bool) {
        if self.ctx.input(|i| i.modifiers.shift) {
            self.set_pinned(message.channel_id, message.id, pin);
        } else {
            self.pin_confirm = Some(PinConfirm { message, pin, delete: false });
        }
    }

    /// Delete `message` once you've confirmed it, like Discord — or at once
    /// with Shift held (or when it never reached Discord).
    pub fn ask_delete(&mut self, message: discord::model::Message) {
        if self.ctx.input(|i| i.modifiers.shift) || message.meta.failed || message.meta.pending {
            self.delete_message(message.channel_id, message.id);
        } else {
            self.pin_confirm = Some(PinConfirm { message, pin: false, delete: true });
        }
    }

    /// Pin / unpin now. Shown at once (undone by `Event::PinFailed`); no
    /// toast, as on Discord.
    pub fn set_pinned(&mut self, channel: Id, msg: Id, pinned: bool) {
        if let Some(m) = self.store.message_mut(channel, msg) {
            m.pinned = pinned;
        }
        // The open popout drops an unpinned message right away; a new pin
        // arrives with the reload CHANNEL_PINS_UPDATE triggers.
        if let (false, Some((c, _, Some(Ok(list))))) = (pinned, self.pins.as_mut()) {
            if *c == channel {
                list.retain(|m| m.id != msg);
            }
        }
        self.send_in(channel, Command::Pin { channel, msg, pinned });
    }

    pub fn mark_unread(&mut self, channel: Id, msg: Id) {
        self.unread_marker.insert(channel, msg);
        self.store.mark_unread_from(channel, msg);
        // Discord's "Mark Unread" acks the message *before* the chosen one
        // (one it knows: not a note of RustCord's own, nor an unsent one).
        let previous = self
            .store
            .messages
            .get(&channel)
            .and_then(|cm| cm.list.iter().rev().find(|m| m.id < msg && m.in_history()).map(|m| m.id))
            .unwrap_or(Id(msg.0.saturating_sub(1)));
        self.backend.send(Command::AckManual { channel, msg: previous, mentions: 0 });
    }

    // ---- status -------------------------------------------------------------

    /// Set your status ("online" | "idle" | "dnd" | "invisible") and custom
    /// status: shown at once, put back if Discord refuses.
    pub fn set_status(&mut self, status: &str, custom: Option<discord::settings_proto::CustomStatus>) {
        let undo = self.status_undo.get_or_insert_with(|| StatusUndo {
            status: self.store.my_status.clone(),
            chosen: self.store.chosen_status.clone(),
            custom: self.store.my_custom.clone(),
            on_way: 0,
        });
        undo.on_way += 1;
        self.store.my_status = status.to_string();
        self.store.chosen_status = status.to_string();
        self.store.my_custom = custom.clone();
        let emoji = self.status_emoji(custom.as_ref());
        let current = Some(self.account_proto.clone()).filter(|p| !p.is_empty());
        self.backend.send(Command::SetStatus { status: status.to_string(), custom, emoji, current });
    }

    /// Discord's answer to a status change: on a refusal, and with no other
    /// change still on its way, your status goes back to what it was.
    pub(crate) fn status_saved(&mut self, error: Option<String>) {
        let last = self.status_undo.as_mut().is_some_and(|u| {
            u.on_way = u.on_way.saturating_sub(1);
            u.on_way == 0
        });
        let before = if last { self.status_undo.take() } else { None };
        let Some(e) = error else { return };
        self.toast(crate::i18n::trf("Couldn't save your status: {e}", &[("e", &e)]), true);
        if let Some(b) = before {
            self.store.my_status = b.status.clone();
            self.store.chosen_status = b.chosen;
            self.store.my_custom = b.custom.clone();
            let emoji = self.status_emoji(b.custom.as_ref());
            self.backend.send(Command::PresenceSettings(crate::presence::Settings { status: b.status, custom: b.custom, emoji, afk_timeout: None }));
        }
    }

    /// A custom status's emoji as your presence carries it (looked up in your servers).
    pub fn status_emoji(&self, custom: Option<&discord::settings_proto::CustomStatus>) -> serde_json::Value {
        let Some(cs) = custom else { return serde_json::Value::Null };
        crate::presence::status_emoji(cs, |id| self.store.guilds.values().flat_map(|g| &g.guild.emojis).find(|e| e.id == Some(id)).cloned())
    }

    /// Resting the pointer on a channel / DM for a moment starts loading its
    /// messages, so they're usually there by the time you click.
    pub fn hover_prefetch(&mut self, channel: Id) {
        let is_text = self.store.channels.get(&channel).is_some_and(|c| discord::model::channel_kind::is_text(c.kind));
        if !is_text {
            return;
        }
        match self.hover_prefetch {
            Some((c, since)) if c == channel => {
                if since.elapsed() >= std::time::Duration::from_millis(150) {
                    self.ensure_loaded(channel);
                } else {
                    self.ctx.request_repaint_after(std::time::Duration::from_millis(160));
                }
            }
            _ => {
                self.hover_prefetch = Some((channel, std::time::Instant::now()));
                self.ctx.request_repaint_after(std::time::Duration::from_millis(160));
            }
        }
    }

    /// Accept or ignore a message request (shown at once; Discord confirms).
    pub fn answer_request(&mut self, channel: Id, accept: bool) {
        self.backend.send(Command::AnswerRequest { channel, accept });
        if accept {
            if let Some(c) = self.store.channels.get_mut(&channel) {
                c.is_message_request = false;
            }
            self.requests_open = false;
            self.select_channel(Some(channel));
        } else {
            self.store.channels.remove(&channel);
            if self.current_channel == Some(channel) {
                self.current_channel = None;
                self.friends_open = true;
                self.requests_open = true;
            }
        }
    }

    /// Home → Nitro Home / Shop / Quests (loads its data the first time;
    /// Quests refresh every time, since progress moves).
    pub fn open_store_page(&mut self, page: StorePage) {
        self.go_home();
        self.requests_open = false;
        self.store_page = Some(page);
        self.current_channel = None;
        match page {
            StorePage::Quests => self.backend.send(Command::FetchQuests),
            StorePage::Shop if !matches!(self.shop, Some(Ok(_))) => {
                self.shop = None;
                self.backend.send(Command::FetchShop);
                if self.orbs.is_none() {
                    // The Orbs balance comes with the quests.
                    self.backend.send(Command::FetchQuests);
                }
            }
            StorePage::Nitro => self.load_nitro(),
            _ => {}
        }
    }

    /// Home's pages are no server's: one opened from a server (a Nitro button
    /// in its chat, a badge on a profile) leaves it, as in Discord.
    fn go_home(&mut self) {
        self.discover = None;
        self.current_guild = None;
        self.friends_open = true;
    }

    /// Home → Message Requests.
    pub fn open_message_requests(&mut self) {
        self.go_home();
        self.requests_open = true;
        self.store_page = None;
        self.current_channel = None;
        let missing: Vec<Id> = self
            .store
            .channels
            .values()
            .filter(|c| c.is_message_request && !self.request_previews.contains_key(&c.id))
            .map(|c| c.id)
            .collect();
        if !missing.is_empty() {
            self.backend.send(Command::FetchRequestPreviews(missing));
        }
    }

    /// Clicked a server tag: show that server's card (click again to close).
    pub fn open_tag_popout(&mut self, guild: Id, pos: Pos2) {
        if self.tag_popout.is_some_and(|(g, _, _)| g == guild) {
            self.tag_popout = None;
            return;
        }
        if !matches!(self.guild_profiles.get(&guild), Some(Ok(_))) {
            self.guild_profiles.remove(&guild);
            self.backend.send(Command::FetchGuildProfile(guild));
        }
        self.tag_popout = Some((guild, pos, self.frame()));
    }

    /// "Set a custom status" dialog, starting from the current one.
    pub fn open_custom_status_dialog(&mut self) {
        self.account_menu = None;
        self.custom_status_dialog = Some(self.store.my_custom.clone().unwrap_or_default());
    }

    pub fn toggle_account_menu(&mut self, anchor: Pos2) {
        if self.account_menu.is_some() {
            self.account_menu = None;
            return;
        }
        self.profile = None;
        self.account_menu = Some(AccountMenu { pos: anchor, opened_frame: self.frame(), status_open: false, switch_open: false, orbs_open: false });
        if let Some(me) = self.store.me_id() {
            self.open_profile_at(me, None, ProfilePlace::Account);
        }
    }

    /// Accept / add (true) or decline / remove (false). `location`: where the
    /// click was, as Discord's client names it ("Friends", "User Profile",
    /// "DM Channel", "Context Menu"). The backend sends these one at a time,
    /// paced; a person already waiting in that queue isn't queued twice.
    pub fn relationship(&mut self, user: Id, add: bool, location: &'static str) {
        if !self.relationship_busy.insert(user) {
            return;
        }
        if self.relationship_busy.len() == 3 {
            self.toast(crate::i18n::tr("Sending friend requests one at a time, so Discord doesn't flag your account."), false);
        }
        if !add {
            self.social_own(user);
        }
        self.show_relationship(user, add);
        if add {
            self.did_risky(crate::ui::lock_window::Risky::FriendRequest);
        }
        self.backend.send(Command::Relationship { user, add, location });
    }

    /// Friends → Suggestions' Accept: a friend request to them, queued like
    /// every friend-list change.
    pub fn accept_suggestion(&mut self, user: Id) {
        if !self.relationship_busy.insert(user) {
            return;
        }
        self.show_relationship(user, true);
        self.did_risky(crate::ui::lock_window::Risky::FriendRequest);
        self.backend.send(Command::AcceptSuggestion { user });
    }

    /// Show a friend-list change at once, keeping what was there to put
    /// back if Discord doesn't make it (`Event::RelationshipDone`).
    pub(crate) fn show_relationship(&mut self, user: Id, add: bool) {
        let before = self.store.my_relationship(user, add);
        self.relationship_undo.entry(user).or_insert(before);
    }

    /// A friend-list change for `user` is waiting or on its way.
    pub fn relationship_pending(&self, user: Id) -> bool {
        self.relationship_busy.contains(&user)
    }

    pub fn copy_link(&mut self, channel: Id, msg: Id) {
        if let Some(m) = self.store.message(channel, msg) {
            // (Without a toast, as on Discord.)
            self.ctx.copy_text(m.link());
        }
    }

    /// Is Speak Message reading `msg` out right now?
    pub fn is_speaking_message(&mut self, msg: Id) -> bool {
        if let Some((_, child)) = self.speaking.as_mut().filter(|(id, _)| *id == msg) {
            if matches!(child.try_wait(), Ok(None)) {
                return true;
            }
            self.speaking = None;
        }
        false
    }

    /// Discord's "Stop Speaking Message": the speech stops.
    pub fn stop_speaking(&mut self) {
        if let Some((_, mut child)) = self.speaking.take() {
            let _ = child.kill();
            let _ = child.wait();
            // speech-dispatcher speaks on in its daemon: cancel it there.
            #[cfg(target_os = "linux")]
            let _ = std::process::Command::new("spd-say").arg("-C").spawn().and_then(|mut c| c.wait());
        }
    }

    /// Text-and-images "Allow playback and usage of /tts command" (on
    /// unless turned off).
    pub fn tts_enabled(&self) -> bool {
        self.account_proto.bool(&[6, 16]).unwrap_or(true)
    }

    /// Reads the next waiting /tts message once nothing is being said.
    pub fn tts_pump(&mut self, ctx: &egui::Context) {
        if self.tts_queue.is_empty() {
            return;
        }
        let busy = self.speaking.as_mut().is_some_and(|(_, c)| matches!(c.try_wait(), Ok(None)));
        if busy {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
            return;
        }
        if let Some((channel, msg)) = self.tts_queue.pop_front() {
            self.speak(channel, msg);
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
    }

    /// Read a message aloud with the OS speech synthesizer (one at a time,
    /// as in Discord: a new one stops the last). Mentions are read as the
    /// names they show.
    pub fn speak(&mut self, channel: Id, msg: Id) {
        self.stop_speaking();
        let Some(m) = self.store.message(channel, msg) else { return };
        let who = self.store.nick_in(None, Some(channel), m.author.id).unwrap_or_else(|| crate::streamer::author(m).into_owned());
        let said = self.plain_mentions(m, &m.content);
        let text = crate::i18n::trf("{who} said {text}", &[("who", &who), ("text", &said)]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            // The text goes through an environment variable, never the command line.
            let spawned = std::process::Command::new(crate::diagnostics::windows_program(r"System32\WindowsPowerShell\v1.0\powershell.exe"))
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    "Add-Type -AssemblyName System.Speech; $s = New-Object System.Speech.Synthesis.SpeechSynthesizer; $s.Rate = [int]$env:RUSTCORD_TTS_RATE; $s.Speak($env:RUSTCORD_TTS)",
                ])
                .env("RUSTCORD_TTS", text)
                .env("RUSTCORD_TTS_RATE", self.prefs.tts_rate.clamp(-10, 10).to_string())
                .creation_flags(CREATE_NO_WINDOW)
                .spawn();
            match spawned {
                Ok(child) => self.speaking = Some((msg, child)),
                Err(e) => self.toast(crate::i18n::trf("Couldn't start text-to-speech: {e}", &[("e", &e)]), true),
            }
        }
        // speech-dispatcher, which most desktops have. Its rate runs -100..100.
        #[cfg(target_os = "linux")]
        {
            let rate = (self.prefs.tts_rate.clamp(-10, 10) * 10).to_string();
            // (-w: spd-say waits for the speech, so stopping it can cancel it.)
            match std::process::Command::new("spd-say").args(["-w", "-r", &rate, "--", &text]).spawn() {
                Ok(child) => self.speaking = Some((msg, child)),
                Err(e) => self.toast(crate::i18n::trf("Couldn't start text-to-speech (spd-say): {e}", &[("e", &e)]), true),
            }
        }
        // macOS's own voice. The rate is in words a minute (about 175 by
        // default); -10..10 spans a third of that to three times it, as on Windows.
        #[cfg(target_os = "macos")]
        {
            let words_per_minute = (175.0 * 3f32.powf(self.prefs.tts_rate.clamp(-10, 10) as f32 / 10.0)).round().to_string();
            match std::process::Command::new("say").args(["-r", &words_per_minute, "--", &text]).spawn() {
                Ok(child) => self.speaking = Some((msg, child)),
                Err(e) => self.toast(crate::i18n::trf("Couldn't start text-to-speech (say): {e}", &[("e", &e)]), true),
            }
        }
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        {
            let _ = text;
            self.toast(crate::i18n::tr("Speak Message isn't available on this system yet."), true);
        }
    }

    // ---- profiles ---------------------------------------------------------

    pub fn open_profile(&mut self, user: User, guild: Option<Id>, pos: Pos2) {
        self.open_profile_at(user.id, guild, ProfilePlace::Card);
        // (A reply to their status left unfinished last time is forgotten.)
        self.ctx.data_mut(|d| d.remove::<String>(egui::Id::new(("status_reply", user.id.0))));
        self.profile = Some(ProfilePopout { user, guild, pos, opened_frame: self.frame(), dm_draft: String::new() });
    }

    // ---- GIFs ---------------------------------------------------------------

    /// The expression picker on its GIF tab (or closed, if that's showing).
    /// `pos`: the composer's top-right corner; the picker sits above it.
    pub fn toggle_gif_picker(&mut self, channel: Id, pos: Pos2) {
        self.toggle_expression(channel, ExpressionTab::Gifs, pos);
    }

    /// The GIF tab's search state.
    pub fn start_gif_search(&mut self, channel: Id) {
        if self.gif_picker.as_ref().is_some_and(|g| g.channel == channel) {
            return;
        }
        // Nothing to ask for on the first page: its categories come with the
        // tab, and the Trending page asks when it opens (as in Discord web).
        let cached = self.gif_trending.clone();
        self.gif_picker = Some(GifPicker {
            channel,
            search: String::new(),
            query: None,
            results: cached.map(Ok),
            edited: None,
            shown: Default::default(),
            place: None,
        });
        // (Back from another tab to the Trending page.)
        if self.compose.expression.as_ref().is_some_and(|p| p.gif_page == GifPage::Trending) {
            self.open_trending_gifs();
        }
    }

    /// After login, quietly fetch what the pickers list (favourites, sticker
    /// use): the lists only, no pictures. Those load when a picker is opened.
    /// (No GIFs: Discord web asks for those only once its picker is open.)
    pub fn warm_up(&mut self) {
        // Favourite GIFs and sticker use, for the expression picker.
        self.want_frecency();
    }

    /// Run the debounced search once typing pauses (250 ms, Discord web's
    /// wait).
    pub fn gif_search_tick(&mut self) {
        let Some(g) = self.gif_picker.as_mut() else { return };
        let Some(at) = g.edited else { return };
        if at.elapsed() < std::time::Duration::from_millis(250) {
            self.ctx.request_repaint_after(std::time::Duration::from_millis(80));
            return;
        }
        g.edited = None;
        let q = g.search.trim().to_string();
        if q.is_empty() {
            // Cleared: back to the page under the search. Only the Trending
            // page asks again, as when it's opened.
            if self.compose.expression.as_ref().is_some_and(|p| p.gif_page == GifPage::Trending) {
                self.open_trending_gifs();
            } else if g.query.take().is_some() {
                g.results = self.gif_trending.clone().map(Ok);
            }
            return;
        }
        if g.query.as_deref() != Some(q.as_str()) || g.results.as_ref().is_some_and(|r| r.is_err()) {
            g.query = Some(q.clone());
            g.results = None;
            self.backend.send(Command::FetchGifs(Some(q)));
        }
    }

    /// The "Trending GIFs" page: the last list at once, and a fresh one asked
    /// for (Discord web asks each time the page opens).
    pub fn open_trending_gifs(&mut self) {
        let cached = self.gif_trending.clone();
        let Some(g) = self.gif_picker.as_mut() else { return };
        g.query = None;
        g.results = cached.map(Ok);
        self.backend.send(Command::FetchGifs(None));
    }

    /// Send a GIF: Discord posts its page link and embeds it.
    pub fn send_gif(&mut self, url: String) {
        let Some(channel) = self.gif_picker.as_ref().map(|g| g.channel) else { return };
        // (Closes the GIF picker too, letting its clips go.)
        self.close_expression();
        self.close_gif_picker();
        if !self.paste_gif(channel, &url) {
            self.send_picked(channel, url);
        }
    }

    /// Close the GIF picker and give back what its tiles decoded: their
    /// clips' frames and their stills (the files stay in the disk cache, so
    /// opening it again costs a decode, not a download).
    pub fn close_gif_picker(&mut self) {
        if let Some(g) = self.gif_picker.take() {
            for uri in &g.shown {
                self.ctx.forget_image(uri);
            }
            if !g.shown.is_empty() {
                crate::diagnostics::release_unused_memory();
            }
        }
    }

    /// Open the DM with `user` and, if `text` isn't empty, send it there.
    pub fn open_dm_with(&mut self, user: Id, text: String) {
        self.profile = None;
        let existing = self.store.channels.private().find(|c| {
            c.kind == discord::model::channel_kind::DM && c.recipients.first().is_some_and(|u| u.id == user)
        });
        match existing.map(|c| c.id) {
            Some(id) => {
                self.current_guild = None;
                self.select_channel(Some(id));
                if !text.is_empty() {
                    self.ensure_loaded(id);
                    self.send_message(id, text);
                }
            }
            None => {
                self.pending_dm = (!text.is_empty()).then_some((user, text));
                self.backend.send(Command::OpenDm(user));
            }
        }
    }

    /// Files dropped onto the window go to the current channel (a bot's
    /// form, while open, takes them instead, and Settings → Themes takes
    /// theme files).
    pub fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        if dropped.is_empty() || self.bot_modal.is_some() {
            return;
        }
        if self.settings_open && self.settings_tab == crate::app::SettingsTab::Themes {
            let (css, other): (Vec<_>, Vec<_>) = dropped.into_iter().filter_map(|f| f.path).partition(|p| crate::theme_files::is_css(p));
            if !other.is_empty() && css.is_empty() {
                self.theme_status = crate::i18n::tr("Only .css files are themes.").into();
            }
            // (Each is copied into the themes folder; the last one is switched on.)
            for path in css {
                self.add_theme_file(&path);
            }
            return;
        }
        if self.onboarding_covers_chat() {
            return;
        }
        // A slash command's file option takes one.
        if self.command_take_drop(&dropped) {
            return;
        }
        let Some(channel) = self.current_channel else { return };
        for f in dropped {
            match (f.path, f.bytes) {
                (Some(path), _) => self.add_upload_paths(channel, vec![path]),
                (None, Some(bytes)) => {
                    let size = bytes.len() as u64;
                    self.add_upload(channel, f.name.clone(), discord::model::UploadData::Memory(bytes), size);
                }
                _ => {}
            }
        }
    }
}

/// The expression picker's tabs, in Discord's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExpressionTab {
    Gifs,
    Stickers,
    Emoji,
}

/// What the GIF tab shows while its search box is empty.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GifPage {
    /// Favourites / Trending / category tiles.
    #[default]
    Home,
    Favourites,
    Trending,
}

/// Discord's expression picker over the composer: GIFs | Stickers | Emoji
/// in one popup. (The GIF tab's search lives in `RustCord::gif_picker`.)
pub struct ExpressionPicker {
    pub channel: Id,
    pub tab: ExpressionTab,
    /// The composer's top-right corner: the picker sits above it.
    pub anchor: Pos2,
    pub opened_frame: u64,
    /// Frame the tab last changed (its search box takes the cursor).
    pub tab_frame: u64,
    pub sticker_search: String,
    pub emoji_search: String,
    pub gif_page: GifPage,
    /// Search box of the Favourites page.
    pub favourites_search: String,
    pub(crate) gif_library: Option<crate::ui::gif_folders::Library>,
}

fn recent_stickers_path(dir: Option<&Path>) -> Option<PathBuf> {
    dir.map(|d| d.join("recent-stickers.json"))
}

/// Stickers sent from RustCord, newest first.
pub fn load_recent_stickers(dir: Option<&Path>) -> Vec<Id> {
    recent_stickers_path(dir)
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
        .map(|v| v.iter().filter_map(|s| s.parse().ok()).map(Id).collect())
        .unwrap_or_default()
}

pub fn save_recent_stickers(dir: Option<&Path>, list: &[Id]) {
    let Some(path) = recent_stickers_path(dir) else { return };
    let ids: Vec<String> = list.iter().map(|i| i.0.to_string()).collect();
    if let Ok(json) = serde_json::to_string(&ids) {
        let _ = std::fs::write(path, json);
    }
}

/// A sticker's popout (Discord's StickerPopout), opened by clicking a sticker
/// in a message. Its data comes from `GET /stickers/{id}` ("sticker:{id}"),
/// then the pack list ("sticker-packs") or the server's public card
/// ("sticker-guild:{id}").
pub struct StickerPopout {
    pub sticker: discord::model::StickerItem,
    /// The channel the message is in (whether it's "this server").
    pub channel: Id,
    /// The message it's in (one sticker can be in many messages).
    pub message: Id,
    /// The sticker's rect in the message: the popout sits 8 px to its right.
    pub anchor: egui::Rect,
    /// Frame it opened (the click that opened it doesn't close it).
    pub opened: u64,
    /// "Show More Stickers" is open.
    pub show_more: bool,
    /// FakeNitro drew it from a link or a GIF (its popout says so).
    pub fake: bool,
}

impl RustCord {
    /// Clicked a sticker: open its popout (again on the same one closes it).
    pub fn open_sticker_popout(&mut self, sticker: discord::model::StickerItem, channel: Id, message: Id, anchor: egui::Rect, fake: bool) {
        if self.sticker_popout.as_ref().is_some_and(|p| p.sticker.id == sticker.id && p.message == message) {
            self.sticker_popout = None;
            return;
        }
        let id = sticker.id;
        // (A failed lookup is asked again when the popout opens again.)
        if matches!(self.api_result(&format!("sticker:{id}")), Some(Err(_))) {
            self.api_take(&format!("sticker:{id}"));
        }
        self.api_get_once(&format!("sticker:{id}"), format!("/stickers/{id}"));
        self.sticker_popout = Some(StickerPopout { sticker, channel, message, anchor, opened: self.frame(), show_more: false, fake });
    }
}

#[cfg(test)]
mod tests {
    use super::merge_changed;
    use super::PendingUpload;

    /// What takes animations away is off until it is turned on, for a first install and for
    /// settings from before there was such a switch.
    #[test]
    fn nothing_saves_power_until_it_is_turned_on() {
        for prefs in [super::LocalPrefs::default(), serde_json::from_str(r#"{"skin_tone":3}"#).unwrap()] {
            assert!(!prefs.high_performance);
            assert!(!prefs.battery_saver);
            assert!(!prefs.reduced_motion);
            assert_eq!(prefs.game_mode, crate::hibernate::GameMode::Off);
            assert!(prefs.open_animations);
            assert!(prefs.animate_emoji);
            assert_eq!(super::sticker_animation(prefs.animate_stickers, prefs.high_performance), 0);
        }
        assert!(!crate::battery::saving());
    }

    /// The change log is for an update: a first install has seen it, settings
    /// from before there was one haven't.
    #[test]
    fn a_first_install_gets_no_change_log() {
        let dir = std::env::temp_dir().join(format!("rustcord-first-install-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let first = super::load_prefs(Some(&dir));
        std::fs::write(dir.join("prefs.json"), r#"{"skin_tone":3}"#).unwrap();
        let updated = super::load_prefs(Some(&dir));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!((first.whats_new_seen.as_str(), updated.whats_new_seen.as_str()), (crate::ui::whats_new::VERSION, ""));
        assert!(updated.show_whats_new && updated.announce_updates && updated.team_messages && updated.skin_tone == 3);
    }

    /// The first question of the team came as a bar to versions before 0.4.68. Their settings are
    /// read as such once: a bar closed later on has nothing to do with it.
    #[test]
    fn who_closed_the_first_question_isnt_asked_again() {
        let dir = std::env::temp_dir().join(format!("rustcord-first-question-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let answered = |settings: &str| {
            std::fs::write(dir.join("prefs.json"), settings).unwrap();
            super::load_prefs(Some(&dir)).team_questions
        };
        let server = [discord::model::Id(1578413456925663434)];
        assert_eq!(answered(r#"{"team_message_closed":1798851562}"#), server);
        assert!(answered(r#"{"team_message_closed":1798000000}"#).is_empty());
        assert!(answered(r#"{"team_message_closed":1798999999,"team_message_color":"Green"}"#).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_in_the_message_box_goes_out_with_its_choices_and_stays_until_sent() {
        let u = PendingUpload {
            name: "me.png".into(),
            description: String::new(),
            spoiler: true,
            anonymise: Some(false),
            data: discord::model::UploadData::Memory(std::sync::Arc::from(&b"x"[..])),
            size: 1,
            is_image: true,
            uri: "bytes://me".into(),
        };
        let sent = u.to_upload();
        assert_eq!((sent.filename.as_str(), sent.description, sent.anonymise), ("SPOILER_me.png", None, Some(false)));
        // (The box's copy is still there, sharing the bytes, if a plugin blocks the message.)
        match (&sent.data, &u.data) {
            (discord::model::UploadData::Memory(a), discord::model::UploadData::Memory(b)) => assert!(std::sync::Arc::ptr_eq(a, b)),
            _ => unreachable!(),
        }
    }
    use serde_json::json;

    #[test]
    fn typing_animation_keeps_keyboard_zoom() {
        let ctx = eframe::egui::Context::default();
        let mut prefs = super::LocalPrefs { zoom: 1.2, ..Default::default() };
        super::apply_zoom(&ctx, prefs.zoom);
        let _ = ctx.run(Default::default(), |ctx| eframe::egui::gui_zoom::zoom_in(ctx));
        let _ = ctx.run(Default::default(), |_| {});
        let zoom = ctx.zoom_factor();
        assert!(zoom > prefs.zoom);

        prefs.typing_animation = 1;
        super::apply_prefs(&prefs);
        let _ = ctx.run(Default::default(), |_| {});
        assert_eq!(ctx.zoom_factor(), zoom);

        super::apply_zoom(&ctx, 1.0);
        let _ = ctx.run(Default::default(), |_| {});
        assert_eq!(ctx.zoom_factor(), 1.0);
    }

    #[test]
    fn a_save_keeps_what_another_window_changed() {
        // This window loaded 120% and only moved the sidebar; another set 110%.
        let seen = json!({ "zoom": 1.2, "sidebar_width": 312.0 });
        let now = json!({ "zoom": 1.2, "sidebar_width": 340.0 });
        let disk = json!({ "zoom": 1.1, "sidebar_width": 312.0 });
        assert_eq!(merge_changed(Some(disk), Some(&seen), &now), json!({ "zoom": 1.1, "sidebar_width": 340.0 }));
    }

    /// A field left out of the file when it's empty would keep what the file has.
    #[test]
    fn a_save_can_empty_every_setting() {
        let all = serde_json::to_value(super::LocalPrefs::default()).unwrap();
        for key in ["game_modes", "message_sounds"] {
            assert!(all.get(key).is_some_and(|v| v.is_array()), "{key} is written while empty");
        }
        let seen = json!({ "game_modes": [{ "exe": "a.exe", "name": "A", "mode": "Blank" }] });
        assert_eq!(merge_changed(Some(seen.clone()), Some(&seen), &json!({ "game_modes": [] })), json!({ "game_modes": [] }));
    }

    #[test]
    fn prefs_mute_old_file_defaults_false_and_roundtrips() {
        let old: super::LocalPrefs = serde_json::from_str(r#"{"zoom":1.1}"#).unwrap();
        assert!(!old.self_mute && !old.self_deaf);
        let dir = std::env::temp_dir().join(format!("rustcord-prefs-mute-{}", std::process::id()));
        let prefs = super::LocalPrefs { self_mute: true, self_deaf: true, ..Default::default() };
        super::save_prefs(Some(&dir), &prefs);
        let back = super::load_prefs(Some(&dir));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(back.self_mute && back.self_deaf);
    }

    #[test]
    fn a_hidden_side_panel_stays_hidden_after_a_restart() {
        // A file from before they were kept: all shown.
        let old: super::LocalPrefs = serde_json::from_str(r#"{"zoom":1.1}"#).unwrap();
        assert!(old.show_members && old.show_group_members && old.show_dm_profile);
        let hidden = super::LocalPrefs { show_dm_profile: false, ..Default::default() };
        let back: super::LocalPrefs = serde_json::from_value(serde_json::to_value(&hidden).unwrap()).unwrap();
        assert!(!back.show_dm_profile);
        // Each panel is kept apart from the others.
        assert!(back.show_members && back.show_group_members);
    }

    #[test]
    fn a_first_save_or_a_missing_file_writes_everything() {
        let now = json!({ "zoom": 1.1, "time_format": 2 });
        assert_eq!(merge_changed(None, Some(&now), &now), now);
        assert_eq!(merge_changed(Some(json!({ "zoom": 1.5 })), None, &now), now);
        // A field the file doesn't have yet (a newer RustCord's) is added.
        assert_eq!(merge_changed(Some(json!({ "zoom": 1.5 })), Some(&now), &now), json!({ "zoom": 1.5, "time_format": 2 }));
    }

    #[test]
    fn notification_volume_is_full_until_changed() {
        // A settings file from before Notification Volume existed.
        let prefs: super::LocalPrefs = serde_json::from_str("{}").unwrap();
        assert_eq!(prefs.notification_gain(), 1.0);
        let mut prefs = super::LocalPrefs::default();
        for (volume, gain) in [(0.0, 0.0), (50.0, 0.5), (100.0, 1.0), (-10.0, 0.0), (250.0, 1.0)] {
            prefs.notification_volume = volume;
            assert_eq!(prefs.notification_gain(), gain, "{volume}");
        }
    }

    /// Drafts come back after a restart, and a nav.json from before drafts
    /// were kept still loads.
    #[test]
    fn drafts_are_kept_in_nav_json() {
        let file = std::env::temp_dir().join(format!("rustcord-nav-test-{}.json", std::process::id()));
        let nav = super::NavState { drafts: vec![(discord::model::Id(7), "half a message".into())], ..Default::default() };
        super::save_nav(Some(&file), &nav);
        let back = super::load_nav(Some(&file)).unwrap();
        assert_eq!(back.drafts, nav.drafts);
        std::fs::write(&file, r#"{"guild":null,"channel":null}"#).unwrap();
        assert!(super::load_nav(Some(&file)).unwrap().drafts.is_empty());
        let _ = std::fs::remove_file(&file);
    }
}
