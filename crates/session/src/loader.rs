//! Background track loading: decode → (analyse if needed) → resample → `Arc<Track>`.

use crossbeam_channel::{Receiver, Sender};
use djcraft_analysis::{decode, TrackAnalysis, WaveformSummary};
use djcraft_engine::track::Track;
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
    /// Automix: where the track's music starts and ends (deck loads; see `crate::queue`).
    pub mix_points: Option<djcraft_analysis::MixPoints>,
}

pub struct Loader {
    tx: Sender<LoadRequest>,
    res_tx: Sender<LoadResult>,
    rx: Receiver<LoadResult>,
    /// The loader thread could not be started: load on the calling thread instead.
    inline: bool,
}

impl Default for Loader {
    fn default() -> Self {
        Self::new()
    }
}

impl Loader {
    pub fn new() -> Loader {
        let (tx, req_rx) = crossbeam_channel::unbounded::<LoadRequest>();
        let (res_tx, rx) = crossbeam_channel::unbounded::<LoadResult>();
        let thread_tx = res_tx.clone();
        let spawned = std::thread::Builder::new()
            .name("djcraft-loader".into())
            .spawn(move || {
                for req in req_rx.iter() {
                    let res = load(req);
                    if thread_tx.send(res).is_err() {
                        break;
                    }
                }
            })
            .is_ok();
        if !spawned {
            log::error!("could not start the loader thread; tracks load on the calling thread");
        }
        Loader { tx, res_tx, rx, inline: !spawned }
    }

    pub fn request(&self, req: LoadRequest) {
        if self.inline {
            let _ = self.res_tx.send(load(req));
        } else {
            let _ = self.tx.send(req);
        }
    }

    pub fn poll(&self) -> Vec<LoadResult> {
        self.rx.try_iter().collect()
    }
}

/// Decode, analyse if needed and resample one file on the calling thread.
pub fn load(req: LoadRequest) -> LoadResult {
    load_inner(req)
}

fn load_inner(req: LoadRequest) -> LoadResult {
    let library_id = req.row.as_ref().map(|r| r.id);
    let audio = match decode::decode_file(&req.path) {
        Ok(a) => a,
        Err(e) => {
            return LoadResult {
                target: req.target,
                track: None,
                analysis: None,
                error: Some(format!("{}: {e}", req.path.display())),
                mix_points: None,
            }
        }
    };

    // Reuse stored analysis when available; otherwise analyse now. Library folders: a file whose
    // size or modification time differs from the library's was changed since it was analysed.
    let unchanged =
        |row: &TrackRow| djcraft_library::scanner::file_stamp(&req.path) == Some((row.file_size, row.mtime));
    let (analysis, fresh) = match (&req.row, &req.waveform) {
        (Some(row), Some(wave)) if row.analyzed && unchanged(row) => (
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
                // A stored variable grid is applied by the session after the load.
                tempo_map: None,
                bars: None,
                // Automix: measured below from the decoded audio when the library has none.
                mix_points: None,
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
                    mix_points: None,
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
    // Automix: a fresh analysis measured the mix points; a stored one may be from before they
    // existed, so measure them from the decoded audio (one pass over the samples, no copy). The
    // session aligns them to the deck's grid and stores them.
    let mix_points = match (req.target, fresh) {
        (LoadTarget::Deck(_), true) => analysis.mix_points,
        (LoadTarget::Deck(_), false) => {
            djcraft_analysis::mix_points::detect_interleaved(&audio.samples, 2, audio.sample_rate, None)
        }
        (LoadTarget::SamplerPad(_), _) => None,
    };
    LoadResult {
        target: req.target,
        track: Some(Arc::new(track)),
        analysis: if fresh { Some(analysis) } else { None },
        error: None,
        mix_points,
    }
}
