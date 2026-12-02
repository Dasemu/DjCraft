//! In-memory track representation shared between the UI and the audio thread.

use djcraft_analysis::{Key, TempoMap, TrackAnalysis, WaveformSummary};
use djcraft_dsp::interp::SampleSource;
use serde::{Deserialize, Serialize};
use std::sync::{Arc, OnceLock};

/// A cue point / hot cue.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CuePoint {
    /// Position in frames.
    pub frame: f64,
    /// Optional label.
    pub label: String,
    /// Colour as 0xRRGGBB.
    pub color: u32,
}

/// Number of hot cue slots per deck.
pub const NUM_HOT_CUES: usize = 8;

/// A fully decoded track at the engine sample rate.
#[derive(Debug)]
pub struct Track {
    /// Interleaved stereo PCM.
    pub samples: Vec<f32>,
    /// Engine sample rate the samples are at.
    pub sample_rate: u32,
    /// Beat grid (tempo map, seconds), if the tempo was detected. Immutable: an edited grid is a
    /// new map handed to the deck with `Command::SetGrid`.
    pub beatgrid: Option<Arc<TempoMap>>,
    /// Musical key.
    pub key: Option<Key>,
    /// Auto-gain in dB.
    pub gain_db: f32,
    /// Waveform overview for drawing.
    pub waveform: WaveformSummary,
    /// Display title.
    pub title: String,
    /// Display artist.
    pub artist: String,
    /// Library id (if the track came from the library).
    pub library_id: Option<i64>,
    /// Path on disk.
    pub path: String,
    // ---- stems ----
    /// Separated stems, set once by a background job after loading (see `stems.rs`).
    /// Reading is a lock-free atomic load, so the audio thread may check it every block.
    stems: OnceLock<crate::stems::Stems>,
}

impl Track {
    /// Build a track from decoded samples and analysis, resampling to `engine_rate`.
    pub fn from_analysis(
        audio: &djcraft_analysis::DecodedAudio,
        analysis: &TrackAnalysis,
        engine_rate: u32,
        title: String,
        artist: String,
        path: String,
        library_id: Option<i64>,
    ) -> Track {
        let resampled = audio.resampled(engine_rate);
        let beatgrid = analysis.grid().map(Arc::new);
        Track {
            samples: resampled.samples,
            sample_rate: engine_rate,
            beatgrid,
            key: analysis.key,
            gain_db: analysis.gain_db,
            waveform: analysis.waveform.clone(),
            title,
            artist,
            library_id,
            path,
            stems: OnceLock::new(),
        }
    }

    /// Synthetic silent track (handy for tests).
    pub fn silent(frames: usize, sample_rate: u32) -> Track {
        Track {
            samples: vec![0.0; frames * 2],
            sample_rate,
            beatgrid: None,
            key: None,
            gain_db: 0.0,
            waveform: WaveformSummary::default(),
            title: String::new(),
            artist: String::new(),
            library_id: None,
            path: String::new(),
            stems: OnceLock::new(),
        }
    }

    /// Number of frames.
    #[inline]
    pub fn frames(&self) -> usize {
        self.samples.len() / 2
    }

    /// Duration in seconds.
    pub fn duration_secs(&self) -> f64 {
        self.frames() as f64 / self.sample_rate as f64
    }

    /// Separated stems, once available.
    #[inline]
    pub fn stems(&self) -> Option<&crate::stems::Stems> {
        self.stems.get()
    }

    /// Attach stems (once). Fails when they do not match the track's length and rate
    /// or the track already has stems (the rejected stems are dropped by the caller's thread).
    pub fn set_stems(&self, stems: crate::stems::Stems) -> Result<(), &'static str> {
        if stems.frames() != self.frames() || stems.sample_rate() != self.sample_rate {
            return Err("stems do not match the track");
        }
        self.stems.set(stems).map_err(|_| "the track already has stems")
    }

    /// Shared pointer for handing to the engine.
    pub fn shared(self) -> Arc<Track> {
        Arc::new(self)
    }
}

impl SampleSource for Track {
    #[inline]
    fn frames(&self) -> usize {
        self.samples.len() / 2
    }

    #[inline]
    fn frame_at(&self, pos: i64) -> (f32, f32) {
        self.samples.as_slice().frame_at(pos)
    }
}

/// A view of a track that wraps reads into a loop region. Used by the time
/// stretcher so grains read across a loop boundary come from inside the loop.
pub struct LoopedSource<'a, S: SampleSource + ?Sized = Track> {
    /// Underlying track.
    pub track: &'a S,
    /// Loop start frame (inclusive).
    pub start: f64,
    /// Loop end frame (exclusive).
    pub end: f64,
}

impl<S: SampleSource + ?Sized> SampleSource for LoopedSource<'_, S> {
    #[inline]
    fn frames(&self) -> usize {
        self.track.frames()
    }

    #[inline]
    fn frame_at(&self, pos: i64) -> (f32, f32) {
        let len = self.end - self.start;
        if len < 2.0 {
            return self.track.frame_at(pos);
        }
        let p = pos as f64;
        let wrapped =
            if p >= self.start && p < self.end { p } else { self.start + (p - self.start).rem_euclid(len) };
        self.track.frame_at(wrapped as i64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn looped_source_wraps() {
        let mut t = Track::silent(100, 48_000);
        for i in 0..100 {
            t.samples[i * 2] = i as f32;
        }
        let ls = LoopedSource { track: &t, start: 10.0, end: 20.0 };
        assert_eq!(ls.frame_at(15).0, 15.0);
        assert_eq!(ls.frame_at(20).0, 10.0);
        assert_eq!(ls.frame_at(25).0, 15.0);
        assert_eq!(ls.frame_at(9).0, 19.0);
    }
}
