// Adapted from Serein (https://github.com/ViceVerse-cz/Serein) at commit a0e72cc,
// files `crates/discord-voice/src/audio.rs` and `crates/platform/src/audio.rs`.
// Copyright (c) 2026 Serein contributors. Licensed under MIT OR Apache-2.0; RustCord's
// modifications are under the same terms. See crates/voice/NOTICE.md.
//
// RustCord changes: the system default devices (followed when they change) or the devices
// chosen in settings (`settings.rs`), microphone/speaker volume and RNNoise "Voice
// Isolation" from those settings, echo cancellation fed with what the speakers played
// (`echo.rs`), a loopback mic test, no preview, a fixed energy gate for sending, and
// automatic gain control (`agc.rs`).
//! Microphone capture and speaker playback on the chosen or system default devices.
//!
//! Devices open only once the call is secured. CPAL callbacks use preallocated
//! lock-free rings; the gate, processing, codecs and channels stay on the worker thread.
use crate::{Frame, Stereo, both};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};

/// Energy gate for sending: frames quieter than this (dBFS RMS, 3 dB hysteresis and a
/// 200 ms release) are not transmitted. Serein's "Voice Isolation" profile uses -55 dBFS.
/// This is the default; `settings::send_threshold_db` is the level in effect.
pub(crate) const SEND_THRESHOLD_DB: i16 = -55;

/// Frames (20 ms each) every queue between the devices and the media loop holds: 320 ms,
/// so a thread that wakes late under load catches up instead of losing speech.
pub(crate) const QUEUE: usize = 16;
/// Speech starts playing once this many frames wait, so the next late frame (up to 20 ms)
/// does not become a gap. A device that asks for more than one frame at once needs more
/// (`Playback::cushion`), up to `CUSHION_MAX`.
const CUSHION: usize = 2;
const CUSHION_MAX: usize = 8;
/// Above this many waiting frames, quiet frames are skipped to shed the delay a catch-up
/// left behind; above `TRIM_ALWAYS` any frame is.
const TRIM_QUIET: usize = 4;
const TRIM_ALWAYS: usize = 12;

/// The running call's processed microphone level (dBFS as f32 bits), for the in-call
/// "Input Level" meter. -100 while no call captures (muted, closed or not in a call).
static CALL_INPUT_LEVEL: AtomicU32 = AtomicU32::new(0xC2C8_0000); // -100.0f32

/// The running call's microphone level after processing, in dBFS (-100 when silent).
pub fn call_input_level_db() -> f32 {
    f32::from_bits(CALL_INPUT_LEVEL.load(Ordering::Relaxed))
}

/// Why the running call has no microphone (a `MicrophoneProblem`), 0 while it has one.
static CALL_MICROPHONE: AtomicU8 = AtomicU8::new(0);

/// Why the others in the running call can't hear you, when the microphone is to blame.
pub fn call_microphone_problem() -> Option<MicrophoneProblem> {
    MicrophoneProblem::from_code(CALL_MICROPHONE.load(Ordering::Relaxed))
}

/// Six seconds of reopen attempts before the person is told that a call has no sound (the
/// mic test ends there). A missing device never ends a call: a headset can sleep or switch
/// Bluetooth profiles for minutes, and the person stays in the channel.
const MAX_RECOVERY_ATTEMPTS: u8 = 24;
const RECOVERY_DELAY: Duration = Duration::from_millis(250);
/// How long a live call waits between attempts while its devices stay away.
const RECOVERY_PATIENCE: Duration = Duration::from_secs(5);

pub(crate) struct Gate {
    ready: AtomicBool,
    muted: AtomicBool,
    /// Push to Mute's shortcut is held.
    held_mute: AtomicBool,
    deafened: AtomicBool,
    stopped: AtomicBool,
    failed_revision: AtomicU64,
    /// The last revision whose speaker stream asked for sound: one can open and still
    /// fail to start.
    played_revision: AtomicU64,
    input_failed_revision: AtomicU64,
    /// Why it failed (a `MicrophoneProblem`, 0: it stopped by itself).
    input_problem: AtomicU8,
    input_callbacks: AtomicU64,
    output_callbacks: AtomicU64,
    revision: AtomicU64,
    acknowledged_revision: AtomicU64,
    /// Bumped when the microphone gate changes; only capture drops partial PCM.
    capture_generation: AtomicU64,
    /// Bumped when the speaker gate changes; only playback drops queued audio.
    playback_generation: AtomicU64,
    /// Discard queued microphone frames and restart the send gate on the worker.
    flush: AtomicBool,
    /// Mic test: processed microphone level (dBFS as f32 bits), and how often it was read.
    level: AtomicU32,
    level_reads: AtomicU64,
    /// Which microphone a call uses (none for the mic test).
    microphone: Option<crate::call_microphone::Input>,
}
impl Default for Gate {
    fn default() -> Self {
        Self {
            ready: AtomicBool::new(false),
            muted: AtomicBool::new(false),
            held_mute: AtomicBool::new(false),
            deafened: AtomicBool::new(false),
            stopped: AtomicBool::new(false),
            failed_revision: AtomicU64::new(0),
            played_revision: AtomicU64::new(0),
            input_failed_revision: AtomicU64::new(0),
            input_problem: AtomicU8::new(0),
            input_callbacks: AtomicU64::new(0),
            output_callbacks: AtomicU64::new(0),
            revision: AtomicU64::new(1),
            acknowledged_revision: AtomicU64::new(0),
            capture_generation: AtomicU64::new(0),
            playback_generation: AtomicU64::new(0),
            flush: AtomicBool::new(false),
            level: AtomicU32::new((-100.0f32).to_bits()),
            level_reads: AtomicU64::new(0),
            microphone: None,
        }
    }
}
impl Gate {
    fn is_ready(&self) -> bool {
        let revision = self.revision.load(Ordering::Acquire);
        self.ready.load(Ordering::Acquire)
            && !self.stopped.load(Ordering::Acquire)
            && self.failed_revision.load(Ordering::Acquire) != revision
            && self.acknowledged_revision.load(Ordering::Acquire) == revision
    }
    fn acknowledge(&self, revision: u64) -> bool {
        if self.revision.load(Ordering::Acquire) != revision
            || !self.ready.load(Ordering::Acquire)
            || self.stopped.load(Ordering::Acquire)
        {
            return false;
        }
        self.acknowledged_revision
            .store(revision, Ordering::Release);
        self.is_ready()
    }
    fn capture(&self) -> bool {
        self.is_ready()
            && self.input_failed_revision.load(Ordering::Acquire)
                != self.revision.load(Ordering::Acquire)
            && !self.muted.load(Ordering::Acquire)
            && !self.held_mute.load(Ordering::Acquire)
            && !self.stopped.load(Ordering::Acquire)
    }
    /// Push to Mute's shortcut went down or up. Like your own mute it closes the
    /// microphone itself, not only what is sent: otherwise the send gate's lead-in and the
    /// voice effects' echo would play what they picked up meanwhile once it is let go.
    fn hold_mute(&self, held: bool) {
        self.close_microphone(&self.held_mute, held);
    }
    /// Closes the microphone by one of its switches, or opens it again: without what was
    /// picked up before (the generation goes up first, see `Capture::process`).
    fn close_microphone(&self, switch: &AtomicBool, closed: bool) {
        self.capture_generation.fetch_add(1, Ordering::AcqRel);
        switch.store(closed, Ordering::Release);
        if !closed {
            self.flush.store(true, Ordering::Release);
        }
    }
    fn playback(&self) -> bool {
        self.is_ready()
            && !self.deafened.load(Ordering::Acquire)
            && !self.stopped.load(Ordering::Acquire)
    }
    fn no_microphone(&self, revision: u64, problem: MicrophoneProblem) {
        self.input_problem.store(problem as u8, Ordering::Release);
        self.input_failed_revision
            .fetch_max(revision, Ordering::AcqRel);
    }
    /// The microphone `id` is the call's from now on.
    fn uses_microphone(&self, id: Option<&str>) {
        if let Some(call) = &self.microphone {
            call.uses(id);
        }
    }
    fn microphone_problem(&self) -> MicrophoneProblem {
        MicrophoneProblem::from_code(self.input_problem.load(Ordering::Acquire))
            .unwrap_or(MicrophoneProblem::Failed)
    }
}

/// The audio worker of one call. Dropping it closes the devices.
pub(crate) struct Audio {
    gate: Arc<Gate>,
    thread: std::thread::Thread,
    /// Soundboard sounds for the microphone (`mic_sound.rs`).
    sounds: std::sync::Mutex<crate::mic_sound::Sender>,
}
impl Audio {
    /// Start the device worker. Devices stay closed until `set_ready(true)`.
    /// `fail` is called once if the devices don't open; they are tried again until they do.
    pub fn start(
        capture: mpsc::SyncSender<Frame>,
        playback: mpsc::Receiver<Stereo>,
        fail: impl Fn(&'static str) + Send + 'static,
    ) -> Result<Self, &'static str> {
        Self::spawn(capture, playback, false, fail)
    }
    /// The settings page's mic test: microphone, processing and send gate straight to the
    /// speakers, devices open at once. Stops itself when `test_level` goes unread for 2 s.
    pub fn start_test(fail: impl Fn(&'static str) + Send + 'static) -> Self {
        let (capture, _) = mpsc::sync_channel(1);
        let (_, playback) = mpsc::sync_channel(1);
        match Self::spawn(capture, playback, true, fail) {
            Ok(audio) => {
                audio.set_ready(true);
                audio
            }
            Err(_) => {
                let gate = Gate::default();
                gate.stopped.store(true, Ordering::Release);
                Self {
                    gate: Arc::new(gate),
                    thread: std::thread::current(),
                    sounds: std::sync::Mutex::new(crate::mic_sound::channel().0),
                }
            }
        }
    }
    fn spawn(
        capture: mpsc::SyncSender<Frame>,
        playback: mpsc::Receiver<Stereo>,
        loopback: bool,
        fail: impl Fn(&'static str) + Send + 'static,
    ) -> Result<Self, &'static str> {
        let gate = Arc::new(Gate {
            microphone: (!loopback).then(crate::call_microphone::Input::microphone),
            ..Default::default()
        });
        let worker_gate = gate.clone();
        let (sounds, player) = crate::mic_sound::channel();
        let name = if loopback { "rustcord-mic-test" } else { "rustcord-voice-audio" };
        let thread = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || worker(&worker_gate, &capture, &playback, loopback, player, fail))
            .map_err(|_| "Could not start audio device worker")?;
        Ok(Self {
            gate,
            thread: thread.thread().clone(),
            sounds: std::sync::Mutex::new(sounds),
        })
    }
    /// Mic test level in dBFS; reading it keeps the test running.
    pub fn test_level(&self) -> f32 {
        self.gate.level_reads.fetch_add(1, Ordering::AcqRel);
        f32::from_bits(self.gate.level.load(Ordering::Acquire))
    }
    pub fn running(&self) -> bool {
        !self.gate.stopped.load(Ordering::Acquire)
    }
    /// The devices are open but no microphone could be: why.
    pub fn microphone_problem(&self) -> Option<MicrophoneProblem> {
        let revision = self.gate.revision.load(Ordering::Acquire);
        let missing = self.gate.acknowledged_revision.load(Ordering::Acquire) == revision
            && self.gate.input_failed_revision.load(Ordering::Acquire) == revision;
        missing.then(|| self.gate.microphone_problem())
    }
    /// Open (or keep) devices while the call is secured; silence and flush them otherwise.
    pub fn set_ready(&self, ready: bool) {
        let established = self.gate.is_ready();
        if self.gate.ready.swap(ready, Ordering::AcqRel) && !ready {
            self.gate.capture_generation.fetch_add(1, Ordering::AcqRel);
            self.gate.playback_generation.fetch_add(1, Ordering::AcqRel);
            self.gate.flush.store(true, Ordering::Release);
            if !established {
                // An in-flight open must not acknowledge a later security epoch.
                self.gate.revision.fetch_add(1, Ordering::AcqRel);
            }
        }
        self.thread.unpark();
    }
    /// Play `sound` (mono 48 kHz, its volume applied) into the outgoing voice; false if too
    /// many sounds wait already. See `mic_sound.rs`.
    pub fn play_mic_sound(&self, sound: crate::mic_sound::MicSound) -> bool {
        self.sounds
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .play(sound)
    }
    /// Queue live application audio (mono 48 kHz, volume applied) for the outgoing voice.
    /// While the call isn't capturing (not ready, muted or deafened) the samples are dropped
    /// rather than queued stale. Returns how many samples were queued.
    pub fn push_mic_samples(&self, samples: &[f32]) -> usize {
        if samples.is_empty() || !self.gate.capture() {
            return 0;
        }
        self.sounds
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push_live(samples)
    }
    /// Idempotent. Each gate invalidates only its own direction, so a burst of mute clicks
    /// never drops what you hear. Deafening implies muting.
    pub fn set_controls(&self, muted: bool, deafened: bool) {
        let muted = muted || deafened;
        // (A quick mute/unmute may happen between callbacks: that drops partial PCM too.)
        if self.gate.muted.load(Ordering::Acquire) != muted {
            self.gate.close_microphone(&self.gate.muted, muted);
        }
        if self.gate.deafened.swap(deafened, Ordering::AcqRel) != deafened {
            self.gate.playback_generation.fetch_add(1, Ordering::AcqRel);
        }
    }
}
impl Drop for Audio {
    fn drop(&mut self) {
        self.gate.stopped.store(true, Ordering::Release);
        self.gate.ready.store(false, Ordering::Release);
        self.thread.unpark();
    }
}

fn worker(
    gate: &Arc<Gate>,
    capture: &mpsc::SyncSender<Frame>,
    playback: &mpsc::Receiver<Stereo>,
    loopback: bool,
    mut sounds: crate::mic_sound::Player,
    fail: impl Fn(&'static str),
) {
    // Relays every frame between the devices and the media loop: late here is heard.
    let _realtime = (!loopback).then(|| crate::timer::Realtime::acquire("audio worker"));
    let mut streams: Option<(u64, Streams)> = None;
    let mut processing = crate::settings::Processing::default();
    let mut devices = crate::settings::device_revision();
    // Mic test only: stop once nobody reads the level any more.
    let (mut reads, mut read_at) = (0u64, Instant::now());
    let mut opened_at: Option<Instant> = None;
    // The speakers have played in this call, or the person was told that they don't.
    let mut settled = false;
    // The speakers' formats that opened but failed before they played anything: the others
    // are tried first.
    let mut skip = 0usize;
    // Unplugged headphones or a changed system default reopen devices instead of
    // ending the call; only a persistent initial failure is reported, once.
    let mut recovery_attempts = 0u8;
    // How often speakers that ask for no sound were opened again, to no avail.
    let mut stalls = 0u32;
    let mut next_default_check = Instant::now();
    let mut next_input_retry = Instant::now() + Duration::from_secs(2);
    let mut opener: Option<Opener> = None;
    let mut reopened: Option<Opened> = None;
    // Logged once per distinct failure, not once per retry.
    let mut open_error: Option<&'static str> = None;
    let mut mute_turns = 0u64;
    while !gate.stopped.load(Ordering::Acquire) {
        // (Not the mic test, which shows what your microphone picks up.)
        let turns = crate::settings::held_mute_turns();
        if turns != mute_turns && !loopback {
            mute_turns = turns;
            gate.hold_mute(crate::settings::held_at(turns));
        }
        if loopback {
            let now = gate.level_reads.load(Ordering::Acquire);
            if now != reads {
                (reads, read_at) = (now, Instant::now());
            } else if read_at.elapsed() >= Duration::from_secs(2) {
                break;
            }
        }
        if let Some(opened) = opener.as_mut().and_then(Opener::arrived) {
            reopened = Some(opened);
        }
        let revision = gate.revision.load(Ordering::Acquire);
        // Devices chosen in settings: a new speaker reopens everything, a new microphone
        // only the microphone (what you hear keeps playing).
        let chosen = crate::settings::device_revision();
        if chosen != devices {
            devices = chosen;
            (skip, stalls) = (0, 0);
            let (input, output) = crate::settings::wanted_devices();
            if let Some((_, active)) = &mut streams {
                if active.output_wanted != output {
                    gate.revision.fetch_add(1, Ordering::AcqRel);
                    streams = None;
                    continue;
                }
                if active.input_wanted != input {
                    active.input_wanted = input;
                    active.close_input();
                    active.input_id = None;
                    next_input_retry = Instant::now();
                }
            }
        }
        if streams.is_some()
            && opened_at.is_some_and(|at| at.elapsed() >= Duration::from_secs(5))
            && gate.played_revision.load(Ordering::Acquire) == revision
        {
            recovery_attempts = 0;
        }
        if streams
            .as_ref()
            .is_some_and(|(opened, _)| *opened != revision)
        {
            streams = None;
        }
        if let Some((_, active)) = &streams
            && Instant::now() >= next_default_check
        {
            next_default_check = Instant::now() + Duration::from_secs(1);
            if active.device_changed() {
                log::info!("voice audio: the device to use changed; reopening audio devices");
                (skip, stalls) = (0, 0);
                gate.revision.fetch_add(1, Ordering::AcqRel);
                streams = None;
                continue;
            }
        }
        if !gate.ready.load(Ordering::Acquire) {
            // An established stream can stay open across a brief MLS rekey.
            // The callback gate silences it, and the generation flushes old PCM.
            for _ in 0..QUEUE {
                if playback.try_recv().is_err() {
                    break;
                }
            }
            std::thread::park_timeout(Duration::from_millis(10));
            continue;
        }
        if gate.failed_revision.load(Ordering::Acquire) == revision
            && gate.revision.load(Ordering::Acquire) == revision
        {
            // A live call keeps its place in the channel: the device is reopened as soon
            // as the system offers it again.
            recovery_attempts += 1;
            if gate.played_revision.load(Ordering::Acquire) != revision {
                skip += 1;
            }
            log::warn!("voice audio: speaker stream failed; reopening (attempt {recovery_attempts})");
            gate.revision.fetch_add(1, Ordering::AcqRel);
            streams = None;
            if recovery_attempts >= MAX_RECOVERY_ATTEMPTS {
                recovery_attempts = 0;
                if !settled {
                    fail("Could not start speaker playback");
                    if loopback {
                        break;
                    }
                    settled = true;
                }
                std::thread::park_timeout(RECOVERY_PATIENCE);
            } else {
                std::thread::park_timeout(RECOVERY_DELAY);
            }
            continue;
        }
        if streams.is_none() {
            match Streams::open(gate, revision, skip) {
                Ok(value) => {
                    if !gate.acknowledge(revision) {
                        continue;
                    }
                    // What was said while no speaker was open is over.
                    for _ in 0..QUEUE {
                        if playback.try_recv().is_err() {
                            break;
                        }
                    }
                    streams = Some((revision, value));
                    processing.reset_echo();
                    if open_error.take().is_some() {
                        log::info!("voice audio: audio devices recovered");
                    }
                    gate.flush.store(true, Ordering::Release);
                    opened_at = Some(Instant::now());
                }
                Err(error) => {
                    if gate.revision.load(Ordering::Acquire) != revision
                        || !gate.ready.load(Ordering::Acquire)
                    {
                        continue;
                    }
                    if open_error != Some(error) {
                        open_error = Some(error);
                        log::warn!("voice audio: could not open audio devices: {error} ({}); retrying", speaker_format());
                    }
                    // A call that never played reports the failure. Either way it waits
                    // for the device instead of losing the channel.
                    if settled {
                        recovery_attempts = 0;
                        std::thread::park_timeout(RECOVERY_PATIENCE);
                        continue;
                    }
                    if recovery_attempts < MAX_RECOVERY_ATTEMPTS {
                        recovery_attempts += 1;
                        std::thread::park_timeout(RECOVERY_DELAY);
                        continue;
                    }
                    fail(error);
                    if loopback {
                        break;
                    }
                    settled = true;
                }
            }
        }
        let Some((_, active)) = &mut streams else {
            continue;
        };
        settled |= gate.played_revision.load(Ordering::Acquire) == revision;
        // A driver can stop calling back after sleep without ever reporting an error.
        if active.output_activity.stalled(gate, Instant::now(), &mut stalls) {
            log::warn!("voice audio: the speakers ask for no audio; reopening them (attempt {stalls})");
            if gate.played_revision.load(Ordering::Acquire) != revision {
                skip += 1;
            }
            gate.revision.fetch_add(1, Ordering::AcqRel);
            streams = None;
            // Not a sound so far: the person is told, as for speakers that don't open.
            if stalls >= 3 && !settled {
                fail("Could not start speaker playback");
                if loopback {
                    break;
                }
                settled = true;
            }
            continue;
        }
        // Five seconds without microphone callbacks: reopen the microphone only.
        let callbacks = gate.input_callbacks.load(Ordering::Acquire);
        if callbacks != active.input_callbacks {
            active.input_callbacks = callbacks;
            active.input_activity = Instant::now();
        }
        if active.input_stream.is_some()
            && active.input_activity.elapsed() >= Duration::from_secs(5)
        {
            log::warn!("voice audio: microphone delivered no audio for 5 s");
            gate.input_failed_revision
                .fetch_max(revision, Ordering::AcqRel);
        }
        if gate.input_failed_revision.load(Ordering::Acquire) == revision
            && active.input_stream.is_some()
        {
            log::warn!("voice audio: microphone stream lost; reopening it every 2 s");
            active.close_input();
            active.input_id = None;
            next_input_retry = Instant::now() + Duration::from_secs(2);
        }
        if active.input_stream.is_some() {
            let (host, id) = (&active.host, active.input_id.as_deref());
            if active.watch.check(|| id.and_then(|id| chosen_device(host, id, true))) {
                log::warn!("voice audio: this microphone's sound gets lost in Windows' sound effects; using it without them");
                active.close_input();
                next_input_retry = Instant::now();
            }
        }
        // (Meant for other streams or another choice than now: closed again.)
        if let Some(opened) = reopened.take()
            && opened.revision == revision
            && opened.asked == active.input_wanted
            && active.input_stream.is_none()
        {
            next_input_retry = Instant::now() + Duration::from_secs(2);
            if active.take_input(opened, gate) {
                processing.reset_echo();
            }
        }
        if active.input_stream.is_none()
            && Instant::now() >= next_input_retry
            && !opener.as_ref().is_some_and(|opener| opener.busy)
        {
            next_input_retry = Instant::now() + Duration::from_secs(2);
            // Clear the previous failure before callbacks from the replacement can run.
            gate.input_failed_revision.store(0, Ordering::Release);
            opener.get_or_insert_with(|| Opener::start(gate)).ask(revision, active.input_wanted.clone());
        }
        if gate.flush.swap(false, Ordering::AcqRel) {
            active.send_gate = crate::activity::InputGate::default();
            // (Unmuted, reopened or rekeyed: a soundboard sound cut off by it stays off.)
            sounds.stop();
            // What played meanwhile goes too, so the echo canceller's two streams stay in step.
            for _ in 0..QUEUE {
                let _ = active.input.pop();
                let _ = active.played.pop();
            }
        }
        if active.input_stream.is_none() || (!loopback && !gate.capture()) {
            gate.level.store((-100.0f32).to_bits(), Ordering::Release);
            if !loopback {
                CALL_INPUT_LEVEL.store((-100.0f32).to_bits(), Ordering::Relaxed);
            }
        }
        if !loopback {
            let problem = active.input_stream.is_none().then(|| gate.microphone_problem());
            CALL_MICROPHONE.store(problem.map_or(0, |problem| problem as u8), Ordering::Relaxed);
        }
        // What the speakers played since the last turn, before this turn's microphone frames
        // (the order the devices produced them in): the echo canceller's reference. While
        // the microphone is muted or missing it is dropped, as are its frames, so both
        // streams pick up in step.
        let capturing = active.input_stream.is_some() && gate.capture();
        for _ in 0..QUEUE {
            let Ok(played) = active.played.pop() else {
                break;
            };
            if capturing {
                processing.played(&played);
            }
        }
        let speaker = crate::settings::output_gain();
        for _ in 0..QUEUE {
            let Ok(mut frame) = active.input.pop() else {
                break;
            };
            if !gate.capture() {
                active.send_gate.forget();
                continue;
            }
            // The sensitivity and meters judge the microphone's own level, not the gain
            // control's: raised room noise must not open the gate.
            let raised = processing.apply(&mut frame);
            // "Listen to Microphone": your own voice, mixed in by the speaker callback.
            // A full ring drops the frame, which bounds the delay.
            if !loopback && crate::settings::listen_to_mic() {
                let mut own = frame;
                crate::settings::scale(&mut own, speaker);
                let _ = active.monitor.push(own);
            }
            let level = (crate::activity::level_db(&frame) - raised).max(-100.0);
            gate.level.store(level.to_bits(), Ordering::Release);
            if !loopback {
                CALL_INPUT_LEVEL.store(level.to_bits(), Ordering::Relaxed);
            }
            // (The mic test ignores Push to Talk: it shows what your microphone picks up.)
            let threshold = if loopback { crate::settings::send_threshold_db() } else { crate::settings::call_threshold_db() };
            // Push to Talk sends what the key is held for (its i16::MIN and i16::MAX stay
            // as they are). Otherwise, with Voice Isolation, only speech opens the gate:
            // above the input sensitivity, or above the gate's floor (-80) with
            // automatic sensitivity. An open microphone (Studio) has no gate: everything
            // goes out, in the mic test too.
            let ptt = !loopback && matches!(threshold, i16::MIN | i16::MAX);
            let speech = if ptt { None } else { processing.isolation_speech() };
            let threshold = if ptt {
                Some(threshold)
            } else if crate::settings::open_mic() {
                None
            } else if speech.is_some() && crate::settings::automatic_sensitivity() {
                Some(-80)
            } else {
                Some(threshold.saturating_add(raised.round() as i16))
            };
            // A soundboard sound for the call (MicSoundboard) is added here: after the
            // processing and the microphone volume, so noise suppression can't take it out;
            // after "Listen to Microphone" and the meters, which are your own voice; and after
            // the send gate, so it goes out whatever the input sensitivity or Push to Talk
            // say while the microphone itself only goes where the gate lets it.
            if sounds.mix_after_gate(&mut active.send_gate, &mut frame, threshold, speech) {
                let lead = active.send_gate.take_lead();
                for mut frame in lead.iter().copied().chain([frame]) {
                    if loopback {
                        crate::settings::scale(&mut frame, speaker);
                        let _ = active.output.push(both(&frame));
                    } else if capture.try_send(frame).is_err() {
                        // A full queue means the media loop is 320 ms behind; drop rather than block.
                        crate::health::count(&crate::health::CAPTURE_DROPPED);
                    }
                }
            }
        }
        for _ in 0..QUEUE {
            let Ok(mut frame) = playback.try_recv() else {
                break;
            };
            if gate.playback() {
                crate::settings::scale(frame.as_flattened_mut(), speaker);
                if crate::volume_limit() > 200 {
                    for sample in frame.as_flattened_mut() {
                        *sample = crate::limiter::soft(*sample);
                    }
                }
                if active.output.push(frame).is_err() {
                    crate::health::count(&crate::health::PLAYBACK_DROPPED);
                }
            }
        }
        std::thread::park_timeout(Duration::from_millis(5));
    }
    gate.stopped.store(true, Ordering::Release);
    if !loopback {
        CALL_MICROPHONE.store(0, Ordering::Relaxed);
    }
    drop(streams);
}

struct SpeakerActivity {
    count: u64,
    opened: Instant,
    last: Instant,
}

impl SpeakerActivity {
    fn new(gate: &Gate) -> Self {
        let now = Instant::now();
        Self { count: gate.output_callbacks.load(Ordering::Relaxed), opened: now, last: now }
    }

    /// Whether speakers that ask for no sound are to be opened again: after 5 s. That
    /// interrupts the microphone for a moment, so each time it didn't help (`tries`) they
    /// get twice as long, up to ten minutes. Ones that played for a minute are well again.
    fn stalled(&mut self, gate: &Gate, now: Instant, tries: &mut u32) -> bool {
        let count = gate.output_callbacks.load(Ordering::Relaxed);
        if count != self.count {
            self.count = count;
            self.last = now;
            if now.duration_since(self.opened) >= Duration::from_secs(60) {
                *tries = 0;
            }
        }
        let stalled = now.duration_since(self.last) >= Duration::from_secs(5 << (*tries).min(7));
        *tries += u32::from(stalled);
        stalled
    }
}

#[test]
fn stopped_speakers_recover_even_without_a_driver_error() {
    let gate = Gate::default();
    let mut tries = 0;
    let mut activity = SpeakerActivity::new(&gate);
    let start = activity.last;
    gate.output_callbacks.fetch_add(1, Ordering::Relaxed);
    assert!(!activity.stalled(&gate, start + Duration::from_secs(6), &mut tries));
    assert!(!activity.stalled(&gate, start + Duration::from_secs(10), &mut tries));
    assert!(activity.stalled(&gate, start + Duration::from_secs(11), &mut tries));
}

#[test]
fn speakers_that_never_play_are_reopened_less_and_less_often() {
    let gate = Gate::default();
    let mut tries = 0;
    let waits: Vec<u64> = (0..9)
        .map(|_| {
            let mut activity = SpeakerActivity::new(&gate);
            let start = activity.opened;
            (1..).find(|s| activity.stalled(&gate, start + Duration::from_secs(*s), &mut tries)).unwrap()
        })
        .collect();
    assert_eq!(waits, [5, 10, 20, 40, 80, 160, 320, 640, 640]);
    // Played for a minute, then stopped again: the first time once more.
    let mut activity = SpeakerActivity::new(&gate);
    let start = activity.opened;
    gate.output_callbacks.fetch_add(1, Ordering::Relaxed);
    assert!(!activity.stalled(&gate, start + Duration::from_secs(60), &mut tries));
    assert!(!activity.stalled(&gate, start + Duration::from_secs(64), &mut tries));
    assert!(activity.stalled(&gate, start + Duration::from_secs(65), &mut tries));
}

struct Streams {
    // Reuse the host that owns these streams for polling and microphone retries.
    host: cpal::Host,
    send_gate: crate::activity::InputGate,
    output_activity: SpeakerActivity,
    input_callbacks: u64,
    input_activity: Instant,
    input_stream: Option<cpal::Stream>,
    /// Finds out whether the open microphone's own effects swallow its sound.
    watch: crate::past_effects::Watch,
    _output_stream: cpal::Stream,
    input: rtrb::Consumer<Frame>,
    output: rtrb::Producer<Stereo>,
    /// Your own microphone for "Listen to Microphone", mixed into the speakers.
    monitor: rtrb::Producer<Frame>,
    /// What the speakers played, for the echo canceller.
    played: rtrb::Consumer<Frame>,
    /// Devices actually opened, so a changed system default can be followed.
    output_id: Option<String>,
    input_id: Option<String>,
    /// Devices chosen in settings when these were opened (`None`: system default).
    output_wanted: Option<String>,
    input_wanted: Option<String>,
    /// Why the microphone last failed to open, so retries log each reason once.
    input_error: Option<InputError>,
}
impl Streams {
    /// `skip`: how many of the speakers' formats to try last (see `build_output`).
    fn open(gate: &Arc<Gate>, revision: u64, skip: usize) -> Result<Self, &'static str> {
        if gate.stopped.load(Ordering::Acquire)
            || !gate.ready.load(Ordering::Acquire)
            || gate.revision.load(Ordering::Acquire) != revision
        {
            return Err("Call changed before audio devices could open");
        }
        let host = cpal::default_host();
        let (mut input_wanted, output_wanted) = crate::settings::wanted_devices();
        // A chosen speaker that is unplugged, or will not open, falls back to the system
        // default. Only an unplugged one is watched for (`device_changed`); one that fails
        // is retried when the settings or the default change.
        let default = || {
            host.default_output_device()
                .ok_or("No default audio output device is available")
        };
        let chosen = output_wanted
            .as_deref()
            .and_then(|id| chosen_device(&host, id, false));
        let (speakers, output_wanted) =
            match chosen.map(|device| build_output(&device, gate, revision, skip)) {
                Some(Ok(output)) => (output, output_wanted),
                Some(Err(_)) => (build_output(&default()?, gate, revision, skip)?, None),
                None => (build_output(&default()?, gate, revision, skip)?, output_wanted),
            };
        // A missing or failing microphone keeps the call listen-only and is retried.
        let (input, input_error) = match open_input_stream(&host, &mut input_wanted, gate, revision) {
            Ok(input) => (input, None),
            Err(error) => {
                log::warn!("voice audio: microphone unavailable ({error}); listen-only, retrying every 2 s");
                gate.no_microphone(revision, error.problem);
                (Input::none(), Some(error))
            }
        };
        if !gate.ready.load(Ordering::Acquire)
            || gate.stopped.load(Ordering::Acquire)
            || gate.revision.load(Ordering::Acquire) != revision
        {
            return Err("Call ended before audio devices were ready");
        }
        speakers
            .stream
            .play()
            .map_err(|_| "Could not start speaker playback")?;
        if input.stream.is_some() {
            gate.uses_microphone(input.id.as_deref());
        }
        Ok(Self {
            host,
            send_gate: crate::activity::InputGate::default(),
            output_activity: SpeakerActivity::new(gate),
            input_callbacks: gate.input_callbacks.load(Ordering::Acquire),
            input_activity: Instant::now(),
            input_stream: input.stream,
            watch: crate::past_effects::Watch::new(input.heard),
            _output_stream: speakers.stream,
            input: input.frames,
            output: speakers.output,
            monitor: speakers.monitor,
            played: speakers.played,
            output_id: speakers.id,
            input_id: input.id,
            output_wanted,
            input_wanted,
            input_error,
        })
    }
    fn close_input(&mut self) {
        self.input_stream = None;
        self.watch.stop();
    }
    /// What came of opening the microphone again. True if one is open now.
    fn take_input(&mut self, opened: Opened, gate: &Gate) -> bool {
        self.input_wanted = opened.wanted;
        match opened.input {
            Ok(input) => {
                gate.uses_microphone(input.id.as_deref());
                gate.input_problem.store(0, Ordering::Release);
                self.input_stream = input.stream;
                self.watch = crate::past_effects::Watch::new(input.heard);
                self.input = input.frames;
                self.input_id = input.id;
                self.input_callbacks = gate.input_callbacks.load(Ordering::Acquire);
                self.input_activity = Instant::now();
                self.input_error = None;
                gate.flush.store(true, Ordering::Release);
                true
            }
            Err(error) => {
                gate.no_microphone(opened.revision, error.problem);
                if self.input_error.as_ref() != Some(&error) {
                    log::warn!("voice audio: microphone still unavailable: {error}");
                    self.input_error = Some(error);
                }
                false
            }
        }
    }
    /// True when the device to use (the chosen one, or the system default) is now a
    /// different device than the one opened.
    fn device_changed(&self) -> bool {
        let id = |device: Option<cpal::Device>| {
            device.and_then(|d| d.id().ok()).map(|id| id.to_string())
        };
        chosen_device_changed(
            self.output_id.as_deref(),
            self.output_wanted.as_deref(),
            || id(self.host.default_output_device()),
            |wanted| chosen_device(&self.host, wanted, false).is_some(),
        ) || chosen_device_changed(
            self.input_id.as_deref(),
            self.input_wanted.as_deref(),
            || id(self.host.default_input_device()),
            |wanted| chosen_device(&self.host, wanted, true).is_some(),
        )
    }
}
/// A device chosen in settings, if it is plugged in (and of the right direction).
pub(crate) fn chosen_device(host: &cpal::Host, id: &str, input: bool) -> Option<cpal::Device> {
    let id: cpal::DeviceId = id.parse().ok()?;
    host.device_by_id(&id).filter(|device| {
        if input {
            device.supports_input()
        } else {
            device.supports_output()
        }
    })
}
/// A chosen device in use needs no polling (its failures trigger recovery). One that was
/// missing is switched to as soon as it returns; meanwhile, and without a choice, the
/// system default is followed.
fn chosen_device_changed(
    opened: Option<&str>,
    wanted: Option<&str>,
    default: impl FnOnce() -> Option<String>,
    available: impl FnOnce(&str) -> bool,
) -> bool {
    match wanted {
        Some(wanted) if opened == Some(wanted) => false,
        Some(wanted) if opened.is_some() && available(wanted) => true,
        _ => default_device_changed(opened, default),
    }
}
// A failed lookup is not evidence that a healthy stream's default changed. Device
// callback failures still trigger recovery and replace the host along with the streams.
fn default_device_changed(opened: Option<&str>, lookup: impl FnOnce() -> Option<String>) -> bool {
    opened.is_some_and(|opened| lookup().is_some_and(|current| current != opened))
}
/// A built (not started) speaker stream and the worker's ends of its rings.
struct Speakers {
    stream: cpal::Stream,
    /// The call's mix to play.
    output: rtrb::Producer<Stereo>,
    /// "Listen to Microphone": your own voice to play.
    monitor: rtrb::Producer<Frame>,
    /// What was played, for the echo canceller.
    played: rtrb::Consumer<Frame>,
    id: Option<String>,
}

/// Dedicated secondary output stream for watched Go Live streams when
/// `AudioSettings::stream_output_device` differs from `output_device`.
/// Lazily opens when needed and returns `false` if unavailable so callers
/// fall back cleanly to the main call speakers.
pub(crate) struct StreamOutput {
    revision: u64,
    wanted: Option<String>,
    opened: Option<(Speakers, Arc<Gate>)>,
    failed_for: Option<(u64, Option<String>)>,
}

impl Default for StreamOutput {
    fn default() -> Self {
        Self {
            revision: u64::MAX,
            wanted: None,
            opened: None,
            failed_for: None,
        }
    }
}

impl StreamOutput {
    pub fn push(&mut self, mut frame: Stereo) -> bool {
        let rev = crate::settings::device_revision();
        let wanted = crate::settings::wanted_stream_output();
        if wanted.is_none() || wanted == crate::settings::wanted_devices().1 {
            self.opened = None;
            self.wanted = None;
            return false;
        }
        if self.revision != rev || self.wanted != wanted {
            self.revision = rev;
            self.wanted = wanted.clone();
            self.opened = None;
            self.failed_for = None;
        }
        if self.opened.is_none() {
            if self.failed_for.as_ref().is_some_and(|(r, w)| *r == rev && *w == wanted) {
                return false;
            }
            let host = cpal::default_host();
            let Some(dev) = wanted.as_deref().and_then(|id| chosen_device(&host, id, false)) else {
                self.failed_for = Some((rev, wanted));
                return false;
            };
            let gate = Arc::new(Gate::default());
            gate.ready.store(true, Ordering::Release);
            match build_output(&dev, &gate, 1, 0) {
                Ok(speakers) => {
                    if speakers.stream.play().is_err() {
                        self.failed_for = Some((rev, wanted));
                        return false;
                    }
                    log::info!("voice audio: routed watched streams to separate output device");
                    self.opened = Some((speakers, gate));
                }
                Err(why) => {
                    log::warn!("voice audio: separate stream output failed ({why}); falling back to call speakers");
                    self.failed_for = Some((rev, wanted));
                    return false;
                }
            }
        }
        let Some((speakers, gate)) = self.opened.as_mut() else {
            return false;
        };
        if gate.failed_revision.load(Ordering::Acquire) != 0 {
            self.opened = None;
            self.failed_for = Some((rev, wanted));
            return false;
        }
        let speaker = crate::settings::output_gain();
        crate::settings::scale(frame.as_flattened_mut(), speaker);
        if crate::volume_limit() > 200 {
            for sample in frame.as_flattened_mut() {
                *sample = crate::limiter::soft(*sample);
            }
        }
        let _ = speakers.output.push(frame);
        true
    }
}

/// Play a short two-note test chime on the configured `stream_output_device`.
/// Returns `false` if no separate stream output device is configured.
pub fn test_stream_output() -> bool {
    let wanted = crate::settings::wanted_stream_output();
    if wanted.is_none() || wanted == crate::settings::wanted_devices().1 {
        return false;
    }
    let spawned = std::thread::Builder::new().name("rustcord-stream-output-test".into()).spawn(|| {
        let mut out = StreamOutput::default();
        let sample_rate = 48_000.0f32;
        for n in 0..40usize {
            let start = n as f32 * 0.02;
            let mut frame = [[0.0f32; 2]; 960];
            for (i, sample) in frame.iter_mut().enumerate() {
                let t = start + i as f32 / sample_rate;
                let fade = (t / 0.02).clamp(0.0, 1.0).min(((0.8 - t) / 0.08).clamp(0.0, 1.0));
                let frequency = if t < 0.4 { 660.0 } else { 880.0 };
                let value = (t * frequency * std::f32::consts::TAU).sin() * 0.22 * fade;
                *sample = [value, value];
            }
            if !out.push(frame) && n == 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Duration::from_millis(140));
    });
    spawned.is_ok()
}
/// Build (not start) a speaker stream fed from fresh rings, in the first of the device's
/// `output_configs` that opens. The first `skip` of them, which opened and then didn't
/// play, are tried after the others (over and over: a device can also be busy for a while).
fn build_output(
    output: &cpal::Device,
    gate: &Arc<Gate>,
    revision: u64,
    skip: usize,
) -> Result<Speakers, &'static str> {
    let mut failed = None;
    let mut configs = output_configs(output)?;
    let first = skip % configs.len().max(1);
    configs.rotate_left(first);
    for config in configs {
        match build_output_as(output, config, gate, revision) {
            Ok(speakers) => return Ok(speakers),
            Err(error) => failed = failed.or(Some(error)),
        }
    }
    Err(failed.unwrap_or(UNSUPPORTED))
}
fn build_output_as(
    output: &cpal::Device,
    output_config: cpal::SupportedStreamConfig,
    gate: &Arc<Gate>,
    revision: u64,
) -> Result<Speakers, &'static str> {
    let output_id = output.id().ok().map(|id| id.to_string());
    let stream_config = output_stream_config(output, &output_config);
    let (output_write, output_read) = rtrb::RingBuffer::new(QUEUE);
    // Three frames: at most 60 ms of your own voice waits to be played.
    let (monitor_write, monitor_read) = rtrb::RingBuffer::new(3);
    let (played_write, played_read) = rtrb::RingBuffer::new(QUEUE);
    let mut render = Playback::new(output_config.sample_rate(), output_read);
    render.monitor = monitor_read;
    render.played = played_write;
    let output_stream = match output_config.sample_format() {
        cpal::SampleFormat::F32 => {
            output_stream::<f32>(output, stream_config, render, gate.clone(), revision)
        }
        cpal::SampleFormat::I16 => {
            output_stream::<i16>(output, stream_config, render, gate.clone(), revision)
        }
        cpal::SampleFormat::I32 => {
            output_stream::<i32>(output, stream_config, render, gate.clone(), revision)
        }
        cpal::SampleFormat::U16 => {
            output_stream::<u16>(output, stream_config, render, gate.clone(), revision)
        }
        _ => Err("Speaker sample format is not supported"),
    }?;
    log::info!(
        "voice audio: speaker opened: {} ({} Hz, {} ch)",
        label(output),
        output_config.sample_rate(),
        output_config.channels()
    );
    Ok(Speakers {
        stream: output_stream,
        output: output_write,
        monitor: monitor_write,
        played: played_read,
        id: output_id,
    })
}
/// The speakers a call would use and the format the system reports for them, for the log.
fn speaker_format() -> String {
    let host = cpal::default_host();
    let (_, wanted) = crate::settings::wanted_devices();
    let Some(device) = wanted
        .and_then(|id| chosen_device(&host, &id, false))
        .or_else(|| host.default_output_device())
    else {
        return "no speakers".into();
    };
    match device.default_output_config() {
        Ok(config) => format!(
            "{}: {} Hz, {} ch, {}",
            label(&device),
            config.sample_rate(),
            config.channels(),
            config.sample_format()
        ),
        Err(error) => format!("{}: {error}", label(&device)),
    }
}
/// A device's name for the log.
pub(crate) fn label(device: &cpal::Device) -> String {
    device
        .description()
        .ok()
        .map_or_else(|| "unnamed device".to_string(), |d| d.name().to_string())
}
/// An open microphone.
struct Input {
    stream: Option<cpal::Stream>,
    frames: rtrb::Consumer<Frame>,
    heard: crate::past_effects::Heard,
    id: Option<String>,
}
impl Input {
    fn none() -> Self {
        Self { stream: None, frames: rtrb::RingBuffer::new(QUEUE).1, heard: Default::default(), id: None }
    }
}
/// Opens the microphone again for the worker, on a thread of its own: a device that refuses,
/// or a headset that has to change over first, can take half a second at every try, and all
/// that time the worker has the call to play. (The thread stays as long as the worker: on
/// Windows what it opened belongs to it.)
struct Opener {
    ask: mpsc::Sender<(u64, Option<String>)>,
    opened: mpsc::Receiver<Opened>,
    busy: bool,
}
/// What came of it.
struct Opened {
    /// The streams it was for, and the microphone chosen then.
    revision: u64,
    asked: Option<String>,
    /// The choice as it is now (see [`open_input_stream`]).
    wanted: Option<String>,
    input: Result<Input, InputError>,
}
impl Opener {
    fn start(gate: &Arc<Gate>) -> Self {
        let gate = gate.clone();
        Self::with(move |wanted, revision| open_input_stream(&cpal::default_host(), wanted, &gate, revision))
    }
    fn with(mut open: impl FnMut(&mut Option<String>, u64) -> Result<Input, InputError> + Send + 'static) -> Self {
        let (ask, asked) = mpsc::channel::<(u64, Option<String>)>();
        let (send, opened) = mpsc::channel();
        let thread = std::thread::Builder::new().name("rustcord-microphone".into()).spawn(move || {
            while let Ok((revision, asked)) = asked.recv() {
                let mut wanted = asked.clone();
                let input = open(&mut wanted, revision);
                if send.send(Opened { revision, asked, wanted, input }).is_err() {
                    break;
                }
            }
        });
        if let Err(error) = thread {
            log::warn!("voice audio: no thread to open the microphone on: {error}");
        }
        Self { ask, opened, busy: false }
    }
    fn ask(&mut self, revision: u64, wanted: Option<String>) {
        self.busy = self.ask.send((revision, wanted)).is_ok();
    }
    /// What came of the last one asked for, once.
    fn arrived(&mut self) -> Option<Opened> {
        let opened = self.opened.try_recv().ok()?;
        self.busy = false;
        Some(opened)
    }
}
/// Open the chosen microphone, falling back to the system default when it is unplugged
/// or fails; a failing choice is forgotten (`wanted` cleared) so it is not polled for.
fn open_input_stream(
    host: &cpal::Host,
    wanted: &mut Option<String>,
    gate: &Arc<Gate>,
    revision: u64,
) -> Result<Input, InputError> {
    if let Some(device) = wanted.as_deref().and_then(|id| chosen_device(host, id, true)) {
        match open_input_on(device, gate, revision) {
            Ok(opened) => return Ok(opened),
            Err(error) => {
                log::warn!("voice audio: the chosen microphone didn't open ({error}); trying the default");
                *wanted = None;
            }
        }
    }
    let input = host.default_input_device().ok_or_else(|| InputError {
        problem: MicrophoneProblem::Missing,
        detail: "no default microphone is available".into(),
    })?;
    open_input_on(input, gate, revision)
}
fn open_input_on(input: cpal::Device, gate: &Arc<Gate>, revision: u64) -> Result<Input, InputError> {
    let id = input.id().ok().map(|id| id.to_string());
    let input = crate::past_effects::microphone(input);
    let opened = first_that_opens(&input, |config| open_input_as(&input, config, gate, revision))?;
    Ok(Input { id, ..opened })
}
/// Open a microphone in the first of its `input_configs` that works. When none does, the
/// first one's error is what is wrong with it.
pub(crate) fn first_that_opens<T>(
    input: &cpal::Device,
    mut open: impl FnMut(&cpal::SupportedStreamConfig) -> Result<T, InputError>,
) -> Result<T, InputError> {
    let mut failed = None;
    for config in input_configs(input) {
        match config.and_then(|config| open(&config)) {
            Ok(opened) => return Ok(opened),
            // (No other format helps.)
            Err(error) if matches!(error.problem, MicrophoneProblem::NotAllowed | MicrophoneProblem::Busy) => return Err(error),
            Err(error) => {
                failed.get_or_insert(error);
            }
        }
    }
    Err(failed.unwrap_or_else(|| UNSUPPORTED.into()))
}
fn open_input_as(
    input: &cpal::Device,
    input_config: &cpal::SupportedStreamConfig,
    gate: &Arc<Gate>,
    revision: u64,
) -> Result<Input, InputError> {
    let stream_config = input_stream_config(input, input_config);
    let (input_write, input_read) = rtrb::RingBuffer::new(QUEUE);
    let capture = Capture::with_channels(
        input_config.sample_rate(),
        usize::from(input_config.channels()),
        input_write,
    );
    let heard = crate::past_effects::Heard::default();
    let (gate, listener) = (gate.clone(), heard.clone());
    let stream = match input_config.sample_format() {
        cpal::SampleFormat::F32 => {
            input_stream::<f32>(input, stream_config, capture, listener, gate, revision)
        }
        cpal::SampleFormat::I16 => {
            input_stream::<i16>(input, stream_config, capture, listener, gate, revision)
        }
        cpal::SampleFormat::I32 => {
            input_stream::<i32>(input, stream_config, capture, listener, gate, revision)
        }
        cpal::SampleFormat::U16 => {
            input_stream::<u16>(input, stream_config, capture, listener, gate, revision)
        }
        _ => return Err("its sample format is not supported".into()),
    }?;
    stream.play()?;
    log::info!(
        "voice audio: microphone opened: {} ({} Hz, {} ch)",
        label(input),
        input_config.sample_rate(),
        input_config.channels()
    );
    Ok(Input { stream: Some(stream), frames: input_read, heard, id: None })
}
/// Why there is no sound from a microphone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum MicrophoneProblem {
    /// None is connected.
    Missing = 1,
    /// The system doesn't let RustCord use it (Windows' and macOS' privacy settings).
    NotAllowed,
    /// Another program has it for itself alone.
    Busy,
    /// It didn't open, or went silent.
    Failed,
}
impl MicrophoneProblem {
    fn from_code(code: u8) -> Option<Self> {
        [Self::Missing, Self::NotAllowed, Self::Busy, Self::Failed]
            .into_iter()
            .find(|problem| *problem as u8 == code)
    }
}
/// A microphone that didn't open: what is wrong, and the system's own words for the log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct InputError {
    pub problem: MicrophoneProblem,
    detail: String,
}
impl std::fmt::Display for InputError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.detail)
    }
}
impl From<cpal::Error> for InputError {
    fn from(error: cpal::Error) -> Self {
        let problem = match error.kind() {
            cpal::ErrorKind::PermissionDenied => MicrophoneProblem::NotAllowed,
            cpal::ErrorKind::DeviceBusy => MicrophoneProblem::Busy,
            cpal::ErrorKind::DeviceNotAvailable => MicrophoneProblem::Missing,
            _ => MicrophoneProblem::Failed,
        };
        Self { problem, detail: error.to_string() }
    }
}
impl From<&'static str> for InputError {
    fn from(detail: &'static str) -> Self {
        Self { problem: MicrophoneProblem::Failed, detail: detail.into() }
    }
}
/// The formats to open a microphone in, best first: its own (`input_config`) and, on Windows,
/// plain sound at 48 kHz. Where the device doesn't have that itself, Windows converts it, so
/// a virtual cable or a mixer with more channels or a higher rate than RustCord takes works
/// all the same.
fn input_configs(device: &cpal::Device) -> impl Iterator<Item = Result<cpal::SupportedStreamConfig, InputError>> {
    let plain = |channels| {
        cpal::SupportedStreamConfig::new(
            channels,
            48_000,
            cpal::SupportedBufferSize::Unknown,
            cpal::SampleFormat::F32,
        )
    };
    let converted = cfg!(target_os = "windows").then(|| [Ok(plain(2)), Ok(plain(1))]);
    std::iter::once(input_config(device)).chain(converted.into_iter().flatten())
}
/// The microphone's own format: 48 kHz with the fewest channels, or else what it runs at.
/// In floating point where it has that, which is what Windows itself works in.
pub(crate) fn input_config(device: &cpal::Device) -> Result<cpal::SupportedStreamConfig, InputError> {
    if let Some(config) = device
        .supported_input_configs()
        .ok()
        .into_iter()
        .flat_map(|configs| configs.take(64))
        .filter(|c| c.channels() > 0 && c.channels() <= 8)
        .filter(|c| supported_format(c.sample_format()))
        .filter_map(|c| c.try_with_sample_rate(48_000))
        .min_by_key(|c| (c.channels(), c.sample_format() != cpal::SampleFormat::F32))
    {
        return Ok(config);
    }
    let config = device.default_input_config()?;
    // (The microphone is looked for on the first eight channels only: `mic::Downmix`.)
    if config.channels() > 8 || config.sample_rate() > 192_000 {
        return Err(UNSUPPORTED.into());
    }
    Ok(checked(config)?)
}
/// How the microphone is opened in its `input_config`. On Windows with room for 100 ms of sound
/// in the system's buffer, as Chrome asks for: CPAL's default is the smallest there is (about
/// 20 ms), and virtual microphones (Voicemod's), whose sound comes in bursts, overflowed it, so
/// the voice was choppy. It adds no delay, everything there is read every 10 ms. Elsewhere this
/// size is how much sound arrives at a time: 10 ms from PulseAudio, whose own is up to two
/// seconds, and CPAL's otherwise.
pub(crate) fn input_stream_config(device: &cpal::Device, config: &cpal::SupportedStreamConfig) -> cpal::StreamConfig {
    let mut stream = config.config();
    stream.buffer_size = input_buffer(config.sample_rate(), on_pulseaudio(device));
    stream
}
fn input_buffer(rate: u32, pulseaudio: bool) -> cpal::BufferSize {
    if cfg!(target_os = "windows") {
        cpal::BufferSize::Fixed(rate / 10)
    } else if pulseaudio {
        cpal::BufferSize::Fixed(rate / 100)
    } else {
        cpal::BufferSize::Default
    }
}
/// How the speakers are opened in one of their `output_configs`: with CPAL's own buffer, but
/// on PulseAudio (whose own is two seconds) asked for 20 ms at a time, two of them waiting.
fn output_stream_config(device: &cpal::Device, config: &cpal::SupportedStreamConfig) -> cpal::StreamConfig {
    let mut stream = config.config();
    if on_pulseaudio(device) {
        stream.buffer_size = cpal::BufferSize::Fixed(config.sample_rate() / 50);
    }
    stream
}
/// Whether the device is PulseAudio's, or PipeWire's through its PulseAudio server.
fn on_pulseaudio(device: &cpal::Device) -> bool {
    #[cfg(target_os = "linux")]
    return device.id().is_ok_and(|id| id.host() == cpal::HostId::PulseAudio);
    #[cfg(not(target_os = "linux"))]
    {
        let _ = device;
        false
    }
}
/// The formats to open the speakers in, best first. See `select_output_configs`.
fn output_configs(device: &cpal::Device) -> Result<Vec<cpal::SupportedStreamConfig>, &'static str> {
    select_output_configs(
        cfg!(target_os = "windows"),
        || {
            device
                .default_output_config()
                .map_err(|_| "Default audio format is unavailable")
        },
        || {
            device
                .supported_output_configs()
                .map_err(|_| "Speaker formats are unavailable")
        },
    )
}
/// Windows keeps the native shared-mode mix format, avoiding converted WASAPI formats that
/// some drivers advertise but reject when opening a stream. When RustCord can't play that
/// one, or it doesn't open, plain stereo is next: Windows converts it to whatever the
/// device runs at (CPAL opens speakers with AUTOCONVERTPCM). Elsewhere prefer 48 kHz in
/// stereo, or else with the fewest channels, and fall back to the default.
fn select_output_configs<I: Iterator<Item = cpal::SupportedStreamConfigRange>>(
    native_mix: bool,
    default: impl FnOnce() -> Result<cpal::SupportedStreamConfig, &'static str>,
    supported: impl FnOnce() -> Result<I, &'static str>,
) -> Result<Vec<cpal::SupportedStreamConfig>, &'static str> {
    if native_mix {
        let stereo = cpal::SupportedStreamConfig::new(
            2,
            48_000,
            cpal::SupportedBufferSize::Unknown,
            cpal::SampleFormat::F32,
        );
        return Ok(default().and_then(checked).into_iter().chain([stereo]).collect());
    }
    supported()?
        .take(64)
        .filter(|config| {
            (1..=8).contains(&config.channels()) && supported_format(config.sample_format())
        })
        .filter_map(|config| config.try_with_sample_rate(48_000))
        .min_by_key(|config| (config.channels() != 2, config.channels()))
        .map(Ok)
        .unwrap_or_else(|| checked(default()?))
        .map(|config| vec![config])
}
const UNSUPPORTED: &str = "Audio device format is unsupported; choose another device";
/// Virtual mixers and audio interfaces have more channels than eight, and some DACs run at
/// 384 or 768 kHz.
fn checked(
    config: cpal::SupportedStreamConfig,
) -> Result<cpal::SupportedStreamConfig, &'static str> {
    if (1..=64).contains(&config.channels())
        && (8_000..=768_000).contains(&config.sample_rate())
        && supported_format(config.sample_format())
    {
        Ok(config)
    } else {
        Err(UNSUPPORTED)
    }
}
fn supported_format(format: cpal::SampleFormat) -> bool {
    matches!(
        format,
        cpal::SampleFormat::F32
            | cpal::SampleFormat::I16
            | cpal::SampleFormat::I32
            | cpal::SampleFormat::U16
    )
}
pub(crate) fn is_fatal_error(error: &cpal::Error) -> bool {
    !matches!(
        error.kind(),
        cpal::ErrorKind::Xrun | cpal::ErrorKind::RealtimeDenied | cpal::ErrorKind::DeviceChanged
    )
}
fn input_stream<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    mut capture: Capture,
    heard: crate::past_effects::Heard,
    gate: Arc<Gate>,
    revision: u64,
) -> Result<cpal::Stream, cpal::Error>
where
    T: cpal::SizedSample,
    f32: cpal::FromSample<T>,
{
    let channels = usize::from(config.channels);
    let failure = gate.clone();
    device
        .build_input_stream(
            config,
            move |data: &[T], _| {
                crate::timer::Realtime::for_this_thread("microphone");
                if !data.is_empty() {
                    gate.input_callbacks.fetch_add(1, Ordering::Release);
                }
                heard.listen(data);
                capture.process(data, channels, &gate);
            },
            move |error| {
                if error.kind() == cpal::ErrorKind::Xrun {
                    crate::health::count(&crate::health::CAPTURE_GAPS);
                }
                if is_fatal_error(&error) {
                    // Only the first failure of a stream is logged; it runs on CPAL's thread.
                    let previous = failure
                        .input_failed_revision
                        .fetch_max(revision, Ordering::AcqRel);
                    if previous < revision {
                        log::warn!("voice audio: microphone error: {error}");
                    }
                }
            },
            None,
        )
}
fn output_stream<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    mut output: Playback,
    gate: Arc<Gate>,
    revision: u64,
) -> Result<cpal::Stream, &'static str>
where
    T: cpal::SizedSample + cpal::FromSample<f32>,
    f32: cpal::FromSample<T>,
{
    #[cfg(target_os = "windows")]
    let mut tap = crate::screen::whole_output_windows::Tap::new(config.sample_rate, device.id().ok());
    let channels = usize::from(config.channels);
    let failure = gate.clone();
    device
        .build_output_stream(
            config,
            move |data: &mut [T], _| {
                crate::timer::Realtime::for_this_thread("speaker");
                gate.output_callbacks.fetch_add(1, Ordering::Relaxed);
                gate.played_revision.store(revision, Ordering::Release);
                output.asked(data.len() / channels, Instant::now());
                output.render(data, channels, &gate);
                #[cfg(target_os = "windows")]
                tap.played(data, channels);
            },
            move |error| {
                if is_fatal_error(&error) {
                    let previous = failure
                        .failed_revision
                        .fetch_max(revision, Ordering::AcqRel);
                    if previous < revision {
                        log::warn!("voice audio: speaker error: {error}");
                    }
                }
            },
            None,
        )
        .map_err(|error| match error.kind() {
            cpal::ErrorKind::DeviceBusy => {
                "Could not open speaker device: device is busy; close other audio apps and retry"
            }
            cpal::ErrorKind::DeviceNotAvailable | cpal::ErrorKind::StreamInvalidated => {
                "Could not open speaker device: device disconnected or changed"
            }
            cpal::ErrorKind::UnsupportedConfig => {
                "Could not open speaker device: audio format is unsupported; check system sound settings"
            }
            cpal::ErrorKind::PermissionDenied => {
                "Could not open speaker device: system denied audio access"
            }
            _ => "Could not open speaker device: audio driver failed; check system sound settings",
        })
}
/// Finite samples clipped to [-1, 1]; invalid PCM becomes silence.
pub(crate) fn sanitize(sample: f32) -> f32 {
    if sample.is_finite() {
        sample.clamp(-1.0, 1.0)
    } else {
        0.0
    }
}
/// Device input to 20 ms mono 48 kHz frames: the channels that carry the voice averaged
/// (`mic::Downmix`), then band-limited resampling for devices not at 48 kHz.
struct Capture {
    media_generation: u64,
    downmix: crate::mic::Downmix,
    resampler: Option<crate::mic::Resampler>,
    framer: Framer,
}
impl Capture {
    fn process<T: cpal::SizedSample>(&mut self, data: &[T], channels: usize, gate: &Gate)
    where
        f32: cpal::FromSample<T>,
    {
        // (In this order: once it is open, the generation it opened with is seen too.)
        let open = gate.capture();
        let generation = gate.capture_generation.load(Ordering::Acquire);
        // The first buffer after a change goes: it was in part picked up before that, so
        // while you were muted.
        if !open || generation != self.media_generation {
            self.media_generation = generation;
            self.reset();
            return;
        }
        let mut values = [0.0f32; 8];
        for frame in data.chunks_exact(channels) {
            for (value, sample) in values.iter_mut().zip(frame) {
                *value = sanitize(sample.to_sample::<f32>());
            }
            let sample = self.downmix.mix(&values[..channels.min(8)]);
            self.sample(sample);
        }
        if std::mem::take(&mut self.framer.overrun) {
            // The worker fell 320 ms behind: start over from fresh audio.
            crate::health::count(&crate::health::CAPTURE_OVERRUNS);
            gate.flush.store(true, Ordering::Release);
        }
    }
    #[cfg(test)]
    fn new(rate: u32, output: rtrb::Producer<Frame>) -> Self {
        Self::with_channels(rate, 1, output)
    }
    fn with_channels(rate: u32, channels: usize, output: rtrb::Producer<Frame>) -> Self {
        Self {
            media_generation: 0,
            downmix: crate::mic::Downmix::new(channels, rate),
            resampler: crate::mic::Resampler::new(rate),
            framer: Framer { frame: [0.0; 960], index: 0, output, overrun: false },
        }
    }
    fn reset(&mut self) {
        if let Some(resampler) = &mut self.resampler {
            resampler.reset();
        }
        self.framer.index = 0;
        self.framer.frame.fill(0.0);
    }
    fn sample(&mut self, sample: f32) {
        match &mut self.resampler {
            Some(resampler) => resampler.process(sample, |sample| self.framer.push(sample)),
            None => self.framer.push(sample),
        }
    }
}
/// 48 kHz samples into 20 ms frames on the ring to the worker.
struct Framer {
    frame: Frame,
    index: usize,
    output: rtrb::Producer<Frame>,
    overrun: bool,
}
impl Framer {
    fn push(&mut self, sample: f32) {
        self.frame[self.index] = sample;
        self.index += 1;
        if self.index == 960 {
            self.overrun |= self.output.push(self.frame).is_err();
            self.index = 0;
        }
    }
}
/// Which of a stereo frame's sides an output channel plays. Voices are the same on both.
#[derive(Clone, Copy)]
enum Place {
    Left,
    Right,
    Middle,
    Silent,
}
impl Place {
    fn of(channel: usize, channels: usize) -> Self {
        match (channels, channel) {
            (1, _) => Self::Middle,
            (_, 0) | (4, 2) => Self::Left,
            (_, 1) | (4, 3) => Self::Right,
            // Past 7.1 the channels belong to mixers and audio interfaces, where only the
            // first two are the speakers.
            (9.., _) => Self::Silent,
            // Systems disagree on where the centre and the rear pair are, so the rest of a
            // surround set plays both sides.
            _ => Self::Middle,
        }
    }
}
/// Mixed 20 ms stereo 48 kHz frames to the device rate and its channels.
struct Playback {
    media_generation: u64,
    input: rtrb::Consumer<Stereo>,
    frame: Stereo,
    index: usize,
    /// "Listen to Microphone": your own voice, added to the mix sample by sample.
    monitor: rtrb::Consumer<Frame>,
    monitor_frame: Frame,
    monitor_index: usize,
    /// What was played (mono at 48 kHz, before the device's rate), handed to the worker's
    /// echo canceller 20 ms at a time.
    played: rtrb::Producer<Frame>,
    played_frame: Frame,
    played_index: usize,
    previous: [f32; 2],
    next: [f32; 2],
    phase: f64,
    step: f64,
    /// Speech is playing (the queue has not run dry since it started).
    playing: bool,
    /// When the device last asked for sound.
    asked_at: Option<Instant>,
    /// Samples (at 48 kHz) asked for at the same moment, before this request and with it.
    earlier: usize,
    at_once: usize,
    /// The largest `at_once` of these two seconds and the two before.
    largest: [usize; 2],
    measured: usize,
    /// Frames that must wait before speech starts: what the device asks for at once,
    /// rounded up, and one more for a late frame.
    cushion: usize,
    /// Frame times already spent waiting for the cushion.
    waited: usize,
    /// Silent frames since speech last played, to tell a gap from the end of speech.
    silent: u8,
}
impl Playback {
    fn render<T: cpal::SizedSample + cpal::FromSample<f32>>(
        &mut self,
        data: &mut [T],
        channels: usize,
        gate: &Gate,
    ) {
        let generation = gate.playback_generation.load(Ordering::Acquire);
        if generation != self.media_generation {
            self.media_generation = generation;
            self.reset();
        }
        if !gate.playback() {
            self.reset();
            data.fill(T::from_sample(0.0));
        } else {
            // Rounded to whole samples first: 20 ms at 44.1 kHz is one frame, not a bit more.
            let request = ((data.len() / channels) as f64 * self.step).round() as usize;
            self.at_once = std::mem::take(&mut self.earlier) + request;
            // The largest of the last 2 to 4 seconds: one late wake-up does not count forever.
            self.largest[0] = self.largest[0].max(self.at_once);
            self.cushion = (self.largest[0].max(self.largest[1]).div_ceil(960) + 1).clamp(CUSHION, CUSHION_MAX);
            self.measured += request;
            if self.measured >= 96_000 {
                self.measured = 0;
                self.largest = [0, self.largest[0]];
            }
            for frame in data.chunks_mut(channels) {
                let [left, right] = self.sample().map(sanitize);
                for (channel, out) in frame.iter_mut().enumerate() {
                    *out = T::from_sample(match Place::of(channel, channels) {
                        Place::Left => left,
                        Place::Right => right,
                        Place::Middle => (left + right) / 2.0,
                        Place::Silent => 0.0,
                    });
                }
            }
        }
    }
    /// The device asks for sound at `now`. PipeWire can ask twice in a row and then not for
    /// a while, which empties the queue like one large request.
    fn asked(&mut self, samples: usize, now: Instant) {
        let length = samples as f64 * self.step / 48_000.0;
        let again = self.asked_at.is_some_and(|at| now.duration_since(at).as_secs_f64() < length / 4.0);
        self.earlier = if again { self.at_once } else { 0 };
        self.asked_at = Some(now);
    }
    fn new(rate: u32, input: rtrb::Consumer<Stereo>) -> Self {
        Self {
            media_generation: 0,
            input,
            frame: [[0.0; 2]; 960],
            index: 960,
            // Nothing to listen to, and nobody told what played, until `build_output`
            // connects the worker's rings.
            monitor: rtrb::RingBuffer::new(1).1,
            monitor_frame: [0.0; 960],
            monitor_index: 960,
            played: rtrb::RingBuffer::new(1).0,
            played_frame: [0.0; 960],
            played_index: 0,
            previous: [0.0; 2],
            next: [0.0; 2],
            phase: 1.0,
            step: 48_000.0 / f64::from(rate),
            playing: false,
            asked_at: None,
            earlier: 0,
            at_once: 0,
            largest: [0; 2],
            measured: 0,
            cushion: CUSHION,
            waited: 0,
            silent: u8::MAX,
        }
    }
    fn reset(&mut self) {
        for _ in 0..QUEUE {
            if self.input.pop().is_err() {
                break;
            }
        }
        self.playing = false;
        self.waited = 0;
        self.silent = u8::MAX;
        while self.monitor.pop().is_ok() {}
        self.monitor_frame.fill(0.0);
        self.monitor_index = 960;
        self.played_index = 0;
        self.frame.fill([0.0; 2]);
        self.index = 960;
        self.previous = [0.0; 2];
        self.next = [0.0; 2];
        self.phase = 1.0;
    }
    /// The next 20 ms to play. An empty queue plays silence; speech then (re)starts with
    /// a cushion of at least two frames, and a queue left long by a catch-up is shortened
    /// in the pauses between words rather than by cutting speech.
    fn next_frame(&mut self) -> Stereo {
        let queued = self.input.slots();
        if queued == 0 {
            self.playing = false;
            self.waited = 0;
            self.silent = self.silent.saturating_add(1);
            return [[0.0; 2]; 960];
        }
        if !self.playing {
            // All frames of one request are taken at the same moment, so the wait has to
            // outlast the request for new frames to arrive. Then the tail of speech plays.
            if queued < self.cushion && self.waited + 1 < self.cushion {
                self.waited += 1;
                self.silent = self.silent.saturating_add(1);
                return [[0.0; 2]; 960];
            }
            // Speech that stopped for at most 100 ms (and the longer wait for a larger
            // cushion) and came back was interrupted.
            if usize::from(self.silent) <= 5 + self.cushion - CUSHION {
                crate::health::count(&crate::health::PLAYBACK_GAPS);
            }
            self.playing = true;
        }
        self.silent = 0;
        let mut frame = self.input.pop().unwrap_or([[0.0; 2]; 960]);
        loop {
            let waiting = self.input.slots();
            let quiet = frame.as_flattened().iter().all(|sample| sample.abs() < 0.004);
            if waiting < TRIM_QUIET + self.cushion - CUSHION || (waiting < TRIM_ALWAYS && !quiet) {
                break;
            }
            let Ok(next) = self.input.pop() else { break };
            crate::health::count(&crate::health::PLAYBACK_TRIMMED);
            frame = next;
        }
        frame
    }
    fn pull(&mut self) -> [f32; 2] {
        if self.index == 960 {
            self.frame = self.next_frame();
            self.index = 0;
        }
        if self.monitor_index == 960 {
            self.monitor_frame = self.monitor.pop().unwrap_or([0.0; 960]);
            self.monitor_index = 0;
        }
        let own = self.monitor_frame[self.monitor_index];
        let value = self.frame[self.index].map(|sample| sanitize(sample + own));
        self.index += 1;
        self.monitor_index += 1;
        self.played_frame[self.played_index] = (value[0] + value[1]) / 2.0;
        self.played_index += 1;
        if self.played_index == 960 {
            self.played_index = 0;
            // A full ring (the worker is 320 ms behind) drops the frame.
            let _ = self.played.push(self.played_frame);
        }
        value
    }
    fn sample(&mut self) -> [f32; 2] {
        while self.phase >= 1.0 {
            self.previous = self.next;
            self.next = self.pull();
            self.phase -= 1.0;
        }
        let phase = self.phase as f32;
        let value = std::array::from_fn(|side| self.previous[side] + (self.next[side] - self.previous[side]) * phase);
        self.phase += self.step;
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ready_gate() -> Gate {
        let gate = Gate::default();
        gate.ready.store(true, Ordering::Release);
        assert!(gate.acknowledge(gate.revision.load(Ordering::Acquire)));
        gate
    }
    fn audio_without_devices() -> Audio {
        Audio {
            gate: Arc::new(Gate::default()),
            thread: std::thread::current(),
            sounds: std::sync::Mutex::new(crate::mic_sound::channel().0),
        }
    }

    #[test]
    fn listened_microphone_is_mixed_into_playback_and_silenced_when_deafened() {
        let gate = ready_gate();
        let (mut send, receive) = rtrb::RingBuffer::new(8);
        let (mut own, monitor) = rtrb::RingBuffer::new(3);
        let mut playback = Playback::new(48_000, receive);
        playback.monitor = monitor;
        send.push(both(&[0.25; 960])).unwrap();
        send.push(both(&[0.0; 960])).unwrap();
        own.push([0.5; 960]).unwrap();
        let mut rendered = [0.0_f32; 960];
        playback.render(&mut rendered, 1, &gate);
        // The first sample interpolates from silence; the rest is the sum.
        assert!(rendered[8..].iter().all(|s| (*s - 0.75).abs() < 1e-6));
        // Only your own voice, nobody else talking.
        own.push([0.5; 960]).unwrap();
        playback.render(&mut rendered, 1, &gate);
        assert!(rendered[8..].iter().all(|s| (*s - 0.5).abs() < 1e-6));
        own.push([0.5; 960]).unwrap();
        gate.deafened.store(true, Ordering::Release);
        playback.render(&mut rendered, 1, &gate);
        assert_eq!(rendered, [0.0; 960]);
        assert!(own.push([0.5; 960]).is_ok(), "deafening drains the listen queue");
    }

    #[test]
    fn playback_tells_the_echo_canceller_what_it_played() {
        let gate = ready_gate();
        let (mut send, receive) = rtrb::RingBuffer::new(8);
        let (mut own, monitor) = rtrb::RingBuffer::new(3);
        let (played, mut reference) = rtrb::RingBuffer::new(QUEUE);
        // A 44.1 kHz device: the reference stays at 48 kHz, in whole 20 ms frames.
        let mut playback = Playback::new(44_100, receive);
        playback.monitor = monitor;
        playback.played = played;
        // It asks for more than 20 ms at once, so speech starts with three frames.
        send.push(both(&[0.25; 960])).unwrap();
        send.push(both(&[0.125; 960])).unwrap();
        send.push(both(&[0.125; 960])).unwrap();
        own.push([0.5; 960]).unwrap();
        let mut rendered = [0.0_f32; 1_000];
        playback.render(&mut rendered, 1, &gate);
        assert_eq!(reference.pop().unwrap(), [0.75; 960], "the call and your own voice");
        assert!(reference.pop().is_err(), "the second frame is not finished yet");
        // Deafening plays nothing, and the unfinished frame is forgotten.
        gate.deafened.store(true, Ordering::Release);
        playback.render(&mut rendered, 1, &gate);
        gate.deafened.store(false, Ordering::Release);
        for _ in 0..3 {
            send.push(both(&[0.25; 960])).unwrap();
        }
        playback.render(&mut rendered, 1, &gate);
        assert_eq!(reference.pop().unwrap(), [0.25; 960]);
    }

    #[test]
    fn rapid_mute_toggles_never_flush_playback_and_end_in_the_latest_state() {
        let audio = audio_without_devices();
        let gate = &audio.gate;
        let generations = || {
            (
                gate.capture_generation.load(Ordering::Acquire),
                gate.playback_generation.load(Ordering::Acquire),
            )
        };
        for _ in 0..10 {
            audio.set_controls(true, false);
            audio.set_controls(false, false);
        }
        assert_eq!(generations(), (20, 0));
        assert!(!gate.muted.load(Ordering::Acquire) && !gate.deafened.load(Ordering::Acquire));
        // Repeating the current state is a no-op.
        audio.set_controls(false, false);
        assert_eq!(generations(), (20, 0));
        // Deafening implies muted; a deafen burst from muted leaves capture untouched.
        audio.set_controls(true, false);
        for _ in 0..3 {
            audio.set_controls(true, true);
            audio.set_controls(true, false);
        }
        assert_eq!(generations(), (21, 6));
        audio.set_controls(false, true);
        assert!(gate.muted.load(Ordering::Acquire) && gate.deafened.load(Ordering::Acquire));
        audio.set_controls(false, false);
        assert!(!gate.muted.load(Ordering::Acquire) && !gate.deafened.load(Ordering::Acquire));
    }

    #[test]
    fn device_readiness_rejects_stale_open_and_fast_security_transitions() {
        let audio = audio_without_devices();
        audio.set_ready(true);
        let first = audio.gate.revision.load(Ordering::Acquire);
        assert!(!audio.gate.is_ready());
        assert!(audio.gate.acknowledge(first));
        assert!(audio.gate.is_ready() && audio.gate.capture() && audio.gate.playback());
        audio.set_ready(false);
        assert!(!audio.gate.is_ready() && !audio.gate.capture() && !audio.gate.playback());
        audio.set_ready(true); // Worker has not observed the intervening pause.
        let second = audio.gate.revision.load(Ordering::Acquire);
        assert_eq!(first, second); // Established devices survive a security pause.
        assert!(audio.gate.is_ready());
        assert_eq!(audio.gate.capture_generation.load(Ordering::Acquire), 1);
        assert_eq!(audio.gate.playback_generation.load(Ordering::Acquire), 1);
        // A pause while devices are still opening must invalidate their late result.
        audio.gate.acknowledged_revision.store(0, Ordering::Release);
        audio.set_ready(false);
        audio.set_ready(true);
        let pending = audio.gate.revision.load(Ordering::Acquire);
        assert_ne!(second, pending);
        assert!(!audio.gate.acknowledge(second));
        assert!(audio.gate.acknowledge(pending));
        // A failing device pauses media until the worker reopens it.
        audio.gate.failed_revision.store(pending, Ordering::Release);
        assert!(!audio.gate.is_ready());
        // Dropping stops everything.
        let gate = audio.gate.clone();
        drop(audio);
        assert!(gate.stopped.load(Ordering::Acquire) && !gate.capture() && !gate.playback());
    }

    #[test]
    fn default_device_polling_follows_only_a_confirmed_change() {
        assert!(!default_device_changed(None, || {
            panic!("Unopened devices have no default to follow")
        }));
        assert!(!default_device_changed(Some("a"), || None));
        assert!(!default_device_changed(Some("a"), || Some("a".into())));
        assert!(default_device_changed(Some("a"), || Some("b".into())));
        // A chosen device in use is never polled; a missing one is switched back to.
        let never = || -> Option<String> { panic!("A chosen device in use needs no polling") };
        assert!(!chosen_device_changed(Some("mic"), Some("mic"), never, |_| panic!()));
        assert!(chosen_device_changed(Some("default"), Some("mic"), || None, |id| id == "mic"));
        assert!(!chosen_device_changed(Some("default"), Some("mic"), || Some("default".into()), |_| false));
        assert!(chosen_device_changed(Some("a"), Some("mic"), || Some("b".into()), |_| false));
        assert!(!chosen_device_changed(None, Some("mic"), || None, |_| true));
    }

    /// A microphone that takes its time to refuse must not hold up the call (every few
    /// seconds everybody was silent for half a second).
    #[test]
    fn opening_the_microphone_again_keeps_nobody_waiting() {
        let mut opener = Opener::with(|wanted, _| {
            std::thread::sleep(Duration::from_millis(150));
            *wanted = None;
            Err("it doesn't open".into())
        });
        let asked = Instant::now();
        opener.ask(7, Some("headset".into()));
        assert!(opener.busy && opener.arrived().is_none());
        assert!(asked.elapsed() < Duration::from_millis(100));
        let opened = loop {
            if let Some(opened) = opener.arrived() {
                break opened;
            }
            assert!(asked.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(5));
        };
        assert!(!opener.busy && opened.input.is_err());
        assert_eq!((opened.revision, opened.asked.as_deref(), opened.wanted), (7, Some("headset"), None));
    }

    #[test]
    fn mute_and_deafen_gate_each_direction_without_devices() {
        let audio = audio_without_devices();
        let (capture_send, mut captured) = rtrb::RingBuffer::new(8);
        let mut capture = Capture::new(48_000, capture_send);
        let (mut playback_send, playback_receive) = rtrb::RingBuffer::new(8);
        let mut playback = Playback::new(48_000, playback_receive);
        let mut rendered = [1.0_f32; 2];
        // Not secured yet: nothing is captured, playback is silent.
        playback_send.push(both(&[0.25; 960])).unwrap();
        capture.process(&[0.25_f32; 961], 1, &audio.gate);
        playback.render(&mut rendered, 1, &audio.gate);
        assert!(captured.pop().is_err());
        assert_eq!(rendered, [0.0; 2]);
        audio.set_ready(true);
        assert!(
            audio
                .gate
                .acknowledge(audio.gate.revision.load(Ordering::Acquire))
        );
        playback.reset();
        playback_send.push(both(&[0.25; 960])).unwrap();
        playback_send.push(both(&[0.25; 960])).unwrap();
        playback.render(&mut rendered, 1, &audio.gate);
        assert_eq!(rendered, [0.0, 0.25]);
        capture.process(&[0.25_f32; 961], 1, &audio.gate);
        assert_eq!(captured.pop().unwrap(), [0.25; 960]);

        audio.set_controls(true, false);
        capture.process(&[0.75_f32; 961], 1, &audio.gate);
        assert!(captured.pop().is_err());
        playback.render(&mut rendered, 1, &audio.gate);
        // Muting the microphone never drops what you are hearing.
        assert_eq!(rendered, [0.25; 2]);
        audio.set_controls(false, true);
        playback_send.push(both(&[0.75; 960])).unwrap();
        capture.process(&[0.75_f32; 961], 1, &audio.gate);
        playback.render(&mut rendered, 1, &audio.gate);
        assert!(captured.pop().is_err(), "deafen implies mute");
        assert_eq!(rendered, [0.0; 2]);
        audio.set_controls(false, false);
        // (What was picked up before you unmuted.)
        capture.process(&[0.75_f32; 961], 1, &audio.gate);
        assert!(captured.pop().is_err());
        capture.process(&[0.25_f32; 961], 1, &audio.gate);
        assert_eq!(captured.pop().unwrap(), [0.25; 960]);
        audio.gate.stopped.store(true, Ordering::Release);
        capture.process(&[0.75_f32; 961], 1, &audio.gate);
        playback_send.push(both(&[0.75; 960])).unwrap();
        playback.render(&mut rendered, 1, &audio.gate);
        assert!(captured.pop().is_err());
        assert_eq!(rendered, [0.0; 2]);
    }

    #[test]
    fn push_to_mute_closes_the_microphone_itself() {
        let gate = ready_gate();
        let (send, mut captured) = rtrb::RingBuffer::new(8);
        let mut capture = Capture::new(48_000, send);
        // Half a frame from before the key goes down...
        capture.process(&[0.25_f32; 480], 1, &gate);
        gate.hold_mute(true);
        assert!(!gate.capture() && gate.playback(), "you keep hearing the others");
        assert!(!gate.muted.load(Ordering::Acquire), "your own mute is another switch");
        capture.process(&[0.75_f32; 1920], 1, &gate);
        assert!(captured.pop().is_err());
        // ...isn't joined to what comes after it, and the send gate and effects start anew.
        gate.hold_mute(false);
        assert!(gate.capture() && gate.flush.swap(false, Ordering::AcqRel));
        // Nor is the buffer sent that was being filled as the key came up.
        capture.process(&[0.75_f32; 1920], 1, &gate);
        assert!(captured.pop().is_err());
        capture.process(&[0.5_f32; 961], 1, &gate);
        assert_eq!(captured.pop().unwrap(), [0.5; 960]);
        // A press that came and went before the worker looked still drops what it heard.
        capture.process(&[0.75_f32; 480], 1, &gate);
        gate.hold_mute(false);
        assert!(gate.flush.swap(false, Ordering::AcqRel));
        capture.process(&[0.75_f32; 480], 1, &gate);
        capture.process(&[0.5_f32; 961], 1, &gate);
        assert_eq!(captured.pop().unwrap(), [0.5; 960]);
        // Letting go doesn't unmute you.
        gate.muted.store(true, Ordering::Release);
        gate.hold_mute(true);
        gate.hold_mute(false);
        assert!(!gate.capture());
        assert!([0, 2, 4].map(crate::settings::held_at) == [false; 3] && crate::settings::held_at(1));
    }

    #[test]
    fn invalid_pcm_is_silenced_and_multichannel_input_is_averaged() {
        let gate = ready_gate();
        for invalid in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let (send, mut receive) = rtrb::RingBuffer::new(8);
            let mut capture = Capture::new(48_000, send);
            capture.process(&[invalid; 961], 1, &gate);
            assert_eq!(receive.pop().unwrap(), [0.0; 960]);
            let (mut send, receive) = rtrb::RingBuffer::new(8);
            send.push(both(&[invalid; 960])).unwrap();
            send.push(both(&[invalid; 960])).unwrap();
            let mut playback = Playback::new(48_000, receive);
            let mut rendered = [1.0_f32; 960];
            playback.render(&mut rendered, 1, &gate);
            assert_eq!(rendered, [0.0; 960]);
        }
        // (Until `mic::Downmix` has heard 100 ms, every channel is averaged.)
        let (send, mut receive) = rtrb::RingBuffer::new(8);
        let mut capture = Capture::with_channels(48_000, 2, send);
        let stereo: Vec<i16> = (0..962)
            .map(|i| if i % 2 == 0 { i16::MAX } else { 0 })
            .collect();
        capture.process(&stereo, 2, &gate);
        capture.process(&stereo, 2, &gate);
        assert!(
            receive
                .pop()
                .unwrap()
                .iter()
                .all(|s| (*s - 0.5).abs() < 0.001)
        );
        // Playback fills every output channel with the same sample.
        let (mut send, receive) = rtrb::RingBuffer::new(8);
        send.push(both(&[0.5; 960])).unwrap();
        send.push(both(&[0.5; 960])).unwrap();
        let mut playback = Playback::new(48_000, receive);
        let mut rendered = [0i16; 12];
        playback.render(&mut rendered, 6, &gate);
        assert_eq!(&rendered[..6], &[0; 6]);
        assert!(rendered[6..].iter().all(|s| (*s - i16::MAX / 2).abs() <= 1));
    }

    #[test]
    fn a_microphone_has_room_for_bursts_on_windows() {
        use cpal::BufferSize;
        let expected = if cfg!(target_os = "windows") { BufferSize::Fixed(4_410) } else { BufferSize::Default };
        assert_eq!(input_buffer(44_100, false), expected);
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn pulseaudio_gives_the_microphone_in_short_pieces() {
        assert_eq!(input_buffer(48_000, true), cpal::BufferSize::Fixed(480));
    }
    /// Lists the devices as the pickers do and opens each microphone and speaker for a second
    /// (silence is played, nothing recorded is kept), telling how the sound came and went:
    /// `cargo test -p voice -- --ignored --nocapture every_device_opens`.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "needs a sound server"]
    fn every_device_opens() {
        let all = crate::settings::audio_devices();
        println!("defaults: {:?}, {:?}", all.default_input, all.default_output);
        let host = cpal::default_host();
        for (entry, input) in all.inputs.iter().map(|d| (d, true)).chain(all.outputs.iter().map(|d| (d, false))) {
            let Some(device) = chosen_device(&host, &entry.id, input) else { println!("{}: gone", entry.name); continue };
            let calls = Arc::new(std::sync::Mutex::new(Vec::<(Instant, usize)>::new()));
            let seen = calls.clone();
            let started = Instant::now();
            let stream = if input {
                let Some(Ok(config)) = input_configs(&device).next() else { println!("mic {}: no format", entry.name); continue };
                let stream_config = input_stream_config(&device, &config);
                let channels = usize::from(stream_config.channels);
                device.build_input_stream(stream_config, move |data: &[f32], _| seen.lock().unwrap().push((Instant::now(), data.len() / channels)), |e| println!("  error: {e}"), None)
            } else {
                let Ok(mut configs) = output_configs(&device) else { println!("speaker {}: no format", entry.name); continue };
                let config = configs.remove(0);
                let stream_config = output_stream_config(&device, &config);
                let channels = usize::from(stream_config.channels);
                device.build_output_stream(stream_config, move |data: &mut [f32], _| { data.fill(0.0); seen.lock().unwrap().push((Instant::now(), data.len() / channels)) }, |e| println!("  error: {e}"), None)
            };
            let stream = match stream { Ok(stream) => stream, Err(e) => { println!("{}: {e}", entry.name); continue } };
            if let Err(e) = stream.play() { println!("{}: {e}", entry.name); continue }
            let opened = started.elapsed();
            std::thread::sleep(Duration::from_secs(1));
            drop(stream);
            let calls = calls.lock().unwrap();
            let gap = calls.windows(2).map(|w| w[1].0 - w[0].0).max().unwrap_or_default();
            println!("{} {} [{}]\n  opened in {opened:.0?}; {} pieces, up to {:?} frames, {} frames, longest wait {gap:.0?}",
                if input { "mic" } else { "speaker" }, entry.name, entry.id, calls.len(),
                calls.iter().map(|c| c.1).max(), calls.iter().map(|c| c.1).sum::<usize>());
        }
        drop(host);
        for _ in 0..50 {
            let _ = cpal::default_host();
        }
        println!("threads after 50 more hosts: {}", std::fs::read_dir("/proc/self/task").unwrap().count());
    }
    /// Devices chosen before RustCord used PulseAudio are ALSA's: the call then takes the
    /// system's default ones, and hears them. Opens both (silence is played, nothing is kept):
    /// `cargo test -p voice -- --ignored a_device_chosen_through_alsa`.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "needs a sound server, a microphone and speakers"]
    fn a_device_chosen_through_alsa_falls_back_to_the_default() {
        let alsa = cpal::host_from_id(cpal::HostId::Alsa).unwrap();
        let old = |input: bool| {
            let mut ids = alsa.devices().unwrap().filter(|d| if input { d.supports_input() } else { d.supports_output() });
            ids.next().expect("an ALSA device").id().unwrap().to_string()
        };
        let (input, output) = (old(true), old(false));
        assert!(input.starts_with("alsa:") && output.starts_with("alsa:"));
        crate::settings::set_audio_settings(&crate::AudioSettings {
            input_device: Some(input),
            output_device: Some(output),
            ..Default::default()
        });
        let gate = Arc::new(ready_gate());
        let revision = gate.revision.load(Ordering::Acquire);
        let streams = Streams::open(&gate, revision, 0).unwrap();
        crate::settings::set_audio_settings(&crate::AudioSettings::default());
        let host = cpal::default_host();
        assert_eq!(host.id(), cpal::HostId::PulseAudio);
        let id = |device: Option<cpal::Device>| device.map(|d| d.id().unwrap().to_string());
        assert_eq!(streams.input_id, id(host.default_input_device()));
        assert_eq!(streams.output_id, id(host.default_output_device()));
        std::thread::sleep(Duration::from_secs(1));
        assert!(gate.input_callbacks.load(Ordering::Acquire) > 10);
        assert!(gate.output_callbacks.load(Ordering::Acquire) > 10);
        assert!(!streams.device_changed());
    }
    /// How much of 3 s of sound arrives when the reader is held up for 60 ms now and then, with
    /// CPAL's buffer and with RustCord's. Opens the default microphone; nothing is kept:
    /// `cargo test -p voice -- --ignored --nocapture a_held_up_microphone`.
    #[test]
    #[ignore = "needs a microphone"]
    fn a_held_up_microphone_loses_nothing() {
        use std::sync::atomic::AtomicUsize;
        use std::time::{Duration, Instant};
        let device = cpal::default_host().default_input_device().expect("a microphone");
        let config = input_configs(&device).next().unwrap().unwrap();
        let bytes_per_second = config.sample_rate() as usize * usize::from(config.channels()) * config.sample_format().sample_size();
        let arrived = |stream_config: cpal::StreamConfig| {
            let (bytes, gaps) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
            let (heard, lost) = (bytes.clone(), gaps.clone());
            let mut held = Instant::now();
            let stream = device
                .build_input_stream_raw(
                    stream_config,
                    config.sample_format(),
                    move |data, _| {
                        heard.fetch_add(data.bytes().len(), Ordering::Relaxed);
                        if held.elapsed() > Duration::from_millis(300) {
                            std::thread::sleep(Duration::from_millis(60));
                            held = Instant::now();
                        }
                    },
                    move |_| {
                        lost.fetch_add(1, Ordering::Relaxed);
                    },
                    None,
                )
                .unwrap();
            stream.play().unwrap();
            std::thread::sleep(Duration::from_millis(500));
            let before = bytes.load(Ordering::Relaxed);
            let start = Instant::now();
            std::thread::sleep(Duration::from_secs(3));
            let part = (bytes.load(Ordering::Relaxed) - before) as f64 / (start.elapsed().as_secs_f64() * bytes_per_second as f64);
            println!("{:?}: {:.1} % arrived, {} gaps", stream_config.buffer_size, part * 100.0, gaps.load(Ordering::Relaxed));
            part
        };
        arrived(config.config());
        assert!(arrived(input_stream_config(&device, &config)) > 0.96);
    }
    #[test]
    fn resampling_buffers_and_capture_gate_are_bounded_without_devices() {
        let gate = Gate::default();
        assert!(!gate.capture());
        gate.ready.store(true, Ordering::Release);
        assert!(gate.acknowledge(gate.revision.load(Ordering::Acquire)));
        assert!(gate.capture());
        gate.muted.store(true, Ordering::Release);
        assert!(!gate.capture());
        assert!(gate.playback());
        gate.deafened.store(true, Ordering::Release);
        assert!(!gate.playback());
        for rate in [44_100, 48_000, 96_000] {
            let (send, mut receive) = rtrb::RingBuffer::new(8);
            let mut capture = Capture::new(rate, send);
            let mut count = 0;
            for _ in 0..rate {
                capture.sample(0.25);
                while let Ok(frame) = receive.pop() {
                    assert!(frame.iter().all(|s| (*s - 0.25).abs() < 0.0001));
                    count += 960;
                }
            }
            assert!((47_040..=48_000).contains(&count));
        }
        let (mut send, receive) = rtrb::RingBuffer::new(8);
        for _ in 0..8 {
            send.push(both(&[0.5; 960])).unwrap();
        }
        assert!(send.push(both(&[0.5; 960])).is_err());
        let mut playback = Playback::new(44_100, receive);
        for _ in 0..7000 {
            assert!(playback.sample().iter().all(|side| side.is_finite()));
        }
        playback.reset();
        assert_eq!(playback.sample(), [0.0; 2]);
    }

    #[test]
    fn a_streams_left_and_right_reach_their_speakers() {
        let gate = ready_gate();
        let (l, r, m) = (0.5, -0.25, 0.125);
        for (channels, expected) in [
            (1, vec![m]),
            (2, vec![l, r]),
            (4, vec![l, r, l, r]),
            (5, vec![l, r, m, m, m]),
            (6, vec![l, r, m, m, m, m]),
            (8, vec![l, r, m, m, m, m, m, m]),
            (10, vec![l, r, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
        ] {
            let (mut send, receive) = rtrb::RingBuffer::new(8);
            let (played, mut reference) = rtrb::RingBuffer::new(QUEUE);
            let mut playback = Playback::new(48_000, receive);
            playback.played = played;
            for _ in 0..3 {
                send.push([[l, r]; 960]).unwrap();
            }
            let mut data = vec![1.0f32; channels * 960];
            playback.render(&mut data, channels, &gate);
            playback.render(&mut data, channels, &gate);
            assert_eq!(data[data.len() - channels..], expected, "{channels} channels");
            assert_eq!(reference.pop().unwrap()[500], m, "the echo canceller hears the middle");
        }
    }

    #[test]
    fn a_mixer_with_many_channels_gets_the_call_on_the_first_two() {
        let gate = Gate::default();
        gate.ready.store(true, Ordering::Release);
        assert!(gate.acknowledge(gate.revision.load(Ordering::Acquire)));
        for (channels, speakers) in [(1, 1), (2, 2), (8, 8), (16, 2)] {
            let (mut send, receive) = rtrb::RingBuffer::new(QUEUE);
            for _ in 0..QUEUE {
                send.push(both(&[0.5; 960])).unwrap();
            }
            let mut playback = Playback::new(384_000, receive);
            let mut data = vec![1.0f32; channels * 7680];
            playback.render(&mut data, channels, &gate);
            playback.render(&mut data, channels, &gate);
            let last = data.chunks_exact(channels).next_back().unwrap();
            assert_eq!(last.iter().filter(|&&sample| sample == 0.5).count(), speakers, "{channels} channels");
            assert!(last[speakers..].iter().all(|&sample| sample == 0.0));
        }
    }

    #[test]
    fn output_format_selection_keeps_windows_native_mix() {
        use cpal::{
            SampleFormat, SupportedBufferSize, SupportedStreamConfig, SupportedStreamConfigRange,
        };
        let range = |channels, min, max, format| {
            SupportedStreamConfigRange::new(
                channels,
                min,
                max,
                SupportedBufferSize::Unknown,
                format,
            )
        };
        let default = |channels, rate, format| {
            SupportedStreamConfig::new(channels, rate, SupportedBufferSize::Unknown, format)
        };
        let native = select_output_configs(
            true,
            || Ok(default(6, 44_100, SampleFormat::F32)),
            || -> Result<std::iter::Empty<SupportedStreamConfigRange>, &'static str> {
                panic!("WASAPI enumeration must not run")
            },
        )
        .unwrap();
        let stereo = default(2, 48_000, SampleFormat::F32);
        assert_eq!(native, [default(6, 44_100, SampleFormat::F32), stereo]);
        // Formats RustCord can't play, and no format at all: Windows converts plain stereo.
        for unplayable in [Ok(default(2, 48_000, SampleFormat::I24)), Err("Default audio format is unavailable")] {
            let configs = select_output_configs(true, || unplayable, || Ok(std::iter::empty())).unwrap();
            assert_eq!(configs, [stereo]);
        }
        // A 16-channel mixer and a 384 kHz DAC, elsewhere than on Windows too.
        for wide in [default(16, 48_000, SampleFormat::F32), default(2, 384_000, SampleFormat::F32)] {
            for native_mix in [true, false] {
                let configs = select_output_configs(native_mix, || Ok(wide), || Ok(std::iter::empty())).unwrap();
                assert_eq!(configs[0], wide);
            }
        }
        let voice = select_output_configs(
            false,
            || Ok(default(2, 44_100, SampleFormat::I24)),
            || {
                Ok([
                    range(2, 8_000, 192_000, SampleFormat::I24),
                    range(1, 48_000, 48_000, SampleFormat::F32),
                    range(6, 48_000, 48_000, SampleFormat::I16),
                ]
                .into_iter())
            },
        )
        .unwrap();
        assert_eq!(voice, [default(1, 48_000, SampleFormat::F32)]);
        // Stereo wherever there is a choice: streams have two sides.
        let any = [1, 2, 6].map(|channels| range(channels, 44_100, 48_000, SampleFormat::F32));
        let stereo_first = select_output_configs(false, || Err("not asked"), || Ok(any.into_iter())).unwrap();
        assert_eq!(stereo_first, [stereo]);
        for kind in [
            cpal::ErrorKind::Xrun,
            cpal::ErrorKind::RealtimeDenied,
            cpal::ErrorKind::DeviceChanged,
        ] {
            assert!(!is_fatal_error(&cpal::Error::from(kind)));
        }
        for kind in [
            cpal::ErrorKind::DeviceNotAvailable,
            cpal::ErrorKind::StreamInvalidated,
            cpal::ErrorKind::PermissionDenied,
            cpal::ErrorKind::DeviceBusy,
        ] {
            assert!(is_fatal_error(&cpal::Error::from(kind)));
        }
    }
}

#[cfg(test)]
mod cushion_tests {
    use super::*;

    /// A call's worker on this PC's speakers, silent and with its microphone muted.
    #[test]
    #[ignore = "opens the real speakers (silent)"]
    fn a_call_starts_the_real_speakers() {
        let (capture, _captured) = mpsc::sync_channel(QUEUE);
        let (playback, receive) = mpsc::sync_channel(QUEUE);
        let (failed, failure) = mpsc::channel();
        let audio = Audio::start(capture, receive, move |why| _ = failed.send(why)).unwrap();
        audio.set_controls(true, false);
        audio.set_ready(true);
        for _ in 0..100 {
            let _ = playback.try_send(both(&[0.0; 960]));
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(failure.try_recv().ok(), None);
        assert!(audio.gate.is_ready());
        assert_eq!(audio.gate.played_revision.load(Ordering::Acquire), audio.gate.revision.load(Ordering::Acquire));
    }

    #[test]
    fn speech_waits_for_a_cushion_and_a_long_queue_is_trimmed_in_pauses() {
        let (mut send, receive) = rtrb::RingBuffer::new(QUEUE);
        let mut playback = Playback::new(48_000, receive);
        // One frame alone waits one frame time, then plays (the tail of speech is kept).
        send.push(both(&[0.5; 960])).unwrap();
        assert_eq!(playback.next_frame(), both(&[0.0; 960]));
        assert_eq!(playback.next_frame(), both(&[0.5; 960]));
        assert_eq!(playback.next_frame(), both(&[0.0; 960]));
        // Two frames start at once.
        send.push(both(&[0.25; 960])).unwrap();
        send.push(both(&[0.25; 960])).unwrap();
        assert_eq!(playback.next_frame(), both(&[0.25; 960]));
        assert_eq!(playback.next_frame(), both(&[0.25; 960]));
        // A catch-up burst: loud frames all play; quiet ones are skipped while the queue
        // is long, so the delay goes away between words.
        for value in [0.5, 0.5, 0.0, 0.0, 0.0, 0.5, 0.5, 0.5, 0.5, 0.5] {
            send.push(both(&[value; 960])).unwrap();
        }
        let mut played = Vec::new();
        while playback.input.slots() > 0 {
            played.push(playback.next_frame()[0][0]);
        }
        assert_eq!(played, [0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5]);
        // Far too long a queue is shortened even without a pause.
        for _ in 0..QUEUE {
            send.push(both(&[0.5; 960])).unwrap();
        }
        playback.next_frame();
        assert!(playback.input.slots() < TRIM_ALWAYS);
    }

    /// Plays three seconds of speech, one frame every 20 ms, on a device that wakes up every
    /// `block` samples and then asks for as many times `request` samples as fit. It has been
    /// running for a while, and wakes up `offset` samples after the first frame.
    /// Returns the interruptions and the delay before speech started, in samples.
    fn play_speech(rate: u32, request: usize, block: usize, offset: usize) -> (usize, usize) {
        const FRAMES: usize = 150;
        let gate = Gate::default();
        gate.ready.store(true, Ordering::Release);
        assert!(gate.acknowledge(gate.revision.load(Ordering::Acquire)));
        let (mut send, receive) = rtrb::RingBuffer::new(QUEUE);
        let mut playback = Playback::new(rate, receive);
        let frame = rate as usize / 50;
        let (mut sent, mut heard) = (0, Vec::new());
        let mut data = vec![0.0f32; request];
        let start = Instant::now();
        let (mut wakes, mut room) = (0, 0);
        let warm_up = 20 * block;
        while wakes * block < warm_up + (FRAMES + 20) * frame {
            let now = wakes * block + offset;
            while sent < FRAMES && warm_up + sent * frame <= now {
                send.push(both(&[0.5; 960])).unwrap();
                sent += 1;
            }
            room += block;
            while room >= request {
                room -= request;
                playback.asked(request, start + Duration::from_secs_f64(now as f64 / f64::from(rate)));
                playback.render(&mut data, 1, &gate);
                heard.extend(data.iter().map(|sample| *sample > 0.1));
            }
            wakes += 1;
        }
        let first = heard.iter().position(|heard| *heard).unwrap();
        let last = heard.iter().rposition(|heard| *heard).unwrap();
        let gaps = heard[first..=last].windows(2).filter(|pair| pair[0] && !pair[1]).count();
        (gaps, (first + offset).saturating_sub(warm_up))
    }

    #[test]
    fn speech_plays_without_gaps_whatever_the_device_asks_for_at_once() {
        // 1365 and 2048 are what PipeWire's ALSA plug-in asked for in #569.
        let mut failed = Vec::new();
        for (rate, request, block) in [
            (48_000, 480, 480), (48_000, 960, 960), (48_000, 1024, 1024), (48_000, 1365, 1365),
            (48_000, 2048, 2048), (48_000, 4800, 4800), (48_000, 128, 128), (44_100, 441, 441),
            (44_100, 1024, 1024), (44_100, 2048, 2048), (48_000, 512, 1024), (48_000, 512, 2048),
            (48_000, 1024, 2048), (48_000, 1365, 1024), (48_000, 1365, 2048),
        ] {
            let frame = rate as usize / 50;
            let runs: Vec<_> = (0..frame).step_by(35).map(|offset| play_speech(rate, request, block, offset)).collect();
            let gaps: usize = runs.iter().map(|run| run.0).sum();
            let delay = runs.iter().map(|run| run.1).max().unwrap() * 1000 / rate as usize;
            println!("{rate} Hz, {request} at a time every {block}: {gaps} gaps in {} runs, starts within {delay} ms", runs.len());
            if gaps > 0 {
                failed.push((rate, request, block, gaps));
            }
        }
        assert!(failed.is_empty(), "speech was interrupted (rate, request, block, gaps): {failed:?}");
    }

    /// Plays 30 bursts of a quiet tone on the default speaker and counts the interruptions:
    /// `cargo test -p voice -- --ignored --nocapture speech_reaches_a_real_speaker`.
    #[test]
    #[ignore = "needs a speaker"]
    fn speech_reaches_a_real_speaker_without_gaps() {
        let gate = Arc::new(Gate::default());
        gate.ready.store(true, Ordering::Release);
        let revision = gate.revision.load(Ordering::Acquire);
        assert!(gate.acknowledge(revision));
        let device = cpal::default_host().default_output_device().expect("a speaker");
        let mut speakers = build_output(&device, &gate, revision, 0).unwrap();
        speakers.stream.play().unwrap();
        std::thread::sleep(Duration::from_millis(500));
        let tone: Frame = std::array::from_fn(|i| (i as f32 * std::f32::consts::TAU / 96.0).sin() * 0.05);
        crate::health::PLAYBACK_GAPS.store(0, Ordering::Relaxed);
        let mut due = Instant::now();
        for burst in 0..30 {
            for _ in 0..40 {
                let _ = speakers.output.push(both(&tone));
                due += Duration::from_millis(20);
                std::thread::sleep(due.saturating_duration_since(Instant::now()));
            }
            // A pause that is too long to count, and that starts each burst at another moment.
            due += Duration::from_millis(300 + burst * 7);
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
        }
        assert_eq!(crate::health::PLAYBACK_GAPS.load(Ordering::Relaxed), 0, "interruptions in 30 bursts");
    }
}
