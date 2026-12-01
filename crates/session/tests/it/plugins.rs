//! CLAP effect plugins through the session commands, with the test plugin from
//! `crates/clap-test-plugin` (built by the shared fixture; skipped with a message when it cannot be).

use crate::{run, session, write_click_track};
use craft_mcp::roots::Roots;
use djcraft_session::{commands, FileAccess};
use serde_json::json;

#[path = "../../../clap-host/tests/it/fixture.rs"]
mod clap_fixture;

const GAIN: &str = "org.djcraft.test.gain";

#[test]
fn automation_scans_loads_drives_and_unloads_a_plugin() {
    let Some(installed) = clap_fixture::plugin_dir() else { return };
    let _l = clap_fixture::lock();
    let tmp = tempfile::tempdir().unwrap();
    let plugins = tmp.path().join("plugins");
    copy_dir(installed, &plugins);
    let outside = tempfile::tempdir().unwrap();
    write_click_track(&plugins.join("click.wav"), 125.0, 12);
    let roots = Roots::new(std::slice::from_ref(&plugins), &[tmp.path().to_path_buf()]).unwrap();
    let mut s = session(FileAccess::Confined(roots));

    // Folders outside the read roots are refused.
    assert!(commands::execute(&mut s, "fx.plugin.scan", &json!({"path": outside.path()})).is_err());
    let list = run(&mut s, "fx.plugin.scan", json!({"path": plugins}));
    let ids: Vec<&str> =
        list["plugins"].as_array().unwrap().iter().filter_map(|p| p["id"].as_str()).collect();
    assert!(ids.contains(&GAIN), "{list}");

    run(&mut s, "deck.load", json!({"deck": 1, "path": plugins.join("click.wav")}));
    let state = run(&mut s, "fx.plugin.load", json!({"target": 1, "slot": 1, "plugin": GAIN}));
    assert_eq!(state["loaded"], json!(true), "{state}");
    assert_eq!(state["latency_samples"], json!(32));
    run(&mut s, "fx.slot.enable", json!({"target": 1, "slot": 1, "on": true}));

    // Values are clamped to the plugin's range; read-only and unknown parameters are refused.
    let set = run(&mut s, "fx.plugin.param.set", json!({"target": 1, "slot": 1, "param": 1, "value": 9.0}));
    assert_eq!(set["value"], json!(2.0));
    for bad in [4, 3, 99] {
        let p = json!({"target": 1, "slot": 1, "param": bad, "value": 0.5});
        assert!(commands::execute(&mut s, "fx.plugin.param.set", &p).is_err(), "param {bad}");
    }

    // The plugin runs in the deck chain and follows the deck's tempo.
    run(&mut s, "deck.play", json!({"deck": 1}));
    run(&mut s, "session.advance", json!({"seconds": 0.5}));
    let state = run(&mut s, "fx.plugin.state", json!({"target": "A", "slot": 1}));
    let tempo =
        state["params"].as_array().unwrap().iter().find(|p| p["id"] == json!(4)).unwrap()["value"].clone();
    assert!(tempo.as_f64().is_some_and(|t| (t - 125.0).abs() < 1.0), "{state}");
    assert_eq!(state["fault"], json!("none"));

    // A failing plugin is bypassed and reported; retry clears it.
    run(&mut s, "fx.plugin.param.set", json!({"target": 1, "slot": 1, "param": 2, "value": 2}));
    run(&mut s, "session.advance", json!({"seconds": 0.1}));
    let state = run(&mut s, "fx.plugin.state", json!({"target": 1, "slot": 1}));
    assert_eq!(state["fault"], json!("error (bypassed)"), "{state}");
    run(&mut s, "fx.plugin.param.set", json!({"target": 1, "slot": 1, "param": 2, "value": 0}));
    let state = run(&mut s, "fx.plugin.retry", json!({"target": 1, "slot": 1}));
    assert_eq!(state["fault"], json!("none"));

    // An unknown plugin keeps the assignment, switches the slot off and says why.
    let p = json!({"target": "master", "slot": 2, "plugin": "com.example.missing"});
    assert!(commands::execute(&mut s, "fx.plugin.load", &p).is_err());
    let state = run(&mut s, "fx.plugin.state", json!({"target": "master", "slot": 2}));
    assert_eq!(state["loaded"], json!(false));

    run(&mut s, "fx.plugin.unload", json!({"target": 1, "slot": 1}));
    assert!(run(&mut s, "fx.plugin.state", json!({"target": 1, "slot": 1})).is_null());
    assert!(commands::execute(&mut s, "fx.plugin.unload", &json!({"target": 1, "slot": 1})).is_err());
}

fn copy_dir(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let dst = to.join(e.file_name());
        if e.path().is_dir() {
            copy_dir(&e.path(), &dst);
        } else {
            std::fs::copy(e.path(), dst).unwrap();
        }
    }
}
