//! Microphone audio capture via `cpal`, normalized to 16 kHz mono `f32` for `TinyASR`.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::error::Error;
use std::sync::{Arc, Condvar, Mutex, PoisonError};

const TARGET_SAMPLE_RATE: u32 = tinyasr::SAMPLE_RATE;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChunkStatus {
    More,
    Stopped,
    Aborted,
}

struct QueueInner {
    samples: Vec<f32>,
    stopped: bool,
    aborted: bool,
}

pub struct AudioChunkQueue {
    inner: Mutex<QueueInner>,
    cv: Condvar,
    input_rate: u32,
}

impl AudioChunkQueue {
    pub fn new(input_rate: u32) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(QueueInner {
                samples: Vec::new(),
                stopped: false,
                aborted: false,
            }),
            cv: Condvar::new(),
            input_rate,
        })
    }

    pub fn input_rate(&self) -> u32 {
        self.input_rate
    }

    pub fn push_samples(&self, mono: &[f32]) {
        self.push_interleaved(mono, 1, |s| s);
    }

    pub(crate) fn push_interleaved<T: Copy>(
        &self,
        data: &[T],
        channels: usize,
        to_f32: impl Fn(T) -> f32,
    ) {
        if channels == 0 || data.is_empty() {
            return;
        }
        let appended = {
            let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            if guard.stopped || guard.aborted {
                return;
            }
            let before = guard.samples.len();
            push_mono_slice(&mut guard.samples, data, channels, to_f32);
            guard.samples.len() > before
        };
        if appended {
            self.cv.notify_one();
        }
    }

    pub fn close_stopped(&self) {
        {
            let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            guard.stopped = true;
        }
        self.cv.notify_all();
    }

    pub fn close_aborted_if_open(&self) {
        let changed = {
            let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            if !guard.stopped && !guard.aborted {
                guard.aborted = true;
                true
            } else {
                false
            }
        };
        if changed {
            self.cv.notify_all();
        }
    }

    pub fn wait_chunk(&self, out: &mut Vec<f32>) -> ChunkStatus {
        out.clear();
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        while guard.samples.is_empty() && !guard.stopped && !guard.aborted {
            guard = self.cv.wait(guard).unwrap_or_else(PoisonError::into_inner);
        }
        if guard.aborted {
            return ChunkStatus::Aborted;
        }
        // Swap preserves `out`'s cleared capacity inside the queue so mic callbacks stop reallocating.
        std::mem::swap(&mut guard.samples, out);
        if guard.stopped {
            ChunkStatus::Stopped
        } else {
            ChunkStatus::More
        }
    }
}

/// Pure-Rust `sin`/`cos` for `omega` in `(0, PI)` so Kani never sees foreign `libm` calls.
fn sin_cos_unit(omega: f64) -> (f64, f64) {
    use std::f64::consts::PI;
    // Reflect around PI / 2 so |x| <= PI / 2 for accurate 5-term Taylor evaluation.
    let (x, cos_sign) = if omega <= PI * 0.5 {
        (omega, 1.0)
    } else {
        (PI - omega, -1.0)
    };
    let x2 = x * x;
    let x3 = x2 * x;
    let x4 = x2 * x2;
    let x5 = x4 * x;
    let x6 = x4 * x2;
    let x7 = x6 * x;
    let x8 = x4 * x4;
    let x9 = x8 * x;
    let sin_w = x - x3 / 6.0 + x5 / 120.0 - x7 / 5_040.0 + x9 / 362_880.0;
    let cos_w = (1.0 - x2 / 2.0 + x4 / 24.0 - x6 / 720.0 + x8 / 40_320.0) * cos_sign;
    (sin_w, cos_w)
}

struct LowPassBiquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    x1: f64,
    x2: f64,
    y1: f64,
    y2: f64,
    primed: bool,
}

impl LowPassBiquad {
    fn new(from_rate: u32, to_rate: u32) -> Self {
        use std::f64::consts::{PI, SQRT_2};
        // 2nd-order Butterworth LPF at 0.45 * target_rate suppresses aliasing above Nyquist.
        let omega = 2.0 * PI * (0.45 * f64::from(to_rate) / f64::from(from_rate));
        let (sin_w, cos_w) = sin_cos_unit(omega);
        let alpha = sin_w / SQRT_2;
        let a0 = 1.0 + alpha;
        let b0 = ((1.0 - cos_w) * 0.5) / a0;
        let b1 = (1.0 - cos_w) / a0;
        let b2 = b0;
        let a1 = (-2.0 * cos_w) / a0;
        let a2 = (1.0 - alpha) / a0;
        Self {
            b0,
            b1,
            b2,
            a1,
            a2,
            x1: 0.0,
            x2: 0.0,
            y1: 0.0,
            y2: 0.0,
            primed: false,
        }
    }

    #[allow(clippy::cast_possible_truncation)]
    fn process(&mut self, sample: f32) -> f32 {
        let x = f64::from(sample);
        if !self.primed {
            self.x1 = x;
            self.x2 = x;
            self.y1 = x;
            self.y2 = x;
            self.primed = true;
        }
        let y = self.b0 * x + self.b1 * self.x1 + self.b2 * self.x2
            - self.a1 * self.y1
            - self.a2 * self.y2;
        self.x2 = self.x1;
        self.x1 = x;
        self.y2 = self.y1;
        self.y1 = y;
        y as f32
    }

    fn reset(&mut self) {
        self.x1 = 0.0;
        self.x2 = 0.0;
        self.y1 = 0.0;
        self.y2 = 0.0;
        self.primed = false;
    }
}

pub struct StreamingResampler {
    from_rate: u32,
    to_rate: u32,
    buf: Vec<f32>,
    pos: f64,
    lpf: Option<LowPassBiquad>,
}

impl StreamingResampler {
    pub fn new(from_rate: u32, to_rate: u32) -> Self {
        Self {
            from_rate,
            to_rate,
            buf: Vec::new(),
            pos: 0.0,
            lpf: (from_rate > to_rate && to_rate > 0)
                .then(|| LowPassBiquad::new(from_rate, to_rate)),
        }
    }

    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss
    )]
    pub fn push(&mut self, input: &[f32], out: &mut Vec<f32>) {
        if input.is_empty() {
            return;
        }
        if self.from_rate == 0 || self.to_rate == 0 || self.from_rate == self.to_rate {
            out.extend_from_slice(input);
            return;
        }
        if let Some(lpf) = &mut self.lpf {
            self.buf
                .extend(input.iter().copied().map(|s| lpf.process(s)));
        } else {
            self.buf.extend_from_slice(input);
        }
        let step = f64::from(self.from_rate) / f64::from(self.to_rate);
        while (self.pos.floor() as usize) + 1 < self.buf.len() {
            let idx = self.pos.floor() as usize;
            let frac = self.pos - (idx as f64);
            let s0 = self.buf[idx];
            let s1 = self.buf[idx + 1];
            let sample = f64::from(s0) * (1.0 - frac) + f64::from(s1) * frac;
            out.push(sample as f32);
            self.pos += step;
        }
        let drop_count = (self.pos.floor() as usize).min(self.buf.len());
        if drop_count > 0 {
            self.buf.drain(..drop_count);
            self.pos -= drop_count as f64;
        }
    }

    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss
    )]
    pub fn finish(&mut self, out: &mut Vec<f32>) {
        if self.from_rate != 0 && self.to_rate != 0 && self.from_rate != self.to_rate {
            let step = f64::from(self.from_rate) / f64::from(self.to_rate);
            while self.pos < (self.buf.len() as f64) {
                let idx = (self.pos.floor() as usize).min(self.buf.len() - 1);
                let frac = (self.pos - (idx as f64)).clamp(0.0, 1.0);
                let s0 = self.buf[idx];
                let s1 = self.buf.get(idx + 1).copied().unwrap_or(s0);
                let sample = f64::from(s0) * (1.0 - frac) + f64::from(s1) * frac;
                out.push(sample as f32);
                self.pos += step;
            }
        }
        self.buf.clear();
        self.pos = 0.0;
        if let Some(lpf) = &mut self.lpf {
            lpf.reset();
        }
    }
}

pub trait ActiveCapture {
    fn chunk_queue(&self) -> Arc<AudioChunkQueue>;
    fn stop(self);
}

pub trait AudioSource {
    type Capture: ActiveCapture;
    fn start(&mut self) -> Result<Self::Capture, String>;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct DefaultAudioSource;

impl AudioSource for DefaultAudioSource {
    type Capture = AudioCapture;

    fn start(&mut self) -> Result<Self::Capture, String> {
        AudioCapture::start().map_err(|err| err.to_string())
    }
}

pub struct AudioCapture {
    stream: Option<cpal::Stream>,
    queue: Arc<AudioChunkQueue>,
}

impl AudioCapture {
    pub fn start() -> Result<Self, Box<dyn Error>> {
        let host = cpal::default_host();
        let device = host
            .default_input_device()
            .ok_or("no default input device available")?;
        let config = device.default_input_config()?;
        let input_rate = config.sample_rate().0;
        let channels = config.channels() as usize;
        let queue = AudioChunkQueue::new(input_rate);
        let queue_cb = Arc::clone(&queue);

        let stream = match config.sample_format() {
            cpal::SampleFormat::F32 => device.build_input_stream(
                &config.into(),
                move |data: &[f32], _| queue_cb.push_interleaved(data, channels, |s| s),
                |err| eprintln!("audio input error: {err}"),
                None,
            )?,
            cpal::SampleFormat::I16 => device.build_input_stream(
                &config.into(),
                move |data: &[i16], _| queue_cb.push_interleaved(data, channels, i16_to_f32),
                |err| eprintln!("audio input error: {err}"),
                None,
            )?,
            cpal::SampleFormat::U16 => device.build_input_stream(
                &config.into(),
                move |data: &[u16], _| queue_cb.push_interleaved(data, channels, u16_to_f32),
                |err| eprintln!("audio input error: {err}"),
                None,
            )?,
            other => return Err(format!("unsupported input sample format: {other:?}").into()),
        };

        stream.play()?;
        Ok(Self {
            stream: Some(stream),
            queue,
        })
    }

    pub fn stop_and_take_16k(self) -> Vec<f32> {
        let queue = self.chunk_queue();
        self.stop();
        let mut resampler = StreamingResampler::new(queue.input_rate(), TARGET_SAMPLE_RATE);
        let mut raw = Vec::new();
        let mut out = Vec::new();
        loop {
            match queue.wait_chunk(&mut raw) {
                ChunkStatus::Aborted => break,
                ChunkStatus::More => resampler.push(&raw, &mut out),
                ChunkStatus::Stopped => {
                    resampler.push(&raw, &mut out);
                    resampler.finish(&mut out);
                    break;
                }
            }
        }
        out
    }
}

impl ActiveCapture for AudioCapture {
    fn chunk_queue(&self) -> Arc<AudioChunkQueue> {
        Arc::clone(&self.queue)
    }

    fn stop(mut self) {
        drop(self.stream.take());
        self.queue.close_stopped();
    }
}

impl Drop for AudioCapture {
    fn drop(&mut self) {
        drop(self.stream.take());
        self.queue.close_aborted_if_open();
    }
}

const PCM16_SCALE: f32 = 1.0 / 32768.0;

fn i16_to_f32(s: i16) -> f32 {
    f32::from(s) * PCM16_SCALE
}

fn u16_to_f32(s: u16) -> f32 {
    (f32::from(s) * PCM16_SCALE) - 1.0
}

#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
fn push_mono_slice<T: Copy>(
    out: &mut Vec<f32>,
    data: &[T],
    channels: usize,
    to_f32: impl Fn(T) -> f32,
) {
    if channels == 0 {
        return;
    }
    if channels == 1 {
        out.extend(data.iter().copied().map(&to_f32));
    } else {
        for frame in data.chunks_exact(channels) {
            let sum: f64 = frame.iter().copied().map(|s| f64::from(to_f32(s))).sum();
            out.push((sum / (channels as f64)) as f32);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resample_once(input: &[f32], from_rate: u32, to_rate: u32) -> Vec<f32> {
        let mut resampler = StreamingResampler::new(from_rate, to_rate);
        let mut out = Vec::new();
        resampler.push(input, &mut out);
        resampler.finish(&mut out);
        out
    }

    #[test]
    fn resamples_48k_to_16k_length() {
        let input = vec![0.5_f32; 4800];
        let out = resample_once(&input, 48_000, 16_000);
        assert_eq!(out.len(), 1600);
        assert!((out[0] - 0.5).abs() < 1e-5);
    }

    #[test]
    fn resamples_edge_cases_and_linear_interpolation() {
        assert_eq!(resample_once(&[], 48_000, 16_000), [] as [f32; 0]);
        assert_eq!(resample_once(&[0.2, 0.4], 16_000, 16_000), vec![0.2, 0.4]);
        assert_eq!(resample_once(&[0.2, 0.4], 0, 16_000), vec![0.2, 0.4]);

        let upsampled = resample_once(&[0.0, 1.0], 8_000, 16_000);
        assert_eq!(upsampled.len(), 4);
        assert!((upsampled[0] - 0.0).abs() < 1e-5);
        assert!((upsampled[1] - 0.5).abs() < 1e-5);
        assert!((upsampled[2] - 1.0).abs() < 1e-5);
        assert!((upsampled[3] - 1.0).abs() < 1e-5);
    }

    #[test]
    fn averages_stereo_to_mono() {
        let mut out = Vec::new();
        // Trailing single sample is an incomplete stereo frame and must be ignored.
        push_mono_slice(&mut out, &[0.2_f32, 0.6, -0.4, 0.4, 0.9], 2, |s| s);
        assert_eq!(out.len(), 2);
        assert!((out[0] - 0.4).abs() < 1e-5);
        assert!((out[1] - 0.0).abs() < 1e-5);
    }

    #[test]
    fn pushes_mono_and_handles_zero_channels() {
        let mut out = Vec::new();
        push_mono_slice(&mut out, &[0.1_f32, 0.2], 0, |s| s);
        assert_eq!(out, [] as [f32; 0]);

        push_mono_slice(&mut out, &[0.1_f32, -0.3], 1, |s| s);
        assert_eq!(out, vec![0.1, -0.3]);
    }

    #[test]
    fn converts_i16_and_u16_bounds() {
        assert!((i16_to_f32(i16::MIN) + 1.0).abs() < 1e-5);
        assert!((i16_to_f32(0) - 0.0).abs() < 1e-5);
        assert!((i16_to_f32(i16::MAX) - 1.0).abs() < 1e-4);

        assert!((u16_to_f32(0) + 1.0).abs() < 1e-5);
        assert!((u16_to_f32(32_768) - 0.0).abs() < 1e-5);
        assert!((u16_to_f32(u16::MAX) - 1.0).abs() < 1e-4);

        let mut out = Vec::new();
        push_mono_slice(
            &mut out,
            &[16384_i16, -16384_i16, 32767, 32767],
            2,
            i16_to_f32,
        );
        assert_eq!(out.len(), 2);
        assert!((out[0] - 0.0).abs() < 1e-5);
        assert!((out[1] - 1.0).abs() < 1e-4);
    }

    mod proptests {
        use super::*;
        use proptest::collection::vec as prop_vec;
        use proptest::prelude::*;

        proptest! {
            #[test]
            fn prop_resample_identity_and_zero_rates(
                samples in prop_vec(-1.0_f32..=1.0, 0..128),
                rate in any::<u32>(),
            ) {
                prop_assert_eq!(resample_once(&samples, rate, rate), samples.clone());
                prop_assert_eq!(resample_once(&samples, 0, rate), samples.clone());
                prop_assert_eq!(resample_once(&samples, rate, 0), samples);
            }

            #[test]
            #[allow(
                clippy::cast_precision_loss,
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss
            )]
            fn prop_resample_finite_length_and_envelope_bounds(
                samples in prop_vec(-1.0e30_f32..=1.0e30, 1..128),
                from_rate in 1_000_u32..=192_000,
                to_rate in 1_000_u32..=192_000,
            ) {
                let out = resample_once(&samples, from_rate, to_rate);
                let expected_len = if from_rate == to_rate {
                    samples.len()
                } else {
                    let ratio = f64::from(from_rate) / f64::from(to_rate);
                    ((samples.len() as f64) / ratio).ceil() as usize
                };
                prop_assert!(out.len().abs_diff(expected_len) <= 1);

                let min_in = samples.iter().copied().fold(f32::INFINITY, f32::min);
                let max_in = samples.iter().copied().fold(f32::NEG_INFINITY, f32::max);
                // 2nd-order Butterworth LPF (fc <= 0.45 * fs) is BIBO-stable with L1 gain < 2.0.
                let max_abs = max_in.abs().max(min_in.abs());
                for y in out {
                    prop_assert!(y.is_finite());
                    prop_assert!(y.abs() <= max_abs * 2.0 + 1e-6);
                }
            }

            #[test]
            fn prop_resample_preserves_constant_signal(
                val in -1.0_f32..=1.0,
                len in 1_usize..128,
                from_rate in 1_000_u32..=96_000,
                to_rate in 1_000_u32..=96_000,
            ) {
                let input = vec![val; len];
                let out = resample_once(&input, from_rate, to_rate);
                for y in out {
                    prop_assert!((y - val).abs() <= 1e-5);
                }
            }

            #[test]
            fn prop_push_mono_frames_i16_and_u16_framing_and_bounds(
                i16_data in prop_vec(any::<i16>(), 0..256),
                u16_data in prop_vec(any::<u16>(), 0..256),
                channels in 0_usize..=8,
            ) {
                let mut i16_out = Vec::new();
                push_mono_slice(&mut i16_out, &i16_data, channels, i16_to_f32);
                let expected_i16 = i16_data.len().checked_div(channels).unwrap_or(0);
                prop_assert_eq!(i16_out.len(), expected_i16);
                for &s in &i16_out {
                    prop_assert!(s.is_finite() && (-1.0..=1.0).contains(&s));
                }

                let mut u16_out = Vec::new();
                push_mono_slice(&mut u16_out, &u16_data, channels, u16_to_f32);
                let expected_u16 = u16_data.len().checked_div(channels).unwrap_or(0);
                prop_assert_eq!(u16_out.len(), expected_u16);
                for &s in &u16_out {
                    prop_assert!(s.is_finite() && (-1.0..=1.0).contains(&s));
                }
            }

            #[test]
            fn prop_streaming_resampler_chunk_split_invariance(
                samples in prop_vec(-1.0_f32..=1.0, 0..200),
                chunk_sizes in prop_vec(1_usize..=32, 1..20),
                from_rate in 8_000_u32..=96_000,
                to_rate in 8_000_u32..=96_000,
            ) {
                let mut single = StreamingResampler::new(from_rate, to_rate);
                let mut expected = Vec::new();
                single.push(&samples, &mut expected);
                single.finish(&mut expected);

                let mut chunked = StreamingResampler::new(from_rate, to_rate);
                let mut actual = Vec::new();
                let mut offset = 0;
                let mut size_idx = 0;
                while offset < samples.len() {
                    let size = chunk_sizes[size_idx % chunk_sizes.len()];
                    let end = (offset + size).min(samples.len());
                    chunked.push(&samples[offset..end], &mut actual);
                    offset = end;
                    size_idx += 1;
                }
                chunked.finish(&mut actual);

                prop_assert!(actual.len().abs_diff(expected.len()) <= 1);
                for (a, e) in actual.iter().zip(expected.iter()) {
                    prop_assert!((a - e).abs() <= 1e-4);
                }
            }
        }
    }

    #[test]
    fn downsampling_attenuates_high_frequency_aliasing() {
        use std::f64::consts::PI;

        let sine_48k = |freq: f64| -> Vec<f32> {
            (0..4_800)
                .map(|i| {
                    #[allow(clippy::cast_possible_truncation)]
                    let s = (2.0 * PI * freq * f64::from(i) / 48_000.0).sin() as f32;
                    s
                })
                .collect()
        };
        let rms = |xs: &[f32]| -> f64 {
            #[allow(clippy::cast_precision_loss)]
            let mean_sq =
                xs.iter().map(|&x| f64::from(x) * f64::from(x)).sum::<f64>() / (xs.len() as f64);
            mean_sq.sqrt()
        };

        let high = sine_48k(18_000.0);
        let high_out = resample_once(&high, 48_000, 16_000);
        assert!(
            rms(&high_out) < 0.18 * rms(&high),
            "expected >15 dB attenuation at 18 kHz"
        );

        let speech = sine_48k(1_000.0);
        let speech_out = resample_once(&speech, 48_000, 16_000);
        assert!(
            rms(&speech_out) > 0.90 * rms(&speech),
            "expected 1 kHz speech band to pass through"
        );
    }

    #[test]
    fn chunk_queue_streams_drains_on_stop_and_aborts_on_drop() {
        let queue = AudioChunkQueue::new(48_000);
        let mut out = Vec::new();

        queue.push_samples(&[0.1, 0.2]);
        assert_eq!(queue.wait_chunk(&mut out), ChunkStatus::More);
        assert_eq!(out, vec![0.1, 0.2]);

        queue.push_samples(&[0.3]);
        queue.close_stopped();
        assert_eq!(queue.wait_chunk(&mut out), ChunkStatus::Stopped);
        assert_eq!(out, vec![0.3]);

        let aborted = AudioChunkQueue::new(16_000);
        aborted.push_samples(&[0.5]);
        aborted.close_aborted_if_open();
        assert_eq!(aborted.wait_chunk(&mut out), ChunkStatus::Aborted);
    }
}

#[cfg(kani)]
mod kani_proofs {
    use super::*;

    #[kani::proof]
    fn proof_i16_to_f32_bounds() {
        let s: i16 = kani::any();
        let y = i16_to_f32(s);
        assert!(y.is_finite() && (-1.0..=1.0).contains(&y));
    }

    #[kani::proof]
    fn proof_u16_to_f32_bounds() {
        let s: u16 = kani::any();
        let y = u16_to_f32(s);
        assert!(y.is_finite() && (-1.0..=1.0).contains(&y));
    }

    #[kani::proof]
    #[kani::unwind(6)]
    fn proof_push_mono_slice_framing_no_panic() {
        let raw = [0.5_f32; 4];
        let len: usize = kani::any();
        let channels: usize = kani::any();
        kani::assume(len <= 4 && channels <= 2);

        let mut out = Vec::with_capacity(4);
        push_mono_slice(&mut out, &raw[..len], channels, |s| s);
        let expected = len.checked_div(channels).unwrap_or(0);
        assert_eq!(out.len(), expected);
    }

    #[kani::proof]
    #[kani::unwind(5)]
    fn proof_streaming_resampler_passthrough_and_zero_rates() {
        let s0: f32 = kani::any();
        let rate: u32 = kani::any();

        for (from_rate, to_rate) in [(0, rate), (rate, 0), (rate, rate)] {
            let mut resampler = StreamingResampler::new(from_rate, to_rate);
            let mut out = Vec::with_capacity(2);
            resampler.push(&[], &mut out);
            resampler.push(&[s0], &mut out);
            resampler.finish(&mut out);
            assert_eq!(out.len(), 1);
            assert_eq!(out[0].to_bits(), s0.to_bits());
        }
    }

    #[kani::proof]
    #[kani::unwind(8)]
    fn proof_streaming_resampler_extremes_and_phase_carry() {
        let s0 = if kani::any() { 1.0_f32 } else { -1.0_f32 };
        let s1 = if kani::any() { 1.0_f32 } else { -1.0_f32 };
        let s2 = if kani::any() { 1.0_f32 } else { -1.0_f32 };

        // 2x upsampling across chunk boundary (step = 0.5)
        let mut up = StreamingResampler::new(8_000, 16_000);
        let mut up_out = Vec::with_capacity(8);
        up.push(&[s0], &mut up_out);
        up.push(&[s1], &mut up_out);
        up.finish(&mut up_out);
        assert_eq!(up_out.len(), 4);
        for &y in &up_out {
            assert!(y.is_finite() && (-1.000_1..=1.000_1).contains(&y));
        }

        // Fractional downsampling across chunk boundary (step = 2.75625)
        let mut down = StreamingResampler::new(44_100, 16_000);
        let mut down_out = Vec::with_capacity(4);
        down.push(&[s0, s1], &mut down_out);
        down.push(&[s2], &mut down_out);
        down.finish(&mut down_out);
        assert_eq!(down_out.len(), 2);
        for &y in &down_out {
            assert!(y.is_finite() && (-1.2..=1.2).contains(&y));
        }
    }
}
