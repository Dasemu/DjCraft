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
    /// Input device for DVS timecode / line input (`None` = no audio input).
    #[serde(default)]
    pub input_device: Option<String>,
    /// Input channels to open: 2 (inputs 1/2 → deck A) or 4 (+ inputs 3/4 → deck B).
    #[serde(default = "default_input_channels")]
    pub input_channels: u16,
}

fn default_input_channels() -> u16 {
    4
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self {
            device: None,
            sample_rate: 48_000,
            buffer_frames: Some(256),
            headphone_channels: true,
            input_device: None,
            input_channels: default_input_channels(),
        }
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

        // The engine is moved into the callback, so a failed build cannot be retried
        // with the same engine; the caller may retry with `buffer_frames = None`.
        let stream = Self::build(&neg, engine, errors.clone()).map_err(|e| {
            if cfg.buffer_frames.is_some() {
                AudioError::Stream(format!("could not open stream with fixed buffer: {e}"))
            } else {
                e
            }
        })?;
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
    /// Used when no output device can be opened (servers, CI, containers). Fails only when the
    /// operating system cannot start the driver thread.
    pub fn open_null(sample_rate: u32, mut engine: Engine) -> Result<AudioStream, AudioError> {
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
            .map_err(|e| AudioError::Stream(format!("could not start the silent audio driver: {e}")))?;
        Ok(AudioStream {
            _stream: Backend::Null { stop, thread: Some(thread) },
            is_null: true,
            sample_rate,
            channels: 2,
            device_name: "No audio device (silent)".into(),
            errors: Arc::new(AtomicU64::new(0)),
        })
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

// ---------------------------------------------------------------------------
// Audio input (DVS)
// ---------------------------------------------------------------------------

/// Enumerate input (capture) devices on the default host.
pub fn list_input_devices() -> Vec<AudioDeviceInfo> {
    let host = cpal::default_host();
    let default_name = host.default_input_device().and_then(|d| d.name().ok());
    let Ok(devices) = host.input_devices() else {
        return Vec::new();
    };
    devices
        .filter_map(|d| {
            let name = d.name().ok()?;
            let mut max_channels = 0u16;
            let mut rates = Vec::new();
            if let Ok(cfgs) = d.supported_input_configs() {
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

type FeederSlot = Arc<parking_lot::Mutex<Option<crate::dvs::InputFeeder>>>;

/// A running capture stream feeding the engine's DVS input ring.
/// Dropping it stops the device and hands the ring back to the engine handle.
pub struct InputStream {
    _stream: cpal::Stream,
    /// Device name.
    pub device_name: String,
    /// Channels opened on the device.
    pub channels: u16,
    /// Device sample rate (the output stream's rate when the device supports it; otherwise
    /// the engine converts, see `crate::dvs`).
    pub sample_rate: u32,
    /// Count of stream errors reported by the host.
    pub errors: Arc<AtomicU64>,
}

impl InputStream {
    /// Open `device` (`None` = system default input), preferably at `sample_rate` (the
    /// output stream's rate), otherwise at the nearest common rate the device supports (the
    /// engine resamples and compensates clock drift), with at least `want_channels` channels
    /// if possible (2 or 4), and push its samples through `feeder`. Failure leaves everything
    /// else untouched.
    pub fn open(
        device: Option<&str>,
        sample_rate: u32,
        want_channels: u16,
        buffer_frames: Option<u32>,
        mut feeder: crate::dvs::InputFeeder,
    ) -> Result<InputStream, AudioError> {
        let host = cpal::default_host();
        let dev = match device {
            Some(name) => host
                .input_devices()
                .map_err(|e| AudioError::Stream(e.to_string()))?
                .find(|d| d.name().map(|n| n == name).unwrap_or(false)),
            None => host.default_input_device(),
        }
        .ok_or(AudioError::NoDevice)?;
        let ranges: Vec<_> =
            dev.supported_input_configs().map_err(|e| AudioError::Stream(e.to_string()))?.collect();
        let want = want_channels.clamp(1, crate::dvs::INPUT_CHANNELS as u16);
        let fmt_rank = |f: SampleFormat| match f {
            SampleFormat::F32 => 0,
            SampleFormat::I16 => 1,
            SampleFormat::I32 => 2,
            _ => 3,
        };
        // Rate: the output's if possible, else the first common rate the device offers.
        let supports =
            |rate: u32| ranges.iter().any(|r| r.min_sample_rate().0 <= rate && rate <= r.max_sample_rate().0);
        let sample_rate = [sample_rate, 48_000, 44_100, 96_000, 88_200, 192_000, 32_000]
            .into_iter()
            .find(|r| supports(*r))
            .ok_or_else(|| AudioError::Stream("input device supports no common sample rate".into()))?;
        // Prefer: rate supported, then exactly the wanted channels, then more, then fewer; then format.
        let best = ranges
            .into_iter()
            .filter(|r| r.min_sample_rate().0 <= sample_rate && sample_rate <= r.max_sample_rate().0)
            .min_by_key(|r| {
                let ch = r.channels();
                let ch_rank = if ch == want {
                    0
                } else if ch > want {
                    1 + (ch - want) as i32
                } else {
                    100 + (want - ch) as i32
                };
                (ch_rank, fmt_rank(r.sample_format()))
            })
            .ok_or_else(|| AudioError::Stream(format!("input device does not support {sample_rate} Hz")))?;
        let format = best.sample_format();
        let mut config: StreamConfig = best.with_sample_rate(SampleRate(sample_rate)).config();
        if let Some(n) = buffer_frames {
            config.buffer_size = BufferSize::Fixed(n);
        }
        let device_name = dev.name().unwrap_or_else(|_| "unknown".into());
        let channels = config.channels;
        let errors = Arc::new(AtomicU64::new(0));
        feeder.set_sample_rate(sample_rate);
        // The callback claims the feeder on its first run. Until then it stays in
        // this slot, so a failed build can be retried; when the stream (and with it
        // the callback and the slot) is dropped, the feeder returns the ring to the
        // engine handle.
        let slot = Arc::new(parking_lot::Mutex::new(Some(feeder)));
        let stream = match Self::build(&dev, &config, format, &slot, &errors) {
            Ok(s) => s,
            Err(_) if buffer_frames.is_some() => {
                // Some drivers reject a fixed buffer size: retry with the default.
                config.buffer_size = BufferSize::Default;
                Self::build(&dev, &config, format, &slot, &errors)?
            }
            Err(e) => return Err(e),
        };
        stream.play().map_err(|e| AudioError::Stream(e.to_string()))?;
        Ok(InputStream { _stream: stream, device_name, channels, sample_rate, errors })
    }

    fn build(
        dev: &cpal::Device,
        config: &StreamConfig,
        format: SampleFormat,
        slot: &FeederSlot,
        errors: &Arc<AtomicU64>,
    ) -> Result<cpal::Stream, AudioError> {
        let (slot, errors) = (slot.clone(), errors.clone());
        match format {
            SampleFormat::F32 => Self::build_typed::<f32>(dev, config, slot, errors),
            SampleFormat::I16 => Self::build_typed::<i16>(dev, config, slot, errors),
            SampleFormat::I32 => Self::build_typed::<i32>(dev, config, slot, errors),
            SampleFormat::U16 => Self::build_typed::<u16>(dev, config, slot, errors),
            SampleFormat::F64 => Self::build_typed::<f64>(dev, config, slot, errors),
            other => Err(AudioError::Stream(format!("unsupported input sample format {other:?}"))),
        }
    }

    fn build_typed<T>(
        dev: &cpal::Device,
        config: &StreamConfig,
        slot: FeederSlot,
        errors: Arc<AtomicU64>,
    ) -> Result<cpal::Stream, AudioError>
    where
        T: cpal::SizedSample,
        f32: cpal::FromSample<T>,
    {
        let channels = config.channels as usize;
        let mut scratch: Vec<f32> = vec![0.0; 4096 * channels.max(1)];
        let mut feeder: Option<crate::dvs::InputFeeder> = None;
        let err_fn = move |e: cpal::StreamError| {
            log::error!("audio input error: {e}");
            errors.fetch_add(1, Ordering::Relaxed);
        };
        dev.build_input_stream(
            config,
            move |data: &[T], _| {
                if feeder.is_none() {
                    // First callback: claim the feeder (uncontended; happens once).
                    feeder = slot.try_lock().and_then(|mut s| s.take());
                }
                let Some(f) = feeder.as_mut() else {
                    return;
                };
                let step = (scratch.len() / channels.max(1)) * channels.max(1);
                for block in data.chunks(step.max(1)) {
                    let buf = &mut scratch[..block.len()];
                    for (d, s) in buf.iter_mut().zip(block) {
                        *d = <f32 as cpal::FromSample<T>>::from_sample_(*s);
                    }
                    f.push_interleaved(buf, channels);
                }
            },
            err_fn,
            None,
        )
        .map_err(|e| AudioError::Stream(e.to_string()))
    }
}
