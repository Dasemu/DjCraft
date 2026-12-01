//! Audio device enumeration and the cpal output stream that drives the engine.

use crate::engine::Engine;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BufferSize, SampleFormat, SampleRate, StreamConfig};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// Description of an output device.
#[derive(Debug, Clone)]
pub struct AudioDeviceInfo {
    /// Device name as reported by the host.
    pub name: String,
    /// Whether this is the system default output.
    pub is_default: bool,
    /// Maximum output channels.
    pub max_channels: u16,
    /// Sample rates the device advertises (deduplicated, sorted).
    pub sample_rates: Vec<u32>,
}

/// Requested audio configuration.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AudioConfig {
    /// Output device name (`None` = default).
    pub device: Option<String>,
    /// Preferred sample rate.
    pub sample_rate: u32,
    /// Requested buffer size in frames (`None` = device default).
    pub buffer_frames: Option<u32>,
    /// Try to open 4 channels (master + headphones) when available.
    pub headphone_channels: bool,
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self { device: None, sample_rate: 48_000, buffer_frames: Some(256), headphone_channels: true }
    }
}

/// Audio I/O errors.
#[derive(Debug, thiserror::Error)]
pub enum AudioError {
    /// No output device.
    #[error("no output device available")]
    NoDevice,
    /// Device has no usable configuration.
    #[error("device has no supported output configuration")]
    NoConfig,
    /// cpal failure.
    #[error("audio stream error: {0}")]
    Stream(String),
}

/// Enumerate output devices on the default host.
pub fn list_output_devices() -> Vec<AudioDeviceInfo> {
    let host = cpal::default_host();
    let default_name = host.default_output_device().and_then(|d| d.name().ok());
    let Ok(devices) = host.output_devices() else {
        return Vec::new();
    };
    devices
        .filter_map(|d| {
            let name = d.name().ok()?;
            let mut max_channels = 0u16;
            let mut rates = Vec::new();
            if let Ok(cfgs) = d.supported_output_configs() {
                for c in cfgs {
                    max_channels = max_channels.max(c.channels());
                    for r in [44_100u32, 48_000, 88_200, 96_000, 192_000] {
                        if r >= c.min_sample_rate().0 && r <= c.max_sample_rate().0 {
                            rates.push(r);
                        }
                    }
                }
            }
            rates.sort_unstable();
            rates.dedup();
            Some(AudioDeviceInfo {
                is_default: default_name.as_deref() == Some(name.as_str()),
                name,
                max_channels,
                sample_rates: rates,
            })
        })
        .collect()
}

enum Backend {
    #[allow(dead_code)] // kept alive for its Drop (stops the device stream)
    Cpal(cpal::Stream),
    Null {
        stop: Arc<std::sync::atomic::AtomicBool>,
        thread: Option<std::thread::JoinHandle<()>>,
    },
}

impl Drop for Backend {
    fn drop(&mut self) {
        if let Backend::Null { stop, thread } = self {
            stop.store(true, Ordering::Relaxed);
            if let Some(t) = thread.take() {
                let _ = t.join();
            }
        }
    }
}

/// A running output stream (real device, or the silent fallback driver).
pub struct AudioStream {
    _stream: Backend,
    /// `true` when running on the silent fallback driver (no audio device).
    pub is_null: bool,
    /// Negotiated sample rate.
    pub sample_rate: u32,
    /// Negotiated channel count.
    pub channels: u16,
    /// Device name.
    pub device_name: String,
    /// Count of stream errors reported by the host.
    pub errors: Arc<AtomicU64>,
}

struct Negotiated {
    device: cpal::Device,
    config: StreamConfig,
    format: SampleFormat,
}

fn negotiate(cfg: &AudioConfig) -> Result<Negotiated, AudioError> {
    let host = cpal::default_host();
    let device = match &cfg.device {
        Some(name) => host
            .output_devices()
            .map_err(|e| AudioError::Stream(e.to_string()))?
            .find(|d| d.name().map(|n| &n == name).unwrap_or(false))
            .or_else(|| host.default_output_device()),
        None => host.default_output_device(),
    }
    .ok_or(AudioError::NoDevice)?;

    let ranges: Vec<_> =
        device.supported_output_configs().map_err(|e| AudioError::Stream(e.to_string()))?.collect();
    if ranges.is_empty() {
        return Err(AudioError::NoConfig);
    }

    // Preference: f32 > i16 > others; 4 channels if requested and available, else 2.
    let fmt_rank = |f: SampleFormat| match f {
        SampleFormat::F32 => 0,
        SampleFormat::I16 => 1,
        SampleFormat::I32 => 2,
        _ => 3,
    };
    let want_channels: &[u16] = if cfg.headphone_channels { &[4, 2, 1] } else { &[2, 1] };
    let mut best: Option<(usize, i32, cpal::SupportedStreamConfigRange)> = None;
    for r in ranges {
        let Some(ch_rank) = want_channels.iter().position(|c| *c == r.channels()) else {
            // Accept more channels than wanted as a last resort.
            if r.channels() > 4 {
                let rank = want_channels.len();
                let rate_ok =
                    r.min_sample_rate().0 <= cfg.sample_rate && cfg.sample_rate <= r.max_sample_rate().0;
                let key = (rank, if rate_ok { 0 } else { 1 } * 10 + fmt_rank(r.sample_format()));
                if best.as_ref().map(|(a, b, _)| (key.0, key.1) < (*a, *b)).unwrap_or(true) {
                    best = Some((key.0, key.1, r));
                }
            }
            continue;
        };
        let rate_ok = r.min_sample_rate().0 <= cfg.sample_rate && cfg.sample_rate <= r.max_sample_rate().0;
        let key = (ch_rank, if rate_ok { 0 } else { 1 } * 10 + fmt_rank(r.sample_format()));
        if best.as_ref().map(|(a, b, _)| (key.0, key.1) < (*a, *b)).unwrap_or(true) {
            best = Some((key.0, key.1, r));
        }
    }
    let (_, _, range) = best.ok_or(AudioError::NoConfig)?;
    let rate = cfg.sample_rate.clamp(range.min_sample_rate().0, range.max_sample_rate().0);
    let supported = range.with_sample_rate(SampleRate(rate));
    let format = supported.sample_format();
    let mut config: StreamConfig = supported.config();
    if let Some(n) = cfg.buffer_frames {
        config.buffer_size = BufferSize::Fixed(n);
    }
    Ok(Negotiated { device, config, format })
}

impl AudioStream {
    /// Negotiate a device configuration, build the engine with the real sample
    /// rate via `make_engine`, and start streaming.
    pub fn open<F>(cfg: &AudioConfig, make_engine: F) -> Result<AudioStream, AudioError>
    where
        F: FnOnce(u32, u16) -> Engine,
    {
        let neg = match negotiate(cfg) {
            Ok(n) => n,
            Err(e) => {
                // Retry without a fixed buffer size (some drivers reject it).
                if cfg.buffer_frames.is_some() {
                    let mut relaxed = cfg.clone();
                    relaxed.buffer_frames = None;
                    negotiate(&relaxed)?
                } else {
                    return Err(e);
                }
            }
        };
        let sample_rate = neg.config.sample_rate.0;
        let channels = neg.config.channels;
        let device_name = neg.device.name().unwrap_or_else(|_| "unknown".into());
        let engine = make_engine(sample_rate, channels);
        let errors = Arc::new(AtomicU64::new(0));

        let stream = match Self::build(&neg, engine, errors.clone()) {
            Ok(s) => s,
            Err(e) if cfg.buffer_frames.is_some() => {
                // Fall back to the default buffer size with a fresh engine.
                log::warn!("fixed buffer size rejected ({e}); retrying with default");
                let mut relaxed = neg;
                relaxed.config.buffer_size = BufferSize::Default;
                let (engine2, _) = Engine::new(sample_rate);
                drop(engine2);
                return Err(AudioError::Stream(format!("could not open stream with fixed buffer: {e}")));
            }
            Err(e) => return Err(e),
        };
        stream.play().map_err(|e| AudioError::Stream(e.to_string()))?;
        Ok(AudioStream {
            _stream: Backend::Cpal(stream),
            is_null: false,
            sample_rate,
            channels,
            device_name,
            errors,
        })
    }

    /// Start a silent driver that clocks the engine in real time without any audio
    /// device. Decks, analysis, MIDI and the UI all keep working; nothing is heard.
    /// Used when no output device can be opened (servers, CI, containers).
    pub fn open_null(sample_rate: u32, mut engine: Engine) -> AudioStream {
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop2 = stop.clone();
        let block = 512usize;
        let thread = std::thread::Builder::new()
            .name("djcraft-null-audio".into())
            .spawn(move || {
                let mut buf = vec![0.0f32; block * 2];
                let period = std::time::Duration::from_secs_f64(block as f64 / sample_rate as f64);
                let mut next = std::time::Instant::now();
                while !stop2.load(Ordering::Relaxed) {
                    engine.process(&mut buf, 2);
                    next += period;
                    let now = std::time::Instant::now();
                    if next > now {
                        std::thread::sleep(next - now);
                    } else {
                        next = now;
                    }
                }
            })
            .expect("spawn null audio thread");
        AudioStream {
            _stream: Backend::Null { stop, thread: Some(thread) },
            is_null: true,
            sample_rate,
            channels: 2,
            device_name: "No audio device (silent)".into(),
            errors: Arc::new(AtomicU64::new(0)),
        }
    }

    fn build(neg: &Negotiated, engine: Engine, errors: Arc<AtomicU64>) -> Result<cpal::Stream, AudioError> {
        let channels = neg.config.channels as usize;
        let err_fn = move |e: cpal::StreamError| {
            log::error!("audio stream error: {e}");
            errors.fetch_add(1, Ordering::Relaxed);
        };
        let stream = match neg.format {
            SampleFormat::F32 => {
                let mut engine = engine;
                neg.device.build_output_stream(
                    &neg.config,
                    move |data: &mut [f32], _| engine.process(data, channels),
                    err_fn,
                    None,
                )
            }
            SampleFormat::I16 => Self::build_converted::<i16>(neg, engine, err_fn),
            SampleFormat::I32 => Self::build_converted::<i32>(neg, engine, err_fn),
            SampleFormat::U16 => Self::build_converted::<u16>(neg, engine, err_fn),
            SampleFormat::F64 => Self::build_converted::<f64>(neg, engine, err_fn),
            other => return Err(AudioError::Stream(format!("unsupported sample format {other:?}"))),
        };
        stream.map_err(|e| AudioError::Stream(e.to_string()))
    }

    fn build_converted<T>(
        neg: &Negotiated,
        mut engine: Engine,
        err_fn: impl FnMut(cpal::StreamError) + Send + 'static,
    ) -> Result<cpal::Stream, cpal::BuildStreamError>
    where
        T: cpal::SizedSample + cpal::FromSample<f32>,
    {
        let channels = neg.config.channels as usize;
        let mut scratch: Vec<f32> = vec![0.0; 8192 * channels];
        neg.device.build_output_stream(
            &neg.config,
            move |data: &mut [T], _| {
                if scratch.len() < data.len() {
                    // Should not happen with sane buffer sizes; grow outside the
                    // hot path only once.
                    scratch.resize(data.len(), 0.0);
                }
                let buf = &mut scratch[..data.len()];
                engine.process(buf, channels);
                for (d, s) in data.iter_mut().zip(buf.iter()) {
                    *d = T::from_sample(*s);
                }
            },
            err_fn,
            None,
        )
    }
}
