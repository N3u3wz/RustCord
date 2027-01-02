// RustCord's own (MIT OR Apache-2.0). See crates/voice/NOTICE.md.
//! Watched Go Live audio, mixed into the call's 20 ms speaker frames.
//!
//! Serein hands each watched stream's PCM to the call loop, which bridges it with
//! `stream_playout` and mixes it with the participants' voices. RustCord's call starts before
//! any stream and streams come and go, so each watch registers an input here instead.
use crate::{Frame, PlaybackFrame, Stereo, both, stream_playout::Playout};
use std::{
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicU16, AtomicU32, AtomicU64, Ordering},
        mpsc::{Receiver, SyncSender, sync_channel},
    },
    time::{Duration, Instant},
};

/// Estimated time from the call loop handing a frame to the speaker queue until it plays
/// (the audio worker's 5 ms poll, its ring buffer and the device's shared-mode buffer).
/// Video presentation follows the stream's audio by this much.
const OUTPUT_LATENCY: Duration = Duration::from_millis(40);

/// "Stream Attenuation" moves this far toward its target each 20 ms tick: down within
/// about 60 ms when someone starts talking, back up over about half a second.
const ATTENUATION_ATTACK: f32 = 0.5;
const ATTENUATION_RELEASE: f32 = 0.1;

struct Input {
    id: u64,
    audio: Mutex<Audio>,
}

struct Audio {
    receive: Receiver<PlaybackFrame>,
    /// Playback percentage, 0..=500.
    volume: Arc<AtomicU16>,
    playout: Playout,
}

#[derive(Default)]
pub(crate) struct StreamMix {
    /// Only watch changes take this lock. The call tick copies one Arc under the snapshot lock.
    changes: Mutex<()>,
    inputs: Mutex<Arc<Vec<Arc<Input>>>>,
    next_id: AtomicU64,
    /// How much the streams are lowered right now (`f32` bits, 0.0: not at all). Only the
    /// call loop's tick reads and writes it.
    lowered: AtomicU32,
}

/// Removes its input from the mix when dropped (the watch ended).
pub(crate) struct Registration {
    mix: Weak<StreamMix>,
    id: u64,
}
impl Drop for Registration {
    fn drop(&mut self) {
        if let Some(mix) = self.mix.upgrade() {
            mix.change(|inputs| inputs.retain(|input| input.id != self.id));
        }
    }
}

impl StreamMix {
    fn snapshot(&self) -> Arc<Vec<Arc<Input>>> {
        self.inputs.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }

    /// Build the replacement outside the snapshot lock. A slow registration cannot
    /// interrupt streams already playing, even while allocating their queues.
    fn change(&self, update: impl FnOnce(&mut Vec<Arc<Input>>)) {
        let _writer = self.changes.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut next = self.snapshot();
        update(Arc::make_mut(&mut next));
        let mut current = self.inputs.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        std::mem::swap(&mut *current, &mut next);
    }

    /// Add one watched stream: its PCM goes into the returned sender (eight frames deep).
    pub fn register(
        self: &Arc<Self>,
        volume: Arc<AtomicU16>,
    ) -> (SyncSender<PlaybackFrame>, Registration) {
        let (send, receive) = sync_channel(8);
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let input = Arc::new(Input {
            id,
            audio: Mutex::new(Audio { receive, volume, playout: Playout::default() }),
        });
        self.change(|inputs| inputs.push(input));
        (
            send,
            Registration {
                mix: Arc::downgrade(self),
                id,
            },
        )
    }

    /// How many watched streams are in the mix.
    #[cfg(test)]
    pub fn inputs(&self) -> usize {
        self.snapshot().len()
    }

    /// True when watched Go Live audio should be routed to its own output device.
    pub fn has_separate_output(&self) -> bool {
        let Some(stream_out) = crate::settings::wanted_stream_output() else {
            return false;
        };
        Some(stream_out) != crate::settings::wanted_devices().1
    }

    /// One call tick with separate call-voice and watched-stream outputs.
    pub fn mix_split(&self, call: Option<Frame>, enabled: bool, stalled: bool, talking: bool) -> (Option<Stereo>, Option<Stereo>) {
        let voices = crate::settings::voices();
        let call = call.map(|mut frame| {
            crate::settings::scale(&mut frame, voices);
            both(&frame)
        });
        let inputs = self.snapshot();
        if inputs.is_empty() {
            return (call, None);
        }
        let streams = crate::settings::streams();
        let target = if talking && voices > 0.0 { crate::settings::stream_attenuation() } else { 0.0 };
        let from = f32::from_bits(self.lowered.load(Ordering::Relaxed));
        let rate = if target > from { ATTENUATION_ATTACK } else { ATTENUATION_RELEASE };
        let mut to = from + (target - from) * rate;
        if (to - target).abs() < 0.001 {
            to = target;
        }
        self.lowered.store(to.to_bits(), Ordering::Relaxed);
        let step = (to - from) / 960.0;
        let mut output: Option<Stereo> = None;
        let boost = crate::volume_limit() > 200;
        for input in inputs.iter() {
            // Only the call loop accesses the receiver and its playout cursor.
            let mut audio = input.audio.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let Audio { receive, volume, playout } = &mut *audio;
            let Some(frame) = playout.next(receive, volume.load(Ordering::Relaxed), enabled, stalled) else {
                continue;
            };
            if let Some(presentation) = &frame.presentation {
                presentation.played(Instant::now() + OUTPUT_LATENCY);
            }
            let mixed = output.get_or_insert([[0.0; 2]; 960]);
            for (i, (out, sample)) in mixed.iter_mut().zip(frame.samples).enumerate() {
                let gain = streams * (1.0 - (from + step * (i + 1) as f32));
                for (out, sample) in out.iter_mut().zip(sample) {
                    let sum = *out + sample * gain;
                    *out = if boost { sum } else { sum.clamp(-1.0, 1.0) };
                }
            }
        }
        (call, output)
    }

    /// One call tick: add every watched stream, in stereo, to `call` (None when no
    /// participant spoke), which plays on both sides.
    /// While `enabled` is false (deafened, or the call is not secure) queued PCM is dropped.
    /// While `talking` (someone else in the call is heard) the streams play lower by the
    /// "Stream Attenuation" setting, ramped across the frame so the change doesn't click.
    pub fn mix(&self, call: Option<Frame>, enabled: bool, stalled: bool, talking: bool) -> Option<Stereo> {
        let voices = crate::settings::voices();
        let call = call.map(|mut frame| {
            crate::settings::scale(&mut frame, voices);
            both(&frame)
        });
        let inputs = self.snapshot();
        if inputs.is_empty() {
            return call;
        }
        let streams = crate::settings::streams();
        let target = if talking && voices > 0.0 { crate::settings::stream_attenuation() } else { 0.0 };
        let from = f32::from_bits(self.lowered.load(Ordering::Relaxed));
        let rate = if target > from { ATTENUATION_ATTACK } else { ATTENUATION_RELEASE };
        let mut to = from + (target - from) * rate;
        if (to - target).abs() < 0.001 {
            to = target;
        }
        self.lowered.store(to.to_bits(), Ordering::Relaxed);
        let step = (to - from) / 960.0;
        let mut output = call;
        let boost = crate::volume_limit() > 200;
        for input in inputs.iter() {
            // Only the call loop accesses the receiver and its playout cursor.
            let mut audio = input.audio.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let Audio { receive, volume, playout } = &mut *audio;
            let Some(frame) = playout.next(receive, volume.load(Ordering::Relaxed), enabled, stalled) else {
                continue;
            };
            if let Some(presentation) = &frame.presentation {
                // Lock-free: lets the watched video follow this audio's estimated playout.
                presentation.played(Instant::now() + OUTPUT_LATENCY);
            }
            let mixed = output.get_or_insert([[0.0; 2]; 960]);
            for (i, (out, sample)) in mixed.iter_mut().zip(frame.samples).enumerate() {
                let gain = streams * (1.0 - (from + step * (i + 1) as f32));
                for (out, sample) in out.iter_mut().zip(sample) {
                    let sum = *out + sample * gain;
                    *out = if boost { sum } else { sum.clamp(-1.0, 1.0) };
                }
            }
        }
        output
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_watch_change_in_progress_does_not_silence_an_existing_stream() {
        let _serial = crate::settings::test_serial();
        let mix = Arc::new(StreamMix::default());
        let (send, _registration) = mix.register(Arc::new(AtomicU16::new(100)));
        for _ in 0..3 {
            send.send([0.25; 960].into()).unwrap();
        }
        let _changing = mix.changes.lock().unwrap();
        assert_eq!(mix.mix(None, true, false, false).unwrap()[0], [0.25; 2]);
    }

    #[test]
    fn mixer_keeps_the_voice_and_stream_sliders_independent() {
        let _serial = crate::settings::test_serial();
        crate::set_audio_settings(&crate::AudioSettings { voices: 0.5, streams: 0.25, ..Default::default() });
        let mix = Arc::new(StreamMix::default());
        assert_eq!(mix.mix(Some([0.5; 960]), true, false, false).unwrap()[0], [0.25; 2]);
        let (send, _registration) = mix.register(Arc::new(AtomicU16::new(100)));
        for _ in 0..3 {
            send.send([0.5; 960].into()).unwrap();
        }
        let sum = mix.mix(Some([0.5; 960]), true, false, false).unwrap();
        crate::set_audio_settings(&crate::AudioSettings::default());
        assert_eq!(sum[0], [0.375; 2]);
    }

    #[test]
    fn watched_audio_mixes_with_the_call_at_its_volume_and_leaves_with_its_watch() {
        let _serial = crate::settings::test_serial();
        let mix = Arc::new(StreamMix::default());
        assert_eq!(mix.mix(None, true, false, false), None);
        let volume = Arc::new(AtomicU16::new(50));
        let (send, registration) = mix.register(volume.clone());
        // The bridge starts after three frames of headroom.
        for _ in 0..3 {
            send.send([0.4; 960].into()).unwrap();
        }
        let mixed = mix.mix(Some([0.1; 960]), true, false, false).unwrap();
        assert!((mixed[0][1] - 0.3).abs() < 1e-6, "{:?}", mixed[0]);
        let alone = mix.mix(None, true, false, false).unwrap();
        assert!((alone[0][0] - 0.2).abs() < 1e-6);
        // Deafened: queued stream audio is dropped, the call frame passes through.
        assert_eq!(mix.mix(Some([0.0; 960]), false, false, false), Some([[0.0; 2]; 960]));
        volume.store(0, Ordering::Relaxed);
        for _ in 0..3 {
            send.send([0.4; 960].into()).unwrap();
        }
        assert_eq!(mix.mix(None, true, false, false), None);
        drop(registration);
        assert!(mix.snapshot().is_empty());
    }

    #[test]
    fn stream_attenuation_lowers_streams_only_while_others_talk() {
        let _serial = crate::settings::test_serial();
        let mix = Arc::new(StreamMix::default());
        let (send, _registration) = mix.register(Arc::new(AtomicU16::new(100)));
        let tick = |talking: bool| {
            send.send([0.4; 960].into()).unwrap();
            mix.mix(None, true, false, talking).map(|frame| frame[959][0])
        };
        crate::settings::set_audio_settings(&crate::settings::AudioSettings {
            stream_attenuation: 0.5,
            ..Default::default()
        });
        // Three frames of headroom first, at full volume while nobody talks.
        for _ in 0..2 {
            assert_eq!(tick(false), None);
        }
        assert_eq!(tick(false), Some(0.4));
        // Talking: down to half within a few ticks, never below.
        let mut last = 0.4;
        for _ in 0..12 {
            let now = tick(true).unwrap();
            assert!(now <= last && now >= 0.2 - 1e-6, "{now}");
            last = now;
        }
        assert!((last - 0.2).abs() < 1e-3, "{last}");
        // Quiet again: back up to full volume, more slowly.
        let first = tick(false).unwrap();
        assert!(first > 0.2 && first < 0.25, "{first}");
        for _ in 0..80 {
            last = tick(false).unwrap();
        }
        assert!((last - 0.4).abs() < 1e-6, "{last}");
        crate::settings::set_audio_settings(&crate::settings::AudioSettings::default());
    }
}
