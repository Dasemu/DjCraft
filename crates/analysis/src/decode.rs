//! Audio file decoding via Symphonia (MP3, AAC/M4A, FLAC, OGG/Vorbis, WAV, AIFF...).

use std::fs::File;
use std::path::Path;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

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
    /// Symphonia could not parse the container or codec.
    #[error("unsupported or corrupt audio: {0}")]
    Format(String),
    /// No decodable audio track.
    #[error("no audio track found")]
    NoTrack,
}

/// File extensions DjCraft can decode.
pub const SUPPORTED_EXTENSIONS: &[&str] = &[
    "mp3", "flac", "wav", "wave", "ogg", "oga", "opus", "m4a", "mp4", "aac", "aif", "aiff", "mkv", "webm",
    // Video decks: the audio of music videos (the pictures are djcraft-video's).
    "m4v", "mov",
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
    let file = File::open(path)?;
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
    let est_frames = params.n_frames.unwrap_or(0) as usize;
    let mut out: Vec<f32> = Vec::with_capacity(est_frames.saturating_mul(2).min(1 << 28));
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
    Ok(DecodedAudio { samples: out, sample_rate })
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
            // Downmix: L = FL + 0.7*C + 0.7*SL, R = FR + 0.7*C + 0.7*SR (approximate).
            for frame in samples.chunks_exact(n) {
                let mut l = frame[0];
                let mut r = frame[1];
                if n > 2 {
                    l += 0.7 * frame[2];
                    r += 0.7 * frame[2];
                }
                for (i, s) in frame.iter().enumerate().skip(3) {
                    if i % 2 == 0 {
                        l += 0.5 * s;
                    } else {
                        r += 0.5 * s;
                    }
                }
                out.push(l.clamp(-1.0, 1.0));
                out.push(r.clamp(-1.0, 1.0));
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
}
