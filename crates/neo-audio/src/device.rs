//! Real audio devices via cpal (WASAPI on Windows). Plan §5.3 rule 7: the realtime
//! callbacks only move samples through lock-free ring buffers; no allocation, no locks.
//! Conversion, downmix and resampling happen on the consumer side.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, Stream, StreamConfig};
use ringbuf::traits::{Consumer, Observer, Producer, Split};
use ringbuf::{HeapCons, HeapProd, HeapRb};

use crate::resample::Resampler;

#[derive(Debug, thiserror::Error)]
pub enum AudioError {
    #[error("no default {0} device")]
    NoDevice(&'static str),
    #[error("audio device: {0}")]
    Device(String),
}

fn dev_err(e: impl std::fmt::Display) -> AudioError {
    AudioError::Device(e.to_string())
}

/// Names of input and output devices on the default host.
pub fn list_devices() -> Result<(Vec<String>, Vec<String>), AudioError> {
    let host = cpal::default_host();
    let name = |d: cpal::Device| {
        d.description()
            .map(|x| x.name().to_string())
            .unwrap_or_else(|_| "?".into())
    };
    let inputs = host.input_devices().map_err(dev_err)?.map(name).collect();
    let outputs = host.output_devices().map_err(dev_err)?.map(name).collect();
    Ok((inputs, outputs))
}

/// Microphone capture. Samples arrive as mono f32 at `target_hz` via [`Mic::read`].
pub struct Mic {
    _stream: Stream,
    cons: HeapCons<f32>,
    resampler: Resampler,
    overflow: Arc<AtomicBool>,
    pub device_name: String,
    pub device_hz: u32,
    scratch: Vec<f32>,
}

impl Mic {
    pub fn open_default(target_hz: u32) -> Result<Self, AudioError> {
        let device = cpal::default_host()
            .default_input_device()
            .ok_or(AudioError::NoDevice("input"))?;
        let device_name = device
            .description()
            .map(|d| d.name().to_string())
            .unwrap_or_default();
        let supported = device.default_input_config().map_err(dev_err)?;
        let config: StreamConfig = supported.config();
        let channels = config.channels as usize;
        let device_hz = config.sample_rate;
        // ~2 s of headroom at the device rate.
        let (prod, cons) = HeapRb::<f32>::new(device_hz as usize * 2).split();
        let overflow = Arc::new(AtomicBool::new(false));
        let stream = match supported.sample_format() {
            SampleFormat::F32 => {
                build_input::<f32>(&device, &config, channels, prod, overflow.clone())
            }
            SampleFormat::I16 => {
                build_input::<i16>(&device, &config, channels, prod, overflow.clone())
            }
            SampleFormat::U16 => {
                build_input::<u16>(&device, &config, channels, prod, overflow.clone())
            }
            SampleFormat::I32 => {
                build_input::<i32>(&device, &config, channels, prod, overflow.clone())
            }
            other => {
                return Err(AudioError::Device(format!(
                    "unsupported sample format {other:?}"
                )));
            }
        }?;
        stream.play().map_err(dev_err)?;
        Ok(Self {
            _stream: stream,
            cons,
            resampler: Resampler::new(device_hz, target_hz),
            overflow,
            device_name,
            device_hz,
            scratch: vec![0.0; 4096],
        })
    }

    /// Drain everything captured so far into `out` (mono, target rate).
    pub fn read(&mut self, out: &mut Vec<f32>) {
        loop {
            let n = self.cons.pop_slice(&mut self.scratch);
            if n == 0 {
                break;
            }
            self.resampler.process(&self.scratch[..n], out);
        }
    }

    /// True if the consumer fell behind and samples were dropped since the last call.
    pub fn take_overflow(&self) -> bool {
        self.overflow.swap(false, Ordering::Relaxed)
    }
}

fn build_input<T>(
    device: &cpal::Device,
    config: &StreamConfig,
    channels: usize,
    mut prod: HeapProd<f32>,
    overflow: Arc<AtomicBool>,
) -> Result<Stream, AudioError>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    device
        .build_input_stream(
            *config,
            move |data: &[T], _| {
                // Downmix in place, sample by sample: no allocation on the audio thread.
                for frame in data.chunks_exact(channels) {
                    let mut sum = 0.0f32;
                    for &s in frame {
                        sum += <f32 as FromSample<T>>::from_sample_(s);
                    }
                    if prod.try_push(sum / channels as f32).is_err() {
                        overflow.store(true, Ordering::Relaxed);
                    }
                }
            },
            |e| tracing::warn!("mic stream error: {e}"),
            None,
        )
        .map_err(dev_err)
}

/// Speaker output fed from a ring buffer. `flush` empties it instantly (barge-in).
pub struct Player {
    _stream: Stream,
    prod: HeapProd<f32>,
    flush: Arc<AtomicBool>,
    /// RMS of the last callback's output, as f32 bits (drives the "Neo speaking" meter).
    level: Arc<AtomicU32>,
    pub device_name: String,
    pub device_hz: u32,
}

impl Player {
    pub fn open_default() -> Result<Self, AudioError> {
        let device = cpal::default_host()
            .default_output_device()
            .ok_or(AudioError::NoDevice("output"))?;
        let device_name = device
            .description()
            .map(|d| d.name().to_string())
            .unwrap_or_default();
        let supported = device.default_output_config().map_err(dev_err)?;
        let config: StreamConfig = supported.config();
        let device_hz = config.sample_rate;
        let (prod, cons) = HeapRb::<f32>::new(device_hz as usize * 30).split();
        let flush = Arc::new(AtomicBool::new(false));
        let level = Arc::new(AtomicU32::new(0));
        let ch = config.channels as usize;
        let stream = match supported.sample_format() {
            SampleFormat::F32 => {
                build_output::<f32>(&device, &config, ch, cons, flush.clone(), level.clone())
            }
            SampleFormat::I16 => {
                build_output::<i16>(&device, &config, ch, cons, flush.clone(), level.clone())
            }
            SampleFormat::U16 => {
                build_output::<u16>(&device, &config, ch, cons, flush.clone(), level.clone())
            }
            SampleFormat::I32 => {
                build_output::<i32>(&device, &config, ch, cons, flush.clone(), level.clone())
            }
            other => {
                return Err(AudioError::Device(format!(
                    "unsupported sample format {other:?}"
                )));
            }
        }?;
        stream.play().map_err(dev_err)?;
        Ok(Self {
            _stream: stream,
            prod,
            flush,
            level,
            device_name,
            device_hz,
        })
    }

    /// Queue mono samples recorded at `src_hz`. Returns how many device-rate samples were queued.
    pub fn push(&mut self, samples: &[f32], src_hz: u32) -> usize {
        let mut converted = Vec::with_capacity(
            samples.len() * self.device_hz as usize / src_hz.max(1) as usize + 2,
        );
        Resampler::new(src_hz, self.device_hz).process(samples, &mut converted);
        self.prod.push_slice(&converted)
    }

    /// Drop everything queued. Takes effect on the next audio callback (a few ms).
    pub fn flush(&self) {
        self.flush.store(true, Ordering::Release);
    }

    /// Samples still waiting to play.
    pub fn queued(&self) -> usize {
        self.prod.occupied_len()
    }

    pub fn level(&self) -> f32 {
        f32::from_bits(self.level.load(Ordering::Relaxed))
    }
}

fn build_output<T>(
    device: &cpal::Device,
    config: &StreamConfig,
    channels: usize,
    mut cons: HeapCons<f32>,
    flush: Arc<AtomicBool>,
    level: Arc<AtomicU32>,
) -> Result<Stream, AudioError>
where
    T: SizedSample + FromSample<f32>,
{
    device
        .build_output_stream(
            *config,
            move |data: &mut [T], _| {
                if flush.swap(false, Ordering::AcqRel) {
                    cons.clear();
                }
                let mut sq = 0.0f32;
                let mut n = 0usize;
                for frame in data.chunks_exact_mut(channels) {
                    let s = cons.try_pop().unwrap_or(0.0);
                    sq += s * s;
                    n += 1;
                    for out in frame.iter_mut() {
                        *out = T::from_sample(s);
                    }
                }
                let rms = if n > 0 { (sq / n as f32).sqrt() } else { 0.0 };
                level.store(rms.to_bits(), Ordering::Relaxed);
            },
            |e| tracing::warn!("output stream error: {e}"),
            None,
        )
        .map_err(dev_err)
}
