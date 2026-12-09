//! End-to-end: the example mapping driven by synthetic reports through the fake backend, with
//! the real I/O thread.

use djcraft_hid::backend::HidBackend;
use djcraft_hid::fake::{test_device, FakeBackend};
use djcraft_hid::manager::{HidManager, ManagerOptions};
use djcraft_hid::{Decoder, HidFeedback, HidMapping};
use djcraft_midi::feedback::{DeckSnapshot, FeedbackSnapshot};
use djcraft_midi::Action;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

const PATH: &str = "fake0";

fn example() -> HidMapping {
    let p =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/mappings/example-hid-2deck.hid.toml");
    HidMapping::load(&p).expect("example mapping loads and validates")
}

fn wait_for(what: &str, mut cond: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(5);
    while Instant::now() < end {
        if cond() {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("timed out waiting for {what}");
}

fn opts() -> ManagerOptions {
    ManagerOptions { rescan: Duration::from_millis(20), ..Default::default() }
}

fn report(f: impl FnOnce(&mut [u8; 16])) -> [u8; 16] {
    let mut r = [0u8; 16];
    r[0] = 1;
    f(&mut r);
    r
}

fn start(bus: &FakeBackend, m: &HidMapping) -> HidManager {
    let backend: Arc<dyn HidBackend> = Arc::new(bus.clone());
    HidManager::start(backend, m.device.clone(), opts())
}

/// Decode incoming reports until an event for which `pred` holds arrives; return all events seen.
fn collect(
    mgr: &HidManager,
    dec: &mut Decoder,
    pred: impl Fn(&djcraft_midi::ControlEvent) -> bool,
) -> Vec<djcraft_midi::ControlEvent> {
    let mut events = Vec::new();
    wait_for("events", || {
        for r in mgr.drain_reports(64) {
            events.extend(dec.process(&r));
        }
        events.iter().any(&pred)
    });
    events
}

#[test]
fn example_mapping_drives_actions_from_reports() {
    let m = example();
    let bus = FakeBackend::new();
    bus.plug(test_device(PATH, 0xF00D, 0x0001, "Example Deck"));
    bus.plug(test_device("other", 0x1111, 0x2222, "Unrelated"));
    let mgr = start(&bus, &m);
    wait_for("connect", || mgr.status().connected);
    assert_eq!(mgr.status().device.map(|d| d.path), Some(PATH.to_string()));

    let mut dec = Decoder::new(&m);
    bus.push_report(PATH, &report(|_| {}));
    bus.push_report(PATH, &report(|r| r[1] = 0b01)); // play A down
    bus.push_report(PATH, &report(|r| r[1] = 0b01)); // held: no new event
    bus.push_report(PATH, &report(|r| r[1] = 0b00)); // released
    let ev = collect(&mgr, &mut dec, |e| !e.pressed);
    assert_eq!(ev.len(), 2);
    assert_eq!(ev[0].action, Action::Play { deck: 0 });
    assert!(ev[0].pressed && !ev[1].pressed);

    // Shift layer: pad 1 deletes the cue while shift is held.
    bus.push_report(PATH, &report(|r| r[1] = 0x80));
    bus.push_report(
        PATH,
        &report(|r| {
            r[1] = 0x80;
            r[3] = 1;
        }),
    );
    let ev = collect(&mgr, &mut dec, |e| matches!(e.action, Action::DeleteHotCue { .. }));
    assert!(ev.iter().all(|e| !matches!(e.action, Action::HotCue { .. }) || !e.pressed));

    // Fader and 14-bit pitch fader.
    bus.push_report(PATH, &report(|r| r[5] = 10));
    bus.push_report(PATH, &report(|r| r[5] = 255));
    let ev = collect(&mgr, &mut dec, |e| e.action == Action::Volume { deck: 0 });
    assert_eq!(ev.last().map(|e| e.value), Some(1.0));
    bus.push_report(PATH, &report(|r| r[7] = 0xFF));
    bus.push_report(
        PATH,
        &report(|r| {
            r[7] = 0xFF;
            r[8] = 0x3F;
        }),
    );
    let ev = collect(&mgr, &mut dec, |e| e.action == Action::Tempo { deck: 0 });
    assert!(ev.last().is_some_and(|e| e.value < 0.01), "inverted full travel reads 0");

    // Jog across the 8-bit wrap yields positive velocity, then a final zero.
    let mut pos = 0u8;
    let mut vals = Vec::new();
    for i in 0..30 {
        pos = pos.wrapping_add(10); // 30 steps cross the counter wrap
        bus.push_report(PATH, &report(|r| r[11] = pos));
        wait_for("jog report", || {
            let reps = mgr.drain_reports(64);
            reps.iter().for_each(|r| {
                dec.process(r);
            });
            !reps.is_empty()
        });
        vals.extend(dec.tick(i as f64 * 0.01).into_iter().map(|e| e.value));
    }
    assert!(vals.iter().all(|v| *v > 0.0) && !vals.is_empty());
    let mut tail = Vec::new();
    for i in 0..40 {
        tail.extend(dec.tick(1.0 + i as f64 * 0.01).into_iter().map(|e| e.value));
    }
    assert_eq!(tail.last(), Some(&0.0));

    // A malformed (short) report from the device changes nothing and does not stop decoding.
    bus.push_report(PATH, &[1, 0]);
    bus.push_report(PATH, &report(|r| r[1] = 0b10));
    let ev = collect(&mgr, &mut dec, |e| e.action == Action::Cue { deck: 0 });
    assert!(ev.iter().any(|e| e.pressed));
}

#[test]
fn feedback_reaches_the_device_only_when_it_changes_and_again_after_reconnect() {
    let m = example();
    let bus = FakeBackend::new();
    bus.plug(test_device(PATH, 0xF00D, 0x0001, "Example Deck"));
    let mgr = start(&bus, &m);
    wait_for("connect", || mgr.status().connected);
    let gen1 = mgr.status().generation;

    let mut fb = HidFeedback::new(&m);
    let mut snap = FeedbackSnapshot {
        decks: vec![DeckSnapshot { remaining_secs: f64::INFINITY, ..Default::default() }; 2],
        ..Default::default()
    };
    for r in HidFeedback::init_reports(&m) {
        assert!(mgr.send(r));
    }
    for r in fb.update(&snap, 0.0) {
        assert!(mgr.send(r));
    }
    // `take_writes` drains: count across polls, since the I/O thread may write them one at a time.
    let mut first = Vec::new();
    wait_for("first writes", || {
        first.extend(bus.take_writes(PATH));
        first.len() >= 2
    });
    assert!(fb.update(&snap, 0.1).is_empty());

    snap.decks[1].playing = true;
    let out = fb.update(&snap, 0.2);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].data[1] & 0b1000, 0b1000);
    assert!(mgr.send(out.into_iter().next().unwrap()));
    let mut got = Vec::new();
    wait_for("changed report", || {
        got.extend(bus.take_writes(PATH));
        !got.is_empty()
    });
    assert_eq!(got[0].data[1] & 0b1000, 0b1000);

    // Unplug and plug back in: the manager reconnects on its own and the app can refresh.
    bus.unplug(PATH);
    wait_for("disconnect", || !mgr.status().connected);
    bus.plug(test_device(PATH, 0xF00D, 0x0001, "Example Deck"));
    wait_for("reconnect", || mgr.status().connected && mgr.status().generation > gen1);
    fb.refresh();
    for r in HidFeedback::init_reports(&m).into_iter().chain(fb.update(&snap, 0.3)) {
        assert!(mgr.send(r));
    }
    let mut after = Vec::new();
    wait_for("re-sent state", || {
        after.extend(bus.take_writes(PATH));
        after.len() >= 2
    });
    assert!(after.iter().any(|r| r.id == 2 && r.data[1] & 0b1000 != 0), "full state re-sent");

    // Shutdown delivers the last reports before the thread ends.
    mgr.shutdown(HidFeedback::all_off_reports(&m));
    let last = bus.take_writes(PATH);
    assert_eq!(last.last().map(|r| r.data.clone()), Some(vec![9, 0]));
}

#[test]
fn a_full_report_queue_drops_and_counts_instead_of_blocking() {
    let m = example();
    let bus = FakeBackend::new();
    bus.plug(test_device(PATH, 0xF00D, 0x0001, "Example Deck"));
    let backend: Arc<dyn HidBackend> = Arc::new(bus.clone());
    let mgr = HidManager::start(backend, m.device.clone(), ManagerOptions { report_queue: 8, ..opts() });
    wait_for("connect", || mgr.status().connected);
    for i in 0..200u8 {
        bus.push_report(PATH, &report(|r| r[5] = i));
    }
    wait_for("all received", || mgr.status().received == 200);
    let st = mgr.status();
    let kept = mgr.drain_reports(1000).len() as u64;
    assert!(st.dropped > 0 && kept <= 8);
    assert_eq!(kept + st.dropped, 200, "every report is either delivered or counted as dropped");
}

#[test]
fn open_failures_are_reported_and_retried_and_changing_the_matcher_reconnects() {
    let m = example();
    let bus = FakeBackend::new();
    bus.plug(test_device(PATH, 0xF00D, 0x0001, "Example Deck"));
    bus.plug(test_device("p2", 0x2222, 0x0003, "Second"));
    bus.set_fail_open(true);
    let mgr = start(&bus, &m);
    wait_for("error", || mgr.status().error.is_some());
    assert!(!mgr.status().connected);
    bus.set_fail_open(false);
    wait_for("retry connects", || mgr.status().connected);
    mgr.set_matcher(djcraft_hid::DeviceMatch { vendor_id: Some(0x2222), ..Default::default() });
    wait_for("switch", || mgr.status().device.is_some_and(|d| d.path == "p2"));
    // An empty matcher connects to nothing.
    mgr.set_matcher(Default::default());
    wait_for("disconnect", || !mgr.status().connected);
}

#[test]
fn a_device_that_refuses_writes_counts_errors_but_stays_connected() {
    let m = example();
    let bus = FakeBackend::new();
    bus.plug(test_device(PATH, 0xF00D, 0x0001, "Example Deck"));
    bus.set_fail_writes(true);
    let mgr = start(&bus, &m);
    wait_for("connect", || mgr.status().connected);
    for r in HidFeedback::init_reports(&m) {
        mgr.send(r);
    }
    wait_for("write error", || mgr.status().write_errors > 0);
    assert!(mgr.status().connected);
}

#[test]
fn example_mapping_is_valid_and_documents_every_output_state_it_binds() {
    let m = example();
    assert!(m.validate().is_ok());
    assert!(!m.inputs.is_empty() && !m.outputs.is_empty());
    assert!(m.device.vendor_id == Some(0xF00D), "fictional vendor id");
}
