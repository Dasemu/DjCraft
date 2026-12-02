//! The folder tree, folder filters, removing folders and missing tracks, and large libraries.

use super::{library, text};
use djcraft_library::tags::FileTags;
use djcraft_library::{Library, TrackQuery};
use std::path::Path;

fn add(lib: &mut Library, path: &Path) -> i64 {
    let tags = FileTags { title: text(path), ..Default::default() };
    lib.upsert_track(path, &tags, 1, 1).unwrap().0
}

#[test]
fn folder_tree_and_filter_come_from_the_paths() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("music");
    let lib = library(&[&root]);
    let mut l = lib.lock();
    add(&mut l, &root.join("house/a.mp3"));
    add(&mut l, &root.join("house/deep/b.mp3"));
    add(&mut l, &root.join("techno/c.mp3"));
    add(&mut l, &root.join("d.mp3"));
    // A sibling whose name starts like a subfolder's.
    add(&mut l, &root.join("house-old/e.mp3"));
    add(&mut l, &dir.path().join("elsewhere/f.mp3"));

    let (tree, truncated) = l.folder_tree(&text(&root), 100).unwrap();
    assert!(!truncated);
    let find = |name: &str| tree.iter().find(|n| n.name == name).unwrap();
    assert_eq!(find("house").tracks, 2);
    assert_eq!(find("deep").tracks, 1);
    assert!(find("deep").depth > find("house").depth);
    assert!(Path::new(&find("deep").path) == root.join("house/deep"));
    assert!(tree.iter().all(|n| n.name != "elsewhere"));
    // Depth first: a folder's subfolders follow it.
    let pos = |name: &str| tree.iter().position(|n| n.name == name).unwrap();
    assert_eq!(pos("deep"), pos("house") + 1);

    let house =
        l.query(&TrackQuery { folder: Some(find("house").path.clone()), ..Default::default() }).unwrap();
    assert_eq!(house.len(), 2);
    let all = l.query(&TrackQuery { folder: Some(text(&root)), ..Default::default() }).unwrap();
    assert_eq!(all.len(), 5);
}

#[test]
fn removing_a_folder_keeps_or_removes_its_tracks_as_asked() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = (dir.path().join("a"), dir.path().join("b"));
    let lib = library(&[&a, &b]);
    let mut l = lib.lock();
    let kept = add(&mut l, &a.join("1.mp3"));
    add(&mut l, &b.join("2.mp3"));
    add(&mut l, &b.join("sub/3.mp3"));

    assert_eq!(l.remove_root_with_tracks(&text(&a), false).unwrap(), 0);
    assert!(l.track(kept).unwrap().is_some());
    assert_eq!(l.roots().unwrap().len(), 1);

    assert_eq!(l.remove_root_with_tracks(&text(&b), true).unwrap(), 2);
    assert!(l.roots().unwrap().is_empty());
    assert_eq!(l.track_count().unwrap(), 1);
}

#[test]
fn only_an_explicit_request_deletes_missing_tracks() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = (dir.path().join("a"), dir.path().join("b"));
    let lib = library(&[&a, &b]);
    let mut l = lib.lock();
    let x = add(&mut l, &a.join("x.mp3"));
    let y = add(&mut l, &b.join("y.mp3"));
    add(&mut l, &b.join("z.mp3"));
    l.set_missing(x, true).unwrap();
    l.set_missing(y, true).unwrap();
    let stats = l.folder_stats().unwrap();
    assert!(stats.iter().all(|s| s.missing == 1));
    assert_eq!(l.remove_missing_tracks(Some(&text(&b))).unwrap(), 1);
    assert!(l.track(x).unwrap().is_some(), "outside the folder");
    assert_eq!(l.remove_missing_tracks(None).unwrap(), 1);
    assert_eq!(l.track_count().unwrap(), 1);
}

#[test]
fn the_browser_lists_a_large_collection_whole() {
    let mut l = Library::open_in_memory().unwrap();
    let n = 12_000;
    for i in 0..n {
        let tags = FileTags {
            title: format!("Track {i}"),
            artist: format!("Artist {}", i % 97),
            ..Default::default()
        };
        l.upsert_track(Path::new(&format!("/m/{i}.mp3")), &tags, 1, 1).unwrap();
    }
    let q = TrackQuery::default();
    let rows = l.query(&q).unwrap();
    assert_eq!(rows.len(), n);
    assert_eq!(l.query_count(&q).unwrap(), n as u64);
    // A cap below the collection still says how many match in all.
    let capped = TrackQuery { limit: 100, ..Default::default() };
    assert!(l.query(&capped).unwrap().len() < l.query_count(&capped).unwrap() as usize);
}
