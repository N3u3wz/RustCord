// Adapted from Serein (https://github.com/ViceVerse-cz/Serein) at commit 5835bac, files
// `crates/discord-voice/src/screen/linux.rs` and `crates/discord-voice/src/screen.rs`
// (`sources`).
// Copyright (c) 2026 Serein contributors. Licensed under MIT OR Apache-2.0; RustCord's
// modifications are under the same terms. See crates/voice/NOTICE.md.
//
// RustCord changes: runs as RustCord's share worker, so its preview (only while the
// application shows it), statistics and log replace Serein's status label and diagnostics;
// a native X11 session lists its monitors first and the whole desktop is sized from the root
// window; a failed audio capture ends only the shared audio, which is captured only while the
// share's settings ask for it; the portal pick is made before going live (`Pick`), kept by a
// thread of its own and shared by every capture of the share; a running share changes its
// source, quality or sound in place (`Change`), going back to what it showed when the new one
// can't start; freed picture buffers are handed back to the system when the share ends;
// cameras are captured by the same pipeline (`camera_linux.rs`).
//! Linux ownership: one portal session and one bounded media pipeline, no recorder.
use super::{
    AudioChunk, Change, EncodedFrame, MAX_ENCODED_BYTES, MAX_SHARE_HEIGHT, MAX_SHARE_WIDTH,
    NativeSource, Settings, Shared, SourceId, audio_linux, camera, encoder,
    gstreamer::{self as capture, Capture, Gpu, Mode},
    portal::{self, Portal},
};
use crate::video_receive::Publisher;
use ::gstreamer as gst;
use gst::prelude::*;
use std::{
    os::fd::AsRawFd,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// How long a portal stream's new size must hold before the capture is re-fitted to it.
const RESIZE_SETTLE: Duration = Duration::from_millis(500);
/// A capture or encoder that shows nothing for this long gives way to the next one.
const START_DEADLINE: Duration = Duration::from_secs(15);
/// The preview branch closes once the application stopped asking for pictures this long ago.
const PREVIEW_IDLE: Duration = Duration::from_secs(1);
/// How long a camera that can't be read yet is asked again: a preview that just closed, or
/// the last capture of it, can need a moment to let go.
const CAMERA_BUSY: Duration = Duration::from_secs(2);
const CAMERA_RETRY: Duration = Duration::from_millis(200);
const MOVED: &str = "That screen moved or was disconnected. Choose it again";

/// The portal is asked on every desktop; a native X11 session also lists its monitors, which
/// are captured without one (and come first: X11 portals rarely share screens).
pub(super) fn sources() -> Vec<NativeSource> {
    let mut sources = if x11_session() {
        x11_layout().map(x11_sources).unwrap_or_default()
    } else {
        Vec::new()
    };
    sources.push(NativeSource {
        id: SourceId::Portal,
        name: "Screen or window".into(),
    });
    sources
}

/// A screen or window the desktop's portal approved. A thread of its own keeps the session
/// (and notices the desktop ending it) until the last clone is dropped, so every capture of
/// one share, reconnections included, uses the one pick.
#[derive(Clone)]
pub(crate) struct Pick(Arc<Picked>);

struct Picked {
    portal: Arc<Portal>,
    /// Dropped with the last clone: the keeping thread then closes the session.
    _release: tokio::sync::oneshot::Sender<()>,
}

impl Pick {
    /// Open the desktop's picker and wait for the choice (blocking, up to the picker's
    /// timeout). `Ok(None)` when it was cancelled, in the dialog or through `cancel`.
    pub(crate) fn open(
        cursor: bool,
        cancel: Arc<AtomicBool>,
    ) -> Result<Option<Self>, &'static str> {
        const UNSTARTED: &str = "Couldn't open the desktop's screen picker";
        let (answer, answered) = std::sync::mpsc::sync_channel(1);
        let (release, released) = tokio::sync::oneshot::channel::<()>();
        std::thread::Builder::new()
            .name("rustcord-portal".into())
            .spawn(move || {
                // The session's D-Bus connection is driven by this runtime until it is closed.
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(_) => {
                        let _ = answer.send(Err(UNSTARTED));
                        return;
                    }
                };
                runtime.block_on(async move {
                    let (portal, mut closed) = match Portal::open(cursor, &cancel).await {
                        Ok(opened) => opened,
                        Err(error) => {
                            let _ = answer.send(Err(error));
                            return;
                        }
                    };
                    let portal = Arc::new(portal);
                    if answer.send(Ok(portal.clone())).is_ok() {
                        tokio::select! {
                            () = portal.watch(&mut closed) => {}
                            _ = released => {}
                        }
                    }
                    portal.close().await;
                });
            })
            .map_err(|_| UNSTARTED)?;
        match answered.recv() {
            Ok(Ok(portal)) => Ok(Some(Self(Arc::new(Picked {
                portal,
                _release: release,
            })))),
            Ok(Err(portal::CANCELLED)) => Ok(None),
            Ok(Err(error)) => Err(error),
            Err(_) => Err(UNSTARTED),
        }
    }

    fn portal(&self) -> &Portal {
        &self.0.portal
    }
}

impl std::fmt::Debug for Pick {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pick")
            .field("node_id", &self.portal().node_id)
            .finish()
    }
}

/// The same pick (not merely the same screen).
impl PartialEq for Pick {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for Pick {}

/// A portal source's size is known only after the pick: until then, the largest share.
pub(super) fn source_size(id: SourceId) -> Result<(u32, u32), &'static str> {
    match id {
        SourceId::Portal => Ok((MAX_SHARE_WIDTH, MAX_SHARE_HEIGHT)),
        SourceId::X11Desktop if x11_session() => x11_layout()
            .map(|layout| (layout.width, layout.height))
            .ok_or(MOVED),
        SourceId::Display(packed) if x11_session() => X11Region::unpack(packed)
            .filter(|region| x11_layout().is_some_and(|layout| layout.contains(*region)))
            .map(|region| (u32::from(region.width), u32::from(region.height)))
            .ok_or(MOVED),
        _ => Err("Choose what to share again"),
    }
}

pub(super) fn x11_session() -> bool {
    std::env::var_os("XDG_SESSION_TYPE").is_some_and(|value| value == "x11")
        && std::env::var_os("WAYLAND_DISPLAY").is_none()
        && std::env::var_os("DISPLAY").is_some_and(|value| !value.is_empty())
}

fn niri_desktop(desktop: &str) -> bool {
    desktop
        .split(':')
        .any(|name| name.eq_ignore_ascii_case("niri"))
}

/// Niri 26.04 leaves SPA header PTS at zero, which GstBaseSrc preserves (plus
/// its startup offset) even with do-timestamp=true. Both videorate branches then
/// discard subsequent pictures. Timestamp at arrival, before either branch.
/// Only buffer metadata is made writable; pixel memory remains shared.
fn timestamp_niri_frames(source: &gst::Element) -> Result<(), &'static str> {
    let weak = source.downgrade();
    source
        .static_pad("src")
        .ok_or("Screen capture source has no output")?
        .add_probe(gst::PadProbeType::BUFFER, move |_, info| {
            if let Some(time) = weak
                .upgrade()
                .and_then(|source| source.current_running_time())
                && let Some(gst::PadProbeData::Buffer(buffer)) = &mut info.data
            {
                let buffer = buffer.make_mut();
                buffer.set_pts(time);
                buffer.set_dts(time);
            }
            gst::PadProbeReturn::Ok
        });
    Ok(())
}

/// Pick the encoder family before the first portal stream is opened. A mode that cannot
/// negotiate the portal's DMA-BUF formats leaves that stream without pictures, so every
/// later mode on the same session is silent: the attempt order has to suit the GPU.
fn gpu() -> Gpu {
    let mut va = false;
    let mut nvidia = false;
    let Ok(entries) = std::fs::read_dir("/sys/class/drm") else {
        return Gpu::Other;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        // `card0` is a device; `card0-DP-1` is a connector.
        if !name.starts_with("card") || name.contains('-') {
            continue;
        }
        let Ok(vendor) = std::fs::read_to_string(entry.path().join("device/vendor")) else {
            continue;
        };
        match vendor.trim() {
            // Intel and AMD expose VA-API through the compositor's render device.
            "0x8086" | "0x1002" => va = true,
            "0x10de" => nvidia = true,
            _ => {}
        }
    }
    if va {
        Gpu::Va
    } else if nvidia {
        Gpu::Nvidia
    } else {
        Gpu::Other
    }
}

/// Desktops whose screen frames can't go to the encoder as GPU buffers, so the copy-based
/// mode goes first: xdg-desktop-portal-cosmic offers only DMA-BUF and stops a stream whose
/// first attempt cannot negotiate it, and KDE Plasma on NVIDIA fails to negotiate DMA-BUF into
/// GStreamer's OpenGL (PipeWire: "No space left on device" or "Invalid argument"), costing a
/// quarter of a second on every share before the copy took over anyway.
fn copy_first(gpu: Gpu, desktop: &str) -> bool {
    let is = |name: &str| desktop.split(':').any(|v| v.eq_ignore_ascii_case(name));
    is("COSMIC") || (gpu == Gpu::Nvidia && is("KDE"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct X11Region {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
}

impl X11Region {
    pub fn pack(self) -> u64 {
        (u64::from(self.x) << 48)
            | (u64::from(self.y) << 32)
            | (u64::from(self.width) << 16)
            | u64::from(self.height)
    }

    pub fn unpack(packed: u64) -> Option<Self> {
        let region = Self {
            x: (packed >> 48) as u16,
            y: (packed >> 32) as u16,
            width: (packed >> 16) as u16,
            height: packed as u16,
        };
        (region.width > 0 && region.height > 0).then_some(region)
    }
}

pub(super) struct X11Monitor {
    pub name: String,
    pub region: X11Region,
}

/// A native X11 session's monitors and the whole desktop's (root window's) size.
pub(super) struct X11Layout {
    pub monitors: Vec<X11Monitor>,
    pub width: u32,
    pub height: u32,
}
impl X11Layout {
    fn contains(&self, region: X11Region) -> bool {
        self.monitors.iter().any(|monitor| monitor.region == region)
    }
}

/// Output names are short ("DP-1"); a longer one is cut rather than trusted.
const MAX_OUTPUT_NAME: usize = 64;

#[allow(unsafe_code)] // Narrow Xlib/XRandR query on a private, short-lived display connection.
pub(super) fn x11_layout() -> Option<X11Layout> {
    use x11_dl::{xlib::Xlib, xrandr::Xrandr};
    let xlib = Xlib::open().ok()?;
    let mut monitors = Vec::new();
    // SAFETY: a private display connection, opened and closed here and used by this thread
    // only (winit has already made Xlib thread-safe: its own connection opens first, with
    // XInitThreads). Every pointer Xlib and XRandR return is checked for null before use; the
    // monitor array is read within the `count` XRandR reports, and it and each atom name are
    // freed with their matching functions before the connection closes.
    let (width, height) = unsafe {
        let display = (xlib.XOpenDisplay)(std::ptr::null());
        if display.is_null() {
            return None;
        }
        let screen = (xlib.XDefaultScreen)(display);
        let size = (
            u32::try_from((xlib.XDisplayWidth)(display, screen)).unwrap_or(0),
            u32::try_from((xlib.XDisplayHeight)(display, screen)).unwrap_or(0),
        );
        if let Ok(xrandr) = Xrandr::open() {
            let root = (xlib.XDefaultRootWindow)(display);
            let mut count = 0;
            let info = (xrandr.XRRGetMonitors)(display, root, 1, &mut count);
            if !info.is_null() {
                for monitor in std::slice::from_raw_parts(info, count.max(0) as usize) {
                    let (Ok(x), Ok(y), Ok(width), Ok(height)) = (
                        u16::try_from(monitor.x),
                        u16::try_from(monitor.y),
                        u16::try_from(monitor.width),
                        u16::try_from(monitor.height),
                    ) else {
                        continue;
                    };
                    if width == 0 || height == 0 {
                        continue;
                    }
                    let atom = (xlib.XGetAtomName)(display, monitor.name);
                    let name = if atom.is_null() {
                        String::new()
                    } else {
                        let name: String = std::ffi::CStr::from_ptr(atom)
                            .to_string_lossy()
                            .chars()
                            .take(MAX_OUTPUT_NAME)
                            .collect();
                        (xlib.XFree)(atom.cast());
                        name
                    };
                    monitors.push(X11Monitor {
                        name,
                        region: X11Region {
                            x,
                            y,
                            width,
                            height,
                        },
                    });
                }
                (xrandr.XRRFreeMonitors)(info);
            }
        }
        (xlib.XCloseDisplay)(display);
        size
    };
    order_monitors(&mut monitors);
    (width >= 2 && height >= 2).then_some(X11Layout {
        monitors,
        width,
        height,
    })
}

/// Left to right, top to bottom; mirrored outputs are one screen.
fn order_monitors(monitors: &mut Vec<X11Monitor>) {
    monitors.sort_by(|a, b| {
        let key = |m: &X11Monitor| (m.region.x, m.region.y, m.region.width, m.region.height);
        (key(a), &a.name).cmp(&(key(b), &b.name))
    });
    monitors.dedup_by_key(|monitor| monitor.region);
}

/// Each monitor under its output's name (as Windows lists monitors under theirs), then (with
/// more than one) all of them together. The application names the whole desktop in its own
/// language: its id is `x11-desktop`.
fn x11_sources(layout: X11Layout) -> Vec<NativeSource> {
    let mut sources: Vec<NativeSource> = layout
        .monitors
        .iter()
        .enumerate()
        .map(|(index, monitor)| NativeSource {
            id: SourceId::Display(monitor.region.pack()),
            name: if monitor.name.is_empty() {
                format!("Screen {}", index + 1)
            } else {
                monitor.name.clone()
            },
        })
        .collect();
    if sources.len() != 1 {
        sources.push(NativeSource {
            id: SourceId::X11Desktop,
            name: "Entire Screen".into(),
        });
    }
    sources
}

fn x11_source(cursor: bool, region: Option<X11Region>) -> Result<gst::Element, &'static str> {
    // winit initializes Xlib threading when opening the desktop's X11 connection,
    // before this source is started by the capture worker.
    let source = gst::ElementFactory::make("ximagesrc")
        .property("show-pointer", cursor)
        .property("use-damage", false)
        .build()
        .map_err(|_| "Sharing an X11 screen needs GStreamer's Good plugins (gst-plugins-good)")?;
    if let Some(region) = region {
        let (x, y) = (u32::from(region.x), u32::from(region.y));
        source.set_property("startx", x);
        source.set_property("starty", y);
        source.set_property("endx", x + u32::from(region.width) - 1);
        source.set_property("endy", y + u32::from(region.height) - 1);
    }
    Ok(source)
}

/// The portal's approved PipeWire node, through a fresh PipeWire connection.
fn pipewire_source(
    portal: &Portal,
    remote: &zbus::zvariant::OwnedFd,
) -> Result<gst::Element, &'static str> {
    let source = gst::ElementFactory::make("pipewiresrc")
        .build()
        .map_err(|_| "Screen sharing needs GStreamer's PipeWire plugin (gst-plugin-pipewire or gstreamer1.0-pipewire)")?;
    source.set_property("fd", remote.as_raw_fd());
    if let Some(serial) = portal
        .pipewire_serial
        .filter(|_| source.find_property("target-object").is_some())
    {
        source.set_property("target-object", serial.to_string());
    } else {
        source.set_property("path", portal.node_id.to_string());
    }
    source.set_property("do-timestamp", true);
    if std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|desktop| niri_desktop(&desktop)) {
        timestamp_niri_frames(&source)?;
    }
    // Damage-driven desktops still need a fresh IDR when a viewer joins an idle screen.
    source.set_property("keepalive-time", 1000i32);
    source.set_property("min-buffers", 2i32);
    source.set_property("max-buffers", 4i32);
    Ok(source)
}

/// What a share shows: the quality's bound and the source, and for a portal source the
/// desktop's pick. Made when the share starts and for every change.
struct Target {
    bound: Settings,
    /// A native X11 session's monitor; `None` (without a pick) is its whole desktop.
    region: Option<X11Region>,
    /// The desktop's pick; `None` for a native X11 source, captured without a portal.
    pick: Option<Pick>,
    /// A camera, captured instead of any screen.
    camera: Option<camera::Found>,
}

impl Target {
    fn new(bound: Settings, pick: Option<Pick>) -> Result<Self, &'static str> {
        if let SourceId::Camera(id) = bound.source {
            return Ok(Self {
                bound,
                region: None,
                pick: None,
                camera: Some(camera::find(id, (bound.width, bound.height))?),
            });
        }
        let x11 = x11_session();
        let region = match bound.source {
            SourceId::Display(packed) if x11 => X11Region::unpack(packed),
            _ => None,
        };
        if x11 && (bound.source == SourceId::X11Desktop || region.is_some()) {
            if region
                .is_some_and(|region| !x11_layout().is_some_and(|layout| layout.contains(region)))
            {
                return Err(MOVED);
            }
            return Ok(Self {
                bound,
                region,
                pick: None,
                camera: None,
            });
        }
        match pick {
            _ if bound.source != SourceId::Portal => Err("Choose what to share again"),
            Some(pick) if pick.portal().is_closed() => Err(portal::STOPPED),
            Some(pick) => Ok(Self {
                bound,
                region: None,
                pick: Some(pick),
                camera: None,
            }),
            None => Err("Choose what to share again"),
        }
    }

    fn portal(&self) -> Option<&Portal> {
        self.pick.as_ref().map(Pick::portal)
    }
}

/// What lasts for the whole share, whatever it shows: its clock, its preview and its sound.
enum ShareAudio {
    System(audio_linux::Worker),
    Device {
        device_id: Option<String>,
        _worker: super::device_audio::DeviceAudio,
    },
}

impl ShareAudio {
    fn result(&mut self) -> Option<Result<(), &'static str>> {
        match self {
            Self::System(worker) => worker.result(),
            Self::Device { .. } => None,
        }
    }
}

struct Session<'a> {
    shared: &'a Shared,
    send: &'a tokio::sync::mpsc::Sender<EncodedFrame>,
    /// RTP timestamps count from the start of the share, across changes of what it shows.
    origin: Instant,
    publisher: Publisher,
    /// The transport's queue for the share's sound; capturing it runs only while asked for.
    audio_send: Option<tokio::sync::mpsc::Sender<AudioChunk>>,
    audio: Option<ShareAudio>,
}

impl Session<'_> {
    /// Capture the stream's sound while `wanted`: microphone / virtual audio device for a
    /// Devices share, or other applications' sound for a screen/window share.
    fn set_audio(&mut self, wanted: bool, is_device: bool) {
        if !wanted {
            // Joins the capture thread, which then disconnects from the sound server / device.
            self.audio = None;
            return;
        }
        let Some(send) = self.audio_send.clone() else {
            return;
        };
        let shared = self.shared;
        if is_device {
            let device_id = super::chosen_input_device();
            if matches!(
                &self.audio,
                Some(ShareAudio::Device { device_id: current, .. }) if current == &device_id
            ) {
                return;
            }
            self.audio = None;
            match super::device_audio::DeviceAudio::start(
                device_id.clone(),
                send,
                shared.ready.clone(),
                shared.audio_epoch.clone(),
            ) {
                Ok(worker) => {
                    self.audio = Some(ShareAudio::Device {
                        device_id,
                        _worker: worker,
                    });
                }
                Err(error) => log::warn!("Go Live: device audio could not start ({error})"),
            }
            return;
        }
        if matches!(self.audio, Some(ShareAudio::System(_))) {
            return;
        }
        self.audio = None;
        match audio_linux::Worker::start(
            send,
            shared.stop.clone(),
            shared.ready.clone(),
            shared.audio_epoch.clone(),
        ) {
            Ok(worker) => self.audio = Some(ShareAudio::System(worker)),
            Err(error) => log::warn!("go live: sharing without audio: {error}"),
        }
    }
}

/// A change whose capture hasn't started yet, and what the share showed before it.
struct Trying {
    reply: std::sync::mpsc::SyncSender<Result<(), &'static str>>,
    previous: Target,
}

/// How capturing one target ended.
enum Outcome {
    /// The share stopped.
    Stopped,
    /// Something else, or another quality or sound, is to be shared.
    Change(Change),
    /// No encoder could start.
    Unavailable,
}

const NO_ENCODER: &str = "No screen encoder could start; check PipeWire, the screen-sharing portal and GStreamer's plugins";

/// Capture, scale and encode until the share stops, the desktop ends it, or no encoder works.
/// A change (another source, quality or sound) stops the running capture and starts the new
/// one; when that can't start, the share goes back to what it showed before.
pub(super) fn run(
    shared: &Shared,
    send: &tokio::sync::mpsc::Sender<EncodedFrame>,
    audio_send: Option<tokio::sync::mpsc::Sender<AudioChunk>>,
    changes: &std::sync::mpsc::Receiver<Change>,
) -> Result<(), &'static str> {
    let bound = shared.settings;
    gst::init().map_err(|_| "Screen sharing needs GStreamer, which couldn't start")?;
    // The desktop's choice, made before going live; or asked for now.
    let pick = match &shared.pick {
        None if bound.source == SourceId::Portal => {
            Some(Pick::open(bound.cursor, shared.stop.clone())?.ok_or(portal::CANCELLED)?)
        }
        pick => pick.clone(),
    };
    let mut target = Target::new(bound, pick)?;
    // This runtime belongs to the share's worker thread, never the render thread.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| "Couldn't start screen capture")?;
    let mut session = Session {
        shared,
        send,
        origin: Instant::now(),
        publisher: Publisher::new(shared.preview.clone()),
        audio_send,
        audio: None,
    };
    session.set_audio(target.bound.audio, target.camera.is_some());
    let mut trying: Option<Trying> = None;
    let result = runtime.block_on(async {
        loop {
            let ended = match capture_target(&mut session, &target, &mut trying, changes).await {
                Ok(Outcome::Stopped) => return Ok(()),
                Ok(Outcome::Change((settings, pick, reply))) => {
                    match Target::new(settings, pick) {
                        Ok(next) => {
                            log::info!(
                                "go live: changing to {}x{} at {} fps",
                                settings.width,
                                settings.height,
                                settings.fps
                            );
                            let previous = std::mem::replace(&mut target, next);
                            // Going back from a change that never started means going back to
                            // what showed before it.
                            let previous = trying
                                .take()
                                .map_or(previous, |superseded| superseded.previous);
                            trying = Some(Trying { reply, previous });
                            // The old capture's sound is left behind.
                            shared.audio_epoch.fetch_add(1, Ordering::AcqRel);
                            session.set_audio(target.bound.audio, target.camera.is_some());
                        }
                        // What runs carries on.
                        Err(error) => {
                            let _ = reply.send(Err(error));
                        }
                    }
                    continue;
                }
                Ok(Outcome::Unavailable) if target.camera.is_some() => camera::NO_ENCODER,
                Ok(Outcome::Unavailable) => NO_ENCODER,
                Err(error) => error,
            };
            // A change that couldn't start goes back to what was shared; anything else ends
            // the share.
            let Some(Trying { reply, previous }) = trying.take() else {
                return Err(ended);
            };
            log::warn!("go live: the change couldn't start: {ended}");
            let _ = reply.send(Err(ended));
            target = previous;
            shared.audio_epoch.fetch_add(1, Ordering::AcqRel);
            session.set_audio(target.bound.audio, target.camera.is_some());
        }
    });
    shared.ready.store(false, Ordering::Release);
    // Release the pick (the desktop's session ends with its last holder: the application's
    // source, or this capture if it asked the desktop itself) before waiting for a possibly
    // blocked sound server.
    drop(trying);
    drop(target);
    drop(session);
    drop(runtime);
    release_memory();
    result
}

/// Capture `target` until the share stops, a change arrives, the desktop ends the share or no
/// encoder works. A change being tried is answered once its capture has started.
async fn capture_target(
    session: &mut Session<'_>,
    target: &Target,
    trying: &mut Option<Trying>,
    changes: &std::sync::mpsc::Receiver<Change>,
) -> Result<Outcome, &'static str> {
    let (shared, send) = (session.shared, session.send);
    let Shared {
        stop,
        ready,
        keyframe,
        bitrate,
        preview,
        preview_wanted,
        ..
    } = shared;
    let bound = target.bound;
    let camera = target.camera.as_ref();
    // What the log calls this capture.
    let what = if camera.is_some() {
        "camera"
    } else {
        "go live"
    };
    let portal = target.portal();
    let direct = portal.is_none();
    // The quality chose a bound before the pick; size the picture to the picked stream,
    // never upscaling it. The portal's optional `size` is in compositor (logical)
    // coordinates and xdg-desktop-portal-hyprland omits it, so it is only a first guess:
    // the source's negotiated caps, in pixels, decide below.
    let mut source_size = portal.and_then(|portal| portal.size);
    let mut settings = source_size.map_or(bound, |(width, height)| bound.fitted_to(width, height));
    // Whether `source_size` came from the caps, so later changes are window resizes.
    let mut measured = false;
    let gpu = gpu();
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    let modes = Mode::order(gpu, camera.is_some() || copy_first(gpu, &desktop));
    let mut mode_index = 0;
    // When the camera first refused to be read.
    let mut refused: Option<Instant> = None;
    if let Some(camera) = camera {
        log::info!("camera: reading {}", camera.describe());
    }
    while let Some(&mode) = modes.get(mode_index) {
        mode_index += 1;
        if direct && mode.shares_gl_frames() {
            continue;
        }
        if camera.is_some()
            && (!mode.takes_cameras()
                || (mode != Mode::Software && !crate::settings::video_hardware_acceleration()))
        {
            continue;
        }
        if stop.load(Ordering::Acquire) || send.is_closed() {
            return Ok(Outcome::Stopped);
        }
        if let Ok(change) = changes.try_recv() {
            return Ok(Outcome::Change(change));
        }
        if portal.is_some_and(Portal::is_closed) {
            return Err(portal::STOPPED);
        }
        // Each pipeline gets a fresh PipeWire connection within the approved session.
        let mut remote = None;
        // Set once a camera has sent a picture; always, for a screen.
        let mut delivered = Arc::new(AtomicBool::new(true));
        let source = match (camera, portal) {
            (Some(camera), _) => {
                let source = camera.source(settings.fps)?;
                delivered = source.delivered;
                source.element
            }
            (None, Some(portal)) => {
                pipewire_source(portal, remote.insert(portal.open_remote(stop).await?))?
            }
            (None, None) => x11_source(settings.cursor, target.region)?,
        };
        let probe = source.clone();
        // Weak: the pipeline must never keep the frame queue open after capture ends.
        let capacity = send.downgrade();
        let stats = preview.stats.clone();
        keyframe.store(true, Ordering::Release);
        let mut active_bitrate = bitrate
            .load(Ordering::Acquire)
            .clamp(250_000, settings.bit_rate());
        let Ok(pipeline) = Capture::new(
            settings,
            mode,
            active_bitrate,
            source,
            stop.clone(),
            ready.clone(),
            keyframe.clone(),
            move || {
                // Dropped before the encoder while the transport is behind, so the
                // encoder never references a picture the viewer did not get.
                let room = capacity.upgrade().is_some_and(|send| send.capacity() > 0);
                if !room {
                    stats.dropped(1);
                }
                room
            },
        ) else {
            log::info!("{what}: {} is unavailable", mode.label());
            continue;
        };
        log::info!(
            "{what}: capturing {}x{} at {} fps with {}",
            settings.width,
            settings.height,
            settings.fps,
            mode.label()
        );
        // The change being tried has started: what was shared before it is let go.
        if let Some(Trying { reply, .. }) = trying.take() {
            let _ = reply.send(Ok(()));
        }
        preview
            .stats
            .set_size(settings.width as usize, settings.height as usize);
        let mut software = None;
        let mut waiting_keyframe = true;
        let mut first_frame = None;
        let mut first_preview = Some(Instant::now());
        let mut last_wanted = Instant::now();
        let mut preview_open = true;
        let mut resized: Option<((u32, u32), Instant)> = None;
        loop {
            if stop.load(Ordering::Acquire) || send.is_closed() {
                return Ok(Outcome::Stopped);
            }
            // The old capture ends before the new one starts.
            if let Ok(change) = changes.try_recv() {
                return Ok(Outcome::Change(change));
            }
            if portal.is_some_and(Portal::is_closed) {
                return Err(portal::STOPPED);
            }
            // The audio is an extra, not the share itself: if its capture ends, the
            // video goes on.
            if let Some(Some(ended)) = session.audio.as_mut().map(ShareAudio::result) {
                if let Err(error) = ended {
                    log::warn!("go live: shared audio stopped: {error}");
                }
                session.audio = None;
            }
            // Checked before failure: an encoder that rejected the provisional bound
            // (e.g. 2160p over a 2048-pixel hardware limit) is retried at the picked
            // stream's size instead of being skipped for the next mode. Modes that apply
            // crops fit the shown window, known once a buffer arrives; a failure during
            // negotiation never delivers one, so it falls back to the stream's caps.
            // One failure snapshot decides both the retry size and the exit below.
            let failed = pipeline.failed();
            let negotiated = if direct {
                None
            } else if mode.applies_crop() {
                pipeline
                    .visible_size()
                    .or_else(|| negotiated_size(&probe).filter(|_| failed))
            } else {
                negotiated_size(&probe)
            };
            if negotiated.is_some() && negotiated == source_size {
                measured = true;
            }
            if let Some(size) = negotiated.filter(|&size| Some(size) != source_size) {
                if resized.is_none_or(|(pending, _)| pending != size) {
                    resized = Some((size, Instant::now()));
                }
                // The first measurement, or one from a failed pipeline, applies at once;
                // a resized window must settle so a drag does not restart the encoder on
                // every step.
                if !measured
                    || failed
                    || resized.is_some_and(|(_, at)| at.elapsed() >= RESIZE_SETTLE)
                {
                    measured = true;
                    source_size = Some(size);
                    let fitted = bound.fitted_to(size.0, size.1);
                    if (fitted.width, fitted.height) != (settings.width, settings.height) {
                        // Reopen the same mode at the stream's size, with a fresh
                        // PipeWire remote and the approved portal.
                        settings = fitted;
                        mode_index -= 1;
                        break;
                    }
                }
            } else {
                resized = None;
            }
            if failed {
                // Another encoder won't bring back a camera that is busy or gone.
                if camera.is_some() && pipeline.source_failed() {
                    if delivered.load(Ordering::Acquire) {
                        return Err(camera::STOPPED);
                    }
                    if refused.get_or_insert_with(Instant::now).elapsed() > CAMERA_BUSY {
                        return Err(camera::OPEN_FAILED);
                    }
                    mode_index -= 1;
                    break;
                }
                log::warn!("{what}: {} failed", mode.label());
                break;
            }
            let wanted = bitrate
                .load(Ordering::Acquire)
                .clamp(250_000, settings.bit_rate());
            // Let startup/recovery reach its deadline: changing targets must not
            // repeatedly restart a failing encoder before the fallback can run.
            if wanted != active_bitrate && !waiting_keyframe {
                if mode != Mode::Software && pipeline.set_bitrate(wanted) {
                    active_bitrate = wanted;
                } else if super::software_rate_change(active_bitrate, wanted) {
                    // Restarts cost an IDR, so only large moves apply. Older plugins
                    // cannot change rate while playing: reopen the same mode with a
                    // fresh PipeWire remote, keeping the approved portal.
                    if mode != Mode::Software {
                        mode_index -= 1;
                        break;
                    }
                    software = None;
                    waiting_keyframe = true;
                    keyframe.store(true, Ordering::Release);
                    active_bitrate = wanted;
                }
            }
            // The preview branch runs while the application shows it, and until the
            // first picture proves this capture works.
            let now = Instant::now();
            if preview_wanted.load(Ordering::Acquire) {
                last_wanted = now;
            }
            let open = first_preview.is_some() || now.duration_since(last_wanted) < PREVIEW_IDLE;
            if open != preview_open {
                preview_open = open;
                pipeline.set_preview_open(open);
            }
            if let Some(sample) = pipeline.preview.try_pull_sample(gst::ClockTime::ZERO) {
                first_preview = None;
                if preview_wanted.swap(false, Ordering::AcqRel) {
                    let picture = capture::Preview::of(&sample, settings)?;
                    let mut filled = Ok(());
                    session
                        .publisher
                        .publish(picture.width, picture.height, |out| {
                            filled = picture.fill(out)
                        })?;
                    filled?;
                }
            }
            if first_preview.is_some_and(|start| start.elapsed() > START_DEADLINE) {
                if !delivered.load(Ordering::Acquire) {
                    return Err(camera::NO_PICTURE);
                }
                log::warn!("{what}: {} showed no picture", mode.label());
                break;
            }
            let mut withheld = false;
            if !ready.load(Ordering::Acquire) {
                // Nobody is watching yet, or the call is re-securing: nothing is sent,
                // and the first picture sent afterwards is a keyframe.
                software = None;
                waiting_keyframe = true;
                first_frame = None;
                keyframe.store(true, Ordering::Release);
                let _ = pipeline.frames.try_pull_sample(gst::ClockTime::ZERO);
            } else {
                let started = first_frame.get_or_insert_with(Instant::now);
                // While the transport is behind, leave the picture in the appsink rather
                // than pulling and discarding it. The sink then blocks upstream, so
                // pressure reaches the encoder instead of breaking its reference chain,
                // and this iteration still reaches the await below. Skipping the await
                // here would spin the worker and starve the portal on this runtime.
                let room = send.capacity() > 0;
                withheld = !room;
                if room && let Some(sample) = pipeline.frames.try_pull_sample(gst::ClockTime::ZERO)
                {
                    // (Before the encoding, which takes longer for one picture than another.)
                    let captured = Instant::now();
                    let (data, is_keyframe) = if mode == Mode::Software {
                        let encoder = match &mut software {
                            Some(encoder) => encoder,
                            None => software.insert(encoder(settings, active_bitrate)?),
                        };
                        let force = keyframe.swap(false, Ordering::AcqRel) || waiting_keyframe;
                        capture::encode_i420(&sample, settings, encoder, force)?
                    } else {
                        let buffer = sample
                            .buffer()
                            .ok_or("The screen encoder returned no picture")?;
                        if buffer.size() > MAX_ENCODED_BYTES {
                            return Err(
                                "Encoded screen frame exceeds the sharing limit; choose a lower quality",
                            );
                        }
                        let map = buffer
                            .map_readable()
                            .map_err(|_| "The screen encoder's picture couldn't be read")?;
                        crate::video::validate_source(&map)?;
                        (
                            map.to_vec(),
                            !buffer.flags().contains(gst::BufferFlags::DELTA_UNIT),
                        )
                    };
                    if !data.is_empty() && (!waiting_keyframe || is_keyframe) {
                        let frame = EncodedFrame {
                            data,
                            keyframe: is_keyframe,
                            timestamp: (captured.duration_since(session.origin).as_micros() * 90 / 1000) as u32,
                            captured: captured.into(),
                        };
                        if ready.load(Ordering::Acquire)
                            && !stop.load(Ordering::Acquire)
                            && send.try_send(frame).is_ok()
                        {
                            if preview.stats.engine() != mode.engine() {
                                log::info!("{what}: sending with {}", mode.label());
                                preview.stats.set_engine(mode.engine());
                            }
                            waiting_keyframe = false;
                            *started = Instant::now();
                        } else {
                            preview.stats.dropped(1);
                            waiting_keyframe = true;
                            keyframe.store(true, Ordering::Release);
                        }
                    }
                }
                // Only startup has a frame deadline: an unchanged desktop can stop
                // producing frames.
                if waiting_keyframe && started.elapsed() > START_DEADLINE {
                    log::warn!("{what}: {} sent no keyframe", mode.label());
                    break;
                }
            }
            if withheld {
                // Draining the transport does not notify the appsink. Wake on capacity,
                // retaining changed()'s 100 ms bound for cancellation and portal checks.
                tokio::select! {
                    _ = send.reserve() => {},
                    _ = pipeline.changed() => {},
                }
            } else {
                pipeline.changed().await;
            }
        }
        // Failed encoders advance through the bounded alternatives; size and rate
        // changes retry the current one. The old pipeline always goes first.
        drop(pipeline);
        drop(remote);
        if delivered.load(Ordering::Acquire) {
            refused = None;
        } else if refused.is_some() {
            tokio::time::sleep(CAMERA_RETRY).await;
        }
    }
    Ok(Outcome::Unavailable)
}

/// Hand the share's freed picture buffers back to the system. GStreamer allocates them with
/// glibc's malloc, which would otherwise keep tens of megabytes of them after the share.
#[allow(unsafe_code)] // One argument-free libc call.
fn release_memory() {
    #[cfg(target_env = "gnu")]
    // SAFETY: malloc_trim only returns free heap memory to the system; any thread may call it.
    unsafe {
        libc::malloc_trim(0);
    }
}

/// The pixel size a capture source negotiated, once its caps are set.
fn negotiated_size(source: &gst::Element) -> Option<(u32, u32)> {
    let caps = source.static_pad("src")?.current_caps()?;
    let structure = caps.structure(0)?;
    let width = u32::try_from(structure.get::<i32>("width").ok()?).ok()?;
    let height = u32::try_from(structure.get::<i32>("height").ok()?).ok()?;
    (width > 0 && height > 0).then_some((width, height))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn monitor(name: &str, x: u16, width: u16, height: u16) -> X11Monitor {
        X11Monitor {
            name: name.into(),
            region: X11Region {
                x,
                y: 0,
                width,
                height,
            },
        }
    }

    #[test]
    fn copy_based_encoding_goes_first_where_gpu_buffers_fail() {
        assert!(copy_first(Gpu::Va, "COSMIC"));
        assert!(copy_first(Gpu::Nvidia, "KDE"));
        assert!(copy_first(Gpu::Nvidia, "kde:plasma"));
        assert!(!copy_first(Gpu::Va, "KDE"));
        assert!(!copy_first(Gpu::Nvidia, "ubuntu:GNOME"));
        assert!(!copy_first(Gpu::Other, ""));
        assert_eq!(
            Mode::order(Gpu::Nvidia, copy_first(Gpu::Nvidia, "KDE"))[0],
            Mode::NvidiaCopy
        );
    }

    #[test]
    fn mirrored_monitors_are_listed_once() {
        let mut monitors = vec![
            monitor("DP-1", 0, 1920, 1080),
            monitor("DP-2", 0, 1280, 720),
            monitor("HDMI-1", 0, 1920, 1080),
        ];
        order_monitors(&mut monitors);
        let names: Vec<_> = monitors.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["DP-2", "DP-1"]);
    }

    #[test]
    fn x11_offers_each_monitor_then_all_of_them() {
        let layout = |monitors| X11Layout {
            monitors,
            width: 2560,
            height: 1024,
        };
        let sources = x11_sources(layout(vec![
            monitor("OUT-0", 0, 1280, 1024),
            monitor("", 1280, 1280, 1024),
        ]));
        let names: Vec<_> = sources.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["OUT-0", "Screen 2", "Entire Screen"]);
        assert_eq!(
            sources[1].id,
            SourceId::Display(monitor("", 1280, 1280, 1024).region.pack())
        );
        assert_eq!(sources[2].id, SourceId::X11Desktop);
        assert_eq!(
            x11_sources(layout(vec![monitor("OUT-0", 0, 1280, 1024)])).len(),
            1
        );
        assert_eq!(x11_sources(layout(Vec::new()))[0].id, SourceId::X11Desktop);
        for region in [
            monitor("", 0, 1280, 1024).region,
            monitor("", 1280, 1280, 1024).region,
        ] {
            assert_eq!(X11Region::unpack(region.pack()), Some(region));
            // A packed region is a valid, round-tripping source ID.
            let id = SourceId::Display(region.pack());
            assert_eq!(SourceId::parse(&id.encode()), Some(id));
        }
    }

    #[test]
    fn negotiated_size_reads_the_source_caps() {
        gst::init().unwrap();
        let pipeline = gst::parse::launch(
            "videotestsrc name=source num-buffers=2 ! video/x-raw,width=1366,height=768 ! fakesink",
        )
        .unwrap()
        .downcast::<gst::Pipeline>()
        .unwrap();
        let source = pipeline.by_name("source").unwrap();
        assert_eq!(negotiated_size(&source), None);
        pipeline.set_state(gst::State::Playing).unwrap();
        let bus = pipeline.bus().unwrap();
        let _ = bus.timed_pop_filtered(
            gst::ClockTime::from_seconds(5),
            &[gst::MessageType::Eos, gst::MessageType::Error],
        );
        assert_eq!(negotiated_size(&source), Some((1366, 768)));
        pipeline.set_state(gst::State::Null).unwrap();
    }

    /// Go Live on this desktop without Discord (run by hand in a desktop session, then pick
    /// a screen in the dialog; play some sound to check the shared audio):
    /// `cargo test -p voice --lib --release -- --ignored --nocapture linux_share`
    /// Shares at 1080p60 as if a viewer were watching, decodes what would be sent, and reports
    /// the encoder, size, rate and audio level.
    #[test]
    #[ignore]
    fn linux_share_sends_decodable_video_and_audio() {
        use crate::screen::{Settings, Worker, source_size};
        let id = sources().first().expect("a source").id;
        let quality = crate::StreamQuality {
            max_height: 1080,
            fps: 60,
        };
        let settings = Settings::new(id, source_size(id).unwrap(), quality, true).unwrap();
        let preview = crate::video_receive::Output::new(|| {});
        let (_worker, mut video) = Worker::start(
            settings,
            None,
            preview.clone(),
            Arc::new(AtomicBool::new(true)),
            Arc::default(),
        )
        .unwrap();
        // As when the stream is secure and someone watches.
        video.ready.store(true, Ordering::Release);
        let mut decoder = openh264::decoder::Decoder::new().unwrap();
        let (mut frames, mut keyframes, mut bytes, mut decoded, mut audio_chunks, mut peak) =
            (0, 0, 0, None, 0, 0f32);
        let mut first: Option<Instant> = None;
        let deadline = Instant::now() + Duration::from_secs(200);
        while first.is_none_or(|at| at.elapsed() < Duration::from_secs(5))
            && Instant::now() < deadline
        {
            while let Some(chunk) = video.audio.as_mut().and_then(|audio| audio.try_recv().ok()) {
                audio_chunks += 1;
                peak = chunk
                    .samples
                    .iter()
                    .fold(peak, |peak, sample| peak.max(sample.abs()));
            }
            match video.frames.try_recv() {
                Ok(frame) => {
                    first.get_or_insert_with(Instant::now);
                    frames += 1;
                    bytes += frame.data.len();
                    keyframes += usize::from(frame.keyframe);
                    let normalized = crate::video_sps::normalize(&frame.data).unwrap();
                    if let Some(picture) = decoder.decode(&normalized).unwrap() {
                        use openh264::formats::YUVSource;
                        decoded = Some(picture.dimensions());
                    }
                }
                Err(tokio::sync::mpsc::error::TryRecvError::Empty) => {
                    std::thread::sleep(Duration::from_millis(2))
                }
                Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                    panic!("the share ended: {:?}", video.failure.get())
                }
            }
        }
        let seconds = first.map_or(1.0, |at| at.elapsed().as_secs_f64());
        let stats = preview.stats.snapshot();
        eprintln!(
            "{}: {}x{} as {}, {:.1} fps, {:.1} Mbit/s, {keyframes} keyframes; decoded {decoded:?}; audio {audio_chunks} chunks, peak {peak:.3}; preview {:?}",
            stats.engine,
            stats.width,
            stats.height,
            stats.codec,
            frames as f64 / seconds,
            bytes as f64 * 8.0 / seconds / 1e6,
            preview.latest().map(|frame| (frame.width, frame.height)),
        );
        assert!(keyframes >= 1, "no keyframe was sent");
        assert_eq!(decoded, Some((stats.width as usize, stats.height as usize)));
    }
}
