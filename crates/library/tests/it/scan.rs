//! Incremental scans: missing files are kept and come back, offline folders change nothing,
//! moved files keep their track, unchanged files are not read again.

use super::{index, library, wav};
use djcraft_library::model::StoredCues;
use djcraft_library::TrackQuery;
use std::path::Path;

fn cues() -> StoredCues {
    StoredCues { cue_secs: Some(0.5), hot_cues: vec![Some(0.25), None], ..Default::default() }
}

#[test]
fn a_missing_file_keeps_its_track_until_it_comes_back() {
    let dir = tempfile::tempdir().unwrap();
    let away = tempfile::tempdir().unwrap();
    let root = dir.path().join("music");
    wav(&root.join("a.wav"), 1.0, 440.0);
    wav(&root.join("b.wav"), 1.5, 440.0);
    let lib = library(&[&root]);
    assert_eq!(index(&lib, &[&root]).new, 2);
    let a = lib.lock().track_by_path(&root.join("a.wav")).unwrap().unwrap().id;
    let pl = {
        let mut l = lib.lock();
        l.set_cues(a, &cues()).unwrap();
        l.set_rating(a, 4).unwrap();
        let pl = l.create_playlist("Set").unwrap();
        l.add_to_playlist(pl, a).unwrap();
        l.mark_played(a, 0).unwrap();
        pl
    };

    std::fs::rename(root.join("a.wav"), away.path().join("a.wav")).unwrap();
    let p = index(&lib, &[&root]);
    assert_eq!(p.missing, 1);
    {
        let l = lib.lock();
        let row = l.track(a).unwrap().expect("a missing file keeps its row");
        assert!(row.missing);
        assert_eq!(row.rating, 4);
        assert_eq!(l.cues(a).unwrap(), cues());
        assert_eq!(l.playlists().unwrap().iter().find(|p| p.id == pl).unwrap().track_count, 1);
        assert_eq!(l.history(10).unwrap().len(), 1);
        assert_eq!(l.missing_count(None).unwrap(), 1);
        let only = l.query(&TrackQuery { only_missing: true, ..Default::default() }).unwrap();
        assert_eq!(only.iter().map(|r| r.id).collect::<Vec<_>>(), vec![a]);
        // Missing tracks are not analysed.
        assert!(l.unanalyzed().unwrap().iter().all(|(id, _)| *id != a));
    }

    std::fs::rename(away.path().join("a.wav"), root.join("a.wav")).unwrap();
    let p = index(&lib, &[&root]);
    assert_eq!(p.restored, 1);
    let row = lib.lock().track(a).unwrap().unwrap();
    assert!(!row.missing);
    assert_eq!(lib.lock().cues(a).unwrap(), cues());
}

#[test]
fn an_unavailable_folder_marks_nothing_missing() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("drive");
    wav(&root.join("x/a.wav"), 1.0, 440.0);
    wav(&root.join("b.wav"), 1.2, 440.0);
    let lib = library(&[&root]);
    index(&lib, &[&root]);

    // The drive is not connected: its folder is gone.
    let parked = dir.path().join("parked");
    std::fs::rename(&root, &parked).unwrap();
    let p = index(&lib, &[&root]);
    assert_eq!(p.offline, 1);
    assert_eq!(p.missing, 0);
    assert_eq!(lib.lock().missing_count(None).unwrap(), 0);

    // An empty mount point: the folder exists but holds no audio at all.
    std::fs::create_dir_all(&root).unwrap();
    let p = index(&lib, &[&root]);
    assert_eq!(p.offline, 1);
    assert_eq!(lib.lock().missing_count(None).unwrap(), 0);
    assert_eq!(lib.lock().track_count().unwrap(), 2);

    // Connected again: everything is there, nothing new.
    std::fs::remove_dir(&root).unwrap();
    std::fs::rename(&parked, &root).unwrap();
    let p = index(&lib, &[&root]);
    assert_eq!((p.offline, p.new, p.missing), (0, 0, 0));
    assert!(p.unchanged > 0);
}

#[test]
fn a_moved_file_keeps_its_track_cues_and_playlists() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("music");
    wav(&root.join("old/song.wav"), 1.0, 330.0);
    wav(&root.join("other.wav"), 2.0, 330.0);
    let lib = library(&[&root]);
    index(&lib, &[&root]);
    let id = lib.lock().track_by_path(&root.join("old/song.wav")).unwrap().unwrap().id;
    let pl = {
        let mut l = lib.lock();
        l.set_cues(id, &cues()).unwrap();
        let pl = l.create_playlist("Set").unwrap();
        l.add_to_playlist(pl, id).unwrap();
        pl
    };
    let before = lib.lock().track_count().unwrap();

    std::fs::create_dir_all(root.join("new")).unwrap();
    std::fs::rename(root.join("old/song.wav"), root.join("new/song.wav")).unwrap();
    let p = index(&lib, &[&root]);
    assert_eq!((p.relinked, p.new), (1, 0));
    let l = lib.lock();
    assert_eq!(l.track_count().unwrap(), before, "no duplicate");
    let row = l.track(id).unwrap().unwrap();
    assert!(Path::new(&row.path) == root.join("new/song.wav"));
    assert!(!row.missing);
    assert_eq!(l.cues(id).unwrap(), cues());
    let in_pl = l.query(&TrackQuery { playlist: Some(pl), ..Default::default() }).unwrap();
    assert_eq!(in_pl.iter().map(|r| r.id).collect::<Vec<_>>(), vec![id]);
}

#[test]
fn a_move_that_could_be_either_of_two_tracks_is_not_relinked() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("music");
    // Two copies of the same recording in different folders.
    wav(&root.join("a/song.wav"), 1.0, 330.0);
    wav(&root.join("b/song.wav"), 1.0, 330.0);
    let lib = library(&[&root]);
    index(&lib, &[&root]);
    let count = lib.lock().track_count().unwrap();

    std::fs::create_dir_all(root.join("c")).unwrap();
    std::fs::rename(root.join("a/song.wav"), root.join("c/song.wav")).unwrap();
    std::fs::remove_file(root.join("b/song.wav")).unwrap();
    let p = index(&lib, &[&root]);
    assert_eq!(p.relinked, 0);
    assert_eq!(p.new, 1);
    let l = lib.lock();
    assert!(l.track_count().unwrap() > count, "the new file is a track of its own");
    assert_eq!(l.missing_count(None).unwrap(), 2, "both old tracks stay, marked missing");
}

#[test]
fn unchanged_files_are_not_read_again_and_changed_ones_are() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("music");
    for i in 0..5 {
        wav(&root.join(format!("t{i}.wav")), 0.5 + i as f32 * 0.1, 220.0);
    }
    let lib = library(&[&root]);
    let first = index(&lib, &[&root]);
    assert_eq!(first.tags_read, first.seen);

    let again = index(&lib, &[&root]);
    assert_eq!(again.tags_read, 0);
    assert_eq!(again.unchanged, again.seen);
    assert_eq!((again.new, again.updated, again.missing), (0, 0, 0));

    // Analysed, then the file changes: tags are read again and the analysis is redone.
    let path = root.join("t0.wav");
    let id = lib.lock().track_by_path(&path).unwrap().unwrap().id;
    let a = djcraft_analysis::analyze_file(&path).unwrap();
    lib.lock().set_analysis(id, &a).unwrap();
    assert!(lib.lock().track(id).unwrap().unwrap().analyzed);
    wav(&path, 1.5, 220.0);
    let changed = index(&lib, &[&root]);
    assert_eq!((changed.updated, changed.tags_read), (1, 1));
    let row = lib.lock().track(id).unwrap().unwrap();
    assert!(!row.analyzed, "a changed file is analysed again");
    assert!(row.duration_secs > 1.0, "its duration comes from the new file");
}

#[test]
fn a_cancelled_scan_stops_and_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("music");
    for i in 0..40 {
        wav(&root.join(format!("t{i}.wav")), 0.2 + i as f32 * 0.01, 220.0);
    }
    let lib = std::sync::Arc::new(library(&[&root]));
    let (tx, rx) = crossbeam_channel::unbounded();
    let scanner = djcraft_library::Scanner::start(vec![root.clone()], lib.clone(), tx).unwrap();
    scanner.cancel();
    assert!(scanner.wait(std::time::Duration::from_secs(30)), "the scan thread ends");
    let finished = rx.try_iter().find_map(|e| match e {
        djcraft_library::ScanEvent::Finished { cancelled } => Some(cancelled),
        _ => None,
    });
    assert_eq!(finished, Some(true));
    // Nothing half-written: whatever was indexed is a whole track, and nothing is missing.
    assert_eq!(lib.lock().missing_count(None).unwrap(), 0);
}
