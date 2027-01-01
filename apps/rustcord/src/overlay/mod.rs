//! The in-game overlay (User Settings > Game Overlay): Discord's overlay,
//! with its widgets (voice, quick actions, notifications and a chat), shown
//! over the game you play. Shift + ` unlocks it to move widgets, pin them,
//! and chat. Discord has it on Windows only; RustCord has it on Windows,
//! on Linux (X11, and games under XWayland) and on macOS, where it's new and
//! off until turned on.
//!
//! Discord draws its overlay inside the game. RustCord doesn't go near the
//! game: the overlay is made of see-through, always-on-top windows of
//! RustCord's own, and clicks pass through them unless the overlay is
//! unlocked. Nothing is injected into a game or hooked inside it, so there
//! is nothing for anti-cheat software to object to; a game in exclusive
//! fullscreen simply covers it (borderless and windowed games don't).
//!
//! What it costs:
//! - Off: nothing.
//! - On, no game in front: a watch on the window in front (Windows: a
//!   WinEvent hook on RustCord's main thread; X11: a thread asleep until the
//!   active window changes; macOS: a notification when another app comes to
//!   the front). The program behind a window is looked up once per window.
//!   No timer or polling.
//! - A game in front: the overlay's thread (`thread.rs`), with an egui
//!   context of its own drawn on the CPU only when what it shows changes,
//!   into windows the size of the pinned widgets. RustCord's frame hashes
//!   what the overlay would show (no allocation) and sends a new copy only
//!   when that changed. When the game leaves the front, the thread ends and
//!   its windows are destroyed.
//!
//! Locked, the overlay leaves the game in front with the mouse and the
//! keyboard. Unlocked, on Windows, it comes to the front until it's locked
//! again, so a click in it isn't one in the game too; elsewhere only a click
//! in the overlay chat's message box takes the keyboard, until the message is
//! sent or Esc is pressed. While a game is in front, the lock shortcut is the
//! overlay's alone.

mod detect;
mod model;
mod raster;
mod thread;
mod ui;
#[cfg(windows)]
mod win;
#[cfg(windows)]
use win as sys;
#[cfg(target_os = "linux")]
mod x11;
#[cfg(target_os = "linux")]
use x11 as sys;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
use mac as sys;
#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
mod none;
#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
use none as sys;

use crate::app::RustCord;
use crate::i18n::{tr, trf};
use crate::voice_call::OverlayGame;
use discord::model::{Id, ReactionEmoji, User};
use eframe::egui;
use model::{Action, Browse, BrowseGuild, Chat, Emoji, ImageKey, Line, Member, Model, Notice, NoticeKind, Person, Reaction, Viewer, Voice};
use std::collections::{HashMap, VecDeque};
use thread::{Cmd, Config, Event};
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::time::Instant;

/// The keybinds' modifier bits (RegisterHotKey's), as settings store them.
pub const MOD_ALT: u32 = 1;
pub const MOD_CONTROL: u32 = 2;
pub const MOD_SHIFT: u32 = 4;

/// Notifications kept for the Notifications widget.
const MAX_NOTICES: usize = 20;
/// Messages the overlay chat shows.
const CHAT_MESSAGES: usize = 30;
/// Channels kept as "Recent overlay chats".
const RECENT_CHATS: usize = 5;
/// How many people the list for an "@name" offers in the overlay.
const MOST_NAMES: usize = 6;

#[cfg(windows)]
pub use win::lock_key_pressed;

/// The overlay as RustCord's frame sees it.
#[derive(Default)]
pub struct Overlay {
    /// The watch on the window in front, while the overlay is turned on.
    watch: Option<sys::Watch>,
    /// Windows refused the watch: tried once per run.
    watch_failed: bool,
    /// Its thread: only while a game is in front (or it shows anyway).
    window: Option<sys::Handle>,
    /// The game it was last put over, and the last one it welcomed.
    target: Option<isize>,
    welcomed: Option<isize>,
    /// Registered Games and the detected game, as the watch was last told (a hash).
    rules: Option<u64>,
    /// Unlocked: it takes the pointer (the keyboard stays with the game).
    pub unlocked: bool,
    /// What the overlay's thread was last told.
    config: Option<Config>,
    /// Hash of what it was last sent.
    sent: Option<u64>,
    /// Pictures asked for: loading, sent, or failed (`None`).
    images: HashMap<ImageKey, Option<bool>>,
    /// Pictures still loading: (key, address, size in pixels, round).
    pending: Vec<(ImageKey, String, u32, bool)>,
    notices: VecDeque<Notice>,
    next_notice: u64,
    /// The overlay chat's channel; `None` follows RustCord's window.
    chat: Option<Id>,
    /// "Close overlay chat" until the overlay locks.
    chat_closed: bool,
    /// Channels opened in the overlay chat, newest first.
    recent_chats: Vec<Id>,
    /// Picking another channel for the overlay chat, from this server or
    /// (`Some(None)`) your direct messages.
    browse: Option<Option<Id>>,
    /// The name being typed after an "@" in the overlay chat's message box.
    names: Option<String>,
    /// Games the overlay has been over since RustCord started, newest
    /// first (Settings > Game Overlay > Games).
    pub seen: Vec<OverlayGame>,
}

impl Overlay {
    /// Lock or unlock it (Settings' button; the shortcut and the overlay's
    /// own buttons work on its thread). Unlocked, it shows even with no game
    /// in front.
    pub fn set_unlocked(&mut self, on: bool) {
        self.unlocked = on;
        if let Some(w) = &self.window {
            w.send(Cmd::Unlock(on));
        }
    }

    /// The game in front right now (for Game Mode, which keeps the watch running when the
    /// overlay is off).
    pub fn foreground_game(&self) -> Option<isize> {
        self.watch.as_ref().and_then(sys::Watch::game)
    }

    /// Whether a game [`foreground_game`](Self::foreground_game) gave is still open.
    pub fn game_running(&self, game: isize) -> bool {
        self.watch.as_ref().is_some_and(|w| w.running(game))
    }

    fn notice(&mut self, kind: NoticeKind, title: String, body: String, avatar: Option<ImageKey>) {
        self.next_notice += 1;
        if self.notices.len() >= MAX_NOTICES {
            self.notices.pop_front();
        }
        self.notices.push_back(Notice { id: self.next_notice, kind, title, body, avatar, at: Instant::now() });
    }
}

/// The lock shortcut being pressed right now (for recording it), from the
/// keys RustCord's window was given: on Linux and macOS, where the keyboard
/// isn't read from the system (`hotkey::Recording` does on Windows). A key held
/// with Shift, Ctrl or Alt, or an F key on its own, as (key, modifiers): one
/// that types would be taken from the game each time it's pressed.
pub fn combo_typed(input: &egui::InputState) -> Option<(u32, u32)> {
    input.events.iter().find_map(|e| match e {
        egui::Event::Key { key, physical_key, pressed: true, repeat: false, modifiers } => {
            let mods = [(modifiers.alt, MOD_ALT), (modifiers.ctrl, MOD_CONTROL), (modifiers.shift, MOD_SHIFT)].into_iter().filter(|(on, _)| *on).fold(0, |m, (_, bit)| m | bit);
            // (Where the key is: Shift + ` types ~, which egui has no key for.)
            combo(virtual_key(physical_key.unwrap_or(*key))?, mods)
        }
        _ => None,
    })
}

/// An egui key as Windows' virtual key (as shortcuts are saved).
pub(crate) fn virtual_key(key: egui::Key) -> Option<u32> {
    use egui::Key as K;
    let name = key.name();
    // A to Z and 0 to 9: their own character.
    if let [c] = name.as_bytes() {
        if c.is_ascii_uppercase() || c.is_ascii_digit() {
            return Some(u32::from(*c));
        }
    }
    if let Some(n) = name.strip_prefix('F').and_then(|n| n.parse::<u32>().ok()).filter(|n| (1..=24).contains(n)) {
        return Some(0x6f + n);
    }
    Some(match key {
        K::Backspace => 0x08,
        K::Tab => 0x09,
        K::Enter => 0x0d,
        K::Escape => 0x1b,
        K::Space => 0x20,
        K::PageUp => 0x21,
        K::PageDown => 0x22,
        K::End => 0x23,
        K::Home => 0x24,
        K::ArrowLeft => 0x25,
        K::ArrowUp => 0x26,
        K::ArrowRight => 0x27,
        K::ArrowDown => 0x28,
        K::Insert => 0x2d,
        K::Delete => 0x2e,
        K::Semicolon => 0xba,
        K::Equals => 0xbb,
        K::Comma => 0xbc,
        K::Minus => 0xbd,
        K::Period => 0xbe,
        K::Slash => 0xbf,
        K::Backtick => 0xc0,
        K::OpenBracket => 0xdb,
        K::Backslash => 0xdc,
        K::CloseBracket => 0xdd,
        K::Quote => 0xde,
        _ => return None,
    })
}

/// `key` with `mods`, if that makes a shortcut (see [`combo_typed`]).
fn combo(key: u32, mods: u32) -> Option<(u32, u32)> {
    let f_key = (0x70..=0x87).contains(&key);
    (mods != 0 || f_key).then_some((key, mods))
}

/// The keys of a shortcut, one keycap each ("SHIFT", "`").
pub fn shortcut_keys(key: u32, mods: u32) -> Vec<String> {
    let mut keys: Vec<String> = [(MOD_CONTROL, "CTRL"), (MOD_ALT, "ALT"), (MOD_SHIFT, "SHIFT")].into_iter().filter(|(bit, _)| mods & bit != 0).map(|(_, name)| name.to_string()).collect();
    // Mouse buttons held with a toggle shortcut's mouse button.
    use crate::hotkey::{second_key, MIDDLE_BUTTON, MOD_MIDDLE, MOD_MOUSE4, MOD_MOUSE5};
    keys.extend([(MOD_MIDDLE, MIDDLE_BUTTON), (MOD_MOUSE4, 5), (MOD_MOUSE5, 6)].into_iter().filter(|(bit, _)| mods & bit != 0).map(|(_, vk)| crate::hotkey::name(vk).to_uppercase()));
    keys.extend([second_key(mods), key].into_iter().filter(|vk| *vk != 0).map(|vk| crate::hotkey::name(vk).to_uppercase()));
    keys
}

/// A call member's row, borrowed from the store.
#[derive(Hash)]
struct MemberRef<'a> {
    id: Id,
    name: &'a str,
    /// Streamer Mode cuts the name where it's drawn (`crate::streamer::name`).
    cut: bool,
    speaking: bool,
    muted: bool,
    deafened: bool,
    streaming: bool,
    me: bool,
}

/// Avatars' size in the overlay: the size the voice channel list and the
/// chat load, so they're already on hand.
const AVATAR_PX: u32 = 64;

fn avatar_url(user: &User) -> String {
    user.avatar_or_default(AVATAR_PX)
}

/// A picture's key: its address and size.
fn image_key(url: &str, px: u32) -> ImageKey {
    let mut h = std::hash::DefaultHasher::new();
    (url, px).hash(&mut h);
    h.finish()
}

/// An emoji's picture in the overlay, at most this large there.
const EMOJI_PX: u32 = 32;

/// At most this many emoji are sent for one picture of the overlay (a server's
/// whole channel list can be in it).
const MOST_EMOJI: usize = 96;

/// The key of an emoji's picture.
fn emoji_key(emoji: &str) -> ImageKey {
    image_key(&crate::emoji::twemoji_url(emoji), EMOJI_PX)
}

/// The emoji in the texts of other people that the overlay shows, each once.
fn emoji_in(model: &Model) -> Vec<String> {
    let voice = model.voice.iter().flat_map(|v| v.members.iter().map(|m| &m.name).chain([&v.channel_name]).chain(&v.guild_name));
    let chat = model.chat.iter().flat_map(|c| {
        let said = c.messages.iter().flat_map(|l| [&l.author, &l.text].into_iter().chain(l.answers.iter().flat_map(|(who, said)| [who, said])));
        said.chain([&c.title]).chain(&c.subtitle).chain(c.recent.iter().map(|(_, name)| name)).chain(c.people.iter().map(|p| &p.name))
    });
    let browse = model.browse.iter().flat_map(|b| b.channels.iter().map(|(_, name, _)| name));
    let notices = model.notices.iter().flat_map(|n| [&n.title, &n.body]);
    let mut found: Vec<String> = Vec::new();
    for text in voice.chain(notices).chain(chat).chain(browse).filter(|t| !t.is_ascii()) {
        let chars: Vec<char> = text.chars().collect();
        let mut i = 0;
        while let Some(rest) = chars.get(i..).filter(|r| !r.is_empty()) {
            let Some(n) = crate::emoji::emoji_len(&chars, i) else {
                i += 1;
                continue;
            };
            let emoji: String = rest[..n].iter().collect();
            if !found.contains(&emoji) {
                found.push(emoji);
                if found.len() == MOST_EMOJI {
                    return found;
                }
            }
            i += n;
        }
    }
    found
}

impl RustCord {
    /// Once a frame: start or stop the overlay, take what it reports, and
    /// send it what it shows when that changed.
    pub fn overlay_tick(&mut self, ctx: &egui::Context) {
        let on = self.voice_ui.prefs.game_overlay;
        // (Game Mode needs to know of games too.)
        let watch_wanted = on || self.prefs.game_mode != crate::hibernate::GameMode::Off || !self.prefs.game_modes.is_empty();
        if watch_wanted != self.overlay.watch.is_some() && !(watch_wanted && self.overlay.watch_failed) {
            // (Dropping the watch and the thread closes everything.)
            let o = &mut self.overlay;
            *o = Overlay { notices: std::mem::take(&mut o.notices), seen: std::mem::take(&mut o.seen), watch_failed: o.watch_failed, ..Default::default() };
            if watch_wanted {
                self.overlay.watch = sys::Watch::start(ctx);
                self.overlay.watch_failed = self.overlay.watch.is_none();
            }
        }
        if self.overlay.watch.is_none() {
            return;
        }
        let rules = self.overlay_rules_hash();
        if self.overlay.rules != Some(rules) {
            self.overlay.rules = Some(rules);
            let rules = self.overlay_rules();
            if let Some(watch) = &self.overlay.watch {
                watch.set_rules(rules);
            }
        }
        let game = self.overlay.watch.as_ref().and_then(sys::Watch::game);
        if !on {
            // The overlay is off: keep only the watch (and its rules) for
            // Game Mode; close and forget the overlay itself.
            if self.overlay.window.is_some() {
                self.overlay_thread(ctx, false);
            }
            if self.overlay.unlocked || self.overlay.target.is_some() || self.overlay.chat.is_some() || self.overlay.chat_closed || !self.overlay.recent_chats.is_empty() {
                let watch = self.overlay.watch.take();
                let watch_failed = self.overlay.watch_failed;
                let notices = std::mem::take(&mut self.overlay.notices);
                let seen = std::mem::take(&mut self.overlay.seen);
                let rules = self.overlay.rules;
                self.overlay = Overlay { watch, watch_failed, notices, seen, rules, ..Default::default() };
            }
            return;
        }
        // A game leaving the front (Alt + Tab) takes the unlocked overlay
        // with it, as Discord's goes with its game.
        if game.is_none() && self.overlay.target.is_some() && self.overlay.unlocked {
            self.overlay.set_unlocked(false);
        }
        let wanted = game.is_some() || !self.voice_ui.prefs.overlay_only_in_games || self.overlay.unlocked;
        if wanted != self.overlay.window.is_some() {
            self.overlay_thread(ctx, wanted);
        }
        let Some(w) = &self.overlay.window else { return };
        if self.overlay.target != game {
            self.overlay.target = game;
            w.send(Cmd::Target(game.unwrap_or(0)));
            if let Some(g) = game {
                self.overlay_saw(g);
            }
            // Discord's "Welcome" notification: the overlay is over a game, and how to open it.
            if game.is_some() && self.overlay.welcomed != game && !self.overlay.unlocked && self.voice_ui.prefs.overlay_notify_welcome {
                self.overlay.welcomed = game;
                self.overlay.notice(NoticeKind::Welcome, tr("Game Overlay").to_string(), String::new(), None);
            }
        }
        while let Some(event) = self.overlay.window.as_ref().and_then(|w| w.events.try_recv().ok()) {
            self.overlay_event(ctx, event);
        }
        let prefs = &self.voice_ui.prefs;
        let config = match thread::dev_game() {
            // (A test window's pretend game never takes the user's own keys:
            // its shortcut is Ctrl + Alt + Shift + F11.)
            Some(_) => Config { key: 0x7a, mods: MOD_ALT | MOD_CONTROL | MOD_SHIFT },
            None => Config { key: prefs.overlay_lock_key, mods: prefs.overlay_lock_mods },
        };
        if self.overlay.config != Some(config) {
            self.overlay.config = Some(config);
            if let Some(w) = &self.overlay.window {
                w.send(Cmd::Config(config));
            }
        }
        if !self.overlay.pending.is_empty() {
            self.overlay_images_arrived(ctx);
        }
        // A chat that stays on screen in game keeps its messages: after a
        // reconnect too, and with another channel open in the window.
        if let Some(channel) = self.overlay_chat_shown().filter(|c| self.store.messages.get(c).is_none_or(|m| !m.loaded || m.stale.is_some())) {
            self.ensure_loaded(channel);
        }
        let hash = self.overlay_hash();
        if self.overlay.sent == Some(hash) {
            return;
        }
        self.overlay.sent = Some(hash);
        let model = self.overlay_model();
        if let Some(w) = &self.overlay.window {
            w.send(Cmd::Model(Arc::new(model)));
        }
    }

    /// Starts the overlay's thread (a game came to the front) or ends it,
    /// its windows destroyed (none is in front any more).
    fn overlay_thread(&mut self, ctx: &egui::Context, start: bool) {
        let o = &mut self.overlay;
        o.window = None;
        // (A new thread has none of what the last one was sent.)
        (o.config, o.target, o.sent) = (None, None, None);
        o.images.clear();
        o.pending.clear();
        if start {
            let w = sys::Handle::start(ctx.clone());
            if o.unlocked {
                w.send(Cmd::Unlock(true));
            }
            o.window = Some(w);
        } else {
            o.chat_closed = false;
        }
    }

    /// A game came to the front: listed in Settings > Game Overlay > Games
    /// (and under Game Mode). Its program's file name, if it could be told.
    pub(crate) fn overlay_saw(&mut self, game: isize) -> Option<String> {
        let (exe, title) = sys::game_info(game)?;
        let registered = self.games.registered.iter().find(|g| g.exe == exe).map(|g| g.name.clone()).filter(|n| !n.is_empty());
        let name = registered.or(Some(title).filter(|t| !t.is_empty())).unwrap_or_else(|| exe.clone());
        let seen = &mut self.overlay.seen;
        seen.retain(|g| g.exe != exe);
        seen.insert(0, OverlayGame { exe: exe.clone(), name });
        seen.truncate(8);
        Some(exe)
    }

    /// Which programs are games for the watch: the games the overlay is
    /// turned off for, Registered Games, and the game detected now.
    fn overlay_rules(&self) -> detect::Rules {
        let mut rules = detect::Rules::default();
        rules.off.extend(self.voice_ui.prefs.overlay_off_games.iter().map(|g| g.exe.clone()));
        for g in &self.games.registered {
            if g.off { &mut rules.off } else { &mut rules.games }.push(g.exe.clone());
        }
        if let Some(p) = &self.games.playing {
            rules.games.push(p.exe.clone());
        }
        rules
    }

    /// Whether a Go Live source (`voice::ScreenSource::id`) is a game's window:
    /// the share then goes on in the window the game replaces it with.
    pub(crate) fn shares_game(&self, source: &str) -> bool {
        #[cfg(windows)]
        {
            let window = source.strip_prefix("window:").and_then(|id| id.parse::<u64>().ok());
            window.is_some_and(|w| sys::is_game_window(w as isize, &self.overlay_rules().games))
        }
        #[cfg(not(windows))]
        {
            let _ = source;
            false
        }
    }

    fn overlay_rules_hash(&self) -> u64 {
        let mut h = std::hash::DefaultHasher::new();
        for g in &self.voice_ui.prefs.overlay_off_games {
            g.exe.hash(&mut h);
        }
        for g in &self.games.registered {
            (&g.exe, g.off).hash(&mut h);
        }
        self.games.playing.as_ref().map(|p| &p.exe).hash(&mut h);
        h.finish()
    }

    fn overlay_event(&mut self, ctx: &egui::Context, event: Event) {
        match event {
            Event::Unlocked(on) => {
                self.overlay.unlocked = on;
                if !on {
                    self.overlay.chat_closed = false;
                    self.overlay.browse = None;
                }
                self.overlay.sent = None;
            }
            Event::Actions(actions) => {
                for action in actions {
                    self.overlay_action(ctx, action);
                }
            }
        }
    }

    fn overlay_action(&mut self, ctx: &egui::Context, action: Action) {
        match action {
            Action::Mute => self.toggle_self_mute(),
            Action::Deafen => self.toggle_self_deaf(),
            Action::Camera => self.toggle_camera(),
            Action::GoLive => {
                if self.go_live.is_some() {
                    self.stop_go_live();
                } else {
                    // (The picker is a window of RustCord's.)
                    self.open_share_picker();
                    self.overlay.set_unlocked(false);
                    self.show_window(ctx);
                }
            }
            Action::Disconnect => self.leave_voice(),
            Action::Watch(user) => {
                if let Some(channel) = self.voice.as_ref().map(|v| v.channel) {
                    self.watch_from_list(user, channel);
                    self.overlay.set_unlocked(false);
                    self.show_window(ctx);
                }
            }
            Action::Send { channel, text, answers } => self.send_from_outside(ctx, channel, text, answers),
            Action::React { channel, msg, emoji } => {
                // (Your Super Reaction with it is taken back the same way.)
                let burst = self.my_reactions_with(channel, msg, &emoji, true).0;
                self.toggle_reaction(channel, msg, emoji, burst, crate::backend::react_from::HOVER_BAR);
            }
            Action::Names(typed) => self.overlay.names = typed,
            Action::Reply(channel) => self.overlay_open_channel(ctx, channel),
            Action::OpenChat(channel) => {
                self.overlay.chat = Some(channel);
                self.overlay.chat_closed = false;
                self.overlay.browse = None;
                self.overlay.names = None;
                self.overlay.recent_chats.retain(|c| *c != channel);
                self.overlay.recent_chats.insert(0, channel);
                self.overlay.recent_chats.truncate(RECENT_CHATS);
                // Its messages, if RustCord hasn't loaded them yet.
                self.ensure_loaded(channel);
                // (Opening a chat from a notification unlocks the overlay, as in Discord.)
                self.overlay.set_unlocked(true);
            }
            Action::Uncover(channel) => self.uncover_chat(channel),
            Action::CloseChat => {
                self.overlay.chat = None;
                self.overlay.chat_closed = true;
                self.overlay.browse = None;
                // (Closed, it doesn't come back once you play on.)
                if std::mem::take(&mut self.voice_ui.prefs.overlay_widgets.chat.pinned) {
                    self.voice_ui.changed();
                }
            }
            Action::Browse(at) => self.overlay.browse = at,
            Action::Dismiss(id) => self.overlay.notices.retain(|n| n.id != id),
            Action::OpenSettings => {
                self.overlay.set_unlocked(false);
                self.settings_tab = crate::app::SettingsTab::GameOverlay;
                self.settings_open = true;
                self.show_window(ctx);
            }
            Action::Layout(layout) => {
                self.voice_ui.prefs.overlay_widgets = layout;
                self.voice_ui.changed();
            }
        }
        self.overlay.sent = None;
    }

    /// A message typed in the overlay chat, or into a notification: sent as
    /// RustCord's message box sends one (its typed emoji and mentions turned
    /// into Discord's), but without the box's files. One that can't go now
    /// (slowmode, too long) goes into RustCord's message box instead, which
    /// says why. `answers`: the message it replies to.
    pub(crate) fn send_from_outside(&mut self, ctx: &egui::Context, channel: Id, text: String, answers: Option<Id>) {
        let nitro = self.store.me.as_ref().and_then(|u| u.premium_type) == Some(2);
        let too_long = text.encode_utf16().count() > if nitro { 4000 } else { 2000 };
        if too_long || self.slowmode_left(channel).is_some() {
            let draft = self.drafts.entry(channel).or_default();
            if !draft.trim().is_empty() {
                draft.push('\n');
            }
            draft.push_str(&text);
            self.overlay_open_channel(ctx, channel);
            if let Some(msg) = answers {
                self.start_reply(channel, msg);
            }
            return;
        }
        let content = self.outgoing_text(&text, channel);
        self.send_beside_box(channel, content, answers);
    }

    /// Opens a channel in RustCord's window (the overlay locks).
    fn overlay_open_channel(&mut self, ctx: &egui::Context, channel: Id) {
        let guild = self.store.channels.get(&channel).and_then(|c| c.guild_id);
        self.select_guild(guild);
        self.select_channel(Some(channel));
        self.overlay.set_unlocked(false);
        self.show_window(ctx);
    }

    /// In game, a message notification goes to the overlay (Game Overlay >
    /// Notifications > Messages) rather than to Windows: true when it did.
    pub fn overlay_message(&mut self, author: Id, n: &crate::tray::Notification) -> bool {
        let prefs = &self.voice_ui.prefs;
        if !prefs.game_overlay || !prefs.overlay_notify_messages || self.overlay.window.is_none() {
            return false;
        }
        let Some(channel) = n.target.map(|t| t.channel) else { return false };
        let avatar = self.store.users.get(&author).map(avatar_url).map(|u| self.overlay_image(u, AVATAR_PX, true));
        self.overlay.notice(NoticeKind::Message { channel }, n.whole_title(), n.text.clone(), avatar);
        true
    }

    /// In game, someone joined (or left) your Go Live stream. Shown by the
    /// Notifications widget alongside Discord's own notices.
    pub(crate) fn overlay_stream_viewer(&mut self, viewer: Id, joined: bool) {
        let prefs = &self.voice_ui.prefs;
        if !prefs.game_overlay || !prefs.overlay_show_stream_viewers || self.overlay.window.is_none() {
            return;
        }
        let profile = if self.store.me_id() == Some(viewer) {
            self.store.me.as_ref()
        } else {
            self.store.users.get(&viewer)
        };
        let name = profile.map(|u| u.display_name().to_string()).unwrap_or_else(|| tr("A viewer").to_string());
        let url = profile.map(avatar_url);
        let avatar = url.map(|u| self.overlay_image(u, AVATAR_PX, true));
        let body = tr(if joined { "started watching your stream" } else { "stopped watching your stream" }).to_string();
        self.overlay.notice(NoticeKind::StreamViewer, name, body, avatar);
    }

    /// A picture for the overlay (`round` for avatars), asked for if it isn't there yet.
    fn overlay_image(&mut self, url: String, px: u32, round: bool) -> ImageKey {
        let key = image_key(&url, px);
        if let std::collections::hash_map::Entry::Vacant(slot) = self.overlay.images.entry(key) {
            slot.insert(Some(false));
            self.overlay.pending.push((key, url, px, round));
        }
        key
    }

    /// Pictures that finished loading go to the overlay (once each).
    fn overlay_images_arrived(&mut self, ctx: &egui::Context) {
        let o = &mut self.overlay;
        let mut i = 0;
        while i < o.pending.len() {
            let (_, url, px, round) = &o.pending[i];
            let image = match ctx.try_load_bytes(url) {
                Ok(egui::load::BytesPoll::Pending { .. }) => {
                    i += 1;
                    continue;
                }
                Ok(egui::load::BytesPoll::Ready { bytes, .. }) => picture(&bytes, *px, *round),
                Err(_) => None,
            };
            let (key, ..) = o.pending.swap_remove(i);
            o.images.insert(key, image.is_some().then_some(true));
            if let (Some(image), Some(w)) = (image, &o.window) {
                w.send(Cmd::Image(key, Arc::new(image)));
            }
        }
    }

    /// The overlay chat's channel: the one opened in it, else the one open
    /// in RustCord's window.
    pub(crate) fn overlay_chat_channel(&self) -> Option<Id> {
        if self.overlay.chat_closed {
            return None;
        }
        self.overlay.chat.or(self.current_channel).filter(|c| self.store.channels.contains_key(c))
    }

    /// That channel, while the chat is on screen: unlocked, or in game with
    /// "Show window in game" (unless it's hidden while you stream).
    fn overlay_chat_shown(&self) -> Option<Id> {
        let w = &self.voice_ui.prefs.overlay_widgets.chat;
        self.overlay_chat_channel().filter(|c| self.overlay.unlocked || (w.on && w.pinned && !self.chat_covered(*c)))
    }

    /// A hash of everything the overlay shows.
    fn overlay_hash(&self) -> u64 {
        let mut h = std::hash::DefaultHasher::new();
        let prefs = &self.voice_ui.prefs;
        (
            crate::i18n::locale(),
            crate::streamer::hides_personal(),
            prefs.overlay_lock_key,
            prefs.overlay_lock_mods,
            prefs.overlay_names,
            prefs.overlay_large_avatars,
            prefs.overlay_only_speaking,
            prefs.overlay_max_users,
            prefs.overlay_clickable,
            prefs.overlay_show_stream_viewers,
            prefs.overlay_chat_solid.to_bits(),
        )
            .hash(&mut h);
        for kind in crate::voice_call::OverlayWidgetKind::ALL {
            let w = prefs.overlay_widgets.get(kind);
            (w.on, w.pinned, w.clickable, w.x.to_bits(), w.y.to_bits(), w.right, w.bottom).hash(&mut h);
        }
        (self.overlay.unlocked, self.mic_off(), self.self_mute, self.self_deaf, self.camera.on.is_some(), self.go_live.is_some()).hash(&mut h);
        for n in &self.overlay.notices {
            n.id.hash(&mut h);
        }
        if let Some(v) = &self.voice {
            (v.channel, v.connected, v.rejoin.is_some(), self.can_go_live()).hash(&mut h);
            if let Some(c) = self.store.channels.get(&v.channel) {
                c.name.hash(&mut h);
            }
            for user in self.overlay_member_ids(v.channel) {
                self.overlay_member_ref(v.channel, user).hash(&mut h);
            }
            if let Some(g) = &self.go_live {
                g.viewers.hash(&mut h);
                for uid in &g.viewers {
                    if let Some(u) = self.store.users.get(uid) {
                        u.display_name().hash(&mut h);
                    }
                }
            } else if let Some(w) = self.watching.iter().find(|w| w.channel == v.channel) {
                (true, &w.viewers).hash(&mut h);
                for uid in &w.viewers {
                    if let Some(u) = self.store.users.get(uid) {
                        u.display_name().hash(&mut h);
                    }
                }
            }
        }
        if let Some(at) = self.overlay.browse {
            at.hash(&mut h);
            for channel in self.nav_channels(at) {
                (channel, self.store.is_unread(channel)).hash(&mut h);
            }
        }
        if let Some(channel) = self.overlay_chat_shown() {
            (channel, self.chat_covered(channel)).hash(&mut h);
            if let Some(known) = self.store.messages.get(&channel) {
                let list = &known.list;
                (list.len(), known.loaded, known.newer).hash(&mut h);
                for m in list.iter().rev().take(CHAT_MESSAGES) {
                    (m.id, &m.content, m.attachments.len(), m.reactions.len()).hash(&mut h);
                    for r in &m.reactions {
                        (r.count, r.me, r.me_burst).hash(&mut h);
                    }
                }
            }
            if self.overlay.unlocked {
                self.overlay.names.hash(&mut h);
                for q in self.overlay_quick(channel).iter() {
                    q.name.hash(&mut h);
                }
            }
        }
        self.overlay.recent_chats.hash(&mut h);
        h.finish()
    }

    /// The call's members, you first.
    fn overlay_member_ids(&self, channel: Id) -> impl Iterator<Item = Id> + '_ {
        let me = self.store.me_id();
        let others = self.store.voice.get(&channel).into_iter().flatten().copied().filter(move |u| Some(*u) != me);
        me.into_iter().chain(others)
    }

    /// A member as the store has them now (no avatar yet).
    fn overlay_member(&self, channel: Id, user: Id) -> Member {
        let m = self.overlay_member_ref(channel, user);
        let name = if m.cut { crate::streamer::conceal(m.name) } else { m.name.to_string() };
        Member { id: m.id, name, avatar: None, speaking: m.speaking, muted: m.muted, deafened: m.deafened, streaming: m.streaming, me: m.me }
    }

    /// A member, borrowed from the store (hashed every frame, so no copies).
    fn overlay_member_ref(&self, channel: Id, user: Id) -> MemberRef<'_> {
        let me = self.store.me_id() == Some(user);
        let profile: Option<&User> = if me { self.store.me.as_ref() } else { self.store.users.get(&user) };
        let guild = self.voice.as_ref().and_then(|v| v.guild);
        let nick = match guild {
            Some(g) => self.store.members.get(&(g, user)).and_then(|m| m.nick.as_deref()).filter(|n| !n.is_empty()),
            None => self.store.friend_nickname(user).filter(|_| self.store.is_dm_channel(channel)),
        };
        let nick = discord::looks::name(user).or(nick);
        let flags = self.store.voice_flags_in(channel, user);
        let (muted, deafened, streaming) =
            if me { (self.mic_off(), self.self_deaf, self.go_live.as_ref().is_some_and(|g| g.channel == channel)) } else { (flags.muted, flags.deafened, flags.streaming) };
        let cut = nick.is_none() && profile.is_some_and(crate::streamer::cuts_name);
        MemberRef { id: user, name: nick.or_else(|| profile.map(User::display_name)).unwrap_or(""), cut, speaking: self.is_speaking(user), muted, deafened, streaming, me }
    }

    /// What the overlay shows now; asks for the pictures it doesn't have yet.
    fn overlay_model(&mut self) -> Model {
        let prefs = &self.voice_ui.prefs;
        let mut model = Model {
            keybind: shortcut_keys(prefs.overlay_lock_key, prefs.overlay_lock_mods),
            layout: prefs.overlay_widgets,
            names: prefs.overlay_names,
            large_avatars: prefs.overlay_large_avatars,
            only_speaking: prefs.overlay_only_speaking,
            max_users: prefs.overlay_max_users as usize,
            clickable_regions: prefs.overlay_clickable,
            show_stream_viewers: prefs.overlay_show_stream_viewers,
            voice: None,
            chat: None,
            chat_wanted: self.overlay.unlocked && !self.overlay.chat_closed,
            chat_solid: (prefs.overlay_chat_solid / 100.0).clamp(0.0, 1.0),
            browse: None,
            notices: self.overlay.notices.iter().cloned().collect(),
        };
        if let Some(v) = &self.voice {
            let (channel, guild, connected, rejoining) = (v.channel, v.guild, v.connected, v.rejoin.is_some() || v.attempt > 0);
            let ids: Vec<Id> = self.overlay_member_ids(channel).collect();
            let mut members: Vec<Member> = ids.iter().map(|u| self.overlay_member(channel, *u)).collect();
            let urls: Vec<Option<String>> = members.iter().map(|m| if m.me { self.store.me.as_ref() } else { self.store.users.get(&m.id) }.map(avatar_url)).collect();
            for (m, url) in members.iter_mut().zip(urls) {
                m.avatar = url.map(|u| self.overlay_image(u, AVATAR_PX, true));
            }
            let guild_state = guild.and_then(|g| self.store.guilds.get(&g));
            let guild_name = guild_state.map(|g| g.guild.name.clone());
            let icon_url = guild_state.and_then(|g| g.guild.icon_url(64));
            let status = if connected {
                tr("Voice Connected")
            } else if rejoining {
                tr("Reconnecting…")
            } else {
                tr("RTC Connecting…")
            };
            let (viewer_ids, stream_watching) = if let Some(g) = self.go_live.as_ref().filter(|g| g.channel == channel) {
                (g.viewers.clone(), false)
            } else if let Some(w) = self.watching.iter().find(|w| w.channel == channel) {
                (w.viewers.clone(), true)
            } else {
                (Vec::new(), false)
            };
            let viewer_raw: Vec<(Id, String, Option<String>)> = viewer_ids
                .into_iter()
                .map(|uid| {
                    let profile = if self.store.me_id() == Some(uid) { self.store.me.as_ref() } else { self.store.users.get(&uid) };
                    let nick = guild
                        .and_then(|g| self.store.members.get(&(g, uid)).and_then(|m| m.nick.as_deref()).filter(|n| !n.is_empty()));
                    let raw_name = discord::looks::name(uid).or(nick).or_else(|| profile.map(User::display_name)).unwrap_or("Viewer");
                    let name = if nick.is_none() && profile.is_some_and(crate::streamer::cuts_name) {
                        crate::streamer::conceal(raw_name)
                    } else {
                        raw_name.to_string()
                    };
                    (uid, name, profile.map(avatar_url))
                })
                .collect();
            let stream_viewers: Vec<Viewer> = viewer_raw
                .into_iter()
                .map(|(uid, name, url)| Viewer { id: uid, name, avatar: url.map(|u| self.overlay_image(u, AVATAR_PX, true)) })
                .collect();
            model.voice = Some(Voice {
                channel_name: self.store.channels.get(&channel).map(crate::store::Store::channel_label).unwrap_or_default(),
                guild_name,
                guild_icon: icon_url.map(|u| self.overlay_image(u, 64, false)),
                members,
                muted: self.mic_off(),
                mic_tip: self.mic_button_tip(),
                deafened: self.self_deaf,
                camera: self.camera.on.is_some(),
                live: self.go_live.is_some(),
                can_go_live: self.can_go_live(),
                status: status.to_string(),
                connected,
                stream_viewers,
                stream_watching,
            });
        }
        if let Some(channel) = self.overlay_chat_shown() {
            // (On screen, so its messages aren't trimmed.)
            self.store.touch_messages(channel);
            model.chat = Some(self.overlay_chat(channel));
        }
        if let Some(at) = self.overlay.browse.filter(|_| self.overlay.unlocked) {
            model.browse = Some(self.overlay_browse(at));
        }
        for emoji in emoji_in(&model) {
            self.overlay_image(crate::emoji::twemoji_url(&emoji), EMOJI_PX, false);
        }
        model
    }

    /// The channels to pick one from: those of a server, or your direct messages.
    fn overlay_browse(&mut self, at: Option<Id>) -> Browse {
        let channels = self
            .nav_channels(at)
            .into_iter()
            .filter_map(|id| {
                let c = self.store.channels.get(&id)?;
                let name = self.store.label(c);
                Some((id, if at.is_some() { format!("#{name}") } else { name }, self.store.is_unread(id)))
            })
            .collect();
        let order: Vec<Id> = self.store.guild_order.iter().copied().filter(|g| self.store.guilds.contains_key(g)).collect();
        let guilds = order
            .into_iter()
            .map(|id| {
                let (name, icon) = self.store.guilds.get(&id).map(|g| (g.guild.name.clone(), g.guild.icon_url(64))).unwrap_or_default();
                BrowseGuild { id, name, icon: icon.map(|u| self.overlay_image(u, 64, false)) }
            })
            .collect();
        Browse { at, guilds, channels }
    }

    fn overlay_chat(&mut self, channel: Id) -> Chat {
        let c = self.store.channels.get(&channel);
        let guild = c.and_then(|c| c.guild_id);
        let can_send = c.is_some_and(|c| self.store.can_send(c));
        let name = c.map(|c| self.store.label(c)).unwrap_or_default();
        let placeholder = if guild.is_some() { trf("Message #{name}", &[("name", &name)]) } else { trf("Message @{name}", &[("name", &name)]) };
        let title = if guild.is_some() { format!("#{name}") } else { name };
        let subtitle = guild.and_then(|g| self.store.guilds.get(&g)).map(|g| g.guild.name.clone());
        let covered = self.chat_covered(channel);
        let known = self.store.messages.get(&channel).filter(|_| !covered);
        let newest = known.is_some_and(|m| m.loaded && !m.newer);
        let mut lines = Vec::with_capacity(CHAT_MESSAGES);
        let mut avatars = Vec::with_capacity(CHAT_MESSAGES);
        if let Some(list) = known.map(|m| &m.list) {
            let mut last: Option<(Id, u64)> = None;
            for m in list.iter().skip(list.len().saturating_sub(CHAT_MESSAGES)) {
                let at = m.id.0 >> 22;
                let answers = m.referenced_message.as_deref().map(|r| {
                    let said = self.readable_mentions(guild, channel, &r.content);
                    let said = match r.attachments.first() {
                        Some(a) if said.is_empty() => a.filename.clone(),
                        _ => said.split_whitespace().collect::<Vec<_>>().join(" "),
                    };
                    (self.store.name_in(guild, Some(channel), &r.author), said)
                });
                let grouped = answers.is_none() && last.is_some_and(|(a, t)| a == m.author.id && at.saturating_sub(t) < 7 * 60 * 1000);
                last = Some((m.author.id, at));
                let mut text = self.readable_mentions(guild, channel, &m.content);
                for a in &m.attachments {
                    if !text.is_empty() {
                        text.push('\n');
                    }
                    text.push_str(&a.filename);
                }
                let author = self.store.name_in(guild, Some(channel), &m.author);
                let reactions = m.reactions.iter().map(|r| Reaction { with: Emoji { emoji: r.emoji.clone(), picture: 0 }, count: r.count, mine: r.me || r.me_burst }).collect();
                lines.push(Line { id: m.id, author, avatar: None, time: crate::ui::short_time(&m.timestamp).to_string(), text, grouped, answers, reactions });
                avatars.push(avatar_url(&m.author));
            }
        }
        for (line, url) in lines.iter_mut().zip(avatars) {
            line.avatar = Some(self.overlay_image(url, AVATAR_PX, true));
            for r in &mut line.reactions {
                r.with.picture = self.overlay_emoji(&r.with.emoji);
            }
        }
        let quick: Vec<_> = self.overlay_quick(channel).iter().map(|q| q.emoji.clone()).collect();
        let quick = quick.into_iter().map(|emoji| Emoji { picture: self.overlay_emoji(&emoji), emoji }).collect();
        let people = match self.overlay.names.clone().filter(|_| self.overlay.unlocked) {
            Some(typed) => self.people_called(channel, &typed, MOST_NAMES),
            None => Vec::new(),
        };
        let people = people
            .into_iter()
            .map(|(name, tag, user)| Person { name, tag, user: user.map(|u| (u.id, self.overlay_image(avatar_url(&u), AVATAR_PX, true))) })
            .collect();
        let recent = self.overlay.recent_chats.iter().filter_map(|id| self.store.channels.get(id).map(|c| (*id, self.store.label(c)))).collect();
        let people_for = self.overlay.names.clone().unwrap_or_default();
        Chat { channel, guild, title, subtitle, placeholder, can_send, quick, people, people_for, messages: lines, newest, covered, recent }
    }

    /// The reactions on the overlay chat's message buttons: the same as in
    /// RustCord's window, none where you may not react.
    fn overlay_quick(&self, channel: Id) -> Arc<[crate::ui::emoji_frecency::QuickReaction]> {
        if self.can_add_reactions(channel) {
            self.quick_reactions(channel, crate::ui::emoji_frecency::QuickPlace::HoverBar)
        } else {
            Arc::new([])
        }
    }

    /// An emoji's picture for the overlay (a server's own one doesn't move there).
    fn overlay_emoji(&mut self, emoji: &ReactionEmoji) -> ImageKey {
        let url = match (emoji.id, emoji.name.as_deref()) {
            (Some(id), _) => crate::ui::emoji_img(id, false, 48),
            (None, name) => crate::emoji::twemoji_url(name.unwrap_or_default()),
        };
        self.overlay_image(url, EMOJI_PX, false)
    }
}

/// A picture for the overlay at `size` pixels, made round for an avatar
/// (premultiplied, as egui keeps colours).
fn picture(bytes: &[u8], size: u32, round: bool) -> Option<egui::ColorImage> {
    let img = crate::net_images::decode_limited(bytes).ok()?;
    let rgba = img.resize_exact(size, size, image::imageops::FilterType::Triangle).to_rgba8();
    let r = size as f32 / 2.0;
    let pixels = rgba
        .pixels()
        .enumerate()
        .map(|(i, p)| {
            let edge = if round {
                let (x, y) = ((i as u32 % size) as f32 + 0.5 - r, (i as u32 / size) as f32 + 0.5 - r);
                (r - (x * x + y * y).sqrt() + 0.5).clamp(0.0, 1.0)
            } else {
                1.0
            };
            let a = (f32::from(p[3]) * edge).round() as u8;
            egui::Color32::from_rgba_unmultiplied(p[0], p[1], p[2], a)
        })
        .collect();
    Some(egui::ColorImage { size: [size as usize; 2], pixels })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voice_call::OverlayLayout;

    #[test]
    fn shortcuts_need_a_modifier_unless_an_f_key() {
        assert_eq!(combo(0xc0, MOD_SHIFT), Some((0xc0, MOD_SHIFT)));
        assert_eq!(combo(0x78, 0), Some((0x78, 0)));
        // A letter or Space alone would be taken from every app.
        assert_eq!(combo(0x41, 0), None);
        assert_eq!(combo(0x20, 0), None);
        assert_eq!(shortcut_keys(0xc0, MOD_SHIFT), ["SHIFT", "`"]);
        assert_eq!(shortcut_keys(0x4f, MOD_CONTROL | MOD_ALT), ["CTRL", "ALT", "O"]);
        // Recorded from egui's keys (Linux and macOS).
        assert_eq!(virtual_key(egui::Key::Backtick), Some(0xc0));
        assert_eq!(virtual_key(egui::Key::O), Some(0x4f));
        assert_eq!(virtual_key(egui::Key::Num5), Some(0x35));
        assert_eq!(virtual_key(egui::Key::F11), Some(0x7a));
        assert_eq!(virtual_key(egui::Key::F), Some(0x46));
        assert_eq!(virtual_key(egui::Key::Copy), None);
    }

    #[test]
    fn the_old_voice_widget_switch_carries_over() {
        // 0.4.49's voice widget, turned off (or never turned on): the overlay stays off.
        let old: crate::voice_call::VoicePrefs = serde_json::from_str(r#"{"game_overlay": false}"#).unwrap();
        assert!(!old.game_overlay);
        // A new install: on, as in Discord (on Windows; new and off elsewhere).
        let new: crate::voice_call::VoicePrefs = serde_json::from_str("{}").unwrap();
        assert_eq!(new.game_overlay, cfg!(windows));
    }

    #[test]
    fn games_turned_off_stay_off() {
        let mut prefs = crate::voice_call::VoicePrefs::default();
        assert!(prefs.overlay_on_for("game.exe"));
        prefs.toggle_overlay_for("game.exe", "Game");
        assert!(!prefs.overlay_on_for("game.exe"));
        assert!(prefs.overlay_on_for("other.exe"));
        prefs.toggle_overlay_for("game.exe", "Game");
        assert!(prefs.overlay_on_for("game.exe"));
    }

    #[test]
    fn avatars_are_round_and_premultiplied() {
        let mut png = Vec::new();
        let img = image::RgbaImage::from_pixel(8, 8, image::Rgba([200, 100, 50, 255]));
        image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let p = picture(&png, 16, true).expect("a picture");
        assert_eq!(p.size, [16, 16]);
        // The corner is see-through, the middle solid.
        assert_eq!(p.pixels[0].a(), 0);
        assert_eq!(p.pixels[8 * 16 + 8].a(), 255);
        let square = picture(&png, 16, false).unwrap();
        assert_eq!(square.pixels[0].a(), 255);
    }

    /// A call, a chat and two notifications: every widget has something in it.
    fn full_model(now: Instant) -> Model {
        let member =
            |id: u64, name: &str, speaking: bool, muted: bool, streaming: bool, me: bool| Member { id: Id(id << 22), name: name.into(), avatar: None, speaking, muted, deafened: false, streaming, me };
        let voice = Voice {
            channel_name: "General".into(),
            guild_name: Some("RustCord Test Bench".into()),
            guild_icon: None,
            members: vec![member(1, "Acetaminophen", true, false, false, true), member(2, "Kovanth", false, true, true, false), member(3, "Scynder", false, false, false, false)],
            muted: false,
            mic_tip: "Mute",
            deafened: false,
            camera: false,
            live: false,
            can_go_live: true,
            status: "Voice Connected".into(),
            connected: true,
            stream_viewers: vec![],
            stream_watching: false,
        };
        let line = |id: u64, author: &str, text: &str, grouped: bool| Line { id: Id(id << 22), author: author.into(), time: "14:05".into(), text: text.into(), grouped, ..Default::default() };
        let emoji = |e: &str| Emoji { emoji: ReactionEmoji::unicode(e), picture: emoji_key(e) };
        let chat = Chat {
            channel: Id(9),
            guild: Some(Id(2)),
            title: "#general".into(),
            subtitle: Some("RustCord Test Bench".into()),
            placeholder: "Message #general".into(),
            can_send: true,
            quick: vec![emoji("😂"), emoji("👍"), emoji("❤️")],
            people: vec![],
            people_for: String::new(),
            messages: vec![
                line(1, "Kovanth", "anyone up for a round?", false),
                Line { reactions: vec![Reaction { with: emoji("👍"), count: 2, mine: true }, Reaction { with: emoji("🎮"), count: 1, mine: false }], ..line(2, "Kovanth", "lobby's open", true) },
                Line { answers: Some(("Kovanth".into(), "anyone up for a round?".into())), ..line(3, "Scynder", "give me five minutes, finishing a match", false) },
            ],
            newest: true,
            covered: false,
            recent: vec![],
        };
        let notices = vec![
            Notice { id: 1, kind: NoticeKind::Welcome, title: "Game Overlay".into(), body: String::new(), avatar: None, at: now },
            Notice {
                id: 2,
                kind: NoticeKind::Message { channel: Id(9) },
                title: "Kovanth (#general, RustCord Test Bench)".into(),
                body: "anyone up for a round? lobby's open, bring snacks".into(),
                avatar: None,
                at: now,
            },
        ];
        Model {
            keybind: shortcut_keys(0xc0, MOD_SHIFT),
            layout: OverlayLayout::default(),
            names: crate::voice_call::OverlayNames::Always,
            large_avatars: true,
            only_speaking: false,
            max_users: 8,
            clickable_regions: true,
            voice: Some(voice),
            chat: Some(chat),
            chat_wanted: true,
            chat_solid: 0.6,
            browse: None,
            notices,
            show_stream_viewers: true,
        }
    }

    #[test]
    fn emoji_in_names_and_messages_are_sent_along() {
        let mut model = full_model(Instant::now());
        assert!(emoji_in(&model).is_empty());
        model.voice.as_mut().unwrap().members[1].name = "🎮 Kovanth 👍🏽".into();
        let chat = model.chat.as_mut().unwrap();
        chat.messages[0].text = "gg 🎮 ❤️ 1 #".into();
        chat.title = "🇩🇪-général".into();
        assert_eq!(emoji_in(&model), ["🎮", "👍🏽", "❤️", "🇩🇪"]);
        // The overlay finds an emoji's picture under the key it was sent with.
        assert_eq!(emoji_key("🎮"), image_key(&crate::emoji::twemoji_url("🎮"), EMOJI_PX));
    }

    /// The overlay's chat with these events, one frame for each: what it asked for.
    fn chat_frames(ctx: &egui::Context, state: &mut ui::State, model: &Model, frames: Vec<Vec<egui::Event>>) -> Vec<Action> {
        let mut asked = Vec::new();
        for events in frames {
            let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 720.0))), events, ..Default::default() };
            let image = |_: ImageKey| None;
            let input = ui::Input { model, unlocked: true, image: &image, now: Instant::now(), refused: false, fullscreen: false };
            asked.extend(ui::run(ctx, raw, state, &input).1.actions);
        }
        asked
    }

    fn key(key: egui::Key) -> Vec<egui::Event> {
        let press = |pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: egui::Modifiers::NONE };
        vec![press(true), press(false)]
    }

    fn click(at: egui::Pos2) -> Vec<Vec<egui::Event>> {
        let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        vec![vec![egui::Event::PointerMoved(at)], vec![], vec![button(true)], vec![button(false)], vec![]]
    }

    #[test]
    fn a_message_is_reacted_to_and_answered_in_the_overlay() {
        let model = full_model(Instant::now());
        let (ctx, mut state) = (egui::Context::default(), ui::State::default());
        crate::style::install_fonts(&ctx);
        chat_frames(&ctx, &mut state, &model, vec![vec![]; 4]);
        let chat = ctx.memory(|m| m.area_rect(egui::Id::new(("overlay_widget", crate::voice_call::OverlayWidgetKind::Chat as u8)))).unwrap();
        // The pointer goes down the chat until it's on a message: that one has the buttons.
        let mut y = chat.top() + 60.0;
        while state.over.is_none() && y < chat.bottom() {
            chat_frames(&ctx, &mut state, &model, vec![vec![egui::Event::PointerMoved(egui::pos2(chat.center().x, y))], vec![]]);
            y += 6.0;
        }
        let (msg, bar) = state.over.expect("a message with its buttons");
        let asked = chat_frames(&ctx, &mut state, &model, click(bar.left_center() + egui::vec2(17.0, 0.0)));
        assert!(asked.iter().any(|a| matches!(a, Action::React { channel: Id(9), msg: m, emoji } if *m == msg && emoji.name.as_deref() == Some("😂"))));
        // The last button answers it: the next message sent goes to it.
        let (_, bar) = state.over.expect("still there, with the pointer on it");
        chat_frames(&ctx, &mut state, &model, click(bar.right_center() - egui::vec2(17.0, 0.0)));
        assert_eq!(state.answers.as_ref().map(|a| a.0), Some(msg));
        let asked = chat_frames(&ctx, &mut state, &model, vec![vec![egui::Event::Text("on my way".into())], key(egui::Key::Enter)]);
        assert!(asked.iter().any(|a| matches!(a, Action::Send { channel: Id(9), text, answers } if text == "on my way" && *answers == Some(msg))));
        assert!(state.answers.is_none() && state.draft.is_empty());
    }

    #[test]
    fn a_name_is_picked_from_the_list_in_the_overlay() {
        let mut model = full_model(Instant::now());
        let (ctx, mut state) = (egui::Context::default(), ui::State::default());
        crate::style::install_fonts(&ctx);
        chat_frames(&ctx, &mut state, &model, vec![vec![]; 3]);
        ctx.memory_mut(|m| m.request_focus(ui::chat_box(Id(9))));
        let asked = chat_frames(&ctx, &mut state, &model, vec![vec![], vec![egui::Event::Text("gg @ko".into())], vec![]]);
        assert!(asked.iter().any(|a| matches!(a, Action::Names(Some(typed)) if typed == "ko")));
        let chat = model.chat.as_mut().unwrap();
        chat.people = vec![Person { name: "Kovanth".into(), tag: "kovanth".into(), user: None }, Person { name: "Korro".into(), tag: "korro".into(), user: None }];
        chat.people_for = "ko".into();
        // Down, then Enter: the second one, and nothing is sent.
        let asked = chat_frames(&ctx, &mut state, &model, vec![vec![], key(egui::Key::ArrowDown), key(egui::Key::Enter), vec![]]);
        assert_eq!(state.draft, "gg @korro ");
        assert!(!asked.iter().any(|a| matches!(a, Action::Send { .. })));
        assert!(asked.iter().any(|a| matches!(a, Action::Names(None))), "the list goes");
        // The names of the letters before don't stand in for somebody else's.
        chat_frames(&ctx, &mut state, &model, vec![vec![egui::Event::Text("@kov".into())], vec![], key(egui::Key::Enter), vec![]]);
        assert_eq!(state.draft, "gg @korro @kovanth ");
        // Esc closes the list and nothing else; the next Enter sends.
        chat_frames(&ctx, &mut state, &model, vec![vec![egui::Event::Text("@ko".into())], vec![], key(egui::Key::Escape), vec![]]);
        let asked = chat_frames(&ctx, &mut state, &model, vec![key(egui::Key::Enter)]);
        assert!(asked.iter().any(|a| matches!(a, Action::Send { text, .. } if text == "gg @korro @kovanth @ko")));
    }

    /// Unlocked, a widget is dragged from anywhere on it that isn't a text box.
    #[test]
    fn widgets_are_dragged_from_anywhere_on_them() {
        use crate::voice_call::OverlayWidget;
        use egui::{pos2, vec2, Event, Modifiers, PointerButton, Pos2, Rect};
        let now = Instant::now();
        let model = full_model(now);
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 720.0));
        let mut stuck = Vec::new();
        for kind in crate::voice_call::OverlayWidgetKind::ALL {
            let place = |l: &OverlayLayout| -> OverlayWidget { *l.get(kind) };
            let mut spots = 0;
            // (One screen per spot: a drag moves the widget away.)
            let spot = |at: Option<Pos2>| -> (Option<Rect>, bool) {
                let ctx = egui::Context::default();
                crate::style::install_fonts(&ctx);
                ctx.style_mut(|s| s.interaction.selectable_labels = false);
                let mut state = ui::State::default();
                let mut moved = false;
                let run = |events: Vec<Event>, state: &mut ui::State| {
                    let raw = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
                    let image = |_: ImageKey| None;
                    let input = ui::Input { model: &model, unlocked: true, image: &image, now, refused: false, fullscreen: false };
                    let (_, out) = ui::run(&ctx, raw, state, &input);
                    out.actions.iter().any(|a| matches!(a, Action::Layout(l) if place(l) != place(&model.layout)))
                };
                for _ in 0..4 {
                    run(vec![], &mut state);
                }
                let rect = ctx.memory(|m| m.area_rect(egui::Id::new(("overlay_widget", kind as u8))));
                if let Some(p) = at {
                    let button = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
                    let to = p + vec2(if p.x > 640.0 { -90.0 } else { 90.0 }, 40.0);
                    run(vec![Event::PointerMoved(p)], &mut state);
                    run(vec![button(p, true)], &mut state);
                    run(vec![Event::PointerMoved(p + (to - p) * 0.5)], &mut state);
                    run(vec![Event::PointerMoved(to)], &mut state);
                    moved = run(vec![button(to, false)], &mut state);
                }
                (rect, moved)
            };
            let Some(rect) = spot(None).0 else { panic!("{kind:?} isn't on screen") };
            for y in 1..8 {
                for x in 1..8 {
                    let p = pos2(rect.left() + rect.width() * x as f32 / 8.0, rect.top() + rect.height() * y as f32 / 8.0);
                    spots += 1;
                    if !spot(Some(p)).1 {
                        stuck.push(format!("{kind:?} {x}/8 {y}/8"));
                    }
                }
            }
            println!("{kind:?} {rect:?}: {spots} spots, {} don't drag", stuck.iter().filter(|s| s.starts_with(&format!("{kind:?}"))).count());
        }
        assert!(stuck.is_empty(), "{stuck:?}");
    }

    /// The overlay's frames as pictures: RUSTCORD_OVERLAY_SHOTS=<folder>
    /// cargo test overlay_pictures -- --ignored writes PNGs of each state.
    #[test]
    #[ignore]
    fn overlay_pictures() {
        let Ok(dir) = std::env::var("RUSTCORD_OVERLAY_SHOTS") else { return };
        let dir = std::path::PathBuf::from(dir);
        let now = Instant::now();
        let model = full_model(now);
        let (w, h) = (1280usize, 720usize);
        // ("right": the voice widget dragged to the right edge, its rows lined up there.)
        // ("pinned", "clear": the chat kept in game, also with nothing behind
        // it; "browse", "none": picking a channel, and before that.)
        for (name, unlocked, panel) in [
            ("locked", false, false),
            ("unlocked", true, false),
            ("panel", true, true),
            ("typing", true, false),
            ("right", true, false),
            ("pinned", false, false),
            ("clear", false, false),
            ("browse", true, false),
            ("none", true, false),
            ("hover", true, false),
            ("names", true, false),
            ("covered", true, false),
        ] {
            let mut model = model.clone();
            match name {
                "right" => model.layout.voice.right = true,
                "pinned" => model.layout.chat.pinned = true,
                "clear" => {
                    model.layout.chat.pinned = true;
                    model.chat_solid = 0.0;
                }
                "browse" => {
                    let guild = |id: u64, name: &str| BrowseGuild { id: Id(id), name: name.into(), icon: None };
                    let channel = |id: u64, name: &str, unread| (Id(id), name.to_string(), unread);
                    let channels = vec![channel(9, "#general", false), channel(10, "#looking-for-group", true), channel(11, "#a-channel-with-quite-a-long-name-that-has-to-be-cut", false)];
                    model.browse = Some(Browse { at: Some(Id(2)), guilds: vec![guild(1, "Rust"), guild(2, "Test Bench"), guild(3, "Ökologie")], channels });
                }
                "none" => model.chat = None,
                "covered" => {
                    let chat = model.chat.as_mut().unwrap();
                    (chat.covered, chat.messages) = (true, Vec::new());
                }
                "names" => {
                    let chat = model.chat.as_mut().unwrap();
                    let person = |id: u64, name: &str, tag: &str| Person { name: name.into(), tag: tag.into(), user: (id > 0).then_some((Id(id << 22), 0)) };
                    chat.people = vec![person(2, "Kovanth", "kovanth"), person(3, "Ökologie mit einem sehr langen Namen, der hier nicht hineinpasst", "oeko"), person(0, "@everyone", "everyone")];
                }
                _ => {}
            }
            let ctx = egui::Context::default();
            crate::style::install_fonts(&ctx);
            ctx.tessellation_options_mut(|o| o.feathering_size_in_pixels = 1.0 - 1.0e-6);
            ctx.style_mut(|s| s.interaction.selectable_labels = false);
            let mut state = ui::State::default();
            state.panel = panel;
            if name == "names" {
                (state.draft, state.draft_channel, state.answers) = ("gg @".into(), Some(9), Some((Id(3 << 22), "Scynder".into())));
            }
            let mut textures = raster::Textures::default();
            let mut out = ui::Output::default();
            // Enough frames for areas to size themselves (on their first)
            // and fade in (egui counts 1/60 s a frame here).
            let mut full = None;
            for _ in 0..10 {
                let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w as f32, h as f32))), ..Default::default() };
                let image = |_: ImageKey| None;
                let typing = name == "typing";
                let mut raw = raw;
                if name == "hover" {
                    // (The second message, in the chat's place at the bottom right.)
                    let chat = ctx.memory(|m| m.area_rect(egui::Id::new(("overlay_widget", crate::voice_call::OverlayWidgetKind::Chat as u8))));
                    raw.events.extend(chat.map(|r| egui::Event::PointerMoved(r.center() + egui::vec2(0.0, 20.0))));
                }
                if typing || name == "names" {
                    let id = ui::chat_box(Id(9));
                    ctx.memory_mut(|m| m.request_focus(id));
                    let mut edit = egui::TextEdit::load_state(&ctx, id).unwrap_or_default();
                    let end = egui::text::CCursor::new(state.draft.chars().count());
                    edit.cursor.set_char_range(Some(egui::text_selection::CCursorRange::one(end)));
                    edit.store(&ctx, id);
                }
                let input = ui::Input { model: &model, unlocked, image: &image, now, refused: false, fullscreen: typing };
                let (f, drawn) = ui::run(&ctx, raw, &mut state, &input);
                out = drawn;
                textures.set(&f.textures_delta);
                full = Some(f);
            }
            let full = full.unwrap();
            let prims = ctx.tessellate(full.shapes, full.pixels_per_point);
            let mut bgra = vec![0u8; w * h * 4];
            raster::draw(&prims, &textures, 1.0, &mut raster::Target { bgra: &mut bgra, width: w, height: h, origin: [0, 0], part: None });
            // Over a grey "game" so see-through parts show.
            let rgb: Vec<u8> = bgra
                .chunks_exact(4)
                .flat_map(|p| {
                    let a = u32::from(p[3]);
                    let bg = 90u32;
                    [p[2], p[1], p[0]].map(|c| (u32::from(c) + bg * (255 - a) / 255).min(255) as u8)
                })
                .collect();
            image::RgbImage::from_raw(w as u32, h as u32, rgb).unwrap().save(dir.join(format!("overlay-{name}.png"))).unwrap();
            if !unlocked {
                assert!(!out.islands.is_empty(), "pinned widgets show in game");
            }
        }
    }
}
