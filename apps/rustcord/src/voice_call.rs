//! Voice channels: joining (op 4), collecting the two halves of the voice
//! credentials (your own VOICE_STATE_UPDATE's session and VOICE_SERVER_UPDATE's
//! token / endpoint), running the call through the `voice` crate, the
//! "Voice Connected" panel above the user panel (with its connection stats),
//! and the Voice & Video preferences. The call view is in `ui/call.rs`.

use crate::app::RustCord;
use crate::backend::Command;
use crate::style::{bold_font, icon_font, rgba, Theme};
use crate::ui::SizedOffScreen;
use discord::model::Id;
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Frame, Margin, Order, Rect, RichText, Sense, Stroke, Ui};
use serde_json::Value;
use std::collections::{HashSet, VecDeque};
use std::time::{Duration, Instant};

/// Ping samples kept for the stats graph: five minutes at the voice heartbeat's 5 s.
const PING_HISTORY: usize = 60;
/// What the stats graph spans.
const GRAPH_WINDOW: Duration = Duration::from_secs(300);
/// Discord's "connected" green (also the speaking ring).
pub const VOICE_GREEN: Color32 = Color32::from_rgb(0x23, 0xa5, 0x5a);
/// The Voice Connected box over the account row, as Discord's (.container_9U6LUN
/// with enlarged targets): 6 px on top, the status and channel lines, a gap,
/// the 32 px call buttons, then 12 px down to the separator.
pub const VOICE_PANEL_H: f32 = 6.0 + 44.0 + 7.0 + 32.0 + 12.0;
/// The line Rencord's CallTimer adds under the channel in the Voice Connected panel.
pub const CALL_TIMER_LINE: f32 = 16.0;
const VOICE_YELLOW: Color32 = Color32::from_rgb(0xf0, 0xb2, 0x32);
const VOICE_RED: Color32 = Color32::from_rgb(0xf2, 0x3f, 0x43);
/// Segoe Fluent Icons used by the voice UI.
pub const SIGNAL: &str = "\u{EC3B}";
pub const HANG_UP: &str = "\u{E778}";
pub const WAVEFORM: &str = "\u{F61F}";
/// Where the Noise Suppression popout keeps whether it's open.
const NOISE_POPOUT: &str = "noise_suppression_popout";
/// Discord's Noise Suppression popout text, without its Krisp.
const NOISE_TEXT: &str =
    "Enable noise suppression! Make some noise—like clapping your hands—while speaking. Your friends will hear nothing but your beautiful voice.";
pub const LOCK: &str = "\u{E72E}";

/// Joining: how long Discord gets to give you a working call.
const JOIN_TIMEOUT: Duration = Duration::from_secs(20);
/// Waits before each automatic rejoin after a call dropped (like Discord's client).
const REJOIN_BACKOFF: [Duration; 5] =
    [Duration::from_secs(1), Duration::from_secs(2), Duration::from_secs(4), Duration::from_secs(8), Duration::from_secs(15)];
/// How long a rejoin waits for Discord to confirm you left before joining anyway.
const LEAVE_WAIT: Duration = Duration::from_secs(3);
/// How long a call Discord dropped (close 4014) waits to hear where you went.
const MOVE_WAIT: Duration = Duration::from_secs(5);
/// A call that stayed up this long starts its next drop from the first attempt again.
const STABLE_AFTER: Duration = Duration::from_secs(30);

/// Call generations: each `VoiceConnect` gets a new one and its events carry it, so the
/// last call's late "disconnected" (after a channel switch or a voice server move) can't
/// end the new one.
fn next_gen() -> u64 {
    static GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    GEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// An automatic rejoin in progress: leave (op 4 with no channel), wait for Discord to
/// confirm (it ignores a join for a channel it thinks you're in), then join again.
pub struct Rejoin {
    /// When to send the leave.
    pub due: Instant,
    /// When the leave went out.
    pub left_at: Option<Instant>,
    pub departed: bool,
    pub why: String,
}

fn voice_session_changed(joined: &mut Option<String>, ready: Option<&str>) -> bool {
    let Some(ready) = ready else { return false };
    if joined.as_deref() == Some(ready) {
        return false;
    }
    joined.replace(ready.to_owned()).is_some()
}

/// What a VOICE_STATE_UPDATE about yourself says to the call.
#[derive(Debug, PartialEq)]
enum OwnState {
    /// About another server's call, or the channel you just switched away from.
    Ignore,
    /// Another of your devices; `joined`: it is in a voice channel.
    OtherDevice { joined: bool },
    /// You're in no channel.
    Gone,
    /// You're in this channel (not the call's: somebody moved you).
    In(Id),
}

/// `answered`: Discord has confirmed the join of `channel`.
fn own_voice_state(guild: Option<Id>, channel: Id, answered: bool, my_session: Option<&str>, d: &Value) -> OwnState {
    // Another of your devices (the official app on your phone…) has its own
    // voice state: only this session's is about this call.
    let at = Id::from_value(&d["channel_id"]);
    if matches!((d["session_id"].as_str(), my_session), (Some(s), Some(mine)) if s != mine) {
        return OwnState::OtherDevice { joined: at.is_some() };
    }
    if Id::from_value(&d["guild_id"]) != guild {
        return OwnState::Ignore;
    }
    match at {
        None => OwnState::Gone,
        Some(c) if c != channel && !answered => OwnState::Ignore,
        Some(c) => OwnState::In(c),
    }
}

/// A DM / group DM call as Discord announced it (CALL_CREATE / CALL_UPDATE).
pub struct DmCall {
    /// Who is still being rung.
    pub ringing: Vec<Id>,
    /// The voice region the call runs in (streams in it ask for the same one).
    pub region: Option<String>,
}

pub struct VoiceSession {
    pub guild: Option<Id>,
    pub channel: Id,
    /// Generation of the running call (see `next_gen`).
    pub gen: u64,
    /// When RustCord last asked to join (op 4), for the join timeout.
    pub joined_at: Instant,
    /// Rejoins since the call last stayed up for `STABLE_AFTER`.
    pub attempt: usize,
    pub rejoin: Option<Rejoin>,
    /// A leave RustCord sent itself (rejoin): its "left the channel" update isn't the end.
    pub leave_pending: bool,
    /// When the current connection came up (the call timer keeps `connected_at`).
    pub up_since: Option<Instant>,
    pub session_id: Option<String>,
    /// (token, endpoint) from VOICE_SERVER_UPDATE.
    pub server: Option<(String, String)>,
    /// The call is running on the voice server.
    pub started: bool,
    pub connected: bool,
    /// The connection is end-to-end encrypted; a Stage's may not be. Means something only
    /// while `connected`.
    pub encrypted: bool,
    /// This call has been end-to-end encrypted, or connected to a channel that has to be.
    /// Every later connection of it (another voice server, a rejoin, a Stage a moderator
    /// moved you to) has to be encrypted too: talking without takes joining that Stage
    /// yourself.
    pub secured: bool,
    /// Discord closed the call's socket (moved or disconnected by a moderator): the
    /// gateway says which.
    pub dropped: bool,
    pub ping: Option<u32>,
    /// Who is talking right now (user ids).
    pub speaking: HashSet<u64>,
    /// Voice gateway heartbeat round trips (`VoiceEvent::Ping`), oldest first.
    pub pings: VecDeque<(Instant, u32)>,
    /// The connection stats popover is open.
    pub stats_open: bool,
    /// When the call connected (the call view's timer).
    pub connected_at: Option<Instant>,
    /// Where connecting stands (`VoiceEvent::Progress`), shown while not connected.
    pub phase: &'static str,
    /// The main gateway session this call was joined under. A READY for a *new* session
    /// takes the voice session with it (rejoin); the READY of the session RustCord joined
    /// under (joining right after connecting) does not.
    pub gateway_session: Option<String>,
    /// The outgoing bitrate last handed to the call (`voice_bitrate`).
    pub bitrate_sent: Option<u32>,
}

/// The most a voice channel's bitrate counts for at each server boost level, in bit/s
/// (Discord: 96 kbit/s unboosted, 128 / 256 / 384 at levels 1-3; VIP servers 384).
fn bitrate_limit(premium_tier: u8, vip: bool) -> u32 {
    match premium_tier {
        _ if vip => 384_000,
        0 => 96_000,
        1 => 128_000,
        2 => 256_000,
        _ => 384_000,
    }
}

/// Signal colour for a ping, like Discord's: green, yellow from 150 ms, red from 300 ms.
pub fn ping_color(ms: Option<u32>) -> Color32 {
    match ms {
        Some(ms) if ms >= 300 => VOICE_RED,
        Some(ms) if ms >= 150 => VOICE_YELLOW,
        _ => VOICE_GREEN,
    }
}

/// Discord runs Stages without DAVE: nothing may claim otherwise.
pub(crate) const STAGE_NOT_ENCRYPTED: &str = "Stage channels aren't end-to-end encrypted.";

fn wait_for_voice_update(reason: &str) -> bool {
    reason.ends_with("disconnected this device from the call") || reason.ends_with("(4022)")
}

/// Disconnect reasons that come back identically on every attempt, so an automatic rejoin
/// only costs time: the channel runs without DAVE end-to-end encryption (RustCord joins
/// only encrypted calls, Stages aside), Discord refused the credentials, or the endpoint was unusable.
fn permanent_failure(reason: &str) -> bool {
    reason.contains("encryption was not negotiated")
        || reason.contains("encryption downgrade")
        || reason.contains("Unsupported DAVE protocol version")
        || reason.contains("(4004)")
        || reason.contains("(4001)")
        || reason.contains("(4002)")
        || reason.contains("(4012)")
        || reason.contains("(4016)")
        || reason.contains("(4017)")
        || reason.contains("(4020)")
        || reason.contains("Invalid Discord voice endpoint")
        || reason.contains("outside Discord media")
        || reason.contains("transport encryption is unavailable")
}

/// A permanent failure, said the way a person reads it.
fn explain_failure(reason: &str) -> String {
    if reason.contains("encryption was not negotiated") || reason.contains("encryption downgrade") {
        crate::i18n::tr("this channel isn't running end-to-end encryption (someone in it, often a bot, doesn't support it). RustCord only joins encrypted calls.").into()
    } else {
        reason.to_string()
    }
}

/// "c-lhr09-6118dde8.discord.media:443" → "c-lhr09-6118dde8" (the name Discord shows).
fn endpoint_name(endpoint: &str) -> String {
    let host = endpoint.trim().trim_start_matches("wss://");
    let host = host.split([':', '/']).next().unwrap_or(host);
    host.strip_suffix(".discord.media").unwrap_or(host).to_string()
}

/// Game Overlay > Display Names: when a name shows beside its avatar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum OverlayNames {
    #[default]
    Always,
    /// Only while they speak.
    Speaking,
    Never,
}

/// The Game Overlay's widgets (Discord's overlay widget types RustCord has).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OverlayWidgetKind {
    Voice,
    QuickActions,
    Notifications,
    Chat,
}

impl OverlayWidgetKind {
    pub const ALL: [Self; 4] = [Self::Voice, Self::QuickActions, Self::Notifications, Self::Chat];
}

/// A Game Overlay widget: turned on or off, shown in game or not, and where
/// it is: a distance in points from the screen's nearest edges, like the
/// anchors Discord keeps.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct OverlayWidget {
    /// Turned on in the overlay's Widgets panel.
    pub on: bool,
    /// "Show window in game": on screen while the overlay is locked.
    pub pinned: bool,
    /// Quick Actions' "Make clickable in game".
    pub clickable: bool,
    /// From the left edge, or the right one when `right`.
    pub x: f32,
    /// From the top edge, or the bottom one when `bottom`.
    pub y: f32,
    pub right: bool,
    pub bottom: bool,
}

impl Default for OverlayWidget {
    fn default() -> Self {
        Self { on: true, pinned: false, clickable: false, x: 24.0, y: 24.0, right: false, bottom: false }
    }
}

/// Where the overlay's widgets are (Discord's default layout until moved).
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct OverlayLayout {
    pub voice: OverlayWidget,
    pub quick_actions: OverlayWidget,
    pub notifications: OverlayWidget,
    pub chat: OverlayWidget,
}

impl Default for OverlayLayout {
    fn default() -> Self {
        let w = OverlayWidget::default();
        Self {
            voice: OverlayWidget { pinned: true, ..w },
            quick_actions: OverlayWidget { right: true, bottom: true, ..w },
            notifications: OverlayWidget { pinned: true, right: true, y: 120.0, ..w },
            chat: OverlayWidget { bottom: true, ..w },
        }
    }
}

impl OverlayLayout {
    pub fn get(&self, kind: OverlayWidgetKind) -> &OverlayWidget {
        match kind {
            OverlayWidgetKind::Voice => &self.voice,
            OverlayWidgetKind::QuickActions => &self.quick_actions,
            OverlayWidgetKind::Notifications => &self.notifications,
            OverlayWidgetKind::Chat => &self.chat,
        }
    }

    pub fn get_mut(&mut self, kind: OverlayWidgetKind) -> &mut OverlayWidget {
        match kind {
            OverlayWidgetKind::Voice => &mut self.voice,
            OverlayWidgetKind::QuickActions => &mut self.quick_actions,
            OverlayWidgetKind::Notifications => &mut self.notifications,
            OverlayWidgetKind::Chat => &mut self.chat,
        }
    }

    /// "Reset Default Layout": every widget back where it starts, the ones
    /// turned off staying off.
    pub fn reset_places(&mut self) {
        let fresh = Self::default();
        for kind in OverlayWidgetKind::ALL {
            let on = self.get(kind).on;
            *self.get_mut(kind) = OverlayWidget { on, ..*fresh.get(kind) };
        }
    }
}

/// A game the Game Overlay is turned off for ("Overlay: Off").
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct OverlayGame {
    /// Its program's file name, lower case ("mygame.exe").
    pub exe: String,
    /// What it's called: its window's title, or its name in Registered Games.
    pub name: String,
}

/// Voice & Video choices, saved in `<config>/voice.json` (per device, like Discord's).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct VoicePrefs {
    /// Chosen microphone (`voice::AudioDevice::id`); `None` follows Windows' default.
    pub input_device: Option<String>,
    /// Its name, shown while it's unplugged.
    pub input_name: Option<String>,
    pub output_device: Option<String>,
    pub output_name: Option<String>,
    /// Microphone volume, 0–100 %.
    pub input_volume: f32,
    /// Speaker volume, 0–200 %.
    pub output_volume: f32,
    /// Input profile: Voice Isolation (noise suppression) or Studio (none).
    pub voice_isolation: bool,
    /// Input Profile → Custom's "Automatic Gain Control"; the other profiles decide it
    /// (on with Voice Isolation, off in Studio), as in Discord.
    pub automatic_gain_control: bool,
    /// Input Profile → Custom's "Echo Cancellation"; the other profiles decide it (on with
    /// Voice Isolation, off in Studio), as in Discord.
    pub echo_cancellation: bool,
    /// "Listen to Microphone": hear your own microphone while a call captures it.
    pub listen_to_mic: bool,
    /// Input sensitivity: the level (dBFS, -70 to 0) above which your microphone is sent.
    pub input_sensitivity: f32,
    /// "Automatically determine input sensitivity" as chosen; `None` (never chosen) is on
    /// only while `input_sensitivity` is still the default, so a level set by hand before
    /// this setting existed is kept. See [`VoicePrefs::auto_sensitivity`].
    pub automatic_sensitivity: Option<bool>,
    /// Chimes on mute, deafen, join and leave (Discord's "Sounds").
    pub sounds: bool,
    /// "User Volume" per person (0–200 %), like Discord's right-click slider.
    pub user_volumes: std::collections::HashMap<u64, f32>,
    /// "Stream Volume" per streamer (0–200 %), kept for their next stream like Discord's.
    pub stream_volumes: std::collections::HashMap<u64, f32>,
    /// Streamers whose stream plays silent for you (a stream's "Mute"), kept like the volume.
    pub stream_mutes: HashSet<u64>,
    /// Discord's "Stream Attenuation" (on by default): watched streams play lower while
    /// someone else in the call talks, by `stream_attenuation_strength` percent (50 by default).
    pub stream_attenuation: bool,
    pub stream_attenuation_strength: f32,
    /// People muted for you only (Discord's local "Mute").
    pub local_mutes: HashSet<u64>,
    /// People whose soundboard sounds don't play for you ("Mute Soundboard").
    pub local_soundboard_mutes: HashSet<u64>,
    /// People whose camera is hidden on your screen ("Disable Video").
    pub disabled_videos: HashSet<u64>,
    /// Call view "Show Non-Video Participants".
    pub show_non_video: bool,
    /// Voice channels whose call view doesn't show its chat's new messages (Discord's
    /// "Show New Message Previews", on unless turned off for that channel).
    pub message_previews_off: HashSet<u64>,
    /// "Don't ask again" ticked in the "Are you sure?" that hiding your own camera asks.
    pub skip_hide_own_video_alert: bool,
    /// Voice & Video "Stream Info Overlay" turned off: no Stream Info card on a hovered stream.
    pub hide_stream_info: bool,
    /// Soundboard Volume (0–100 %): how loud sounds play for you.
    pub soundboard_volume: f32,
    /// How often you played each sound (the picker's "Frequently Used").
    pub sound_uses: std::collections::HashMap<u64, u32>,
    /// Input mode: Push to Talk (send only while `ptt_key` is held) instead of
    /// voice activity. The key is a Windows virtual-key code (0: not set yet).
    pub push_to_talk: bool,
    pub ptt_key: u32,
    /// System > Custom Keybinds: Toggle Mute, Toggle Deafen, Toggle Screen
    /// Share and Toggle Streamer Mode (Windows), a virtual key (a mouse button
    /// too) with `overlay::MOD_*` modifier bits, as recorded by
    /// `hotkey::toggle_combo_pressed`; key 0: not set.
    pub toggle_mute_key: u32,
    pub toggle_mute_mods: u32,
    pub toggle_deafen_key: u32,
    pub toggle_deafen_mods: u32,
    pub toggle_screen_share_key: u32,
    pub toggle_screen_share_mods: u32,
    pub toggle_streamer_mode_key: u32,
    pub toggle_streamer_mode_mods: u32,
    /// Input Profile → Custom: the processing switches are yours to set.
    pub custom_profile: bool,
    /// Chosen camera (`voice::CameraDevice::id`) and its name; `None`: the first one.
    pub camera_device: Option<String>,
    pub camera_device_name: Option<String>,
    /// Show your picture and ask before the camera is turned on.
    pub always_preview_video: bool,
    /// Your own camera is flipped on your screen, as in a mirror (what others see isn't).
    pub mirror_camera: bool,
    /// "Video Hardware Acceleration": streams and cameras encoded and decoded on the GPU.
    pub video_hardware_acceleration: bool,
    /// Windows' "Fix Frozen Fullscreen Games": a shared game whose exclusive fullscreen froze
    /// the stream gets a one pixel taller window while you stream it (`voice::set_fullscreen_fix`).
    pub fullscreen_fix: bool,
    /// Go Live's Stream Mode, by Discord's preset numbers: 1 Gaming (smoother
    /// video), 2 Screenshare (clearer text), 3 Custom (golive.rs `PRESET_*`).
    pub stream_preset: u8,
    /// Custom's Screen Resolution (720, 1080, 1440, or 0 for Source) and Frame Rate.
    pub stream_resolution: u32,
    pub stream_fps: u32,
    /// Go Live's "Mute stream audio": share the picture without the computer's sound.
    pub mute_stream_audio: bool,
    /// Audio input device for Go Live Devices streams (`voice::AudioDevice::id`);
    /// `None` follows the system default input device.
    pub stream_input_device: Option<String>,
    /// Its name, shown while it's unplugged.
    pub stream_input_name: Option<String>,
    /// Game Overlay (`overlay/`): Discord's in-game overlay, shown over
    /// games. On for new Windows installs, as in Discord's desktop app (off
    /// elsewhere, where it's new: Discord has none there); the switch of the
    /// voice widget it replaces (saved under the same name) carries over, so
    /// whoever had that one off keeps the overlay off.
    pub game_overlay: bool,
    /// Only while a game is in front, not over the desktop or other apps.
    pub overlay_only_in_games: bool,
    /// Voice Widget "Display Users: Only While Speaking".
    pub overlay_only_speaking: bool,
    pub overlay_names: OverlayNames,
    /// Voice Widget "Avatar Size: Large" (32 px instead of 24).
    pub overlay_large_avatars: bool,
    /// Voice Widget "Max Users Displayed" (0: Off); 8 like Discord's.
    pub overlay_max_users: u32,
    /// "Toggle Overlay Lock": a Windows virtual-key code and its modifiers
    /// (`overlay::MOD_*`). Shift + ` by default, like Discord's.
    pub overlay_lock_key: u32,
    pub overlay_lock_mods: u32,
    /// "Enable overlay clickable regions": widgets made clickable in game
    /// (and notifications) take clicks while the overlay is locked.
    pub overlay_clickable: bool,
    /// Overlay notifications: "Messages" (a notice for each text message
    /// notification) and "Welcome" (a notice when the overlay opens).
    pub overlay_notify_messages: bool,
    pub overlay_notify_welcome: bool,
    /// The overlay's widgets and where they are.
    pub overlay_widgets: OverlayLayout,
    /// Games the overlay is turned off for (Settings > Game Overlay > Games,
    /// or Registered Games' "Overlay: Off").
    pub overlay_off_games: Vec<OverlayGame>,
}

impl Default for VoicePrefs {
    fn default() -> Self {
        // Voice Isolation is Discord's default input profile too.
        Self {
            input_device: None,
            input_name: None,
            output_device: None,
            output_name: None,
            input_volume: 100.0,
            output_volume: 100.0,
            voice_isolation: true,
            automatic_gain_control: true,
            echo_cancellation: true,
            listen_to_mic: false,
            input_sensitivity: voice::SPEAKING_THRESHOLD_DB,
            automatic_sensitivity: None,
            sounds: true,
            user_volumes: Default::default(),
            stream_volumes: Default::default(),
            stream_mutes: Default::default(),
            stream_attenuation: true,
            stream_attenuation_strength: 50.0,
            local_mutes: Default::default(),
            local_soundboard_mutes: Default::default(),
            disabled_videos: Default::default(),
            show_non_video: true,
            message_previews_off: Default::default(),
            skip_hide_own_video_alert: false,
            hide_stream_info: false,
            soundboard_volume: 100.0,
            sound_uses: Default::default(),
            push_to_talk: false,
            ptt_key: 0,
            toggle_screen_share_key: 0,
            toggle_screen_share_mods: 0,
            toggle_streamer_mode_key: 0,
            toggle_streamer_mode_mods: 0,
            toggle_mute_key: 0,
            toggle_mute_mods: 0,
            toggle_deafen_key: 0,
            toggle_deafen_mods: 0,
            custom_profile: false,
            camera_device: None,
            camera_device_name: None,
            always_preview_video: false,
            mirror_camera: false,
            video_hardware_acceleration: true,
            fullscreen_fix: true,
            stream_preset: crate::golive::PRESET_GAMING,
            stream_resolution: 720,
            stream_fps: 30,
            mute_stream_audio: false,
            stream_input_device: None,
            stream_input_name: None,
            game_overlay: cfg!(windows),
            overlay_only_in_games: true,
            overlay_only_speaking: false,
            overlay_names: OverlayNames::Always,
            overlay_large_avatars: true,
            overlay_max_users: 8,
            // Shift + ` (VK_OEM_3 with MOD_SHIFT).
            overlay_lock_key: 0xc0,
            overlay_lock_mods: 4,
            overlay_clickable: true,
            overlay_notify_messages: true,
            overlay_notify_welcome: true,
            overlay_widgets: OverlayLayout::default(),
            overlay_off_games: Vec::new(),
        }
    }
}

impl VoicePrefs {
    /// Whether the Game Overlay shows over a game (its program's file name).
    pub fn overlay_on_for(&self, exe: &str) -> bool {
        !self.overlay_off_games.iter().any(|g| g.exe == exe)
    }

    /// A game's "Overlay: On / Off" button.
    pub fn toggle_overlay_for(&mut self, exe: &str, name: &str) {
        if self.overlay_on_for(exe) {
            self.overlay_off_games.push(OverlayGame { exe: exe.to_string(), name: name.to_string() });
        } else {
            self.overlay_off_games.retain(|g| g.exe != exe);
        }
    }

    /// "Reset Voice Settings": everything back to default but your choices about
    /// particular people and sounds.
    pub fn reset(&mut self) {
        let old = std::mem::take(self);
        self.user_volumes = old.user_volumes;
        self.stream_volumes = old.stream_volumes;
        self.stream_mutes = old.stream_mutes;
        self.local_mutes = old.local_mutes;
        self.local_soundboard_mutes = old.local_soundboard_mutes;
        self.disabled_videos = old.disabled_videos;
        self.sound_uses = old.sound_uses;
        // (Keybinds, chat previews and the hide-camera question aren't voice settings.)
        self.message_previews_off = old.message_previews_off;
        self.skip_hide_own_video_alert = old.skip_hide_own_video_alert;
        self.toggle_mute_key = old.toggle_mute_key;
        self.toggle_mute_mods = old.toggle_mute_mods;
        self.toggle_deafen_key = old.toggle_deafen_key;
        self.toggle_deafen_mods = old.toggle_deafen_mods;
        self.toggle_screen_share_key = old.toggle_screen_share_key;
        self.toggle_screen_share_mods = old.toggle_screen_share_mods;
        self.toggle_streamer_mode_key = old.toggle_streamer_mode_key;
        self.toggle_streamer_mode_mods = old.toggle_streamer_mode_mods;
        // (The Game Overlay has a settings page of its own.)
        self.game_overlay = old.game_overlay;
        self.overlay_only_in_games = old.overlay_only_in_games;
        self.overlay_only_speaking = old.overlay_only_speaking;
        self.overlay_names = old.overlay_names;
        self.overlay_large_avatars = old.overlay_large_avatars;
        self.overlay_max_users = old.overlay_max_users;
        self.overlay_lock_key = old.overlay_lock_key;
        self.overlay_lock_mods = old.overlay_lock_mods;
        self.overlay_clickable = old.overlay_clickable;
        self.overlay_notify_messages = old.overlay_notify_messages;
        self.overlay_notify_welcome = old.overlay_notify_welcome;
        self.overlay_widgets = old.overlay_widgets;
        self.overlay_off_games = old.overlay_off_games;
    }

    /// A toggle keybind as (key, modifiers), `None` while not set.
    pub fn toggle_key(&self, which: crate::hotkey::Toggle) -> Option<(u32, u32)> {
        let (key, mods) = match which {
            crate::hotkey::Toggle::Mute => (self.toggle_mute_key, self.toggle_mute_mods),
            crate::hotkey::Toggle::Deafen => (self.toggle_deafen_key, self.toggle_deafen_mods),
            crate::hotkey::Toggle::ScreenShare => (self.toggle_screen_share_key, self.toggle_screen_share_mods),
            crate::hotkey::Toggle::StreamerMode => (self.toggle_streamer_mode_key, self.toggle_streamer_mode_mods),
        };
        (key != 0).then_some((key, mods))
    }

    #[cfg(windows)]
    pub fn set_toggle_key(&mut self, which: crate::hotkey::Toggle, combo: Option<(u32, u32)>) {
        let (key, mods) = combo.unwrap_or((0, 0));
        match which {
            crate::hotkey::Toggle::Mute => (self.toggle_mute_key, self.toggle_mute_mods) = (key, mods),
            crate::hotkey::Toggle::Deafen => (self.toggle_deafen_key, self.toggle_deafen_mods) = (key, mods),
            crate::hotkey::Toggle::ScreenShare => (self.toggle_screen_share_key, self.toggle_screen_share_mods) = (key, mods),
            crate::hotkey::Toggle::StreamerMode => (self.toggle_streamer_mode_key, self.toggle_streamer_mode_mods) = (key, mods),
        }
    }

    /// A toggle keybind on the Push to Talk key (with or without modifiers),
    /// or with it as one of its mouse buttons:
    /// pressing it would also hold Push to Talk, so the toggle stays off.
    pub fn toggle_is_push_to_talk(&self, which: crate::hotkey::Toggle) -> bool {
        self.push_to_talk && self.toggle_key(which).is_some_and(|combo| crate::hotkey::combo_uses(combo, self.ptt_key))
    }

    /// Automatic input sensitivity is chosen (on out of the box, as in Discord's
    /// app). It only works with noise suppression on, whose speech detection it uses.
    pub fn auto_sensitivity(&self) -> bool {
        self.automatic_sensitivity.unwrap_or(self.input_sensitivity == voice::SPEAKING_THRESHOLD_DB)
    }

    /// Automatic input sensitivity is what decides now (chosen, and noise suppression on).
    pub fn auto_sensitivity_on(&self) -> bool {
        self.voice_isolation && self.auto_sensitivity()
    }

    /// The level marked on the microphone meters: the input sensitivity, or nothing
    /// (-100) while automatic sensitivity decides.
    pub fn meter_mark(&self) -> f32 {
        if self.auto_sensitivity_on() {
            -100.0
        } else {
            self.input_sensitivity
        }
    }

    /// The input sensitivity set by hand (which turns the automatic one off, as in Discord).
    pub fn set_input_sensitivity(&mut self, db: f32) {
        self.input_sensitivity = db;
        self.automatic_sensitivity = Some(false);
    }

    fn audio(&self) -> voice::AudioSettings {
        voice::AudioSettings {
            input_device: self.input_device.clone(),
            output_device: self.output_device.clone(),
            input_volume: self.input_volume / 100.0,
            output_volume: self.output_volume / 100.0,
            voice_isolation: self.voice_isolation,
            echo_cancellation: if self.custom_profile { self.echo_cancellation } else { self.voice_isolation },
            automatic_gain_control: if self.custom_profile { self.automatic_gain_control } else { self.voice_isolation },
            listen_to_mic: self.listen_to_mic,
            input_sensitivity_db: self.input_sensitivity,
            automatic_sensitivity: self.auto_sensitivity(),
            stream_attenuation: if self.stream_attenuation { self.stream_attenuation_strength.clamp(0.0, 100.0) / 100.0 } else { 0.0 },
        }
    }
}

/// One row of a device picker.
pub struct DeviceChoice {
    /// `None`: System Default.
    pub id: Option<String>,
    pub name: Option<String>,
    pub label: String,
    pub selected: bool,
}

/// What Discord's voice menus call the system's default device.
pub fn system_default_name() -> &'static str {
    if cfg!(windows) {
        crate::i18n::tr("Windows Default")
    } else if cfg!(target_os = "macos") {
        crate::i18n::tr("macOS Default")
    } else {
        crate::i18n::tr("System Default")
    }
}

/// Voice state outside a call: the preferences, the device list, the mic
/// test and the call view's device menu.
pub struct VoiceUi {
    pub prefs: VoicePrefs,
    /// Microphones and speakers, listed in the background.
    pub devices: Option<voice::AudioDevices>,
    listed_at: Option<Instant>,
    listing: Option<std::sync::mpsc::Receiver<voice::AudioDevices>>,
    pub mic_test: Option<voice::MicTest>,
    /// The mic test meter as drawn (dBFS; falls back smoothly).
    pub meter: f32,
    /// The Noise Suppression popover's mic test deafened you in the call
    /// (as Discord's does); stopping it undeafens you.
    pub test_deafened: bool,
    /// The open voice menu (mic / headphone chevrons, call bar, someone's right-click).
    pub menu: Option<crate::ui::voice_menu::VoiceMenu>,
    /// Frame the call view's control bar was last drawn (its menus close with it).
    pub menu_drawn: u64,
    /// Discord's "Are you sure?" before hiding your own camera, while it's up:
    /// whether its "Don't ask again" is ticked.
    pub hide_own_video_alert: Option<bool>,
}

impl VoiceUi {
    fn path() -> Option<std::path::PathBuf> {
        crate::paths::config_dir().map(|d| d.join("voice.json"))
    }

    /// Saved preferences, applied to the voice engine at once.
    pub fn load() -> Self {
        let prefs = Self::path().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        let ui = Self { prefs, devices: None, listed_at: None, listing: None, mic_test: None, meter: -100.0, test_deafened: false, menu: None, menu_drawn: 0, hide_own_video_alert: None };
        ui.apply();
        ui
    }

    /// Hand the preferences to running and future calls (cheap; fine while dragging).
    pub fn apply(&self) {
        voice::set_audio_settings(&self.prefs.audio());
        voice::set_video_hardware_acceleration(self.prefs.video_hardware_acceleration);
        voice::set_fullscreen_fix(self.prefs.fullscreen_fix);
        // (Push to Talk without a key yet would mute you for good: voice activity until one is set.)
        crate::hotkey::set_push_to_talk((self.prefs.push_to_talk && self.prefs.ptt_key != 0).then_some(self.prefs.ptt_key));
        let toggle = |which| self.prefs.toggle_key(which).filter(|_| !self.prefs.toggle_is_push_to_talk(which));
        crate::hotkey::set_toggle_keys(crate::hotkey::Toggle::ALL.map(toggle));
    }

    /// Whether the mic test is running. One that stopped by itself (its idle
    /// stop) is dropped; one that failed is kept, for its error.
    pub fn mic_testing(&mut self) -> bool {
        if self.mic_test.as_ref().is_some_and(|m| !m.is_running() && m.error().is_none()) {
            self.mic_test = None;
        }
        self.mic_test.as_ref().is_some_and(|m| m.is_running())
    }

    /// Start or stop the mic test.
    pub fn toggle_mic_test(&mut self) {
        self.mic_test = if self.mic_testing() { None } else { Some(voice::MicTest::start()) };
        self.meter = -100.0;
    }

    /// The mic test's meter as drawn this frame (dBFS, -100 while not
    /// testing): it rises at once and falls back gently (40 dB/s).
    pub fn test_meter(&mut self, dt: f32) -> f32 {
        let level = self.mic_test.as_ref().filter(|m| m.is_running()).map(|m| m.level_db());
        self.meter = match level {
            Some(l) if l >= self.meter => l,
            Some(l) => (self.meter - 40.0 * dt.min(0.1)).max(l),
            None => -100.0,
        };
        self.meter
    }

    /// Apply and save.
    pub fn changed(&self) {
        self.apply();
        let Some(path) = Self::path() else { return };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(s) = serde_json::to_string_pretty(&self.prefs) {
            let _ = std::fs::write(path, s);
        }
    }

    /// Keep the device list fresh while something shows it: listed in the
    /// background, again every few seconds (devices come and go).
    pub fn want_devices(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.listing {
            match rx.try_recv() {
                Ok(list) => {
                    self.devices = Some(list);
                    self.listing = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => return,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.listing = None,
            }
        }
        if self.listed_at.is_some_and(|at| at.elapsed() < Duration::from_secs(5)) {
            return;
        }
        self.listed_at = Some(Instant::now());
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        let spawned = std::thread::Builder::new().name("rustcord-audio-devices".into()).spawn(move || {
            let _ = tx.send(voice::audio_devices());
            ctx.request_repaint();
        });
        if spawned.is_ok() {
            self.listing = Some(rx);
        }
    }

    /// The microphone / speaker the system uses by default, once the devices are listed.
    pub fn default_device_name(&self, input: bool) -> Option<&str> {
        self.devices.as_ref().and_then(|d| if input { d.default_input.as_deref() } else { d.default_output.as_deref() })
    }

    /// The voice popover's second line for a device row (Discord's): the
    /// device, or for the system's default "Windows Default (Speakers
    /// (Realtek))" on Windows and the plain "macOS Default" / "System
    /// Default" elsewhere, which Discord shows without the device.
    pub fn device_subtitle(&self, input: bool) -> String {
        let id = if input { &self.prefs.input_device } else { &self.prefs.output_device };
        if id.is_some() {
            return self.device_label(input);
        }
        match self.default_device_name(input).filter(|_| cfg!(windows)) {
            Some(name) => crate::i18n::trf("{defaultDeviceName} ({deviceName})", &[("defaultDeviceName", &system_default_name()), ("deviceName", &name)]),
            None => system_default_name().into(),
        }
    }

    /// The picker's current text: "System Default – Speakers (FxSound)" or the device.
    pub fn device_label(&self, input: bool) -> String {
        let (id, name) = if input { (&self.prefs.input_device, &self.prefs.input_name) } else { (&self.prefs.output_device, &self.prefs.output_name) };
        let list = self.devices.as_ref();
        match id {
            None => match list.and_then(|d| if input { d.default_input.clone() } else { d.default_output.clone() }) {
                Some(default) => crate::i18n::trf("System Default – {name}", &[("name", &default)]),
                None => crate::i18n::tr("System Default").into(),
            },
            Some(id) => {
                let devices = list.map(|d| if input { &d.inputs } else { &d.outputs });
                match devices.and_then(|l| l.iter().find(|d| d.id == *id)) {
                    Some(d) => d.name.clone(),
                    None if list.is_some() => crate::i18n::trf("{name} (disconnected)", &[("name", &name.as_deref().unwrap_or(crate::i18n::tr("Unknown device")))]),
                    None => name.clone().unwrap_or_else(|| crate::i18n::tr("Unknown device").into()),
                }
            }
        }
    }

    /// Rows for a microphone / speaker picker: System Default, then each device.
    pub fn device_choices(&self, input: bool) -> Vec<DeviceChoice> {
        let current = if input { &self.prefs.input_device } else { &self.prefs.output_device };
        let default_name = self.devices.as_ref().and_then(|d| if input { d.default_input.clone() } else { d.default_output.clone() });
        let mut out = vec![DeviceChoice {
            id: None,
            name: None,
            label: default_name.map_or_else(|| crate::i18n::tr("System Default").into(), |n| crate::i18n::trf("System Default – {name}", &[("name", &n)])),
            selected: current.is_none(),
        }];
        if let Some(d) = &self.devices {
            for dev in if input { &d.inputs } else { &d.outputs } {
                out.push(DeviceChoice { id: Some(dev.id.clone()), name: Some(dev.name.clone()), label: dev.name.clone(), selected: current.as_deref() == Some(dev.id.as_str()) });
            }
        }
        // A chosen device that's unplugged stays listed (and selected).
        if let Some(id) = current.as_ref().filter(|id| !out.iter().any(|c| c.id.as_ref() == Some(*id))) {
            out.push(DeviceChoice { id: Some(id.clone()), name: None, label: self.device_label(input), selected: true });
        }
        out
    }

    /// Pick a microphone / speaker (`None`: System Default); applied to a running call.
    pub fn choose_device(&mut self, input: bool, id: Option<String>, name: Option<String>) {
        let (slot, label) = if input { (&mut self.prefs.input_device, &mut self.prefs.input_name) } else { (&mut self.prefs.output_device, &mut self.prefs.output_name) };
        if *slot == id {
            return;
        }
        *slot = id;
        if name.is_some() || slot.is_none() {
            *label = name;
        }
        self.changed();
    }

    pub fn set_voice_isolation(&mut self, on: bool) {
        if self.prefs.voice_isolation != on {
            self.prefs.voice_isolation = on;
            self.changed();
        }
    }

    pub fn set_sounds(&mut self, on: bool) {
        if self.prefs.sounds != on {
            self.prefs.sounds = on;
            self.changed();
        }
    }

    /// Someone's "User Volume" (percent, 100 unless changed).
    pub fn user_volume(&self, user: Id) -> f32 {
        self.prefs.user_volumes.get(&user.0).copied().unwrap_or(100.0)
    }

    pub fn locally_muted(&self, user: Id) -> bool {
        self.prefs.local_mutes.contains(&user.0)
    }

    pub fn soundboard_muted(&self, user: Id) -> bool {
        self.prefs.local_soundboard_mutes.contains(&user.0)
    }

    pub fn video_disabled(&self, user: Id) -> bool {
        self.prefs.disabled_videos.contains(&user.0)
    }

    /// What the call plays them at (0.0–2.0): their volume, or 0 while muted for you.
    pub fn playback_gain(&self, user: Id) -> f32 {
        if self.locally_muted(user) {
            0.0
        } else {
            self.user_volume(user) / 100.0
        }
    }
}

impl RustCord {
    /// The bitrate to send at in `channel`: its own setting, capped by its server's boost
    /// level, 64 kbit/s where it has none (DM calls).
    fn voice_bitrate(&self, guild: Option<Id>, channel: Id) -> u32 {
        let wanted = self.store.channels.get(&channel).and_then(|c| c.bitrate).unwrap_or(64_000);
        let limit = guild.and_then(|g| self.store.guilds.get(&g)).map_or(u32::MAX, |g| {
            let vip = g.guild.features.as_ref().is_some_and(|f| f.iter().any(|f| f == "VIP_REGIONS"));
            bitrate_limit(g.guild.premium_tier.unwrap_or(0), vip)
        });
        wanted.min(limit).max(8_000)
    }

    /// How loud Discord's sounds play before each sound's own level (`Cue::gain`): the
    /// output volume times Notifications → Notification Volume.
    pub fn cue_volume(&self) -> f32 {
        self.voice_ui.prefs.output_volume / 100.0 * self.prefs.notification_gain()
    }

    /// Discord's voice cue for `cue`, if sounds are on.
    pub fn voice_cue(&mut self, cue: crate::audio::Cue) {
        if self.voice_ui.prefs.sounds && self.prefs.sounds_allowed() && !self.prefs.muted_cues.iter().any(|c| c == cue.name()) {
            self.audio.cue(cue, self.cue_volume());
        }
    }

    /// CALL_CREATE / CALL_UPDATE / CALL_DELETE: a call in one of your DMs.
    pub fn call_dispatch(&mut self, name: &str, d: &Value) {
        let Some(channel) = Id::from_value(&d["channel_id"]) else { return };
        if name == "CALL_DELETE" {
            log::info!("call: the call in {channel} ended");
            self.calls.remove(&channel);
            self.dismissed_calls.remove(&channel);
            return;
        }
        // Who is already in it (CALL_CREATE carries their voice states).
        for state in d["voice_states"].as_array().into_iter().flatten() {
            self.store.voice_state_update(state);
        }
        let ringing: Vec<Id> = d["ringing"].as_array().into_iter().flatten().filter_map(Id::from_value).collect();
        let me = self.store.me_id();
        log::info!("call: {name} in {channel}, ringing {} ({})", ringing.len(), if me.is_some_and(|m| ringing.contains(&m)) { "including you" } else { "not you" });
        let region = d["region"].as_str().map(str::to_string);
        self.calls.insert(channel, DmCall { ringing, region });
    }

    /// The DM header's video call button: the call, with the camera on once
    /// you're connected (Windows only, where RustCord has a camera).
    pub fn start_dm_video_call(&mut self, channel: Id) {
        let already_in = self.voice.as_ref().is_some_and(|v| v.channel == channel);
        self.start_dm_call(channel, false);
        if self.demo {
            return;
        }
        if already_in {
            if self.camera.on.is_none() && !self.camera.pending {
                self.toggle_camera();
            }
        } else {
            self.camera_when_connected = Some(channel);
        }
    }

    /// The DM header's call button: start the call (ringing the others once your
    /// side is up unless `silent` is true), or join / show the one that's running.
    pub fn start_dm_call(&mut self, channel: Id, silent: bool) {
        if self.voice.as_ref().is_some_and(|v| v.channel == channel) {
            self.open_call_view();
            return;
        }
        if self.demo {
            self.toast(crate::i18n::tr("Voice needs a real account (this is the demo)."), true);
            return;
        }
        let running = self.calls.contains_key(&channel) || self.store.voice.get(&channel).is_some_and(|l| !l.is_empty());
        self.dismissed_calls.remove(&channel);
        if running {
            self.join_voice(channel);
            return;
        }
        if silent {
            self.ring_when_connected = None;
        }
        // As Discord's client does: ask whether the DM can be rung, then join (and ring unless silent).
        log::info!("call: asking Discord whether {channel} can be rung (silent: {silent})");
        self.call_check = Some((channel, silent));
        self.api("call-check", reqwest::Method::GET, format!("/channels/{channel}/call"), None);
    }

    /// Someone is calling: the DM whose call rings you (not one you're in or dismissed).
    pub fn incoming_call(&self) -> Option<Id> {
        let me = self.store.me_id()?;
        let in_voice = self.voice.as_ref().map(|v| v.channel);
        self.calls
            .iter()
            .filter(|(channel, call)| call.ringing.contains(&me) && in_voice != Some(**channel) && !self.dismissed_calls.contains(*channel))
            .map(|(channel, _)| *channel)
            .min()
    }

    /// Answer the call in `channel`.
    pub fn accept_call(&mut self, channel: Id) {
        self.dismissed_calls.remove(&channel);
        self.join_voice(channel);
        self.open_call_view();
    }

    /// Decline: Discord stops ringing this account (the call itself goes on).
    pub fn decline_call(&mut self, channel: Id) {
        log::info!("call: declining the call in {channel}");
        self.dismissed_calls.insert(channel);
        if crate::diagnostics::dev_var_os("RUSTCORD_DEV_CALL").is_some() {
            return;
        }
        self.api("call-stop-ringing", reqwest::Method::POST, format!("/channels/{channel}/call/stop-ringing"), Some(serde_json::json!({})));
    }

    /// A DM shows its call area: a call is running there, or you're in voice there.
    pub fn dm_call_visible(&self, channel: Id) -> bool {
        self.calls.contains_key(&channel) || self.voice.as_ref().is_some_and(|v| v.channel == channel) || self.store.voice.get(&channel).is_some_and(|l| !l.is_empty())
    }

    /// Rings the others once a call you started is connected, and keeps Discord's looping
    /// call sounds going: "ringing" while someone calls you, "calling" while you wait alone
    /// in a call that still rings somebody. Cheap; runs every frame.
    pub fn calls_tick(&mut self) {
        // Developer aid for screenshots: RUSTCORD_DEV_CALL=connected shows the Voice
        // Connected panel as if you were in a call in the open channel; incoming |
        // outgoing pretends the open DM has a call that rings you / the other person.
        // Nothing is sent, and joins stay blocked.
        if let (Ok("connected"), None, Some(channel)) = (crate::diagnostics::dev_var("RUSTCORD_DEV_CALL").as_deref(), self.voice.as_ref(), self.current_channel) {
            let now = Instant::now();
            self.voice = Some(VoiceSession {
                guild: self.current_guild,
                channel,
                gen: next_gen(),
                joined_at: now,
                attempt: 0,
                rejoin: None,
                leave_pending: false,
                up_since: Some(now),
                session_id: None,
                server: None,
                started: true,
                connected: true,
                encrypted: !self.is_stage(channel),
                secured: false,
                dropped: false,
                ping: Some(30),
                speaking: HashSet::new(),
                pings: VecDeque::new(),
                stats_open: false,
                connected_at: Some(now),
                phase: "",
                gateway_session: None,
                bitrate_sent: None,
            });
            // Combine with RUSTCORD_DEV_VIEW=guild:Rust Lounge/Hangout in the demo.
            #[cfg(debug_assertions)]
            if self.showing_call_view() && crate::diagnostics::dev_var("RUSTCORD_DEV_POPOUT").as_deref() == Ok("1") {
                self.open_call_popout(channel);
            }
        }
        if let (Ok(kind), Some(channel), Some(me)) = (crate::diagnostics::dev_var("RUSTCORD_DEV_CALL"), self.current_channel.filter(|_| self.current_guild.is_none()), self.store.me_id()) {
            if kind != "connected" && !self.calls.contains_key(&channel) && !self.dismissed_calls.contains(&channel) {
                let other = self.store.channels.get(&channel).and_then(|c| c.recipients.first().map(|u| u.id));
                let ringing = if kind == "incoming" { vec![me] } else { other.into_iter().collect() };
                self.calls.insert(channel, DmCall { ringing, region: None });
            }
        }
        if let Some(channel) = self.ring_when_connected {
            match self.voice.as_ref() {
                Some(v) if v.channel == channel && v.connected => {
                    self.ring_when_connected = None;
                    log::info!("call: ringing the others in {channel}");
                    self.api("call-ring", reqwest::Method::POST, format!("/channels/{channel}/call/ring"), Some(serde_json::json!({ "recipients": null })));
                }
                Some(v) if v.channel == channel => {}
                _ => self.ring_when_connected = None,
            }
        }
        if let Some(channel) = self.camera_when_connected {
            match self.voice.as_ref() {
                Some(v) if v.channel == channel && v.connected => {
                    self.camera_when_connected = None;
                    if self.camera.on.is_none() && !self.camera.pending {
                        self.toggle_camera();
                    }
                }
                Some(v) if v.channel == channel => {}
                _ => self.camera_when_connected = None,
            }
        }
        if let Some(answer) = self.api_take("call-check") {
            if let Some((channel, silent)) = self.call_check.take() {
                match answer {
                    Ok(v) => {
                        let ringable = v["ringable"].as_bool().unwrap_or(false);
                        log::info!("call: {channel} ringable: {ringable}, silent: {silent}");
                        self.join_voice(channel);
                        if ringable && !silent {
                            self.ring_when_connected = Some(channel);
                        } else {
                            self.ring_when_connected = None;
                        }
                    }
                    Err(e) => {
                        log::warn!("call: Discord refused the call in {channel}: {e}");
                        self.toast(crate::i18n::trf("You can't call this person: {e}", &[("e", &e)]), true);
                    }
                }
            }
        }
        if let Some(Err(e)) = self.api_take("call-ring") {
            log::warn!("call: ringing failed: {e}");
            self.toast(crate::i18n::trf("Couldn't ring: {e}", &[("e", &e)]), true);
        }
        if let Some(Err(e)) = self.api_take("call-stop-ringing") {
            log::warn!("call: declining failed: {e}");
        }
        let calling = self.voice.as_ref().is_some_and(|v| {
            v.guild.is_none() && self.calls.get(&v.channel).is_some_and(|c| !c.ringing.is_empty()) && self.store.voice.get(&v.channel).map_or(0, Vec::len) < 2
        });
        let ring = if !self.voice_ui.prefs.sounds {
            None
        } else if self.incoming_call().is_some() {
            Some(crate::audio::Cue::Ringing)
        } else if calling {
            Some(crate::audio::Cue::Calling)
        } else {
            None
        };
        // (The screenshot aid stays silent: it must not ring into a real call.)
        let ring = ring.filter(|_| crate::diagnostics::dev_var_os("RUSTCORD_DEV_CALL").is_none());
        // Notifications → Sounds: Incoming Ring, and the switch for all sounds.
        let ring = ring.filter(|c| self.prefs.sounds_allowed() && (*c != crate::audio::Cue::Ringing || self.prefs.sound_ring) && !self.prefs.muted_cues.iter().any(|m| m == c.name()));
        self.audio.set_ring(ring, self.cue_volume());
    }

    /// Every five seconds while online: what Spotify is playing goes into your
    /// presence ("Listening to Spotify"), like Discord's own client does for a
    /// connected Spotify account. Off with "Share your detected activities".
    pub fn spotify_tick(&mut self) {
        if self.demo || self.conn != crate::app::ConnState::Online || self.do_not_track() || self.spotify_at.is_some_and(|at| at.elapsed() < Duration::from_secs(5)) {
            return;
        }
        let Some(user) = self.store.me_id() else { return };
        self.spotify_at = Some(Instant::now());
        // Not "Share my activity": as in Discord's client, that hides games
        // but not Spotify, which only the connection's "Display Spotify as
        // your status" hides (the poll checks it). So GameActivityToggle can
        // hide the game and keep the music showing (#466).
        let fresh = std::mem::take(&mut self.spotify_fresh);
        self.backend.send(Command::SpotifyPoll { user, fresh });
    }

    /// What SoundCloud plays in a browser goes into your presence ("Listening
    /// to SoundCloud", see `soundcloud`) while online; off with "Share my
    /// activity", or Activity Privacy's SoundCloud switch. The backend is told
    /// when that changes and after each new session; it hears of songs itself.
    pub fn soundcloud_tick(&mut self) {
        if self.demo {
            return;
        }
        let share = self.conn == crate::app::ConnState::Online && self.sharing_activity() && self.prefs.soundcloud_status;
        if self.soundcloud_sent != Some(share) {
            self.soundcloud_sent = Some(share);
            self.backend.send(Command::SoundCloud { share });
        }
    }

    /// Discord's "Share my activity" is on, as far as is known: not until the
    /// account's settings have arrived (READY doesn't carry them), so a game
    /// already running at start-up isn't shown while the answer is on its way.
    pub fn sharing_activity(&self) -> bool {
        !self.do_not_track() && matches!(self.api_results.get("us:settings"), Some(Ok(_))) && self.discord_setting("show_current_game", true)
    }

    /// Rencord's DoNotTrack is on: nothing about your activity is looked up or shared.
    pub fn do_not_track(&self) -> bool {
        self.rencord.enabled(rencord::plugins::do_not_track::ID).is_some()
    }

    /// Let games connect for Rich Presence, as the account logged in, or stop it.
    pub fn serve_rpc(&self) {
        let Some(me) = &self.store.me else { return };
        let user = if self.do_not_track() {
            serde_json::Value::Null
        } else {
            serde_json::json!({
                "id": me.id.to_string(), "username": me.username, "discriminator": "0",
                "global_name": me.global_name, "avatar": me.avatar, "bot": false, "flags": 0,
                "premium_type": me.premium_type.unwrap_or(0),
            })
        };
        self.backend.send(Command::RpcUser(user));
    }

    /// DoNotTrack was switched: the pipe closes and what is shown goes, or
    /// both come back. (Game detection and the badge follow by themselves.)
    pub fn do_not_track_tick(&mut self) {
        let on = self.do_not_track();
        if on == self.do_not_track_was {
            return;
        }
        self.do_not_track_was = on;
        if on {
            self.rpc_activities.clear();
            // (Now, whatever `sync_rpc_presence`'s limit says.)
            self.rpc_sends.clear();
            self.backend.send(Command::HideActivities);
        }
        self.serve_rpc();
        self.sync_rpc_presence();
    }

    /// Put the games' Rich Presence in your presence, unless "Share your detected
    /// activities with others" is off. Only sends when something changed.
    ///
    /// Any program on the PC can connect and change its activity as often as it
    /// likes, and each change can mean API requests (its name, its pictures) and a
    /// presence update. So, as Discord's own client does, at most 5 updates go out
    /// in 20 seconds (a change past that goes out when the limit allows, see
    /// `rpc_tick`), with the 4 games that connected last. The game detected
    /// running is brought up to date first (`sync_detected_game`).
    pub fn sync_rpc_presence(&mut self) {
        const RPC_SENDS: usize = 5;
        const RPC_WINDOW: Duration = Duration::from_secs(20);
        const MAX_GAMES: usize = 4;
        self.sync_detected_game();
        let share = self.sharing_activity();
        let mut now: Vec<(String, serde_json::Value)> = if share { self.rpc_activities.values().rev().take(MAX_GAMES).cloned().collect() } else { Vec::new() };
        now.reverse();
        if self.rpc_sent.as_ref() == Some(&now) {
            self.rpc_due = None;
            return;
        }
        // Nothing to clear on a fresh session.
        if self.rpc_sent.is_none() && now.is_empty() {
            self.rpc_sent = Some(now);
            return;
        }
        let at = Instant::now();
        while self.rpc_sends.front().is_some_and(|sent| at.duration_since(*sent) >= RPC_WINDOW) {
            self.rpc_sends.pop_front();
        }
        if self.rpc_sends.len() >= RPC_SENDS {
            let due = self.rpc_sends[0] + RPC_WINDOW;
            self.rpc_due = Some(due);
            self.ctx.request_repaint_after(due.saturating_duration_since(at));
            return;
        }
        self.rpc_sends.push_back(at);
        self.rpc_due = None;
        self.rpc_sent = Some(now.clone());
        self.backend.send(Command::RpcActivities(now));
    }

    /// A game's change held back by `sync_rpc_presence`'s limit goes out once it's due.
    pub fn rpc_tick(&mut self) {
        if self.rpc_due.is_some_and(|due| due <= Instant::now()) {
            self.sync_rpc_presence();
        }
        // Your settings didn't load (see `sharing_activity`): ask again. (The
        // answer sets the next try, or clears it.)
        if self.conn == crate::app::ConnState::Online && self.settings_retry.is_some_and(|(at, _)| at <= Instant::now()) && !self.api_busy("us:settings") {
            self.api("us:settings", reqwest::Method::GET, "/users/@me/settings", None);
        }
    }

    /// Set someone's "User Volume" (percent); applied to the call at once, saved on `save`.
    pub fn set_user_volume(&mut self, user: Id, percent: f32, save: bool) {
        let percent = percent.clamp(0.0, 200.0);
        if (percent - 100.0).abs() < 0.5 {
            self.voice_ui.prefs.user_volumes.remove(&user.0);
        } else {
            self.voice_ui.prefs.user_volumes.insert(user.0, percent);
        }
        self.backend.send(Command::VoiceUserVolume { user, volume: self.voice_ui.playback_gain(user) });
        if save {
            self.voice_ui.changed();
        }
    }

    /// Discord's local "Mute": you stop hearing them; nobody else is affected.
    pub fn toggle_local_mute(&mut self, user: Id) {
        if !self.voice_ui.prefs.local_mutes.remove(&user.0) {
            self.voice_ui.prefs.local_mutes.insert(user.0);
        }
        self.backend.send(Command::VoiceUserVolume { user, volume: self.voice_ui.playback_gain(user) });
        self.voice_ui.changed();
    }

    /// "Mute Soundboard": their sounds stop playing for you only.
    pub fn toggle_soundboard_mute(&mut self, user: Id) {
        if !self.voice_ui.prefs.local_soundboard_mutes.remove(&user.0) {
            self.voice_ui.prefs.local_soundboard_mutes.insert(user.0);
            self.stop_user_soundboard(user);
        }
        self.voice_ui.changed();
    }

    /// "Disable Video": their camera is hidden on your screen only.
    pub fn toggle_user_video(&mut self, user: Id) {
        if !self.voice_ui.prefs.disabled_videos.remove(&user.0) {
            self.voice_ui.prefs.disabled_videos.insert(user.0);
        }
        self.camera.set_hidden(&self.voice_ui.prefs.disabled_videos);
        self.voice_ui.changed();
    }

    /// Why Discord wouldn't let you into a voice channel. It doesn't answer
    /// such a join at all: RustCord kept asking, and each try looked like
    /// being thrown out of the call.
    fn join_refused(&self, channel: Id) -> Option<&'static str> {
        let ch = self.store.channels.get(&channel)?;
        if ch.guild_id.is_some_and(|g| self.held_by_timeout(g).is_some()) {
            return Some(crate::i18n::tr("You can not chat, reply, react, or join voice channels during timeout."));
        }
        if !self.store.can_connect(ch) {
            return Some(crate::i18n::tr("You don’t have permission to join this Voice Channel."));
        }
        self.store.voice_full(ch).then(|| crate::i18n::tr("Sorry, this channel has the max number of people!"))
    }

    /// Join (or switch to) a voice channel. Clicking the channel you're
    /// already in opens the call view.
    pub fn join_voice(&mut self, channel: Id) {
        // The screenshot aid never touches the account's real voice connection.
        if crate::diagnostics::dev_var_os("RUSTCORD_DEV_CALL").is_some() {
            log::info!("voice: RUSTCORD_DEV_CALL is set; not joining {channel}");
            return;
        }
        // People you blocked or ignored are there: Discord asks first (not in
        // a server you're only previewing, which can't be joined anyway).
        let previewing = self.store.channels.get(&channel).and_then(|c| c.guild_id).is_some_and(|g| self.store.lurking.contains(&g));
        if !previewing && self.voice_warning_stops(channel) {
            return;
        }
        if self.demo {
            self.toast(crate::i18n::tr("Voice needs a real account (this is the demo)."), true);
            return;
        }
        // Rules screening first: Discord web opens the form instead.
        if self.screening_stops(self.store.channels.get(&channel).and_then(|c| c.guild_id)) {
            return;
        }
        // (Picking a voice channel is using Discord, for being away.)
        crate::presence::active();
        // (A Stage's audience sends nothing from the mic, from the start.)
        self.stage_ui_joining(channel);
        let guild = self.store.channels.get(&channel).and_then(|c| c.guild_id);
        // A server you're previewing can't be talked in (Discord's client
        // allows a lurker no Connect).
        if guild.is_some_and(|g| self.store.lurking.contains(&g)) {
            self.toast(crate::i18n::tr("You are in preview mode. Join this server to talk."), true);
            return;
        }
        if self.voice.as_ref().is_some_and(|v| v.channel == channel) {
            self.open_call_view();
            return;
        }
        if let Some(why) = self.join_refused(channel) {
            self.toast(why, true);
            return;
        }
        if self.voice.is_some() {
            // Streams belong to the channel you're leaving.
            self.end_streams();
            self.backend.send(Command::VoiceDisconnect);
        }
        self.voice = Some(VoiceSession {
            guild,
            channel,
            gen: next_gen(),
            joined_at: Instant::now(),
            attempt: 0,
            rejoin: None,
            leave_pending: false,
            up_since: None,
            session_id: None,
            server: None,
            started: false,
            connected: false,
            encrypted: false,
            secured: false,
            dropped: false,
            ping: None,
            speaking: HashSet::new(),
            pings: VecDeque::with_capacity(PING_HISTORY),
            stats_open: false,
            connected_at: None,
            phase: "",
            gateway_session: self.store.session_id.clone(),
            bitrate_sent: None,
        });
        // Who's there already isn't news to a "Leave voice?".
        self.voice_warning_watch();
        // The call's server sends its voice changes one by one from here on,
        // whichever server is open.
        if let Some(guild) = guild {
            self.backend.send(Command::SubscribeGuild(guild));
        }
        // Saved per-person volumes and local mutes ride along with every call.
        let people: HashSet<u64> = self.voice_ui.prefs.user_volumes.keys().chain(self.voice_ui.prefs.local_mutes.iter()).copied().collect();
        for user in people {
            self.backend.send(Command::VoiceUserVolume { user: Id(user), volume: self.voice_ui.playback_gain(Id(user)) });
        }
        log::info!("voice: joining channel {channel} (mute {} deaf {})", self.self_mute, self.self_deaf);
        self.backend.send(Command::VoiceState { guild, channel: Some(channel), mute: self.self_mute || self.self_deaf, deaf: self.self_deaf });
    }

    /// Show the call you're in: the voice channel's page (a DM call shows the DM).
    pub fn open_call_view(&mut self) {
        let Some((guild, channel)) = self.voice.as_ref().map(|v| (v.guild, v.channel)) else { return };
        self.current_guild = guild;
        self.select_channel(Some(channel));
    }

    /// Discord's Noise Suppression popout over Voice Connected's waveform
    /// button (web's NOISE_CANCELLATION_POPOUT): 244 px wide, 16 px in, 8 px
    /// apart: the switch (RustCord's Voice Isolation), what it does, the mic
    /// test, and what powers it. Discord's text, without its Krisp: RustCord
    /// suppresses noise with RNNoise. Closes on a click outside or Esc.
    fn noise_suppression_popout(&mut self, ctx: &egui::Context, button: Rect) {
        let t = self.theme.clone();
        let strong = bold_font(14.0);
        let mut on = self.voice_ui.prefs.voice_isolation;
        // Like Discord's, a test in the call deafens you. Undeafening ends
        // the test; a test that ends by itself undeafens you.
        let mut testing = self.voice_ui.mic_testing();
        if self.voice_ui.test_deafened && !(testing && self.self_deaf) {
            if testing {
                self.voice_ui.mic_test = None;
                testing = false;
            }
            self.end_test_deafen();
        }
        let mut toggle_test = false;
        let area = egui::Area::new(egui::Id::new(NOISE_POPOUT))
            .order(Order::Foreground)
            .pivot(Align2::CENTER_BOTTOM)
            .fixed_pos(button.center_top() - vec2(0.0, 8.0))
            .constrain(true)
            .show(ctx, |ui| {
                let shadow = egui::epaint::Shadow { offset: vec2(0.0, 4.0), blur: 12.0, spread: 0.0, color: Color32::from_black_alpha(80) };
                Frame::none().fill(t.bg_floating).rounding(4.0).stroke(Stroke::new(1.0_f32, t.border_subtle)).shadow(shadow).inner_margin(Margin::same(16.0)).show(ui, |ui| {
                    ui.set_width(244.0 - 32.0);
                    ui.spacing_mut().item_spacing.y = 8.0;
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(crate::i18n::tr("Noise Suppression")).font(crate::style::medium(16.0)).color(t.header_primary));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| crate::ui::toggle_switch(ui, &mut on, &t));
                    });
                    ui.label(RichText::new(crate::i18n::tr(NOISE_TEXT)).size(14.0).color(t.text_normal));
                    ui.label(RichText::new(crate::i18n::tr("Mic Test")).font(strong.clone()).color(t.header_primary));
                    ui.horizontal(|ui| {
                        let mut r = crate::ui::button::Button::secondary(if testing { "Stop" } else { "Test" }).size(crate::ui::button::Size::Sm).show(ui, &t);
                        if !testing && self.voice.is_some() {
                            r = r.on_hover_text(crate::i18n::tr("You'll be muted and deafened in your voice session during Mic Testing."));
                        }
                        toggle_test = r.clicked();
                        let meter = self.voice_ui.test_meter(ui.input(|i| i.stable_dt));
                        crate::ui::mic_meter(ui, meter, self.voice_ui.prefs.meter_mark(), ui.available_width());
                    });
                    if let Some(e) = self.voice_ui.mic_test.as_ref().and_then(|m| m.error()) {
                        ui.label(RichText::new(crate::i18n::tr(e)).size(12.0).color(t.danger));
                    }
                    ui.label(RichText::new(crate::i18n::tr("Powered by")).font(strong.clone()).color(t.header_primary));
                    ui.label(RichText::new("RNNoise").size(14.0).color(t.text_normal));
                });
            });
        if testing {
            ctx.request_repaint_after(Duration::from_millis(33));
        }
        if on != self.voice_ui.prefs.voice_isolation {
            self.voice_ui.set_voice_isolation(on);
        }
        if toggle_test {
            if testing {
                self.stop_popout_mic_test();
            } else {
                if self.voice.is_some() && !self.self_deaf {
                    self.toggle_self_deaf();
                    self.voice_ui.test_deafened = true;
                }
                self.voice_ui.toggle_mic_test();
            }
        }
        // (A click on the button itself toggles it there.)
        let on_button = ctx.input(|i| i.pointer.interact_pos()).is_some_and(|p| button.contains(p));
        if (area.response.clicked_elsewhere() && !on_button) || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.close_noise_popout();
        }
    }

    /// Whether the Noise Suppression popout is open.
    fn noise_popout_open(&self) -> bool {
        self.ctx.data(|d| d.get_temp::<bool>(egui::Id::new(NOISE_POPOUT)).unwrap_or(false))
    }

    /// Close the Noise Suppression popout; its mic test stops with it.
    fn close_noise_popout(&mut self) {
        self.ctx.data_mut(|d| d.remove::<bool>(egui::Id::new(NOISE_POPOUT)));
        self.stop_popout_mic_test();
    }

    /// Stop the popout's mic test, undeafening you if it deafened you.
    fn stop_popout_mic_test(&mut self) {
        self.voice_ui.mic_test = None;
        self.end_test_deafen();
    }

    /// Undeafen you if the popout's mic test deafened you (and you still are).
    fn end_test_deafen(&mut self) {
        if std::mem::take(&mut self.voice_ui.test_deafened) && self.voice.is_some() && self.self_deaf {
            self.toggle_self_deaf();
        }
    }

    pub fn leave_voice(&mut self) {
        self.stage_ui_joining_none();
        // The Noise Suppression popout and its mic test go with the call
        // (you stay deafened if the test deafened you, as in Discord).
        if self.noise_popout_open() || self.voice_ui.test_deafened {
            self.ctx.data_mut(|d| d.remove::<bool>(egui::Id::new(NOISE_POPOUT)));
            self.voice_ui.mic_test = None;
            self.voice_ui.test_deafened = false;
        }
        self.ring_when_connected = None;
        self.camera_when_connected = None;
        self.end_streams();
        let Some(v) = self.voice.take() else { return };
        self.voice_warning_watch();
        if crate::diagnostics::dev_var_os("RUSTCORD_DEV_CALL").is_some() {
            return;
        }
        // (Leaving one is too.)
        crate::presence::active();
        log::info!("voice: leaving channel {}", v.channel);
        self.voice_cue(crate::audio::Cue::Leave);
        self.backend.send(Command::VoiceDisconnect);
        self.backend.send(Command::VoiceState { guild: v.guild, channel: None, mute: self.self_mute || self.self_deaf, deaf: self.self_deaf });
    }

    /// Mute / deafen changed in the user panel.
    pub fn voice_mute_changed(&mut self) {
        // Kept for the next start, also outside a call.
        if (self.prefs.self_mute, self.prefs.self_deaf) != (self.self_mute, self.self_deaf) {
            self.prefs.self_mute = self.self_mute;
            self.prefs.self_deaf = self.self_deaf;
            self.save_prefs();
        }
        if self.voice.is_some() {
            // Deafening mutes too, as in Discord's own voice states.
            log::info!("voice: self mute {} deaf {}", self.self_mute || self.self_deaf, self.self_deaf);
            self.backend.send(Command::VoiceSelfState { mute: self.self_mute || self.self_deaf, deaf: self.self_deaf });
        }
    }

    /// A moderator's Server Mute / Server Deafen on you in the call you're in:
    /// (muted, deafened). Discord shows them on your own buttons too.
    pub fn server_muted_me(&self) -> (bool, bool) {
        let f = self.voice.as_ref().zip(self.store.me_id()).map(|(v, me)| self.store.voice_flags_in(v.channel, me)).unwrap_or_default();
        (f.server_mute || f.server_deaf, f.server_deaf)
    }

    /// The mic button (user panel, call view): unmuting while deafened
    /// undeafens too, like Discord.
    pub fn toggle_self_mute(&mut self) {
        if self.self_deaf {
            self.self_deaf = false;
            self.self_mute = false;
            self.voice_cue(crate::audio::Cue::Undeafen);
        } else {
            self.self_mute = !self.self_mute;
            self.voice_cue(if self.self_mute { crate::audio::Cue::Mute } else { crate::audio::Cue::Unmute });
        }
        self.voice_mute_changed();
    }

    pub fn toggle_self_deaf(&mut self) {
        self.self_deaf = !self.self_deaf;
        self.voice_cue(if self.self_deaf { crate::audio::Cue::Deafen } else { crate::audio::Cue::Undeafen });
        self.voice_mute_changed();
    }

    /// VOICE_STATE_UPDATE / VOICE_SERVER_UPDATE: your side of the call.
    pub fn voice_dispatch(&mut self, name: &str, d: &Value) {
        let me = self.store.me_id();
        let my_session = self.store.session_id.clone();
        let mut moved = false;
        let Some(v) = self.voice.as_mut() else { return };
        match name {
            "VOICE_STATE_UPDATE" if Id::from_value(&d["user_id"]) == me => {
                match own_voice_state(v.guild, v.channel, v.session_id.is_some(), my_session.as_deref(), d) {
                    OwnState::Ignore => return,
                    OwnState::OtherDevice { joined } => {
                        if joined && (v.connected || v.dropped) {
                            // Joined voice elsewhere: Discord moves the call there (like the official app).
                            log::info!("voice: joined on another device; leaving here");
                            self.backend.send(Command::VoiceDisconnect);
                            self.voice = None;
                            self.toast(crate::i18n::tr("You joined voice on another device."), false);
                        }
                        return;
                    }
                    // RustCord's own leave during a rejoin: not the end of the call.
                    OwnState::Gone if v.leave_pending => {
                        v.leave_pending = false;
                        if let Some(r) = v.rejoin.as_mut() {
                            r.departed = true;
                        }
                        return;
                    }
                    // Disconnected by a moderator, or left elsewhere.
                    OwnState::Gone => {
                        self.backend.send(Command::VoiceDisconnect);
                        self.voice = None;
                        self.voice_cue(crate::audio::Cue::Leave);
                        return;
                    }
                    OwnState::In(c) => {
                        // Moved to another channel by someone: Discord's "moved" sound.
                        if v.channel != c {
                            // A Stage's connection may lack end-to-end encryption, which
                            // the new channel needs: it gets one of its own.
                            if v.connected && !v.encrypted {
                                v.connected = false;
                            }
                            moved = v.connected_at.is_some();
                            v.channel = c;
                            v.speaking.clear();
                            // A connection still being set up was for the old channel.
                            v.started &= v.connected;
                        }
                        if let Some(s) = d["session_id"].as_str() {
                            if v.session_id.is_none() {
                                log::info!("voice: own voice state after {} ms", v.joined_at.elapsed().as_millis());
                            }
                            v.session_id = Some(s.to_string());
                        }
                    }
                }
            }
            "VOICE_SERVER_UPDATE" => {
                let ours = Id::from_value(&d["guild_id"]).map_or(v.guild.is_none(), |g| Some(g) == v.guild);
                if !ours {
                    return;
                }
                // A null endpoint means "wait for the next one".
                if let (Some(token), Some(endpoint)) = (d["token"].as_str(), d["endpoint"].as_str()) {
                    log::info!("voice: voice server {} after {} ms", endpoint_name(endpoint), v.joined_at.elapsed().as_millis());
                    v.server = Some((token.to_string(), endpoint.to_string()));
                    v.started = false;
                } else {
                    log::info!("voice: voice server update without an endpoint (waiting for the next one)");
                }
            }
            _ => return,
        }
        if moved {
            if let Some(channel) = self.voice.as_ref().map(|v| v.channel) {
                log::info!("voice: moved to channel {channel}");
                self.backend.send(Command::VoiceMoved(channel));
            }
            self.end_streams();
            self.voice_cue(crate::audio::Cue::UserMoved);
        }
        self.maybe_start_call();
    }

    fn maybe_start_call(&mut self) {
        let Some(user) = self.store.me_id() else { return };
        let stage = self.voice.as_ref().is_some_and(|v| self.is_stage(v.channel));
        let Some(v) = self.voice.as_mut() else { return };
        if v.started {
            return;
        }
        if v.rejoin.is_some() {
            return;
        }
        let (Some(session_id), Some((token, endpoint))) = (v.session_id.clone(), v.server.clone()) else { return };
        v.started = true;
        v.connected = false;
        v.dropped = false;
        // The join timeout counts from this connection attempt (a voice server move
        // mid-call starts a new one).
        v.joined_at = Instant::now();
        // A new generation: the call it replaces (voice server move) ends quietly.
        v.gen = next_gen();
        // (Not only once it says it is encrypted: a move to a Stage may come first.)
        v.secured |= !stage;
        let server = v.guild.unwrap_or(v.channel);
        log::info!("voice: connecting to {} (call {}, {} ms after the join)", endpoint_name(&endpoint), v.gen, v.joined_at.elapsed().as_millis());
        self.backend.send(Command::VoiceConnect { gen: v.gen, user, session_id, token, endpoint, server, channel: v.channel, stage, encrypted_before: v.secured });
    }

    /// The call dropped (or never came up): rejoin automatically, waiting a little longer
    /// each time; after `REJOIN_BACKOFF.len()` tries in a row, give up and say why.
    fn schedule_rejoin(&mut self, why: String) {
        let Some(v) = self.voice.as_mut() else { return };
        if v.attempt >= REJOIN_BACKOFF.len() {
            log::warn!("voice: giving up after {} rejoins: {why}", v.attempt);
            self.toast(crate::i18n::trf("Couldn't reconnect to voice: {why}", &[("why", &crate::i18n::tr(&why))]), true);
            self.leave_voice();
            return;
        }
        let wait = REJOIN_BACKOFF[v.attempt];
        v.attempt += 1;
        let streaming = self.go_live.is_some() || !self.watching.is_empty();
        let Some(v) = self.voice.as_mut() else { return };
        log::info!("voice: rejoin {} in {:?}: {why}", v.attempt, wait);
        // Stop the old call; its late events belong to an old generation.
        v.gen = next_gen();
        v.started = false;
        v.connected = false;
        v.dropped = false;
        v.session_id = None;
        v.server = None;
        v.speaking.clear();
        v.rejoin = Some(Rejoin { due: Instant::now() + wait, left_at: None, departed: false, why });
        self.backend.send(Command::VoiceDisconnect);
        // Streams ride on the call: they end with it (rejoin, then share again).
        if streaming {
            self.end_streams();
            self.toast(crate::i18n::tr("Voice reconnecting: the stream stopped."), false);
        }
    }

    /// A new gateway session (READY after the old one expired) took the voice
    /// session with it: rejoin the channel you were in.
    pub fn voice_after_ready(&mut self) {
        // Already in voice from another device (or an earlier session)?
        if let Some(me) = self.store.me_id() {
            if let Some((ch, _)) = self.store.voice.iter().find(|(_, users)| users.contains(&me)) {
                log::info!("voice: this account is in voice elsewhere (channel {ch})");
            }
        }
        let Some(v) = self.voice.as_mut() else { return };
        if v.rejoin.is_some() || !voice_session_changed(&mut v.gateway_session, self.store.session_id.as_deref()) {
            return;
        }
        // Not a failure of the call itself: don't spend the backoff on it.
        v.attempt = v.attempt.saturating_sub(1);
        self.schedule_rejoin(crate::i18n::tr("the connection to Discord was renewed").into());
    }

    /// Drives rejoins and the join timeout; cheap, runs every frame.
    pub fn voice_tick(&mut self) {
        let now = Instant::now();
        // Send at the channel's bitrate, as Discord clients do; it can change mid-call.
        if let Some(v) = self.voice.as_ref() {
            let bitrate = self.voice_bitrate(v.guild, v.channel);
            if v.bitrate_sent != Some(bitrate) {
                self.backend.send(Command::VoiceBitrate(bitrate));
                if let Some(v) = self.voice.as_mut() {
                    v.bitrate_sent = Some(bitrate);
                }
            }
        }
        let mut wake: Option<Duration> = None;
        let mut timed_out = false;
        let mut unheard = false;
        if let Some(v) = self.voice.as_mut() {
            if let Some(r) = v.rejoin.as_mut() {
                match r.left_at {
                    None if now >= r.due => {
                        r.left_at = Some(now);
                        v.leave_pending = true;
                        self.backend.send(Command::VoiceState { guild: v.guild, channel: None, mute: self.self_mute || self.self_deaf, deaf: self.self_deaf });
                        wake = Some(Duration::from_millis(200));
                    }
                    None => wake = Some(r.due - now),
                    Some(at) if r.departed || now >= at + LEAVE_WAIT => {
                        log::info!("voice: rejoining ({})", r.why);
                        v.rejoin = None;
                        v.joined_at = now;
                        self.backend.send(Command::VoiceState { guild: v.guild, channel: Some(v.channel), mute: self.self_mute || self.self_deaf, deaf: self.self_deaf });
                        wake = Some(Duration::from_millis(500));
                    }
                    Some(_) => wake = Some(Duration::from_millis(200)),
                }
            } else if v.dropped {
                if now >= v.joined_at + MOVE_WAIT {
                    unheard = true;
                } else {
                    wake = Some(v.joined_at + MOVE_WAIT - now);
                }
            } else if !v.connected {
                if now >= v.joined_at + JOIN_TIMEOUT {
                    timed_out = true;
                } else {
                    wake = Some(v.joined_at + JOIN_TIMEOUT - now);
                }
            } else if v.attempt > 0 && v.up_since.is_some_and(|at| now >= at + STABLE_AFTER) {
                v.attempt = 0;
            }
        }
        if unheard {
            self.toast(crate::i18n::trf("Voice disconnected: {r}", &[("r", &"Discord disconnected this device from the call")]), true);
            self.leave_voice();
        }
        if timed_out {
            let why = match self.voice.as_ref() {
                Some(v) if v.session_id.is_none() => crate::i18n::tr("Discord didn't answer the join (no permission, or the channel is full?)"),
                Some(v) if v.server.is_none() => crate::i18n::tr("Discord didn't assign a voice server"),
                _ => crate::i18n::tr("the voice server didn't answer"),
            };
            self.schedule_rejoin(why.to_string());
            wake = Some(Duration::from_millis(500));
        }
        if let Some(w) = wake {
            self.ctx.request_repaint_after(w.max(Duration::from_millis(16)));
        }
    }

    pub fn on_voice_event(&mut self, gen: u64, e: voice::VoiceEvent) {
        let Some(v) = self.voice.as_mut() else { return };
        // A call RustCord already replaced or stopped.
        if gen != v.gen {
            return;
        }
        match e {
            voice::VoiceEvent::Connected { encrypted } => {
                log::info!("voice: connected (call {gen}) {} ms after the join", v.joined_at.elapsed().as_millis());
                v.connected = true;
                v.encrypted = encrypted;
                v.secured |= encrypted;
                let first = v.connected_at.is_none();
                v.connected_at.get_or_insert_with(Instant::now);
                v.up_since = Some(Instant::now());
                if first {
                    self.voice_cue(crate::audio::Cue::Join);
                    self.entrance_sound();
                }
            }
            voice::VoiceEvent::Speaking { user_id, speaking } => {
                // (Talking in a call is using Discord, for being away.)
                if speaking && self.store.me_id().is_some_and(|me| me.0 == user_id) {
                    crate::presence::active();
                }
                if speaking {
                    v.speaking.insert(user_id);
                } else {
                    v.speaking.remove(&user_id);
                }
            }
            voice::VoiceEvent::Ping(ms) => {
                v.ping = Some(ms);
                if v.pings.len() >= PING_HISTORY {
                    v.pings.pop_front();
                }
                v.pings.push_back((Instant::now(), ms));
            }
            voice::VoiceEvent::Progress(phase) => {
                log::info!("voice: {phase} (call {gen}, {} ms after the join)", v.joined_at.elapsed().as_millis());
                v.phase = phase;
            }
            voice::VoiceEvent::NoSound => self.toast(crate::i18n::tr("This call has no sound: your speakers couldn't be opened"), true),
            // Others coming and going, once you're in (the roster at join time is silent).
            // (Discord stays quiet in channels of more than 25 people.)
            voice::VoiceEvent::UserJoined(_) | voice::VoiceEvent::UserLeft(_) if v.connected => {
                let people = self.store.voice.get(&v.channel).map_or(0, Vec::len);
                if people <= 25 {
                    self.voice_cue(if matches!(e, voice::VoiceEvent::UserJoined(_)) { crate::audio::Cue::UserJoin } else { crate::audio::Cue::UserLeave });
                }
            }
            voice::VoiceEvent::UserJoined(_) | voice::VoiceEvent::UserLeft(_) => {}
            voice::VoiceEvent::Disconnected { reason } => {
                log::info!("voice: disconnected ({reason:?}, call {gen})");
                match reason {
                    // RustCord stopped it itself.
                    None => {}
                    // Close 4014: moved or disconnected by a moderator, or the channel was
                    // deleted. Send nothing, as Discord's client: a move brings a new voice
                    // server, anything else a voice state with no channel.
                    Some(r) if wait_for_voice_update(&r) => {
                        v.started = false;
                        v.connected = false;
                        v.dropped = true;
                        v.server = None;
                        v.speaking.clear();
                        v.joined_at = Instant::now();
                    }
                    // Discord ended this device's call on purpose (rate limited): don't fight it.
                    Some(r) if r.contains("disconnected this device") => {
                        let channel = v.channel;
                        self.voice = None;
                        self.voice_cue(crate::audio::Cue::Leave);
                        self.toast(crate::i18n::trf("Voice disconnected: {r}", &[("r", &r)]), true);
                        let guild = self.store.channels.get(&channel).and_then(|c| c.guild_id);
                        self.backend.send(Command::VoiceState { guild, channel: None, mute: self.self_mute || self.self_deaf, deaf: self.self_deaf });
                    }
                    // A failure that a rejoin can't fix (the channel can't be joined the way
                    // RustCord joins calls): say so at once instead of retrying for a minute.
                    Some(r) if permanent_failure(&r) => {
                        log::warn!("voice: not retrying: {r}");
                        self.toast(crate::i18n::trf("Couldn't join voice: {why}", &[("why", &explain_failure(&r))]), true);
                        self.leave_voice();
                    }
                    // Everything else (server restart, timeouts, network change…): rejoin.
                    Some(r) => self.schedule_rejoin(r),
                }
            }
        }
    }

    /// Is `user` talking in the call you're in?
    pub fn is_speaking(&self, user: Id) -> bool {
        self.voice.as_ref().is_some_and(|v| v.speaking.contains(&user.0))
    }

    /// When Rencord's CallTimer counts from: the call's connection, while
    /// it's up and the plugin is on (the panel is a line taller then).
    pub fn call_timer_since(&self) -> Option<Instant> {
        self.rencord.enabled(rencord::plugins::ui_plugins::CALL_TIMER_ID)?;
        self.voice.as_ref().filter(|v| v.connected)?.connected_at
    }

    /// Discord's "Voice Connected" box: status (hover for the ping, click for
    /// the connection stats), channel / server (click for the call view),
    /// voice isolation and disconnect. Returns true if it drew something.
    /// The rows stack with no gaps of their own: [`VOICE_PANEL_H`] adds them up.
    pub fn voice_panel(&mut self, ui: &mut Ui, t: &Theme) -> bool {
        let Some(v) = self.voice.as_ref() else { return false };
        ui.spacing_mut().item_spacing.y = 0.0;
        let (connected, ping, stats_open) = (v.connected, v.ping, v.stats_open);
        let rejoining = v.rejoin.is_some() || v.attempt > 0 && !connected;
        let channel = self.store.channels.get(&v.channel).map(crate::store::Store::channel_label).unwrap_or_default();
        // Discord: "channel / server", and for a DM call just "@name".
        let place_line = match v.guild.and_then(|g| self.store.guilds.get(&g)) {
            Some(g) => format!("{channel} / {}", g.guild.name),
            None => format!("@{channel}"),
        };
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::hover());
        let phase = v.phase;
        let (label, color) = if connected {
            (crate::i18n::tr("Voice Connected"), ping_color(ping))
        } else if rejoining {
            (crate::i18n::tr("Reconnecting…"), VOICE_YELLOW)
        } else if phase == "securing" {
            (crate::i18n::tr("Securing…"), VOICE_YELLOW)
        } else {
            (crate::i18n::tr("RTC Connecting…"), VOICE_YELLOW)
        };
        let bold = bold_font(14.0);
        let label_w = ui.painter().layout_no_wrap(label.into(), bold.clone(), color).size().x;
        let status = Rect::from_min_size(pos2(rect.left(), rect.top() + 1.0), vec2(label_w + 30.0, 22.0));
        let sresp = ui.interact(status, egui::Id::new("voice_status"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        if sresp.hovered() || stats_open {
            ui.painter().rect_filled(status, 4.0, t.bg_hover);
        }
        ui.painter().text(pos2(status.left() + 12.0, status.center().y), Align2::CENTER_CENTER, SIGNAL, icon_font(13.0), color);
        ui.painter().text(pos2(status.left() + 24.0, status.center().y), Align2::LEFT_CENTER, label, bold, color);
        // Rencord's CallTimer (Vencord's): how long you've been in the call,
        // on a line of its own under the channel.
        let call_time = self.call_timer_since().zip(self.rencord.enabled(rencord::plugins::ui_plugins::CALL_TIMER_ID)).map(|(at, p)| {
            rencord::plugins::ui_plugins::call_time(at.elapsed().as_secs(), p.settings.text("format") == "human")
        });
        let tip = match ping {
            Some(ms) => format!("{ms} ms"),
            None => crate::i18n::tr("Measuring ping…").into(),
        };
        let sresp = if stats_open { sresp } else { sresp.on_hover_text(tip) };
        let toggle_stats = sresp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked();
        // Channel / server: opens the call view.
        let line = Rect::from_min_max(pos2(rect.left(), rect.top() + 24.0), pos2(rect.right() - 76.0, rect.bottom()));
        let lresp = ui.interact(line, egui::Id::new("voice_channel_line"), Sense::click());
        let fg = if lresp.hovered() { t.interactive_hover } else { t.text_muted };
        let p = ui.painter_at(line);
        let text = p.text(pos2(line.left() + 6.0, line.center().y), Align2::LEFT_CENTER, place_line, FontId::proportional(12.5), fg);
        if lresp.hovered() {
            p.hline(text.x_range(), text.bottom() - 1.0, Stroke::new(1.0_f32, fg));
        }
        let open_view = lresp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(crate::i18n::tr("Open the call")).clicked();
        // Voice isolation, then hang up.
        let iso_on = self.voice_ui.prefs.voice_isolation;
        let iso = Rect::from_center_size(pos2(rect.right() - 52.0, rect.center().y), vec2(32.0, 32.0));
        let iresp = ui.interact(iso, egui::Id::new("voice_isolation_toggle"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        if iresp.hovered() {
            ui.painter().rect_filled(iso, 6.0, t.bg_hover);
        }
        let ic = if iresp.hovered() { t.header_primary } else { t.interactive_normal };
        ui.painter().text(iso.center(), Align2::CENTER_CENTER, WAVEFORM, icon_font(16.0), ic);
        if !iso_on {
            ui.painter().line_segment([iso.center() + vec2(-8.0, -8.0), iso.center() + vec2(8.0, 8.0)], Stroke::new(2.0_f32, ic));
        }
        // Discord's Noise Suppression popout (no tooltip while it's open).
        let popout = self.noise_popout_open();
        crate::ui::a11y(&iresp, egui::WidgetType::Button, crate::i18n::tr("Noise Suppression"));
        let iresp = if popout { iresp } else { iresp.on_hover_text(crate::i18n::tr("Noise Suppression")) };
        if iresp.clicked() {
            if popout {
                self.close_noise_popout();
            } else {
                self.ctx.data_mut(|d| d.insert_temp(egui::Id::new(NOISE_POPOUT), true));
            }
        }
        if self.noise_popout_open() {
            self.noise_suppression_popout(ui.ctx(), iso);
        }
        let hang = Rect::from_center_size(pos2(rect.right() - 18.0, rect.center().y), vec2(32.0, 32.0));
        let resp = ui.interact(hang, egui::Id::new("voice_hangup"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        crate::ui::a11y(&resp, egui::WidgetType::Button, crate::i18n::tr("Disconnect"));
        if resp.hovered() {
            ui.painter().rect_filled(hang, 6.0, t.bg_hover);
        }
        ui.painter().text(hang.center(), Align2::CENTER_CENTER, HANG_UP, icon_font(17.0), if resp.hovered() { t.header_primary } else { t.interactive_normal });
        if resp.on_hover_text(crate::i18n::tr("Disconnect")).clicked() {
            self.leave_voice();
            return true;
        }
        if let Some(time) = call_time {
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), CALL_TIMER_LINE), Sense::hover());
            ui.painter().text(pos2(row.left() + 6.0, row.center().y), Align2::LEFT_CENTER, format!("Connected for {time}"), FontId::monospace(12.0), t.text_muted);
            ui.ctx().request_repaint_after(Duration::from_secs(1));
        }
        // Discord's row of call buttons under it: camera, Share Your Screen and the
        // Soundboard (Activities aren't in RustCord, so they aren't shown).
        ui.add_space(7.0);
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
        let w = (row.width() - 16.0) / 3.0;
        let cam = Rect::from_min_size(row.min, vec2(w, 32.0));
        let cr = ui.interact(cam, egui::Id::new("voice_panel_camera"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        let cam_on = self.camera.on.is_some();
        let cam_ready = self.voice.as_ref().is_some_and(|v| v.connected);
        let fill = if cam_on { VOICE_GREEN } else { crate::ui::soundboard::button_fill(self.camera.pending, cr.hovered(), t) };
        ui.painter().rect_filled(cam, 8.0, fill);
        ui.painter().rect_stroke(cam, 8.0, Stroke::new(1.0_f32, rgba(151, 151, 159, 10)));
        let fg = if cam_on { Color32::WHITE } else if cam_ready { t.header_primary } else { t.text_muted };
        ui.painter().text(cam.center(), Align2::CENTER_CENTER, crate::camera::CAMERA, icon_font(18.0), fg);
        let tip = if cam_on { "Turn Off Camera" } else if self.camera.pending { "Starting your camera…" } else if cam_ready { "Turn On Camera" } else { "Turn On Camera (once you're connected)" };
        let tip = crate::i18n::tr(tip);
        crate::ui::a11y(&cr, egui::WidgetType::Button, tip);
        let camera_clicked = cr.on_hover_text(tip).clicked() && cam_ready;
        let live = self.go_live.is_some();
        let can_share = live || self.can_go_live();
        let share = Rect::from_min_size(pos2(cam.right() + 8.0, row.top()), vec2(w, 32.0));
        let sr = ui.interact(share, egui::Id::new("voice_panel_share"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        let fill = if live { crate::golive::LIVE_RED } else { crate::ui::soundboard::button_fill(false, sr.hovered(), t) };
        ui.painter().rect_filled(share, 8.0, fill);
        ui.painter().rect_stroke(share, 8.0, Stroke::new(1.0_f32, rgba(151, 151, 159, 10)));
        let fg = if live { Color32::WHITE } else if can_share { t.header_primary } else { t.text_muted };
        ui.painter().text(share.center(), Align2::CENTER_CENTER, crate::golive::SCREEN, icon_font(18.0), fg);
        let tip = if live {
            "Stop Streaming"
        } else if can_share {
            "Share Your Screen"
        } else if self.golive_ui.picking.is_some() {
            "Waiting for your desktop's screen picker…"
        } else {
            "Share Your Screen (once you're connected)"
        };
        // (Named after what it does now: "Stop Streaming" while live.)
        let tip = crate::i18n::tr(tip);
        crate::ui::a11y(&sr, egui::WidgetType::Button, tip);
        let share_clicked = sr.on_hover_text(tip).clicked();
        let sb = Rect::from_min_size(pos2(share.right() + 8.0, row.top()), vec2(w, 32.0));
        let br = ui.interact(sb, egui::Id::new("voice_panel_soundboard"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        crate::ui::a11y(&br, egui::WidgetType::Button, crate::i18n::tr("Open Soundboard"));
        let sb_open = self.soundboard_open();
        ui.painter().rect_filled(sb, 8.0, crate::ui::soundboard::button_fill(sb_open, br.hovered(), t));
        ui.painter().rect_stroke(sb, 8.0, Stroke::new(1.0_f32, rgba(151, 151, 159, 10)));
        ui.painter().text(sb.center(), Align2::CENTER_CENTER, crate::ui::soundboard::SOUNDBOARD, icon_font(18.0), t.header_primary);
        self.soundboard_anchor(sb);
        // (Where Ctrl + Shift + B opens it.)
        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::new(crate::ui::soundboard::BUTTON_RECT), sb));
        if br.on_hover_text(crate::i18n::tr("Open Soundboard")).clicked() {
            self.toggle_soundboard(sb);
        }
        if share_clicked {
            // Watching streams: Discord's menu with "Stop Watching — name" for each.
            if self.offers_stop_watching() {
                self.toggle_voice_menu(crate::ui::voice_menu::VoiceMenuKind::ManageStreams, share);
            } else if live {
                self.stop_go_live();
            } else {
                self.open_share_picker();
            }
        }
        self.voice_menu_anchor(crate::ui::voice_menu::VoiceMenuKind::ManageStreams, share);
        if camera_clicked {
            self.toggle_camera();
        }
        if open_view {
            self.open_call_view();
        }
        if let Some(v) = self.voice.as_mut() {
            if toggle_stats {
                v.stats_open = !v.stats_open;
            }
            if v.stats_open {
                self.voice_stats_popover(ui.ctx(), t, rect, status);
            }
        }
        true
    }

    /// Discord's connection stats (click "Voice Connected"): ping over the last
    /// minutes, the voice server, average / last ping and the encryption.
    fn voice_stats_popover(&mut self, ctx: &egui::Context, t: &Theme, panel: Rect, status: Rect) {
        let Some(v) = self.voice.as_ref() else { return };
        let pings: Vec<(Instant, u32)> = v.pings.iter().copied().collect();
        let server = v.server.as_ref().map(|(_, e)| endpoint_name(e)).filter(|s| !s.is_empty());
        let (connected, encrypted, last) = (v.connected, v.encrypted, v.ping);
        let average = (!pings.is_empty()).then(|| pings.iter().map(|(_, ms)| u64::from(*ms)).sum::<u64>() / pings.len() as u64);
        let area = egui::Area::new(egui::Id::new("voice_stats"))
            .order(Order::Foreground)
            .pivot(Align2::LEFT_BOTTOM)
            .fixed_pos(pos2(panel.left() - 6.0, panel.top() - 14.0))
            .sized_off_screen(ctx)
            .show(ctx, |ui| {
                Frame::none()
                    .fill(t.bg_floating)
                    .rounding(10.0)
                    .stroke(Stroke::new(1.0_f32, t.border_subtle))
                    .shadow(egui::epaint::Shadow { offset: vec2(0.0, 6.0), blur: 20.0, spread: 0.0, color: Color32::from_black_alpha(120) })
                    .inner_margin(Margin::same(12.0))
                    .show(ui, |ui| {
                        ui.set_width(276.0);
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ping_graph(ui, t, &pings);
                        ui.add_space(10.0);
                        let title = server.unwrap_or_else(|| crate::i18n::tr("Voice server").into());
                        ui.label(RichText::new(title).font(bold_font(15.0)).color(t.header_primary));
                        ui.add_space(2.0);
                        let ms = |v: Option<u64>| v.map_or_else(|| "–".to_string(), |v| format!("{v} ms"));
                        for (name, value) in [(crate::i18n::tr("Average ping"), ms(average)), (crate::i18n::tr("Last ping"), ms(last.map(u64::from)))] {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                ui.label(RichText::new(crate::i18n::trf("{name}:", &[("name", &name)])).size(13.0).color(t.text_muted));
                                ui.label(RichText::new(value).size(13.0).color(t.text_normal));
                            });
                        }
                        ui.add_space(6.0);
                        ui.add(egui::Label::new(RichText::new(crate::i18n::tr("You may notice delayed audio at 250 ms or higher. If it doesn't settle, disconnect and join again.")).size(12.0).color(t.text_muted)).wrap());
                        ui.add_space(8.0);
                        let y = ui.cursor().top();
                        ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0_f32, t.border_subtle));
                        ui.add_space(8.0);
                        let (glyph_color, title, sub) = if connected && !encrypted {
                            (t.text_muted, crate::i18n::tr("Voice Connected"), crate::i18n::tr(STAGE_NOT_ENCRYPTED))
                        } else if connected {
                            (VOICE_GREEN, crate::i18n::tr("Secure Connection"), crate::i18n::tr("End-to-end encrypted (DAVE): only people in the call can hear it."))
                        } else {
                            (t.text_muted, crate::i18n::tr("Securing connection…"), crate::i18n::tr("Setting up end-to-end encryption (DAVE)."))
                        };
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            ui.label(RichText::new(LOCK).font(icon_font(13.0)).color(glyph_color));
                            ui.label(RichText::new(title).size(13.0).color(glyph_color));
                        });
                        ui.add(egui::Label::new(RichText::new(sub).size(12.0).color(t.text_muted)).wrap());
                    });
            });
        // Click elsewhere or Escape closes it (the status line toggles it itself).
        let outside = ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !area.response.rect.contains(p) && !status.contains(p)));
        if outside || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            if let Some(v) = self.voice.as_mut() {
                v.stats_open = false;
            }
        }
    }
}

/// Ping over the last five minutes: a green line with a soft fill, ms on the
/// right, clock times underneath.
fn ping_graph(ui: &mut Ui, t: &Theme, pings: &[(Instant, u32)]) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 104.0), Sense::hover());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 8.0, t.bg_tertiary);
    let plot = Rect::from_min_max(rect.min + vec2(10.0, 10.0), rect.max - vec2(30.0, 22.0));
    let small = FontId::proportional(10.5);
    let peak = pings.iter().map(|(_, ms)| *ms).max().unwrap_or(0);
    // A round top: 20, 40, 60, 80, 100, 150, 200, 300, 400, 500, 1000…
    let top = [20u32, 40, 60, 80, 100, 150, 200, 300, 400, 500, 1000, 2000, 5000].into_iter().find(|v| *v >= peak).unwrap_or(peak.max(1));
    for (frac, value) in [(0.0, 0), (0.5, top / 2), (1.0, top)] {
        let y = plot.bottom() - frac * plot.height();
        p.hline(plot.x_range(), y, Stroke::new(1.0_f32, t.border_subtle));
        p.text(pos2(rect.right() - 8.0, y), Align2::RIGHT_CENTER, value.to_string(), small.clone(), t.text_muted);
    }
    let now = Instant::now();
    let window = GRAPH_WINDOW.as_secs_f32();
    let x_at = |ago: f32| plot.right() - ago / window * plot.width();
    // Every other whole minute under the graph, in the app's clock format.
    let wall = chrono::Local::now();
    let into_minute = f32::from(chrono::Timelike::second(&wall) as u8);
    for k in 0..5 {
        let ago = into_minute + 60.0 * k as f32;
        let x = x_at(ago);
        if x < plot.left() + 20.0 {
            break;
        }
        let at = wall - chrono::Duration::seconds(ago as i64);
        if chrono::Timelike::minute(&at) % 2 != 0 || x > plot.right() - 16.0 {
            continue;
        }
        let label = crate::dates::format(&at, crate::dates::Format::Time);
        p.text(pos2(x, plot.bottom() + 11.0), Align2::CENTER_CENTER, label, small.clone(), t.text_muted);
    }
    let points: Vec<egui::Pos2> = pings
        .iter()
        .map(|(at, ms)| (now.saturating_duration_since(*at).as_secs_f32(), *ms))
        .filter(|(ago, _)| *ago <= window)
        .map(|(ago, ms)| pos2(x_at(ago), plot.bottom() - (ms as f32 / top as f32).min(1.0) * plot.height()))
        .collect();
    match points.len() {
        0 => {
            p.text(plot.center(), Align2::CENTER_CENTER, crate::i18n::tr("Measuring…"), FontId::proportional(12.0), t.text_muted);
        }
        1 => {
            p.circle_filled(points[0], 3.0, VOICE_GREEN);
        }
        _ => {
            // Soft fill under the line (fades towards the baseline).
            let mut mesh = egui::Mesh::default();
            let (high, low) = (rgba(0x23, 0xa5, 0x5a, 70), rgba(0x23, 0xa5, 0x5a, 0));
            for pt in &points {
                mesh.colored_vertex(*pt, high);
                mesh.colored_vertex(pos2(pt.x, plot.bottom()), low);
            }
            for i in 0..points.len() as u32 - 1 {
                let k = i * 2;
                mesh.add_triangle(k, k + 1, k + 2);
                mesh.add_triangle(k + 1, k + 2, k + 3);
            }
            p.add(egui::Shape::mesh(mesh));
            p.add(egui::Shape::line(points.clone(), Stroke::new(2.0_f32, VOICE_GREEN)));
            if let Some(last) = points.last() {
                p.circle_filled(*last, 3.0, VOICE_GREEN);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn per_person_choices_are_saved_and_survive_a_reset() {
        let mut prefs = VoicePrefs { input_volume: 40.0, ..Default::default() };
        prefs.local_soundboard_mutes.insert(2);
        prefs.disabled_videos.insert(3);
        prefs.stream_mutes.insert(4);
        prefs.message_previews_off.insert(5);
        prefs.stream_attenuation_strength = 80.0;
        let saved = serde_json::to_string(&prefs).unwrap();
        assert_eq!(serde_json::from_str::<VoicePrefs>(&saved).unwrap(), prefs);
        // A file from before these choices existed still loads, with Discord's defaults.
        let old: VoicePrefs = serde_json::from_str("{}").unwrap();
        assert!(old.disabled_videos.is_empty() && old.stream_mutes.is_empty() && old.message_previews_off.is_empty());
        assert!(old.stream_attenuation && old.stream_attenuation_strength == 50.0);
        assert!((old.audio().stream_attenuation - 0.5).abs() < 1e-6);
        prefs.reset();
        assert_eq!(prefs.input_volume, 100.0);
        assert_eq!(prefs.stream_attenuation_strength, 50.0);
        assert!(prefs.local_soundboard_mutes.contains(&2) && prefs.disabled_videos.contains(&3));
        assert!(prefs.stream_mutes.contains(&4) && prefs.message_previews_off.contains(&5));
    }

    #[test]
    fn a_queued_voice_join_adopts_its_first_gateway_session() {
        let mut joined = None;
        assert!(!voice_session_changed(&mut joined, Some("first")));
        assert_eq!(joined.as_deref(), Some("first"));
        assert!(!voice_session_changed(&mut joined, Some("first")));
        assert!(!voice_session_changed(&mut joined, None));
        assert_eq!(joined.as_deref(), Some("first"));
        assert!(voice_session_changed(&mut joined, Some("second")));
        assert!(!voice_session_changed(&mut joined, Some("second")));
    }

    #[test]
    fn your_own_voice_state_is_read_against_the_call() {
        let (guild, here, there) = (Some(Id(1)), Id(10), Id(11));
        let state = |g: u64, c: Option<u64>, session: &str| serde_json::json!({ "guild_id": g.to_string(), "channel_id": c.map(|c| c.to_string()), "session_id": session });
        let read = |answered: bool, d: Value| own_voice_state(guild, here, answered, Some("mine"), &d);
        assert_eq!(read(true, state(1, Some(10), "mine")), OwnState::In(here));
        // A moderator moved you.
        assert_eq!(read(true, state(1, Some(11), "mine")), OwnState::In(there));
        assert_eq!(read(true, state(1, None, "mine")), OwnState::Gone);
        // Switching channels: late news of the one you left, before the answer to the join.
        assert_eq!(read(false, state(1, Some(11), "mine")), OwnState::Ignore);
        assert_eq!(read(false, state(1, Some(10), "mine")), OwnState::In(here));
        // Switching servers: leaving the old one isn't the end of the new call.
        assert_eq!(read(false, state(2, None, "mine")), OwnState::Ignore);
        assert_eq!(read(true, state(2, Some(20), "phone")), OwnState::OtherDevice { joined: true });
        assert_eq!(read(true, state(1, None, "phone")), OwnState::OtherDevice { joined: false });
    }

    #[test]
    fn endpoint_names_match_discords() {
        assert_eq!(endpoint_name("c-lhr09-6118dde8.discord.media:443"), "c-lhr09-6118dde8");
        assert_eq!(endpoint_name("wss://rotterdam1234.discord.media"), "rotterdam1234");
        assert_eq!(ping_color(Some(23)), VOICE_GREEN);
        assert_eq!(ping_color(Some(400)), VOICE_RED);
    }

    #[test]
    fn a_voice_move_waits_for_the_gateway_instead_of_rejoining() {
        assert!(wait_for_voice_update("Discord disconnected this device from the call"));
        assert!(wait_for_voice_update("Discord voice call was terminated (4022)"));
        assert!(!wait_for_voice_update("Discord voice disconnected this device: rate limited (4021)"));
        assert!(!wait_for_voice_update("Discord voice session is no longer valid; rejoin the call (4006)"));
        assert!(!wait_for_voice_update("Voice connection timed out"));
    }

    #[test]
    fn only_deterministic_failures_skip_the_rejoin() {
        assert!(permanent_failure("Required DAVE version 1 encryption was not negotiated"));
        assert!(permanent_failure("Discord requested a voice encryption downgrade; call stopped"));
        assert!(permanent_failure("Discord voice authentication failed; the voice token is invalid (4004)"));
        // (A Stage that turned encryption on: joining again negotiates it.)
        assert!(!permanent_failure("Discord turned on end-to-end encryption for this Stage; rejoin the call"));
        assert!(!permanent_failure("Voice connection timed out"));
        assert!(!permanent_failure("Discord voice session timed out; rejoin the call (4009)"));
        assert!(!permanent_failure("Discord voice connection closed; rejoin the call"));
        assert!(explain_failure("Required DAVE version 1 encryption was not negotiated").contains("end-to-end"));
        assert_eq!(explain_failure("Voice UDP send failed"), "Voice UDP send failed");
    }

    #[test]
    fn prefs_survive_missing_fields_and_map_to_gains() {
        let p: VoicePrefs = serde_json::from_str(r#"{"output_volume": 150}"#).unwrap();
        assert!(p.voice_isolation && p.input_device.is_none() && p.sounds);
        let a = p.audio();
        assert_eq!((a.input_volume, a.output_volume), (1.0, 1.5));
        // Echo Cancellation: on with Voice Isolation (the default), off in Studio, and
        // Custom's own switch.
        assert!(a.echo_cancellation);
        let studio = VoicePrefs { voice_isolation: false, ..p.clone() };
        assert!(!studio.audio().echo_cancellation);
        let custom = VoicePrefs { custom_profile: true, voice_isolation: false, echo_cancellation: true, ..p };
        assert!(custom.audio().echo_cancellation);
    }

    #[test]
    fn the_default_device_row_names_the_device_like_discord() {
        let mut ui = VoiceUi { prefs: VoicePrefs::default(), devices: None, listed_at: None, listing: None, mic_test: None, meter: -100.0, test_deafened: false, menu: None, menu_drawn: 0, hide_own_video_alert: None };
        let word = system_default_name();
        assert_eq!(ui.device_subtitle(true), word);
        let mic = voice::AudioDevice { id: "mic".into(), name: "Микрофон (HK2)".into() };
        ui.devices = Some(voice::AudioDevices { inputs: vec![mic], outputs: vec![], default_input: Some("Микрофон (HK2)".into()), default_output: None });
        // Discord names the device only on Windows.
        let expected = if cfg!(windows) { format!("{word} (Микрофон (HK2))") } else { word.to_string() };
        assert_eq!(ui.device_subtitle(true), expected);
        assert_eq!(ui.device_subtitle(false), word);
        assert_eq!(ui.default_device_name(true), Some("Микрофон (HK2)"));
        // A chosen device is named as it is.
        ui.prefs.input_device = Some("mic".into());
        assert_eq!(ui.device_subtitle(true), "Микрофон (HK2)");
    }

    #[test]
    fn automatic_sensitivity_keeps_a_level_set_by_hand() {
        // Out of the box (or never moved): automatic, while noise suppression is on.
        let p = VoicePrefs::default();
        assert!(p.auto_sensitivity_on() && p.audio().automatic_sensitivity && p.meter_mark() == -100.0);
        assert!(!VoicePrefs { voice_isolation: false, ..p.clone() }.auto_sensitivity_on());
        // A level set before the switch existed stays in charge.
        let moved: VoicePrefs = serde_json::from_str(r#"{"input_sensitivity": -40.0}"#).unwrap();
        assert!(!moved.auto_sensitivity() && moved.meter_mark() == -40.0);
        // Moving the slider turns it off, even back at the default level.
        let mut p = p;
        p.set_input_sensitivity(voice::SPEAKING_THRESHOLD_DB);
        assert!(!p.auto_sensitivity() && p.automatic_sensitivity == Some(false));
    }
}
