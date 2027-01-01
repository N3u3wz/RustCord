// RustCord addition (not from Serein); MIT OR Apache-2.0 like the rest of the crate.
//! Audio preferences shared by every call (Settings → Voice & Video): which microphone and
//! speakers, their volumes, echo cancellation and "Voice Isolation" noise suppression, plus
//! the device list and the settings page's mic test.
//!
//! The preferences are process-wide: a running call picks a change up within one audio
//! worker turn (5 ms). Volumes and processing apply to the next 20 ms frame; a new
//! microphone reopens only the microphone, a new speaker reopens both directions.
use crate::Frame;
use cpal::traits::{DeviceTrait, HostTrait};
use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
};

/// The microphone, speaker, volume and processing choices of Voice & Video.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioSettings {
    /// Microphone ([`AudioDevice::id`]); `None` follows the system default. A chosen device
    /// that is unplugged falls back to the default until it returns.
    pub input_device: Option<String>,
    /// Speakers ([`AudioDevice::id`]); `None` follows the system default.
    pub output_device: Option<String>,
    /// Separate speakers for watched Go Live streams; `None` shares `output_device`.
    pub stream_output_device: Option<String>,
    /// Manual audio input for shared capture/camera devices; `None` auto-matches the device.
    pub stream_input_device: Option<String>,
    /// Microphone gain, `0.0..=1.0` (Discord's Microphone Volume).
    pub input_volume: f32,
    /// Manual gain in dB, counted by the meter and send gate.
    pub microphone_boost: f32,
    /// Playback gain, `0.0..=2.0` (Discord's Speaker Volume).
    pub output_volume: f32,
    /// Category gains, before the master speaker volume.
    pub voices: f32,
    pub streams: f32,
    /// RNNoise noise suppression on the microphone ("Voice Isolation"); off is "Studio":
    /// the microphone as it is.
    pub voice_isolation: bool,
    /// Echo cancellation (WebRTC's AEC3): what the speakers play is taken back out of the
    /// microphone, so the others don't hear themselves.
    pub echo_cancellation: bool,
    /// Automatic gain control: a quiet microphone raised toward a steady speech level.
    pub automatic_gain_control: bool,
    /// Play your own microphone (after processing, before the send gate) on the speakers
    /// while a call captures it: off while muted or deafened.
    pub listen_to_mic: bool,
    /// Input sensitivity: the microphone level (dBFS, `-100.0..=0.0`) above which you are sent
    /// and shown as speaking. Quieter sound, such as headphone bleed, is dropped.
    pub input_sensitivity_db: f32,
    /// Discord's "Automatically determine input sensitivity": while Voice Isolation runs,
    /// RNNoise's own speech detection decides when you are sent, not
    /// `input_sensitivity_db`. Without Voice Isolation it does nothing (so it never runs
    /// RNNoise by itself).
    pub automatic_sensitivity: bool,
    /// An open microphone ("Studio", or Custom without its gate). The send gate lets everything through, whatever the
    /// input sensitivity; mute and Push to Talk still decide.
    pub open_mic: bool,
    /// Discord's "Stream Attenuation": how much (`0.0..=1.0`) watched Go Live audio is
    /// lowered while someone else in the call talks; `0.0` leaves it alone.
    pub stream_attenuation: f32,
}
impl Default for AudioSettings {
    fn default() -> Self {
        Self {
            input_device: None,
            output_device: None,
            stream_output_device: None,
            stream_input_device: None,
            input_volume: 1.0,
            microphone_boost: 0.0,
            output_volume: 1.0,
            voices: 1.0,
            streams: 1.0,
            voice_isolation: false,
            echo_cancellation: false,
            automatic_gain_control: false,
            listen_to_mic: false,
            input_sensitivity_db: f32::from(crate::audio::SEND_THRESHOLD_DB),
            automatic_sensitivity: false,
            open_mic: false,
            stream_attenuation: 0.0,
        }
    }
}

static SENSITIVITY: std::sync::atomic::AtomicI16 =
    std::sync::atomic::AtomicI16::new(crate::audio::SEND_THRESHOLD_DB);
static AUTO_SENSITIVITY: AtomicBool = AtomicBool::new(false);
static OPEN_MIC: AtomicBool = AtomicBool::new(false);
static LISTEN: AtomicBool = AtomicBool::new(false);
static DEVICES: Mutex<(Option<String>, Option<String>)> = Mutex::new((None, None));
static STREAM_DEVICES: Mutex<(Option<String>, Option<String>)> = Mutex::new((None, None));
/// Bumped when a chosen device changes, so the worker only reopens on real changes.
static DEVICE_REVISION: AtomicU64 = AtomicU64::new(0);
static BOOST_GAIN: AtomicU32 = AtomicU32::new(1.0f32.to_bits());
static INPUT_GAIN: AtomicU32 = AtomicU32::new(1.0f32.to_bits());
static VOICES: AtomicU32 = AtomicU32::new(1.0f32.to_bits());
static STREAMS: AtomicU32 = AtomicU32::new(1.0f32.to_bits());
static OUTPUT_GAIN: AtomicU32 = AtomicU32::new(1.0f32.to_bits());
static ISOLATION: AtomicBool = AtomicBool::new(false);
static ECHO_CANCELLATION: AtomicBool = AtomicBool::new(false);
static GAIN_CONTROL: AtomicBool = AtomicBool::new(false);
static STREAM_ATTENUATION: AtomicU32 = AtomicU32::new(0);

fn devices() -> std::sync::MutexGuard<'static, (Option<String>, Option<String>)> {
    DEVICES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
fn stream_devices() -> std::sync::MutexGuard<'static, (Option<String>, Option<String>)> {
    STREAM_DEVICES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Apply audio preferences to running and future calls (and a running mic test).
/// Out-of-range or non-finite volumes are clamped (non-finite ones become 100%).
pub fn set_audio_settings(settings: &AudioSettings) {
    let gain = |value: f32, max: f32| {
        if value.is_finite() {
            value.clamp(0.0, max)
        } else {
            1.0
        }
    };
    let db = if settings.microphone_boost.is_finite() { settings.microphone_boost.clamp(0.0, 24.0) } else { 0.0 };
    BOOST_GAIN.store(10.0f32.powf(db / 20.0).to_bits(), Ordering::Release);
    INPUT_GAIN.store(gain(settings.input_volume, 1.0).to_bits(), Ordering::Release);
    VOICES.store(gain(settings.voices, 1.0).to_bits(), Ordering::Release);
    STREAMS.store(gain(settings.streams, 1.0).to_bits(), Ordering::Release);
    OUTPUT_GAIN.store(gain(settings.output_volume, 2.0).to_bits(), Ordering::Release);
    ISOLATION.store(settings.voice_isolation, Ordering::Release);
    ECHO_CANCELLATION.store(settings.echo_cancellation, Ordering::Release);
    GAIN_CONTROL.store(settings.automatic_gain_control, Ordering::Release);
    LISTEN.store(settings.listen_to_mic, Ordering::Release);
    let sensitivity = if settings.input_sensitivity_db.is_finite() {
        settings.input_sensitivity_db.clamp(-100.0, 0.0).round() as i16
    } else {
        crate::audio::SEND_THRESHOLD_DB
    };
    SENSITIVITY.store(sensitivity, Ordering::Release);
    AUTO_SENSITIVITY.store(settings.automatic_sensitivity, Ordering::Release);
    OPEN_MIC.store(settings.open_mic, Ordering::Release);
    let attenuation = if settings.stream_attenuation.is_finite() {
        settings.stream_attenuation.clamp(0.0, 1.0)
    } else {
        0.0
    };
    STREAM_ATTENUATION.store(attenuation.to_bits(), Ordering::Release);
    let mut chosen = devices();
    let wanted = (settings.input_device.clone(), settings.output_device.clone());
    let mut bumped = false;
    if *chosen != wanted {
        *chosen = wanted;
        bumped = true;
    }
    drop(chosen);
    let mut schosen = stream_devices();
    let swanted = (settings.stream_input_device.clone(), settings.stream_output_device.clone());
    if *schosen != swanted {
        *schosen = swanted;
        bumped = true;
    }
    drop(schosen);
    if bumped {
        DEVICE_REVISION.fetch_add(1, Ordering::AcqRel);
    }
}

/// The preferences currently in effect.
pub fn audio_settings() -> AudioSettings {
    let (input_device, output_device) = devices().clone();
    let (stream_input_device, stream_output_device) = stream_devices().clone();
    AudioSettings {
        input_device,
        output_device,
        stream_output_device,
        stream_input_device,
        input_volume: input_gain(),
        microphone_boost: 20.0 * f32::from_bits(BOOST_GAIN.load(Ordering::Acquire)).log10(),
        output_volume: output_gain(),
        voices: voices(),
        streams: streams(),
        voice_isolation: ISOLATION.load(Ordering::Acquire),
        echo_cancellation: ECHO_CANCELLATION.load(Ordering::Acquire),
        automatic_gain_control: GAIN_CONTROL.load(Ordering::Acquire),
        listen_to_mic: listen_to_mic(),
        input_sensitivity_db: f32::from(send_threshold_db()),
        automatic_sensitivity: AUTO_SENSITIVITY.load(Ordering::Acquire),
        open_mic: open_mic(),
        stream_attenuation: stream_attenuation(),
    }
}

/// How much watched streams are lowered while others talk (`0.0..=1.0`).
pub(crate) fn stream_attenuation() -> f32 {
    f32::from_bits(STREAM_ATTENUATION.load(Ordering::Acquire))
}

/// Automatic input sensitivity in effect: chosen, and Voice Isolation's RNNoise running
/// to detect speech.
pub(crate) fn automatic_sensitivity() -> bool {
    AUTO_SENSITIVITY.load(Ordering::Acquire) && ISOLATION.load(Ordering::Acquire)
}

/// The microphone is sent as it is, without a send gate ("Studio", or Custom
/// without its gate).
pub(crate) fn open_mic() -> bool {
    OPEN_MIC.load(Ordering::Acquire)
}

/// "Video Hardware Acceleration" (on unless turned off).
static VIDEO_HARDWARE: AtomicBool = AtomicBool::new(true);

/// "Video Hardware Acceleration": H.264 encoded and decoded on the GPU. Off, video runs on
/// the CPU instead: a watched 1080p stream then takes about 80 MB less memory (the GPU
/// driver's video device) and about three times the decoding time. Applies to the next
/// stream or camera started or watched.
pub fn set_video_hardware_acceleration(on: bool) {
    VIDEO_HARDWARE.store(on, Ordering::Release);
}

/// Whether "Video Hardware Acceleration" is on.
pub fn video_hardware_acceleration() -> bool {
    VIDEO_HARDWARE.load(Ordering::Acquire)
}

/// Whether the application takes [`crate::PixelLayout::Nv12`].
static NV12: AtomicBool = AtomicBool::new(false);

/// Whether the application shows [`crate::PixelLayout::Nv12`] pictures. Decoded ones are then
/// handed over as they are: turning them into RGBA is most of the work of a watched stream
/// that is decoded on the GPU, and takes nearly three times the memory. Off unless asked for.
pub fn set_takes_nv12(takes: bool) {
    NV12.store(takes, Ordering::Release);
}

pub(crate) fn takes_nv12() -> bool {
    NV12.load(Ordering::Acquire)
}

/// "Fix Frozen Fullscreen Games" (on unless turned off).
static FULLSCREEN_FIX: AtomicBool = AtomicBool::new(true);

/// "Fix Frozen Fullscreen Games" (Windows): while a share's picture is frozen because the
/// game in it took exclusive fullscreen, which Windows can't capture on some PCs, the game's
/// window is made one pixel taller so Windows captures it again. It gets its size back when
/// the share ends or this is turned off. Off, such a game's stream stays frozen.
pub fn set_fullscreen_fix(on: bool) {
    FULLSCREEN_FIX.store(on, Ordering::Release);
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn fullscreen_fix() -> bool {
    FULLSCREEN_FIX.load(Ordering::Acquire)
}

/// Cameras on macOS, which are experimental (off unless turned on).
static MACOS_CAMERAS: AtomicBool = AtomicBool::new(false);

/// macOS: cameras are experimental there and stay hidden (no list, nothing opens) until
/// this turns them on. No effect on other systems, where cameras are always available.
pub fn set_macos_cameras(on: bool) {
    MACOS_CAMERAS.store(on, Ordering::Release);
}

/// Whether cameras may be listed and opened on this system.
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(crate) fn cameras_enabled() -> bool {
    !cfg!(target_os = "macos") || MACOS_CAMERAS.load(Ordering::Acquire)
}

/// Push to Talk: 0 = off (voice activity), 1 = on and the key is up, 2 = held.
static PUSH_TO_TALK: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Input mode: `None` sends while you speak (voice activity); `Some(held)` is Push to
/// Talk, sending everything while the key is held and nothing otherwise. The mic test
/// keeps using the input sensitivity.
pub fn set_push_to_talk(mode: Option<bool>) {
    let value = match mode {
        None => 0,
        Some(false) => 1,
        Some(true) => 2,
    };
    PUSH_TO_TALK.store(value, Ordering::Release);
}

/// How often Push to Mute's shortcut went down or up: odd while it is held. (A count, so
/// the audio worker also notices a press that came and went between two of its looks.)
static HELD_MUTE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Push to Mute: `true` while its shortcut is held. Calls send nothing meanwhile, as
/// while you are muted; nobody is told, as with Discord's.
pub fn set_held_mute(held: bool) {
    let _ = HELD_MUTE.try_update(Ordering::AcqRel, Ordering::Acquire, |turns| (held_at(turns) != held).then_some(turns + 1));
}

/// Whether the shortcut is held after going down or up `turns` times.
pub(crate) fn held_at(turns: u64) -> bool {
    turns % 2 == 1
}

pub(crate) fn held_mute_turns() -> u64 {
    HELD_MUTE.load(Ordering::Acquire)
}

/// The call's send threshold: the input sensitivity, or with Push to Talk a level
/// nothing reaches (key up) or everything does (key held).
pub(crate) fn call_threshold_db() -> i16 {
    match PUSH_TO_TALK.load(Ordering::Acquire) {
        1 => i16::MAX,
        2 => i16::MIN,
        _ => send_threshold_db(),
    }
}

/// The level your own speaking indicator lights up at. With automatic sensitivity whatever
/// the gate let through counts; an open microphone sends all the time, so there it is the
/// level others are shown as speaking at.
pub(crate) fn speaking_threshold_db() -> i16 {
    if push_to_talk_on() {
        call_threshold_db()
    } else if open_mic() {
        crate::activity::SPEAKING_DB
    } else if automatic_sensitivity() {
        -80
    } else {
        call_threshold_db()
    }
}

/// Push to Talk is the input mode (key held or not).
pub(crate) fn push_to_talk_on() -> bool {
    PUSH_TO_TALK.load(Ordering::Acquire) != 0
}

/// The send gate's and the speaking indicator's threshold, in dBFS.
pub(crate) fn send_threshold_db() -> i16 {
    SENSITIVITY.load(Ordering::Acquire)
}

pub(crate) fn listen_to_mic() -> bool {
    LISTEN.load(Ordering::Acquire)
}

pub(crate) fn input_gain() -> f32 {
    f32::from_bits(INPUT_GAIN.load(Ordering::Acquire))
}
pub(crate) fn voices() -> f32 {
    f32::from_bits(VOICES.load(Ordering::Acquire))
}
pub(crate) fn streams() -> f32 {
    f32::from_bits(STREAMS.load(Ordering::Acquire))
}
pub(crate) fn output_gain() -> f32 {
    f32::from_bits(OUTPUT_GAIN.load(Ordering::Acquire))
}
pub(crate) fn device_revision() -> u64 {
    DEVICE_REVISION.load(Ordering::Acquire)
}
/// (microphone, speakers) chosen; `None` is the system default.
pub(crate) fn wanted_devices() -> (Option<String>, Option<String>) {
    devices().clone()
}
/// Separate stream audio input override (`None`: auto-match capture device).
pub(crate) fn wanted_stream_input() -> Option<String> {
    stream_devices().0.clone()
}
/// Separate watched-stream speakers (`None`: follow the call's output device).
pub(crate) fn wanted_stream_output() -> Option<String> {
    stream_devices().1.clone()
}

/// Scale a frame in place (skipped at unity gain).
pub(crate) fn scale(samples: &mut [f32], gain: f32) {
    if gain != 1.0 {
        for sample in samples {
            *sample *= gain;
        }
    }
}

/// Microphone processing before the send gate: echo cancellation (`echo.rs`, about 9 ms of
/// added latency), automatic gain control, "Voice Isolation" (RNNoise at 48 kHz, two 10 ms
/// hops per 20 ms frame, about 10 ms of added latency) and the microphone volume. Each stage
/// only exists while it is on.
#[derive(Default)]
pub(crate) struct Processing {
    echo: Option<Box<crate::echo::Canceller>>,
    agc: Option<crate::agc::Agc>,
    denoiser: Option<Box<nnnoiseless::DenoiseState<'static>>>,
    /// Whether the last frame can open the send gate (None in Studio).
    speech: Option<bool>,
    /// Frames left in which a key strike's ringing can't count as a voice.
    transient: u8,
    /// Running AC noise floor (dBFS, before denoising and AGC) so a steady or slowly
    /// ramping fan—including a tonal motor hum—stays at the floor instead of opening the gate.
    noise_floor_db: Option<f32>,
    /// Consecutive digital-silence frames (<= -90 dBFS): brief zero-padded startup buffers
    /// or dropouts don't collapse `noise_floor_db` to -100 dBFS.
    silent_frames: u8,
    /// Short-term average AC level and consecutive flat-level frames (+/- 2 dB), so a fan
    /// that steps up suddenly mid-call is absorbed into `noise_floor_db` instead of holding
    /// the gate open for seconds.
    level_avg: f32,
    steady_frames: u8,
}
impl Processing {
    /// 20 ms the speakers played: the echo canceller's reference (ignored while it is off).
    pub fn played(&mut self, frame: &Frame) {
        if ECHO_CANCELLATION.load(Ordering::Acquire) {
            self.echo.get_or_insert_default().played(frame);
        }
    }
    /// New devices: a new echo path and delay for the canceller to learn from scratch.
    pub fn reset_echo(&mut self) {
        self.echo = None;
    }
    /// Processes `frame` in place; returns the automatic gain it was raised by (dB), which
    /// the send gate discounts so the input sensitivity keeps meaning the microphone's level.
    pub fn apply(&mut self, frame: &mut Frame) -> f32 {
        // First, as in WebRTC: the gain control and denoiser would change the echo path the
        // canceller learns.
        if ECHO_CANCELLATION.load(Ordering::Acquire) {
            self.echo.get_or_insert_default().capture(frame);
        } else {
            self.echo = None;
        }
        // Before noise suppression, which handles soft speech badly.
        let raised = if GAIN_CONTROL.load(Ordering::Acquire) {
            self.agc.get_or_insert_default().apply(frame)
        } else {
            self.agc = None;
            0.0
        };
        if ISOLATION.load(Ordering::Acquire) {
            const HOP: usize = nnnoiseless::DenoiseState::FRAME_SIZE;
            /// Voice activity threshold for RNNoise's per-hop estimate.
            const VAD_THRESHOLD: f32 = 0.5;
            /// Speech must sit at least this far above the steady background floor (dB).
            const ABOVE_FLOOR_DB: f32 = 5.0;
            let denoiser = self
                .denoiser
                .get_or_insert_with(nnnoiseless::DenoiseState::new);
            // RNNoise works on 16-bit-scaled samples ([-32768, 32767]).
            let mut input = [0.0f32; HOP];
            let mut output = [0.0f32; HOP];
            // Measure before denoising. RNNoise can turn a broadband burst into
            // something narrow enough to resemble a vowel, and its VAD rates steady
            // fan noise high. Track the microphone's AC floor (discounting AGC) so a
            // constant, ramping or stepping fan stays closed while speech opens at once.
            let level = (ac_level_db(frame) - raised).max(-100.0);
            let floor = if level <= -90.0 {
                self.silent_frames = self.silent_frames.saturating_add(1);
                self.steady_frames = 0;
                if self.silent_frames >= 5 { Some(level) } else { self.noise_floor_db }
            } else {
                self.silent_frames = 0;
                if self.noise_floor_db.is_none() {
                    self.level_avg = level;
                    self.steady_frames = 0;
                } else {
                    if (level - self.level_avg).abs() < 2.0 {
                        self.steady_frames = self.steady_frames.saturating_add(1);
                    } else {
                        self.steady_frames = 0;
                    }
                    self.level_avg += 0.15 * (level - self.level_avg);
                }
                let floor_rise = if self.steady_frames >= 40 {
                    1.0
                } else if self.speech == Some(true) {
                    0.02
                } else {
                    0.1
                };
                Some(self.noise_floor_db.map_or(level, |prev| level.min(prev + floor_rise)))
            };
            self.noise_floor_db = floor;
            let above_floor = floor.is_some_and(|floor| level > floor + ABOVE_FLOOR_DB);
            let residual = prediction_error(frame);
            let (crest, low, periodic) = voice_features(frame);
            let mut speech = 0.0f32;
            for hop in frame.chunks_exact_mut(HOP) {
                for (scaled, &sample) in input.iter_mut().zip(hop.iter()) {
                    *scaled = if sample.is_finite() {
                        sample.clamp(-1.0, 1.0) * 32_767.0
                    } else {
                        0.0
                    };
                }
                // (Its voice activity estimate comes with the denoising, at no extra cost.)
                speech = speech.max(denoiser.process_frame(&mut output, &input));
                for (sample, denoised) in hop.iter_mut().zip(output.iter()) {
                    *sample = if denoised.is_finite() {
                        (denoised / 32_767.0).clamp(-1.0, 1.0)
                    } else {
                        0.0
                    };
                }
            }
            // A voice is pitched, mostly below 2 kHz, above the steady background floor,
            // and not a sudden broadband click. Only that opens the gate: RNNoise alone
            // also calls key strikes, breaths and steady fans speech.
            // (Its output is a hop behind its input, so a click's ringing can still
            // resemble a vowel in the next frame.)
            let attack = residual > 0.25 && crest > 0.45;
            let likely = speech.is_finite() && speech >= VAD_THRESHOLD;
            let voiced = likely && above_floor && low > 0.3 && crest < 0.6 && periodic;
            // The hiss of an "s" or "sh" can come 150 ms before its vowel, longer than the
            // gate's lead-in. Unlike clicks and breaths it is steady, predictable and
            // almost all above 4 kHz.
            let sibilant = likely && above_floor && low < 0.15 && crest < 0.45 && residual < 0.05;
            self.speech = Some((voiced || sibilant) && !attack && self.transient <= 1);
            self.transient = if attack { 2 } else { self.transient.saturating_sub(1) };
        } else {
            self.denoiser = None;
            self.speech = None;
            self.transient = 0;
            self.noise_floor_db = None;
            self.silent_frames = 0;
            self.level_avg = 0.0;
            self.steady_frames = 0;
        }
        scale(frame, input_gain());
        let boost = f32::from_bits(BOOST_GAIN.load(Ordering::Acquire));
        if boost > 1.0 {
            for sample in frame {
                *sample = crate::limiter::soft(*sample * boost);
            }
        }
        raised
    }

    /// Use the processing state for this frame, even if the setting changed meanwhile.
    pub fn isolation_speech(&self) -> Option<bool> {
        self.speech
    }
}

/// Energy in the strongest 2.5 ms, low-frequency fraction and pitch evidence.
/// Average groups of twelve samples for a 4 kHz pitch search. Compare both
/// halves' energy together so a dying resonance scores below a steady vowel.
pub(crate) fn voice_features(frame: &Frame) -> (f32, f32, bool) {
    let mut signal = [0.0; 80];
    let mut energy = 0.0;
    let mut strongest = 0.0f32;
    let mut low = 0.0;
    for (block, samples) in frame.as_chunks::<120>().0.iter().enumerate() {
        let mut power = 0.0;
        for (i, group) in samples.as_chunks::<12>().0.iter().enumerate() {
            let mut sum = 0.0;
            for &value in group {
                power += value * value;
                sum += value;
            }
            signal[block * 10 + i] = sum;
            low += sum * sum;
        }
        energy += power;
        strongest = strongest.max(power);
    }
    if !energy.is_finite() || energy <= 1e-12 {
        return (1.0, 0.0, false);
    }
    let periodic = (10..=54).any(|lag| {
        let mut cross = 0.0;
        let mut power = 0.0;
        for (&a, &b) in signal.iter().zip(&signal[lag..]) {
            cross += a * b;
            power += a * a + b * b;
        }
        2.0 * cross > 0.6 * power
    });
    // A thump rings at a pitch, but not a voice's.
    (strongest / energy, low / (12.0 * energy), periodic && !rumble(&signal))
}

/// Whether a frame (at 4 kHz) has more than three times as much energy below some 175 Hz as
/// above. Typing shakes a microphone that stands on the desk, and each thump rings at 60 to
/// 120 Hz: pitched and low like a vowel, and RNNoise calls it speech too. A voice, a deep
/// one as well, has more of its energy in the overtones than that leaves.
fn rumble(signal: &[f32; 80]) -> bool {
    use std::f32::consts::TAU;
    let offset = signal.iter().sum::<f32>() / 80.0;
    // A Hann window, so that a loud 100 Hz doesn't spill over into the rest.
    let windowed: [f32; 80] = std::array::from_fn(|i| (signal[i] - offset) * (0.5 - 0.5 * (TAU * (i as f32 + 0.5) / 80.0).cos()));
    // The energy at 0, 50, 100 and 150 Hz. All but 0 Hz have a mirror image above 2 kHz that
    // the energy of the whole frame includes (Parseval), so they count double.
    let below: f32 = (0..4u8)
        .map(|bin| {
            let (mut re, mut im) = (0.0, 0.0);
            for (i, value) in windowed.iter().enumerate() {
                let (sin, cos) = (TAU * f32::from(bin) * i as f32 / 80.0).sin_cos();
                re += value * cos;
                im += value * sin;
            }
            (re * re + im * im) * if bin == 0 { 1.0 } else { 2.0 }
        })
        .sum();
    let all = 80.0 * windowed.iter().map(|value| value * value).sum::<f32>();
    below > 0.75 * all
}

/// Fraction of the energy left after predicting each sample from the previous
/// two (second-order linear prediction). Broadband noise stays hard to predict
/// even when a gentle low-pass filter gives adjacent samples some correlation.
fn prediction_error(frame: &Frame) -> f32 {
    let mut energy = 0.0;
    let mut lag1 = 0.0;
    let mut lag2 = 0.0;
    let (mut last, mut older) = (0.0, 0.0);
    for &sample in frame {
        energy += sample * sample;
        lag1 += sample * last;
        lag2 += sample * older;
        (last, older) = (sample, last);
    }
    if !energy.is_finite() || energy <= 1e-12 {
        return 1.0;
    }
    // Levinson-Durbin recursion for the two lags.
    let first = lag1 / energy;
    let error = (1.0 - first * first).max(1e-6);
    let second = lag2 / energy - first * first;
    error - second * second / error
}

/// Finite AC RMS level (dBFS) with any DC offset removed, so a sound card's bias doesn't
/// mask quiet pauses when tracking the background floor.
fn ac_level_db(frame: &Frame) -> f32 {
    let mut sum = 0.0f32;
    let mut count = 0usize;
    for &sample in frame {
        if sample.is_finite() {
            sum += sample.clamp(-1.0, 1.0);
            count += 1;
        }
    }
    if count == 0 {
        return -100.0;
    }
    let mean = sum / count as f32;
    let energy: f32 = frame
        .iter()
        .filter(|s| s.is_finite())
        .map(|s| (s.clamp(-1.0, 1.0) - mean).powi(2))
        .sum();
    (10.0 * (energy / count as f32).max(1e-10).log10()).clamp(-100.0, 0.0)
}

/// One microphone or speaker device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioDevice {
    /// Stable identifier to store in [`AudioSettings`] (survives restarts and replugging).
    pub id: String,
    /// The name Windows shows, e.g. "Microphone (fifine Microphone)".
    pub name: String,
}

/// The system's audio devices.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AudioDevices {
    pub inputs: Vec<AudioDevice>,
    pub outputs: Vec<AudioDevice>,
    /// Names of the current system default microphone and speakers.
    pub default_input: Option<String>,
    pub default_output: Option<String>,
}

/// List the active microphones and speakers. Blocking (a few to tens of milliseconds of
/// system calls): call it off the UI thread.
pub fn audio_devices() -> AudioDevices {
    let host = cpal::default_host();
    let name = |device: &cpal::Device| device.description().ok().map(|d| d.name().to_string());
    let mut out = AudioDevices {
        default_input: host.default_input_device().as_ref().and_then(name),
        default_output: host.default_output_device().as_ref().and_then(name),
        ..AudioDevices::default()
    };
    let Ok(all) = host.devices() else {
        return out;
    };
    for device in all.take(128) {
        let (Ok(id), Some(name)) = (device.id(), name(&device)) else {
            continue;
        };
        let entry = AudioDevice {
            id: id.to_string(),
            name,
        };
        // (PulseAudio's "Monitor of …" sources are what the speakers play, not microphones.)
        if device.supports_input() && !(cfg!(target_os = "linux") && entry.id.ends_with(".monitor")) {
            out.inputs.push(entry.clone());
        }
        if device.supports_output() {
            out.outputs.push(entry);
        }
    }
    out
}

/// Voice & Video's "Mic Test": the chosen microphone with the call's processing and send
/// gate, played back on the chosen speakers so you hear what others would. Runs until
/// dropped, or stops by itself once [`MicTest::level_db`] has not been read for two seconds
/// (the settings page closed).
pub struct MicTest {
    audio: crate::audio::Audio,
    failure: std::sync::Arc<std::sync::OnceLock<&'static str>>,
}
impl MicTest {
    pub fn start() -> MicTest {
        let failure: std::sync::Arc<std::sync::OnceLock<&'static str>> = Default::default();
        let failed = failure.clone();
        let audio = crate::audio::Audio::start_test(move |error| {
            let _ = failed.set(error);
        });
        MicTest { audio, failure }
    }
    /// Microphone level after processing, in dBFS (-100 when silent or not open yet).
    pub fn level_db(&self) -> f32 {
        self.audio.test_level()
    }
    /// Still capturing (false after a failure or the idle stop).
    pub fn is_running(&self) -> bool {
        self.failure.get().is_none() && self.audio.running()
    }
    /// Why the test cannot hear anything, if it cannot.
    pub fn problem(&self) -> Option<MicTestProblem> {
        if self.failure.get().is_some() {
            return Some(MicTestProblem::Speakers);
        }
        self.audio.microphone_problem().map(MicTestProblem::Microphone)
    }
}

/// What stops a [`MicTest`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MicTestProblem {
    /// The speakers to play your voice on didn't open.
    Speakers,
    Microphone(crate::MicrophoneProblem),
}

/// The preferences are process-wide: tests that change them take turns.
#[cfg(test)]
pub(crate) fn test_serial() -> std::sync::MutexGuard<'static, ()> {
    static SERIAL: Mutex<()> = Mutex::new(());
    SERIAL.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_boost_counts_for_the_gate_and_limits_peaks() {
        let _serial = test_serial();
        let mut processing = Processing::default();
        let mut frame = [0.01; 960];
        let before = crate::activity::level_db(&frame);
        set_audio_settings(&AudioSettings {
            microphone_boost: 12.0, automatic_gain_control: false, echo_cancellation: false,
            voice_isolation: false, ..Default::default()
        });
        assert_eq!(processing.apply(&mut frame), 0.0);
        assert!((crate::activity::level_db(&frame) - before - 12.0).abs() < 0.01);
        frame.fill(-0.9);
        processing.apply(&mut frame);
        assert!(frame.iter().all(|s| *s > -1.0 && *s < -0.9));
        set_audio_settings(&AudioSettings::default());
    }

    #[test]
    fn preferences_round_trip_and_clamp() {
        let _serial = test_serial();
        let before = device_revision();
        set_audio_settings(&AudioSettings {
            input_device: Some("wasapi:mic".into()),
            output_device: None,
            input_volume: 3.0,
            microphone_boost: 32.0,
            output_volume: f32::NAN,
            voices: 0.75,
            streams: -1.0,
            voice_isolation: true,
            echo_cancellation: true,
            automatic_gain_control: true,
            listen_to_mic: true,
            input_sensitivity_db: -200.0,
            automatic_sensitivity: true,
            open_mic: true,
            stream_attenuation: 7.0,
            stream_output_device: None,
            stream_input_device: None,
        });
        let now = audio_settings();
        assert!((now.microphone_boost - 24.0).abs() < 0.001);
        assert_eq!((now.voices, now.streams), (0.75, 0.0));
        assert!(now.listen_to_mic && now.echo_cancellation);
        assert_eq!(now.input_sensitivity_db, -100.0);
        assert_eq!(now.input_device.as_deref(), Some("wasapi:mic"));
        assert_eq!((now.input_volume, now.output_volume), (1.0, 1.0));
        assert!(now.voice_isolation && now.automatic_gain_control && now.automatic_sensitivity);
        assert!(automatic_sensitivity(), "with Voice Isolation on");
        assert!(now.open_mic);
        assert_eq!(now.stream_attenuation, 1.0);
        assert!(device_revision() > before);
        // Changing only volumes keeps the device revision (no device reopen).
        let revision = device_revision();
        set_audio_settings(&AudioSettings {
            output_volume: 1.5,
            ..now.clone()
        });
        assert_eq!(device_revision(), revision);
        assert_eq!(output_gain(), 1.5);
        set_audio_settings(&AudioSettings::default());
    }

    #[test]
    fn an_open_mic_lights_up_like_others_and_yields_to_push_to_talk() {
        let _serial = test_serial();
        set_audio_settings(&AudioSettings { open_mic: true, input_sensitivity_db: -20.0, ..AudioSettings::default() });
        assert_eq!(speaking_threshold_db(), -45, "not the input sensitivity, which it ignores");
        set_push_to_talk(Some(false));
        assert_eq!(speaking_threshold_db(), i16::MAX);
        set_push_to_talk(Some(true));
        assert_eq!(speaking_threshold_db(), i16::MIN);
        set_push_to_talk(None);
        set_audio_settings(&AudioSettings { input_sensitivity_db: -20.0, ..AudioSettings::default() });
        assert_eq!(speaking_threshold_db(), -20);
        set_audio_settings(&AudioSettings::default());
    }

    /// A key strike every 300 ms, or low-pass noise swelling with each breath.
    fn noise(clicks: bool, filtered: bool) -> impl FnMut(usize) -> f32 {
        let mut seed = 1u32;
        let (mut first, mut second, mut bass) = (0.0, 0.0, 0.0);
        move |i| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let white = seed as i32 as f32 / i32::MAX as f32;
            first += 0.24 * (white - first);
            second += 0.24 * (first - second);
            bass += 0.02 * (second - bass);
            if clicks && filtered {
                let t = (i % 7900) as f32 / 48_000.0;
                let phase = t * std::f32::consts::TAU;
                let ring = (1300.0 * phase).sin() + (3100.0 * phase).sin() + (5600.0 * phase).sin();
                0.1 * ring * (-t / 0.003).exp() + 0.2 * white * (-t / 0.001).exp()
            } else if clicks {
                white * 0.6 * (-((i % 14_400) as f32) / 150.0).exp()
            } else {
                let band = if filtered { second - bass } else { first };
                band * 0.12 * (1.0 - (i as f32 * std::f32::consts::TAU / 72_000.0).cos())
            }
        }
    }

    #[test]
    fn isolation_rejects_clicks_and_breaths_above_manual_sensitivity() {
        let _serial = test_serial();
        ISOLATION.store(true, Ordering::Release);
        GAIN_CONTROL.store(true, Ordering::Release);
        for (clicks, filtered) in [(true, false), (false, false), (true, true), (false, true)] {
            let mut sample = noise(clicks, filtered);
            let mut processing = Processing::default();
            let mut gates = [crate::activity::InputGate::default(), crate::activity::InputGate::default()];
            let mut energy = [0.0f32; 2];
            for n in 0..150 {
                let mut frame = std::array::from_fn(|i| sample(n * 960 + i));
                let threshold = -55 + processing.apply(&mut frame).round() as i16;
                for (i, gate) in gates.iter_mut().enumerate() {
                    let mut out = frame;
                    let speech = if i == 0 { None } else { processing.isolation_speech() };
                    gate.apply(&mut out, Some(threshold), speech);
                    for sent in gate.take_lead().iter().chain([&out]) {
                        energy[i] += sent.iter().map(|s| s * s).sum::<f32>();
                    }
                }
            }
            assert!(energy[0] > 0.0 && energy[1] < energy[0] * 0.01,
                "clicks={clicks}, filtered={filtered}, energy before and after: {energy:?}");
        }
        GAIN_CONTROL.store(false, Ordering::Release);
        ISOLATION.store(false, Ordering::Release);
    }

    #[test]
    fn isolation_keeps_noise_onset_before_a_voiced_harmonic() {
        let _serial = test_serial();
        ISOLATION.store(true, Ordering::Release);
        let mut processing = Processing::default();
        let mut gate = crate::activity::InputGate::default();
        let mut seed = 3u32;
        let mut onset = std::array::from_fn(|_| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            seed as i32 as f32 / i32::MAX as f32 * 0.04
        });
        processing.apply(&mut onset);
        let mut sent = gate.apply(&mut onset, Some(-55), processing.isolation_speech());
        let mut voiced = 0;
        for n in 0..10 {
            let mut frame = std::array::from_fn(|i| {
                let phase = (n * 960 + i) as f32 * std::f32::consts::TAU * 175.0 / 48_000.0;
                0.1 * (phase.sin() + 0.5 * (2.0 * phase).sin() + 0.3 * (3.0 * phase).sin())
            });
            processing.apply(&mut frame);
            if gate.apply(&mut frame, Some(-55), processing.isolation_speech()) {
                voiced += 1;
            }
            if n == 0 {
                sent |= gate.take_lead().iter().any(|lead| crate::activity::level_db(lead) > -90.0);
            }
        }
        ISOLATION.store(false, Ordering::Release);
        assert!(sent && voiced >= 9, "onset sent: {sent}, voiced frames: {voiced}");
    }

    /// Frames of three seconds the gate would open on (Voice Isolation's verdict).
    fn speech_frames(mut sample: impl FnMut(usize) -> f32) -> usize {
        let _serial = test_serial();
        ISOLATION.store(true, Ordering::Release);
        let mut processing = Processing::default();
        let mut seed = 1u32;
        let count = (0..150)
            .filter(|n| {
                let mut frame: Frame = std::array::from_fn(|i| {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    // A quiet room, at about -65 dBFS.
                    sample(n * 960 + i) + seed as i32 as f32 / i32::MAX as f32 * 0.001
                });
                processing.apply(&mut frame);
                processing.isolation_speech() == Some(true)
            })
            .count();
        ISOLATION.store(false, Ordering::Release);
        count
    }

    /// Typing on a desk the microphone stands on: each stroke is a thump at some 90 Hz that
    /// rings for a while, pitched and low like a voice, but with next to nothing above it.
    #[test]
    fn typing_that_shakes_the_desk_is_not_speech() {
        let frames = speech_frames(|i| {
            let t = (i % 8_160) as f32 / 48_000.0;
            let phase = t * std::f32::consts::TAU;
            0.08 * (92.0 * phase).sin() * (-t / 0.06).exp() + 0.004 * (184.0 * phase).sin() * (-t / 0.03).exp()
        });
        assert!(frames <= 3, "thumps taken for a voice in {frames} of 150 frames");
    }

    /// Vowels of 240 ms with pauses of 60 ms, by a deep voice (90 Hz, its strongest part).
    fn deep_voice(i: usize) -> f32 {
        let t = i as f32 / 48_000.0;
        let phase = t * std::f32::consts::TAU * 90.0;
        let vowel = if t % 0.3 < 0.24 { 1.0 } else { 0.0 };
        let overtones = [1.0, 0.7, 0.6, 0.5, 0.5, 0.4, 0.3, 0.2, 0.1, 0.1];
        0.05 * vowel * overtones.iter().zip(1u8..).map(|(level, n)| level * (f32::from(n) * phase).sin()).sum::<f32>()
    }

    #[test]
    fn a_deep_voice_is_speech() {
        let frames = speech_frames(deep_voice);
        assert!(frames >= 100, "a voice in only {frames} of 150 frames");
    }

    /// Some sound cards add a constant offset. It is no sound, so it doesn't make a voice a thump.
    #[test]
    fn a_voice_on_an_offset_is_speech() {
        let frames = speech_frames(|i| deep_voice(i) + 0.1);
        assert!(frames >= 100, "a voice in only {frames} of 150 frames");
    }

    #[test]
    fn white_noise_is_not_speech() {
        let _serial = test_serial();
        let mut processing = Processing::default();
        ISOLATION.store(true, Ordering::Release);
        // Fresh white noise each frame: RNNoise denoises it and doesn't call it speech.
        let mut seed = 1u32;
        for _ in 0..50 {
            let mut frame: Frame = std::array::from_fn(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed >> 8) as f32 / 16_777_216.0 * 0.1 - 0.05
            });
            processing.apply(&mut frame);
        }
        assert!(processing.isolation_speech() == Some(false), "steady noise isn't speech");
        ISOLATION.store(false, Ordering::Release);
    }

    /// Broadband + 400 Hz low-pass fan noise, optionally with a tonal motor hum and overtones.
    fn fan_noise(level_db: f32, hum_hz: f32, hum_ratio: f32) -> impl FnMut(usize) -> f32 {
        let amp = 10f32.powf(level_db / 20.0);
        let mut seed = 1u32;
        let mut lp = 0.0f32;
        move |i| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let w = seed as i32 as f32 / i32::MAX as f32;
            lp += 0.05 * (w - lp);
            let hum = if hum_hz > 0.0 {
                let p = std::f32::consts::TAU * hum_hz * i as f32 / 48_000.0;
                hum_ratio * (p.sin() + 0.35 * (2.0 * p).sin() + 0.15 * (3.0 * p).sin())
            } else {
                0.0
            };
            amp * (0.6 * w + 1.8 * lp + hum)
        }
    }

    #[test]
    fn a_steady_or_tonal_fan_is_not_speech() {
        let _serial = test_serial();
        for (level_db, hum_hz, hum_ratio, agc_on, leading_zeros) in [
            (-45.0, 0.0, 0.0, false, 0usize),
            (-30.0, 0.0, 0.0, false, 0),
            (-45.0, 180.0, 0.5, false, 0),
            (-35.0, 180.0, 0.5, true, 0),
            (-45.0, 220.0, 0.4, true, 0),
            (-30.0, 220.0, 0.4, true, 3),
            (-35.0, 250.0, 0.3, true, 0),
        ] {
            ISOLATION.store(true, Ordering::Release);
            GAIN_CONTROL.store(agc_on, Ordering::Release);
            ECHO_CANCELLATION.store(false, Ordering::Release);
            let mut processing = Processing::default();
            let mut gate = crate::activity::InputGate::default();
            let mut fan = fan_noise(level_db, hum_hz, hum_ratio);
            let mut speech_true = 0usize;
            let mut gate_open = 0usize;
            let mut max_agc = 0.0f32;
            for n in 0..(500 + leading_zeros) {
                let mut frame: Frame = if n < leading_zeros {
                    [0.0; 960]
                } else {
                    std::array::from_fn(|i| fan(n * 960 + i))
                };
                max_agc = max_agc.max(processing.apply(&mut frame));
                if processing.isolation_speech() == Some(true) {
                    speech_true += 1;
                }
                if gate.apply(&mut frame, Some(-80), processing.isolation_speech()) {
                    gate_open += 1;
                }
            }
            assert_eq!(
                (speech_true, gate_open),
                (0, 0),
                "fan ({level_db} dB, {hum_hz} Hz, agc={agc_on}) opened the gate: speech={speech_true}, open={gate_open}",
            );
            assert!(max_agc < 1.0, "fan ({level_db} dB, {hum_hz} Hz) raised AGC by {max_agc} dB");
        }
        // A fan ramping smoothly up from a quiet room stays below the speech gate too.
        ISOLATION.store(true, Ordering::Release);
        GAIN_CONTROL.store(true, Ordering::Release);
        let mut processing = Processing::default();
        let mut gate = crate::activity::InputGate::default();
        let mut fan = fan_noise(0.0, 200.0, 0.4);
        let mut open = 0usize;
        let mut max_agc = 0.0f32;
        for n in 0..600 {
            let db = if n < 100 {
                -65.0
            } else if n < 500 {
                -65.0 + 30.0 * (n - 100) as f32 / 400.0
            } else {
                -35.0
            };
            let gain = 10f32.powf(db / 20.0);
            let mut frame: Frame = std::array::from_fn(|i| fan(n * 960 + i) * gain);
            max_agc = max_agc.max(processing.apply(&mut frame));
            if gate.apply(&mut frame, Some(-80), processing.isolation_speech()) {
                open += 1;
            }
        }
        ISOLATION.store(false, Ordering::Release);
        GAIN_CONTROL.store(false, Ordering::Release);
        assert_eq!(open, 0, "ramping fan opened the gate in {open} of 600 frames");
        assert!(max_agc < 1.0, "ramping fan raised AGC by {max_agc} dB");
    }

    #[test]
    fn a_voice_over_a_tonal_fan_opens_and_closes_without_buildup() {
        let _serial = test_serial();
        ISOLATION.store(true, Ordering::Release);
        GAIN_CONTROL.store(true, Ordering::Release);
        ECHO_CANCELLATION.store(true, Ordering::Release);
        let mut processing = Processing::default();
        let mut gate = crate::activity::InputGate::default();
        let mut fan = fan_noise(-40.0, 220.0, 0.4);
        let mut ring = std::collections::VecDeque::from([[0.0; 960]; 10]);
        let (mut pre_open, mut voice_open, mut post_open) = (0usize, 0usize, 0usize);
        for n in 0..450 {
            let played = ring.pop_front().unwrap();
            processing.played(&played);
            let speaking = (150..300).contains(&n);
            let mut frame: Frame = std::array::from_fn(|i| {
                let idx = n * 960 + i;
                let voice = if speaking { deep_voice(idx) } else { 0.0 };
                (fan(idx) + voice + 0.1 * played[i]).clamp(-1.0, 1.0)
            });
            processing.apply(&mut frame);
            let open = gate.apply(&mut frame, Some(-80), processing.isolation_speech());
            if open {
                if n < 150 {
                    pre_open += 1;
                } else if n < 300 {
                    voice_open += 1;
                } else if n >= 315 {
                    post_open += 1;
                }
                ring.push_back(frame);
            } else {
                ring.push_back([0.0; 960]);
            }
        }
        ISOLATION.store(false, Ordering::Release);
        GAIN_CONTROL.store(false, Ordering::Release);
        ECHO_CANCELLATION.store(false, Ordering::Release);
        assert_eq!(pre_open, 0, "fan before speech opened the gate in {pre_open} frames");
        assert!(voice_open >= 100, "voice over fan opened only {voice_open} of 150 frames");
        assert_eq!(post_open, 0, "fan after speech kept the gate open in {post_open} frames");
    }

    #[test]
    fn dropouts_wobble_inverted_array_and_non_finite_samples_stay_safe() {
        let _serial = test_serial();
        ISOLATION.store(true, Ordering::Release);
        GAIN_CONTROL.store(true, Ordering::Release);
        ECHO_CANCELLATION.store(false, Ordering::Release);

        // 1. Mid-call 60 ms digital-zero dropout during a steady tonal fan must not collapse
        // the floor and trigger false opens or AGC pumping.
        {
            let mut processing = Processing::default();
            let mut gate = crate::activity::InputGate::default();
            let mut fan = fan_noise(-35.0, 220.0, 0.4);
            let (mut open, mut max_agc) = (0usize, 0.0f32);
            for n in 0..300 {
                let mut frame: Frame = if (100..103).contains(&n) {
                    [0.0; 960]
                } else {
                    std::array::from_fn(|i| fan(n * 960 + i))
                };
                max_agc = max_agc.max(processing.apply(&mut frame));
                if gate.apply(&mut frame, Some(-80), processing.isolation_speech()) {
                    open += 1;
                }
            }
            assert_eq!(open, 0, "mid-call dropout reopened gate on fan ({open} frames)");
            assert!(max_agc < 1.0, "mid-call dropout raised AGC by {max_agc} dB");
        }

        // 2. +/- 3 dB turbulent airflow wobble on a tonal fan stays closed.
        {
            let mut processing = Processing::default();
            let mut gate = crate::activity::InputGate::default();
            let mut fan = fan_noise(-38.0, 220.0, 0.4);
            let (mut open, mut max_agc) = (0usize, 0.0f32);
            for n in 0..500 {
                let gain = 10f32.powf((3.0 * (std::f32::consts::TAU * 0.6 * n as f32 * 0.02).sin()) / 20.0);
                let mut frame: Frame = std::array::from_fn(|i| (fan(n * 960 + i) * gain).clamp(-1.0, 1.0));
                max_agc = max_agc.max(processing.apply(&mut frame));
                if gate.apply(&mut frame, Some(-80), processing.isolation_speech()) {
                    open += 1;
                }
            }
            assert_eq!(open, 0, "wobbling fan opened gate ({open} frames)");
            assert!(max_agc < 1.0, "wobbling fan raised AGC by {max_agc} dB");
        }

        // 3. Inverted 2-channel mic array through Downmix (+26 dB jump at 100 ms when the
        // opposing channel is dropped) settles and closes cleanly instead of staying open.
        {
            let mut mix = crate::mic::Downmix::new(2, 48_000);
            let mut processing = Processing::default();
            let mut gate = crate::activity::InputGate::default();
            let mut fan = fan_noise(-38.0, 220.0, 0.4);
            let mut late_open = 0usize;
            for n in 0..250 {
                let mut frame: Frame = std::array::from_fn(|i| {
                    let x = fan(n * 960 + i);
                    mix.mix(&[x, -x * 0.9])
                });
                processing.apply(&mut frame);
                if gate.apply(&mut frame, Some(-80), processing.isolation_speech()) && n >= 100 {
                    late_open += 1;
                }
            }
            assert_eq!(late_open, 0, "inverted 2-channel array stayed open after settling ({late_open} frames)");
        }

        // 4. Non-finite samples are sanitised before RNNoise (no panic/NaN propagation),
        // and turning Voice Isolation off resets the floor state cleanly.
        {
            let mut processing = Processing::default();
            let mut bad = [f32::NAN; 960];
            bad[0] = f32::INFINITY;
            bad[1] = f32::NEG_INFINITY;
            processing.apply(&mut bad);
            assert!(bad.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
            ISOLATION.store(false, Ordering::Release);
            processing.apply(&mut [0.0; 960]);
            assert!(processing.noise_floor_db.is_none() && processing.silent_frames == 0 && processing.steady_frames == 0);
        }

        ISOLATION.store(false, Ordering::Release);
        GAIN_CONTROL.store(false, Ordering::Release);
    }

    #[test]
    fn processing_scales_and_denoises_finitely() {
        let _serial = test_serial();
        let mut processing = Processing::default();
        INPUT_GAIN.store(0.5f32.to_bits(), Ordering::Release);
        let mut frame = [0.4f32; 960];
        processing.apply(&mut frame);
        assert!(frame.iter().all(|s| (*s - 0.2).abs() < 1e-6));
        ISOLATION.store(true, Ordering::Release);
        let mut noisy: Frame = std::array::from_fn(|i| ((i * 7919) % 200) as f32 / 1000.0 - 0.1);
        for _ in 0..10 {
            processing.apply(&mut noisy);
        }
        assert!(noisy.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
        assert!(processing.denoiser.is_some());
        ISOLATION.store(false, Ordering::Release);
        processing.apply(&mut noisy);
        assert!(processing.denoiser.is_none(), "Studio frees the denoiser");
        assert!(processing.isolation_speech().is_none() && !automatic_sensitivity(), "nothing detects speech without it");
        INPUT_GAIN.store(1.0f32.to_bits(), Ordering::Release);
    }

    #[test]
    fn echo_is_cancelled_first_and_freed_when_off() {
        let _serial = test_serial();
        let (far, echo) = crate::echo::test_call(3, 60);
        let frame = |samples: &[f32], k: usize| -> Frame { samples[k * 960..(k + 1) * 960].try_into().unwrap() };
        let mut processing = Processing::default();
        // Off: nothing is kept for the speakers' audio, and the echo goes through.
        processing.played(&frame(&far, 0));
        assert!(processing.echo.is_none());
        ECHO_CANCELLATION.store(true, Ordering::Release);
        let (mut heard, mut cleaned) = (0.0f64, 0.0f64);
        for k in 0..far.len() / 960 {
            processing.played(&frame(&far, k));
            let mut mic = frame(&echo, k);
            processing.apply(&mut mic);
            if k >= 100 {
                heard += frame(&echo, k).iter().map(|s| f64::from(*s).powi(2)).sum::<f64>();
                cleaned += mic.iter().map(|s| f64::from(*s).powi(2)).sum::<f64>();
            }
        }
        assert!(10.0 * (heard / cleaned).log10() > 25.0, "the echo should be gone after two seconds");
        // A new device starts the canceller over; turning it off frees it.
        processing.reset_echo();
        assert!(processing.echo.is_none());
        processing.played(&frame(&far, 0));
        assert!(processing.echo.is_some());
        ECHO_CANCELLATION.store(false, Ordering::Release);
        let mut mic = frame(&echo, 0);
        processing.apply(&mut mic);
        assert!(processing.echo.is_none());
        assert_eq!(mic, frame(&echo, 0), "off leaves the microphone as it is");
    }

    /// This machine's device list as RustCord sees it:
    /// `cargo test -p voice --lib -- --ignored --nocapture list_devices`.
    #[test]
    #[ignore]
    fn list_devices() {
        let start = std::time::Instant::now();
        let devices = audio_devices();
        println!("listed in {:?}", start.elapsed());
        println!("default input: {:?}", devices.default_input);
        println!("default output: {:?}", devices.default_output);
        for (kind, list) in [("input", &devices.inputs), ("output", &devices.outputs)] {
            for device in list {
                println!("{kind}: {} [{}]", device.name, device.id);
            }
        }
    }

    /// CPU cost of Voice Isolation: `cargo test -p voice --release -- --ignored --nocapture rnnoise_cost`.
    #[test]
    #[ignore]
    fn rnnoise_cost() {
        let _serial = test_serial();
        ISOLATION.store(true, Ordering::Release);
        let mut processing = Processing::default();
        // A tone over noise, fresh each frame (silence would take RNNoise's shortcut).
        let input: Frame = std::array::from_fn(|i| (i as f32 * 0.05).sin() * 0.2 + ((i * 7919) % 200) as f32 / 4000.0);
        let frames = 500; // 10 s of audio
        let start = std::time::Instant::now();
        for _ in 0..frames {
            let mut frame = input;
            processing.apply(&mut frame);
        }
        let per_frame = start.elapsed() / frames;
        ISOLATION.store(false, Ordering::Release);
        println!("RNNoise: {per_frame:?} per 20 ms frame = {:.2}% of one core", per_frame.as_secs_f64() / 0.02 * 100.0);
    }

    /// CPU cost of Echo Cancellation (the played audio and the microphone, while the far end
    /// talks): `cargo test -p voice --release -- --ignored --nocapture echo_cancellation_cost`.
    #[test]
    #[ignore]
    fn echo_cancellation_cost() {
        let _serial = test_serial();
        ECHO_CANCELLATION.store(true, Ordering::Release);
        let mut processing = Processing::default();
        let (far, echo) = crate::echo::test_call(10, 80);
        let frames: Vec<(Frame, Frame)> = (0..far.len() / 960)
            .map(|k| {
                let range = k * 960..(k + 1) * 960;
                (far[range.clone()].try_into().unwrap(), echo[range].try_into().unwrap())
            })
            .collect();
        let start = std::time::Instant::now();
        for (played, heard) in &frames {
            processing.played(played);
            let mut frame = *heard;
            processing.apply(&mut frame);
        }
        let per_frame = start.elapsed() / frames.len() as u32;
        ECHO_CANCELLATION.store(false, Ordering::Release);
        println!("Echo cancellation: {per_frame:?} per 20 ms frame = {:.2}% of one core", per_frame.as_secs_f64() / 0.02 * 100.0);
    }
}
