//! Library folders through the registry: missing tracks are kept, refused by loads and removed
//! only on request; folders report offline; folders are removed with or without their tracks;
//! the browser lists big collections whole and filters by subfolder.

use super::{empty, run, session, write_click_track};
use djcraft_library::tags::FileTags;
use djcraft_session::{commands, FileAccess};
use serde_json::json;
use std::path::Path;

fn folder(v: &serde_json::Value, path: &Path) -> serde_json::Value {
    v["folders"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| Path::new(f["path"].as_str().unwrap()) == path)
        .cloned()
        .unwrap()
}

#[test]
fn a_missing_file_is_kept_refused_and_removed_only_on_request() {
    let dir = tempfile::tempdir().unwrap();
    let away = tempfile::tempdir().unwrap();
    let music = dir.path().join("music");
    std::fs::create_dir_all(music.join("sub")).unwrap();
    write_click_track(&music.join("a.wav"), 120.0, 2);
    write_click_track(&music.join("sub/b.wav"), 125.0, 2);
    let mut s = session(FileAccess::Unconfined);
    run(&mut s, "library.scan", json!({"path": music}));
    let f = folder(&run(&mut s, "library.folders", empty()), &music);
    assert_eq!(
        (f["tracks"].as_u64(), f["missing"].as_u64(), f["status"].as_str()),
        (Some(2), Some(0), Some("online"))
    );

    std::fs::rename(music.join("a.wav"), away.path().join("a.wav")).unwrap();
    run(&mut s, "library.scan", empty());
    let state = run(&mut s, "library.state", empty());
    assert_eq!(state["track_count"], 2, "a missing file keeps its track");
    assert_eq!(state["missing"], 1);
    let gone = state["rows"].as_array().unwrap().iter().find(|r| r["missing"] == true).cloned().unwrap();

    // Loading it is refused with the reason; the deck stays as it was.
    let err =
        commands::execute(&mut s, "deck.load", &json!({"deck": 1, "track_id": gone["id"]})).unwrap_err();
    assert!(err.to_string().contains("missing"), "{err}");
    assert!(s.decks[0].library_id.is_none());

    let only = run(&mut s, "library.filter", json!({"missing": true}));
    assert_eq!(only["count"], 1);
    run(&mut s, "library.filter", json!({"missing": false}));

    let removed = run(&mut s, "library.missing.remove", empty());
    assert_eq!(removed["removed"], 1);
    assert_eq!(run(&mut s, "library.state", empty())["track_count"], 1);
}

#[test]
fn an_unavailable_folder_is_offline_and_its_tracks_stay() {
    let dir = tempfile::tempdir().unwrap();
    let music = dir.path().join("drive");
    std::fs::create_dir_all(&music).unwrap();
    write_click_track(&music.join("a.wav"), 120.0, 2);
    let mut s = session(FileAccess::Unconfined);
    run(&mut s, "library.scan", json!({"path": music}));
    std::fs::rename(&music, dir.path().join("unplugged")).unwrap();

    run(&mut s, "library.scan", empty());
    let v = run(&mut s, "library.folders", empty());
    let f = folder(&v, &music);
    assert_eq!(f["status"], "offline");
    assert_eq!((f["tracks"].as_u64(), f["missing"].as_u64()), (Some(1), Some(0)));
    let err = commands::execute(&mut s, "library.scan", &json!({"path": music})).unwrap_err();
    assert!(err.to_string().contains("not available"), "{err}");
}

#[test]
fn removing_a_folder_keeps_or_removes_its_tracks() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = (dir.path().join("a"), dir.path().join("b"));
    for d in [&a, &b] {
        std::fs::create_dir_all(d).unwrap();
        write_click_track(&d.join("t.wav"), 120.0, 2);
    }
    let mut s = session(FileAccess::Unconfined);
    run(&mut s, "library.scan", json!({"path": a}));
    run(&mut s, "library.scan", json!({"path": b}));
    let before = run(&mut s, "library.state", empty())["track_count"].as_u64().unwrap();

    let keep = run(&mut s, "library.root.remove", json!({"path": a.to_string_lossy(), "tracks": "keep"}));
    assert_eq!(keep["removed_tracks"], 0);
    assert_eq!(run(&mut s, "library.state", empty())["track_count"].as_u64().unwrap(), before);

    let gone = run(&mut s, "library.root.remove", json!({"path": b.to_string_lossy(), "tracks": "remove"}));
    assert_eq!(gone["removed_tracks"], 1);
    let state = run(&mut s, "library.state", empty());
    assert!(state["track_count"].as_u64().unwrap() < before);
    assert!(state["roots"].as_array().unwrap().is_empty());
    // A folder that is not in the library is refused.
    assert!(commands::execute(&mut s, "library.root.remove", &json!({"path": "/not/a/folder"})).is_err());
}

#[test]
fn the_browser_lists_more_than_five_thousand_tracks_and_filters_by_subfolder() {
    let mut s = session(FileAccess::Unconfined);
    let root = std::env::temp_dir().join("djcraft-big-library");
    {
        let mut lib = s.library.lock();
        lib.add_root(&root).unwrap();
        for i in 0..6_000 {
            let tags = FileTags { title: format!("T{i}"), ..Default::default() };
            let sub = if i % 3 == 0 { "house" } else { "techno" };
            lib.upsert_track(&root.join(sub).join(format!("{i}.mp3")), &tags, 1, 1).unwrap();
        }
    }
    s.browser.dirty = true;
    let state = run(&mut s, "library.state", empty());
    assert!(state["row_count"].as_u64().unwrap() > 5_000);
    assert_eq!(state["matching"], state["row_count"]);

    let v = run(&mut s, "library.folders", json!({"tree": true}));
    let subs = folder(&v, &root)["subfolders"].as_array().unwrap().clone();
    let house = subs.iter().find(|n| n["name"] == "house").unwrap();
    let shown = run(&mut s, "library.filter", json!({"folder": house["path"]}));
    assert_eq!(shown["count"], house["tracks"]);
    assert!(shown["count"].as_u64().unwrap() < 6_000);
}
