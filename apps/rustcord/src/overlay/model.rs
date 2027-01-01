//! What the overlay shows and what it asks RustCord to do: built on
//! RustCord's thread from its store (only when something the overlay shows
//! changed) and read by the overlay's own thread.

use crate::voice_call::{OverlayLayout, OverlayNames};
use discord::model::{Id, ReactionEmoji};
use std::time::Instant;

/// A picture the overlay draws (an avatar or a server icon): a hash of its
/// address and size. The pictures themselves are sent once each.
pub type ImageKey = u64;

/// Everything the overlay's widgets show.
#[derive(Clone, Default)]
pub struct Model {
    /// The Toggle Overlay Lock shortcut's keys ("Shift", "`").
    pub keybind: Vec<String>,
    pub layout: OverlayLayout,
    pub names: OverlayNames,
    pub large_avatars: bool,
    /// Voice Widget "Display Users: Only While Speaking".
    pub only_speaking: bool,
    /// Voice Widget "Max Users Displayed" (0: Off).
    pub max_users: usize,
    /// "Enable overlay clickable regions".
    pub clickable_regions: bool,
    /// Show who is watching your stream (or the stream you're watching) in the voice widget.
    pub show_stream_viewers: bool,
    pub voice: Option<Voice>,
    pub chat: Option<Chat>,
    /// Unlocked with no chat to show: a channel can be picked for one (not
    /// after "Close overlay chat").
    pub chat_wanted: bool,
    /// How solid the chat is behind its messages in game, 0 to 1.
    pub chat_solid: f32,
    /// A channel is being picked for the chat.
    pub browse: Option<Browse>,
    /// Newest last.
    pub notices: Vec<Notice>,
}

/// The call you're in.
#[derive(Clone, Default)]
pub struct Voice {
    pub channel_name: String,
    /// The server's name, or `None` for a DM or group call.
    pub guild_name: Option<String>,
    pub guild_icon: Option<ImageKey>,
    /// Everyone in it, you first.
    pub members: Vec<Member>,
    /// Your own state (Quick Actions).
    pub muted: bool,
    /// What the microphone button does ([`crate::app::RustCord::mic_button_tip`]).
    pub mic_tip: &'static str,
    pub deafened: bool,
    pub camera: bool,
    pub live: bool,
    /// Go Live can start here.
    pub can_go_live: bool,
    /// "Voice Connected", or how the connection is doing.
    pub status: String,
    pub connected: bool,
    /// People watching your Go Live stream (or the active watched stream when not streaming).
    pub stream_viewers: Vec<Viewer>,
    /// True when `stream_viewers` is for a stream you're watching rather than your own.
    pub stream_watching: bool,
}

#[derive(Clone, Default, PartialEq)]
pub struct Viewer {
    pub id: Id,
    pub name: String,
    pub avatar: Option<ImageKey>,
}

#[derive(Clone, Default, PartialEq)]
pub struct Member {
    pub id: Id,
    pub name: String,
    pub avatar: Option<ImageKey>,
    pub speaking: bool,
    pub muted: bool,
    pub deafened: bool,
    pub streaming: bool,
    pub me: bool,
}

/// The overlay chat's channel.
#[derive(Clone, Default)]
pub struct Chat {
    pub channel: Id,
    /// The server it's in.
    pub guild: Option<Id>,
    /// "#general", or the DM's name.
    pub title: String,
    /// The server's name.
    pub subtitle: Option<String>,
    /// The message box's placeholder ("Message #general").
    pub placeholder: String,
    /// You may write in it.
    pub can_send: bool,
    /// What you react with most, as the chat's own message buttons offer it;
    /// empty where you may not react.
    pub quick: Vec<Emoji>,
    /// Who the "@name" being typed could be ([`Action::Names`]), and the
    /// letters they were looked up for.
    pub people: Vec<Person>,
    pub people_for: String,
    /// Oldest first; the newest ones only.
    pub messages: Vec<Line>,
    /// They go up to the channel's newest one (not after a jump far back in
    /// RustCord's window, nor while they load).
    pub newest: bool,
    /// Hidden while you stream (see `crate::ui::chat_cover`): without its messages.
    pub covered: bool,
    /// Channels opened in the overlay chat before (Discord's "Recent
    /// overlay chats"), newest first: (channel, name).
    pub recent: Vec<(Id, String)>,
}

impl Chat {
    /// Whether this message was deleted, rather than being further up than
    /// what is listed: a reply to it can't go out any more.
    pub fn deleted(&self, msg: Id) -> bool {
        match (self.messages.first(), self.messages.last()) {
            (Some(first), Some(last)) => msg >= first.id && (self.newest || msg <= last.id) && self.messages.iter().all(|m| m.id != msg),
            _ => false,
        }
    }
}

/// An emoji to react with, and its picture.
#[derive(Clone, Default)]
pub struct Emoji {
    pub emoji: ReactionEmoji,
    pub picture: ImageKey,
}

/// Somebody (or a role, or everyone) to mention.
#[derive(Clone, Default)]
pub struct Person {
    pub name: String,
    /// What goes into the message box after the "@".
    pub tag: String,
    /// The person, and their picture. `None`: a role, or everyone.
    pub user: Option<(Id, ImageKey)>,
}

/// The channels to pick one from for the overlay chat.
#[derive(Clone, Default)]
pub struct Browse {
    /// The server they're in; `None`: your direct messages.
    pub at: Option<Id>,
    /// Your servers, as the server list has them.
    pub guilds: Vec<BrowseGuild>,
    /// Channel, name, and whether it has something new.
    pub channels: Vec<(Id, String, bool)>,
}

#[derive(Clone, Default)]
pub struct BrowseGuild {
    pub id: Id,
    pub name: String,
    pub icon: Option<ImageKey>,
}

#[derive(Clone, Default)]
pub struct Line {
    pub id: Id,
    pub author: String,
    pub avatar: Option<ImageKey>,
    /// "14:05".
    pub time: String,
    pub text: String,
    /// Under the message before it, from the same author soon after.
    pub grouped: bool,
    /// The message it answers: whose, and what it says.
    pub answers: Option<(String, String)>,
    pub reactions: Vec<Reaction>,
}

#[derive(Clone, Default)]
pub struct Reaction {
    pub with: Emoji,
    pub count: u32,
    /// Yours is among them.
    pub mine: bool,
}

/// An overlay notification.
#[derive(Clone)]
pub struct Notice {
    pub id: u64,
    pub kind: NoticeKind,
    pub title: String,
    pub body: String,
    pub avatar: Option<ImageKey>,
    pub at: Instant,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum NoticeKind {
    /// "Press {keybind} to open Discord Overlay".
    Welcome,
    /// A message: clicked, it opens in the overlay chat.
    Message { channel: Id },
    /// Someone started or stopped watching your live stream.
    StreamViewer,
}

/// What the overlay asks RustCord to do.
pub enum Action {
    Mute,
    Deafen,
    Camera,
    GoLive,
    Disconnect,
    /// Watch this member's stream (in RustCord's window).
    Watch(Id),
    /// Send a message typed in the overlay chat (`answers`: the message it replies to).
    Send {
        channel: Id,
        text: String,
        answers: Option<Id>,
    },
    /// React to a message, or take your reaction back.
    React {
        channel: Id,
        msg: Id,
        emoji: ReactionEmoji,
    },
    /// "@" and this was typed in the message box: who could it be? `None`: no
    /// name is being typed any more.
    Names(Option<String>),
    /// Write in this channel from RustCord's window (when the overlay
    /// couldn't take the keyboard).
    Reply(Id),
    /// Open this channel in the overlay chat.
    OpenChat(Id),
    /// "Show" in a chat that is hidden while you stream.
    Uncover(Id),
    CloseChat,
    /// Pick a channel for the overlay chat from this server (`Some(None)`:
    /// from your direct messages), or don't after all (`None`).
    Browse(Option<Option<Id>>),
    /// Close a notification.
    Dismiss(u64),
    /// A widget's gear: RustCord's Game Overlay settings.
    OpenSettings,
    /// Widgets moved, pinned, shown or hidden.
    Layout(OverlayLayout),
}
