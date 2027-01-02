//! Application state and the glue between the network backend, the store,
//! Rencord plugins and the UI.

use crate::backend::{Backend, Command, Event};
use crate::hibernate::{GameMode, View};
use crate::store::{Page, Store};
use crate::style::{self, Theme};
use crate::ui::lock_window::{LockWindow, Risky, Why};
use discord::gateway::GatewayEvent;
use discord::http::{ProfileAsk, ProfilePlace};
use discord::model::{
    channel_kind, AllowedMentions, Channel, Id, LocalMeta, Message, MessageReference, OutgoingMessage, ReactionEmoji,
};
use eframe::egui::{self, Pos2};
use rencord::theme::Translation;
use rencord::{DeleteAction, Rencord};
use serde::Deserialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Login,
    Main,
}

#[derive(Clone, PartialEq, Eq)]
pub enum ConnState {
    Offline,
    Connecting,
    Online,
    Reconnecting(String),
    Failed(String),
}

/// Fetched profiles kept at once (see `App::trim_profiles`).
const PROFILES_KEPT: usize = 300;
/// A profile opened again after this long is fetched again, as on Discord's website.
const PROFILE_FRESH: std::time::Duration = std::time::Duration::from_secs(60);

#[derive(Default)]
pub struct LoginState {
    /// Shown in the notice bar above the login page.
    pub notice: Option<String>,
    /// Why the login page couldn't be opened (WebView2 failed to start).
    pub open_error: Option<String>,
    /// It couldn't because this PC has no WebView2 Runtime.
    pub no_runtime: bool,
    /// The login page has shown nothing for a while, and the notice bar that says so.
    pub slow: bool,
    pub slow_notice: bool,
    /// The warning about account locks has been up since the login screen came.
    pub warned: bool,
    /// Where the login page goes: under the title bar and the notice bar.
    pub webview_rect: Option<egui::Rect>,
    /// "Choose an account" is up instead of the page: other accounts are
    /// saved, and none of them connects until it is picked.
    pub choose: Option<crate::ui::switch_accounts::ManageAccounts>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    Account,
    Profiles,
    DataPrivacy,
    Messaging,
    Notifications,
    Nitro,
    ServerBoost,
    Subscriptions,
    GiftInventory,
    Billing,
    VoiceVideo,
    Appearance,
    Accessibility,
    System,
    Language,
    ActivityPrivacy,
    RegisteredGames,
    GameOverlay,
    Connections,
    Developer,
    ProcessViewer,
    RamBoard,
    /// (Only on the PC that can send them.)
    TeamMessages,
    Experimental,
    Plugins,
    Themes,
    About,
}

pub struct ReplyTarget {
    pub channel: Id,
    pub msg: Id,
    pub author: String,
    pub mention: bool,
}

pub struct EditState {
    pub channel: Id,
    pub msg: Id,
    pub text: String,
    /// `text` as the box opened with it: saving that changes nothing.
    pub before: String,
    /// Where the edit box is this frame (the "@" list goes beside it).
    pub rect: Option<egui::Rect>,
    /// Focus the edit box on the next frame it's drawn.
    pub focus: bool,
}

/// Stand-in "server" ID for the Favourites server (no real guild has it).
pub const FAVORITES: Id = Id(1);

fn ready_place(
    store: &Store,
    saved: &mut Option<(Option<Id>, Option<Id>)>,
    current: (Option<Id>, Option<Id>),
    cached: bool,
) -> (Option<Id>, Option<Id>) {
    let (guild, channel) = saved.unwrap_or(current);
    let valid = channel.is_some_and(|c| {
        store.can_open_unasked(c)
            && (guild == Some(FAVORITES)
                || (guild.is_none_or(|g| store.guilds.contains_key(&g)) && store.channels[&c].guild_id == guild))
    });
    // A channel missing from the cache may still arrive in the live READY.
    if valid || !cached {
        *saved = None;
    }
    if valid {
        (guild, channel)
    } else if !cached && guild.is_some_and(|g| g == FAVORITES || store.guilds.contains_key(&g)) {
        // The channel is gone but its server isn't: that server (its last or
        // first channel), as before.
        (guild, None)
    } else {
        (None, None)
    }
}

/// Passed to the RustCord a restart starts: it replaces the one running
/// (which is quitting) rather than asking it to show its window.
pub const REPLACE_RUNNING: &str = "--replace";

/// Has OpenGL draw the windows where Direct3D would, for a graphics driver
/// that gets Direct3D wrong, as Settings → System's switch does. (Everywhere
/// but on Windows OpenGL draws them anyway.)
pub const OPENGL: &str = "--opengl";

/// Starts a RustCord with this one's command line, which takes over from it:
/// it is passed [`REPLACE_RUNNING`], and `more`.
pub fn start_successor(exe: std::path::PathBuf, more: &[&str]) -> std::io::Result<()> {
    #[cfg(target_os = "linux")]
    let mut cmd = crate::linux::desktop_command(exe);
    #[cfg(not(target_os = "linux"))]
    let mut cmd = std::process::Command::new(exe);
    #[cfg(windows)]
    voice::tell_successor(&mut cmd);
    cmd.args(successor_words(more)).spawn().map(drop)
}

/// [`start_successor`], but the new RustCord runs as administrator. Windows asks the person
/// first, and this waits for the answer: an error if it was no.
#[cfg(windows)]
pub fn start_successor_as_administrator(exe: &std::path::Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    // (A test window's successor wouldn't know that it is one: what an administrator's
    // program gets is its command line, not the environment of the one that asked for it.)
    if std::env::var_os("RUSTCORD_KEEP_OTHERS").is_some() {
        return Err(std::io::ErrorKind::Unsupported.into());
    }
    let words: Vec<String> = successor_words(&[]).iter().map(|word| quoted(word)).collect();
    let wide = |text: &std::ffi::OsStr| text.encode_wide().chain([0]).collect::<Vec<u16>>();
    let (verb, file, words) = (wide("runas".as_ref()), wide(exe.as_os_str()), wide(words.join(" ").as_ref()));
    let (window, folder) = (std::ptr::null_mut(), std::ptr::null());
    // SAFETY: strings that end in 0 and live as long as the call.
    let started = unsafe { ShellExecuteW(window, verb.as_ptr(), file.as_ptr(), words.as_ptr(), folder, SW_SHOWNORMAL) };
    // (More than 32 is a success; that is all its "handle" says.)
    if started as isize > 32 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

/// A word of a command line, as Windows programs take it apart again.
#[cfg(windows)]
fn quoted(word: &str) -> String {
    if !word.is_empty() && !word.contains([' ', '\t', '"']) {
        return word.into();
    }
    let mut quoted = String::from("\"");
    let mut backslashes = 0;
    for c in word.chars() {
        // Backslashes count double before a quotation mark, and only there.
        if c == '"' {
            quoted.extend(std::iter::repeat_n('\\', backslashes + 1));
        }
        backslashes = if c == '\\' { backslashes + 1 } else { 0 };
        quoted.push(c);
    }
    quoted.extend(std::iter::repeat_n('\\', backslashes));
    quoted + "\""
}

/// This RustCord's command line as its successor gets it (see [`start_successor`]).
fn successor_words(more: &[&str]) -> Vec<String> {
    // (A restart isn't a sign-in: the new window doesn't start in the tray.)
    // (Nor is it for the link this one was started with, whose words count for nothing.)
    let given: Vec<String> = if crate::deep_links::of_this_launch().is_some() { Vec::new() } else { std::env::args().skip(1).collect() };
    // (Safe Mode is for one start, unless it's asked for again.)
    let gone = [crate::autostart::START_MINIMIZED, REPLACE_RUNNING, crate::safe_mode::FLAG];
    let mut args: Vec<String> = given.into_iter().filter(|a| !gone.contains(&a.as_str()) && !more.contains(&a.as_str())).collect();
    // On Windows the new RustCord would otherwise ask this one to show its
    // window and end (see `main`).
    if cfg!(windows) {
        args.push(REPLACE_RUNNING.into());
    }
    args.extend(more.iter().map(|a| a.to_string()));
    args
}

#[cfg(all(test, windows))]
#[test]
fn words_come_out_of_a_command_line_as_they_went_in() {
    let words = ["--replace", "", "two words", r"C:\a folder\", r"C:\folder\", r#"a "b\" c"#, r#"\"#, r#"x\\" "#];
    let line: Vec<u16> = std::iter::once("rustcord.exe").chain(words).map(quoted).collect::<Vec<_>>().join(" ").encode_utf16().chain([0]).collect();
    let mut count = 0;
    // SAFETY: Windows' own reader of command lines; what it returns is read and freed here.
    let read: Vec<String> = unsafe {
        let list = windows_sys::Win32::UI::Shell::CommandLineToArgvW(line.as_ptr(), &mut count);
        assert!(!list.is_null());
        let text = |at: usize| {
            let start = *list.add(at);
            let length = (0..).take_while(|&i| *start.add(i) != 0).count();
            String::from_utf16_lossy(std::slice::from_raw_parts(start, length))
        };
        let read = (1..count as usize).map(text).collect();
        windows_sys::Win32::Foundation::LocalFree(list.cast());
        read
    };
    assert_eq!(read, words);
}

/// Whether this RustCord takes part in the single-instance hand-over (a
/// second launch shows the running one's window and ends, see `main`). A
/// demo (`--demo`), a test window (`RUSTCORD_KEEP_OTHERS`) or a developer
/// build (`cargo run`) neither hands a launch over to a running RustCord nor
/// takes one over from a launch: they start, and are replaced, as before.
#[cfg(any(windows, target_os = "linux"))]
pub fn single_instance() -> bool {
    !cfg!(debug_assertions)
        && std::env::var_os("RUSTCORD_KEEP_OTHERS").is_none()
        && !crate::deep_links::flag("--demo")
}

/// Where the system keeps saved logins (the `keyring` crate's store), as the
/// log names it.
const CREDENTIAL_STORE: &str = if cfg!(windows) {
    "Windows Credential Manager"
} else if cfg!(target_os = "macos") {
    "the macOS Keychain"
} else {
    "the desktop's keyring (Secret Service)"
};

/// Why a plain-http theme isn't loaded: anyone on the network could swap it.
const THEME_HTTPS_ONLY: &str = "Themes load over https:// only (a plain http:// link could be changed on its way to you).";

/// See [`RustCord::theme_extra`].
#[derive(Default)]
pub struct ThemeExtra {
    /// The CSS a local theme file's `@import`s brought in (a theme from a
    /// link has its own in `theme_css`), and QuickCSS's.
    pub imports: String,
    pub quick_imports: String,
    /// Raised with every theme / QuickCSS loaded, so imports fetched for an
    /// earlier one are dropped.
    pub generation: u64,
    pub quick_generation: u64,
    /// The wallpaper the theme names and the blur it is seen through, and
    /// once loaded its picture and the picture's average colour.
    pub wallpaper: Option<String>,
    pub wallpaper_backdrop: rencord::theme::Backdrop,
    pub wallpaper_texture: Option<egui::TextureHandle>,
    pub wallpaper_average: Option<[u8; 3]>,
    pub wallpaper_error: Option<String>,
    /// The themes folder's files (None: to be read again), and when the
    /// Themes page was last drawn and whether RustCord had the focus then:
    /// opening the page, or coming back from the folder, reads it again.
    pub local: Option<Vec<crate::theme_files::LocalTheme>>,
    pub drawn: u64,
    pub focused: bool,
}

/// What has been asked of Discord about someone's profile.
#[derive(Clone, Copy, Debug)]
pub struct ProfileAsked {
    /// All that was asked for so far (an answer keeps what the ones before it had).
    ask: ProfileAsk,
    at: Instant,
    /// The answer is still on its way.
    waiting: bool,
}

impl ProfileAsked {
    fn new(mut ask: ProfileAsk, before: Option<ProfileAsk>) -> Self {
        if let Some(before) = before {
            ask.guilds |= before.guilds;
            ask.friends |= before.friends;
            ask.friend_count |= before.friend_count;
        }
        Self { ask, at: Instant::now(), waiting: true }
    }

    /// Whether to ask again for what `ask` needs: never while an answer is on
    /// its way, else when it needs more than was asked for, or when the profile
    /// is `opened` again and is old or `failed` to load.
    fn again(&self, ask: ProfileAsk, opened: bool, failed: bool, now: Instant) -> bool {
        let had = self.ask;
        let lacks = (ask.guilds && !had.guilds) || (ask.friends && !had.friends) || (ask.friend_count && !had.friend_count && !had.friends);
        !self.waiting && (lacks || (opened && (failed || now.duration_since(self.at) >= PROFILE_FRESH)))
    }
}

/// A place in the app, for back / forward.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct NavEntry {
    pub guild: Option<Id>,
    pub channel: Option<Id>,
    pub friends: bool,
}

/// Messages you missed in a channel: everything after `last_read`.
#[derive(Clone, Copy, Debug)]
pub struct NewSince {
    pub channel: Id,
    pub last_read: Id,
    /// The bar is up. It goes once the NEW line is in view, when you click it
    /// or send something, and when the chat goes on with you in it; the line
    /// itself stays until you leave the channel.
    pub bar: bool,
    /// Since when you've been reading the chat with the bar up.
    pub read: Option<Instant>,
}

impl NewSince {
    /// Whether you missed `m`: someone else's from after that. (One only you
    /// can see is an answer to you, or RustCord's own: never new.)
    pub fn missed(&self, m: &discord::model::Message, me: Option<Id>) -> bool {
        m.id > self.last_read && Some(m.author.id) != me && !m.is_ephemeral()
    }
}

#[derive(Clone, Copy)]
pub struct ContextMenu {
    pub channel: Id,
    pub msg: Id,
    pub pos: Pos2,
    pub opened_frame: u64,
}

/// What is being dragged on the server rail.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum RailDrag {
    Server(Id),
    Folder(u64),
}

/// When start-up's one-off memory is to be handed back (ms since start). See
/// `RustCord::trim_once_settled`.
static SETTLE_AT_MS: std::sync::Mutex<Vec<u64>> = std::sync::Mutex::new(Vec::new());

/// What slowmode has you wait for in a channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlowWait {
    /// Your message to get there. The time starts then, not while its files
    /// are still uploading.
    Sending,
    /// This moment.
    Until(Instant),
}

pub struct RustCord {
    pub ctx: egui::Context,
    pub backend: Backend,
    pub demo: bool,
    pub screen: Screen,
    pub conn: ConnState,
    pub login: LoginState,

    pub store: Store,
    pub rencord: Rencord,
    pub better_sessions: crate::better_sessions::BetterSessions,

    pub theme: Theme,
    pub theme_css: String,
    pub theme_report: Option<Translation>,
    pub theme_status: String,
    pub theme_input: String,
    pub quick_css_input: String,
    /// What a theme brings beyond its own file: its `@import`s, its
    /// wallpaper, and the themes folder's list.
    pub theme_extra: ThemeExtra,
    /// Settings → Rencord Plugins: its search and filter.
    pub plugin_search: crate::ui::plugin_search::PluginSearch,

    pub current_guild: Option<Id>,
    pub current_channel: Option<Id>,
    pub last_channel: HashMap<Option<Id>, Id>,
    /// Each server's channel list scroll offset (None = Home), kept in nav.json.
    pub channel_scroll: HashMap<Option<Id>, f32>,
    /// Lists whose saved offset was put back this run (once each).
    pub channel_scroll_restored: HashSet<Option<Id>>,
    /// A list still being put back: (list, offset, since when).
    pub channel_scroll_pending: Option<(Option<Id>, f32, Instant)>,
    /// Folded categories, kept in nav.json and, like Discord, on the account
    /// (`ui::user_guild_settings`); also Favourites folders opened or folded
    /// here (`Id(!id)` = opened).
    pub collapsed: HashSet<Id>,
    /// `collapsed` as the account last had it: the next save sends the difference.
    pub collapsed_synced: HashSet<Id>,
    /// Voice channels whose people show as a row of avatars (Discord's
    /// "Hide Names"; kept on this computer only, as Discord keeps it).
    pub voice_names_hidden: HashSet<Id>,
    /// Channels whose threads (a forum's: its posts) are folded away in the
    /// list, kept in nav.json.
    pub threads_hidden: HashSet<Id>,
    /// Servers whose voice channels you didn't pick all show (see
    /// `store::ChannelRow::VoicePart`); Discord keeps this on the device too.
    pub voice_all_shown: HashSet<Id>,
    /// When folds made here go to Discord (15 s after the last one).
    pub fold_save_at: Option<Instant>,
    /// Chats you'd scrolled up in this session: channel → (message at the
    /// view's top, px from its top to the view's). Kept by the message list;
    /// switching back to a server puts its chat back there.
    pub scroll_marks: std::cell::RefCell<HashMap<Id, (Id, f32)>>,
    /// Messages and reactions moving in and out of the open chat.
    pub message_motion: std::cell::RefCell<crate::ui::message_motion::MessageMotion>,
    /// Parsed markdown the message list keeps between frames (see
    /// `ui::chat_cache`).
    pub chat_cache: std::cell::RefCell<crate::ui::chat_cache::ChatCaches>,
    /// Your edits and deletes shown before Discord answered, oldest first:
    /// (message, deleted, the message as it was), put back if it refuses.
    unconfirmed: Vec<(Id, bool, Message)>,
    /// Archived threads being reopened, and what is sent once they are (see
    /// `send_in`).
    reopening: Vec<(Id, Vec<Command>)>,
    /// Friend-list changes shown before Discord made them: person → what was
    /// there, put back if it refuses.
    pub(crate) relationship_undo: HashMap<Id, Option<discord::model::Relationship>>,
    /// Your status before changes still on their way to Discord.
    pub(crate) status_undo: Option<crate::features::StatusUndo>,
    /// Poll votes on their way, oldest first: (channel, message, your
    /// answers before), put back if Discord refuses.
    pub(crate) poll_undo: Vec<(Id, Id, Vec<u32>)>,
    /// Servers' notification settings before changes still on their way,
    /// and how many are on their way.
    pub(crate) notify_undo: HashMap<Id, (crate::store::NotifySnapshot, u32)>,
    /// Put a chat back where you were: (channel, message, px, how far the
    /// search for it is: 1 once the page around it was asked for, 2 when it
    /// was gone and the message after it takes its place).
    pub scroll_restore: std::cell::Cell<Option<(Id, Id, f32, u8)>>,
    /// Where to reopen after a restart: (server, channel), used once the
    /// servers are known.
    pub restore_nav: Option<(Option<Id>, Option<Id>)>,
    /// nav.json has changes to write (since when).
    pub nav_dirty: std::cell::Cell<Option<Instant>>,
    /// A keyboard zoom not written to prefs.json yet (since when).
    pub zoom_unsaved: Option<Instant>,

    /// Channels a notification was shown about, and whether they have been
    /// unread since: once read, it's taken away.
    pub notified: HashMap<Id, bool>,
    /// Each channel's unsent message, kept in nav.json.
    pub drafts: HashMap<Id, String>,
    /// The open message box's channel and a hash of its draft last frame:
    /// a change marks nav.json for writing.
    pub draft_seen: (Id, u64),
    /// Slowmode: what your next message in a channel waits for (Discord's
    /// SlowmodeStore guess: the channel's interval from your last message).
    pub slowmode_ends: HashMap<Id, SlowWait>,
    /// A message held back by slowmode: the timer shows red for a second.
    pub slowmode_flash: Option<(Id, Instant)>,
    pub reply: Option<ReplyTarget>,
    pub typing_signal: crate::typing_signal::TypingSignal,
    pub editing: Option<EditState>,
    pub context_menu: Option<ContextMenu>,
    pub revealed: HashSet<(Id, usize)>,
    /// The harms Content Filters cover in each place (see `sensitive`),
    /// worked out again when the settings or READY change.
    pub sensitive_masks: std::cell::Cell<Option<[u8; 3]>>,
    /// Messages Discord was asked to scan for sensitive media.
    pub scans: crate::sensitive::Scans,
    /// Message whose hover toolbar was drawn last frame, and where. The
    /// toolbar overlaps the message above, so it needs to keep hover.
    pub hover_toolbar: std::cell::Cell<Option<(Id, egui::Rect)>>,
    /// Discord's keyboard navigation in the chat: keyboard mode and the
    /// focused message.
    pub msg_focus: crate::ui::message_keys::MessageFocus,
    /// Rencord's MessageSelect: the channel and its checked-off messages.
    /// (And whether each is your own.)
    pub picked_msgs: (Id, std::collections::BTreeMap<Id, bool>),
    /// Deleting them all.
    pub picked: crate::ui::picked_messages::PickedMessages,
    /// MessageSelect is on and Ctrl + Shift is held: clicks pick messages.
    pub picking: bool,

    pub settings_open: bool,
    pub settings_tab: SettingsTab,
    /// "Log Out" was pressed there: Discord's question before it happens.
    pub asks_log_out: bool,
    pub shortcuts_open: bool,
    pub toasts: crate::ui::toast::Toasts,
    /// RustCord had the keyboard last frame.
    was_focused: bool,

    pub config_dir: Option<std::path::PathBuf>,
    /// Most recently used emoji first.
    pub frequent: Vec<String>,
    pub emoji_picker: Option<crate::features::EmojiPicker>,
    pub forward: Option<crate::features::ForwardState>,
    pub uploads: HashMap<Id, Vec<crate::features::PendingUpload>>,
    /// CompressToFit's work on attachments too big to upload.
    pub compression: crate::compress::Compression,
    /// "Mark Unread": channel → first unread message (draws the NEW line).
    pub unread_marker: HashMap<Id, Id>,
    /// Messages you missed in the open channel (Discord's blue "N new
    /// messages since …" bar and red NEW line).
    pub new_since: Option<NewSince>,
    /// A jump waiting for older messages to load: (channel, message, pages tried).
    pub pending_jump: Option<(Id, Id, u8)>,
    pub profile: Option<crate::features::ProfilePopout>,
    /// The big profile window (avatar clicked in a profile card).
    pub full_profile: Option<crate::features::FullProfile>,
    /// The composer's "+" menu tools, sticker picker and app launcher.
    pub compose: crate::features::ComposeTools,
    /// Channel or category being dragged in the channel list.
    pub channel_drag: Option<Id>,
    /// Someone being dragged to another voice channel: (them, the channel they're in).
    pub member_drag: Option<(Id, Id)>,
    /// Server or folder being dragged on the server rail.
    pub rail_drag: Option<RailDrag>,
    /// Whether anything changed in the last frame that moved
    /// [`Store::version`] on, and when that was (see [`Self::note_changes`]).
    store_noted: (bool, Instant),
    /// Middle-click autoscroll (see ui/autoscroll.rs).
    pub autoscroll: crate::ui::autoscroll::Autoscroll,
    /// Server pages from the channel list header (Members, Server Boosts,
    /// Server Shop) and the Events popup.
    pub guild_pages: crate::ui::guild_pages::GuildPages,
    /// Text to send once a newly opened DM channel arrives.
    pub pending_dm: Option<(Id, String)>,
    /// A call `(user, video, ring)` to start once a newly opened DM
    /// channel with this user arrives.
    pub pending_dm_call: Option<(Id, bool, bool)>,
    pub audio: crate::audio::AudioPlayer,
    /// The inline video that is playing (one at a time), and its channel.
    pub video_player: Option<crate::video_player::VideoPlayer>,
    pub video_channel: Option<Id>,
    /// A provider's player (YouTube, Spotify…) open over an embed.
    pub embed_view: Option<crate::embed_view::EmbedView>,
    /// Where the last frame drew the playing embed's box (and the chat's
    /// visible area): the webview is moved there once that frame is shown.
    pub pending_place: Option<(crate::embed_view::Key, egui::Rect, egui::Rect, f32)>,
    /// A player the chat asked for; opened once its box has been laid out.
    pub embed_request: Option<EmbedRequest>,
    /// Friends page is showing (Home → Friends).
    pub friends_open: bool,
    pub friends_tab: crate::features::FriendsTab,
    pub friends_search: String,
    /// A friend row's ⋮ menu: (user, where, frame it opened, confirming removal).
    pub friend_menu: Option<(Id, Pos2, u64, bool)>,
    /// Battery Saver last asked about the battery.
    pub battery_checked: Option<Instant>,
    /// The friends list's own menu (its order, filter and your labels):
    /// where, and the frame it opened.
    pub friend_list_menu: Option<(Pos2, u64)>,
    pub friend_filter: crate::ui::friend_list_tools::FriendFilter,
    pub new_friend_label: Option<crate::ui::friend_list_tools::NewLabel>,
    /// Right-click menu of a DM in the list: (channel, where, frame it opened).
    pub dm_menu: Option<(Id, Pos2, u64)>,
    /// "Looking for accounts you've blocked or ignored?" still showing.
    pub blocked_notice: bool,
    pub expanded_folders: HashSet<u64>,
    /// The server BetterFolders last saw open: its rules run when this changes,
    /// however the switch happened (as Vencord's do on a channel switch).
    pub folders_last_guild: Option<Id>,
    /// RustCord-only preferences (zoom, reduced motion, clock).
    pub prefs: crate::features::LocalPrefs,
    /// Account menu (click your own avatar in the user panel).
    pub account_menu: Option<crate::features::AccountMenu>,
    /// The accounts you can switch between.
    pub accounts: crate::accounts::Saved,
    /// The account of the running session (None in the demo or logged out).
    pub account: Option<Id>,
    /// The running session's token (for Ctrl+R).
    token: Option<String>,
    /// Counts sessions: events of a replaced one are ignored (see `Command::Login`).
    session: u64,
    /// When the login page last handed over a login (see `login_ended`).
    login_handed_at: Option<Instant>,
    /// The login page was opened by "Add an account" (closing it goes back).
    pub adding_account: bool,
    /// The "Manage Accounts" window.
    pub manage_accounts: Option<crate::ui::switch_accounts::ManageAccounts>,
    /// Quick switcher ("Find or start a conversation").
    pub switcher: Option<crate::ui::switcher::Switcher>,
    /// Channels opened lately, newest first (the quick switcher's "Previous
    /// Channels").
    pub channel_history: Vec<Id>,
    /// Searches made, per server or DM (see `ui::search`).
    pub search_history: Vec<(Id, Vec<String>)>,
    /// The embedded Discord login page, while open.
    pub login_view: Option<crate::login_view::LoginView>,
    /// The warning about account locks beside the login page.
    pub lock_window: Option<LockWindow>,
    /// The AI apps that use RustCord, and what they want.
    pub mcp: crate::mcp::State,
    /// The last thing you did that Discord has ended logins right after.
    pub risky: Option<(Instant, Risky)>,
    /// What Discord wants done before it takes a request (`ui/checks.rs`).
    pub checks: crate::ui::checks::Checks,
    /// What Discord says about the account itself.
    pub account_alerts: crate::ui::account_alerts::AccountAlerts,
    /// Held while there is a video to watch (see `screens_on.rs`).
    pub screens_on: Option<crate::screens_on::ScreensOn>,
    /// `LocalPrefs::opengl` as it was when RustCord started, which it goes by.
    pub started_with_opengl: bool,
    /// When the login page opened (dev aid `RUSTCORD_DEV_VIEW=login-done`).
    pub login_opened_at: Option<Instant>,
    /// Login page after a successful login: hidden, destroyed a bit later.
    pub retired_login_view: Option<(crate::login_view::LoginView, Instant)>,
    /// The "Invite to Group DM" / "Add Friends to DM" dialog.
    pub group_invite: Option<crate::ui::group_dm::GroupInvite>,
    /// The "Leave '<group>'" confirmation dialog.
    pub group_leave: Option<crate::ui::group_dm::LeaveGroup>,
    pub group_admin: Option<crate::ui::group_dm::GroupAdmin>,
    /// People being added to a group DM, until Discord answers.
    pub group_adds: Vec<Id>,
    /// How many 100-member windows RustCord has subscribed to, per channel.
    pub member_windows: HashMap<Id, usize>,
    /// Pinned messages popout: (channel, anchor, loaded result).
    pub pins: Option<(Id, Pos2, Option<Result<Vec<Message>, String>>)>,
    /// Frame the pins popout opened on (so that click doesn't close it).
    pub pins_opened: u64,
    /// Where the open popout's next page of pins starts (the last pin's
    /// `pinned_at`) while Discord says there are more, whether it is being
    /// fetched, and whether it didn't load (then only its button asks again).
    pub pins_next: Option<String>,
    pub pins_loading: bool,
    pub pins_failed: bool,
    /// The "pin / unpin this message?" question, while it is up.
    pub pin_confirm: Option<crate::features::PinConfirm>,
    /// Discord's "Accept friend request?" about this person (a stranger's
    /// request: no mutual friends or small servers), while it is up.
    pub stranger_confirm: Option<Id>,
    /// The "Add / Change Friend Nickname" dialog, while it is up.
    pub friend_nickname: Option<crate::ui::friend_nickname::FriendNickname>,
    pub person_look: Option<crate::ui::person_look::LookDialog>,
    /// PinDMs: a group's menu and dialog.
    pub pin_dms: crate::ui::pin_dms::PinDms,
    /// A voice channel's "Set a channel status" dialog, while it is up.
    pub voice_status: Option<crate::ui::voice_status::VoiceStatusEditor>,
    /// People with a friend-list change queued or on its way (see
    /// `backend::relationship_queue`): their buttons wait.
    pub relationship_busy: std::collections::HashSet<Id>,
    /// The message Speak Message is reading out, and the speech process.
    pub speaking: Option<(Id, std::process::Child)>,
    /// /tts messages waiting to be read aloud, in order (Discord queues
    /// them rather than cutting one off).
    pub tts_queue: std::collections::VecDeque<(Id, Id)>,
    /// Dev aid (`RUSTCORD_DEV_VIEW=wave-big:<user>` / `wave-pill:<user>`):
    /// that DM shows the "Wave to …" prompt in that form, and waving only
    /// shows a toast.
    pub dev_wave: Option<(Id, bool)>,
    /// The header's Threads popout: (channel, anchor, frame opened).
    pub threads_popout: Option<(Id, Pos2, u64)>,
    /// A thread open beside its channel ("Open threads in split view").
    pub thread_panel: Option<Id>,
    pub thread_ui: crate::ui::thread::ThreadUi,
    /// Text and code attachments' previews (their first 50 KB).
    pub text_previews: crate::ui::text_preview::TextPreviews,
    /// Spotify links' player pages, for their cards.
    pub spotify_pages: crate::ui::spotify_card::SpotifyPages,
    /// Each channel's older threads for the Threads popout, this session.
    pub older_threads: HashMap<Id, crate::features::OlderThreads>,
    /// The forum channel that's open: its posts, filters and New Post form.
    pub forum: crate::ui::forum::ForumState,
    /// Markdown `**bold**` is drawn semibold (600) instead of bold (700)
    /// while this is set: Discord's weight for embed titles and field names.
    pub markup_semibold: std::cell::Cell<bool>,
    /// Set while a message's text is drawn to end its last line with
    /// "(edited)"; still set afterwards if the text didn't end in a line.
    pub edited_suffix: std::cell::Cell<bool>,
    /// Set while a message's text is drawn with FakeNitro's links as emoji
    /// (see `ui::fake_nitro`).
    pub fake_nitro_text: std::cell::RefCell<Option<crate::ui::fake_nitro::FakeText>>,
    /// Set when a line of markdown wrapped onto a second row (an embed
    /// whose text wraps is as wide as it can be).
    pub markup_wrapped: std::cell::Cell<bool>,
    /// The widest a chat row's pictures could be drawn this frame (see
    /// `attachments_ui`), for decoding the ones ahead of the scroll.
    pub picture_w: std::cell::Cell<f32>,
    /// The bot button / select / form whose answer RustCord is waiting for.
    pub interaction: Option<crate::ui::interactions::PendingInteraction>,
    /// The message under which "This interaction failed" shows.
    pub interaction_failed: Option<Id>,
    /// A form (modal) an app opened.
    pub bot_modal: Option<crate::ui::interactions::BotModal>,
    /// The open select menu of a message, by where it is drawn.
    pub open_select: Option<egui::Id>,
    /// What you picked in an app's menu, by message and menu: shown until the
    /// app changes the message or doesn't answer, as in Discord's client.
    pub menu_picks: HashMap<(Id, String), Vec<discord::model::SelectOption>>,
    pub search_input: String,
    /// The list of filters under the search box.
    pub search_suggest: crate::ui::search::SearchSuggest,
    /// Back / forward navigation history (title bar arrows).
    pub nav_back: Vec<NavEntry>,
    pub nav_forward: Vec<NavEntry>,
    pub nav_current: Option<NavEntry>,
    /// Chat tabs pinned next to the title bar's back/forward arrows.
    pub chat_tabs: Vec<crate::features::ChatTab>,
    /// Recent mentions popout (title bar inbox): anchor + result.
    pub inbox: Option<crate::ui::inbox::Inbox>,
    pub inbox_opened_frame: u64,
    /// Bookmarks and reminders (see saved.rs).
    pub saved: crate::saved::Saved,
    /// The Translate plugin's translations, made on this PC (see translate.rs).
    pub translator: crate::translate::Translator,
    /// Discord refused a save over its limit: the dialog (true: reminders).
    pub saved_limit: Option<bool>,
    /// Favorites was full: the limit it hit (`ui::favorites`).
    pub favorites_limit: Option<usize>,
    /// The open Favorites menu: which, where, the frame it opened on.
    pub favorites_menu: Option<(crate::ui::favorites::FavMenu, egui::Pos2, u64)>,
    pub favorites_dialog: Option<crate::ui::favorites::FavDialog>,
    /// The channel whose topic is open in full ("Channel Topic").
    pub topic_dialog: Option<Id>,
    /// The next message sent here is read aloud to everyone (/tts).
    pub tts_next: Option<Id>,
    pub stage_ui: crate::ui::stage::StageUi,
    /// Rules screening, join applications and verification notices.
    pub gate: crate::ui::gate::GateUi,
    /// Pending Applications in the rail and an application's page.
    pub applications: crate::ui::applications::ApplicationsUi,
    /// Discord refused a Favorites change: its "Something went wrong".
    pub favorites_failed: bool,
    /// Friends picked for Favorites whose DM is being opened (and where to).
    pub pending_favorite_dms: Vec<(Id, Option<Id>)>,
    /// A channel move waiting on "Sync permissions?": server, channel, new
    /// category, the new order.
    pub permission_sync: Option<(Id, Id, Option<Id>, Vec<Id>)>,
    /// GIF picker: (search text, results for that search).
    pub gif_picker: Option<crate::features::GifPicker>,
    /// Trending GIFs from the last fetch (the Trending page shows them at once).
    pub gif_trending: Option<Vec<discord::model::Gif>>,
    /// Answers to `api()` calls by tag, and the tags still in flight.
    pub api_results: HashMap<String, Result<Value, String>>,
    pub api_pending: HashSet<String>,
    /// Tags asked for again with `api_refresh`: a failed answer leaves the
    /// one on screen.
    pub api_refreshing: HashSet<String>,
    /// What has been asked about each profile (see [`Self::want_profile`]).
    pub profile_asked: HashMap<(Id, Option<Id>), ProfileAsked>,
    /// Whose profile the panel beside the open DM shows, once it has come up.
    pub dm_panel_of: Option<Id>,
    /// The page requests are said to come from (see `open_page`).
    pub page_noted: crate::open_page::OpenPage,
    /// User panel mic / headphone buttons.
    pub self_mute: bool,
    pub self_deaf: bool,
    /// "Set a custom status" dialog: the status being written.
    pub custom_status_dialog: Option<discord::settings_proto::CustomStatus>,
    /// Discord's "Reactions" dialog (who reacted with what).
    pub reactions_dialog: Option<crate::ui::reactions::ReactionsDialog>,
    pub message_confirm: Option<(Id, Id, crate::ui::reactions::MessageConfirm)>,
    /// Rencord's FakeMessage: the open creation dialog and incoming-call screen.
    pub fake_modal: Option<crate::ui::fake_message_ui::FakeModal>,
    pub fake_incoming: Option<crate::ui::fake_message_ui::FakeIncoming>,
    /// In-app image / avatar viewer.
    pub viewer: Option<crate::features::Viewer>,
    /// Server cards for server tags, by server.
    pub guild_profiles: HashMap<Id, Result<discord::model::GuildProfile, String>>,
    /// Open server-tag popout: (server, where, frame it opened).
    pub tag_popout: Option<(Id, Pos2, u64)>,
    /// "Adopt this server's tag" modal (server dropdown → Server Tag).
    pub tag_adopt: Option<crate::ui::tag_adopt::TagAdopt>,
    /// Open sticker popout (a sticker in a message was clicked).
    pub sticker_popout: Option<crate::features::StickerPopout>,
    /// "Notification Sound…" of a person, channel or server.
    pub sound_dialog: Option<crate::ui::notify_sounds::SoundDialog>,
    /// The last few of your own message sounds, read from their files.
    pub sound_files: Vec<(String, std::sync::Arc<[u8]>)>,
    /// An emoji's popout (clicked in a message).
    pub emoji_popout: Option<crate::ui::emoji_popout::EmojiPopout>,
    /// Who has a role, beside its mention.
    pub role_popout: Option<crate::ui::role_popout::RolePopout>,
    /// The window under a profile's +, for one more role.
    pub add_role: Option<crate::ui::profile_roles::AddRole>,
    /// When Discord was last asked who has a role (server, role).
    pub role_members_asked: HashMap<(Id, Id), Instant>,
    /// Server name dropdown: (server, frame it opened).
    pub server_menu: Option<(Id, u64)>,
    /// The member right-click menu and the moderation dialogs (kick, ban, timeout…).
    pub moderation: crate::ui::moderation::ModState,
    /// The server icon's right-click menu: server, where, frame it opened.
    pub guild_menu: Option<(Id, egui::Pos2, u64)>,
    /// A server folder's right-click menu: folder id, where, frame it opened.
    pub folder_menu: Option<(u64, egui::Pos2, u64)>,
    /// A server channel's right-click menu: (channel, where, frame opened).
    pub channel_menu: Option<(Id, egui::Pos2, u64)>,
    /// The right-click menu of the channel list's empty space: (server,
    /// where, frame opened).
    pub channel_list_menu: Option<(Id, egui::Pos2, u64)>,
    /// A dialog opened from a server menu (Notification Settings, Privacy…).
    pub guild_dialog: Option<crate::ui::guild_menu::GuildDialog>,
    /// Folder Settings (a server folder's name and colour), while open.
    pub folder_dialog: Option<crate::ui::guild_menu::FolderDialog>,
    /// A dialog from the server menu / channel gear.
    pub server_dialog: Option<crate::features::ServerDialog>,
    /// Discord's "Add a Server" dialog (create one or join by invite), while open.
    pub add_server: Option<crate::ui::add_server::AddServer>,
    /// A server just created or joined: opened once the gateway delivers it.
    pub open_when_joined: Option<Id>,
    /// Invites in messages: their cards' lookups, clicked invite links and
    /// the invite window.
    pub invites: crate::invites::Invites,
    /// Gift links in messages: their cards' lookups, claims and the gift window.
    pub gifts: crate::gifts::Gifts,
    /// Discover (Discord's server discovery) while it's open.
    pub discover: Option<crate::ui::discover::Discover>,
    /// Discover's server lists and the server being previewed from it.
    pub discovery: crate::ui::discover::Discovery,
    /// This gateway session's ID (READY), which Discord's client sends when
    /// accepting an invite.
    pub gateway_session: Option<String>,
    /// This login's hash in Settings → Devices (READY, AUTH_SESSION_CHANGE).
    pub auth_session: Option<String>,
    /// Discord's "Invite friends to …" modal, while open.
    pub invite: Option<crate::ui::invite::InviteModal>,
    /// Home → Message Requests page is showing (instead of Friends).
    pub requests_open: bool,
    /// Message Requests page: "Spam" tab instead of "Requests".
    pub requests_spam: bool,
    /// The request opened in the panel on the right of Message Requests.
    pub request_preview: Option<Id>,
    /// Home → Nitro Home / Shop / Quests page showing (instead of Friends).
    pub store_page: Option<crate::features::StorePage>,
    pub quests: Option<Result<discord::commerce::QuestList, String>>,
    /// Orbs balance (Quests' currency).
    pub orbs: Option<u64>,
    /// The Quests page: its tab, what's open on it and what it waits for.
    pub quest_page: crate::ui::quests::QuestPage,
    pub shop: Option<Result<discord::commerce::Shop, String>>,
    /// Your subscriptions, as `ui::nitro` last loaded them (Nitro Home,
    /// and whether custom emoji are yours to use).
    pub nitro: Option<Result<Vec<discord::commerce::Subscription>, String>>,
    /// When RustCord last had Discord look for perks it hasn't granted yet
    /// (see `ui::nitro`).
    pub nitro_perk_sync: Option<std::time::Instant>,
    /// A video quest playing in the in-app player.
    pub quest_video: Option<crate::quest_video::QuestVideo>,
    /// The voice channel you are in (or joining).
    pub voice: Option<crate::voice_call::VoiceSession>,
    /// DM / group DM calls Discord told RustCord about (CALL_CREATE / CALL_UPDATE), by channel.
    pub calls: std::collections::HashMap<Id, crate::voice_call::DmCall>,
    /// A call you started: ring the others once your side is connected.
    pub ring_when_connected: Option<Id>,
    /// A video call you started (the DM header's camera button): turn the
    /// camera on once your side is connected.
    pub camera_when_connected: Option<Id>,
    /// The call the last run closed in, offered by the "Reconnect" notice.
    pub last_call: Option<crate::ui::voice_notice::LastCall>,
    /// The call `last-call.json` holds now.
    pub last_call_saved: Option<crate::ui::voice_notice::LastCall>,
    /// The notice about a microphone that gives no sound.
    pub mic_notice: crate::ui::mic_notice::MicNotice,
    /// A call you want to start with someone who isn't your friend, and whether
    /// it should ring: waiting for Discord to say if they can be called.
    pub call_check: Option<(Id, bool)>,
    /// They can't, because they aren't your friend: the "Start Call" window
    /// about them is open.
    pub call_refused: Option<Id>,
    /// Incoming calls you dismissed here (their popup stays away).
    pub dismissed_calls: std::collections::HashSet<Id>,
    pub call_popout: Option<Box<crate::ui::call_popout::CallPopout>>,
    /// Voice & Video preferences, device list, mic test and call view menus.
    pub voice_ui: crate::voice_call::VoiceUi,
    /// The soundboard picker, the servers' sounds and sounds waiting to play.
    pub soundboard: crate::ui::soundboard::Soundboard,
    /// Whether Rencord's DoNotTrack was on when last looked at (see `do_not_track_tick`).
    pub do_not_track_was: bool,
    /// Games' Rich Presence by connection: (application ID, activity).
    pub rpc_activities: std::collections::BTreeMap<u64, (String, serde_json::Value)>,
    /// The games that can be told which party to join, by connection.
    pub joinable_games: std::collections::BTreeMap<u64, Id>,
    /// The friend's party you're joining (see `crate::game_join`).
    pub joining_game: Option<crate::game_join::Joining>,
    /// What RustCord last put in your presence, so it's only re-sent when it changes.
    pub rpc_sent: Option<Vec<(String, serde_json::Value)>>,
    /// When games' activities last went out (see `sync_rpc_presence`), and when a
    /// change held back by that limit is due.
    pub rpc_sends: std::collections::VecDeque<Instant>,
    pub rpc_due: Option<Instant>,
    /// CustomRPC's activity as built from the plugin's settings, and what was
    /// last sent to the backend (None: nothing to show).
    pub custom_rpc_built: Option<serde_json::Value>,
    pub custom_rpc_sent: Option<serde_json::Value>,
    /// When settings being typed are put in the presence (CustomRPC's, MusicRichPresence's).
    pub custom_rpc_due: Option<Instant>,
    pub music_presence_due: Option<(rencord::plugins::music_rich_presence::Config, Instant)>,
    /// Detect Running Games (Settings → Experimental) and Registered Games.
    pub games: crate::games::Games,
    /// Whose Recent Activity the full profile last asked for, and when.
    pub outbox_asked: Option<(Id, Instant)>,
    /// Rencord's AutoDNDWhilePlaying already dealt with the game running now.
    pub auto_status_seen: bool,
    /// When it last tried to put your status back.
    pub auto_status_tried: Option<Instant>,
    /// You share your screen with Rencord's StreamerModeOnStream on.
    pub streamer_mode_streaming: bool,
    /// Rencord's HideChatsOnStream: the chats it covers now.
    pub covers: crate::ui::ChatCovers,
    /// When Spotify was last looked at (for "Listening to Spotify").
    pub spotify_at: Option<Instant>,
    /// What the backend was last told about "Listening to SoundCloud" (None:
    /// to be told again, as after a new session).
    pub soundcloud_sent: Option<bool>,
    /// What the backend was last told about MusicRichPresence (None: to be
    /// told again after a new session; Some(None): off or unconfigured).
    pub music_presence_sent: Option<Option<rencord::plugins::music_rich_presence::Config>>,
    /// First message of each message request.
    pub request_previews: HashMap<Id, Message>,
    pub add_friend_input: String,
    /// Add Friend's "Personalize your request" note (up to 120 characters).
    pub add_friend_note: String,
    /// Games (applications) for Game Collection, and which are being fetched.
    pub apps: HashMap<Id, discord::model::AppInfo>,
    pub apps_wanted: std::cell::RefCell<HashSet<Id>>,
    /// Profiles pressed on this frame (fetched ahead of the click).
    pub profiles_wanted: std::cell::RefCell<Vec<(Id, Option<Id>, ProfilePlace)>>,
    /// Users whose badges (Discord's badge API) were asked for while drawing.
    pub badges_wanted: std::cell::RefCell<Vec<Id>>,
    /// The "Your badges" window.
    pub badge_window: Option<crate::ui::badges::BadgeWindow>,
    /// The Christmas greeting is up.
    pub christmas: bool,
    /// The countdown to 2027 and its greeting (`ui::new_year`).
    pub new_year: crate::ui::new_year::NewYear,
    /// The "What's New" window is up (`ui::whats_new`).
    pub whats_new: bool,
    /// The RustCord team's message (`team_message`), when one was sent that is in the bar though
    /// not for everyone, one being tried out here only, one that asks, and the page that sends
    /// one.
    pub team_messages: crate::team_message::Mailbox,
    pub team_bar: u64,
    pub team_test: Option<std::sync::Arc<crate::team_message::TeamMessage>>,
    pub team_question: crate::ui::team_message::Question,
    pub team_desk: crate::team_message::send::Desk,
    /// The settings backup "Restore these settings?" asks about, and in words
    /// what it would turn on.
    pub restoring: Option<(crate::backup::Backup, Vec<String>)>,
    /// Your Nitro client theme's colours (from the account settings).
    pub client_theme: crate::features::AccountTheme,
    /// Settings → Account: a username / email / password change in progress.
    pub account_edit: crate::features::AccountEdit,
    /// User Settings → Profiles.
    pub profile_editor: crate::ui::profile_editor::ProfileEditor,
    /// Your Discord settings (settings-proto), for Settings to read and change.
    pub account_proto: discord::settings_proto::RawSettings,
    /// The main window (0 until it exists), and what its taskbar badge shows.
    pub(crate) hwnd: isize,
    badge: crate::tray::Badge,
    badge_at: Option<Instant>,
    /// The window had a taskbar button when the badge was last looked at.
    badge_button: bool,
    /// Something is unread, as the badge counts it (also while the window,
    /// in the tray, has no button for the badge).
    anything_unread: bool,
    /// What the tray icon and its menu show.
    tray_state: crate::tray::TrayState,
    /// Rencord's RelationshipNotifier: what you had when last looked at.
    pub(crate) social: crate::social_watch::SocialWatch,
    /// Windows' light / dark mode, looked at every few seconds while followed.
    device_theme_at: Option<Instant>,
    /// The RGB colour choice's place on the hue wheel (see `rgb.rs`).
    rgb: crate::rgb::Clock,
    /// The notification-area icon's picks (Open, About, Reset, Restart, Quit).
    tray: Option<std::sync::mpsc::Receiver<crate::tray::TrayAction>>,
    /// Whether the tray icon is actually on screen (a Linux panel can restart).
    tray_usable: bool,
    /// Linux: started minimized before the desktop showed notification-area
    /// icons, so the window waits minimized and goes there once it does.
    #[cfg(target_os = "linux")]
    tray_when_up: bool,
    /// The window is hidden in the notification area.
    window_hidden: bool,
    /// Started at sign-in with "Start RustCord minimized" (Windows): the
    /// window goes to the tray once eframe has shown it (see `update`).
    start_minimized: bool,
    /// The window's size while it was last shown (see `raw_input_hook`).
    laid_out_at: Option<egui::Rect>,
    /// RustCord is quitting for real (the tray's Quit, a restart, another
    /// RustCord asking it to): the window's close isn't turned into a trip
    /// to the tray.
    quitting: bool,
    /// Where the window was last closed (`window.json`), and later where it
    /// was when it went to the tray; written again on exit.
    window_file: Option<std::path::PathBuf>,
    window_place: Option<crate::window_place::Placement>,
    /// Automatic updates (an installed copy on Windows only).
    pub updater: Option<crate::updater::Updater>,
    /// Discord's "Briefly leave voice?" before restarting into an update.
    pub update_confirm: bool,
    /// Settings → About's question before going back a version.
    pub update_back: bool,
    /// The version "Check for Updates" found that you said no to.
    pub update_declined: Option<String>,
    /// The version "Update Now" is fetching: RustCord restarts into it.
    pub updating: Option<String>,
    /// Windows 11 corner rounding asked for (once the window exists).
    corners_rounded: bool,
    /// The see-through window last asked for (wanted, dark tint, stays
    /// see-through unfocused, material), so the system is asked again only
    /// when one of them changes.
    backdrop_asked: Option<(bool, bool, bool, crate::backdrop::Material)>,
    /// When its tint was last checked (`backdrop::keep_tint`).
    backdrop_checked: Option<Instant>,
    /// The window is see-through now (the macOS UI theme, or a theme made
    /// for a see-through window, where the system can).
    see_through: bool,
    /// The window has Windows' own title bar and frame (see window_frame.rs).
    pub native_frame: bool,
    /// The start-up look at where the graphics driver draws the window.
    frame_check: Option<crate::window_frame::Check>,
    /// Identifies the frame check and graphics driver for the saved result.
    frame_check_key: String,
    pub apps_requested: HashSet<Id>,
    /// Channel the pointer is resting on, and since when (message prefetch).
    pub hover_prefetch: Option<(Id, Instant)>,
    pub perf: Perf,
    /// Settings → Performance → Process Viewer: what it has sampled.
    pub process_viewer: crate::ui::process_viewer::ProcessViewer,
    pub ram_board: crate::ui::ram_board::RamBoard,
    /// Says who joins and leaves the call (Rencord's VcNarrator).
    pub narrator: crate::narrator::Narrator,
    /// The game that was in front last, and its program's file name (Game Mode).
    game_front: Option<(isize, Option<String>)>,
    /// Settings → Experimental → Request Log's window.
    pub request_log: crate::ui::request_log::RequestLog,
    /// Settings → Experimental → Spam Warnings: the cards showing.
    pub spam_warnings: crate::ui::spam_warnings::SpamWarnings,
    /// "Join voice?" / "Leave voice?" about people you blocked or ignored.
    pub voice_warning: crate::ui::voice_warning::VoiceWarning,
    /// The SpotifyControls plugin's player.
    pub spotify_panel: crate::ui::spotify_player::SpotifyPanel,
    /// USRBG plugin: its banner list, whether it's loading, and whether the
    /// last attempt failed (until the plugin is toggled again).
    usrbg: Option<rencord::plugins::usrbg::Data>,
    usrbg_loading: bool,
    usrbg_failed: bool,
    /// "Leaving RustCord": a link to a non-Discord site, waiting for an answer.
    pub leaving: Option<crate::ui::leaving::Leaving>,
    /// Whether the system still opens `discord://` links in RustCord was
    /// looked at, and who opened them before, once that is known.
    links_checked: bool,
    pub eggs: crate::ui::easter_eggs::Eggs,
    links_before: Option<std::sync::mpsc::Receiver<Option<String>>>,
    /// FakeNitro's "Hold on!": a message or edit waiting for an answer.
    pub fake_nitro_ask: Option<crate::ui::fake_nitro::Ask>,
    /// FakeNitro: an animated sticker being made into a GIF to send.
    pub fake_nitro_gif: Option<crate::ui::fake_nitro::StickerGif>,
    /// VoiceMessages: the microphone button's recording, while there is one.
    pub voice_messages: crate::voice_message::VoiceMessages,
    /// Following an announcement channel: Discord's Follow window.
    pub follow: Option<crate::ui::follow::Follow>,
    /// "Your badges" window: (badges, selected).
    pub badges_view: Option<(Vec<discord::model::ProfileBadge>, usize)>,
    /// Search results panel: (query, None while loading, or the result).
    pub search: Option<(String, Option<Result<(u64, Vec<Message>), String>>)>,
    /// What that search asked Discord for (its page and order).
    pub search_sent: Option<crate::ui::search::SearchSent>,
    /// The results' order picked last (Discord's Sort menu).
    pub search_sort: discord::http::SearchSort,
    /// Discord's search Filters window, while it's open.
    pub search_filters: Option<crate::ui::search::SearchFilters>,
    /// The server or DM the search box and its results belong to, and the
    /// searches left behind in others: each comes back with its place.
    pub search_at: Option<Id>,
    pub searches_left: Vec<crate::ui::search::SearchLeft>,
    pub profiles: HashMap<(Id, Option<Id>), Result<discord::model::UserProfile, String>>,
    /// [`Self::profiles`] in the order they came, for [`PROFILES_KEPT`].
    profile_order: std::collections::VecDeque<(Id, Option<Id>)>,
    /// What the RustCord registry said about people (the RustCord badge),
    /// kept on disk between runs (`registry::Known`).
    pub registry: HashMap<Id, crate::registry::Known>,
    /// Since when [`Self::registry`] has answers not yet on disk.
    registry_unsaved: Option<Instant>,
    /// Seconds between hellos the registry last asked for: also how long a
    /// RustCord user's answer is kept, and (doubled) how long they count as online.
    pub registry_every: u64,
    /// Users whose badge was wanted while drawing, and when each was last asked about.
    pub registry_wanted: std::cell::RefCell<Vec<Id>>,
    pub registry_asked: HashMap<Id, Instant>,
    /// The account the registry loop runs for.
    pub registry_for: Option<Id>,
    /// What the registry loop was last started with: (sharing, Invisible).
    pub registry_sent: (bool, bool),
    /// Listen Along: (whose Spotify, the track RustCord last started).
    pub listen_along: Option<(Id, String)>,
    /// Go Live: your stream, the ones you watch, the screen picker.
    pub go_live: Option<crate::golive::GoLive>,
    /// Your camera (see camera.rs).
    pub camera: crate::camera::CameraState,
    pub watching: Vec<crate::golive::Watching>,
    pub share_picker: Option<crate::golive::SharePicker>,
    pub golive_ui: crate::golive::GoLiveUi,
    /// Your full profile's server tag dropdown: where it opens.
    pub tag_picker: Option<Pos2>,
    /// A profile's open "More" menu.
    pub profile_more: Option<crate::ui::ProfileMore>,
    /// Discord's report window, and what it was asked for while Discord
    /// hasn't sent the form yet (the request, and what is reported).
    pub report: Option<crate::ui::report::Report>,
    pub report_asked: Option<(String, crate::ui::report::About)>,
    /// "Remove Friend" picked on a profile, waiting for its confirmation:
    /// (who, their username).
    pub remove_friend: Option<(Id, String)>,
    /// The in-game overlay (User Settings > Game Overlay); nothing runs
    /// while it is off or no game is in front.
    pub overlay: crate::overlay::Overlay,
    /// Game Mode and the tray's memory saving (Settings → System).
    pub hibernate: crate::hibernate::State,
    /// Which heavy things are open, to hand back what each took once it
    /// closes (see `decompress`).
    decompress: crate::decompress::Tracker,
    /// Server Settings was on screen last frame (for `decompress`).
    pub server_settings_shown: bool,
}

/// What `main` starts before the window exists: the saved accounts are read
/// and the active one's session starts connecting (and its snapshot loading),
/// so the account is on screen as soon as the window is.
pub struct Launch {
    accounts: crate::accounts::Saved,
    /// The account and token of the session already started.
    session: Option<(Id, String)>,
}

/// The number of the session a launch starts (see `Command::Login`).
const LAUNCH_SESSION: u64 = 1;

impl Launch {
    pub fn begin(backend: &Backend, demo: bool) -> Self {
        if demo {
            return Self { accounts: Default::default(), session: None };
        }
        crate::cache::keep_device();
        let accounts = crate::accounts::Saved::load();
        let session = accounts.active.and_then(|id| Some((id, crate::accounts::token(id)?)));
        if let Some((id, token)) = &session {
            log::info!("login: connecting with the saved login {}", crate::accounts::token_tag(token));
            backend.send(Command::Login { session: LAUNCH_SESSION, account: Some(*id), token: token.clone() });
        }
        Self { accounts, session }
    }
}

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// The tag of a request that reopens an archived thread, before its id.
const REOPEN_TAG: &str = "thread-reopen:";

/// What [`own_tag`]'s tags start with.
const OWN_TAG: &str = "own:";

/// A tag no other request has, for what may be given up and begun again
/// while the answer is still on its way: see `RustCord::api_forget`.
pub(crate) fn own_tag(what: &str) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNT: AtomicU64 = AtomicU64::new(0);
    format!("{OWN_TAG}{what}:{}", COUNT.fetch_add(1, Ordering::Relaxed))
}

/// How a command reports that it couldn't be sent.
fn not_sent(command: Command, error: &str) -> Option<Event> {
    let error = error.to_owned();
    Some(match command {
        Command::Edit { channel, id, .. } => Event::MessageChanged { channel, msg: id, deleted: false, error: Some(error) },
        Command::Delete { channel, id } => Event::MessageChanged { channel, msg: id, deleted: true, error: Some(error) },
        Command::React { channel, msg, emoji, add, burst, .. } => Event::ReactFailed { channel, msg, emoji, add, burst, error },
        Command::Pin { channel, msg, pinned } => Event::PinFailed { channel, msg, pinned, error },
        Command::Api { tag, .. } => Event::Api { tag, result: Err(error) },
        _ => return None,
    })
}

/// The nonce of a new message or command, made as Discord's web client makes
/// one: the id of this moment, and for several in one millisecond a count.
pub fn new_nonce() -> Id {
    static LAST: std::sync::Mutex<(u64, u64)> = std::sync::Mutex::new((0, 0));
    let now = now_ms();
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    *last = if last.0 == now { (now, last.1 + 1) } else { (now, 0) };
    Id(Id::from_timestamp_ms(now).0 | (last.1 & 0xFFF))
}

impl RustCord {
    pub fn new(cc: &eframe::CreationContext, demo: bool, backend: Backend, launch: Launch) -> Self {
        crate::diagnostics::trim_after_graphics_setup();
        voice::set_takes_nv12(crate::live_picture::takes_nv12());
        backend.attach(cc.egui_ctx.clone());
        egui_extras::install_image_loaders(&cc.egui_ctx);
        crate::net_images::NetImages::install(&cc.egui_ctx);
        crate::net_images::LruTextures::install(&cc.egui_ctx);
        crate::net_images::FastImages::install(&cc.egui_ctx);
        crate::video::install(&cc.egui_ctx);
        crate::hotkey::install(&cc.egui_ctx);
        crate::emoji::install_text_emoji(&cc.egui_ctx);
        style::install_fonts(&cc.egui_ctx);
        crate::discord_fonts::fetch_missing(&cc.egui_ctx);
        style::use_system_scroll_speed(&cc.egui_ctx);
        crate::spellcheck::install(&cc.egui_ctx);

        let config_dir = crate::paths::config_dir();
        let mut rencord = Rencord::load_as(config_dir.as_ref().map(|d| d.join("rencord.json")), crate::safe_mode::on());
        if crate::safe_mode::on() {
            // (The theme and QuickCSS stay saved, see `Rencord::save`.)
            rencord.pause_theme();
        }
        let frequent = crate::features::load_frequent(config_dir.as_deref());
        let blocked_notice = !config_dir.as_ref().is_some_and(|d| d.join("blocked-notice-dismissed").exists());
        let expanded_folders = crate::features::load_open_folders(config_dir.as_deref());
        let prefs = crate::features::load_prefs(config_dir.as_deref());
        let last_call = if demo { None } else { crate::ui::voice_notice::load(config_dir.as_deref()) };
        crate::emoji::set_skin_tone(prefs.skin_tone);
        crate::emoji::set_style(prefs.emoji_style);
        crate::features::apply_zoom(&cc.egui_ctx, prefs.zoom);
        crate::features::own_zoom_keys(&cc.egui_ctx);
        crate::features::apply_prefs(&prefs);
        if !prefs.app_icon.is_default() {
            crate::tray::set_app_icon(0, prefs.app_icon.spec());
        }
        if !demo {
            crate::desktop_icon::at_start(prefs.app_icon.spec());
        }
        if prefs.home_shows_icon {
            crate::ui::home_button::show_icon(&cc.egui_ctx, Some(prefs.app_icon.spec()));
        }
        // Kept from the last run, like Discord's MediaEngineStore.
        let (self_mute, self_deaf) = (prefs.self_mute, prefs.self_deaf);
        let Launch { accounts, session } = launch;
        let nav = crate::features::load_nav(crate::features::nav_file(session.as_ref().map(|(id, _)| *id)).as_deref());
        let tray = crate::tray::start(cc.egui_ctx.clone());
        let tray_usable = tray.is_some();
        let window_file = crate::window_place::file(demo);
        let window_place = crate::window_place::load(window_file.as_deref());
        let gpu = eframe::graphics();
        if !gpu.is_empty() {
            log::info!("graphics: {gpu}");
        }
        // As main.rs made the window.
        let native_frame = cfg!(windows) && prefs.windows_title_bar == Some(true);
        let started_with_opengl = prefs.opengl;
        // Recheck drivers previously cleared by PrintWindow alone (#440).
        let frame_check_key = format!("screen: {gpu}");
        let check_frame = cfg!(windows) && prefs.windows_title_bar.is_none() && !gpu.is_empty() && prefs.frame_checked != frame_check_key;
        let frame_check = (check_frame || crate::diagnostics::dev_var_os("RUSTCORD_DEV_FRAME_SHIFT").is_some()).then(crate::window_frame::Check::soon);

        let invites = crate::invites::Invites::new(prefs.invite_lookup_failures.clone(), crate::ui::invite_card::wall_ms());
        let team_messages = crate::team_message::Mailbox::new(prefs.team_messages, prefs.team_message_seen);
        let updater = crate::updater::Updater::start(&cc.egui_ctx, prefs.announce_updates, team_messages.clone());
        let mut app = Self {
            ctx: cc.egui_ctx.clone(),
            backend,
            demo,
            screen: Screen::Login,
            conn: ConnState::Offline,
            login: LoginState::default(),
            store: Store::default(),
            theme: Theme::default(),
            theme_css: String::new(),
            theme_report: None,
            theme_status: String::new(),
            theme_input: rencord.theme.source.clone().unwrap_or_default(),
            quick_css_input: rencord.theme.quick_css.clone(),
            theme_extra: ThemeExtra::default(),
            plugin_search: Default::default(),
            rencord,
            better_sessions: Default::default(),
            current_guild: None,
            current_channel: None,
            last_channel: nav.as_ref().map(|n| n.last_channel.iter().copied().collect()).unwrap_or_default(),
            channel_scroll: nav.as_ref().map(|n| n.channel_scroll.iter().copied().collect()).unwrap_or_default(),
            channel_scroll_restored: HashSet::new(),
            channel_scroll_pending: None,
            collapsed: nav.as_ref().map(|n| n.collapsed.iter().copied().collect()).unwrap_or_default(),
            collapsed_synced: HashSet::new(),
            voice_names_hidden: nav.as_ref().map(|n| n.voice_names_hidden.iter().copied().collect()).unwrap_or_default(),
            threads_hidden: nav.as_ref().map(|n| n.threads_hidden.iter().copied().collect()).unwrap_or_default(),
            voice_all_shown: nav.as_ref().map(|n| n.voice_all_shown.iter().copied().collect()).unwrap_or_default(),
            channel_history: nav.as_ref().map(|n| n.channel_history.clone()).unwrap_or_default(),
            search_history: nav.as_ref().map(|n| n.search_history.clone()).unwrap_or_default(),
            fold_save_at: None,
            scroll_marks: Default::default(),
            message_motion: Default::default(),
            chat_cache: Default::default(),
            unconfirmed: Vec::new(),
            reopening: Vec::new(),
            relationship_undo: HashMap::new(),
            status_undo: None,
            poll_undo: Vec::new(),
            notify_undo: HashMap::new(),
            scroll_restore: Default::default(),
            restore_nav: nav.as_ref().map(|n| (n.guild, n.channel)),
            nav_dirty: Default::default(),
            zoom_unsaved: None,
            drafts: nav.as_ref().map(|n| n.drafts.iter().cloned().collect()).unwrap_or_default(),
            draft_seen: (Id(0), 0),
            notified: HashMap::new(),
            slowmode_ends: HashMap::new(),
            slowmode_flash: None,
            reply: None,
            typing_signal: Default::default(),
            editing: None,
            context_menu: None,
            revealed: HashSet::new(),
            sensitive_masks: Default::default(),
            scans: Default::default(),
            hover_toolbar: std::cell::Cell::new(None),
            msg_focus: Default::default(),
            picked_msgs: Default::default(),
            picked: Default::default(),
            picking: false,
            settings_open: false,
            settings_tab: SettingsTab::Account,
            asks_log_out: false,
            shortcuts_open: false,
            toasts: Default::default(),
            config_dir,
            frequent,
            emoji_picker: None,
            forward: None,
            uploads: HashMap::new(),
            compression: Default::default(),
            unread_marker: HashMap::new(),
            new_since: None,
            pending_jump: None,
            profile: None,
            full_profile: None,
            compose: Default::default(),
            channel_drag: None,
            member_drag: None,
            rail_drag: None,
            store_noted: (true, Instant::now()),
            autoscroll: Default::default(),
            guild_pages: Default::default(),
            pending_dm: None,
            pending_dm_call: None,
            audio: crate::audio::AudioPlayer::with_volume(crate::audio::MediaVolume { level: prefs.media_volume, muted: prefs.media_muted }),
            video_player: None,
            video_channel: None,
            embed_view: None,
            pending_place: None,
            embed_request: None,
            friends_open: false,
            friends_tab: Default::default(),
            friends_search: String::new(),
            friend_menu: None,
            battery_checked: None,
            friend_list_menu: None,
            friend_filter: Default::default(),
            new_friend_label: None,
            dm_menu: None,
            blocked_notice,
            expanded_folders,
            folders_last_guild: None,
            prefs,
            account_menu: None,
            accounts,
            account: None,
            token: None,
            session: 0,
            login_handed_at: None,
            adding_account: false,
            manage_accounts: None,
            switcher: None,
            login_view: None,
            lock_window: None,
            mcp: Default::default(),
            risky: None,
            checks: Default::default(),
            account_alerts: Default::default(),
            screens_on: None,
            started_with_opengl,
            login_opened_at: None,
            retired_login_view: None,
            group_invite: None,
            group_leave: None,
            group_admin: None,
            group_adds: Vec::new(),
            member_windows: HashMap::new(),
            pins: None,
            pins_opened: 0,
            pins_next: None,
            pins_loading: false,
            pins_failed: false,
            pin_confirm: None,
            stranger_confirm: None,
            friend_nickname: None,
            person_look: None,
            pin_dms: Default::default(),
            voice_status: None,
            relationship_busy: Default::default(),
            speaking: None,
            tts_queue: Default::default(),
            dev_wave: None,
            threads_popout: None,
            thread_panel: None,
            thread_ui: Default::default(),
            text_previews: Default::default(),
            spotify_pages: Default::default(),
            older_threads: Default::default(),
            forum: Default::default(),
            markup_semibold: Default::default(),
            edited_suffix: Default::default(),
            fake_nitro_text: Default::default(),
            markup_wrapped: Default::default(),
            picture_w: Default::default(),
            interaction: None,
            interaction_failed: None,
            bot_modal: None,
            open_select: None,
            menu_picks: Default::default(),
            search_input: String::new(),
            search_suggest: Default::default(),
            search_sent: None,
            search_sort: Default::default(),
            search_filters: None,
            search_at: None,
            searches_left: Vec::new(),
            nav_back: Vec::new(),
            nav_forward: Vec::new(),
            nav_current: None,
            chat_tabs: Vec::new(),
            inbox: None,
            inbox_opened_frame: 0,
            saved: Default::default(),
            translator: Default::default(),
            saved_limit: None,
            favorites_limit: None,
            favorites_menu: None,
            favorites_dialog: None,
            stage_ui: Default::default(),
            gate: Default::default(),
            applications: Default::default(),
            topic_dialog: None,
            tts_next: None,
            favorites_failed: false,
            pending_favorite_dms: Vec::new(),
            permission_sync: None,
            gif_picker: None,
            gif_trending: None,
            api_results: HashMap::new(),
            api_pending: HashSet::new(),
            api_refreshing: HashSet::new(),
            profile_asked: HashMap::new(),
            dm_panel_of: None,
            page_noted: Default::default(),
            self_mute,
            self_deaf,
            custom_status_dialog: None,
            reactions_dialog: None,
            message_confirm: None,
            fake_modal: None,
            fake_incoming: None,
            viewer: None,
            guild_profiles: HashMap::new(),
            tag_popout: None,
            tag_adopt: None,
            sticker_popout: None,
            sound_dialog: None,
            sound_files: Vec::new(),
            emoji_popout: None,
            role_popout: None,
            add_role: None,
            role_members_asked: HashMap::new(),
            server_menu: None,
            moderation: Default::default(),
            guild_menu: None,
            folder_menu: None,
            channel_menu: None,
            channel_list_menu: None,
            guild_dialog: None,
            folder_dialog: None,
            server_dialog: None,
            add_server: None,
            open_when_joined: None,
            invites,
            gifts: Default::default(),
            discover: None,
            discovery: Default::default(),
            gateway_session: None,
            auth_session: None,
            invite: None,
            requests_open: false,
            requests_spam: false,
            request_preview: None,
            store_page: None,
            quests: None,
            orbs: None,
            quest_page: Default::default(),
            shop: None,
            nitro: None,
            nitro_perk_sync: None,
            quest_video: None,
            voice: None,
            calls: Default::default(),
            ring_when_connected: None,
            camera_when_connected: None,
            last_call,
            last_call_saved: last_call,
            mic_notice: Default::default(),
            call_check: None,
            call_refused: None,
            dismissed_calls: Default::default(),
            call_popout: None,
            voice_ui: crate::voice_call::VoiceUi::load(),
            soundboard: Default::default(),
            rpc_activities: Default::default(),
            joinable_games: Default::default(),
            joining_game: None,
            rpc_sent: None,
            do_not_track_was: false,
            rpc_sends: Default::default(),
            rpc_due: None,
            custom_rpc_built: None,
            custom_rpc_sent: None,
            custom_rpc_due: None,
            music_presence_due: None,
            games: if demo { crate::demo::games() } else { Default::default() },
            outbox_asked: None,
            auto_status_seen: false,
            auto_status_tried: None,
            streamer_mode_streaming: false,
            covers: Default::default(),
            spotify_at: None,
            soundcloud_sent: None,
            music_presence_sent: None,
            registry: HashMap::new(),
            registry_unsaved: None,
            registry_every: crate::registry::DEFAULT_EVERY,
            registry_wanted: Default::default(),
            registry_asked: HashMap::new(),
            registry_for: None,
            registry_sent: (false, false),
            request_previews: HashMap::new(),
            add_friend_input: String::new(),
            add_friend_note: String::new(),
            badges_view: None,
            hover_prefetch: None,
            perf: Perf { on: std::env::var("RUSTCORD_PERF").is_ok(), ..Default::default() },
            process_viewer: Default::default(),
            ram_board: Default::default(),
            game_front: None,
            narrator: Default::default(),
            request_log: Default::default(),
            spam_warnings: Default::default(),
            voice_warning: Default::default(),
            spotify_panel: Default::default(),
            usrbg: None,
            usrbg_loading: false,
            usrbg_failed: false,
            leaving: None,
            links_checked: false,
            eggs: Default::default(),
            links_before: None,
            fake_nitro_ask: None,
            fake_nitro_gif: None,
            voice_messages: Default::default(),
            follow: None,
            apps: HashMap::new(),
            apps_wanted: Default::default(),
            profiles_wanted: Default::default(),
            badges_wanted: Default::default(),
            badge_window: None,
            christmas: false,
            new_year: Default::default(),
            whats_new: false,
            team_messages,
            team_bar: 0,
            team_test: None,
            team_question: Default::default(),
            team_desk: Default::default(),
            restoring: None,
            client_theme: Default::default(),
            account_proto: Default::default(),
            account_edit: Default::default(),
            profile_editor: Default::default(),
            hwnd: 0,
            badge: crate::tray::Badge::None,
            badge_at: None,
            badge_button: false,
            anything_unread: false,
            tray_state: Default::default(),
            social: Default::default(),
            device_theme_at: None,
            rgb: Default::default(),
            tray,
            tray_usable,
            #[cfg(target_os = "linux")]
            tray_when_up: false,
            window_hidden: false,
            start_minimized: crate::autostart::started_minimized(),
            quitting: false,
            laid_out_at: None,
            window_file,
            window_place,
            overlay: Default::default(),
            hibernate: Default::default(),
            decompress: Default::default(),
            server_settings_shown: false,
            updater,
            update_confirm: false,
            update_back: false,
            update_declined: None,
            updating: None,
            corners_rounded: false,
            backdrop_asked: None,
            was_focused: false,
            backdrop_checked: None,
            see_through: false,
            native_frame,
            frame_check,
            frame_check_key,
            apps_requested: HashSet::new(),
            search: None,
            profiles: HashMap::new(),
            profile_order: Default::default(),
            listen_along: None,
            go_live: None,
            camera: Default::default(),
            watching: Vec::new(),
            share_picker: None,
            golive_ui: Default::default(),
            tag_picker: None,
            profile_more: None,
            report: None,
            report_asked: None,
            remove_friend: None,
        };

        crate::ui::sidebar::keep_selections(&app.ctx, &app.last_channel);
        app.restore_theme();
        app.apply_audio_plugins();
        // The Spotify controller was an experiment before it became the
        // SpotifyControls plugin: whoever had it on keeps it.
        if app.prefs.experiments.spotify_player {
            if let Some(i) = app.rencord.entries().iter().position(|e| e.meta.id == rencord::plugins::spotify_controls::ID) {
                app.rencord.set_enabled(i, true);
            }
            app.prefs.experiments.spotify_player = false;
            app.save_prefs();
        }
        log::info!("startup: window up {} ms after start", crate::diagnostics::ms_since_start());
        // Dev aid for pictures: RUSTCORD_DEV_EMBED=1 shows windows of their own
        // (an AI app's question, a pop-out) inside the main one.
        if crate::diagnostics::dev_var_os("RUSTCORD_DEV_EMBED").is_some() {
            cc.egui_ctx.set_embed_viewports(true);
        }

        // Downloaded copies of videos that could not be streamed last time.
        std::thread::spawn(crate::video_player::clear_temp);
        // (Not in the demo, which reads no saved accounts: an update's first
        // start takes the single account's caches over before they go.)
        if !demo {
            std::thread::spawn(crate::cache::remove_stale);
        }
        // Developer aid: with --demo, RUSTCORD_DEV_VIEW=login starts on the
        // login page (the demo account opens once a login completes); =login-done
        // also completes one by itself 10 s after the page opens.
        let dev = crate::diagnostics::dev_var("RUSTCORD_DEV_VIEW").unwrap_or_default();
        // =login-ended and =login-locked: with the window about account locks
        // that Discord ending a login, or refusing one, brings. =login-choose:
        // with other accounts saved.
        if demo && matches!(dev.as_str(), "login" | "login-done" | "login-ended" | "login-locked" | "login-choose") {
            app.screen = Screen::Login;
            if dev == "login-choose" {
                app.accounts = crate::accounts::Saved::for_demo();
                app.login.choose = Some(Default::default());
                app.login.notice = Some(crate::i18n::trf("Discord ended {name}'s session. Log in again.", &[("name", &"maya")]));
            }
            app.lock_window = match dev.as_str() {
                "login-ended" => Some(LockWindow::new(Why::Ended(Some(Risky::FriendRequest)))),
                "login-locked" => Some(LockWindow::new(Why::NewPassword)),
                _ => None,
            };
        } else if demo {
            app.start_session(None, "demo".into());
        } else if let Some((id, token)) = session {
            // (Already connecting: see `Launch`.)
            app.session = LAUNCH_SESSION;
            app.account = Some(id);
            app.token = Some(token);
            app.conn = ConnState::Connecting;
            app.screen = Screen::Main;
        } else if !app.accounts.list.is_empty() {
            // (Closed on "Choose an account", or the system's credential store
            // wouldn't hand the login over just now.)
            app.login.choose = Some(Default::default());
        }
        app
    }

    /// A toast (`ui/toast.rs`): a failure toast when `error`, otherwise
    /// one with the text alone. Successes use `toast_success`.
    pub fn toast(&mut self, text: impl Into<String>, error: bool) {
        if error {
            self.toast_failure(text);
        } else {
            self.toast_message(text);
        }
    }

    // ---- login ----------------------------------------------------------

    /// Start a session with a token Discord handed over (the login page, or a
    /// password change): it is kept in the system's credential store
    /// ([`CREDENTIAL_STORE`]) for next time, and its account becomes the
    /// active one.
    pub fn login_with_token(&mut self, token: String) {
        let account = crate::accounts::token_user(&token);
        // (The demo account has no login of its own.)
        if !self.demo {
            match account {
                Some(id) => {
                    log::info!("login: saving session to {CREDENTIAL_STORE}");
                    self.keep_login(id, &token);
                }
                // Kept once READY says whose it is.
                None => log::info!("login: the token doesn't say whose it is; saved once Discord does"),
            }
        }
        if self.account.is_some() && self.account != account {
            self.leave_account(account);
        }
        log::info!("login: connecting");
        self.start_session(account, token);
    }

    /// Save a login as the active account, and say so when the system won't
    /// keep it: otherwise the next start just asks for a login again (#62).
    fn keep_login(&mut self, id: Id, token: &str) {
        const NOT_KEPT: &str = if cfg!(target_os = "linux") {
            "RustCord couldn't save your login, so you'll have to log in again next time. Turn on your desktop's keyring (KDE Wallet or GNOME Keyring) to keep it."
        } else {
            "RustCord couldn't save your login in the system's credential store, so you'll have to log in again next time."
        };
        if !self.accounts.add(id, token) && !self.toasts.contains(NOT_KEPT) {
            self.toast(NOT_KEPT, true);
        }
    }

    /// Start a session (replacing any running one). The account shows at
    /// once as it was last time, from its snapshot, while the gateway connects.
    fn start_session(&mut self, account: Option<Id>, token: String) {
        self.session += 1;
        // Command::Login ends the backend's registry loop, so READY starts it
        // again, also when it's the same account logging in once more.
        self.registry_for = None;
        self.account = account;
        self.token = Some(token.clone());
        self.conn = ConnState::Connecting;
        (self.login.notice, self.login.choose) = (None, None);
        self.adding_account = false;
        self.screen = Screen::Main;
        self.backend.send(Command::Login { session: self.session, account, token });
    }

    /// Switch to another saved account, as Discord's "Switch Accounts" does:
    /// this one's session ends here (it stays logged in, to come back to), and
    /// the other opens where you left it, from its snapshot while it connects.
    pub fn switch_account(&mut self, id: Id) {
        if self.account == Some(id) && self.screen == Screen::Main {
            return;
        }
        let token = match crate::accounts::read_token(id) {
            Ok(Some(token)) => token,
            Ok(None) => {
                // Its login is gone from the credential store: log in again.
                self.accounts.forget(id);
                self.toast(crate::i18n::tr("That account needs to log in again."), true);
                self.open_add_account();
                return;
            }
            Err(e) => {
                // The store didn't answer: the account and its login stay,
                // for another try.
                log::warn!("accounts: couldn't read the login from the OS credential store: {e}");
                self.toast(crate::i18n::tr("Switch failed, sorry :("), true);
                return;
            }
        };
        log::info!("accounts: switching account");
        self.leave_account(Some(id));
        self.accounts.set_active(id);
        self.start_session(Some(id), token);
    }

    /// Put the running account away before `next` takes over: its place is
    /// saved, and nothing of it stays on screen or in memory.
    fn leave_account(&mut self, next: Option<Id>) {
        self.screen = Screen::Main;
        self.save_nav();
        self.leave_voice();
        self.reset_session();
        // CustomRPC never carries over to another account or a logged-out screen.
        self.custom_rpc_built = None;
        self.custom_rpc_sent = None;
        self.backend.send(Command::CustomActivity(None));
        self.close_session_ui();
        self.forget_loaded();
        // Unlike Ctrl+R (`refresh`), nothing staged stays: files attached in a
        // channel both accounts are in would go out with the next account's
        // message, and a poll, thread draft, favourite GIFs or emoji uses
        // waiting for Discord would be sent as the next account.
        self.uploads.clear();
        self.compose = Default::default();
        // (Nor a message that waits for "Send Anyway", a sticker's GIF being
        // made, a voice message, or following what a friend listens to.)
        self.fake_nitro_ask = None;
        self.fake_nitro_gif = None;
        self.voice_messages = Default::default();
        self.listen_along = None;
        // Half a friend request, what was looked for among your friends, and
        // a favourite that waits for its DM.
        self.add_friend_input.clear();
        self.add_friend_note.clear();
        self.friends_search.clear();
        self.pending_favorite_dms.clear();
        self.favorites_menu = None;
        self.favorites_dialog = None;
        // Its notification (with its sender's avatar) goes too, those on
        // their way never show, and clicking one opens nothing.
        crate::tray::clear_notifications();
        self.notified.clear();
        self.ctx.forget_all_images();
        crate::diagnostics::release_unused_memory();
        let nav = crate::features::load_nav(crate::features::nav_file(next).as_deref());
        self.apply_nav(nav);
    }

    /// Open the login page to add another account (the running one carries on
    /// meanwhile; closing the page goes back to it).
    pub fn open_add_account(&mut self) {
        if self.accounts.is_full() {
            self.toast(crate::i18n::trf("You can switch between up to {n} accounts.", &[("n", &crate::accounts::MAX)]), true);
            return;
        }
        self.save_nav();
        self.account_menu = None;
        self.manage_accounts = None;
        self.settings_open = false;
        self.login.choose = None;
        self.adding_account = self.account.is_some();
        self.screen = Screen::Login;
    }

    /// Close the "Add an account" login page and go back to the running account.
    pub fn cancel_add_account(&mut self) {
        if self.adding_account {
            self.adding_account = false;
            self.login.notice = None;
            self.screen = Screen::Main;
        }
    }

    /// Log out a saved account that isn't the running one: its session is
    /// ended at Discord and its login forgotten here.
    pub fn logout_other(&mut self, id: Id) {
        if let Some(token) = crate::accounts::token(id) {
            self.backend.send(Command::EndSession { token, done: None });
        }
        self.accounts.forget(id);
    }

    /// Use an account's saved place (each server's last channel, folded
    /// categories, where it was), or start fresh.
    fn apply_nav(&mut self, nav: Option<crate::features::NavState>) {
        self.last_channel = nav.as_ref().map(|n| n.last_channel.iter().copied().collect()).unwrap_or_default();
        crate::ui::sidebar::keep_selections(&self.ctx, &self.last_channel);
        self.channel_scroll = nav.as_ref().map(|n| n.channel_scroll.iter().copied().collect()).unwrap_or_default();
        self.channel_scroll_restored.clear();
        self.collapsed = nav.as_ref().map(|n| n.collapsed.iter().copied().collect()).unwrap_or_default();
        self.voice_names_hidden = nav.as_ref().map(|n| n.voice_names_hidden.iter().copied().collect()).unwrap_or_default();
        self.threads_hidden = nav.as_ref().map(|n| n.threads_hidden.iter().copied().collect()).unwrap_or_default();
        self.voice_all_shown = nav.as_ref().map(|n| n.voice_all_shown.iter().copied().collect()).unwrap_or_default();
        self.channel_history = nav.as_ref().map(|n| n.channel_history.clone()).unwrap_or_default();
        self.search_history = nav.as_ref().map(|n| n.search_history.clone()).unwrap_or_default();
        self.drafts = nav.as_ref().map(|n| n.drafts.iter().cloned().collect()).unwrap_or_default();
        self.chat_tabs = nav.as_ref().map(|n| n.chat_tabs.clone()).unwrap_or_default();
        // The next account's READY says what it has folded.
        self.collapsed_synced = self.collapsed.clone();
        self.fold_save_at = None;
        self.restore_nav = nav.as_ref().map(|n| (n.guild, n.channel));
    }

    /// Whether the title bar's X can hide the window in the notification
    /// area (Windows and Linux; macOS has no tray icon).
    pub fn tray_available(&self) -> bool {
        let window_known = self.hwnd != 0 || !cfg!(windows);
        cfg!(any(windows, target_os = "linux")) && window_known && self.tray.is_some() && self.tray_usable
    }

    /// "Minimize RustCord to System Tray", as Discord does it: closing the
    /// window any way (the title bar's X, Alt+F4, the taskbar's "Close
    /// window") hides it instead. Only the tray's Quit, a restart or another
    /// RustCord asking (a second launch, the installer: see
    /// `tray::ask_others_to_quit`) really quits.
    fn close_to_tray(&mut self, ctx: &egui::Context) {
        let asked = ctx.input(|i| i.viewport().close_requested());
        if asked && !self.quitting && self.prefs.minimize_to_tray && self.tray_available() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if !self.window_hidden {
                self.hide_to_tray(ctx);
            }
        }
    }

    /// Close the window for good.
    pub fn quit(&mut self, ctx: &egui::Context) {
        self.quitting = true;
        crate::tray::set_quitting();
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// Off to the notification area. On Windows the window leaves the
    /// taskbar and minimizes instead of hiding (see `tray::to_tray`).
    pub fn hide_to_tray(&mut self, ctx: &egui::Context) {
        if cfg!(windows) {
            // Its bounds now: once it's a tool window they read differently.
            self.window_place = crate::window_place::read(self.hwnd).or(self.window_place);
            crate::tray::to_tray(self.hwnd);
        } else {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }
        self.window_hidden = true;
        log::info!("window: hidden in the notification area");
    }

    /// Bring the window back from the notification area (or up from the
    /// taskbar, if it was only minimized).
    pub(crate) fn show_window(&mut self, ctx: &egui::Context) {
        if cfg!(windows) && self.window_hidden {
            crate::tray::from_tray(self.hwnd);
            // Its taskbar button is a new one: put the badge back on it once
            // the taskbar has made it.
            self.badge = crate::tray::Badge::None;
            self.badge_at = Some(Instant::now());
            ctx.request_repaint_after(Duration::from_millis(1100));
        } else {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        self.window_hidden = false;
    }

    /// Follow the `discord://` link a browser handed over, if one waits (see
    /// `deep_links`): as the account loads, and later as the window comes to
    /// the front for it.
    fn follow_left_link(&mut self) {
        // (The first time the account has loaded: another app may have taken
        // the links since, Discord's own does each time it starts.)
        if self.prefs.discord_links && !std::mem::replace(&mut self.links_checked, true) && !self.demo && std::env::var_os("RUSTCORD_KEEP_OTHERS").is_none() && self.screen == Screen::Main {
            let mut before = self.prefs.discord_links_before.clone();
            let (tx, rx) = std::sync::mpsc::channel();
            self.links_before = Some(rx);
            let _ = std::thread::Builder::new().name("links".into()).spawn(move || {
                crate::deep_links::set(true, &mut before);
                let _ = tx.send(before);
            });
        }
        if let Some(before) = self.links_before.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.links_before = None;
            if self.prefs.discord_links_before != before {
                self.prefs.discord_links_before = before;
                self.save_prefs();
            }
        }
        // (Signed out it waits for the login, for a minute.)
        if self.screen != Screen::Main || self.store.me_id().is_none() {
            return;
        }
        let Some(link) = crate::deep_links::take() else { return };
        log::info!("links: following a discord:// link");
        let ctx = self.ctx.clone();
        self.close_settings(&ctx);
        if !self.open_in_app(&link, None) {
            self.toast(crate::i18n::tr("RustCord can't open this link."), true);
        }
    }

    /// Settings → System → "Open Discord Links in RustCord".
    pub(crate) fn set_discord_links(&mut self, on: bool) {
        if crate::deep_links::set(on, &mut self.prefs.discord_links_before) {
            self.prefs.discord_links = on;
        } else {
            self.toast(crate::i18n::tr("Your system didn't accept the change."), true);
        }
        self.save_prefs();
    }

    /// "Use Windows' Title Bar": Windows' own title bar and frame, or
    /// RustCord's (frameless) one. Applies at once.
    pub fn set_windows_title_bar(&mut self, ctx: &egui::Context, on: bool) {
        self.prefs.windows_title_bar = Some(on);
        self.save_prefs();
        self.frame_check = None;
        if self.native_frame != on {
            self.native_frame = on;
            #[cfg(windows)]
            crate::window_resize::enable(self.hwnd, !on);
            ctx.send_viewport_cmd(egui::ViewportCommand::Decorations(on));
        }
    }

    /// The start-up check of where the graphics driver draws the frameless
    /// window (window_frame.rs): out of place, the window takes Windows'
    /// title bar, then is checked once more.
    fn check_window_frame(&mut self, ctx: &egui::Context) {
        let Some(check) = self.frame_check.as_mut() else { return };
        let ready = self.hwnd != 0 && !self.window_hidden && !ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        let Some(outcome) = check.step(ctx, self.hwnd, ready) else { return };
        self.frame_check = None;
        use crate::window_frame::Outcome;
        match (outcome, self.native_frame) {
            (Outcome::InPlace, false) => {
                log::info!("window: the graphics driver draws the window in place");
                self.prefs.frame_checked = self.frame_check_key.clone();
                self.save_prefs();
            }
            (Outcome::OutOfPlace(x, y), false) => {
                log::warn!("window: the graphics driver draws the window {x} px right and {y} px down of where it is; using Windows' title bar");
                self.set_windows_title_bar(ctx, true);
                self.frame_check = Some(crate::window_frame::Check::soon());
            }
            (Outcome::InPlace, true) => log::info!("window: with Windows' title bar the picture is in place"),
            (Outcome::OutOfPlace(x, y), true) => log::warn!("window: with Windows' title bar the picture is still {x} px right and {y} px down"),
            (Outcome::Unknown, _) => log::info!("window: couldn't see where the graphics driver draws the window"),
        }
    }

    /// Keep where the window is for the next start (on exit).
    fn save_window_place(&mut self) {
        // In the tray, its bounds are the ones kept when it went there.
        if !self.window_hidden {
            self.window_place = crate::window_place::read(self.hwnd).or(self.window_place);
        }
        if let Some(place) = &self.window_place {
            crate::window_place::save(self.window_file.as_deref(), place);
        }
    }

    /// What was picked on the tray icon, or on a notification.
    fn tray_actions(&mut self, ctx: &egui::Context) {
        let mut picks: Vec<crate::tray::TrayAction> = match &self.tray {
            Some(rx) => rx.try_iter().collect(),
            None => Vec::new(),
        };
        // A click on a notification reaches the app even without a tray icon.
        picks.extend(crate::tray::take_notification_clicks());
        if picks.is_empty() {
            return;
        }
        #[cfg(windows)]
        crate::tray::picks_read();
        use crate::tray::TrayAction;
        for pick in picks {
            match pick {
                TrayAction::Open | TrayAction::About => {
                    self.show_window(ctx);
                    if pick == TrayAction::About {
                        self.settings_tab = SettingsTab::About;
                        self.settings_open = true;
                    }
                }
                TrayAction::CheckForUpdates => {
                    self.show_window(ctx);
                    self.settings_tab = SettingsTab::About;
                    self.settings_open = true;
                    if let Some(u) = &self.updater {
                        u.check_now();
                    }
                }
                #[cfg(any(windows, target_os = "linux"))]
                TrayAction::ToggleMute => self.toggle_self_mute(),
                #[cfg(any(windows, target_os = "linux"))]
                TrayAction::ToggleDeafen => self.toggle_self_deaf(),
                #[cfg(any(windows, target_os = "linux"))]
                TrayAction::VoiceSettings => {
                    self.show_window(ctx);
                    self.settings_tab = SettingsTab::VoiceVideo;
                    self.settings_open = true;
                }
                TrayAction::Notification(target) => {
                    self.show_window(ctx);
                    // Exactly the clicked notification's channel, and only
                    // for the account it came to.
                    if let Some((guild, channel)) = target.and_then(|t| t.open_in(self.account, |c| self.store.channels.contains_key(&c))) {
                        self.settings_open = false;
                        self.select_guild(guild);
                        self.select_channel(Some(channel));
                    }
                }
                TrayAction::Message { target, message, pick } => self.message_picked(ctx, target, message, pick),
                TrayAction::Quit => self.quit(ctx),
                TrayAction::Restart => self.restart(ctx),
                // Linux: the desktop's notification-area host went away or
                // came back. Never leave the window hidden without an icon.
                #[cfg(target_os = "linux")]
                TrayAction::TrayUp => {
                    self.tray_usable = true;
                    // (Unless you opened the window meanwhile.)
                    if std::mem::take(&mut self.tray_when_up) && ctx.input(|i| i.viewport().minimized) == Some(true) {
                        self.hide_to_tray(ctx);
                    }
                }
                #[cfg(target_os = "linux")]
                TrayAction::TrayDown => {
                    self.tray_usable = false;
                    if self.window_hidden {
                        self.show_window(ctx);
                    }
                }
                TrayAction::Reset => {
                    // Like Vesktop's "Reset": log out, forget every setting and
                    // the cache, start fresh. (The log stays for diagnostics.)
                    // This RustCord closes right after: give Discord a moment to
                    // end the session first.
                    let deadline = Instant::now() + Duration::from_secs(4);
                    for ended in self.logout_everywhere() {
                        let _ = ended.recv_timeout(deadline.saturating_duration_since(Instant::now()));
                    }
                    if let Some(d) = crate::paths::config_dir() {
                        if let Ok(entries) = std::fs::read_dir(d) {
                            for e in entries.flatten() {
                                let p = e.path();
                                if p.file_name().and_then(|n| n.to_str()) == Some("rustcord.log") {
                                    continue;
                                }
                                crate::cache::remove_tree(&p);
                            }
                        }
                    }
                    if let Some(cache) = crate::paths::cache_dir() {
                        crate::cache::remove_tree(&cache);
                    }
                    log::info!("tray: reset RustCord (settings and cache cleared)");
                    self.restart(ctx);
                }
            }
        }
    }

    /// Start a fresh RustCord and close this one (see [`start_successor`]).
    /// An installed copy starts the installed program: after an update, the
    /// new version. A test window's stays a test window (`RUSTCORD_KEEP_OTHERS`
    /// is passed on): it leaves the other RustCords and their settings alone.
    pub fn restart(&mut self, ctx: &egui::Context) {
        self.restart_with(ctx, &[]);
    }

    /// [`Self::restart`] with more words for the new one.
    pub fn restart_with(&mut self, ctx: &egui::Context, more: &[&str]) {
        if let Some(exe) = self.updater.as_ref().and_then(|u| u.exe()).or_else(|| std::env::current_exe().ok()) {
            match start_successor(exe, more) {
                Ok(()) => {
                    log::info!("tray: restarting");
                    self.quit(ctx);
                    return;
                }
                Err(e) => log::warn!("tray: couldn't restart: {e}"),
            }
        } else {
            log::warn!("tray: couldn't restart: no program to start");
        }
        // Nothing took over: this one stays open rather than leave none.
        self.show_window(ctx);
        self.toast(crate::i18n::tr("Something went wrong. Try again."), true);
    }

    /// Ctrl + R, like Discord: reload the client where it stands. The session
    /// starts over (a new connection and a fresh READY), everything loaded so
    /// far (messages, member lists, profiles, pictures, playing GIFs) is
    /// dropped and loaded again, calls end, whatever was open closes, and you
    /// stay in the chat you were in. Drafts and unsent attachments are kept.
    pub fn refresh(&mut self, ctx: &egui::Context) {
        if self.screen != Screen::Main {
            return;
        }
        let Some(token) = self.token.clone() else { return };
        log::info!("refresh: reloading the client (Ctrl+R)");
        let place = (self.current_guild, self.current_channel);
        self.save_nav();
        self.leave_voice();
        let last_channel = std::mem::take(&mut self.last_channel);
        let channel_scroll = std::mem::take(&mut self.channel_scroll);
        let drafts = std::mem::take(&mut self.drafts);
        self.reset_session();
        self.last_channel = last_channel;
        self.channel_scroll = channel_scroll;
        self.drafts = drafts;
        // Reopened once the servers are known again (as after a restart).
        self.restore_nav = Some(place);
        self.close_session_ui();
        self.forget_loaded();

        // Pictures and clips: downloaded files, decoded frames and textures all
        // go (files come back from the disk cache), and the memory with them.
        ctx.forget_all_images();
        crate::diagnostics::release_unused_memory();

        // A new session, exactly as at start-up: the last snapshot of the
        // account shows while the gateway connects.
        self.start_session(self.account, token);
        ctx.request_repaint();
    }

    /// Close whatever is open: it belonged to the session that is ending.
    fn close_session_ui(&mut self) {
        self.settings_open = false;
        self.shortcuts_open = false;
        self.emoji_picker = None;
        self.forward = None;
        self.profile = None;
        self.full_profile = None;
        self.pins = None;
        self.pin_confirm = None;
        self.picked = Default::default();
        self.picked_msgs = Default::default();
        // (Their answers would go out with the next account's token.)
        self.stranger_confirm = None;
        self.call_check = None;
        self.call_refused = None;
        self.checks = Default::default();
        self.account_alerts = Default::default();
        // (A new email or password is typed there.)
        self.account_edit = Default::default();
        // (The last account's playlists and devices.)
        self.spotify_panel = Default::default();
        self.friend_nickname = None;
        self.pin_dms = Default::default();
        self.threads_popout = None;
        self.thread_panel = None;
        self.thread_ui = Default::default();
        self.text_previews = Default::default();
        self.follow = None;
        self.interaction = None;
        self.interaction_failed = None;
        self.bot_modal = None;
        self.open_select = None;
        self.menu_picks = Default::default();
        self.inbox = None;
        self.gif_picker = None;
        self.custom_status_dialog = None;
        // (Its Set Status would go out with the next account's token.)
        self.voice_status = None;
        self.voice_ui.hide_own_video_alert = None;
        // (The last account's messages.)
        self.golive_ui.message_previews = Default::default();
        self.reactions_dialog = None;
        self.message_confirm = None;
        // (Sent as they are now, both would be the next account's.)
        self.report = None;
        self.report_asked = None;
        self.profile_editor.closed();
        self.fake_modal = None;
        self.fake_incoming = None;
        self.viewer = None;
        self.tag_popout = None;
        self.sticker_popout = None;
        self.emoji_popout = None;
        self.tag_picker = None;
        self.server_menu = None;
        self.folder_menu = None;
        self.folder_dialog = None;
        self.server_dialog = None;
        self.add_server = None;
        self.open_when_joined = None;
        self.discover = None;
        self.discovery = Default::default();
        self.gateway_session = None;
        self.auth_session = None;
        self.invite = None;
        self.request_preview = None;
        self.account_menu = None;
        self.manage_accounts = None;
        self.switcher = None;
        self.friend_menu = None;
        self.friend_list_menu = None;
        self.guild_pages = Default::default();
        // (Its Adopt Tag would be the next account's.)
        self.tag_adopt = None;
        self.dm_menu = None;
        self.group_invite = None;
        self.group_leave = None;
        self.group_admin = None;
        self.badge_window = None;
        self.christmas = false;
        self.new_year = Default::default();
        self.whats_new = false;
        self.badges_view = None;
        self.forget_searches();
        self.share_picker = None;
        self.channel_drag = None;
        self.member_drag = None;
        self.new_since = None;
        self.pending_jump = None;
        self.pending_dm = None;
        self.pending_dm_call = None;
        self.hover_prefetch = None;
        // Players stop: the inline video, a provider's player, a quest video.
        self.video_player = None;
        self.video_channel = None;
        self.embed_view = None;
        self.embed_request = None;
        self.pending_place = None;
        self.quest_video = None;
    }

    /// Drop the fetched command lists whose tag matches (see `index_tags`).
    fn forget_commands(&mut self, stale: impl Fn(&str) -> bool) {
        let before = self.api_results.len();
        self.api_results.retain(|tag, _| !stale(tag));
        if self.api_results.len() != before {
            self.compose.command_picker = None;
        }
    }

    /// Drop everything fetched for the session (fetched again as needed).
    fn forget_loaded(&mut self) {
        self.profiles.clear();
        self.profile_order.clear();
        self.profile_asked.clear();
        self.guild_profiles.clear();
        self.api_results.clear();
        self.compose.command_picker = None;
        self.clear_onboarding();
        self.api_pending.clear();
        self.api_refreshing.clear();
        // (What they wait for was asked of the session that ended.)
        self.moderation = Default::default();
        self.ram_board = Default::default();
        self.apps.clear();
        self.apps_requested.clear();
        self.member_windows.clear();
        self.request_previews.clear();
        self.revealed.clear();
        self.unread_marker.clear();
        self.calls.clear();
        self.dismissed_calls.clear();
        self.gif_trending = None;
        self.quests = None;
        self.quest_page = Default::default();
        self.shop = None;
        self.nitro = None;
        self.nitro_perk_sync = None;
        self.orbs = None;
    }

    /// Log out the running account: the session is ended at Discord, and its
    /// login and everything kept for it are forgotten here. The receiver hears
    /// when Discord has answered (None in the demo, which has no session).
    pub fn logout(&mut self) -> Option<std::sync::mpsc::Receiver<()>> {
        let (done, ended) = std::sync::mpsc::channel();
        self.backend.send(Command::Logout { done: Some(done) });
        // (The demo has no login of its own: the saved ones and their caches
        // are real accounts', and stay.)
        if self.demo {
            self.leave_account(None);
            self.start_session(None, "demo".into());
            return None;
        }
        self.account_gone();
        Some(ended)
    }

    /// Log out every saved account (Reset). The receivers hear when Discord
    /// has answered for each.
    fn logout_everywhere(&mut self) -> Vec<std::sync::mpsc::Receiver<()>> {
        let mut ended = Vec::new();
        let others: Vec<Id> = self.accounts.list.iter().map(|a| a.id).filter(|&id| Some(id) != self.account).collect();
        for id in others {
            if let Some(token) = crate::accounts::token(id) {
                let (done, rx) = std::sync::mpsc::channel();
                self.backend.send(Command::EndSession { token, done: Some(done) });
                ended.push(rx);
            }
            self.accounts.forget(id);
        }
        ended.extend(self.logout());
        ended
    }

    /// The running account is gone (logged out, or Discord ended its session):
    /// it is forgotten here, and the login screen shows, with the other saved
    /// accounts to choose from. As on Discord's website, none of them connects
    /// by itself: when Discord has just acted against one account, signing in
    /// with the next from the same place a second later is the last thing to do.
    fn account_gone(&mut self) {
        // (Its place isn't saved: everything of it is being forgotten.)
        if let Some(id) = self.account.take() {
            self.accounts.forget(id);
        }
        self.leave_account(None);
        self.token = None;
        self.adding_account = false;
        self.screen = Screen::Login;
        self.choose_account();
        // What the ended session still sends is from a session gone too (a
        // request's late 401 would otherwise land in the next login's data).
        self.session += 1;
    }

    /// The login screen without a running account: the saved ones to choose
    /// from, or Discord's login page when there is none.
    pub(crate) fn choose_account(&mut self) {
        let none = self.accounts.list.is_empty();
        self.login.choose = (!none).then(Default::default);
        if none {
            // The last account: what they all shared goes too (pictures, the
            // provider players' sign-ins).
            crate::cache::clear_shared();
        }
    }

    /// Discord ended the running session (its gateway or a request refused
    /// the login): the account goes, and the login page or a toast says so.
    fn login_ended(&mut self, what: &str) {
        log::warn!("{what} (login {})", self.token.as_deref().map(crate::accounts::token_tag).unwrap_or_default());
        let name = self.store.me.as_ref().map(|me| me.username.clone());
        // A login the page handed over moments ago: logging in again and
        // again is what Discord may count against the account (#75, #153).
        let fresh = self.login_handed_at.take().is_some_and(|t| t.elapsed() < Duration::from_secs(120));
        // Discord stopped a join and then ended every login of the account:
        // "Log in again" would only send people back to the same invite (#643).
        let stopped = name.as_ref().filter(|_| self.invites.stopped_before(Instant::now()));
        let stopped = stopped.map(|n| crate::i18n::trf("Discord stopped {name} from joining a server and signed the account out. That usually means Discord flagged it. Before you try again, change your password and contact Discord Support.", &[("name", n)]));
        let risky = self.take_risky();
        self.account_gone();
        let text = if let Some(text) = stopped {
            log::warn!("login: Discord ended it right after stopping a join");
            text
        } else if let (Some(what), Some(name)) = (risky, &name) {
            log::warn!("login: Discord ended it right after something it is wary of ({what:?})");
            crate::i18n::trf("Discord ended {name}'s session. Look for an email from Discord: it may want a new password.", &[("name", name)])
        } else if fresh {
            log::warn!("login: Discord ended a login that started moments ago");
            crate::i18n::tr("Discord ended this login moments after it started. Repeated logins can get an account flagged, so don't keep retrying. See issue #153 on RustCord's GitHub.").to_string()
        } else {
            match name {
                Some(n) => crate::i18n::trf("Discord ended {name}'s session. Log in again.", &[("name", &n)]),
                None => crate::i18n::tr("Discord ended this session. Log in again.").to_string(),
            }
        };
        self.login.notice = Some(text);
        self.login.warned = true;
        self.lock_window = Some(LockWindow::new(Why::Ended(risky)));
    }

    fn reset_session(&mut self) {
        self.rencord.external = Default::default();
        self.auto_status_seen = false;
        self.auto_status_tried = None;
        // (A status change's answer goes with the session that asked.)
        self.status_undo = None;
        self.translator.online_for(None);
        self.translator.conversation.leave();
        self.store = Store::default();
        self.chat_cache.take();
        self.registry.clear();
        self.registry_unsaved = None;
        self.registry_asked.clear();
        self.registry_wanted.borrow_mut().clear();
        self.registry_for = None;
        // Linked accounts and playlists belong to the account that just left.
        self.api_results.remove("us:connections");
        self.api_results.remove("spotify:playlists");
        self.conn = ConnState::Offline;
        // (Whether the team's invitation is for the next account isn't known yet.)
        self.team_bar = 0;
        self.team_question = Default::default();
        self.current_guild = None;
        self.current_channel = None;
        self.last_channel.clear();
        self.channel_scroll.clear();
        self.channel_scroll_restored.clear();
        self.drafts.clear();
        self.typing_signal = Default::default();
        self.slowmode_ends.clear();
        self.reply = None;
        self.editing = None;
        self.context_menu = None;
        // A friend's game you were joining, as the account that leaves.
        self.joining_game = None;
        // Friend changes and poll votes waiting for the ended session's
        // answer, which it won't hear (its events are dropped).
        self.relationship_busy.clear();
        self.relationship_undo.clear();
        self.poll_undo.clear();
        self.notify_undo.clear();
        self.unconfirmed.clear();
        self.reopening.clear();
        // (A join Discord stopped was this account's, and so was the rest.)
        self.invites.stopped_at = None;
        self.risky = None;
        // (What you claimed, too; the open messages' gifts are read again.)
        self.gifts.forget();
        self.invites.dirty = true;
        // (Its answer, if one was on its way, is dropped with the session.)
        self.usrbg_loading = false;
        // Scans asked for, and filters read, for the account that left.
        self.scans.clear();
        self.sensitive_masks.set(None);
    }

    // ---- events -----------------------------------------------------------

    /// Whether there were any.
    pub fn pump_events(&mut self) -> bool {
        // (What a replaced session still sends is dropped. Each event is
        // checked as its turn comes: one can end the session the rest of the
        // batch came from.)
        let events: Vec<_> = self.backend.rx.try_iter().collect();
        if events.is_empty() {
            return false;
        }
        // (Any of them may have brought or changed messages with invites.)
        self.invites.dirty = true;
        // Nothing kept from before is right for one that comes after another
        // (see [`Store::version`]).
        let version = std::mem::take(&mut self.store.version);
        for (session, e) in events {
            if session.is_none_or(|s| s == self.session) {
                self.handle_event(e);
            }
        }
        self.store.version = version;
        true
    }

    /// Moves [`Store::version`] on if anything in the store may have changed
    /// since the last frame: something has `arrived`, or you did something
    /// but move the pointer or scroll, now or while the last frame ran. (A few
    /// things only take time, such as a mute that ends, so twice a second too.)
    fn note_changes(&mut self, ctx: &egui::Context, arrived: bool) {
        use egui::Event as E;
        let idle = |e: &E| matches!(e, E::PointerMoved(_) | E::MouseMoved(_) | E::PointerGone | E::MouseWheel { .. });
        let busy = arrived || ctx.input(|i| i.pointer.any_down() || !i.events.iter().all(idle));
        let (was_busy, at) = self.store_noted;
        if busy || was_busy || at.elapsed() > Duration::from_millis(500) {
            self.store.version += 1;
            self.store_noted = (busy, Instant::now());
        }
    }

    pub(crate) fn handle_event(&mut self, event: Event) {
        let Some(event) = self.mcp_hears(event) else { return };
        match event {
            // (Done by the line above.)
            Event::Mcp(_) => {}
            Event::Gateway(g) => match g {
                GatewayEvent::Connecting => {
                    self.store.servers_known = false;
                    if self.conn != ConnState::Online {
                        self.conn = ConnState::Connecting;
                    }
                }
                GatewayEvent::Connected => {
                    log::info!("gateway: connected");
                    self.conn = ConnState::Online
                }
                GatewayEvent::Disconnected { reason } => {
                    log::warn!("gateway: disconnected: {reason}");
                    self.store.servers_known = false;
                    self.conn = ConnState::Reconnecting(reason)
                }
                // Discord replaced this login's token (READY brought the new
                // one): requests use it from now on, and it is the one kept
                // for next time.
                GatewayEvent::TokenRefreshed(token) => {
                    let old = self.token.as_deref().map(crate::accounts::token_tag).unwrap_or_default();
                    log::info!("accounts: login {old} replaced by {}", crate::accounts::token_tag(&token));
                    if let Some(id) = self.account.or_else(|| crate::accounts::token_user(&token)) {
                        self.accounts.add(id, &token);
                        log::info!("accounts: Discord replaced the login token; the new one is saved");
                    }
                    self.token = Some(token.clone());
                    self.backend.send(Command::Token(token));
                }
                GatewayEvent::Fatal(e) => {
                    log::error!("gateway: fatal: {e}");
                    self.store.servers_known = false;
                    self.conn = ConnState::Failed(e)
                }
                GatewayEvent::AuthFailed => {
                    // (Another saved account taking over would stop these too,
                    // but the last one leaves nothing running for the next.)
                    self.backend.send(Command::SessionOver);
                    self.login_ended("gateway: Discord rejected the session");
                }
                GatewayEvent::Dispatch { name, data } => self.handle_dispatch(&name, data),
            },
            Event::LoginRefused => {
                // (The gateway is still up: it goes, without a logout call,
                // which would only be refused too.)
                self.backend.send(Command::Logout { done: None });
                self.login_ended("http: Discord refused the session's login");
            }
            Event::CachedMessages { channel, list } => {
                let shown = list.is_some_and(|list| self.store.add_cached(channel, list));
                if shown && self.scans_here(channel) {
                    self.ask_loaded_scans(channel);
                }
            }
            Event::Messages { channel, request, .. } if !self.store.page_came(channel, request) => {}
            Event::Messages { channel, page, size, result, .. } => match result {
                Ok(msgs) => {
                    // History has no member objects: ask the gateway for the
                    // authors' roles and nicknames (name colours, like Discord).
                    if let Some(guild) = self.store.channels.get(&channel).and_then(|c| c.guild_id) {
                        let users = self.store.unknown_members(guild, &msgs);
                        for chunk in users.chunks(100) {
                            for u in chunk {
                                self.store.members_requested.insert((guild, *u));
                            }
                            self.backend.send(Command::RequestMembers { guild, users: chunk.to_vec(), presences: false });
                        }
                    }
                    // (A jump, or the way back to where you were reading, given
                    // up on meanwhile by Jump To Present: its page isn't wanted
                    // any more.)
                    let wanted = match page {
                        Page::Around(m) => self.pending_jump.is_some_and(|(c, _, _)| c == channel) || self.scroll_restore.get().is_some_and(|(c, at, ..)| (c, at) == (channel, m)),
                        _ => true,
                    };
                    if wanted {
                        let ids: Vec<Id> = msgs.iter().map(|m| m.id).collect();
                        self.store.add_page(channel, page, size, msgs);
                        // Discord web asks for scans of what it loads where you are.
                        if self.scans_here(channel) {
                            self.ask_scans(channel, &ids, Duration::ZERO, false);
                        }
                    }
                    if let Some((c, msg, attempt)) = self.pending_jump.filter(|(c, _, _)| *c == channel) {
                        if attempt == 0 || matches!(page, Page::Around(_)) {
                            self.jump_to_message(c, msg, attempt);
                        } else {
                            // (Its page didn't load, and you read on instead.)
                            self.pending_jump = None;
                        }
                    }
                    // Keep the newest messages (all of today's that are loaded)
                    // on disk for the next time (not history a jump went back to).
                    if let (false, Some(account)) = (self.demo, self.account) {
                        if let Some(cm) = self.store.messages.get(&channel).filter(|cm| !cm.loading() && !cm.newer) {
                            crate::cache::save_messages(account, channel, &cm.list);
                        }
                    }
                }
                Err(e) => {
                    log::warn!("messages for {channel} didn't load: {e}");
                    self.store.messages.entry(channel).or_default().error = Some(e.clone());
                    // The chat shows it with Retry at the top, as Discord's
                    // does; newer messages and jumps load out of sight of it.
                    if matches!(page, Page::After(_) | Page::Around(_)) {
                        self.toast(crate::i18n::trf("Couldn't load messages: {e}", &[("e", &e)]), true);
                    }
                }
            },
            Event::Check(news) => self.check_news(news),
            Event::AddServer { request, result, code } => self.add_server_done(request, result, code),
            Event::InviteApplication { key, invite } => self.invite_application(&key, &invite),
            Event::InviteLookedUp { key, answer } => self.invite_looked_up(key, answer),
            Event::GiftLookedUp { code, answer } => self.gifts.answered(&code, &answer, Instant::now()),
            Event::GiftClaimed { code, result } => self.gift_claimed(&code, result),
            Event::SpotifyPlayer(result) => self.spotify_player_answer(result),
            Event::SpotifyMyPlaylists(result) => self.spotify_playlists_answer(result),
            Event::SpotifyFailed(e) => {
                self.toast(e, true);
                self.backend.send(Command::Spotify(crate::backend::SpotifyRequest::State));
            }
            Event::FriendStranger { user } => self.stranger_confirm = Some(user),
            Event::FriendRefused { user, why } => {
                let name = self.store.users.get(&user).map_or_else(|| user.to_string(), |u| u.display_name().to_string());
                self.toast(why.replace("{name}", &name), true);
            }
            Event::RelationshipDone { user, ok } => {
                self.relationship_busy.remove(&user);
                self.risky_answered();
                // Shown at once; put back if Discord didn't make it.
                if let Some(before) = self.relationship_undo.remove(&user).filter(|_| !ok) {
                    self.store.restore_relationship(user, before);
                }
            }
            Event::StatusSaved { error } => self.status_saved(error),
            Event::GuildSettingsSaved { guild, error } => self.notify_saved(guild, error),
            Event::SendFailed { channel, nonce, error } => {
                self.send_failed(channel, &nonce);
                match error {
                    Some(error) => {
                        log::warn!("send: message to {channel} failed: {error}");
                        self.toast(crate::i18n::trf("Message failed to send: {error}", &[("error", &error)]), true);
                    }
                    None => log::info!("send: message to {channel} not sent: the captcha for it was closed"),
                }
            }
            Event::Error(e) => self.toast(e, true),
            Event::Bytes { url, result } if self.soundboard.waiting(&url) => {
                self.soundboard_bytes(&url, result.as_ref().ok().cloned());
                if let Ok(bytes) = result {
                    self.audio.remember(url, bytes);
                }
            }
            Event::Bytes { url, result } if self.profile_editor.saving_waits_for(&url) => self.saved_picture_arrived(&url, result),
            Event::Bytes { url, result } if crate::audio::Cue::from_url(&url).is_some() => {
                match (crate::audio::Cue::from_url(&url), result) {
                    (Some(cue), Ok(bytes)) => self.audio.cue_downloaded(cue, bytes),
                    (_, Err(e)) => log::warn!("voice cue: couldn't download {url}: {e}"),
                    _ => {}
                }
            }
            Event::Bytes { url, result } => match result {
                Ok(bytes) => {
                    self.audio.remember(url.clone(), bytes.clone());
                    if self.audio.waiting_for.as_deref() == Some(url.as_str()) {
                        if let Err(e) = self.audio.start(&url, bytes) {
                            self.toast(e, true);
                        }
                    }
                }
                Err(e) => {
                    self.audio.waiting_for = None;
                    self.toast(crate::i18n::trf("Couldn't download the file: {e}", &[("e", &e)]), true);
                }
            },
            Event::Pins { channel, before, result } => {
                if let Some(p) = self.pins.as_mut().filter(|p| p.0 == channel) {
                    match (before, result) {
                        // A first page (again, after a pin changed): the list starts over.
                        (None, result) => {
                            self.pins_next = result.as_ref().ok().filter(|page| page.has_more).and_then(|page| page.last_pinned_at.clone());
                            self.pins_loading = false;
                            p.2 = Some(result.map(|page| page.messages));
                        }
                        // The next page, for the list on screen: added below it.
                        (Some(b), result) if self.pins_loading && self.pins_next.as_deref() == Some(b.as_str()) => {
                            self.pins_loading = false;
                            match (result, p.2.as_mut()) {
                                (Ok(page), Some(Ok(list))) => {
                                    let more: Vec<_> = page.messages.into_iter().filter(|m| !list.iter().any(|x| x.id == m.id)).collect();
                                    list.extend(more);
                                    self.pins_next = page.last_pinned_at.filter(|_| page.has_more);
                                }
                                // (The list stays, and "Load more messages" tries again.)
                                (Err(e), _) => {
                                    log::warn!("pins: {e}");
                                    self.pins_failed = true;
                                }
                                _ => {}
                            }
                        }
                        _ => {}
                    }
                }
                // Discord web asks for scans of the pins it loads.
                let listed: Vec<(Id, Id)> = match &self.pins {
                    Some((c, _, Some(Ok(list)))) if *c == channel => list.iter().map(|m| (m.channel_id, m.id)).collect(),
                    _ => Vec::new(),
                };
                self.ask_listed_scans(&listed);
            }
            Event::PinFailed { channel, msg, pinned, error } => {
                // Undo the optimistic change, in the chat and in the open popout.
                if let Some(m) = self.store.message_mut(channel, msg) {
                    m.pinned = !pinned;
                }
                if self.pins.as_ref().is_some_and(|p| p.0 == channel) {
                    self.backend.send(crate::backend::Command::FetchPins { channel, before: None });
                }
                self.toast(crate::i18n::trf(if pinned { "Couldn't pin the message: {error}" } else { "Couldn't unpin the message: {error}" }, &[("error", &error)]), true);
            }
            // (You wrote there from another device a moment ago.)
            Event::MessageSent(msg) => {
                self.message_sent(msg.channel_id);
                self.store.message_sent(*msg);
            }
            Event::Cooldown { channel, ms } => {
                if self.store.channels.get(&channel).is_some_and(|c| !self.store.bypasses_slowmode(c)) {
                    self.slowmode_wait(channel, ms);
                }
            }
            Event::ReactFailed { channel, msg, emoji, add, burst, error } => {
                // Undo the reaction RustCord showed straight away.
                self.show_my_reaction(channel, msg, &emoji, !add, burst);
                self.toast(crate::i18n::trf("Couldn't update reaction: {e}", &[("e", &error)]), true);
            }
            Event::MessageChanged { channel, msg, deleted, error } => self.message_changed(channel, msg, deleted, error),
            Event::Search { place, query, filters, result, channels } => {
                self.store.learn_found(channels);
                // Only the page and order asked last, where it was asked.
                if self.search.as_ref().is_some_and(|s| s.0 == query) && self.search_sent.as_ref().is_none_or(|s| s.place() == place && s.filters == filters) {
                    if let (Some(sent), Ok((total, _))) = (self.search_sent.as_mut(), &result) {
                        sent.total = Some(*total);
                    }
                    // Discord web asks for scans of the results it shows.
                    let listed: Vec<(Id, Id)> = result.as_ref().map(|(_, list)| list.iter().map(|m| (m.channel_id, m.id)).collect()).unwrap_or_default();
                    self.search = Some((query, Some(result)));
                    self.ask_listed_scans(&listed);
                } else {
                    // Its server or DM was left while it was on its way.
                    self.search_result_left(place, query, &filters, result);
                }
            }
            Event::Info(text) => self.toast(text, false),
            Event::GroupLeft(channel) => self.remove_channel_and_navigate(channel, None),
            Event::Apps(apps) => {
                for a in apps {
                    self.apps.insert(a.id, a);
                }
            }
            Event::RequestPreviews(list) => {
                for (ch, m) in list {
                    self.request_previews.insert(ch, m);
                }
            }
            // Shown under the Add Friend field, like Discord's form.
            Event::FriendRequest(r) => self.friend_request_result(r),
            Event::Invite { channel, to, result } => {
                // One asked for from a profile's "Invite to Server" goes to them.
                if let Some(user) = to {
                    self.send_profile_invite(user, result);
                } else {
                    match self.invite.as_mut().filter(|m| m.channel == channel) {
                        Some(m) => m.link = Some(result),
                        None => {
                            if let Err(e) = result {
                                self.toast(crate::i18n::trf("Couldn't create an invite: {e}", &[("e", &e)]), true);
                            }
                        }
                    }
                }
            }
            Event::Ignored { user, on, result } => match result {
                Ok(()) => {
                    let known = self.store.relationships.entry(user).or_insert_with(|| discord::model::Relationship { id: user, ..Default::default() });
                    known.user_ignored = on;
                    self.voice_warning_watch();
                    let name = self.store.users.get(&user).map(|u| crate::streamer::name(u).into_owned()).unwrap_or_default();
                    self.toast_success(crate::i18n::trf(if on { "{username} ignored" } else { "{username} unignored" }, &[("username", &name)]));
                }
                Err(e) => {
                    log::warn!("ignore {user} ({on}): {e}");
                    self.toast(crate::i18n::tr("Something went wrong! Please try again later."), true);
                }
            },
            Event::InviteSent { user, result } => {
                if let Some(m) = self.invite.as_mut() {
                    m.sent.insert(user, Some(result.is_ok()));
                }
                if let Err(e) = result {
                    self.toast(crate::i18n::trf("Couldn't send the invite: {e}", &[("e", &e)]), true);
                }
            }
            Event::GuildProfile { guild, result } => {
                self.guild_profiles.insert(guild, result);
            }
            Event::Mentions { before, result } => self.mentions_loaded(before, result),
            Event::Gifs { query, result } => {
                if let (None, Ok(list)) = (&query, &result) {
                    // Keep trending for the next time its page opens. (Nothing is
                    // downloaded ahead of that: a provider without stills made
                    // "the first stills" a dozen whole GIFs, 10-16 MB apiece,
                    // fetched and decoded at every start for a picker that
                    // may never be opened.)
                    self.gif_trending = Some(list.clone());
                }
                if let Some(g) = self.gif_picker.as_mut().filter(|g| g.query == query) {
                    g.results = Some(result);
                }
            }
            Event::Quests(result) => match result {
                Ok((list, orbs)) => {
                    self.quests = Some(Ok(list));
                    if orbs.is_some() {
                        self.orbs = orbs;
                    }
                    self.claim_finished_quests();
                }
                // Keep what RustCord had if a refresh fails.
                Err(e) if !matches!(self.quests, Some(Ok(_))) => self.quests = Some(Err(e)),
                Err(e) => log::warn!("quests: {e}"),
            },
            Event::Shop(result) => self.shop = Some(result),
            Event::Voice(gen, e) => self.on_voice_event(gen, e),
            Event::Camera(result) => self.on_camera(result),
            Event::CameraFeeds(feeds) => self.camera.set_feeds(feeds, &self.voice_ui.prefs.disabled_videos),
            Event::Stream(gen, e) => self.on_stream_event(gen, e),
            Event::StreamHandle(gen, own, watch) => self.on_stream_handle(gen, own, watch),
            // The POST of a button click / form: only a failure matters
            // (the answer itself comes over the gateway).
            Event::Api { tag, result } if tag.starts_with(crate::play_time::REPORT_TAG) => {
                self.api_pending.remove(&tag);
                if let Err(e) = &result {
                    log::info!("games: Discord wasn't told of the game being played ({e})");
                }
                self.games.reports.answered(&tag[crate::play_time::REPORT_TAG.len()..], &result);
            }
            Event::Api { tag, result } if tag.starts_with("onboard:") => {
                if self.api_pending.remove(&tag) {
                    self.onboarding_result(&tag, result);
                }
            }
            Event::Api { tag, result } if tag.starts_with("interact:") => {
                self.api_pending.remove(&tag);
                if let Err(e) = result {
                    log::warn!("interaction: {e}");
                    self.interaction_done(&tag["interact:".len()..], false);
                }
            }
            Event::Api { tag, result } if tag.starts_with("thread-ui:") => {
                self.api_pending.remove(&tag);
                self.thread_response(&tag, result);
            }
            Event::Api { tag, result } if tag.starts_with(crate::features::OLDER_THREADS_TAG) => {
                self.api_pending.remove(&tag);
                self.older_threads_loaded(&tag, result);
            }
            Event::Api { tag, result } if tag.starts_with(crate::ui::guild_pages::EVENT_COUNT_TAG) => self.event_count_loaded(&tag, result),
            Event::Api { tag, result } if tag.starts_with("saved:") || tag.starts_with(crate::ui::inbox::INBOX_TAG) => {
                self.api_pending.remove(&tag);
                self.inbox_answer(&tag, result);
            }
            Event::Api { tag, result } if tag.starts_with("reaction-list:") => {
                self.api_pending.remove(&tag);
                if let Some(dialog) = &mut self.reactions_dialog {
                    dialog.loaded(&tag, result);
                }
            }
            Event::Api { tag, result } if tag.starts_with(REOPEN_TAG) => {
                self.api_pending.remove(&tag);
                self.thread_reopened(&tag[REOPEN_TAG.len()..], result);
            }
            // Discord answers a scan over the gateway (MESSAGE_UPDATE).
            Event::Api { tag, result } if tag.starts_with(crate::ui::sensitive::SCAN_TAG) => {
                self.api_pending.remove(&tag);
                if let Err(e) = result {
                    log::warn!("sensitive media scan: {e}");
                }
            }
            Event::Api { tag, result } if tag.starts_with("reaction-remove:") || tag == "call-reaction" => {
                self.api_pending.remove(&tag);
                if let Err(e) = result {
                    self.toast(crate::i18n::trf("Couldn't update reaction: {e}", &[("e", &e)]), true);
                }
            }
            Event::Api { tag, result } => {
                // An audit-log page asked for before Server Settings closed
                // (see `server_settings_ui`), or what a window asked that is
                // gone (see `api_forget`): nobody waits for it.
                if !self.api_pending.remove(&tag) && (tag.starts_with("ss:audit") || tag.starts_with(OWN_TAG)) {
                    return;
                }
                // A refresh that failed leaves what was shown on screen.
                if self.api_refreshing.remove(&tag) && self.api_results.get(&tag).is_some_and(Result::is_ok) {
                    if let Err(e) = &result {
                        log::warn!("{tag}: {e}");
                        return;
                    }
                }
                // "@game" search answers stay with the search.
                if let Some(words) = tag.strip_prefix(crate::ui::game_mentions::TAG) {
                    let hits = self.compose.games.answer(words, result);
                    let found: Vec<discord::model::GameMention> = hits.into_iter().map(|h| discord::model::GameMention { id: h.id, name: h.name, icon: h.icon }).collect();
                    self.store.learn_games(&found);
                    return;
                }
                if let Ok(found) = &result {
                    self.member_search_answered(&tag, found);
                }
                if tag == crate::ui::nitro::SUBSCRIPTIONS {
                    self.nitro = Some(result.clone().and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string())));
                }
                let settings = tag == "us:settings";
                if tag.starts_with("apps:") || matches!(tag.as_str(), "us:connections" | "spotify:playlists") {
                    self.compose.command_picker = None;
                }
                self.api_results.insert(tag, result);
                if settings {
                    self.apply_discord_settings();
                }
            }
            Event::Settings(s) => {
                log::info!("settings: {} folders, status {}", s.folders.len(), s.status);
                self.apply_account_settings(s, true);
            }
            // Cleared from the account's settings, as Discord web does when it runs out.
            Event::CustomStatusExpired => {
                log::info!("status: custom status ran out; clearing it");
                let status = if self.store.chosen_status.is_empty() { "online".to_string() } else { self.store.chosen_status.clone() };
                self.set_status(&status, None);
            }
            Event::Profile { user, guild, mut result } => {
                let asked = self.profile_asked.get_mut(&(user, guild)).map(|asked| {
                    asked.waiting = false;
                    asked.at
                });
                let before = self.profiles.get(&(user, guild)).and_then(|r| r.as_ref().ok());
                match &mut result {
                    Ok(p) => {
                        p.completed_with(before);
                        self.wear_hidden_theme(p);
                    }
                    // (Opened again and not refreshed: the one from before stays.)
                    Err(e) if before.is_some() => {
                        log::warn!("profile: not refreshed: {e}");
                        return;
                    }
                    Err(e) => log::info!("profile: not given out: {e}"),
                }
                if Some(user) == self.store.me_id() {
                    if let Ok(p) = &result {
                        log::info!("profile: your theme colours {:06x?} (server profile: {})", p.theme_colors(), guild.is_some());
                    }
                }
                if let (Some(g), Ok(p)) = (guild, &mut result) {
                    if asked.is_some_and(|at| self.store.told_since(g, user, at)) {
                        // The gateway's member is the newer one.
                        if let (Some(m), Some(info)) = (p.guild_member.as_mut(), self.store.members.get(&(g, user))) {
                            (m.nick, m.roles, m.display_name_styles) = (info.nick.clone(), info.roles.clone(), info.styles.clone());
                        }
                    } else if let Some(member) = &p.guild_member {
                        self.store.remember_profile_member(g, user, member);
                    } else {
                        // Not (or no longer) in the server: no roles of theirs kept.
                        self.store.member_left(g, user);
                    }
                }
                if self.profiles.insert((user, guild), result).is_none() {
                    self.profile_order.push_back((user, guild));
                }
                self.trim_profiles();
            }
            Event::DmOpened(v) => {
                self.store.upsert_channel(&v);
                if let Some(id) = Id::from_value(&v["id"]) {
                    self.current_guild = None;
                    self.select_channel(Some(id));
                    let recipient = self.store.channels.get(&id).and_then(|c| c.recipients.first()).map(|u| u.id);
                    if let Some((user, text)) = self.pending_dm.take() {
                        if Some(user) == recipient {
                            self.ensure_loaded(id);
                            self.send_message(id, text);
                        }
                    }
                    if let Some((user, video, ring)) = self.pending_dm_call.take() {
                        if Some(user) == recipient {
                            if video {
                                self.start_dm_video_call(id, ring);
                            } else {
                                self.start_dm_call(id, ring);
                            }
                        }
                    }
                }
            }
            Event::TextPreview { url, result } => self.text_preview_finished(url, result),
            Event::SpotifyPage { src, result } => self.spotify_page_finished(src, result),
            // (A theme switched away from while it loaded is dropped.)
            Event::Theme { source, .. } if self.rencord.theme.source.as_deref() != Some(source.as_str()) => {}
            Event::Theme { source, result, failed } => match result {
                Ok(css) => {
                    // (A link's imports come with it.)
                    self.theme_extra.generation += 1;
                    self.theme_extra.imports.clear();
                    self.theme_css = css;
                    // (What loaded is used, but an import that didn't is said.)
                    self.theme_status = match failed {
                        Some((import, e)) => crate::i18n::trf("Couldn't load {source}: {e}", &[("source", &import), ("e", &e)]),
                        None => crate::i18n::trf("Loaded {source}", &[("source", &source)]),
                    };
                    self.apply_theme();
                }
                Err(e) => self.theme_status = crate::i18n::trf("Couldn't load {source}: {e}", &[("source", &source), ("e", &e)]),
            },
            Event::ThemeImports { quick, generation, css, failed } => self.theme_imports_fetched(quick, generation, css, failed),
            Event::Wallpaper { url, backdrop, result } => self.wallpaper_fetched(url, backdrop, result),
            Event::Usrbg { result } => self.usrbg_finished(result),
            Event::DomainChecked { host, harmful } => self.site_checked(&host, harmful),
            Event::DetectablesSaved(result) => {
                if let Ok(games) = result {
                    log::info!("games: Discord's list has {games} games for this system");
                    self.games.list_saved();
                }
            }
            // (What was on its way when Rencord's DoNotTrack closed the pipe.)
            Event::Rpc(_) if self.do_not_track() => {}
            Event::Rpc(e) => {
                match e {
                    crate::rpc::RpcEvent::Activity { socket, client_id, activity: Some(a) } => {
                        self.rpc_activities.insert(socket, (client_id, a));
                    }
                    crate::rpc::RpcEvent::Activity { socket, activity: None, .. } => {
                        self.rpc_activities.remove(&socket);
                    }
                    crate::rpc::RpcEvent::Joins { socket, client_id, on } => {
                        match client_id.parse().ok().map(Id).filter(|_| on) {
                            Some(app) => self.joinable_games.insert(socket, app),
                            None => self.joinable_games.remove(&socket),
                        };
                    }
                    crate::rpc::RpcEvent::Closed { socket } => {
                        self.rpc_activities.remove(&socket);
                        self.joinable_games.remove(&socket);
                    }
                }
                self.sync_rpc_presence();
            }
            Event::Registry(answer) => {
                let at = now_ms() / 1000;
                self.registry_unsaved.get_or_insert_with(Instant::now);
                if answer.every.is_some() {
                    self.registry_every = crate::registry::every(answer.every);
                }
                for (user, row) in answer.users {
                    // A slow, older answer doesn't undo a newer one.
                    if self.registry.get(&user).is_some_and(|(_, then, _)| *then > answer.now) {
                        continue;
                    }
                    self.registry.insert(user, (row, answer.now, at));
                }
            }
            Event::RamBoard(told) => self.ram_board_told(told),
            Event::CachedReady(v) => {
                // Only while nothing live has arrived yet: the real READY
                // replaces all of this (and marks loaded messages stale).
                if self.store.me.is_some() || self.screen != Screen::Main {
                    return;
                }
                let start = Instant::now();
                // Your folders and theme as they were (the status comes live).
                if let Some(s) = v["user_settings_proto"].as_str().and_then(|b| discord::settings_proto::decode(b).ok()) {
                    self.apply_account_settings(s, false);
                }
                self.store.load_ready(&v);
                // (Back to the thread that read it, to be freed there.)
                drop(v);
                self.trim_once_settled(500);
                self.rencord.set_me(self.store.me_id());
                self.remember_account();
                log::info!(
                    "cache: showing {} servers and {} channels from the last session ({} ms; {} ms after start) while connecting",
                    self.store.guilds.len(),
                    self.store.channels.len(),
                    start.elapsed().as_millis(),
                    crate::diagnostics::ms_since_start()
                );
                self.restore_ready_nav(true);
            }
        }
    }

    fn handle_dispatch(&mut self, name: &str, d: Value) {
        match name {
            "PRESENCE_UPDATE" | "GUILD_MEMBER_UPDATE" | "RELATIONSHIP_ADD" | "RELATIONSHIP_UPDATE" => self.history_event(&d["user"]),
            "MESSAGE_CREATE" => self.history_event(&d["author"]),
            _ => {}
        }
        match name {
            "READY" => {
                self.social_loading();
                self.gateway_session = d["session_id"].as_str().map(String::from);
                self.auth_session = d["auth_session_id_hash"].as_str().map(String::from);
                // What changed while disconnected was never heard of.
                self.forget_commands(|tag| tag.starts_with("apps:"));
                // A preview ends with the session that started it.
                self.discovery.session_ended();
                // Discord's sounds: from the cache, or fetched from Discord now.
                for url in self.audio.load_cues() {
                    self.backend.send(Command::FetchBytes(url));
                }
                // Calls don't survive a new session; Discord announces the live ones again.
                self.calls.clear();
                // (Whether a stream you agreed to is still the same one, nobody said.)
                self.golive_ui.plain_streams.clear();
                // Nor do the archived threads loaded (as in Discord web).
                self.older_threads.clear();
                // Discord web asks for events' interested counts afresh in a new session.
                self.guild_pages.event_counts_at.clear();
                // And for the reminders and bookmarks (POST_CONNECTION_OPEN).
                self.saved.clear();
                self.api(crate::saved::ALL_TAG, reqwest::Method::GET, "/users/@me/saved-messages?bookmark_ids=true", None);
                log::info!("gateway: READY received ({} ms after start), loading account data", crate::diagnostics::ms_since_start());
                self.store.load_ready(&d);
                self.store.servers_known = true;
                // (Your age decides the content filters' defaults.)
                self.sensitive_masks.set(None);
                self.scans.clear();
                // Friend suggestions are asked for only when READY says there are some.
                if self.store.friend_suggestion_count > 0 {
                    self.api(crate::ui::friends::SUGGESTIONS_TAG, reqwest::Method::GET, "/friend-suggestions", None);
                }
                self.take_account_folds(&crate::store::entries(&d["user_guild_settings"]), true);
                log::info!(
                    "gateway: loaded {} servers, {} channels, {} relationships",
                    self.store.guilds.len(),
                    self.store.channels.len(),
                    self.store.relationships.len()
                );
                self.rencord.set_me(self.store.me_id());
                self.history_contacts(true);
                // Rich Presence: who games talk to, Discord's "share my activity"
                // setting, and (after a fresh session) the games' activities again.
                self.serve_rpc();
                self.start_registry(false);
                self.rpc_sent = None;
                self.games.sent = None;
                self.spotify_at = None;
                self.soundcloud_sent = None;
                self.music_presence_sent = None;
                self.sync_rpc_presence();
                // CustomRPC starts afresh with the session (timestamps too).
                self.custom_rpc_sent = None;
                self.custom_rpc_refresh();
                self.restore_ready_nav(false);
                // (So is the one for the server of the call you're in.)
                if let Some(guild) = self.voice.as_ref().and_then(|v| v.guild) {
                    self.backend.send(Command::SubscribeGuild(guild));
                }
                self.dev_view_after_ready();
                self.follow_left_link();
                self.warm_up();
                self.voice_after_ready();
                if !self.demo {
                    self.remember_account();
                }
                if let (false, Some(account)) = (self.demo, self.account) {
                    crate::cache::save_ready(account, d);
                }
                self.trim_once_settled(300);
                self.trim_once_settled(1500);
            }
            "GUILD_UPDATE" => self.store.guild_update(&d),
            "GUILD_EMOJIS_UPDATE" => self.store.guild_emojis_update(&d),
            "GUILD_STICKERS_UPDATE" => self.store.guild_stickers_update(&d),
            // A command or button you used got no answer in time.
            "INTERACTION_FAILURE" => {
                let nonce = d["nonce"].as_str().unwrap_or("");
                if !self.autocomplete_failed(Some(nonce)) && !self.interaction_done(nonce, false) {
                    let id = Id::from_value(&d["id"]);
                    let deferred = self.store.messages.values_mut().flat_map(|c| c.list.iter_mut().rev()).find(|m| {
                        m.loading() && ((id.is_some() && m.interaction_metadata.as_ref().and_then(|i| i.id) == id)
                            || (!nonce.is_empty() && m.nonce_string().as_deref() == Some(nonce)))
                    });
                    if let Some(m) = deferred {
                        m.meta.command_failed = true;
                    } else {
                        self.toast(crate::i18n::tr("The application did not respond"), true);
                    }
                }
            }
            "INTERACTION_SUCCESS" => {
                self.interaction_done(d["nonce"].as_str().unwrap_or(""), true);
            }
            "INTERACTION_CREATE" => log::debug!("interaction accepted"),
            // An app's suggestions for the option being filled in.
            "APPLICATION_COMMAND_AUTOCOMPLETE_RESPONSE" => self.autocomplete_answered(&d),
            // An app answered a button or command with a form to fill in.
            "INTERACTION_MODAL_CREATE" => self.open_bot_modal(&d),
            "MESSAGE_POLL_VOTE_ADD" => self.store.poll_vote_event(true, &d),
            "MESSAGE_POLL_VOTE_REMOVE" => {
                self.store.poll_vote_event(false, &d);
                if let Some(dialog) = &mut self.reactions_dialog {
                    dialog.removed(&d);
                }
            }
            "MESSAGE_REACTION_ADD_MANY" | "MESSAGE_POLL_VOTE_ADD_MANY" => self.store.add_many(name, &d),
            "PASSIVE_UPDATE_V2" => self.store.passive_update(&d),
            // Voice channels' statuses and calls (op 43's answer, then changes).
            "CHANNEL_INFO" => self.store.channel_info(&d),
            "VOICE_CHANNEL_STATUS_UPDATE" => self.store.voice_status_update(&d),
            "VOICE_CHANNEL_START_TIME_UPDATE" => self.store.voice_start_time_update(&d),
            "RESUMED" => {
                // (What you missed came before this.)
                self.store.servers_known = true;
                // (Discord asks again after a resume.)
                self.store.channel_info_asked.clear();
                self.voice_after_resume();
            }
            // Scheduled events, kept up to date from the gateway as in Discord web.
            "GUILD_SCHEDULED_EVENT_CREATE" | "GUILD_SCHEDULED_EVENT_UPDATE" => self.store.scheduled_event_upsert(&d),
            "GUILD_SCHEDULED_EVENT_DELETE" => self.store.scheduled_event_delete(&d),
            "GUILD_SCHEDULED_EVENT_USER_ADD" => self.store.scheduled_event_user(&d, true),
            "GUILD_SCHEDULED_EVENT_USER_REMOVE" => self.store.scheduled_event_user(&d, false),
            "GUILD_CREATE" => {
                if let Some(g) = Id::from_value(&d["id"]) {
                    self.store.channel_info_asked.remove(&g);
                }
                if let Some(id) = self.store.upsert_guild(&d) {
                    self.apply_new_guild_settings(id);
                }
                self.social_check();
            }
            "GUILD_DELETE" => {
                if let Some(g) = Id::from_value(&d["id"]) {
                    self.store.channel_info_asked.remove(&g);
                }
                if !d["unavailable"].as_bool().unwrap_or(false) {
                    if let Some(id) = Id::from_value(&d["id"]) {
                        self.forget_onboarding_guild(id);
                        self.store.remove_guild(id);
                        if self.current_guild == Some(id) {
                            self.select_guild(None);
                        }
                    }
                } else if let Some(id) = Id::from_value(&d["id"]) {
                    self.store.unavailable_guilds.insert(id);
                }
                self.social_check();
            }
            "CHANNEL_CREATE" | "CHANNEL_UPDATE" => {
                if name == "CHANNEL_UPDATE" {
                    self.store.channel_update(&d);
                } else {
                    self.store.upsert_channel(&d);
                }
                if d["guild_id"].is_null() { self.history_contacts(false); }
                if d["type"].as_u64() == Some(u64::from(channel_kind::GROUP_DM)) {
                    self.social_check();
                }
            }
            // A thread made with you in it (Favorites' auto-add), or one
            // archived (Favorites' pruning).
            "THREAD_CREATE" | "THREAD_UPDATE" => {
                self.store.upsert_channel(&d);
                if name == "THREAD_CREATE" {
                    self.store.post_made(&d);
                }
                if let Some(id) = Id::from_value(&d["id"]) {
                    if name == "THREAD_CREATE" && d["newly_created"] == true {
                        self.forum.post_created(Id::from_value(&d["parent_id"]), id);
                    }
                    if name == "THREAD_CREATE" && d["newly_created"] == true && self.store.me_id().is_some_and(|me| Some(me) == Id::from_value(&d["owner_id"])) {
                        self.guide_activity(id, true);
                    }
                    if name == "THREAD_CREATE" && d["member"].is_object() {
                        self.favorite_joined_thread(id, d["member"]["join_timestamp"].as_str());
                    }
                    if name == "THREAD_UPDATE" && d["thread_metadata"]["archived"].as_bool() == Some(true) && self.store.is_favorite(id) {
                        self.prune_favorite_threads();
                    }
                }
            }
            "CHANNEL_RECIPIENT_ADD" => self.store.group_recipient(&d, true),
            "CHANNEL_RECIPIENT_REMOVE" => self.store.group_recipient(&d, false),
            "CHANNEL_DELETE" | "THREAD_DELETE" => {
                if let Some(id) = Id::from_value(&d["id"]) {
                    self.remove_channel_and_navigate(id, Id::from_value(&d["parent_id"]));
                }
                if name == "CHANNEL_DELETE" {
                    if d["guild_id"].is_null() { self.history_contacts(false); }
                    self.social_check();
                }
            }
            "THREAD_LIST_SYNC" => self.store.thread_list_sync(&d),
            "THREAD_MEMBER_LIST_UPDATE" => self.thread_roster_snapshot(&d),
            "THREAD_MEMBERS_UPDATE" => {
                self.store.thread_members_update(&d);
                self.thread_roster_update(&d);
                // You were added to it or taken out: Favorites follows.
                if let (Some(id), Some(me)) = (Id::from_value(&d["id"]), self.store.me_id()) {
                    if let Some(m) = d["added_members"].as_array().into_iter().flatten().find(|m| Id::from_value(&m["user_id"]) == Some(me)) {
                        self.favorite_joined_thread(id, m["join_timestamp"].as_str());
                    }
                    if d["removed_member_ids"].as_array().into_iter().flatten().any(|u| Id::from_value(u) == Some(me)) {
                        self.favorite_left_thread(id);
                    }
                }
            }
            // Your own membership of a thread (joined, or its settings changed).
            "THREAD_MEMBER_UPDATE" => {
                if let Some(id) = Id::from_value(&d["id"]) {
                    self.store.thread_member(id, &d);
                    self.favorite_joined_thread(id, d["join_timestamp"].as_str());
                }
            }
            // Something was pinned or unpinned there: the open popout reloads
            // (its list stays up meanwhile).
            "CHANNEL_PINS_UPDATE" => {
                let Some(ch) = Id::from_value(&d["channel_id"]) else { return };
                self.store.pins_changed(ch, &d["last_pin_timestamp"]);
                if self.pins.as_ref().is_some_and(|p| p.0 == ch) {
                    self.backend.send(Command::FetchPins { channel: ch, before: None });
                    self.see_pins(ch);
                }
            }
            "CHANNEL_PINS_ACK" => {
                if let Some(ch) = Id::from_value(&d["channel_id"]) {
                    self.store.pins_seen(ch, &d["timestamp"]);
                }
            }
            // A server's bots or their commands changed (a bot was removed,
            // say), or your own apps did: their list is fetched again when it's
            // next needed.
            "GUILD_APPLICATION_COMMAND_INDEX_UPDATE" => {
                if let Some(g) = Id::from_value(&d["guild_id"]) {
                    self.forget_commands(|tag| tag == format!("apps:g:{g}"));
                }
            }
            "USER_APPLICATION_UPDATE" | "USER_APPLICATION_REMOVE" => self.forget_commands(|tag| tag == "apps:me"),
            "GUILD_ROLE_CREATE" | "GUILD_ROLE_UPDATE" => self.store.upsert_role(&d),
            "GUILD_ROLE_DELETE" => self.store.remove_role(&d),
            "GUILD_MEMBER_UPDATE" => {
                if let Some(g) = Id::from_value(&d["guild_id"]) {
                    let held = self.held_by_timeout(g).is_some();
                    self.store.remember_member(g, &d);
                    if !held && self.held_by_timeout(g).is_some() {
                        let name = self.store.guilds.get(&g).map_or_else(String::new, |gs| gs.guild.name.clone());
                        self.toast(crate::i18n::trf("You received a timeout in {guildName}.", &[("guildName", &name)]), true);
                    }
                    // A profile fetched before keeps the member as it was then:
                    // roles given or taken since (by a bot, another moderator,
                    // Server Settings) showed only after a role change from
                    // the profile itself fetched it again.
                    if let Some(user) = Id::from_value(&d["user"]["id"]) {
                        self.store.member_changed(g, user);
                        if let Some(Ok(p)) = self.profiles.get_mut(&(user, Some(g))) {
                            p.guild_member = match &p.guild_member {
                                Some(old) => Some(old.updated(&d)),
                                None => discord::model::ProfileMember::deserialize(&d).ok(),
                            };
                        }
                    }
                }
                self.store.member_update(&d);
                self.thread_roster_member_changed(&d);
            }
            // Someone left (or was removed from) a server: their roles there go.
            "GUILD_MEMBER_REMOVE" => {
                if let (Some(g), Some(user)) = (Id::from_value(&d["guild_id"]), Id::from_value(&d["user"]["id"])) {
                    self.store.member_left(g, user);
                    if let Some(Ok(p)) = self.profiles.get_mut(&(user, Some(g))) {
                        p.guild_member = None;
                    }
                }
            }
            "GUILD_MEMBERS_CHUNK" => {
                if let Some(g) = Id::from_value(&d["guild_id"]) {
                    for m in d["members"].as_array().into_iter().flatten() {
                        self.store.remember_member(g, m);
                        if let Ok(u) = discord::model::User::deserialize(&m["user"]) {
                            self.store.users.entry(u.id).or_insert(u);
                        }
                    }
                    for p in d["presences"].as_array().into_iter().flatten() {
                        self.store.presence_update(Some(g), p);
                    }
                    // (Asked for by ID, and not in the server.)
                    self.store.absent.extend(d["not_found"].as_array().into_iter().flatten().filter_map(Id::from_value).map(|u| (g, u)));
                    self.roles_looked_up();
                }
            }
            "TYPING_START" => self.store.typing_start(&d),
            "MESSAGE_REACTION_ADD"
            | "MESSAGE_REACTION_REMOVE"
            | "MESSAGE_REACTION_REMOVE_ALL"
            | "MESSAGE_REACTION_REMOVE_EMOJI" => {
                self.burst_arrived(name, &d);
                self.store.reaction_event(name, &d);
                // (A forum card's copy of a post's first message.)
                if let (Some(ch), Some(mid)) = (Id::from_value(&d["channel_id"]), Id::from_value(&d["message_id"])) {
                    let mine = self.store.reaction_is_mine(&d);
                    if let Some(m) = self.forum.first_message_mut(ch).filter(|m| m.id == mid) {
                        crate::store::apply_reaction_event(m, name, &d, mine);
                    }
                }
                if name == "MESSAGE_REACTION_REMOVE" {
                    if let Some(dialog) = &mut self.reactions_dialog {
                        dialog.removed(&d);
                    }
                }
            }
            "MESSAGE_CREATE" => {
                if let (Some(g), Some(member)) = (Id::from_value(&d["guild_id"]), d.get("member")) {
                    let mut m = member.clone();
                    m["user"] = d["author"].clone();
                    self.store.remember_member(g, &m);
                }
                let Some(mut msg) = discord::model::read::<Message>(&d) else { return };
                if msg.flags & crate::ui::account_alerts::URGENT_MESSAGE != 0 {
                    self.store.own_flags |= crate::ui::account_alerts::URGENT;
                }
                self.store.learn_games(&msg.mention_games);
                self.rencord.message_create(&mut msg);
                // A post's first message, for its card in the open forum.
                let forum = self.store.channels.get(&msg.channel_id).and_then(|c| c.parent_id);
                self.forum.message_created(forum, &msg);
                let channel = msg.channel_id;
                let author = msg.author.id;
                // A ping as Discord counts it (Suppress @everyone / roles honoured);
                // whether it alerts follows your notification settings.
                let pings = self.store.pings_me(&msg);
                // "Only you can see this" replies never make a channel unread.
                let ephemeral = msg.flags & (1 << 6) != 0;
                let suppress_sound = self.rencord.enabled(rencord::plugins::one_ping_per_dm::ID).is_some_and(|plugin| {
                    self.store.channels.get(&channel).is_some_and(|c| rencord::plugins::one_ping_per_dm::suppress(
                        c.kind, self.store.is_unread(channel),
                        self.store.me_id().is_some_and(|me| msg.mentions.iter().any(|u| u.id == me)),
                        msg.mention_everyone, &plugin.settings,
                    ))
                });
                // The selected channel has its own cue even on Mentions Only.
                let selected = self.prefs.sound_current_channel && self.reading_for_sound(channel)
                    && self.store.me_id().is_some_and(|me| author != me) && self.store.notify_level_for(channel) != 2;
                let alert = (!ephemeral && (selected || self.store.should_alert(&msg))).then(|| self.notification_about(&msg));
                if let Some(c) = self.store.channels.get_mut(&channel).filter(|_| !ephemeral) {
                    c.last_message_id = Some(msg.id);
                }
                self.store.typing_stop(channel, author);
                // A /tts message where you're looking, as Discord web reads
                // them: with the setting on, not deafened, not from someone
                // blocked or ignored, not in a muted channel.
                let blocked = self.store.relationships.get(&author).is_some_and(|r| r.kind == 2 || r.user_ignored);
                let here = self.current_channel == Some(channel);
                let others = Some(author) != self.store.me_id() && (self.prefs.tts_notifications == 2 || (self.prefs.tts_notifications == 1 && here));
                if ((msg.tts && here && self.tts_enabled()) || others) && !msg.content.is_empty() && !self.self_deaf && !blocked && !self.store.channel_muted(channel) {
                    self.tts_queue.push_back((channel, msg.id));
                    self.tts_queue.truncate(10);
                }
                // The call view's "Show New Message Previews" (live messages only).
                self.offer_message_preview(&msg);
                let new_id = msg.id;
                self.store.insert_message(msg);
                if self.scans_here(channel) {
                    self.ask_scan_new(channel, new_id);
                }
                if Some(author) == self.store.me_id() {
                    self.guide_activity(channel, true);
                    // Your own messages never make a channel unread, and
                    // Discord marks it read by itself then.
                    self.store.mark_read(channel);
                    self.backend.send(Command::AckDrop(channel));
                } else if self.reading(channel) {
                    self.send_read_mark(channel, false);
                } else if pings {
                    self.store.pinged(channel, new_id);
                }
                if let Some(notification) = alert {
                    self.message_alert(author, notification, suppress_sound);
                }
            }
            // Your settings changed (here or in another Discord app).
            "QUESTS_USER_STATUS_UPDATE" => {
                if let Ok(status) = serde_json::from_value(d["user_status"].clone()) {
                    self.quest_status(status);
                }
            }
            "USER_SETTINGS_PROTO_UPDATE" => {
                let s = &d["settings"];
                if s["type"].as_u64() == Some(1) {
                    if let Some(newer) = s["proto"].as_str().and_then(|b| discord::settings_proto::RawSettings::from_base64(b).ok()) {
                        let mut raw = if d["partial"].as_bool() == Some(false) { Default::default() } else { self.account_proto.clone() };
                        raw.merge(&newer);
                        if let Ok(all) = discord::settings_proto::decode_wire(&raw.to_wire()) {
                            // Your presence follows the status settings, as web's does.
                            let emoji = self.status_emoji(all.custom_status.as_ref());
                            let ps = crate::presence::Settings { status: all.status.clone(), custom: all.custom_status.clone(), emoji, afk_timeout: Some(all.afk_timeout()) };
                            self.backend.send(crate::backend::Command::PresenceSettings(ps));
                            self.store.chosen_status = all.status.clone();
                            self.store.my_custom = all.custom_status.clone();
                            self.apply_account_settings(all, false);
                        }
                    }
                }
            }
            "MESSAGE_ACK" => self.store.message_ack(&d),
            "GUILD_MEMBER_LIST_UPDATE" => self.store.member_list_update(&d),
            "VOICE_STATE_UPDATE" => {
                // Discord's "stream started / ended" sounds: someone in your call (or
                // you) went live or stopped.
                let user = Id::from_value(&d["user_id"]);
                let ours = self.voice.as_ref().filter(|v| v.connected).map(|v| v.channel);
                let live = |app: &Self| user.is_some_and(|u| app.store.voice_flags.iter().any(|((_, who), f)| *who == u && f.streaming));
                let here = |app: &Self| ours.is_some_and(|c| user.is_some_and(|u| app.store.voice.get(&c).is_some_and(|l| l.contains(&u))));
                let (was_live, was_here) = (live(self), here(self));
                self.store.voice_state_update(&d);
                self.stage_voice_state(&d);
                if let Some(user) = user.filter(|_| !live(self)) {
                    self.plain_stream_ended(user);
                }
                if was_live != live(self) && (was_here || here(self)) {
                    self.voice_cue(if was_live { crate::audio::Cue::StreamEnded } else { crate::audio::Cue::StreamStarted });
                }
                self.voice_dispatch(name, &d);
                self.voice_warning_watch();
            }
            // (Several voice changes at once, each as it would come alone.)
            "STAGE_INSTANCE_CREATE" | "STAGE_INSTANCE_UPDATE" => self.store.stage_instance_update(&d),
            "STAGE_INSTANCE_DELETE" => self.store.stage_instance_delete(&d),
            "USER_UPDATE" => self.store.own_user_update(&d),
            "USER_REQUIRED_ACTION_UPDATE" => {
                self.store.required_action = d["required_action"].as_str().map(String::from);
                log::info!("account: Discord wants done first: {}", self.store.required_action.as_deref().unwrap_or("nothing"));
            }
            "GUILD_JOIN_REQUEST_CREATE" | "GUILD_JOIN_REQUEST_UPDATE" => {
                let mut r = d["request"].clone();
                if r.is_object() && r.get("guild_id").is_none() {
                    r["guild_id"] = d["guild_id"].clone();
                }
                self.store.join_request_update(&r);
            }
            "GUILD_JOIN_REQUEST_DELETE" => {
                if let Some(g) = Id::from_value(&d["guild_id"]) {
                    if Id::from_value(&d["user_id"]) == self.store.me_id() {
                        self.store.join_requests.remove(&g);
                    } else if let Some(id) = Id::from_value(&d["id"]).or_else(|| Id::from_value(&d["user_id"])) {
                        self.store.applicant_delete(g, id);
                    }
                }
            }
            "VOICE_STATE_UPDATE_BATCH" => {
                for vs in d["voice_states"].as_array().into_iter().flatten() {
                    self.handle_dispatch("VOICE_STATE_UPDATE", vs.clone());
                }
            }
            "CALL_CREATE" | "CALL_UPDATE" | "CALL_DELETE" => self.call_dispatch(name, &d),
            "VOICE_SERVER_UPDATE" => self.voice_dispatch(name, &d),
            "VOICE_CHANNEL_EFFECT_SEND" | "SOUNDBOARD_SOUNDS" | "GUILD_SOUNDBOARD_SOUNDS_UPDATE" | "GUILD_SOUNDBOARD_SOUND_CREATE" | "GUILD_SOUNDBOARD_SOUND_UPDATE" | "GUILD_SOUNDBOARD_SOUND_DELETE" => {
                self.soundboard_dispatch(name, &d)
            }
            "STREAM_CREATE" | "STREAM_SERVER_UPDATE" | "STREAM_UPDATE" | "STREAM_DELETE" => self.stream_dispatch(name, &d),
            "PRESENCE_UPDATE" => {
                self.store.presence_update(Id::from_value(&d["guild_id"]), &d);
                self.thread_roster_member_changed(&d);
            }
            "PRESENCES_REPLACE" => self.store.presences_replace(&d),
            "READY_SUPPLEMENTAL" => {
                // (A list per server, in the order of `guilds`.)
                let mp = &d["merged_presences"];
                let servers = d["guilds"].as_array().into_iter().flatten().map(|g| Id::from_value(&g["id"]));
                for (server, list) in servers.zip(mp["guilds"].as_array().into_iter().flatten()).filter(|(s, _)| s.is_some()) {
                    for p in list.as_array().into_iter().flatten() {
                        self.store.presence_update(server, p);
                    }
                }
                for p in mp["friends"].as_array().into_iter().flatten() {
                    self.store.presence_update(None, p);
                }
                // Servers' voice states come here, not in READY, with the
                // members they involve (a list per server, in the same order).
                let members = d["merged_members"].as_array();
                for (i, g) in d["guilds"].as_array().into_iter().flatten().enumerate() {
                    let Some(gid) = Id::from_value(&g["id"]) else { continue };
                    for vs in g["voice_states"].as_array().into_iter().flatten() {
                        self.store.voice_state_in(Some(gid), vs);
                    }
                    for m in members.and_then(|m| m.get(i)).and_then(Value::as_array).into_iter().flatten() {
                        self.store.remember_member(gid, m);
                    }
                }
                // DMs a client that kept its own list is only now told about.
                for c in d["lazy_private_channels"].as_array().into_iter().flatten() {
                    self.store.add_private_channel(c);
                }
                self.social_ready();
            }
            "RELATIONSHIP_ADD" | "RELATIONSHIP_UPDATE" => {
                self.store.relationship_add(&d);
                self.history_contacts(false);
                self.voice_warning_watch();
                self.social_check();
            }
            "FRIEND_SUGGESTION_CREATE" => {
                if self.store.friend_suggestion_add(&d["suggestion"]) {
                    self.store.friend_suggestion_count += 1;
                }
            }
            "FRIEND_SUGGESTION_DELETE" => {
                if let Some(user) = Id::from_value(&d["suggested_user_id"]) {
                    self.store.friend_suggestion_remove(user);
                }
            }
            "RELATIONSHIP_REMOVE" => {
                self.store.relationship_remove(&d);
                self.history_contacts(false);
                self.voice_warning_watch();
                self.social_check();
            }
            "USER_GUILD_SETTINGS_UPDATE" => {
                self.store.apply_guild_settings(&d);
                self.take_account_folds(std::slice::from_ref(&d), false);
            }
            // An account was linked or unlinked: the list (Settings →
            // Connections, the /spotify, /roblox… commands) is read again.
            "USER_CONNECTIONS_UPDATE" => {
                self.api_results.remove("us:connections");
                self.api_results.remove("spotify:playlists");
            }
            // A connection's sign-in finished in the browser: Discord hands
            // the provider's code back here to complete the link.
            "USER_CONNECTIONS_CALLBACK" => self.connection_callback(&d),
            "SESSIONS_REPLACE" => self.store.sessions_replace(&d),
            "AUTH_SESSION_CHANGE" => self.auth_session = d["auth_session_id_hash"].as_str().map(String::from),
            "MESSAGE_UPDATE" => {
                let (Some(channel), Some(id)) = (Id::from_value(&d["channel_id"]), Id::from_value(&d["id"])) else { return };
                self.menu_picks.retain(|(m, _), _| *m != id);
                self.saved.message_updated(channel, id, &d);
                // (The copies forum cards, pins, search and the inbox show.)
                self.other_copies_mut(channel, id, |m| m.apply_partial(&d));
                let Some(old) = self.store.message_mut(channel, id).cloned() else {
                    self.scan_updated(channel, id);
                    return;
                };
                self.store.learn_resolved(channel, &d["resolved"]);
                let mut new = old.clone();
                new.apply_partial(&d);
                // (An edit of yours RustCord already showed was logged then:
                // Discord's copy of it only settles the text.)
                if !self.unconfirmed.iter().any(|(m, deleted, _)| *m == id && !deleted) {
                    self.rencord.message_update(&old, &mut new);
                }
                if let Some(slot) = self.store.message_mut(channel, id) {
                    *slot = new;
                }
                self.scan_updated(channel, id);
            }
            "MESSAGE_DELETE" => {
                let (Some(channel), Some(id)) = (Id::from_value(&d["channel_id"]), Id::from_value(&d["id"])) else { return };
                self.saved.message_deleted(channel, id);
                self.forum.message_deleted(channel, id);
                self.delete_message_locally(channel, id);
            }
            "MESSAGE_DELETE_BULK" => {
                let Some(channel) = Id::from_value(&d["channel_id"]) else { return };
                let ids: Vec<Id> = d["ids"].as_array().map(|a| a.iter().filter_map(Id::from_value).collect()).unwrap_or_default();
                for id in ids {
                    self.saved.message_deleted(channel, id);
                    self.delete_message_locally(channel, id);
                }
            }
            "GIFT_CODE_UPDATE" => self.gifts.updated(&d),
            // Saved (or removed) here, in another app or on another device.
            "SAVED_MESSAGE_CREATE" => {
                if let Some(s) = crate::saved::SavedMessage::parse(&d) {
                    self.saved.upsert(s);
                }
            }
            "SAVED_MESSAGE_DELETE" => {
                if let (Some(channel), Some(id)) = (Id::from_value(&d["channel_id"]), Id::from_value(&d["message_id"])) {
                    self.saved.remove(channel, id);
                }
            }
            _ => {}
        }
    }

    fn delete_message_locally(&mut self, channel: Id, id: Id) {
        self.menu_picks.retain(|(m, _), _| *m != id);
        self.picked.gone(channel, id);
        let action = match self.store.message_mut(channel, id) {
            Some(msg) => self.rencord.message_delete(msg),
            None => return,
        };
        if action == DeleteAction::Remove {
            // In the open chat it fades out where it was (Phoenix).
            if self.screen == Screen::Main && self.current_channel == Some(channel) && crate::ui::message_motion::live() {
                if let Some(m) = self.store.message(channel, id).cloned() {
                    let now = self.ctx.input(|i| i.time);
                    self.message_motion.get_mut().deleted(m, now);
                }
            }
            self.store.remove_message(channel, id);
            self.picked_msgs.1.remove(&id);
        }
        if self.editing.as_ref().is_some_and(|e| e.msg == id) {
            self.editing = None;
        }
    }

    // ---- navigation ---------------------------------------------------------

    pub fn select_guild(&mut self, guild: Option<Id>) {
        self.discover = None;
        self.current_guild = guild;
        // Favorites' "Remove read threads" runs as it opens, like Discord's.
        if guild == Some(FAVORITES) {
            self.prune_favorite_threads();
        }
        // (One you can see, and not a kind the channel list leaves out, e.g.
        // the server hub; and still in this server.)
        let remembered = self
            .last_channel
            .get(&guild)
            .copied()
            .filter(|c| self.store.can_open_unasked(*c) && self.store.channels.get(c).is_some_and(|ch| guild == Some(FAVORITES) || ch.guild_id == guild));
        if guild.is_none() && remembered.is_none() {
            // Home opens on the Friends page, like Discord.
            self.select_channel(None);
            self.friends_open = true;
            return;
        }
        let channel = remembered.or_else(|| self.store.first_text_channel(guild));
        self.select_channel(channel);
    }

    fn restore_ready_nav(&mut self, cached: bool) {
        if self.current_channel.is_none() && crate::diagnostics::dev_var("RUSTCORD_DEV_VIEW").as_deref() == Ok("home") {
            self.select_guild(None);
            return;
        }
        let current = (self.current_guild, self.current_channel);
        let (guild, channel) = ready_place(&self.store, &mut self.restore_nav, current, cached);
        if guild.is_some() && channel.is_none() {
            self.select_guild(guild);
            return;
        }
        self.current_guild = guild;
        if current != (guild, channel) {
            self.select_channel(channel);
        } else if let Some(c) = channel {
            // A new session needs fresh subscriptions.
            self.subscribe_members(c);
        }
        if channel.is_none() {
            self.friends_open = true;
        }
    }

    /// Write nav.json. Test windows (started with RUSTCORD_KEEP_OTHERS) don't,
    /// so they can't move your place, unless given their own RUSTCORD_DEV_NAV file.
    pub fn save_nav(&self) {
        self.nav_dirty.set(None);
        let test_window = std::env::var_os("RUSTCORD_KEEP_OTHERS").is_some() && crate::diagnostics::dev_var_os("RUSTCORD_DEV_NAV").is_none();
        if self.demo || self.screen != Screen::Main || test_window {
            return;
        }
        let (guild, channel) = self.restore_nav.unwrap_or((self.current_guild, self.current_channel));
        // (Like Discord, gone ones are let go once the channels are known.)
        let known = |channels: &HashSet<Id>| channels.iter().copied().filter(|c| self.store.channels.is_empty() || self.store.channels.contains_key(c)).collect();
        let nav = crate::features::NavState {
            guild,
            channel,
            last_channel: self.last_channel.iter().map(|(&g, &c)| (g, c)).collect(),
            collapsed: self.collapsed.iter().copied().collect(),
            voice_names_hidden: known(&self.voice_names_hidden),
            threads_hidden: known(&self.threads_hidden),
            voice_all_shown: self.voice_all_shown.iter().copied().collect(),
            channel_scroll: self.channel_scroll.iter().map(|(&g, &y)| (g, y)).collect(),
            channel_history: self.channel_history.clone(),
            search_history: self.search_history.clone(),
            // (Like Discord, an empty message box keeps no draft.)
            drafts: self.drafts.iter().filter(|(_, d)| !d.trim().is_empty()).map(|(&c, d)| (c, d.clone())).collect(),
            chat_tabs: self.chat_tabs.clone(),
        };
        crate::features::save_nav(crate::features::nav_file(self.account).as_deref(), &nav);
    }

    /// Keep the switcher's picture of the account as READY has it (and, if
    /// the token didn't say whose it was, the login under its account now).
    fn remember_account(&mut self) {
        let Some(me) = self.store.me.clone() else { return };
        if self.account != Some(me.id) {
            if let Some(token) = self.token.clone() {
                self.keep_login(me.id, &token);
            }
            self.account = Some(me.id);
        }
        self.accounts.update(&me);
    }

    pub fn select_channel(&mut self, channel: Option<Id>) {
        self.restore_nav = None;
        if channel.is_some() {
            self.discover = None;
        }
        if self.current_channel != channel {
            // (Switching channels is using Discord, for being away.)
            crate::presence::active();
            self.dm_panel_of = None;
            if let Some(c) = channel {
                self.remember_visit(c);
            }
            // Back where you were in that chat, if you'd scrolled up in it.
            self.scroll_restore.set(channel.and_then(|c| self.scroll_marks.borrow().get(&c).map(|&(m, o)| (c, m, o, 0))));
            if let Some((c, m, o, _)) = self.scroll_restore.get() {
                log::info!("nav: putting {c} back at message {m} (+{o:.0} px)");
            }
            self.nav_dirty.set(Some(Instant::now()));
            // Opening a channel with unread messages shows what you missed.
            self.new_since = channel.and_then(|c| self.unread_snapshot(c));
            self.reply = None;
            self.editing = None;
            self.context_menu = None;
            self.emoji_picker = None;
            self.profile = None;
            self.thread_panel = None;
            // Spoilers and covered media you opened are hidden again once you
            // leave their chat, as on Discord.
            self.revealed.clear();
            // Leaving a channel clears its "Mark Unread" line.
            if let Some(old) = self.current_channel {
                self.unread_marker.remove(&old);
            }
            // Discord web asks how many are interested in a server's events
            // on opening one of its channels (each at most every half hour);
            // a hidden channel (ShowHiddenChannels) is one it can't open.
            if let Some(guild) = channel.and_then(|c| self.store.channels.get(&c)).filter(|c| !self.store.is_hidden(c)).and_then(|c| c.guild_id) {
                self.fetch_event_counts(guild, None);
            }
        }
        let changed = self.current_channel != channel;
        self.current_channel = channel;
        self.search_follow(channel);
        if let Some(c) = channel {
            // What is already loaded there is asked about now (as Discord web
            // does on opening a channel).
            if changed {
                self.ask_loaded_scans(c);
                self.store.note_viewed(c, discord::http::viewed_day(now_ms()));
            }
            self.guide_activity(c, false);
            // Remembered as this server's (or Home's / Favourites') last channel
            // only if it's one of its own.
            let here = self.current_guild;
            if here == Some(FAVORITES) || self.store.channels.get(&c).is_some_and(|ch| ch.guild_id == here && !self.store.is_hidden(ch)) {
                self.last_channel.insert(here, c);
            }
            self.friends_open = false;
            self.store_page = None;
            self.pins = None;
            self.subscribe_members(c);
        }
    }

    /// Remove a deleted or left channel from local state and navigate away if
    /// it was currently open.
    pub fn remove_channel_and_navigate(&mut self, id: Id, parent_id: Option<Id>) {
        let was_open = self.current_channel == Some(id);
        let removed_kind = self.store.channels.get(&id).map(|c| c.kind);
        self.store.remove_channel_by_id(id);
        if self.drafts.remove(&id).is_some() {
            self.nav_dirty.set(Some(Instant::now()));
        }
        self.uploads.remove(&id);
        self.unread_marker.remove(&id);
        self.calls.remove(&id);
        self.dismissed_calls.remove(&id);
        self.member_windows.remove(&id);
        self.request_previews.remove(&id);
        self.last_channel.retain(|_, ch| *ch != id);
        self.chat_tabs.retain(|tab| tab.channel != id);
        self.scroll_marks.borrow_mut().remove(&id);
        if self.scroll_restore.get().is_some_and(|(ch, ..)| ch == id) {
            self.scroll_restore.set(None);
        }
        if self.reply.as_ref().is_some_and(|r| r.channel == id) {
            self.reply = None;
        }
        if self.editing.as_ref().is_some_and(|e| e.channel == id) {
            self.editing = None;
        }
        if self.context_menu.is_some_and(|m| m.channel == id) {
            self.context_menu = None;
        }
        if self.dm_menu.is_some_and(|(ch, _, _)| ch == id) {
            self.dm_menu = None;
        }
        if self.thread_panel == Some(id) {
            self.thread_panel = None;
        }
        if self.channel_menu.is_some_and(|(ch, _, _)| ch == id) {
            self.channel_menu = None;
        }
        if self.group_invite_open(id) {
            self.group_invite = None;
        }
        if self.group_leave.as_ref().is_some_and(|d| d.channel == id) {
            self.group_leave = None;
        }
        if self.pins.as_ref().is_some_and(|p| p.0 == id) {
            self.pins = None;
        }
        if self.new_since.is_some_and(|n| n.channel == id) {
            self.new_since = None;
        }
        if self.ring_when_connected == Some(id) {
            self.ring_when_connected = None;
        }
        if self.camera_when_connected == Some(id) {
            self.camera_when_connected = None;
        }
        if self.call_check.is_some_and(|(channel, _)| channel == id) {
            self.call_check = None;
        }
        if self.voice.as_ref().is_some_and(|v| v.channel == id) {
            self.leave_voice();
        }
        if was_open {
            let thread_parent = parent_id.filter(|p| {
                removed_kind.is_none_or(channel_kind::is_thread)
                    && self.store.channels.get(p).is_some_and(|c| c.kind != channel_kind::GUILD_CATEGORY)
            });
            if let Some(parent) = thread_parent {
                self.select_channel(Some(parent));
            } else if let Some(guild) = self.current_guild {
                let next = self.store.first_text_channel(Some(guild));
                self.select_channel(next);
            } else {
                self.select_channel(None);
                self.search = None;
                self.friends_open = true;
                self.requests_open = false;
                self.store_page = None;
            }
        }
    }

    fn nav_here(&self) -> NavEntry {
        NavEntry { guild: self.current_guild, channel: self.current_channel, friends: self.friends_open }
    }

    /// Record where you are for back / forward; call once per frame.
    pub fn track_navigation(&mut self) {
        let here = self.nav_here();
        if self.nav_current == Some(here) {
            return;
        }
        if let Some(prev) = self.nav_current {
            self.nav_back.push(prev);
            if self.nav_back.len() > 100 {
                self.nav_back.remove(0);
            }
            self.nav_forward.clear();
        }
        self.nav_current = Some(here);
    }

    /// Title bar arrows: go back (`forward == false`) or forward in history.
    pub fn navigate_history(&mut self, forward: bool) {
        let (from, to) = if forward { (&mut self.nav_forward, &mut self.nav_back) } else { (&mut self.nav_back, &mut self.nav_forward) };
        // Skip places that no longer exist (left server, closed DM).
        let target = loop {
            let Some(e) = from.pop() else { return };
            let exists = e.guild.map_or(true, |g| g == FAVORITES || self.store.guilds.contains_key(&g))
                && e.channel.map_or(true, |c| self.store.channels.contains_key(&c));
            if exists {
                break e;
            }
        };
        if let Some(cur) = self.nav_current {
            to.push(cur);
        }
        self.current_guild = target.guild;
        self.select_channel(target.channel);
        self.friends_open = target.friends;
        self.nav_current = Some(self.nav_here());
    }

    // ---- Title bar chat tabs ---------------------------------------------

    pub fn has_chat_tab(&self, channel: Id) -> bool {
        self.chat_tabs.iter().any(|t| t.channel == channel)
    }

    pub fn add_chat_tab(&mut self, channel: Id) {
        if self.has_chat_tab(channel) {
            self.switch_chat_tab(channel);
            return;
        }
        let guild = self.store.channels.get(&channel).and_then(|c| c.guild_id);
        self.chat_tabs.push(crate::features::ChatTab { channel, guild });
        self.nav_dirty.set(Some(Instant::now()));
    }

    pub fn close_chat_tab(&mut self, channel: Id) {
        let before = self.chat_tabs.len();
        self.chat_tabs.retain(|t| t.channel != channel);
        if self.chat_tabs.len() != before {
            self.nav_dirty.set(Some(Instant::now()));
        }
    }

    pub fn close_other_chat_tabs(&mut self, keep: Id) {
        let before = self.chat_tabs.len();
        self.chat_tabs.retain(|t| t.channel == keep);
        if self.chat_tabs.len() != before {
            self.nav_dirty.set(Some(Instant::now()));
        }
    }

    pub fn close_all_chat_tabs(&mut self) {
        if !self.chat_tabs.is_empty() {
            self.chat_tabs.clear();
            self.nav_dirty.set(Some(Instant::now()));
        }
    }

    pub fn switch_chat_tab(&mut self, channel: Id) {
        let guild = self.store.channels.get(&channel).and_then(|c| c.guild_id).or_else(|| {
            self.chat_tabs.iter().find(|t| t.channel == channel).and_then(|t| t.guild)
        });
        self.current_guild = guild;
        self.friends_open = false;
        self.select_channel(Some(channel));
    }

    pub fn move_chat_tab(&mut self, from: usize, to: usize) {
        if from < self.chat_tabs.len() && to < self.chat_tabs.len() && from != to {
            let tab = self.chat_tabs.remove(from);
            self.chat_tabs.insert(to, tab);
            self.nav_dirty.set(Some(Instant::now()));
        }
    }

    pub fn cycle_chat_tab(&mut self, delta: isize) {
        let len = self.chat_tabs.len();
        if len == 0 {
            return;
        }
        let cur = self.current_channel.and_then(|c| self.chat_tabs.iter().position(|t| t.channel == c));
        let next = match cur {
            Some(i) => (i as isize + delta).rem_euclid(len as isize) as usize,
            None if delta >= 0 => 0,
            None => len - 1,
        };
        let ch = self.chat_tabs[next].channel;
        self.switch_chat_tab(ch);
    }

    /// Developer aid for screenshots: RUSTCORD_DEV_VIEW=dm | dm-game |
    /// dm-system | inbox | gif opens that view once connected.
    /// The server the developer hooks act in, with its channels: your own
    /// testing server, "RustCord Testing Branch" or the one
    /// `RUSTCORD_DEV_SERVER` names.
    fn testing_server(&self) -> Option<(Id, Vec<Id>)> {
        let name = crate::diagnostics::dev_var("RUSTCORD_DEV_SERVER").unwrap_or_else(|_| "RustCord Testing Branch".into());
        self.store.guilds.values().find(|g| g.guild.name == name).map(|g| (g.guild.id, g.channels.clone()))
    }

    fn dev_view_after_ready(&mut self) {
        self.dev_view(&crate::diagnostics::dev_var("RUSTCORD_DEV_VIEW").unwrap_or_default());
    }

    /// `n` made-up messages of all lengths come in `ch`.
    fn dev_incoming(&mut self, ch: Id, n: u64) {
        let texts = ["ok", "a message of its own, a little longer than the one before it", "one\ntwo\nthree lines", "and a long one: the quick brown fox jumps over the lazy dog, again and again, until the line is so long that it has to wrap in any window, however wide somebody has made it, and then it goes on for a while", "```rust\nfn main() {\n    println!(\"hi\");\n}\n```"];
        let guild = self.store.channels.get(&ch).and_then(|c| c.guild_id).map(|g| g.to_string());
        let authors: Vec<Id> = self.store.users.values().map(|u| u.id).filter(|u| Some(*u) != self.store.me_id()).take(3).collect();
        static COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        for i in 0..n {
            let id = Id(new_nonce().0 + i);
            let who = authors.get((i as usize / 2) % authors.len().max(1)).and_then(|u| self.store.users.get(u)).map(|u| serde_json::json!({ "id": u.id.to_string(), "username": u.username, "global_name": u.global_name }));
            let data = serde_json::json!({
                "id": id.to_string(), "channel_id": ch.to_string(), "guild_id": guild, "author": who, "type": 0,
                "content": texts[COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed) % texts.len()], "timestamp": chrono::Utc::now().to_rfc3339(),
            });
            self.handle_event(Event::Gateway(GatewayEvent::Dispatch { name: "MESSAGE_CREATE".into(), data }));
        }
    }

    /// Opens what `dev` names.
    fn dev_view(&mut self, dev: &str) {
        // `guild:<part of a server's name>` opens that server (its last channel);
        // `guild:<server>/<part of a channel's name>` opens that channel.
        if let Some(spec) = dev.strip_prefix("guild:") {
            let spec = spec.to_lowercase();
            let (part, channel) = spec.split_once('/').map_or((spec.as_str(), None), |(g, c)| (g, Some(c)));
            // An exact name first ("rust" isn't "rust lounge"), then a part.
            let exact = self.store.guilds.values().find(|g| g.guild.name.to_lowercase().trim() == part.trim());
            let found_guild = exact.or_else(|| self.store.guilds.values().find(|g| g.guild.name.to_lowercase().contains(part)));
            if let Some(g) = found_guild.map(|g| (g.guild.id, g.channels.clone())) {
                self.select_guild(Some(g.0));
                // "!boosts" / "!members" / "!shop": open that page.
                let page = match channel {
                    Some("!boosts") => Some(crate::ui::guild_pages::GuildPage::Boosts),
                    Some("!members") => Some(crate::ui::guild_pages::GuildPage::Members),
                    Some("!shop") => Some(crate::ui::guild_pages::GuildPage::Shop),
                    _ => None,
                };
                if let Some(page) = page {
                    self.open_guild_page(g.0, page);
                    return;
                }
                // "!tag": Server Settings → Server Tag.
                if channel == Some("!tag") {
                    self.open_server_tag(g.0);
                    return;
                }
                let found = channel.and_then(|c| {
                    g.1.iter().copied().find(|id| self.store.channels.get(id).is_some_and(|ch| (ch.kind == 0 || channel_kind::is_forum(ch.kind) || channel_kind::is_voice(ch.kind)) && ch.name.as_deref().is_some_and(|n| n.to_lowercase().contains(c))))
                });
                if let Some(id) = found {
                    self.select_channel(Some(id));
                }
            }
            return;
        }
        // `wave-big:<user>` / `wave-pill:<user>`: that DM with "Wave to …" forced.
        let wave = dev.strip_prefix("wave-big:").map(|n| (n, false)).or_else(|| dev.strip_prefix("wave-pill:").map(|n| (n, true)));
        // `dm-call`: the first group DM with a call going on, as Discord would
        // announce it: one person live, one being rung (nothing is sent).
        if dev == "dm-call" {
            let group = self.store.dm_list().iter().copied().find(|id| self.store.channels.get(id).is_some_and(|c| c.recipients.len() >= 2));
            if let Some(ch) = group {
                let people: Vec<Id> = self.store.channels[&ch].recipients.iter().map(|u| u.id).collect();
                self.store.voice.insert(ch, vec![people[0]]);
                self.store.voice_flags.entry((ch, people[0])).or_default().streaming = true;
                self.calls.insert(ch, crate::voice_call::DmCall { ringing: vec![people[1]], region: None });
            }
            self.current_guild = None;
            self.select_channel(group);
            return;
        }
        // `dm:<part of a username>` opens that 1:1 DM (profile panel and all).
        if let Some(name) = dev.strip_prefix("dm:").or(wave.map(|w| w.0)) {
            let name = name.to_lowercase();
            let pick = self.store.dm_list().iter().copied().find(|id| {
                self.store.channels.get(id).is_some_and(|c| {
                    c.kind == channel_kind::DM && c.recipients.first().is_some_and(|u| u.username.to_lowercase().contains(&name))
                })
            });
            self.current_guild = None;
            self.select_channel(pick);
            if let (Some(ch), Some((_, compact))) = (pick, wave) {
                self.dev_wave = Some((ch, compact));
            }
            return;
        }
        // `popout:<username>` / `full:<username>`: that person's profile popout
        // or full profile; `popout:<username>@<part of a server's name>` for
        // their profile in that server (roles and all).
        if let Some((full, spec)) = dev.strip_prefix("popout:").map(|s| (false, s)).or_else(|| dev.strip_prefix("full:").map(|s| (true, s))) {
            let (name, server) = spec.split_once('@').map_or((spec, None), |(n, s)| (n, Some(s.to_lowercase())));
            let name = name.to_lowercase();
            // (A server by that very name before one that merely has it in its name.)
            let named = |exact: bool, s: &str| self.store.guilds.values().find(|g| if exact { g.guild.name.to_lowercase() == s } else { g.guild.name.to_lowercase().contains(s) }).map(|g| g.guild.id);
            let guild = server.and_then(|s| named(true, &s).or_else(|| named(false, &s)));
            let exact = self.store.users.values().find(|u| u.username.to_lowercase() == name);
            let user = exact.or_else(|| self.store.users.values().find(|u| u.username.to_lowercase().contains(&name))).cloned();
            if let Some(u) = user {
                match guild {
                    Some(g) => self.select_guild(Some(g)),
                    None => self.current_guild = None,
                }
                if full {
                    self.open_full_profile(u, guild);
                    if let Some(fp) = self.full_profile.as_mut() {
                        fp.opened_frame += 5;
                    }
                } else {
                    self.open_profile(u, guild, Pos2::new(440.0, 120.0));
                    if let Some(p) = self.profile.as_mut() {
                        p.opened_frame += 5;
                    }
                }
            }
            return;
        }
        // `friend-nickname:<part of a username>`: "Add / Change Friend Nickname"
        // for that friend (use it with --demo: Save goes to the account).
        if let Some(name) = dev.strip_prefix("friend-nickname:") {
            let name = name.to_lowercase();
            let friend = self.store.relationships.values().filter(|r| r.kind == 1).map(|r| r.id).find(|id| self.store.users.get(id).is_some_and(|u| u.username.to_lowercase().contains(&name)));
            if let Some(id) = friend {
                self.open_friend_nickname(id);
            }
            return;
        }
        match dev {
            // "Accept friend request?" about yourself; Accept sends nothing.
            "stranger-confirm" => {
                self.stranger_confirm = self.store.me_id();
                return;
            }
            // Your stream's program can't be recorded; an answer changes nothing.
            "stream-sound" => {
                self.golive_ui.sound_question = true;
                return;
            }
            // "Briefly leave voice?" before an update; confirming only shows a toast.
            "update-confirm" => {
                self.update_confirm = true;
                return;
            }
            // What Discord can want before it takes a request ("captcha",
            // "captcha-turnstile", "verify", "limited" …, see there).
            _ if ["captcha", "verify", "limited"].iter().any(|what| dev.starts_with(what)) => {
                self.pretend_check(dev);
                return;
            }
            // What it can say about the account itself.
            _ if ["urgent", "bar-limited", "new-password", "held:"].iter().any(|what| dev.starts_with(what)) => {
                self.pretend_account_alert(dev);
                return;
            }
            "favorites" => {
                self.select_guild(Some(FAVORITES));
                return;
            }
            // "Leaving RustCord" for a sample link.
            "leaving" => {
                self.ask_before_leaving("https://example.com/free-nitro?claim=1".into());
                return;
            }
            // A sample spam warning card.
            "spam-warning" => {
                self.spam_warnings.dev_show();
                return;
            }
            // The "Reconnect" notice for the first voice channel (nothing is joined
            // unless it's clicked, and the demo refuses to).
            "voice-notice" => {
                let me = self.store.me_id().map_or(0, |m| m.0);
                let first = self.store.channels.values().find(|c| c.kind == channel_kind::GUILD_VOICE).map(|c| c.id.0);
                self.last_call = first.map(|channel| crate::ui::voice_notice::LastCall { user: me, channel });
                return;
            }
            // The Spotify controller, switched on for this run (not saved).
            "spotify" => {
                if let Some(i) = self.rencord.entries().iter().position(|e| e.meta.id == rencord::plugins::spotify_controls::ID) {
                    self.rencord.set_enabled(i, true);
                }
                return;
            }
            // The Request Log window, recording for this run (not saved).
            "request-log" => {
                self.prefs.experiments.request_log = true;
                discord::reqlog::set_enabled(true);
                self.request_log.open = true;
                return;
            }
            // "Adopt this server's tag" for the first server with a tag
            // (`tag-adopt:<part of its name>` picks one); nothing is sent.
            v if v.starts_with("tag-adopt") => {
                let want = v.strip_prefix("tag-adopt:").unwrap_or("").to_lowercase();
                let pick = self.store.guild_order.iter().copied().find(|g| {
                    self.store.guilds.get(g).is_some_and(|gs| gs.guild.tag().is_some() && gs.guild.name.to_lowercase().contains(&want))
                });
                if let Some(g) = pick {
                    self.open_tag_adopt(g);
                }
                return;
            }
            // "Add a Server" on one of its pages (landing, intent, customize, join).
            v if v.starts_with("add-server") => {
                self.add_server = Some(crate::ui::add_server::AddServer::dev(v.strip_prefix("add-server:").unwrap_or("")));
                return;
            }
            "account" => {
                let at = Pos2::new(8.0, self.ctx.screen_rect().bottom() - 70.0);
                self.toggle_account_menu(at);
                if let Some(m) = self.account_menu.as_mut() {
                    m.opened_frame += 5;
                }
                return;
            }
            "compose" => {
                if let Some(ch) = self.current_channel {
                    self.drafts.insert(ch, "emoji show while typing 🦀🔥👍 like Discord".into());
                }
                return;
            }
            "requests" => {
                self.current_guild = None;
                self.open_message_requests();
                return;
            }
            "quests" | "shop" | "nitro" | "quest-video" => {
                use crate::features::StorePage;
                self.current_guild = None;
                self.open_store_page(match dev {
                    "quests" | "quest-video" => StorePage::Quests,
                    "shop" => StorePage::Shop,
                    _ => StorePage::Nitro,
                });
                return;
            }
            "add-friend" | "pending" | "friend-menu" => {
                self.current_guild = None;
                self.select_channel(None);
                self.friends_open = true;
                self.friends_tab = match dev {
                    "pending" => crate::features::FriendsTab::Pending,
                    "friend-menu" => crate::features::FriendsTab::Online,
                    _ => crate::features::FriendsTab::AddFriend,
                };
                if dev == "friend-menu" {
                    // The ⋮ menu of the first online friend, as if clicked.
                    let mut online: Vec<(String, Id)> = self
                        .store
                        .relationships
                        .values()
                        .filter(|r| r.kind == 1 && self.store.status_of(r.id) != "offline")
                        .map(|r| (self.store.users.get(&r.id).map(|u| u.display_name().to_lowercase()).unwrap_or_default(), r.id))
                        .collect();
                    online.sort();
                    if let Some((_, id)) = online.first() {
                        self.friend_menu = Some((*id, Pos2::new(860.0, 320.0), self.ctx.cumulative_pass_nr() + 100, false));
                    }
                }
                return;
            }
            s if s == "settings" || s.starts_with("settings-") => {
                self.settings_open = true;
                self.settings_tab = match dev {
                    "settings-accessibility" => SettingsTab::Accessibility,
                    "settings-notifications" => SettingsTab::Notifications,
                    "settings-voice" => SettingsTab::VoiceVideo,
                    "settings-connections" => SettingsTab::Connections,
                    "settings-system" => SettingsTab::System,
                    "settings-about" => SettingsTab::About,
                    "settings-messaging" => SettingsTab::Messaging,
                    "settings-privacy" => SettingsTab::DataPrivacy,
                    "settings-nitro" => SettingsTab::Nitro,
                    "settings-boost" => SettingsTab::ServerBoost,
                    "settings-subscriptions" => SettingsTab::Subscriptions,
                    "settings-gifts" => SettingsTab::GiftInventory,
                    "settings-billing" => SettingsTab::Billing,
                    "settings-activity" => SettingsTab::ActivityPrivacy,
                    "settings-games" => SettingsTab::RegisteredGames,
                    "settings-overlay" => SettingsTab::GameOverlay,
                    "settings-appearance" => SettingsTab::Appearance,
                    "settings-themes" => SettingsTab::Themes,
                    "settings-plugins" => SettingsTab::Plugins,
                    "settings-process" => SettingsTab::ProcessViewer,
                    "settings-ram" => SettingsTab::RamBoard,
                    "settings-experimental" => SettingsTab::Experimental,
                    "settings-team" => SettingsTab::TeamMessages,
                    "settings-language" => SettingsTab::Language,
                    _ => SettingsTab::Account,
                };
                return;
            }
            "voice-test" => {
                // Muted test call in the testing server (nothing is sent from
                // the microphone): in its "rustcord-voice-test" channel, else
                // its first voice channel, else one made for it.
                if let Some((gid, chans)) = self.testing_server() {
                    let voice = |named: Option<&str>| {
                        chans.iter().copied().find(|c| self.store.channels.get(c).is_some_and(|c| c.kind == 2 && named.is_none_or(|n| c.name.as_deref() == Some(n))))
                    };
                    let vc = voice(Some("rustcord-voice-test")).or_else(|| voice(None));
                    match vc {
                        Some(c) => {
                            self.self_mute = true;
                            self.select_guild(Some(gid));
                            self.join_voice(c);
                            log::info!("voice-test: joining {c} muted");
                        }
                        None => {
                            self.backend.send(Command::CreateChannel { guild: gid, body: serde_json::json!({ "name": "rustcord-voice-test", "type": 2 }) });
                            log::info!("voice-test: created a temporary voice channel; run again to join it");
                        }
                    }
                }
                return;
            }
            "christmas" => {
                self.christmas = true;
                return;
            }
            "new-year" => {
                self.new_year.open(self.ctx.input(|i| i.time));
                return;
            }
            "whats-new" => {
                self.whats_new = true;
                return;
            }
            "team-message" | "team-question" => {
                let text = crate::diagnostics::dev_var("RUSTCORD_DEV_TEXT").unwrap_or_else(|_| "Voice calls are failing for some people right now. It's on Discord's side, and it should be fixed soon.".into());
                let invite = crate::diagnostics::dev_var("RUSTCORD_DEV_INVITE").ok();
                let question = dev == "team-question";
                let color = crate::team_message::BarColor::named(&crate::diagnostics::dev_var("RUSTCORD_DEV_COLOR").unwrap_or_default());
                self.team_test = Some(std::sync::Arc::new(crate::team_message::TeamMessage { text, invite, question, color, ..Default::default() }));
                return;
            }
            // The bar for a version that is ready, out (this copy can install
            // it), out on the release page, or on its way. Nothing is fetched.
            "update-ready" | "update-out" | "update-download" | "update-progress" => {
                use crate::updater::{Status, Updater};
                let version = String::from("9.9.9");
                self.prefs.update_dismissed.clear();
                self.updating = (dev == "update-progress").then(|| version.clone());
                self.updater = Some(Updater::pretend(match dev {
                    "update-ready" => Status::Ready(version),
                    "update-out" => Status::Found { version, asked: false },
                    "update-download" => Status::Available(version),
                    _ => Status::Downloading { version, done: 9_400_000, total: 26_000_000 },
                }));
                return;
            }
            "plus-menu" | "plus-schedule" | "poll-dialog" | "schedule-dialog" | "schedule-bar" | "stickers" | "apps" | "new-thread" => {
                // The composer's tools, over the testing server's first channel.
                let Some((gid, _)) = self.testing_server() else { return };
                self.select_guild(Some(gid));
                let Some(ch) = self.current_channel else { return };
                let screen = self.ctx.screen_rect();
                let frame = self.ctx.cumulative_pass_nr() + 5;
                let plus = egui::Rect::from_min_size(Pos2::new(crate::ui::GUILD_BAR + crate::ui::SIDEBAR + 20.0, screen.bottom() - 74.0), egui::vec2(44.0, 44.0));
                let right = Pos2::new(screen.right() - crate::ui::MEMBERS - 60.0, screen.bottom() - 74.0);
                use crate::features::*;
                match dev {
                    "plus-menu" | "plus-schedule" => {
                        self.compose.plus_menu = Some((ch, plus, frame));
                        if dev == "plus-schedule" {
                            self.ctx.data_mut(|d| d.insert_temp(egui::Id::new("plus_schedule_sub"), true));
                        }
                    }
                    "poll-dialog" => {
                        self.compose.poll = Some(PollDraft {
                            channel: ch,
                            question: "Best snack?".into(),
                            answers: vec![("Crisps".into(), Some(PickedEmoji::Unicode("🥔".into()))), ("Chocolate".into(), None)],
                            hours: 24,
                            multi: false,
                        })
                    }
                    "schedule-dialog" => self.compose.schedule_dialog = Some(ScheduleDraft { channel: ch, date: chrono::Local::now().date_naive(), minutes: 13 * 60, purpose: crate::features::SchedulePurpose::Compose }),
                    "schedule-bar" => {
                        let at = chrono::Local::now() + chrono::Duration::hours(3);
                        self.compose.schedule = Some((ch, at));
                    }
                    "stickers" => self.toggle_expression(ch, ExpressionTab::Stickers, right),
                    "apps" => {
                        self.drafts.insert(ch, "/".into());
                    }
                    _ => self.compose.new_thread = Some(ThreadDraft { channel: ch, name: String::new(), message: String::new(), private: false, from: None, location: "Plus Button" }),
                }
                return;
            }
            "create-channel" => {
                if let Some((gid, chans)) = self.testing_server() {
                    self.select_guild(Some(gid));
                    let cat = chans.iter().copied().find(|c| self.store.channels.get(c).is_some_and(|c| c.kind == 4));
                    self.open_create_channel(gid, cat, 0);
                }
                return;
            }
            "server-settings" | "channel-settings" => {
                if let Some(g) = self.testing_server() {
                    self.select_guild(Some(g.0));
                    if dev == "server-settings" {
                        self.open_server_settings(g.0);
                    } else if let Some(c) = g.1.iter().copied().find(|c| self.store.channels.get(c).is_some_and(|c| c.kind == 0)) {
                        self.open_channel_settings(c);
                    }
                }
                return;
            }
            "voice-test-cleanup" => {
                let ids: Vec<Id> = self.store.channels.values().filter(|c| c.name.as_deref() == Some("rustcord-voice-test")).map(|c| c.id).collect();
                for id in ids {
                    self.backend.send(Command::DeleteChannel(id));
                    log::info!("voice-test: deleted {id}");
                }
                return;
            }
            "full-profile-me" => {
                // Your own full profile inside the testing server (roles,
                // its icon in Member Since, "Add Connection").
                let guild = self.store.guilds.iter().find(|(_, g)| g.guild.name.contains("Bot Testing")).map(|(id, _)| *id);
                if let Some(me) = self.store.me.clone() {
                    self.open_full_profile(me, guild);
                    if let Some(fp) = self.full_profile.as_mut() {
                        fp.opened_frame += 5;
                    }
                }
                return;
            }
            "full-profile" | "full-profile-request" => {
                // The first friend's full profile (the DM list order), or that of the first
                // who sent a friend request.
                let kind = if dev == "full-profile" { 1 } else { 3 };
                if let Some((_, u)) = self.dev_person(kind) {
                    self.current_guild = None;
                    self.open_full_profile(u, None);
                    if let Some(fp) = self.full_profile.as_mut() {
                        fp.opened_frame += 5;
                    }
                }
                return;
            }
            "profile-friend" | "profile-request" => {
                // The first friend's popout (the DM list order), or that of the first who sent a
                // friend request.
                let kind = if dev == "profile-friend" { 1 } else { 3 };
                if let Some((_, u)) = self.dev_person(kind) {
                    self.current_guild = None;
                    self.open_profile(u, None, Pos2::new(self.ctx.screen_rect().center().x - 150.0, 60.0));
                    if let Some(p) = self.profile.as_mut() {
                        p.opened_frame += 5;
                    }
                }
                return;
            }
            "profile" | "tag" | "viewer" | "server-menu" => {
                let screen = self.ctx.screen_rect();
                let me = self.store.me.clone();
                match (dev, me) {
                    ("profile", Some(me)) => self.open_profile(me, self.current_guild, Pos2::new(screen.center().x - 170.0, 60.0)),
                    ("tag", Some(me)) => {
                        if let Some(g) = me.server_tag_guild() {
                            self.open_tag_popout(g, Pos2::new(screen.center().x - 150.0, 140.0));
                            self.tag_popout = self.tag_popout.map(|(g, p, f)| (g, p, f + 5));
                        }
                    }
                    ("viewer", Some(me)) => {
                        let big = me.avatar_animated(1024);
                        self.viewer = Some(crate::features::Viewer::from(crate::features::MediaView { image: big.clone(), video: None, link: big, size: Some((1024.0, 1024.0)), file: None }));
                    }
                    ("server-menu", _) => {
                        if let Some(g) = self.current_guild {
                            self.server_menu = Some((g, self.ctx.cumulative_pass_nr() + 5));
                        }
                    }
                    _ => {}
                }
                if let Some(p) = self.profile.as_mut() {
                    p.opened_frame += 5;
                }
                return;
            }
            "dm" | "dm-game" | "dm-system" | "dm-request" | "gif" => {}
            d if d.starts_with("inbox") => {}
            _ => return,
        }
        let dms: Vec<Id> = self.store.dm_list().to_vec();
        let request = (dev == "dm-request").then(|| self.dev_person(3)).flatten().map(|(dm, _)| dm);
        let pick = request.or_else(|| dms.into_iter().find(|id| {
            let Some(c) = self.store.channels.get(id) else { return false };
            let Some(u) = c.recipients.first().filter(|_| c.kind == channel_kind::DM) else { return false };
            match dev {
                "dm-system" => u.system,
                "dm-game" => self.store.presences.get(&u.id).is_some_and(|p| p.game().is_some()),
                _ => true,
            }
        }));
        self.current_guild = None;
        self.select_channel(pick);
        match dev {
            // inbox, inbox-unreads, inbox-bookmarks, inbox-reminders, inbox-scheduled.
            d if d.starts_with("inbox") => {
                use crate::ui::inbox::Tab;
                let at = Pos2::new(self.ctx.screen_rect().right() - 150.0, 36.0);
                let tab = match d {
                    "inbox-unreads" => Tab::Unreads,
                    "inbox-bookmarks" => Tab::Bookmarks,
                    "inbox-reminders" => Tab::Reminders,
                    "inbox-scheduled" => Tab::Scheduled,
                    _ => Tab::Mentions,
                };
                self.open_inbox_on(at, tab);
                self.inbox_opened_frame += 5;
            }
            "gif" => {
                if let Some(ch) = pick {
                    // The picker hangs above this point (the composer's top-right corner).
                    let at = Pos2::new(self.ctx.screen_rect().right() - 360.0, self.ctx.screen_rect().bottom() - 76.0);
                    self.toggle_gif_picker(ch, at);
                }
            }
            _ => {}
        }
    }

    /// Dev aid: the first person of this kind of relationship who has a DM with you (friends in
    /// the DM list's order), and that DM.
    fn dev_person(&self, kind: u8) -> Option<(Id, discord::model::User)> {
        let listed = self.store.dm_list();
        let listed = listed.iter().filter_map(|id| self.store.channels.get(id));
        listed.chain(self.store.channels.private()).filter(|c| c.kind == channel_kind::DM).find_map(|c| {
            let u = c.recipients.first().filter(|u| self.store.relationships.get(&u.id).is_some_and(|r| r.kind == kind))?;
            Some((c.id, u.clone()))
        })
    }

    /// The other person in the open 1:1 DM (not group DMs).
    pub fn dm_recipient(&self) -> Option<discord::model::User> {
        if self.friends_open || self.current_guild.is_some() {
            return None;
        }
        let c = self.store.channels.get(&self.current_channel?)?;
        (c.kind == channel_kind::DM).then(|| c.recipients.first().cloned()).flatten()
    }

    // ---- RustCord registry (the RustCord badge) ---------------------------------

    /// "Show that I use RustCord" is on, and Rencord's DoNotTrack isn't.
    fn shares_badge(&self) -> bool {
        self.prefs.share_rustcord && !self.do_not_track()
    }

    /// Start the registry loop for the logged-in account (once per account;
    /// `restart` after the "Show that I use RustCord" setting changed).
    pub fn start_registry(&mut self, restart: bool) {
        let Some(me) = self.store.me_id() else { return };
        if !restart && self.registry_for == Some(me) {
            return;
        }
        self.registry_for = Some(me);
        let (share, invisible) = (self.shares_badge(), self.registry_invisible());
        // Off, the registry is contacted only once: when you switch it off
        // (to take your badge down), never at start-up.
        let switched_off = restart && self.registry_sent.0 && !share;
        self.registry_sent = (share, invisible);
        if switched_off {
            // (What it said about others goes too.)
            self.registry.clear();
            self.registry_unsaved = None;
            crate::cache::forget_registry(me);
        } else if share && self.registry.is_empty() && !self.demo {
            // Last run's answers: badges show at once, and people without one
            // aren't asked about again until their answer is a day old.
            if let Some(bytes) = crate::cache::load_registry(me) {
                self.registry = crate::registry::decode_known(&bytes);
            }
        }
        if share || switched_off {
            self.backend.send(Command::Registry { me, share, invisible });
        }
    }

    /// Going Invisible (or coming back) restarts the registry loop: while
    /// Invisible it says nothing, so the badge doesn't show you online.
    pub fn registry_tick(&mut self) {
        if self.registry_for.is_some() && self.registry_sent != (self.shares_badge(), self.registry_invisible()) {
            self.start_registry(true);
        }
        // New answers go to disk a minute after the first, together.
        if self.registry_unsaved.is_some_and(|t| t.elapsed() >= Duration::from_secs(60)) {
            self.registry_unsaved = None;
            if let (Some(me), true, false) = (self.registry_for, self.prefs.share_rustcord, self.demo) {
                crate::cache::save_registry(me, &crate::registry::encode_known(&self.registry, now_ms() / 1000));
            }
        }
    }

    /// Invisible for the badge's "on RustCord now": the status picked in
    /// settings counts too, as READY's session status can still say online.
    fn registry_invisible(&self) -> bool {
        self.store.my_status == "invisible" || self.store.chosen_status == "invisible"
    }

    /// Whether `user` is a RustCord user: since when, and whether they're on
    /// it right now (they said hello within the last two hellos' time). The first
    /// time (and when the answer has gone stale, see `registry::fresh_for`)
    /// the registry is asked, and the badge shows once it answers.
    pub fn rustcord_member(&self, user: Id) -> Option<crate::registry::Membership> {
        let local = now_ms() / 1000;
        let known = self.registry.get(&user);
        if !known.is_some_and(|(row, _, at)| local.saturating_sub(*at) < crate::registry::fresh_for(row.is_some(), self.registry_every)) {
            self.registry_wanted.borrow_mut().push(user);
        }
        let (row, then, at) = known?;
        let (joined, seen) = (*row)?;
        // The service's clock, carried forward by how long ago it answered.
        let now = then.saturating_add(local.saturating_sub(*at));
        Some(crate::registry::Membership { joined, online: now.saturating_sub(seen) <= crate::registry::online_for(self.registry_every) })
    }

    /// Ask the registry about the users whose badge was wanted this frame
    /// (each at most once in 5 minutes, answered or not: an open profile
    /// whose lookup failed would otherwise be asked about every minute).
    pub fn fetch_wanted_registry(&mut self) {
        let mut wanted: Vec<Id> = std::mem::take(&mut *self.registry_wanted.borrow_mut());
        // With "Show that I use RustCord" off, RustCord doesn't contact the
        // registry at all: no lookups either (they'd tell it whose profiles you open).
        if wanted.is_empty() || self.registry_for.is_none() || !self.shares_badge() || !(self.demo || crate::registry::url().is_some()) {
            return;
        }
        wanted.sort_unstable();
        wanted.dedup();
        wanted.retain(|u| !self.registry_asked.get(u).is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(300)));
        if wanted.is_empty() {
            return;
        }
        let now = Instant::now();
        self.registry_asked.extend(wanted.iter().map(|u| (*u, now)));
        self.backend.send(Command::RegistryLookup(wanted));
    }

    // ---- generic REST calls (settings screens) ---------------------------------

    /// Have start-up's one-off memory handed back `after_ms` from now: once
    /// the saved account's first frames are drawn, and twice after READY: as
    /// soon as it is loaded (its own leftovers, before the pictures and clips
    /// of the channel on screen come in on top of them: a media channel
    /// peaked at 105-115 MB), and once those have come in. Most of what
    /// start-up touches is never touched again (the account read in as JSON
    /// and then turned into RustCord's own records; the graphics set-up's
    /// goes sooner, see `diagnostics::trim_after_graphics_setup`), yet stays
    /// counted against RustCord until Windows takes it back; waiting for the
    /// first regular trim left it at 100-170 MB for the first quarter of a
    /// minute.
    fn trim_once_settled(&self, after_ms: u64) {
        if let Ok(mut at) = SETTLE_AT_MS.lock() {
            at.push(crate::diagnostics::ms_since_start() as u64 + after_ms);
        }
        // A window with nothing to redraw draws no frames to do it in.
        self.ctx.request_repaint_after(std::time::Duration::from_millis(after_ms + 20));
    }

    /// Game Mode and the tray's memory saving (`hibernate.rs`): decide what the window shows
    /// this frame, and let go of decoded pictures and videos on leaving the full interface.
    fn hibernation_tick(&mut self, ctx: &egui::Context) {
        let minimized = (self.window_hidden || ctx.input(|i| i.viewport().minimized == Some(true))) && self.call_popout.is_none() && self.golive_ui.stream_window.is_none();
        let game = self.overlay.foreground_game();
        // Which game it is, for a choice of its own: looked up when it comes to the front.
        if let Some(front) = game.filter(|g| self.game_front.as_ref().is_none_or(|(of, _)| of != g)) {
            self.game_front = Some((front, self.overlay_saw(front)));
        }
        let exe = self.game_front.as_ref().and_then(|(_, exe)| exe.as_deref());
        let mode = if self.screen == Screen::Main { crate::hibernate::mode_for(exe, &self.prefs.game_modes, self.prefs.game_mode) } else { GameMode::Off };
        let now = crate::hibernate::Now { mode, tray: self.prefs.tray_saves_memory, minimized, game };
        let outcome = self.hibernate.update(now, |game| self.overlay.game_running(game), Instant::now());
        let away = outcome.view != View::Full;
        crate::hibernate::set_active(away);
        if let Some(deadline) = outcome.deadline {
            ctx.request_repaint_after(deadline.saturating_duration_since(Instant::now()));
        }
        if !outcome.changed {
            return;
        }
        log::info!("game mode: the window now shows {:?}", outcome.view);
        if away {
            ctx.forget_all_images();
            crate::ui::forget_thumb_textures();
            crate::diagnostics::release_everywhere();
            crate::diagnostics::release_unused_memory();
            crate::diagnostics::compact_system_heap();
            crate::diagnostics::trim_working_set();
        } else {
            ctx.request_repaint();
        }
    }

    /// Give RAM that isn't being used back to Windows: once when start-up
    /// has settled, and again whenever RustCord has grown well past what it
    /// needs in ordinary use and then gone quiet (a closed GIF picker, a
    /// media channel you scrolled through). Windows keeps the pages cached,
    /// so whatever is still in use comes straight back; the rest stays out.
    /// Not during a call or a stream (those touch their memory all the
    /// time), not while you're doing something, and not while it's growing.
    fn trim_memory(&mut self, ctx: &egui::Context) {
        use std::sync::atomic::{AtomicU64, Ordering};
        /// When it was last looked at / trimmed (seconds since start; 0: never).
        static CHECKED: AtomicU64 = AtomicU64::new(0);
        static LAST: AtomicU64 = AtomicU64::new(0);
        /// What it climbed back to after a trim while nothing was going on:
        /// its size in ordinary use. `SETTLING` gathers that for the trim
        /// just done (only looks taken while quiet count: a GIF picker opened
        /// right after a trim isn't ordinary use).
        static SETTLED: AtomicU64 = AtomicU64::new(0);
        static SETTLING: AtomicU64 = AtomicU64::new(0);
        /// Its size at the last look, and when you last did anything.
        static PREVIOUS: AtomicU64 = AtomicU64::new(0);
        static INPUT: AtomicU64 = AtomicU64::new(0);
        let (now, busy) = ctx.input(|i| (i.time as u64, !i.events.is_empty()));
        if busy {
            INPUT.store(now, Ordering::Relaxed);
        }
        // Start-up's one-off memory (setting up the window and its graphics,
        // reading the account in), once the account is on screen: see
        // `trim_once_settled`.
        let settled = self.voice.is_none()
            && SETTLE_AT_MS.lock().is_ok_and(|mut at| {
                let now = crate::diagnostics::ms_since_start() as u64;
                let before = at.len();
                at.retain(|&t| t > now);
                at.len() < before
            });
        if settled {
            let size = crate::diagnostics::working_set_mb();
            crate::diagnostics::release_unused_memory();
            crate::diagnostics::trim_working_set();
            LAST.store(now.max(1), Ordering::Relaxed);
            SETTLING.store(0, Ordering::Relaxed);
            log::info!("memory: account loaded with {size} MB in RAM, start-up's unused pages handed back to the system");
            return;
        }
        if now < 14 || now < CHECKED.load(Ordering::Relaxed) + 10 {
            return;
        }
        CHECKED.store(now, Ordering::Relaxed);
        let size = crate::diagnostics::working_set_mb();
        let previous = PREVIOUS.swap(size, Ordering::Relaxed);
        let last = LAST.load(Ordering::Relaxed);
        let quiet = now >= INPUT.load(Ordering::Relaxed) + 10 && self.gif_picker.is_none() && self.emoji_picker.is_none();
        let due = if self.voice.is_some() {
            false
        } else if last == 0 {
            true
        } else if now < last + 40 {
            if quiet {
                SETTLING.fetch_max(size, Ordering::Relaxed);
            }
            false
        } else {
            let settling = SETTLING.swap(0, Ordering::Relaxed);
            if settling > 0 {
                SETTLED.store(settling, Ordering::Relaxed);
            }
            let settled = SETTLED.load(Ordering::Relaxed);
            let grown = size > settled + settled / 2 && size > settled + 80;
            grown && quiet && size <= previous && now >= last + 60
        };
        if due {
            crate::diagnostics::trim_working_set();
            LAST.store(now, Ordering::Relaxed);
            SETTLING.store(0, Ordering::Relaxed);
            log::info!("memory: {size} MB in RAM, unused pages handed back to the system");
        }
    }

    /// The heavy things open this frame (see `decompress::Surface`).
    fn open_surfaces(&self) -> u32 {
        use crate::decompress::Surface as S;
        let open = [
            (S::Settings, self.settings_open),
            (S::ServerSettings, self.server_settings_shown),
            (S::EmojiPicker, self.emoji_picker.is_some()),
            (S::GifPicker, self.gif_picker.is_some()),
            (S::Profile, self.profile.is_some()),
            (S::FullProfile, self.full_profile.is_some()),
            (S::MediaViewer, self.viewer.is_some()),
            (S::Video, self.video_player.as_ref().is_some_and(|p| !p.is_suspended())),
            (S::EmbedPlayer, self.embed_view.as_ref().is_some_and(|v| v.playing.is_some())),
            (S::QuestVideo, self.quest_video.is_some()),
            (S::Discover, self.discover.is_some()),
            (S::StorePage, self.store_page.is_some()),
            (S::Search, self.search.is_some()),
            (S::PinsOrInbox, self.pins.is_some() || self.inbox.is_some()),
            (S::GuildPage, self.guild_pages.open.is_some()),
            (S::StickerPopout, self.sticker_popout.is_some()),
            (S::SharePicker, self.share_picker.is_some()),
            (S::Reactions, self.reactions_dialog.is_some()),
            (S::Watching, !self.watching.is_empty()),
            (S::GoLive, self.go_live.is_some()),
            (S::Call, self.voice.is_some()),
        ];
        open.iter().filter(|(_, on)| *on).fold(0, |bits, (s, _)| bits | s.bit())
    }

    /// Whether something other than the chat is what one looks at: a page,
    /// a panel, a window over it.
    pub(crate) fn over_chat(&self) -> bool {
        use crate::decompress::Surface as S;
        let around = [S::Video, S::EmbedPlayer, S::Watching, S::GoLive, S::Call];
        let around = around.iter().fold(0, |bits, s| bits | s.bit());
        self.open_surfaces() & !around != 0
    }

    /// Hand back what a menu, popout, player, stream or call took, shortly
    /// after it closes: the pictures only it drew, then the memory (see
    /// `decompress`).
    fn decompress_closed(&mut self, ctx: &egui::Context) {
        if self.voice.is_none() {
            // However the call ended (hung up, moved out, connection lost).
            self.camera.clear_call();
        }
        let others = self.voice.is_some() || self.video_player.as_ref().is_some_and(|p| !p.is_suspended());
        if let Some(after) = self.audio.release_idle_output(others) {
            ctx.request_repaint_after(after);
        }
        let open = self.open_surfaces();
        let (due, next) = self.decompress.frame(Instant::now(), open, crate::diagnostics::working_set_mb);
        if let Some(at) = next {
            ctx.request_repaint_after(at.saturating_duration_since(Instant::now()));
        }
        let Some(due) = due else { return };
        let textures = crate::net_images::drop_used_between(ctx, &due.stretches);
        // Threads whose memory the dropped pictures were (the decoders) let
        // it go the next time they look, not up to 15 s later.
        crate::diagnostics::release_everywhere();
        crate::diagnostics::release_unused_memory();
        crate::diagnostics::compact_system_heap();
        if due.trim {
            crate::diagnostics::idle::stopped(due.grew_mb);
        }
        log::info!("memory: {} closed ({} MB while open), {textures} of its pictures dropped", due.names(), due.grew_mb);
    }

    /// Call a Discord endpoint; the answer lands in `api_results[tag]`.
    pub fn api(&mut self, tag: &str, method: reqwest::Method, path: impl Into<String>, body: Option<Value>) {
        self.api_results.remove(tag);
        self.api_pending.insert(tag.to_string());
        self.backend.send(Command::Api { tag: tag.to_string(), method, path: path.into(), body });
    }

    /// [`Self::api`] about something in `channel`: see `send_in`.
    pub(crate) fn api_in(&mut self, channel: Id, tag: &str, method: reqwest::Method, path: impl Into<String>, body: Option<Value>) {
        self.api_results.remove(tag);
        self.api_pending.insert(tag.to_string());
        self.send_in(channel, Command::Api { tag: tag.to_string(), method, path: path.into(), body });
    }

    /// Send a change to something in `channel`. When that's an archived
    /// thread, it is reopened first, as Discord web does it
    /// (`unarchiveThreadIfNecessary`): Discord refuses the change otherwise.
    pub(crate) fn send_in(&mut self, channel: Id, command: Command) {
        if let Some((_, waiting)) = self.reopening.iter_mut().find(|(thread, _)| *thread == channel) {
            waiting.push(command);
        } else if self.store.reopens(channel) {
            self.reopening.push((channel, vec![command]));
            self.api(&format!("{REOPEN_TAG}{channel}"), reqwest::Method::PATCH, format!("/channels/{channel}"), Some(serde_json::json!({ "archived": false })));
        } else {
            self.backend.send(command);
        }
    }

    /// Discord's answer to reopening a thread: what waited for it goes out,
    /// or fails with it.
    fn thread_reopened(&mut self, thread: &str, result: Result<Value, String>) {
        let Some(i) = self.reopening.iter().position(|(id, _)| id.to_string() == thread) else { return };
        let (_, waiting) = self.reopening.remove(i);
        match result {
            Ok(thread) => {
                self.store.upsert_channel(&thread);
                for command in waiting {
                    self.backend.send(command);
                }
            }
            Err(error) => {
                for event in waiting.into_iter().filter_map(|command| not_sent(command, &error)) {
                    self.handle_event(event);
                }
            }
        }
    }

    /// [`Self::api`], answered whatever the status: `{"status", "body"}`.
    pub fn api_raw(&mut self, tag: &str, method: reqwest::Method, path: impl Into<String>, body: Option<Value>) {
        self.api_results.remove(tag);
        self.api_pending.insert(tag.to_string());
        self.backend.send(Command::ApiRaw { tag: tag.to_string(), method, path: path.into(), body });
    }

    /// [`Self::api`] with an audit-log reason (kicks, bans, timeouts); an
    /// empty reason sends none.
    pub fn api_reason(&mut self, tag: &str, method: reqwest::Method, path: impl Into<String>, body: Option<Value>, reason: &str) {
        let reason = reason.trim();
        if reason.is_empty() {
            return self.api(tag, method, path, body);
        }
        self.api_results.remove(tag);
        self.api_pending.insert(tag.to_string());
        self.backend.send(Command::ApiReason { tag: tag.to_string(), method, path: path.into(), body, reason: reason.to_string() });
    }

    /// [`Self::api`] with Discord's `X-Context-Properties` (`context`).
    pub fn api_context(&mut self, tag: &str, method: reqwest::Method, path: impl Into<String>, body: Option<Value>, context: Value) {
        self.api_results.remove(tag);
        self.api_pending.insert(tag.to_string());
        self.backend.send(Command::ApiContext { tag: tag.to_string(), method, path: path.into(), body, context });
    }

    /// A multipart upload (stickers, soundboard sounds): `fields` as text
    /// parts plus `file` = (file name, bytes, MIME type). Answer under `tag`.
    pub fn api_upload(&mut self, tag: &str, path: impl Into<String>, fields: Vec<(String, String)>, file: (String, Vec<u8>, String)) {
        self.api_results.remove(tag);
        self.api_pending.insert(tag.to_string());
        self.backend.send(Command::ApiUpload { tag: tag.to_string(), path: path.into(), fields, file });
    }

    /// [`Self::api`] for a form that shows what Discord says about it: an
    /// error is Discord's words alone.
    pub fn api_form(&mut self, tag: &str, method: reqwest::Method, path: impl Into<String>, body: Option<Value>) {
        self.api_results.remove(tag);
        self.api_pending.insert(tag.to_string());
        self.backend.send(Command::Account { tag: tag.to_string(), method, path: path.into(), body });
    }

    /// GET `path` under `tag` again, keeping the answer RustCord has on
    /// screen until the new one comes (and if the new one fails).
    pub fn api_refresh(&mut self, tag: &str, path: impl Into<String>) {
        if self.api_pending.insert(tag.to_string()) {
            self.api_refreshing.insert(tag.to_string());
            self.backend.send(Command::Api { tag: tag.to_string(), method: reqwest::Method::GET, path: path.into(), body: None });
        }
    }

    /// GET `path` under `tag` unless it's loaded or loading already.
    pub fn api_get_once(&mut self, tag: &str, path: impl Into<String>) {
        if !self.api_results.contains_key(tag) && !self.api_pending.contains(tag) {
            self.api(tag, reqwest::Method::GET, path, None);
        }
    }

    pub fn api_result(&self, tag: &str) -> Option<&Result<Value, String>> {
        self.api_results.get(tag)
    }

    pub fn api_busy(&self, tag: &str) -> bool {
        self.api_pending.contains(tag)
    }

    /// Take a finished answer (for one-shot actions like "save").
    pub fn api_take(&mut self, tag: &str) -> Option<Result<Value, String>> {
        self.api_results.remove(tag)
    }

    /// Nobody waits for `tag` any more: its answer goes. One still on the
    /// way is only dropped under a tag of its own (see [`own_tag`]).
    pub(crate) fn api_forget(&mut self, tag: &str) {
        self.api_results.remove(tag);
        self.api_pending.remove(tag);
    }

    /// Profiles beyond [`PROFILES_KEPT`] go, the longest-held first: hovering
    /// names fetches ahead of the click, so a long session used to keep
    /// every profile it had passed. One wanted again is fetched again. Never
    /// yours, nor one on screen (the popout, the full profile, the open DM's
    /// side panel), which would not ask for it again.
    fn trim_profiles(&mut self) {
        let dm = self.current_channel.and_then(|c| self.store.channels.get(&c)).filter(|c| c.kind == channel_kind::DM).and_then(|c| c.recipients.first()).map(|u| u.id);
        let shown = [self.store.me_id(), self.profile.as_ref().map(|p| p.user.id), self.full_profile.as_ref().map(|p| p.user.id), dm];
        let mut turns = self.profile_order.len();
        while self.profiles.len() > PROFILES_KEPT && turns > 0 {
            turns -= 1;
            let Some(key) = self.profile_order.pop_front() else { break };
            if shown.contains(&Some(key.0)) {
                self.profile_order.push_back(key);
                continue;
            }
            self.profiles.remove(&key);
            self.profile_asked.remove(&key);
        }
    }

    /// Someone's profile is needed at `place`: asked for if it wasn't yet, or
    /// if it was only for a place that shows less of it.
    pub fn want_profile(&mut self, user: Id, guild: Option<Id>, place: ProfilePlace) {
        self.ask_profile(user, guild, place, false);
    }

    /// Someone's profile opens at `place`: what is held shows at once, and
    /// after a minute it is fetched again, as on Discord's website (so is one
    /// that couldn't be loaded).
    pub fn open_profile_at(&mut self, user: Id, guild: Option<Id>, place: ProfilePlace) {
        self.ask_profile(user, guild, place, true);
    }

    /// Discord hasn't answered yet.
    pub(crate) fn profile_on_its_way(&self, user: Id, guild: Option<Id>) -> bool {
        self.profile_asked.get(&(user, guild)).is_some_and(|asked| asked.waiting)
    }

    fn ask_profile(&mut self, user: Id, guild: Option<Id>, place: ProfilePlace, opened: bool) {
        let key = (user, guild);
        let bot = self.store.users.get(&user).is_some_and(|u| u.bot);
        let ask = place.asks(self.store.me_id() == Some(user), bot);
        let failed = matches!(self.profiles.get(&key), Some(Err(e)) if !e.contains("404") && !e.contains("429"));
        if self.profile_asked.get(&key).is_some_and(|last| !last.again(ask, opened, failed, Instant::now())) {
            return;
        }
        let before = self.profile_asked.get(&key).map(|last| last.ask);
        self.profile_asked.insert(key, ProfileAsked::new(ask, before));
        self.backend.send(Command::FetchProfile { user, guild, ask });
    }

    /// Ask Discord for this channel's member list (and typing events).
    pub fn subscribe_members(&mut self, channel: Id) {
        let channel = self.store.member_list_channel(channel);
        // No member windows for a hidden channel (ShowHiddenChannels port):
        // Discord answers op 37 for it with an error.
        if self.store.channels.get(&channel).is_some_and(|c| self.store.is_hidden(c)) {
            return;
        }
        let Some(guild) = self.store.channels.get(&channel).and_then(|c| c.guild_id) else { return };
        let windows = *self.member_windows.entry(channel).or_insert(1);
        self.backend.send(Command::SubscribeMembers { guild, channel, windows });
    }

    /// Where you'd read up to in `ch`, if it has unread messages.
    fn unread_snapshot(&self, ch: Id) -> Option<NewSince> {
        let last_read = self.store.read_states.get(&ch)?.last_read?;
        // (Muted or not: Discord marks what is new in either.)
        self.store.channels.get(&ch).is_some_and(|c| channel_kind::is_text(c.kind) && self.store.has_news(c, None)).then_some(NewSince { channel: ch, last_read, bar: true, read: None })
    }

    /// Messages arriving in the open channel while RustCord isn't focused or
    /// the chat is covered: remember where you'd read up to, so the
    /// new-messages bar and the NEW line are there when you come back.
    fn track_missed(&mut self, ctx: &egui::Context) {
        let Some(ch) = self.current_channel else { return };
        if self.screen != Screen::Main || (ctx.input(|i| i.focused) && !self.chat_covered(ch)) {
            return;
        }
        if let Some(n) = self.new_since.as_mut().filter(|n| n.channel == ch && n.bar) {
            n.read = None;
            return;
        }
        if let Some(n) = self.unread_snapshot(ch) {
            self.new_since = Some(n);
        }
    }

    /// The bar's "Mark As Read" (and Escape): read up to the newest message.
    pub fn mark_channel_read(&mut self, ch: Id) {
        self.mark_read_there(ch, false);
    }

    /// "Mark As Read" in a channel's menu (and in the Inbox): Discord is told
    /// at once.
    pub fn mark_read_from_menu(&mut self, ch: Id) {
        self.mark_read_there(ch, true);
    }

    fn mark_read_there(&mut self, ch: Id, at_once: bool) {
        self.unread_marker.remove(&ch);
        if self.new_since.is_some_and(|n| n.channel == ch) {
            self.new_since = None;
        }
        // (Never for a hidden channel ShowHiddenChannels lists: not yours to read.)
        if self.store.channels.get(&ch).is_some_and(|c| self.store.is_hidden(c)) {
            return;
        }
        self.send_read_mark(ch, at_once);
    }

    /// Mark the open channel read (and tell Discord), like the official client
    /// does while you're looking at it, and a thread open beside it the same
    /// way.
    fn auto_ack(&mut self) {
        // (Nothing is read before READY says what is unread: last time's
        // picture of it is on screen until then.)
        if !self.demo && self.gateway_session.is_none() {
            return;
        }
        for ch in [self.current_channel, self.split_thread()].into_iter().flatten() {
            if !self.reading(ch) || !self.send_read_mark(ch, false) {
                continue;
            }
            // Something new, read as it came. Discord drops the bar as soon as
            // a chat is read; RustCord opens one at its newest message, where
            // the bar is the way up to the first you missed: it may stay a while.
            const BAR_STAYS: std::time::Duration = std::time::Duration::from_secs(30);
            if let Some(n) = self.new_since.as_mut().filter(|n| n.channel == ch && n.bar) {
                n.bar = n.read.get_or_insert_with(Instant::now).elapsed() < BAR_STAYS;
            }
        }
        // A forum is read by looking at it.
        let forum = |c: &Channel| channel_kind::is_forum(c.kind) && !self.store.is_hidden(c);
        if let Some(ch) = self.current_channel.filter(|ch| self.store.channels.get(ch).is_some_and(forum) && self.facing(*ch)) {
            let first = std::mem::take(&mut self.store.forum_fresh);
            self.send_read_mark(ch, first);
        }
    }

    /// Tells the store what the channel list follows besides the server
    /// itself: which channel is open, and which voice channels show everyone.
    fn follow_open_channel(&mut self) {
        let opened = self.store.open_channel != self.current_channel;
        if !opened && self.store.all_voice == self.voice_all_shown {
            return;
        }
        if opened {
            self.store.channel_opened(self.current_channel);
        }
        self.store.all_voice.clone_from(&self.voice_all_shown);
        self.store.version += 1;
    }

    /// Whether you are looking at `ch`: it is open, with RustCord in front.
    fn facing(&self, ch: Id) -> bool {
        // (Not while onboarding or a page of the server hides the chat.)
        self.screen == Screen::Main
            && (self.current_channel == Some(ch) || self.split_thread() == Some(ch))
            && self.ctx.input(|i| i.focused)
            && !self.onboarding_covers_chat()
            && !self.guild_page_active()
            && !self.chat_covered(ch)
    }

    /// Whether what arrives in `ch` is read as it comes: the chat is open,
    /// down at its newest message, with RustCord in front. Not after "Mark
    /// Unread".
    pub(crate) fn reading(&self, ch: Id) -> bool {
        if !self.facing(ch) {
            return false;
        }
        // (Not while reading history a jump left short of the newest message,
        // nor while last time's page is shown and the new one is on its way.)
        if self.unread_marker.contains_key(&ch) || !self.store.messages.get(&ch).is_some_and(|cm| cm.loaded && !cm.newer && cm.from_cache.is_none() && cm.stale.is_none()) || self.store.channels.get(&ch).is_some_and(|c| self.store.is_hidden(c)) {
            return false;
        }
        // Scrolled up reading history: Discord marks it read only once you're
        // back at the bottom (the new-messages bar stays meanwhile).
        self.ctx.data(|d| d.get_temp::<bool>(egui::Id::new(("chat_at_bottom", ch.0)))) != Some(false)
    }

    /// `ch` is read up to its newest message: shown at once, and Discord is
    /// told a little later, as its web client does (see [`Command::Ack`]).
    /// Whether there was anything unread.
    fn send_read_mark(&mut self, ch: Id, at_once: bool) -> bool {
        // (A forum is read up to now, whichever post was the last.)
        let forum = self.store.channels.get(&ch).is_some_and(|c| channel_kind::is_forum(c.kind));
        let mark = if forum { self.store.mark_forum_read(ch, Id::from_timestamp_ms(now_ms())) } else { self.store.mark_read(ch) };
        let Some(mark) = mark else { return false };
        self.tell_read(ch, mark, at_once);
        // With the last of a forum's new posts the forum is read as well.
        if let Some(forum) = self.store.forum_done(ch) {
            if let Some(mark) = self.store.mark_read(forum) {
                self.tell_read(forum, mark, false);
            }
        }
        true
    }

    fn tell_read(&mut self, ch: Id, mark: crate::store::ReadMark, at_once: bool) {
        let open = self.current_channel == Some(ch) || self.split_thread() == Some(ch);
        let viewed = match mark.viewed {
            0 if open => Some(discord::http::viewed_day(now_ms())),
            0 => None,
            day => Some(day),
        };
        self.backend.send(Command::Ack { channel: ch, msg: mark.msg, viewed, flags: mark.flags, at_once: at_once || mark.mentioned });
    }

    /// Request history for a channel if it's not loaded (or stale).
    pub fn ensure_loaded(&mut self, channel: Id) {
        self.note_open_page();
        // Hidden channel (ShowHiddenChannels port): nothing to fetch, and
        // Discord would answer with 403.
        if self.store.channels.get(&channel).is_some_and(|c| self.store.is_hidden(c)) {
            return;
        }
        self.store.touch_messages(channel);
        {
            let marks = self.scroll_marks.borrow();
            self.store.compact_unviewed(|c| marks.get(&c).map(|&(m, _)| m));
        }
        let cm = self.store.messages.entry(channel).or_default();
        if cm.loading() || cm.error.is_some() {
            return;
        }
        if !cm.loaded || cm.from_cache.is_some() || cm.stale.is_some() {
            // A jump into it: only the page around that message, as on
            // Discord web, and none of the newest ones first.
            if let Some((_, msg, _)) = self.pending_jump.filter(|(c, _, _)| *c == channel) {
                self.pending_jump = Some((channel, msg, 1));
                self.fetch_page(channel, Page::Around(msg));
                return;
            }
            // Show the page you saw last time (read from disk in the
            // background, never on this thread) while the fresh one loads;
            // the fresh page then replaces it.
            if !cm.loaded && cm.list.is_empty() && !self.demo {
                if let Some(account) = self.account {
                    self.backend.send(Command::LoadCachedMessages { account, channel });
                }
            }
            self.fetch_page(channel, Page::Latest);
        }
    }

    /// Ask for a page of a channel's messages, as many as Discord web would
    /// for a window like this one.
    fn fetch_page(&mut self, channel: Id, page: Page) {
        let size = page.size(self.ctx.screen_rect().height(), self.prefs.compact_chat, self.prefs.chat_font_size);
        let request = self.store.page_asked(channel, page);
        self.backend.send(Command::FetchMessages { channel, page, size, request });
    }

    /// Scroll to `msg` and flash it (a reply's original, a search hit, a pin,
    /// "View Poll"). If it isn't loaded, Discord web's jump: one page around
    /// it (`attempt` 1 once that's been asked for), which replaces the list
    /// when it's far back (see `ChannelMessages::newer`).
    pub fn jump_to_message(&mut self, channel: Id, msg: Id, attempt: u8) {
        let Some(cm) = self.store.messages.get(&channel) else { return };
        // To the chat's very top (`jump_to_top`): there, once its first
        // messages are.
        let to_top = crate::ui::chat::to_top_id(channel);
        let top = msg == channel && self.ctx.data(|d| d.get_temp::<f64>(to_top)).is_some();
        if top && (attempt > 0 || cm.loaded && !cm.has_more && cm.stale.is_none() && cm.from_cache.is_none()) {
            self.pending_jump = None;
            let until = self.ctx.input(|i| i.time) + 1.0;
            self.ctx.data_mut(|d| d.insert_temp(to_top, until));
            self.ctx.request_repaint();
            return;
        }
        // (From before a reconnect: the page around it, as what's loaded there
        // may go with the newest page.)
        if !top && cm.stale.is_none() && cm.list.iter().any(|m| m.id == msg) {
            self.pending_jump = None;
            self.ctx.data_mut(|d| d.insert_temp(egui::Id::new(("jump_to", channel.0)), (msg, 0.0f64, false)));
            self.ctx.request_repaint();
            return;
        }
        // An in-flight history request can still contain the target. Retry
        // on completion without charging this jump for a page it didn't request.
        if cm.loading() {
            self.pending_jump = Some((channel, msg, attempt));
            return;
        }
        if attempt == 0 {
            self.pending_jump = Some((channel, msg, 1));
            self.fetch_page(channel, Page::Around(msg));
        } else {
            self.pending_jump = None;
            self.toast(crate::i18n::tr("Couldn't find that message (it may have been deleted)."), false);
        }
    }

    /// To a chat's very first message, or a post's title (the arrow over the
    /// chat). If that isn't loaded, with one request, as for any jump: the
    /// page around the chat's own id, which is as old as the chat.
    pub fn jump_to_top(&mut self, channel: Id) {
        if self.scroll_restore.get().is_some_and(|r| r.0 == channel) {
            self.scroll_restore.set(None);
        }
        self.ctx.data_mut(|d| {
            d.remove::<f64>(egui::Id::new(("sent_to_bottom", channel.0)));
            d.insert_temp(crate::ui::chat::to_top_id(channel), f64::INFINITY);
        });
        self.jump_to_message(channel, channel, 0);
    }

    /// The page around the message you were reading in a chat, for going back
    /// there (see `scroll_restore`) once it's no longer loaded.
    pub fn load_place(&mut self, channel: Id, msg: Id) {
        if self.store.messages.get(&channel).is_some_and(|cm| !cm.loading()) {
            self.fetch_page(channel, Page::Around(msg));
        }
    }

    pub fn load_older(&mut self, channel: Id) {
        let Some(cm) = self.store.messages.get(&channel) else { return };
        if cm.loading() || !cm.has_more {
            return;
        }
        let page = match cm.list.first() {
            Some(m) => Page::Before(m.id),
            // (All that a jump back loaded has been deleted since.)
            None if cm.newer => return self.scroll_to_present(channel),
            None => Page::Latest,
        };
        self.fetch_page(channel, page);
    }

    /// The next page below history a jump loaded (as you scroll down to it).
    pub fn load_newer(&mut self, channel: Id) {
        let Some(cm) = self.store.messages.get(&channel) else { return };
        if cm.loading() || !cm.newer {
            return;
        }
        let Some(after) = cm.list.iter().rev().find(|m| m.in_history()).map(|m| m.id) else { return self.scroll_to_present(channel) };
        self.fetch_page(channel, Page::After(after));
    }

    pub fn retry_load(&mut self, channel: Id) {
        if let Some(cm) = self.store.messages.get_mut(&channel) {
            cm.error = None;
        }
        match self.pending_jump.filter(|(c, _, _)| *c == channel) {
            // (A jump whose page didn't load, with others there.)
            Some((_, msg, _)) if self.store.messages.get(&channel).is_some_and(|cm| cm.loaded) => self.jump_to_message(channel, msg, 0),
            _ => self.ensure_loaded(channel),
        }
    }

    // ---- sending ------------------------------------------------------------

    /// Takes a chat down to its newest message, wherever it was scrolled
    /// (see `message_list`), and it doesn't come back up there later: after
    /// sending, and Discord's Jump To Present.
    pub fn scroll_to_present(&mut self, channel: Id) {
        // History a jump went back to: the newest messages again, kept aside
        // or loaded anew.
        if self.store.messages.get(&channel).is_some_and(|cm| cm.newer) {
            self.pending_jump = self.pending_jump.filter(|(c, _, _)| *c != channel);
            if !self.store.back_to_present(channel) {
                self.fetch_page(channel, Page::Latest);
            }
        }
        if self.scroll_restore.get().is_some_and(|r| r.0 == channel) {
            self.scroll_restore.set(None);
        }
        let until = self.ctx.input(|i| i.time) + 1.0;
        self.ctx.data_mut(|d| {
            d.remove::<f64>(crate::ui::chat::to_top_id(channel));
            d.insert_temp(egui::Id::new(("sent_to_bottom", channel.0)), until);
        });
        self.scroll_marks.borrow_mut().remove(&channel);
        self.ctx.request_repaint();
    }

    /// You sent something in `channel`: a chat at its newest message follows
    /// it. Scrolled up, you stay where you read and a button over the chat's
    /// bottom says there is something new ("sent_below"), unless Settings has
    /// it that sending takes you down.
    fn show_sent(&mut self, channel: Id) {
        // (Who answers has seen what was new.)
        if let Some(n) = self.new_since.as_mut().filter(|n| n.channel == channel) {
            n.bar = false;
        }
        let marks = |what: &'static str| egui::Id::new((what, channel.0));
        let (at_bottom, going) = self.ctx.data(|d| (d.get_temp::<bool>(marks("chat_at_bottom")), d.get_temp::<f64>(marks("sent_to_bottom")).is_some()));
        let back_in_time = self.store.messages.get(&channel).is_some_and(|cm| cm.newer);
        if self.prefs.send_goes_down || !back_in_time && (going || at_bottom != Some(false)) {
            self.scroll_to_present(channel);
        } else {
            self.ctx.data_mut(|d| d.insert_temp(marks("sent_below"), true));
        }
    }

    pub fn send_message(&mut self, channel: Id, typed: String) {
        let content = self.outgoing_text(&typed, channel);
        let Some(faked) = self.fake_nitro_emojis(&content, channel) else {
            self.send_prepared(channel, content, None, None);
            return;
        };
        // (The emoji FakeNitro made links count as used, as they would have.)
        let used = Some(crate::ui::emoji_frecency::keys_in_text(&content));
        if self.fake_nitro_asks(channel) {
            self.fake_nitro_ask = Some(crate::ui::fake_nitro::Ask::Send { channel, content: faked, typed, used, uploads: None });
        } else {
            self.send_prepared(channel, faked, None, used);
        }
    }

    /// Slowmode doesn't let you send in `channel` yet: its timer flashes red
    /// (Discord's EMPHASIZE_SLOWMODE_COOLDOWN).
    pub(crate) fn slowmode_holds(&mut self, channel: Id) -> bool {
        let waits = self.slowmode_left(channel).is_some();
        if waits {
            self.slowmode_flash = Some((channel, Instant::now()));
        }
        waits
    }

    /// How long until slowmode lets you send in `channel` again.
    pub fn slowmode_left(&self, channel: Id) -> Option<Duration> {
        match *self.slowmode_ends.get(&channel)? {
            SlowWait::Sending => self.slowmode_interval(channel).map(Duration::from_millis),
            SlowWait::Until(end) => end.checked_duration_since(Instant::now()).filter(|d| !d.is_zero()),
        }
    }

    /// Whether slowmode's wait in `channel` runs: not while your message is
    /// still on its way (files uploading, a captcha).
    pub fn slowmode_counts(&self, channel: Id) -> bool {
        matches!(self.slowmode_ends.get(&channel), Some(SlowWait::Until(_)))
    }

    /// How long slowmode makes you wait between messages in `channel`, in
    /// milliseconds. None without slowmode, or if you bypass it.
    fn slowmode_interval(&self, channel: Id) -> Option<u64> {
        let c = self.store.channels.get(&channel)?;
        (c.rate_limit_per_user > 0 && !self.store.bypasses_slowmode(c)).then(|| u64::from(c.rate_limit_per_user) * 1000)
    }

    /// A message is on its way in `channel`: the next one waits, and
    /// slowmode's time starts once Discord has this one.
    fn start_slowmode(&mut self, channel: Id) {
        if self.slowmode_interval(channel).is_some() {
            self.slowmode_ends.insert(channel, SlowWait::Sending);
        } else {
            self.slowmode_ends.remove(&channel);
        }
    }

    /// Discord has your message in `channel`: slowmode's time starts.
    pub(crate) fn message_sent(&mut self, channel: Id) {
        if let Some(ms) = self.slowmode_interval(channel) {
            self.slowmode_wait(channel, ms);
        }
    }

    /// Slowmode lets you write in `channel` again in `ms` (and 100 ms, as
    /// Discord counts it).
    fn slowmode_wait(&mut self, channel: Id, ms: u64) {
        let now = Instant::now();
        self.slowmode_ends.retain(|_, wait| !matches!(wait, SlowWait::Until(end) if *end <= now));
        self.slowmode_ends.insert(channel, SlowWait::Until(now + Duration::from_millis(ms + 100)));
    }

    /// Send a message as it is: with `uploads`, or the message box's files
    /// when None. `used`: the emoji it counts as using (when None, the ones
    /// in it).
    pub fn send_prepared(&mut self, channel: Id, content: String, uploads: Option<Vec<discord::model::Upload>>, used: Option<Vec<String>>) {
        self.send_prepared_with(channel, content, uploads, used, None);
    }

    /// Text written elsewhere than in the message box (a notification, the
    /// overlay, Game Mode): the box keeps its files, the message it replies to
    /// and its /tts.
    pub(crate) fn send_beside_box(&mut self, channel: Id, content: String, answers: Option<Id>) {
        let (reply, tts) = (self.reply.take(), self.tts_next.take());
        // (Also to a message that isn't in memory any more: Discord knows it.)
        self.reply = answers.map(|msg| {
            let known = self.reply_target(channel, msg);
            known.unwrap_or_else(|| ReplyTarget { channel, msg, author: String::new(), mention: self.rencord.reply_mention(channel, Id(0)) })
        });
        self.send_prepared(channel, content, Some(Vec::new()), None);
        (self.reply, self.tts_next) = (reply, tts);
    }

    /// [`send_prepared`](Self::send_prepared), or with `voice` a voice message: no text,
    /// Discord's voice message flag, and the one upload (the recording) described. Gives
    /// back the nonce it goes out with (None: it was held back).
    pub fn send_prepared_with(&mut self, channel: Id, content: String, uploads: Option<Vec<discord::model::Upload>>, used: Option<Vec<String>>, voice: Option<discord::model::VoiceMessageMeta>) -> Option<Id> {
        // (The message box's files wait for CompressToFit; a voice message
        // brings its own upload.)
        if uploads.is_none() && self.compressing(channel) {
            self.toast(crate::i18n::tr("Wait for compression to finish."), true);
            return None;
        }
        let me = self.store.me.clone()?;
        // Talking in a channel catches you up (no more bar or NEW line).
        if self.new_since.is_some_and(|n| n.channel == channel) {
            self.new_since = None;
        }
        self.show_sent(channel);
        let nonce = new_nonce();
        let guild_id = self.store.channels.get(&channel).and_then(|c| c.guild_id);
        let (out, reply) = self.written(channel, content, uploads, voice, nonce)?;
        // (Not for one that doesn't go out, such as "@silent" and nothing else.)
        self.start_slowmode(channel);
        let uploading = out.uploads.len();

        let referenced = reply
            .as_ref()
            .and_then(|r| self.store.message(channel, r.msg).cloned())
            .map(Box::new);
        // (A reply that pings names its author, as it comes back from Discord.)
        let mentions = referenced.as_ref().filter(|_| reply.as_ref().is_some_and(|r| r.mention)).map(|m| m.author.clone()).into_iter().collect();
        // (Below what's shown even with the PC's clock behind Discord's, #273:
        // the echo and failures find it by its nonce, not this id.)
        let after = self.store.messages.get(&channel).and_then(|cm| cm.list.last()).map_or(nonce, |m| Id(m.id.0 + 1));
        let local = Message {
            id: nonce.max(after),
            channel_id: channel,
            guild_id,
            author: me,
            content: out.content.clone(),
            timestamp: chrono::Utc::now().to_rfc3339(),
            nonce: Some(Value::String(out.nonce.clone())),
            flags: out.flags & discord::model::SILENT_MESSAGE,
            kind: if referenced.is_some() { 19 } else { 0 },
            referenced_message: referenced,
            mentions,
            meta: LocalMeta { pending: true, uploading, outgoing: Some(std::sync::Arc::new(out.clone())), ..Default::default() },
            ..Default::default()
        };
        self.store.insert_message(local);
        self.typing_signal.message_sent(channel);
        // (Counts towards Frequently Used, as Discord counts emoji you send.)
        self.track_emoji(used.unwrap_or_else(|| crate::ui::emoji_frecency::keys_in_text(&out.content)), false);
        self.backend.send(Command::Send(out));
        Some(nonce)
    }

    /// Hand what you wrote in `channel` to Discord's scheduler, which sends it
    /// at `at` (an ISO time). `uploads`: as in [`Self::send_prepared`].
    pub fn schedule_message(&mut self, channel: Id, content: String, uploads: Option<Vec<discord::model::Upload>>, at: String) {
        if let Some((message, _)) = self.written(channel, content, uploads, None, new_nonce()) {
            self.schedule(message, at);
        }
    }

    /// [`Self::schedule_message`], with the message as it goes. Answered as
    /// "sched:create".
    pub(crate) fn schedule(&mut self, message: OutgoingMessage, at: String) {
        let tag = "sched:create".to_owned();
        self.api_results.remove(&tag);
        self.api_pending.insert(tag.clone());
        self.backend.send(Command::Schedule { tag, message, at });
    }

    /// The message to send for what you wrote in `channel`, and what it
    /// replies to: with its files (the message box's when `uploads` is None)
    /// and as the plugins make it. None when a plugin holds it back or there
    /// is nothing in it.
    pub(crate) fn written(
        &mut self,
        channel: Id,
        content: String,
        uploads: Option<Vec<discord::model::Upload>>,
        voice: Option<discord::model::VoiceMessageMeta>,
        nonce: Id,
    ) -> Option<(OutgoingMessage, Option<ReplyTarget>)> {
        let guild_id = self.store.channels.get(&channel).and_then(|c| c.guild_id);
        let reply = self.reply.take().filter(|r| r.channel == channel);
        let mut out = OutgoingMessage {
            channel_id: channel,
            content,
            nonce: nonce.to_string(),
            message_reference: reply
                .as_ref()
                .map(|r| MessageReference { kind: 0, message_id: r.msg, channel_id: channel, guild_id, forward_only: None }),
            allowed_mentions: reply.as_ref().filter(|r| !r.mention).map(|_| AllowedMentions::all_but_reply()),
            tts: voice.is_none() && self.tts_next.take_if(|c| *c == channel).is_some(),
            ..Default::default()
        };
        if let Some(voice) = voice {
            out.flags |= crate::voice_message::IS_VOICE_MESSAGE;
            out.voice = Some(voice);
        }

        // The files go in before the plugins look (AnonymiseFileNames renames
        // them); the message box keeps its own until nothing blocks the message.
        let from_box = uploads.is_none();
        out.uploads = match uploads {
            Some(files) => files,
            None => self.uploads.get(&channel).map(|list| list.iter().map(crate::features::PendingUpload::to_upload).collect()).unwrap_or_default(),
        };
        if !self.rencord.before_send(&mut out) {
            self.toast(crate::i18n::tr("A Rencord plugin blocked this message."), false);
            return None;
        }
        self.notify_plugin_failure();
        self.after_silent_send();
        if let (text, flags @ 1..) = discord::model::message_text(&out.content) {
            out.content = text.to_owned();
            out.flags |= flags;
        }
        if from_box {
            self.uploads.remove(&channel);
        }
        // (Discord refuses text on a voice message, whatever a plugin added.)
        if out.voice.is_some() {
            out.content.clear();
        }
        let empty = out.content.trim().is_empty() && out.uploads.is_empty();
        (!empty).then_some((out, reply))
    }

    /// Invite `channel` to your game (`kind` 1), to listen along (3) or to
    /// watch along (4): an empty message carrying the activity, as Discord
    /// web sends it (its session, or this one; its party; its app).
    pub fn send_activity_invite(&mut self, channel: Id, kind: u8, a: &discord::model::Activity) {
        let Some(me) = self.store.me.clone() else { return };
        let Some(session) = a.session_id.clone().or_else(|| self.store.session_id.clone()) else { return };
        let party = a.party.as_ref().and_then(|p| p.id.clone());
        let mut activity = serde_json::json!({ "type": kind, "session_id": session });
        if let Some(p) = &party {
            activity["party_id"] = Value::String(p.clone());
        }
        let nonce = new_nonce();
        let out = OutgoingMessage { channel_id: channel, nonce: nonce.to_string(), activity: Some(activity), application_id: a.application_id, ..Default::default() };
        self.show_sent(channel);
        let after = self.store.messages.get(&channel).and_then(|cm| cm.list.last()).map_or(nonce, |m| Id(m.id.0 + 1));
        let local = Message {
            id: nonce.max(after),
            channel_id: channel,
            guild_id: self.store.channels.get(&channel).and_then(|c| c.guild_id),
            author: me,
            timestamp: chrono::Utc::now().to_rfc3339(),
            nonce: Some(Value::String(out.nonce.clone())),
            activity: Some(Box::new(discord::model::MessageActivity { kind, party_id: party, ..Default::default() })),
            meta: LocalMeta { pending: true, outgoing: Some(std::sync::Arc::new(out.clone())), ..Default::default() },
            ..Default::default()
        };
        self.store.insert_message(local);
        self.backend.send(Command::Send(out));
    }

    pub fn retry_message(&mut self, channel: Id, msg: Id) {
        let Some(m) = self.store.message_mut(channel, msg).filter(|m| m.meta.failed) else { return };
        // Reuse the nonce and post-plugin payload. Captcha answers are single-use.
        let Some(mut out) = m.meta.outgoing.as_deref().cloned() else { return };
        out.location = Some("explicit_retry");
        m.meta.pending = true;
        m.meta.failed = false;
        m.meta.uploading = out.uploads.len();
        self.backend.send(Command::Send(out));
    }

    /// Battery Saver: High Performance Mode's savings while the PC runs on
    /// its battery.
    pub fn battery_tick(&mut self) {
        let wanted = self.prefs.battery_saver;
        if !wanted && !crate::battery::saving() || self.battery_checked.is_some_and(|at| at.elapsed() < crate::battery::EVERY) {
            return;
        }
        self.battery_checked = Some(Instant::now());
        if crate::battery::set_saving(wanted && crate::battery::power() == crate::battery::Power::OnBattery) {
            crate::features::apply_prefs(&self.prefs);
            self.apply_discord_settings();
            self.ctx.request_repaint();
        }
    }

    /// Say you're typing once the signal is due (see `typing_signal`), and
    /// draw a frame then. (Not where five others are typing already: Discord
    /// shows "Several people are typing" there.)
    fn typing_tick(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        if let Some(channel) = self.typing_signal.due(now) {
            if self.store.typing_users(channel).len() < 5 && self.rencord.typing(channel) {
                self.backend.send(Command::Typing(channel));
            }
        }
        if let Some(at) = self.typing_signal.next() {
            ctx.request_repaint_after(at.saturating_duration_since(now));
        }
    }

    pub fn start_reply(&mut self, channel: Id, msg: Id) {
        let Some(target) = self.reply_target(channel, msg) else { return };
        self.reply = Some(target);
        self.ctx.memory_mut(|mem| mem.request_focus(egui::Id::new(("composer", channel.0))));
    }

    /// An answer to this message, if it's still there.
    fn reply_target(&mut self, channel: Id, msg: Id) -> Option<ReplyTarget> {
        let m = self.store.message(channel, msg)?;
        // Like Discord: replies ping the author, except when it's yourself,
        // with Shift held, or when a plugin such as NoReplyMention starts
        // them with "@" off.
        let mine = Some(m.author.id) == self.store.me_id();
        let author_id = m.author.id;
        let author = self.store.nick_in(None, Some(channel), author_id).unwrap_or_else(|| crate::streamer::author(m).into_owned());
        let mention = !mine && !self.ctx.input(|i| i.modifiers.shift) && self.rencord.reply_mention(channel, author_id);
        Some(ReplyTarget { channel, msg, author, mention })
    }

    /// Add your reaction (`burst`: your Super Reaction) if you haven't
    /// reacted with this emoji, else remove it. In a server you only
    /// preview, Discord's "join first" popout opens instead. True when it
    /// was sent. `location`: where it was clicked (see `react_from`).
    pub fn toggle_reaction(&mut self, channel: Id, msg: Id, emoji: ReactionEmoji, burst: bool, location: &'static str) -> bool {
        if self.join_first(channel, crate::ui::discover::JoinAsk::React) {
            return false;
        }
        let emoji = as_discord_spells(emoji);
        if self.any_copy(channel, msg).is_none() {
            return false;
        }
        let (mine, other) = self.my_reactions_with(channel, msg, &emoji, burst);
        // Discord: not both kinds with one emoji.
        if !mine && other {
            crate::ui::super_reactions::open_both_kinds_refused(&self.ctx);
            return false;
        }
        if !mine {
            self.track_reaction(&emoji);
        }
        // Shown at once; taken back if Discord refuses (ReactFailed).
        self.show_my_reaction(channel, msg, &emoji, !mine, burst);
        self.send_in(channel, Command::React { channel, msg, emoji, add: !mine, burst, location });
        true
    }

    /// A Super Reaction's burst plays on its message as it arrives. (Yours
    /// played as you gave it, unless another device of yours did.)
    fn burst_arrived(&mut self, event: &str, d: &serde_json::Value) {
        if event != "MESSAGE_REACTION_ADD" || !(d["burst"] == true || d["type"] == 1) || !crate::ui::message_motion::live() {
            return;
        }
        let (Some(channel), Some(msg)) = (Id::from_value(&d["channel_id"]), Id::from_value(&d["message_id"])) else { return };
        let emoji = <ReactionEmoji as serde::Deserialize>::deserialize(&d["emoji"]).unwrap_or_default();
        if self.store.reaction_is_mine(d) && self.my_reactions_with(channel, msg, &emoji, true).0 {
            return;
        }
        let now = self.ctx.input(|i| i.time);
        self.message_motion.get_mut().burst(msg, crate::ui::message_motion::emoji_key(&emoji), now);
    }

    /// Your reaction added to (or taken from) every copy of the message: the
    /// chat's, and one a search found.
    pub(crate) fn show_my_reaction(&mut self, channel: Id, msg: Id, emoji: &ReactionEmoji, add: bool, burst: bool) {
        if add && burst {
            let now = self.ctx.input(|i| i.time);
            self.message_motion.get_mut().burst(msg, crate::ui::message_motion::emoji_key(emoji), now);
        }
        self.store.my_reaction(channel, msg, emoji.clone(), add, burst);
        self.other_copies_mut(channel, msg, |m| crate::store::count_reaction(m, emoji.clone(), add, true, burst));
    }

    pub fn start_edit(&mut self, channel: Id, msg: Id) {
        let Some(m) = self.store.message(channel, msg) else { return };
        if !m.is_live() || Some(m.author.id) != self.store.me_id() {
            return;
        }
        let content = m.content.clone();
        let text = self.mentions_by_name(&content, channel);
        self.editing = Some(EditState { channel, msg, before: text.clone(), text, rect: None, focus: true });
    }

    pub fn save_edit(&mut self) {
        let Some(mut e) = self.editing.take() else { return };
        if e.text == e.before {
            return;
        }
        let typed = e.text.clone();
        // Emoji and mentions typed by name, as when sending.
        e.text = self.outgoing_text(&typed, e.channel);
        let unchanged = self.store.message(e.channel, e.msg).is_some_and(|m| m.content == e.text);
        if unchanged {
            return;
        }
        if e.text.trim().is_empty() && self.store.message(e.channel, e.msg).is_some_and(|m| m.attachments.is_empty()) {
            // Emptied: Discord asks whether to delete the message instead.
            if let Some(m) = self.store.message(e.channel, e.msg).cloned() {
                self.ask_delete(m);
            }
            return;
        }
        if let Some(faked) = self.fake_nitro_emojis(&e.text, e.channel) {
            e.text = faked;
            if self.fake_nitro_asks(e.channel) {
                self.fake_nitro_ask = Some(crate::ui::fake_nitro::Ask::Edit { edit: e, typed });
                return;
            }
        }
        self.submit_edit(e);
    }

    pub(crate) fn notify_plugin_failure(&mut self) {
        if self.rencord.external.take_failure() {
            self.toast(crate::i18n::tr("Plugin disabled after an error."), true);
        }
    }

    /// Fetch USRBG's list once while the plugin is on; anything kept is
    /// dropped as soon as it's switched off, so the host is only ever asked
    /// while the user has the plugin enabled.
    fn usrbg_tick(&mut self) {
        if self.rencord.enabled(rencord::plugins::usrbg::ID).is_none() {
            if self.usrbg.is_some() || self.usrbg_loading || self.usrbg_failed {
                self.usrbg = None;
                self.usrbg_loading = false;
                self.usrbg_failed = false;
            }
            return;
        }
        if self.usrbg.is_some() || self.usrbg_loading || self.usrbg_failed {
            return;
        }
        self.usrbg_loading = true;
        self.backend.send(Command::FetchUsrbg);
    }

    fn usrbg_finished(&mut self, result: Result<rencord::plugins::usrbg::Data, String>) {
        self.usrbg_loading = false;
        if self.rencord.enabled(rencord::plugins::usrbg::ID).is_none() {
            self.usrbg = None;
            self.usrbg_failed = false;
            return;
        }
        match result {
            Ok(data) => {
                self.usrbg = Some(data);
                self.usrbg_failed = false;
            }
            Err(e) => {
                log::info!("usrbg: the banner list wasn't loaded: {e}");
                self.usrbg_failed = true;
            }
        }
    }

    /// The banner to draw for `user`: their USRBG banner when the plugin
    /// picks it, else `nitro` (the profile's own banner) unchanged.
    pub(crate) fn banner_with_usrbg(&self, user: Id, nitro: Option<String>) -> Option<String> {
        if let Some(plugin) = self.rencord.enabled(rencord::plugins::usrbg::ID) {
            let options = rencord::plugins::usrbg::Options::new(&plugin.settings);
            if let Some(url) = options.banner(user, nitro.as_deref(), self.usrbg.as_ref()) {
                return Some(url);
            }
        }
        nitro
    }

    /// The USRBG background for a voice tile, when the plugin and its
    /// Voice backgrounds setting are on.
    pub(crate) fn usrbg_voice_background(&self, user: Id) -> Option<String> {
        let plugin = self.rencord.enabled(rencord::plugins::usrbg::ID)?;
        let options = rencord::plugins::usrbg::Options::new(&plugin.settings);
        options.voice_background_url(user, self.usrbg.as_ref())
    }

    /// Send an edit as it is (Rencord plugins still have their say).
    pub fn submit_edit(&mut self, mut e: EditState) {
        if !self.rencord.before_edit(e.channel, &mut e.text) {
            self.toast(crate::i18n::tr("A Rencord plugin blocked this edit."), false);
            return;
        }
        self.notify_plugin_failure();
        // A reply sent without a ping is edited without one (as Discord web
        // does), or the edit would make it a mention.
        let mentions = self.store.message(e.channel, e.msg).filter(|m| m.kind == 19).and_then(|m| {
            let author = m.referenced_message.as_ref()?.author.id;
            (!m.mentions.iter().any(|u| u.id == author)).then(AllowedMentions::all_but_reply)
        });
        // Shown at once (and logged, like Discord's echo of it would be);
        // put back if Discord refuses.
        if let Some(old) = self.store.message(e.channel, e.msg).cloned() {
            let mut new = old.clone();
            new.content = e.text.clone();
            new.edited_timestamp = Some(chrono::Utc::now().to_rfc3339());
            self.rencord.message_update(&old, &mut new);
            if let Some(slot) = self.store.message_mut(e.channel, e.msg) {
                *slot = new;
            }
            self.unconfirmed.push((e.msg, false, old));
        }
        self.send_in(e.channel, Command::Edit { channel: e.channel, id: e.msg, content: e.text, mentions });
    }

    pub fn delete_message(&mut self, channel: Id, msg: Id) {
        let Some(m) = self.store.message(channel, msg).cloned() else { return };
        if m.meta.failed || m.meta.pending {
            self.store.remove_message(channel, msg);
            return;
        }
        // Gone at once (fading out in the open chat); back if Discord refuses.
        self.unconfirmed.push((msg, true, m));
        self.delete_message_locally(channel, msg);
        self.send_in(channel, Command::Delete { channel, id: msg });
    }

    /// Whether Discord has yet to answer for a message deleted here.
    pub fn awaits_deletion(&self, msg: Id) -> bool {
        self.unconfirmed.iter().any(|(m, deleted, _)| *m == msg && *deleted)
    }

    /// Discord's answer to an edit or delete RustCord already shows: kept,
    /// or on an error the message as it was before, and a toast.
    fn message_changed(&mut self, channel: Id, msg: Id, deleted: bool, error: Option<String>) {
        let picked = deleted && self.picked.answered(channel, msg, error.is_none());
        let before = self.unconfirmed.iter().position(|(m, d, _)| *m == msg && *d == deleted).map(|i| self.unconfirmed.remove(i).2);
        let Some(error) = error else { return };
        match before {
            Some(before) => {
                if let Some(slot) = self.store.message_mut(channel, msg) {
                    *slot = before;
                } else if deleted {
                    self.message_motion.get_mut().restored(msg);
                    self.store.insert_message(before);
                }
            }
            // (One of several being deleted, too far up to be in memory.)
            None if picked => {}
            None => return,
        }
        let text = if deleted { "Couldn't delete message: {e}" } else { "Couldn't edit message: {e}" };
        self.toast(crate::i18n::trf(text, &[("e", &error)]), true);
    }

    pub fn run_plugin_action(&mut self, channel: Id, msg: Id, plugin: usize, action: &str) {
        let mut was_fake = false;
        let outcome = match self.store.message_mut(channel, msg) {
            Some(m) => self.rencord.run_message_action(plugin, action, m),
            None => {
                // A Rencord fake message (FakeMessage) isn't in the store:
                // hand the plugin its fake copy, then save its new state.
                let Some(mut fake) = self.rencord.fake_message(channel, msg) else { return };
                was_fake = true;
                self.rencord.run_message_action(plugin, action, &mut fake)
            }
        };
        if was_fake {
            self.rencord.save();
        }
        match outcome {
            rencord::ActionOutcome::RemoveMessage => self.store.remove_message(channel, msg),
            rencord::ActionOutcome::OpenUrl(url) if url.starts_with("https://") => self.ctx.open_url(egui::OpenUrl::new_tab(url)),
            rencord::ActionOutcome::CopyText(text) => self.ctx.copy_text(text),
            rencord::ActionOutcome::ShowRaw { text, data } => self.show_raw_message(text, data),
            rencord::ActionOutcome::InsertMention(user) => {
                if self.store.channels.get(&channel).is_some_and(|c| self.store.can_send(c)) {
                    let draft = self.drafts.entry(channel).or_default();
                    rencord::plugins::quick_mention::append(draft, user);
                    let caret = draft.chars().count();
                    let id = egui::Id::new(("composer", channel.0));
                    let mut state = egui::TextEdit::load_state(&self.ctx, id).unwrap_or_default();
                    state.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(caret))));
                    state.store(&self.ctx, id);
                    self.compose.focus_composer = true;
                }
            }
            rencord::ActionOutcome::Translate { from, to, below, online } => {
                if let Some(m) = self.store.message(channel, msg) {
                    let text = m.content.clone();
                    let context = self.store.messages.get(&channel).map(|c| crate::translate::context(&c.list, msg)).unwrap_or_default();
                    self.translator.translate(&self.ctx, msg, &text, context, from.as_deref(), to.as_deref(), below, online);
                }
            }
            _ => {}
        }
    }

    // ---- themes -------------------------------------------------------------

    fn restore_theme(&mut self) {
        match self.rencord.theme.source.clone() {
            Some(src) if src.starts_with("https://") => {
                self.theme_status = crate::i18n::trf("Loading {src}…", &[("src", &src)]);
                self.backend.send(Command::FetchTheme(src));
                self.apply_theme();
            }
            Some(src) if src.starts_with("http://") => {
                self.theme_status = THEME_HTTPS_ONLY.into();
                self.apply_theme();
            }
            Some(src) => self.load_theme_file(&src),
            None => self.apply_theme(),
        }
        self.fetch_quick_imports();
    }

    pub fn load_theme_source(&mut self, src: String) {
        let src = crate::theme_files::normalize_source(&src);
        if src.is_empty() {
            return;
        }
        if src.starts_with("http://") {
            self.theme_status = THEME_HTTPS_ONLY.into();
            return;
        }
        self.theme_input = src.clone();
        self.rencord.theme.source = Some(src.clone());
        self.rencord.save();
        if src.starts_with("https://") {
            self.theme_status = crate::i18n::trf("Loading {src}…", &[("src", &src)]);
            self.backend.send(Command::FetchTheme(src));
        } else {
            self.load_theme_file(&src);
        }
    }

    /// A theme file on this PC; its `@import`s are fetched after it.
    fn load_theme_file(&mut self, path: &str) {
        self.theme_extra.generation += 1;
        self.theme_extra.imports.clear();
        match std::fs::metadata(path).map(|m| m.len()) {
            Ok(size) if size > crate::theme_files::MAX_BYTES => {
                self.theme_status = crate::i18n::trf("The file is over {mb} MB, too big for a theme.", &[("mb", &(crate::theme_files::MAX_BYTES / (1024 * 1024)))]);
            }
            _ => match std::fs::read(path) {
                Ok(bytes) => {
                    self.theme_css = String::from_utf8_lossy(&bytes).into_owned();
                    self.theme_status = crate::i18n::trf("Loaded {path}", &[("path", &path)]);
                    if !rencord::theme::extract_imports(&self.theme_css).is_empty() {
                        self.backend.send(Command::FetchThemeImports { quick: false, generation: self.theme_extra.generation, css: self.theme_css.clone() });
                    }
                }
                Err(e) => self.theme_status = crate::i18n::trf("Couldn't read {path}: {e}", &[("path", &path), ("e", &e)]),
            },
        }
        self.apply_theme();
    }

    /// QuickCSS's `@import`s, fetched again (it was just changed, or RustCord started).
    fn fetch_quick_imports(&mut self) {
        self.theme_extra.quick_generation += 1;
        self.theme_extra.quick_imports.clear();
        if !rencord::theme::extract_imports(&self.rencord.theme.quick_css).is_empty() {
            self.backend.send(Command::FetchThemeImports { quick: true, generation: self.theme_extra.quick_generation, css: self.rencord.theme.quick_css.clone() });
        }
    }

    /// The `@import`s fetched for a theme file or QuickCSS: used if that is
    /// still the one loaded (and one that couldn't be loaded is said).
    pub(crate) fn theme_imports_fetched(&mut self, quick: bool, generation: u64, css: String, failed: Option<(String, String)>) {
        let extra = &mut self.theme_extra;
        if quick && generation == extra.quick_generation {
            extra.quick_imports = css;
        } else if !quick && generation == extra.generation {
            extra.imports = css;
        } else {
            return;
        }
        if let Some((import, e)) = failed {
            self.theme_status = crate::i18n::trf("Couldn't load {source}: {e}", &[("source", &import), ("e", &e)]);
        }
        self.apply_theme();
    }

    pub fn clear_theme(&mut self) {
        self.rencord.theme.source = None;
        self.rencord.save();
        self.theme_css.clear();
        self.theme_extra.generation += 1;
        self.theme_extra.imports.clear();
        self.theme_input.clear();
        self.theme_status = crate::i18n::tr("Using the default theme.").into();
        self.apply_theme();
    }

    pub fn save_quick_css(&mut self) {
        self.rencord.theme.quick_css = self.quick_css_input.clone();
        self.rencord.save();
        self.fetch_quick_imports();
        self.apply_theme();
    }

    /// Settings → Themes: a theme file picked or dropped onto the page is
    /// copied into the themes folder and switched on.
    pub fn add_theme_file(&mut self, path: &std::path::Path) {
        match crate::theme_files::add(path) {
            Ok(copied) => {
                self.theme_extra.local = None;
                self.load_theme_source(copied.to_string_lossy().into_owned());
            }
            Err(e) => self.theme_status = crate::i18n::trf("Couldn't add {file}: {e}", &[("file", &path.display()), ("e", &e)]),
        }
    }

    /// The theme's wallpaper: fetched when the theme names a new one (or
    /// a new blur for it), gone with a theme that names none.
    fn sync_wallpaper(&mut self, wanted: Option<String>, backdrop: rencord::theme::Backdrop) {
        let extra = &mut self.theme_extra;
        if extra.wallpaper == wanted && extra.wallpaper_backdrop == backdrop {
            return;
        }
        extra.wallpaper_texture = None;
        extra.wallpaper_average = None;
        extra.wallpaper_error = None;
        if let Some(url) = &wanted {
            // (The blur is sized for the window as it is now: before the
            // first frame egui's screen is a placeholder.)
            let screen = self.ctx.screen_rect();
            let view = if screen.width() >= 1.0 && screen.width() < 9000.0 { [screen.width(), screen.height()] } else { [1280.0, 800.0] };
            self.backend.send(Command::FetchWallpaper { url: url.clone(), backdrop, view });
        }
        extra.wallpaper = wanted;
        extra.wallpaper_backdrop = backdrop;
    }

    pub(crate) fn wallpaper_fetched(&mut self, url: String, backdrop: rencord::theme::Backdrop, result: Result<(egui::ColorImage, [u8; 3]), String>) {
        if self.theme_extra.wallpaper.as_deref() != Some(url.as_str()) || self.theme_extra.wallpaper_backdrop != backdrop {
            return;
        }
        match result {
            Ok((picture, average)) => {
                log::info!("theme: wallpaper {}×{}", picture.size[0], picture.size[1]);
                self.theme_extra.wallpaper_texture = Some(self.ctx.load_texture("theme-wallpaper", picture, egui::TextureOptions::LINEAR));
                self.theme_extra.wallpaper_average = Some(average);
                self.apply_theme();
            }
            Err(e) => {
                log::info!("theme: wallpaper not shown: {e}");
                self.theme_extra.wallpaper_error = Some(e);
            }
        }
    }

    pub fn apply_theme(&mut self) {
        let base = if self.rencord.theme.base.is_empty() { "dark".to_string() } else { self.rencord.theme.base.clone() };
        let extra = &self.theme_extra;
        let css = [extra.imports.as_str(), &self.theme_css, &extra.quick_imports, &self.rencord.theme.quick_css].join("\n");
        if css.trim().is_empty() {
            self.theme = Theme::preset(&base);
            self.theme_report = None;
            // The Nitro colour theme: RustCord's own pick (Settings → Appearance),
            // else your account's (a Discord preset or your custom gradient).
            let account_preset = self.client_theme.preset.and_then(crate::style::gradient_preset);
            let preset = match self.prefs.theme_color.as_deref() {
                Some(c) => c.strip_prefix("preset:").and_then(|id| id.parse().ok()).and_then(crate::style::gradient_preset),
                None => account_preset,
            };
            let own_colors = self.prefs.theme_color.as_deref() == Some(crate::ui::own_look::CHOICE) && !crate::safe_mode::on();
            let colors: Vec<egui::Color32> = self.client_theme.colors.iter().filter_map(|c| crate::style::parse_hex(c)).collect();
            if let Some(p) = preset {
                // Light presets use Discord's light theme.
                let base = if p.light { "light" } else { base.as_str() };
                self.theme = Theme::preset(base).with_preset(p);
            } else if self.prefs.theme_color.as_deref() == Some(crate::rgb::CHOICE) {
                let phase = self.rgb.phase();
                self.theme = self.theme.clone().with_turning_theme(&crate::rgb::gradient(phase), crate::rgb::accent(phase), crate::rgb::ANGLE, crate::rgb::BASE_MIX);
            } else if own_colors {
                let own = &self.prefs.own_colors;
                let colors = own.at(self.rgb.phase());
                self.theme = match colors.first() {
                    Some(lead) if own.moves => self.theme.clone().with_turning_theme(&colors, *lead, own.angle, own.base_mix()),
                    _ => self.theme.clone().with_client_theme(&colors, own.angle, own.base_mix()),
                };
            } else if self.prefs.theme_color.is_none() && !colors.is_empty() {
                // (Without a base mix in the settings: 85, what Discord gives this theme.)
                self.theme = self.theme.clone().with_client_theme(&colors, self.client_theme.angle, self.client_theme.base_mix.unwrap_or(85.0));
            }
        } else {
            let report = rencord::theme::translate_for(&css, &base);
            self.theme = Theme::from_palette(&base, &report.palette);
            // (A theme whose panels let its wallpaper through, once the
            // picture is here.)
            if let Some(under) = self.theme_extra.wallpaper_average.filter(|_| report.see_through) {
                self.theme = self.theme.clone().with_theme_glass(&report.palette, under);
            } else if report.clear_window && self.see_through {
                // (Its panels over the window's backdrop, as over a wallpaper.)
                let material = self.backdrop_asked.map_or(crate::backdrop::Material::Mica, |asked| asked.3);
                self.theme = self.theme.clone().with_theme_glass(&report.palette, material.tint(!self.theme.light));
            }
            self.theme_report = Some(report);
        }
        let own = self.prefs.background.as_ref().filter(|_| !crate::safe_mode::on()).map(|b| (Some(b.source()), b.backdrop()));
        let theirs = self.theme_report.as_ref().filter(|r| r.wallpaper.is_some()).map(|r| (r.wallpaper.clone(), r.backdrop));
        let (wallpaper, backdrop) = theirs.or(own).unwrap_or_default();
        self.sync_wallpaper(wallpaper, backdrop);
        if self.prefs.saturation < 0.995 {
            self.theme = self.theme.clone().saturated(self.prefs.saturation);
        }
        crate::ui::ui_theme::set_current(self.prefs.ui_theme);
        // (Over a theme's wallpaper the panels are see-through, as over the
        // see-through window's backdrop.)
        self.theme.glass = self.see_through || self.theme_extra.wallpaper_texture.is_some();
        self.sync_glass();
        if self.see_through && self.own_transparency() {
            self.theme = self.theme.clone().over_anything();
        }
        if if self.prefs.contrast_sync { crate::tray::system_high_contrast() } else { self.prefs.high_contrast } {
            self.theme = self.theme.clone().high_contrast();
        }
        if let Some([r, g, b]) = self.prefs.own_accent.filter(|_| !crate::safe_mode::on()) {
            self.theme.accent = egui::Color32::from_rgb(r, g, b);
        }
        if let Some(c) = self.rgb_accent() {
            self.theme.accent = c;
        }
        if !crate::safe_mode::on() {
            crate::ui::theme_builder::paint_over(&mut self.theme, &self.prefs.own_parts);
        }
        self.theme.apply(&self.ctx);
        // The font it names, if any (#45).
        let mut fonts = self.theme_report.as_ref().map(|r| r.fonts.clone()).unwrap_or_default();
        // "Use System Font": the desktop's, unless the theme names one.
        if cfg!(target_os = "linux") && self.prefs.desktop_font && fonts.text.is_empty() {
            fonts.text = vec![crate::system_fonts::DESKTOP.into()];
        }
        // One picked in the settings goes before a theme's.
        if !self.prefs.own_font.is_empty() && !crate::safe_mode::on() {
            fonts.text = vec![self.prefs.own_font.clone()];
        }
        crate::style::use_theme_fonts(&self.ctx, &fonts);
    }

    /// Shows the app icon just picked: on the window, in the tray and in the
    /// Dock, and where the desktop shows RustCord by itself (a shortcut, the
    /// app menu).
    pub(crate) fn apply_app_icon(&self) {
        let icon = self.prefs.app_icon.spec();
        crate::ui::home_button::show_icon(&self.ctx, self.prefs.home_shows_icon.then_some(icon));
        crate::tray::set_app_icon(self.hwnd, icon);
        if !self.demo {
            crate::desktop_icon::apply(icon);
        }
        #[cfg(target_os = "linux")]
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Icon(Some(self.prefs.app_icon.window_icon())));
    }

    /// The RGB colour choice's accent where the wheel is now, as
    /// Accessibility → Saturation shows it (None: RGB isn't picked).
    fn rgb_accent(&self) -> Option<egui::Color32> {
        if self.prefs.theme_color.as_deref() != Some(crate::rgb::CHOICE) {
            return None;
        }
        let c = crate::rgb::accent(self.rgb.phase());
        Some(if self.prefs.saturation < 0.995 { crate::style::desaturate(c, self.prefs.saturation) } else { c })
    }

    /// Each frame with RGB picked: its colours move on (only while RustCord
    /// is in front and on screen) and the theme is built again from them.
    fn rgb_tick(&mut self, ctx: &egui::Context) {
        // (Your own colours, when they move, go round the same way. A CSS
        // theme has none of them.)
        let own = self.prefs.theme_color.as_deref() == Some(crate::ui::own_look::CHOICE) && self.prefs.own_colors.moves && self.theme_report.is_none();
        if !own && self.prefs.theme_color.as_deref() != Some(crate::rgb::CHOICE) {
            return;
        }
        let (now, minimized) = ctx.input(|i| (i.time, i.viewport().minimized == Some(true)));
        let before = self.rgb.phase();
        if let Some(next) = self.rgb.tick(now, crate::rgb::moves(crate::ui::animating(), minimized, self.window_hidden)) {
            ctx.request_repaint_after(next);
        }
        if own {
            // (Frames come more often than the colours are due.)
            if (self.rgb.phase() - before).abs() > 0.0 && self.rgb.due(now) {
                self.apply_theme();
            }
            return;
        }
        if let Some(c) = self.rgb_accent().filter(|c| *c != self.theme.accent) {
            if self.theme_report.is_some() {
                // A custom theme or QuickCSS keeps its own colours: only the
                // accent turns.
                self.theme.accent = c;
                self.theme.apply_accent(ctx);
            } else {
                self.apply_theme();
            }
        }
    }

    /// Your Discord settings arrived (at start, after a change of yours, or
    /// from the gateway when another app changed them: then your status is
    /// left alone, it has its own events).
    pub fn apply_account_settings(&mut self, s: discord::settings_proto::UserSettings, with_status: bool) {
        // The API answers in your language, like Discord's client asks it to.
        if let Some(l) = &s.locale {
            discord::http::set_account_locale(l);
            crate::i18n::set_locale(l);
        }
        self.store.folders = s.folders;
        self.store.favorites = s.favorites;
        self.store.suggested_cleared = s.raw.suggested_cleared().into_iter().collect();
        if with_status {
            self.store.chosen_status = s.status.clone();
            self.store.my_status = s.status;
            self.store.my_custom = s.custom_status;
        }
        let account = crate::features::AccountTheme { colors: s.client_theme_colors, angle: s.client_theme_angle.unwrap_or(0.0), base_mix: s.client_theme_base_mix, preset: s.client_theme_preset };
        self.account_proto = s.raw;
        self.apply_proto_settings();
        // (Some of what RustCord follows lives in both places: re-read it.)
        self.apply_discord_settings();
        log::info!("settings: sticker animations {} (0 always, 1 on interaction, 2 never)", crate::ui::STICKER_ANIM.load(std::sync::atomic::Ordering::Relaxed));
        if self.client_theme != account {
            log::info!("settings: client theme {account:?}");
            self.client_theme = account;
            self.apply_theme();
        }
    }

    /// Account settings RustCord follows itself.
    pub fn apply_proto_settings(&self) {
        self.apply_stream_previews();
        let spoilers = match self.account_proto.string(&[6, 4]).as_deref() {
            Some("ALWAYS") => 2,
            Some("IF_MODERATOR") => 1,
            _ => 0,
        };
        crate::ui::SPOILERS.store(spoilers, std::sync::atomic::Ordering::Relaxed);
        // The content filters are worked out again from the new settings.
        self.sensitive_masks.set(None);
    }

    fn reading_for_sound(&self, channel: Id) -> bool {
        self.screen == Screen::Main && self.current_channel == Some(channel) && self.ctx.input(|i| i.focused) && !self.onboarding_covers_chat() && !self.chat_covered(channel)
    }

    /// A DM or a mention arrived: the Windows notification and the sound
    /// (Settings → Notifications), unless you're looking at that channel.
    fn message_alert(&mut self, author: Id, mut notification: crate::tray::Notification, suppress_sound: bool) {
        let Some(crate::tray::NotificationTarget { guild, channel, .. }) = notification.target else { return };
        let muted = self.store.channel_muted(channel) || guild.is_some_and(|g| self.store.guild_muted(g));
        let blocked = self.store.relationships.get(&author).is_some_and(|r| r.kind == 2 || r.user_ignored);
        if muted || blocked || self.store.my_status == "dnd" || self.prefs.quiet.now() {
            return;
        }
        let reading = self.reading_for_sound(channel);
        let sound = if reading { self.prefs.sound_current_channel } else { self.prefs.sound_message };
        if sound && !suppress_sound && self.prefs.sounds_allowed() {
            self.message_sound(guild, channel, author, reading);
        }
        if reading || self.prefs.streaming_hides(|p| p.streamer_no_notifications) {
            return;
        }
        if self.chat_covered(channel) {
            notification.text = crate::i18n::tr("Sent you a message").into();
        }
        // In game, the overlay shows it (Game Overlay > Notifications > Messages).
        if self.overlay_message(author, &notification) {
            return;
        }
        if !self.prefs.desktop_notifications {
            return;
        }
        crate::tray::notify(notification);
        self.notified.insert(channel, false);
        // Discord flashes the taskbar button along with the notification
        // ("Enable Taskbar Flashing"); not while RustCord is the window in use.
        if self.prefs.taskbar_flashing && !self.ctx.input(|i| i.focused) {
            crate::tray::flash_taskbar(self.hwnd);
        }
    }

    /// A message as Discord's notifications put it: names for its mentions,
    /// channels and custom emoji, its spoilers only named.
    pub(crate) fn readable_mentions(&self, guild: Option<Id>, channel: Id, text: &str) -> String {
        use crate::markdown::Inline;
        crate::markdown::plain(text, |inline| {
            let or = |name: Option<String>, unknown: &'static str| name.unwrap_or_else(|| crate::i18n::tr(unknown).to_string());
            Some(match inline {
                Inline::User(id) => format!("@{}", or(self.store.users.get(id).map(|u| self.store.name_in(guild, Some(channel), u)), "user")),
                Inline::Role(id) => format!("@{}", or(self.store.role_name(guild, *id), "role")),
                Inline::Game(id) => format!("@{}", self.store.games.get(id).map_or("unknown-game", |(name, _)| name)),
                Inline::Channel(id) => format!("#{}", self.store.channel_name(*id)),
                Inline::Timestamp { unix, style } => crate::ui::format_unix(*unix, *style).to_string(),
                _ => return None,
            })
        })
    }

    /// The taskbar button's badge, or the Dock icon's on macOS (Settings →
    /// Notifications → Badges): your mentions and DMs counted, else a dot for
    /// unread messages. Looked at once a second.
    fn update_badge(&mut self) {
        // (Only Windows needs the window's handle for it. The tray icon's dot
        // follows this too, on Linux as well.)
        let window_known = self.hwnd != 0 || !cfg!(windows);
        if !window_known || self.badge_at.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
            return;
        }
        self.badge_at = Some(Instant::now());
        use crate::tray::Badge;
        let badge = if !self.prefs.unread_badge || self.screen != Screen::Main {
            Badge::None
        } else {
            let mentions = self.store.badge_mentions();
            if mentions > 0 {
                Badge::Count(mentions)
            } else if self.store.guilds.keys().any(|g| self.store.guild_unread(*g)) {
                Badge::Dot
            } else {
                Badge::None
            }
        };
        self.anything_unread = badge != Badge::None;
        // Windows drops the badge when there's no button for it: set on the
        // first frame (the window isn't shown yet), in the tray, or when
        // Explorer restarts. It's set again once the button is back.
        let button = crate::tray::has_taskbar_button(self.hwnd);
        let dropped = (button && !self.badge_button) || crate::tray::taskbar_restarted();
        self.badge_button = button;
        if button && (badge != self.badge || dropped) {
            self.badge = badge;
            crate::tray::set_badge(self.hwnd, badge);
        }
    }

    /// The tray icon and its menu (Windows), as Discord's: how you are in
    /// the call you're in, else whether anything is unread. Handed to the
    /// tray only when that changes; its few icons are made once.
    fn update_tray(&mut self) {
        if !cfg!(any(windows, target_os = "linux")) {
            return;
        }
        let call = self.voice.as_ref().filter(|v| v.connected).map(|_| {
            let (server_muted, server_deafened) = self.server_muted_me();
            crate::tray::CallState { muted: self.self_mute || self.self_deaf, deafened: self.self_deaf, server_muted, server_deafened }
        });
        let speaking = call.is_some() && self.store.me_id().is_some_and(|me| self.is_speaking(me));
        let state = crate::tray::TrayState { call, speaking, unread: self.anything_unread };
        if state != self.tray_state {
            self.tray_state = state;
            crate::tray::set_tray_state(state);
        }
    }

    /// Appearance → "Same as Device Theme": light with Windows' light mode,
    /// your dark theme otherwise.
    fn follow_device_theme(&mut self) {
        if !self.prefs.theme_follow_device || !cfg!(target_os = "linux") && self.device_theme_at.is_some_and(|t| t.elapsed() < Duration::from_secs(3)) {
            return;
        }
        if !cfg!(target_os = "linux") {
            self.device_theme_at = Some(Instant::now());
        }
        let light = crate::tray::system_light_theme();
        let current = if self.rencord.theme.base.is_empty() { "dark" } else { self.rencord.theme.base.as_str() };
        if light && current == "light" {
            return;
        }
        let want = if light {
            "light".to_string()
        } else if current == "light" {
            if self.prefs.theme_dark.is_empty() { "dark".into() } else { self.prefs.theme_dark.clone() }
        } else {
            return;
        };
        if want != current {
            self.set_base_theme(&want);
        }
    }

    /// Makes the window see-through, or not, as the UI theme or the theme
    /// asks: right away when it changes (no restart), again when the colours
    /// turn light or dark (the backdrop's tint follows them) or it is asked
    /// to stay see-through while another window is active. The UI theme's is
    /// Acrylic; a theme made for a see-through window gets the material
    /// picked in Settings → Themes (Mica unless another is picked), as in
    /// Vesktop.
    fn sync_backdrop(&mut self, ctx: &egui::Context) {
        use crate::backdrop::Material;
        if cfg!(windows) && self.hwnd == 0 {
            return;
        }
        let ui_theme = self.prefs.ui_theme.see_through() && !crate::safe_mode::on();
        let theme = self.theme_report.as_ref().is_some_and(|r| r.clear_window);
        let own = self.own_transparency();
        let material = match () {
            _ if ui_theme => Material::Acrylic,
            _ if own && self.prefs.window_blur && self.prefs.window_blur_soft => Material::Soft,
            _ if own && self.prefs.window_blur => Material::Blurred,
            _ if own => Material::Clear,
            _ => self.prefs.see_through_material,
        };
        let asked = (ui_theme || theme || own, !self.theme.light, material == Material::Acrylic && self.prefs.glass_unfocused, material);
        if self.backdrop_asked != Some(asked) {
            let before = self.backdrop_asked.replace(asked);
            let on = crate::backdrop::set(self.hwnd, asked.0, asked.1, asked.2, asked.3);
            match (asked.0, on) {
                (true, true) if own => log::info!("see-through window: on ({material:?}, Window Transparency)"),
                (true, true) if asked.2 => log::info!("see-through window: on, asked to stay see-through while unfocused"),
                (true, true) => log::info!("see-through window: on (Windows {material:?})"),
                (true, false) => log::info!("see-through window: not available on this system, panels stay opaque"),
                (false, _) if before.is_some_and(|b| b.0) => log::info!("see-through window: off"),
                _ => {}
            }
            if on != self.see_through {
                // No longer see-through: the menu (and its buttons) is back.
                if !on {
                    crate::backdrop::window_menu(self.hwnd, true);
                }
                self.see_through = on;
                crate::style::set_see_through_text(on);
                self.apply_theme();
            } else if on && before.is_some_and(|b| b.3 != material) {
                // (Another material: the theme's solid colours lie over its plain colour.)
                self.apply_theme();
            }
        } else if self.see_through && self.backdrop_checked.is_none_or(|at| at.elapsed() >= Duration::from_secs(1)) {
            self.backdrop_checked = Some(Instant::now());
            if crate::backdrop::keep_tint(self.hwnd, asked.1) {
                log::info!("see-through window: its {} tint was switched off by something else, set again", if asked.1 { "dark" } else { "light" });
            }
        }
        // Windows' own window buttons would show through RustCord's title
        // bar (see `backdrop::window_menu`), from the frame it turns
        // see-through. With Windows' title bar they are the buttons, and
        // winit gives the menu back when it switches to it.
        if self.see_through && !self.native_frame {
            // (Kept while the window menu shows: checked again soon.)
            if !crate::backdrop::window_menu(self.hwnd, false) {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
            // Alt+Space opens the window menu, as on any window.
            if ctx.input(|i| i.modifiers.alt && !i.modifiers.ctrl && i.key_pressed(egui::Key::Space)) {
                crate::backdrop::open_window_menu(self.hwnd);
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
    }

    /// The window is see-through because of Appearance → Window
    /// Transparency: for any theme that doesn't bring its own.
    pub(crate) fn own_transparency(&self) -> bool {
        self.prefs.window_transparency > 0.0 && !self.theme_brings_transparency() && !crate::safe_mode::on()
    }

    /// The UI theme or the colour theme decides what shows through the
    /// window (a CSS theme's wallpaper included).
    pub(crate) fn theme_brings_transparency(&self) -> bool {
        self.prefs.ui_theme.see_through() || self.theme_extra.wallpaper_texture.is_some() || self.theme_report.as_ref().is_some_and(|r| r.clear_window)
    }

    /// How see-through the panels are (when they are), 0 to 1, with text
    /// outlined to match.
    pub(crate) fn sync_glass(&mut self) {
        let own = self.own_transparency() && self.see_through;
        let percent = if own { self.prefs.window_transparency } else { self.prefs.glass_transparency };
        self.theme.glass_clear = (percent / 100.0).clamp(0.0, 1.0);
        // Text has to stay readable over a wallpaper: a bright one behind a
        // dark theme shows through less (and a dark one behind a light theme).
        if let (Some(average), None, false) = (self.theme_extra.wallpaper_average, &self.theme.theme_glass, own) {
            self.theme.glass_clear *= crate::wallpaper_filter::readable_share(average, self.theme.light);
        }
        crate::style::outline_text(if own { self.theme.glass_clear } else { 0.0 }, self.theme.light);
    }

    /// The window is see-through now.
    pub(crate) fn window_see_through(&self) -> bool {
        self.see_through
    }

    /// The UI theme asks for a see-through window this system can't make.
    pub(crate) fn see_through_unavailable(&self) -> bool {
        matches!(self.backdrop_asked, Some((true, ..))) && !self.see_through
    }

    /// Switch between Discord's Dark / Ash / Onyx.
    pub fn set_base_theme(&mut self, base: &str) {
        self.rencord.theme.base = base.to_string();
        self.rencord.save();
        self.apply_theme();
    }
}

/// How long Discord's login page may take before RustCord says that it's slow.
const LOGIN_PAGE_PATIENCE: Duration = Duration::from_secs(15);

impl RustCord {
    /// Open / move / close the login page, and pick up its token.
    fn manage_login_view(&mut self, frame: &eframe::Frame) {
        // A finished login page is retired at once (hidden and emptied) and
        // destroyed a few seconds later, so Windows Hello / WebView2 can wind
        // down first. Destroying it ends its WebView2 processes.
        if self.retired_login_view.as_ref().is_some_and(|(_, at)| at.elapsed() > Duration::from_secs(4)) {
            self.retired_login_view = None;
            crate::diagnostics::release_unused_memory();
            log::info!("login: login page destroyed");
        }
        if self.screen != Screen::Login {
            self.retire_login_view();
            self.login.warned = false;
            return;
        }
        if self.login.choose.is_some() {
            self.retire_login_view();
            return;
        }
        let Some(rect) = self.login.webview_rect else { return };
        let ppp = self.ctx.pixels_per_point();
        let Some(v) = &self.login_view else {
            let commands = self.backend.commands();
            let proxy = move |request, wanted, reply| {
                let _ = commands.send(Command::PageRequest { request, wanted, reply });
            };
            let started = Instant::now();
            match crate::login_view::LoginView::open(frame, &self.ctx, rect, ppp, self.theme.bg_tertiary, proxy) {
                Ok(v) => {
                    let engine = crate::login_view::engine_version().map_or(String::new(), |v| format!(", web engine {v}"));
                    log::info!("login: login page opened ({} ms{engine})", started.elapsed().as_millis());
                    self.login_view = Some(v);
                    self.login_opened_at = Some(Instant::now());
                    self.warn_before_login();
                    self.ctx.request_repaint();
                }
                Err(e) => {
                    self.login.no_runtime = crate::login_view::runtime_missing();
                    log::warn!("login: {e} (after {} ms{})", started.elapsed().as_millis(), if self.login.no_runtime { ", no WebView2 Runtime on this PC" } else { "" });
                    self.login.open_error = Some(e);
                    // (This frame is drawn already: the next one says so.)
                    self.ctx.request_repaint();
                }
            }
            return;
        };
        v.set_bounds(rect, ppp);
        for url in v.links() {
            self.ctx.open_url(egui::OpenUrl::new_tab(url));
        }
        if let Some(note) = v.note() {
            self.login.notice = Some(note);
        }
        if v.locked() {
            self.lock_window = Some(LockWindow::new(Why::NewPassword));
        }
        let mut token = v.token();
        let new_password = v.new_password();
        // Dev aid (demo only): RUSTCORD_DEV_VIEW=login-done completes a login
        // 10 s after the page opened, the same way a real one does.
        if self.demo
            && crate::diagnostics::dev_var("RUSTCORD_DEV_VIEW").as_deref() == Ok("login-done")
            && self.login_opened_at.is_some_and(|t| t.elapsed() > Duration::from_secs(10))
        {
            token = Some("demo".into());
        }
        if let Some(token) = token {
            log::info!("login: got login {} from the login page", crate::accounts::token_tag(&token));
            self.retire_login_view();
            self.login_handed_at = Some(Instant::now());
            self.login_with_token(token);
            self.account_alerts.new_password = new_password;
        } else if v.failed() {
            // (After the login: one that came before the page went still counts.)
            self.retire_login_view();
            self.login.no_runtime = false;
            self.login.open_error = Some(crate::i18n::tr("WebView2, which shows Discord's login page, stopped working.").to_string());
            self.ctx.request_repaint();
        } else if v.unreachable() {
            self.retire_login_view();
            self.login.no_runtime = false;
            self.login.open_error = Some(crate::i18n::tr("Discord's login page didn't load. Check your internet connection, and that discord.com opens in your browser.").to_string());
            self.ctx.request_repaint();
        } else {
            v.deliver_answers();
            // A page that never comes leaves an empty window: say what's going on.
            match v.empty_for() {
                None => (self.login.slow, self.login.slow_notice) = (false, false),
                Some(waited) if waited < LOGIN_PAGE_PATIENCE => self.ctx.request_repaint_after(LOGIN_PAGE_PATIENCE - waited),
                Some(waited) if !self.login.slow => {
                    (self.login.slow, self.login.slow_notice) = (true, true);
                    log::warn!("login page: empty for {} s", waited.as_secs());
                    self.ctx.request_repaint();
                }
                Some(_) => {}
            }
        }
    }

    /// The main window (0 where that isn't known).
    pub(crate) fn main_window(&self) -> isize {
        self.hwnd
    }

    /// You're in a call, stream your screen or watch a stream.
    pub(crate) fn in_call(&self) -> bool {
        self.voice.is_some() || self.go_live.is_some() || !self.watching.is_empty()
    }

    /// The main window is in the notification area or minimized.
    pub(crate) fn is_out_of_sight(&self, ctx: &egui::Context) -> bool {
        self.window_hidden || ctx.input(|i| i.viewport().minimized == Some(true))
    }

    pub(crate) fn retire_login_view(&mut self) {
        if let Some(v) = self.login_view.take() {
            v.retire();
            (self.login.slow, self.login.slow_notice) = (false, false);
            self.retired_login_view = Some((v, Instant::now()));
            // A frame when it is due to go (an idle window draws none).
            self.ctx.request_repaint_after(Duration::from_millis(4100));
        }
    }
}

/// Frame timing (RUSTCORD_PERF=1): frames per second and where time goes.
#[derive(Default)]
pub struct Perf {
    pub on: bool,
    frames: u32,
    since: Option<Instant>,
    pub parts: Vec<(&'static str, f64)>,
    /// The painter's counts (frames, draw calls, vertices, and microseconds
    /// spent checking, tessellating, painting, presenting) at the last log line.
    painted: [u64; 8],
}

impl Perf {
    pub fn add(&mut self, part: &'static str, start: Instant) {
        if !self.on {
            return;
        }
        self.add_ms(part, start.elapsed().as_secs_f64() * 1000.0);
    }

    pub fn add_ms(&mut self, part: &'static str, ms: f64) {
        if !self.on {
            return;
        }
        match self.parts.iter_mut().find(|(p, _)| *p == part) {
            Some((_, t)) => *t += ms,
            None => self.parts.push((part, ms)),
        }
    }

    fn frame_done(&mut self, ctx: &egui::Context) {
        if !self.on {
            return;
        }
        self.frames += 1;
        let since = *self.since.get_or_insert_with(Instant::now);
        if since.elapsed() >= Duration::from_secs(5) {
            let n = self.frames.max(1) as f64;
            let parts: Vec<String> = self.parts.iter().map(|(p, t)| format!("{p} {:.2}ms", t / n)).collect();
            // What the image pipeline holds: downloaded files, decoded
            // pixels (incl. animation frames) and textures.
            let loaders = ctx.loaders();
            let mb = |b: usize| b as f64 / (1024.0 * 1024.0);
            let bytes: usize = loaders.bytes.lock().iter().map(|l| l.byte_size()).sum();
            let images: usize = loaders.image.lock().iter().map(|l| l.byte_size()).sum();
            // (Which image loaders hold it, the big ones by name.)
            let by_loader: Vec<String> = loaders
                .image
                .lock()
                .iter()
                .filter(|l| l.byte_size() >= 1 << 20)
                .map(|l| format!("{} {:.0}", l.id().rsplit("::").next().unwrap_or(""), mb(l.byte_size())))
                .collect();
            let textures: usize = loaders.texture.lock().iter().map(|l| l.byte_size()).sum();
            let atlas = ctx.fonts(|f| (f.font_image_size(), f.font_atlas_fill_ratio()));
            // Frames that reached the screen, and what each sent to the GPU.
            let painted = {
                use std::sync::atomic::Ordering::Relaxed;
                let c = &eframe::egui_glow::painter::PAINTED;
                [&c.frames, &c.draws, &c.vertices, &c.check_us, &c.tessellate_us, &c.paint_us, &c.swap_us, &c.again].map(|a| a.load(Relaxed))
            };
            let [frames, draws, vertices, check, tessellate, paint, swap, again] = std::array::from_fn(|i| painted[i].saturating_sub(self.painted[i]));
            self.painted = painted;
            let per = |x: u64| x as f64 / frames.max(1) as f64;
            // Steps in ms per frame: the check runs every frame, the rest only in painted ones.
            let per_ms = |us: u64, of: f64| us as f64 / 1000.0 / of.max(1.0);
            log::info!(
                "perf: {:.1} fps ({:.1} painted, {:.1} more for new pictures only, {:.0} draws, {:.0} vertices each; check {:.3}ms a frame, tessellate {:.3}ms, paint {:.3}ms, present {:.3}ms a painted frame); per frame: {}; image caches: files {:.1} MB, decoded {:.1} MB [{}], textures {:.1} MB; glyph atlas {}x{} ({:.0}% full); {}",
                n / since.elapsed().as_secs_f64(),
                frames as f64 / since.elapsed().as_secs_f64(),
                again as f64 / since.elapsed().as_secs_f64(),
                per(draws),
                per(vertices),
                per_ms(check, n),
                per_ms(tessellate, frames as f64),
                per_ms(paint, frames as f64),
                per_ms(swap, frames as f64),
                parts.join(", "),
                mb(bytes),
                mb(images),
                by_loader.join(", "),
                mb(textures),
                atlas.0[0],
                atlas.0[1],
                atlas.1 * 100.0,
                crate::diagnostics::heap_summary()
            );
            self.frames = 0;
            self.since = Some(Instant::now());
            self.parts.clear();
        }
    }
}

impl RustCord {
    /// Mark a pending message as failed (its row turns red with "retry").
    pub(crate) fn send_failed(&mut self, channel: Id, nonce: &str) {
        // (Slowmode doesn't count a message that never arrived.)
        if self.slowmode_ends.get(&channel) == Some(&SlowWait::Sending) {
            self.slowmode_ends.remove(&channel);
        }
        if let Some(cm) = self.store.messages.get_mut(&channel) {
            for m in cm.unsent_mut() {
                if m.meta.pending && m.nonce_string().as_deref() == Some(nonce) {
                    m.meta.pending = false;
                    m.meta.failed = true;
                    m.meta.uploading = 0;
                }
            }
        }
    }
}

/// Dev aid (`RUSTCORD_DEV_INPUT=1`): replays `click x y`, `move x y`,
/// `drag x1 y1 x2 y2`, `scroll x y dy`, `key Enter`, `text …`, `paste`, `drop <file>` and `send <text>` lines written to
/// %TEMP%\rustcord-dev-input.txt, one action per frame, so tests can drive
/// the UI without moving the real mouse.
impl RustCord {
    /// "Is RustCord the window in use", from Windows itself rather than
    /// winit's flag. That flag is only flipped by focus messages, and can be
    /// left saying "not focused" while you type into RustCord (an embedded
    /// player's WebView2 taking the keyboard and handing it back is one way).
    /// Everything that waits for focus then stopped: egui draws the text
    /// caret only while focused (no white line in the message box), the open
    /// channel wasn't marked read (its unread dot stayed), and typing
    /// effects and GIFs stood still.
    fn sync_window_focus(&mut self, raw: &mut egui::RawInput) {
        use std::sync::atomic::{AtomicU32, Ordering};
        static FIXES: AtomicU32 = AtomicU32::new(0);
        if self.hwnd == 0 {
            return;
        }
        let Some(foreground) = crate::tray::is_foreground(self.hwnd) else { return };
        if foreground != raw.focused {
            // (Logged a few times: how often winit's flag is stale.)
            if FIXES.fetch_add(1, Ordering::Relaxed) < 5 {
                log::info!("focus: winit said focused={}, Windows says {}; using Windows'", raw.focused, foreground);
            }
            raw.focused = foreground;
        }
        // A click on RustCord's own UI takes the keyboard back from a child
        // window (a player's WebView2 keeps it after you click into it).
        if foreground && raw.events.iter().any(|e| matches!(e, egui::Event::PointerButton { pressed: true, .. })) {
            crate::tray::take_keyboard_focus(self.hwnd);
        }
    }
}

/// What a `send` / `paste` / `voice-message` dev-input line asks of the app (see [`dev_input`]).
enum DevAction {
    Send(String),
    Paste,
    VoiceMessage(f32),
    /// Clyde's note of a call left because you were alone in it.
    Clyde,
    /// Another place, as `RUSTCORD_DEV_VIEW` names it.
    Go(String),
    /// That many messages coming in there.
    Incoming(Id, u64),
}

static DEV_ACTION: std::sync::Mutex<Option<DevAction>> = std::sync::Mutex::new(None);

fn dev_action(action: DevAction) {
    if let Ok(mut a) = DEV_ACTION.lock() {
        *a = Some(action);
    }
}

/// Pointer moves and wheel notches from a `sweep` / `wheel` dev-input line,
/// waiting for the next frame.
static DEV_SYNTH: std::sync::Mutex<Vec<egui::Event>> = std::sync::Mutex::new(Vec::new());

/// Feeds `events(i)` in `hz` times a second for `secs` seconds from a thread,
/// each batch waking a frame the way a real mouse's events do (for CPU
/// measurements: the frame rate follows the input, up to the display's).
fn dev_synth(ctx: &egui::Context, hz: f32, secs: f32, events: impl Fn(u32) -> Vec<egui::Event> + Send + 'static) {
    let ctx = ctx.clone();
    let hz = hz.clamp(1.0, 2000.0);
    std::thread::spawn(move || {
        let step = Duration::from_secs_f32(1.0 / hz);
        let start = Instant::now();
        for i in 0..(hz * secs.max(0.0)) as u32 {
            if let Ok(mut q) = DEV_SYNTH.lock() {
                q.extend(events(i));
            }
            ctx.request_repaint();
            // Paced against the start, so a late wake-up doesn't stretch the run.
            if let Some(wait) = (start + step * (i + 1)).checked_duration_since(Instant::now()) {
                std::thread::sleep(wait);
            }
        }
    });
}

/// A `rest` dev-input line at work: the pointer stands still on one point of the window after
/// another, to find what goes on changing under it by itself. (A note that takes the hover from the
/// row it is shown for goes, comes back, and goes again.)
#[cfg(any(debug_assertions, feature = "dev-hooks"))]
struct DevRest {
    /// The points still to go, the next one last.
    points: Vec<egui::Pos2>,
    at: egui::Pos2,
    /// What was hovered and which areas were up, by name, for each frame since the pointer came.
    seen: Vec<std::collections::BTreeMap<String, String>>,
    found: String,
    began: Instant,
    file: String,
}

#[cfg(any(debug_assertions, feature = "dev-hooks"))]
impl DevRest {
    /// `rest STEP FILE`: the middle and the edges of everything there is to
    /// point at, no two points closer than STEP px; the answer in FILE.
    fn new(ctx: &egui::Context, step: f32, file: &str) -> Self {
        /// About a minute's worth.
        const MOST: usize = 450;
        // (Hover texts come at once, so that they are part of it.)
        ctx.style_mut(|s| {
            s.interaction.tooltip_delay = 0.0;
            s.interaction.show_tooltips_only_when_still = false;
        });
        let (window, step) = (ctx.screen_rect().shrink(3.0), step.max(4.0));
        let seen = ctx.viewport(|v| v.this_pass.widgets.layers().flat_map(|(_, all)| all).map(|w| w.interact_rect.intersect(window)).collect::<Vec<_>>());
        let things: Vec<egui::Rect> = seen.into_iter().filter(|r| r.is_positive() && r.area() < window.area() / 3.0).collect();
        // (All the middles before any edge.)
        let edge = |r: &egui::Rect, side: egui::Vec2| r.center() + side * (r.size() / 2.0 - egui::Vec2::splat(2.0)).max(egui::Vec2::ZERO);
        let sides = [egui::vec2(0.0, 0.0), egui::vec2(-1.0, 0.0), egui::vec2(1.0, 0.0), egui::vec2(0.0, -1.0), egui::vec2(0.0, 1.0)];
        let mut taken = std::collections::HashSet::new();
        let mut points: Vec<egui::Pos2> = sides.iter().flat_map(|side| things.iter().map(|r| edge(r, *side))).filter(|p| taken.insert(((p.x / step) as i32, (p.y / step) as i32))).collect();
        let found = format!("{} things, {} points, {} of them left out\n", things.len(), points.len(), points.len().saturating_sub(MOST));
        points.truncate(MOST);
        points.reverse();
        Self { points, at: egui::Pos2::ZERO, seen: Vec::new(), found, began: Instant::now(), file: file.to_string() }
    }

    /// Before each frame, with what the last one saw. False once every point has had its turn.
    fn frame(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) -> bool {
        /// Frames for a point to settle in, to look at it, and to be sure about one that changes.
        const SETTLE: usize = 4;
        const LOOK: usize = 5;
        const SURE: usize = 26;
        let mut now = ctx.viewport(|v| {
            let hovered = v.interact_widgets.hovered.iter().map(|id| {
                let what = v.prev_pass.widgets.get(*id).map(|w| format!("{:?} {:?} in {}", w.rect, w.sense, w.layer_id.short_debug_format()));
                (format!("hover {id:?}"), what.unwrap_or_default())
            });
            hovered.collect::<std::collections::BTreeMap<_, _>>()
        });
        for layer in ctx.memory(|m| m.areas().visible_layer_ids()) {
            let place = egui::AreaState::load(ctx, layer.id).map(|a| format!("{:?}", a.rect()));
            now.insert(format!("area {}", layer.short_debug_format()), place.unwrap_or_default());
        }
        self.seen.push(now);
        let settled = self.seen.get(SETTLE..).unwrap_or_default();
        let changes = settled.windows(2).filter(|two| !two[0].keys().eq(two[1].keys())).count();
        if settled.len() < LOOK || changes >= 2 && settled.len() < SURE {
            return true;
        }
        if changes >= 4 {
            let all = settled.iter().flatten().collect::<std::collections::BTreeMap<_, _>>();
            let some: Vec<String> = all.into_iter().filter(|(name, _)| !settled.iter().all(|one| one.contains_key(*name))).map(|(name, what)| format!("    {name} {what}")).collect();
            self.found += &format!("{} {}: {changes} changes in {} frames\n{}\n", self.at.x, self.at.y, settled.len(), some.join("\n"));
        }
        self.seen.clear();
        let Some(next) = self.points.pop() else {
            let _ = std::fs::write(&self.file, format!("{}done in {:.0} s\n", self.found, self.began.elapsed().as_secs_f32()));
            return false;
        };
        self.at = next;
        raw.events.push(egui::Event::PointerMoved(next));
        true
    }
}

fn dev_input(ctx: &egui::Context, raw: &mut egui::RawInput) {
    use std::sync::Mutex;
    static QUEUE: Mutex<Vec<String>> = Mutex::new(Vec::new());
    static PRESSED: Mutex<Option<egui::Pos2>> = Mutex::new(None);
    if crate::diagnostics::dev_var_os("RUSTCORD_DEV_INPUT").is_none() {
        return;
    }
    #[cfg(any(debug_assertions, feature = "dev-hooks"))]
    static REST: Mutex<Option<DevRest>> = Mutex::new(None);
    #[cfg(any(debug_assertions, feature = "dev-hooks"))]
    if let Ok(mut rest) = REST.lock() {
        if let Some(at_work) = rest.as_mut() {
            if !at_work.frame(ctx, raw) {
                *rest = None;
            }
            ctx.request_repaint();
            return;
        }
    }
    if let Ok(mut q) = DEV_SYNTH.lock() {
        raw.events.append(&mut q);
    }
    // `shot C:\shots\frame.raw`: the frame asked for with it, as its width
    // and height (32-bit little-endian) and its RGBA pixels. (A picture of
    // the window through Windows is an old one while the screens sleep.)
    static SHOT: Mutex<Option<String>> = Mutex::new(None);
    let frame = raw.events.iter().find_map(|e| if let egui::Event::Screenshot { image, .. } = e { Some(image.clone()) } else { None });
    if let Some((image, to)) = frame.and_then(|i| Some((i, SHOT.lock().ok()?.take()?))) {
        let mut bytes: Vec<u8> = image.size.iter().flat_map(|side| (*side as u32).to_le_bytes()).collect();
        bytes.extend(image.pixels.iter().flat_map(|p| p.to_array()));
        let _ = std::fs::write(&to, bytes);
    }
    let path = std::env::temp_dir().join("rustcord-dev-input.txt");
    let Ok(mut q) = QUEUE.lock() else { return };
    if q.is_empty() {
        if let Ok(text) = std::fs::read_to_string(&path) {
            let _ = std::fs::remove_file(&path);
            q.extend(text.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).rev());
        }
    }
    // `hold ctrl+shift` keeps those modifiers down until `hold` (nothing).
    static HELD: Mutex<egui::Modifiers> = Mutex::new(egui::Modifiers::NONE);
    let modifiers = HELD.lock().map(|m| *m).unwrap_or_default();
    if modifiers.any() {
        raw.modifiers = modifiers;
    }
    // A press is released on the next frame, so egui sees a real click.
    if let Some(pos) = PRESSED.lock().ok().and_then(|mut p| p.take()) {
        raw.events.push(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers });
        if !q.is_empty() {
            ctx.request_repaint();
        }
        return;
    }
    let Some(line) = q.pop() else { return };
    #[cfg(any(debug_assertions, feature = "dev-hooks"))]
    if !line.starts_with('_') {
        crate::dev_watch::step(&line);
    }
    let mut parts = line.splitn(2, ' ');
    let (cmd, rest) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let nums: Vec<f32> = rest.split_whitespace().filter_map(|n| n.parse().ok()).collect();
    match (cmd, nums.as_slice()) {
        ("move", [x, y, ..]) => raw.events.push(egui::Event::PointerMoved(egui::pos2(*x, *y))),
        // Move first; press on the next frame (a jump and a press in one
        // frame reads as a drag to scroll areas).
        ("click", [x, y, ..]) => {
            raw.events.push(egui::Event::PointerMoved(egui::pos2(*x, *y)));
            q.push(format!("_press {x} {y}"));
        }
        ("_press", [x, y, ..]) => {
            let pos = egui::pos2(*x, *y);
            raw.events.push(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers });
            if let Ok(mut p) = PRESSED.lock() {
                *p = Some(pos);
            }
        }
        // `rclick x y`: a right click (move, press, release on later frames).
        ("rclick", [x, y, ..]) => {
            raw.events.push(egui::Event::PointerMoved(egui::pos2(*x, *y)));
            q.push(format!("_rrelease {x} {y}"));
            q.push(format!("_rpress {x} {y}"));
        }
        ("_rpress" | "_rrelease", [x, y, ..]) => {
            let pressed = cmd == "_rpress";
            raw.events.push(egui::Event::PointerButton { pos: egui::pos2(*x, *y), button: egui::PointerButton::Secondary, pressed, modifiers });
        }
        // `drag x1 y1 x2 y2`: press, move there in steps (one per frame), release.
        ("drag", [x1, y1, x2, y2, ..]) => {
            raw.events.push(egui::Event::PointerMoved(egui::pos2(*x1, *y1)));
            q.push(format!("up {x2} {y2}"));
            for i in (1..=12).rev() {
                let f = i as f32 / 12.0;
                q.push(format!("move {} {}", x1 + (x2 - x1) * f, y1 + (y2 - y1) * f));
            }
            q.push(format!("down {x1} {y1}"));
        }
        ("down", [x, y, ..]) => {
            let pos = egui::pos2(*x, *y);
            raw.events.push(egui::Event::PointerMoved(pos));
            raw.events.push(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers });
        }
        ("up", [x, y, ..]) => {
            let pos = egui::pos2(*x, *y);
            raw.events.push(egui::Event::PointerMoved(pos));
            raw.events.push(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers });
        }
        // `mdown x y` / `mup x y`: the middle button (autoscroll).
        ("mdown" | "mup", [x, y, ..]) => {
            let pos = egui::pos2(*x, *y);
            raw.events.push(egui::Event::PointerMoved(pos));
            raw.events.push(egui::Event::PointerButton { pos, button: egui::PointerButton::Middle, pressed: cmd == "mdown", modifiers });
        }
        ("scroll", [x, y, dy, ..]) => {
            raw.events.push(egui::Event::PointerMoved(egui::pos2(*x, *y)));
            raw.events.push(egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta: egui::vec2(0.0, *dy), modifiers });
        }
        // `sweep x1 y1 x2 y2 hz secs`: the pointer goes back and forth between
        // two points (one way in 1.5 s), moving `hz` times a second.
        ("sweep", [x1, y1, x2, y2, hz, secs, ..]) => {
            let (from, to, hz) = (egui::pos2(*x1, *y1), egui::pos2(*x2, *y2), *hz);
            dev_synth(ctx, hz, *secs, move |i| {
                let phase = (i as f32 / hz / 1.5) % 2.0;
                vec![egui::Event::PointerMoved(from.lerp(to, if phase < 1.0 { phase } else { 2.0 - phase }))]
            });
        }
        // `wheel x y hz secs`: over (x, y), the wheel turns `hz` notches a
        // second, six up then six down (staying within what is loaded).
        ("wheel", [x, y, hz, secs, ..]) => {
            let at = egui::pos2(*x, *y);
            dev_synth(ctx, *hz, *secs, move |i| {
                let dy = if (i / 6) % 2 == 0 { 1.0 } else { -1.0 };
                vec![egui::Event::PointerMoved(at), egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta: egui::vec2(0.0, dy), modifiers: egui::Modifiers::NONE }]
            });
        }
        ("key", _) => {
            // `key Enter`, or with Ctrl/Cmd: `key ctrl+K` / `key cmd+K`.
            let trimmed = rest.trim();
            let (mods, name) = match trimmed.strip_prefix("ctrl+").or_else(|| trimmed.strip_prefix("cmd+")) {
                Some(n) => (egui::Modifiers::COMMAND, n),
                None => (modifiers, trimmed),
            };
            if let Some(key) = egui::Key::from_name(name) {
                for pressed in [true, false] {
                    raw.events.push(egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: mods });
                }
            }
        }
        ("text", _) => raw.events.push(egui::Event::Text(rest.to_string())),
        ("hold", _) => {
            if let Ok(mut held) = HELD.lock() {
                let ctrl = rest.contains("ctrl") || rest.contains("cmd");
                *held = egui::Modifiers { ctrl, command: ctrl, shift: rest.contains("shift"), ..Default::default() };
            }
        }
        // What Ctrl + C arrives as.
        ("copy", _) => raw.events.push(egui::Event::Copy),
        // `paste`: the clipboard's files or picture attached to the open channel.
        ("paste", _) => dev_action(DevAction::Paste),
        // `pastetext 5000`: that many characters of text pasted (Ctrl + V).
        ("pastetext", _) => {
            let n: usize = rest.trim().parse().unwrap_or(0);
            let line = "The quick brown fox jumps over the lazy dog.\n";
            raw.events.push(egui::Event::Paste(line.chars().cycle().take(n).collect()));
        }
        // `send <text>`: send that (with any attached files) to the open channel; `|n|` starts a new line.
        ("send", _) => dev_action(DevAction::Send(rest.replace("|n|", "\n"))),
        // `voice-message 3`: the open channel's microphone button held for 3 s (VoiceMessages).
        ("voice-message", [secs, ..]) => dev_action(DevAction::VoiceMessage(*secs)),
        ("clyde", _) => dev_action(DevAction::Clyde),
        // `go guild:rust lounge/general`: there, as `RUSTCORD_DEV_VIEW` would go.
        ("go", _) => dev_action(DevAction::Go(rest.trim().into())),
        // `incoming 12 3`: three messages come in the channel with the ID 12.
        ("incoming", [_, n, ..]) => dev_action(DevAction::Incoming(Id(rest.split(' ').next().and_then(|c| c.parse().ok()).unwrap_or(0)), *n as u64)),
        // `globalkey 135`: F24 counts as held (in any app); `globalkey 0`: let go.
        #[cfg(any(debug_assertions, feature = "dev-hooks"))]
        ("globalkey", [vk, ..]) => crate::hotkey::DEV_KEY.store(*vk as u32, std::sync::atomic::Ordering::Release),
        // `watch C:\shots\moved.txt` … `watch`: see [`crate::dev_watch`].
        #[cfg(any(debug_assertions, feature = "dev-hooks"))]
        ("watch", _) => crate::dev_watch::command(ctx, rest.trim()),
        // `rest 24 C:\shots\rest.txt`: see [`DevRest`].
        #[cfg(any(debug_assertions, feature = "dev-hooks"))]
        ("rest", [step, ..]) => {
            if let (Ok(mut to), Some((_, file))) = (REST.lock(), rest.split_once(' ')) {
                *to = Some(DevRest::new(ctx, *step, file.trim()));
            }
            ctx.request_repaint();
        }
        ("shot", _) => {
            if let Ok(mut to) = SHOT.lock() {
                *to = Some(rest.trim().to_string());
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot);
        }
        // `drop C:\shots\pic.png`: that file dropped onto the window.
        ("drop", _) => raw.dropped_files.push(egui::DroppedFile { path: Some(rest.trim().into()), ..Default::default() }),
        _ => {}
    }
    // The steps a line queued (a click's press, then its release) run on
    // the next frames straight away: an idle window has none of its own,
    // and egui takes a press and release more than 0.8 s apart for no click.
    if !q.is_empty() || PRESSED.lock().is_ok_and(|p| p.is_some()) {
        ctx.request_repaint();
    }
}

/// Where the chat drew a provider player's box this frame.
#[derive(Clone, Copy)]
pub struct PlayerPlace {
    pub key: crate::embed_view::Key,
    pub rect: egui::Rect,
    /// The chat's visible area (the player is cut off at its edges).
    pub clip: egui::Rect,
    /// Nothing (a menu, a dialog, the image viewer) is drawn over it.
    pub on_top: bool,
    /// The box's corner radius (the player gets the same corners).
    pub rounding: f32,
    pub pass: u64,
}

/// A provider player to open: which embed, and the iframe address.
pub struct EmbedRequest {
    pub key: crate::embed_view::Key,
    pub channel: Id,
    pub src: String,
    pub bg: egui::Color32,
    pub at: Instant,
}

impl RustCord {
    /// Keep the playing video and the provider player in step with the UI:
    /// new frames into the texture, the webview over its embed (hidden when
    /// the embed is scrolled away or covered), both closed when you leave
    /// the channel.
    fn manage_players(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        // The emoji picker's skin tone was changed: remember it.
        let tone = crate::emoji::skin_tone();
        if tone != self.prefs.skin_tone {
            self.prefs.skin_tone = tone;
            crate::features::save_prefs(self.config_dir.as_deref(), &self.prefs);
        }
        if self.video_player.is_some() && self.video_channel != self.current_channel {
            self.video_player = None;
        }
        self.play_dev_video();
        if self.video_player.as_mut().is_some_and(|p| p.pump(ctx, &mut self.audio)) {
            // (It is laid out already, for the picture before.)
            ctx.request_repaint();
        }
        use crate::embed_view::{EmbedView, KEEP_WARM};
        let here = self.current_channel;
        // Leaving the channel lets the player's webview go, playing or only
        // made ready: it holds memory and its WebView2 processes. Otherwise
        // an idle one is kept (hidden) a little for the next play, since
        // building one is what makes a player slow to start; pointing at a
        // play button again keeps it longer.
        if self.embed_view.as_ref().is_some_and(|v| Some(v.channel) != here) {
            log::info!("embed player: webview closed (left the channel)");
            self.embed_view = None;
        }
        let pass = ctx.cumulative_pass_nr();
        let now = ctx.input(|i| i.time);
        let warm_id = egui::Id::new("embed_view_warm");
        let hovered = ctx.data(|d| d.get_temp::<(u64, f64)>(warm_id)).is_some_and(|(p, since)| p == pass && now - since >= 0.1);
        if let Some(v) = self.embed_view.as_mut().filter(|_| hovered) {
            v.keep_warm();
        }
        match self.embed_view.as_ref().and_then(|v| v.idle()) {
            Some(idle) if idle >= KEEP_WARM => {
                log::info!("embed player: webview closed ({} s unused)", KEEP_WARM.as_secs());
                self.embed_view = None;
            }
            Some(idle) => ctx.request_repaint_after(KEEP_WARM - idle),
            None => {}
        }
        if self.embed_request.as_ref().is_some_and(|r| Some(r.channel) != here || r.at.elapsed() > Duration::from_secs(3)) {
            self.embed_request = None;
        }
        let place: Option<PlayerPlace> = ctx.data(|d| d.get_temp(egui::Id::new("embed_view_place"))).filter(|p: &PlayerPlace| p.pass == pass);
        let ppp = ctx.pixels_per_point();
        // The pointer rests on a play button: get the webview ready now, so
        // the click only has to load the page.
        if let Some(ch) = here.filter(|_| hovered && self.embed_view.is_none() && self.embed_request.is_none()) {
            let t = Instant::now();
            match EmbedView::warm(frame, ch) {
                Ok(v) => {
                    log::info!("embed player: webview warmed up in {} ms", t.elapsed().as_millis());
                    self.embed_view = Some(v);
                }
                Err(e) => {
                    log::warn!("embed player (warm-up): {e}");
                    ctx.data_mut(|d| d.remove::<(u64, f64)>(warm_id));
                }
            }
        }
        if let (Some(req), Some(p)) = (&self.embed_request, place) {
            if p.key == req.key {
                let reused = self.embed_view.is_some();
                let t = Instant::now();
                let result = match &mut self.embed_view {
                    Some(v) => v.play(req.key, req.channel, &req.src, req.bg),
                    None => EmbedView::open(frame, req.key, req.channel, &req.src, req.bg, p.rect, ppp).map(|v| self.embed_view = Some(v)),
                };
                log::info!("embed player: loading {} ms after the click ({} ms in a {} webview)", req.at.elapsed().as_millis(), t.elapsed().as_millis(), if reused { "kept" } else { "new" });
                if let Err(e) = result {
                    log::warn!("embed player: {e}");
                    self.toast(e, true);
                }
                self.embed_request = None;
            }
        }
        let mut open = Vec::new();
        if let Some(v) = &mut self.embed_view {
            for ev in v.poll() {
                if let crate::embed_view::Event::Open(url) = ev {
                    open.push(url);
                }
            }
            let key = v.playing.map(|(k, _)| k);
            let want = match place.filter(|p| Some(p.key) == key) {
                Some(_) if v.fullscreen => Some((ctx.screen_rect(), ctx.screen_rect(), 0.0)),
                Some(p) if p.on_top && EmbedView::in_view(p.rect, p.clip) => Some((p.rect, p.clip, p.rounding)),
                _ => None,
            };
            match (want, key) {
                // Not moved here: this frame isn't on screen yet, and the
                // webview (a window of its own) would run ahead of the chat
                // while scrolling. `update` moves it first thing next frame.
                (Some((rect, clip, rounding)), Some(key)) => {
                    if v.misplaced(rect, clip, ppp, ctx.zoom_factor(), rounding) {
                        self.pending_place = Some((key, rect, clip, rounding));
                        ctx.request_repaint();
                    }
                }
                _ => {
                    self.pending_place = None;
                    v.hide();
                }
            }
        }
        for url in open {
            ctx.open_url(egui::OpenUrl::new_tab(url));
        }
    }
}

/// Whether this is a frame's first pass. egui may lay a frame out twice before
/// it is on screen (`request_discard`), running `update` each time.
fn first_pass(ctx: &egui::Context) -> bool {
    ctx.output(|o| o.num_completed_passes) == 0
}

impl eframe::App for RustCord {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        // Minimized or in the tray, the window is a 160 x 28 sliver: lay out
        // at the size it had instead, so nothing gets squeezed (or dropped
        // and loaded again when it comes back).
        if self.window_hidden || raw.viewport().minimized == Some(true) {
            if self.laid_out_at.is_some() {
                raw.screen_rect = self.laid_out_at;
            }
        } else if raw.screen_rect.is_some_and(|r| r.width() >= 1.0 && r.height() >= 1.0) {
            self.laid_out_at = raw.screen_rect;
        }
        // Dev aid: RUSTCORD_DEV_SLOW=10 plays every animation ten times slower, to look at one.
        static SLOWER: std::sync::OnceLock<Option<f64>> = std::sync::OnceLock::new();
        if let Some(times) = SLOWER.get_or_init(|| crate::diagnostics::dev_var_os("RUSTCORD_DEV_SLOW")?.to_str()?.parse().ok().filter(|t| *t >= 1.0)) {
            raw.time = raw.time.map(|t| t / times);
        }
        self.sync_window_focus(raw);
        // A test window driven by dev input sits in the background; it takes
        // typing as if it were in front (egui drops the text caret otherwise).
        if crate::diagnostics::dev_var_os("RUSTCORD_DEV_INPUT").is_some() {
            raw.focused = true;
        }
        dev_input(ctx, raw);
        self.mcp_input(ctx, raw);
        crate::ui::scroll::note_input(ctx, raw);
        self.autoscroll.filter(ctx, raw, !crate::hotkey::holds_middle_button());
    }

    /// What shows where nothing is drawn: the system's backdrop when the
    /// window is see-through (every panel then draws its own share), else
    /// eframe's usual dark grey.
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        // Opaque unless the window is to be see-through: a driver that hands
        // the picture's alpha to Windows anyway (some present OpenGL through
        // a DXGI swap chain) would otherwise show the desktop through it.
        if self.see_through {
            [0.0; 4]
        } else {
            egui::Color32::from_rgb(12, 12, 12).to_normalized_gamma_f32()
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_nav();
        self.save_window_place();
        if self.rencord.enabled("UserHistory").is_some() || self.rencord.entries().iter().any(|e| e.meta.id == "MessageLogger" && rencord::plugins::message_logger::persistent(&e.settings)) {
            self.rencord.save();
        }
        self.rencord.save_rest();
        self.close_call_popout();
        if self.zoom_unsaved.take().is_some() {
            self.save_prefs();
        }
    }

    fn pictures_due(&self) -> Option<f64> {
        crate::video::next_picture()
    }

    fn show_pictures(&mut self, ctx: &egui::Context, time: f64) {
        self.show_live_pictures(ctx);
        crate::video::show_pictures(ctx, time);
    }

    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        crate::video::new_frame();
        self.poll_compression();
        let frame_start = Instant::now();
        crate::emoji::pump_text_emoji(ctx);
        self.store.show_hidden = self.rencord.enabled("ShowHiddenChannels").is_some();
        self.follow_open_channel();
        self.usrbg_tick();
        if let Some(wait) = self.rencord.save_rested() {
            ctx.request_repaint_after(wait);
        }
        if !self.corners_rounded {
            self.corners_rounded = true;
            crate::file_dialog::belong_to(frame);
            use wry::raw_window_handle::{HasWindowHandle, RawWindowHandle};
            if let Ok(h) = frame.window_handle() {
                if let RawWindowHandle::Win32(w) = h.as_raw() {
                    self.hwnd = w.hwnd.get();
                    #[cfg(windows)]
                    crate::tray::set_main_window(self.hwnd);
                    #[cfg(windows)]
                    crate::window_resize::enable(self.hwnd, !self.native_frame);
                    crate::tray::round_corners(w.hwnd.get());
                    crate::tray::set_app_icon(w.hwnd.get(), self.prefs.app_icon.spec());
                    // Where it was last closed. Still hidden: eframe shows
                    // the window once this first frame is drawn. (Started
                    // minimized, it isn't maximized now: showing it so would
                    // take the focus. It comes back from the tray maximized.)
                    if let Some(place) = &self.window_place {
                        let maximized = place.maximized && !self.start_minimized;
                        crate::window_place::apply(self.hwnd, &crate::window_place::Placement { maximized, ..*place });
                    }
                    // Started minimized: shown cloaked, so that it is never
                    // seen before it goes to the tray on the next frame (a
                    // window eframe hasn't shown yet would be shown again).
                    if self.start_minimized {
                        crate::tray::cloak(self.hwnd, true);
                        ctx.request_repaint();
                    }
                }
            }
            #[cfg(target_os = "linux")]
            if self.start_minimized {
                ctx.request_repaint();
            }
        } else if self.start_minimized && first_pass(ctx) {
            // (Not in the first frame's second pass: eframe would show the
            // window again after it, maximized and with RustCord still laid
            // out for the size it had in the tray.)
            self.start_minimized = false;
            let to_tray = self.tray_available();
            #[cfg(target_os = "linux")]
            if to_tray {
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            } else {
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                self.tray_when_up = true;
            }
            crate::tray::start_minimized(self.hwnd, to_tray, self.window_place.is_some_and(|p| p.maximized));
            self.window_hidden = to_tray;
            log::info!("window: started minimized, {}", if to_tray { "in the notification area" } else { "on the taskbar" });
        }
        // The provider player goes where the previous frame drew its box, now
        // that this frame is on screen (see `manage_players`).
        if let Some((key, rect, clip, rounding)) = self.pending_place.take() {
            if let Some(v) = self.embed_view.as_mut().filter(|v| v.playing.is_some_and(|(k, _)| k == key)) {
                v.place(rect, clip, ctx.pixels_per_point(), ctx.zoom_factor(), rounding);
            }
        }
        #[cfg(target_os = "linux")]
        {
            // A provider player only while it plays, or for a moment after it
            // was warmed up or stopped (to finish setting up / loading the
            // blank page): a hidden, idle one kept the window at 60 fps for
            // the two minutes it is kept warm.
            let embed_live = self.embed_view.as_ref().is_some_and(|v| v.idle().is_none_or(|idle| idle < Duration::from_secs(3)));
            let web_page_open = self.login_view.is_some() || self.retired_login_view.is_some() || self.checks.page_open() || embed_live;
            crate::linux::pump(ctx, web_page_open);
            // A restart replaces this instance; a normal launch shows it.
            if crate::linux::quit_asked() {
                self.quit(ctx);
            }
            if crate::linux::show_asked() {
                self.show_window(ctx);
            }
        }
        self.tray_actions(ctx);
        self.close_read_notifications();
        // Custom Keybinds' toggles pressed (in any app).
        let pressed = crate::hotkey::take_toggles();
        if pressed.any() && self.screen == Screen::Main && !self.recording_toggle_key() {
            // (While you write too, as in Discord, also when the key types on
            // its own: Settings says so.)
            use crate::hotkey::Toggle;
            if pressed.has(Toggle::Mute) {
                self.toggle_self_mute();
            }
            if pressed.has(Toggle::Deafen) {
                self.toggle_self_deaf();
            }
            if pressed.has(Toggle::ScreenShare) {
                self.toggle_screen_share_key();
            }
            if pressed.has(Toggle::StreamerMode) {
                self.set_streamer_mode(!self.prefs.streaming());
            }
        }
        // Discord's PTT Activate / PTT Deactivate, while you're in a call and
        // not muted (as its useSound does).
        for on in crate::hotkey::take_push_to_talk_changes() {
            if self.voice.is_some() && !self.self_mute && !self.self_deaf {
                self.voice_cue(if on { crate::audio::Cue::PttStart } else { crate::audio::Cue::PttStop });
            }
        }
        self.close_to_tray(ctx);
        self.checks_first(ctx);
        self.handle_shortcuts(ctx);
        let arrived = self.pump_events();
        self.note_changes(ctx, arrived);
        crate::backend::set_open_channel(self.current_channel);
        self.translator.poll();
        self.translate_online_tick();
        self.invites_tick(ctx);
        self.gifts_tick(ctx);
        if let Some(action) = DEV_ACTION.lock().ok().and_then(|mut a| a.take()) {
            match (action, self.current_channel) {
                (DevAction::Go(view), _) => self.dev_view(&view),
                (DevAction::Incoming(ch, n), _) => self.dev_incoming(ch, n),
                (_, None) => {}
                (DevAction::Send(text), Some(ch)) => self.send_message(ch, text),
                (DevAction::Paste, Some(ch)) => {
                    if let Some(clip) = crate::clipboard::read_attachments() {
                        self.add_clip(ch, clip);
                    }
                }
                (DevAction::VoiceMessage(secs), Some(ch)) => self.dev_voice_message(ctx, ch, secs),
                (DevAction::Clyde, Some(ch)) => self.clyde_left_the_call(ch),
            }
        }
        self.perf.add("events", frame_start);
        // Dev aid: RUSTCORD_DEV_ANIMATE=1 plays animations while unfocused
        // (perf measurements with another window in front).
        static ALWAYS_ANIMATE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let always = *ALWAYS_ANIMATE.get_or_init(|| crate::diagnostics::dev_var_os("RUSTCORD_DEV_ANIMATE").is_some());
        let focused = ctx.input(|i| i.focused);
        // (A `discord://` link brings the window to the front.)
        if focused && (!self.was_focused || crate::deep_links::waiting()) {
            self.follow_left_link();
        }
        self.was_focused = focused;
        self.easter_eggs_ui(ctx);
        crate::ui::set_animating(always || focused);
        self.rgb_tick(ctx);
        // Your place goes to disk 2 s after it last changed (and on exit).
        if self.nav_dirty.get().is_some_and(|t| t.elapsed() > Duration::from_secs(2)) {
            self.save_nav();
        }
        self.save_folds_when_due(ctx);
        self.save_onboarding_when_due(ctx);
        self.track_missed(ctx);
        self.update_badge();
        self.update_tray();
        self.follow_device_theme();
        // (A shortcut may have opened another channel since: what is new in it
        // is noted before it's read.)
        self.follow_open_channel();
        self.auto_ack();
        if self.screen == Screen::Main {
            self.track_navigation();
        }
        // Before drawing, so that what changes shows in this very frame.
        self.mod_poll();
        self.hibernation_tick(ctx);
        let hibernated = crate::hibernate::active();
        // (Discord wants something done first: nothing else shows.)
        let held = self.account_held();
        if hibernated {
            self.game_mode_ui(ctx, held);
        } else {
            // Under a Nitro client theme: the gradient behind everything (gaps
            // between panels show it, not the window's clear colour).
            // (Over the see-through window each panel lays its own share of the
            // gradient: a second layer under them would show.)
            if self.theme.gradient.is_some() && !self.theme.glass {
                let t = self.theme.clone();
                crate::ui::paint_theme_surface(ctx, &ctx.layer_painter(egui::LayerId::background()), ctx.screen_rect(), 0.0, crate::ui::surface::FRAME, &t);
            }
            if self.theme.glass {
                match &self.theme_extra.wallpaper_texture {
                    Some(picture) => crate::ui::paint_wallpaper(ctx, picture),
                    None => crate::ui::ui_theme::dev_wallpaper(ctx),
                }
            }
            self.autoscroll.before_ui(ctx);
            let hidden = (self.call_popout.is_some() || self.golive_ui.stream_window.is_some()) && (self.window_hidden || ctx.input(|i| i.viewport().minimized == Some(true)));
            if !hidden {
                self.title_bar(ctx);
            }
            match self.screen {
                Screen::Login => self.login_ui(ctx),
                Screen::Main if held => self.account_held_ui(ctx),
                Screen::Main => self.main_ui(ctx, hidden),
            }
        }
        self.note_open_page();
        self.check_window_frame(ctx);
        self.typing_tick(ctx);
        self.battery_tick();
        self.ram_board_tick(ctx);
        self.sync_backdrop(ctx);
        // Games the profile cards drew but RustCord doesn't know yet.
        let wanted: Vec<Id> = self.apps_wanted.borrow_mut().drain().filter(|id| self.apps_requested.insert(*id)).collect();
        if !wanted.is_empty() {
            self.backend.send(Command::FetchApps(wanted));
        }
        // Profiles pressed on this frame (fetched ahead of the click, as
        // Discord does) or that a view shows (a DM's header, a small call).
        let wanted: Vec<_> = self.profiles_wanted.borrow_mut().drain(..).collect();
        for (user, guild, place) in wanted {
            self.want_profile(user, guild, place);
        }
        self.listen_along_tick();
        self.game_join_tick();
        self.voice_tick();
        self.last_call_tick();
        self.camera_tick();
        self.screens_on_tick();
        self.spotify_tick();
        self.soundcloud_tick();
        self.music_presence_tick();
        self.rpc_tick();
        self.mcp_tick();
        self.compose_tick();
        self.picked_tick();
        self.games_tick();
        self.auto_game_status_tick();
        self.vencord_extras_tick();
        self.spotify_panel_tick(ctx);
        self.spam_warnings_tick();
        self.saved_tick();
        self.better_sessions_tick(ctx);
        self.registry_tick();
        self.do_not_track_tick();
        self.calls_tick();
        self.streams_tick();
        self.streamer_mode_on_stream_tick();
        self.chat_covers_tick();
        self.overlay_tick(ctx);
        // An AutoMod alert's "Remove Restrictions" finished.
        match self.api_take("automod_clear_raid") {
            // (The alert's notice goes; Discord doesn't toast it.)
            Some(Ok(_)) => log::info!("automod: mention raid restrictions removed"),
            Some(Err(e)) => self.toast(crate::i18n::trf("Couldn't remove the restrictions: {e}", &[("e", &e)]), true),
            None => {}
        }
        self.manage_login_view(frame);
        self.manage_players(ctx, frame);
        if !hibernated && !held {
            self.settings_window(ctx);
            self.message_log(ctx);
            self.keyboard_combos_ui(ctx);
            self.request_log_ui(ctx);
            self.spam_warnings_ui(ctx);
            self.voice_warning_ui(ctx);
            self.switch_voice_ui(ctx);
            self.invite_window_ui(ctx);
            self.gift_window_ui(ctx);
            self.leaving_ui(ctx);
            self.fake_nitro_ui(ctx);
            self.new_password_ui(ctx);
            self.urgent_message_ui(ctx);
        }
        self.checks_ui(ctx, frame);
        self.incoming_call_ui(ctx);
        self.toasts_ui(ctx);
        // (Again: what was just switched off sends nothing more.)
        self.translate_online_tick();
        // Discord's locale arrived (READY) or was changed: its CJK fonts first.
        crate::style::fonts_follow_language(ctx);
        // Everything is drawn: shrink what's held down, ease in what just
        // opened and out what closed.
        crate::ui::press::end_frame(ctx);
        crate::ui::motion::end_frame(ctx);
        if !hibernated {
            self.autoscroll.after_ui(ctx);
            // The pill UI theme's corners, once everything is drawn.
            if crate::ui::ui_theme::current().pills() {
                crate::ui::ui_theme::round_into_pills(ctx);
            }
        }
        // (A call's own window stays as it is in Game Mode.)
        self.call_popout_ui(ctx);
        self.stream_popout_ui(ctx);
        self.lock_window_ui(ctx);
        self.mcp_question_ui(ctx);
        self.mcp_bar_ui(ctx);
        self.mcp_drawn(ctx);
        // Typing indicators expire on their own; the audio seek bar moves.
        // With nothing on screen that changes by itself (nobody typing, no
        // call or stream), a slow heartbeat is enough: everything else
        // redraws when its event arrives (toasts ask for their own frames).
        let lively = self.store.typing.values().any(|t| !t.is_empty()) || self.voice.is_some() || self.go_live.is_some() || !self.watching.is_empty();
        let every = if hibernated {
            4000
        } else if self.audio.is_playing() {
            150
        } else if lively {
            1000
        } else {
            4000
        };
        ctx.request_repaint_after(Duration::from_millis(every));
        self.perf.add("total", frame_start);
        if self.perf.on {
            // The whole previous frame on the UI thread (update + tessellate
            // + paint), which "total" above doesn't cover.
            if let Some(cpu) = frame.info().cpu_usage {
                self.perf.add_ms("frame cpu", cpu as f64 * 1000.0);
            }
            // Who asked for this frame (file:line), to catch redraw loops.
            // (Each cause's name is made once for the whole run: leaking a
            // new one every frame grew the heap for as long as the log was on.)
            static NAMES: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());
            for c in ctx.repaint_causes() {
                let key = format!("cause {}:{}", c.file.rsplit(['/', '\\']).next().unwrap_or(c.file), c.line);
                match self.perf.parts.iter_mut().find(|(p, _)| *p == key) {
                    Some(e) => e.1 += 1.0,
                    None => {
                        let mut names = NAMES.lock().unwrap_or_else(|e| e.into_inner());
                        let name = match names.iter().find(|n| **n == key) {
                            Some(n) => *n,
                            None => {
                                let n: &'static str = Box::leak(key.into_boxed_str());
                                names.push(n);
                                n
                            }
                        };
                        self.perf.parts.push((name, 1.0));
                    }
                }
            }
        }
        self.trim_memory(ctx);
        ctx.input(|i| crate::presence::note(&i.events));
        {
            let (input, foreground) = ctx.input(|i| (!i.events.is_empty(), i.focused && i.viewport().minimized != Some(true)));
            let in_call = self.in_call();
            let busy = self.audio.is_playing() || self.gif_picker.is_some() || self.emoji_picker.is_some();
            crate::diagnostics::idle::note(input, foreground, busy, in_call);
        }
        self.decompress_closed(ctx);
        self.scans_frame(ctx);
        // Hand heap the allocator no longer uses back to Windows: shortly
        // after start-up (loading the account frees a lot at once) and then
        // every half minute. Nothing to do costs next to nothing.
        {
            use std::sync::atomic::{AtomicU64, Ordering};
            static NEXT: AtomicU64 = AtomicU64::new(6);
            let now = ctx.input(|i| i.time) as u64;
            if now >= NEXT.load(Ordering::Relaxed) {
                NEXT.store(now + if now < 30 { 8 } else { 30 }, Ordering::Relaxed);
                crate::net_images::drop_stale_files();
                crate::net_images::drop_stale_decoded();
                crate::diagnostics::release_unused_memory();
                // Dev aid (`--features memprof`): who owns the heap, once.
                #[cfg(feature = "memprof")]
                if (16..30).contains(&now) || (140..175).contains(&now) {
                    crate::memprof::dump();
                }
            }
        }
        // A Discord link clicked in a message goes there in RustCord; one to
        // a place RustCord can't show opens on the web.
        if let Some((url, message)) = crate::ui::leaving::take_in_app(ctx) {
            if self.open_in_app(&url, message) {
                ctx.request_repaint();
            } else {
                ctx.open_url(egui::OpenUrl::new_tab(url));
            }
        }
        self.check_link(ctx);
        self.perf.frame_done(ctx);
    }
}

/// A Unicode reaction as Discord spells it: the picker's thumbs up (with
/// U+FE0F) is an Unknown Emoji to its reactions endpoint (#278).
pub(crate) fn as_discord_spells(mut emoji: ReactionEmoji) -> ReactionEmoji {
    if emoji.id.is_none() {
        if let Some(name) = emoji.name.as_mut() {
            let q = crate::emoji::qualified(name).into_owned();
            *name = q;
        }
    }
    emoji
}

#[cfg(test)]
mod first_pass_tests {
    use super::first_pass;
    use eframe::egui;

    /// "Start RustCord minimized" waits for the frame after the first, as eframe
    /// shows the window in between: the first frame's second pass isn't it.
    #[test]
    fn a_frame_laid_out_twice_is_still_the_same_frame() {
        let ctx = egui::Context::default();
        let mut passes = Vec::new();
        for _frame in 0..2 {
            let _ = ctx.run(Default::default(), |ctx| {
                if passes.is_empty() {
                    ctx.request_discard("the chat's height changed");
                }
                passes.push(first_pass(ctx));
            });
        }
        assert_eq!(passes, [true, false, true]);
    }
}

#[cfg(test)]
mod ready_nav_tests {
    use super::*;

    #[test]
    fn ready_restores_only_an_available_channel_otherwise_home() {
        let mut store = Store::default();
        store.load_ready(&serde_json::json!({
            "user": {"id": "2", "username": "me"},
            "guilds": [{"id": "500", "properties": {"name": "S"}, "roles": [],
                "channels": [{"id": "11", "type": 0, "name": "general", "position": 0}]}],
        }));
        let home = (None, None);
        let server = (Some(Id(500)), Some(Id(11)));
        assert_eq!(ready_place(&store, &mut None, home, false), home);
        assert_eq!(ready_place(&store, &mut Some(home), home, true), home);
        assert_eq!(ready_place(&store, &mut Some(server), home, true), server);
        assert_eq!(ready_place(&store, &mut None, server, false), server);
        // A channel that's gone opens its server, if that's still there.
        assert_eq!(ready_place(&store, &mut Some((server.0, Some(Id(12)))), home, false), (server.0, None));
        assert_eq!(ready_place(&store, &mut Some((Some(Id(501)), Some(Id(12)))), home, false), home);
        store.guilds.clear();
        assert_eq!(ready_place(&store, &mut None, server, false), home);
    }

    #[test]
    fn ready_retries_a_dm_missing_from_cache_only_until_live_ready() {
        let mut store = Store::default();
        let dm = (None, Some(Id(9)));
        let home = (None, None);
        let mut saved = Some(dm);
        assert_eq!(ready_place(&store, &mut saved, home, true), home);
        store.channels.insert(Id(9), discord::model::Channel { id: Id(9), kind: 1, ..Default::default() });
        assert_eq!(ready_place(&store, &mut saved, home, false), dm);
        assert_eq!(saved, None);
        store.channels.clear();
        assert_eq!(ready_place(&store, &mut saved, dm, false), home);
    }
}
