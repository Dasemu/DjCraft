//! Library folders in a session: their status (online, offline, being scanned), track and missing
//! counts, the subfolder tree, the automatic checks (at start-up and every few minutes while the
//! desktop app runs) and the commands that manage them.
//!
//! A check is an ordinary incremental scan of every library folder ([`djcraft_library::scanner`]):
//! unchanged files cost one `stat`, so a check of a large collection is cheap, runs on the
//! scanner's thread and never blocks the window or the audio thread. Tracks whose file is gone
//! are marked missing, never deleted; deleting them is `library.missing.remove`, asked for
//! explicitly. `docs/LIBRARY.md` describes the whole behaviour.

use crate::registry::{always, opt, req, CommandSpec, Effect, ParamType};
use crate::Session;
use djcraft_i18n::{en, enn};
use djcraft_library::{FolderNode, ScanProgress, TrackRow};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

/// Settings of the automatic folder checks (`library.*` in the settings file).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LibrarySettings {
    /// Check the library folders for new, changed and missing files when the app starts.
    pub check_on_start: bool,
    /// Check them again every `check_interval_mins` minutes while the app runs.
    pub periodic_check: bool,
    /// Minutes between two checks.
    pub check_interval_mins: u32,
}

impl Default for LibrarySettings {
    fn default() -> Self {
        Self { check_on_start: true, periodic_check: true, check_interval_mins: 15 }
    }
}

/// Range of `library.check_interval_mins`.
pub const CHECK_INTERVAL_RANGE: (u32, u32) = (1, 1440);
/// How long after start-up the first check waits (the window is up by then).
const START_DELAY: Duration = Duration::from_secs(3);
/// Shortest time between two browser refreshes while a scan reports progress.
const REFRESH_EVERY: Duration = Duration::from_secs(2);
/// Most subfolders listed per library folder.
pub const MAX_SUBFOLDERS: usize = 5_000;

/// Whether a library folder can be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderStatus {
    /// Not checked since the app started.
    Unknown,
    /// Being scanned now.
    Scanning,
    /// Reachable at the last scan.
    Online,
    /// Not reachable (drive not connected, no permission) or empty at the last scan: its tracks
    /// are kept as they were.
    Offline,
}

impl FolderStatus {
    /// Id used in command results.
    pub fn id(self) -> &'static str {
        match self {
            FolderStatus::Unknown => "unknown",
            FolderStatus::Scanning => "scanning",
            FolderStatus::Online => "online",
            FolderStatus::Offline => "offline",
        }
    }
}

/// A library folder as the browser lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderView {
    pub path: String,
    pub tracks: u64,
    pub missing: u64,
    pub status: FolderStatus,
}

/// Library folder state of a session (part of [`crate::Browser`]).
#[derive(Debug, Default)]
pub struct FolderState {
    /// The library folders with their counts and status (refreshed with the browser).
    pub folders: Vec<FolderView>,
    /// Subfolders of each library folder, from the paths in the database (refreshed after scans,
    /// while the Folders tab is shown), and whether the list was cut at [`MAX_SUBFOLDERS`].
    pub tree: HashMap<String, (Vec<FolderNode>, bool)>,
    tree_dirty: bool,
    /// What the last scan reported about each folder (`true`: reachable).
    online: HashMap<String, bool>,
    /// Folders the running scan covers.
    scanning: Vec<String>,
    /// Progress of the running scan, or the report of the last one.
    pub progress: ScanProgress,
    /// Tracks marked missing in the whole library.
    pub missing_total: u64,
    /// Tracks matching the browser's query; more than its rows when the list is capped.
    pub matching: u64,
    /// The desktop app checks the folders on its own (start-up and every few minutes).
    auto_check: bool,
    next_check: Option<Instant>,
    /// The running scan is an automatic check: no status line unless something changed.
    quiet: bool,
    last_refresh: Option<Instant>,
}

impl FolderState {
    /// When the next automatic check runs, if one is planned.
    pub fn next_check(&self) -> Option<Instant> {
        self.next_check
    }
}

/// The session opened: plan the start-up check (desktop app) or analyse what earlier runs left.
pub(crate) fn on_open(s: &mut Session, auto: bool) {
    s.browser.folders.auto_check = auto;
    s.browser.folders.tree_dirty = true;
    if !auto {
        return;
    }
    if s.config.library.check_on_start && !s.browser.roots.is_empty() {
        s.browser.folders.next_check = Some(Instant::now() + START_DELAY);
    } else {
        s.start_analysis_only();
        schedule_periodic(s);
    }
}

fn schedule_periodic(s: &mut Session) {
    let cfg = s.config.library;
    s.browser.folders.next_check = (s.browser.folders.auto_check && cfg.periodic_check).then(|| {
        let mins = cfg.check_interval_mins.clamp(CHECK_INTERVAL_RANGE.0, CHECK_INTERVAL_RANGE.1);
        Instant::now() + Duration::from_secs(u64::from(mins) * 60)
    });
}

/// The check settings changed: plan the next check with them.
pub(crate) fn settings_changed(s: &mut Session) {
    if s.browser.scanner.is_none() {
        schedule_periodic(s);
    }
}

/// Once per tick: start a due automatic check when nothing else is scanning.
pub(crate) fn tick(s: &mut Session) {
    let f = &s.browser.folders;
    if !f.auto_check || s.is_offline() || s.browser.scanner.is_some() {
        return;
    }
    let Some(due) = f.next_check else { return };
    if Instant::now() < due {
        return;
    }
    s.browser.folders.next_check = None;
    if s.browser.roots.is_empty() {
        schedule_periodic(s);
        return;
    }
    let roots = s.browser.roots.iter().map(std::path::PathBuf::from).collect();
    s.start_scan(roots);
    s.browser.folders.quiet = true;
    s.browser.scan_status = en!("Checking library folders…");
}

/// A scan was started on `roots`.
pub(crate) fn scan_started(s: &mut Session, roots: &[std::path::PathBuf]) {
    let f = &mut s.browser.folders;
    f.scanning = roots.iter().map(|r| r.to_string_lossy().to_string()).collect();
    f.progress = ScanProgress::default();
    f.quiet = false;
}

/// Indexing progress: the status line, and the table now and then.
pub(crate) fn on_progress(s: &mut Session, p: ScanProgress) {
    if !s.browser.folders.quiet {
        s.browser.scan_status = en!(
            "Scanning library folders: {seen} files, {new} new, {updated} changed, {missing} missing",
            seen = p.seen,
            new = p.new,
            updated = p.updated,
            missing = p.missing
        );
    }
    let changed = p.new + p.updated + p.missing + p.restored + p.relinked > 0;
    s.browser.folders.progress = p;
    if changed && refresh_due(s) {
        s.browser.dirty = true;
    }
}

/// Whether the browser may refresh again while a scan is running.
pub(crate) fn refresh_due(s: &Session) -> bool {
    s.browser.folders.last_refresh.is_none_or(|t| t.elapsed() >= REFRESH_EVERY)
}

/// A folder was found reachable or not. An automatic check says so only when it changed.
pub(crate) fn on_root(s: &mut Session, path: String, online: bool) {
    let f = &mut s.browser.folders;
    f.scanning.retain(|r| *r != path);
    let was = f.online.insert(path.clone(), online);
    if !online && (was != Some(false) || !f.quiet) {
        s.set_status(en!(
            "Library folder not available: {path}. Its tracks are kept as they were; connect the drive and rescan.",
            path = path
        ));
    }
}

/// Indexing finished (analysis may follow): say what changed.
pub(crate) fn on_index_done(s: &mut Session, p: ScanProgress, to_analyze: usize) {
    let f = &mut s.browser.folders;
    f.scanning.clear();
    f.tree_dirty = true;
    let changed = p.new + p.updated + p.missing + p.restored + p.relinked > 0;
    let quiet = f.quiet;
    f.progress = p.clone();
    s.browser.dirty = true;
    // An automatic check that changed nothing, or an analysis without a scan, only says what it
    // analyses.
    let scanned = p.seen + p.offline > 0;
    if (quiet || !scanned) && !changed {
        s.browser.scan_status = if to_analyze > 0 {
            enn!(to_analyze, "Analysing {n} track…", "Analysing {n} tracks…")
        } else {
            String::new()
        };
        return;
    }
    s.browser.scan_status = en!(
        "Library folders scanned: {new} new, {updated} changed, {missing} missing, {restored} back, {relinked} moved; analysing {to_analyze}",
        new = p.new,
        updated = p.updated,
        missing = p.missing,
        restored = p.restored,
        relinked = p.relinked,
        to_analyze = to_analyze
    );
    if p.missing > 0 {
        s.set_status(enn!(
            p.missing,
            "{n} track's file was not found: it is marked missing and kept (Folders → Remove missing tracks deletes it)",
            "{n} tracks' files were not found: they are marked missing and kept (Folders → Remove missing tracks deletes them)"
        ));
    }
}

/// The scan thread ended: plan the next automatic check.
pub(crate) fn on_finished(s: &mut Session) {
    let f = &mut s.browser.folders;
    f.scanning.clear();
    f.quiet = false;
    f.tree_dirty = true;
    schedule_periodic(s);
}

/// After the browser rows were read: folder counts, missing total, how many rows match in all and
/// (while the Folders tab is shown) the subfolder trees.
pub(crate) fn after_refresh(s: &mut Session) {
    let lib = s.library.lock();
    let stats = lib.folder_stats().unwrap_or_default();
    let missing_total = lib.missing_count(None).unwrap_or(0);
    let matching = if s.browser.rows.len() >= s.browser.query.limit {
        lib.query_count(&s.browser.query).unwrap_or(s.browser.rows.len() as u64)
    } else {
        s.browser.rows.len() as u64
    };
    let tree = (s.browser.tab == crate::SidebarTab::Folders && s.browser.folders.tree_dirty).then(|| {
        stats
            .iter()
            .map(|f| (f.path.clone(), lib.folder_tree(&f.path, MAX_SUBFOLDERS).unwrap_or_default()))
            .collect::<HashMap<_, _>>()
    });
    drop(lib);
    let f = &mut s.browser.folders;
    f.folders = stats
        .into_iter()
        .map(|st| {
            let status = if f.scanning.contains(&st.path) {
                FolderStatus::Scanning
            } else {
                match f.online.get(&st.path) {
                    Some(true) => FolderStatus::Online,
                    Some(false) => FolderStatus::Offline,
                    None => FolderStatus::Unknown,
                }
            };
            FolderView { path: st.path, tracks: st.tracks, missing: st.missing, status }
        })
        .collect();
    f.missing_total = missing_total;
    f.matching = matching;
    if let Some(t) = tree {
        f.tree = t;
        f.tree_dirty = false;
    }
    f.last_refresh = Some(Instant::now());
}

/// Cancel a running scan and give it a moment to finish its batch (on exit).
pub(crate) fn shutdown(s: &mut Session) {
    s.browser.folders.next_check = None;
    if let Some(sc) = &s.browser.scanner {
        sc.cancel();
        if !sc.wait(Duration::from_secs(2)) {
            log::warn!("library scan still running at exit");
        }
    }
}

/// A track may be loaded: its file is not marked missing, or it is back (then the mark goes).
pub fn check_present(s: &mut Session, row: &TrackRow) -> Result<(), String> {
    if !row.missing {
        return Ok(());
    }
    if Path::new(&row.path).is_file() {
        let _ = s.library.lock().set_missing(row.id, false);
        s.browser.dirty = true;
        return Ok(());
    }
    Err(en!(
        "Cannot load {title}: its file is missing ({path}). Connect its drive or rescan its folder.",
        title = row.title,
        path = row.path
    ))
}

/// Folder list for automation (`library.folders`, `library.state`).
pub fn folders_json(s: &Session, with_tree: bool) -> Value {
    let folders: Vec<Value> = s
        .browser
        .folders
        .folders
        .iter()
        .map(|f| {
            let mut v = json!({
                "path": f.path,
                "tracks": f.tracks,
                "missing": f.missing,
                "status": f.status.id(),
            });
            if with_tree {
                let s_ = s.library.lock().folder_tree(&f.path, MAX_SUBFOLDERS).unwrap_or_default();
                v["subfolders"] = json!(s_
                    .0
                    .iter()
                    .map(|n| json!({"path": n.path, "name": n.name, "depth": n.depth, "tracks": n.tracks}))
                    .collect::<Vec<_>>());
                v["subfolders_truncated"] = json!(s_.1);
            }
            v
        })
        .collect();
    json!(folders)
}

fn db<T>(r: djcraft_library::db::Result<T>) -> Result<T, String> {
    r.map_err(|e| e.to_string())
}

const TRACK_CHOICES: [&str; 2] = ["keep", "remove"];

/// Library folder commands (part of [`crate::commands::all`]).
pub static COMMANDS: &[CommandSpec<Session>] = &[
    CommandSpec {
        id: "library.folders",
        label: "Library folders",
        help: "The library folders with their track and missing counts and status (online, offline, scanning, unknown); `tree` adds each folder's subfolders.",
        params: &[opt("tree", ParamType::Bool, "include the subfolders (from the paths in the library)")],
        effect: Effect::Query,
        enabled: always,
        run: |s, a| {
            s.refresh_browser_if_dirty();
            let p = &s.browser.folders.progress;
            Ok(json!({
                "folders": folders_json(s, a.bool_or("tree", false)),
                "missing": s.browser.folders.missing_total,
                "scanning": s.browser.scanner.is_some(),
                "last_scan": p,
                "check": s.config.library,
            }))
        },
    },
    CommandSpec {
        id: "library.missing.remove",
        label: "Remove missing tracks",
        help: "Delete the tracks whose file is missing (all, or under `folder`) from the library, with their cues, playlist entries and history. Scans never do this on their own.",
        params: &[opt("folder", ParamType::Text, "only under this folder (as library.folders lists it)")],
        effect: Effect::Files,
        enabled: always,
        run: |s, a| {
            let folder = a.opt_text("folder").filter(|f| !f.is_empty());
            let removed = db(s.library.lock().remove_missing_tracks(folder))?;
            s.browser.folders.tree_dirty = true;
            s.browser.dirty = true;
            s.queue.dirty = true;
            s.refresh_browser();
            s.set_status(enn!(removed, "Removed {n} missing track", "Removed {n} missing tracks"));
            Ok(json!({"removed": removed}))
        },
    },
    CommandSpec {
        id: "library.root.remove",
        label: "Remove library folder",
        help: "Remove a folder from the library (its files stay on disk). `tracks`: keep (default) leaves its tracks in the library; remove deletes them with their cues, playlist entries and history.",
        params: &[
            req("path", ParamType::Text, "library folder, as library.folders lists it"),
            opt("tracks", ParamType::Choice(&TRACK_CHOICES), "keep (default) or remove its tracks"),
        ],
        effect: Effect::Files,
        enabled: always,
        run: |s, a| {
            let path = a.text("path")?.to_string();
            if !s.browser.roots.contains(&path) {
                return Err(en!("{path} is not a library folder", path = path));
            }
            let remove = a.opt_text("tracks") == Some("remove");
            let removed = db(s.library.lock().remove_root_with_tracks(&path, remove))?;
            if s.browser.query.folder.as_deref().is_some_and(|f| Path::new(f).starts_with(&path)) {
                s.browser.query.folder = None;
            }
            s.browser.folders.online.remove(&path);
            s.browser.folders.tree.remove(&path);
            s.browser.dirty = true;
            s.queue.dirty = true;
            s.refresh_browser();
            Ok(json!({"removed_tracks": removed}))
        },
    },
];
