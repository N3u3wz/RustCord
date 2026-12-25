// Adapted from Serein (https://github.com/ViceVerse-cz/Serein) at commit a0e72cc,
// files `crates/discord-voice/src/screen.rs` and `crates/client-core/src/screen.rs`
// (`Settings`).
// Copyright (c) 2026 Serein contributors. Licensed under MIT OR Apache-2.0; RustCord's
// modifications are under the same terms. See crates/voice/NOTICE.md.
//
// RustCord changes: screen capture on Windows and Linux (macOS capture removed; other
// platforms report that sharing is unsupported; Linux capture is in `screen/*_linux.rs`,
// adapted from a later Serein); cameras on Windows, Linux and, experimentally, macOS;
// RustCord's quality presets and Discord-like bitrates; a
// downscaled (1280 wide), demand-driven preview instead of a full-size one; raw frame
// buffers recycled between capture and encoder; 5 s keyframe interval; statistics.
// Pacing, keyframe handling, bitrate adaptation and the encoder fallback follow Serein.
//! Explicitly selected, memory-only screen capture and H.264 encoding for Go Live.
use crate::{stats::Counters, video_receive::VideoSink};
#[cfg(any(target_os = "windows", target_os = "macos"))]
use crate::{stats::Engine, video_receive::Publisher};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
};

#[cfg(target_os = "linux")]
#[path = "screen/audio_linux.rs"]
mod audio_linux;
#[cfg(target_os = "windows")]
#[path = "screen/camera_windows.rs"]
pub(crate) mod camera;
#[cfg(target_os = "macos")]
#[path = "screen/camera_macos.rs"]
pub(crate) mod camera;
#[cfg(target_os = "linux")]
#[path = "screen/camera_linux.rs"]
pub(crate) mod camera;
#[cfg(target_os = "windows")]
#[path = "screen/camera_dshow_windows.rs"]
mod camera_dshow;
#[cfg(target_os = "windows")]
#[path = "screen/capture_windows.rs"]
mod capture;
#[cfg(any(test, target_os = "windows", target_os = "macos"))]
#[path = "screen/convert.rs"]
mod convert;
#[cfg(any(test, target_os = "windows", target_os = "macos", target_os = "linux"))]
#[path = "screen/device_audio.rs"]
mod device_audio;
#[cfg(target_os = "linux")]
#[path = "screen/gstreamer_linux.rs"]
mod gstreamer;
#[cfg(target_os = "windows")]
#[path = "video_encode_windows.rs"]
mod hardware;
#[cfg(target_os = "linux")]
#[path = "screen/linux.rs"]
mod linux;
#[cfg(target_os = "linux")]
#[path = "screen/portal_linux.rs"]
mod portal;
#[cfg(target_os = "linux")]
#[path = "screen/pulse_linux.rs"]
mod pulse;

/// The desktop's own choice of screen or window, approved before going live (Linux's
/// screen-sharing portal).
#[cfg(target_os = "linux")]
pub(crate) use linux::Pick;
/// Only Linux's portal picks outside RustCord.
#[cfg(not(target_os = "linux"))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Pick {}

pub(crate) const MAX_RAW_BYTES: usize = 3840 * 2160 * 4;
pub(crate) const MAX_ENCODED_BYTES: usize = 2 * 1024 * 1024;
/// Widest local preview handed to the application: sharp on a large tile, yet a quarter of
/// a 1440p frame's pixels.
pub(crate) const PREVIEW_WIDTH: usize = 1280;
/// Seconds between periodic keyframes. Viewers that lose a picture or join late ask for
/// one (PLI); the periodic ones only bound recovery if such a request gets lost. Each IDR
/// costs many predicted frames' worth of bits, so they are kept rare (Serein used 2 s).
pub(crate) const KEYFRAME_SECONDS: u32 = 5;
/// The preview refreshes at most this often, and only while the application reads it.
#[cfg(any(target_os = "windows", target_os = "macos"))]
const PREVIEW_INTERVAL: std::time::Duration = std::time::Duration::from_millis(66);
/// Longest system-audio chunk accepted from the OS: 100 ms of 48 kHz stereo.
pub(crate) const MAX_AUDIO_SAMPLES: usize = 4800 * 2;
pub(crate) const MAX_SHARE_WIDTH: u32 = 3840;
pub(crate) const MAX_SHARE_HEIGHT: u32 = 2160;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SourceId {
    Display(u64),
    Window(u64),
    /// RustCord: a webcam (see `screen/camera_windows.rs`, `screen/camera_macos.rs` and
    /// `screen/camera_linux.rs`).
    Camera(u64),
    /// Linux: the desktop's screen-sharing portal asks which screen or window once the
    /// share starts, so the picture is sized after that pick ([`Settings::fitted_to`]).
    Portal,
    /// Every monitor of a native X11 session, captured without a portal.
    X11Desktop,
}
impl SourceId {
    pub fn encode(self) -> String {
        match self {
            Self::Display(id) => format!("display:{id}"),
            Self::Window(id) => format!("window:{id}"),
            Self::Camera(id) => format!("camera:{id}"),
            Self::Portal => "portal".into(),
            Self::X11Desktop => "x11-desktop".into(),
        }
    }
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "portal" => return Some(Self::Portal),
            "x11-desktop" => return Some(Self::X11Desktop),
            _ => {}
        }
        let (kind, id) = text.split_once(':')?;
        let id = id.parse().ok().filter(|id| *id != 0)?;
        match kind {
            "display" => Some(Self::Display(id)),
            "window" => Some(Self::Window(id)),
            "camera" => Some(Self::Camera(id)),
            _ => None,
        }
    }
}

/// A camera's id from the system's stable name for it (FNV-1a; never zero, which is "no
/// source").
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(crate) fn camera_id(link: &str) -> u64 {
    link.bytes()
        .fold(0xcbf2_9ce4_8422_2325u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
        })
        .max(1)
}

/// One shareable monitor or window as the platform reports it.
#[cfg_attr(not(any(target_os = "windows", target_os = "linux")), allow(dead_code))]
pub(crate) struct NativeSource {
    pub id: SourceId,
    pub name: String,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Settings {
    pub source: SourceId,
    /// Encoded picture size; the source is scaled (letterboxed) into it.
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub cursor: bool,
    /// Share system audio with the screen; call microphone settings are independent.
    pub audio: bool,
    /// The window is a game's: when the game replaces it, its new one is shared
    /// ([`crate::ScreenSource::game`]).
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    pub follow: bool,
}
impl Settings {
    /// The encoded size for a source and a quality: at most `max_height` tall (0 keeps the
    /// source height), the source's aspect ratio, even dimensions, never above 4K.
    pub fn new(
        source: SourceId,
        (source_width, source_height): (u32, u32),
        quality: crate::StreamQuality,
        audio: bool,
    ) -> Result<Self, &'static str> {
        if source_width < 2 || source_height < 2 {
            return Err("Selected source dimensions are unavailable");
        }
        let (sw, sh) = (u64::from(source_width), u64::from(source_height));
        let mut height = if quality.max_height == 0 {
            sh
        } else {
            sh.min(u64::from(quality.max_height.max(2)))
        };
        let mut width = (sw * height + sh / 2) / sh;
        // Fit inside 3840x2160 (an ultrawide or 5K source at "source" quality).
        if width > u64::from(MAX_SHARE_WIDTH) {
            height = height * u64::from(MAX_SHARE_WIDTH) / width;
            width = u64::from(MAX_SHARE_WIDTH);
        }
        if height > u64::from(MAX_SHARE_HEIGHT) {
            width = width * u64::from(MAX_SHARE_HEIGHT) / height;
            height = u64::from(MAX_SHARE_HEIGHT);
        }
        let even = |value: u64| u32::try_from(value & !1).unwrap_or(0).max(2);
        let settings = Self {
            source,
            width: even(width),
            height: even(height),
            fps: match quality.fps {
                0..=9 => 5,
                10..=22 => 15,
                23..=45 => 30,
                _ => 60,
            },
            cursor: true,
            audio,
            follow: false,
        };
        if !settings.valid() {
            return Err("Screen sharing is unavailable for these settings");
        }
        Ok(settings)
    }

    /// Settings chosen before the source was known (a portal pick) narrowed to the source's
    /// `width`x`height`: a source inside the current size keeps its own (even) size, a larger
    /// one is scaled down onto one edge at its own aspect ratio. Never upscaled, and never
    /// larger than the current size, which the stream already announced to Discord.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn fitted_to(self, width: u32, height: u32) -> Self {
        /// OpenH264, the software fallback, refuses shorter edges.
        const MIN_EDGE: u64 = 16;
        if width == 0 || height == 0 {
            return self;
        }
        let (bound_width, bound_height) = (u64::from(self.width), u64::from(self.height));
        let (width, height) = (u64::from(width), u64::from(height));
        let (fitted_width, fitted_height) = if width <= bound_width && height <= bound_height {
            (width, height)
        } else {
            // The scaled edge rounds to the nearest even pixel.
            let scaled =
                |edge: u64, to: u64, from: u64| ((edge * to + from) / (2 * from) * 2).max(MIN_EDGE);
            if width * bound_height >= height * bound_width {
                (bound_width, scaled(height, bound_width, width))
            } else {
                (scaled(width, bound_height, height), bound_height)
            }
        };
        let even = |value: u64| u32::try_from(value & !1).unwrap_or(0);
        let fitted = Self {
            width: even(fitted_width),
            height: even(fitted_height),
            ..self
        };
        if fitted.valid() { fitted } else { self }
    }

    pub fn valid(self) -> bool {
        !matches!(
            self.source,
            SourceId::Display(0) | SourceId::Window(0) | SourceId::Camera(0)
        ) && self.width >= 2
            && self.height >= 2
            && self.width <= MAX_SHARE_WIDTH
            && self.height <= MAX_SHARE_HEIGHT
            && self.width.is_multiple_of(2)
            && self.height.is_multiple_of(2)
            && matches!(self.fps, 5 | 15 | 30 | 60 | 90 | 120)
    }

    /// Discord-like targets. At 30 fps: 2.5 Mbit/s at 480p, 4 at 720p, 7 at 1080p, 10 at
    /// 1440p and 14 at 4K, interpolated by pixel count in between. Closer frames predict
    /// better, so 60 fps needs 1.5x (1080p60 10.5, 1440p60 15), not 2x; 15 fps 0.7x and
    /// 5 fps (Discord's "Clearer text" without Nitro) 0.4x.
    /// Never above 20 Mbit/s (4K60).
    pub fn bit_rate(self) -> u32 {
        const POINTS: [(u64, u64); 5] = [
            (854 * 480, 2_500_000),
            (1280 * 720, 4_000_000),
            (1920 * 1080, 7_000_000),
            (2560 * 1440, 10_000_000),
            (3840 * 2160, 14_000_000),
        ];
        let pixels = u64::from(self.width) * u64::from(self.height);
        let (first_pixels, first_rate) = POINTS[0];
        let base = if pixels <= first_pixels {
            (first_rate * pixels / first_pixels).max(1_000_000)
        } else {
            POINTS.windows(2).find(|pair| pixels <= pair[1].0).map_or(
                POINTS[POINTS.len() - 1].1,
                |pair| {
                    let ((low, low_rate), (high, high_rate)) = (pair[0], pair[1]);
                    low_rate + (high_rate - low_rate) * (pixels - low) / (high - low)
                },
            )
        };
        let scaled = match self.fps {
            0..=5 => base * 2 / 5,
            6..=15 => base * 7 / 10,
            16..=30 => base,
            31..=60 => base * 3 / 2,
            61..=90 => base * 2,
            _ => base * 5 / 2,
        };
        u32::try_from(scaled.min(20_000_000)).unwrap_or(20_000_000)
    }
}

#[cfg_attr(not(any(target_os = "windows", target_os = "macos")), allow(dead_code))] // Windows and macOS capture.
pub(crate) struct RawFrame {
    pub width: u32,
    pub height: u32,
    pub stride: usize,
    pub data: Vec<u8>,
}

pub(crate) struct EncodedFrame {
    pub data: Vec<u8>,
    pub timestamp: u32,
    /// When `timestamp` was, on this computer's clock.
    pub captured: std::time::Instant,
    pub keyframe: bool,
}

#[derive(Debug)]
pub(crate) struct AudioChunk {
    pub samples: Vec<f32>,
    /// Capture generation; old buffers must not cross an encryption transition.
    pub epoch: u64,
}

/// The transport's side of one share.
pub(crate) struct Video {
    pub settings: Settings,
    pub frames: tokio::sync::mpsc::Receiver<EncodedFrame>,
    pub ready: Arc<AtomicBool>,
    pub keyframe: Arc<AtomicBool>,
    /// Transport feedback target in bits per second, bounded by the selected quality.
    pub bitrate: Arc<AtomicU32>,
    /// Interleaved 48 kHz stereo system audio, present only when the share requested it.
    pub audio: Option<tokio::sync::mpsc::Receiver<AudioChunk>>,
    pub audio_epoch: Arc<AtomicU64>,
    /// Why capture ended, set before `frames` closes.
    pub failure: Arc<std::sync::OnceLock<&'static str>>,
    /// The share's statistics, also written by the capture/encode worker.
    pub stats: Arc<Counters>,
}

/// Monitors first, then windows. On Linux, the desktop's own picker (and on a native X11
/// session also its monitors).
pub(crate) fn sources() -> Result<Vec<NativeSource>, &'static str> {
    #[cfg(target_os = "windows")]
    return capture::sources();
    #[cfg(target_os = "linux")]
    return Ok(linux::sources());
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    Err("Screen sharing is available on Windows and Linux only")
}

/// The other applications playing sound now, by name (Linux; elsewhere empty).
pub(crate) fn audio_apps() -> Vec<String> {
    #[cfg(target_os = "linux")]
    return audio_linux::playing();
    #[cfg(not(target_os = "linux"))]
    Vec::new()
}

/// Share only these applications' sound (`None`: every other application). Linux only; a
/// running share follows at once.
pub(crate) fn set_audio_apps(apps: Option<Vec<String>>) {
    #[cfg(target_os = "linux")]
    audio_linux::set_choice(apps);
    #[cfg(not(target_os = "linux"))]
    let _ = apps;
}

/// The applications chosen with [`set_audio_apps`].
pub(crate) fn chosen_audio_apps() -> Option<Vec<String>> {
    #[cfg(target_os = "linux")]
    return audio_linux::choice();
    #[cfg(not(target_os = "linux"))]
    None
}

/// One still of a source, at most `max_width` wide, as RGBA.
pub(crate) fn thumbnail(id: SourceId, max_width: usize) -> Option<(usize, usize, Vec<u8>)> {
    #[cfg(target_os = "windows")]
    {
        // A fresh thread gives WinRT its own apartment whatever the caller's thread uses.
        let frame = std::thread::Builder::new()
            .name("rustcord-thumbnail".into())
            .spawn(move || capture::thumbnail(id))
            .ok()?
            .join()
            .ok()??;
        let (width, height) = preview_size(frame.width as usize, frame.height as usize, max_width);
        let mut rgba = vec![0; width * height * 4];
        downscale_bgra(&frame, width, height, &mut rgba).ok()?;
        Some((width, height, rgba))
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (id, max_width);
        None
    }
}

/// Chosen audio input device (`AudioDevice::id`) for Go Live Devices streams (`None`: default).
static STREAM_INPUT_DEVICE: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

pub(crate) fn set_input_device(device: Option<String>) {
    *STREAM_INPUT_DEVICE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = device;
}

pub(crate) fn chosen_input_device() -> Option<String> {
    STREAM_INPUT_DEVICE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

/// Target capture size for a camera/device source from the selected stream quality.
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(crate) fn camera_want(quality: crate::StreamQuality) -> (u32, u32) {
    match quality.max_height {
        0 => (MAX_SHARE_WIDTH, MAX_SHARE_HEIGHT),
        height => {
            let height = height.clamp(2, MAX_SHARE_HEIGHT);
            let width = (u64::from(height) * 16 / 9).min(u64::from(MAX_SHARE_WIDTH)) as u32;
            (width, height)
        }
    }
}

/// The source's current native size. A portal pick isn't made yet: its size is the largest
/// share, which the quality narrows and the pick narrows again ([`Settings::fitted_to`]).
pub(crate) fn source_size(id: SourceId) -> Result<(u32, u32), &'static str> {
    #[cfg(target_os = "windows")]
    return capture::source_size(id);
    #[cfg(target_os = "linux")]
    return linux::source_size(id);
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        let _ = id;
        Err("Screen sharing is available on Windows and Linux only")
    }
}

/// The source's current native size for `quality`: cameras and capture devices are probed
/// at the target resolution and frame rate; displays and windows use [`source_size`].
pub(crate) fn source_size_for(
    id: SourceId,
    quality: crate::StreamQuality,
) -> Result<(u32, u32), &'static str> {
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    if let SourceId::Camera(device) = id {
        if !crate::settings::cameras_enabled() {
            return Err("Cameras on macOS are experimental and turned off");
        }
        #[cfg(target_os = "windows")]
        return camera::size_for(device, camera_want(quality), quality.fps);
        #[cfg(not(target_os = "windows"))]
        return camera::size(device, camera_want(quality));
    }
    let _ = quality;
    source_size(id)
}

/// A new source or quality for a running share (with the desktop's pick when the new source
/// is Linux's portal), and where its outcome goes.
type Change = (
    Settings,
    Option<Pick>,
    std::sync::mpsc::SyncSender<Result<(), &'static str>>,
);

/// The capture/encode worker of one share. Dropping it stops capture.
pub(crate) struct Worker {
    stop: Arc<AtomicBool>,
    ready: Arc<AtomicBool>,
    changes: std::sync::mpsc::Sender<Change>,
}

impl Worker {
    /// Start capturing. A portal source captures `pick`, or asks the desktop when there is
    /// none. Previews go to `preview` (whose wake tells the application), one each time
    /// `preview_wanted` is set, at most every 66 ms. `followed` is given the window a share
    /// goes on in, once its game has replaced the one that was picked (else 0).
    pub fn start(
        settings: Settings,
        pick: Option<Pick>,
        preview: VideoSink,
        preview_wanted: Arc<AtomicBool>,
        followed: Arc<AtomicU64>,
    ) -> Result<(Self, Video), &'static str> {
        Self::start_inner(settings, pick, preview, preview_wanted, followed, false)
    }

    /// Like [`Self::start`], keeping an audio queue open even when starting on a
    /// camera/device so a Go Live stream can send device audio or switch sources later.
    pub fn start_stream(
        settings: Settings,
        pick: Option<Pick>,
        preview: VideoSink,
        preview_wanted: Arc<AtomicBool>,
        followed: Arc<AtomicU64>,
    ) -> Result<(Self, Video), &'static str> {
        Self::start_inner(settings, pick, preview, preview_wanted, followed, true)
    }

    fn start_inner(
        settings: Settings,
        pick: Option<Pick>,
        preview: VideoSink,
        preview_wanted: Arc<AtomicBool>,
        followed: Arc<AtomicU64>,
        allow_audio: bool,
    ) -> Result<(Self, Video), &'static str> {
        // macOS: cameras only (experimental), no screens.
        let supported = cfg!(any(target_os = "windows", target_os = "linux"))
            || (cfg!(target_os = "macos") && matches!(settings.source, SourceId::Camera(_)));
        if !settings.valid() || !supported {
            return Err("Screen sharing is unavailable for these settings or this platform");
        }
        let stop = Arc::new(AtomicBool::new(false));
        let ready = Arc::new(AtomicBool::new(false));
        let audio_epoch = Arc::new(AtomicU64::new(0));
        let keyframe = Arc::new(AtomicBool::new(true));
        let bitrate = Arc::new(AtomicU32::new(settings.bit_rate()));
        let failure = Arc::new(std::sync::OnceLock::new());
        let stats = preview.stats.clone();
        stats.set_size(settings.width as usize, settings.height as usize);
        // A few frames of slack absorbs send jitter without forcing keyframes on every hiccup.
        let (send, frames) = tokio::sync::mpsc::channel(3);
        // A Go Live share keeps its audio queue open from the start (devices can carry
        // microphone/virtual-cable audio and switch to a screen/window with system audio);
        // a standalone camera preview has none.
        let (audio_send, audio) =
            if allow_audio || !matches!(settings.source, SourceId::Camera(_)) {
                let (send, receive) = tokio::sync::mpsc::channel(4);
                (Some(send), Some(receive))
            } else {
                (None, None)
            };
        let (changes, changed) = std::sync::mpsc::channel();
        let shared = Shared {
            settings,
            pick,
            stop: stop.clone(),
            ready: ready.clone(),
            keyframe: keyframe.clone(),
            bitrate: bitrate.clone(),
            audio_epoch: audio_epoch.clone(),
            preview,
            preview_wanted,
            followed,
        };
        let worker_failure = failure.clone();
        std::thread::Builder::new()
            .name("rustcord-screen".into())
            .spawn(move || {
                // The MFT event poll and capture pacing sleep 1 ms at a time.
                let _resolution = crate::timer::Resolution::acquire();
                // Ahead of a game that keeps every core busy (#43).
                let _priority = crate::timer::Realtime::capture("screen encoding");
                let result = encode_loop(&shared, &send, audio_send, &changed);
                shared.ready.store(false, Ordering::Release);
                if let Err(reason) = result {
                    let _ = worker_failure.set(reason);
                    // No picture will wake the application any more: this tells it to look.
                    (shared.preview.wake)();
                }
                // Closing the frame queue tells the transport capture ended.
                drop(send);
            })
            .map_err(|_| "Could not start screen capture worker")?;
        Ok((
            Self {
                stop,
                ready: ready.clone(),
                changes,
            },
            Video {
                settings,
                frames,
                ready,
                keyframe,
                bitrate,
                audio,
                audio_epoch,
                failure,
                stats,
            },
        ))
    }

    /// Share `settings` instead (another source, quality or system audio) without ending the
    /// share: the capture thread stops the old capture first, starts the new one, and goes
    /// back to the old one when that fails. The outcome arrives on the returned channel, which
    /// closes instead when the share has ended. A Linux portal source needs the desktop's
    /// `pick` (made beforehand: the share never asks the desktop again while it runs).
    pub fn change(
        &self,
        settings: Settings,
        pick: Option<Pick>,
    ) -> std::sync::mpsc::Receiver<Result<(), &'static str>> {
        let (reply, outcome) = std::sync::mpsc::sync_channel(1);
        if settings.valid() {
            let _ = self.changes.send((settings, pick, reply));
        } else {
            let _ = reply.send(Err("Screen sharing is unavailable for these settings"));
        }
        outcome
    }

    pub fn stop(&self) {
        self.ready.store(false, Ordering::Release);
        self.stop.store(true, Ordering::Release);
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The worker thread's view of the share.
#[cfg_attr(
    not(any(target_os = "windows", target_os = "macos", target_os = "linux")),
    allow(dead_code)
)]
struct Shared {
    settings: Settings,
    /// Linux: the portal pick to capture.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pick: Option<Pick>,
    stop: Arc<AtomicBool>,
    ready: Arc<AtomicBool>,
    keyframe: Arc<AtomicBool>,
    bitrate: Arc<AtomicU32>,
    audio_epoch: Arc<AtomicU64>,
    preview: VideoSink,
    preview_wanted: Arc<AtomicBool>,
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    followed: Arc<AtomicU64>,
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
fn encode_loop(
    _shared: &Shared,
    _send: &tokio::sync::mpsc::Sender<EncodedFrame>,
    _audio: Option<tokio::sync::mpsc::Sender<AudioChunk>>,
    _changes: &std::sync::mpsc::Receiver<Change>,
) -> Result<(), &'static str> {
    Err("Screen sharing is available on Windows and Linux only")
}

/// Linux captures, scales and (on the GPU where it can) encodes in one GStreamer pipeline.
#[cfg(target_os = "linux")]
fn encode_loop(
    shared: &Shared,
    send: &tokio::sync::mpsc::Sender<EncodedFrame>,
    audio: Option<tokio::sync::mpsc::Sender<AudioChunk>>,
    changes: &std::sync::mpsc::Receiver<Change>,
) -> Result<(), &'static str> {
    linux::run(shared, send, audio, changes)
}

/// One running capture and the queues between it and the encoder.
#[cfg(any(target_os = "windows", target_os = "macos"))]
struct Capturing {
    frames: std::sync::mpsc::Receiver<RawFrame>,
    recycle: std::sync::mpsc::SyncSender<Vec<u8>>,
    /// Set by the capture when its source closes or fails, and on drop to stop it.
    stopped: Arc<AtomicBool>,
    /// A picture the encoder has not taken yet; the capture skips pictures meanwhile.
    pending: Arc<AtomicBool>,
    /// Windows: unfreezes a game whose exclusive fullscreen froze the picture.
    #[cfg(target_os = "windows")]
    fullscreen: Option<capture::Watch>,
    /// Dropping it ends the capture.
    _source: Box<dyn std::any::Any>,
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
impl Capturing {
    fn start(
        settings: Settings,
        shared: &Shared,
        audio: Option<tokio::sync::mpsc::Sender<AudioChunk>>,
    ) -> Result<Self, &'static str> {
        let (frames_send, frames) = std::sync::mpsc::sync_channel(1);
        let (recycle, recycled) = std::sync::mpsc::sync_channel::<Vec<u8>>(2);
        let stopped = Arc::new(AtomicBool::new(false));
        let pending = Arc::new(AtomicBool::new(false));
        #[cfg(target_os = "windows")]
        let mut fullscreen = None;
        let source: Box<dyn std::any::Any> = match settings.source {
            SourceId::Camera(id) => {
                let outputs = camera::Outputs {
                    frames: frames_send,
                    recycle: recycled,
                    stop: stopped.clone(),
                    pending: pending.clone(),
                    cancel: shared.stop.clone(),
                };
                #[cfg(target_os = "windows")]
                let opened = camera::Camera::start_for(
                    id,
                    (settings.width, settings.height),
                    settings.fps,
                    outputs,
                )?;
                #[cfg(not(target_os = "windows"))]
                let opened =
                    camera::Camera::start(id, (settings.width, settings.height), outputs)?;
                let mic = if settings.audio {
                    audio.and_then(|send| {
                        match device_audio::DeviceAudio::start(
                            chosen_input_device(),
                            send,
                            shared.ready.clone(),
                            shared.audio_epoch.clone(),
                        ) {
                            Ok(mic) => Some(mic),
                            Err(error) => {
                                log::warn!("Go Live: device audio could not start ({error})");
                                None
                            }
                        }
                    })
                } else {
                    None
                };
                Box::new((opened, mic))
            }
            #[cfg(target_os = "windows")]
            _ => {
                let mut capture = capture::Capture::start(
                    settings,
                    capture::Outputs {
                        frames: frames_send,
                        recycle: recycled,
                        audio: audio.filter(|_| settings.audio),
                        stop: stopped.clone(),
                        ready: shared.ready.clone(),
                        audio_epoch: shared.audio_epoch.clone(),
                        pending: pending.clone(),
                        cancel: shared.stop.clone(),
                    },
                )?;
                fullscreen = capture.take_watch();
                Box::new(capture)
            }
            #[cfg(not(target_os = "windows"))]
            _ => {
                let _ = audio;
                return Err("Screen sharing is available on Windows only");
            }
        };
        Ok(Self {
            frames,
            recycle,
            stopped,
            pending,
            #[cfg(target_os = "windows")]
            fullscreen,
            _source: source,
        })
    }
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
impl Drop for Capturing {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
    }
}

/// Takes a screen or window up again when its capture ends by itself: a game going
/// fullscreen changes the screen's mode, or closes its window and opens another (#578).
#[cfg(target_os = "windows")]
struct Resume {
    window: Option<capture::Followed>,
    /// Whether a new window of the application may take its place.
    follow: bool,
    /// The latest times it was taken up again.
    times: Vec<std::time::Instant>,
}

#[cfg(target_os = "windows")]
impl Resume {
    /// How long to look for it, and how often.
    const PATIENCE: std::time::Duration = std::time::Duration::from_secs(6);
    const PAUSE: std::time::Duration = std::time::Duration::from_millis(200);
    /// A capture that keeps ending is given up after this many in a minute.
    const MOST: usize = 5;

    fn new(settings: Settings) -> Self {
        Self {
            window: match settings.source {
                SourceId::Window(id) => capture::Followed::new(id),
                _ => None,
            },
            follow: settings.follow,
            times: Vec::new(),
        }
    }

    fn tick(&mut self) {
        if let Some(window) = &mut self.window {
            window.tick();
        }
    }

    /// The capture that carries on, or `None` when the share is `over` meanwhile.
    fn again(
        &mut self,
        settings: &mut Settings,
        shared: &Shared,
        audio: &Option<tokio::sync::mpsc::Sender<AudioChunk>>,
        over: impl Fn() -> bool,
    ) -> Result<Option<Capturing>, &'static str> {
        const ENDED: &str = "The selected screen or window stopped sharing";
        let lost = std::time::Instant::now();
        self.times
            .retain(|at| lost.duration_since(*at) < std::time::Duration::from_secs(60));
        if self.times.len() >= Self::MOST {
            return Err(ENDED);
        }
        self.times.push(lost);
        while lost.elapsed() < Self::PATIENCE {
            if over() {
                return Ok(None);
            }
            let source = match settings.source {
                SourceId::Window(_) => self
                    .window
                    .as_ref()
                    .and_then(|window| window.window(self.follow))
                    .map(SourceId::Window),
                source => Some(source),
            };
            if let Some(source) = source {
                let next = Settings { source, ..*settings };
                if let Ok(capture) = Capturing::start(next, shared, audio.clone()) {
                    log::info!(
                        "Go Live: the capture ended by itself; {} after {} ms",
                        if source == settings.source { "taken up again" } else { "following the application's new window" },
                        lost.elapsed().as_millis()
                    );
                    if source != settings.source
                        && let SourceId::Window(id) = source
                    {
                        self.window = capture::Followed::new(id);
                        shared.followed.store(id, Ordering::Release);
                    }
                    *settings = next;
                    return Ok(Some(capture));
                }
            }
            std::thread::sleep(Self::PAUSE);
        }
        Err(ENDED)
    }
}

/// Windows already paces screen pictures before GPU readback. A slow readback followed
/// by a fast one can deliver two on-time pictures close together. Only cameras and
/// repeats of the last picture for a keyframe request need pacing here.
#[cfg(any(test, target_os = "windows", target_os = "macos"))]
fn encode_due(
    settings: Settings,
    fresh: bool,
    now: std::time::Instant,
    next: &mut std::time::Instant,
) -> bool {
    use std::time::Duration;
    let interval = Duration::from_secs_f64(1.0 / f64::from(settings.fps));
    if fresh && matches!(settings.source, SourceId::Window(_) | SourceId::Display(_)) {
        *next = now + interval;
    } else {
        if now + Duration::from_millis(2) < *next {
            return false;
        }
        *next = (*next + interval).max(now + interval / 2);
    }
    true
}

/// Keep the last picture (including its pointer) pending if it arrives inside the
/// preview interval. A receive timeout can then publish it once if the desktop goes still.
#[cfg(any(target_os = "windows", target_os = "macos"))]
#[derive(Default)]
struct PreviewPacer {
    last: Option<std::time::Instant>,
    pending: bool,
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
impl PreviewPacer {
    fn due(&mut self, fresh: bool, now: std::time::Instant, wanted: &AtomicBool) -> bool {
        self.pending |= fresh;
        if !self.pending
            || self.last.is_some_and(|at| now.duration_since(at) < PREVIEW_INTERVAL)
            || !wanted.swap(false, Ordering::AcqRel)
        {
            return false;
        }
        self.pending = false;
        self.last = Some(now);
        true
    }
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn encode_loop(
    shared: &Shared,
    send: &tokio::sync::mpsc::Sender<EncodedFrame>,
    audio: Option<tokio::sync::mpsc::Sender<AudioChunk>>,
    changes: &std::sync::mpsc::Receiver<Change>,
) -> Result<(), &'static str> {
    use std::sync::mpsc;
    use std::time::{Duration, Instant};
    let Shared {
        stop,
        ready,
        keyframe,
        bitrate,
        audio_epoch,
        preview,
        preview_wanted,
        ..
    } = shared;
    let mut settings = shared.settings;
    if stop.load(Ordering::Acquire) || send.is_closed() {
        return Ok(());
    }
    // RTP timestamps count from the start of this share, across changes of what it shows.
    let origin = Instant::now();
    let mut capture = Capturing::start(settings, shared, audio.clone())?;
    #[cfg(target_os = "windows")]
    let mut resume = Resume::new(settings);
    let mut encoding: Option<ScreenEncoder> = None;
    let mut first_frame_deadline = Some(Instant::now() + Duration::from_secs(15));
    let mut next_frame = Instant::now();
    let mut latest_frame: Option<RawFrame> = None;
    let mut publisher = Publisher::new(preview.clone());
    let mut preview_pacer = PreviewPacer::default();

    while !stop.load(Ordering::Acquire) && !send.is_closed() {
        let mut switched = false;
        if let Ok((next, _, reply)) = changes.try_recv() {
            // The old capture ends before the new one starts: Windows 10 duplicates a screen
            // for one capture at a time.
            drop(capture);
            let started = Capturing::start(next, shared, audio.clone());
            if started.is_ok() {
                shared.followed.store(0, Ordering::Release);
            }
            let _ = reply.send(started.as_ref().map(|_| ()).map_err(|error| *error));
            capture = match started {
                Ok(started) => {
                    settings = next;
                    started
                }
                // What was shared before carries on; if even that fails, the share ends.
                Err(_) => Capturing::start(settings, shared, audio.clone())?,
            };
            switched = true;
            #[cfg(target_os = "windows")]
            {
                resume = Resume::new(settings);
            }
        } else if capture.stopped.load(Ordering::Acquire) {
            if matches!(settings.source, SourceId::Camera(_)) {
                return Err("The camera stopped; it may have been unplugged");
            }
            #[cfg(not(target_os = "windows"))]
            return Err("The selected screen or window stopped sharing");
            #[cfg(target_os = "windows")]
            {
                drop(capture);
                let over = || stop.load(Ordering::Acquire) || send.is_closed();
                match resume.again(&mut settings, shared, &audio, over)? {
                    Some(again) => capture = again,
                    None => return Ok(()),
                }
                switched = true;
            }
        }
        if switched {
            // A new size or rate needs a new encoder, which starts with a keyframe; system
            // audio from the old capture is left behind.
            audio_epoch.fetch_add(1, Ordering::AcqRel);
            preview
                .stats
                .set_size(settings.width as usize, settings.height as usize);
            encoding = None;
            keyframe.store(true, Ordering::Release);
            latest_frame = None;
            preview_pacer = PreviewPacer::default();
            first_frame_deadline = Some(Instant::now() + Duration::from_secs(15));
            next_frame = Instant::now();
        }
        let frame = match capture.frames.recv_timeout(Duration::from_millis(100)) {
            Ok(frame) => {
                capture.pending.store(false, Ordering::Release);
                Some(frame)
            }
            Err(_) if stop.load(Ordering::Acquire) || send.is_closed() => break,
            // The capture has just ended by itself: seen to above.
            Err(mpsc::RecvTimeoutError::Disconnected) if capture.stopped.load(Ordering::Acquire) => {
                continue;
            }
            Err(mpsc::RecvTimeoutError::Timeout)
                if first_frame_deadline.is_none_or(|deadline| Instant::now() < deadline) =>
            {
                None
            }
            // A game picked from RustCord is minimized until the switch back to it.
            #[cfg(target_os = "windows")]
            Err(mpsc::RecvTimeoutError::Timeout) if capture::source_minimized(settings.source) => {
                first_frame_deadline = Some(Instant::now() + Duration::from_secs(15));
                None
            }
            Err(_) => {
                return Err(
                    "No screen frames received; check the selected source and screen recording permission",
                );
            }
        };
        if stop.load(Ordering::Acquire) || send.is_closed() {
            break;
        }
        #[cfg(target_os = "windows")]
        {
            if let Some(watch) = &mut capture.fullscreen {
                watch.tick();
            }
            resume.tick();
        }
        let now = Instant::now();
        let fresh = frame.is_some();
        if fresh {
            first_frame_deadline = None;
        }
        let previous = latest_frame.take();
        let encode = retain_screen_frame(
            &mut latest_frame,
            previous,
            frame,
            ready.load(Ordering::Acquire),
            keyframe.load(Ordering::Acquire),
            &capture.recycle,
        )?;
        if preview_pacer.due(fresh, now, preview_wanted) {
            let frame = latest_frame.as_ref().expect("pending preview frame");
            let (width, height) =
                preview_size(frame.width as usize, frame.height as usize, PREVIEW_WIDTH);
            let mut result = Ok(());
            publisher.publish(width, height, |out| {
                result = downscale_bgra(frame, width, height, out);
            })?;
            result?;
        }
        // Local capture remains available while alone; only secure media is encoded or queued.
        if !ready.load(Ordering::Acquire) {
            encoding = None;
            keyframe.store(true, Ordering::Release);
            continue;
        }
        if !encode {
            continue;
        }
        if !encode_due(settings, fresh, now, &mut next_frame) {
            continue;
        }
        // Drop before encoding while the transport is behind, so the encoder never references
        // a picture the receiver did not get.
        if send.capacity() == 0 {
            preview.stats.dropped(1);
            continue;
        }
        let target = bitrate
            .load(Ordering::Acquire)
            .clamp(250_000, settings.bit_rate());
        if encoding.is_none() {
            encoding = Some(ScreenEncoder::new(settings, target)?);
        }
        let encoder = encoding.as_mut().expect("secure screen encoder");
        if encoder.set_bitrate(target)? {
            keyframe.store(true, Ordering::Release);
        }
        // Retain one current source snapshot, never encoded media, for a viewer's keyframe
        // request on an unchanged desktop.
        let force_keyframe = keyframe.swap(false, Ordering::AcqRel);
        let (data, is_keyframe) = encoder.encode(
            latest_frame.as_ref().expect("latest screen frame"),
            force_keyframe,
        )?;
        preview.stats.set_engine(encoder.engine());
        if force_keyframe && (data.is_empty() || !is_keyframe) {
            keyframe.store(true, Ordering::Release);
        }
        if data.is_empty() {
            preview.stats.dropped(1);
            continue;
        }
        if !ready.load(Ordering::Acquire) || stop.load(Ordering::Acquire) {
            continue;
        }
        let frame = EncodedFrame {
            data,
            // When the picture was taken, not when its encoding ended: how long that took
            // differs from picture to picture, and viewers pace them by this.
            timestamp: (now.duration_since(origin).as_micros() * 90 / 1000) as u32,
            captured: now,
            keyframe: is_keyframe,
        };
        if send.try_send(frame).is_err() {
            preview.stats.dropped(1);
            keyframe.store(true, Ordering::Release);
        }
    }
    Ok(())
}

/// Keep the newest captured picture (returning the replaced buffer to capture) and decide
/// whether to encode now: fresh pictures always, the retained one for a keyframe request.
#[cfg_attr(not(any(target_os = "windows", target_os = "macos")), allow(dead_code))] // Windows and macOS capture.
fn retain_screen_frame(
    latest: &mut Option<RawFrame>,
    previous: Option<RawFrame>,
    frame: Option<RawFrame>,
    ready: bool,
    keyframe: bool,
    recycle: &std::sync::mpsc::SyncSender<Vec<u8>>,
) -> Result<bool, &'static str> {
    let fresh = frame.is_some();
    match frame {
        Some(frame) => {
            if let Err(error) = validate_frame(&frame) {
                *latest = previous;
                return Err(error);
            }
            if let Some(previous) = previous {
                let _ = recycle.try_send(previous.data);
            }
            *latest = Some(frame);
        }
        None => *latest = previous,
    }
    Ok(ready && latest.is_some() && (fresh || keyframe))
}

/// Screen encoder preferring the Media Foundation hardware H.264 encoder and falling back
/// to OpenH264 when it is unavailable or fails mid-stream.
#[cfg(target_os = "windows")]
struct ScreenEncoder {
    software: Option<openh264::encoder::Encoder>,
    /// Reused I420 picture for OpenH264.
    i420: Vec<u8>,
    hardware: Option<hardware::Encoder>,
    settings: Settings,
    bitrate: u32,
    /// The previous picture was dropped after encoding: the next one must be a keyframe.
    restart: bool,
}

#[cfg(target_os = "windows")]
impl ScreenEncoder {
    fn new(settings: Settings, bitrate: u32) -> Result<Self, &'static str> {
        let config = hardware::Config {
            width: settings.width,
            height: settings.height,
            fps: settings.fps,
            bit_rate: bitrate,
            max_bytes: MAX_ENCODED_BYTES,
            keyframe_interval: settings.fps * KEYFRAME_SECONDS,
        };
        let hardware = crate::settings::video_hardware_acceleration()
            .then(|| hardware::Encoder::new(config).ok())
            .flatten();
        let software = if hardware.is_none() {
            Some(encoder(settings, bitrate)?)
        } else {
            None
        };
        Ok(Self {
            software,
            i420: Vec::new(),
            hardware,
            settings,
            bitrate,
            restart: false,
        })
    }

    fn set_bitrate(&mut self, bitrate: u32) -> Result<bool, &'static str> {
        if self.bitrate == bitrate {
            return Ok(false);
        }
        if self
            .hardware
            .as_mut()
            .is_some_and(|encoder| encoder.set_bitrate(bitrate).is_ok())
        {
            self.bitrate = bitrate;
            return Ok(false);
        }
        if self.hardware.is_none() {
            // OpenH264 exposes no safe runtime bitrate setter, and a restart costs an IDR:
            // follow only large moves so gradual recovery cannot cause a keyframe per second.
            if !software_rate_change(self.bitrate, bitrate) {
                return Ok(false);
            }
            self.software = Some(encoder(self.settings, bitrate)?);
            self.bitrate = bitrate;
        } else {
            // Reopen native encoders that refuse a live rate change at the target rate.
            // Release scarce hardware sessions before requesting their replacement.
            self.hardware = None;
            *self = Self::new(self.settings, bitrate)?;
        }
        Ok(true)
    }

    fn engine(&self) -> Engine {
        if self.hardware.is_some() {
            Engine::MediaFoundationHardware
        } else {
            Engine::OpenH264
        }
    }

    fn encode(
        &mut self,
        frame: &RawFrame,
        force_keyframe: bool,
    ) -> Result<(Vec<u8>, bool), &'static str> {
        let (width, height) = (self.settings.width as usize, self.settings.height as usize);
        let force_keyframe = force_keyframe || self.restart;
        let mut software_force = force_keyframe;
        if let Some(hardware) = self.hardware.as_mut() {
            let encoded = hardware.encode_with(width * height * 3 / 2, force_keyframe, |picture| {
                convert::bgra_to_yuv420(frame, width, height, convert::Chroma::Interleaved, picture)
            });
            match encoded {
                Ok(encoded) => {
                    self.restart = false;
                    return Ok(encoded);
                }
                // One picture over the transport limit is dropped, not a broken encoder.
                // Later pictures would reference it, so the next one is a keyframe.
                Err(hardware::OVERSIZED) => {
                    self.restart = true;
                    return Ok((Vec::new(), false));
                }
                Err(_) => {}
            }
            // The viewer must restart from a keyframe once the software encoder takes over.
            self.hardware = None;
            self.software = Some(encoder(self.settings, self.bitrate)?);
            software_force = true;
        }
        encode_bgra(
            self.software.as_mut().expect("software screen encoder"),
            &mut self.i420,
            frame,
            (width, height),
            software_force,
        )
    }
}

/// macOS (cameras only, experimental): OpenH264, without a hardware encoder yet.
#[cfg(target_os = "macos")]
struct ScreenEncoder {
    software: openh264::encoder::Encoder,
    /// Reused I420 picture.
    i420: Vec<u8>,
    settings: Settings,
    bitrate: u32,
}

#[cfg(target_os = "macos")]
impl ScreenEncoder {
    fn new(settings: Settings, bitrate: u32) -> Result<Self, &'static str> {
        Ok(Self {
            software: encoder(settings, bitrate)?,
            i420: Vec::new(),
            settings,
            bitrate,
        })
    }

    /// As on Windows without a hardware encoder: a restart (and a keyframe) only for
    /// large moves.
    fn set_bitrate(&mut self, bitrate: u32) -> Result<bool, &'static str> {
        if !software_rate_change(self.bitrate, bitrate) {
            return Ok(false);
        }
        self.software = encoder(self.settings, bitrate)?;
        self.bitrate = bitrate;
        Ok(true)
    }

    fn engine(&self) -> Engine {
        Engine::OpenH264
    }

    fn encode(
        &mut self,
        frame: &RawFrame,
        force_keyframe: bool,
    ) -> Result<(Vec<u8>, bool), &'static str> {
        let size = (self.settings.width as usize, self.settings.height as usize);
        encode_bgra(
            &mut self.software,
            &mut self.i420,
            frame,
            size,
            force_keyframe,
        )
    }
}

/// Scale `frame` into a reused I420 picture of `width` x `height` and encode it with
/// OpenH264.
#[cfg(any(target_os = "windows", target_os = "macos"))]
fn encode_bgra(
    encoder: &mut openh264::encoder::Encoder,
    i420: &mut Vec<u8>,
    frame: &RawFrame,
    (width, height): (usize, usize),
    force_keyframe: bool,
) -> Result<(Vec<u8>, bool), &'static str> {
    i420.resize(width * height * 3 / 2, 0);
    convert::bgra_to_yuv420(frame, width, height, convert::Chroma::Planar, i420)?;
    let (y, chroma) = i420.split_at(width * height);
    let (u, v) = chroma.split_at(width * height / 4);
    encode_yuv(
        encoder,
        &openh264::formats::YUVSlices::new(
            (y, u, v),
            (width, height),
            (width, width / 2, width / 2),
        ),
        force_keyframe,
    )
}

/// Whether a software encoder should restart for a new transport target.
pub(crate) fn software_rate_change(current: u32, target: u32) -> bool {
    // Always honor congestion cuts of at least 15%; grow in 25% steps.
    u64::from(target) * 100 <= u64::from(current) * 85
        || u64::from(target) * 100 >= u64::from(current) * 125
}

#[cfg(test)]
pub(crate) fn i420_to_nv12(
    y: &[u8],
    u: &[u8],
    v: &[u8],
    output: &mut [u8],
) -> Result<(), &'static str> {
    if u.len() != v.len() || y.len() != u.len() * 4 || output.len() != y.len() + u.len() + v.len() {
        return Err("Invalid screen encoder color planes");
    }
    output[..y.len()].copy_from_slice(y);
    for (pair, (&u, &v)) in output[y.len()..]
        .as_chunks_mut::<2>()
        .0
        .iter_mut()
        .zip(u.iter().zip(v))
    {
        pair.copy_from_slice(&[u, v]);
    }
    Ok(())
}

pub(crate) fn encoder(
    settings: Settings,
    bitrate: u32,
) -> Result<openh264::encoder::Encoder, &'static str> {
    use openh264::{
        OpenH264API,
        encoder::{
            BitRate, Complexity, Encoder, EncoderConfig, FrameRate, IntraFramePeriod,
            RateControlMode, UsageType,
        },
    };
    let config = EncoderConfig::new()
        .bitrate(BitRate::from_bps(
            bitrate.clamp(250_000, settings.bit_rate()),
        ))
        .max_frame_rate(FrameRate::from_hz(settings.fps as f32))
        .usage_type(UsageType::ScreenContentRealTime)
        .rate_control_mode(RateControlMode::Bitrate)
        .complexity(Complexity::Low)
        // RustCord: under a tight bitrate (Discord caps streams without Nitro near 4 Mbit/s)
        // OpenH264 kept the picture sharp by skipping frames, so 1080p60 fell to about 17 fps.
        // The frame rate asked for is kept; the picture is coarser instead.
        .skip_frames(false)
        .num_threads(encoder_threads())
        .intra_frame_period(IntraFramePeriod::from_num_frames(
            settings.fps * KEYFRAME_SECONDS,
        ));
    Encoder::with_api_config(OpenH264API::from_source(), config)
        .map_err(|_| "Screen video encoder is unavailable")
}

fn encoder_threads() -> u16 {
    std::thread::available_parallelism().map_or(2, |count| count.get().clamp(2, 8) as u16)
}

fn encode_yuv(
    encoder: &mut openh264::encoder::Encoder,
    yuv: &impl openh264::formats::YUVSource,
    force_keyframe: bool,
) -> Result<(Vec<u8>, bool), &'static str> {
    if force_keyframe {
        encoder.force_intra_frame();
    }
    let encoded = encoder
        .encode(yuv)
        .map_err(|_| "Screen video encoding failed")?;
    let is_keyframe = matches!(encoded.frame_type(), openh264::encoder::FrameType::IDR);
    let mut encoded_len = 0usize;
    for layer_index in 0..encoded.num_layers() {
        let layer = encoded
            .layer(layer_index)
            .ok_or("Screen video encoder returned an invalid layer")?;
        for nal_index in 0..layer.nal_count() {
            encoded_len = encoded_len
                .checked_add(
                    layer
                        .nal_unit(nal_index)
                        .ok_or("Screen video encoder returned an invalid NAL")?
                        .len(),
                )
                .filter(|length| *length <= MAX_ENCODED_BYTES)
                .ok_or("Encoded screen frame exceeds the sharing limit; choose a lower quality")?;
        }
    }
    let mut data = Vec::with_capacity(encoded_len);
    encoded.write_vec(&mut data);
    Ok((data, is_keyframe))
}

#[cfg_attr(not(any(target_os = "windows", target_os = "macos")), allow(dead_code))] // Windows and macOS capture.
fn validate_frame(frame: &RawFrame) -> Result<(usize, usize), &'static str> {
    let row_bytes = (frame.width as usize)
        .checked_mul(4)
        .ok_or("Screen capture returned an unsupported frame size")?;
    let required = frame
        .stride
        .checked_mul(frame.height as usize)
        .ok_or("Screen capture returned an unsupported frame size")?;
    // A pixel budget, not 3840 wide by 2160 tall: a portrait or ultrawide screen fits it too.
    if frame.width == 0
        || frame.height == 0
        || frame.data.len() > MAX_RAW_BYTES
        || frame.stride < row_bytes
        || required > frame.data.len()
    {
        return Err("Screen capture returned an unsupported frame size");
    }

    Ok((row_bytes, required))
}

/// A preview size at most `max_width` wide with the source's aspect ratio.
pub(crate) fn preview_size(width: usize, height: usize, max_width: usize) -> (usize, usize) {
    let max_width = max_width.max(1);
    if width <= max_width {
        return (width.max(1), height.max(1));
    }
    (max_width, ((height * max_width + width / 2) / width).max(1))
}

/// Scale a BGRA capture into RGBA (opaque), averaging a 2x2 tap footprint per pixel, in
/// parallel row bands (a 1280-wide preview of a 1440p capture is ~1M pixels).
#[cfg_attr(not(any(target_os = "windows", target_os = "macos")), allow(dead_code))] // Windows and macOS capture.
pub(crate) fn downscale_bgra(
    frame: &RawFrame,
    width: usize,
    height: usize,
    out: &mut [u8],
) -> Result<(), &'static str> {
    validate_frame(frame)?;
    if width == 0 || height == 0 || out.len() != width * height * 4 {
        return Err("Invalid screen preview size");
    }
    let (source_width, source_height) = (frame.width as usize, frame.height as usize);
    // Half a destination pixel apart, so a 4:1 reduction still averages spread-out samples.
    let step_x = (source_width / width / 2).min(source_width - 1);
    let step_y = (source_height / height / 2).min(source_height - 1);
    crate::video_rgba::for_each_band(out, width * 4, width * height, |first, rows| {
        for (index, line) in rows.chunks_exact_mut(width * 4).enumerate() {
            let y = first + index;
            let top = (y * source_height / height).min(source_height - 1);
            let bottom = (top + step_y).min(source_height - 1);
            let (top, bottom) = (
                &frame.data[top * frame.stride..],
                &frame.data[bottom * frame.stride..],
            );
            for (x, pixel) in line.chunks_exact_mut(4).enumerate() {
                let left = (x * source_width / width).min(source_width - 1);
                let right = (left + step_x).min(source_width - 1);
                let (left, right) = (left * 4, right * 4);
                for (channel, byte) in [2usize, 1, 0].into_iter().enumerate() {
                    let sum = u16::from(top[left + byte])
                        + u16::from(top[right + byte])
                        + u16::from(bottom[left + byte])
                        + u16::from(bottom[right + byte]);
                    pixel[channel] = ((sum + 2) / 4) as u8;
                }
                pixel[3] = 255;
            }
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quality(max_height: u32, fps: u32) -> crate::StreamQuality {
        crate::StreamQuality { max_height, fps }
    }

    #[test]
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    fn a_final_pointer_update_reaches_the_preview_once_on_idle() {
        use std::time::{Duration, Instant};
        let start = Instant::now();
        let wanted = AtomicBool::new(true);
        let mut preview = PreviewPacer::default();
        assert!(preview.due(true, start, &wanted));
        wanted.store(true, Ordering::Release);
        assert!(!preview.due(true, start + Duration::from_millis(17), &wanted));
        assert!(preview.due(false, start + Duration::from_millis(117), &wanted));
        wanted.store(true, Ordering::Release);
        assert!(!preview.due(false, start + Duration::from_millis(217), &wanted));
        assert!(wanted.load(Ordering::Acquire));
    }

    #[test]
    fn jitter_after_capture_does_not_drop_paced_screen_frames() {
        use std::time::{Duration, Instant};
        let start = Instant::now();
        for source in [SourceId::Display(1), SourceId::Window(2)] {
            let settings = Settings::new(source, (1920, 1080), quality(720, 60), false).unwrap();
            let mut next = start;
            // Captured at 0, 17, 33 and 50 ms, with alternating 13 and 1 ms readback.
            for ms in [13, 18, 46, 51] {
                assert!(encode_due(settings, true, start + Duration::from_millis(ms), &mut next));
            }
            assert!(!encode_due(settings, false, start + Duration::from_millis(55), &mut next));
            assert!(encode_due(settings, false, start + Duration::from_millis(68), &mut next));
        }
        let camera = Settings::new(SourceId::Camera(1), (1280, 720), quality(720, 30), false).unwrap();
        let mut next = start;
        assert!(encode_due(camera, true, start, &mut next));
        assert!(!encode_due(camera, true, start + Duration::from_millis(10), &mut next));
    }

    #[test]
    fn quality_presets_keep_aspect_ratio_even_sizes_and_serein_bitrates() {
        let source = SourceId::Display(7);
        let hd = Settings::new(source, (1920, 1080), quality(720, 30), false).unwrap();
        assert_eq!((hd.width, hd.height, hd.fps), (1280, 720, 30));
        assert_eq!(hd.bit_rate(), 4_000_000);
        let full = Settings::new(source, (2560, 1440), quality(1080, 60), true).unwrap();
        assert_eq!((full.width, full.height, full.fps), (1920, 1080, 60));
        assert_eq!(full.bit_rate(), 10_500_000);
        // Discord-like targets across the presets, 1440p included.
        let qhd = Settings::new(source, (2560, 1440), quality(1440, 60), false).unwrap();
        assert_eq!(
            (qhd.width, qhd.height, qhd.bit_rate()),
            (2560, 1440, 15_000_000)
        );
        let qhd30 = Settings::new(source, (3840, 2160), quality(1440, 30), false).unwrap();
        assert_eq!(
            (qhd30.width, qhd30.height, qhd30.bit_rate()),
            (2560, 1440, 10_000_000)
        );
        for (size, fps, expected) in [
            ((1920, 1080), 30, 7_000_000),
            ((1280, 720), 60, 6_000_000),
            ((1280, 720), 15, 2_800_000),
            ((1920, 1080), 5, 2_800_000),
            ((3840, 2160), 30, 14_000_000),
            ((3840, 2160), 60, 20_000_000),
            ((640, 360), 30, 1_405_152),
            ((320, 180), 30, 1_000_000),
        ] {
            let settings = Settings::new(source, size, quality(0, fps), false).unwrap();
            assert_eq!(settings.bit_rate(), expected, "{size:?}@{fps}");
        }
        // Monotonic in size between the anchor points.
        let mid = Settings::new(source, (2240, 1260), quality(0, 30), false).unwrap();
        assert!((7_000_001..10_000_000).contains(&mid.bit_rate()));
        let ultrawide = Settings::new(source, (3440, 1440), quality(720, 15), false).unwrap();
        assert_eq!(
            (ultrawide.width, ultrawide.height, ultrawide.fps),
            (1720, 720, 15)
        );
        // "Clearer text" without Nitro: Source at 5 fps.
        let text = Settings::new(source, (2560, 1440), quality(0, 5), false).unwrap();
        assert_eq!((text.width, text.height, text.fps), (2560, 1440, 5));
        // A small window is never upscaled; odd sizes become even.
        let window =
            Settings::new(SourceId::Window(9), (801, 601), quality(1080, 30), false).unwrap();
        assert_eq!((window.width, window.height), (800, 600));
        // "Source" keeps the native size, capped at 4K.
        let native = Settings::new(source, (5120, 2880), quality(0, 30), false).unwrap();
        assert_eq!((native.width, native.height), (3840, 2160));
        let super_wide = Settings::new(source, (7680, 2160), quality(0, 30), false).unwrap();
        assert_eq!((super_wide.width, super_wide.height), (3840, 1080));
        assert!(Settings::new(source, (1, 1), quality(720, 30), false).is_err());
        assert!(Settings::new(SourceId::Window(0), (1280, 720), quality(720, 30), false).is_err());
    }

    #[test]
    fn source_ids_round_trip_and_reject_garbage() {
        for id in [
            SourceId::Display(42),
            SourceId::Window(u64::MAX),
            SourceId::Portal,
            SourceId::X11Desktop,
        ] {
            assert_eq!(SourceId::parse(&id.encode()), Some(id));
        }
        for bad in [
            "",
            "display",
            "display:",
            "display:0",
            "window:x",
            "tab:3",
            "portal:1",
            "Portal",
        ] {
            assert_eq!(SourceId::parse(bad), None, "{bad}");
        }
    }

    /// A portal source is sized after the pick: inside the bound the quality chose (and the
    /// stream announced), at the picked source's aspect ratio, never upscaled.
    #[test]
    fn a_portal_pick_is_fitted_inside_the_announced_size() {
        let bound = |max_height| {
            Settings::new(
                SourceId::Portal,
                (3840, 2160),
                quality(max_height, 60),
                false,
            )
            .unwrap()
        };
        assert_eq!((bound(720).width, bound(720).height), (1280, 720));
        assert_eq!((bound(0).width, bound(0).height), (3840, 2160));
        let size = |settings: Settings| (settings.width, settings.height, settings.fps);
        // A larger monitor is scaled down onto the bound.
        assert_eq!(size(bound(1080).fitted_to(2560, 1440)), (1920, 1080, 60));
        // A smaller window keeps its own (even) size.
        assert_eq!(size(bound(1080).fitted_to(1001, 701)), (1000, 700, 60));
        // Ultrawide and portrait sources keep their shape inside the bound.
        assert_eq!(size(bound(1080).fitted_to(3440, 1440)), (1920, 804, 60));
        assert_eq!(size(bound(720).fitted_to(1440, 2560)), (406, 720, 60));
        // A sliver keeps an edge the encoder accepts; an unknown size changes nothing.
        assert_eq!(size(bound(720).fitted_to(4000, 2)), (1280, 16, 60));
        assert_eq!(size(bound(720).fitted_to(0, 1080)), (1280, 720, 60));
        assert!(bound(720).fitted_to(4000, 2).valid());
    }

    #[test]
    fn idle_screen_keyframe_uses_latest_snapshot_only_when_ready() {
        let frame = |value| RawFrame {
            width: 2,
            height: 2,
            stride: 8,
            data: vec![value; 16],
        };
        let (recycle, returned) = std::sync::mpsc::sync_channel(2);
        let mut latest = None;
        let step = |latest: &mut Option<RawFrame>, frame, ready, keyframe| {
            let previous = latest.take();
            retain_screen_frame(latest, previous, frame, ready, keyframe, &recycle)
        };
        assert!(!step(&mut latest, None, true, true).unwrap());
        assert!(step(&mut latest, Some(frame(1)), true, false).unwrap());
        assert!(!step(&mut latest, None, true, false).unwrap());
        assert!(step(&mut latest, None, true, true).unwrap());
        // A security pause keeps tracking the source without encoding. Its newest snapshot
        // can be freshly encoded after readiness, even if no further capture event arrives.
        assert!(!step(&mut latest, Some(frame(2)), false, true).unwrap());
        assert_eq!(
            returned.try_recv().unwrap(),
            vec![1; 16],
            "replaced buffer reused"
        );
        assert!(!step(&mut latest, None, false, true).unwrap());
        assert!(step(&mut latest, None, true, true).unwrap());
        assert_eq!(latest.as_ref().unwrap().data, vec![2; 16]);
        let mut oversized = frame(3);
        oversized.width = 3841;
        assert!(step(&mut latest, Some(oversized), true, true).is_err());
        assert_eq!(latest.unwrap().data, vec![2; 16]);
    }

    #[test]
    fn a_portrait_or_ultrawide_screen_is_shared() {
        // A 3840x1100 display turned to portrait: taller than 4K, yet fewer pixels.
        let tall = RawFrame {
            width: 1100,
            height: 3840,
            stride: 1100 * 4,
            data: vec![0; 1100 * 3840 * 4],
        };
        assert!(validate_frame(&tall).is_ok());
        let wide = RawFrame {
            width: 5120,
            height: 1440,
            stride: 5120 * 4,
            data: vec![0; 5120 * 1440 * 4],
        };
        assert!(validate_frame(&wide).is_ok());
        // More pixels than 4K stays refused.
        let big = RawFrame {
            width: 5120,
            height: 2160,
            stride: 5120 * 4,
            data: vec![0; 5120 * 2160 * 4],
        };
        assert!(validate_frame(&big).is_err());
        let source = SourceId::Display(1);
        let portrait = Settings::new(source, (1100, 3840), quality(1080, 30), false).unwrap();
        assert_eq!((portrait.width, portrait.height), (308, 1080));
    }

    #[test]
    fn preview_is_bounded_and_converts_padded_bgra() {
        let frame = RawFrame {
            width: 1,
            height: 2,
            stride: 8,
            data: vec![1, 2, 3, 0, 9, 9, 9, 9, 4, 5, 6, 0, 9, 9, 9, 9],
        };
        let mut out = [0; 8];
        downscale_bgra(&frame, 1, 2, &mut out).unwrap();
        assert_eq!(out, [3, 2, 1, 255, 6, 5, 4, 255]);
        assert_eq!(preview_size(3840, 2160, 640), (640, 360));
        assert_eq!(preview_size(320, 200, 640), (320, 200));
        assert_eq!(preview_size(2560, 1440, PREVIEW_WIDTH), (1280, 720));
        // A 4:1 reduction averages its taps.
        let wide = RawFrame {
            width: 4,
            height: 1,
            stride: 16,
            data: vec![0, 0, 0, 0, 0, 0, 0, 0, 200, 200, 200, 0, 200, 200, 200, 0],
        };
        let mut out = [0; 4];
        downscale_bgra(&wide, 1, 1, &mut out).unwrap();
        assert_eq!(out, [100, 100, 100, 255]);
        assert!(
            downscale_bgra(
                &RawFrame {
                    width: 2,
                    height: 2,
                    stride: 4,
                    data: vec![0; 8],
                },
                1,
                1,
                &mut out
            )
            .is_err()
        );
    }

    #[test]
    fn synthetic_frame_encodes_a_bounded_keyframe() {
        let settings =
            Settings::new(SourceId::Display(1), (1280, 720), quality(720, 30), false).unwrap();
        let frame = RawFrame {
            width: 64,
            height: 36,
            stride: 64 * 4 + 12,
            data: vec![255; (64 * 4 + 12) * 36],
        };
        let mut encoder = encoder(settings, settings.bit_rate()).unwrap();
        let (width, height) = (1280, 720);
        let mut i420 = vec![0; width * height * 3 / 2];
        convert::bgra_to_yuv420(&frame, width, height, convert::Chroma::Planar, &mut i420).unwrap();
        let (y, chroma) = i420.split_at(width * height);
        let (u, v) = chroma.split_at(width * height / 4);
        let (encoded, keyframe) = encode_yuv(
            &mut encoder,
            &openh264::formats::YUVSlices::new(
                (y, u, v),
                (width, height),
                (width, width / 2, width / 2),
            ),
            true,
        )
        .unwrap();
        assert!(keyframe);
        assert!(!encoded.is_empty() && encoded.len() <= MAX_ENCODED_BYTES);
        assert!(crate::video_codec::is_keyframe(&encoded));
        assert!(software_rate_change(4_000_000, 3_400_000));
        assert!(!software_rate_change(4_000_000, 3_500_000));
        assert!(software_rate_change(4_000_000, 5_000_000));
    }

    #[test]
    fn interleaves_i420_chroma_for_windows_nv12() {
        let mut nv12 = [0; 12];
        i420_to_nv12(&[1, 2, 3, 4, 5, 6, 7, 8], &[9, 10], &[11, 12], &mut nv12).unwrap();
        assert_eq!(nv12, [1, 2, 3, 4, 5, 6, 7, 8, 9, 11, 10, 12]);
        assert!(i420_to_nv12(&[0; 4], &[0; 2], &[0; 2], &mut [0; 8]).is_err());
    }

    /// The real encoder path (Media Foundation where the GPU offers it, else OpenH264) on a
    /// synthetic picture: no capture, window or network.
    #[cfg(target_os = "windows")]
    #[test]
    fn screen_encoder_produces_bounded_h264_keyframes_on_request() {
        let settings =
            Settings::new(SourceId::Display(1), (1920, 1080), quality(720, 30), false).unwrap();
        let mut encoder = ScreenEncoder::new(settings, settings.bit_rate()).unwrap();
        eprintln!(
            "Media Foundation hardware encoder: {}",
            encoder.hardware.is_some()
        );
        let mut data = vec![0u8; 1920 * 4 * 1080];
        for (index, pixel) in data.chunks_exact_mut(4).enumerate() {
            pixel.copy_from_slice(&[(index % 251) as u8, (index / 1920 % 255) as u8, 90, 255]);
        }
        let frame = RawFrame {
            width: 1920,
            height: 1080,
            stride: 1920 * 4,
            data,
        };
        let mut keyframes = 0;
        for index in 0..6 {
            let (encoded, keyframe) = encoder.encode(&frame, index == 0 || index == 4).unwrap();
            if encoded.is_empty() {
                continue;
            }
            assert!(encoded.len() <= MAX_ENCODED_BYTES);
            assert_eq!(keyframe, crate::video_codec::is_keyframe(&encoded));
            if keyframe {
                keyframes += 1;
                assert!(crate::video_codec::has_parameter_sets(&encoded));
                // The SPS rewrite DAVE relies on accepts what this encoder produces, and the
                // viewer's decoder reads it at the stream size.
                let normalized = crate::video_sps::normalize(&encoded).unwrap();
                let mut decoder = openh264::decoder::Decoder::new().unwrap();
                let picture = decoder.decode(&normalized).unwrap().unwrap();
                use openh264::formats::YUVSource;
                assert_eq!(picture.dimensions(), (1280, 720));
            }
        }
        assert!(keyframes >= 1, "a requested keyframe never arrived");
        // A large bitrate change is applied (hardware live, software by restarting).
        encoder.set_bitrate(1_000_000).unwrap();
        assert!(!encoder.encode(&frame, true).unwrap().0.is_empty() || encoder.hardware.is_some());
    }

    /// OpenH264 from a BGRA picture (the fallback on Windows, the only encoder on macOS):
    /// scaled into the stream's size, a keyframe on request, decodable by viewers.
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    #[test]
    fn software_encoder_scales_bgra_into_the_stream_size() {
        let settings =
            Settings::new(SourceId::Camera(1), (1920, 1080), quality(720, 30), false).unwrap();
        let mut software = encoder(settings, settings.bit_rate()).unwrap();
        let frame = RawFrame {
            width: 1920,
            height: 1080,
            stride: 1920 * 4,
            data: (0..1920 * 1080 * 4)
                .map(|index| (index % 251) as u8)
                .collect(),
        };
        let size = (settings.width as usize, settings.height as usize);
        let (encoded, keyframe) =
            encode_bgra(&mut software, &mut Vec::new(), &frame, size, true).unwrap();
        assert!(keyframe && !encoded.is_empty());
        let normalized = crate::video_sps::normalize(&encoded).unwrap();
        let mut decoder = openh264::decoder::Decoder::new().unwrap();
        let picture = decoder.decode(&normalized).unwrap().unwrap();
        use openh264::formats::YUVSource;
        assert_eq!(picture.dimensions(), (1280, 720));
    }

    /// Synthetic 1440p screen content: a scrolling page of glyph-like 1-px detail, a
    /// playing "video" tile and a moving window, so both intra and inter coding work hard.
    #[cfg(target_os = "windows")]
    fn draw_screen(data: &mut [u8], width: usize, height: usize, index: usize) {
        let hash = |mut value: u32| {
            value ^= value >> 16;
            value = value.wrapping_mul(0x7feb_352d);
            value ^= value >> 15;
            value = value.wrapping_mul(0x846c_a68b);
            value ^ (value >> 16)
        };
        let scroll = index * 3;
        let window = (200 + index * 9 % 900, 900 + index * 5 % 300);
        for (y, row) in data.chunks_exact_mut(width * 4).take(height).enumerate() {
            for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let mut bgr = [240u8, 240, 240];
                if (60..1700).contains(&x) && (60..1380).contains(&y) {
                    // Text: 8x16 cells, 7x12 glyphs, ~1/6 spaces, stable as it scrolls.
                    let doc = (y - 60 + scroll) as u32;
                    let (line, cell_y) = (doc / 16, doc % 16);
                    let (column, cell_x) = ((x - 60) as u32 / 8, (x - 60) as u32 % 8);
                    let glyph = hash(line * 4099 + column);
                    if cell_y < 12
                        && cell_x < 7
                        && glyph % 6 != 0
                        && hash(glyph ^ (cell_y * 8 + cell_x)) & 3 == 0
                    {
                        bgr = [30, 30, 30];
                    }
                } else if (1800..2440).contains(&x) && (120..480).contains(&y) {
                    // A video tile: smooth moving colour.
                    let t = index as u32 * 4;
                    bgr = [
                        ((x as u32 + t) % 256) as u8,
                        ((y as u32 * 2 + t) % 256) as u8,
                        (((x + y) as u32 + t * 2) % 256) as u8,
                    ];
                }
                if (window.0..window.0 + 600).contains(&x)
                    && (window.1..window.1 + 340).contains(&y)
                {
                    bgr = if y < window.1 + 30 {
                        [200, 120, 40]
                    } else {
                        [250, 250, 250]
                    };
                }
                *pixel = [bgr[0], bgr[1], bgr[2], 255];
            }
        }
    }

    /// Serein's (pre-change) scalar I420 downscale to 1920 wide, kept here as the baseline.
    #[cfg(target_os = "windows")]
    fn old_scale_i420(
        planes: &crate::video_rgba::Planes<'_>,
        (width, height): (usize, usize),
        out: &mut [u8],
    ) {
        let crate::video_rgba::Chroma::Planar {
            u,
            v,
            u_stride,
            v_stride,
        } = &planes.chroma
        else {
            panic!("OpenH264 pictures are I420");
        };
        let (source_width, source_height) = (planes.width, planes.height);
        let columns: Vec<usize> = (0..width)
            .map(|x| (x * source_width / width).min(source_width - 1))
            .collect();
        for (row, line) in out.chunks_exact_mut(width * 4).take(height).enumerate() {
            let sy = (row * source_height / height).min(source_height - 1);
            let sy2 = (sy + 1).min(source_height - 1);
            let (top, bottom) = (
                &planes.y[sy * planes.y_stride..],
                &planes.y[sy2 * planes.y_stride..],
            );
            let (u_row, v_row) = (&u[(sy / 2) * u_stride..], &v[(sy / 2) * v_stride..]);
            for (pixel, &sx) in line.chunks_exact_mut(4).zip(columns.iter()) {
                let sx2 = (sx + 1).min(source_width - 1);
                let luma = (u16::from(top[sx])
                    + u16::from(top[sx2])
                    + u16::from(bottom[sx])
                    + u16::from(bottom[sx2])
                    + 2)
                    / 4;
                let [r, g, b] = crate::video_rgba::rgb(luma as u8, u_row[sx / 2], v_row[sx / 2]);
                pixel.copy_from_slice(&[r, g, b, 255]);
            }
        }
    }

    /// Go Live 1440p60 benchmark (run by hand, in release):
    /// `cargo test -p voice --lib --release -- --ignored --nocapture go_live_1440p`
    /// Encodes synthetic screen content with the real share encoder, then decodes the
    /// stream with each decoder and converts it for display, reporting ms per frame.
    #[cfg(target_os = "windows")]
    #[test]
    #[ignore]
    fn go_live_1440p_encode_decode_benchmark() {
        use crate::video_rgba::{Planes, to_rgba};
        use std::time::{Duration, Instant};
        const FRAMES: usize = 120;
        let (width, height) = (2560usize, 1440usize);
        let settings =
            Settings::new(SourceId::Display(1), (2560, 1440), quality(1440, 60), false).unwrap();
        let mut frame = RawFrame {
            width: 2560,
            height: 1440,
            stride: width * 4,
            data: vec![0; width * height * 4],
        };
        // Sender side: capture-format conversion, preview, encoding.
        let mut encoder = ScreenEncoder::new(settings, settings.bit_rate()).unwrap();
        eprintln!(
            "encoder: {} at {} kbit/s, {}x{}@{}",
            encoder.engine().name(),
            settings.bit_rate() / 1000,
            settings.width,
            settings.height,
            settings.fps
        );
        let mut stream = Vec::new();
        let (mut encode_time, mut nv12_time, mut preview_time) =
            (Duration::ZERO, Duration::ZERO, Duration::ZERO);
        let mut nv12 = vec![0; width * height * 3 / 2];
        let (preview_width, preview_height) = preview_size(width, height, PREVIEW_WIDTH);
        let mut preview = vec![0; preview_width * preview_height * 4];
        for index in 0..FRAMES {
            draw_screen(&mut frame.data, width, height, index);
            let started = Instant::now();
            convert::bgra_to_yuv420(
                &frame,
                width,
                height,
                convert::Chroma::Interleaved,
                &mut nv12,
            )
            .unwrap();
            nv12_time += started.elapsed();
            let started = Instant::now();
            downscale_bgra(&frame, preview_width, preview_height, &mut preview).unwrap();
            preview_time += started.elapsed();
            let started = Instant::now();
            let (data, keyframe) = encoder.encode(&frame, index == 0).unwrap();
            encode_time += started.elapsed();
            if !data.is_empty() {
                stream.push((data, keyframe));
            }
        }
        let bytes: usize = stream.iter().map(|(data, _)| data.len()).sum();
        eprintln!(
            "sender: BGRA->NV12 {:.2} ms, 1280 preview {:.2} ms, encode (incl. NV12) {:.2} ms per frame; {} pictures, keyframe {} kB, average {:.1} Mbit/s at 60 fps",
            nv12_time.as_secs_f64() * 1000.0 / FRAMES as f64,
            preview_time.as_secs_f64() * 1000.0 / FRAMES as f64,
            encode_time.as_secs_f64() * 1000.0 / FRAMES as f64,
            stream.len(),
            stream[0].0.len() / 1000,
            bytes as f64 * 8.0 * 60.0 / stream.len() as f64 / 1e6
        );
        assert!(stream[0].1, "the first picture is a keyframe");

        type Deliver<'a> = dyn FnMut(&Planes<'_>) -> Result<(), &'static str> + 'a;
        type Decode<'a> = dyn FnMut(&[u8], bool, &mut Deliver<'_>) -> Result<(), &'static str> + 'a;
        /// Decode the whole stream; conversion runs inside the decoder's callback. Returns
        /// the last picture's full-size RGBA for a cross-decoder comparison.
        fn run(
            name: &str,
            stream: &[(Vec<u8>, bool)],
            old_conversion: bool,
            decode: &mut Decode<'_>,
        ) -> Vec<u8> {
            let mut columns = Vec::new();
            let mut out = Vec::new();
            let mut last = Vec::new();
            let mut totals = Vec::new();
            let mut conversions = Vec::new();
            for (index, (data, keyframe)) in stream.iter().enumerate() {
                let mut converting = Duration::ZERO;
                let started = Instant::now();
                decode(data, *keyframe, &mut |planes| {
                    let begun = Instant::now();
                    let size = if old_conversion {
                        (1920, 1080)
                    } else {
                        crate::video_receive::output_size(planes.width, planes.height)
                    };
                    out.resize(size.0 * size.1 * 4, 0);
                    if old_conversion {
                        old_scale_i420(planes, size, &mut out);
                    } else {
                        to_rgba(planes, size.0, size.1, &mut columns, &mut out)?;
                    }
                    converting += begun.elapsed();
                    if index + 1 == stream.len() {
                        last.resize(planes.width * planes.height * 4, 0);
                        to_rgba(planes, planes.width, planes.height, &mut columns, &mut last)?;
                    }
                    Ok(())
                })
                .unwrap();
                if index > 0 {
                    // The first (keyframe + setup) picture is reported apart.
                    totals.push(started.elapsed());
                    conversions.push(converting);
                } else {
                    eprintln!(
                        "  {name}: first picture {:.1} ms",
                        started.elapsed().as_secs_f64() * 1000.0
                    );
                }
            }
            let ms = |value: &Duration| value.as_secs_f64() * 1000.0;
            let mut sorted: Vec<f64> = totals.iter().map(ms).collect();
            sorted.sort_by(f64::total_cmp);
            let mean = sorted.iter().sum::<f64>() / sorted.len() as f64;
            let p95 = sorted[(sorted.len() * 95 / 100).min(sorted.len() - 1)];
            let convert = conversions.iter().map(ms).sum::<f64>() / conversions.len() as f64;
            eprintln!(
                "{name}: {mean:.2} ms per 1440p frame (p95 {p95:.2}) = decode {:.2} + convert {convert:.2}",
                mean - convert
            );
            last
        }
        fn openh264_decode(
            decoder: &mut openh264::decoder::Decoder,
            data: &[u8],
            deliver: &mut Deliver<'_>,
        ) -> Result<(), &'static str> {
            use openh264::formats::YUVSource;
            match decoder.decode(data).map_err(|_| "OpenH264 failed")? {
                Some(picture) => {
                    let (width, height) = picture.dimensions();
                    let (y_stride, u_stride, v_stride) = picture.strides();
                    deliver(&Planes {
                        width,
                        height,
                        y: picture.y(),
                        y_stride,
                        chroma: crate::video_rgba::Chroma::Planar {
                            u: picture.u(),
                            v: picture.v(),
                            u_stride,
                            v_stride,
                        },
                    })
                }
                None => Ok(()),
            }
        }

        let mut openh264 = openh264::decoder::Decoder::new().unwrap();
        let reference = run(
            "before: OpenH264 + scalar downscale to 1920x1080",
            &stream,
            true,
            &mut |data, _, deliver| openh264_decode(&mut openh264, data, deliver),
        );
        let mut openh264 = openh264::decoder::Decoder::new().unwrap();
        run(
            "fallback: OpenH264 + parallel 2560x1440 RGBA",
            &stream,
            false,
            &mut |data, _, deliver| openh264_decode(&mut openh264, data, deliver),
        );
        for hardware in [false, true] {
            let mut decoder = crate::video_decode_windows::Decoder::new(hardware).unwrap();
            let name = if hardware {
                "after: Media Foundation DXVA + parallel 2560x1440 RGBA"
            } else {
                "after: Media Foundation software + parallel 2560x1440 RGBA"
            };
            let last = run(name, &stream, false, &mut |data, keyframe, deliver| {
                decoder.decode(data, keyframe, deliver)
            });
            eprintln!(
                "  (DXVA set up: {}, pictures from the GPU: {}, staging read-back: {})",
                decoder.accelerated(),
                decoder.hardware_output(),
                decoder.staged()
            );
            // H.264 decoding is exact: every decoder must reproduce OpenH264's picture.
            let differing = last.iter().zip(&reference).filter(|(a, b)| a != b).count();
            eprintln!("  last picture differs from OpenH264's in {differing} bytes");
            assert_eq!(last.len(), reference.len());
            assert!(differing * 1000 < last.len(), "{differing} bytes differ");
        }
    }

    /// Enumeration only (no capture): names are bounded and IDs round-trip.
    #[cfg(target_os = "windows")]
    #[test]
    fn source_enumeration_lists_parseable_ids() {
        let listed = sources().unwrap();
        for source in &listed {
            assert!(source.name.len() <= 256);
            assert_eq!(SourceId::parse(&source.id.encode()), Some(source.id));
        }
        let displays = listed
            .iter()
            .take_while(|source| matches!(source.id, SourceId::Display(_)))
            .count();
        assert!(
            listed[displays..]
                .iter()
                .all(|source| matches!(source.id, SourceId::Window(_))),
            "monitors come first"
        );
    }

    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    #[test]
    fn camera_want_matches_stream_quality_heights() {
        assert_eq!(camera_want(quality(720, 30)), (1280, 720));
        assert_eq!(camera_want(quality(1080, 60)), (1920, 1080));
        assert_eq!(camera_want(quality(1440, 60)), (2560, 1440));
        assert_eq!(camera_want(quality(0, 30)), (MAX_SHARE_WIDTH, MAX_SHARE_HEIGHT));
    }
}
