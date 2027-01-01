// RustCord voice: a Discord voice client adapted from Serein
// (https://github.com/ViceVerse-cz/Serein, commit a0e72cc, `crates/discord-voice` and the
// call glue in `apps/desktop/src/voice.rs`, `screen.rs`, `watch.rs`).
// Copyright (c) 2026 Serein contributors. Licensed under MIT OR Apache-2.0; RustCord's
// modifications are under the same terms. See crates/voice/NOTICE.md.
//! Discord voice and Go Live for RustCord.
//!
//! The main gateway (opcode 4, `VOICE_STATE_UPDATE`, `VOICE_SERVER_UPDATE`, and for Go Live
//! opcodes 18/19/20 with `STREAM_CREATE`/`STREAM_SERVER_UPDATE`/`STREAM_DELETE`) stays with the
//! application; this crate owns the separate voice WebSockets (v8), UDP transport with
//! `aead_xchacha20_poly1305_rtpsize`, the DAVE end-to-end encryption groups (via `davey`),
//! Opus and the microphone/speakers (via `cpal`: the system defaults, or the devices,
//! volumes and noise suppression set with [`set_audio_settings`]), and for Go Live the
//! screen capture (Windows Graphics Capture), H.264 encoding (Media Foundation, OpenH264
//! fallback) and decoding (Media Foundation with DXVA hardware acceleration, OpenH264
//! fallback). Media Foundation runs on the crate's own threads, which initialize COM
//! themselves: the application needs no COM setup.
//!
//! ```no_run
//! # fn demo(rt: tokio::runtime::Handle) {
//! let call = voice::VoiceHandle::connect(
//!     voice::VoiceConfig {
//!         user_id: 1,
//!         session_id: "session_id from your VOICE_STATE_UPDATE".into(),
//!         token: "token from VOICE_SERVER_UPDATE".into(),
//!         endpoint: "c-ams05-1a2b3c4d.discord.media:443".into(),
//!         server_id: 2, // guild_id, or the channel id for DM calls
//!         channel_id: 3,
//!         stage: false,
//!         encrypted_before: false,
//!     },
//!     rt,
//!     |event| println!("{event:?}"),
//! );
//! call.set_self_mute(true);
//! call.disconnect();
//! # }
//! ```
mod activity;
mod agc;
mod audio;
// (macOS shares no device's sound.)
#[cfg_attr(not(any(target_os = "windows", target_os = "linux")), allow(dead_code))]
mod call_microphone;
mod ogg_opus;
mod ogg_writer;
mod past_effects;
mod capture;
mod congestion;
mod crypto;
mod echo;
mod health;
mod jitter;
mod mic;
mod mic_app;
mod mic_sound;
mod mixer;
mod limiter;
mod effects;
pub use effects::{VoiceEffects, set_voice_effects};
pub use limiter::{set_volume_limit, volume_limit};
mod presentation;
mod regions;
mod screen;
mod sent_clock;
mod settings;
mod stats;
mod stream;
mod stream_audio_receive;
mod stream_mix;
mod stream_playout;
mod stream_sync;
#[cfg(test)]
mod test_mls;
mod timer;
mod transport;
mod transport_feedback;
mod video;
mod video_codec;
#[cfg(target_os = "windows")]
mod video_decode_windows;
mod video_feedback;
mod video_playout;
mod video_receive;
mod video_rgba;
mod video_send;
mod video_sps;
mod voice_message;
// Exercise the exact vendored HPKE SHAKE adapter (see vendor/hpke-rs/SEREIN-PATCH.md).
#[cfg(test)]
#[path = "../vendor/hpke-rs/src/serein_sha3.rs"]
#[rustfmt::skip]
mod hpke_sha3;

use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use tokio::sync::{oneshot, watch};
use transport::{Controls, Credentials, Status};
use zeroize::Zeroizing;

pub use audio::{call_input_level_db, call_microphone_problem, test_stream_output, MicrophoneProblem};
pub use mic_app::AppAudio;
pub use ogg_opus::{OPUS_RATE, OggOpus};
pub use regions::{RegionLatency, RegionServers, rank_regions};
/// What started RustCord, so that a shared window of it never brings the call: noted at the
/// start, and handed on to a RustCord that takes over from this one.
#[cfg(target_os = "windows")]
pub use screen::{note_what_started_this, runs_above, tell_successor};
pub use voice_message::{Recorder as VoiceMessageRecorder, Recording as VoiceMessage, Source as VoiceMessageSource, Status as VoiceMessageStatus};
pub(crate) use presentation::{PlaybackFrame, Presentation};
pub use settings::{
    AudioDevice, AudioDevices, AudioSettings, MicTest, MicTestProblem, audio_devices, audio_settings,
    set_audio_settings, set_fullscreen_fix, set_held_mute, set_macos_cameras, set_push_to_talk,
    set_takes_nv12, set_video_hardware_acceleration, video_hardware_acceleration,
};

/// The browser user agent voice sockets open with (the app's, set once at
/// startup), so they open the way the web client's do: with it and
/// discord.com as their origin.
pub fn set_user_agent(user_agent: String) {
    let _ = transport::USER_AGENT.set(user_agent);
}

/// The certificate authorities this PC trusts besides the public ones, for the
/// voice sockets (set once at startup, like the user agent).
pub fn trust(certificates: &'static [rustls::pki_types::CertificateDer<'static>]) {
    let _ = transport::TRUSTED.set(certificates);
}

/// Microphone level (dBFS) above which audio is sent and you show as speaking.
pub const SPEAKING_THRESHOLD_DB: f32 = audio::SEND_THRESHOLD_DB as f32;

/// One 20 ms mono 48 kHz PCM frame.
pub(crate) type Frame = [f32; 960];

/// One 20 ms stereo 48 kHz PCM frame for the speakers: each sample's left and right.
pub(crate) type Stereo = [[f32; 2]; 960];
/// A mono frame on both sides.
pub(crate) fn both(frame: &Frame) -> Stereo {
    frame.map(|sample| [sample; 2])
}

/// Voice credentials for one call, collected from the main gateway.
#[derive(Clone)]
pub struct VoiceConfig {
    /// Your own user ID.
    pub user_id: u64,
    /// `session_id` of the main gateway's `VOICE_STATE_UPDATE` for your account.
    pub session_id: String,
    /// `token` of `VOICE_SERVER_UPDATE`.
    pub token: String,
    /// `endpoint` of `VOICE_SERVER_UPDATE` (`host:port`; a scheme or missing port is fine).
    pub endpoint: String,
    /// The guild ID, or the channel ID for DM/group DM calls.
    pub server_id: u64,
    /// The voice channel ID (also the DAVE group ID).
    pub channel_id: u64,
    /// The channel is a Stage: Discord may run it without end-to-end encryption, which is
    /// refused everywhere else.
    pub stage: bool,
    /// This call was end-to-end encrypted on an earlier connection: one without is then
    /// refused, on a Stage too.
    pub encrypted_before: bool,
}
impl fmt::Debug for VoiceConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VoiceConfig")
            .field("user_id", &self.user_id)
            .field("session_id", &"[REDACTED]")
            .field("token", &"[REDACTED]")
            .field("endpoint", &self.endpoint)
            .field("server_id", &self.server_id)
            .field("channel_id", &self.channel_id)
            .field("stage", &self.stage)
            .finish()
    }
}

/// Events of one call, delivered from background threads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VoiceEvent {
    /// Joined; audio flows. Sent once per connection. When you are alone in the channel
    /// this comes as soon as the empty group is set up; audio starts flowing when somebody
    /// joins. `encrypted`: end-to-end (DAVE); only a Stage can lack it.
    Connected { encrypted: bool },
    /// Someone (including you) started or stopped producing audible sound.
    Speaking { user_id: u64, speaking: bool },
    /// A user connected to the voice server (opcode 11), including those already present
    /// when you join. Never your own ID.
    UserJoined(u64),
    /// A previously announced user disconnected (opcode 13).
    UserLeft(u64),
    /// Voice gateway heartbeat round trip in milliseconds.
    Ping(u32),
    /// Receiver feedback for sent audio. Loss is a fraction in units of 1/256.
    Quality { jitter_ms: u32, loss: u8 },
    /// Where connecting stands, for the log and the status line: "connecting" (opening the
    /// voice WebSocket), "discovering" (UDP address discovery), "securing" (transport key
    /// received, DAVE group negotiation), "waiting for a peer" (secured, alone in the
    /// channel). Each is sent when that phase begins.
    Progress(&'static str),
    /// The speakers don't open or don't play (the log says why): the call has no sound yet. It
    /// goes on, and they are tried again until they do. Sent at most once per connection.
    NoSound,
    /// The call ended. `None` after `disconnect()`/drop; otherwise why it failed. Always the
    /// last event. Speaking users get `Speaking { speaking: false }` before it.
    Disconnected { reason: Option<String> },
}

type Callback = Arc<dyn Fn(VoiceEvent) + Send + Sync>;

/// Serializes one handle's events and guarantees that the final batch (ending with
/// `Disconnected`) is the last thing the application sees, even if a media thread is
/// still winding down.
struct Events<E> {
    closed: Mutex<bool>,
    callback: Box<dyn Fn(E) + Send + Sync>,
}
impl<E> Events<E> {
    fn new(callback: impl Fn(E) + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self {
            closed: Mutex::new(false),
            callback: Box::new(callback),
        })
    }
    fn lock(&self) -> std::sync::MutexGuard<'_, bool> {
        self.closed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    fn emit(&self, event: E) {
        let closed = self.lock();
        if !*closed {
            (self.callback)(event);
        }
    }
    /// Deliver the final events; later `emit`s are dropped.
    fn finish(&self, events: impl IntoIterator<Item = E>) {
        let mut closed = self.lock();
        if !*closed {
            *closed = true;
            for event in events {
                (self.callback)(event);
            }
        }
    }
}

/// A running voice connection. Dropping it disconnects.
pub struct VoiceHandle {
    shared: Arc<Shared>,
}

struct Shared {
    /// Dropping the sender stops the media loop.
    controls: Mutex<Option<watch::Sender<Controls>>>,
    audio: Mutex<Option<audio::Audio>>,
    /// The first fatal local failure (audio devices), reported as the disconnect reason.
    failure: OnceLock<&'static str>,
    /// This call's ephemeral DAVE signing identity; its Go Live streams reuse it.
    identity: Arc<crypto::Identity>,
    /// Watched streams' audio, mixed into the call's speakers.
    streams: Arc<stream_mix::StreamMix>,
    /// Camera on (a source) / off (`None`) requests for the media loop.
    camera: Mutex<mpsc::Sender<Option<screen::Video>>>,
    /// Other people's cameras.
    feeds: Arc<CameraFeeds>,
}
impl Shared {
    fn lock_controls(&self) -> std::sync::MutexGuard<'_, Option<watch::Sender<Controls>>> {
        self.controls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    fn lock_audio(&self) -> std::sync::MutexGuard<'_, Option<audio::Audio>> {
        self.audio
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    /// Apply a control change to the media loop and the device gates together.
    fn update(&self, change: impl FnOnce(&mut Controls)) {
        let controls = self.lock_controls();
        let Some(sender) = controls.as_ref() else {
            return;
        };
        sender.send_modify(change);
        let current = *sender.borrow();
        if let Some(audio) = self.lock_audio().as_ref() {
            audio.set_controls(current.muted, current.deafened);
        }
    }
    fn set_media_ready(&self, ready: bool) {
        if let Some(audio) = self.lock_audio().as_ref() {
            audio.set_ready(ready);
        }
    }
    /// Queue live application audio (mono 48 kHz) for the outgoing voice; dropped while the
    /// call isn't capturing.
    fn push_mic_samples(&self, samples: &[f32]) -> usize {
        self.lock_audio().as_ref().map_or(0, |audio| audio.push_mic_samples(samples))
    }
    /// Stop the media loop and close the devices. Idempotent.
    fn stop(&self) {
        drop(self.lock_controls().take());
        drop(self.lock_audio().take());
    }
    fn running(&self) -> bool {
        self.lock_controls().is_some()
    }
}

impl VoiceHandle {
    /// Connect to the voice server and start audio. Everything runs on background threads
    /// (a dedicated media thread plus a supervising task on `rt`); this returns at once.
    /// Failures, including an invalid endpoint, arrive as `VoiceEvent::Disconnected`.
    pub fn connect(
        cfg: VoiceConfig,
        rt: tokio::runtime::Handle,
        on_event: impl Fn(VoiceEvent) + Send + Sync + 'static,
    ) -> VoiceHandle {
        let url = transport::endpoint(&cfg.endpoint);
        Self::start(cfg, url, &rt, Arc::new(on_event), Arc::default())
    }

    /// `connect` in place of this call, which is disconnected first: Discord moved the
    /// call to another voice server (a failover, or a new region for the channel).
    /// Streams watched through this call keep running, so their audio plays through the
    /// new call.
    pub fn reconnect(
        &self,
        cfg: VoiceConfig,
        rt: tokio::runtime::Handle,
        on_event: impl Fn(VoiceEvent) + Send + Sync + 'static,
    ) -> VoiceHandle {
        self.disconnect();
        let url = transport::endpoint(&cfg.endpoint);
        Self::start(cfg, url, &rt, Arc::new(on_event), self.shared.streams.clone())
    }

    /// Stop sending (the media loop sends trailing silence and `speaking: 0`).
    pub fn set_self_mute(&self, mute: bool) {
        self.shared.update(|controls| controls.muted = mute);
    }

    /// Play a soundboard sound into your outgoing voice (RustCord's MicSoundboard plugin):
    /// `sound` is mono 48 kHz samples ([`OPUS_RATE`]) with its volume applied. It is mixed
    /// in after echo cancellation, noise suppression and the microphone volume, sent as
    /// speech whatever the input sensitivity or Push to Talk say (the microphone itself
    /// only where they let it through), and goes out through the call's normal encrypted
    /// path. Nothing is sent while you are muted or deafened, and a
    /// sound cut off by muting is not resumed. False when the call has no audio or too many
    /// sounds wait.
    pub fn play_mic_sound(&self, sound: Arc<[f32]>) -> bool {
        self.shared
            .lock_audio()
            .as_ref()
            .is_some_and(|audio| audio.play_mic_sound(sound))
    }

    /// Capture another application's live playback (named as [`stream_audio_apps`] lists it)
    /// and mix it into your outgoing voice (RustCord's MicSoundboard plugin), mixed with the
    /// microphone and soundboard sounds at `volume` (`0.0..=2.0`, 1.0 unchanged). The sound
    /// goes out after the send gate like a mic sound, and nothing is sent while you are muted
    /// or deafened. Linux only; elsewhere, or when the sound server can't be reached, returns
    /// a short user-facing error. Dropping the returned handle stops the capture.
    pub fn start_app_audio(&self, app: &str, volume: f32) -> Result<AppAudio, String> {
        mic_app::start(self.shared.clone(), app, volume)
    }

    /// Stop playback; while deafened nothing is sent either. Undeafening restores the
    /// previous mute state.
    pub fn set_self_deaf(&self, deaf: bool) {
        self.shared.update(|controls| controls.deafened = deaf);
    }

    /// Per-user playback volume, `0.0..=5.0` (1.0 is unchanged); `None` follows
    /// [`Self::set_default_volume`]. Non-finite values are ignored.
    pub fn set_user_volume(&self, user_id: u64, volume: Option<f32>) {
        if user_id == 0 || volume.is_some_and(|v| !v.is_finite()) {
            return;
        }
        let percent = volume.map(|volume| volume_percent(volume, 5.0));
        self.shared
            .update(|controls| set_volume(&mut controls.user_volumes, user_id, percent));
    }

    /// The playback volume, `0.0..=2.0`, of everyone without one of their own.
    pub fn set_default_volume(&self, volume: f32) {
        if volume.is_finite() {
            self.shared.update(|controls| controls.default_volume = volume_percent(volume, 2.0));
        }
    }

    /// Outgoing voice bitrate in bit/s: the voice channel's `bitrate`, which Discord clients
    /// encode at (capped by the server's boost level). Clamped to 8 000..=384 000.
    pub fn set_bitrate(&self, bitrate: u32) {
        let bitrate = i32::try_from(bitrate).unwrap_or(i32::MAX);
        let bitrate = bitrate.clamp(*transport::OPUS_BITRATES.start(), *transport::OPUS_BITRATES.end());
        self.shared.update(|controls| controls.bitrate = bitrate);
    }

    /// Leave the voice connection and close the audio devices. Idempotent; also on drop.
    /// `Disconnected { reason: None }` follows unless the call had already failed.
    /// The main-gateway leave (opcode 4 with `channel_id: null`) is the caller's job.
    /// Streams started from this call keep running until they are stopped themselves.
    pub fn disconnect(&self) {
        self.shared.stop();
    }

    fn start(
        cfg: VoiceConfig,
        url: Result<String, &'static str>,
        rt: &tokio::runtime::Handle,
        on_event: Callback,
        streams: Arc<stream_mix::StreamMix>,
    ) -> VoiceHandle {
        // Sixteen frames (320 ms) each way: a media thread that wakes late (a game using
        // every core) catches up from these queues instead of losing speech.
        let (capture_send, capture) = mpsc::sync_channel(audio::QUEUE);
        let (playback, playback_receive) = mpsc::sync_channel(audio::QUEUE);
        let (controls, control_receive) = watch::channel(Controls::default());
        let (camera_send, camera_receive) = mpsc::channel();
        let events = Events::new(move |event| on_event(event));
        let sound_events = events.clone();
        let audio = audio::Audio::start(capture_send, playback_receive, move |_| {
            sound_events.emit(VoiceEvent::NoSound);
        });
        let failure = OnceLock::new();
        let audio = audio.map_err(|error| failure.set(error)).ok();
        let shared = Arc::new(Shared {
            controls: Mutex::new(audio.is_some().then_some(controls)),
            audio: Mutex::new(audio),
            failure,
            identity: crypto::Identity::generate(),
            streams,
            camera: Mutex::new(camera_send),
            feeds: Arc::default(),
        });
        let credentials = Credentials {
            user: cfg.user_id,
            server: cfg.server_id,
            channel: cfg.channel_id,
            stage: cfg.stage,
            encrypted_before: cfg.encrypted_before,
            session: Zeroizing::new(cfg.session_id),
            token: Zeroizing::new(cfg.token),
        };
        let speaking: Arc<Mutex<Vec<u64>>> = Arc::default();
        let media_shared = shared.clone();
        let media_events = events.clone();
        let media_speaking = speaking.clone();
        let supervisor = shared.clone();
        let identity = shared.identity.clone();
        let streams = shared.streams.clone();
        let feeds = shared.feeds.clone();
        rt.spawn(async move {
            let result = match url {
                Ok(url) if media_shared.failure.get().is_none() => {
                    timer::isolated("rustcord-voice", move || async move {
                        let connected = std::cell::Cell::new(false);
                        // Stop promptly even while connecting or resuming.
                        let mut stop = control_receive.clone();
                        let call = transport::run(
                            credentials,
                            url,
                            capture,
                            playback,
                            control_receive,
                            move |status| {
                                forward(
                                    status,
                                    &media_shared,
                                    &media_events,
                                    &media_speaking,
                                    &connected,
                                )
                            },
                            identity,
                            streams,
                            camera_receive,
                            feeds,
                            false,
                        );
                        tokio::select! {
                            result = call => result,
                            () = transport::stopped(&mut stop) => Ok(()),
                        }
                    })
                    .await
                }
                Ok(_) => Ok(()),
                Err(error) => Err(error),
            };
            supervisor.stop();
            let reason = supervisor.failure.get().copied().or(result.err());
            let still_speaking = std::mem::take(
                &mut *speaking
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
            );
            events.finish(
                still_speaking
                    .into_iter()
                    .map(|user_id| VoiceEvent::Speaking {
                        user_id,
                        speaking: false,
                    })
                    .chain([VoiceEvent::Disconnected {
                        reason: reason.map(String::from),
                    }]),
            );
        });
        VoiceHandle { shared }
    }
}
impl Drop for VoiceHandle {
    fn drop(&mut self) {
        self.disconnect();
    }
}

/// Map media-loop progress to device readiness and application events.
fn forward(
    status: Status,
    shared: &Shared,
    events: &Events<VoiceEvent>,
    speaking: &Mutex<Vec<u64>>,
    connected: &std::cell::Cell<bool>,
) {
    match status {
        // Devices open (and capture may leave) only once the call is secured, as in Serein:
        // by DAVE, or in a Stage without it by the transport encryption.
        Status::Ready { .. } | Status::WaitingForPeer => {
            shared.set_media_ready(true);
            if status == Status::WaitingForPeer {
                events.emit(VoiceEvent::Progress("waiting for a peer"));
            }
            if !connected.replace(true) {
                events.emit(VoiceEvent::Connected { encrypted: status != (Status::Ready { encrypted: false }) });
            }
        }
        Status::Connecting | Status::Discovering | Status::Securing => {
            shared.set_media_ready(false);
            events.emit(VoiceEvent::Progress(match status {
                Status::Connecting => "connecting",
                Status::Discovering => "discovering",
                _ => "securing",
            }));
        }
        Status::Speaking { user, speaking: on } => {
            let mut users = speaking
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            users.retain(|known| *known != user);
            if on {
                users.push(user);
            }
            drop(users);
            events.emit(VoiceEvent::Speaking {
                user_id: user,
                speaking: on,
            });
        }
        Status::UserJoined(user) => events.emit(VoiceEvent::UserJoined(user)),
        Status::UserLeft(user) => events.emit(VoiceEvent::UserLeft(user)),
        Status::Ping(ms) => events.emit(VoiceEvent::Ping(ms)),
        Status::Quality { jitter_ms, loss } => events.emit(VoiceEvent::Quality { jitter_ms, loss }),
        Status::RemoteAudio => {}
    }
}

/// A playback volume as a percentage, at most `limit` times the original.
fn volume_percent(volume: f32, limit: f32) -> u16 {
    (volume.clamp(0.0, limit) * 100.0).round() as u16
}

/// Store a playback percentage; `None` gives the user's slot back (they play at the
/// default). At most 64 users are tracked.
fn set_volume(volumes: &mut [(u64, u16); 64], user: u64, percent: Option<u16>) {
    if let Some(slot) = volumes.iter_mut().find(|(id, _)| *id == user) {
        *slot = percent.map_or((0, 100), |percent| (user, percent));
    } else if let Some(percent) = percent
        && let Some(slot) = volumes.iter_mut().find(|(id, _)| *id == 0)
    {
        *slot = (user, percent);
    }
}

// ---- Camera --------------------------------------------------------------------------

/// A connected webcam.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CameraDevice {
    /// Opaque: `camera:<id>`, stable across restarts.
    pub id: String,
    pub name: String,
}

/// Connected cameras (blocking, tens of milliseconds; call it off the UI thread).
/// Windows and Linux, and macOS once [`set_macos_cameras`] turns them on; elsewhere the
/// list is empty.
pub fn cameras() -> Vec<CameraDevice> {
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    {
        if !settings::cameras_enabled() {
            return Vec::new();
        }
        screen::camera::devices()
            .unwrap_or_else(|error| {
                log::warn!("voice camera: couldn't list the cameras: {error}");
                Vec::new()
            })
            .into_iter()
            .map(|device| CameraDevice { id: screen::SourceId::Camera(device.id).encode(), name: device.name })
            .collect()
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    Vec::new()
}

/// Other people's cameras in one call: the newest picture of each (H.264 decoded with
/// Media Foundation, DXVA where available, else OpenH264; at most 2560 wide).
#[derive(Default)]
pub struct CameraFeeds {
    sinks: Mutex<std::collections::HashMap<u64, video_receive::VideoSink>>,
    wake: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    /// Cameras hidden on this screen ("Disable Video"): not decoded at all.
    hidden: Mutex<std::collections::HashSet<u64>>,
}
impl CameraFeeds {
    /// Whose cameras are hidden on this screen: their pictures are no longer
    /// decrypted or decoded, and the server is asked to stop sending them
    /// (op 15 at quality 0, as Discord web does). Shown again, a fresh
    /// keyframe is asked for.
    pub fn set_hidden(&self, users: impl IntoIterator<Item = u64>) {
        *self.hidden.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = users.into_iter().collect();
    }
    pub(crate) fn is_hidden(&self, user: u64) -> bool {
        self.hidden.lock().unwrap_or_else(std::sync::PoisonError::into_inner).contains(&user)
    }
    pub(crate) fn hidden_users(&self) -> Vec<u64> {
        self.hidden.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter().copied().collect()
    }
    /// Called (from any thread) whenever a new picture is ready. Set it right after
    /// connecting: cameras that appeared earlier don't use it.
    pub fn set_wake(&self, wake: impl Fn() + Send + Sync + 'static) {
        *self.wake.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Arc::new(wake));
    }
    /// The newest picture of `user`'s camera (cheap: a shared picture); `None` while
    /// their camera is off or nothing has been decoded yet.
    pub fn latest(&self, user: u64) -> Option<VideoFrame> {
        let sink = self.sinks.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(&user).cloned()?;
        sink.latest()
    }
    /// Who has a camera on right now.
    pub fn users(&self) -> Vec<u64> {
        self.sinks.lock().unwrap_or_else(std::sync::PoisonError::into_inner).keys().copied().collect()
    }
    pub(crate) fn add(&self, user: u64) -> video_receive::VideoSink {
        let wake = self.wake.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
        let sink = video_receive::Output::new(move || {
            if let Some(wake) = &wake {
                wake();
            }
        });
        self.sinks.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(user, sink.clone());
        sink
    }
    pub(crate) fn remove(&self, user: u64) {
        self.sinks.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&user);
    }
}

impl VoiceHandle {
    /// Other people's cameras in this call.
    pub fn camera_feeds(&self) -> Arc<CameraFeeds> {
        self.shared.feeds.clone()
    }
}

/// An open camera: capturing, with a local preview. Dropping it closes the camera.
/// On its own it only previews (the settings' camera test); [`VoiceHandle::set_camera`]
/// sends it to the call.
pub struct Camera {
    /// Capture and encoding; dropping it stops them.
    _worker: screen::Worker,
    preview: video_receive::VideoSink,
    preview_wanted: Arc<AtomicBool>,
    /// Why capture ended by itself.
    failure: Arc<OnceLock<&'static str>>,
    /// The call's side, until a call takes it.
    video: Mutex<Option<screen::Video>>,
}
impl Camera {
    /// Open `device` (an id from [`cameras`]) at up to 720p, 30 pictures a second.
    /// Blocking (opening a camera takes up to a second): call it off the UI thread.
    /// `wake` is called (from any thread) when a new preview picture is ready.
    pub fn open(device: &str, wake: impl Fn() + Send + Sync + 'static) -> Result<Camera, String> {
        #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
        {
            if !settings::cameras_enabled() {
                return Err("Cameras on macOS are experimental and turned off".into());
            }
            let source = screen::SourceId::parse(device).ok_or("Unknown camera")?;
            let screen::SourceId::Camera(id) = source else { return Err("Unknown camera".into()) };
            let size = screen::camera::size(id, (1280, 720))?;
            let quality = StreamQuality { max_height: 720, fps: 30 };
            let mut settings = screen::Settings::new(source, size, quality, false)?;
            settings.cursor = false;
            let preview = video_receive::Output::new(wake);
            let preview_wanted = Arc::new(AtomicBool::new(true));
            let (worker, video) = screen::Worker::start(settings, None, preview.clone(), preview_wanted.clone(), Arc::default())?;
            Ok(Camera { _worker: worker, preview, preview_wanted, failure: video.failure.clone(), video: Mutex::new(Some(video)) })
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
        {
            let _ = (device, wake);
            Err("Cameras are available on Windows, Linux and macOS only".into())
        }
    }
    /// The latest picture (cheap: a shared picture), at most 15 new ones per second and
    /// only while this is being read.
    pub fn preview(&self) -> Option<VideoFrame> {
        self.preview_wanted.store(true, Ordering::Release);
        self.preview.latest()
    }
    /// Why the camera stopped by itself (unplugged, or it never started); `None` while it
    /// runs. `wake` is called when this changes.
    pub fn failure(&self) -> Option<&'static str> {
        self.failure.get().copied()
    }
    /// What is being sent: size, pictures per second, bitrate, encoder.
    pub fn stats(&self) -> StreamStats {
        self.preview.stats.snapshot()
    }
}

impl VoiceHandle {
    /// Send `camera` to the call (H.264, end-to-end encrypted like the audio), or stop
    /// sending with `None`. A camera can be sent to one call, once: to turn it back on,
    /// open it again. Main-gateway opcode 4 with `self_video` is the caller's job.
    /// Returns false when that camera was already used or the call has ended.
    pub fn set_camera(&self, camera: Option<&Camera>) -> bool {
        let video = match camera {
            Some(camera) => {
                let taken = camera.video.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take();
                let Some(video) = taken else { return false };
                Some(video)
            }
            None => None,
        };
        self.shared.running()
            && self.shared.camera.lock().unwrap_or_else(std::sync::PoisonError::into_inner).send(video).is_ok()
    }
}

// ---- Go Live -------------------------------------------------------------------------

/// Credentials for one Go Live connection, from the main gateway:
/// STREAM_CREATE (`rtc_server_id`, `rtc_channel_id`) + STREAM_SERVER_UPDATE (`token`,
/// `endpoint`), plus your own voice `session_id` (from your VOICE_STATE_UPDATE).
#[derive(Clone)]
pub struct StreamConfig {
    pub user_id: u64,
    pub session_id: String,
    pub token: String,
    /// STREAM_SERVER_UPDATE `endpoint` (validated like the voice endpoint: `*.discord.media`).
    pub endpoint: String,
    /// STREAM_CREATE `rtc_server_id`: the Identify `server_id`. The stream's DAVE group is
    /// `rtc_server_id - 1` (Serein's mapping, see `stream::dave_group`).
    pub rtc_server_id: u64,
    /// STREAM_CREATE `rtc_channel_id` (else `rtc_server_id`). Informational: Serein's tested
    /// mapping derives the DAVE group from `rtc_server_id`, so this is not sent anywhere.
    pub rtc_channel_id: u64,
    /// For [`VoiceHandle::watch_stream`]: the person agreed to watch it without end-to-end
    /// encryption. Otherwise a stream that has none is refused.
    pub agreed_plain: bool,
}
impl fmt::Debug for StreamConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StreamConfig")
            .field("user_id", &self.user_id)
            .field("session_id", &"[REDACTED]")
            .field("token", &"[REDACTED]")
            .field("endpoint", &self.endpoint)
            .field("rtc_server_id", &self.rtc_server_id)
            .field("rtc_channel_id", &self.rtc_channel_id)
            .field("agreed_plain", &self.agreed_plain)
            .finish()
    }
}

/// A monitor or window that can be shared.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScreenSource {
    /// Opaque: `display:<handle>`, `window:<handle>`, `portal`, or on Linux `x11-desktop`.
    pub id: String,
    pub name: String,
    pub is_window: bool,
    /// The desktop itself asks which screen or window to share (Linux's screen-sharing
    /// portal, macOS' own chooser), so the picker can't show it: see [`ScreenSource::pick`].
    pub system_picker: bool,
    /// The window is a game's (the application knows; [`screen_sources`] says no). Games
    /// close their window and open another on the way in and out of fullscreen, and their
    /// launcher hands over to the game itself: the share goes on in that one (Windows; see
    /// [`StreamHandle::followed`]). For anything else a new window may be another document,
    /// and the share ends.
    pub game: bool,
    /// What the desktop's picker approved, for as long as a clone of this source lives.
    picked: Option<screen::Pick>,
}

impl ScreenSource {
    /// A capture card or camera ([`share_devices`]) rather than a screen or window.
    pub fn is_device(&self) -> bool {
        self.id.starts_with("camera:")
    }

    /// The desktop has to be asked first ([`ScreenSource::pick`]) before this can be shared.
    pub fn needs_pick(&self) -> bool {
        self.system_picker && self.picked.is_none()
    }

    /// For a `system_picker` source, ask the desktop now which screen or window to share,
    /// and return that choice: Go Live captures it without asking again, reconnections
    /// included, and the desktop's share stays approved until the last clone of the returned
    /// source is dropped. Any other source comes back as it is. `Ok(None)` when the person
    /// cancelled, or `cancel` was set (which closes the desktop's dialog). Blocking until the
    /// person chooses, at most 3 minutes: call it off the UI thread.
    pub fn pick(&self, cancel: Arc<AtomicBool>) -> Result<Option<ScreenSource>, String> {
        if !self.needs_pick() {
            return Ok(Some(self.clone()));
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            #[cfg(target_os = "linux")]
            let pick = screen::Pick::open(true, cancel)?;
            #[cfg(target_os = "macos")]
            let pick = screen::Pick::open(&cancel)?;
            Ok(pick.map(|pick| ScreenSource {
                picked: Some(pick),
                ..self.clone()
            }))
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            let _ = cancel;
            Err("The desktop's screen picker is available on Linux and macOS only".into())
        }
    }
}

/// Whether [`screen_sources`] lists windows. On Linux the desktop's own picker chooses them,
/// and so does macOS' where RustCord may not record the screen.
pub fn lists_windows() -> bool {
    #[cfg(target_os = "macos")]
    return screen::lists_sources();
    #[cfg(not(target_os = "macos"))]
    !cfg!(target_os = "linux")
}

/// The process whose window a source shows.
#[cfg(target_os = "macos")]
pub fn window_process(source: &str) -> Option<u32> {
    match screen::SourceId::parse(source)? {
        screen::SourceId::Window(id) => screen::window_process(u32::try_from(id).ok()?),
        _ => None,
    }
}

/// Monitors first, then windows (blocking, a few ms, on macOS up to a second; call it off the
/// UI thread). On Linux, the desktop's own picker (and on a native X11 session also its
/// monitors); on macOS its own chooser where RustCord may not record the screen. Elsewhere this
/// returns an error.
pub fn screen_sources() -> Result<Vec<ScreenSource>, String> {
    let sources = screen::sources().map_err(String::from)?;
    Ok(sources
        .into_iter()
        .map(|source| ScreenSource {
            id: source.id.encode(),
            name: source.name,
            is_window: matches!(source.id, screen::SourceId::Window(_)),
            system_picker: source.id == screen::SourceId::Portal,
            game: false,
            picked: None,
        })
        .collect())
}

/// The capture cards and cameras that can be shared like a screen (Discord's Devices), by
/// name: nothing is opened, so no camera's light comes on. The sound input of the same device
/// goes along, unless it is the microphone of the call (not on macOS). Blocking, tens of
/// milliseconds: call it off the UI thread.
pub fn share_devices() -> Vec<ScreenSource> {
    cameras()
        .into_iter()
        .map(|device| ScreenSource {
            id: device.id,
            name: device.name,
            is_window: false,
            system_picker: false,
            game: false,
            picked: None,
        })
        .collect()
}

/// The other applications playing sound now, by name, for choosing which of them a share's
/// sound includes. RustCord's own sound (the call) is never listed, nor shared. Blocking, a
/// few ms (up to 3 s when the sound server doesn't answer): call it off the UI thread. Linux
/// only; elsewhere empty: there a shared window brings its own application's sound, and a
/// screen every application's but RustCord's.
pub fn stream_audio_apps() -> Vec<String> {
    screen::audio_apps()
}

/// Share only these applications' sound, by the names [`stream_audio_apps`] gives (`None`:
/// every application but RustCord, also those that start playing later). A running share
/// follows at once, and later ones use it until it is changed. Linux only.
pub fn set_stream_audio_apps(apps: Option<Vec<String>>) {
    screen::set_audio_apps(apps);
}

/// The applications chosen with [`set_stream_audio_apps`] (`None`: all of them).
pub fn stream_audio_choice() -> Option<Vec<String>> {
    screen::chosen_audio_apps()
}

/// A small still of a source for the picker, at most `max_width` wide (blocking: it starts
/// a capture session for one frame, up to half a second). `None` if the source is gone,
/// minimized, protected or unsupported.
pub fn screen_thumbnail(source: &ScreenSource, max_width: u32) -> Option<VideoFrame> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let id = screen::SourceId::parse(&source.id)?;
    let (width, height, rgba) = screen::thumbnail(id, max_width.max(1) as usize)?;
    Some(VideoFrame {
        width: u32::try_from(width).ok()?,
        height: u32::try_from(height).ok()?,
        layout: PixelLayout::Rgba,
        bytes: Arc::new(rgba),
        seq: SEQ.fetch_add(1, Ordering::Relaxed) + 1,
    })
}

/// Go Live picture quality. Discord's defaults without Nitro are 720p at 30 fps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StreamQuality {
    /// 720, 1080, 1440, or 0 for the source resolution (at most 3840x2160). Never upscaled.
    pub max_height: u32,
    /// 5, 15, 30 or 60 (other values round to the nearest of these).
    pub fps: u32,
}
impl Default for StreamQuality {
    fn default() -> Self {
        Self {
            max_height: 720,
            fps: 30,
        }
    }
}

/// What the bytes of a [`VideoFrame`] are, row by row and without gaps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelLayout {
    /// Each pixel's red, green, blue and opacity (always 255).
    Rgba,
    /// As decoders have it: the brightness of each pixel, then the blueness and redness of
    /// each two by two pixels, in limited-range BT.601. Both sides are even. Only for an
    /// application that asked for it with [`set_takes_nv12`].
    Nv12,
}

/// One decoded or captured frame. Cloning is cheap; the pixels are shared.
#[derive(Clone)]
pub struct VideoFrame {
    pub width: u32,
    pub height: u32,
    pub layout: PixelLayout,
    pub bytes: Arc<Vec<u8>>,
    /// Increases with every new frame.
    pub seq: u64,
}
impl fmt::Debug for VideoFrame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VideoFrame")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("seq", &self.seq)
            .finish_non_exhaustive()
    }
}

/// What a Go Live stream is doing right now, for a "Stream Info" overlay or a quality badge.
/// Read with [`WatchHandle::stats`] or [`StreamHandle::stats`]; cheap enough to call every
/// frame (rates are computed on demand from lock-free counters).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StreamStats {
    /// "H264" (what's being received / sent).
    pub codec: &'static str,
    /// Size of the stream as sent (before any display downscale); 0 until known.
    pub width: u32,
    pub height: u32,
    /// Frames per second actually decoded (watching) or encoded+sent (streaming), averaged over ~1 s.
    pub fps: f32,
    /// Receive / send video bitrate, kbit/s, ~1 s average.
    pub bitrate_kbps: u32,
    /// "Media Foundation (hardware)", "Media Foundation", "NVENC (hardware)", "VA-API
    /// (hardware)", "OpenH264" — whatever is decoding/encoding.
    pub engine: &'static str,
    /// Frames dropped / keyframes requested since start (diagnostics).
    pub dropped: u64,
    /// Pictures decoded too late for presentation (watching only).
    pub late: u64,
    pub keyframe_requests: u64,
}

/// Events of one Go Live connection, delivered from background threads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StreamEvent {
    /// Joined the stream server (once media can start or the stream is waiting for someone
    /// else to join). Setup timeouts stop here.
    Connected,
    /// Nobody else is in the stream yet, so DAVE has no key to encrypt media with: RustCord
    /// sends no frames until someone joins or watches (the preview and capture keep running).
    WaitingForPeer,
    /// Media flows: a sender's first keyframe went out, or a viewer subscribed.
    Ready,
    /// Stream gateway heartbeat round trip (ms).
    Ping(u32),
    /// How [`StreamHandle::change`] went: `None` once the new source or quality is shared,
    /// else a short user-facing reason (the stream carries on as it was).
    Changed { error: Option<String> },
    /// Ended. `None` after stop()/drop; otherwise a short user-facing reason. Always last.
    Disconnected { reason: Option<String> },
}

/// Stop signal shared by stream and watch handles.
struct Stopper {
    stop: Mutex<Option<oneshot::Sender<()>>>,
    stopping: AtomicBool,
}
impl Stopper {
    fn new() -> (Self, oneshot::Receiver<()>) {
        let (send, receive) = oneshot::channel();
        (
            Self {
                stop: Mutex::new(Some(send)),
                stopping: AtomicBool::new(false),
            },
            receive,
        )
    }
    fn stop(&self) {
        self.stopping.store(true, Ordering::Release);
        drop(
            self.stop
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take(),
        );
    }
    fn stopping(&self) -> bool {
        self.stopping.load(Ordering::Acquire)
    }
}

/// Map stream progress to application events.
fn forward_stream(
    status: stream::StreamStatus,
    events: &Events<StreamEvent>,
    connected: &AtomicBool,
) {
    match status {
        stream::StreamStatus::Ready => {
            if !connected.swap(true, Ordering::AcqRel) {
                events.emit(StreamEvent::Connected);
            }
            events.emit(StreamEvent::Ready);
        }
        stream::StreamStatus::WaitingForPeer => {
            if !connected.swap(true, Ordering::AcqRel) {
                events.emit(StreamEvent::Connected);
            }
            events.emit(StreamEvent::WaitingForPeer);
        }
        stream::StreamStatus::Ping(ms) => events.emit(StreamEvent::Ping(ms)),
        stream::StreamStatus::Connecting
        | stream::StreamStatus::Discovering
        | stream::StreamStatus::Securing => {}
    }
}

/// Your running Go Live. Dropping it stops the share.
pub struct StreamHandle {
    inner: Arc<StreamInner>,
}
struct StreamInner {
    stopper: Stopper,
    /// Capture and encoding; dropping it stops them.
    worker: Mutex<Option<screen::Worker>>,
    preview: video_receive::VideoSink,
    preview_wanted: Arc<AtomicBool>,
    /// What the running connection announces, once the capture has switched to it.
    changes: tokio::sync::mpsc::Sender<screen::Settings>,
    /// The window the share followed its game to (0: none).
    followed: Arc<AtomicU64>,
    events: Arc<Events<StreamEvent>>,
}
impl StreamInner {
    fn stop_worker(&self) {
        drop(
            self.worker
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take(),
        );
    }
    /// Blocking: finding the source enumerates windows, and the capture thread takes a moment
    /// to switch. A source the desktop picks must have been picked ([`ScreenSource::pick`])
    /// first.
    fn change(
        &self,
        source: &ScreenSource,
        quality: StreamQuality,
        with_audio: bool,
    ) -> Result<(), &'static str> {
        let id = screen::SourceId::parse(&source.id).ok_or("Unknown screen source")?;
        if source.needs_pick() {
            return Err("Choose what to share again");
        }
        let size = screen::share_size(id, source.picked.as_ref(), quality)?;
        let mut settings = screen::Settings::new(id, size, quality, with_audio)?;
        settings.follow = source.game;
        settings.share = true;
        let outcome = self
            .worker
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .ok_or("Screen sharing is not running")?
            .change(settings, source.picked.clone());
        outcome
            .recv()
            .map_err(|_| "Screen sharing is not running")??;
        // (On this thread of its own, outside the runtime.) A closed queue means the
        // connection ended, which its own event reports.
        let _ = self.changes.blocking_send(settings);
        Ok(())
    }
}
impl StreamHandle {
    /// Stop sharing. Idempotent; also on drop. `Disconnected { reason: None }` follows unless
    /// the stream had already ended. Gateway opcode 19 (Stream Delete) is the caller's job.
    pub fn stop(&self) {
        self.inner.stopper.stop();
        self.inner.stop_worker();
    }
    /// Share another screen or window, or change the quality or the system audio, without
    /// ending the stream: the same connection carries on, and Discord is not asked for a new
    /// stream. Returns at once (finding a window and switching the capture happen on a thread
    /// of their own); the outcome arrives as `StreamEvent::Changed`.
    pub fn change(&self, source: ScreenSource, quality: StreamQuality, with_audio: bool) {
        let inner = self.inner.clone();
        let spawned = std::thread::Builder::new()
            .name("rustcord-share-change".into())
            .spawn(move || {
                let error = inner.change(&source, quality, with_audio).err();
                inner.events.emit(StreamEvent::Changed {
                    error: error.map(String::from),
                });
            });
        if spawned.is_err() {
            self.inner.events.emit(StreamEvent::Changed {
                error: Some("Could not start screen capture worker".into()),
            });
        }
    }
    /// The id of the window that is shared now, once the share has followed a game
    /// ([`ScreenSource::game`]) to a new one: what a reconnection or a change of quality has
    /// to start from.
    pub fn followed(&self) -> Option<String> {
        let id = self.inner.followed.load(Ordering::Acquire);
        (id != 0).then(|| screen::SourceId::Window(id).encode())
    }
    /// The latest captured frame, downscaled to at most 1280 wide (cheap: a shared picture).
    /// Previews are rendered only while this is being read, at most 15 per second.
    pub fn preview(&self) -> Option<VideoFrame> {
        self.inner.preview_wanted.store(true, Ordering::Release);
        self.inner.preview.latest()
    }
    /// What is being sent: the encoded size, frames encoded and sent per second, the send
    /// bitrate, the encoder ("Media Foundation (hardware)", "NVENC (hardware)", "VA-API
    /// (hardware)", "VideoToolbox (hardware)" or "OpenH264"), frames dropped before sending
    /// and keyframes viewers requested. Zeros until capture starts.
    pub fn stats(&self) -> StreamStats {
        self.inner.preview.stats.snapshot()
    }
    /// Whether it has turned out that the stream can have no sound, once each time.
    pub fn without_sound(&self) -> bool {
        self.inner.preview.stats.sound.take_silent()
    }
    /// The shared program (its process ID) that can't be recorded, as long as nobody has said
    /// whether the viewers are to hear everything this computer plays instead, except the call.
    pub fn unheard_program(&self) -> Option<u32> {
        self.inner.preview.stats.sound.question()
    }
    /// The answer to that for this program.
    pub fn share_all_sound(&self, program: u32, everything: bool) {
        self.inner.preview.stats.sound.answer(program, everything);
    }
}
impl Drop for StreamHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Someone's Go Live you watch. Dropping it stops watching.
pub struct WatchHandle {
    inner: Arc<WatchInner>,
}
struct WatchInner {
    stopper: Stopper,
    output: video_receive::VideoSink,
    /// Stream audio playback percentage, 0..=500.
    volume: Arc<AtomicU16>,
}
impl WatchHandle {
    /// A stream nobody sends, to try the application offline: `fps` pictures a second
    /// of stripes that wander sideways.
    pub fn pretend(width: usize, height: usize, fps: u32, wake: impl Fn() + Send + Sync + 'static) -> Self {
        let (stopper, _) = Stopper::new();
        let output = video_receive::Output::new(wake);
        let inner = Arc::new(WatchInner { stopper, output: output.clone(), volume: Arc::new(AtomicU16::new(100)) });
        let watched = Arc::downgrade(&inner);
        // Two pictures side by side: each frame starts a little further to the right.
        let stride = width * 2;
        let y: Vec<u8> = (0..height).flat_map(|_| (0..stride).map(|x| (x % 200) as u8 + 20)).collect();
        let uv: Vec<u8> = (0..height.div_ceil(2)).flat_map(|_| (0..width).flat_map(|x| [(x / 20 % 2 * 80) as u8 + 90, 90])).collect();
        std::thread::spawn(move || {
            let mut presenter = video_receive::Presenter::new(output);
            let mut next = std::time::Instant::now();
            for shift in (0..width).step_by(4).cycle() {
                if watched.upgrade().is_none_or(|w| w.stopper.stopping()) {
                    return;
                }
                let chroma = video_rgba::Chroma::Interleaved { uv: &uv[shift..], stride };
                let planes = video_rgba::Planes { width, height, y: &y[shift..], y_stride: stride, chroma };
                let _ = presenter.show(&planes, 0, settings::takes_nv12());
                next += std::time::Duration::from_secs(1) / fps.max(1);
                std::thread::sleep(next.saturating_duration_since(std::time::Instant::now()));
            }
        });
        Self { inner }
    }

    /// The newest decoded frame (a cheap shared picture), at most 2560 wide: 1440p is
    /// delivered 1:1, wider streams (4K, ultrawide) are downscaled.
    pub fn latest_frame(&self) -> Option<VideoFrame> {
        self.inner.output.latest()
    }
    /// What is being received: the stream's size as sent, frames decoded per second, the
    /// receive bitrate, the decoder ("Media Foundation (hardware)", "Media Foundation" or
    /// "OpenH264"), frames dropped and keyframes requested from the sender.
    pub fn stats(&self) -> StreamStats {
        self.inner.output.stats.snapshot()
    }
    /// How large the picture is on your screen, in pixels (width times height). The one who
    /// streams needs no more bandwidth than that takes, as in Discord.
    pub fn shown_at(&self, pixels: u32) {
        self.inner.output.shown.store(pixels, Ordering::Relaxed);
    }
    /// Stream audio volume, `0.0..=5.0` (1.0 is unchanged). Non-finite values are ignored.
    pub fn set_volume(&self, volume: f32) {
        if volume.is_finite() {
            let percent = (volume.clamp(0.0, 5.0) * 100.0).round() as u16;
            self.inner.volume.store(percent, Ordering::Relaxed);
        }
    }
    /// Stop watching. Idempotent; also on drop. `Disconnected { reason: None }` follows
    /// unless the watch had already ended. Gateway opcode 19 for the stream key is the
    /// caller's job.
    pub fn stop(&self) {
        self.inner.stopper.stop();
    }
}
impl Drop for WatchHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

impl VoiceHandle {
    /// Go Live: capture `source`, encode H.264 (Media Foundation hardware encoder on Windows,
    /// NVENC or VA-API through GStreamer on Linux, VideoToolbox on macOS, OpenH264 as the
    /// fallback) and send it on a
    /// second voice connection that shares this call's DAVE identity. `with_audio` also sends
    /// the shared window's own sound, or with a screen what this computer plays, except
    /// RustCord itself (process loopback: Windows build
    /// 20348+ leaves out RustCord's process tree, Windows 10 from version 2004 captures every
    /// other application and mixes them; on older Windows the share continues without audio;
    /// Linux captures every other application through PulseAudio or PipeWire and mixes them;
    /// macOS captures it since version 13).
    /// A portal source captures what [`ScreenSource::pick`] approved; Linux opens the
    /// desktop's picker first if it wasn't picked. `wake` is called (from any thread) when a
    /// new preview frame is ready. Returns at once; failures, a cancelled picker included,
    /// arrive as `StreamEvent::Disconnected`.
    #[allow(clippy::too_many_arguments)] // The documented public API.
    pub fn start_stream(
        &self,
        cfg: StreamConfig,
        source: ScreenSource,
        quality: StreamQuality,
        with_audio: bool,
        rt: tokio::runtime::Handle,
        wake: impl Fn() + Send + Sync + 'static,
        on_event: impl Fn(StreamEvent) + Send + Sync + 'static,
    ) -> StreamHandle {
        let events = Events::new(on_event);
        let (stopper, mut stop) = Stopper::new();
        let preview = video_receive::Output::new(wake);
        let preview_wanted = Arc::new(AtomicBool::new(true));
        let followed = Arc::new(AtomicU64::new(0));
        let (changes, changed) = tokio::sync::mpsc::channel(1);
        let inner = Arc::new(StreamInner {
            stopper,
            worker: Mutex::new(None),
            preview: preview.clone(),
            preview_wanted: preview_wanted.clone(),
            changes,
            followed: followed.clone(),
            events: events.clone(),
        });
        let supervisor = inner.clone();
        let identity = self.shared.identity.clone();
        rt.spawn(async move {
            let work = async {
                let url = transport::endpoint(&cfg.endpoint)?;
                let id = screen::SourceId::parse(&source.id).ok_or("Unknown screen source")?;
                // Source lookup and capture start enumerate windows: keep them off the runtime.
                let (worker, video) = tokio::task::spawn_blocking(move || {
                    let size = screen::share_size(id, source.picked.as_ref(), quality)?;
                    let mut settings = screen::Settings::new(id, size, quality, with_audio)?;
                    settings.follow = source.game;
                    settings.share = true;
                    screen::Worker::start(settings, source.picked, preview, preview_wanted, followed)
                })
                .await
                .map_err(|_| "Screen capture worker could not start")??;
                {
                    let mut slot = supervisor
                        .worker
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if supervisor.stopper.stopping() {
                        return Ok(());
                    }
                    *slot = Some(worker);
                }
                let credentials = stream::StreamCredentials {
                    user: cfg.user_id,
                    server: cfg.rtc_server_id,
                    session: Zeroizing::new(cfg.session_id),
                    token: Zeroizing::new(cfg.token),
                    agreed_plain: false,
                };
                let emitter = events.clone();
                timer::isolated("rustcord-stream", move || async move {
                    let connected = AtomicBool::new(false);
                    stream::run_stream(
                        credentials,
                        identity,
                        Some(video),
                        None,
                        None,
                        move |status| forward_stream(status, &emitter, &connected),
                        url,
                        false,
                        Some(changed),
                    )
                    .await
                })
                .await
            };
            let result = tokio::select! {
                result = work => result,
                _ = &mut stop => Ok(()),
            };
            supervisor.stop_worker();
            let reason = if supervisor.stopper.stopping() {
                None
            } else {
                result.err()
            };
            events.finish([StreamEvent::Disconnected {
                reason: reason.map(String::from),
            }]);
        });
        StreamHandle { inner }
    }

    /// Watch someone's Go Live: decode H.264 (Media Foundation with DXVA where available,
    /// else its software decoder, else OpenH264) or VP8 (what a browser on Linux sends) to RGBA (at most 2560 wide) and play the
    /// stream's audio through this call's speakers (while the call runs and is not
    /// deafened). `wake` is called (from any thread) on every new frame. Returns at once;
    /// failures arrive as `StreamEvent::Disconnected`.
    pub fn watch_stream(
        &self,
        cfg: StreamConfig,
        rt: tokio::runtime::Handle,
        wake: impl Fn() + Send + Sync + 'static,
        on_event: impl Fn(StreamEvent) + Send + Sync + 'static,
    ) -> WatchHandle {
        let url = transport::endpoint(&cfg.endpoint);
        self.watch_at(cfg, url, &rt, wake, on_event)
    }

    fn watch_at(
        &self,
        cfg: StreamConfig,
        url: Result<String, &'static str>,
        rt: &tokio::runtime::Handle,
        wake: impl Fn() + Send + Sync + 'static,
        on_event: impl Fn(StreamEvent) + Send + Sync + 'static,
    ) -> WatchHandle {
        let events = Events::new(on_event);
        let (stopper, mut stop) = Stopper::new();
        let output = video_receive::Output::new(wake);
        let volume = Arc::new(AtomicU16::new(100));
        let inner = Arc::new(WatchInner {
            stopper,
            output: output.clone(),
            volume: volume.clone(),
        });
        let supervisor = inner.clone();
        let identity = self.shared.identity.clone();
        // Stream audio plays only through a running call.
        let (audio, registration) = if self.shared.running() {
            let (send, registration) = self.shared.streams.register(volume);
            (Some(send), Some(registration))
        } else {
            (None, None)
        };
        rt.spawn(async move {
            let work = async {
                let url = url?;
                let credentials = stream::StreamCredentials {
                    user: cfg.user_id,
                    server: cfg.rtc_server_id,
                    session: Zeroizing::new(cfg.session_id),
                    token: Zeroizing::new(cfg.token),
                    agreed_plain: cfg.agreed_plain,
                };
                let emitter = events.clone();
                timer::isolated("rustcord-watch", move || async move {
                    let connected = AtomicBool::new(false);
                    stream::run_stream(
                        credentials,
                        identity,
                        None,
                        Some(output),
                        audio,
                        move |status| forward_stream(status, &emitter, &connected),
                        url,
                        false,
                        None,
                    )
                    .await
                })
                .await
            };
            let result = tokio::select! {
                result = work => result,
                _ = &mut stop => Ok(()),
            };
            drop(registration);
            let reason = if supervisor.stopper.stopping() {
                None
            } else {
                result.err()
            };
            events.finish([StreamEvent::Disconnected {
                reason: reason.map(String::from),
            }]);
        });
        WatchHandle { inner }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn config(endpoint: &str) -> VoiceConfig {
        VoiceConfig {
            user_id: 1,
            session_id: "synthetic-session".into(),
            token: "synthetic-token".into(),
            endpoint: endpoint.into(),
            server_id: 30,
            channel_id: 3,
            stage: false,
            encrypted_before: false,
        }
    }
    fn stream_config(endpoint: &str) -> StreamConfig {
        StreamConfig {
            user_id: 1,
            session_id: "synthetic-session".into(),
            token: "synthetic-token".into(),
            endpoint: endpoint.into(),
            rtc_server_id: 31,
            rtc_channel_id: 30,
            agreed_plain: false,
        }
    }
    fn collector<E: Send + 'static>() -> (Arc<dyn Fn(E) + Send + Sync>, mpsc::Receiver<E>) {
        let (send, receive) = mpsc::channel();
        let send = Mutex::new(send);
        (
            Arc::new(move |event| {
                let _ = send.lock().unwrap().send(event);
            }),
            receive,
        )
    }
    /// The next event that isn't connecting progress.
    fn next_outcome(events: &mpsc::Receiver<VoiceEvent>, wait: Duration) -> VoiceEvent {
        loop {
            match events.recv_timeout(wait).unwrap() {
                VoiceEvent::Progress(_) => continue,
                event => return event,
            }
        }
    }
    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap()
    }
    /// A handle without devices or network, for API tests.
    fn idle_handle() -> (VoiceHandle, watch::Receiver<Controls>) {
        let (sender, receiver) = watch::channel(Controls::default());
        let shared = Shared {
            controls: Mutex::new(Some(sender)),
            audio: Mutex::new(None),
            failure: OnceLock::new(),
            identity: crypto::Identity::generate(),
            streams: Arc::default(),
            camera: Mutex::new(mpsc::channel().0),
            feeds: Arc::default(),
        };
        (
            VoiceHandle {
                shared: Arc::new(shared),
            },
            receiver,
        )
    }

    #[test]
    fn invalid_endpoint_reports_disconnected_without_network() {
        let runtime = runtime();
        for endpoint in ["127.0.0.1:9", "", "evil.example.com:443"] {
            let (callback, events) = collector();
            let handle =
                VoiceHandle::connect(config(endpoint), runtime.handle().clone(), move |event| {
                    callback(event)
                });
            let event = events.recv_timeout(Duration::from_secs(10)).unwrap();
            assert!(
                matches!(&event, VoiceEvent::Disconnected { reason: Some(_) }),
                "{endpoint}: {event:?}"
            );
            // Controls after the end are harmless no-ops; disconnect is idempotent.
            handle.set_self_mute(true);
            handle.set_self_deaf(true);
            handle.set_user_volume(5, Some(0.5));
            handle.disconnect();
            handle.disconnect();
            drop(handle);
            assert!(events.recv_timeout(Duration::from_millis(200)).is_err());
        }
    }

    #[test]
    fn unreachable_voice_server_ends_with_disconnected() {
        let runtime = runtime();
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = closed.local_addr().unwrap();
        drop(closed);
        let (callback, events) = collector();
        let handle = VoiceHandle::start(
            config("unused"),
            Ok(format!("ws://{address}")),
            runtime.handle(),
            callback,
            Arc::default(),
        );
        assert_eq!(
            next_outcome(&events, Duration::from_secs(20)),
            VoiceEvent::Disconnected {
                reason: Some("Voice connection failed".into())
            }
        );
        drop(handle);
        assert!(events.recv_timeout(Duration::from_millis(200)).is_err());
    }

    #[test]
    fn disconnect_while_connecting_is_clean_and_reported_once() {
        let runtime = runtime();
        // A server that accepts TCP but never completes the WebSocket handshake.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (callback, events) = collector();
        let handle = VoiceHandle::start(
            config("unused"),
            Ok(format!("ws://{address}")),
            runtime.handle(),
            callback,
            Arc::default(),
        );
        let _socket = listener.accept().unwrap();
        handle.disconnect();
        assert_eq!(
            next_outcome(&events, Duration::from_secs(10)),
            VoiceEvent::Disconnected { reason: None }
        );
        handle.disconnect();
        drop(handle);
        assert!(events.recv_timeout(Duration::from_millis(200)).is_err());
    }

    #[test]
    fn dropping_the_handle_disconnects() {
        let runtime = runtime();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (callback, events) = collector();
        let handle = VoiceHandle::start(
            config("unused"),
            Ok(format!("ws://{address}")),
            runtime.handle(),
            callback,
            Arc::default(),
        );
        let _socket = listener.accept().unwrap();
        drop(handle);
        assert_eq!(
            next_outcome(&events, Duration::from_secs(10)),
            VoiceEvent::Disconnected { reason: None }
        );
    }

    #[test]
    fn bitrate_follows_the_channel_within_discords_range() {
        let (handle, receiver) = idle_handle();
        assert_eq!(receiver.borrow().bitrate, 64_000);
        handle.set_bitrate(96_000);
        assert_eq!(receiver.borrow().bitrate, 96_000);
        handle.set_bitrate(1_000_000);
        assert_eq!(receiver.borrow().bitrate, 384_000);
        handle.set_bitrate(0);
        assert_eq!(receiver.borrow().bitrate, 8_000);
        handle.disconnect();
    }

    #[test]
    fn user_volumes_are_clamped_and_slots_reused() {
        let mut volumes = [(0, 100); 64];
        set_volume(&mut volumes, 7, Some(50));
        assert_eq!(volumes[0], (7, 50));
        set_volume(&mut volumes, 7, Some(200));
        assert_eq!(volumes[0], (7, 200));
        set_volume(&mut volumes, 7, Some(100));
        assert_eq!(volumes[0], (7, 100), "100 % by choice, whatever the default");
        set_volume(&mut volumes, 7, None);
        assert_eq!(volumes[0], (0, 100));
        for user in 1..=70 {
            set_volume(&mut volumes, user, Some(10));
        }
        assert_eq!(volumes.iter().filter(|(id, _)| *id != 0).count(), 64);
        // The handle converts 0.0..=5.0 to percentages, clamping out-of-range values.
        let (handle, receiver) = idle_handle();
        handle.set_user_volume(9, Some(6.5));
        handle.set_user_volume(10, Some(-1.0));
        handle.set_user_volume(11, Some(0.256));
        handle.set_user_volume(12, Some(f32::NAN));
        assert_eq!(receiver.borrow().default_volume, 100);
        handle.set_default_volume(0.4);
        handle.set_default_volume(f32::NAN);
        handle.set_self_mute(true);
        let controls = *receiver.borrow();
        assert_eq!(controls.default_volume, 40);
        assert!(controls.user_volumes.contains(&(9, 500)));
        assert!(controls.user_volumes.contains(&(10, 0)));
        assert!(controls.user_volumes.contains(&(11, 26)));
        assert!(!controls.user_volumes.iter().any(|(id, _)| *id == 12));
        assert!(controls.muted && !controls.deafened);
        handle.set_self_deaf(true);
        assert!(receiver.borrow().deafened);
        handle.disconnect();
        assert!(
            receiver.has_changed().is_err(),
            "disconnect drops the control sender"
        );
    }

    #[test]
    fn handle_and_config_are_thread_safe_and_redacted() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<VoiceHandle>();
        assert_send_sync::<VoiceConfig>();
        assert_send_sync::<StreamHandle>();
        assert_send_sync::<WatchHandle>();
        assert_send_sync::<StreamConfig>();
        assert_send_sync::<VideoFrame>();
        assert_send_sync::<StreamStats>();
        let debug = format!("{:?}", config("c-1.discord.media"));
        assert!(!debug.contains("synthetic-token") && !debug.contains("synthetic-session"));
        let debug = format!("{:?}", stream_config("c-1.discord.media"));
        assert!(!debug.contains("synthetic-token") && !debug.contains("synthetic-session"));
        assert!(debug.contains("rtc_server_id: 31"));
    }

    #[test]
    fn stream_waiting_state_and_media_start_are_reported_separately() {
        let (callback, events) = collector::<StreamEvent>();
        let emitter = Events::new(move |event| callback(event));
        let connected = AtomicBool::new(false);
        forward_stream(
            stream::StreamStatus::WaitingForPeer,
            &emitter,
            &connected,
        );
        forward_stream(stream::StreamStatus::Securing, &emitter, &connected);
        forward_stream(stream::StreamStatus::Ready, &emitter, &connected);
        assert_eq!(
            events.try_iter().collect::<Vec<_>>(),
            [
                StreamEvent::Connected,
                StreamEvent::WaitingForPeer,
                StreamEvent::Ready,
            ]
        );
    }

    #[test]
    fn events_after_the_final_batch_are_dropped() {
        let (callback, events) = collector::<u32>();
        let emitter = Events::new(move |event| callback(event));
        emitter.emit(1);
        emitter.finish([2, 3]);
        emitter.emit(4);
        emitter.finish([5]);
        assert_eq!(events.try_iter().collect::<Vec<_>>(), [1, 2, 3]);
    }

    #[test]
    fn streams_with_invalid_settings_end_with_a_reason_and_stop_cleanly() {
        let runtime = runtime();
        let (handle, _controls) = idle_handle();
        let source = ScreenSource {
            id: "display:1".into(),
            name: "Display".into(),
            is_window: false,
            system_picker: false,
            game: false,
            picked: None,
        };
        for (endpoint, source) in [
            ("127.0.0.1:9", source.clone()),
            (
                "c-1.discord.media",
                ScreenSource {
                    id: "nonsense".into(),
                    ..source
                },
            ),
        ] {
            let (callback, events) = collector();
            let stream = handle.start_stream(
                stream_config(endpoint),
                source,
                StreamQuality::default(),
                false,
                runtime.handle().clone(),
                || {},
                move |event| callback(event),
            );
            let event = events.recv_timeout(Duration::from_secs(10)).unwrap();
            assert!(
                matches!(&event, StreamEvent::Disconnected { reason: Some(_) }),
                "{endpoint}: {event:?}"
            );
            assert!(stream.preview().is_none());
            let stats = stream.stats();
            assert_eq!(
                (stats.codec, stats.width, stats.fps, stats.bitrate_kbps, stats.engine),
                ("H264", 0, 0.0, 0, "")
            );
            stream.stop();
            stream.stop();
            drop(stream);
            assert!(events.recv_timeout(Duration::from_millis(200)).is_err());
        }
        // A watch of an invalid endpoint fails the same way; volume changes are harmless.
        let (callback, events) = collector();
        let watch = handle.watch_stream(
            stream_config("evil.example.com:443"),
            runtime.handle().clone(),
            || {},
            move |event| callback(event),
        );
        watch.set_volume(1.5);
        watch.set_volume(f32::NAN);
        assert_eq!(watch.inner.volume.load(Ordering::Relaxed), 150);
        assert!(matches!(
            events.recv_timeout(Duration::from_secs(10)).unwrap(),
            StreamEvent::Disconnected { reason: Some(_) }
        ));
        assert!(watch.latest_frame().is_none());
        assert_eq!(watch.stats().keyframe_requests, 0);
        drop(watch);
        assert!(events.recv_timeout(Duration::from_millis(200)).is_err());
        // The watch's audio input left the call's mix with it.
        assert!(handle.shared.streams.mix(None, true, false, false).is_none());
    }

    #[test]
    fn stopping_a_watch_while_connecting_reports_none_once() {
        let runtime = runtime();
        let (handle, _controls) = idle_handle();
        let (callback, events) = collector();
        // A server that accepts TCP but never completes the WebSocket handshake.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let watch = handle.watch_at(
            stream_config("unused"),
            Ok(format!("ws://{address}")),
            runtime.handle(),
            || {},
            move |event| callback(event),
        );
        let _socket = listener.accept().unwrap();
        watch.stop();
        assert_eq!(
            events.recv_timeout(Duration::from_secs(10)).unwrap(),
            StreamEvent::Disconnected { reason: None }
        );
        drop(watch);
        assert!(events.recv_timeout(Duration::from_millis(200)).is_err());
    }

    /// Discord moving the call to another voice server replaces the call, not the streams
    /// being watched: their audio plays through the new call until they stop.
    #[test]
    fn a_watched_stream_plays_through_the_call_that_replaces_its_call() {
        let runtime = runtime();
        let (old, _controls) = idle_handle();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let (callback, events) = collector();
        let watch = old.watch_at(
            stream_config("unused"),
            Ok(format!("ws://{address}")),
            runtime.handle(),
            || {},
            move |event| callback(event),
        );
        let _socket = listener.accept().unwrap();
        let (voice_callback, _voice_events) = collector();
        let new = old.reconnect(
            config("evil.example.com:443"),
            runtime.handle().clone(),
            move |event| voice_callback(event),
        );
        assert!(!old.shared.running(), "the old call was disconnected");
        assert!(
            Arc::ptr_eq(&old.shared.streams, &new.shared.streams),
            "the new call mixes the old call's watched streams"
        );
        assert_eq!(new.shared.streams.inputs(), 1);
        // Stopping the watch takes its audio out of the new call's mix.
        watch.stop();
        assert_eq!(
            events.recv_timeout(Duration::from_secs(10)).unwrap(),
            StreamEvent::Disconnected { reason: None }
        );
        assert_eq!(new.shared.streams.inputs(), 0);
    }

    #[test]
    fn only_the_desktops_own_picker_is_asked() {
        let display = ScreenSource {
            id: "display:1".into(),
            name: "Display".into(),
            is_window: false,
            system_picker: false,
            game: false,
            picked: None,
        };
        let cancelled = || Arc::new(AtomicBool::new(true));
        assert_eq!(display.pick(cancelled()), Ok(Some(display.clone())));
        #[cfg(target_os = "linux")]
        {
            let portal = ScreenSource {
                id: "portal".into(),
                name: "Screen or window".into(),
                system_picker: true,
                ..display
            };
            // Cancelled before the desktop was asked: nothing opens, nothing is picked.
            assert_eq!(portal.pick(cancelled()), Ok(None));
        }
    }

    #[test]
    fn unknown_sources_have_no_thumbnail() {
        let source = ScreenSource {
            id: "window:1".into(),
            name: "gone".into(),
            is_window: true,
            system_picker: false,
            game: false,
            picked: None,
        };
        assert!(screen_thumbnail(&source, 160).is_none());
        let garbage = ScreenSource {
            id: "garbage".into(),
            ..source
        };
        assert!(screen_thumbnail(&garbage, 160).is_none());
    }
}
