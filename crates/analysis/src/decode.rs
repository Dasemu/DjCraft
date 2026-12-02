//! Audio file decoding.
//!
//! Two decoders, tried in order:
//!
//! 1. Symphonia, for the formats it reads (MP3, AAC/ALAC in MP4, FLAC, Ogg Vorbis, WAV, AIFF,
//!    CAF, and those codecs in Matroska/WebM). It is the faster path for every one of them (see
//!    `docs/ARCHITECTURE.md`, "Decoding").
//! 2. craft-audio's native decoders (storytold/craft-libs), for what Symphonia cannot decode:
//!    Opus (Ogg `.opus`, WebM/Matroska, MP4), AC-3 and E-AC-3 (raw and in MP4/Matroska), and any
//!    other file Symphonia fails on. It streams packet by packet from the file.
//!
//! Both produce interleaved stereo `f32` at the file's own sample rate: mono is doubled and more
//! channels are folded down. A file that decodes to more than [`MAX_DECODED_SAMPLES`] is refused.

use craft_audio::{DecodeOptions, Decoder};
use std::fs::File;
use std::path::Path;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

/// Most interleaved stereo samples a decoded file may hold: 2³¹ (8 GiB of `f32`, about six hours
/// of stereo at 48 kHz). A small compressed file can claim or produce far more audio than that;
/// past it decoding stops with [`DecodeError::TooLong`].
pub const MAX_DECODED_SAMPLES: usize = 1 << 31;

/// Most samples reserved up front from a length the file's headers claim (1 GiB of `f32`).
const MAX_RESERVE_SAMPLES: usize = 1 << 28;

/// Most samples reserved up front per byte of the file. Real files decode to fewer (about 12 for
/// 64 kbit/s Opus), so a header that claims more is not believed before the audio is decoded.
const MAX_RESERVE_PER_BYTE: usize = 16;

/// Output samples to reserve for `claimed_frames` of stereo from a file of `file_len` bytes.
fn reserve_for(claimed_frames: u64, file_len: u64) -> usize {
    let claimed = usize::try_from(claimed_frames).unwrap_or(usize::MAX).saturating_mul(2);
    let by_size = usize::try_from(file_len).unwrap_or(usize::MAX).saturating_mul(MAX_RESERVE_PER_BYTE);
    claimed.min(by_size).min(MAX_RESERVE_SAMPLES)
}

/// Decoded audio: interleaved stereo `f32` at the file's native sample rate.
#[derive(Debug, Clone, PartialEq)]
pub struct DecodedAudio {
    /// Interleaved stereo samples.
    pub samples: Vec<f32>,
    /// Sample rate in Hz.
    pub sample_rate: u32,
}

impl DecodedAudio {
    /// Number of stereo frames.
    #[inline]
    pub fn frames(&self) -> usize {
        self.samples.len() / 2
    }

    /// Duration in seconds.
    pub fn duration_secs(&self) -> f64 {
        self.frames() as f64 / self.sample_rate as f64
    }

    /// Downmix to mono.
    pub fn to_mono(&self) -> Vec<f32> {
        self.samples.as_chunks::<2>().0.iter().map(|f| 0.5 * (f[0] + f[1])).collect()
    }

    /// Return a copy resampled to `target_rate` (no-op if already matching).
    pub fn resampled(&self, target_rate: u32) -> DecodedAudio {
        if self.sample_rate == target_rate {
            return self.clone();
        }
        DecodedAudio {
            samples: djcraft_dsp::resample::resample_stereo(&self.samples, self.sample_rate, target_rate),
            sample_rate: target_rate,
        }
    }
}

/// Decoding errors.
#[derive(Debug, thiserror::Error)]
pub enum DecodeError {
    /// File could not be opened.
    #[error("cannot open file: {0}")]
    Io(#[from] std::io::Error),
    /// Neither decoder could parse the container or codec.
    #[error("unsupported or corrupt audio: {0}")]
    Format(String),
    /// No decodable audio track.
    #[error("no audio track found")]
    NoTrack,
    /// The file decodes to more than [`MAX_DECODED_SAMPLES`].
    #[error("the audio is too long to load (more than {} hours of stereo at 48 kHz)", MAX_DECODED_SAMPLES / 2 / 48_000 / 3600)]
    TooLong,
}

/// File extensions DjCraft can decode.
pub const SUPPORTED_EXTENSIONS: &[&str] = &[
    "mp3", "flac", "wav", "wave", "ogg", "oga", "opus", "m4a", "mp4", "aac", "aif", "aiff", "mkv", "webm",
    // Video decks: the audio of music videos (the pictures are djcraft-video's).
    "m4v", "mov", // Decoded by craft-audio: Matroska audio, AC-3 and E-AC-3 streams.
    "mka", "ac3", "eac3",
];

/// Whether a path looks like a supported audio file.
pub fn is_supported(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| {
            let e = e.to_ascii_lowercase();
            SUPPORTED_EXTENSIONS.contains(&e.as_str())
        })
        .unwrap_or(false)
}

/// Decode an entire file into memory as interleaved stereo.
pub fn decode_file(path: &Path) -> Result<DecodedAudio, DecodeError> {
    // Symphonia 0.5 panics on some malformed files (a Matroska file with a damaged EBML header,
    // for one). The workspace unwinds on panic, so such a file is an error here, and the second
    // decoder gets its turn.
    let symphonia = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| decode_symphonia(path)))
        .unwrap_or_else(|_| Err(DecodeError::Format("the Symphonia decoder failed on this file".into())));
    match symphonia {
        Ok(audio) => Ok(audio),
        // A file that cannot be opened cannot be opened by the second decoder either, and a
        // file that is too long stays too long.
        Err(e @ (DecodeError::Io(_) | DecodeError::TooLong)) => Err(e),
        Err(_) => decode_craft(path),
    }
}

/// Decode with craft-audio's native decoders, streaming from the file.
fn decode_craft(path: &Path) -> Result<DecodedAudio, DecodeError> {
    let file = File::open(path)?;
    let file_len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let ext = path.extension().and_then(|e| e.to_str());
    let mut dec = Decoder::open(file, ext, &DecodeOptions::default()).map_err(craft_error)?;
    let sample_rate = dec.info().sample_rate;
    if sample_rate == 0 {
        return Err(DecodeError::Format("the file gives no sample rate".into()));
    }
    let mut out: Vec<f32> = Vec::with_capacity(reserve_for(dec.info().frames, file_len));
    loop {
        let block = match dec.next_block() {
            Ok(Some(b)) => b,
            Ok(None) => break,
            Err(e) if out.is_empty() => return Err(craft_error(e)),
            // Keep what decoded before a failed read, as the Symphonia path does.
            Err(_) => break,
        };
        // A chained Ogg file can change its rate: keep the audio up to the change.
        if block.sample_rate != sample_rate {
            break;
        }
        let frames = block.frames();
        if out.len().saturating_add(frames.saturating_mul(2)) > MAX_DECODED_SAMPLES {
            return Err(DecodeError::TooLong);
        }
        push_planar_as_stereo(&mut out, &block.channels, frames);
    }
    if out.is_empty() {
        return Err(DecodeError::NoTrack);
    }
    Ok(DecodedAudio { samples: out, sample_rate })
}

fn craft_error(e: craft_audio::AudioError) -> DecodeError {
    match e {
        craft_audio::AudioError::Io(e) => DecodeError::Io(e),
        e => DecodeError::Format(e.to_string()),
    }
}

/// Decode with Symphonia.
fn decode_symphonia(path: &Path) -> Result<DecodedAudio, DecodeError> {
    let file = File::open(path)?;
    let file_len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let probed = symphonia::default::get_probe()
        .format(&hint, mss, &FormatOptions::default(), &MetadataOptions::default())
        .map_err(|e| DecodeError::Format(e.to_string()))?;
    let mut format = probed.format;

    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or(DecodeError::NoTrack)?;
    let track_id = track.id;
    let params = track.codec_params.clone();
    let mut decoder = symphonia::default::get_codecs()
        .make(&params, &DecoderOptions::default())
        .map_err(|e| DecodeError::Format(e.to_string()))?;

    let mut sample_rate = params.sample_rate.unwrap_or(44_100);
    let mut out: Vec<f32> = Vec::with_capacity(reserve_for(params.n_frames.unwrap_or(0), file_len));
    let mut sample_buf: Option<SampleBuffer<f32>> = None;
    let mut channels: usize;

    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(SymError::ResetRequired) => break,
            Err(e) => {
                if out.is_empty() {
                    return Err(DecodeError::Format(e.to_string()));
                }
                break;
            }
        };
        if packet.track_id() != track_id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(decoded) => {
                let spec = *decoded.spec();
                sample_rate = spec.rate;
                channels = spec.channels.count().max(1);
                let buf = sample_buf
                    .get_or_insert_with(|| SampleBuffer::<f32>::new(decoded.capacity() as u64, spec));
                if buf.capacity() < decoded.capacity() * channels {
                    *buf = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
                }
                buf.copy_interleaved_ref(decoded);
                let frames = buf.samples().len() / channels;
                if out.len().saturating_add(frames.saturating_mul(2)) > MAX_DECODED_SAMPLES {
                    return Err(DecodeError::TooLong);
                }
                push_as_stereo(&mut out, buf.samples(), channels);
            }
            Err(SymError::DecodeError(_)) => continue, // skip corrupt frame
            Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(_) => break,
        }
    }

    if out.is_empty() {
        return Err(DecodeError::NoTrack);
    }
    if sample_rate == 0 {
        return Err(DecodeError::Format("the file gives no sample rate".into()));
    }
    Ok(DecodedAudio { samples: out, sample_rate })
}

/// Fold one frame of `n > 2` channels (WAV order: L R C LFE, then surround pairs) to stereo:
/// L = FL + 0.7·C + 0.5·(even channels from the fourth), R likewise with the odd ones.
#[inline]
fn fold_frame(frame: impl Iterator<Item = f32>) -> (f32, f32) {
    let (mut l, mut r) = (0.0f32, 0.0f32);
    for (i, s) in frame.enumerate() {
        match i {
            0 => l += s,
            1 => r += s,
            2 => {
                l += 0.7 * s;
                r += 0.7 * s;
            }
            i if i % 2 == 0 => l += 0.5 * s,
            _ => r += 0.5 * s,
        }
    }
    (l.clamp(-1.0, 1.0), r.clamp(-1.0, 1.0))
}

fn push_as_stereo(out: &mut Vec<f32>, samples: &[f32], channels: usize) {
    match channels {
        1 => {
            for s in samples {
                out.push(*s);
                out.push(*s);
            }
        }
        2 => out.extend_from_slice(samples),
        n => {
            for frame in samples.chunks_exact(n) {
                let (l, r) = fold_frame(frame.iter().copied());
                out.push(l);
                out.push(r);
            }
        }
    }
}

/// Append `frames` frames of planar audio (one `Vec` per channel, WAV order) as stereo.
fn push_planar_as_stereo(out: &mut Vec<f32>, channels: &[Vec<f32>], frames: usize) {
    let start = out.len();
    match channels {
        [] => {}
        [mono] => {
            out.resize(start + 2 * frames, 0.0);
            for (o, s) in out[start..].as_chunks_mut::<2>().0.iter_mut().zip(mono) {
                o[0] = *s;
                o[1] = *s;
            }
        }
        [l, r] => {
            out.resize(start + 2 * frames, 0.0);
            for ((o, a), b) in out[start..].as_chunks_mut::<2>().0.iter_mut().zip(l).zip(r) {
                o[0] = *a;
                o[1] = *b;
            }
        }
        many => {
            out.reserve(2 * frames);
            for i in 0..frames {
                let (l, r) = fold_frame(many.iter().map(|c| c.get(i).copied().unwrap_or(0.0)));
                out.push(l);
                out.push(r);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_wav_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.wav");
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut w = hound::WavWriter::create(&path, spec).unwrap();
        for i in 0..4800 {
            let s = ((i as f32) * 0.05).sin();
            w.write_sample((s * 32_000.0) as i16).unwrap();
            w.write_sample((-s * 32_000.0) as i16).unwrap();
        }
        w.finalize().unwrap();
        let d = decode_file(&path).unwrap();
        assert_eq!(d.sample_rate, 48_000);
        assert_eq!(d.frames(), 4800);
        assert!((d.samples[2] - (0.05f32).sin() * 32_000.0 / 32_768.0).abs() < 1e-3);
        assert!(is_supported(&path));
    }

    /// Both decoders fold surround to stereo the same way.
    #[test]
    fn planar_and_interleaved_fold_alike() {
        let frames = 5;
        let planar: Vec<Vec<f32>> =
            (0..6).map(|c| (0..frames).map(|i| (c * 10 + i) as f32 * 0.01 - 0.2).collect()).collect();
        let inter: Vec<f32> = (0..frames).flat_map(|i| planar.iter().map(move |c| c[i])).collect();
        let (mut a, mut b) = (Vec::new(), Vec::new());
        push_as_stereo(&mut a, &inter, 6);
        push_planar_as_stereo(&mut b, &planar, frames);
        assert_eq!(a, b);
        for (n, ch) in [(1usize, &planar[..1]), (2, &planar[..2])] {
            let inter: Vec<f32> = (0..frames).flat_map(|i| ch.iter().map(move |c| c[i])).collect();
            let (mut a, mut b) = (Vec::new(), Vec::new());
            push_as_stereo(&mut a, &inter, n);
            push_planar_as_stereo(&mut b, ch, frames);
            assert_eq!(a, b, "{n} channels");
        }
    }
}
