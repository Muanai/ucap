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

#[allow(clippy::cast_precision_loss)]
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
                let sum: f32 = frame.iter().copied().map(&to_f32).sum();
                guard.push(sum / channels as f32);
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
    if input.is_empty() || from_rate == to_rate || from_rate == 0 {
        return input.to_vec();
    }
    let ratio = f64::from(from_rate) / f64::from(to_rate);
    let out_len = ((input.len() as f64) / ratio).round() as usize;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let src_pos = i as f64 * ratio;
        let idx = src_pos.floor() as usize;
        let frac = (src_pos - idx as f64) as f32;
        let s0 = input.get(idx).copied().unwrap_or(0.0);
        let s1 = input.get(idx + 1).copied().unwrap_or(s0);
        out.push(s0 + (s1 - s0) * frac);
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
}
