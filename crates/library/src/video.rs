//! Video decks: whether a library track has pictures, as the scanner probed it with
//! `djcraft-video` (container index only, no decoding). Stored in the `track_video` table, one
//! row per probed track; tracks without a row have not been probed (audio-only formats).

use crate::db::{Library, Result};
use rusqlite::{params, OptionalExtension};
use std::collections::HashSet;
use std::path::Path;

/// A track's picture track, as probed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackVideo {
    /// The file has a picture track.
    pub has_video: bool,
    /// DjCraft can decode its pictures.
    pub decodable: bool,
    /// Codec, size and rate in words, or why the pictures cannot be shown.
    pub summary: String,
}

/// Probe `path` if it is a movie container; `None` for audio formats.
pub fn probe(path: &Path) -> Option<TrackVideo> {
    if !djcraft_video::is_video_extension(path) {
        return None;
    }
    Some(match djcraft_video::probe(path) {
        Ok(Some(info)) => TrackVideo {
            has_video: true,
            decodable: info.decodable(),
            summary: match &info.unsupported {
                None => info.summary(),
                Some(why) => why.clone(),
            },
        },
        Ok(None) => TrackVideo { has_video: false, decodable: false, summary: String::new() },
        Err(e) => TrackVideo { has_video: false, decodable: false, summary: e.to_string() },
    })
}

impl Library {
    /// Store what probing found for track `id`.
    pub fn set_track_video(&mut self, id: i64, v: &TrackVideo) -> Result<()> {
        self.conn.execute(
            "INSERT INTO track_video (track_id, has_video, decodable, summary) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(track_id) DO UPDATE SET has_video=?2, decodable=?3, summary=?4",
            params![id, v.has_video, v.decodable, v.summary],
        )?;
        Ok(())
    }

    /// What probing found for track `id`, `None` if it was not probed.
    pub fn track_video(&self, id: i64) -> Result<Option<TrackVideo>> {
        Ok(self
            .conn
            .query_row(
                "SELECT has_video, decodable, summary FROM track_video WHERE track_id = ?1",
                params![id],
                |r| Ok(TrackVideo { has_video: r.get(0)?, decodable: r.get(1)?, summary: r.get(2)? }),
            )
            .optional()?)
    }

    /// Ids of every track that has pictures (for the browser's video marker).
    pub fn video_track_ids(&self) -> Result<HashSet<i64>> {
        let mut st = self.conn.prepare("SELECT track_id FROM track_video WHERE has_video = 1")?;
        let ids = st.query_map([], |r| r.get(0))?.collect::<std::result::Result<HashSet<i64>, _>>()?;
        Ok(ids)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tags::FileTags;

    #[test]
    fn probing_finds_pictures_only_in_movies() {
        let dir = tempfile::tempdir().unwrap();
        let movie = dir.path().join("clip.mkv");
        std::fs::write(&movie, djcraft_video::synth::mjpeg_mkv(10, 25).unwrap()).unwrap();
        let v = probe(&movie).unwrap();
        assert!(v.has_video && v.decodable, "{v:?}");
        assert!(probe(&dir.path().join("song.flac")).is_none());
        let broken = dir.path().join("broken.mp4");
        std::fs::write(&broken, b"not a movie").unwrap();
        assert!(probe(&broken).is_some_and(|v| !v.has_video && !v.summary.is_empty()));
    }

    #[test]
    fn scanning_movies_indexes_their_audio_and_flags_their_pictures() {
        let dir = tempfile::tempdir().unwrap();
        let fps = 25;
        std::fs::write(dir.path().join("a.mov"), djcraft_video::synth::h264_mov(100, 25, fps, true).unwrap())
            .unwrap();
        std::fs::write(dir.path().join("b.m4v"), djcraft_video::synth::h264_mov(100, 50, fps, true).unwrap())
            .unwrap();
        let lib = std::sync::Arc::new(parking_lot::Mutex::new(Library::open_in_memory().unwrap()));
        let (tx, rx) = crossbeam_channel::unbounded();
        let _scanner = crate::Scanner::start(vec![dir.path().to_path_buf()], lib.clone(), tx).unwrap();
        for ev in rx.iter() {
            if let crate::ScanEvent::Failed { path, error } = &ev {
                panic!("{path}: {error}");
            }
            if matches!(ev, crate::ScanEvent::Finished { .. }) {
                break;
            }
        }
        let lib = lib.lock();
        let rows = lib.query(&Default::default()).unwrap();
        assert_eq!(rows.len(), 2);
        // The audio decoded: both were analysed, and both are as long as their pictures.
        assert!(rows.iter().all(|r| r.analyzed && (r.duration_secs - 4.0).abs() < 0.2), "{rows:?}");
        assert_eq!(lib.video_track_ids().unwrap().len(), 2);
    }

    #[test]
    fn video_flags_survive_reopening_and_follow_their_track() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("lib.sqlite");
        let id = {
            let mut lib = Library::open(&db).unwrap();
            let (id, _) = lib.upsert_track(Path::new("/m/a.mp4"), &FileTags::default(), 1, 1).unwrap();
            let (other, _) = lib.upsert_track(Path::new("/m/b.mp4"), &FileTags::default(), 1, 1).unwrap();
            lib.set_track_video(id, &TrackVideo { has_video: true, decodable: true, summary: "x".into() })
                .unwrap();
            lib.set_track_video(
                other,
                &TrackVideo { has_video: false, decodable: false, summary: String::new() },
            )
            .unwrap();
            id
        };
        let lib = Library::open(&db).unwrap();
        assert_eq!(lib.video_track_ids().unwrap(), HashSet::from([id]));
        assert!(lib.track_video(id).unwrap().is_some_and(|v| v.decodable));
    }
}
