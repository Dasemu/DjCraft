//! HID controllers on a headless session, driven by the fake backend: connection, controls that
//! run registered commands, LED output, learn, and the file confinement of mapping files.

use crate::{run, session};
use craft_mcp::roots::Roots;
use djcraft_hid::fake::{test_device, FakeBackend};
use djcraft_session::{commands, FileAccess, Session};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

const PATH: &str = "fake0";

fn example_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/mappings/example-hid-2deck.hid.toml")
}

fn with_bus(access: FileAccess) -> (Session, FakeBackend) {
    let mut s = session(access);
    let bus = FakeBackend::new();
    bus.plug(test_device(PATH, 0xF00D, 0x0001, "Example Deck"));
    s.set_hid_backend(Arc::new(bus.clone()));
    (s, bus)
}

/// Tick the session until `cond` holds (the HID thread works in the background).
fn wait(s: &mut Session, what: &str, mut cond: impl FnMut(&mut Session) -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while Instant::now() < end {
        s.tick();
        if cond(s) {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("timed out waiting for {what}");
}

fn state(s: &mut Session) -> Value {
    run(s, "hid.state", json!({}))
}

fn connected(s: &mut Session) -> bool {
    state(s)["connected"] == true
}

fn report(f: impl FnOnce(&mut [u8; 16])) -> [u8; 16] {
    let mut r = [0u8; 16];
    r[0] = 1;
    f(&mut r);
    r
}

#[test]
fn controls_of_the_example_mapping_run_registered_commands_and_leds_follow() {
    let (mut s, bus) = with_bus(FileAccess::Unconfined);
    let listed = run(&mut s, "hid.devices", json!({}));
    assert_eq!(listed["devices"][0]["path"], PATH);
    run(&mut s, "hid.mapping.load", json!({"path": example_path()}));
    wait(&mut s, "connection", connected);
    assert_eq!(state(&mut s)["mapping"]["active"], true);

    // The first report is the baseline of a fader; moving it afterwards runs
    // `mixer.crossfader.set` exactly as a MIDI crossfader does.
    bus.push_report(PATH, &report(|r| r[4] = 0));
    bus.push_report(PATH, &report(|r| r[4] = 255));
    wait(&mut s, "crossfader move", |s| s.mixer.crossfader > 0.9);

    // The mapping's outputs and init report reached the device.
    wait(&mut s, "LED writes", |_| !bus.take_writes(PATH).is_empty());
    // The whole thing shows in the dump an automation client reads.
    let all = run(&mut s, "session.state", json!({}));
    assert_eq!(all["hid"]["connected"], true);
    assert!(all["hid"]["reports_received"].as_u64().unwrap() >= 2);
}

#[test]
fn a_replugged_controller_reconnects_by_itself() {
    let (mut s, bus) = with_bus(FileAccess::Unconfined);
    run(&mut s, "hid.mapping.load", json!({"path": example_path()}));
    wait(&mut s, "connection", connected);
    bus.unplug(PATH);
    wait(&mut s, "disconnect", |s| !connected(s));
    assert!(state(&mut s)["error"].is_string(), "a lost device says why");
    bus.plug(test_device(PATH, 0xF00D, 0x0001, "Example Deck"));
    wait(&mut s, "reconnection", connected);
}

#[test]
fn learn_binds_a_button_and_the_mapping_round_trips_through_a_file() {
    let (mut s, bus) = with_bus(FileAccess::Unconfined);
    run(&mut s, "hid.open", json!({"device": PATH}));
    wait(&mut s, "connection", connected);
    // Nothing is bound yet; a control cannot be learned before a device is open.
    assert_eq!(state(&mut s)["mapping"]["inputs"].as_array().unwrap().len(), 0);

    run(&mut s, "hid.learn.start", json!({"action": "play", "deck": 1}));
    assert!(state(&mut s)["learning"].is_string());
    bus.push_report(PATH, &report(|_| {}));
    bus.push_report(PATH, &report(|r| r[6] = 0b0100));
    wait(&mut s, "a report", |s| state(s)["reports_received"].as_u64().unwrap_or(0) >= 2);
    // A button decides after a short moment.
    std::thread::sleep(Duration::from_millis(300));
    wait(&mut s, "learned binding", |s| state(s)["learning"].is_null());
    let st = state(&mut s);
    let inputs = st["mapping"]["inputs"].as_array().unwrap();
    assert_eq!(inputs.len(), 1, "{st}");
    assert_eq!((inputs[0]["byte"].as_u64(), inputs[0]["bit"].as_u64()), (Some(6), Some(2)));

    // Save, change, load again: the saved file wins.
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("mine.hid.toml");
    run(&mut s, "hid.mapping.save", json!({"path": file}));
    run(&mut s, "hid.binding.remove", json!({"list": "input", "number": 1}));
    assert_eq!(state(&mut s)["mapping"]["inputs"].as_array().unwrap().len(), 0);
    run(&mut s, "hid.mapping.load", json!({"path": file}));
    assert_eq!(state(&mut s)["mapping"]["inputs"].as_array().unwrap().len(), 1);
    run(&mut s, "hid.binding.set", json!({"number": 1, "invert": true}));
    assert_eq!(state(&mut s)["mapping"]["inputs"][0]["invert"], true);
    // A jog setting on a button is refused, not ignored.
    assert!(
        commands::execute(&mut s, "hid.binding.set", &json!({"number": 1, "steps_per_turn": 10})).is_err()
    );

    run(&mut s, "hid.close", json!({}));
    assert_eq!(state(&mut s)["connected"], false);
}

#[test]
fn mapping_files_stay_inside_the_automation_roots() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let roots = Roots::new(&[dir.path().to_path_buf()], &[dir.path().to_path_buf()]).unwrap();
    let (mut s, _bus) = with_bus(FileAccess::Confined(roots));
    let theirs = outside.path().join("x.hid.toml");
    std::fs::copy(example_path(), &theirs).unwrap();
    assert!(commands::execute(&mut s, "hid.mapping.load", &json!({"path": theirs})).is_err());
    assert!(commands::execute(&mut s, "hid.mapping.save", &json!({"path": theirs.with_file_name("y.toml")}))
        .is_err());
    // Inside the roots it works.
    let mine = dir.path().join("x.hid.toml");
    std::fs::copy(example_path(), &mine).unwrap();
    run(&mut s, "hid.mapping.load", json!({"path": mine}));
    run(&mut s, "hid.mapping.save", json!({"path": dir.path().join("copy.hid.toml")}));
    assert!(dir.path().join("copy.hid.toml").exists());
}

#[test]
fn device_list_failures_and_unknown_devices_are_errors_with_a_reason() {
    let (mut s, bus) = with_bus(FileAccess::Unconfined);
    assert!(commands::execute(&mut s, "hid.open", &json!({"device": "no-such-device"})).is_err());
    bus.set_fail_enumerate(true);
    let err = commands::execute(&mut s, "hid.devices", &json!({})).unwrap_err().to_string();
    assert!(err.contains("cannot list"), "{err}");
    assert!(state(&mut s)["error"].is_string());
    // Learn and the LED finder need an open device.
    assert!(commands::execute(&mut s, "hid.learn.start", &json!({"action": "play"})).is_err());
    assert!(commands::execute(&mut s, "hid.led.start", &json!({"state": "playing"})).is_err());
}

/// Windows and macOS have no backend yet: the list is an error that says so, never an empty list.
#[cfg(not(target_os = "linux"))]
#[test]
fn without_a_backend_the_device_list_says_so() {
    let mut s = session(FileAccess::Unconfined);
    let err = commands::execute(&mut s, "hid.devices", &json!({})).unwrap_err().to_string();
    assert!(err.contains("not supported on this operating system yet"), "{err}");
    let st = state(&mut s);
    assert_eq!(st["supported"], false);
    assert!(st["unsupported_reason"].is_string());
}
