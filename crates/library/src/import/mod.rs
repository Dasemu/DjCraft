//! Importers for other DJ software and playlist files.
//!
//! Every importer is split in two steps:
//!
//! 1. a **pure parser** (`rekordbox::parse`, `itunes::parse`, `serato::parse_crate`,
//!    `m3u::parse`) turning a document into [`ImportData`] (no file system or database access,
//!    unit-tested with inline fixtures), and
//! 2. the shared [`apply`] step, which skips missing files, reads tags, inserts tracks through
//!    [`Library::upsert_track`] (the scanner's upsert path), stores imported BPM / key / beat
//!    grid / cues and creates the playlists.
//!
//! [`apply`] takes a `&Mutex<Library>` and only holds the lock while writing one track, so a
//! background import never freezes the UI.

pub mod itunes;
pub mod m3u;
pub mod rekordbox;
pub mod serato;

use crate::db::{Library, LibraryError};
use crate::model::StoredCues;
use crate::tags::{parse_key_tag, read_tags};
use parking_lot::Mutex;
use rusqlite::{params, OptionalExtension};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Import errors.
#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    /// File system error.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// Malformed XML.
    #[error("invalid XML: {0}")]
    Xml(#[from] roxmltree::Error),
    /// Well-formed but not the expected document.
    #[error("{0}")]
    Format(String),
    /// Database error.
    #[error(transparent)]
    Library(#[from] LibraryError),
}

/// Result alias.
pub type Result<T> = std::result::Result<T, ImportError>;

/// Supported sources.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportKind {
    /// Rekordbox `DJ_PLAYLISTS` XML export.
    RekordboxXml,
    /// iTunes / Apple Music `Library.xml`.
    ItunesXml,
    /// Serato folder (`_Serato_` or the drive containing it).
    SeratoFolder,
    /// M3U / M3U8 playlist.
    M3u,
}

impl ImportKind {
    /// Menu label.
    pub fn label(self) -> &'static str {
        match self {
            ImportKind::RekordboxXml => "Rekordbox XML",
            ImportKind::ItunesXml => "iTunes / Apple Music XML",
            ImportKind::SeratoFolder => "Serato folder",
            ImportKind::M3u => "M3U playlist",
        }
    }
}

/// A track described by an import source.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ImportedTrack {
    /// File location.
    pub path: PathBuf,
    /// Title (used when the file has no title tag).
    pub title: String,
    /// Artist (used when the file has no artist tag).
    pub artist: String,
    /// Album.
    pub album: String,
    /// Genre.
    pub genre: String,
    /// Comment.
    pub comment: String,
    /// Year.
    pub year: Option<i32>,
    /// Duration in seconds (used when the file cannot be read).
    pub duration_secs: Option<f64>,
    /// Tempo.
    pub bpm: Option<f32>,
    /// Raw key string (`Am`, `8A`...).
    pub key: Option<String>,
    /// Rating 0-5.
    pub rating: Option<u8>,
    /// First beat of the beat grid in seconds.
    pub first_beat: Option<f64>,
    /// Which beat of its bar the grid's first beat is (1-based) and the beats per bar, when the
    /// other application's grid says so.
    pub first_beat_in_bar: Option<(u32, u32)>,
    /// Cue points.
    pub cues: Option<StoredCues>,
}

impl ImportedTrack {
    /// A track known only by its path.
    pub fn from_path(path: PathBuf) -> Self {
        Self { path, ..Default::default() }
    }
}

/// A playlist described by an import source (entries in order).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ImportedPlaylist {
    /// Name (folders are flattened as `Folder / Playlist`).
    pub name: String,
    /// Track locations.
    pub paths: Vec<PathBuf>,
}

/// Parsed content of an import source.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ImportData {
    /// Tracks with metadata. Playlist entries not listed here are imported as bare paths.
    pub tracks: Vec<ImportedTrack>,
    /// Playlists.
    pub playlists: Vec<ImportedPlaylist>,
    /// Entries that could not be turned into a file path (streams, missing location).
    pub unresolved: usize,
}

/// Outcome of an import.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportReport {
    /// Tracks newly added to the library.
    pub tracks_added: usize,
    /// Tracks that were already in the library.
    pub tracks_present: usize,
    /// Entries skipped because the file does not exist (or has no usable path).
    pub missing_files: usize,
    /// Playlists newly created (existing playlists with the same name are extended).
    pub playlists_created: usize,
    /// Tracks that received imported cue points.
    pub cues_imported: usize,
    /// First few missing paths, for diagnostics.
    pub missing_examples: Vec<String>,
}

impl ImportReport {
    /// Add another report's counters to this one.
    pub fn merge(&mut self, o: &ImportReport) {
        self.tracks_added += o.tracks_added;
        self.tracks_present += o.tracks_present;
        self.missing_files += o.missing_files;
        self.playlists_created += o.playlists_created;
        self.cues_imported += o.cues_imported;
        let room = MAX_MISSING_EXAMPLES.saturating_sub(self.missing_examples.len());
        self.missing_examples.extend(o.missing_examples.iter().take(room).cloned());
    }

    /// One-line summary for the status bar.
    pub fn summary(&self) -> String {
        format!(
            "Import: {} tracks added, {} already present, {} missing files, {} playlists created",
            self.tracks_added, self.tracks_present, self.missing_files, self.playlists_created
        )
    }
}

const MAX_MISSING_EXAMPLES: usize = 20;

/// Read `path` and import it as `kind`.
pub fn run_import(lib: &Mutex<Library>, kind: ImportKind, path: &Path) -> Result<ImportReport> {
    let data = match kind {
        ImportKind::RekordboxXml => rekordbox::parse(&read_text(path)?)?,
        ImportKind::ItunesXml => itunes::parse(&read_text(path)?)?,
        ImportKind::SeratoFolder => serato::scan(path)?,
        ImportKind::M3u => m3u::read(path)?,
    };
    apply(lib, data)
}

fn read_text(path: &Path) -> Result<String> {
    let bytes = std::fs::read(path)?;
    Ok(String::from_utf8_lossy(&bytes).trim_start_matches('\u{feff}').to_string())
}

/// Store parsed data in the library.
pub fn apply(lib: &Mutex<Library>, data: ImportData) -> Result<ImportReport> {
    let mut report = ImportReport { missing_files: data.unresolved, ..Default::default() };

    // Unique tracks, metadata-rich entries first, then bare playlist entries.
    let mut order: Vec<ImportedTrack> = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();
    for t in data.tracks {
        if seen.insert(t.path.clone()) {
            order.push(t);
        }
    }
    for pl in &data.playlists {
        for p in &pl.paths {
            if seen.insert(p.clone()) {
                order.push(ImportedTrack::from_path(p.clone()));
            }
        }
    }

    let mut ids: HashMap<PathBuf, i64> = HashMap::new();
    for t in order {
        let Some(meta) = std::fs::metadata(&t.path).ok().filter(|m| m.is_file()) else {
            report.missing_files += 1;
            if report.missing_examples.len() < MAX_MISSING_EXAMPLES {
                report.missing_examples.push(t.path.to_string_lossy().to_string());
            }
            continue;
        };
        // Tag reading is slow; do it before taking the lock.
        let mut tags = read_tags(&t.path);
        let stem = t.path.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
        if (tags.title == stem || tags.title.is_empty()) && !t.title.is_empty() {
            tags.title = t.title.clone();
        }
        fill(&mut tags.artist, &t.artist);
        fill(&mut tags.album, &t.album);
        fill(&mut tags.genre, &t.genre);
        fill(&mut tags.comment, &t.comment);
        tags.year = tags.year.or(t.year);
        if tags.duration_secs <= 0.0 {
            tags.duration_secs = t.duration_secs.unwrap_or(0.0);
        }
        let mtime = meta
            .modified()
            .ok()
            .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);

        let mut guard = lib.lock();
        let existed = guard.track_by_path(&t.path)?.is_some();
        let (id, _) = guard.upsert_track(&t.path, &tags, meta.len(), mtime)?;
        if existed {
            report.tracks_present += 1;
        } else {
            report.tracks_added += 1;
        }
        let key = t.key.as_deref().and_then(parse_key_tag);
        guard.apply_import_meta(id, t.bpm, key, t.first_beat, !existed)?;
        let bars = t.first_beat_in_bar.and_then(|(n, per)| djcraft_analysis::BarInfo::imported(n, per));
        if let (Some(bars), Some(_)) = (bars, t.first_beat) {
            guard.apply_import_bars(id, bars, !existed)?;
        }
        if let Some(r) = t.rating.filter(|r| *r > 0) {
            if guard.track(id)?.is_some_and(|row| row.rating == 0) {
                guard.set_rating(id, r)?;
            }
        }
        if let Some(cues) = t.cues {
            if guard.cues(id)? == StoredCues::default() {
                guard.set_cues(id, &cues)?;
                report.cues_imported += 1;
            }
        }
        drop(guard);
        ids.insert(t.path, id);
    }

    let mut guard = lib.lock();
    let mut existing: HashMap<String, i64> = guard.playlists()?.into_iter().map(|p| (p.name, p.id)).collect();
    for pl in data.playlists {
        let pid = match existing.get(&pl.name) {
            Some(id) => *id,
            None => {
                let id = guard.create_playlist(&pl.name)?;
                existing.insert(pl.name.clone(), id);
                report.playlists_created += 1;
                id
            }
        };
        for p in &pl.paths {
            if let Some(tid) = ids.get(p) {
                guard.add_to_playlist(pid, *tid)?;
            }
        }
    }
    Ok(report)
}

fn fill(dst: &mut String, src: &str) {
    if dst.trim().is_empty() && !src.trim().is_empty() {
        *dst = src.trim().to_string();
    }
}

impl Library {
    /// Store BPM / key / beat grid coming from another application and protect them from
    /// being replaced by the automatic analysis (see `set_analysis`).
    ///
    /// With `overwrite` (freshly added tracks) imported values replace whatever is stored;
    /// otherwise they only fill gaps, so a re-import never clobbers earlier work.
    pub fn apply_import_meta(
        &mut self,
        id: i64,
        bpm: Option<f32>,
        key: Option<djcraft_analysis::Key>,
        first_beat: Option<f64>,
        overwrite: bool,
    ) -> crate::db::Result<()> {
        let cur: Option<(Option<f64>, Option<i64>, bool, bool)> = self
            .conn
            .query_row(
                "SELECT t.bpm, t.key_root, t.analyzed, COALESCE(l.grid, 0) = 1
                 FROM tracks t LEFT JOIN import_locks l ON l.track_id = t.id WHERE t.id = ?1",
                params![id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)? != 0, r.get::<_, i64>(3)? != 0)),
            )
            .optional()?;
        let Some((cur_bpm, cur_key, analyzed, grid_locked)) = cur else {
            return Ok(());
        };
        let (mut lock_bpm, mut lock_key, mut lock_grid) = (false, false, false);
        if let Some(b) = bpm.filter(|b| *b > 0.0) {
            if overwrite || cur_bpm.is_none() {
                self.conn.execute("UPDATE tracks SET bpm=?2 WHERE id=?1", params![id, b])?;
                lock_bpm = true;
            }
        }
        if let Some(k) = key {
            if overwrite || cur_key.is_none() {
                let c = k.camelot();
                let n: i64 = c.get(..c.len().saturating_sub(1)).and_then(|x| x.parse().ok()).unwrap_or(0);
                self.conn.execute(
                    "UPDATE tracks SET key_root=?2, key_minor=?3, key_camelot_num=?4 WHERE id=?1",
                    params![id, k.root as i64, k.minor as i64, n],
                )?;
                lock_key = true;
            }
        }
        if let Some(g) = first_beat.filter(|g| *g >= 0.0) {
            if overwrite || (!analyzed && !grid_locked) {
                self.conn.execute("UPDATE tracks SET first_beat=?2 WHERE id=?1", params![id, g])?;
                lock_grid = true;
            }
        }
        // An imported BPM or grid is one constant tempo: it replaces a variable grid.
        if lock_bpm || lock_grid {
            self.store_tempo_map(id, None)?;
        }
        if lock_bpm || lock_key || lock_grid {
            self.conn.execute(
                "INSERT INTO import_locks (track_id, bpm, key, grid) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(track_id) DO UPDATE SET bpm = MAX(bpm, excluded.bpm),
                 key = MAX(key, excluded.key), grid = MAX(grid, excluded.grid)",
                params![id, lock_bpm as i64, lock_key as i64, lock_grid as i64],
            )?;
        }
        Ok(())
    }
}

// ----------------------------------------------------------------------
// Shared helpers
// ----------------------------------------------------------------------

/// Convert a `file://` URL (Rekordbox, iTunes, M3U) into a path.
///
/// Handles `file://localhost/...`, `file:///...`, percent-encoding, Windows drive paths
/// (`file://localhost/C:/Music/a.mp3` becomes `C:/Music/a.mp3`) and UNC hosts.
/// Returns `None` for other schemes.
pub fn file_url_to_path(url: &str) -> Option<PathBuf> {
    let url = url.trim();
    let head = url.get(..5)?;
    if !head.eq_ignore_ascii_case("file:") {
        return None;
    }
    let rest = &url[5..];
    let (host, path) = match rest.strip_prefix("//") {
        Some(r) => match r.find('/') {
            Some(i) => (&r[..i], &r[i..]),
            None => (r, ""),
        },
        None => ("", rest),
    };
    let mut decoded = percent_decode(path);
    let b = decoded.as_bytes();
    if b.len() >= 3 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b':' {
        decoded.remove(0);
    }
    if !host.is_empty() && !host.eq_ignore_ascii_case("localhost") {
        decoded = format!("//{}{}", percent_decode(host), decoded);
    }
    if decoded.is_empty() {
        return None;
    }
    Some(PathBuf::from(decoded))
}

/// Decode `%XX` escapes (invalid escapes are kept literally).
pub fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hex = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok());
            if let Some(v) = hex {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

/// Write rows as an extended M3U8 playlist (UTF-8, absolute paths).
pub fn write_m3u8(name: &str, rows: &[crate::model::TrackRow], dest: &Path) -> Result<()> {
    let clean = |s: &str| s.replace(['\r', '\n'], " ");
    let mut out = String::from("#EXTM3U\n");
    out.push_str(&format!("#PLAYLIST:{}\n", clean(name)));
    for r in rows {
        out.push_str(&format!(
            "#EXTINF:{},{}\n{}\n",
            r.duration_secs.round() as i64,
            clean(&r.display()),
            r.path
        ));
    }
    std::fs::write(dest, out)?;
    Ok(())
}

/// Export a playlist to an M3U8 file. Returns the number of tracks written.
pub fn export_playlist_m3u8(lib: &Library, playlist: i64, dest: &Path) -> Result<usize> {
    let name = lib.playlists()?.into_iter().find(|p| p.id == playlist).map(|p| p.name).unwrap_or_default();
    let q = crate::model::TrackQuery {
        playlist: Some(playlist),
        sort: crate::model::SortBy::Added,
        descending: false,
        limit: 1_000_000,
        ..Default::default()
    };
    let rows = lib.query(&q)?;
    write_m3u8(&name, &rows, dest)?;
    Ok(rows.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_urls() {
        let p = |s| file_url_to_path(s).map(|p| p.to_string_lossy().to_string());
        assert_eq!(
            p("file://localhost/Users/me/My%20Music/a%26b.mp3").as_deref(),
            Some("/Users/me/My Music/a&b.mp3")
        );
        assert_eq!(p("file:///home/me/%C3%A9.mp3").as_deref(), Some("/home/me/\u{e9}.mp3"));
        assert_eq!(p("file://localhost/C:/Users/Me/Music/a.mp3").as_deref(), Some("C:/Users/Me/Music/a.mp3"));
        assert_eq!(p("file:///D:/x%20y.mp3").as_deref(), Some("D:/x y.mp3"));
        assert_eq!(p("file://server/share/a.mp3").as_deref(), Some("//server/share/a.mp3"));
        assert_eq!(p("FILE://localhost/a.mp3").as_deref(), Some("/a.mp3"));
        assert_eq!(p("file:/tmp/a.mp3").as_deref(), Some("/tmp/a.mp3"));
        assert_eq!(p("http://x/a.mp3"), None);
        assert_eq!(p(""), None);
        assert_eq!(p("file://localhost"), None);
        // Bad escapes are kept.
        assert_eq!(p("file:///a%zz%2").as_deref(), Some("/a%zz%2"));
    }

    fn silent_wav(path: &Path) {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 8000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut w = hound::WavWriter::create(path, spec).unwrap();
        for _ in 0..8000 {
            w.write_sample(0i16).unwrap();
        }
        w.finalize().unwrap();
    }

    #[test]
    fn apply_counts_and_protects_imported_values() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.wav");
        let b = dir.path().join("b.wav");
        silent_wav(&a);
        silent_wav(&b);
        let gone = dir.path().join("gone.wav");
        let data = ImportData {
            tracks: vec![
                ImportedTrack {
                    path: a.clone(),
                    title: "Imported Title".into(),
                    artist: "Imp Artist".into(),
                    bpm: Some(126.0),
                    key: Some("Am".into()),
                    first_beat: Some(0.25),
                    first_beat_in_bar: Some((3, 4)),
                    rating: Some(4),
                    cues: Some(StoredCues {
                        cue_secs: Some(1.0),
                        hot_cues: vec![Some(2.0)],
                        saved_loop: None,
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                ImportedTrack::from_path(gone.clone()),
            ],
            playlists: vec![
                ImportedPlaylist { name: "Set".into(), paths: vec![a.clone(), b.clone(), gone.clone()] },
                ImportedPlaylist { name: "Empty".into(), paths: vec![] },
            ],
            unresolved: 1,
        };
        let lib = Mutex::new(Library::open_in_memory().unwrap());
        let r = apply(&lib, data.clone()).unwrap();
        assert_eq!(
            (r.tracks_added, r.tracks_present, r.missing_files, r.playlists_created, r.cues_imported),
            (2, 0, 2, 2, 1)
        );
        assert_eq!(r.missing_examples.len(), 1);

        let (id, pls) = {
            let l = lib.lock();
            let row = l.track_by_path(&a).unwrap().unwrap();
            assert_eq!(row.title, "Imported Title");
            assert_eq!(row.artist, "Imp Artist");
            assert_eq!(row.bpm, Some(126.0));
            assert_eq!(row.camelot(), "8A");
            assert_eq!(row.rating, 4);
            assert_eq!(row.first_beat_secs, 0.25);
            let bars = l.bar_info(row.id).unwrap().unwrap();
            assert_eq!((bars.offset, bars.beats_per_bar), (2, 4), "the first marker is beat 3 of its bar");
            assert_eq!(bars.source, djcraft_analysis::BarSource::Imported);
            assert_eq!(l.cues(row.id).unwrap().hot_cues, vec![Some(2.0)]);
            (row.id, l.playlists().unwrap())
        };
        assert_eq!(pls.iter().map(|p| p.track_count).collect::<Vec<_>>(), [2, 0]);

        // Later analysis must not replace imported BPM / key / grid.
        let analysis = djcraft_analysis::TrackAnalysis {
            tempo_map: None,
            bars: None,
            mix_points: None,
            duration_secs: 1.0,
            bpm: Some(99.0),
            key: Some(djcraft_analysis::Key::new(0, false)),
            first_beat_secs: 0.9,
            sample_rate: 8000,
            bpm_confidence: 1.0,
            gain_db: 0.0,
            loudness_lufs: None,
            loudness_range_lu: None,
            true_peak_dbtp: None,
            waveform: djcraft_analysis::WaveformSummary::default(),
        };
        lib.lock().set_analysis(id, &analysis).unwrap();
        let row = lib.lock().track(id).unwrap().unwrap();
        assert_eq!(row.bpm, Some(126.0));
        assert_eq!(row.camelot(), "8A");
        assert_eq!(row.first_beat_secs, 0.25);
        assert!(row.analyzed);
        // An untouched track still takes analysis values.
        let other = lib.lock().track_by_path(&b).unwrap().unwrap().id;
        lib.lock().set_analysis(other, &analysis).unwrap();
        let row = lib.lock().track(other).unwrap().unwrap();
        assert_eq!(row.bpm, Some(99.0));
        assert_eq!(row.camelot(), "8B");

        // Re-import is idempotent and does not duplicate playlists.
        let r2 = apply(&lib, data).unwrap();
        assert_eq!((r2.tracks_added, r2.tracks_present, r2.playlists_created), (0, 2, 0));
        assert_eq!(lib.lock().playlists().unwrap()[0].track_count, 2);
        assert_eq!(lib.lock().track(id).unwrap().unwrap().bpm, Some(126.0));
    }

    #[test]
    fn existing_values_are_not_clobbered_by_reimport() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.wav");
        silent_wav(&a);
        let lib = Mutex::new(Library::open_in_memory().unwrap());
        apply(&lib, ImportData { tracks: vec![ImportedTrack::from_path(a.clone())], ..Default::default() })
            .unwrap();
        let id = lib.lock().track_by_path(&a).unwrap().unwrap().id;
        lib.lock().set_bpm(id, Some(100.0)).unwrap();
        let t =
            ImportedTrack { path: a.clone(), bpm: Some(130.0), key: Some("C".into()), ..Default::default() };
        apply(&lib, ImportData { tracks: vec![t], ..Default::default() }).unwrap();
        let row = lib.lock().track(id).unwrap().unwrap();
        assert_eq!(row.bpm, Some(100.0)); // kept
        assert_eq!(row.camelot(), "8B"); // filled (was empty)
    }

    #[test]
    fn export_roundtrip_through_m3u() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.wav");
        silent_wav(&a);
        let lib = Mutex::new(Library::open_in_memory().unwrap());
        let data = ImportData {
            tracks: vec![ImportedTrack {
                path: a.clone(),
                title: "Song, with comma".into(),
                artist: "Me".into(),
                ..Default::default()
            }],
            playlists: vec![ImportedPlaylist { name: "P".into(), paths: vec![a.clone()] }],
            unresolved: 0,
        };
        apply(&lib, data).unwrap();
        let dest = dir.path().join("out.m3u8");
        let pid = lib.lock().playlists().unwrap()[0].id;
        assert_eq!(export_playlist_m3u8(&lib.lock(), pid, &dest).unwrap(), 1);
        let text = std::fs::read_to_string(&dest).unwrap();
        assert!(text.starts_with("#EXTM3U\n#PLAYLIST:P\n#EXTINF:1,"));
        let back = m3u::read(&dest).unwrap();
        assert_eq!(back.playlists[0].name, "P");
        assert_eq!(back.playlists[0].paths, vec![a]);
    }
}
