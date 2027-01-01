//! Go Live: sharing your screen in a voice call, and watching other people's.
//!
//! Discord's flow (main gateway): op 18 STREAM_CREATE asks to stream, op 20
//! STREAM_WATCH asks to watch someone, op 19 STREAM_DELETE stops either. Discord
//! answers with STREAM_CREATE (the stream's `rtc_server_id` / `rtc_channel_id`)
//! and STREAM_SERVER_UPDATE (token, endpoint); with your call's voice session
//! those make a second voice connection that carries the video (the `voice`
//! crate's `start_stream` / `watch_stream`). STREAM_UPDATE lists viewers;
//! STREAM_DELETE ends it. Who is live comes from `self_stream` in voice states.

mod overlay;
pub mod presets;

use crate::app::RustCord;
use crate::backend::Command;
use crate::live_picture::LivePicture;
use crate::ui::button::{Button, Look, Size};
use crate::style::{bold_font, icon_font, overlay, POPOUT_SHADOW, Theme};
use discord::model::Id;
use eframe::egui::{self, pos2, vec2, Align2, Color32, CursorIcon, FontId, Frame, Margin, Order, Rect, RichText, Rounding, Sense, Stroke, Ui};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Segoe Fluent "screen" (share) and full-screen glyphs.
pub const SCREEN: &str = "\u{E7F4}";
pub const FULLSCREEN: &str = "\u{E740}";
pub const EXIT_FULLSCREEN: &str = "\u{E73F}";
/// Discord's LIVE red.
pub const LIVE_RED: Color32 = Color32::from_rgb(0xed, 0x42, 0x45);
/// How long Discord gets to set a stream up.
/// Where your Discord settings keep "Show Stream Previews" (stored as off).
const HIDE_PREVIEWS: &[u64] = &[5, 10];

const SETUP_TIMEOUT: Duration = Duration::from_secs(25);
/// How many streams you can watch at once (each is its own video connection
/// and decoder, so RustCord keeps it to a few).
pub const MAX_WATCHING: usize = 4;

/// The stream's sound can be limited to chosen applications (Linux, where it is captured one
/// application at a time); elsewhere it is the shared window's own, or with a screen every
/// application's but RustCord's.
const PICKS_APPS: bool = cfg!(target_os = "linux");

/// Stream generations (events of a stopped stream are ignored).
fn next_gen() -> u64 {
    static GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    GEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// "guild:<guild>:<channel>:<user>", or "call:<channel>:<user>" in a DM call.
pub fn stream_key(guild: Option<Id>, channel: Id, user: Id) -> String {
    match guild {
        Some(g) => format!("guild:{g}:{channel}:{user}"),
        None => format!("call:{channel}:{user}"),
    }
}

/// Discord's STREAM_DELETE reasons, said the way the official app says them.
fn delete_reason(reason: Option<&str>) -> Option<&'static str> {
    Some(crate::i18n::tr(match reason? {
        "stream_full" => "The stream is full.",
        "unauthorized" => "You don't have permission to stream here.",
        "user_requested" => return None,
        "stream_ended" => "The stream ended.",
        "user_moved" | "user_disconnected" => return None,
        _ => "The stream ended.",
    }))
}

/// The second voice connection's credentials, as they arrive.
#[derive(Default)]
struct Setup {
    ping: Option<u32>,
    /// (rtc_server_id, rtc_channel_id) from STREAM_CREATE.
    rtc: Option<(u64, u64)>,
    /// (token, endpoint) from STREAM_SERVER_UPDATE.
    server: Option<(String, String)>,
    started: bool,
    /// Connections lost since one last stayed up for [`STREAM_STABLE`].
    lost: usize,
    /// When to connect again after one was lost.
    again_at: Option<Instant>,
    up_since: Option<Instant>,
}

impl Setup {
    /// The connection ended for `reason`: whether to open it again, as Discord's own app
    /// does, instead of ending the stream. (A stream Discord has ended says so meanwhile:
    /// STREAM_DELETE.) `plain`: you agreed to it without end-to-end encryption, so it may
    /// also go on without.
    fn reconnects(&mut self, reason: &str, plain: bool, now: Instant) -> bool {
        if self.up_since.take().is_some_and(|at| now.duration_since(at) >= STREAM_STABLE) {
            self.lost = 0;
        }
        let goes_on = connection_lost(reason) || plain && not_end_to_end(reason);
        let Some(wait) = STREAM_BACKOFF.get(self.lost).filter(|_| goes_on) else { return false };
        self.lost += 1;
        self.again_at = Some(now + *wait);
        true
    }
}

/// How long to wait before opening a lost stream connection again, each time in a row.
const STREAM_BACKOFF: [Duration; 4] = [Duration::from_millis(500), Duration::from_secs(2), Duration::from_secs(4), Duration::from_secs(8)];
/// A stream up for this long starts over with those.
const STREAM_STABLE: Duration = Duration::from_secs(60);

/// Whether a stream ended because its connection did (rather than what is shared, or
/// something Discord won't change its mind about: a refused encryption or codec, malformed
/// signaling). The reasons are the voice crate's.
fn connection_lost(reason: &str) -> bool {
    const LOST: [&str; 16] = [
        "connection lost",
        "connection closed",
        // (Opening the next connection failed: the network is still away.)
        "connection failed",
        "not acknowledged",
        "timed out",
        "signaling disconnected",
        "UDP socket",
        "UDP discovery failed",
        "UDP keepalive failed",
        "UDP receive failed",
        "UDP send failed",
        "RTCP send failed",
        "NACK send failed",
        "retransmission failed",
        "reception report failed",
        "transport feedback failed",
    ];
    LOST.iter().any(|r| reason.contains(r))
}

/// Whether Discord runs the stream without end-to-end encryption.
fn not_end_to_end(reason: &str) -> bool {
    reason.contains("did not negotiate encrypted") || reason.contains("encryption downgrade")
}

/// Why a stream ended, said the way a person reads it.
fn explain_stream(reason: &str) -> String {
    if not_end_to_end(reason) {
        crate::i18n::tr("this stream isn't end-to-end encrypted, and RustCord only joins encrypted ones.").into()
    } else {
        reason.to_string()
    }
}

/// Your own Go Live.
pub struct GoLive {
    pub key: String,
    pub channel: Id,
    pub source: voice::ScreenSource,
    pub quality: voice::StreamQuality,
    pub audio: bool,
    setup: Setup,
    pub gen: u64,
    pub connected: bool,
    /// Alone in the stream: DAVE has no peer yet, so no frames are sent until someone joins.
    pub waiting: bool,
    pub handle: Option<Arc<voice::StreamHandle>>,
    /// What the stream becomes once its capture has switched (Stream Settings).
    changing: Option<(voice::ScreenSource, voice::StreamQuality, bool)>,
    pub viewers: Vec<Id>,
    requested_at: Instant,
    /// Your own picture on your tile.
    preview: LivePicture,
    /// The stills others see before they join (see `stream_still`): the
    /// connection they are sent for, and whether they may be.
    stills: Option<(u64, Arc<AtomicBool>)>,
}

impl GoLive {
    /// The share has followed its game to a new window: a new connection and a change of
    /// quality start from that one.
    fn follow_window(&mut self) {
        if let Some(id) = self.handle.as_ref().and_then(|h| h.followed()).filter(|id| *id != self.source.id) {
            log::info!("go live: the game's new window is shared (stream {})", self.gen);
            self.source.id = id;
        }
    }
}

/// What your own stream's right-click menu shows (see [`RustCord::own_stream`]).
pub(crate) struct OwnStream {
    pub quality: voice::StreamQuality,
    pub audio: bool,
    /// It has started: there is something to change.
    pub up: bool,
    /// The quality a new resolution or frame rate is picked into.
    pub base: voice::StreamQuality,
    premium: u8,
    tier: Option<u8>,
}

impl OwnStream {
    /// What unlocks `quality` here, when you can't stream at it.
    pub fn needs(&self, quality: voice::StreamQuality) -> Option<&'static str> {
        (!stream_quality_allowed(self.premium, self.tier, quality.max_height, quality.fps)).then(|| stream_quality_needs(quality.max_height))
    }
}

/// Someone's stream you're watching.
pub struct Watching {
    pub key: String,
    pub streamer: Id,
    pub channel: Id,
    setup: Setup,
    pub gen: u64,
    pub connected: bool,
    pub handle: Option<Arc<voice::WatchHandle>>,
    requested_at: Instant,
    pub frame: LivePicture,
    pub size: (u32, u32),
    pub volume: f32,
    /// Muted for you (the stream's "Mute"); `volume` stays for unmuting.
    pub muted: bool,
    pub fullscreen: bool,
    /// Who else is watching (STREAM_CREATE / STREAM_UPDATE `viewer_ids`).
    pub viewers: Vec<Id>,
    /// You agreed to watch it without end-to-end encryption.
    plain: bool,
    /// Discord's "Stream Zoom" (1-3) and "Fit stream to container" (fill the
    /// tile, cropping), for this time you watch it.
    pub zoom: f32,
    pub cover: bool,
    /// Where a zoomed picture was dragged to (from its centre, in points).
    pub pan: egui::Vec2,
    /// The app's last frame that drew it, and its largest picture there in pixels.
    shown: (u64, u32),
}

impl Watching {
    /// It is on screen in a tile of `size` points. The one who streams hears how large
    /// that is, as from Discord's own client.
    fn shown_at(&mut self, ctx: &egui::Context, size: egui::Vec2) {
        let frame = ctx.cumulative_pass_nr_for(egui::ViewportId::ROOT);
        let size = size * ctx.pixels_per_point() * self.zoom;
        let pixels = (size.x * size.y) as u32;
        let largest = if self.shown.0 == frame { self.shown.1.max(pixels) } else { pixels };
        self.shown = (frame, largest);
        if let Some(handle) = &self.handle {
            handle.shown_at(largest);
        }
    }

    /// What its audio plays at: its volume, or nothing while muted.
    fn playback_volume(&self) -> f32 {
        if self.muted {
            0.0
        } else {
            self.volume
        }
    }
}

/// The channel list's "Streaming Now" card.
#[derive(Clone, Copy)]
pub struct StreamCard {
    pub streamer: Id,
    pub channel: Id,
    /// Where the card opens.
    pub at: egui::Pos2,
    /// The streamer's row in the channel list.
    pub row: Rect,
    /// When (egui time) the row or the card was last hovered.
    pub seen: f64,
    /// Where the card was drawn last.
    pub shown: Option<Rect>,
}

impl StreamCard {
    /// The pointer is on the card or on the way to it from the row (as tall as both).
    fn holds(&self, card: Rect, pointer: Option<egui::Pos2>) -> bool {
        let row = self.row;
        let between = Rect::from_min_max(pos2(row.right(), row.top().min(card.top())), pos2(card.left(), row.bottom().max(card.bottom())));
        pointer.is_some_and(|p| card.contains(p) || between.contains(p))
    }
}

/// How long the "Streaming Now" card stays once the pointer is off both its row and the card.
const CARD_GRACE: f64 = 0.3;

/// Go Live bits of the UI that aren't a stream themselves.
#[derive(Default)]
pub struct GoLiveUi {
    /// Channel and streamer in the independent, always-on-top viewport.
    pub stream_window: Option<(Id, Id)>,
    /// The channel list's "Streaming Now" card.
    pub card: Option<StreamCard>,
    /// Stream preview pictures by stream key: (asked at, picture URL).
    pub previews: HashMap<String, (Instant, Option<String>)>,
    /// Watch this person once the call you're joining is up.
    pub pending_watch: Option<(Id, Id)>,
    /// The voice channel's text chat is open beside the call.
    pub chat_open: bool,
    /// The stream on the stage (clicked last), whose volume and full screen
    /// the call bar has; None: the first one.
    pub focused: Option<Id>,
    /// Discord's grid view: no stage, every tile the same size, the streams
    /// you watch playing in theirs.
    pub stream_grid: bool,
    /// Hide the member strip below a focused stream or camera.
    pub members_hidden: bool,
    /// Your own stream on the stage (its tile clicked, as in Discord). It
    /// shares the stage, and its full screen, with a focused camera.
    pub own_stage: bool,
    /// A click on the stage that goes back to the grid at this time (egui's
    /// clock), unless a second one makes it a double-click first.
    pub stage_click: Option<(Staged, f64)>,
    /// The pointer went down to close an open menu: the click it ends in does no more.
    pub press_closed_menu: bool,
    /// Go Live waits for the desktop's own screen picker.
    pub picking: Option<Picking>,
    /// The demo shows the question of [`App::sound_question_ui`].
    pub sound_question: bool,
    /// Windows is asking whether RustCord may restart as administrator: whether it was let.
    pub restarting: Option<std::sync::mpsc::Receiver<bool>>,
    /// Whose stream has no end-to-end encryption, and in which channel: whether to watch it
    /// anyway is asked (see [`App::plain_question_ui`]).
    pub plain_question: Option<(Id, Id)>,
    /// The streams (channel and streamer) you agreed to watch so, until they end.
    pub plain_streams: std::collections::HashSet<(Id, Id)>,
    /// Toggle Screen Share looks for the window of the game you're playing:
    /// the call it was pressed in (its `VoiceSession::gen`), and the answer.
    pub game_window: Option<(u64, std::sync::mpsc::Receiver<Option<voice::ScreenSource>>)>,
    /// The call's "Show New Message Previews".
    pub message_previews: MessagePreviews,
    /// The pass (`cumulative_pass_nr`) in which the call last showed a stream you
    /// watch; in any other the focused one plays in the picture-in-picture window.
    pub stream_shown_pass: u64,
    /// The picture-in-picture window's corner, and how far a drag has moved it.
    pub pip_corner: PipCorner,
    pub pip_drag: Option<egui::Vec2>,
}

/// The picture on the stage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Staged {
    Stream(Id),
    Camera(Id),
    OwnStream,
}

/// What clicking the picture on the stage does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StageClick {
    #[default]
    Nothing,
    Grid,
    FullScreen,
}

/// `clicks`: 1 for a click this frame, 2 for the second of a double-click, 0 for
/// none. A click waits `delay` seconds only while a double-click means something
/// else; returns what to do now, and when a waiting click is due.
fn stage_click(clicks: u8, waiting: Option<f64>, now: f64, delay: f64, grid: bool, full_screen: bool) -> (StageClick, Option<f64>) {
    match clicks {
        0 if waiting.is_some_and(|due| now >= due) => (StageClick::Grid, None),
        0 => (StageClick::Nothing, waiting),
        1 if grid && full_screen => (StageClick::Nothing, Some(now + delay)),
        1 if grid => (StageClick::Grid, None),
        2 if full_screen => (StageClick::FullScreen, None),
        _ => (StageClick::Nothing, None),
    }
}

/// Where the picture-in-picture window sits: a corner of the app, as in Discord
/// (bottom right until it's dragged elsewhere).
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum PipCorner {
    TopLeft,
    TopRight,
    BottomLeft,
    #[default]
    BottomRight,
}

/// The picture-in-picture window's width (16:9).
const PIP_WIDTH: f32 = 320.0;

/// Go Live while the desktop's screen picker is open (Linux): Discord hears of the stream
/// only once something is chosen, so cancelling the picker leaves nothing behind. Dropping
/// this closes the picker.
pub struct Picking {
    channel: Id,
    quality: voice::StreamQuality,
    audio: bool,
    /// Chosen for the stream that's running (it changes to the pick) rather than a new one.
    live: bool,
    cancel: Arc<std::sync::atomic::AtomicBool>,
    rx: std::sync::mpsc::Receiver<Result<Option<voice::ScreenSource>, String>>,
}

impl Drop for Picking {
    fn drop(&mut self) {
        self.cancel.store(true, std::sync::atomic::Ordering::Release);
    }
}

/// Discord's "Show New Message Previews" (its call chat toasts): the newest
/// messages to arrive in the chat of the voice channel you're in, up to three,
/// over the call until 10 s after the last one (and while the pointer is on
/// them). Only what arrives live: nothing is fetched for them (`ui/call.rs`).
#[derive(Default)]
pub struct MessagePreviews {
    pub(crate) channel: Option<Id>,
    /// Oldest first: (message, author's avatar, its first line or what it holds).
    pub(crate) shown: Vec<(Id, String, String)>,
    pub(crate) until: Option<Instant>,
    /// Where they were drawn last (the pointer there keeps them).
    pub(crate) drawn: Option<Rect>,
}

impl MessagePreviews {
    const MAX: usize = 3;
    const LINGER: Duration = Duration::from_secs(10);

    pub fn push(&mut self, m: &discord::model::Message, text: String) {
        if self.channel != Some(m.channel_id) {
            self.shown.clear();
            self.channel = Some(m.channel_id);
        }
        if self.shown.len() == Self::MAX {
            self.shown.remove(0);
        }
        self.shown.push((m.id, m.author.avatar_or_default(64), text));
        self.until = Some(Instant::now() + Self::LINGER);
    }

    pub fn clear(&mut self) {
        self.shown.clear();
        self.until = None;
        self.drawn = None;
    }
}

/// What happened to one stream on the stage this frame.
#[derive(Default)]
struct StreamCell {
    click: StageClick,
    close: bool,
    menu_at: Option<egui::Pos2>,
    toggle_mute: bool,
}

/// Discord's Go Live window: the monitors and windows you can share, with a
/// still of each. Stream Mode, quality and "Mute stream audio" live in the
/// Voice & Video preferences (voice.json), so the next stream starts with them.
pub struct SharePicker {
    preset_name: String,
    sources: Option<Result<Vec<voice::ScreenSource>, String>>,
    /// Capture cards and cameras, asked for the first time their tab shows (`asked`).
    devices: Option<Vec<voice::ScreenSource>>,
    devices_asked: bool,
    tx: std::sync::mpsc::Sender<PickerMsg>,
    rx: std::sync::mpsc::Receiver<PickerMsg>,
    thumbs: HashMap<String, egui::TextureHandle>,
    /// It lists windows (Applications). Otherwise the desktop's own picker chooses the window
    /// (Linux, and a Mac where RustCord may not record the screen), so it shows screens and
    /// that picker only.
    lists_windows: bool,
    tab: ShareTab,
    /// The ⚙ Options menu while open: the frame it opened, and the submenu
    /// shown with the top of the row that opened it.
    options: Option<(u64, Option<(OptionsSub, f32)>)>,
    /// Linux: the other applications playing sound, listed when Stream Audio first opens.
    playing: Playing,
    /// Linux: the applications whose sound the stream shares (`None`: all of them), as
    /// `voice::set_stream_audio_apps` was last told.
    audio_apps: Option<Vec<String>>,
    opened: u64,
}

/// The Go Live window's tabs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ShareTab {
    Applications,
    /// Without a list of windows: whatever the desktop's own picker offers.
    Screens,
    /// Capture cards and cameras.
    Devices,
}

/// Custom's submenus in the Options menu, and Stream Audio's (Linux).
#[derive(Clone, Copy, PartialEq, Eq)]
enum OptionsSub {
    Presets,
    Resolution,
    FrameRate,
    Apps,
}

/// The other applications playing sound, for Stream Audio (listed off the UI thread).
enum Playing {
    Unlisted,
    Listing(std::sync::mpsc::Receiver<Vec<String>>),
    Listed(Vec<String>),
}

enum PickerMsg {
    Sources(Result<Vec<voice::ScreenSource>, String>),
    Devices(Vec<voice::ScreenSource>),
    Thumb(String, voice::VideoFrame),
}

/// A watched stream's picture in `rect`: fitted (or filling it, `cover`),
/// zoomed about its centre and moved by `pan`. Returns the part of `rect` it
/// covers and the part of the frame (UV) shown there.
pub(crate) fn stream_view(rect: Rect, w: f32, h: f32, cover: bool, zoom: f32, pan: egui::Vec2) -> (Rect, Rect) {
    let (sx, sy) = (rect.width() / w.max(1.0), rect.height() / h.max(1.0));
    let scale = if cover { sx.max(sy) } else { sx.min(sy) } * zoom;
    let big = Rect::from_center_size(rect.center() + pan, vec2(w * scale, h * scale));
    let shown = big.intersect(rect);
    let at = |p: egui::Pos2| pos2((p.x - big.left()) / big.width().max(1.0), (p.y - big.top()) / big.height().max(1.0));
    (shown, Rect::from_min_max(at(shown.min), at(shown.max)))
}

/// How far a zoomed picture may be dragged: until its edge meets the tile's
/// (not at all along a side where it doesn't reach the tile).
pub(crate) fn clamp_pan(rect: Rect, w: f32, h: f32, cover: bool, zoom: f32, pan: egui::Vec2) -> egui::Vec2 {
    let (sx, sy) = (rect.width() / w.max(1.0), rect.height() / h.max(1.0));
    let scale = if cover { sx.max(sy) } else { sx.min(sy) } * zoom;
    let room = ((vec2(w * scale, h * scale) - rect.size()) / 2.0).max(egui::Vec2::ZERO);
    pan.clamp(-room, room)
}

#[test]
fn a_stream_zooms_fills_and_pans_inside_its_tile() {
    let tile = Rect::from_min_size(pos2(0.0, 0.0), vec2(200.0, 200.0));
    // Fitted: a 2:1 picture is letterboxed, the whole frame shown.
    let (r, uv) = stream_view(tile, 200.0, 100.0, false, 1.0, egui::Vec2::ZERO);
    assert_eq!((r.height(), uv), (100.0, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0))));
    // Filling the tile: the middle half of it, top to bottom.
    let (r, uv) = stream_view(tile, 200.0, 100.0, true, 1.0, egui::Vec2::ZERO);
    assert_eq!((r, uv.min.x, uv.max.x), (tile, 0.25, 0.75));
    // Zoomed 2x and dragged right as far as it goes: its left edge meets the tile's.
    let pan = clamp_pan(tile, 200.0, 100.0, false, 2.0, vec2(500.0, 50.0));
    assert_eq!(pan, vec2(100.0, 0.0));
    let (_, uv) = stream_view(tile, 200.0, 100.0, false, 2.0, pan);
    assert_eq!((uv.min.x, uv.max.x), (0.0, 0.5));
}

/// The mouse wheel over a stream zooms it, as Stream Zoom in its menu does.
/// What is under the pointer stays there.
fn wheel_zoom(ui: &Ui, rect: Rect, zoom: f32, pan: egui::Vec2) -> (f32, egui::Vec2) {
    let Some(at) = ui.ctx().pointer_hover_pos().filter(|_| eframe::pointer_over(ui, rect)) else { return (zoom, pan) };
    let turned = ui.input_mut(|i| std::mem::take(&mut i.smooth_scroll_delta)).y;
    if turned == 0.0 {
        return (zoom, pan);
    }
    let new = (zoom * (turned / 240.0).exp()).clamp(1.0, 3.0);
    (new, zoomed_pan(rect, at, zoom, new, pan))
}

/// Where a picture moved by `pan` goes as `zoom` becomes `new`, for the point
/// of it that is `at` to stay there.
fn zoomed_pan(rect: Rect, at: egui::Pos2, zoom: f32, new: f32, pan: egui::Vec2) -> egui::Vec2 {
    let from_middle = at - rect.center();
    from_middle - (from_middle - pan) * (new / zoom)
}

#[test]
fn the_wheel_zooms_at_the_pointer() {
    let tile = Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 200.0));
    let at = pos2(300.0, 60.0);
    let under = |zoom: f32, pan: egui::Vec2| {
        let (shown, uv) = stream_view(tile, 400.0, 200.0, false, zoom, pan);
        let f = (at - shown.min) / shown.size();
        uv.min + f * uv.size()
    };
    let (mut zoom, mut pan, before) = (1.0, egui::Vec2::ZERO, under(1.0, egui::Vec2::ZERO));
    for new in [1.3, 2.0, 3.0, 1.7] {
        pan = clamp_pan(tile, 400.0, 200.0, false, new, zoomed_pan(tile, at, zoom, new, pan));
        zoom = new;
        assert!((under(zoom, pan) - before).length() < 0.001, "at {zoom}: {:?} instead of {before:?}", under(zoom, pan));
    }
}

/// `inner` fitted into `outer` keeping its aspect ratio, centred.
pub(crate) fn fit(outer: Rect, w: f32, h: f32) -> Rect {
    let scale = (outer.width() / w.max(1.0)).min(outer.height() / h.max(1.0));
    Rect::from_center_size(outer.center(), vec2(w * scale, h * scale))
}

/// Discord's speaker with a cross (a stream muted for you).
pub const SPEAKER_OFF: &str = "\u{E74F}";
/// Discord's EyeIcon (in `fonts/discord-icons.ttf`).
const EYE: &str = "\u{F100D}";

/// Discord's EyePlusIcon ("Start watching multiple streams"): an eye with a
/// small plus at its lower right.
pub(crate) fn paint_eye_plus(p: &egui::Painter, center: egui::Pos2, size: f32, color: Color32) {
    p.text(center - vec2(size * 0.12, size * 0.08), Align2::CENTER_CENTER, EYE, icon_font(size * 0.85), color);
    p.text(center + vec2(size * 0.34, size * 0.3), Align2::CENTER_CENTER, crate::style::icon::ADD, icon_font(size * 0.5), color);
}

/// The hover buttons on a stream with its picture up, bottom-right like
/// Discord's: "Options" (the stream's menu) and Mute / Unmute. Mute also shows
/// while muted, and on a small stream only then. Returns (Mute clicked,
/// Options clicked at).
pub(crate) fn stream_buttons(ui: &mut Ui, rect: Rect, streamer: Id, muted: bool, hovered: bool) -> (bool, Option<egui::Pos2>) {
    let small = rect.height() < 130.0;
    let mute = Rect::from_min_size(rect.right_bottom() - vec2(12.0 + 32.0, 12.0 + 32.0), vec2(32.0, 32.0));
    let more = mute.translate(vec2(-40.0, 0.0));
    let mut buttons: Vec<(Rect, &str, &str, &str)> = Vec::with_capacity(2);
    if hovered && !small {
        buttons.push((more, crate::style::icon::MORE, "Options", "stream_options"));
    }
    if (hovered && !small) || muted {
        buttons.push((mute, if muted { SPEAKER_OFF } else { crate::style::icon::SPEAK }, if muted { "Unmute" } else { "Mute" }, "stream_mute"));
    }
    let (mut toggle, mut options) = (false, None);
    for (b, glyph, tip, id) in buttons {
        let tip = crate::i18n::tr(tip);
        let r = ui.interact(b, egui::Id::new((id, streamer.0)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        crate::ui::a11y(&r, egui::WidgetType::Button, tip);
        ui.painter().rect_filled(b, 8.0, Color32::from_black_alpha(if r.hovered() { 220 } else { 170 }));
        ui.painter().text(b.center(), Align2::CENTER_CENTER, glyph, icon_font(15.0), Color32::WHITE);
        if r.on_hover_text(tip).clicked() {
            if id == "stream_mute" {
                toggle = true;
            } else {
                options = Some(b.left_top());
            }
        }
    }
    (toggle, options)
}

/// A dark button over a stream or camera, its top right corner at `corner`:
/// `glyph` and, when `named`, its name (a tooltip otherwise). Red under the
/// pointer when it `ends` something. Returns its left side and whether it was
/// clicked.
#[allow(clippy::too_many_arguments)]
pub(crate) fn over_picture(ui: &Ui, corner: egui::Pos2, height: f32, id: egui::Id, glyph: &str, name: &str, named: bool, ends: bool) -> (f32, bool) {
    let name = crate::i18n::tr(name);
    let label = named.then(|| ui.painter().layout_no_wrap(name.into(), crate::style::medium(14.0), Color32::WHITE));
    let width = label.as_ref().map_or(height, |g| height + g.size().x + 10.0);
    let b = Rect::from_min_size(corner - vec2(width, 0.0), vec2(width, height));
    let r = ui.interact(b, id, Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    crate::ui::a11y(&r, egui::WidgetType::Button, name);
    let fill = match (r.hovered(), ends) {
        (true, true) => LIVE_RED,
        (true, false) => Color32::from_black_alpha(220),
        _ => Color32::from_black_alpha(170),
    };
    let p = ui.painter();
    p.rect_filled(b, 8.0, fill);
    p.text(b.left_center() + vec2(height / 2.0, 0.0), Align2::CENTER_CENTER, glyph, icon_font(height * 0.4), Color32::WHITE);
    let r = match label {
        Some(g) => {
            p.galley(pos2(b.left() + height - 2.0, b.center().y - g.size().y / 2.0), g, Color32::WHITE);
            r
        }
        None => r.on_hover_text(name),
    };
    (b.left(), r.clicked())
}

/// "Stop Watching" on a stream you watch, top right (it leaves Discord's still
/// of the stream, with Watch Stream). Named where the picture is wide enough.
pub(crate) fn stop_watching_button(ui: &Ui, rect: Rect, streamer: Id) -> bool {
    let (height, inset) = if rect.height() < 130.0 { (24.0, 6.0) } else { (32.0, 12.0) };
    let id = egui::Id::new(("stop_watching", streamer.0));
    over_picture(ui, rect.right_top() + vec2(-inset, inset), height, id, crate::style::icon::CLOSE, "Stop Watching", rect.width() >= 400.0, true).1
}

/// The way out of full screen, in its top right corner (Esc does it too).
pub(crate) fn exit_full_screen_button(ui: &Ui, screen: Rect) -> (f32, bool) {
    over_picture(ui, screen.right_top() + vec2(-20.0, 20.0), 36.0, egui::Id::new("exit_full_screen"), EXIT_FULLSCREEN, "Exit Full Screen", true, false)
}

/// Whether what lies over a full-screen picture shows: as the pointer moves
/// and for a moment after, then the pointer goes too.
pub(crate) fn full_screen_controls(ctx: &egui::Context) -> bool {
    const REST: f64 = 3.0;
    let id = egui::Id::new(("full_screen_controls", ctx.viewport_id()));
    let pass = ctx.cumulative_pass_nr();
    let (now, moved) = ctx.input(|i| (i.time, i.pointer.delta() != egui::Vec2::ZERO || i.pointer.any_down()));
    let (last, seen) = ctx.data(|d| d.get_temp::<(f64, u64)>(id)).unwrap_or_default();
    // (Just entered, they show too.)
    let last = if moved || seen + 1 < pass { now } else { last };
    ctx.data_mut(|d| d.insert_temp(id, (last, pass)));
    let left = last + REST - now;
    if left > 0.0 {
        ctx.request_repaint_after(Duration::from_secs_f64(left));
    } else {
        ctx.set_cursor_icon(CursorIcon::None);
    }
    left > 0.0
}

/// Discord's red "LIVE" pill; returns its width.
pub fn paint_live(p: &egui::Painter, left_center: egui::Pos2, size: f32) -> f32 {
    let font = bold_font(size);
    let g = p.layout_no_wrap(crate::i18n::tr("LIVE").into(), font, Color32::WHITE);
    let r = Rect::from_min_size(pos2(left_center.x, left_center.y - g.size().y / 2.0 - 2.0), g.size() + vec2(10.0, 4.0));
    p.rect_filled(r, 4.0, LIVE_RED);
    p.galley(r.min + vec2(5.0, 2.0), g, Color32::WHITE);
    r.width()
}

impl RustCord {
    // ---- your stream ------------------------------------------------------------

    /// Your stream is up, so what it shows and its quality can be changed (one change at a time).
    pub fn can_change_stream(&self) -> bool {
        self.go_live.as_ref().is_some_and(|g| g.connected && g.handle.is_some() && g.changing.is_none()) && self.golive_ui.picking.is_none()
    }

    /// The call you're in can be shared from (connected, not already live or choosing).
    pub fn can_go_live(&self) -> bool {
        self.voice.as_ref().is_some_and(|v| v.connected) && self.go_live.is_none() && self.golive_ui.picking.is_none()
    }

    fn premium_type(&self) -> u8 {
        self.store.me.as_ref().and_then(|u| u.premium_type).unwrap_or(0)
    }

    /// The Nitro tier the Go Live qualities are judged by: Nitro's while
    /// FakeNitro's stream quality bypass is on, so every resolution and
    /// frame rate can be picked (and Discord's Nitro strip goes). Only the
    /// picture changes: Discord still sets the bitrate (REMB).
    fn stream_premium(&self) -> u8 {
        if self.fake_nitro().is_some_and(|o| o.stream_quality) {
            2
        } else {
            self.premium_type()
        }
    }

    /// The boost level of the server whose voice channel you're in (None in a DM call).
    fn voice_guild_tier(&self) -> Option<u8> {
        let guild = self.voice.as_ref()?.guild?;
        self.store.guilds.get(&guild)?.guild.premium_tier
    }

    /// The Go Live window: to go live, or while live to share something else or change the
    /// quality (it opens on the tab of what you're sharing).
    pub fn open_share_picker(&mut self) {
        if !self.can_go_live() && !self.can_change_stream() {
            return;
        }
        let lists_windows = voice::lists_windows();
        let tab = match self.go_live.as_ref().map(|g| &g.source) {
            Some(source) if source.is_device() => ShareTab::Devices,
            source if lists_windows && source.is_none_or(|s| s.is_window) => ShareTab::Applications,
            _ => ShareTab::Screens,
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let sources_tx = tx.clone();
        let ctx = self.ctx.clone();
        // Listing windows and grabbing a still of each takes a moment: off the UI thread.
        let _ = std::thread::Builder::new().name("rustcord-share-sources".into()).spawn(move || {
            let sources = voice::screen_sources();
            let list = sources.clone().unwrap_or_default();
            let _ = sources_tx.send(PickerMsg::Sources(sources));
            ctx.request_repaint();
            for s in list {
                // Discord asks for 447x251 stills.
                if let Some(f) = voice::screen_thumbnail(&s, 448) {
                    if sources_tx.send(PickerMsg::Thumb(s.id.clone(), f)).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                }
            }
        });
        // As Discord does on opening: a Stream Mode it doesn't have becomes
        // Gaming, and a Custom quality you can't use here (Nitro ended, another
        // server) becomes 720p at 30 FPS.
        let (premium, tier) = (self.stream_premium(), self.voice_guild_tier());
        let prefs = &mut self.voice_ui.prefs;
        if !matches!(prefs.stream_preset, PRESET_GAMING | PRESET_SCREENSHARE | PRESET_CUSTOM) {
            prefs.stream_preset = PRESET_GAMING;
        }
        let custom_ok = matches!(prefs.stream_resolution, 0 | 720 | 1080 | 1440) && matches!(prefs.stream_fps, 15 | 30 | 60);
        if !custom_ok || !stream_quality_allowed(premium, tier, prefs.stream_resolution, prefs.stream_fps) {
            (prefs.stream_resolution, prefs.stream_fps) = (720, 30);
        }
        self.share_picker = Some(SharePicker {
            preset_name: String::new(),
            sources: None,
            devices: None,
            devices_asked: false,
            tx,
            rx,
            thumbs: HashMap::new(),
            lists_windows,
            tab,
            options: None,
            playing: Playing::Unlisted,
            audio_apps: voice::stream_audio_choice(),
            opened: self.ctx.cumulative_pass_nr(),
        });
    }

    /// Custom Keybinds' Toggle Screen Share (Discord's TOGGLE_GO_LIVE_STREAMING):
    /// stops your stream; otherwise, in a call you can stream in, streams the
    /// game RustCord sees you playing, with your last Go Live settings. Like
    /// Discord's, it starts nothing while no game is recognised.
    pub fn toggle_screen_share_key(&mut self) {
        if self.go_live.is_some() {
            self.stop_go_live();
            return;
        }
        // (A search left from an earlier call doesn't hold this one up.)
        let searching = |gen: u64| self.golive_ui.game_window.as_ref().is_some_and(|(g, _)| *g == gen);
        let Some(gen) = self.voice.as_ref().filter(|v| self.can_go_live() && !searching(v.gen)).map(|v| v.gen) else { return };
        let Some(pid) = self.games.playing.as_ref().map(|p| p.pid) else {
            log::info!("go live: Toggle Screen Share pressed, but no game is recognised");
            return;
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = self.ctx.clone();
        // Listing the windows takes a moment: off the UI thread.
        let spawned = std::thread::Builder::new().name("rustcord-game-window".into()).spawn(move || {
            let found = voice::screen_sources().ok().and_then(|list| list.into_iter().find(|s| s.is_window && crate::games::window_pid(&s.id) == Some(pid)));
            let _ = tx.send(found);
            ctx.request_repaint();
        });
        if spawned.is_ok() {
            self.golive_ui.game_window = Some((gen, rx));
        }
    }

    /// Toggle Screen Share's search answered: stream the game's window if
    /// you're still in the same call (not one joined since) and not live yet.
    fn game_window_found(&mut self) {
        let Some(answer) = self.golive_ui.game_window.as_ref().and_then(|(_, rx)| match rx.try_recv() {
            Ok(answer) => Some(answer),
            Err(std::sync::mpsc::TryRecvError::Empty) => None,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Some(None),
        }) else {
            return;
        };
        let Some((gen, _)) = self.golive_ui.game_window.take() else { return };
        let Some(source) = answer else {
            log::info!("go live: the game you're playing has no window to stream");
            return;
        };
        if !self.can_go_live() || self.voice.as_ref().is_none_or(|v| v.gen != gen) {
            return;
        }
        log::info!("go live: Toggle Screen Share streams the game's window");
        self.share_as_usual(source);
    }

    /// Go Live with `source` and the Go Live window's settings as it would open
    /// with them, or switch the stream that's running to it.
    pub(crate) fn share_as_usual(&mut self, source: voice::ScreenSource) {
        let (premium, tier) = (self.stream_premium(), self.voice_guild_tier());
        let prefs = &self.voice_ui.prefs;
        let preset = if matches!(prefs.stream_preset, PRESET_GAMING | PRESET_SCREENSHARE | PRESET_CUSTOM) { prefs.stream_preset } else { PRESET_GAMING };
        let (height, fps) = (prefs.stream_resolution, prefs.stream_fps);
        let custom_ok = matches!(height, 0 | 720 | 1080 | 1440) && matches!(fps, 15 | 30 | 60) && stream_quality_allowed(premium, tier, height, fps);
        let custom = if custom_ok { voice::StreamQuality { max_height: height, fps } } else { voice::StreamQuality { max_height: 720, fps: 30 } };
        let audio = !prefs.mute_stream_audio;
        self.share_source(source, preset_quality(preset, premium, tier, custom), audio);
    }

    /// Go Live with `source`, or switch the stream that's running to it. Where the desktop
    /// picks the screen or window itself, its picker comes first, as in Discord: the stream
    /// starts or changes once something is chosen.
    fn share_source(&mut self, source: voice::ScreenSource, quality: voice::StreamQuality, audio: bool) {
        let live = self.go_live.is_some();
        let Some(channel) = self.voice.as_ref().filter(|v| v.connected).map(|v| v.channel) else {
            self.toast(crate::i18n::tr("Join a voice channel to stream."), true);
            return;
        };
        if !source.needs_pick() {
            self.share_picked(source, quality, audio, live);
            return;
        }
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (tx, rx) = std::sync::mpsc::channel();
        let (ctx, stop) = (self.ctx.clone(), cancel.clone());
        // The picker waits for you: off the UI thread.
        let picker = std::thread::Builder::new().name("rustcord-share-pick".into()).spawn(move || {
            let _ = tx.send(source.pick(stop));
            ctx.request_repaint();
        });
        if picker.is_err() {
            self.toast(crate::i18n::tr("Couldn't open your desktop's screen picker."), true);
            return;
        }
        log::info!("go live: waiting for the desktop's picker");
        self.golive_ui.picking = Some(Picking { channel, quality, audio, live, cancel, rx });
    }

    /// Start the stream (`live` false) or change the running one to a source that needs no
    /// picker, or was picked already.
    fn share_picked(&mut self, source: voice::ScreenSource, quality: voice::StreamQuality, audio: bool, live: bool) {
        if live {
            self.change_go_live(source, quality, audio);
        } else {
            self.create_stream(source, quality, audio);
        }
    }

    /// The desktop's picker answered: go live with what was chosen, or switch the stream to
    /// it, if you're still in that call and the stream is as it was when the picker opened.
    fn picked(&mut self) {
        let Some(answer) = self.golive_ui.picking.as_ref().and_then(|p| match p.rx.try_recv() {
            Ok(answer) => Some(answer),
            Err(std::sync::mpsc::TryRecvError::Empty) => None,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Some(Ok(None)),
        }) else {
            return;
        };
        let Some(p) = self.golive_ui.picking.take() else { return };
        match answer {
            Ok(Some(source)) if self.voice.as_ref().is_some_and(|v| v.connected && v.channel == p.channel) && self.go_live.is_some() == p.live => {
                self.share_picked(source, p.quality, p.audio, p.live);
            }
            Ok(_) => log::info!("go live: nothing was picked"),
            Err(e) => self.toast(crate::i18n::trf("Screen sharing isn't available: {e}", &[("e", &crate::i18n::tr(&e))]), true),
        }
    }

    /// Op 18: ask Discord for a stream in the call you're in.
    fn create_stream(&mut self, mut source: voice::ScreenSource, quality: voice::StreamQuality, audio: bool) {
        let Some(me) = self.store.me_id() else { return };
        let Some((guild, channel)) = self.voice.as_ref().filter(|v| v.connected).map(|v| (v.guild, v.channel)) else {
            self.toast(crate::i18n::tr("Join a voice channel to stream."), true);
            return;
        };
        source.game = self.shares_game(&source.id);
        let key = stream_key(guild, channel, me);
        log::info!("go live: requesting {key}");
        // As web: the stream asks for the call's own region (a server channel's Region
        // Override, a DM call's region); the backend falls back to the closest measured.
        let region = match guild {
            Some(_) => self.store.channels.get(&channel).and_then(|c| c.rtc_region.clone()),
            None => self.calls.get(&channel).and_then(|c| c.region.clone()),
        };
        self.backend.send(Command::StreamCreate { guild, channel, region });
        self.golive_ui.own_stage = false;
        self.go_live = Some(GoLive {
            key,
            channel,
            source,
            quality,
            audio,
            setup: Setup::default(),
            gen: next_gen(),
            connected: false,
            waiting: false,
            handle: None,
            changing: None,
            viewers: Vec::new(),
            requested_at: Instant::now(),
            preview: LivePicture::default(),
            stills: None,
        });
    }

    /// Rencord's StreamerModeOnStream: Streamer Mode comes on as you start
    /// sharing your screen and goes with it. (Only then: switched off in the
    /// middle of a stream, it stays off.)
    pub fn streamer_mode_on_stream_tick(&mut self) {
        let on = self.go_live.is_some() && self.rencord.enabled(rencord::plugins::streamer_mode_on_stream::ID).is_some();
        if on != self.streamer_mode_streaming {
            self.streamer_mode_streaming = on;
            self.prefs.streamer_mode_for_stream = on;
            crate::features::apply_prefs(&self.prefs);
        }
    }

    /// Streamer Mode switched by hand, for the stream that's running too.
    pub fn set_streamer_mode(&mut self, on: bool) {
        self.prefs.streamer_mode = on;
        self.prefs.streamer_mode_for_stream &= on;
        self.save_prefs();
    }

    /// Another source, quality or system audio for the stream that's running. The stream
    /// carries on (Discord isn't asked for a new one); `StreamEvent::Changed` says how it went.
    fn change_go_live(&mut self, mut source: voice::ScreenSource, quality: voice::StreamQuality, audio: bool) {
        source.game = self.shares_game(&source.id);
        let Some(g) = self.go_live.as_mut().filter(|g| g.changing.is_none()) else { return };
        let Some(h) = &g.handle else { return };
        log::info!("go live: changing {}", g.key);
        h.change(source.clone(), quality, audio);
        g.changing = Some((source, quality, audio));
    }

    /// Your stream's quality and audio for its right-click menu, while you're live.
    pub(crate) fn own_stream(&self) -> Option<OwnStream> {
        let g = self.go_live.as_ref()?;
        // (What it is changing to, so the menu shows a click at once.)
        let (quality, audio) = g.changing.as_ref().map_or((g.quality, g.audio), |(_, quality, audio)| (*quality, *audio));
        Some(OwnStream {
            quality,
            audio,
            up: g.connected && g.handle.is_some(),
            base: adjustable_quality(self.voice_ui.prefs.stream_preset, quality),
            premium: self.stream_premium(),
            tier: self.voice_guild_tier(),
        })
    }

    /// A resolution or frame rate from that menu: the stream carries on with it, and it is
    /// the Custom quality from now on, as in Discord.
    pub(crate) fn set_own_stream_quality(&mut self, quality: voice::StreamQuality) {
        if !self.can_change_stream() {
            return;
        }
        let Some((source, audio)) = self.go_live.as_ref().map(|g| (g.source.clone(), g.audio)) else { return };
        let prefs = &mut self.voice_ui.prefs;
        (prefs.stream_preset, prefs.stream_resolution, prefs.stream_fps) = (PRESET_CUSTOM, quality.max_height, quality.fps);
        self.voice_ui.changed();
        self.change_go_live(source, quality, audio);
    }

    /// "Share Stream Audio" in that menu, for this stream and the next ones.
    pub(crate) fn toggle_own_stream_audio(&mut self) {
        if !self.can_change_stream() {
            return;
        }
        let Some((source, quality, audio)) = self.go_live.as_ref().map(|g| (g.source.clone(), g.quality, !g.audio)) else { return };
        self.voice_ui.prefs.mute_stream_audio = !audio;
        self.voice_ui.changed();
        self.change_go_live(source, quality, audio);
    }

    pub fn stop_go_live(&mut self) {
        // A picker opened to change the stream has nothing left to change.
        if self.golive_ui.picking.as_ref().is_some_and(|p| p.live) {
            self.golive_ui.picking = None;
        }
        let Some(g) = self.go_live.take() else { return };
        log::info!("go live: stopping {}", g.key);
        voice::set_stream_audio_apps(None);
        if let Some(h) = &g.handle {
            h.stop();
        }
        self.backend.send(Command::StreamDelete(g.key));
    }

    // ---- watching ---------------------------------------------------------------

    /// The stream that gets the big stage, the call bar's volume and full screen:
    /// the one picked last (or the first one, once that ends).
    pub fn focused_watch(&self) -> Option<&Watching> {
        let focused = self.golive_ui.focused;
        self.watching.iter().find(|w| Some(w.streamer) == focused).or(self.watching.first())
    }

    /// Op 20: watch `streamer`'s stream in the call you're in. Discord's rule:
    /// with two or more others live in the call it plays beside the streams
    /// already open (up to `MAX_WATCHING`) and the view stays as it is;
    /// otherwise it takes their place, on the stage. Already watching it:
    /// put it on the stage.
    pub fn watch_stream(&mut self, streamer: Id) {
        self.watch_stream_with(streamer, false);
    }

    /// Discord's "Start watching multiple streams": `streamer`'s stream plays
    /// beside the ones already open, whoever else is live.
    pub fn watch_stream_beside(&mut self, streamer: Id) {
        self.watch_stream_with(streamer, true);
    }

    fn watch_stream_with(&mut self, streamer: Id, force_multiple: bool) {
        let Some((guild, channel)) = self.voice.as_ref().filter(|v| v.connected).map(|v| (v.guild, v.channel)) else {
            self.toast(crate::i18n::tr("Join the voice channel to watch."), true);
            return;
        };
        let me = self.store.me_id();
        // Watching our own stream would send op 20 for the stream being sent.
        // Use the local preview instead, without opening or deleting a watch.
        if me == Some(streamer) {
            if self.go_live.as_ref().is_some_and(|g| g.channel == channel) {
                self.golive_ui.own_stage = true;
                self.golive_ui.stream_grid = true;
                self.camera.focused = None;
            }
            return;
        }
        if self.watching.iter().any(|w| w.streamer == streamer) {
            self.focus_stream(Some(streamer));
            return;
        }
        let live = self.store.voice.get(&channel).map_or(0, |users| {
            users.iter().filter(|u| Some(**u) != me && self.store.voice_flags_in(channel, **u).streaming).count()
        });
        let popped = self.golive_ui.stream_window.filter(|(ch, _)| *ch == channel).map(|(_, id)| id);
        let multiple = force_multiple || live >= 2 || popped.is_some_and(|id| Some(id) != me);
        // Streams of a call you've left go first; one stream replaces another.
        let stop: Vec<Id> = self.watching.iter().filter(|w| !multiple || w.channel != channel).map(|w| w.streamer).collect();
        for s in stop {
            self.stop_watch(s);
        }
        if self.watching.len() >= MAX_WATCHING {
            self.toast(crate::i18n::trf("You can watch up to {n} streams at once. Stop one first.", &[("n", &MAX_WATCHING)]), true);
            return;
        }
        let key = stream_key(guild, channel, streamer);
        let plain = self.golive_ui.plain_streams.contains(&(channel, streamer));
        log::info!("watch: requesting {key}");
        self.backend.send(Command::StreamWatch(key.clone()));
        self.watching.push(Watching {
            key,
            streamer,
            channel,
            setup: Setup::default(),
            gen: next_gen(),
            connected: false,
            handle: None,
            requested_at: Instant::now(),
            frame: LivePicture::default(),
            size: (16, 9),
            volume: self.voice_ui.prefs.stream_volumes.get(&streamer.0).map_or(1.0, |v| v / 100.0),
            muted: self.voice_ui.prefs.stream_mutes.contains(&streamer.0),
            fullscreen: false,
            viewers: Vec::new(),
            plain,
            zoom: 1.0,
            cover: false,
            pan: egui::Vec2::ZERO,
            shown: (0, 0),
        });
        if !multiple || popped.is_some_and(|id| self.focused_watch().is_some_and(|w| w.streamer == id)) {
            self.focus_stream(Some(streamer));
        } else if self.watching.len() == 1 {
            // The first of several: it plays in its tile, in the grid.
            self.focus_stream(None);
        }
    }

    /// Who watches your stream, without yourself.
    pub(crate) fn own_stream_viewers(&self) -> Vec<Id> {
        let me = self.store.me_id();
        self.go_live.iter().flat_map(|g| &g.viewers).filter(|id| Some(**id) != me).copied().collect()
    }

    /// Developer aid for the demo, with RUSTCORD_DEV_CALL=connected:
    /// RUSTCORD_DEV_STREAM=1920x1080@60 watches a stream that nobody sends,
    /// =plain asks about one without end-to-end encryption, =own shares a screen
    /// with everybody in the call watching.
    pub fn watch_pretend_stream(&mut self) {
        let Ok(kind) = crate::diagnostics::dev_var("RUSTCORD_DEV_STREAM") else { return };
        let Some(channel) = self.voice.as_ref().map(|v| v.channel) else { return };
        if kind == "own" {
            if self.go_live.is_none() {
                self.create_stream(voice::ScreenSource::default(), voice::StreamQuality::default(), false);
                let people = self.store.voice.get(&channel).cloned().unwrap_or_default();
                if let Some(g) = &mut self.go_live {
                    g.viewers = people;
                }
            }
            return;
        }
        let people = self.store.voice.get(&channel).into_iter().flatten().copied();
        let Some(streamer) = people.into_iter().find(|u| self.store.voice_flags_in(channel, *u).streaming) else { return };
        if kind == "plain" {
            self.golive_ui.plain_question = Some((streamer, channel));
            return;
        }
        let numbers: Vec<usize> = kind.split(['x', '@']).filter_map(|n| n.parse().ok()).collect();
        let (&[width, height, fps], true) = (&numbers[..], self.watching.is_empty()) else { return };
        self.watch_stream(streamer);
        if let Some(w) = self.watching.last_mut() {
            w.connected = true;
            w.handle = Some(Arc::new(voice::WatchHandle::pretend(width, height, fps as u32, eframe::new_picture)));
        }
    }

    /// Takes watch `i` off the list and closes its connection (without telling Discord).
    fn drop_watch(&mut self, i: usize) -> Watching {
        let w = self.watching.remove(i);
        if let Some(h) = &w.handle {
            h.stop();
        }
        if w.fullscreen {
            self.set_call_fullscreen(false);
        }
        if self.golive_ui.focused == Some(w.streamer) {
            self.golive_ui.focused = None;
        }
        w
    }

    /// Stop watching `streamer`'s stream; the others keep going.
    pub fn stop_watch(&mut self, streamer: Id) {
        let Some(i) = self.watching.iter().position(|w| w.streamer == streamer) else { return };
        let w = self.drop_watch(i);
        log::info!("watch: stopping {}", w.key);
        self.backend.send(Command::StreamDelete(w.key));
    }

    /// Stop watching every stream.
    pub fn stop_watching(&mut self) {
        let all: Vec<Id> = self.watching.iter().map(|w| w.streamer).collect();
        for s in all {
            self.stop_watch(s);
        }
    }

    /// Leaving or losing the call ends them all.
    pub fn end_streams(&mut self) {
        self.stop_go_live();
        self.stop_watching();
        self.share_picker = None;
        self.golive_ui.picking = None;
        self.golive_ui.game_window = None;
        self.golive_ui.plain_streams.clear();
    }

    // ---- gateway ------------------------------------------------------------------

    /// STREAM_CREATE / STREAM_SERVER_UPDATE / STREAM_UPDATE / STREAM_DELETE.
    pub fn stream_dispatch(&mut self, name: &str, d: &Value) {
        let Some(key) = d["stream_key"].as_str() else { return };
        let mine = self.go_live.as_ref().is_some_and(|g| g.key == key);
        let watched = self.watching.iter().position(|w| w.key == key);
        if !mine && watched.is_none() {
            return;
        }
        match name {
            "STREAM_CREATE" => {
                let id = |k: &str| d[k].as_str().and_then(|s| s.parse::<u64>().ok());
                let Some(server) = id("rtc_server_id") else { return };
                let rtc = (server, id("rtc_channel_id").unwrap_or(server));
                if mine {
                    if let Some(g) = self.go_live.as_mut() {
                        g.setup.rtc = Some(rtc);
                        g.viewers = ids(&d["viewer_ids"]);
                    }
                    // Unpause it (the official app does this right after creating).
                    self.backend.send(Command::StreamSetPaused { key: key.to_string(), paused: false });
                } else if let Some(i) = watched {
                    let w = &mut self.watching[i];
                    w.setup.rtc = Some(rtc);
                    w.viewers = ids(&d["viewer_ids"]);
                }
            }
            "STREAM_SERVER_UPDATE" => {
                // A null endpoint means "wait for the next one".
                let (Some(token), Some(endpoint)) = (d["token"].as_str(), d["endpoint"].as_str()) else { return };
                let server = Some((token.to_string(), endpoint.to_string()));
                if mine {
                    if let Some(g) = self.go_live.as_mut() {
                        g.setup.server = server;
                        g.setup.started = false;
                    }
                } else if let Some(i) = watched {
                    let w = &mut self.watching[i];
                    w.setup.server = server;
                    w.setup.started = false;
                }
            }
            "STREAM_UPDATE" => {
                // Discord's "viewer joined / left" sounds, for streams of up to 25 viewers.
                let mut change = None;
                let mut note = |before: usize, after: usize| {
                    if before != after && before.max(after) <= 25 {
                        change = Some(after > before);
                    }
                };
                let mut viewer_events: Vec<(Id, bool)> = Vec::new();
                let me = self.store.me_id();
                if let Some(g) = self.go_live.as_mut().filter(|_| mine) {
                    let before = g.viewers.clone();
                    g.viewers = ids(&d["viewer_ids"]);
                    if g.connected {
                        note(before.len(), g.viewers.len());
                        for id in g.viewers.iter().copied().filter(|id| !before.contains(id) && Some(*id) != me).take(5) {
                            viewer_events.push((id, true));
                        }
                        for id in before.iter().copied().filter(|id| !g.viewers.contains(id) && Some(*id) != me).take(5) {
                            viewer_events.push((id, false));
                        }
                    }
                }
                if let Some(i) = watched {
                    let w = &mut self.watching[i];
                    let before = w.viewers.len();
                    w.viewers = ids(&d["viewer_ids"]);
                    if w.connected {
                        note(before, w.viewers.len());
                    }
                }
                if let Some(joined) = change {
                    self.voice_cue(if joined { crate::audio::Cue::StreamUserJoined } else { crate::audio::Cue::StreamUserLeft });
                }
                for (viewer, joined) in viewer_events {
                    self.overlay_stream_viewer(viewer, joined);
                }
            }
            "STREAM_DELETE" => {
                let why = delete_reason(d["reason"].as_str());
                if mine {
                    if let Some(g) = self.go_live.take() {
                        if let Some(h) = &g.handle {
                            h.stop();
                        }
                        voice::set_stream_audio_apps(None);
                    }
                    if let Some(w) = why {
                        self.toast(crate::i18n::trf("Your stream ended: {reason}", &[("reason", &w)]), true);
                    }
                } else if let Some(i) = watched {
                    let ended = self.drop_watch(i);
                    self.plain_stream_ended(ended.streamer);
                    self.toast(why.unwrap_or(crate::i18n::tr("The stream ended.")), false);
                }
                return;
            }
            _ => return,
        }
        self.maybe_connect_streams();
    }

    /// Both halves of a stream's credentials are in: open its connection.
    fn maybe_connect_streams(&mut self) {
        let Some(user) = self.store.me_id() else { return };
        let Some(session_id) = self.voice.as_ref().and_then(|v| v.session_id.clone()) else { return };
        let cfg = |s: &Setup, agreed_plain: bool| -> Option<voice::StreamConfig> {
            let (rtc_server_id, rtc_channel_id) = s.rtc?;
            let (token, endpoint) = s.server.clone()?;
            Some(voice::StreamConfig { user_id: user.0, session_id: session_id.clone(), token, endpoint, rtc_server_id, rtc_channel_id, agreed_plain })
        };
        if let Some(g) = self.go_live.as_mut().filter(|g| !g.setup.started) {
            if let Some(c) = cfg(&g.setup, false) {
                g.setup.started = true;
                g.setup.again_at = None;
                // A change on its way is where the share goes: what you switched away from
                // doesn't come back with the new connection.
                match g.changing.take() {
                    Some(change) => (g.source, g.quality, g.audio) = change,
                    None => g.follow_window(),
                }
                g.gen = next_gen();
                if let Some(h) = g.handle.take() {
                    h.stop();
                }
                log::info!("go live: connecting (stream {})", g.gen);
                self.backend.send(Command::GoLiveConnect { gen: g.gen, cfg: c, source: g.source.clone(), quality: g.quality, audio: g.audio });
            }
        }
        for w in self.watching.iter_mut().filter(|w| !w.setup.started) {
            if let Some(c) = cfg(&w.setup, w.plain) {
                w.setup.started = true;
                w.setup.again_at = None;
                w.gen = next_gen();
                if let Some(h) = w.handle.take() {
                    h.stop();
                }
                log::info!("watch: connecting (stream {})", w.gen);
                self.backend.send(Command::WatchConnect { gen: w.gen, cfg: c });
            }
        }
    }

    /// The backend started a stream connection: keep its handle.
    pub fn on_stream_handle(&mut self, gen: u64, own: Option<Arc<voice::StreamHandle>>, watch: Option<Arc<voice::WatchHandle>>) {
        match (own, watch) {
            (Some(h), _) => match self.go_live.as_mut().filter(|g| g.gen == gen) {
                Some(g) => g.handle = Some(h),
                None => h.stop(),
            },
            (_, Some(h)) => match self.watching.iter_mut().find(|w| w.gen == gen) {
                Some(w) => {
                    h.set_volume(w.playback_volume());
                    w.handle = Some(h);
                }
                None => h.stop(),
            },
            _ => {}
        }
    }

    pub fn on_stream_event(&mut self, gen: u64, e: voice::StreamEvent) {
        let mine = self.go_live.as_ref().is_some_and(|g| g.gen == gen);
        let watched = self.watching.iter().find(|w| w.gen == gen).map(|w| (w.streamer, w.channel, w.plain));
        match e {
            voice::StreamEvent::Connected => {
                let previews = self.stream_previews();
                if let Some(g) = self.go_live.as_mut().filter(|_| mine) {
                    g.connected = true;
                    g.setup.up_since = Some(Instant::now());
                    let sent_for = g.stills.as_ref().map(|(of, _)| *of);
                    if let Some(stream) = g.handle.as_ref().filter(|_| sent_for != Some(gen)) {
                        let wanted = Arc::new(AtomicBool::new(previews));
                        self.backend.send(Command::StreamStills { key: g.key.clone(), stream: Arc::downgrade(stream), wanted: wanted.clone() });
                        g.stills = Some((gen, wanted));
                    }
                }
                if let Some(w) = self.watching.iter_mut().find(|w| w.gen == gen) {
                    w.connected = true;
                    w.setup.up_since = Some(Instant::now());
                }
            }
            voice::StreamEvent::WaitingForPeer => {
                if let Some(g) = self.go_live.as_mut().filter(|_| mine) {
                    g.waiting = true;
                    log::info!("go live: waiting for another participant to join the stream (stream {gen}); no video is sent until then");
                }
                if self.watching.iter().any(|w| w.gen == gen) {
                    log::info!("watch: waiting for another participant in the stream (stream {gen})");
                }
            }
            voice::StreamEvent::Ready => {
                if let Some(g) = self.go_live.as_mut().filter(|_| mine) {
                    g.waiting = false;
                    log::info!("go live: live (stream {gen})");
                }
                if self.watching.iter().any(|w| w.gen == gen) {
                    log::info!("watch: connected (stream {gen})");
                }
            }
            voice::StreamEvent::Ping(ms) => {
                if let Some(g) = self.go_live.as_mut().filter(|_| mine) {
                    g.setup.ping = Some(ms);
                } else if let Some(w) = self.watching.iter_mut().find(|w| w.gen == gen) {
                    w.setup.ping = Some(ms);
                }
            }
            voice::StreamEvent::Changed { error } => {
                let Some(g) = self.go_live.as_mut().filter(|_| mine) else { return };
                let change = g.changing.take();
                match (error, change) {
                    (None, Some((source, quality, audio))) => {
                        log::info!("go live: changed to {}p {}fps (stream {gen})", quality.max_height, quality.fps);
                        (g.source, g.quality, g.audio) = (source, quality, audio);
                    }
                    (Some(e), _) => self.toast(crate::i18n::trf("Screen sharing isn't available: {e}", &[("e", &crate::i18n::tr(&e))]), true),
                    (None, None) => {}
                }
            }
            voice::StreamEvent::Disconnected { reason } => {
                log::info!("stream {gen} ended: {reason:?}");
                let Some(r) = reason else { return };
                // A dropped connection isn't the end of the stream.
                let now = Instant::now();
                if let Some(g) = self.go_live.as_mut().filter(|_| mine).and_then(|g| g.setup.reconnects(&r, false, now).then_some(g)) {
                    (g.connected, g.waiting, g.requested_at) = (false, false, now);
                    return;
                }
                if let Some(w) = self.watching.iter_mut().find(|w| w.gen == gen).and_then(|w| w.setup.reconnects(&r, w.plain, now).then_some(w)) {
                    (w.connected, w.requested_at) = (false, now);
                    return;
                }
                if mine {
                    self.stop_go_live();
                    self.toast(crate::i18n::trf("Your stream stopped: {reason}", &[("reason", &explain_stream(&r))]), true);
                } else if let Some((streamer, channel, plain)) = watched {
                    self.stop_watch(streamer);
                    if not_end_to_end(&r) && !plain {
                        self.golive_ui.plain_question = Some((streamer, channel));
                    } else {
                        self.toast(crate::i18n::trf("Stopped watching: {reason}", &[("reason", &explain_stream(&r))]), true);
                    }
                }
            }
        }
    }

    /// Setup timeouts and new video frames; cheap, every frame.
    pub fn streams_tick(&mut self) {
        // The desktop's picker closes when you leave or change calls; else it may have answered.
        if self.golive_ui.picking.as_ref().is_some_and(|p| self.voice.as_ref().is_none_or(|v| v.channel != p.channel)) {
            self.golive_ui.picking = None;
        }
        self.picked();
        self.game_window_found();
        if let Some(g) = &mut self.go_live {
            g.follow_window();
        }
        let now = Instant::now();
        let mut again = false;
        for setup in self.go_live.iter_mut().map(|g| &mut g.setup).chain(self.watching.iter_mut().map(|w| &mut w.setup)) {
            match setup.again_at {
                Some(at) if now >= at => (setup.again_at, setup.started, again) = (None, false, true),
                Some(at) => self.ctx.request_repaint_after(at - now),
                None => {}
            }
        }
        if again {
            self.maybe_connect_streams();
        }
        if self.go_live.as_ref().is_some_and(|g| !g.connected && now >= g.requested_at + SETUP_TIMEOUT) {
            self.stop_go_live();
            self.toast(crate::i18n::tr("Discord didn't set up the stream in time. Try again."), true);
        }
        let late: Vec<Id> = self.watching.iter().filter(|w| !w.connected && now >= w.requested_at + SETUP_TIMEOUT).map(|w| w.streamer).collect();
        if !late.is_empty() {
            for s in late {
                self.stop_watch(s);
            }
            self.toast(crate::i18n::tr("Couldn't connect to the stream. Try again."), true);
        }
        // The call went away: so do its streams, and what you agreed to about them.
        if self.voice.is_none() && (self.go_live.is_some() || !self.watching.is_empty() || !self.golive_ui.plain_streams.is_empty()) {
            self.end_streams();
        }
        // "Watch Stream" from the channel list joined the call first: now watch.
        if let Some((streamer, channel)) = self.golive_ui.pending_watch {
            match self.voice.as_ref() {
                Some(v) if v.channel == channel && v.connected => {
                    self.golive_ui.pending_watch = None;
                    self.watch_stream(streamer);
                }
                Some(v) if v.channel == channel => self.ctx.request_repaint_after(Duration::from_millis(250)),
                _ if self.switching_to(channel) => {}
                _ => self.golive_ui.pending_watch = None,
            }
        }
        if self.go_live.as_ref().and_then(|g| g.handle.as_ref()).is_some_and(|h| h.without_sound()) {
            self.toast(crate::i18n::tr("Your stream has no sound: RustCord couldn't record what this PC plays. Restarting the PC may help."), true);
        }
        if self.go_live.is_some() || !self.watching.is_empty() {
            self.ctx.request_repaint_after(Duration::from_millis(500));
            // Every 10 s: what's flowing (for diagnosing quality reports).
            static LAST: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);
            let due = LAST.lock().map(|mut l| {
                let due = l.is_none_or(|t| t.elapsed() >= Duration::from_secs(10));
                if due {
                    *l = Some(Instant::now());
                }
                due
            });
            if due.unwrap_or(false) {
                let fmt = |s: &voice::StreamStats| {
                    format!("{} {}x{} {:.0}fps {}kbps via {} (dropped {}, keyframe requests {})", s.codec, s.width, s.height, s.fps, s.bitrate_kbps, s.engine, s.dropped, s.keyframe_requests)
                };
                for w in &self.watching {
                    if let Some(h) = &w.handle {
                        log::info!("watch stats ({}): {}", w.streamer, fmt(&h.stats()));
                    }
                }
                if let Some(g) = self.go_live.as_ref().filter(|g| g.handle.is_some()) {
                    let note = if g.waiting { " (waiting for another participant to join; no video is sent until then)" } else { "" };
                    if let Some(h) = &g.handle {
                        log::info!("go live stats: {}{note}", fmt(&h.stats()));
                    }
                }
            }
        }
    }

    /// Windows doesn't let RustCord record the program you stream: whether your
    /// viewers are to hear everything this PC plays instead. RustCord doesn't
    /// decide that by itself: you shared one window, not the rest. (The question
    /// is about this one: it goes away when something else is shared.) If the
    /// program runs as administrator, RustCord can do so too.
    pub fn sound_question_ui(&mut self, ctx: &egui::Context) {
        match self.golive_ui.restarting.as_ref().map(|told| told.try_recv()) {
            Some(Ok(true)) => {
                log::info!("restarting as administrator");
                return self.quit(ctx);
            }
            Some(Err(std::sync::mpsc::TryRecvError::Empty)) | None => {}
            // (Not let: the question stays.)
            Some(_) => self.golive_ui.restarting = None,
        }
        let handle = self.go_live.as_ref().and_then(|g| g.handle.as_ref());
        let asked = handle.and_then(|h| h.unheard_program());
        let Some(program) = asked.or(self.golive_ui.sound_question.then_some(0)) else { return };
        #[cfg(windows)]
        let above = program == 0 || voice::runs_above(program);
        #[cfg(not(windows))]
        let above = program == 0;
        let text = crate::i18n::tr(if above {
            "This program runs as administrator, so Windows doesn't let RustCord record it. RustCord can restart as administrator too, and then offers to reconnect you to the call. Or let your viewers hear everything this PC plays, except the call."
        } else {
            "Windows doesn't let RustCord record this program. If it runs as administrator, start RustCord as administrator too. Or let your viewers hear everything this PC plays, except the call."
        });
        let waiting = self.golive_ui.restarting.is_some();
        let mut restart = false;
        let answer = crate::ui::button::Alert::new("stream_sound", crate::i18n::tr("Your stream has no sound"), Button::primary("Share All Sound")).subtitle(text).show(ctx, &self.theme, |ui| {
            if above {
                let (row, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 40.0), egui::Sense::hover());
                let button = Button::secondary("Restart as Administrator").size(crate::ui::button::Size::Md).loading(waiting);
                restart = button.show_at(ui, &self.theme, row, egui::Id::new("stream_sound_restart")).clicked();
            }
        });
        #[cfg(windows)]
        if restart && !waiting && program != 0 {
            let exe = self.updater.as_ref().and_then(|u| u.exe()).or_else(|| std::env::current_exe().ok());
            let (tell, told) = std::sync::mpsc::channel();
            let ctx = ctx.clone();
            // (On a thread of its own: Windows' question can stay open for as long as it likes.)
            std::thread::spawn(move || {
                let started = exe.is_some_and(|exe| match crate::app::start_successor_as_administrator(&exe) {
                    Ok(()) => true,
                    Err(e) => {
                        log::warn!("couldn't restart as administrator: {e}");
                        false
                    }
                });
                let _ = tell.send(started);
                ctx.request_repaint();
            });
            self.golive_ui.restarting = Some(told);
        }
        #[cfg(not(windows))]
        let _ = restart;
        if answer.confirm || answer.cancel {
            if let Some(handle) = handle {
                handle.share_all_sound(program, answer.confirm);
            }
            self.golive_ui.sound_question = false;
        }
    }

    /// The stream you wanted to watch has no end-to-end encryption, or no longer has it:
    /// whether to watch it anyway. RustCord joins no such stream unasked.
    pub fn plain_question_ui(&mut self, ctx: &egui::Context) {
        let Some((streamer, channel)) = self.golive_ui.plain_question else { return };
        // The question goes away with the call or the stream.
        let there = self.voice.as_ref().is_some_and(|v| v.connected && v.channel == channel);
        if !there || !self.store.voice_flags_in(channel, streamer).streaming {
            self.golive_ui.plain_question = None;
            return;
        }
        let text = crate::i18n::tr("The connection to Discord is encrypted, but Discord itself could see and hear this stream. Do you want to watch it anyway?");
        let title = crate::i18n::tr("This stream isn't end-to-end encrypted");
        let answer = crate::ui::button::Alert::new("stream_plain", title, Button::primary("Watch Anyway")).subtitle(text).show(ctx, &self.theme, |_| {});
        if answer.confirm || answer.cancel {
            self.golive_ui.plain_question = None;
        }
        if answer.confirm {
            self.golive_ui.plain_streams.insert((channel, streamer));
            self.watch_stream(streamer);
        }
    }

    /// `streamer`'s stream is over: whether you'd watch their next one without end-to-end
    /// encryption is a new question.
    pub fn plain_stream_ended(&mut self, streamer: Id) {
        self.golive_ui.plain_streams.retain(|(_, who)| *who != streamer);
    }

    /// "Show Stream Previews" (Voice & Video): others see a still of your
    /// stream before they join it. (Not before it's known that you want that.)
    fn stream_previews(&self) -> bool {
        self.proto_ready() && !self.account_proto.bool(HIDE_PREVIEWS).unwrap_or(false)
    }

    /// That setting for the stream that's running, after a change.
    pub(crate) fn apply_stream_previews(&self) {
        if let Some((_, wanted)) = self.go_live.as_ref().and_then(|g| g.stills.as_ref()) {
            wanted.store(self.stream_previews(), Ordering::Relaxed);
        }
    }

    /// Fresh pixels for the textures that are on screen.
    pub(crate) fn refresh_frames(&mut self, ctx: &egui::Context) {
        if self.refresh_streams(ctx, |_| true) {
            // (One of them may be laid out already.)
            ctx.request_repaint();
        }
    }

    /// The newest frames into the `wanted` pictures. Says whether one has to
    /// be laid out again.
    fn refresh_streams(&mut self, ctx: &egui::Context, wanted: impl Fn(&LivePicture) -> bool) -> bool {
        let mut more = false;
        for w in self.watching.iter_mut().filter(|w| wanted(&w.frame)) {
            if let Some(f) = w.handle.as_ref().and_then(|h| h.latest_frame()) {
                w.size = (f.width, f.height);
                more |= w.frame.show(ctx, "go-live-watch", &f, false);
            }
        }
        if let Some(g) = self.go_live.as_mut().filter(|g| wanted(&g.preview)) {
            if let Some(f) = g.handle.as_ref().and_then(|h| h.preview()) {
                more |= g.preview.show(ctx, "go-live-preview", &f, false);
            }
        }
        more
    }

    /// There are new pictures of what plays on screen, and nothing else to do
    /// (see `eframe::new_picture`): they go into the textures the last frame
    /// drew. Where that isn't enough, a whole frame follows.
    pub fn show_live_pictures(&mut self, ctx: &egui::Context) {
        let mut more = self.refresh_streams(ctx, |picture| picture.on_screen(ctx));
        more |= self.refresh_cameras(ctx);
        if let Some(player) = &mut self.video_player {
            more |= player.pump(ctx, &mut self.audio);
        }
        if more {
            ctx.request_repaint();
        }
    }

    // ---- UI ---------------------------------------------------------------------------

    /// `streamer`'s stream, if you watch it, is on screen in a tile of `size` points.
    pub fn stream_shown_at(&mut self, ctx: &egui::Context, streamer: Id, size: egui::Vec2) {
        if let Some(w) = self.watching.iter_mut().find(|w| w.streamer == streamer) {
            w.shown_at(ctx, size);
        }
    }

    /// Your picture on your own tile while you're live (else None).
    pub fn own_stream_texture(&mut self, ctx: &egui::Context) -> Option<egui::TextureHandle> {
        self.refresh_frames(ctx);
        self.go_live.as_ref().and_then(|g| g.preview.drawn(ctx))
    }

    /// "1440p 60FPS" for a stream's stats (what Discord's badge says).
    pub fn quality_label(stats: &voice::StreamStats) -> Option<String> {
        if stats.height == 0 {
            return None;
        }
        let p = quality_tier(stats.width, stats.height);
        let fps = quality_fps(stats.fps);
        Some(if fps > 0 { format!("{p}p {fps}FPS") } else { format!("{p}p") })
    }

    /// The focused stream's stats (zeros until it's up).
    pub fn watching_stats(&self) -> voice::StreamStats {
        self.focused_watch().and_then(|w| w.handle.as_ref()).map(|h| h.stats()).unwrap_or_default()
    }

    /// Put a stream you watch on the stage (clicking its tile, as in Discord),
    /// or `None`: Discord's grid view.
    pub fn focus_stream(&mut self, streamer: Option<Id>) {
        self.golive_ui.stream_grid = streamer.is_none();
        if streamer.is_some() {
            self.golive_ui.focused = streamer;
            // The stage holds one picture: the stream takes it from a camera.
            self.camera.focused = None;
            self.golive_ui.own_stage = false;
        }
    }

    /// What a click on the stage's picture does now ("Click for Grid View" and
    /// "Double-Click for Full Screen").
    pub fn stage_clicked(&mut self, ctx: &egui::Context, resp: &egui::Response, staged: Staged) -> StageClick {
        if ctx.input(|i| i.pointer.any_pressed()) {
            self.golive_ui.press_closed_menu = self.call_menu_open();
        }
        let clicks = match resp.clicked() {
            true if self.golive_ui.press_closed_menu => 0,
            true if resp.triple_clicked() => 3,
            true if resp.double_clicked() => 2,
            clicked => u8::from(clicked),
        };
        // Moving the picture or opening its menu takes the click back.
        let kept = !resp.dragged() && !resp.secondary_clicked();
        let waiting = self.golive_ui.stage_click.take().filter(|(on, _)| *on == staged && kept).map(|(_, due)| due);
        let (now, delay) = (ctx.input(|i| i.time), ctx.options(|o| o.input_options.max_double_click_delay));
        let prefs = &self.voice_ui.prefs;
        let (click, due) = stage_click(clicks, waiting, now, delay, prefs.click_for_grid, prefs.double_click_full_screen);
        if let Some(due) = due {
            self.golive_ui.stage_click = Some((staged, due));
            ctx.request_repaint_after(Duration::from_secs_f64((due - now).max(0.0)));
        }
        click
    }

    /// Your own stream onto the stage, big (clicking its tile, as in Discord),
    /// or back off it. Double-click it there for full screen.
    pub fn focus_own_stream(&mut self) {
        self.golive_ui.own_stage = !self.golive_ui.own_stage && self.go_live.is_some();
        if self.golive_ui.own_stage {
            // The stage holds one picture; a stream you watch plays on in its tile.
            self.camera.focused = None;
            self.golive_ui.stream_grid = true;
        }
    }

    /// The stream on the stage, above a strip of the call's tiles, where the
    /// other streams you watch play in their tiles (see `call_tiles`). In the
    /// grid view there is no stage. Hovering the stream shows Discord's
    /// "Stream Info" (codec, resolution, FPS); clicks do what `stage_clicked` says.
    /// Returns the rect left for the tiles.
    pub fn watching_stage(&mut self, ui: &mut Ui, t: &Theme, area: Rect) -> Rect {
        let ctx = ui.ctx().clone();
        self.refresh_frames(&ctx);
        if self.golive_ui.stream_grid {
            return area;
        }
        let Some(focused) = self.focused_watch().map(|w| w.streamer) else { return area };
        let (stage, strip_rect, button) = self.call_member_strip(area);
        if !stage.is_positive() {
            self.member_strip_button(ui, button);
            return strip_rect;
        }
        let cell = self.paint_stream(ui, t, stage, focused, self.watching.len() > 1);
        self.golive_ui.stream_shown_pass = ctx.cumulative_pass_nr();
        match cell.click {
            StageClick::Grid => self.focus_stream(None),
            StageClick::FullScreen => self.toggle_watch_fullscreen(focused),
            StageClick::Nothing => {}
        }
        if cell.close {
            self.stop_watch(focused);
        }
        if let Some(at) = cell.menu_at {
            self.toggle_voice_menu(crate::ui::voice_menu::VoiceMenuKind::Stream(focused), Rect::from_min_size(at, vec2(1.0, 1.0)));
        }
        if cell.toggle_mute {
            self.toggle_watch_mute(focused);
        }
        self.member_strip_button(ui, button);
        strip_rect
    }

    /// One watched stream in `rect`: its picture (or how far it got) and, while
    /// the pointer is on it, Stream Info when there's room and Stop Watching;
    /// with several streams its name too. The mouse wheel zooms it.
    fn paint_stream(&mut self, ui: &mut Ui, t: &Theme, rect: Rect, streamer: Id, several: bool) -> StreamCell {
        let ctx = ui.ctx().clone();
        let mut out = StreamCell::default();
        let Some(w) = self.watching.iter().find(|w| w.streamer == streamer) else { return out };
        let (connected, size, tex, channel, muted) = (w.connected, w.size, w.frame.drawn(&ctx), w.channel, w.muted);
        let (mut zoom, cover, mut pan) = (w.zoom, w.cover, w.pan);
        // Zoomed in, the picture can be dragged about (Discord's repositioning).
        let sense = if zoom > 1.0 { Sense::click_and_drag() } else { Sense::click() };
        let resp = ui.interact(rect, egui::Id::new(("watch_video", streamer.0)), sense);
        let cursor = match (zoom > 1.0, resp.dragged()) {
            (true, true) => CursorIcon::Grabbing,
            (true, false) => CursorIcon::Grab,
            _ => CursorIcon::PointingHand,
        };
        let resp = resp.on_hover_cursor(cursor);
        if resp.dragged() {
            pan += resp.drag_delta();
        }
        (zoom, pan) = wheel_zoom(ui, rect, zoom, pan);
        pan = clamp_pan(rect, size.0 as f32, size.1 as f32, cover, zoom, pan);
        if let Some(w) = self.watching.iter_mut().find(|w| w.streamer == streamer) {
            (w.zoom, w.pan) = (zoom, pan);
            w.shown_at(&ctx, rect.size());
        }
        let hovered = eframe::pointer_over(ui, rect);
        let p = ui.painter_at(rect.expand(3.0));
        p.rect_filled(rect, 12.0, Color32::BLACK);
        let (video, uv) = stream_view(rect, size.0 as f32, size.1 as f32, cover, zoom, pan);
        let small = rect.width() < 320.0;
        match &tex {
            Some(tex) => {
                // Drawn at its own size when it fits (1:1 pixels are sharpest).
                egui::Image::new((tex.id(), video.size())).uv(uv).rounding(Rounding::same(8.0)).paint_at(ui, video);
            }
            None => {
                let text = if connected { "Waiting for the first frame…" } else { "Connecting to the stream…" };
                let (icon, font) = if small { (20.0, 12.0) } else { (30.0, 14.0) };
                p.text(rect.center() - vec2(0.0, icon * 0.5), Align2::CENTER_CENTER, SCREEN, icon_font(icon), t.text_muted);
                p.text(rect.center() + vec2(0.0, font * 1.6), Align2::CENTER_CENTER, text, FontId::proportional(font), t.text_muted);
                ctx.request_repaint_after(Duration::from_millis(250));
            }
        }
        // Stream Info, top-left, while the pointer is on it (unless Stream Info Overlay is off).
        if self.voice_ui.prefs.stream_statistics {
            self.stream_overlay(ui, rect, Some(streamer));
        } else if hovered && tex.is_some() && !small && !self.voice_ui.prefs.hide_stream_info {
            let stats = self.watching.iter().find(|w| w.streamer == streamer).and_then(|w| w.handle.as_ref()).map(|h| h.stats()).unwrap_or_default();
            let rows = [
                ("Video Codec:", if stats.codec.is_empty() { "H264".to_string() } else { stats.codec.to_string() }),
                ("Resolution:", if stats.width > 0 { format!("{} x {}", stats.width, stats.height) } else { format!("{} x {}", size.0, size.1) }),
                ("FPS:", if stats.fps > 0.0 { format!("{:.0}", stats.fps) } else { "–".into() }),
            ];
            let mut extra: Vec<(&str, String)> = Vec::new();
            if stats.bitrate_kbps > 0 {
                extra.push(("Bitrate:", format!("{:.1} Mbps", stats.bitrate_kbps as f32 / 1000.0)));
            }
            if !stats.engine.is_empty() {
                extra.push(("Decoder:", stats.engine.to_string()));
            }
            let lines = 1 + rows.len() + extra.len();
            let card = Rect::from_min_size(rect.min + vec2(12.0, 12.0), vec2(210.0, 12.0 + 19.0 * lines as f32));
            p.rect_filled(card, 8.0, Color32::from_black_alpha(185));
            p.text(card.min + vec2(10.0, 8.0), Align2::LEFT_TOP, crate::i18n::tr("Stream Info"), bold_font(13.0), Color32::WHITE);
            for (i, (k, v)) in rows.iter().map(|(k, v)| (*k, v.clone())).chain(extra.into_iter()).enumerate() {
                let y = card.top() + 8.0 + 19.0 * (i + 1) as f32;
                p.text(pos2(card.left() + 10.0, y), Align2::LEFT_TOP, crate::i18n::tr(k), FontId::proportional(12.5), crate::style::rgba(255, 255, 255, 200));
                p.text(pos2(card.right() - 10.0, y), Align2::RIGHT_TOP, v, bold_font(13.0), Color32::WHITE);
            }
            // Keep the numbers fresh while it's shown.
            ctx.request_repaint_after(Duration::from_millis(500));
        }
        if several {
            // Whose stream it is, bottom-left.
            let gid = self.store.channels.get(&channel).and_then(|c| c.guild_id);
            let name = self.store.nick_in(gid, Some(channel), streamer).or_else(|| self.store.users.get(&streamer).map(|u| crate::streamer::name(u).into_owned())).unwrap_or_default();
            let g = p.layout_no_wrap(name, bold_font(12.5), Color32::WHITE);
            let label = Rect::from_min_size(pos2(rect.left() + 8.0, rect.bottom() - 8.0 - 22.0), vec2(g.size().x + 16.0, 22.0));
            p.rect_filled(label, 6.0, Color32::from_black_alpha(170));
            p.galley(pos2(label.left() + 8.0, label.center().y - g.size().y / 2.0), g, Color32::WHITE);
        }
        out.close = hovered && stop_watching_button(ui, rect, streamer);
        if tex.is_some() {
            let (toggle, options) = stream_buttons(ui, rect, streamer, muted, hovered);
            out.toggle_mute = toggle;
            out.menu_at = options;
        }
        // Double-click the picture: full screen, like Discord. Right-click: the stream's menu.
        out.click = self.stage_clicked(&ctx, &resp, Staged::Stream(streamer));
        if resp.secondary_clicked() {
            out.menu_at = Some(resp.interact_pointer_pos().unwrap_or(rect.center()));
        }
        out
    }

    /// Full screen for `streamer`'s stream (or back); only one stream at a time.
    pub fn toggle_watch_fullscreen(&mut self, streamer: Id) {
        self.golive_ui.stage_click = None;
        let mut on = false;
        for w in self.watching.iter_mut() {
            w.fullscreen = w.streamer == streamer && !w.fullscreen;
            on |= w.fullscreen;
        }
        if on {
            self.golive_ui.focused = Some(streamer);
        }
        self.set_call_fullscreen(on);
    }

    /// `streamer`'s stream volume (0–5), applied at once; remembered for that
    /// streamer and saved when `save` (the slider let go).
    pub fn set_watch_volume(&mut self, streamer: Id, v: f32, save: bool) {
        let Some(w) = self.watching.iter_mut().find(|w| w.streamer == streamer) else { return };
        w.volume = v.clamp(0.0, f32::from(voice::volume_limit()) / 100.0);
        if let Some(h) = &w.handle {
            h.set_volume(w.playback_volume());
        }
        let percent = w.volume * 100.0;
        let volumes = &mut self.voice_ui.prefs.stream_volumes;
        if (percent - 100.0).abs() < 0.5 {
            volumes.remove(&streamer.0);
        } else {
            volumes.insert(streamer.0, percent);
        }
        if save {
            self.voice_ui.changed();
        }
    }

    /// The stream's "Mute": `streamer`'s stream silent for you (or back),
    /// remembered for their next stream like its volume.
    pub fn toggle_watch_mute(&mut self, streamer: Id) {
        let Some(w) = self.watching.iter_mut().find(|w| w.streamer == streamer) else { return };
        w.muted = !w.muted;
        if let Some(h) = &w.handle {
            h.set_volume(w.playback_volume());
        }
        let mutes = &mut self.voice_ui.prefs.stream_mutes;
        if w.muted {
            mutes.insert(streamer.0);
        } else {
            mutes.remove(&streamer.0);
        }
        self.voice_ui.changed();
    }

    /// Whether Share Your Screen opens a menu, as in Discord: while you are live (Change
    /// Windows, Stream Quality, Share Stream Audio, Stop Streaming) and while you watch
    /// streams (a "Stop Watching — name" for each). (The call's red button stays
    /// Disconnect while you watch, as in Discord.)
    pub fn offers_stream_menu(&self) -> bool {
        self.go_live.is_some() || !self.watching.is_empty()
    }

    /// That menu's rows for the streams you watch, each with whose it is.
    pub fn stop_watching_rows(&self) -> Vec<(Id, String)> {
        self.watching
            .iter()
            .map(|w| {
                let gid = self.store.channels.get(&w.channel).and_then(|c| c.guild_id);
                let name = self.store.nick_in(gid, Some(w.channel), w.streamer).or_else(|| self.store.users.get(&w.streamer).map(|u| crate::streamer::name(u).into_owned())).unwrap_or_default();
                (w.streamer, name)
            })
            .collect()
    }

    /// Whether `streamer`'s stream, which you watch, is muted for you.
    pub fn watch_muted(&self, streamer: Id) -> bool {
        self.watching.iter().any(|w| w.streamer == streamer && w.muted)
    }

    /// The volume of `streamer`'s stream in percent, while you watch it.
    pub fn watched_stream_volume(&self, streamer: Id) -> Option<f32> {
        self.watching.iter().find(|w| w.streamer == streamer).map(|w| (w.volume * 100.0).clamp(0.0, f32::from(voice::volume_limit())))
    }

    /// Whether `streamer`'s stream is the one shown full screen.
    /// Stream Zoom (1-3) and Fit stream to container, while you watch it.
    pub fn watch_view(&self, streamer: Id) -> Option<(f32, bool)> {
        self.watching.iter().find(|w| w.streamer == streamer).map(|w| (w.zoom, w.cover))
    }

    pub fn set_watch_view(&mut self, streamer: Id, zoom: f32, cover: bool) {
        if let Some(w) = self.watching.iter_mut().find(|w| w.streamer == streamer) {
            (w.zoom, w.cover) = (zoom.clamp(1.0, 3.0), cover);
            if w.zoom <= 1.0 {
                w.pan = egui::Vec2::ZERO;
            }
        }
    }

    pub fn watch_is_fullscreen(&self, streamer: Id) -> bool {
        self.watching.iter().any(|w| w.streamer == streamer && w.fullscreen)
    }

    /// Discord's picture-in-picture: while the call isn't on screen (another
    /// channel, a server's page…), the focused stream keeps playing in a small
    /// window in a corner of the app. Click it to go back to the call, drag it to
    /// another corner, close it to stop watching, right-click for the stream's menu.
    pub fn watching_pip_ui(&mut self, ctx: &egui::Context) {
        if self.golive_ui.stream_shown_pass == ctx.cumulative_pass_nr() || self.watching.iter().any(|w| w.fullscreen) {
            return;
        }
        let Some(streamer) = self.focused_watch().map(|w| w.streamer) else { return };
        if self.golive_ui.stream_window.is_some_and(|(_, id)| id == streamer) {
            return;
        }
        self.refresh_frames(ctx);
        let Some(w) = self.watching.iter().find(|w| w.streamer == streamer) else { return };
        let (tex, size, channel) = (w.frame.drawn(ctx), w.size, w.channel);
        let screen = ctx.screen_rect();
        let pip = vec2(PIP_WIDTH.min(screen.width() * 0.4), PIP_WIDTH.min(screen.width() * 0.4) * 9.0 / 16.0);
        // Clear of the title bar above and the message box below.
        let (left, right) = (screen.left() + 16.0, screen.right() - 16.0 - pip.x);
        let (top, bottom) = (screen.top() + 48.0, screen.bottom() - 80.0 - pip.y);
        let corner = match self.golive_ui.pip_corner {
            PipCorner::TopLeft => pos2(left, top),
            PipCorner::TopRight => pos2(right, top),
            PipCorner::BottomLeft => pos2(left, bottom),
            PipCorner::BottomRight => pos2(right, bottom),
        };
        self.stream_shown_at(ctx, streamer, pip);
        let at = corner + self.golive_ui.pip_drag.unwrap_or(egui::Vec2::ZERO);
        let gid = self.store.channels.get(&channel).and_then(|c| c.guild_id);
        let name = self.store.nick_in(gid, Some(channel), streamer).or_else(|| self.store.users.get(&streamer).map(|u| u.display_name().to_string())).unwrap_or_default();
        let (mut open, mut menu_at, mut drag, mut dropped, mut stop) = (false, None, None, false, false);
        egui::Area::new(egui::Id::new("watch_pip")).order(Order::Middle).movable(false).fixed_pos(at).show(ctx, |ui| {
            let (rect, resp) = ui.allocate_exact_size(pip, Sense::click_and_drag());
            let cursor = if resp.dragged() { CursorIcon::Grabbing } else { CursorIcon::PointingHand };
            let resp = resp.on_hover_cursor(cursor);
            let p = ui.painter();
            p.rect_filled(rect.translate(vec2(0.0, 4.0)).expand(2.0), 10.0, Color32::from_black_alpha(90));
            p.rect_filled(rect, 8.0, Color32::BLACK);
            match &tex {
                Some(tex) => {
                    let scale = (rect.width() / size.0.max(1) as f32).min(rect.height() / size.1.max(1) as f32);
                    let video = Rect::from_center_size(rect.center(), vec2(size.0 as f32, size.1 as f32) * scale);
                    egui::Image::new((tex.id(), video.size())).rounding(Rounding::same(8.0)).paint_at(ui, video);
                }
                None => {
                    p.text(rect.center(), Align2::CENTER_CENTER, SCREEN, icon_font(24.0), Color32::from_gray(140));
                }
            }
            paint_live(p, pos2(rect.left() + 8.0, rect.top() + 16.0), 10.0);
            if eframe::pointer_over(ui, rect) || resp.dragged() {
                p.rect_stroke(rect, 8.0, Stroke::new(1.0_f32, crate::style::rgba(255, 255, 255, 60)));
                let g = p.layout_no_wrap(name, bold_font(12.0), Color32::WHITE);
                let label = Rect::from_min_size(pos2(rect.left() + 8.0, rect.bottom() - 8.0 - 20.0), vec2(g.size().x + 14.0, 20.0));
                p.rect_filled(label, 6.0, Color32::from_black_alpha(170));
                p.galley(pos2(label.left() + 7.0, label.center().y - g.size().y / 2.0), g, Color32::WHITE);
                stop = !resp.dragged() && stop_watching_button(ui, rect, streamer);
            }
            if resp.dragged() {
                drag = Some(resp.drag_delta());
            }
            dropped = resp.drag_stopped();
            open = resp.clicked();
            if resp.secondary_clicked() {
                menu_at = resp.interact_pointer_pos();
            }
        });
        if let Some(delta) = drag {
            self.golive_ui.pip_drag = Some(self.golive_ui.pip_drag.unwrap_or(egui::Vec2::ZERO) + delta);
        }
        if dropped {
            // Into the corner nearest to where it was let go.
            let centre = at + pip / 2.0;
            self.golive_ui.pip_corner = match (centre.x < screen.center().x, centre.y < screen.center().y) {
                (true, true) => PipCorner::TopLeft,
                (false, true) => PipCorner::TopRight,
                (true, false) => PipCorner::BottomLeft,
                (false, false) => PipCorner::BottomRight,
            };
            self.golive_ui.pip_drag = None;
        }
        if let Some(at) = menu_at {
            self.toggle_voice_menu(crate::ui::voice_menu::VoiceMenuKind::Stream(streamer), Rect::from_min_size(at, vec2(1.0, 1.0)));
        }
        if stop {
            self.stop_watch(streamer);
        } else if open {
            self.open_call_view_for(channel);
        }
    }

    /// Full screen: the picture over everything. Its button, Esc or a
    /// double-click leaves; the mouse wheel zooms, dragging moves it about.
    pub fn watching_fullscreen_ui(&mut self, ctx: &egui::Context) {
        let Some(w) = self.watching.iter().find(|w| w.fullscreen) else { return };
        let streamer = w.streamer;
        self.refresh_frames(ctx);
        let Some(w) = self.watching.iter().find(|w| w.streamer == streamer) else { return };
        let (tex, size, mut zoom, cover, mut pan) = (w.frame.drawn(ctx), w.size, w.zoom, w.cover, w.pan);
        let screen = ctx.screen_rect();
        self.stream_shown_at(ctx, streamer, screen.size());
        // Esc closes an open menu first.
        let menu_open = self.voice_menu_open(crate::ui::voice_menu::VoiceMenuKind::Stream(streamer));
        let mut leave = !menu_open && ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let (mut menu_at, mut stop) = (None, false);
        let controls = menu_open || full_screen_controls(ctx);
        egui::Area::new(egui::Id::new("watch_fullscreen")).order(Order::Foreground).fixed_pos(screen.min).show(ctx, |ui| {
            let (r, resp) = ui.allocate_exact_size(screen.size(), if zoom > 1.0 { Sense::click_and_drag() } else { Sense::click() });
            ui.painter().rect_filled(r, 0.0, Color32::BLACK);
            if resp.dragged() {
                pan += resp.drag_delta();
                ctx.set_cursor_icon(CursorIcon::Grabbing);
            }
            (zoom, pan) = wheel_zoom(ui, r, zoom, pan);
            pan = clamp_pan(r, size.0 as f32, size.1 as f32, cover, zoom, pan);
            if let Some(tex) = &tex {
                let (video, uv) = stream_view(r, size.0 as f32, size.1 as f32, cover, zoom, pan);
                egui::Image::new((tex.id(), video.size())).uv(uv).paint_at(ui, video);
            }
            if controls {
                let (left, out) = exit_full_screen_button(ui, r);
                leave |= out;
                let id = egui::Id::new(("stop_watching", streamer.0));
                stop = over_picture(ui, pos2(left - 8.0, r.top() + 20.0), 36.0, id, crate::style::icon::CLOSE, "Stop Watching", true, true).1;
            }
            leave |= resp.double_clicked();
            if resp.secondary_clicked() {
                menu_at = resp.interact_pointer_pos();
            }
        });
        if let Some(at) = menu_at {
            self.toggle_voice_menu(crate::ui::voice_menu::VoiceMenuKind::Stream(streamer), Rect::from_min_size(at, vec2(1.0, 1.0)));
        }
        if let Some(w) = self.watching.iter_mut().find(|w| w.streamer == streamer) {
            (w.zoom, w.pan) = (zoom, pan);
        }
        if stop {
            self.stop_watch(streamer);
        }
        if leave || stop {
            for w in self.watching.iter_mut() {
                w.fullscreen = false;
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        }
    }

    /// The picture Discord shows for a live stream (refreshed every minute while
    /// something shows it): `GET /streams/<key>/preview` → `{ "url": … }`.
    pub fn stream_preview(&mut self, key: &str) -> Option<String> {
        let tag = format!("stream_preview:{key}");
        if let Some(r) = self.api_take(&tag) {
            let url = r.ok().and_then(|v| v["url"].as_str().map(String::from));
            let at = self.golive_ui.previews.get(key).map(|(at, _)| *at).unwrap_or_else(Instant::now);
            let keep = url.or_else(|| self.golive_ui.previews.get(key).and_then(|(_, u)| u.clone()));
            self.golive_ui.previews.insert(key.to_string(), (at, keep));
        }
        let stale = self.golive_ui.previews.get(key).is_none_or(|(at, _)| at.elapsed() > Duration::from_secs(60));
        if stale && !self.api_busy(&tag) {
            let old = self.golive_ui.previews.get(key).and_then(|(_, u)| u.clone());
            self.golive_ui.previews.insert(key.to_string(), (Instant::now(), old));
            let version = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
            self.api(&tag, reqwest::Method::GET, format!("/streams/{key}/preview?version={version}"), None);
        }
        self.golive_ui.previews.get(key).and_then(|(_, u)| u.clone())
    }

    /// What `user` is doing, for stream cards and the stream header:
    /// (verb, name, picture, started at ms).
    pub fn stream_activity(&self, user: Id) -> Option<(&'static str, String, Option<String>, Option<u64>)> {
        let a = self.store.activities_of(user).iter().find(|a| a.kind != 4)?;
        let verb = match a.kind {
            1 => crate::i18n::tr("Streaming"),
            2 => crate::i18n::tr("Listening to"),
            3 => crate::i18n::tr("Watching"),
            5 => crate::i18n::tr("Competing in"),
            _ => crate::i18n::tr("Playing"),
        };
        let icon = a.large_image_url().or_else(|| a.application_id.and_then(|id| self.apps.get(&id)).and_then(|app| app.icon_url()));
        if let (None, Some(app)) = (&icon, a.application_id) {
            if !self.apps.contains_key(&app) {
                self.apps_wanted.borrow_mut().insert(app);
            }
        }
        Some((verb, a.name.clone(), icon, a.timestamps.as_ref().and_then(|t| t.start)))
    }

    /// "Watch Stream" from the channel list: joins the call first if needed.
    pub fn watch_from_list(&mut self, streamer: Id, channel: Id) {
        if self.voice.as_ref().is_some_and(|v| v.channel == channel && v.connected) {
            self.watch_stream(streamer);
        } else {
            if self.voice.as_ref().is_none_or(|v| v.channel != channel) {
                self.join_voice(channel);
            }
            self.golive_ui.pending_watch = Some((streamer, channel));
        }
        self.open_call_view_for(channel);
    }

    fn open_call_view_for(&mut self, channel: Id) {
        if self.call_popout.is_some() && self.voice.as_ref().is_some_and(|v| v.channel == channel) {
            return;
        }
        let guild = self.store.channels.get(&channel).and_then(|c| c.guild_id);
        self.current_guild = guild;
        self.select_channel(Some(channel));
    }

    /// The channel list's "Streaming Now" card for a hovered streamer: the
    /// stream's picture, what they're doing, and Watch Stream. Stays while the
    /// pointer is on the row, the card or the way between them, and for a moment
    /// after it leaves them, so the pointer can reach the card.
    pub fn stream_card_ui(&mut self, ctx: &egui::Context) {
        let Some(mut card) = self.golive_ui.card else { return };
        let StreamCard { streamer, channel, at, .. } = card;
        let now = ctx.input(|i| i.time);
        let pointer = ctx.input(|i| i.pointer.hover_pos());
        // Checked before closing: a pointer resting on the card makes no new frames, so the
        // next one may come long after the last.
        if card.shown.is_some_and(|shown| card.holds(shown, pointer)) {
            card.seen = now;
        }
        if now - card.seen > CARD_GRACE {
            self.golive_ui.card = None;
            return;
        }
        let t = self.theme.clone();
        let guild = self.store.channels.get(&channel).and_then(|c| c.guild_id);
        let key = stream_key(guild, channel, streamer);
        let preview = self.stream_preview(&key);
        let activity = self.stream_activity(streamer);
        let watching = self.watching.iter().any(|w| w.streamer == streamer);
        // Already watching another stream of this call: Discord's "Start
        // watching multiple streams" beside Watch Stream.
        let offer_beside = !watching && self.watching.iter().any(|w| w.channel == channel);
        let mut watch = false;
        let mut beside = false;
        let area = egui::Area::new(egui::Id::new("stream_card")).order(Order::Foreground).fixed_pos(at).constrain(true).show(ctx, |ui| {
            Frame::none()
                .fill(t.bg_floating)
                .rounding(12.0)
                .stroke(Stroke::new(1.0_f32, t.border_subtle))
                .shadow(POPOUT_SHADOW)
                .inner_margin(Margin::same(12.0))
                .show(ui, |ui| {
                    ui.set_width(256.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Streaming Now").font(bold_font(13.0)).color(t.header_secondary));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let (r, _) = ui.allocate_exact_size(vec2(40.0, 18.0), Sense::hover());
                            paint_live(ui.painter(), r.left_center(), 11.0);
                        });
                    });
                    ui.add_space(8.0);
                    // The picture watches the stream too, like Discord's (#71).
                    let (pic, pic_resp) = ui.allocate_exact_size(vec2(256.0, 144.0), if watching { Sense::hover() } else { Sense::click() });
                    watch |= pic_resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked();
                    ui.painter().rect_filled(pic, 8.0, Color32::BLACK);
                    match &preview {
                        Some(u) => egui::Image::new(u.as_str()).rounding(Rounding::same(8.0)).paint_at(ui, pic),
                        None => {
                            ui.painter().text(pic.center(), Align2::CENTER_CENTER, SCREEN, icon_font(28.0), t.text_muted);
                        }
                    }
                    if let Some((verb, name, icon, start)) = &activity {
                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            let (r, _) = ui.allocate_exact_size(vec2(36.0, 36.0), Sense::hover());
                            match icon {
                                Some(u) => egui::Image::new(u.as_str()).rounding(Rounding::same(8.0)).paint_at(ui, r),
                                None => {
                                    ui.painter().rect_filled(r, 8.0, overlay(0.16));
                                    ui.painter().text(r.center(), Align2::CENTER_CENTER, crate::style::icon::GAME, icon_font(17.0), t.interactive_normal);
                                }
                            }
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                ui.add(egui::Label::new(RichText::new(name).font(bold_font(14.0)).color(t.header_primary)).truncate());
                                let sub = match start {
                                    Some(s) => {
                                        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
                                        let secs = now.saturating_sub(*s) / 1000;
                                        ui.ctx().request_repaint_after(Duration::from_secs(1));
                                        format!("{} {}:{:02}:{:02}", crate::style::icon::GAME, secs / 3600, secs / 60 % 60, secs % 60)
                                    }
                                    None => verb.to_string(),
                                };
                                ui.label(RichText::new(sub).font(icon_font(12.5)).color(crate::voice_call::VOICE_GREEN));
                            });
                        });
                    }
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        // Discord's medium buttons: the blurple one (grey and
                        // dimmed once watching) and a square grey one beside.
                        let (look, label) = if watching { (Look::Secondary, "Watching Stream") } else { (Look::Primary, "Watch Stream") };
                        let w = if offer_beside { 256.0 - Size::Md.height() - 8.0 } else { 256.0 };
                        watch |= Button::new(look, label).icon(SCREEN).width(w).enabled(!watching).show(ui, &t).clicked();
                        if offer_beside {
                            let tip = crate::i18n::tr("Start watching multiple streams");
                            let (r, resp) = ui.allocate_exact_size(vec2(Size::Md.height(), Size::Md.height()), Sense::click());
                            let (fill, edge, fg) = Look::Secondary.colors(&t, if resp.is_pointer_button_down_on() { 2 } else { usize::from(resp.hovered()) });
                            crate::ui::button::paint(ui.painter(), r, Size::Md, fill, edge);
                            paint_eye_plus(ui.painter(), r.center(), 20.0, fg);
                            crate::ui::a11y(&resp, egui::WidgetType::Button, tip);
                            beside |= resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tip).clicked();
                        }
                    });
                });
        });
        let shown = area.response.rect;
        card.shown = Some(shown);
        if area.response.hovered() || card.holds(shown, pointer) {
            card.seen = now;
        } else {
            // Nothing else may repaint once the pointer stops: close on time.
            ctx.request_repaint_after(Duration::from_secs_f64((card.seen + CARD_GRACE - now).max(0.0) + 0.01));
        }
        self.golive_ui.card = Some(card);
        if beside {
            self.golive_ui.card = None;
            self.watch_stream_beside(streamer);
            self.open_call_view_for(channel);
        } else if watch {
            self.golive_ui.card = None;
            self.watch_from_list(streamer, channel);
        }
    }

    /// Discord's Go Live window, the one its desktop app opens: Applications,
    /// Entire Screen and Devices tabs over a still of each (clicking one goes live),
    /// and along the bottom what the stream will be ("Gaming", "Smoother video
    /// • 720p • 30fps") beside ⚙ Options: Stream Mode, Custom's Screen
    /// Resolution and Frame Rate, and Mute stream audio. Without Nitro,
    /// Discord's "Stream in HD resolution with Nitro" strip runs underneath.
    /// Qualities the account and server can't use are greyed out, and hovering
    /// one says what unlocks it.
    pub fn share_picker_ui(&mut self, ctx: &egui::Context) {
        let t = self.theme.clone();
        let (premium, tier) = (self.stream_premium(), self.voice_guild_tier());
        let saved = &self.voice_ui.prefs;
        let mut preset = saved.stream_preset;
        let mut custom = voice::StreamQuality { max_height: saved.stream_resolution, fps: saved.stream_fps };
        let mut mute = saved.mute_stream_audio;
        let hidden = self.proto_ready().then(|| !self.stream_previews());
        let mut hide_preview = hidden;
        let mut presets_changed = false;
        let Some(pk) = self.share_picker.as_mut() else { return };
        if let Playing::Listing(rx) = &pk.playing {
            match rx.try_recv() {
                Ok(names) => pk.playing = Playing::Listed(names),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => pk.playing = Playing::Listed(Vec::new()),
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        let mut apps_choice: Option<Option<Vec<String>>> = None;
        let mut stream_device_pick: Option<(bool, Option<String>, Option<String>)> = None;
        self.voice_ui.want_devices(ctx);
        let stream_in_label = self.voice_ui.stream_device_label(true);
        let stream_in_choices = self.voice_ui.stream_device_choices(true);
        let stream_out_label = self.voice_ui.stream_device_label(false);
        let stream_out_choices = self.voice_ui.stream_device_choices(false);
        let devices_loading = self.voice_ui.devices.is_none();
        while let Ok(msg) = pk.rx.try_recv() {
            match msg {
                PickerMsg::Sources(s) => pk.sources = Some(s),
                PickerMsg::Devices(d) => pk.devices = Some(d),
                PickerMsg::Thumb(id, f) => {
                    let mut still = LivePicture::default();
                    still.show(ctx, "share-thumb", &f, false);
                    if let Some(tex) = still.drawn(ctx) {
                        pk.thumbs.insert(id, tex);
                    }
                }
            }
        }
        if pk.tab == ShareTab::Devices && !std::mem::replace(&mut pk.devices_asked, true) {
            // Asking the system takes a moment: off the UI thread. (Nothing is opened for it:
            // a webcam's light stays off until it is picked.)
            let (tx, wake) = (pk.tx.clone(), ctx.clone());
            let listing = std::thread::Builder::new().name("rustcord-share-devices".into()).spawn(move || {
                let _ = tx.send(PickerMsg::Devices(voice::share_devices()));
                wake.request_repaint();
            });
            if listing.is_err() {
                pk.devices = Some(Vec::new());
            }
        }
        let screen = ctx.screen_rect();
        let now = ctx.cumulative_pass_nr();
        // Escape closes the Options menu first, then the window.
        let mut close = ctx.input(|i| i.key_pressed(egui::Key::Escape)) && pk.options.take().is_none();
        let mut go: Option<voice::ScreenSource> = None;
        let mut get_nitro = false;
        let mut gear = Rect::NOTHING;
        close |= crate::style::backdrop(ctx, "share_picker_dim", Order::Foreground, 160).clicked() && now > pk.opened + 1;
        let medium = crate::style::medium;
        // Discord's "xl" modal: 960 wide, and inside it the window's height less 80, at most 720.
        let width = (screen.width() - 48.0).min(960.0).floor();
        let height = (screen.height() - 80.0).min(720.0).floor();
        let ribbon = premium != 2;
        let footer_height = if ribbon { 112.0 } else { 56.0 };
        let content_height = (height - 70.0 - footer_height).max(120.0);
        let quality = preset_quality(preset, premium, tier, custom);
        egui::Area::new(egui::Id::new("share_picker")).order(Order::Foreground).anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0)).show(ctx, |ui| {
            ui.ctx().move_to_top(ui.layer_id());
            Frame::none()
                .fill(t.surface_high)
                .rounding(12.0)
                .stroke(Stroke::new(1.0_f32, t.border_subtle))
                .shadow(egui::epaint::Shadow { offset: vec2(0.0, 10.0), blur: 30.0, spread: 0.0, color: Color32::from_black_alpha(150) })
                .inner_margin(Margin { left: 0.0, right: 0.0, top: 8.0, bottom: 16.0 })
                .show(ui, |ui| {
                    ui.set_width(width);
                    ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
                    // The tabs: Discord's pill bar across the top. Where the desktop picks the
                    // window there are none to list, so its picker has one tab.
                    let (header, _) = ui.allocate_exact_size(vec2(width, 70.0), Sense::hover());
                    let p = ui.painter().clone();
                    let bar = Rect::from_min_size(header.min + vec2(24.0, 16.0), vec2(width - 48.0, 38.0));
                    let tabs: &[(ShareTab, &str)] = if pk.lists_windows {
                        &[(ShareTab::Applications, "Applications"), (ShareTab::Screens, "Entire Screen"), (ShareTab::Devices, "Devices")]
                    } else {
                        &[(ShareTab::Screens, "Screen or window"), (ShareTab::Devices, "Devices")]
                    };
                    p.rect_filled(bar, 12.0, t.bg_tertiary);
                    let tab_width = (bar.width() - 4.0 - 4.0 * tabs.len() as f32) / tabs.len() as f32;
                    for (i, (tab, label)) in tabs.iter().enumerate() {
                        let r = Rect::from_min_size(bar.min + vec2(4.0 + i as f32 * (tab_width + 4.0), 4.0), vec2(tab_width, 30.0));
                        let resp = ui.interact(r, egui::Id::new(("share_tab", tab)), Sense::click());
                        crate::ui::a11y(&resp, egui::WidgetType::Button, crate::i18n::tr(label));
                        let on = pk.tab == *tab;
                        if on {
                            p.rect_filled(r, 8.0, t.surface_high);
                        } else if resp.hovered() {
                            p.rect_filled(r, 8.0, overlay(0.12));
                        }
                        let fg = if on { t.header_primary } else { t.interactive_normal };
                        let text = p.with_clip_rect(r.intersect(p.clip_rect()));
                        let g = text.layout_no_wrap(crate::i18n::tr(label).into(), medium(14.0), fg);
                        let left = (r.center().x - (24.0 + g.size().x) / 2.0).max(r.left() + 4.0);
                        let glyph = Rect::from_center_size(pos2(left + 8.0, r.center().y), vec2(16.0, 16.0));
                        match tab {
                            ShareTab::Applications => paint_window_icon(&text, glyph, fg, if on { t.surface_high } else { t.bg_tertiary }),
                            ShareTab::Screens => _ = text.text(glyph.center(), Align2::CENTER_CENTER, SCREEN, icon_font(16.0), fg),
                            ShareTab::Devices => _ = text.text(glyph.center(), Align2::CENTER_CENTER, crate::camera::CAMERA, icon_font(16.0), fg),
                        }
                        text.galley(pos2(left + 24.0, r.center().y - g.size().y / 2.0), g, fg);
                        if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                            pk.tab = *tab;
                        }
                    }
                    // The sources: two to a row, 16 apart and at most 447 wide
                    // (Discord's grid), 24 between rows.
                    ui.allocate_ui_with_layout(vec2(width, content_height), egui::Layout::top_down(egui::Align::Min), |ui| {
                        ui.set_min_size(vec2(width, content_height));
                        crate::ui::scroll::vertical().id_salt("share_sources").auto_shrink([false, false]).max_height(content_height).show(ui, |ui| {
                            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
                            ui.add_space(8.0);
                            let note = |ui: &mut Ui, text: &str| {
                                ui.add_space(48.0);
                                ui.vertical_centered(|ui| ui.label(RichText::new(text).size(14.0).color(t.text_muted)));
                            };
                            if pk.tab == ShareTab::Screens && !pk.lists_windows {
                                let text = RichText::new(crate::i18n::tr("Your desktop asks which screen or window to share.")).size(14.0).color(t.text_muted);
                                ui.vertical_centered(|ui| ui.label(text));
                                ui.add_space(16.0);
                            }
                            if pk.tab == ShareTab::Devices {
                                ui.horizontal(|ui| {
                                    ui.add_space(24.0);
                                    let field_w = ((width - 64.0) / 2.0).max(160.0);
                                    ui.vertical(|ui| {
                                        ui.set_width(field_w);
                                        ui.label(RichText::new(crate::i18n::tr("Audio Input")).font(medium(12.0)).color(t.text_muted));
                                        crate::ui::select::Select::from_id_salt("share_device_audio_in")
                                            .width(field_w)
                                            .selected_text(stream_in_label.clone())
                                            .show_ui(ui, |ui| {
                                                for c in &stream_in_choices {
                                                    if crate::ui::select::option(ui, c.selected, c.label.clone()).clicked() && !c.selected {
                                                        stream_device_pick = Some((true, c.id.clone(), c.name.clone()));
                                                    }
                                                }
                                                if devices_loading {
                                                    crate::ui::select::note(ui, "Looking for devices…");
                                                }
                                            });
                                    });
                                    ui.add_space(16.0);
                                    ui.vertical(|ui| {
                                        ui.set_width(field_w);
                                        ui.label(RichText::new(crate::i18n::tr("Stream Output")).font(medium(12.0)).color(t.text_muted));
                                        crate::ui::select::Select::from_id_salt("share_device_audio_out")
                                            .width(field_w)
                                            .selected_text(stream_out_label.clone())
                                            .show_ui(ui, |ui| {
                                                for c in &stream_out_choices {
                                                    if crate::ui::select::option(ui, c.selected, c.label.clone()).clicked() && !c.selected {
                                                        stream_device_pick = Some((false, c.id.clone(), c.name.clone()));
                                                    }
                                                }
                                                if devices_loading {
                                                    crate::ui::select::note(ui, "Looking for devices…");
                                                }
                                            });
                                    });
                                });
                                ui.add_space(12.0);
                            }
                            let shown = match (pk.tab, &pk.devices, &pk.sources) {
                                (ShareTab::Devices, None, _) | (ShareTab::Applications | ShareTab::Screens, _, None) => {
                                    ui.add_space(64.0);
                                    ui.vertical_centered(|ui| ui.spinner());
                                    None
                                }
                                (ShareTab::Devices, Some(list), _) => {
                                    if list.is_empty() {
                                        note(ui, crate::i18n::tr("No capture cards or cameras found."));
                                    }
                                    Some(list.iter().collect())
                                }
                                (_, _, Some(Err(e))) => {
                                    note(ui, &crate::i18n::trf("Screen sharing isn't available: {e}", &[("e", &crate::i18n::tr(&e))]));
                                    None
                                }
                                (tab, _, Some(Ok(list))) => {
                                    let shown: Vec<&voice::ScreenSource> = list.iter().filter(|s| s.is_window == (tab == ShareTab::Applications)).collect();
                                    if shown.is_empty() {
                                        note(ui, crate::i18n::tr("Nothing to share here."));
                                    }
                                    Some(shown)
                                }
                            };
                            match shown {
                                None => {}
                                Some(shown) => {
                                    let tile = ((width - 64.0) / 2.0).min(447.0).floor();
                                    let thumb_height = (tile * 9.0 / 16.0).round();
                                    for pair in shown.chunks(2) {
                                        let (row, _) = ui.allocate_exact_size(vec2(width, thumb_height + 28.0), Sense::hover());
                                        for (i, s) in pair.iter().enumerate() {
                                            let cell = Rect::from_min_size(pos2(row.left() + 24.0 + i as f32 * (tile + 16.0), row.top()), vec2(tile, thumb_height + 28.0));
                                            if source_tile(ui, &t, cell, thumb_height, s, pk.thumbs.get(&s.id)) {
                                                go = Some((*s).clone());
                                            }
                                        }
                                        ui.add_space(24.0);
                                    }
                                }
                            }
                        });
                    });
                    let (footer, _) = ui.allocate_exact_size(vec2(width, footer_height), Sense::hover());
                    let p = ui.painter().clone();
                    let row = Rect::from_min_size(footer.min + vec2(24.0, 16.0), vec2(width - 48.0, 40.0));
                    // ⚙ Options, on the right.
                    gear = Rect::from_min_size(pos2(row.right() - 40.0, row.top()), vec2(40.0, 40.0));
                    let resp = ui.interact(gear, egui::Id::new("share_options"), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
                    let open = pk.options.is_some();
                    let fill = if open {
                        t.controls.active
                    } else if resp.hovered() {
                        t.controls.hover
                    } else {
                        overlay(0.12)
                    };
                    p.rect(gear, 8.0, fill, Stroke::new(1.0_f32, t.controls.border));
                    p.text(gear.center(), Align2::CENTER_CENTER, crate::style::icon::SETTINGS, icon_font(20.0), if open || resp.hovered() { t.header_primary } else { t.interactive_normal });
                    let resp = if open { resp } else { resp.on_hover_text(crate::i18n::tr("Options")) };
                    if resp.clicked() {
                        pk.options = if open { None } else { Some((now, None)) };
                    }
                    // What the stream will be, on the left: the Stream Mode, and
                    // under it what that streams at ("Smoother video • 720p • 30fps").
                    let text = p.with_clip_rect(row.with_max_x(row.right() - 72.0).intersect(p.clip_rect()));
                    let title = text.layout_no_wrap(crate::i18n::tr(preset_name(preset)).into(), bold_font(16.0), t.header_primary);
                    text.galley(pos2(row.left(), row.top() + 1.0), title, t.header_primary);
                    // (text, with the red "muted" speaker before it)
                    let mut parts: Vec<(String, bool)> = Vec::new();
                    match preset {
                        PRESET_GAMING => parts.push((crate::i18n::tr("Smoother video").into(), false)),
                        PRESET_SCREENSHARE => parts.push((crate::i18n::tr("Clearer text").into(), false)),
                        _ => {}
                    }
                    parts.push((resolution_label(quality.max_height), false));
                    parts.push((format!("{}fps", quality.fps), false));
                    if mute {
                        parts.push((crate::i18n::tr("Stream Muted").into(), true));
                    }
                    let (mut x, y) = (row.left(), row.top() + 31.0);
                    for (i, (part, muted)) in parts.into_iter().enumerate() {
                        if i > 0 {
                            let dot = text.layout_no_wrap("\u{2022}".into(), medium(12.0), overlay(0.12));
                            let w = dot.size().x;
                            text.galley(pos2(x + 8.0, y - dot.size().y / 2.0), dot, overlay(0.12));
                            x += w + 16.0;
                        }
                        if muted {
                            text.text(pos2(x + 6.0, y), Align2::CENTER_CENTER, crate::style::icon::MUTE, icon_font(12.0), crate::ui::voice_menu::MUTED_RED);
                            x += 16.0;
                        }
                        let g = text.layout_no_wrap(part, medium(12.0), t.text_muted);
                        let w = g.size().x;
                        text.galley(pos2(x, y - g.size().y / 2.0), g, t.text_muted);
                        x += w;
                    }
                    if ribbon {
                        // Discord's Nitro strip: what Nitro adds here, and "Get Nitro".
                        let strip = Rect::from_min_size(pos2(row.left(), row.bottom() + 16.0), vec2(row.width(), 40.0));
                        paint_nitro_strip(&p, strip);
                        p.text(pos2(strip.left() + 22.0, strip.center().y), Align2::CENTER_CENTER, crate::style::icon::LOCK, icon_font(12.0), Color32::WHITE);
                        p.text(pos2(strip.left() + 32.0, strip.center().y), Align2::LEFT_CENTER, crate::i18n::tr("Stream in HD resolution with Nitro"), FontId::proportional(12.0), Color32::WHITE);
                        let g = p.layout_no_wrap(crate::i18n::tr("Get Nitro").into(), bold_font(14.0), NITRO_PURPLE);
                        let size = vec2(g.size().x + 44.0, 28.0);
                        let button = Rect::from_min_size(pos2(strip.right() - 6.0 - size.x, strip.center().y - size.y / 2.0), size);
                        let resp = ui.interact(button, egui::Id::new("share_get_nitro"), Sense::click());
                        p.rect_filled(button, 8.0, if resp.hovered() { Color32::from_gray(232) } else { Color32::WHITE });
                        p.text(pos2(button.left() + 20.0, button.center().y), Align2::CENTER_CENTER, crate::style::icon::NITRO, icon_font(16.0), NITRO_PURPLE);
                        p.galley(pos2(button.left() + 32.0, button.center().y - g.size().y / 2.0), g, NITRO_PURPLE);
                        get_nitro = resp.on_hover_cursor(CursorIcon::PointingHand).clicked();
                    }
                });
        });
        // The Options menu, above the gear; Custom's Screen Resolution and Frame
        // Rate open beside it on hover, as in Discord.
        if let Some((opened, mut sub)) = pk.options {
            let needs = |height: u32, fps: u32| (!stream_quality_allowed(premium, tier, height, fps)).then(|| stream_quality_needs(height));
            // The menu and its submenu stay directly above the window. The window
            // asks for the top every frame, and layers that all ask keep their old
            // order among themselves (egui), so a menu that asked for the top too
            // opened behind the window from its second time on, out of sight and
            // out of reach (and a submenu from its second hover).
            let window = egui::LayerId::new(Order::Foreground, egui::Id::new("share_picker"));
            let menu = egui::Area::new(egui::Id::new("share_options_menu"))
                .order(Order::Foreground)
                .pivot(Align2::RIGHT_BOTTOM)
                .fixed_pos(pos2(gear.right(), gear.top() - 8.0))
                .constrain(true)
                .show(ctx, |ui| {
                    ui.ctx().set_sublayer(window, ui.layer_id());
                    crate::ui::voice_menu::menu_frame(&t).show(ui, |ui| {
                        let modes = [PRESET_GAMING, PRESET_SCREENSHARE, PRESET_CUSTOM].map(|value| {
                            let q = preset_quality(value, premium, tier, custom);
                            let resolution = resolution_label(q.max_height);
                            let args: [(&str, &dyn std::fmt::Display); 2] = [("resolution", &resolution), ("fps", &q.fps)];
                            let detail = match value {
                                PRESET_GAMING => Some(crate::i18n::trf("Smoother video ({resolution}, {fps}fps)", &args)),
                                PRESET_SCREENSHARE => Some(crate::i18n::trf("Clearer text ({resolution}, {fps}fps)", &args)),
                                _ => None,
                            };
                            (value, detail)
                        });
                        // As wide as its longest line needs (Discord's menus grow
                        // to fit, up to 320), the room for the radio or box included.
                        let label = |text: &str, size: f32| ui.painter().layout_no_wrap(text.to_owned(), crate::style::medium(size), Color32::WHITE).size().x;
                        let longest = ["Screen Resolution", "Frame Rate", "Mute stream audio", "Hide stream preview"]
                            .into_iter()
                            .chain(PICKS_APPS.then_some("Stream Audio"))
                            .chain(modes.iter().map(|(value, _)| preset_name(*value)))
                            .map(|text| label(crate::i18n::tr(text), 14.0))
                            .chain(modes.iter().filter_map(|(_, detail)| detail.as_deref()).map(|detail| label(detail, 12.0)))
                            .fold(0.0, f32::max);
                        ui.set_width((longest + 50.0).clamp(OPTIONS_MENU_WIDTH, 320.0));
                        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
                        let resp = menu_submenu_row(ui, &t, crate::i18n::tr("Saved presets"), sub.is_some_and(|(s, _)| s == OptionsSub::Presets));
                        if resp.hovered() || resp.clicked() {
                            sub = Some((OptionsSub::Presets, resp.rect.top()));
                        }
                        menu_heading(ui, &t, crate::i18n::tr("Stream Mode"));
                        for (value, detail) in modes {
                            let resp = menu_radio(ui, &t, crate::i18n::tr(preset_name(value)), detail.as_deref(), preset == value, false, None);
                            if resp.hovered() {
                                sub = None;
                            }
                            if resp.clicked() {
                                preset = value;
                            }
                        }
                        if preset == PRESET_CUSTOM {
                            menu_separator(ui, &t);
                            for (which, label) in [(OptionsSub::Resolution, "Screen Resolution"), (OptionsSub::FrameRate, "Frame Rate")] {
                                let resp = menu_submenu_row(ui, &t, crate::i18n::tr(label), sub.is_some_and(|(s, _)| s == which));
                                if resp.hovered() || resp.clicked() {
                                    sub = Some((which, resp.rect.top()));
                                }
                            }
                        }
                        menu_separator(ui, &t);
                        let resp = menu_check(ui, &t, crate::i18n::tr("Mute stream audio"), mute);
                        if resp.hovered() {
                            sub = None;
                        }
                        if resp.clicked() {
                            mute = !mute;
                        }
                        if PICKS_APPS && !mute {
                            let resp = menu_submenu_row(ui, &t, crate::i18n::tr("Stream Audio"), sub.is_some_and(|(s, _)| s == OptionsSub::Apps));
                            if resp.hovered() || resp.clicked() {
                                sub = Some((OptionsSub::Apps, resp.rect.top()));
                            }
                        }
                        if let Some(hide) = &mut hide_preview {
                            let resp = menu_check(ui, &t, crate::i18n::tr("Hide stream preview"), *hide);
                            if resp.hovered() {
                                sub = None;
                            }
                            if resp.clicked() {
                                *hide = !*hide;
                            }
                        }
                    });
                });
            let menu = menu.response.rect;
            let mut submenu = Rect::NOTHING;
            let shown = |which: OptionsSub| if which == OptionsSub::Apps { PICKS_APPS && !mute } else { which == OptionsSub::Presets || preset == PRESET_CUSTOM };
            if let Some((which, top)) = sub.filter(|(which, _)| shown(*which)) {
                let sub_width = if which == OptionsSub::Apps { OPTIONS_APPS_WIDTH } else if which == OptionsSub::Presets { 280.0 } else { OPTIONS_SUB_WIDTH };
                if which == OptionsSub::Apps && matches!(pk.playing, Playing::Unlisted) {
                    // Asking the sound server takes a moment: off the UI thread.
                    let (tx, rx) = std::sync::mpsc::channel();
                    let ctx = ctx.clone();
                    let listing = std::thread::Builder::new().name("rustcord-stream-apps".into()).spawn(move || {
                        let _ = tx.send(voice::stream_audio_apps());
                        ctx.request_repaint();
                    });
                    pk.playing = if listing.is_ok() { Playing::Listing(rx) } else { Playing::Listed(Vec::new()) };
                }
                // Beside the menu on the right, or on its left near the window's edge.
                let (pivot, x) = if menu.right() + 4.0 + sub_width + 18.0 <= screen.right() {
                    (Align2::LEFT_TOP, menu.right() + 4.0)
                } else {
                    (Align2::RIGHT_TOP, menu.left() - 4.0)
                };
                let shown = egui::Area::new(egui::Id::new("share_options_sub")).order(Order::Foreground).pivot(pivot).fixed_pos(pos2(x, top - 8.0)).constrain(true).show(ctx, |ui| {
                    ui.ctx().set_sublayer(window, ui.layer_id());
                    crate::ui::voice_menu::menu_frame(&t).show(ui, |ui| {
                        ui.set_width(sub_width);
                        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
                        match which {
                            OptionsSub::Presets => {
                                presets_changed = presets::menu(ui, &t, &mut self.voice_ui.prefs.saved_streams, &mut pk.preset_name, &mut preset, &mut custom, premium, tier);
                            }
                            OptionsSub::Resolution => {
                                for height in [720u32, 1080, 1440, 0] {
                                    let lock = needs(height, custom.fps);
                                    if menu_radio(ui, &t, &resolution_label(height), None, custom.max_height == height, height != 720, lock).clicked() && lock.is_none() {
                                        custom.max_height = height;
                                    }
                                }
                            }
                            OptionsSub::FrameRate => {
                                for fps in [15u32, 30, 60] {
                                    let lock = needs(custom.max_height, fps);
                                    if menu_radio(ui, &t, &format!("{fps}fps"), None, custom.fps == fps, fps == 60, lock).clicked() && lock.is_none() {
                                        custom.fps = fps;
                                    }
                                }
                            }
                            OptionsSub::Apps => apps_choice = stream_audio_menu(ui, &t, &pk.playing, pk.audio_apps.as_deref()),
                        }
                    });
                });
                submenu = shown.response.rect;
            }
            pk.options = Some((opened, sub));
            // A press anywhere else closes it (the gear opens and closes it itself).
            let pressed = ctx.input(|i| if i.pointer.primary_pressed() { i.pointer.interact_pos() } else { None });
            if now > opened && pressed.is_some_and(|at| ![menu, submenu, gear].iter().any(|r| r.contains(at))) {
                pk.options = None;
            }
        }
        if let Some(apps) = apps_choice {
            voice::set_stream_audio_apps(apps.clone());
            pk.audio_apps = apps;
        }
        if let Some((input, id, name)) = stream_device_pick {
            self.voice_ui.choose_stream_device(input, id, name);
        }
        let chosen = (preset, custom.max_height, custom.fps, mute);
        let prefs = &mut self.voice_ui.prefs;
        if presets_changed || (prefs.stream_preset, prefs.stream_resolution, prefs.stream_fps, prefs.mute_stream_audio) != chosen {
            (prefs.stream_preset, prefs.stream_resolution, prefs.stream_fps, prefs.mute_stream_audio) = chosen;
            self.voice_ui.changed();
        }
        if let Some(hide) = hide_preview.filter(|_| hide_preview != hidden) {
            self.set_proto(HIDE_PREVIEWS, discord::settings_proto::Leaf::BoolValue(hide));
        }
        if get_nitro {
            self.share_picker = None;
            self.open_store_page(crate::features::StorePage::Nitro);
        } else if let Some(source) = go {
            self.share_picker = None;
            let quality = preset_quality(preset, premium, tier, custom);
            self.share_source(source, quality, !mute);
        } else if close {
            self.share_picker = None;
        }
    }
}

/// One still in the Go Live window. Hovered, it gets Discord's ring, a dark
/// veil and the white "Share Screen" button; under it are the source's icon
/// and name. True when clicked.
fn source_tile(ui: &mut Ui, t: &Theme, cell: Rect, thumb_height: f32, source: &voice::ScreenSource, still: Option<&egui::TextureHandle>) -> bool {
    let resp = ui.interact(cell, egui::Id::new(("share_source", &source.id)), Sense::click());
    let hovered = resp.hovered();
    let p = ui.painter().clone();
    let thumb = Rect::from_min_size(cell.min, vec2(cell.width(), thumb_height));
    if hovered {
        p.rect_stroke(thumb.expand(3.0), 11.0, Stroke::new(2.0_f32, overlay(0.2)));
    }
    p.rect_filled(thumb, 8.0, Color32::BLACK);
    match still {
        Some(tex) => {
            let size = tex.size_vec2();
            let r = fit(thumb, size.x, size.y);
            // Rounded only where the picture reaches the corners.
            let fills = r.width() >= thumb.width() - 1.0 && r.height() >= thumb.height() - 1.0;
            egui::Image::new((tex.id(), r.size())).rounding(Rounding::same(if fills { 8.0 } else { 0.0 })).paint_at(ui, r);
        }
        None => {
            p.text(thumb.center(), Align2::CENTER_CENTER, if source.is_device() { crate::camera::CAMERA } else { SCREEN }, icon_font(32.0), t.text_muted);
        }
    }
    if hovered {
        p.rect_filled(thumb, 8.0, Color32::from_black_alpha(102));
        let g = p.layout_no_wrap(crate::i18n::tr("Share Screen").into(), crate::style::medium(14.0), Color32::BLACK);
        let button = Rect::from_center_size(thumb.center(), g.size() + vec2(48.0, 24.0));
        p.rect_filled(button, 8.0, Color32::WHITE);
        p.galley(button.center() - g.size() / 2.0, g, Color32::BLACK);
    }
    let y = thumb.bottom() + 18.0;
    let glyph = Rect::from_center_size(pos2(cell.left() + 8.0, y), vec2(16.0, 16.0));
    if source.is_window {
        paint_window_icon(&p, glyph, t.interactive_normal, t.surface_high);
    } else {
        p.text(glyph.center(), Align2::CENTER_CENTER, if source.is_device() { crate::camera::CAMERA } else { SCREEN }, icon_font(16.0), t.interactive_normal);
    }
    let room = cell.width() - 24.0;
    let name = source_name(source);
    let cut = p.layout_no_wrap(name.to_string(), crate::style::medium(14.0), t.text_normal).size().x > room;
    let mut job = egui::text::LayoutJob::simple_singleline(name.to_string(), crate::style::medium(14.0), t.text_normal);
    job.wrap = egui::text::TextWrapping::truncate_at_width(room);
    let g = p.layout_job(job);
    p.galley(pos2(cell.left() + 24.0, y - g.size().y / 2.0), g, t.text_normal);
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    // The whole name, when it didn't fit.
    let resp = if cut { resp.on_hover_text(name) } else { resp };
    resp.clicked()
}

/// A source's name as shown. The desktop's picker, a whole desktop and screens that are only
/// numbered have names of RustCord's own, which are translated; others keep theirs.
fn source_name(source: &voice::ScreenSource) -> std::borrow::Cow<'_, str> {
    if source.system_picker {
        return crate::i18n::tr("Screen or window").into();
    }
    let number = source.name.strip_prefix("Screen ").filter(|n| n.parse::<u8>().is_ok());
    match number {
        _ if source.is_window || source.is_device() => source.name.as_str().into(),
        Some(n) => crate::i18n::trf("Screen {n}", &[("n", &n)]).into(),
        None if source.name == "Entire Screen" => crate::i18n::tr("Entire Screen").into(),
        None => source.name.as_str().into(),
    }
}

/// Discord's BrowserIcon, its sign for an application: a window with three
/// dots in its title bar, through which `hole` (the colour behind) shows.
fn paint_window_icon(p: &egui::Painter, rect: Rect, color: Color32, hole: Color32) {
    let s = rect.width() / 24.0;
    let at = |x: f32, y: f32| rect.min + vec2(x * s, y * s);
    p.rect_filled(Rect::from_min_max(at(1.0, 3.0), at(23.0, 21.0)), 3.0 * s, color);
    for x in [4.0, 7.0, 10.0] {
        p.circle_filled(at(x, 6.0), s, hole);
    }
}

/// Discord's Nitro strip: a rounded bar in its purple → pink gradient.
fn paint_nitro_strip(p: &egui::Painter, rect: Rect) {
    const STOPS: [Color32; 3] = [Color32::from_rgb(133, 71, 198), Color32::from_rgb(184, 69, 193), Color32::from_rgb(171, 93, 138)];
    let color = |x: f32| {
        let f = ((x - rect.left()) / rect.width().max(1.0)).clamp(0.0, 1.0) * 2.0;
        if f <= 1.0 {
            STOPS[0].lerp_to_gamma(STOPS[1], f)
        } else {
            STOPS[1].lerp_to_gamma(STOPS[2], f - 1.0)
        }
    };
    let mut outline = Vec::new();
    egui::epaint::tessellator::path::rounded_rectangle(&mut outline, rect, Rounding::same(8.0));
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.center(), color(rect.center().x));
    for at in &outline {
        mesh.colored_vertex(*at, color(at.x));
    }
    let n = outline.len() as u32;
    for i in 0..n {
        mesh.add_triangle(0, 1 + i, 1 + (i + 1) % n);
    }
    p.add(egui::Shape::mesh(mesh));
}

/// The Options menu's widths.
const OPTIONS_MENU_WIDTH: f32 = 220.0;
const OPTIONS_SUB_WIDTH: f32 = 150.0;
/// Stream Audio's submenu: room for applications' names.
const OPTIONS_APPS_WIDTH: f32 = 240.0;
/// Discord's boosting pink: its Nitro wheel beside the qualities Nitro adds.
const NITRO_PINK: Color32 = Color32::from_rgb(0xff, 0x73, 0xfa);
/// The purple of Discord's "Get Nitro" button.
const NITRO_PURPLE: Color32 = Color32::from_rgb(133, 71, 198);

/// A menu group's name ("Stream Mode").
pub(crate) fn menu_heading(ui: &mut Ui, t: &Theme, text: &str) {
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
    let font = bold_font(12.0);
    ui.painter().text(pos2(row.left() + 8.0, row.center().y), Align2::LEFT_CENTER, text, font, t.text_muted);
}

/// A menu row with Discord's radio on the right: a second line under the
/// label when `detail` is given, the Nitro wheel after the label when `nitro`,
/// and greyed out with the reason on hover when `needs` says what unlocks it.
pub(crate) fn menu_radio(ui: &mut Ui, t: &Theme, label: &str, detail: Option<&str>, on: bool, nitro: bool, needs: Option<&str>) -> egui::Response {
    let sense = if needs.is_some() { Sense::hover() } else { Sense::click() };
    let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), if detail.is_some() { 52.0 } else { 36.0 }), sense);
    let p = ui.painter();
    let lit = needs.is_none() && resp.hovered();
    if lit {
        p.rect_filled(row, 4.0, overlay(0.16));
    }
    let fade = if needs.is_some() { 0.4 } else { 1.0 };
    let fg = (if lit || on { t.header_primary } else { t.text_normal }).gamma_multiply(fade);
    let y = if detail.is_some() { row.top() + 17.0 } else { row.center().y };
    let text = p.with_clip_rect(row.with_max_x(row.right() - 34.0).intersect(p.clip_rect()));
    let g = text.layout_no_wrap(label.to_owned(), crate::style::medium(14.0), fg);
    let after = row.left() + 8.0 + g.size().x;
    text.galley(pos2(row.left() + 8.0, y - g.size().y / 2.0), g, fg);
    if nitro {
        text.text(pos2(after + 11.0, y), Align2::CENTER_CENTER, crate::style::icon::NITRO, icon_font(14.0), NITRO_PINK.gamma_multiply(fade));
    }
    if let Some(detail) = detail {
        text.text(pos2(row.left() + 8.0, row.top() + 35.0), Align2::LEFT_CENTER, detail, FontId::proportional(12.0), t.text_muted.gamma_multiply(fade));
    }
    let c = pos2(row.right() - 18.0, row.center().y);
    if on {
        p.circle_filled(c, 9.0, t.accent.gamma_multiply(fade));
        p.circle_filled(c, 3.5, Color32::WHITE.gamma_multiply(fade));
    } else {
        p.circle_stroke(c, 8.25, Stroke::new(1.5_f32, t.interactive_normal.gamma_multiply(fade)));
    }
    match needs {
        Some(needs) => resp.on_hover_cursor(CursorIcon::NotAllowed).on_hover_text(crate::i18n::tr(needs)),
        None => resp.on_hover_cursor(CursorIcon::PointingHand),
    }
}

/// A menu row with Discord's checkbox on the right.
fn menu_check(ui: &mut Ui, t: &Theme, label: &str, on: bool) -> egui::Response {
    let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::click());
    let p = ui.painter();
    if resp.hovered() {
        p.rect_filled(row, 4.0, overlay(0.16));
    }
    let fg = if resp.hovered() { t.header_primary } else { t.text_normal };
    let text = p.with_clip_rect(row.with_max_x(row.right() - 34.0).intersect(p.clip_rect()));
    text.text(pos2(row.left() + 8.0, row.center().y), Align2::LEFT_CENTER, label, crate::style::medium(14.0), fg);
    let b = Rect::from_center_size(pos2(row.right() - 18.0, row.center().y), vec2(18.0, 18.0));
    if on {
        p.rect_filled(b, 4.0, t.accent);
        p.text(b.center(), Align2::CENTER_CENTER, crate::style::icon::CHECK, icon_font(11.0), Color32::WHITE);
    } else {
        p.rect_stroke(b.shrink(0.75), 4.0, Stroke::new(1.5_f32, t.interactive_normal));
    }
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Stream Audio's rows (Linux): All Applications, then the applications playing sound and
/// those chosen earlier. Clicking one while all are shared shares only that one; then each
/// click adds or removes one, and none left means all again. Returns a new choice.
fn stream_audio_menu(ui: &mut Ui, t: &Theme, playing: &Playing, chosen: Option<&[String]>) -> Option<Option<Vec<String>>> {
    let mut choice = None;
    if menu_check(ui, t, crate::i18n::tr("All Applications"), chosen.is_none()).clicked() && chosen.is_some() {
        choice = Some(None);
    }
    menu_separator(ui, t);
    let note = |ui: &mut Ui, text: &str| {
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::hover());
        let p = ui.painter().with_clip_rect(row.intersect(ui.clip_rect()));
        p.text(pos2(row.left() + 8.0, row.center().y), Align2::LEFT_CENTER, text, crate::style::medium(14.0), t.text_muted);
    };
    let Playing::Listed(playing) = playing else {
        note(ui, crate::i18n::tr("Loading…"));
        return choice;
    };
    let mut names: Vec<&str> = playing.iter().map(String::as_str).collect();
    for name in chosen.unwrap_or_default() {
        if !names.contains(&name.as_str()) {
            names.push(name);
        }
    }
    if names.is_empty() {
        note(ui, crate::i18n::tr("No other application is playing sound."));
    }
    for name in names {
        let on = chosen.is_some_and(|apps| apps.iter().any(|app| app == name));
        // The application's own name, as its window shows it: not translated.
        let resp = menu_check(ui, t, name, on);
        if !resp.clicked() {
            continue;
        }
        let mut apps: Vec<String> = chosen.map(<[String]>::to_vec).unwrap_or_default();
        if on {
            apps.retain(|app| app != name);
        } else {
            apps.push(name.to_owned());
        }
        choice = Some((!apps.is_empty()).then_some(apps));
    }
    choice
}

/// A menu row that opens a submenu beside the menu (a chevron on the right).
fn menu_submenu_row(ui: &mut Ui, t: &Theme, label: &str, open: bool) -> egui::Response {
    let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::click());
    let p = ui.painter();
    let lit = open || resp.hovered();
    if lit {
        p.rect_filled(row, 4.0, overlay(0.16));
    }
    let fg = if lit { t.header_primary } else { t.text_normal };
    let text = p.with_clip_rect(row.with_max_x(row.right() - 28.0).intersect(p.clip_rect()));
    text.text(pos2(row.left() + 8.0, row.center().y), Align2::LEFT_CENTER, label, crate::style::medium(14.0), fg);
    p.text(pos2(row.right() - 14.0, row.center().y), Align2::CENTER_CENTER, crate::style::icon::CHEVRON, icon_font(11.0), fg);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

fn menu_separator(ui: &mut Ui, t: &Theme) {
    ui.add_space(4.0);
    let y = ui.cursor().top();
    ui.painter().hline(ui.max_rect().shrink2(vec2(4.0, 0.0)).x_range(), y, Stroke::new(1.0_f32, t.border_subtle));
    ui.add_space(5.0);
}

/// Discord's Go Live "Stream Mode" presets, by its own numbers (saved in
/// voice.json). Discord's fourth, "Automatic", needs its own capture engine to
/// judge what is on screen, so RustCord offers these three.
pub const PRESET_GAMING: u8 = 1;
pub const PRESET_SCREENSHARE: u8 = 2;
pub const PRESET_CUSTOM: u8 = 3;

fn preset_name(preset: u8) -> &'static str {
    match preset {
        PRESET_GAMING => "Gaming",
        PRESET_SCREENSHARE => "Screenshare",
        _ => "Custom",
    }
}

/// "720p", or "Source" for 0.
pub(crate) fn resolution_label(height: u32) -> String {
    if height == 0 {
        crate::i18n::tr("Source").to_owned()
    } else {
        format!("{height}p")
    }
}

/// What a Stream Mode streams at for this account and server, from Discord's
/// preset table: Gaming the best of 1440p60, 1080p60, 720p60 and 720p30 that
/// you may use; Screenshare the screen's own size at 15 FPS with Nitro and at
/// 5 FPS without; Custom what you picked.
pub(crate) fn preset_quality(preset: u8, premium_type: u8, guild_tier: Option<u8>, custom: voice::StreamQuality) -> voice::StreamQuality {
    let first = |choices: &[(u32, u32)]| {
        let (max_height, fps) = choices.iter().copied().find(|&(height, fps)| stream_quality_allowed(premium_type, guild_tier, height, fps)).unwrap_or(choices[choices.len() - 1]);
        voice::StreamQuality { max_height, fps }
    };
    match preset {
        PRESET_GAMING => first(&[(1440, 60), (1080, 60), (720, 60), (720, 30)]),
        PRESET_SCREENSHARE => first(&[(0, 15), (0, 5)]),
        _ => custom,
    }
}

/// The quality that a resolution or frame rate picked while live goes into: the stream's own.
/// Screenshare's low frame rate isn't kept: Discord counts it as 30 FPS.
fn adjustable_quality(preset: u8, quality: voice::StreamQuality) -> voice::StreamQuality {
    let keep = preset != PRESET_SCREENSHARE && matches!(quality.fps, 15 | 30 | 60);
    voice::StreamQuality { fps: if keep { quality.fps } else { 30 }, ..quality }
}

/// Whether Discord lets you stream at `height` (0 = Source) and `fps` in a call,
/// as Discord web's `canStreamWithSettings` decides for a custom quality:
///
/// - 720p at up to 30 FPS: everyone.
/// - 720p at 60 FPS: Nitro Classic or Nitro, or a server boosted to Level 1.
/// - 1080p and 1440p: Nitro Classic or Nitro, or a server at Level 2.
/// - Source: Nitro; at 5 FPS (Screenshare without Nitro), everyone.
///
/// `premium_type` is 0 none, 1 Classic, 2 Nitro, 3 Basic (which adds none of
/// these); `guild_tier` is the server's boost level (None in a DM call).
/// Discord holds other streams to a low bitrate, so a 1080p 60 FPS stream from
/// an account without Nitro reached viewers at a fraction of its frame rate.
pub(crate) fn stream_quality_allowed(premium_type: u8, guild_tier: Option<u8>, height: u32, fps: u32) -> bool {
    let mid = matches!(premium_type, 1 | 2);
    let level = |needed: u8| guild_tier.is_some_and(|tier| tier >= needed);
    match height {
        0 => premium_type == 2 || fps <= 5,
        1080 | 1440 => mid || level(2),
        _ => fps <= 30 || mid || level(1),
    }
}

/// What unlocks a quality `stream_quality_allowed` refused.
fn stream_quality_needs(height: u32) -> &'static str {
    match height {
        0 => "Streaming at Source resolution needs Nitro.",
        1080 | 1440 => "Streaming above 720p needs Nitro, or a server boosted to Level 2.",
        _ => "Streaming at 60 FPS needs Nitro, or a server boosted to Level 1.",
    }
}

/// The "p" number Discord's badge shows for a picture: the standard tier (360, 480, 720,
/// 1080, 1440, 2160) its height is within 5 % of, so a 1920x1072 cropped window or a
/// decoder's 1088-row surface still reads as "1080p"; other heights show as they are.
/// Judged by height only: an ultrawide 2560x1080 share is "1080p", as Discord has it.
pub fn quality_tier(_width: u32, height: u32) -> u32 {
    [360u32, 480, 720, 1080, 1440, 2160].into_iter().find(|tier| height.abs_diff(*tier) * 20 <= *tier).unwrap_or(height)
}

/// Frame rates read as the standard rates when they're within a frame or two of them:
/// a 60 fps stream decoded at 58-59 fps is "60FPS", like Discord shows it.
pub fn quality_fps(fps: f32) -> u32 {
    let rounded = fps.round() as u32;
    [15u32, 24, 30, 60].into_iter().find(|rate| rounded.abs_diff(*rate) <= 2).unwrap_or(rounded)
}

fn ids(v: &Value) -> Vec<Id> {
    v.as_array().into_iter().flatten().filter_map(|x| x.as_str().and_then(|s| s.parse().ok()).map(Id)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_on_the_stage_waits_only_for_a_double_click_that_means_something() {
        use StageClick::{FullScreen, Grid, Nothing};
        let click = |clicks, waiting, now, grid, full| stage_click(clicks, waiting, now, 0.3, grid, full);
        // As it comes: only a double-click does something.
        assert_eq!(click(1, None, 10.0, false, true), (Nothing, None));
        assert_eq!(click(2, None, 10.1, false, true), (FullScreen, None));
        // Both on: the grid once no second click came, full screen when it did.
        let (now, due) = click(1, None, 10.0, true, true);
        assert_eq!(now, Nothing);
        assert_eq!(click(0, due, 10.2, true, true), (Nothing, due));
        assert_eq!(click(0, due, 10.31, true, true), (Grid, None));
        assert_eq!(click(2, due, 10.2, true, true), (FullScreen, None));
        // No double-click to wait for: at once, and the second click of a habit is nothing.
        assert_eq!(click(1, None, 10.0, true, false), (Grid, None));
        assert_eq!(click(2, None, 10.1, true, false), (Nothing, None));
        // Both off.
        assert_eq!(click(1, None, 10.0, false, false), (Nothing, None));
        assert_eq!(click(2, None, 10.1, false, false), (Nothing, None));
    }

    #[test]
    fn a_dropped_stream_connection_is_opened_again() {
        let start = Instant::now();
        let mut setup = Setup { up_since: Some(start), ..Default::default() };
        let mut now = start + Duration::from_secs(5);
        for wait in STREAM_BACKOFF {
            assert!(setup.reconnects("Discord stream connection lost", false, now));
            assert_eq!(setup.again_at, Some(now + wait));
            now += wait;
        }
        // Never up in between: the stream ends.
        assert!(!setup.reconnects("Discord stream connection lost", false, now));
        // Up for a while: the count starts over.
        setup.up_since = Some(now);
        assert!(setup.reconnects("Discord stream heartbeat was not acknowledged", false, now + STREAM_STABLE));
        // The network is still away, or the way for the video went first.
        for reason in ["Stream connection failed", "Could not connect stream UDP socket", "Voice UDP keepalive failed", "Stream RTCP send failed", "Stream retransmission failed"] {
            assert!(Setup::default().reconnects(reason, false, now), "{reason}");
        }
        // It got end-to-end encryption meanwhile: the next connection has it.
        assert!(Setup::default().reconnects("Stream connection closed, as it is end-to-end encrypted from now on", true, now));
        // It has none: it goes on only for somebody who agreed to that.
        for reason in ["Discord did not negotiate encrypted stream media", "Discord requested a stream encryption downgrade"] {
            assert!(not_end_to_end(reason) && Setup::default().reconnects(reason, true, now), "{reason}");
        }
        // What is shared ended, or Discord refused the stream: no use trying again.
        for reason in ["Discord voice requires DAVE end-to-end encryption (4017)", "Discord voice: unknown encryption mode (4016)", "Discord did not negotiate encrypted stream media", "Stream DAVE external sender validation failed", "Required stream transport encryption is unavailable", "The selected screen or window stopped sharing", "Discord requested a stream encryption downgrade", "Unsupported stream DAVE version"] {
            assert!(!Setup::default().reconnects(reason, false, now), "{reason}");
        }
    }

    #[test]
    fn stream_qualities_follow_discords_nitro_and_boost_rules() {
        use super::stream_quality_allowed as allowed;
        // (premium type, server boost level) and what each may pick, from
        // Discord web's quality table (Source needs Nitro, 1080p/1440p need
        // Nitro Classic/Nitro or Level 2, 720p60 Nitro Classic/Nitro or Level 1).
        let free = (0, None);
        for (who, tier) in [free, (3, None), (0, Some(0))] {
            assert!(allowed(who, tier, 720, 30) && allowed(who, tier, 720, 15));
            assert!(!allowed(who, tier, 720, 60));
            assert!(!allowed(who, tier, 1080, 30) && !allowed(who, tier, 1440, 15));
            assert!(!allowed(who, tier, 0, 30));
            assert!(allowed(who, tier, 0, 5), "Screenshare without Nitro");
        }
        assert!(allowed(0, Some(1), 720, 60) && !allowed(0, Some(1), 1080, 30));
        assert!(allowed(0, Some(2), 1080, 60) && allowed(0, Some(3), 1440, 60));
        assert!(!allowed(0, Some(3), 0, 15), "Source needs Nitro whatever the boosts");
        assert!(allowed(1, None, 1440, 60) && allowed(1, None, 720, 60) && !allowed(1, None, 0, 60));
        assert!(allowed(2, None, 0, 60) && allowed(2, None, 1080, 60));
    }

    #[test]
    fn stream_modes_follow_discords_preset_table() {
        let q = |max_height, fps| voice::StreamQuality { max_height, fps };
        let custom = q(1080, 15);
        // Gaming: the best of 1440p60, 1080p60, 720p60 and 720p30 allowed.
        assert_eq!(preset_quality(PRESET_GAMING, 0, None, custom), q(720, 30));
        assert_eq!(preset_quality(PRESET_GAMING, 3, Some(0), custom), q(720, 30));
        assert_eq!(preset_quality(PRESET_GAMING, 0, Some(1), custom), q(720, 60));
        assert_eq!(preset_quality(PRESET_GAMING, 0, Some(2), custom), q(1440, 60));
        assert_eq!(preset_quality(PRESET_GAMING, 1, None, custom), q(1440, 60));
        // Screenshare: Source at 15 FPS with Nitro, at 5 without.
        assert_eq!(preset_quality(PRESET_SCREENSHARE, 0, Some(3), custom), q(0, 5));
        assert_eq!(preset_quality(PRESET_SCREENSHARE, 1, None, custom), q(0, 5));
        assert_eq!(preset_quality(PRESET_SCREENSHARE, 2, None, custom), q(0, 15));
        assert_eq!(preset_quality(PRESET_CUSTOM, 0, None, custom), custom);
    }

    #[test]
    fn a_quality_picked_while_live_keeps_the_other_half() {
        let q = |max_height, fps| voice::StreamQuality { max_height, fps };
        assert_eq!(adjustable_quality(PRESET_GAMING, q(1440, 60)), q(1440, 60));
        assert_eq!(adjustable_quality(PRESET_CUSTOM, q(720, 15)), q(720, 15));
        // From Screenshare (5 FPS, or 15 with Nitro) a resolution comes at 30 FPS.
        assert_eq!(adjustable_quality(PRESET_SCREENSHARE, q(0, 5)), q(0, 30));
        assert_eq!(adjustable_quality(PRESET_SCREENSHARE, q(0, 15)), q(0, 30));
        // The settings changed since it went live: still a rate you can pick.
        assert_eq!(adjustable_quality(PRESET_GAMING, q(0, 5)), q(0, 30));
    }

    #[test]
    fn the_stream_menu_locks_what_you_cant_stream_at() {
        let q = |max_height, fps| voice::StreamQuality { max_height, fps };
        let stream = |premium, tier| OwnStream { quality: q(720, 30), audio: true, up: true, base: q(720, 30), premium, tier };
        assert_eq!(stream(0, None).needs(q(720, 30)), None);
        assert_eq!(stream(0, None).needs(q(720, 60)), Some(stream_quality_needs(720)));
        assert_eq!(stream(0, Some(1)).needs(q(1080, 30)), Some(stream_quality_needs(1080)));
        assert_eq!(stream(2, None).needs(q(0, 60)), None);
    }

    #[test]
    fn quality_badges_read_like_discords() {
        assert_eq!(quality_tier(2560, 1440), 1440);
        assert_eq!(quality_tier(2560, 1417), 1440, "a cropped 1440p window");
        assert_eq!(quality_tier(1920, 1088), 1080, "a decoder's padded surface");
        assert_eq!(quality_tier(2560, 1080), 1080, "ultrawide is judged by height");
        assert_eq!(quality_tier(1280, 720), 720);
        assert_eq!(quality_tier(1000, 900), 900, "odd sizes show their own height");
        assert_eq!(quality_fps(59.4), 60);
        assert_eq!(quality_fps(29.6), 30);
        assert_eq!(quality_fps(45.0), 45);
        let stats = voice::StreamStats { codec: "H264", width: 2560, height: 1440, fps: 58.7, ..Default::default() };
        assert_eq!(RustCord::quality_label(&stats).as_deref(), Some("1440p 60FPS"));
        assert!(RustCord::quality_label(&voice::StreamStats::default()).is_none());
    }
}
