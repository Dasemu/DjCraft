//! Per-stem effects through the command registry (no GUI, no audio device).

use super::*;
use serde_json::json;

fn loaded(dir: &std::path::Path, stems: bool) -> Session {
    let file = dir.join("click.wav");
    write_click_track(&file, 120.0, 12);
    let mut s = session(FileAccess::Unconfined);
    run(&mut s, "stems.enable", json!({"on": stems}));
    run(&mut s, "deck.load", json!({"deck": 1, "path": file}));
    s
}

fn fx(s: &mut Session) -> Value {
    run(s, "deck.stem.state", json!({"deck": 1}))["fx"].clone()
}

fn settle(s: &mut Session) {
    run(s, "deck.play", json!({"deck": 1, "state": "play"}));
    run(s, "session.advance", json!({"seconds": 1.0}));
}

#[test]
fn routing_and_filters_are_commands_and_show_in_the_state() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = loaded(dir.path(), true);
    assert_eq!(fx(&mut s)["routing"][0]["stems"], json!(["all"]));
    assert_eq!(fx(&mut s)["active"], false);

    run(&mut s, "fx.slot.select", json!({"target": 1, "slot": 1, "effect": "Echo"}));
    run(&mut s, "fx.slot.enable", json!({"target": 1, "slot": 1, "on": true}));
    run(&mut s, "deck.stem.fx.route", json!({"deck": 1, "slot": 1, "stems": "vocals, drums"}));
    run(&mut s, "deck.stem.fx.route", json!({"deck": 1, "slot": 2, "stem": "bass"}));
    let st = fx(&mut s);
    assert_eq!(st["routing"][0]["stems"], json!(["vocals", "drums"]));
    // Toggling a stem from "all" selects just that stem; toggling the last one off means all again.
    assert_eq!(st["routing"][1]["stems"], json!(["bass"]), "{st}");
    run(&mut s, "deck.stem.fx.route", json!({"deck": 1, "slot": 2, "stem": "other", "on": true}));
    assert_eq!(fx(&mut s)["routing"][1]["stems"], json!(["bass", "other"]));
    run(&mut s, "deck.stem.fx.route", json!({"deck": 1, "slot": 2, "stem": "bass"}));
    run(&mut s, "deck.stem.fx.route", json!({"deck": 1, "slot": 2, "stem": "other"}));
    assert_eq!(fx(&mut s)["routing"][1]["stems"], json!(["all"]), "an empty selection means all");

    run(&mut s, "deck.stem.filter", json!({"deck": 1, "stem": "bass", "value": -0.5}));
    run(&mut s, "deck.stem.filter", json!({"deck": 1, "stem": "bass", "delta": 0.25}));
    let st = fx(&mut s);
    assert!((st["filter"]["bass"].as_f64().unwrap() + 0.25).abs() < 1e-6, "{st}");
    assert_eq!(st["active"], true);

    // The engine really splits the stems while this is set, and stops when it is reset.
    settle(&mut s);
    assert_eq!(fx(&mut s)["engaged"], true, "{}", fx(&mut s));
    let deck = run(&mut s, "deck.state", json!({"deck": 1}));
    assert_eq!(deck["stems"]["fx"]["routing"][0]["stems"], json!(["vocals", "drums"]), "in the deck dump");
    run(&mut s, "deck.stem.fx.reset", json!({"deck": 1}));
    run(&mut s, "session.advance", json!({"seconds": 1.0}));
    let st = fx(&mut s);
    assert_eq!(st["engaged"], false);
    assert_eq!(st["routing"][0]["stems"], json!(["all"]));
    assert_eq!(st["filter"]["bass"].as_f64(), Some(0.0));
}

#[test]
fn routing_resets_when_a_track_loads_like_mutes_do() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = loaded(dir.path(), true);
    run(&mut s, "deck.stem.fx.route", json!({"deck": 1, "slot": 3, "stems": "other"}));
    run(&mut s, "deck.stem.filter", json!({"deck": 1, "stem": "vocals", "value": 0.7}));
    run(&mut s, "deck.stem.mute", json!({"deck": 1, "stem": "drums", "on": true}));
    run(&mut s, "deck.stem.gain", json!({"deck": 1, "stem": "bass", "value": 0.5}));
    run(&mut s, "deck.load", json!({"deck": 1, "path": dir.path().join("click.wav")}));
    let st = fx(&mut s);
    assert_eq!(st["routing"][2]["stems"], json!(["all"]));
    assert_eq!(st["filter"]["vocals"].as_f64(), Some(0.0));
    assert!(!s.decks[0].stems.mute[1], "mutes reset too");
    assert_eq!(s.decks[0].stems.gain[2], 0.5, "fader levels stay");
}

#[test]
fn without_stems_the_routing_is_inactive_and_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = loaded(dir.path(), false);
    run(&mut s, "deck.stem.fx.route", json!({"deck": 1, "slot": 1, "stems": "vocals"}));
    settle(&mut s);
    let st = fx(&mut s);
    assert_eq!(st["active"], false, "{st}");
    assert_eq!(st["engaged"], false);
    assert!(st["note"].is_string(), "the user is told the routing does nothing yet: {st}");
}

#[test]
fn bad_stem_effect_input_is_an_error_not_a_panic() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = loaded(dir.path(), true);
    for (id, p) in [
        ("deck.stem.fx.route", json!({"deck": 1, "slot": 1, "stems": "kazoo"})),
        ("deck.stem.fx.route", json!({"deck": 1, "slot": 9, "stems": "vocals"})),
        ("deck.stem.fx.route", json!({"deck": 1, "slot": 1})),
        ("deck.stem.filter", json!({"deck": 1, "stem": "vocals"})),
        ("deck.stem.filter", json!({"deck": 1, "stem": "kazoo", "value": 0.1})),
    ] {
        assert!(cmds::execute(&mut s, id, &p).is_err(), "{id} {p}");
    }
}
