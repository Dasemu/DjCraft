//! Offline track analysis for DjCraft.
//!
//! Given an audio file this crate produces everything a DJ deck needs to know before
//! the first beat plays:
//!
//! * decoded, engine-rate PCM ([`decode`])
//! * BPM, confidence and beat grid phase ([`bpm`])
//! * musical key in standard and Camelot notation ([`key`])
//! * a colour waveform overview with low/mid/high energy per bin ([`waveform`])
//! * a loudness-based auto-gain value ([`loudness`])
//!
//! All analysis runs off the audio thread, typically in a `rayon` pool.

#![forbid(unsafe_code)]
#![allow(clippy::needless_range_loop)]
#![warn(missing_docs)]

pub mod bpm;
pub mod decode;
pub mod key;
pub mod loudness;
pub mod stems;
pub mod stft;
pub mod waveform;

use serde::{Deserialize, Serialize};
use std::path::Path;

pub use bpm::BpmResult;
pub use decode::DecodedAudio;
pub use key::Key;
pub use waveform::WaveformSummary;

/// Everything we learn about a track from one analysis pass.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TrackAnalysis {
    /// Track duration in seconds.
    pub duration_secs: f64,
    /// Sample rate of the decoded file.
    pub sample_rate: u32,
    /// Detected tempo (beats per minute), if the detector was confident enough.
    pub bpm: Option<f32>,
    /// Detector confidence in `0.0..=1.0`.
    pub bpm_confidence: f32,
    /// Position of the first beat in seconds (beat grid anchor).
    pub first_beat_secs: f64,
    /// Detected musical key.
    pub key: Option<Key>,
    /// Suggested gain in dB so that tracks play at a consistent loudness.
    pub gain_db: f32,
    /// Integrated loudness in LUFS (EBU R128), if measurable.
    #[serde(default)]
    pub loudness_lufs: Option<f32>,
    /// Loudness range in LU (EBU Tech 3342), if measurable.
    #[serde(default)]
    pub loudness_range_lu: Option<f32>,
    /// True peak in dBTP, if the track is not digital silence.
    #[serde(default)]
    pub true_peak_dbtp: Option<f32>,
    /// Colour waveform overview.
    pub waveform: WaveformSummary,
}

/// Errors from analysis.
#[derive(Debug, thiserror::Error)]
pub enum AnalysisError {
    /// Decoding failed.
    #[error("decode error: {0}")]
    Decode(#[from] decode::DecodeError),
    /// The file produced no audio.
    #[error("file contains no audio")]
    Empty,
}

/// Analyse the decoded audio (does not touch the filesystem).
pub fn analyze_audio(audio: &DecodedAudio) -> Result<TrackAnalysis, AnalysisError> {
    if audio.frames() == 0 {
        return Err(AnalysisError::Empty);
    }
    let mono = audio.to_mono();
    let sr = audio.sample_rate;

    // Run the independent analyses in parallel.
    let ((bpm_res, key_res), (wave, loud)) = rayon::join(
        || rayon::join(|| bpm::detect(&mono, sr), || key::detect(&mono, sr)),
        || {
            rayon::join(
                || waveform::summarize(&audio.samples, sr, waveform::DEFAULT_BINS_PER_SECOND),
                || loudness::analyze(&audio.samples, sr),
            )
        },
    );

    Ok(TrackAnalysis {
        duration_secs: audio.duration_secs(),
        sample_rate: sr,
        bpm: if bpm_res.confidence >= bpm::MIN_CONFIDENCE { Some(bpm_res.bpm) } else { None },
        bpm_confidence: bpm_res.confidence,
        first_beat_secs: bpm_res.first_beat_secs,
        key: key_res,
        gain_db: loudness::auto_gain_from_report(&loud).unwrap_or(0.0),
        loudness_lufs: loud.integrated_lufs,
        loudness_range_lu: loud.range_lu,
        true_peak_dbtp: loud.true_peak_dbtp,
        waveform: wave,
    })
}

/// Decode and analyse a file.
pub fn analyze_file(path: &Path) -> Result<TrackAnalysis, AnalysisError> {
    let audio = decode::decode_file(path)?;
    analyze_audio(&audio)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analyze_synthetic_track() {
        // 128 BPM click track with a C major pad underneath.
        let sr = 44_100u32;
        let secs = 20.0;
        let frames = (sr as f64 * secs) as usize;
        let beat = sr as f64 * 60.0 / 128.0;
        let mut samples = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let t = i as f32 / sr as f32;
            // C major pad with the root in the bass (as a real track would have).
            let pad = 0.2 * (2.0 * std::f32::consts::PI * 130.81 * t).sin()
                + 0.12 * (2.0 * std::f32::consts::PI * 261.63 * t).sin()
                + 0.08 * (2.0 * std::f32::consts::PI * 329.63 * t).sin()
                + 0.1 * (2.0 * std::f32::consts::PI * 392.0 * t).sin();
            let since_beat = (i as f64) % beat;
            let click = if since_beat < 400.0 {
                let env = 1.0 - since_beat as f32 / 400.0;
                env * (2.0 * std::f32::consts::PI * 2_000.0 * t).sin() * 0.8
            } else {
                0.0
            };
            let s = pad + click;
            samples.push(s);
            samples.push(s);
        }
        let audio = DecodedAudio { samples, sample_rate: sr };
        let a = analyze_audio(&audio).unwrap();
        let bpm = a.bpm.expect("bpm detected");
        assert!((bpm - 128.0).abs() < 0.6, "bpm {bpm}");
        assert_eq!(a.key, Some(Key::new(0, false)), "key {:?}", a.key);
        assert!(a.first_beat_secs >= 0.0 && a.first_beat_secs < 0.5, "first beat {}", a.first_beat_secs);
        assert!(!a.waveform.low.is_empty());
    }
}
