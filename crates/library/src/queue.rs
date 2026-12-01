//! The persistent play queue ("prepare list"): an ordered list of track ids.
//!
//! Duplicates are allowed. Positions are rewritten on every change; queues are
//! small so simplicity wins over incremental updates.

use crate::db::{Library, Result};
use crate::model::TrackRow;
use rusqlite::params;

impl Library {
    /// Queue track ids in order.
    pub fn queue_ids(&self) -> Result<Vec<i64>> {
        let mut stmt = self.conn.prepare("SELECT track_id FROM queue ORDER BY position")?;
        let rows = stmt.query_map([], |r| r.get::<_, i64>(0))?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    /// Queue as full track rows, in order (entries whose track vanished are skipped).
    pub fn queue(&self) -> Result<Vec<TrackRow>> {
        let ids = self.queue_ids()?;
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(row) = self.track(id)? {
                out.push(row);
            }
        }
        Ok(out)
    }

    /// Replace the whole queue.
    pub fn queue_set(&mut self, ids: &[i64]) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM queue", [])?;
        for (i, id) in ids.iter().enumerate() {
            tx.execute("INSERT INTO queue (position, track_id) VALUES (?1, ?2)", params![i as i64, id])?;
        }
        tx.commit()?;
        Ok(())
    }

    fn queue_edit(&mut self, f: impl FnOnce(&mut Vec<i64>)) -> Result<()> {
        let mut ids = self.queue_ids()?;
        f(&mut ids);
        self.queue_set(&ids)
    }

    /// Append a track at the end.
    pub fn queue_push_back(&mut self, track: i64) -> Result<()> {
        self.queue_edit(|q| q.push(track))
    }

    /// Insert a track at the front ("play next").
    pub fn queue_push_front(&mut self, track: i64) -> Result<()> {
        self.queue_edit(|q| q.insert(0, track))
    }

    /// Insert a track at `index` (clamped to the end).
    pub fn queue_insert(&mut self, index: usize, track: i64) -> Result<()> {
        self.queue_edit(|q| {
            let i = index.min(q.len());
            q.insert(i, track);
        })
    }

    /// Remove the entry at `index` (no-op when out of range).
    pub fn queue_remove_at(&mut self, index: usize) -> Result<()> {
        self.queue_edit(|q| {
            if index < q.len() {
                q.remove(index);
            }
        })
    }

    /// Move the entry at `from` so that it ends up at index `to`.
    pub fn queue_move(&mut self, from: usize, to: usize) -> Result<()> {
        self.queue_edit(|q| {
            if from < q.len() {
                let id = q.remove(from);
                let to = to.min(q.len());
                q.insert(to, id);
            }
        })
    }

    /// Empty the queue.
    pub fn queue_clear(&mut self) -> Result<()> {
        self.conn.execute("DELETE FROM queue", [])?;
        Ok(())
    }

    /// Remove and return the first entry.
    pub fn queue_pop_front(&mut self) -> Result<Option<i64>> {
        let mut ids = self.queue_ids()?;
        if ids.is_empty() {
            return Ok(None);
        }
        let first = ids.remove(0);
        self.queue_set(&ids)?;
        Ok(Some(first))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tags::FileTags;
    use std::path::PathBuf;

    fn lib_with_tracks(n: usize) -> (Library, Vec<i64>) {
        let mut lib = Library::open_in_memory().unwrap();
        let ids = (0..n)
            .map(|i| {
                let tags = FileTags {
                    title: format!("T{i}"),
                    bpm: Some(120.0 + i as f32),
                    duration_secs: 100.0,
                    ..Default::default()
                };
                lib.upsert_track(&PathBuf::from(format!("/m/{i}.mp3")), &tags, 1, 1).unwrap().0
            })
            .collect();
        (lib, ids)
    }

    #[test]
    fn push_pop_and_order() {
        let (mut lib, ids) = lib_with_tracks(4);
        assert!(lib.queue_ids().unwrap().is_empty());
        assert_eq!(lib.queue_pop_front().unwrap(), None);
        lib.queue_push_back(ids[0]).unwrap();
        lib.queue_push_back(ids[1]).unwrap();
        lib.queue_push_front(ids[2]).unwrap();
        assert_eq!(lib.queue_ids().unwrap(), vec![ids[2], ids[0], ids[1]]);
        assert_eq!(lib.queue_pop_front().unwrap(), Some(ids[2]));
        assert_eq!(lib.queue_ids().unwrap(), vec![ids[0], ids[1]]);
        let rows = lib.queue().unwrap();
        assert_eq!(rows.iter().map(|r| r.title.as_str()).collect::<Vec<_>>(), ["T0", "T1"]);
    }

    #[test]
    fn duplicates_insert_remove_move_clear() {
        let (mut lib, ids) = lib_with_tracks(3);
        for id in [ids[0], ids[1], ids[0]] {
            lib.queue_push_back(id).unwrap();
        }
        assert_eq!(lib.queue_ids().unwrap(), vec![ids[0], ids[1], ids[0]]);
        lib.queue_insert(1, ids[2]).unwrap();
        assert_eq!(lib.queue_ids().unwrap(), vec![ids[0], ids[2], ids[1], ids[0]]);
        lib.queue_insert(99, ids[2]).unwrap();
        assert_eq!(lib.queue_ids().unwrap().len(), 5);
        lib.queue_remove_at(4).unwrap();
        lib.queue_remove_at(40).unwrap();
        lib.queue_move(0, 2).unwrap();
        assert_eq!(lib.queue_ids().unwrap(), vec![ids[2], ids[1], ids[0], ids[0]]);
        lib.queue_move(3, 0).unwrap();
        assert_eq!(lib.queue_ids().unwrap(), vec![ids[0], ids[2], ids[1], ids[0]]);
        lib.queue_move(9, 0).unwrap();
        assert_eq!(lib.queue_ids().unwrap().len(), 4);
        lib.queue_clear().unwrap();
        assert!(lib.queue_ids().unwrap().is_empty());
    }

    #[test]
    fn removing_a_track_drops_it_from_the_queue() {
        let (mut lib, ids) = lib_with_tracks(2);
        lib.queue_push_back(ids[0]).unwrap();
        lib.queue_push_back(ids[1]).unwrap();
        lib.remove_track(ids[0]).unwrap();
        assert_eq!(lib.queue_ids().unwrap(), vec![ids[1]]);
    }

    #[test]
    fn queue_persists_across_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lib.sqlite");
        let id = {
            let mut lib = Library::open(&path).unwrap();
            let tags = FileTags { title: "X".into(), duration_secs: 10.0, ..Default::default() };
            let (id, _) = lib.upsert_track(&PathBuf::from("/m/x.mp3"), &tags, 1, 1).unwrap();
            lib.queue_push_back(id).unwrap();
            id
        };
        let lib = Library::open(&path).unwrap();
        assert_eq!(lib.queue_ids().unwrap(), vec![id]);
    }
}
