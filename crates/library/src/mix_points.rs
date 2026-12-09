//! Automix mix points per track: audible start and end, fade-out, and the suggested points to mix
//! in and out (`djcraft_analysis::MixPoints`).
//!
//! They live in their own table, `track_mix_points`, created with `CREATE TABLE IF NOT EXISTS`, so
//! a library from before mix points opens unchanged: its tracks have no row and automix falls back
//! to the ends of the file until a track is analysed again or loaded on a deck (the loader measures
//! the points from the decoded audio and the session stores them).

use crate::db::{Library, Result};
use djcraft_analysis::MixPoints;
use rusqlite::{params, Connection, OptionalExtension};

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS track_mix_points (
    track_id INTEGER PRIMARY KEY REFERENCES tracks(id) ON DELETE CASCADE,
    audible_start REAL NOT NULL,
    audible_end REAL NOT NULL,
    fade_out_start REAL,
    mix_in REAL NOT NULL,
    mix_out REAL NOT NULL
);
"#;

/// Create the table (called when the library opens).
pub(crate) fn init(conn: &Connection) -> Result<()> {
    conn.execute_batch(SCHEMA)?;
    Ok(())
}

impl Library {
    /// The track's stored mix points; `None` for a track without them (analysed before mix points
    /// existed, or silent) and for a stored row that makes no sense.
    pub fn mix_points(&self, track: i64) -> Result<Option<MixPoints>> {
        Ok(self
            .conn
            .query_row(
                "SELECT audible_start, audible_end, fade_out_start, mix_in, mix_out
                 FROM track_mix_points WHERE track_id=?1",
                params![track],
                |r| {
                    Ok(MixPoints {
                        audible_start: r.get(0)?,
                        audible_end: r.get(1)?,
                        fade_out_start: r.get(2)?,
                        mix_in: r.get(3)?,
                        mix_out: r.get(4)?,
                    })
                },
            )
            .optional()?
            .and_then(MixPoints::sanitised))
    }

    /// Store (or, with `None`, forget) a track's mix points.
    pub fn set_mix_points(&mut self, track: i64, points: Option<&MixPoints>) -> Result<()> {
        match points.copied().and_then(MixPoints::sanitised) {
            Some(m) => {
                self.conn.execute(
                    "INSERT INTO track_mix_points (track_id, audible_start, audible_end, fade_out_start,
                     mix_in, mix_out) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                     ON CONFLICT(track_id) DO UPDATE SET audible_start=excluded.audible_start,
                     audible_end=excluded.audible_end, fade_out_start=excluded.fade_out_start,
                     mix_in=excluded.mix_in, mix_out=excluded.mix_out",
                    params![track, m.audible_start, m.audible_end, m.fade_out_start, m.mix_in, m.mix_out],
                )?;
            }
            None => {
                self.conn.execute("DELETE FROM track_mix_points WHERE track_id=?1", params![track])?;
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

    fn points() -> MixPoints {
        MixPoints {
            audible_start: 1.5,
            audible_end: 200.0,
            fade_out_start: Some(180.0),
            mix_in: 2.0,
            mix_out: 184.0,
        }
    }

    #[test]
    fn mix_points_round_trip_through_analysis_and_can_be_forgotten() {
        let mut lib = Library::open_in_memory().unwrap();
        let (id, _) = lib.upsert_track(Path::new("/music/a.wav"), &FileTags::default(), 1, 1).unwrap();
        assert_eq!(lib.mix_points(id).unwrap(), None, "tracks start without mix points");
        let a = djcraft_analysis::TrackAnalysis {
            duration_secs: 205.0,
            sample_rate: 44_100,
            bpm: Some(120.0),
            bpm_confidence: 1.0,
            first_beat_secs: 0.0,
            key: None,
            gain_db: 0.0,
            loudness_lufs: None,
            loudness_range_lu: None,
            true_peak_dbtp: None,
            waveform: Default::default(),
            tempo_map: None,
            bars: None,
            mix_points: Some(points()),
        };
        lib.set_analysis(id, &a).unwrap();
        assert_eq!(lib.mix_points(id).unwrap(), Some(points()));
        // An analysis without mix points (imported values, an old analysis) keeps them.
        lib.set_analysis(id, &djcraft_analysis::TrackAnalysis { mix_points: None, ..a }).unwrap();
        assert_eq!(lib.mix_points(id).unwrap(), Some(points()));
        lib.set_mix_points(id, None).unwrap();
        assert_eq!(lib.mix_points(id).unwrap(), None);
    }

    #[test]
    fn nonsense_rows_read_as_none_and_old_libraries_upgrade() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("old.db");
        let id = {
            let mut lib = Library::open(&path).unwrap();
            let (id, _) = lib.upsert_track(Path::new("/music/a.wav"), &FileTags::default(), 1, 1).unwrap();
            lib.conn.execute_batch("DROP TABLE track_mix_points").unwrap();
            id
        };
        let lib = Library::open(&path).unwrap();
        assert_eq!(lib.mix_points(id).unwrap(), None);
        lib.conn
            .execute("INSERT INTO track_mix_points VALUES (?1, 50.0, 10.0, NULL, 0.0, 0.0)", params![id])
            .unwrap();
        assert_eq!(lib.mix_points(id).unwrap(), None, "an end before the start is ignored");
    }
}
