//! Background track loading: decode → (analyse if needed) → resample → `Arc<Track>`.

use crossbeam_channel::{Receiver, Sender};
use djcraft_analysis::{decode, TrackAnalysis, WaveformSummary};
use djcraft_engine::track::{BeatGrid, Track};
use djcraft_library::TrackRow;
use std::path::PathBuf;
use std::sync::Arc;

/// Where a loaded track should go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadTarget {
    Deck(usize),
    SamplerPad(usize),
}

pub struct LoadRequest {
    pub target: LoadTarget,
    pub path: PathBuf,
    pub row: Option<TrackRow>,
    pub waveform: Option<WaveformSummary>,
    pub engine_rate: u32,
    pub auto_gain: bool,
}

pub struct LoadResult {
    pub target: LoadTarget,
    pub track: Option<Arc<Track>>,
    /// Fresh analysis to store in the library (only when it wasn't analysed yet).
    pub analysis: Option<TrackAnalysis>,
    pub error: Option<String>,
}

pub struct Loader {
    tx: Sender<LoadRequest>,
    rx: Receiver<LoadResult>,
}

impl Loader {
    pub fn new() -> Loader {
        let (tx, req_rx) = crossbeam_channel::unbounded::<LoadRequest>();
        let (res_tx, rx) = crossbeam_channel::unbounded::<LoadResult>();
        std::thread::Builder::new()
            .name("djcraft-loader".into())
            .spawn(move || {
                for req in req_rx.iter() {
                    let res = load(req);
                    if res_tx.send(res).is_err() {
                        break;
                    }
                }
            })
            .expect("spawn loader");
        Loader { tx, rx }
    }

    pub fn request(&self, req: LoadRequest) {
        let _ = self.tx.send(req);
    }

    pub fn poll(&self) -> Vec<LoadResult> {
        self.rx.try_iter().collect()
    }
}

fn load(req: LoadRequest) -> LoadResult {
    let library_id = req.row.as_ref().map(|r| r.id);
    let audio = match decode::decode_file(&req.path) {
        Ok(a) => a,
        Err(e) => {
            return LoadResult {
                target: req.target,
                track: None,
                analysis: None,
                error: Some(format!("{}: {e}", req.path.display())),
            }
        }
    };

    // Reuse stored analysis when available; otherwise analyse now.
    let (analysis, fresh) = match (&req.row, &req.waveform) {
        (Some(row), Some(wave)) if row.analyzed => (
            TrackAnalysis {
                duration_secs: audio.duration_secs(),
                sample_rate: audio.sample_rate,
                bpm: row.bpm,
                bpm_confidence: 1.0,
                first_beat_secs: row.first_beat_secs,
                key: row.key,
                gain_db: row.gain_db,
                loudness_lufs: None,
                loudness_range_lu: None,
                true_peak_dbtp: None,
                waveform: wave.clone(),
            },
            false,
        ),
        _ => match djcraft_analysis::analyze_audio(&audio) {
            Ok(mut a) => {
                // Prefer tagged BPM/key when the detector was unsure.
                if let Some(row) = &req.row {
                    if a.bpm.is_none() {
                        a.bpm = row.bpm;
                    }
                    if a.key.is_none() {
                        a.key = row.key;
                    }
                }
                (a, true)
            }
            Err(e) => {
                return LoadResult {
                    target: req.target,
                    track: None,
                    analysis: None,
                    error: Some(e.to_string()),
                }
            }
        },
    };

    let (title, artist) = match &req.row {
        Some(r) => (r.title.clone(), r.artist.clone()),
        None => {
            let tags = djcraft_library::tags::read_tags(&req.path);
            (tags.title, tags.artist)
        }
    };
    let mut track = Track::from_analysis(
        &audio,
        &analysis,
        req.engine_rate,
        title,
        artist,
        req.path.to_string_lossy().to_string(),
        library_id,
    );
    if !req.auto_gain {
        track.gain_db = 0.0;
    }
    if track.beatgrid.is_none() {
        if let Some(bpm) = analysis.bpm {
            track.beatgrid = Some(BeatGrid { bpm: bpm as f64, first_beat_frame: 0.0 });
        }
    }
    LoadResult {
        target: req.target,
        track: Some(Arc::new(track)),
        analysis: if fresh { Some(analysis) } else { None },
        error: None,
    }
}
