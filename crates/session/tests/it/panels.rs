//! The commands behind the panels: whatever a panel control does, a command does the same.

use crate::{empty, run, session, write_click_track};
use djcraft_session::{commands, FileAccess};
use serde_json::{json, Value};

fn err(s: &mut djcraft_session::Session, id: &str, params: Value) -> String {
    match commands::execute(s, id, &params) {
        Ok(v) => panic!("{id} {params} should have failed: {v}"),
        Err(e) => e.to_string(),
    }
}

/// A session whose library holds two tracks.
fn with_tracks() -> (djcraft_session::Session, tempfile::TempDir, Vec<i64>) {
    let dir = tempfile::tempdir().unwrap();
    let music = dir.path().join("music");
    std::fs::create_dir(&music).unwrap();
    write_click_track(&music.join("Alpha.wav"), 120.0, 3);
    write_click_track(&music.join("Bravo.wav"), 128.0, 3);
    let mut s = session(FileAccess::Unconfined);
    run(&mut s, "library.scan", json!({"path": music}));
    let rows = run(&mut s, "library.search", json!({}));
    let ids = rows["rows"].as_array().unwrap().iter().map(|r| r["id"].as_i64().unwrap()).collect();
    (s, dir, ids)
}

#[test]
fn settings_change_by_name_and_are_checked() {
    let mut s = session(FileAccess::Unconfined);
    run(&mut s, "settings.set", json!({"key": "tempo_range", "value": 16}));
    assert_eq!(s.config.tempo_range, 16.0);
    assert_eq!(run(&mut s, "settings.get", json!({"key": "tempo_range"})), json!(16.0));
    // Timecode settings have one path, deck.dvs.configure.
    run(&mut s, "deck.dvs.configure", json!({"deck": 2, "rpm": "45"}));
    assert!(s.config.dvs.deck(1).rpm45);
    run(&mut s, "settings.set", json!({"key": "automix.length", "value": 8}));
    assert_eq!(s.config.automix.length, 8.0);

    // Out of range, the wrong type, unknown, and owned by another command: refused, unchanged.
    for (key, value) in [
        ("tempo_range", json!(7)),
        ("ui_scale", json!(3.0)),
        ("decks", json!(3)),
        ("audio.sample_rate", json!("fast")),
        ("limiter", json!("yes")),
        ("no.such.key", json!(1)),
        ("broadcast.host", json!("x")),
        ("dvs.decks.1.rpm45", json!(false)),
        ("theme", json!("club")),
        ("midi_device", json!("x")),
        ("video.caption", json!(false)),
    ] {
        err(&mut s, "settings.set", json!({"key": key, "value": value}));
    }
    assert_eq!(s.config.tempo_range, 16.0);
    assert!(s.config.limiter);
}

#[test]
fn the_broadcast_password_is_never_read_back() {
    let mut s = session(FileAccess::Unconfined);
    run(&mut s, "broadcast.configure", json!({"password": "hunter2"}));
    assert_eq!(s.config.broadcast.password, "hunter2");
    let all = run(&mut s, "settings.get", empty()).to_string();
    assert!(!all.contains("hunter2"));
    assert!(!run(&mut s, "settings.get", json!({"key": "broadcast.password"}))
        .to_string()
        .contains("hunter2"));
}

#[test]
fn playlists_filters_and_the_browser_follow_the_commands() {
    let (mut s, _dir, ids) = with_tracks();
    assert_eq!(ids.len(), 2);
    let made = run(&mut s, "library.playlist.create", json!({"name": "Warm up"}));
    let pl = made["playlist"].as_i64().unwrap();
    assert_eq!(s.browser.query.playlist, Some(pl));
    run(&mut s, "library.playlist.add", json!({"playlist": pl, "track_id": ids[0]}));
    s.refresh_browser();
    assert_eq!(s.browser.rows.len(), 1, "the browser lists the playlist's tracks");
    run(&mut s, "library.playlist.rename", json!({"playlist": pl, "name": "Opening"}));
    s.refresh_browser();
    assert!(s.browser.playlists.iter().any(|p| p.name == "Opening"));
    let all = run(&mut s, "library.filter", json!({"playlist": 0}));
    assert_eq!(all["count"], 2);
    run(&mut s, "library.sort", json!({"by": "bpm", "descending": true}));
    assert!(s.browser.rows[0].bpm >= s.browser.rows[1].bpm, "descending by tempo");
    run(&mut s, "library.sort", json!({"by": "bpm"}));
    assert!(s.browser.rows[0].bpm <= s.browser.rows[1].bpm, "ascending by tempo");
    run(&mut s, "library.select", json!({"index": 2}));
    assert_eq!(s.browser.selected, Some(1));
    err(&mut s, "library.select", json!({"index": 3}));
    run(&mut s, "library.rating.set", json!({"track_id": ids[0], "rating": 4}));
    run(&mut s, "library.playlist.remove", json!({"playlist": pl, "track_id": ids[0]}));
    run(&mut s, "library.playlist.delete", json!({"playlist": pl}));
    assert_eq!(s.browser.query.playlist, None);
    err(&mut s, "library.playlist.create", json!({"name": "  "}));
    let tab = run(&mut s, "library.tab", json!({"tab": "queue"}));
    assert_eq!(tab["tab"], "queue");
}

#[test]
fn a_smart_playlist_is_saved_selected_and_deleted_by_command() {
    let (mut s, _dir, _ids) = with_tracks();
    let definition =
        json!({"match_all": true, "rules": [], "sort": "Title", "descending": false, "limit": null});
    let saved = run(&mut s, "library.smart.save", json!({"name": "Everything", "definition": definition}));
    let id = saved["smart"].as_i64().unwrap();
    assert_eq!(s.browser.smart_selected, Some(id));
    s.refresh_browser();
    assert_eq!(s.browser.smart_lists.len(), 1);
    assert!(!s.browser.rows.is_empty(), "the smart playlist feeds the table");
    err(&mut s, "library.smart.save", json!({"name": "x", "definition": 5}));
    run(&mut s, "library.smart.delete", json!({"id": id}));
    s.refresh_browser();
    assert!(s.browser.smart_lists.is_empty() && s.browser.smart_selected.is_none());
}

#[test]
fn exporting_a_playlist_obeys_the_write_roots() {
    let (mut s, dir, ids) = with_tracks();
    let pl = run(&mut s, "library.playlist.create", json!({"name": "Set"}))["playlist"].as_i64().unwrap();
    run(&mut s, "library.playlist.add", json!({"playlist": pl, "track_id": ids[0]}));
    s.refresh_browser();
    let out = dir.path().join("out");
    std::fs::create_dir(&out).unwrap();
    s.access = FileAccess::roots(&[dir.path().join("music")], std::slice::from_ref(&out)).unwrap();
    err(&mut s, "library.export", json!({"playlist": pl, "path": dir.path().join("set.m3u8")}));
    assert!(!dir.path().join("set.m3u8").exists());
    run(&mut s, "library.export", json!({"playlist": pl, "path": out.join("set.m3u8")}));
    assert!(std::fs::read_to_string(out.join("set.m3u8")).unwrap().contains("Alpha"));
}

#[test]
fn deck_panel_commands_change_the_deck() {
    let mut s = session(FileAccess::Unconfined);
    run(&mut s, "deck.view", json!({"deck": 2, "fx": false, "grid": true, "zoom_secs": 20}));
    assert!(!s.decks[1].show_fx && s.decks[1].perf.show_grid);
    assert_eq!(s.decks[1].zoom_secs, 20.0);
    run(&mut s, "deck.hot_cue.style", json!({"deck": 1, "index": 3, "label": "Drop", "color": 0x336699}));
    assert_eq!(s.decks[0].perf.cue_label(2), "Drop");
    assert_eq!(s.decks[0].perf.cue_meta[2].color, Some(0x336699));
    run(&mut s, "deck.hot_cue.style", json!({"deck": 1, "index": 3, "default_color": true}));
    assert_eq!(s.decks[0].perf.cue_meta[2].color, None);
    err(&mut s, "deck.hot_cue.style", json!({"deck": 1, "index": 3, "label": "x".repeat(40)}));
    // A saved loop slot must hold a loop before it can be labelled.
    err(&mut s, "deck.saved_loop.label", json!({"deck": 1, "index": 1, "label": "A"}));
    s.decks[0].perf.saved_loops[0] =
        Some(djcraft_library::model::SavedLoop { start_secs: 1.0, end_secs: 3.0, label: String::new() });
    run(&mut s, "deck.saved_loop.label", json!({"deck": 1, "index": 1, "label": "Verse"}));
    assert_eq!(s.decks[0].perf.saved_loops[0].as_ref().map(|l| l.label.as_str()), Some("Verse"));
    run(&mut s, "deck.saved_loop.delete", json!({"deck": 1, "index": 1}));
    assert!(s.decks[0].perf.saved_loops[0].is_none());
    for (id, params) in [
        ("deck.scratch", json!({"deck": 1, "velocity": -2.5})),
        ("deck.nudge", json!({"deck": 1, "rate": 1.2})),
        ("deck.nudge", json!({"deck": 1, "rate": 1.0})),
        ("deck.seek.relative", json!({"deck": 1, "seconds": -1})),
        ("deck.dvs_mode.set", json!({"deck": 1, "mode": "relative"})),
    ] {
        run(&mut s, id, params);
    }
    err(&mut s, "deck.nudge", json!({"deck": 1, "rate": 9}));
    // Grid edits need a loaded track (tests/it/grid.rs drives them on one); an empty deck refuses.
    for (id, params) in [
        ("deck.grid.tap", json!({"deck": 1})),
        ("deck.grid.scale", json!({"deck": 1, "factor": "double"})),
        ("deck.grid.first_beat_here", json!({"deck": 1})),
        ("deck.grid.shift", json!({"deck": 1, "ms": 5})),
        ("deck.grid.bpm.adjust", json!({"deck": 1, "delta": 0.1})),
    ] {
        err(&mut s, id, params);
    }
}

#[test]
fn a_nudge_is_released_by_rate_one_unless_a_bend_button_holds_it() {
    let mut s = session(FileAccess::Unconfined);
    run(&mut s, "deck.nudge", json!({"deck": 1, "rate": 1.3}));
    assert!(s.decks[0].jog_last_time.is_some());
    run(&mut s, "deck.nudge", json!({"deck": 1, "rate": 1.0}));
    assert!(s.decks[0].jog_last_time.is_none());
}

#[test]
fn mixer_and_sampler_panel_commands() {
    let mut s = session(FileAccess::Unconfined);
    run(&mut s, "mixer.crossfader_curve.set", json!({"curve": "sharp"}));
    assert_eq!(s.config.crossfader_curve, "sharp");
    err(&mut s, "mixer.crossfader_curve.set", json!({"curve": "wavy"}));
    run(&mut s, "mixer.clip.reset", empty());
    run(&mut s, "sampler.pad.loop", json!({"pad": 3}));
    assert!(s.pads[2].looped);
    run(&mut s, "sampler.pad.loop", json!({"pad": 3, "on": false}));
    assert!(!s.pads[2].looped);
    run(&mut s, "sampler.pad.volume", json!({"pad": 3, "value": 0.25}));
    assert!((s.pads[2].volume - 0.25).abs() < 1e-6);
}

#[test]
fn the_queue_can_be_reordered_by_command() {
    let (mut s, _dir, ids) = with_tracks();
    run(&mut s, "queue.add", json!({"track_id": ids[0]}));
    run(&mut s, "queue.add", json!({"track_id": ids[1]}));
    run(&mut s, "queue.move", json!({"from": 1, "to": 1_000_000}));
    let order: Vec<i64> = run(&mut s, "queue.list", empty())["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_i64().unwrap())
        .collect();
    assert_eq!(order, vec![ids[1], ids[0]], "moved to the end");
    run(&mut s, "queue.insert", json!({"index": 1, "track_id": ids[0]}));
    assert_eq!(s.queue.rows.len(), 3);
    err(&mut s, "queue.insert", json!({"index": 1, "track_id": 987_654}));
}

#[test]
fn nothing_the_panels_run_leaks_through_a_refusing_access() {
    let (mut s, dir, _ids) = with_tracks();
    s.access = FileAccess::Refused("test".into());
    for (id, params) in [
        ("library.export", json!({"smart": 1, "path": dir.path().join("x.m3u8")})),
        ("fx.plugin.scan", json!({})),
        ("fx.plugin.folder.remove", json!({"index": 1})),
        ("stems.cache.clear", json!({})),
    ] {
        err(&mut s, id, params);
    }
    // Settings and library edits touch no path, so they still work.
    run(&mut s, "settings.set", json!({"key": "tempo_range", "value": 6}));
}
