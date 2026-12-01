//! End-to-end tests of the `djcraft-cli` binary.

use std::path::Path;
use std::process::Command;

fn cli() -> Command {
    Command::new(env!("CARGO_BIN_EXE_djcraft-cli"))
}

/// A 6 s click track at `bpm` with a quiet tone under it.
fn write_click_track(path: &Path, bpm: f64) {
    let rate = 44_100u32;
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::create(path, spec).unwrap();
    let beat = f64::from(rate) * 60.0 / bpm;
    for i in 0..rate * 6 {
        let t = f64::from(i) / f64::from(rate);
        let since_beat = f64::from(i) % beat;
        let click = if since_beat < 300.0 { 0.8 * (1.0 - since_beat / 300.0) } else { 0.0 };
        let sample = click * (t * 2000.0 * std::f64::consts::TAU).sin()
            + 0.1 * (t * 220.0 * std::f64::consts::TAU).sin();
        let value = (sample * 30_000.0) as i16;
        writer.write_sample(value).unwrap();
        writer.write_sample(value).unwrap();
    }
    writer.finalize().unwrap();
}

#[test]
fn analyze_reports_tempo_as_json() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("click.wav");
    write_click_track(&file, 120.0);
    let out = cli().arg("analyze").arg("--json").arg(&file).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let bpm = json["bpm"].as_f64().unwrap();
    assert!((bpm - 120.0).abs() < 1.0, "bpm {bpm}");
    assert!(json["duration_secs"].as_f64().unwrap() > 5.0);
}

#[test]
fn analyze_fails_cleanly_on_a_file_that_is_not_audio() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("notes.wav");
    std::fs::write(&file, b"this is not audio").unwrap();
    let out = cli().arg("analyze").arg(&file).output().unwrap();
    assert!(!out.status.success());
    assert!(!out.stderr.is_empty());
}

#[test]
fn scan_then_list_finds_the_track() {
    let dir = tempfile::tempdir().unwrap();
    let music = dir.path().join("music");
    std::fs::create_dir(&music).unwrap();
    write_click_track(&music.join("Night Drive.wav"), 128.0);
    let db = dir.path().join("library.sqlite");

    let scan = cli().args(["scan", "--quiet", "--db"]).arg(&db).arg(&music).output().unwrap();
    assert!(scan.status.success(), "{}", String::from_utf8_lossy(&scan.stderr));

    let list = cli().args(["list", "--json", "--search", "night", "--db"]).arg(&db).output().unwrap();
    assert!(list.status.success(), "{}", String::from_utf8_lossy(&list.stderr));
    let rows: serde_json::Value = serde_json::from_slice(&list.stdout).unwrap();
    let rows = rows.as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["title"], "Night Drive");
    assert_eq!(rows[0]["analyzed"], true);
}

#[test]
fn scan_rejects_a_path_that_is_not_a_folder() {
    let dir = tempfile::tempdir().unwrap();
    let out = cli()
        .args(["scan", "--db"])
        .arg(dir.path().join("l.sqlite"))
        .arg(dir.path().join("missing"))
        .output()
        .unwrap();
    assert!(!out.status.success());
}
