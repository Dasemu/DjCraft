//! Background folder scanning and analysis.
//!
//! A scan is incremental: a file whose size and modification time match the database is counted
//! as unchanged and costs one `stat` (no tag read, no write). New and changed files have their
//! tags read without holding the library lock; the database is written in batches of
//! [`BATCH`] changes, one short transaction each, so the window and the loader never wait long
//! for the lock. Files that are gone are marked missing (never deleted), files that came back are
//! unmarked, and a new file that is clearly a missing track moved elsewhere takes over that
//! track's row (see [`crate::folders`] and `docs/LIBRARY.md`). A library folder that cannot be
//! read, or that is reachable but holds no audio file while the library has tracks there (the
//! empty mount point of an unplugged drive), is reported offline and nothing under it changes.
//!
//! After indexing, tracks that still need analysis are analysed on a thread pool that leaves one
//! core free for the audio thread and the window.

use crate::db::Library;
use crate::folders::{is_under, same_recording, Change, Known};
use crate::tags::{read_tags, FileTags};
use crossbeam_channel::Sender;
use djcraft_analysis::decode::is_supported;
use parking_lot::Mutex;
use rayon::prelude::*;
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use walkdir::WalkDir;

/// Database changes written per transaction.
pub const BATCH: usize = 256;
/// Rows read per query when loading what the database knows about a folder.
const PAGE: usize = 2_000;

/// What a scan found so far.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ScanProgress {
    /// Audio files found in the library folders.
    pub seen: usize,
    /// Files added to the library.
    pub new: usize,
    /// Known files whose size or modification time changed (tags read again, analysis again).
    pub updated: usize,
    /// Known files with the same size and modification time (skipped).
    pub unchanged: usize,
    /// Tracks newly marked missing (their file is gone).
    pub missing: usize,
    /// Missing tracks whose file is back.
    pub restored: usize,
    /// Moved files matched to their missing track.
    pub relinked: usize,
    /// Library folders that could not be scanned (not connected, unreadable or empty).
    pub offline: usize,
    /// Files whose tags were read.
    pub tags_read: usize,
}

/// Progress events emitted by the scanner.
#[derive(Debug, Clone)]
pub enum ScanEvent {
    /// Indexing progress.
    Progress(ScanProgress),
    /// Whether a library folder could be scanned.
    Root {
        /// The folder as stored in the library.
        path: String,
        /// Reachable and scanned; `false`: offline, nothing under it was changed.
        online: bool,
    },
    /// Indexing finished, analysis starting.
    IndexDone {
        /// Audio files found.
        total: usize,
        /// Tracks needing analysis.
        to_analyze: usize,
        /// The whole indexing report.
        progress: ScanProgress,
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
    done: Arc<AtomicBool>,
}

impl Scanner {
    /// Start scanning `roots` into `library` on a background thread, then analyse what needs it.
    ///
    /// # Errors
    /// Fails when the operating system cannot start the thread.
    pub fn start(
        roots: Vec<PathBuf>,
        library: Arc<Mutex<Library>>,
        events: Sender<ScanEvent>,
    ) -> std::io::Result<Scanner> {
        let cancel = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicBool::new(false));
        let (cancel2, done2) = (cancel.clone(), done.clone());
        std::thread::Builder::new().name("djcraft-scanner".into()).spawn(move || {
            run(roots, &library, &events, &cancel2);
            done2.store(true, Ordering::Release);
        })?;
        Ok(Scanner { cancel, done })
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

    /// Whether the scan thread has ended.
    pub fn is_finished(&self) -> bool {
        self.done.load(Ordering::Acquire)
    }

    /// Wait up to `timeout` for the scan thread to end; returns whether it did. (An analysis
    /// already running finishes its current file first.)
    pub fn wait(&self, timeout: Duration) -> bool {
        let start = Instant::now();
        while !self.is_finished() {
            if start.elapsed() >= timeout {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        true
    }
}

fn run(roots: Vec<PathBuf>, library: &Arc<Mutex<Library>>, events: &Sender<ScanEvent>, cancel: &AtomicBool) {
    let progress = index(&roots, library, Some(events), cancel);
    if cancel.load(Ordering::Relaxed) {
        let _ = events.send(ScanEvent::Finished { cancelled: true });
        return;
    }
    let pending = library.lock().pending_analysis().unwrap_or_default();
    let _ = events.send(ScanEvent::IndexDone {
        total: progress.seen,
        to_analyze: pending.len(),
        progress: progress.clone(),
    });
    analyze(pending, library, events, cancel);
    let _ = events.send(ScanEvent::Finished { cancelled: cancel.load(Ordering::Relaxed) });
}

/// Threads for background analysis: every core but one (at least one thread).
pub fn analysis_threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get()).saturating_sub(1).max(1)
}

fn analyze(
    pending: Vec<(i64, String, u64, i64)>,
    library: &Arc<Mutex<Library>>,
    events: &Sender<ScanEvent>,
    cancel: &AtomicBool,
) {
    let total = pending.len();
    if total == 0 {
        return;
    }
    let done = AtomicUsize::new(0);
    let one = |(id, path, size, mtime): &(i64, String, u64, i64)| {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        match djcraft_analysis::analyze_file(Path::new(path)) {
            Ok(a) => {
                // A file that changed while it was analysed is analysed again at the next scan.
                if file_stamp(Path::new(path)) != Some((*size, *mtime)) {
                    return;
                }
                {
                    let mut lib = library.lock();
                    if lib.file_stamp(*id).ok().flatten() != Some((*size, *mtime)) {
                        return;
                    }
                    if let Err(e) = lib.set_analysis(*id, &a) {
                        log::warn!("store analysis {path}: {e}");
                    }
                }
                let d = done.fetch_add(1, Ordering::Relaxed) + 1;
                let _ = events.send(ScanEvent::Analyzed { id: *id, done: d, total });
            }
            Err(e) => {
                let _ = events.send(ScanEvent::Failed { path: path.clone(), error: e.to_string() });
            }
        }
    };
    match rayon::ThreadPoolBuilder::new()
        .num_threads(analysis_threads())
        .thread_name(|i| format!("djcraft-analysis-{i}"))
        .build()
    {
        Ok(pool) => pool.install(|| pending.par_iter().for_each(one)),
        Err(e) => {
            log::warn!("analysis pool: {e}; analysing on the scan thread");
            pending.iter().for_each(one);
        }
    }
}

/// A file's size and modification time (whole seconds since 1970), as the database stores them.
pub fn file_stamp(path: &Path) -> Option<(u64, i64)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.len(), mtime_secs(&meta)))
}

fn mtime_secs(meta: &std::fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// A new file found by the walk, kept until the end when it may be a moved track.
struct NewFile {
    path: String,
    tags: FileTags,
    size: u64,
    mtime: i64,
    video: Option<crate::video::TrackVideo>,
}

/// Writes changes in batches and reports progress.
struct Writer<'a> {
    library: &'a Mutex<Library>,
    events: Option<&'a Sender<ScanEvent>>,
    batch: Vec<Change>,
    progress: ScanProgress,
    last_report: Instant,
}

impl Writer<'_> {
    fn push(&mut self, c: Change) {
        self.batch.push(c);
        if self.batch.len() >= BATCH {
            self.flush();
        }
    }

    fn flush(&mut self) {
        if self.batch.is_empty() {
            return;
        }
        // One short transaction; tags were read before taking the lock.
        if let Err(e) = self.library.lock().apply_changes(&self.batch) {
            log::warn!("library scan: could not write {} changes: {e}", self.batch.len());
        }
        self.batch.clear();
        self.report(true);
    }

    fn report(&mut self, force: bool) {
        if force || self.last_report.elapsed() >= Duration::from_millis(250) {
            if let Some(tx) = self.events {
                let _ = tx.send(ScanEvent::Progress(self.progress.clone()));
            }
            self.last_report = Instant::now();
        }
    }

    fn root(&self, path: &Path, online: bool) {
        if let Some(tx) = self.events {
            let _ = tx.send(ScanEvent::Root { path: path.to_string_lossy().to_string(), online });
        }
    }
}

/// Index `roots` into `library` on the calling thread (no analysis) and return what changed.
/// [`Scanner::start`] runs this on its own thread; tests call it directly.
pub fn index(
    roots: &[PathBuf],
    library: &Mutex<Library>,
    events: Option<&Sender<ScanEvent>>,
    cancel: &AtomicBool,
) -> ScanProgress {
    let mut w = Writer {
        library,
        events,
        batch: Vec::new(),
        progress: ScanProgress::default(),
        last_report: Instant::now(),
    };
    // A folder inside another one being scanned is covered by it.
    let mut roots: Vec<PathBuf> = roots.to_vec();
    roots.sort();
    roots.dedup();
    let roots: Vec<PathBuf> =
        roots.iter().filter(|r| !roots.iter().any(|o| is_under(r, o))).cloned().collect();

    // What the database knows about every scanned folder, before walking any of them, so a file
    // moved from one folder to another is recognised.
    let mut known: HashMap<String, Known> = HashMap::new();
    let mut known_by_root: Vec<(PathBuf, usize)> = Vec::new();
    for root in &roots {
        if std::fs::read_dir(root).is_err() {
            w.progress.offline += 1;
            w.root(root, false);
            continue;
        }
        let key = root.to_string_lossy().to_string();
        let mut after = String::new();
        let mut count = 0;
        loop {
            let page = library.lock().known_page(&key, &after, PAGE).unwrap_or_default();
            let Some(last) = page.last() else { break };
            after = last.path.clone();
            let full = page.len() == PAGE;
            count += page.len();
            for k in page {
                known.insert(k.path.clone(), k);
            }
            if !full {
                break;
            }
        }
        known_by_root.push((root.clone(), count));
    }
    // A new file of the same size as a missing (or soon missing) track may be a move: decided
    // after the walk, when every missing track is known.
    let mut maybe_moved_sizes: HashSet<u64> = library.lock().missing_sizes().unwrap_or_default();
    maybe_moved_sizes.extend(known.values().map(|k| k.size));
    let mut deferred: Vec<NewFile> = Vec::new();
    let mut unreadable: Vec<PathBuf> = Vec::new();
    let mut scanned_roots: Vec<PathBuf> = Vec::new();

    for (root, known_count) in &known_by_root {
        let seen_before = w.progress.seen;
        for entry in WalkDir::new(root).follow_links(true) {
            if cancel.load(Ordering::Relaxed) {
                w.flush();
                return w.progress;
            }
            let entry = match entry {
                Ok(e) => e,
                Err(e) => {
                    // Nothing under a folder that could not be read is marked missing.
                    if let Some(p) = e.path() {
                        unreadable.push(p.to_path_buf());
                    }
                    continue;
                }
            };
            if !entry.file_type().is_file() || !is_supported(entry.path()) {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                unreadable.push(entry.path().to_path_buf());
                continue;
            };
            let (size, mtime) = (meta.len(), mtime_secs(&meta));
            let path = entry.path().to_string_lossy().to_string();
            w.progress.seen += 1;
            match known.remove(&path) {
                Some(k) if k.size == size && k.mtime == mtime => {
                    w.progress.unchanged += 1;
                    if k.missing {
                        w.progress.restored += 1;
                        w.push(Change::Present { id: k.id });
                    }
                    if !k.video_probed {
                        if let Some(video) = crate::video::probe(entry.path()) {
                            w.push(Change::Video { id: k.id, video });
                        }
                    }
                }
                Some(k) => {
                    w.progress.updated += 1;
                    if k.missing {
                        w.progress.restored += 1;
                    }
                    w.progress.tags_read += 1;
                    let tags = read_tags(entry.path());
                    let video = crate::video::probe(entry.path());
                    w.push(Change::Update { path, tags, size, mtime, video });
                }
                None => {
                    w.progress.tags_read += 1;
                    let tags = read_tags(entry.path());
                    let video = crate::video::probe(entry.path());
                    let f = NewFile { path, tags, size, mtime, video };
                    if maybe_moved_sizes.contains(&size) {
                        deferred.push(f);
                    } else {
                        w.progress.new += 1;
                        w.push(insert(f));
                    }
                }
            }
            w.report(false);
        }
        // A reachable folder without a single audio file while the library has tracks there is
        // most likely the empty mount point of a drive that is not connected.
        if w.progress.seen == seen_before && *known_count > 0 {
            w.progress.offline += 1;
            w.root(root, false);
        } else {
            scanned_roots.push(root.clone());
            w.root(root, true);
        }
    }

    // Files of scanned folders that were not found: missing (kept, never deleted).
    for k in known.values() {
        let path = Path::new(&k.path);
        let in_scanned = scanned_roots.iter().any(|r| is_under(path, r));
        let in_unreadable = unreadable.iter().any(|u| path == u || is_under(path, u));
        if k.missing || !in_scanned || in_unreadable || path.exists() {
            continue;
        }
        w.progress.missing += 1;
        w.push(Change::Missing { id: k.id });
    }
    w.flush();

    // Moved files: relink when the match is unambiguous both ways.
    let mut candidates: HashMap<u64, Vec<crate::folders::MissingTrack>> = HashMap::new();
    for f in &deferred {
        if let std::collections::hash_map::Entry::Vacant(e) = candidates.entry(f.size) {
            e.insert(library.lock().missing_with_size(f.size).unwrap_or_default());
        }
    }
    let matches: Vec<Vec<i64>> = deferred
        .iter()
        .map(|f| {
            candidates
                .get(&f.size)
                .map(|c| c.iter().filter(|m| same_recording(m, &f.path, &f.tags)).map(|m| m.id).collect())
                .unwrap_or_default()
        })
        .collect();
    let mut claims: HashMap<i64, usize> = HashMap::new();
    for m in matches.iter().flatten() {
        *claims.entry(*m).or_default() += 1;
    }
    for (f, m) in deferred.into_iter().zip(matches) {
        match m.as_slice() {
            [id] if claims.get(id) == Some(&1) => {
                w.progress.relinked += 1;
                w.push(Change::Relink { id: *id, path: f.path, size: f.size, mtime: f.mtime });
            }
            _ => {
                w.progress.new += 1;
                w.push(insert(f));
            }
        }
    }
    w.flush();
    w.progress
}

fn insert(f: NewFile) -> Change {
    Change::Insert { path: f.path, tags: f.tags, size: f.size, mtime: f.mtime, video: f.video }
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
