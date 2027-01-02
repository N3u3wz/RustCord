//! Keyboard shortcuts: RustCord's list of them (User Settings → Keybinds and
//! Discord's "Keyboard Combos" dialog, Ctrl + / or ⌘ / on macOS) and the
//! app-wide keys themselves. Ctrl on Windows and Linux is ⌘ on macOS.

use crate::app::{RustCord, Screen, FAVORITES};
use crate::style::{bold_font, overlay, Theme};
use discord::model::{channel_kind, Id};
use eframe::egui::{
    self, load::Bytes, pos2, vec2, Align2, Color32, CursorIcon, FontId, ImageSource, Key, Modifiers, Order, Rect, Rounding, Sense, Stroke, Ui,
};
use std::collections::HashSet;
use std::time::{Duration, Instant};

pub const MAC: bool = cfg!(target_os = "macos");

/// One key of a combination.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyToken {
    /// Ctrl, or ⌘ on macOS (Discord's "mod").
    Mod,
    Alt,
    Shift,
    Enter,
    Esc,
    Tab,
    Up,
    Down,
    Left,
    Right,
    Text(&'static str),
}
use KeyToken as K;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Platforms {
    All,
    Mac,
    NotMac,
}

impl Platforms {
    const fn matches(self, mac: bool) -> bool {
        match self {
            Self::All => true,
            Self::Mac => mac,
            Self::NotMac => !mac,
        }
    }
}

pub struct Shortcut {
    pub label: &'static str,
    /// Each combination on its own line (back, then forward).
    pub combos: &'static [&'static [KeyToken]],
    on: Platforms,
    /// The editable keybinds (`keybinds.rs`) this shortcut controls, when
    /// it has any: its combinations then come from the current bindings
    /// instead of `combos`, which stays the built-in display.
    pub binds: &'static [&'static str],
}

const fn all(label: &'static str, combos: &'static [&'static [KeyToken]]) -> Shortcut {
    Shortcut { label, combos, on: Platforms::All, binds: &[] }
}

const fn mac(label: &'static str, combos: &'static [&'static [KeyToken]]) -> Shortcut {
    Shortcut { label, combos, on: Platforms::Mac, binds: &[] }
}

const fn not_mac(label: &'static str, combos: &'static [&'static [KeyToken]]) -> Shortcut {
    Shortcut { label, combos, on: Platforms::NotMac, binds: &[] }
}

/// A shortcut with editable keybinds behind it.
const fn edit(mut s: Shortcut, binds: &'static [&'static str]) -> Shortcut {
    s.binds = binds;
    s
}

/// What RustCord answers to, in Discord's groups and, where Discord has the
/// same shortcut, with its wording.
const GROUPS: &[(&str, &[Shortcut])] = &[
    // Discord's: the keys of a message focused with the keyboard (Tab in
    // the message box, then ↑).
    (
        "Messages",
        &[
            all("Edit Message", &[&[K::Text("E")]]),
            all("Delete Message", &[&[K::Text("BACKSPACE")]]),
            all("Pin Message", &[&[K::Text("P")]]),
            all("Add Reaction", &[&[K::Text("+")]]),
            all("Reply", &[&[K::Text("R")]]),
            all("Forward Message", &[&[K::Text("F")]]),
            all("Speak Message", &[&[K::Text("S")]]),
            all("Copy Text", &[&[K::Mod, K::Text("C")]]),
            all("Mark Unread", &[&[K::Alt, K::Enter], &[K::Alt, K::Text("CLICK")]]),
            all("Focus text area", &[&[K::Esc]]),
        ],
    ),
    (
        "Navigation",
        &[
            edit(not_mac("Navigate between servers", &[&[K::Mod, K::Alt, K::Up], &[K::Mod, K::Alt, K::Down]]), &["server_up", "server_down"]),
            all("Navigate between servers", &[&[K::Mod, K::Text("1–9")]]),
            edit(not_mac("Navigate between channels", &[&[K::Alt, K::Up], &[K::Alt, K::Down]]), &["channel_up", "channel_down"]),
            edit(not_mac("Navigate forward and backward in page history", &[&[K::Alt, K::Left], &[K::Alt, K::Right]]), &["back", "forward"]),
            edit(mac("Navigate forward and backward in page history", &[&[K::Mod, K::Text("[")], &[K::Mod, K::Text("]")]]), &["back", "forward"]),
            edit(not_mac("Navigate between unread channels", &[&[K::Alt, K::Shift, K::Up], &[K::Alt, K::Shift, K::Down]]), &["unread_up", "unread_down"]),
            edit(
                not_mac("Navigate between unread channels with mentions", &[&[K::Mod, K::Shift, K::Alt, K::Up], &[K::Mod, K::Shift, K::Alt, K::Down]]),
                &["mention_up", "mention_down"],
            ),
            edit(all("Navigate to current call", &[&[K::Mod, K::Shift, K::Alt, K::Text("V")]]), &["current_call"]),
            edit(all("Toggle between last server and DMs", &[&[K::Mod, K::Alt, K::Right]]), &["last_server"]),
            edit(all("Toggle QuickSwitcher", &[&[K::Mod, K::Text("K")]]), &["quick_switcher"]),
            edit(all("Run a command", &[&[K::Mod, K::Shift, K::Text("P")]]), &["commands"]),
            edit(all("Create or join a server", &[&[K::Mod, K::Shift, K::Text("N")]]), &["create_server"]),
        ],
    ),
    (
        "Voice and Video",
        &[
            edit(all("Toggle mute", &[&[K::Mod, K::Shift, K::Text("M")]]), &["mute"]),
            edit(all("Toggle deafen", &[&[K::Mod, K::Shift, K::Text("D")]]), &["deafen"]),
            edit(all("Answer incoming call", &[&[K::Mod, K::Enter]]), &["answer_call"]),
            all("Decline incoming call", &[&[K::Esc]]),
            edit(all("Toggle soundboard", &[&[K::Mod, K::Shift, K::Text("B")]]), &["soundboard"]),
        ],
    ),
    (
        "Chat",
        &[
            all("Send message", &[&[K::Enter]]),
            all("New line", &[&[K::Shift, K::Enter]]),
            all("Mark channel as read or cancel a reply", &[&[K::Esc]]),
            edit(all("Mark server read", &[&[K::Shift, K::Esc]]), &["mark_server_read"]),
            edit(all("Toggle pins popout", &[&[K::Mod, K::Text("P")]]), &["pins"]),
            all("Toggle inbox popout", &[&[K::Mod, K::Text("I")]]),
            all("Mark top inbox channel read", &[&[K::Mod, K::Shift, K::Text("E")]]),
            edit(all("Toggle channel member list or voice text chat", &[&[K::Mod, K::Text("U")]]), &["members"]),
            edit(all("Toggle emoji picker", &[&[K::Mod, K::Text("E")]]), &["emoji"]),
            edit(all("Toggle GIF picker", &[&[K::Mod, K::Text("G")]]), &["gifs"]),
            edit(all("Toggle sticker picker", &[&[K::Mod, K::Text("S")]]), &["stickers"]),
            edit(all("Scroll chat up or down", &[&[K::Text("PAGE UP")], &[K::Text("PAGE DOWN")]]), &["page_up", "page_down"]),
            edit(all("Jump to oldest unread message", &[&[K::Shift, K::Text("PAGE UP")]]), &["oldest_unread"]),
            edit(all("Upload a file", &[&[K::Mod, K::Shift, K::Text("U")]]), &["upload"]),
            edit(all("Copy channel link", &[&[K::Mod, K::Shift, K::Text("L")]]), &["copy_channel_link"]),
            all("Pick from a mention, emoji or command list", &[&[K::Tab]]),
            all("Move in a mention, emoji or command list", &[&[K::Up], &[K::Down]]),
            all("Edit your last message (empty box)", &[&[K::Up]]),
            all("Save an edit", &[&[K::Enter]]),
            all("Cancel an edit", &[&[K::Esc]]),
            all("Select messages (MessageSelect plugin)", &[&[K::Mod, K::Shift, K::Text("CLICK")]]),
            all("Copy the selected messages", &[&[K::Mod, K::Text("C")]]),
        ],
    ),
    (
        "Miscellaneous",
        &[
            edit(all("Get help", &[&[K::Mod, K::Shift, K::Text("H")], &[K::Text("F1")]]), &["help"]),
            edit(all("Search", &[&[K::Mod, K::Text("F")]]), &["search"]),
            edit(all("Open User Settings", &[&[K::Mod, K::Text(",")]]), &["settings"]),
            edit(all("Zoom in or out", &[&[K::Mod, K::Text("+")], &[K::Mod, K::Text("-")]]), &["zoom_in", "zoom_out"]),
            edit(all("Reset zoom", &[&[K::Mod, K::Text("0")]]), &["zoom_reset"]),
            edit(all("Reload RustCord", &[&[K::Mod, K::Text("R")]]), &["reload"]),
            all("Close a window or menu", &[&[K::Esc]]),
            edit(mac("Close the window", &[&[K::Mod, K::Text("W")]]), &["close_window"]),
        ],
    ),
];

/// The line under a group's heading: Discord's for its message keys.
pub fn group_note(name: &str) -> Option<&'static str> {
    (name == "Messages").then_some("These shortcuts work when focused on a message.")
}

/// The groups as this platform has them.
pub fn groups(mac: bool) -> impl Iterator<Item = (&'static str, Vec<&'static Shortcut>)> {
    GROUPS
        .iter()
        .map(move |(name, list)| {
            let shown = list.iter().filter(|s| match s.on {
                Platforms::All => true,
                Platforms::Mac => mac,
                Platforms::NotMac => !mac,
            });
            (*name, shown.collect::<Vec<_>>())
        })
        .filter(|(_, list)| !list.is_empty())
}

/// A key's text, as Discord's key combos write it (upper case; macOS gets its
/// symbols).
pub fn key_text(k: KeyToken, mac: bool) -> &'static str {
    match (k, mac) {
        (K::Mod, false) => "CTRL",
        (K::Mod, true) => "⌘",
        (K::Alt, false) => "ALT",
        (K::Alt, true) => "⌥",
        (K::Shift, false) => "SHIFT",
        (K::Shift, true) => "⇧",
        (K::Enter, false) => "ENTER",
        (K::Enter, true) => "⏎",
        (K::Esc, _) => "ESC",
        (K::Tab, _) => "TAB",
        (K::Up, false) => "↑",
        (K::Up, true) => "▲",
        (K::Down, false) => "↓",
        (K::Down, true) => "▼",
        (K::Left, false) => "←",
        (K::Left, true) => "◀",
        (K::Right, false) => "→",
        (K::Right, true) => "▶",
        (K::Text(s), _) => s,
    }
}

/// A combination written inline: "Ctrl+/" (macOS: "⌘/").
pub fn hint(combo: &[KeyToken], mac: bool) -> String {
    let word = |k: KeyToken| match (k, mac) {
        (K::Mod, false) => "Ctrl",
        (K::Alt, false) => "Alt",
        (K::Shift, false) => "Shift",
        (K::Enter, false) => "Enter",
        (K::Esc, _) => "Esc",
        (K::Tab, _) => "Tab",
        _ => key_text(k, mac),
    };
    combo.iter().map(|&k| word(k)).collect::<Vec<_>>().join(if mac { "" } else { "+" })
}

/// The combination that opens and closes the Keyboard Combos dialog.
pub const COMBOS_TOGGLE: &[KeyToken] = &[K::Mod, K::Text("/")];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Reload,
    QuickSwitcher,
    /// Ctrl + Shift + P: the command palette (`palette.rs`).
    Commands,
    Settings,
    Combos,
    Search,
    SearchAll,
    Back,
    Forward,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    Mute,
    Deafen,
    CloseWindow,
    /// Discord's Ctrl + Alt + ↑ / ↓: the server above / below (`true`: below).
    Server(bool),
    ServerAt(usize),
    /// Alt + ↑ / ↓: the channel above / below.
    Channel(bool),
    /// Alt + Shift + ↑ / ↓: the next unread channel up / down.
    Unread(bool),
    /// Ctrl + Shift + Alt + ↑ / ↓: the next channel that mentions you.
    Mention(bool),
    /// Page Up / Page Down: the chat a page up / down (`true`: down).
    Page(bool),
    /// Shift + Esc: the open server read.
    MarkServerRead,
    /// Ctrl + P: the pins popout.
    Pins,
    /// Ctrl + U: the member list (a DM's profile panel).
    Members,
    /// Ctrl + E / G / S: the expression picker on that tab.
    Expression(crate::features::ExpressionTab),
    /// Shift + Page Up: the oldest message you haven't read.
    OldestUnread,
    /// Ctrl + Shift + U: the file dialog for an upload.
    Upload,
    /// Ctrl + Shift + L: the channel's link on the clipboard.
    CopyChannelLink,
    /// Ctrl + Shift + N: Discord's Create a Server dialog.
    CreateServer,
    /// Ctrl + Shift + B: the soundboard (in a call).
    Soundboard,
    /// Ctrl + Enter: the ringing call answered.
    AnswerCall,
    /// Ctrl + Shift + Alt + V: the call you're in.
    CurrentCall,
    /// Ctrl + Alt + →: the last server you were in, or Home from a server.
    LastServer,
    /// Ctrl + Shift + H or F1: Discord's help center.
    Help,
}

impl Action {
    /// Zoom and closing the window also work before you're signed in.
    const fn signed_in_only(self) -> bool {
        !matches!(self, Self::ZoomIn | Self::ZoomOut | Self::ZoomReset | Self::CloseWindow)
    }

    /// Holding the keys repeats it.
    const fn repeats(self) -> bool {
        matches!(self, Self::ZoomIn | Self::ZoomOut | Self::Page(_))
    }

    /// Only for the chat on screen: with a dialog, menu or list up, the key
    /// is left to it.
    const fn chat_only(self) -> bool {
        matches!(
            self,
            Self::Page(_) | Self::MarkServerRead | Self::Pins | Self::Members | Self::Expression(_) | Self::OldestUnread | Self::Upload | Self::CopyChannelLink
        )
    }
}

/// A built-in combination of a shortcut, as [`SPECS`] lists it.
#[derive(Clone, Copy)]
struct Def {
    key: Key,
    modifier: bool,
    alt: bool,
    /// `None`: Shift doesn't matter (Ctrl + / and Ctrl + ? are one key on
    /// most keyboards).
    shift: Option<bool>,
    on: Platforms,
}

impl Def {
    const fn modified(key: Key, alt: bool, shift: bool) -> Self {
        Self { key, modifier: true, alt, shift: Some(shift), on: Platforms::All }
    }

    const fn alt(key: Key, shift: bool) -> Self {
        Self { key, modifier: false, alt: true, shift: Some(shift), on: Platforms::All }
    }

    const fn plain(key: Key, shift: bool) -> Self {
        Self { key, modifier: false, alt: false, shift: Some(shift), on: Platforms::All }
    }

    const fn any_shift(mut self) -> Self {
        self.shift = None;
        self
    }

    const fn on(mut self, on: Platforms) -> Self {
        self.on = on;
        self
    }

    fn matches(&self, key: Key, m: Modifiers) -> bool {
        self.key == key && self.modifier == m.command && self.alt == m.alt && self.shift.is_none_or(|s| s == m.shift)
    }

    fn binding(&self) -> crate::keybinds::Binding {
        crate::keybinds::Binding { key: self.key.name().to_string(), modifier: self.modifier, alt: self.alt, shift: self.shift.unwrap_or(false) }
    }
}

/// One of RustCord's own shortcuts: its id (as saved in `prefs.json`), what
/// it does, and its built-in combinations on each platform.
struct KeybindSpec {
    id: &'static str,
    action: Action,
    defaults: &'static [Def],
}

const SPECS: &[KeybindSpec] = &[
    KeybindSpec { id: "reload", action: Action::Reload, defaults: &[Def::modified(Key::R, false, false).any_shift()] },
    KeybindSpec { id: "quick_switcher", action: Action::QuickSwitcher, defaults: &[Def::modified(Key::K, false, false)] },
    KeybindSpec { id: "commands", action: Action::Commands, defaults: &[Def::modified(Key::P, false, true)] },
    KeybindSpec { id: "settings", action: Action::Settings, defaults: &[Def::modified(Key::Comma, false, false)] },
    KeybindSpec {
        id: "combos",
        action: Action::Combos,
        defaults: &[Def::modified(Key::Slash, false, false).any_shift(), Def::modified(Key::Questionmark, false, false).any_shift()],
    },
    KeybindSpec { id: "search", action: Action::Search, defaults: &[Def::modified(Key::F, false, false), Def::modified(Key::F, false, true)] },
    KeybindSpec {
        id: "back",
        action: Action::Back,
        defaults: &[Def::alt(Key::ArrowLeft, false).on(Platforms::NotMac), Def::modified(Key::OpenBracket, false, false).on(Platforms::Mac)],
    },
    KeybindSpec {
        id: "forward",
        action: Action::Forward,
        defaults: &[Def::alt(Key::ArrowRight, false).on(Platforms::NotMac), Def::modified(Key::CloseBracket, false, false).on(Platforms::Mac)],
    },
    KeybindSpec {
        id: "zoom_in",
        action: Action::ZoomIn,
        defaults: &[Def::modified(Key::Plus, false, false).any_shift(), Def::modified(Key::Equals, false, false).any_shift()],
    },
    KeybindSpec { id: "zoom_out", action: Action::ZoomOut, defaults: &[Def::modified(Key::Minus, false, false).any_shift()] },
    KeybindSpec { id: "zoom_reset", action: Action::ZoomReset, defaults: &[Def::modified(Key::Num0, false, false).any_shift()] },
    KeybindSpec { id: "mute", action: Action::Mute, defaults: &[Def::modified(Key::M, false, true)] },
    KeybindSpec { id: "deafen", action: Action::Deafen, defaults: &[Def::modified(Key::D, false, true)] },
    KeybindSpec { id: "close_window", action: Action::CloseWindow, defaults: &[Def::modified(Key::W, false, false).on(Platforms::Mac)] },
    KeybindSpec { id: "server_up", action: Action::Server(false), defaults: &[Def::modified(Key::ArrowUp, true, false).on(Platforms::NotMac)] },
    KeybindSpec { id: "server_down", action: Action::Server(true), defaults: &[Def::modified(Key::ArrowDown, true, false).on(Platforms::NotMac)] },
    KeybindSpec { id: "channel_up", action: Action::Channel(false), defaults: &[Def::alt(Key::ArrowUp, false).on(Platforms::NotMac)] },
    KeybindSpec { id: "channel_down", action: Action::Channel(true), defaults: &[Def::alt(Key::ArrowDown, false).on(Platforms::NotMac)] },
    KeybindSpec { id: "unread_up", action: Action::Unread(false), defaults: &[Def::alt(Key::ArrowUp, true).on(Platforms::NotMac)] },
    KeybindSpec { id: "unread_down", action: Action::Unread(true), defaults: &[Def::alt(Key::ArrowDown, true).on(Platforms::NotMac)] },
    KeybindSpec { id: "mention_up", action: Action::Mention(false), defaults: &[Def::modified(Key::ArrowUp, true, true).on(Platforms::NotMac)] },
    KeybindSpec { id: "mention_down", action: Action::Mention(true), defaults: &[Def::modified(Key::ArrowDown, true, true).on(Platforms::NotMac)] },
    KeybindSpec { id: "current_call", action: Action::CurrentCall, defaults: &[Def::modified(Key::V, true, true)] },
    KeybindSpec { id: "last_server", action: Action::LastServer, defaults: &[Def::modified(Key::ArrowRight, true, false)] },
    KeybindSpec { id: "create_server", action: Action::CreateServer, defaults: &[Def::modified(Key::N, false, true)] },
    KeybindSpec { id: "answer_call", action: Action::AnswerCall, defaults: &[Def::modified(Key::Enter, false, false)] },
    KeybindSpec { id: "soundboard", action: Action::Soundboard, defaults: &[Def::modified(Key::B, false, true)] },
    KeybindSpec { id: "mark_server_read", action: Action::MarkServerRead, defaults: &[Def::plain(Key::Escape, true)] },
    KeybindSpec { id: "pins", action: Action::Pins, defaults: &[Def::modified(Key::P, false, false)] },
    KeybindSpec { id: "members", action: Action::Members, defaults: &[Def::modified(Key::U, false, false)] },
    KeybindSpec { id: "emoji", action: Action::Expression(crate::features::ExpressionTab::Emoji), defaults: &[Def::modified(Key::E, false, false)] },
    KeybindSpec { id: "gifs", action: Action::Expression(crate::features::ExpressionTab::Gifs), defaults: &[Def::modified(Key::G, false, false)] },
    KeybindSpec { id: "stickers", action: Action::Expression(crate::features::ExpressionTab::Stickers), defaults: &[Def::modified(Key::S, false, false)] },
    KeybindSpec { id: "page_up", action: Action::Page(false), defaults: &[Def::plain(Key::PageUp, false)] },
    KeybindSpec { id: "page_down", action: Action::Page(true), defaults: &[Def::plain(Key::PageDown, false)] },
    KeybindSpec { id: "oldest_unread", action: Action::OldestUnread, defaults: &[Def::plain(Key::PageUp, true)] },
    KeybindSpec { id: "upload", action: Action::Upload, defaults: &[Def::modified(Key::U, false, true)] },
    KeybindSpec { id: "copy_channel_link", action: Action::CopyChannelLink, defaults: &[Def::modified(Key::L, false, true)] },
    KeybindSpec { id: "help", action: Action::Help, defaults: &[Def::modified(Key::H, false, true), Def::plain(Key::F1, false)] },
];

fn spec(id: &str) -> Option<&'static KeybindSpec> {
    SPECS.iter().find(|s| s.id == id)
}

/// The combinations a shortcut has now: the recorded one when it was
/// changed, none when it was switched off, else its built-in ones.
pub(crate) fn current_bindings(id: &str, mac: bool, overrides: &crate::keybinds::KeybindOverrides) -> Vec<crate::keybinds::Binding> {
    if let Some(binding) = overrides.get(id) {
        return binding.iter().cloned().collect();
    }
    spec(id).map(|s| s.defaults.iter().filter(|d| d.on.matches(mac)).map(Def::binding).collect()).unwrap_or_default()
}

/// Whether shortcut `s` answers to `b` now.
fn answers(s: &KeybindSpec, mac: bool, overrides: &crate::keybinds::KeybindOverrides, b: &crate::keybinds::Binding) -> bool {
    match overrides.get(s.id) {
        Some(own) => own.as_ref() == Some(b),
        // (With "Shift doesn't matter" counted: Ctrl + Shift + R reloads too.)
        None => s.defaults.iter().any(|d| {
            d.on.matches(mac) && d.key.name() == b.key && d.modifier == b.modifier && d.alt == b.alt && d.shift.is_none_or(|shift| shift == b.shift)
        }),
    }
}

/// Whether `candidate` is taken: another shortcut's combination, one of the
/// inbox's (which can't be changed), a text box's own, or on Windows one of
/// the Custom Keybinds, which work in any app.
pub(crate) fn conflicts(overrides: &crate::keybinds::KeybindOverrides, mac: bool, id: &str, candidate: &crate::keybinds::Binding) -> bool {
    let inbox = candidate.modifier && !candidate.alt && candidate.key() == Some(if candidate.shift { Key::E } else { Key::I });
    let numbered = candidate.modifier && !candidate.alt && !candidate.shift && candidate.key().is_some_and(|k| numbered_server(k).is_some());
    inbox || numbered
        || candidate.edits_text(mac)
        || candidate.virtual_key().is_some_and(|(vk, mods)| crate::hotkey::is_toggle(vk, mods))
        || SPECS.iter().any(|s| s.id != id && answers(s, mac, overrides, candidate))
}

/// Gives shortcuts their built-in combinations back. One recorded for
/// another shortcut meanwhile leaves that one, which goes back to its own.
pub(crate) fn reset(overrides: &mut crate::keybinds::KeybindOverrides, mac: bool, ids: &[&str]) {
    let mut back: Vec<String> = ids.iter().map(|id| id.to_string()).collect();
    while let Some(id) = back.pop() {
        overrides.remove(&id);
        let Some(s) = spec(&id) else { continue };
        let taken = overrides.iter().filter(|(_, b)| b.as_ref().is_some_and(|b| answers(s, mac, &Default::default(), b)));
        back.extend(taken.map(|(other, _)| other.clone()));
    }
}

/// A recorded binding's keys, as the shortcut list draws them.
pub(crate) fn binding_tokens(b: &crate::keybinds::Binding) -> Vec<KeyToken> {
    let mut keys = Vec::new();
    if b.modifier {
        keys.push(K::Mod);
    }
    if b.alt {
        keys.push(K::Alt);
    }
    if b.shift {
        keys.push(K::Shift);
    }
    if let Some(k) = b.key() {
        keys.push(key_token(k));
    }
    keys
}

fn key_token(key: Key) -> KeyToken {
    match key {
        Key::Enter => K::Enter,
        Key::Escape => K::Esc,
        Key::Tab => K::Tab,
        Key::ArrowUp => K::Up,
        Key::ArrowDown => K::Down,
        Key::ArrowLeft => K::Left,
        Key::ArrowRight => K::Right,
        Key::Backspace => K::Text("BACKSPACE"),
        Key::Space => K::Text("SPACE"),
        Key::PageUp => K::Text("PAGE UP"),
        Key::PageDown => K::Text("PAGE DOWN"),
        Key::Home => K::Text("HOME"),
        Key::End => K::Text("END"),
        Key::Insert => K::Text("INSERT"),
        Key::Delete => K::Text("DELETE"),
        other => K::Text(other.symbol_or_name()),
    }
}

/// A shortcut's combinations as shown now: its current bindings for
/// editable shortcuts, its built-in display otherwise.
pub(crate) fn shortcut_combos(s: &Shortcut, mac: bool, overrides: &crate::keybinds::KeybindOverrides) -> Vec<Vec<KeyToken>> {
    if s.binds.is_empty() {
        return s.combos.iter().map(|c| c.to_vec()).collect();
    }
    s.binds.iter().flat_map(|id| current_bindings(id, mac, overrides).iter().map(binding_tokens).collect::<Vec<_>>()).collect()
}

/// The shortcuts the command palette lists: name, action and keys. Those with
/// one action each, but for what the palette can't do or does itself.
pub(super) fn commands(overrides: &crate::keybinds::KeybindOverrides) -> impl Iterator<Item = (&'static str, Action, String)> + '_ {
    groups(MAC).flat_map(|(_, list)| list).filter_map(move |s| {
        let [id] = s.binds else { return None };
        let act = spec(id)?.action;
        let keys = shortcut_combos(s, MAC, overrides).iter().map(|c| hint(c, MAC)).collect::<Vec<_>>().join(", ");
        (!matches!(act, Action::Commands | Action::AnswerCall | Action::CloseWindow | Action::Settings)).then_some((s.label, act, keys))
    })
}

/// A mouse side button goes back / forward through history, unless a keybind
/// owns that button.
fn mouse_history_action(button: egui::PointerButton, bound: impl FnOnce(u32) -> bool) -> Option<Action> {
    let (vk, act) = match button {
        egui::PointerButton::Extra1 => (crate::hotkey::MOUSE_BACK, Action::Back),
        egui::PointerButton::Extra2 => (crate::hotkey::MOUSE_FORWARD, Action::Forward),
        _ => return None,
    };
    (!bound(vk)).then_some(act)
}

/// The app-wide action for a key press, with the recorded shortcuts first:
/// a changed shortcut replaces its built-in one, and one switched off has
/// none. Never with Alt held unless the shortcut says so, so AltGr letters
/// still type and the text box keeps Ctrl's text-editing keys on macOS.
pub(crate) fn action_with(key: Key, m: Modifiers, mac: bool, overrides: &crate::keybinds::KeybindOverrides) -> Option<Action> {
    for s in SPECS {
        if let Some(Some(b)) = overrides.get(s.id) {
            if b.matches(key, m) {
                return Some(s.action);
            }
        }
    }
    SPECS
        .iter()
        .filter(|s| !overrides.contains_key(s.id))
        .find(|s| s.defaults.iter().any(|d| d.on.matches(mac) && d.matches(key, m)))
        .map(|s| if s.action == Action::Search && m.shift { Action::SearchAll } else { s.action })
        .or_else(|| {
            if !m.command || m.alt || m.shift {
                return None;
            }
            numbered_server(key).map(Action::ServerAt)
        })
}

/// The app-wide action for a key press with the built-in shortcuts.
#[cfg(test)]
pub(crate) fn action(key: Key, m: Modifiers, mac: bool) -> Option<Action> {
    action_with(key, m, mac, &crate::keybinds::KeybindOverrides::new())
}

/// The next of Discord's zoom levels up or down from `current` (the sign of
/// `delta`), within Settings → Appearance's 50–200%.
pub fn zoom_step(current: f32, delta: f32) -> f32 {
    // Discord's zoom levels (its Zoom Level slider's marks), not 10 % steps.
    const LEVELS: [f32; 11] = [0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0];
    if delta > 0.0 {
        LEVELS.into_iter().find(|z| *z > current + 0.001).unwrap_or(2.0)
    } else {
        LEVELS.into_iter().rev().find(|z| *z < current - 0.001).unwrap_or(0.5)
    }
}

/// A keyboard zoom goes to prefs.json once the keys have rested this long
/// (held keys repeat).
const ZOOM_SAVE_DELAY: Duration = Duration::from_millis(500);

const COMBOS_DIM: &str = "keyboard_combos_dim";

/// Whether a dialog other than Keyboard Combos is up. Every RustCord dialog
/// dims the whole window with a layer of its own, so its covering layer
/// (as of the last frame) is enough: no list of dialogs to keep up to date.
/// The server and channel settings, which leave the title bar free, count too.
pub(super) fn other_dialog_up(ctx: &egui::Context) -> bool {
    let screen = ctx.screen_rect().shrink(1.0);
    let combos_dim = egui::Id::new(COMBOS_DIM);
    let settings = egui::Id::new(super::server_settings::LAYER);
    ctx.memory(|m| {
        m.layer_ids().any(|l| {
            matches!(l.order, Order::Foreground | Order::Tooltip)
                && l.id != combos_dim
                && m.areas().visible_last_frame(&l)
                && (l.id == settings || m.area_rect(l.id).is_some_and(|r| r.contains_rect(screen)))
        })
    })
}

/// Whether a menu, popout or dialog is up (as of the last frame, so also one
/// that Escape has just closed).
pub(super) fn popout_up(ctx: &egui::Context) -> bool {
    let menu = |m: &egui::Memory| m.any_popup_open() || m.layer_ids().any(|l| l.order == Order::Foreground && m.areas().visible_last_frame(&l));
    ctx.memory(menu) || other_dialog_up(ctx)
}

/// The dance arrows' keys, left to right.
const ARROW_KEYS: [Key; 4] = [Key::ArrowLeft, Key::ArrowDown, Key::ArrowUp, Key::ArrowRight];

impl RustCord {
    /// The channels the navigation keys step through in a place (a server,
    /// the Favourites server, or Home's DMs), top to bottom as its list shows
    /// them: text channels and joined threads, a folded category's only while
    /// unread or open, and no threads a channel has folded away. The open
    /// channel counts whatever its kind.
    pub(crate) fn nav_channels(&self, place: Option<Id>) -> Vec<Id> {
        use crate::store::ChannelRow;
        let open = |id: Id| Some(id) == self.current_channel;
        let text = |id: Id| open(id) || self.store.channels.get(&id).is_some_and(|c| channel_kind::is_text(c.kind));
        let shown = |id: Id, category: Option<Id>| {
            !category.is_some_and(|p| self.collapsed.contains(&p)) || open(id) || self.store.is_unread(id) || self.store.mentions(id) > 0
        };
        let mut folded = false;
        match place {
            None => self.dms_shown(),
            Some(FAVORITES) => self.store.favorite_channels().into_iter().filter(|f| !f.category && text(f.id)).map(|f| f.id).collect(),
            Some(g) => self
                .store
                .channel_rows(g)
                .into_iter()
                .filter_map(|r| match r {
                    ChannelRow::Channel { id, parent, .. } => {
                        folded = self.threads_hidden.contains(&id);
                        (text(id) && self.store.can_open_unasked(id) && shown(id, parent)).then_some(id)
                    }
                    ChannelRow::Thread { id, category, .. } => (shown(id, category) && (!folded || open(id) || self.store.mentions(id) > 0)).then_some(id),
                    _ => None,
                })
                .collect(),
        }
    }

    /// Whether Home's Friends page is what's open.
    fn on_friends(&self) -> bool {
        self.current_guild.is_none() && self.current_channel.is_none() && !self.requests_open && self.store_page.is_none()
    }

    /// Opens a channel of `place` for the navigation keys, or Home's Friends
    /// page (`None`).
    fn nav_to(&mut self, place: Option<Id>, channel: Option<Id>) {
        self.guild_pages.open = None;
        self.current_guild = place;
        self.select_channel(channel);
        if channel.is_none() {
            self.friends_open = true;
            self.requests_open = false;
            self.store_page = None;
            // Home (and the next start) comes back to Friends, as in Discord.
            self.last_channel.remove(&None);
        }
    }

    /// Discord's Alt + ↑ / ↓: the channel above or below the open one, round
    /// the list (Home's starts with Friends, then your DMs).
    fn step_channel(&mut self, down: bool) {
        let place = self.current_guild;
        let mut list: Vec<Option<Id>> = Vec::new();
        if place.is_none() {
            list.push(None);
        }
        list.extend(self.nav_channels(place).into_iter().map(Some));
        let n = list.len();
        if n == 0 {
            return;
        }
        let at = if self.on_friends() { Some(0) } else { self.current_channel.and_then(|c| list.iter().position(|x| *x == Some(c))) };
        let next = match (at, down) {
            (Some(i), true) => (i + 1) % n,
            (Some(i), false) => (i + n - 1) % n,
            (None, true) => 0,
            (None, false) => n - 1,
        };
        if at != Some(next) {
            self.nav_to(place, list[next]);
        }
    }

    /// The servers as the rail shows them: the ones in no folder on top,
    /// then each folder's.
    fn rail_guilds(&self) -> Vec<Id> {
        let in_folders: Vec<Id> = self.store.folders.iter().flat_map(|f| f.guild_ids.iter().copied()).filter(|g| self.store.guilds.contains_key(g)).collect();
        server_order(&self.store.guild_order, in_folders)
    }

    /// The rail's places top to bottom: Home (`None`), the Favourites server
    /// if it shows, then the servers.
    fn rail_places(&self) -> Vec<Option<Id>> {
        let mut places = vec![None];
        if self.store.has_favorites_server() {
            places.push(Some(FAVORITES));
        }
        places.extend(self.rail_guilds().into_iter().map(Some));
        places
    }

    /// Discord's Ctrl + Alt + ↑ / ↓: the place above or below in the rail,
    /// round from the last server back to Home.
    fn step_server(&mut self, down: bool) {
        let places = self.rail_places();
        let n = places.len();
        let at = places.iter().position(|p| *p == self.current_guild);
        let next = match (at, down) {
            (Some(i), true) => (i + 1) % n,
            (Some(i), false) => (i + n - 1) % n,
            (None, true) => 0,
            (None, false) => n - 1,
        };
        if at != Some(next) {
            self.guild_pages.open = None;
            self.select_guild(places[next]);
        }
    }

    /// Discord's Alt + Shift + ↑ / ↓ (`mentions`: with Ctrl too): the next
    /// unread channel (or one that mentions you) down or up. As Discord does:
    /// the rest of the open place's list first, then every other place in
    /// the rail's order (Favourites, Home, the servers) round to the open
    /// one's start, skipping muted servers unless for mentions.
    fn step_unread(&mut self, down: bool, mentions: bool) {
        let here = self.current_guild;
        let hit = |c: Id| Some(c) != self.current_channel && (self.store.mentions(c) > 0 || !mentions && self.store.is_unread(c));
        let mut places = self.rail_places();
        if places.len() > 1 && places[1] == Some(FAVORITES) {
            places.swap(0, 1);
        }
        if !down {
            places.reverse();
        }
        let start = places.iter().position(|p| *p == here).unwrap_or(0);
        let n = places.len();
        for k in 0..=n {
            let place = places[(start + k) % n];
            if place != here && place.is_some_and(|g| g != FAVORITES && !mentions && self.store.guild_muted(g)) {
                continue;
            }
            let mut list = self.nav_channels(place);
            if !down {
                list.reverse();
            }
            // The open place's channels after the open one first (none when
            // going up from a channel not in the list, as in Discord).
            let from = match (k, self.current_channel.and_then(|c| list.iter().position(|x| *x == c))) {
                (0, Some(i)) => i + 1,
                (0, None) if !down => list.len(),
                _ => 0,
            };
            if let Some(&c) = list[from..].iter().find(|&&c| hit(c)) {
                self.nav_to(place, Some(c));
                return;
            }
        }
    }

    /// Discord's Shift + Esc (web module 795737): the open server read when
    /// it has unread channels (the Favourites server: its unread channels,
    /// forums and joined threads), and its chat down to the newest message.
    /// Nothing in DMs.
    fn mark_server_read(&mut self) {
        let Some(g) = self.current_guild else { return };
        if g == FAVORITES {
            let store = &self.store;
            let unread = |c: Id| store.is_unread(c) || store.mentions(c) > 0;
            let mut ids = Vec::new();
            for f in store.favorite_channels().into_iter().filter(|f| !f.category) {
                let Some(c) = store.channels.get(&f.id) else { continue };
                if matches!(c.kind, channel_kind::GUILD_FORUM | channel_kind::GUILD_MEDIA) || unread(c.id) {
                    ids.push(c.id);
                }
                if !channel_kind::is_thread(c.kind) {
                    ids.extend(
                        store
                            .channels
                            .values()
                            .filter(|t| t.parent_id == Some(c.id) && channel_kind::is_thread(t.kind) && !t.archived() && store.joined_threads.contains(&t.id) && unread(t.id))
                            .map(|t| t.id),
                    );
                }
            }
            if ids.is_empty() {
                return;
            }
            self.mark_channels_read(ids);
        } else if self.store.guild_has_unread(g) {
            self.mark_guild_read(g);
        } else {
            return;
        }
        if let Some(ch) = self.current_channel {
            self.scroll_to_present(ch);
        }
    }

    fn focus_search(&mut self, ctx: &egui::Context, prefill: bool) {
        if self.settings_open {
            if !super::connections::dialog_open(ctx) {
                // (The Plugins page has a search of its own.)
                let id = if self.settings_tab == crate::app::SettingsTab::Plugins { super::plugin_search::edit_id() } else { egui::Id::new("settings_search_edit") };
                ctx.memory_mut(|m| m.request_focus(id));
            }
            return;
        }
        if self.shortcuts_open || other_dialog_up(ctx) {
            return;
        }
        let home = self.current_guild.is_none() && (self.friends_open || self.current_channel.is_none());
        if home {
            if !self.requests_open && self.store_page.is_none() && self.friends_tab != crate::features::FriendsTab::AddFriend {
                ctx.memory_mut(|m| m.request_focus(egui::Id::new("friends_search_edit")));
            }
        } else if let Some(ch) = self.current_channel.filter(|_| !self.guild_page_active() && !self.showing_call_view()) {
            // (A post beside its forum is what you read there; a thread
            // beside a channel, once you've clicked into its message box.)
            let forum = self.store.channels.get(&ch).is_some_and(|c| discord::model::channel_kind::is_forum(c.kind));
            let beside = self.split_thread().filter(|th| forum || self.compose.composer_owner == Some(*th));
            self.focus_channel_search(ctx, beside.unwrap_or(ch), prefill);
        }
    }

    fn open_keyboard_combos(&mut self, ctx: &egui::Context) {
        self.shortcuts_open = true;
        self.close_switcher(ctx);
        // Keys belong to the dialog now, not to a text box behind it.
        ctx.memory_mut(|m| {
            if let Some(id) = m.focused() {
                m.surrender_focus(id);
            }
        });
    }

    fn zoom_to(&mut self, ctx: &egui::Context, zoom: f32) {
        if (zoom - self.prefs.zoom).abs() > 0.001 {
            self.prefs.zoom = zoom;
            crate::features::apply_zoom(ctx, zoom);
            self.zoom_unsaved = Some(Instant::now());
        }
    }

    /// The app-wide keys, taken before any widget sees them. While Keyboard
    /// Combos is up it also takes Esc and the arrow keys (its dance arrows).
    /// The channel whose message box was drawn last frame (it takes
    /// expressions and uploads).
    fn composer_on_screen(&self, ctx: &egui::Context) -> Option<Id> {
        let anchor: Option<(Id, egui::Pos2, u64)> = ctx.data(|d| d.get_temp(egui::Id::new(super::chat::EXPRESSION_ANCHOR)));
        anchor.filter(|(ch, _, pass)| Some(*ch) == self.current_channel && pass + 1 >= ctx.cumulative_pass_nr()).map(|(ch, ..)| ch)
    }

    /// Discord's Ctrl + Alt + →: from a server to Home (its last DM or
    /// Friends); from Home to the server you were last in.
    fn last_server_or_home(&mut self) {
        if self.current_guild.is_some() {
            let dm = self.last_channel.get(&None).copied().filter(|c| self.store.channels.contains_key(c));
            self.nav_to(None, dm);
            return;
        }
        let last = self.nav_back.iter().rev().filter_map(|e| e.guild).find(|g| *g != FAVORITES && self.store.guilds.contains_key(g));
        if let Some(g) = last {
            let channel = self.last_channel.get(&Some(g)).copied().filter(|c| self.store.channels.contains_key(c));
            self.nav_to(Some(g), channel);
        }
    }

    pub fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        if let Some(since) = self.zoom_unsaved {
            let left = ZOOM_SAVE_DELAY.saturating_sub(since.elapsed());
            if left.is_zero() {
                self.zoom_unsaved = None;
                self.save_prefs();
            } else {
                ctx.request_repaint_after(left);
            }
        }
        // While Settings records a shortcut, its keys belong to the recorder.
        if self.settings_open && (crate::keybinds::recording(ctx).is_some() || crate::keybinds::recording_custom(ctx)) {
            return;
        }
        let signed_in = self.screen == Screen::Main && !self.checks.is_up() && !self.account_held();
        let combos = self.shortcuts_open;
        let keybinds = &self.prefs.keybinds;
        // (A Custom Keybind answers in any app, this window too.)
        let global = |key: Key, m: Modifiers| {
            crate::keybinds::Binding::from_key(key, m).and_then(|b| b.virtual_key()).is_some_and(|(vk, mods)| crate::hotkey::is_toggle(vk, mods))
        };
        // The chat keys count only while the chat is what's in front (looked
        // into only when one of their keys went down).
        let chat_key = ctx.input(|i| {
            i.events.iter().any(|e| matches!(e, egui::Event::Key { key, modifiers, pressed: true, .. } if action_with(*key, *modifiers, MAC, keybinds).is_some_and(|a| a.chat_only())))
        });
        // Ctrl + Enter is left alone unless a call is ringing, and then too
        // while it's what sends the message being written.
        let ringing = self.incoming_call().is_some();
        let writing = ringing
            && self.prefs.ctrl_enter_send
            && ctx.memory(|m| m.focused()).is_some_and(|f| {
                let on = |ch: &Id| f == super::translate_send::composer_id(*ch);
                self.drafts.iter().any(|(ch, d)| !d.trim().is_empty() && on(ch)) || self.uploads.iter().any(|(ch, u)| !u.is_empty() && on(ch))
            });
        let chat_free = chat_key
            && signed_in
            && !combos
            && self.current_channel.is_some()
            && self.switcher.is_none()
            && !self.settings_open
            && self.context_menu.is_none()
            && self.add_role.is_none()
            && !self.onboarding_covers_chat()
            && !ctx.memory(|m| m.any_popup_open())
            && !other_dialog_up(ctx);
        let mut close_combos = false;
        let mut cycle_tab: Option<isize> = None;
        let mut actions = Vec::new();
        ctx.input_mut(|i| {
            i.events.retain(|e| {
                let egui::Event::Key { key, pressed, repeat, modifiers, .. } = e else {
                    return true;
                };
                if signed_in && !combos && !self.chat_tabs.is_empty() && *pressed && *key == Key::Tab && modifiers.command && !modifiers.alt {
                    cycle_tab = Some(if modifiers.shift { -1 } else { 1 });
                    return false;
                }
                if combos && (*key == Key::Escape || (ARROW_KEYS.contains(key) && modifiers.is_none())) {
                    close_combos |= *pressed && *key == Key::Escape;
                    return false;
                }
                let Some(act) = action_with(*key, *modifiers, MAC, keybinds)
                    .filter(|_| !global(*key, *modifiers))
                    .filter(|a| (signed_in || !a.signed_in_only()) && (chat_free || !a.chat_only()) && (*a != Action::AnswerCall || (ringing && !(writing && *key == Key::Enter))))
                else {
                    return true;
                };
                if *pressed && (!*repeat || act.repeats()) {
                    actions.push(act);
                }
                false
            });
        });
        // The mouse's side buttons go back and forward, as in Discord's app,
        // unless one is a keybind (Push-to-Talk, Toggle Mute, …).
        if signed_in {
            ctx.input(|i| {
                for button in [egui::PointerButton::Extra1, egui::PointerButton::Extra2] {
                    if i.pointer.button_pressed(button) {
                        actions.extend(mouse_history_action(button, crate::hotkey::is_bound));
                    }
                }
            });
        }
        if close_combos {
            self.shortcuts_open = false;
        }
        if let Some(delta) = cycle_tab {
            self.cycle_chat_tab(delta);
        }
        for act in actions {
            self.run_action(ctx, act);
        }
        if self.zoom_unsaved.is_some() {
            ctx.request_repaint_after(ZOOM_SAVE_DELAY);
        }
    }

    /// Do what a shortcut (or its entry in the command palette) stands for.
    pub(super) fn run_action(&mut self, ctx: &egui::Context, act: Action) {
        match act {
            Action::Reload => self.refresh(ctx),
            Action::QuickSwitcher => {
                if self.switcher.is_some() {
                    self.close_switcher(ctx);
                } else if !other_dialog_up(ctx) {
                    self.shortcuts_open = false;
                    self.open_switcher(ctx);
                }
            }
            Action::Commands => {
                if self.switcher.as_ref().is_some_and(|s| s.commands()) {
                    self.close_switcher(ctx);
                } else if !other_dialog_up(ctx) {
                    self.shortcuts_open = false;
                    self.open_commands(ctx);
                }
            }
            Action::Settings => {
                if self.settings_open {
                    self.close_settings(ctx);
                } else if !other_dialog_up(ctx) {
                    self.shortcuts_open = false;
                    self.close_switcher(ctx);
                    self.settings_open = true;
                }
            }
            Action::Combos => {
                if self.shortcuts_open {
                    self.shortcuts_open = false;
                } else {
                    self.open_keyboard_combos(ctx);
                }
            }
            Action::Search | Action::SearchAll => self.focus_search(ctx, act == Action::Search),
            Action::Back | Action::Forward => {
                if !self.shortcuts_open && self.switcher.is_none() && !other_dialog_up(ctx) {
                    self.navigate_history(act == Action::Forward);
                }
            }
            Action::ServerAt(index) => {
                if !self.shortcuts_open && self.switcher.is_none() && !other_dialog_up(ctx) {
                    if let Some(&place) = self.rail_places().get(index) {
                        if place.is_none() && self.current_guild.is_none() {
                            self.nav_to(None, None);
                        } else {
                            self.guild_pages.open = None;
                            self.select_guild(place);
                        }
                    }
                }
            }
            Action::Server(down) | Action::Channel(down) | Action::Unread(down) | Action::Mention(down) => {
                if !self.shortcuts_open && self.switcher.is_none() && !other_dialog_up(ctx) {
                    match act {
                        Action::Server(_) => self.step_server(down),
                        Action::Channel(_) => self.step_channel(down),
                        _ => self.step_unread(down, matches!(act, Action::Mention(_))),
                    }
                }
            }
            Action::ZoomIn => self.zoom_to(ctx, zoom_step(self.prefs.zoom, 0.1)),
            Action::ZoomOut => self.zoom_to(ctx, zoom_step(self.prefs.zoom, -0.1)),
            Action::ZoomReset => self.zoom_to(ctx, 1.0),
            Action::Mute => self.toggle_self_mute(),
            Action::Deafen => self.toggle_self_deaf(),
            Action::CloseWindow => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Action::Page(down) => {
                if let Some(ch) = self.current_channel {
                    super::chat::page_chat(ctx, ch, if down { -1.0 } else { 1.0 });
                }
            }
            Action::MarkServerRead => self.mark_server_read(),
            Action::Pins => {
                if let Some(ch) = self.current_channel {
                    self.toggle_pins(ch);
                }
            }
            Action::Members => {
                if let Some(ch) = self.current_channel {
                    self.toggle_member_list(ch);
                }
            }
            Action::Expression(tab) => {
                if let Some(ch) = self.composer_on_screen(ctx) {
                    let anchor: Option<(Id, egui::Pos2, u64)> = ctx.data(|d| d.get_temp(egui::Id::new(super::chat::EXPRESSION_ANCHOR)));
                    if let Some((_, at, _)) = anchor {
                        self.toggle_expression(ch, tab, at);
                    }
                }
            }
            Action::OldestUnread => {
                if let Some(ch) = self.current_channel {
                    self.jump_to_new(ch);
                }
            }
            Action::Upload => {
                if let Some(ch) = self.composer_on_screen(ctx) {
                    self.pick_files(ch);
                }
            }
            Action::CopyChannelLink => {
                if let Some(c) = self.current_channel.and_then(|c| self.store.channels.get(&c)) {
                    let g = c.guild_id.map_or_else(|| "@me".to_string(), |g| g.to_string());
                    ctx.copy_text(format!("https://discord.com/channels/{g}/{}", c.id));
                }
            }
            Action::CreateServer => {
                if !other_dialog_up(ctx) && self.switcher.is_none() {
                    self.shortcuts_open = false;
                    self.open_add_server();
                }
            }
            Action::Soundboard => {
                let button: Option<Rect> = ctx.data(|d| d.get_temp(egui::Id::new(super::soundboard::BUTTON_RECT)));
                if let Some(r) = button.filter(|_| self.voice.is_some()) {
                    self.toggle_soundboard(r);
                }
            }
            Action::AnswerCall => {
                if let Some(ch) = self.incoming_call() {
                    self.accept_call(ch);
                }
            }
            Action::CurrentCall => {
                if self.voice.is_some() && !other_dialog_up(ctx) {
                    self.open_call_view();
                }
            }
            Action::LastServer => {
                if !other_dialog_up(ctx) && self.switcher.is_none() {
                    self.last_server_or_home();
                }
            }
            Action::Help => ctx.open_url(egui::OpenUrl::new_tab("https://support.discord.com")),
        }
    }

    /// Discord's "Keyboard Combos" dialog (web module 453244), measured on
    /// Discord web (2026-12-04): 80% of the window's width within 800–950 px
    /// and at most 80% of its height, on --background-base-lower with 12 px
    /// corners. The 26/34 title 40 px in with its toggle combo 20 px after
    /// it; the 16/20 subtitle under it, 20 px above a hairline; the four dance
    /// arrows (50 px sprites 8 px apart, 40 px from the right) light up while
    /// their arrow key is held, or for 0.5 s after a click. Below, scrolling,
    /// each group: a 20/24 semibold heading, then cards 24 px apart in
    /// Discord's grid of columns at least 180 px wide, each on
    /// --background-mod-muted with 8 px corners and 12 px padding: the 14/18
    /// label, 8 px, then each combination on its own 23 px line, 8 px apart.
    /// Groups are 24 px apart with a hairline between. Esc, the toggle combo
    /// or a click outside closes it.
    pub fn keyboard_combos_ui(&mut self, ctx: &egui::Context) {
        if !self.shortcuts_open {
            if ctx.data(|d| d.get_temp::<[f64; 4]>(egui::Id::new("keyboard_combos_arrows")).is_some()) {
                // Closed: its pictures go too.
                ctx.data_mut(|d| d.remove::<[f64; 4]>(egui::Id::new("keyboard_combos_arrows")));
                for (name, _) in SPRITES {
                    ctx.forget_image(&sprite_uri(name));
                }
                let key_arrow = super::add_server::tinted_svg(KEYCAP_ARROW_KEY, KEYCAP_ARROW, self.theme.interactive_active);
                if let ImageSource::Bytes { uri, .. } = key_arrow {
                    ctx.forget_image(&uri);
                }
            }
            return;
        }
        let t = self.theme.clone();
        let screen = ctx.screen_rect();
        let w = (screen.width() * 0.8).clamp(800.0, 950.0).min(screen.width() - 32.0);
        let max_h = screen.height() * 0.8;
        let page = ctx.input_mut(|i| i.count_and_consume_key(Modifiers::NONE, Key::PageDown) as f32 - i.count_and_consume_key(Modifiers::NONE, Key::PageUp) as f32);

        let dim = egui::Area::new(egui::Id::new(COMBOS_DIM)).order(Order::Tooltip).fixed_pos(screen.min).show(ctx, |ui| {
            let _ = ui.allocate_exact_size(screen.size(), Sense::click());
            ui.painter().rect_filled(screen, 0.0, Color32::from_black_alpha(170));
        });
        let area = egui::Area::new(egui::Id::new("keyboard_combos")).order(Order::Tooltip).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0)).show(ctx, |ui| {
            let shadow = egui::epaint::Shadow { offset: vec2(0.0, 4.0), blur: 8.0, spread: 0.0, color: Color32::from_black_alpha(41) };
            egui::Frame::none().fill(t.bg_primary).rounding(12.0).stroke(Stroke::new(1.0_f32, t.border_subtle)).shadow(shadow).show(ui, |ui| {
                ui.set_width(w);
                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                let header_h = combos_header(ui, &t, w);
                let body = layout_groups(ui, &t, w, &self.prefs.keybinds);
                // Fixed, not "what's left": an area's first frame is laid out
                // in egui's small default size, which would otherwise stick.
                let list_h = body.1.min(max_h - header_h).max(120.0);
                crate::ui::scroll::vertical()
                    .id_salt("keyboard_combos_scroll")
                    .min_scrolled_height(list_h)
                    .max_height(list_h)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        if page != 0.0 {
                            ui.scroll_with_delta(vec2(0.0, -page * ui.clip_rect().height()));
                        }
                        paint_groups(ui, &t, w, body);
                    });
            });
        });
        ctx.set_sublayer(dim.response.layer_id, area.response.layer_id);
        if super::pressed_outside(ctx, area.response.rect) {
            self.shortcuts_open = false;
        }
    }
}

const SPRITES: [(&str, &[u8]); 4] = [
    ("left", include_bytes!("../../assets/keyboard-combos/arrow-left.svg")),
    ("down", include_bytes!("../../assets/keyboard-combos/arrow-down.svg")),
    ("up", include_bytes!("../../assets/keyboard-combos/arrow-up.svg")),
    ("right", include_bytes!("../../assets/keyboard-combos/arrow-right.svg")),
];
/// Discord's arrow in a key (pointing down; turned for the others).
const KEYCAP_ARROW: &[u8] = include_bytes!("../../assets/keyboard-combos/keycap-arrow.svg");
const KEYCAP_ARROW_KEY: &str = "keycap-arrow";

fn sprite_uri(name: &str) -> String {
    format!("bytes://keyboard-combos-{name}.svg")
}

/// Title, subtitle and dance arrows; returns their height.
fn combos_header(ui: &mut Ui, t: &Theme, w: f32) -> f32 {
    let sub = ui.fonts(|f| {
        let mut job = egui::text::LayoutJob::single_section(
            crate::i18n::tr("Master these to be the greatest Discord Discord Revolution player").into(),
            egui::TextFormat { font_id: FontId::proportional(16.0), color: t.text_normal, line_height: Some(20.0), ..Default::default() },
        );
        job.wrap.max_width = w - 80.0;
        f.layout_job(job)
    });
    let h = 59.0 + sub.size().y + 21.0;
    let (r, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    let title = ui.painter().layout_no_wrap(crate::i18n::tr("Keyboard Combos").into(), FontId::proportional(26.0), t.header_primary);
    let title_w = title.size().x;
    ui.painter().galley(pos2(r.left() + 40.0, r.top() + 37.0 - title.size().y / 2.0), title, t.header_primary);
    paint_combo(ui, t, pos2(r.left() + 40.0 + title_w + 20.0, r.top() + 25.0), COMBOS_TOGGLE);
    ui.painter().galley(pos2(r.left() + 40.0, r.top() + 59.0), sub, t.text_normal);
    // --opacity-black-8 under the subtitle.
    ui.painter().hline(r.x_range(), r.bottom() - 0.5, Stroke::new(1.0_f32, Color32::from_black_alpha(20)));

    // The dance arrows: Discord's sprites, idle / flash (0.1 s) / lit.
    let now = ui.input(|i| i.time);
    let state_id = egui::Id::new("keyboard_combos_arrows");
    let mut lit_since: [f64; 4] = ui.data(|d| d.get_temp(state_id)).unwrap_or([f64::NAN; 4]);
    let clicked_until_id = egui::Id::new("keyboard_combos_clicked");
    let mut clicked_until: [f64; 4] = ui.data(|d| d.get_temp(clicked_until_id)).unwrap_or([0.0; 4]);
    for (i, (name, bytes)) in SPRITES.into_iter().enumerate() {
        let a = Rect::from_min_size(pos2(r.right() - 40.0 - 232.0 + 4.0 + i as f32 * 58.0, r.top() + 26.0), vec2(50.0, 50.0));
        let resp = ui.interact(a, state_id.with(i), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        if resp.clicked() {
            clicked_until[i] = now + 0.5;
        }
        let lit = ui.input(|inp| inp.key_down(ARROW_KEYS[i])) || now < clicked_until[i];
        if !lit {
            lit_since[i] = f64::NAN;
        } else if lit_since[i].is_nan() {
            lit_since[i] = now;
        }
        let frame = match now - lit_since[i] {
            d if d.is_nan() => 0.0,
            d if d < 0.1 => {
                ui.ctx().request_repaint_after(Duration::from_secs_f64(0.1 - d));
                1.0
            }
            _ => 2.0,
        };
        if now < clicked_until[i] {
            ui.ctx().request_repaint_after(Duration::from_secs_f64(clicked_until[i] - now));
        }
        let src = ImageSource::Bytes { uri: sprite_uri(name).into(), bytes: Bytes::Static(bytes) };
        egui::Image::new(src)
            .fit_to_exact_size(vec2(50.0, 150.0))
            .uv(Rect::from_min_max(pos2(0.0, frame / 3.0), pos2(1.0, (frame + 1.0) / 3.0)))
            .paint_at(ui, a);
    }
    ui.data_mut(|d| {
        d.insert_temp(state_id, lit_since);
        d.insert_temp(clicked_until_id, clicked_until);
    });
    h
}

/// A key's width in Discord's key combos.
fn key_width(ui: &Ui, k: KeyToken) -> f32 {
    if is_arrow(k) && !MAC {
        return 24.0;
    }
    let text = ui.fonts(|f| f.layout_no_wrap(key_text(k, MAC).into(), bold_font(12.0), Color32::WHITE).size().x);
    (text + 14.0).max(14.0)
}

fn is_arrow(k: KeyToken) -> bool {
    matches!(k, K::Up | K::Down | K::Left | K::Right)
}

fn combo_width(ui: &Ui, combo: &[KeyToken]) -> f32 {
    combo.iter().map(|&k| key_width(ui, k)).sum::<f32>() + 3.0 * combo.len().saturating_sub(1) as f32
}

/// Discord's key combo: 23 px keys 3 px apart on --background-mod-muted,
/// a 1 px --border-subtle edge, 4 px corners and a 4 px inset bottom edge;
/// 12 px semibold upper-case text.
fn paint_combo(ui: &Ui, t: &Theme, at: egui::Pos2, combo: &[KeyToken]) {
    let mut x = at.x;
    for &k in combo {
        let kw = key_width(ui, k);
        let r = Rect::from_min_size(pos2(x, at.y), vec2(kw, 23.0));
        let p = ui.painter();
        p.rect(r, 4.0, overlay(0.08), Stroke::new(1.0_f32, t.border_subtle));
        p.rect_filled(Rect::from_min_max(pos2(r.left() + 1.0, r.bottom() - 5.0), pos2(r.right() - 1.0, r.bottom() - 1.0)), Rounding { nw: 0.0, ne: 0.0, sw: 3.0, se: 3.0 }, overlay(0.08));
        if is_arrow(k) && !MAC {
            let turn = match k {
                K::Up => std::f32::consts::PI,
                K::Left => std::f32::consts::FRAC_PI_2,
                K::Right => -std::f32::consts::FRAC_PI_2,
                _ => 0.0,
            };
            egui::Image::new(super::add_server::tinted_svg(KEYCAP_ARROW_KEY, KEYCAP_ARROW, t.interactive_active))
                .fit_to_exact_size(vec2(10.0, 10.0))
                .rotate(turn, vec2(0.5, 0.5))
                .paint_at(ui, Rect::from_min_size(pos2(r.left() + 7.0, r.top() + 4.0), vec2(10.0, 10.0)));
        } else {
            p.text(pos2(r.center().x, r.top() + 10.0), Align2::CENTER_CENTER, key_text(k, MAC), bold_font(12.0), t.interactive_active);
        }
        x += kw + 3.0;
    }
}

/// How many of Discord's `repeat(auto-fill, minmax(180px, max-content))`
/// columns (24 px apart) fit in `avail`.
fn grid_columns(avail: f32) -> usize {
    (((avail + 24.0) / (180.0 + 24.0)).floor() as usize).max(1)
}

/// Their widths: 180 px each, then the room left shared out evenly, each
/// stopping at its widest card (CSS grid's "maximize tracks").
fn grid_widths(avail: f32, widest: &[f32]) -> Vec<f32> {
    let n = widest.len();
    let limit: Vec<f32> = widest.iter().map(|w| w.max(180.0).min(avail)).collect();
    let mut widths = vec![180.0_f32.min(avail); n];
    let mut free = avail - widths.iter().sum::<f32>() - 24.0 * n.saturating_sub(1) as f32;
    while free > 0.01 {
        let growing: Vec<usize> = (0..n).filter(|&c| widths[c] < limit[c] - 0.01).collect();
        if growing.is_empty() {
            break;
        }
        let share = free / growing.len() as f32;
        for c in growing {
            let add = share.min(limit[c] - widths[c]);
            widths[c] += add;
            free -= add;
        }
    }
    widths
}

struct Card {
    label: std::sync::Arc<egui::Galley>,
    combos: Vec<Vec<KeyToken>>,
    rect: Rect,
}

struct Group {
    heading: std::sync::Arc<egui::Galley>,
    note: Option<std::sync::Arc<egui::Galley>>,
    top: f32,
    cards: Vec<Card>,
    bottom: f32,
}

/// Positions (from the list's top left) of every group and card, and the
/// list's height.
fn layout_groups(ui: &Ui, t: &Theme, w: f32, bindings: &crate::keybinds::KeybindOverrides) -> (Vec<Group>, f32) {
    let avail = w - 48.0;
    let label_job = |text: &str, wrap: f32| {
        let mut job = egui::text::LayoutJob::single_section(
            crate::i18n::tr(text).into(),
            egui::TextFormat { font_id: FontId::proportional(14.0), color: t.text_normal, line_height: Some(18.0), ..Default::default() },
        );
        job.wrap.max_width = wrap;
        job
    };
    let mut out = Vec::new();
    let mut y = 0.0;
    for (name, list) in groups(MAC) {
        let top = y;
        let heading = ui.painter().layout_no_wrap(crate::i18n::tr(name).into(), bold_font(20.0), t.header_primary);
        y += 24.0 + 24.0 + 8.0 + 8.0;
        let note = group_note(name).map(|n| ui.painter().layout(crate::i18n::tr(n).into(), FontId::proportional(14.0), t.text_muted, avail));
        if let Some(n) = &note {
            y += n.size().y + 4.0;
        }
        let n = grid_columns(avail);
        let widest: Vec<f32> = (0..n)
            .map(|c| {
                list.iter().skip(c).step_by(n).map(|s| {
                    let label = ui.fonts(|f| f.layout_job(label_job(s.label, f32::INFINITY)).size().x);
                    let combos = shortcut_combos(s, MAC, bindings);
                    let keys = combos.iter().map(|combo| combo_width(ui, combo)).fold(0.0, f32::max);
                    label.max(keys) + 24.0
                })
                .fold(0.0, f32::max)
            })
            .collect();
        let widths = grid_widths(avail, &widest);
        let mut cards = Vec::new();
        for row in list.chunks(n) {
            let mut x = 24.0;
            let mut row_cards = Vec::new();
            for (c, s) in row.iter().enumerate() {
                let label = ui.fonts(|f| f.layout_job(label_job(s.label, widths[c] - 24.0)));
                let combos = shortcut_combos(s, MAC, bindings);
                let h = 12.0 + label.size().y + 8.0 + 31.0 * combos.len() as f32 + 12.0;
                row_cards.push(Card { label, combos, rect: Rect::from_min_size(pos2(x, y), vec2(widths[c], h)) });
                x += widths[c] + 24.0;
            }
            // Grid rows stretch their cards to the tallest.
            let row_h = row_cards.iter().map(|c| c.rect.height()).fold(0.0, f32::max);
            for card in &mut row_cards {
                card.rect.set_height(row_h);
            }
            cards.extend(row_cards);
            y += row_h + 24.0;
        }
        // The last row's gap becomes the grid's 8 px padding, then the
        // group's 24 px.
        y += 8.0;
        out.push(Group { heading, note, top, cards, bottom: y });
        y += 1.0;
    }
    (out, y - 1.0)
}

fn paint_groups(ui: &mut Ui, t: &Theme, w: f32, (groups, h): (Vec<Group>, f32)) {
    let (r, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    let o = r.min.to_vec2();
    let last = groups.len().saturating_sub(1);
    for (i, g) in groups.into_iter().enumerate() {
        let heading_h = g.heading.size().y;
        ui.painter().galley(pos2(24.0, g.top + 36.0 - heading_h / 2.0) + o, g.heading, t.header_primary);
        if let Some(n) = g.note {
            ui.painter().galley(pos2(24.0, g.top + 52.0) + o, n, t.text_muted);
        }
        for card in g.cards {
            let cr = card.rect.translate(o);
            ui.painter().rect_filled(cr, 8.0, overlay(0.08));
            let label_h = card.label.size().y;
            ui.painter().galley(cr.min + vec2(12.0, 12.0), card.label, t.text_normal);
            for (j, combo) in card.combos.iter().enumerate() {
                paint_combo(ui, t, cr.min + vec2(12.0, 12.0 + label_h + 8.0 + 31.0 * j as f32), combo);
            }
        }
        if i < last {
            ui.painter().hline((r.left() + 16.0)..=(r.right() - 16.0), r.top() + g.bottom + 0.5, Stroke::new(1.0_f32, t.border_subtle));
        }
    }
}

fn numbered_server(key: Key) -> Option<usize> {
    [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9]
        .iter().position(|k| *k == key)
}

fn server_order(guilds: &[Id], in_folders: Vec<Id>) -> Vec<Id> {
    let placed: HashSet<Id> = in_folders.iter().copied().collect();
    guilds.iter().copied().filter(|g| !placed.contains(g)).chain(in_folders).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbered_servers_follow_the_flattened_rail() {
        assert_eq!(server_order(&[Id(1), Id(2), Id(3)], vec![Id(3), Id(1)]), [Id(2), Id(3), Id(1)]);
        for mac in [true, false] {
            let m = Modifiers { command: true, ..Default::default() };
            assert_eq!(action(Key::Num1, m, mac), Some(Action::ServerAt(0)));
            assert_eq!(action(Key::Num9, m, mac), Some(Action::ServerAt(8)));
        }
    }

    #[test]
    fn side_mouse_buttons_navigate_history() {
        use egui::PointerButton::{Extra1, Extra2, Primary, Secondary};
        assert_eq!(mouse_history_action(Extra1, |_| false), Some(Action::Back));
        assert_eq!(mouse_history_action(Extra2, |_| false), Some(Action::Forward));
        assert_eq!(mouse_history_action(Extra1, |vk| vk == crate::hotkey::MOUSE_BACK), None);
        assert_eq!(mouse_history_action(Extra2, |vk| vk == crate::hotkey::MOUSE_FORWARD), None);
        assert_eq!(mouse_history_action(Primary, |_| false), None);
        assert_eq!(mouse_history_action(Secondary, |_| false), None);
    }

    #[test]
    fn keys_are_written_the_platform_way() {
        assert_eq!(key_text(K::Mod, false), "CTRL");
        assert_eq!(key_text(K::Mod, true), "⌘");
        assert_eq!(key_text(K::Enter, false), "ENTER");
        assert_eq!(key_text(K::Enter, true), "⏎");
        assert_eq!(hint(COMBOS_TOGGLE, false), "Ctrl+/");
        assert_eq!(hint(COMBOS_TOGGLE, true), "⌘/");
        assert_eq!(hint(&[K::Mod, K::Shift, K::Text("M")], false), "Ctrl+Shift+M");
        assert_eq!(hint(&[K::Mod, K::Shift, K::Text("M")], true), "⌘⇧M");
    }

    #[test]
    fn each_platform_lists_its_own_history_keys() {
        let label = "Navigate forward and backward in page history";
        let find = |mac: bool| groups(mac).flat_map(|(_, l)| l).filter(|s| s.label == label).map(|s| s.combos[0]).collect::<Vec<_>>();
        assert_eq!(find(false), [&[K::Alt, K::Left][..]]);
        assert_eq!(find(true), [&[K::Mod, K::Text("[")][..]]);
        assert!(groups(false).flat_map(|(_, l)| l).all(|s| s.label != "Close the window"));
    }

    #[test]
    fn recorded_shortcuts_replace_the_built_in_ones() {
        use crate::keybinds::{Binding, KeybindOverrides};
        let ctrl = Modifiers { command: true, ..Default::default() };
        let alt = Modifiers { alt: true, ..Default::default() };
        let mut overrides = KeybindOverrides::new();
        // Mute on Ctrl + M instead of Ctrl + Shift + M.
        overrides.insert("mute".into(), Some(Binding { key: "M".into(), modifier: true, alt: false, shift: false }));
        assert_eq!(action_with(Key::M, ctrl, false, &overrides), Some(Action::Mute));
        assert_eq!(action_with(Key::M, Modifiers { shift: true, ..ctrl }, false, &overrides), None);
        // A shortcut switched off doesn't answer.
        overrides.insert("deafen".into(), None);
        assert_eq!(action_with(Key::D, Modifiers { shift: true, ..ctrl }, false, &overrides), None);
        // A recorded shortcut wins over another shortcut's built-in combination.
        overrides.insert("reload".into(), Some(Binding { key: "P".into(), modifier: true, alt: false, shift: false }));
        assert_eq!(action_with(Key::P, ctrl, false, &overrides), Some(Action::Reload));
        // The built-in ones that weren't changed still work.
        assert_eq!(action_with(Key::K, ctrl, false, &overrides), Some(Action::QuickSwitcher));
        assert_eq!(action_with(Key::ArrowUp, alt, false, &overrides), Some(Action::Channel(false)));
    }

    #[test]
    fn resetting_a_shortcut_takes_its_combination_back() {
        use crate::keybinds::{Binding, KeybindOverrides};
        let ctrl = |key: &str, shift| Some(Binding { key: key.into(), modifier: true, alt: false, shift });
        // Search moved to Ctrl + J, Pins took Ctrl + F and Settings Ctrl + P.
        let mut overrides = KeybindOverrides::from([
            ("search".to_string(), ctrl("J", false)),
            ("pins".to_string(), ctrl("F", false)),
            ("settings".to_string(), ctrl("P", false)),
            ("mute".to_string(), ctrl("Q", true)),
        ]);
        reset(&mut overrides, false, &["search"]);
        assert_eq!(overrides.keys().collect::<Vec<_>>(), ["mute"]);
        let press = |key| action_with(key, Modifiers { ctrl: true, command: true, ..Default::default() }, false, &overrides);
        assert_eq!(press(Key::F), Some(Action::Search));
        assert_eq!(press(Key::P), Some(Action::Pins));
        assert_eq!(press(Key::Comma), Some(Action::Settings));
    }

    #[test]
    fn keybinds_follow_the_platform_and_spot_conflicts() {
        use crate::keybinds::{Binding, KeybindOverrides};
        let mut overrides = KeybindOverrides::new();
        // Ctrl + K is already QuickSwitcher's; Ctrl + Shift + M is Mute's,
        // and switching Mute off frees it again.
        let ctrl_k = Binding { key: "K".into(), modifier: true, alt: false, shift: false };
        let ctrl_shift_m = Binding { key: "M".into(), modifier: true, alt: false, shift: true };
        assert!(conflicts(&overrides, false, "deafen", &ctrl_k) || conflicts(&overrides, false, "deafen", &ctrl_shift_m));
        assert!(!conflicts(&overrides, false, "quick_switcher", &ctrl_k));
        assert!(conflicts(&overrides, false, "deafen", &ctrl_shift_m));
        overrides.insert("mute".into(), None);
        assert!(current_bindings("mute", false, &overrides).is_empty());
        assert!(!conflicts(&overrides, false, "deafen", &ctrl_shift_m));
        // Reload answers with Shift held too; Ctrl + I opens the inbox; Ctrl + A selects all.
        for (key, shift) in [(Key::R, true), (Key::I, false), (Key::A, false)] {
            let taken = Binding { key: key.name().into(), modifier: true, alt: false, shift };
            assert!(conflicts(&overrides, false, "deafen", &taken), "{key:?}");
        }
        // Defaults follow the platform: Back is Alt + Left off macOS, ⌘ [ on it.
        assert_eq!(current_bindings("back", false, &overrides), vec![Binding { key: "Left".into(), modifier: false, alt: true, shift: false }]);
        assert_eq!(current_bindings("back", true, &overrides), vec![Binding { key: "OpenBracket".into(), modifier: true, alt: false, shift: false }]);
        // A recorded combination shows as its keycaps.
        overrides.insert("mute".into(), Some(Binding { key: "M".into(), modifier: true, alt: false, shift: false }));
        let row = groups(false).flat_map(|(_, l)| l).find(|s| s.binds.len() == 1 && s.binds[0] == "mute").unwrap();
        assert_eq!(shortcut_combos(row, false, &overrides), vec![vec![K::Mod, K::Text("M")]]);
    }

    #[test]
    fn shortcuts_leave_text_editing_and_altgr_alone() {
        let cmd_mac = Modifiers { command: true, mac_cmd: true, ..Default::default() };
        let ctrl_win = Modifiers { command: true, ctrl: true, ..Default::default() };
        for (m, mac) in [(cmd_mac, true), (ctrl_win, false)] {
            assert_eq!(action(Key::K, m, mac), Some(Action::QuickSwitcher));
            assert_eq!(action(Key::Comma, m, mac), Some(Action::Settings));
            assert_eq!(action(Key::Slash, m, mac), Some(Action::Combos));
            assert_eq!(action(Key::Questionmark, m, mac), Some(Action::Combos));
            assert_eq!(action(Key::F, m, mac), Some(Action::Search));
            assert_eq!(action(Key::R, m, mac), Some(Action::Reload));
            assert_eq!(action(Key::Equals, m, mac), Some(Action::ZoomIn));
            assert_eq!(action(Key::Minus, m, mac), Some(Action::ZoomOut));
            assert_eq!(action(Key::Num0, m, mac), Some(Action::ZoomReset));
            let shifted = Modifiers { shift: true, ..m };
            assert_eq!(action(Key::F, shifted, mac), Some(Action::SearchAll));
            assert_eq!(action(Key::M, shifted, mac), Some(Action::Mute));
            assert_eq!(action(Key::D, shifted, mac), Some(Action::Deafen));
            // ⌘M (minimize on macOS) doesn't mute.
            assert_eq!(action(Key::M, m, mac), None);
            // The text box keeps copy, paste, cut, select all and undo.
            for k in [Key::A, Key::C, Key::V, Key::X, Key::Z] {
                assert_eq!(action(k, m, mac), None);
            }
        }
        // History: Alt + ← / → off macOS, ⌘ [ / ] on it (Alt + arrows move by word there).
        let alt = Modifiers { alt: true, ..Default::default() };
        assert_eq!(action(Key::ArrowLeft, alt, false), Some(Action::Back));
        assert_eq!(action(Key::ArrowRight, alt, false), Some(Action::Forward));
        assert_eq!(action(Key::ArrowLeft, alt, true), None);
        assert_eq!(action(Key::OpenBracket, cmd_mac, true), Some(Action::Back));
        assert_eq!(action(Key::OpenBracket, ctrl_win, false), None);
        // ⌘W closes the window on macOS only.
        assert_eq!(action(Key::W, cmd_mac, true), Some(Action::CloseWindow));
        assert_eq!(action(Key::W, ctrl_win, false), None);
        // macOS's Ctrl text-editing keys and AltGr (Ctrl + Alt) never count.
        let ctrl_mac = Modifiers { ctrl: true, ..Default::default() };
        let altgr = Modifiers { command: true, ctrl: true, alt: true, ..Default::default() };
        assert_eq!(action(Key::K, ctrl_mac, true), None);
        assert_eq!(action(Key::K, altgr, false), None);
        assert_eq!(action(Key::ArrowLeft, altgr, false), None);
        // Discord's channel and server keys (off macOS, where Alt + arrows edit text).
        assert_eq!(action(Key::ArrowUp, alt, false), Some(Action::Channel(false)));
        assert_eq!(action(Key::ArrowDown, alt, false), Some(Action::Channel(true)));
        assert_eq!(action(Key::ArrowDown, Modifiers { shift: true, ..alt }, false), Some(Action::Unread(true)));
        assert_eq!(action(Key::ArrowUp, altgr, false), Some(Action::Server(false)));
        assert_eq!(action(Key::ArrowDown, Modifiers { shift: true, ..altgr }, false), Some(Action::Mention(true)));
        assert_eq!(action(Key::ArrowDown, alt, true), None);
    }

    #[test]
    fn chat_keys_like_discord() {
        for mac in [false, true] {
            assert_eq!(action(Key::PageUp, Modifiers::NONE, mac), Some(Action::Page(false)));
            assert_eq!(action(Key::PageDown, Modifiers::NONE, mac), Some(Action::Page(true)));
            assert_eq!(action(Key::Escape, Modifiers::SHIFT, mac), Some(Action::MarkServerRead));
            // Plain Esc stays the chat box's and the menus'; Shift + Page Up
            // is Discord's "Jump to oldest unread message".
            assert_eq!(action(Key::Escape, Modifiers::NONE, mac), None);
            assert_eq!(action(Key::PageUp, Modifiers::SHIFT, mac), Some(Action::OldestUnread));
            assert_eq!(action(Key::Escape, Modifiers { shift: true, command: true, ctrl: !mac, mac_cmd: mac, ..Default::default() }, mac), None);
        }
        assert!(Action::Page(true).chat_only() && Action::MarkServerRead.chat_only() && !Action::Search.chat_only());
    }

    #[test]
    fn zoom_keys_with_alt_leave_the_zoom_alone() {
        let ctx = egui::Context::default();
        crate::features::own_zoom_keys(&ctx);
        let altgr = Modifiers { command: true, ctrl: true, alt: true, ..Default::default() };
        for key in [Key::Plus, Key::Equals, Key::Minus] {
            assert_eq!(action(key, altgr, false), None);
            let event = egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: altgr };
            let _ = ctx.run(egui::RawInput { events: vec![event], ..Default::default() }, |_| {});
            let _ = ctx.run(Default::default(), |_| {});
            assert_eq!(ctx.zoom_factor(), 1.0, "{key:?}");
        }
    }

    #[test]
    fn zoom_steps_stay_in_the_settings_range() {
        assert_eq!(zoom_step(1.0, 0.1), 1.1);
        assert_eq!(zoom_step(1.0, -0.1), 0.9);
        assert_eq!(zoom_step(2.0, 0.1), 2.0);
        assert_eq!(zoom_step(0.5, -0.1), 0.5);
        // Discord's levels, from wherever the slider left it.
        assert_eq!(zoom_step(1.1, 0.1), 1.25);
        assert_eq!(zoom_step(0.9, -0.1), 0.8);
        assert_eq!(zoom_step(1.3, -0.1), 1.25);
    }

    #[test]
    fn grid_matches_discords_columns() {
        // Measured on Discord web: 902 px holds 4 columns; Navigation's are
        // 214, 187 and 214 px wide (the second card's widest is 187).
        assert_eq!(grid_columns(902.0), 4);
        assert_eq!(grid_columns(150.0), 1);
        let w = grid_widths(902.0, &[400.0, 187.0, 400.0, 400.0]);
        assert!((w[0] - 214.33).abs() < 0.05 && (w[1] - 187.0).abs() < 0.01 && (w[3] - 214.33).abs() < 0.05);
        // Short cards keep 180 px and the room stays on the right.
        assert_eq!(grid_widths(902.0, &[100.0; 4]), vec![180.0; 4]);
    }
}
