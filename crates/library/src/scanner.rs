//! Background folder scanning and analysis.

use crate::db::Library;
use crate::tags::read_tags;
use crossbeam_channel::Sender;
use djcraft_analysis::decode::is_supported;
use parking_lot::Mutex;
use rayon::prelude::*;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use walkdir::WalkDir;

/// Progress events emitted by the scanner.
#[derive(Debug, Clone)]
pub enum ScanEvent {
    /// A file was added or refreshed in the database.
    Indexed {
        /// Files indexed so far.
        count: usize,
    },
    /// Indexing finished, analysis starting.
    IndexDone {
        /// Total files indexed.
        total: usize,
        /// Tracks needing analysis.
        to_analyze: usize,
    },
    /// A track was analysed.
    Analyzed {
        /// Track id.
        id: i64,
        /// Analysed so far.
        done: usize,
        /// Total to analyse.
        total: usize,
    },
    /// Analysis of a track failed.
    Failed {
        /// Path.
        path: String,
        /// Error message.
        error: String,
    },
    /// Everything finished (or was cancelled).
    Finished {
        /// Whether cancelled.
        cancelled: bool,
    },
}

/// Handle to a running scan.
pub struct Scanner {
    cancel: Arc<AtomicBool>,
}

impl Scanner {
    /// Start scanning `roots` into `library` on a background thread.
    ///
    /// # Errors
    /// Fails when the operating system cannot start the thread.
    pub fn start(
        roots: Vec<PathBuf>,
        library: Arc<Mutex<Library>>,
        events: Sender<ScanEvent>,
    ) -> std::io::Result<Scanner> {
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel2 = cancel.clone();
        std::thread::Builder::new()
            .name("djcraft-scanner".into())
            .spawn(move || run(roots, library, events, cancel2))?;
        Ok(Scanner { cancel })
    }

    /// Analyse whatever is still unanalysed, without re-indexing.
    pub fn analyze_pending(
        library: Arc<Mutex<Library>>,
        events: Sender<ScanEvent>,
    ) -> std::io::Result<Scanner> {
        Self::start(Vec::new(), library, events)
    }

    /// Request cancellation.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

fn run(
    roots: Vec<PathBuf>,
    library: Arc<Mutex<Library>>,
    events: Sender<ScanEvent>,
    cancel: Arc<AtomicBool>,
) {
    let mut count = 0usize;
    for root in &roots {
        for entry in WalkDir::new(root).follow_links(true).into_iter().filter_map(|e| e.ok()) {
            if cancel.load(Ordering::Relaxed) {
                let _ = events.send(ScanEvent::Finished { cancelled: true });
                return;
            }
            if !entry.file_type().is_file() || !is_supported(entry.path()) {
                continue;
            }
            let meta = match entry.metadata() {
                Ok(m) => m,
                Err(_) => continue,
            };
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            let tags = read_tags(entry.path());
            let res = library.lock().upsert_track(entry.path(), &tags, meta.len(), mtime);
            let (id, changed) = match res {
                Ok(r) => r,
                Err(e) => {
                    log::warn!("index {}: {e}", entry.path().display());
                    continue;
                }
            };
            // Video decks: note whether a movie file has pictures (reads its index only).
            if changed || library.lock().track_video(id).ok().flatten().is_none() {
                if let Some(v) = crate::video::probe(entry.path()) {
                    let _ = library.lock().set_track_video(id, &v);
                }
            }
            count += 1;
            if count.is_multiple_of(25) {
                let _ = events.send(ScanEvent::Indexed { count });
            }
        }
    }

    let pending = library.lock().unanalyzed().unwrap_or_default();
    let total = pending.len();
    let _ = events.send(ScanEvent::IndexDone { total: count, to_analyze: total });

    let done = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    pending.par_iter().for_each(|(id, path)| {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        match djcraft_analysis::analyze_file(Path::new(path)) {
            Ok(a) => {
                if let Err(e) = library.lock().set_analysis(*id, &a) {
                    log::warn!("store analysis {path}: {e}");
                }
                let d = done.fetch_add(1, Ordering::Relaxed) + 1;
                let _ = events.send(ScanEvent::Analyzed { id: *id, done: d, total });
            }
            Err(e) => {
                let _ = events.send(ScanEvent::Failed { path: path.clone(), error: e.to_string() });
            }
        }
    });
    let _ = events.send(ScanEvent::Finished { cancelled: cancel.load(Ordering::Relaxed) });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_and_analyzes_folder() {
        let dir = tempfile::tempdir().unwrap();
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: 44_100,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        for name in ["one.wav", "two.wav"] {
            let mut w = hound::WavWriter::create(dir.path().join(name), spec).unwrap();
            for i in 0..44_100 * 3 {
                // 120 BPM clicks.
                let s = if i % 22_050 < 300 { 0.8 } else { 0.0 };
                w.write_sample((s * 32_000.0) as i16).unwrap();
                w.write_sample((s * 32_000.0) as i16).unwrap();
            }
            w.finalize().unwrap();
        }
        std::fs::write(dir.path().join("notes.txt"), "ignore me").unwrap();

        let lib = Arc::new(Mutex::new(Library::open_in_memory().unwrap()));
        let (tx, rx) = crossbeam_channel::unbounded();
        let _scanner = Scanner::start(vec![dir.path().to_path_buf()], lib.clone(), tx).unwrap();
        let mut finished = false;
        for ev in rx.iter() {
            if let ScanEvent::Finished { cancelled } = ev {
                assert!(!cancelled);
                finished = true;
                break;
            }
        }
        assert!(finished);
        let lib = lib.lock();
        assert_eq!(lib.track_count().unwrap(), 2);
        assert!(lib.unanalyzed().unwrap().is_empty());
        let rows = lib.query(&Default::default()).unwrap();
        assert!(rows.iter().all(|t| t.analyzed));
        assert!(lib.waveform(rows[0].id).unwrap().is_some());
    }
}
