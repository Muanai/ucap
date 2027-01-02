//! Microphone audio capture via `cpal`, normalized to 16 kHz mono `f32` for `TinyASR`.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::error::Error;
use std::sync::{Arc, Mutex};

const TARGET_SAMPLE_RATE: u32 = tinyasr::SAMPLE_RATE;

pub trait ActiveCapture {
    fn stop_and_take_16k(self) -> Vec<f32>;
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
    stream: cpal::Stream,
    samples: Arc<Mutex<Vec<f32>>>,
    input_rate: u32,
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
        let samples = Arc::new(Mutex::new(Vec::new()));
        let buf = Arc::clone(&samples);

        let stream = match config.sample_format() {
            cpal::SampleFormat::F32 => device.build_input_stream(
                &config.into(),
                move |data: &[f32], _| push_mono_frames(&buf, data, channels, |s| s),
                |err| eprintln!("audio input error: {err}"),
                None,
            )?,
            cpal::SampleFormat::I16 => device.build_input_stream(
                &config.into(),
                move |data: &[i16], _| push_mono_frames(&buf, data, channels, i16_to_f32),
                |err| eprintln!("audio input error: {err}"),
                None,
            )?,
            cpal::SampleFormat::U16 => device.build_input_stream(
                &config.into(),
                move |data: &[u16], _| push_mono_frames(&buf, data, channels, u16_to_f32),
                |err| eprintln!("audio input error: {err}"),
                None,
            )?,
            other => return Err(format!("unsupported input sample format: {other:?}").into()),
        };

        stream.play()?;
        Ok(Self {
            stream,
            samples,
            input_rate,
        })
    }

    pub fn stop_and_take_16k(self) -> Vec<f32> {
        drop(self.stream);
        let mono = {
            let mut guard = self.samples.lock().expect("audio buffer poisoned");
            std::mem::take(&mut *guard)
        };
        resample_linear(&mono, self.input_rate, TARGET_SAMPLE_RATE)
    }
}

impl ActiveCapture for AudioCapture {
    fn stop_and_take_16k(self) -> Vec<f32> {
        Self::stop_and_take_16k(self)
    }
}

fn i16_to_f32(s: i16) -> f32 {
    f32::from(s) / 32768.0
}

fn u16_to_f32(s: u16) -> f32 {
    (f32::from(s) / 32768.0) - 1.0
}

#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
fn push_mono_frames<T: Copy>(
    buf: &Arc<Mutex<Vec<f32>>>,
    data: &[T],
    channels: usize,
    to_f32: impl Fn(T) -> f32,
) {
    if channels == 0 {
        return;
    }
    if let Ok(mut guard) = buf.lock() {
        if channels == 1 {
            guard.extend(data.iter().copied().map(&to_f32));
        } else {
            for frame in data.chunks_exact(channels) {
                let sum: f64 = frame.iter().copied().map(|s| f64::from(to_f32(s))).sum();
                guard.push((sum / (channels as f64)) as f32);
            }
        }
    }
}

#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
fn resample_linear(input: &[f32], from_rate: u32, to_rate: u32) -> Vec<f32> {
    if input.is_empty() || from_rate == to_rate || from_rate == 0 || to_rate == 0 {
        return input.to_vec();
    }
    let ratio = f64::from(from_rate) / f64::from(to_rate);
    let out_len = ((input.len() as f64) / ratio).round() as usize;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let src_pos = i as f64 * ratio;
        let idx = src_pos.floor() as usize;
        let frac = src_pos - (idx as f64);
        let s0 = input.get(idx).copied().unwrap_or(0.0);
        let s1 = input.get(idx + 1).copied().unwrap_or(s0);
        // Convex combination in f64 avoids (s1 - s0) overflow to Inf/NaN near ±f32::MAX.
        let sample = f64::from(s0) * (1.0 - frac) + f64::from(s1) * frac;
        out.push(sample as f32);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resamples_48k_to_16k_length() {
        let input = vec![0.5_f32; 4800];
        let out = resample_linear(&input, 48_000, 16_000);
        assert_eq!(out.len(), 1600);
        assert!((out[0] - 0.5).abs() < 1e-5);
    }

    #[test]
    fn resamples_edge_cases_and_linear_interpolation() {
        assert_eq!(resample_linear(&[], 48_000, 16_000), [] as [f32; 0]);
        assert_eq!(resample_linear(&[0.2, 0.4], 16_000, 16_000), vec![0.2, 0.4]);
        assert_eq!(resample_linear(&[0.2, 0.4], 0, 16_000), vec![0.2, 0.4]);

        let upsampled = resample_linear(&[0.0, 1.0], 8_000, 16_000);
        assert_eq!(upsampled.len(), 4);
        assert!((upsampled[0] - 0.0).abs() < 1e-5);
        assert!((upsampled[1] - 0.5).abs() < 1e-5);
        assert!((upsampled[2] - 1.0).abs() < 1e-5);
        assert!((upsampled[3] - 1.0).abs() < 1e-5);
    }

    #[test]
    fn averages_stereo_to_mono() {
        let buf = Arc::new(Mutex::new(Vec::new()));
        // Trailing single sample is an incomplete stereo frame and must be ignored.
        push_mono_frames(&buf, &[0.2_f32, 0.6, -0.4, 0.4, 0.9], 2, |s| s);
        let guard = buf.lock().unwrap();
        assert_eq!(guard.len(), 2);
        assert!((guard[0] - 0.4).abs() < 1e-5);
        assert!((guard[1] - 0.0).abs() < 1e-5);
    }

    #[test]
    fn pushes_mono_and_handles_zero_channels() {
        let buf = Arc::new(Mutex::new(Vec::new()));
        push_mono_frames(&buf, &[0.1_f32, 0.2], 0, |s| s);
        assert!(buf.lock().unwrap().is_empty());

        push_mono_frames(&buf, &[0.1_f32, -0.3], 1, |s| s);
        assert_eq!(*buf.lock().unwrap(), vec![0.1, -0.3]);
    }

    #[test]
    fn converts_i16_and_u16_bounds() {
        assert!((i16_to_f32(i16::MIN) + 1.0).abs() < 1e-5);
        assert!((i16_to_f32(0) - 0.0).abs() < 1e-5);
        assert!((i16_to_f32(i16::MAX) - 1.0).abs() < 1e-4);

        assert!((u16_to_f32(0) + 1.0).abs() < 1e-5);
        assert!((u16_to_f32(32_768) - 0.0).abs() < 1e-5);
        assert!((u16_to_f32(u16::MAX) - 1.0).abs() < 1e-4);

        let buf = Arc::new(Mutex::new(Vec::new()));
        push_mono_frames(&buf, &[16384_i16, -16384_i16, 32767, 32767], 2, i16_to_f32);
        let guard = buf.lock().unwrap();
        assert_eq!(guard.len(), 2);
        assert!((guard[0] - 0.0).abs() < 1e-5);
        assert!((guard[1] - 1.0).abs() < 1e-4);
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
                prop_assert_eq!(resample_linear(&samples, rate, rate), samples.clone());
                prop_assert_eq!(resample_linear(&samples, 0, rate), samples.clone());
                prop_assert_eq!(resample_linear(&samples, rate, 0), samples);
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
                let out = resample_linear(&samples, from_rate, to_rate);
                let expected_len = if from_rate == to_rate {
                    samples.len()
                } else {
                    let ratio = f64::from(from_rate) / f64::from(to_rate);
                    ((samples.len() as f64) / ratio).round() as usize
                };
                prop_assert_eq!(out.len(), expected_len);

                let min_in = samples.iter().copied().fold(f32::INFINITY, f32::min);
                let max_in = samples.iter().copied().fold(f32::NEG_INFINITY, f32::max);
                let tol = max_in.abs().max(min_in.abs()) * 1e-5 + 1e-6;
                for y in out {
                    prop_assert!(y.is_finite());
                    prop_assert!(y >= min_in - tol && y <= max_in + tol);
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
                let out = resample_linear(&input, from_rate, to_rate);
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
                let i16_buf = Arc::new(Mutex::new(Vec::new()));
                push_mono_frames(&i16_buf, &i16_data, channels, i16_to_f32);
                let i16_out = i16_buf.lock().unwrap();
                let expected_i16 = i16_data.len().checked_div(channels).unwrap_or(0);
                prop_assert_eq!(i16_out.len(), expected_i16);
                for &s in i16_out.iter() {
                    prop_assert!(s.is_finite() && (-1.0..=1.0).contains(&s));
                }

                let u16_buf = Arc::new(Mutex::new(Vec::new()));
                push_mono_frames(&u16_buf, &u16_data, channels, u16_to_f32);
                let u16_out = u16_buf.lock().unwrap();
                let expected_u16 = u16_data.len().checked_div(channels).unwrap_or(0);
                prop_assert_eq!(u16_out.len(), expected_u16);
                for &s in u16_out.iter() {
                    prop_assert!(s.is_finite() && (-1.0..=1.0).contains(&s));
                }
            }
        }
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
    #[kani::unwind(8)]
    fn proof_resample_linear_safety_and_bounds() {
        let raw: [f32; 2] = kani::any();
        kani::assume(raw[0].is_finite() && (-1.0..=1.0).contains(&raw[0]));
        kani::assume(raw[1].is_finite() && (-1.0..=1.0).contains(&raw[1]));

        let len: usize = kani::any();
        kani::assume(len <= 2);

        let rates = [0_u32, 8_000, 16_000, 24_000];
        let from_idx: usize = kani::any();
        let to_idx: usize = kani::any();
        kani::assume(from_idx < rates.len() && to_idx < rates.len());

        let out = resample_linear(&raw[..len], rates[from_idx], rates[to_idx]);
        assert!(out.len() <= 6);
        for y in out {
            assert!(y.is_finite() && (-1.000_1..=1.000_1).contains(&y));
        }
    }
}
