//! Variable beat grids (tempo maps) per track.
//!
//! A track's grid is its `bpm` and `first_beat` columns; a track whose tempo moves also has a row
//! in `track_tempo_maps` holding the whole map as JSON (`djcraft_analysis::TempoMap`). The table
//! is created with `CREATE TABLE IF NOT EXISTS`, so a library from before variable grids opens
//! unchanged and all its tracks read as one anchor. The `bpm` column always holds one number,
//! the map's dominant tempo, which is what the browser, smart playlists and BPM exchange with
//! other software use.

use crate::db::{Library, Result};
use djcraft_analysis::{BarInfo, TempoMap};
use rusqlite::{params, OptionalExtension};

/// Longest stored map we read back (bytes of JSON); anything larger is ignored as corrupt.
const MAX_MAP_JSON: usize = 1 << 20;

impl Library {
    /// The track's variable grid, if it has one. A missing, oversized or invalid row reads as
    /// `None` (the constant grid from `bpm` and `first_beat` applies).
    pub fn tempo_map(&self, track: i64) -> Result<Option<TempoMap>> {
        let data: Option<String> = self
            .conn
            .query_row("SELECT data FROM track_tempo_maps WHERE track_id=?1", params![track], |r| r.get(0))
            .optional()?;
        Ok(data.filter(|d| d.len() <= MAX_MAP_JSON).and_then(|d| serde_json::from_str(&d).ok()))
    }

    /// Store a track's beat grid: `bpm` and `first_beat` get the dominant tempo and first beat;
    /// a variable map is kept in full, a constant one removes any stored map.
    pub fn set_grid(&mut self, track: i64, map: &TempoMap, duration_secs: f64) -> Result<()> {
        let bpm = map.dominant_bpm(duration_secs);
        self.conn.execute(
            "UPDATE tracks SET bpm=?2, first_beat=?3 WHERE id=?1",
            params![track, bpm, map.first_beat_secs()],
        )?;
        self.store_tempo_map(track, Some(map))?;
        self.store_bars(track, Some(map.bars()))
    }

    /// The track's stored bar structure; a track without one (a library from before bars were
    /// analysed, or an unanalysed track) reads as `None`, which means "first beat, 4/4, guessed".
    pub fn bar_info(&self, track: i64) -> Result<Option<BarInfo>> {
        Ok(self
            .conn
            .query_row(
                "SELECT beats_per_bar, bar_offset, source, confidence, phrase_bars, phrase_offset
                 FROM track_bars WHERE track_id=?1",
                params![track],
                |r| {
                    let source: String = r.get(2)?;
                    let clamp = |v: i64| v.clamp(0, 255) as u8;
                    Ok(BarInfo {
                        beats_per_bar: clamp(r.get(0)?),
                        offset: clamp(r.get(1)?),
                        source: serde_json::from_value(serde_json::Value::String(source)).unwrap_or_default(),
                        confidence: r.get::<_, f64>(3)? as f32,
                        phrase_bars: clamp(r.get(4)?),
                        phrase_offset: clamp(r.get(5)?),
                    }
                    .sanitised())
                },
            )
            .optional()?)
    }

    /// Write (or, for the default "first beat, 4/4, guessed" value or `None`, remove) the stored
    /// bar structure.
    pub(crate) fn store_bars(&mut self, track: i64, bars: Option<&BarInfo>) -> Result<()> {
        match bars.copied().map(BarInfo::sanitised).filter(|b| *b != BarInfo::default()) {
            Some(b) => {
                let source = serde_json::to_value(b.source)?;
                self.conn.execute(
                    "INSERT INTO track_bars (track_id, beats_per_bar, bar_offset, source, confidence,
                     phrase_bars, phrase_offset) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                     ON CONFLICT(track_id) DO UPDATE SET beats_per_bar=excluded.beats_per_bar,
                     bar_offset=excluded.bar_offset, source=excluded.source,
                     confidence=excluded.confidence, phrase_bars=excluded.phrase_bars,
                     phrase_offset=excluded.phrase_offset",
                    params![
                        track,
                        b.beats_per_bar,
                        b.offset,
                        source.as_str().unwrap_or("guessed"),
                        f64::from(b.confidence),
                        b.phrase_bars,
                        b.phrase_offset
                    ],
                )?;
            }
            None => {
                self.conn.execute("DELETE FROM track_bars WHERE track_id=?1", params![track])?;
            }
        }
        Ok(())
    }

    /// Another application's grid says where beat 1 is: store it, protected like the imported
    /// grid itself. Fills a gap only, unless `overwrite` (a freshly added track).
    pub fn apply_import_bars(&mut self, track: i64, bars: BarInfo, overwrite: bool) -> Result<()> {
        if overwrite || self.bar_info(track)?.is_none_or(|b| b.is_guessed()) {
            self.store_bars(track, Some(&bars))?;
        }
        Ok(())
    }

    /// Whether the track's grid came from another application and is protected.
    pub(crate) fn grid_import_locked(&self, track: i64) -> Result<bool> {
        Ok(self
            .conn
            .query_row("SELECT grid FROM import_locks WHERE track_id=?1", params![track], |r| {
                r.get::<_, i64>(0)
            })
            .optional()?
            .is_some_and(|g| g != 0))
    }

    /// Write (variable) or remove (constant or `None`) the stored map, without touching the
    /// `bpm` / `first_beat` columns.
    pub(crate) fn store_tempo_map(&mut self, track: i64, map: Option<&TempoMap>) -> Result<()> {
        match map.filter(|m| m.is_variable()) {
            Some(m) => {
                self.conn.execute(
                    "INSERT INTO track_tempo_maps (track_id, data) VALUES (?1, ?2)
                     ON CONFLICT(track_id) DO UPDATE SET data=excluded.data",
                    params![track, serde_json::to_string(m)?],
                )?;
            }
            None => {
                self.conn.execute("DELETE FROM track_tempo_maps WHERE track_id=?1", params![track])?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tags::FileTags;
    use std::path::Path;

    fn lib_with_track() -> (Library, i64) {
        let mut lib = Library::open_in_memory().unwrap();
        let tags = FileTags { title: "Live".into(), ..Default::default() };
        let (id, _) = lib.upsert_track(Path::new("/music/live.wav"), &tags, 1, 1).unwrap();
        (lib, id)
    }

    #[test]
    fn variable_grid_round_trips_and_keeps_one_bpm() {
        let (mut lib, id) = lib_with_track();
        assert_eq!(lib.tempo_map(id).unwrap(), None, "old rows read as one anchor");
        let map = TempoMap::new(&[(0.5, 0.0), (20.5, 40.0)], 100.0).unwrap(); // 120, then 100
        lib.set_grid(id, &map, 200.0).unwrap();
        assert_eq!(lib.tempo_map(id).unwrap().as_ref(), Some(&map));
        let row = lib.track(id).unwrap().unwrap();
        assert_eq!(row.bpm, Some(100.0), "the dominant tempo is the one number");
        assert!((row.first_beat_secs - map.first_beat_secs()).abs() < 1e-9);
        // Back to a constant grid: the stored map goes away.
        lib.set_grid(id, &TempoMap::constant(125.0, 0.1).unwrap(), 200.0).unwrap();
        assert_eq!(lib.tempo_map(id).unwrap(), None);
        assert_eq!(lib.track(id).unwrap().unwrap().bpm, Some(125.0));
    }

    #[test]
    fn imported_grid_replaces_a_variable_map_and_is_protected() {
        let (mut lib, id) = lib_with_track();
        let map = TempoMap::new(&[(0.5, 0.0), (20.5, 40.0)], 100.0).unwrap();
        lib.set_grid(id, &map, 200.0).unwrap();
        lib.apply_import_meta(id, Some(126.0), None, Some(0.2), true).unwrap();
        assert_eq!(lib.tempo_map(id).unwrap(), None);
        // A later analysis with a variable map does not replace the imported grid.
        let mut a = djcraft_analysis::TrackAnalysis {
            duration_secs: 200.0,
            sample_rate: 44_100,
            bpm: Some(100.0),
            bpm_confidence: 1.0,
            first_beat_secs: 0.5,
            key: None,
            gain_db: 0.0,
            loudness_lufs: None,
            loudness_range_lu: None,
            true_peak_dbtp: None,
            waveform: Default::default(),
            tempo_map: Some(map.clone()),
            bars: None,
            mix_points: None,
        };
        lib.set_analysis(id, &a).unwrap();
        assert_eq!(lib.tempo_map(id).unwrap(), None);
        // Without the lock the analysis stores its map.
        let (mut lib2, id2) = lib_with_track();
        lib2.set_analysis(id2, &a).unwrap();
        assert_eq!(lib2.tempo_map(id2).unwrap(), Some(map));
        a.tempo_map = None;
        lib2.set_analysis(id2, &a).unwrap();
        assert_eq!(lib2.tempo_map(id2).unwrap(), None);
    }

    #[test]
    fn corrupt_maps_read_as_none() {
        let (lib, id) = lib_with_track();
        for bad in ["not json", r#"{"anchors":[]}"#, r#"{"anchors":[{"secs":1,"beat":0,"bpm":-5}]}"#] {
            lib.conn
                .execute(
                    "INSERT OR REPLACE INTO track_tempo_maps (track_id, data) VALUES (?1, ?2)",
                    params![id, bad],
                )
                .unwrap();
            assert_eq!(lib.tempo_map(id).unwrap(), None, "{bad}");
        }
    }

    #[test]
    fn bars_round_trip_and_old_rows_read_as_unknown() {
        use djcraft_analysis::BarSource;
        let (mut lib, id) = lib_with_track();
        assert_eq!(lib.bar_info(id).unwrap(), None, "old rows: first beat, guessed");
        let bars = BarInfo {
            beats_per_bar: 3,
            offset: 2,
            source: BarSource::Detected,
            confidence: 0.8,
            phrase_bars: 8,
            phrase_offset: 3,
        };
        let map = TempoMap::constant(125.0, 0.1).unwrap().with_bars(bars);
        lib.set_grid(id, &map, 200.0).unwrap();
        assert_eq!(lib.bar_info(id).unwrap(), Some(bars));
        // A variable map keeps them in its own JSON as well.
        let var = TempoMap::new(&[(0.5, 0.0), (20.5, 40.0)], 100.0).unwrap().with_bars(bars);
        lib.set_grid(id, &var, 200.0).unwrap();
        assert_eq!(lib.tempo_map(id).unwrap().unwrap().bars(), &bars);
        // Back to the default: the row goes away.
        lib.set_grid(id, &TempoMap::constant(125.0, 0.1).unwrap(), 200.0).unwrap();
        assert_eq!(lib.bar_info(id).unwrap(), None);
        // An imported marker fills a gap but never replaces what is there later.
        let imported = BarInfo::imported(3, 4).unwrap();
        lib.apply_import_bars(id, imported, false).unwrap();
        assert_eq!(lib.bar_info(id).unwrap(), Some(imported));
        lib.apply_import_bars(id, BarInfo::imported(1, 4).unwrap(), false).unwrap();
        assert_eq!(lib.bar_info(id).unwrap(), Some(imported), "an earlier import is kept");
        lib.apply_import_bars(id, BarInfo::imported(1, 4).unwrap(), true).unwrap();
        assert_eq!(lib.bar_info(id).unwrap().unwrap().offset, 0);
    }

    #[test]
    fn library_without_the_table_upgrades_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("old.db");
        {
            let lib = Library::open(&path).unwrap();
            lib.conn.execute_batch("DROP TABLE track_tempo_maps; DROP TABLE track_bars").unwrap();
        }
        let lib = Library::open(&path).unwrap();
        assert_eq!(lib.tempo_map(1).unwrap(), None);
        assert_eq!(lib.bar_info(1).unwrap(), None);
    }
}
