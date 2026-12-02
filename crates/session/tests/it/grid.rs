//! Beat grid commands: edits, re-analysis and persistence, driven through the registry.

use crate::{run, session, write_click_track};
use djcraft_session::{commands, FileAccess, Session};
use serde_json::{json, Value};
use std::path::Path;

/// Clicks on the beats of 120 BPM that switch to 100 BPM at `change` seconds.
fn write_step_track(path: &Path, change: f64, secs: u32) {
    let rate = 44_100u32;
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(path, spec).unwrap();
    let mut beats = vec![0.25];
    while *beats.last().unwrap() < f64::from(secs) {
        let b = *beats.last().unwrap();
        beats.push(b + if b < change { 0.5 } else { 0.6 });
    }
    let mut next = 0;
    for i in 0..rate * secs {
        let t = f64::from(i) / f64::from(rate);
        while next + 1 < beats.len() && beats[next + 1] <= t {
            next += 1;
        }
        let since = t - beats[next];
        let click = if (0.0..0.007).contains(&since) { 0.8 * (1.0 - since / 0.007) } else { 0.0 };
        let v = click * (t * 2000.0 * std::f64::consts::TAU).sin()
            + 0.1 * (t * 110.0 * std::f64::consts::TAU).sin();
        let v = (v * 30_000.0) as i16;
        w.write_sample(v).unwrap();
        w.write_sample(v).unwrap();
    }
    w.finalize().unwrap();
}

fn grid(s: &mut Session) -> Value {
    run(s, "deck.grid.get", json!({"deck": 1}))
}

fn anchors(g: &Value) -> usize {
    g["anchors"].as_array().map_or(0, Vec::len)
}

fn library_session(dir: &Path, file: &Path) -> Session {
    let mut s = session(FileAccess::Unconfined);
    run(&mut s, "library.scan", json!({"path": dir}));
    run(&mut s, "deck.load", json!({"deck": 1, "path": file}));
    assert!(s.decks[0].library_id.is_some());
    s
}

#[test]
fn anchors_can_be_added_moved_retimed_and_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("click.wav");
    write_click_track(&file, 120.0, 30);
    let mut s = library_session(dir.path(), &file);
    let g = grid(&mut s);
    assert_eq!(g["variable"], false);
    assert!((g["local_bpm"].as_f64().unwrap() - 120.0).abs() < 0.5, "{g}");
    // A single anchor cannot be deleted.
    assert!(commands::execute(&mut s, "deck.grid.anchor.delete", &json!({"deck": 1})).is_err());

    // Pin a beat 30 ms after the grid's 21st beat: the grid bends.
    let beat20 = s.deck_grid(0).unwrap().secs_of_beat(20.0);
    run(&mut s, "deck.seek", json!({"deck": 1, "seconds": beat20 + 0.03}));
    let g = run(&mut s, "deck.grid.anchor.add", json!({"deck": 1}));
    assert_eq!(g["variable"], true);
    assert_eq!(anchors(&g), 2);
    let before = s.deck_grid(0).unwrap().bpm_at(1.0);
    assert!(before < 120.0, "the segment before the new anchor slows down: {before}");
    // Adding it again at the same place is refused with a reason.
    let err = commands::execute(&mut s, "deck.grid.anchor.add", &json!({"deck": 1})).unwrap_err();
    assert!(err.to_string().contains("anchor"), "{err}");

    // Move it back by 30 ms: the first segment is at 120 again.
    run(&mut s, "deck.grid.anchor.move", json!({"deck": 1, "index": 2, "ms": -30}));
    assert!((s.deck_grid(0).unwrap().bpm_at(1.0) - before).abs() > 0.1);
    // The last segment takes a typed tempo exactly.
    run(&mut s, "deck.seek", json!({"deck": 1, "seconds": 20.0}));
    run(&mut s, "deck.grid.bpm.set", json!({"deck": 1, "bpm": 121.5}));
    let g = grid(&mut s);
    assert!((g["local_bpm"].as_f64().unwrap() - 121.5).abs() < 1e-9, "{g}");
    // The engine plays the same grid.
    run(&mut s, "session.advance", json!({"seconds": 0.05}));
    let st = run(&mut s, "deck.state", json!({"deck": 1}));
    assert!((st["track_bpm"].as_f64().unwrap() - 121.5).abs() < 0.01, "{st}");

    // Ejecting saves the variable grid; loading again restores it.
    run(&mut s, "deck.eject", json!({"deck": 1}));
    let id = s.library.lock().track_by_path(&file).unwrap().unwrap().id;
    let stored = s.library.lock().tempo_map(id).unwrap();
    assert!(stored.as_ref().is_some_and(|m| m.is_variable()), "{stored:?}");
    run(&mut s, "deck.load", json!({"deck": 1, "path": file}));
    assert_eq!(anchors(&grid(&mut s)), 2);
    assert_eq!(s.deck_grid(0).map(|m| (**m).clone()), stored);

    // Delete the anchor nearest the playhead, then re-analyse as steady.
    run(&mut s, "deck.seek", json!({"deck": 1, "seconds": beat20}));
    let g = run(&mut s, "deck.grid.anchor.delete", json!({"deck": 1}));
    assert_eq!(anchors(&g), 1);
    let g = run(&mut s, "deck.grid.reanalyze", json!({"deck": 1, "mode": "steady"}));
    assert_eq!(g["variable"], false);
    assert!((g["local_bpm"].as_f64().unwrap() - 120.0).abs() < 0.5);
}

#[test]
fn steady_grid_edits_and_tap_work_headless() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("click.wav");
    write_click_track(&file, 120.0, 10);
    let mut s = session(FileAccess::Unconfined);
    run(&mut s, "deck.load", json!({"deck": 1, "path": file}));
    run(&mut s, "deck.grid.scale", json!({"deck": 1, "factor": "halve"}));
    assert!((s.deck_grid(0).unwrap().bpm_at(0.0) - 60.0).abs() < 0.3);
    run(&mut s, "deck.grid.scale", json!({"deck": 1, "factor": "double"}));
    let a0 = s.deck_grid(0).unwrap().first_anchor_secs();
    run(&mut s, "deck.grid.shift", json!({"deck": 1, "ms": 5}));
    assert!((s.deck_grid(0).unwrap().first_anchor_secs() - a0 - 0.005).abs() < 1e-9);
    run(&mut s, "deck.seek", json!({"deck": 1, "seconds": 3.3}));
    run(&mut s, "deck.grid.first_beat_here", json!({"deck": 1}));
    assert!(
        (s.deck_grid(0).unwrap().first_anchor_secs() - 3.3).abs() < 0.001,
        "{}",
        s.deck_grid(0).unwrap().first_anchor_secs()
    );
    let bpm = s.deck_grid(0).unwrap().bpm_at(0.0);
    run(&mut s, "deck.grid.bpm.adjust", json!({"deck": 1, "delta": 0.1}));
    assert!((s.deck_grid(0).unwrap().bpm_at(0.0) - bpm - 0.1).abs() < 1e-3);
    // Taps answer with the tap count until there is a tempo.
    let first = run(&mut s, "deck.grid.tap", json!({"deck": 1}));
    assert_eq!(first["taps"], 1);
    // Nothing loaded: refused, not faked.
    let err = commands::execute(&mut s, "deck.grid.shift", &json!({"deck": 2, "ms": 5})).unwrap_err();
    assert!(err.to_string().contains("no track"), "{err}");
}

#[test]
fn a_tempo_change_loads_as_a_variable_grid() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("step.wav");
    write_step_track(&file, 20.0, 40);
    let mut s = library_session(dir.path(), &file);
    let g = grid(&mut s);
    assert_eq!(g["variable"], true, "{g}");
    let map = s.deck_grid(0).unwrap().clone();
    assert!((map.bpm_at(10.0) - 120.0).abs() < 1.0 && (map.bpm_at(30.0) - 100.0).abs() < 1.0, "{g}");
    // The library shows one number: the dominant tempo.
    let row = s.library.lock().track_by_path(&file).unwrap().unwrap();
    let bpm = row.bpm.unwrap();
    assert!((bpm - 100.0).abs() < 1.0 || (bpm - 120.0).abs() < 1.0, "library bpm {bpm}");
    // A 4-beat loop in the slower part spans 2.4 s, not 2.0 s.
    let b = map.beat_at(30.0).ceil();
    run(&mut s, "deck.seek", json!({"deck": 1, "seconds": map.secs_of_beat(b)}));
    run(&mut s, "deck.loop.auto", json!({"deck": 1, "beats": 4}));
    let st = run(&mut s, "deck.state", json!({"deck": 1}));
    let len = st["loop"]["end_secs"].as_f64().unwrap() - st["loop"]["start_secs"].as_f64().unwrap();
    assert!((len - 2.4).abs() < 0.03, "loop of {len} s");
    // Re-analysing as variable keeps it variable; as steady makes one anchor.
    assert_eq!(run(&mut s, "deck.grid.reanalyze", json!({"deck": 1, "mode": "variable"}))["variable"], true);
    assert_eq!(run(&mut s, "deck.grid.reanalyze", json!({"deck": 1, "mode": "steady"}))["variable"], false);
}

#[test]
fn bar_commands_edit_persist_and_report_the_bar_position() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("click.wav");
    write_click_track(&file, 120.0, 20);
    let mut s = library_session(dir.path(), &file);
    // An unaccented click track: the bar position is a guess, and says so.
    let g = grid(&mut s);
    assert_eq!(g["bars"]["guessed"], true, "{g}");
    assert_eq!(g["bars"]["beats_per_bar"], 4);

    // "Beat 1 here": the beat nearest the playhead becomes the downbeat, by hand.
    let first = s.deck_grid(0).unwrap().first_anchor_secs();
    run(&mut s, "deck.seek", json!({"deck": 1, "seconds": first + 1.5 + 0.02})); // beat number 3
    let g = run(&mut s, "deck.grid.downbeat", json!({"deck": 1}));
    assert_eq!(g["bars"]["guessed"], false);
    assert_eq!(g["bars"]["source"], "manual");
    assert_eq!(g["bars"]["beat_in_bar"], 1, "{g}");
    assert!(s.deck_grid(0).unwrap().is_downbeat(3));
    // Doing it again changes nothing and says so.
    let err = commands::execute(&mut s, "deck.grid.downbeat", &json!({"deck": 1})).unwrap_err();
    assert!(err.to_string().contains("already"), "{err}");

    // Shift the bar lines one beat later, and set three beats to the bar.
    run(&mut s, "deck.grid.bar_shift", json!({"deck": 1, "beats": 1}));
    assert!(s.deck_grid(0).unwrap().is_downbeat(4) && !s.deck_grid(0).unwrap().is_downbeat(3));
    let g = run(&mut s, "deck.grid.beats_per_bar", json!({"deck": 1, "beats": 3}));
    assert_eq!(g["bars"]["beats_per_bar"], 3);
    // The engine plays the same bars: its bar phase follows the edited grid.
    run(&mut s, "session.advance", json!({"seconds": 0.05}));
    let published = s.engine.shared().decks[0].beats_per_bar.load(std::sync::atomic::Ordering::Relaxed);
    assert_eq!(published, 3);
    let st = run(&mut s, "deck.state", json!({"deck": 1}));
    assert_eq!(st["grid"]["bars"]["beats_per_bar"], 3, "{st}");

    // Ejecting saves them; loading the track again restores them.
    run(&mut s, "deck.eject", json!({"deck": 1}));
    let id = s.library.lock().track_by_path(&file).unwrap().unwrap().id;
    let stored = s.library.lock().bar_info(id).unwrap().unwrap();
    assert_eq!((stored.beats_per_bar, stored.source), (3, djcraft_analysis::BarSource::Manual));
    run(&mut s, "deck.load", json!({"deck": 1, "path": file}));
    assert_eq!(s.deck_grid(0).unwrap().bars(), &stored);

    // Nothing loaded: refused, not faked.
    let err = commands::execute(&mut s, "deck.grid.downbeat", &json!({"deck": 2})).unwrap_err();
    assert!(err.to_string().contains("no track"), "{err}");
    assert!(commands::execute(&mut s, "deck.grid.beats_per_bar", &json!({"deck": 1, "beats": 13})).is_err());
}
