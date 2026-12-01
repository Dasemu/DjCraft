//! Representative commands driven end to end through an offline session.

use crate::{run, session, wav_peak, write_click_track};
use djcraft_session::FileAccess;
use serde_json::json;

fn loaded_session(dir: &std::path::Path) -> djcraft_session::Session {
    let file = dir.join("click.wav");
    write_click_track(&file, 120.0, 12);
    let mut s = session(FileAccess::Unconfined);
    let out = run(&mut s, "deck.load", json!({"deck": 1, "path": file}));
    assert_eq!(out["loading"], false);
    s
}

#[test]
fn play_advances_the_position() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = loaded_session(dir.path());
    let before = run(&mut s, "deck.state", json!({"deck": "A"}))["position_secs"].as_f64().unwrap();
    run(&mut s, "deck.play", json!({"deck": 1, "state": "play"}));
    run(&mut s, "session.advance", json!({"seconds": 1.0}));
    let st = run(&mut s, "deck.state", json!({"deck": 1}));
    assert_eq!(st["playing"], true);
    assert!(st["position_secs"].as_f64().unwrap() > before + 0.5, "{st}");
    // Pause stops it.
    run(&mut s, "deck.play", json!({"deck": 1, "state": "pause"}));
    let p1 = run(&mut s, "deck.state", json!({"deck": 1}))["position_secs"].as_f64().unwrap();
    run(&mut s, "session.advance", json!({"seconds": 0.5}));
    let p2 = run(&mut s, "deck.state", json!({"deck": 1}))["position_secs"].as_f64().unwrap();
    assert!((p2 - p1).abs() < 0.01);
}

#[test]
fn eq_and_crossfader_change_the_session_and_the_sound() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = loaded_session(dir.path());
    run(&mut s, "mixer.channel.eq.set", json!({"deck": 1, "band": "low", "db": -60}));
    assert!(s.decks[0].eq[0] < -50.0);
    let state = run(&mut s, "deck.state", json!({"deck": 1}));
    assert!(state["eq_db"]["low"].as_f64().unwrap() < -50.0);

    // Deck A is on the left of the crossfader: audible at 0, silent at 1.
    run(&mut s, "mixer.channel.eq.set", json!({"deck": 1, "band": "low", "db": 0}));
    run(&mut s, "deck.play", json!({"deck": 1}));
    run(&mut s, "mixer.crossfader.set", json!({"value": 0.0}));
    let left = dir.path().join("left.wav");
    run(&mut s, "render.start", json!({"path": left}));
    run(&mut s, "session.advance", json!({"seconds": 1.0}));
    run(&mut s, "render.stop", json!({}));
    run(&mut s, "mixer.crossfader.set", json!({"value": 1.0}));
    run(&mut s, "session.advance", json!({"seconds": 0.5})); // let the fader settle
    let right = dir.path().join("right.wav");
    run(&mut s, "render.start", json!({"path": right}));
    run(&mut s, "session.advance", json!({"seconds": 1.0}));
    let summary = run(&mut s, "render.stop", json!({}));
    assert!(summary["frames"].as_u64().unwrap() > 0);
    let (l, r) = (wav_peak(&left), wav_peak(&right));
    assert!(l > 0.05, "rendered mix is silent: {l}");
    assert!(r < l * 0.1, "crossfader did not cut deck A: {l} vs {r}");
}

#[test]
fn auto_loop_holds_the_playhead_inside_the_loop() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = loaded_session(dir.path());
    run(&mut s, "deck.play", json!({"deck": 1}));
    run(&mut s, "session.advance", json!({"seconds": 1.0}));
    run(&mut s, "deck.loop.auto", json!({"deck": 1, "beats": 2}));
    run(&mut s, "session.advance", json!({"seconds": 4.0}));
    let st = run(&mut s, "deck.state", json!({"deck": 1}));
    assert_eq!(st["loop"]["active"], true, "{st}");
    let (start, end, pos) = (
        st["loop"]["start_secs"].as_f64().unwrap(),
        st["loop"]["end_secs"].as_f64().unwrap(),
        st["position_secs"].as_f64().unwrap(),
    );
    assert!(end > start);
    assert!(pos >= start - 0.01 && pos <= end + 0.01, "{pos} outside {start}..{end}");
    // Four seconds of play would have left a one-second loop far behind.
    assert!(pos < 4.0);
}

#[test]
fn fx_toggle_and_library_search_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = session(FileAccess::Unconfined);
    let fx = run(&mut s, "fx.slot.enable", json!({"target": "master", "slot": 2}));
    assert_eq!(fx["enabled"], true);
    let fx = run(&mut s, "fx.slot.enable", json!({"target": "master", "slot": 2}));
    assert_eq!(fx["enabled"], false);

    let music = dir.path().join("music");
    std::fs::create_dir(&music).unwrap();
    write_click_track(&music.join("Night Drive.wav"), 124.0, 4);
    let scan = run(&mut s, "library.scan", json!({"path": music}));
    assert_eq!(scan["finished"], true);
    let found = run(&mut s, "library.search", json!({"text": "Night"}));
    assert_eq!(found["count"], 1);
    let id = found["rows"][0]["id"].as_i64().unwrap();
    run(&mut s, "deck.load", json!({"deck": 2, "track_id": id}));
    assert_eq!(s.decks[1].library_id, Some(id));
    run(&mut s, "queue.add", json!({"track_id": id}));
    assert_eq!(run(&mut s, "queue.list", json!({}))["rows"].as_array().unwrap().len(), 1);
}

#[test]
fn every_command_is_listed_with_a_unique_id() {
    let s = session(FileAccess::Unconfined);
    let list = djcraft_session::commands::list(&s);
    let mut ids: Vec<&str> = list.iter().map(|c| c["id"].as_str().unwrap()).collect();
    let n = ids.len();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), n);
    // Live-only and offline-only commands say why they are disabled.
    let rec = list.iter().find(|c| c["id"] == "record.toggle").unwrap();
    assert_eq!(rec["enabled"], false);
    assert!(rec["disabled_reason"].is_string());
}

#[test]
fn stems_separate_offline_and_the_presets_change_the_sound() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = loaded_session(dir.path());
    let st = run(&mut s, "deck.stem.state", json!({"deck": 1}));
    assert_eq!(st["available"], true, "an offline session separates on load: {st}");
    assert_eq!(st["status"], "ready");

    let render = |s: &mut djcraft_session::Session, name: &str| {
        let path = dir.path().join(name);
        run(s, "deck.play", json!({"deck": 1, "state": "pause"}));
        run(s, "deck.seek", json!({"deck": 1, "seconds": 2.0}));
        run(s, "render.start", json!({"path": path}));
        run(s, "deck.play", json!({"deck": 1, "state": "play"}));
        run(s, "session.advance", json!({"seconds": 1.0}));
        run(s, "render.stop", json!({}));
        let mut r = hound::WavReader::open(&path).unwrap();
        r.samples::<f32>().map(|x| f64::from(x.unwrap()).powi(2)).sum::<f64>()
    };
    let full = render(&mut s, "full.wav");
    // Acapella of a click track: the clicks are percussive, so far less is left.
    let st = run(&mut s, "deck.stem.acapella", json!({"deck": 1}));
    assert_eq!(st["acapella"], true);
    assert_eq!(st["stems"]["drums"]["audible"], false);
    let acapella = render(&mut s, "acapella.wav");
    assert!(acapella < full * 0.3, "acapella energy {acapella} vs full {full}");
    // Pressing it again returns to the full mix.
    run(&mut s, "deck.stem.acapella", json!({"deck": 1}));
    assert!(s.decks[0].stems.mute.iter().all(|m| !m));

    // Gain, mute and solo reach the session state and the deck dump.
    run(&mut s, "deck.stem.gain", json!({"deck": 1, "stem": "bass", "value": 0.25}));
    run(&mut s, "deck.stem.gain", json!({"deck": 1, "stem": "bass", "delta": 0.5}));
    run(&mut s, "deck.stem.solo", json!({"deck": 1, "stem": "vocals"}));
    let deck = run(&mut s, "deck.state", json!({"deck": 1}));
    assert!((deck["stems"]["stems"]["bass"]["gain"].as_f64().unwrap() - 0.75).abs() < 1e-6, "{deck}");
    assert_eq!(deck["stems"]["stems"]["vocals"]["solo"], true);
    assert_eq!(deck["stems"]["stems"]["other"]["audible"], false);
}
