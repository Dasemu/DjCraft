//! Timecode control (DVS) through the command registry: modes, settings, state, generator.

use crate::{run, session};
use craft_mcp::roots::Roots;
use djcraft_session::{commands, CommandError, FileAccess};
use serde_json::json;

#[test]
fn absolute_mode_needs_the_position_code_and_reports_its_fallback() {
    let mut s = session(FileAccess::Unconfined);
    // A commercial carrier preset: absolute mode is refused with a reason, cycling skips it.
    let out = commands::execute(&mut s, "deck.dvs_mode.set", &json!({"deck": 1, "mode": "absolute"}));
    assert!(matches!(out, Err(CommandError::Failed { .. })), "{out:?}");
    assert_eq!(run(&mut s, "deck.dvs_mode.cycle", json!({"deck": 1}))["mode"], "relative");

    // The DjCraft signal: absolute mode is available. Without input it runs as relative and
    // says so; no position is reported.
    let st = run(&mut s, "deck.dvs.configure", json!({"deck": 1, "timecode": "djcraft_v1"}));
    assert_eq!(st["position_code"], true);
    run(&mut s, "deck.dvs_mode.set", json!({"deck": 1, "mode": "absolute"}));
    let st = run(&mut s, "deck.dvs.state", json!({"deck": 1}));
    assert_eq!(st["deck"]["mode"], "absolute");
    assert_eq!(st["deck"]["active"], "relative_fallback");
    assert!(st["deck"]["position"]["record_secs"].is_null());
    assert!(st["input"]["underruns"].is_u64());
    // The deck state carries the same block.
    assert_eq!(run(&mut s, "deck.state", json!({"deck": 1}))["timecode"]["mode"], "absolute");

    // Back to a carrier without a code: the deck leaves absolute mode.
    run(&mut s, "deck.dvs.configure", json!({"deck": 1, "timecode": "traktor_mk2", "rpm": "45"}));
    let st = run(&mut s, "deck.dvs.state", json!({"deck": 1}));
    assert_eq!(st["deck"]["mode"], "relative");
    assert_eq!(s.config.dvs.deck(0).mode, "relative");
    assert!(s.config.dvs.deck(0).rpm45);
}

#[test]
fn timecode_generator_writes_inside_the_write_root_only() {
    let tmp = tempfile::tempdir().unwrap();
    let (read, write) = (tmp.path().join("in"), tmp.path().join("out"));
    std::fs::create_dir(&read).unwrap();
    std::fs::create_dir(&write).unwrap();
    let roots = Roots::new(std::slice::from_ref(&read), std::slice::from_ref(&write)).unwrap();
    let mut s = session(FileAccess::Confined(roots));
    let outside = tmp.path().join("tc.wav");
    let out = commands::execute(&mut s, "dvs.timecode.generate", &json!({"path": outside, "minutes": 0.01}));
    assert!(out.is_err());
    assert!(!outside.exists());
    let inside = write.join("tc.wav");
    let out =
        run(&mut s, "dvs.timecode.generate", json!({"path": inside, "minutes": 0.01, "sample_rate": 48000}));
    assert_eq!(out["sample_rate"], 48000);
    let r = hound::WavReader::open(&inside).unwrap();
    assert_eq!(r.duration(), 48000 * 60 / 100);
}

#[test]
fn timecode_job_commands_report_state_and_refuse_a_cancel_with_nothing_running() {
    let tmp = tempfile::tempdir().unwrap();
    let mut s = session(FileAccess::Unconfined);
    assert_eq!(run(&mut s, "dvs.timecode.state", json!({}))["state"], "idle");
    let err = commands::execute(&mut s, "dvs.timecode.cancel", &json!({})).unwrap_err();
    assert!(err.to_string().contains("no timecode file"), "{err}");
    // An offline session waits for the job and answers with the finished file.
    let file = tmp.path().join("tc.wav");
    let out = run(&mut s, "dvs.timecode.generate", json!({"path": file, "minutes": 0.01}));
    assert_eq!(out["frames"], 44_100 * 60 / 100);
    let st = run(&mut s, "dvs.timecode.state", json!({}));
    assert_eq!((st["state"].as_str(), st["progress"].as_f64()), (Some("done"), Some(1.0)));
    assert_eq!(st["result"]["frames"], out["frames"]);
    // A file too big for a WAV is refused before anything is written.
    let big = commands::execute(
        &mut s,
        "dvs.timecode.generate",
        &json!({"path": tmp.path().join("big.wav"), "minutes": 120, "sample_rate": 192_000}),
    );
    assert!(big.unwrap_err().to_string().contains("4 GiB"));
    assert!(!tmp.path().join("big.wav").exists());
}
