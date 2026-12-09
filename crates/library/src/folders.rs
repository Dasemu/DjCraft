//! Library folders: the folders a library is built from and what the database knows about the
//! files in them.
//!
//! - **Missing tracks.** A track whose file is gone while its folder is reachable is *marked*
//!   missing (`tracks.missing`), never deleted: its cues, rating, playlists, history and beat grid
//!   stay. It is unmarked as soon as a scan finds the file again. Deleting missing tracks is an
//!   explicit request ([`Library::remove_missing_tracks`]).
//! - **Moved files.** The scanner matches a new file to one missing track
//!   ([`same_recording`]) and moves the row to the new path ([`Library`]'s relink), so the track
//!   keeps its id and everything attached to it.
//! - **Folder tree.** Subfolders of a library folder come from the paths in the database
//!   ([`Library::folder_tree`]), not from the disk.
//!
//! "Under a folder" is a range of the path text (`folder/` up to the next character), which the
//! unique index on `tracks.path` answers without reading the whole table.

use crate::db::{Library, Result};
use crate::tags::FileTags;
use crate::video::TrackVideo;
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::{BTreeMap, HashSet};
use std::path::{is_separator, Path, MAIN_SEPARATOR};

/// Bring an older database up to date: the `missing` column and the indexes this module uses.
/// Safe to run on every open.
pub(crate) fn migrate(conn: &Connection) -> rusqlite::Result<()> {
    if !column_exists(conn, "tracks", "missing")? {
        conn.execute_batch("ALTER TABLE tracks ADD COLUMN missing INTEGER NOT NULL DEFAULT 0;")?;
    }
    conn.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_tracks_missing_size ON tracks(file_size) WHERE missing = 1;
         CREATE INDEX IF NOT EXISTS idx_tracks_artist_title
             ON tracks(artist COLLATE NOCASE, title COLLATE NOCASE);",
    )?;
    // Windows: paths written with `/` take the stored spelling (`path_text`); a path whose other
    // spelling is already stored keeps its row as it was.
    if cfg!(windows) {
        conn.execute_batch(
            "UPDATE OR IGNORE tracks SET path = replace(path, '/', '\\') WHERE instr(path, '/') > 0;
             UPDATE OR IGNORE roots SET path = replace(path, '/', '\\') WHERE instr(path, '/') > 0;",
        )?;
    }
    Ok(())
}

fn column_exists(conn: &Connection, table: &str, column: &str) -> rusqlite::Result<bool> {
    let mut st = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let names = st.query_map([], |r| r.get::<_, String>(1))?;
    for n in names {
        if n? == column {
            return Ok(true);
        }
    }
    Ok(false)
}

/// A path as the library stores it. Windows takes both `/` and `\` as separators, so there `/` is
/// stored as `\`: one file has one spelling, and folder ranges and lookups match whichever
/// separator a path was written with.
pub fn path_text(path: &Path) -> String {
    let text = path.to_string_lossy();
    if cfg!(windows) {
        text.replace('/', "\\")
    } else {
        text.into_owned()
    }
}

/// The text range `[lo, hi)` that holds every path under `folder`.
pub(crate) fn under(folder: &str) -> (String, String) {
    let mut lo = path_text(Path::new(folder));
    if !lo.ends_with(is_separator) {
        lo.push(MAIN_SEPARATOR);
    }
    let mut hi = lo.clone();
    let last = hi.pop().unwrap_or(MAIN_SEPARATOR);
    hi.push(char::from_u32(last as u32 + 1).unwrap_or(last));
    (lo, hi)
}

/// Whether `path` lies under `folder` (as paths, not text).
pub fn is_under(path: &Path, folder: &Path) -> bool {
    path != folder && path.starts_with(folder)
}

/// A library folder and what the database holds under it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderStats {
    /// The folder as it was added.
    pub path: String,
    /// Tracks under it.
    pub tracks: u64,
    /// Of those, tracks whose file is missing.
    pub missing: u64,
}

/// A subfolder of a library folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderNode {
    /// Full path, usable as a folder filter.
    pub path: String,
    /// Last path component.
    pub name: String,
    /// 1 for a folder directly in the library folder, 2 below that, …
    pub depth: usize,
    /// Tracks in it and its subfolders.
    pub tracks: u64,
}

/// What the scanner knows about a file already in the database.
#[derive(Debug, Clone)]
pub(crate) struct Known {
    pub id: i64,
    pub path: String,
    pub size: u64,
    pub mtime: i64,
    pub missing: bool,
    /// The video probe has a row for it.
    pub video_probed: bool,
}

/// A missing track the scanner may relink to a new file.
#[derive(Debug, Clone)]
pub(crate) struct MissingTrack {
    pub id: i64,
    pub path: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration: f64,
}

/// One database change of a scan; a batch of them is written in one transaction.
#[derive(Debug, Clone)]
pub(crate) enum Change {
    /// A new file.
    Insert { path: String, tags: FileTags, size: u64, mtime: i64, video: Option<TrackVideo> },
    /// A known file whose size or modification time changed: tags again, analysis again.
    Update { path: String, tags: FileTags, size: u64, mtime: i64, video: Option<TrackVideo> },
    /// A missing track's file is back.
    Present { id: i64 },
    /// A track's file is gone.
    Missing { id: i64 },
    /// A missing track's file moved to `path`.
    Relink { id: i64, path: String, size: u64, mtime: i64 },
    /// The video probe of an unchanged file that had none.
    Video { id: i64, video: TrackVideo },
}

/// How far apart two durations of the same recording may be (seconds): container headers and the
/// decoded length disagree a little for some formats.
pub const RELINK_DURATION_TOLERANCE: f64 = 1.0;

/// The relink rule: a new file is the same recording as a missing track when the file size is
/// equal (checked by the caller), the extension is the same, title, artist and album are equal
/// and the durations agree within [`RELINK_DURATION_TOLERANCE`] (when both are known). The
/// scanner relinks only when exactly one missing track matches the file and that track matches
/// no other new file.
pub(crate) fn same_recording(m: &MissingTrack, path: &str, tags: &FileTags) -> bool {
    let ext = |p: &str| Path::new(p).extension().map(|e| e.to_string_lossy().to_lowercase());
    let durations_agree = m.duration <= 0.0
        || tags.duration_secs <= 0.0
        || (m.duration - tags.duration_secs).abs() <= RELINK_DURATION_TOLERANCE;
    ext(&m.path) == ext(path)
        && m.title.trim() == tags.title.trim()
        && m.artist.trim() == tags.artist.trim()
        && m.album.trim() == tags.album.trim()
        && durations_agree
}

impl Library {
    /// Library folders with their track and missing counts.
    pub fn folder_stats(&self) -> Result<Vec<FolderStats>> {
        let mut out = Vec::new();
        for path in self.roots()? {
            let (lo, hi) = under(&path);
            let (tracks, missing) = self.conn.query_row(
                "SELECT COUNT(*), COALESCE(SUM(missing), 0) FROM tracks WHERE path >= ?1 AND path < ?2",
                params![lo, hi],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
            )?;
            out.push(FolderStats { path, tracks: tracks.max(0) as u64, missing: missing.max(0) as u64 });
        }
        Ok(out)
    }

    /// Subfolders of `root` that hold tracks, depth first and sorted by name, at most `max` of them
    /// (the flag says whether some were left out).
    pub fn folder_tree(&self, root: &str, max: usize) -> Result<(Vec<FolderNode>, bool)> {
        let (lo, hi) = under(root);
        // One count per folder that holds tracks directly.
        let mut dirs: BTreeMap<String, u64> = BTreeMap::new();
        {
            let mut st = self.conn.prepare("SELECT path FROM tracks WHERE path >= ?1 AND path < ?2")?;
            let rows = st.query_map(params![lo, hi], |r| r.get::<_, String>(0))?;
            for row in rows {
                let path = row?;
                let Some(rel) = path.get(lo.len()..) else { continue };
                let dir = rel.rfind(is_separator).map_or("", |i| &rel[..i]);
                if !dir.is_empty() {
                    *dirs.entry(dir.to_string()).or_default() += 1;
                }
            }
        }
        // Key: the components, compared without case so "abc" and "ABC" sort together.
        let mut tree: BTreeMap<Vec<(String, String)>, u64> = BTreeMap::new();
        for (dir, n) in dirs {
            let mut key = Vec::new();
            for p in dir.split(is_separator).filter(|p| !p.is_empty()) {
                key.push((p.to_lowercase(), p.to_string()));
                *tree.entry(key.clone()).or_default() += n;
            }
        }
        let truncated = tree.len() > max;
        let sep = MAIN_SEPARATOR.to_string();
        let nodes = tree
            .into_iter()
            .take(max)
            .map(|(key, tracks)| {
                let names: Vec<&str> = key.iter().map(|(_, n)| n.as_str()).collect();
                FolderNode {
                    path: format!("{lo}{}", names.join(&sep)),
                    name: names.last().map(|s| s.to_string()).unwrap_or_default(),
                    depth: names.len(),
                    tracks,
                }
            })
            .collect();
        Ok((nodes, truncated))
    }

    /// Tracks marked missing, all or under `folder`.
    pub fn missing_count(&self, folder: Option<&str>) -> Result<u64> {
        let n: i64 = match folder {
            None => self.conn.query_row("SELECT COUNT(*) FROM tracks WHERE missing = 1", [], |r| r.get(0))?,
            Some(f) => {
                let (lo, hi) = under(f);
                self.conn.query_row(
                    "SELECT COUNT(*) FROM tracks WHERE missing = 1 AND path >= ?1 AND path < ?2",
                    params![lo, hi],
                    |r| r.get(0),
                )?
            }
        };
        Ok(n.max(0) as u64)
    }

    /// Delete the tracks marked missing (all, or under `folder`), with their cues, playlist
    /// entries and history. Only on an explicit request: a scan never deletes. Returns how many.
    pub fn remove_missing_tracks(&mut self, folder: Option<&str>) -> Result<usize> {
        let n = match folder {
            None => self.conn.execute("DELETE FROM tracks WHERE missing = 1", [])?,
            Some(f) => {
                let (lo, hi) = under(f);
                self.conn.execute(
                    "DELETE FROM tracks WHERE missing = 1 AND path >= ?1 AND path < ?2",
                    params![lo, hi],
                )?
            }
        };
        Ok(n)
    }

    /// Remove a library folder and, when `remove_tracks`, delete its tracks too (except those
    /// that are also under another library folder). Returns the number of tracks deleted.
    pub fn remove_root_with_tracks(&mut self, root: &str, remove_tracks: bool) -> Result<usize> {
        self.remove_root(Path::new(root))?;
        if !remove_tracks {
            return Ok(0);
        }
        let others: Vec<String> = self.roots()?;
        let (lo, hi) = under(root);
        let ids: Vec<i64> = {
            let mut st = self.conn.prepare("SELECT id, path FROM tracks WHERE path >= ?1 AND path < ?2")?;
            let rows =
                st.query_map(params![lo, hi], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
            let mut ids = Vec::new();
            for row in rows {
                let (id, path) = row?;
                if !others.iter().any(|o| is_under(Path::new(&path), Path::new(o))) {
                    ids.push(id);
                }
            }
            ids
        };
        let tx = self.conn.transaction()?;
        for id in &ids {
            tx.execute("DELETE FROM tracks WHERE id = ?1", params![id])?;
        }
        tx.commit()?;
        Ok(ids.len())
    }

    /// Mark or unmark a track's file as missing.
    pub fn set_missing(&mut self, id: i64, missing: bool) -> Result<()> {
        self.conn.execute("UPDATE tracks SET missing = ?2 WHERE id = ?1", params![id, missing])?;
        Ok(())
    }

    /// The size and modification time the database has for a track's file.
    pub fn file_stamp(&self, id: i64) -> Result<Option<(u64, i64)>> {
        Ok(self
            .conn
            .query_row("SELECT file_size, mtime FROM tracks WHERE id = ?1", params![id], |r| {
                Ok((r.get::<_, i64>(0)?.max(0) as u64, r.get::<_, i64>(1)?))
            })
            .optional()?)
    }

    /// Present tracks that still need analysis, newest first: `(id, path, size, mtime)`.
    pub(crate) fn pending_analysis(&self) -> Result<Vec<(i64, String, u64, i64)>> {
        let mut st = self.conn.prepare(
            "SELECT id, path, file_size, mtime FROM tracks WHERE analyzed = 0 AND missing = 0 ORDER BY added DESC",
        )?;
        let rows =
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)?.max(0) as u64, r.get(3)?)))?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Up to `limit` known files under `folder` whose path sorts after `after` (paging).
    pub(crate) fn known_page(&self, folder: &str, after: &str, limit: usize) -> Result<Vec<Known>> {
        let (lo, hi) = under(folder);
        let mut st = self.conn.prepare_cached(
            "SELECT t.id, t.path, t.file_size, t.mtime, t.missing, v.track_id IS NOT NULL
             FROM tracks t LEFT JOIN track_video v ON v.track_id = t.id
             WHERE t.path >= ?1 AND t.path < ?2 AND t.path > ?3 ORDER BY t.path LIMIT ?4",
        )?;
        let rows = st.query_map(params![lo, hi, after, limit.min(i64::MAX as usize) as i64], |r| {
            Ok(Known {
                id: r.get(0)?,
                path: r.get(1)?,
                size: r.get::<_, i64>(2)?.max(0) as u64,
                mtime: r.get(3)?,
                missing: r.get::<_, i64>(4)? != 0,
                video_probed: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Sizes of the files of every missing track.
    pub(crate) fn missing_sizes(&self) -> Result<HashSet<u64>> {
        let mut st = self.conn.prepare("SELECT DISTINCT file_size FROM tracks WHERE missing = 1")?;
        let rows = st.query_map([], |r| r.get::<_, i64>(0))?;
        let mut out = HashSet::new();
        for r in rows {
            out.insert(r?.max(0) as u64);
        }
        Ok(out)
    }

    /// Missing tracks whose file had `size` bytes.
    pub(crate) fn missing_with_size(&self, size: u64) -> Result<Vec<MissingTrack>> {
        let mut st = self.conn.prepare_cached(
            "SELECT id, path, title, artist, album, duration FROM tracks WHERE missing = 1 AND file_size = ?1",
        )?;
        let rows = st.query_map(params![size.min(i64::MAX as u64) as i64], |r| {
            Ok(MissingTrack {
                id: r.get(0)?,
                path: r.get(1)?,
                title: r.get(2)?,
                artist: r.get(3)?,
                album: r.get(4)?,
                duration: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Write a batch of scan changes in one transaction.
    pub(crate) fn apply_changes(&mut self, changes: &[Change]) -> Result<()> {
        if changes.is_empty() {
            return Ok(());
        }
        self.conn.execute_batch("BEGIN IMMEDIATE")?;
        let res = self.apply_changes_inner(changes);
        match res {
            Ok(()) => {
                self.conn.execute_batch("COMMIT")?;
                Ok(())
            }
            Err(e) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                Err(e)
            }
        }
    }

    fn apply_changes_inner(&mut self, changes: &[Change]) -> Result<()> {
        for c in changes {
            match c {
                Change::Insert { path, tags, size, mtime, video }
                | Change::Update { path, tags, size, mtime, video } => {
                    let (id, _) = self.upsert_track(Path::new(path), tags, *size, *mtime)?;
                    self.conn.execute(
                        "UPDATE tracks SET missing = 0 WHERE id = ?1 AND missing = 1",
                        params![id],
                    )?;
                    if let Some(v) = video {
                        self.set_track_video(id, v)?;
                    }
                }
                Change::Present { id } => {
                    self.conn.execute("UPDATE tracks SET missing = 0 WHERE id = ?1", params![id])?;
                }
                Change::Missing { id } => {
                    self.conn.execute("UPDATE tracks SET missing = 1 WHERE id = ?1", params![id])?;
                }
                Change::Relink { id, path, size, mtime } => {
                    self.conn.execute(
                        "UPDATE tracks SET path = ?2, file_size = ?3, mtime = ?4, missing = 0
                         WHERE id = ?1 AND NOT EXISTS (SELECT 1 FROM tracks o WHERE o.path = ?2)",
                        params![id, path, (*size).min(i64::MAX as u64) as i64, mtime],
                    )?;
                }
                Change::Video { id, video } => self.set_track_video(*id, video)?,
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_range_holds_its_files_and_not_its_siblings() {
        let (lo, hi) = under(&format!("{MAIN_SEPARATOR}music"));
        let inside = format!("{MAIN_SEPARATOR}music{MAIN_SEPARATOR}a{MAIN_SEPARATOR}b.mp3");
        let sibling = format!("{MAIN_SEPARATOR}music2{MAIN_SEPARATOR}b.mp3");
        let prefix_name = format!("{MAIN_SEPARATOR}music-old{MAIN_SEPARATOR}b.mp3");
        assert!(inside >= lo && inside < hi);
        assert!(!(sibling >= lo && sibling < hi));
        assert!(!(prefix_name >= lo && prefix_name < hi));
        // A folder given with its separator is the same range.
        assert_eq!(under(&lo), (lo.clone(), hi));
    }
}
