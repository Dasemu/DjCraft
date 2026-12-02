//! SQLite-backed library storage.

use crate::model::{Playlist, SortBy, StoredCues, TrackQuery, TrackRow};
use crate::tags::{parse_key_tag, FileTags};
use djcraft_analysis::{Key, TrackAnalysis, WaveformSummary};
use rusqlite::{params, Connection, OptionalExtension, Row};
use std::path::Path;

/// Library errors.
#[derive(Debug, thiserror::Error)]
pub enum LibraryError {
    /// SQLite error.
    #[error("database error: {0}")]
    Sql(#[from] rusqlite::Error),
    /// JSON error.
    #[error("serialisation error: {0}")]
    Json(#[from] serde_json::Error),
}

/// Result alias.
pub type Result<T> = std::result::Result<T, LibraryError>;

const SCHEMA: &str = r#"
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS tracks (
    id INTEGER PRIMARY KEY,
    path TEXT NOT NULL UNIQUE,
    title TEXT NOT NULL DEFAULT '',
    artist TEXT NOT NULL DEFAULT '',
    album TEXT NOT NULL DEFAULT '',
    genre TEXT NOT NULL DEFAULT '',
    year INTEGER,
    duration REAL NOT NULL DEFAULT 0,
    bpm REAL,
    key_root INTEGER,
    key_minor INTEGER,
    key_camelot_num INTEGER,
    gain_db REAL NOT NULL DEFAULT 0,
    first_beat REAL NOT NULL DEFAULT 0,
    rating INTEGER NOT NULL DEFAULT 0,
    play_count INTEGER NOT NULL DEFAULT 0,
    last_played INTEGER,
    added INTEGER NOT NULL,
    analyzed INTEGER NOT NULL DEFAULT 0,
    file_size INTEGER NOT NULL DEFAULT 0,
    mtime INTEGER NOT NULL DEFAULT 0,
    bitrate INTEGER,
    comment TEXT NOT NULL DEFAULT '',
    color INTEGER NOT NULL DEFAULT 0,
    waveform BLOB
);
CREATE INDEX IF NOT EXISTS idx_tracks_artist ON tracks(artist COLLATE NOCASE);
CREATE INDEX IF NOT EXISTS idx_tracks_title ON tracks(title COLLATE NOCASE);
CREATE INDEX IF NOT EXISTS idx_tracks_bpm ON tracks(bpm);
CREATE INDEX IF NOT EXISTS idx_tracks_analyzed ON tracks(analyzed);

CREATE TABLE IF NOT EXISTS playlists (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    position INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS playlist_tracks (
    playlist_id INTEGER NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
    track_id INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    PRIMARY KEY (playlist_id, track_id)
);
CREATE TABLE IF NOT EXISTS cues (
    track_id INTEGER PRIMARY KEY REFERENCES tracks(id) ON DELETE CASCADE,
    data TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS queue (
    position INTEGER PRIMARY KEY,
    track_id INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE
);
CREATE TABLE IF NOT EXISTS history (
    id INTEGER PRIMARY KEY,
    track_id INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
    played_at INTEGER NOT NULL,
    deck INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS roots (
    path TEXT PRIMARY KEY
);
CREATE TABLE IF NOT EXISTS smart_playlists (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    position INTEGER NOT NULL DEFAULT 0,
    definition TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS import_locks (
    track_id INTEGER PRIMARY KEY REFERENCES tracks(id) ON DELETE CASCADE,
    bpm INTEGER NOT NULL DEFAULT 0,
    key INTEGER NOT NULL DEFAULT 0,
    grid INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
-- Variable-tempo beat grids: the whole tempo map of tracks whose tempo moves (crate::tempo_maps).
CREATE TABLE IF NOT EXISTS track_tempo_maps (
    track_id INTEGER PRIMARY KEY REFERENCES tracks(id) ON DELETE CASCADE,
    data TEXT NOT NULL
);
-- Bars: which beat of a track's grid is beat 1, the beats per bar and the phrase phase
-- (crate::tempo_maps). A track without a row reads as "first beat, 4/4, guessed".
CREATE TABLE IF NOT EXISTS track_bars (
    track_id INTEGER PRIMARY KEY REFERENCES tracks(id) ON DELETE CASCADE,
    beats_per_bar INTEGER NOT NULL DEFAULT 4,
    bar_offset INTEGER NOT NULL DEFAULT 0,
    source TEXT NOT NULL DEFAULT 'guessed',
    confidence REAL NOT NULL DEFAULT 0,
    phrase_bars INTEGER NOT NULL DEFAULT 0,
    phrase_offset INTEGER NOT NULL DEFAULT 0
);
-- Video decks: what the scanner found about a file's picture track (crate::video).
CREATE TABLE IF NOT EXISTS track_video (
    track_id INTEGER PRIMARY KEY REFERENCES tracks(id) ON DELETE CASCADE,
    has_video INTEGER NOT NULL DEFAULT 0,
    decodable INTEGER NOT NULL DEFAULT 0,
    summary TEXT NOT NULL DEFAULT ''
);
"#;

/// The library database.
pub struct Library {
    pub(crate) conn: Connection,
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

fn camelot_num(key: &Key) -> i64 {
    let c = key.camelot();
    c[..c.len() - 1].parse().unwrap_or(0)
}

impl Library {
    /// Open (or create) the database at `path`.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let conn = Connection::open(path)?;
        conn.execute_batch(SCHEMA)?;
        crate::mix_points::init(&conn)?; // Automix mix points
        crate::folders::migrate(&conn)?; // Library folders: missing tracks
        Ok(Self { conn })
    }

    /// In-memory database (tests).
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        conn.execute_batch(SCHEMA)?;
        crate::mix_points::init(&conn)?; // Automix mix points
        crate::folders::migrate(&conn)?; // Library folders: missing tracks
        Ok(Self { conn })
    }

    // ------------------------------------------------------------------
    // Tracks
    // ------------------------------------------------------------------

    /// Insert a track or refresh its tags. Returns `(id, needs_analysis)`.
    ///
    /// If the file is unchanged (same mtime and size) and already analysed, nothing
    /// is rewritten.
    pub fn upsert_track(
        &mut self,
        path: &Path,
        tags: &FileTags,
        file_size: u64,
        mtime: i64,
    ) -> Result<(i64, bool)> {
        let path_s = path.to_string_lossy().to_string();
        let existing: Option<(i64, i64, u64, bool)> = self
            .conn
            .query_row(
                "SELECT id, mtime, file_size, analyzed FROM tracks WHERE path = ?1",
                params![path_s],
                |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)? as u64, r.get::<_, i64>(3)? != 0)),
            )
            .optional()?;
        let key = tags.key.as_deref().and_then(parse_key_tag);
        let (kr, km, kc) = match key {
            Some(k) => (Some(k.root as i64), Some(k.minor as i64), Some(camelot_num(&k))),
            None => (None, None, None),
        };
        match existing {
            Some((id, old_mtime, old_size, analyzed)) => {
                let changed = old_mtime != mtime || old_size != file_size;
                if changed {
                    self.conn.execute(
                        "UPDATE tracks SET title=?2, artist=?3, album=?4, genre=?5, year=?6, duration=?7,
                         file_size=?8, mtime=?9, bitrate=?10, comment=?11, analyzed=0,
                         bpm=COALESCE(?12, bpm), key_root=COALESCE(?13, key_root),
                         key_minor=COALESCE(?14, key_minor), key_camelot_num=COALESCE(?15, key_camelot_num)
                         WHERE id=?1",
                        params![
                            id,
                            tags.title,
                            tags.artist,
                            tags.album,
                            tags.genre,
                            tags.year,
                            tags.duration_secs,
                            file_size as i64,
                            mtime,
                            tags.bitrate_kbps,
                            tags.comment,
                            tags.bpm,
                            kr,
                            km,
                            kc
                        ],
                    )?;
                }
                Ok((id, changed || !analyzed))
            }
            None => {
                self.conn.execute(
                    "INSERT INTO tracks (path, title, artist, album, genre, year, duration, bpm,
                     key_root, key_minor, key_camelot_num, added, file_size, mtime, bitrate, comment)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
                    params![
                        path_s,
                        tags.title,
                        tags.artist,
                        tags.album,
                        tags.genre,
                        tags.year,
                        tags.duration_secs,
                        tags.bpm,
                        kr,
                        km,
                        kc,
                        now(),
                        file_size as i64,
                        mtime,
                        tags.bitrate_kbps,
                        tags.comment
                    ],
                )?;
                Ok((self.conn.last_insert_rowid(), true))
            }
        }
    }

    /// Store analysis results for a track.
    pub fn set_analysis(&mut self, id: i64, a: &TrackAnalysis) -> Result<()> {
        let (kr, km, kc) = match a.key {
            Some(k) => (Some(k.root as i64), Some(k.minor as i64), Some(camelot_num(&k))),
            None => (None, None, None),
        };
        // Values imported from other software (see `import_locks`) are never replaced by
        // the automatic analysis.
        self.conn.execute(
            "UPDATE tracks SET duration=?2,
             bpm=CASE WHEN EXISTS(SELECT 1 FROM import_locks l WHERE l.track_id=?1 AND l.bpm=1)
                 THEN bpm ELSE COALESCE(?3, bpm) END,
             key_root=CASE WHEN EXISTS(SELECT 1 FROM import_locks l WHERE l.track_id=?1 AND l.key=1)
                 THEN key_root ELSE COALESCE(?4, key_root) END,
             key_minor=CASE WHEN EXISTS(SELECT 1 FROM import_locks l WHERE l.track_id=?1 AND l.key=1)
                 THEN key_minor ELSE COALESCE(?5, key_minor) END,
             key_camelot_num=CASE WHEN EXISTS(SELECT 1 FROM import_locks l WHERE l.track_id=?1 AND l.key=1)
                 THEN key_camelot_num ELSE COALESCE(?6, key_camelot_num) END,
             gain_db=?7,
             first_beat=CASE WHEN EXISTS(SELECT 1 FROM import_locks l WHERE l.track_id=?1 AND l.grid=1)
                 THEN first_beat ELSE ?8 END,
             analyzed=1, waveform=?9 WHERE id=?1",
            params![
                id,
                a.duration_secs,
                a.bpm,
                kr,
                km,
                kc,
                a.gain_db,
                a.first_beat_secs,
                a.waveform.to_bytes()
            ],
        )?;
        // Variable-tempo beat grids: the full map, unless an imported grid is protected.
        if !self.grid_import_locked(id)? {
            self.store_tempo_map(id, a.tempo_map.as_ref())?;
            self.store_bars(id, a.bars.as_ref())?;
        }
        // Automix mix points (crate::mix_points): kept when the analysis has none.
        if a.mix_points.is_some() {
            self.set_mix_points(id, a.mix_points.as_ref())?;
        }
        Ok(())
    }

    /// Manually override BPM.
    pub fn set_bpm(&mut self, id: i64, bpm: Option<f32>) -> Result<()> {
        self.conn.execute("UPDATE tracks SET bpm=?2 WHERE id=?1", params![id, bpm])?;
        Ok(())
    }

    /// Set the beat grid anchor (seconds).
    pub fn set_first_beat(&mut self, id: i64, secs: f64) -> Result<()> {
        self.conn.execute("UPDATE tracks SET first_beat=?2 WHERE id=?1", params![id, secs])?;
        Ok(())
    }

    /// Set rating 0–5.
    pub fn set_rating(&mut self, id: i64, rating: u8) -> Result<()> {
        self.conn.execute("UPDATE tracks SET rating=?2 WHERE id=?1", params![id, rating.min(5) as i64])?;
        Ok(())
    }

    /// Set colour tag.
    pub fn set_color(&mut self, id: i64, color: u32) -> Result<()> {
        self.conn.execute("UPDATE tracks SET color=?2 WHERE id=?1", params![id, color as i64])?;
        Ok(())
    }

    /// Record a play (history + counters).
    pub fn mark_played(&mut self, id: i64, deck: usize) -> Result<()> {
        let t = now();
        self.conn.execute(
            "UPDATE tracks SET play_count = play_count + 1, last_played = ?2 WHERE id=?1",
            params![id, t],
        )?;
        self.conn.execute(
            "INSERT INTO history (track_id, played_at, deck) VALUES (?1, ?2, ?3)",
            params![id, t, deck as i64],
        )?;
        Ok(())
    }

    /// Recently played tracks, newest first.
    pub fn history(&self, limit: usize) -> Result<Vec<TrackRow>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {} FROM tracks t JOIN history h ON h.track_id = t.id ORDER BY h.played_at DESC LIMIT ?1",
            TRACK_COLUMNS
        ))?;
        let rows = stmt.query_map(params![limit as i64], row_to_track)?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    /// Fetch one track.
    pub fn track(&self, id: i64) -> Result<Option<TrackRow>> {
        self.conn
            .query_row(
                &format!("SELECT {} FROM tracks t WHERE id = ?1", TRACK_COLUMNS),
                params![id],
                row_to_track,
            )
            .optional()
            .map_err(Into::into)
    }

    /// Find a track by path.
    pub fn track_by_path(&self, path: &Path) -> Result<Option<TrackRow>> {
        self.conn
            .query_row(
                &format!("SELECT {} FROM tracks t WHERE path = ?1", TRACK_COLUMNS),
                params![path.to_string_lossy().to_string()],
                row_to_track,
            )
            .optional()
            .map_err(Into::into)
    }

    /// Waveform overview for a track.
    pub fn waveform(&self, id: i64) -> Result<Option<WaveformSummary>> {
        let blob: Option<Vec<u8>> = self
            .conn
            .query_row("SELECT waveform FROM tracks WHERE id = ?1", params![id], |r| r.get(0))
            .optional()?
            .flatten();
        Ok(blob.and_then(|b| WaveformSummary::from_bytes(&b)))
    }

    /// Query tracks (at most `q.limit`; [`Library::query_count`] says how many match in all).
    pub fn query(&self, q: &TrackQuery) -> Result<Vec<TrackRow>> {
        let (mut sql, args) = query_filter(q, &format!("SELECT {} FROM tracks t", TRACK_COLUMNS));
        let order = if q.playlist.is_some() && q.sort == SortBy::Added && !q.descending {
            "pt.position ASC".to_string()
        } else {
            let base = q.sort.sql();
            if q.descending {
                base.replace(" ASC", " \u{0}").replace(" DESC", " ASC").replace(" \u{0}", " DESC")
            } else {
                base.to_string()
            }
        };
        sql.push_str(" ORDER BY ");
        sql.push_str(&order);
        sql.push_str(&format!(" LIMIT {}", q.limit.clamp(1, i64::MAX as usize)));

        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(args.iter()), row_to_track)?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    /// How many tracks match `q`, without its limit.
    pub fn query_count(&self, q: &TrackQuery) -> Result<u64> {
        let (sql, args) = query_filter(q, "SELECT COUNT(*) FROM tracks t");
        let n: i64 = self.conn.query_row(&sql, rusqlite::params_from_iter(args.iter()), |r| r.get(0))?;
        Ok(n.max(0) as u64)
    }

    /// Total number of tracks.
    pub fn track_count(&self) -> Result<u64> {
        Ok(self.conn.query_row("SELECT COUNT(*) FROM tracks", [], |r| r.get::<_, i64>(0))? as u64)
    }

    /// Tracks that still need analysis: `(id, path)`.
    pub fn unanalyzed(&self) -> Result<Vec<(i64, String)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, path FROM tracks WHERE analyzed = 0 AND missing = 0 ORDER BY added DESC")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    /// Delete a track.
    pub fn remove_track(&mut self, id: i64) -> Result<()> {
        self.conn.execute("DELETE FROM tracks WHERE id = ?1", params![id])?;
        Ok(())
    }

    // ------------------------------------------------------------------
    // Playlists
    // ------------------------------------------------------------------

    /// Create a playlist.
    pub fn create_playlist(&mut self, name: &str) -> Result<i64> {
        let pos: i64 =
            self.conn.query_row("SELECT COALESCE(MAX(position), 0) + 1 FROM playlists", [], |r| r.get(0))?;
        self.conn.execute("INSERT INTO playlists (name, position) VALUES (?1, ?2)", params![name, pos])?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Rename a playlist.
    pub fn rename_playlist(&mut self, id: i64, name: &str) -> Result<()> {
        self.conn.execute("UPDATE playlists SET name=?2 WHERE id=?1", params![id, name])?;
        Ok(())
    }

    /// Delete a playlist.
    pub fn delete_playlist(&mut self, id: i64) -> Result<()> {
        self.conn.execute("DELETE FROM playlists WHERE id=?1", params![id])?;
        Ok(())
    }

    /// All playlists.
    pub fn playlists(&self) -> Result<Vec<Playlist>> {
        let mut stmt = self.conn.prepare(
            "SELECT p.id, p.name, (SELECT COUNT(*) FROM playlist_tracks pt WHERE pt.playlist_id = p.id)
             FROM playlists p ORDER BY p.position, p.name",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(Playlist { id: r.get(0)?, name: r.get(1)?, track_count: r.get::<_, i64>(2)? as u32 })
        })?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    /// Append a track to a playlist (no-op if already present).
    pub fn add_to_playlist(&mut self, playlist: i64, track: i64) -> Result<()> {
        let pos: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(position), 0) + 1 FROM playlist_tracks WHERE playlist_id = ?1",
            params![playlist],
            |r| r.get(0),
        )?;
        self.conn.execute(
            "INSERT OR IGNORE INTO playlist_tracks (playlist_id, track_id, position) VALUES (?1, ?2, ?3)",
            params![playlist, track, pos],
        )?;
        Ok(())
    }

    /// Remove a track from a playlist.
    pub fn remove_from_playlist(&mut self, playlist: i64, track: i64) -> Result<()> {
        self.conn.execute(
            "DELETE FROM playlist_tracks WHERE playlist_id=?1 AND track_id=?2",
            params![playlist, track],
        )?;
        Ok(())
    }

    /// Reorder a playlist to the given track id sequence.
    pub fn reorder_playlist(&mut self, playlist: i64, order: &[i64]) -> Result<()> {
        let tx = self.conn.transaction()?;
        for (i, id) in order.iter().enumerate() {
            tx.execute(
                "UPDATE playlist_tracks SET position=?3 WHERE playlist_id=?1 AND track_id=?2",
                params![playlist, id, i as i64],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    // ------------------------------------------------------------------
    // Cues
    // ------------------------------------------------------------------

    /// Stored cues for a track.
    pub fn cues(&self, track: i64) -> Result<StoredCues> {
        let data: Option<String> = self
            .conn
            .query_row("SELECT data FROM cues WHERE track_id=?1", params![track], |r| r.get(0))
            .optional()?;
        match data {
            Some(d) => Ok(serde_json::from_str(&d)?),
            None => Ok(StoredCues::default()),
        }
    }

    /// Save cues for a track.
    pub fn set_cues(&mut self, track: i64, cues: &StoredCues) -> Result<()> {
        let data = serde_json::to_string(cues)?;
        self.conn.execute(
            "INSERT INTO cues (track_id, data) VALUES (?1, ?2)
             ON CONFLICT(track_id) DO UPDATE SET data=excluded.data",
            params![track, data],
        )?;
        Ok(())
    }

    // ------------------------------------------------------------------
    // Roots & settings
    // ------------------------------------------------------------------

    /// Add a library root folder.
    pub fn add_root(&mut self, path: &Path) -> Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO roots (path) VALUES (?1)",
            params![path.to_string_lossy().to_string()],
        )?;
        Ok(())
    }

    /// Remove a root folder (tracks are kept).
    pub fn remove_root(&mut self, path: &Path) -> Result<()> {
        self.conn
            .execute("DELETE FROM roots WHERE path = ?1", params![path.to_string_lossy().to_string()])?;
        Ok(())
    }

    /// Root folders.
    pub fn roots(&self) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare("SELECT path FROM roots ORDER BY path")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    /// Read a setting.
    pub fn setting(&self, key: &str) -> Result<Option<String>> {
        self.conn
            .query_row("SELECT value FROM settings WHERE key=?1", params![key], |r| r.get(0))
            .optional()
            .map_err(Into::into)
    }

    /// Write a setting.
    pub fn set_setting(&mut self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![key, value],
        )?;
        Ok(())
    }
}

/// The FROM/JOIN/WHERE part of a track query after `select`, and its parameters.
fn query_filter(q: &TrackQuery, select: &str) -> (String, Vec<rusqlite::types::Value>) {
    let mut sql = select.to_string();
    let mut wheres: Vec<String> = Vec::new();
    let mut args: Vec<rusqlite::types::Value> = Vec::new();
    if let Some(pl) = q.playlist {
        sql.push_str(" JOIN playlist_tracks pt ON pt.track_id = t.id");
        wheres.push(format!("pt.playlist_id = ?{}", args.len() + 1));
        args.push(pl.into());
    }
    let text = q.text.trim();
    if !text.is_empty() {
        for word in text.split_whitespace() {
            let idx = args.len() + 1;
            wheres.push(format!(
                "(t.title LIKE ?{idx} OR t.artist LIKE ?{idx} OR t.album LIKE ?{idx} OR t.genre LIKE ?{idx} OR t.comment LIKE ?{idx})"
            ));
            args.push(format!("%{}%", word.replace('%', "")).into());
        }
    }
    // Library folders: everything under the folder (a text range on the path index), not a LIKE
    // pattern, so `_` and `%` in folder names and sibling folders sharing a prefix do not match.
    if let Some(folder) = &q.folder {
        let (lo, hi) = crate::folders::under(folder);
        wheres.push(format!("t.path >= ?{} AND t.path < ?{}", args.len() + 1, args.len() + 2));
        args.push(lo.into());
        args.push(hi.into());
    }
    if q.only_missing {
        wheres.push("t.missing = 1".to_string());
    }
    if let Some((lo, hi)) = q.bpm_range {
        wheres.push(format!("t.bpm BETWEEN ?{} AND ?{}", args.len() + 1, args.len() + 2));
        args.push((lo as f64).into());
        args.push((hi as f64).into());
    }
    if let Some(k) = q.compatible_key {
        // Same Camelot number ±1 with the same mode, or the same number in the other mode.
        let n = camelot_num(&k);
        let minus = (n - 2).rem_euclid(12) + 1;
        let plus = n % 12 + 1;
        wheres.push(format!(
            "((t.key_minor = ?{a} AND t.key_camelot_num IN (?{b}, ?{c}, ?{d})) OR (t.key_minor = ?{e} AND t.key_camelot_num = ?{b}))",
            a = args.len() + 1,
            b = args.len() + 2,
            c = args.len() + 3,
            d = args.len() + 4,
            e = args.len() + 5
        ));
        args.push((k.minor as i64).into());
        args.push(n.into());
        args.push(minus.into());
        args.push(plus.into());
        args.push(((!k.minor) as i64).into());
    }
    if !wheres.is_empty() {
        sql.push_str(" WHERE ");
        sql.push_str(&wheres.join(" AND "));
    }
    (sql, args)
}

pub(crate) const TRACK_COLUMNS: &str =
    "t.id, t.path, t.title, t.artist, t.album, t.genre, t.year, t.duration, t.bpm,
    t.key_root, t.key_minor, t.gain_db, t.first_beat, t.rating, t.play_count, t.last_played, t.added,
    t.analyzed, t.file_size, t.mtime, t.bitrate, t.comment, t.color, t.missing";

pub(crate) fn row_to_track(r: &Row<'_>) -> rusqlite::Result<TrackRow> {
    let key_root: Option<i64> = r.get(9)?;
    let key_minor: Option<i64> = r.get(10)?;
    let key = match (key_root, key_minor) {
        (Some(root), Some(minor)) => Some(Key::new(root as u8, minor != 0)),
        _ => None,
    };
    Ok(TrackRow {
        id: r.get(0)?,
        path: r.get(1)?,
        title: r.get(2)?,
        artist: r.get(3)?,
        album: r.get(4)?,
        genre: r.get(5)?,
        year: r.get(6)?,
        duration_secs: r.get(7)?,
        bpm: r.get::<_, Option<f64>>(8)?.map(|b| b as f32),
        key,
        gain_db: r.get::<_, f64>(11)? as f32,
        first_beat_secs: r.get(12)?,
        rating: r.get::<_, i64>(13)? as u8,
        play_count: r.get::<_, i64>(14)? as u32,
        last_played: r.get(15)?,
        added: r.get(16)?,
        analyzed: r.get::<_, i64>(17)? != 0,
        file_size: r.get::<_, i64>(18)? as u64,
        mtime: r.get(19)?,
        bitrate_kbps: r.get::<_, Option<i64>>(20)?.map(|b| b as u32),
        comment: r.get(21)?,
        color: r.get::<_, i64>(22)? as u32,
        missing: r.get::<_, i64>(23)? != 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn tags(title: &str, artist: &str, bpm: Option<f32>, key: Option<&str>) -> FileTags {
        FileTags {
            title: title.into(),
            artist: artist.into(),
            bpm,
            key: key.map(|k| k.to_string()),
            duration_secs: 200.0,
            ..Default::default()
        }
    }

    #[test]
    fn upsert_query_and_playlists() {
        let mut lib = Library::open_in_memory().unwrap();
        let (a, need_a) = lib
            .upsert_track(&PathBuf::from("/m/a.mp3"), &tags("Alpha", "Zed", Some(128.0), Some("Am")), 10, 1)
            .unwrap();
        let (b, _) = lib
            .upsert_track(&PathBuf::from("/m/b.mp3"), &tags("Beta", "Amy", Some(174.0), Some("C")), 10, 1)
            .unwrap();
        assert!(need_a);
        // Re-upsert unchanged → same id, still needs analysis (never analysed).
        let (a2, need) =
            lib.upsert_track(&PathBuf::from("/m/a.mp3"), &tags("Alpha", "Zed", None, None), 10, 1).unwrap();
        assert_eq!(a, a2);
        assert!(need);

        let all = lib.query(&TrackQuery::default()).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].artist, "Amy"); // sorted by artist

        let q = TrackQuery { text: "alp".into(), ..Default::default() };
        let r = lib.query(&q).unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].id, a);
        assert_eq!(r[0].key, Some(Key::new(9, true)));
        assert_eq!(r[0].camelot(), "8A");

        let q = TrackQuery { bpm_range: Some((170.0, 180.0)), ..Default::default() };
        assert_eq!(lib.query(&q).unwrap()[0].id, b);

        // Key compatibility: Am (8A) is compatible with C (8B).
        let q = TrackQuery { compatible_key: Some(Key::new(9, true)), ..Default::default() };
        let r = lib.query(&q).unwrap();
        assert_eq!(r.len(), 2);

        let pl = lib.create_playlist("Peak time").unwrap();
        lib.add_to_playlist(pl, b).unwrap();
        lib.add_to_playlist(pl, a).unwrap();
        let q = TrackQuery { playlist: Some(pl), sort: SortBy::Added, ..Default::default() };
        let r = lib.query(&q).unwrap();
        assert_eq!(r.iter().map(|t| t.id).collect::<Vec<_>>(), vec![b, a]);
        lib.reorder_playlist(pl, &[a, b]).unwrap();
        let r = lib.query(&q).unwrap();
        assert_eq!(r.iter().map(|t| t.id).collect::<Vec<_>>(), vec![a, b]);
        assert_eq!(lib.playlists().unwrap()[0].track_count, 2);

        let cues = StoredCues {
            cue_secs: Some(12.5),
            hot_cues: vec![Some(1.0), None],
            saved_loop: Some((4.0, 8.0)),
            ..Default::default()
        };
        lib.set_cues(a, &cues).unwrap();
        assert_eq!(lib.cues(a).unwrap(), cues);

        lib.mark_played(a, 0).unwrap();
        assert_eq!(lib.track(a).unwrap().unwrap().play_count, 1);
        assert_eq!(lib.history(10).unwrap()[0].id, a);

        lib.set_setting("theme", "dark").unwrap();
        assert_eq!(lib.setting("theme").unwrap().as_deref(), Some("dark"));
        assert_eq!(lib.unanalyzed().unwrap().len(), 2);
    }

    #[test]
    fn edited_beat_grid_persists() {
        let mut lib = Library::open_in_memory().unwrap();
        let (a, _) =
            lib.upsert_track(&PathBuf::from("/m/a.mp3"), &tags("A", "B", Some(128.0), None), 10, 1).unwrap();
        lib.set_bpm(a, Some(127.95)).unwrap();
        lib.set_first_beat(a, 0.123).unwrap();
        let row = lib.track(a).unwrap().unwrap();
        assert!((row.bpm.unwrap() - 127.95).abs() < 1e-4);
        assert!((row.first_beat_secs - 0.123).abs() < 1e-9);
    }
}
