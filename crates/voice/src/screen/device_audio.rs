// RustCord addition (not from Serein); MIT OR Apache-2.0 like the rest of the crate.
//! Microphone / virtual audio device capture for Go Live "Devices" streams (e.g. OBS Virtual
//! Camera paired with VB-Cable, Voicemeeter, or a capture card's audio input).
//!
//! Captures on the chosen input device (or the system default when `None`), preserves stereo
//! (mono inputs are duplicated to both channels), resamples to 48 kHz with the crate's
//! windowed-sinc [`crate::mic::Resampler`], and emits 10 ms interleaved `f32` chunks on the
//! Go Live stream's audio queue. Dropping [`DeviceAudio`] stops and joins the worker thread.
use crate::{
    audio::{chosen_device, input_config, input_stream_config, is_fatal_error, sanitize},
    mic::Resampler,
    screen::AudioChunk,
};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::sync::mpsc::Sender;

/// 10 ms of 48 kHz stereo (matches `audio_windows.rs` and fits well under `MAX_AUDIO_SAMPLES`).
const CHUNK_FRAMES: usize = 480;
const CHUNK_SAMPLES: usize = CHUNK_FRAMES * 2;
/// 16 × 10 ms = 160 ms of lock-free slack between the audio callback and the worker thread.
const RING_SLOTS: usize = 16;

#[derive(Clone, Copy)]
struct RingChunk {
    epoch: u64,
    samples: [f32; CHUNK_SAMPLES],
}

pub(super) struct DeviceAudio {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl DeviceAudio {
    pub(super) fn start(
        device_id: Option<String>,
        send: Sender<AudioChunk>,
        ready: Arc<AtomicBool>,
        epoch: Arc<AtomicU64>,
    ) -> Result<Self, &'static str> {
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let (started_tx, started_rx) = std::sync::mpsc::sync_channel::<Result<(), &'static str>>(1);
        let thread = std::thread::Builder::new()
            .name("rustcord-device-audio".into())
            .spawn(move || {
                run(device_id, send, ready, epoch, worker_stop, started_tx);
            })
            .map_err(|_| "Device audio worker could not start")?;
        let audio = Self {
            stop,
            thread: Some(thread),
        };
        match started_rx.recv_timeout(Duration::from_secs(4)) {
            Ok(Ok(())) => Ok(audio),
            Ok(Err(error)) => Err(error),
            Err(_) => Err("Device audio timed out while starting"),
        }
    }
}

impl Drop for DeviceAudio {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run(
    device_id: Option<String>,
    send: Sender<AudioChunk>,
    ready: Arc<AtomicBool>,
    epoch: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    started: std::sync::mpsc::SyncSender<Result<(), &'static str>>,
) {
    let host = cpal::default_host();
    let device = match device_id.as_deref() {
        Some(id) => match chosen_device(&host, id, true) {
            Some(device) => device,
            None => {
                let _ = started.send(Err("Selected stream audio input device is unavailable"));
                return;
            }
        },
        None => match host.default_input_device() {
            Some(device) => device,
            None => {
                let _ = started.send(Err("No default audio input device is available"));
                return;
            }
        },
    };
    let config = match input_config(&device) {
        Ok(config) => config,
        Err(error) => {
            let _ = started.send(Err(error));
            return;
        }
    };
    let stream_config = input_stream_config(&config);
    let rate = config.sample_rate();
    let channels = usize::from(stream_config.channels);
    let (writer, mut reader) = rtrb::RingBuffer::<RingChunk>::new(RING_SLOTS);
    let failed = Arc::new(AtomicBool::new(false));
    let capture = StereoCapture::new(rate, writer, ready.clone(), epoch.clone(), stop.clone());
    let stream = match config.sample_format() {
        cpal::SampleFormat::F32 => {
            build_stream::<f32>(&device, stream_config, capture, channels, failed.clone(), stop.clone())
        }
        cpal::SampleFormat::I16 => {
            build_stream::<i16>(&device, stream_config, capture, channels, failed.clone(), stop.clone())
        }
        cpal::SampleFormat::I32 => {
            build_stream::<i32>(&device, stream_config, capture, channels, failed.clone(), stop.clone())
        }
        cpal::SampleFormat::U16 => {
            build_stream::<u16>(&device, stream_config, capture, channels, failed.clone(), stop.clone())
        }
        _ => Err("Stream audio input sample format is not supported"),
    };
    let stream = match stream {
        Ok(stream) => stream,
        Err(error) => {
            let _ = started.send(Err(error));
            return;
        }
    };
    if stream.play().is_err() {
        let _ = started.send(Err(
            "Could not start stream audio input; check system microphone permission",
        ));
        return;
    }
    log::info!(
        "Go Live: device audio opened: {} ({} Hz, {} ch)",
        crate::audio::label(&device),
        rate,
        channels
    );
    let _ = started.send(Ok(()));

    while !stop.load(Ordering::Acquire) && !send.is_closed() && !failed.load(Ordering::Acquire) {
        let mut drained = false;
        while let Ok(chunk) = reader.pop() {
            drained = true;
            if stop.load(Ordering::Acquire)
                || !ready.load(Ordering::Acquire)
                || chunk.epoch != epoch.load(Ordering::Acquire)
            {
                continue;
            }
            // Reserve before allocating the Vec so a stalled stream drops cleanly.
            if let Ok(permit) = send.try_reserve()
                && !stop.load(Ordering::Acquire)
                && ready.load(Ordering::Acquire)
                && chunk.epoch == epoch.load(Ordering::Acquire)
            {
                permit.send(AudioChunk {
                    samples: chunk.samples.to_vec(),
                    epoch: chunk.epoch,
                });
            }
        }
        if !drained {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    drop(stream);
    if failed.load(Ordering::Acquire) {
        log::warn!("Go Live: device audio stopped after device error");
    }
}

fn build_stream<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    mut capture: StereoCapture,
    channels: usize,
    failed: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
) -> Result<cpal::Stream, &'static str>
where
    T: cpal::SizedSample,
    f32: cpal::FromSample<T>,
{
    device
        .build_input_stream(
            config,
            move |data: &[T], _| {
                crate::timer::Realtime::for_this_thread("stream-device-audio");
                capture.process(data, channels);
            },
            move |error| {
                if is_fatal_error(&error) && !failed.swap(true, Ordering::AcqRel) {
                    log::warn!("Go Live: device audio error: {error}");
                    stop.store(true, Ordering::Release);
                }
            },
            None,
        )
        .map_err(|_| "Could not open stream audio input; check device and microphone permission")
}

/// Real-time stereo capture framer (no heap allocation inside the audio callback).
struct StereoCapture {
    resample_l: Option<Resampler>,
    resample_r: Option<Resampler>,
    buffer: [f32; CHUNK_SAMPLES],
    index: usize,
    current_epoch: u64,
    writer: rtrb::Producer<RingChunk>,
    ready: Arc<AtomicBool>,
    epoch: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
}

impl StereoCapture {
    fn new(
        rate: u32,
        writer: rtrb::Producer<RingChunk>,
        ready: Arc<AtomicBool>,
        epoch: Arc<AtomicU64>,
        stop: Arc<AtomicBool>,
    ) -> Self {
        Self {
            resample_l: Resampler::new(rate),
            resample_r: Resampler::new(rate),
            buffer: [0.0; CHUNK_SAMPLES],
            index: 0,
            current_epoch: epoch.load(Ordering::Acquire),
            writer,
            ready,
            epoch,
            stop,
        }
    }

    fn reset(&mut self) {
        if let Some(resampler) = &mut self.resample_l {
            resampler.reset();
        }
        if let Some(resampler) = &mut self.resample_r {
            resampler.reset();
        }
        self.index = 0;
    }

    fn process<T: cpal::SizedSample>(&mut self, data: &[T], channels: usize)
    where
        f32: cpal::FromSample<T>,
    {
        if channels == 0 || self.stop.load(Ordering::Acquire) || !self.ready.load(Ordering::Acquire) {
            self.reset();
            return;
        }
        let now_epoch = self.epoch.load(Ordering::Acquire);
        if now_epoch != self.current_epoch {
            self.reset();
            self.current_epoch = now_epoch;
        }
        for frame in data.chunks_exact(channels) {
            let left = sanitize(frame[0].to_sample::<f32>());
            let right = if channels >= 2 {
                sanitize(frame[1].to_sample::<f32>())
            } else {
                left
            };
            self.push_pair(left, right);
        }
    }

    fn push_pair(&mut self, left: f32, right: f32) {
        match (&mut self.resample_l, &mut self.resample_r) {
            (Some(rl), Some(rr)) => {
                // Both resamplers run at the exact same rate, so emitted counts match per frame.
                let mut ls = [0.0f32; 16];
                let mut rs = [0.0f32; 16];
                let (mut nl, mut nr) = (0usize, 0usize);
                rl.process(left, |y| {
                    if nl < ls.len() {
                        ls[nl] = sanitize(y);
                        nl += 1;
                    }
                });
                rr.process(right, |y| {
                    if nr < rs.len() {
                        rs[nr] = sanitize(y);
                        nr += 1;
                    }
                });
                let count = nl.min(nr);
                for i in 0..count {
                    self.push_stereo(ls[i], rs[i]);
                }
            }
            _ => self.push_stereo(left, right),
        }
    }

    fn push_stereo(&mut self, left: f32, right: f32) {
        self.buffer[self.index] = left;
        self.buffer[self.index + 1] = right;
        self.index += 2;
        if self.index == CHUNK_SAMPLES {
            // A full ring drops the newest chunk cleanly instead of blocking the audio thread.
            let _ = self.writer.push(RingChunk {
                epoch: self.current_epoch,
                samples: self.buffer,
            });
            self.index = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mono_duplicates_to_stereo_and_stereo_stays_separate() {
        let ready = Arc::new(AtomicBool::new(true));
        let epoch = Arc::new(AtomicU64::new(3));
        let stop = Arc::new(AtomicBool::new(false));
        let (writer, mut reader) = rtrb::RingBuffer::new(4);
        let mut cap = StereoCapture::new(48_000, writer, ready.clone(), epoch.clone(), stop.clone());

        let mono = vec![0.25_f32; CHUNK_FRAMES];
        cap.process(&mono, 1);
        let chunk = reader.pop().unwrap();
        assert_eq!(chunk.epoch, 3);
        assert!(chunk.samples.chunks_exact(2).all(|p| p == [0.25, 0.25]));

        let mut stereo = Vec::with_capacity(CHUNK_SAMPLES);
        for _ in 0..CHUNK_FRAMES {
            stereo.push(0.5_f32);
            stereo.push(-0.75_f32);
        }
        cap.process(&stereo, 2);
        let chunk = reader.pop().unwrap();
        assert_eq!(chunk.epoch, 3);
        assert!(chunk.samples.chunks_exact(2).all(|p| p == [0.5, -0.75]));
    }

    #[test]
    fn resampling_44k1_produces_bounded_stereo_chunks() {
        let ready = Arc::new(AtomicBool::new(true));
        let epoch = Arc::new(AtomicU64::new(1));
        let stop = Arc::new(AtomicBool::new(false));
        let (writer, mut reader) = rtrb::RingBuffer::new(16);
        let mut cap = StereoCapture::new(44_100, writer, ready, epoch, stop);

        let mut input = Vec::with_capacity(4_410 * 2);
        for n in 0..4_410 {
            let s = (n as f32 * 0.05).sin() * 0.8;
            input.push(s);
            input.push(-s);
        }
        cap.process(&input, 2);
        let mut count = 0;
        while let Ok(chunk) = reader.pop() {
            count += 1;
            assert!(
                chunk
                    .samples
                    .iter()
                    .all(|&v| v.is_finite() && (-1.0..=1.0).contains(&v))
            );
            assert!(
                chunk
                    .samples
                    .chunks_exact(2)
                    .all(|p| (p[0] + p[1]).abs() < 1e-4)
            );
        }
        // 100 ms of 44.1 kHz input yields ~9–10 chunks of 10 ms at 48 kHz.
        assert!((8..=10).contains(&count), "expected ~9-10 chunks, got {count}");
    }

    #[test]
    fn unready_and_epoch_change_reset_partial_buffer() {
        let ready = Arc::new(AtomicBool::new(false));
        let epoch = Arc::new(AtomicU64::new(1));
        let stop = Arc::new(AtomicBool::new(false));
        let (writer, mut reader) = rtrb::RingBuffer::new(4);
        let mut cap = StereoCapture::new(48_000, writer, ready.clone(), epoch.clone(), stop);

        cap.process(&vec![0.5_f32; CHUNK_SAMPLES], 2);
        assert!(reader.pop().is_err(), "unready capture drops audio");

        ready.store(true, Ordering::Release);
        cap.process(&vec![0.25_f32; CHUNK_SAMPLES / 2], 2);
        assert!(reader.pop().is_err(), "partial chunk waits");

        epoch.store(2, Ordering::Release);
        cap.process(&vec![0.75_f32; CHUNK_SAMPLES], 2);
        let chunk = reader.pop().unwrap();
        assert_eq!(chunk.epoch, 2);
        assert!(chunk.samples.iter().all(|&v| (v - 0.75).abs() < 1e-6));
    }
}
