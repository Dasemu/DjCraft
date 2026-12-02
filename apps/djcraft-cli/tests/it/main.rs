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

#[test]
fn stems_writes_four_files_that_sum_to_the_input() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("click.wav");
    write_click_track(&file, 120.0);
    let out_dir = dir.path().join("stems");
    let out = cli().arg("stems").arg(&file).arg("--out").arg(&out_dir).arg("--quiet").output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let read = |p: std::path::PathBuf| -> Vec<f32> {
        hound::WavReader::open(p).unwrap().samples::<f32>().map(Result::unwrap).collect()
    };
    let stems: Vec<Vec<f32>> = ["vocals", "drums", "bass", "other"]
        .iter()
        .map(|s| read(out_dir.join(format!("click.{s}.wav"))))
        .collect();
    let input: Vec<f32> = hound::WavReader::open(&file)
        .unwrap()
        .samples::<i16>()
        .map(|s| f32::from(s.unwrap()) / 32768.0)
        .collect();
    for s in &stems {
        assert_eq!(s.len(), input.len());
    }
    let err = (0..input.len())
        .map(|i| (stems.iter().map(|s| s[i]).sum::<f32>() - input[i]).abs())
        .fold(0.0, f32::max);
    assert!(err < 1e-3, "stems do not sum to the input: {err}");
    // The click track's clicks are percussive: the drum stem carries more energy than vocals.
    let energy = |v: &[f32]| v.iter().map(|x| x * x).sum::<f32>();
    assert!(energy(&stems[1]) > energy(&stems[0]));
}

// ---------------------------------------------------------------- automation

#[test]
fn commands_lists_the_registry_as_json() {
    let out = cli().args(["commands", "--json"]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let list: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let ids: Vec<&str> = list.as_array().unwrap().iter().filter_map(|c| c["id"].as_str()).collect();
    for id in ["deck.play", "mixer.crossfader.set", "library.search", "session.advance"] {
        assert!(ids.contains(&id), "{id} missing");
    }
}

#[test]
fn run_renders_a_headless_mix() {
    let dir = tempfile::tempdir().unwrap();
    let track = dir.path().join("click.wav");
    write_click_track(&track, 120.0);
    let mix = dir.path().join("mix.wav");
    let load = format!(r#"deck.load {{"deck":1,"path":{}}}"#, serde_json::json!(track));
    let out = cli()
        .args(["run", "--render"])
        .arg(&mix)
        .args([
            "--cmd",
            &load,
            "--cmd",
            r#"deck.play {"deck":"A"}"#,
            "--cmd",
            r#"session.advance {"seconds":2}"#,
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let mut reader = hound::WavReader::open(&mix).unwrap();
    let peak = reader.samples::<f32>().map(Result::unwrap).fold(0.0f32, |m, s| m.max(s.abs()));
    assert!(peak > 0.05, "silent render");
}

#[test]
fn run_reports_a_bad_command_and_fails() {
    let out = cli().args(["run", "--cmd", r#"deck.play {"deck":7}"#]).output().unwrap();
    assert!(!out.status.success());
    let line: serde_json::Value =
        serde_json::from_slice(out.stdout.split(|b| *b == b'\n').next().unwrap()).unwrap();
    assert_eq!(line["ok"], false);
}

#[test]
fn mcp_refuses_to_start_without_both_roots() {
    let dir = tempfile::tempdir().unwrap();
    for args in [vec![], vec!["--automation-read-root"], vec!["--automation-write-root"]] {
        let mut c = cli();
        c.arg("mcp");
        for a in &args {
            c.arg(a).arg(dir.path());
        }
        let out = c.stdin(std::process::Stdio::null()).output().unwrap();
        assert!(!out.status.success(), "started with {args:?}");
        assert!(String::from_utf8_lossy(&out.stderr).contains("root"));
    }
}

fn mcp_session(read: &Path, write: &Path, requests: &[serde_json::Value]) -> Vec<serde_json::Value> {
    use std::io::Write;
    let mut child = cli()
        .arg("mcp")
        .arg("--automation-read-root")
        .arg(read)
        .arg("--automation-write-root")
        .arg(write)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut stdin = child.stdin.take().unwrap();
        for r in requests {
            writeln!(stdin, "{r}").unwrap();
        }
    }
    let out = child.wait_with_output().unwrap();
    String::from_utf8_lossy(&out.stdout).lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

#[test]
fn mcp_serves_commands_confined_to_the_roots() {
    use serde_json::json;
    let dir = tempfile::tempdir().unwrap();
    let (read, write, outside) = (dir.path().join("in"), dir.path().join("out"), dir.path().join("other"));
    for d in [&read, &write, &outside] {
        std::fs::create_dir(d).unwrap();
    }
    write_click_track(&read.join("a.wav"), 120.0);
    write_click_track(&outside.join("b.wav"), 120.0);
    let call = |id: u32, name: &str, args: serde_json::Value| json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": name, "arguments": args}});
    let replies = mcp_session(
        &read,
        &write,
        &[
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}}),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
            call(3, "deck_load", json!({"deck": 1, "path": read.join("a.wav")})),
            call(4, "deck_load", json!({"deck": 2, "path": outside.join("b.wav")})),
            call(5, "render_start", json!({"path": outside.join("x.wav")})),
            call(6, "render_start", json!({"path": write.join("mix.wav")})),
            call(7, "execute", json!({"command": "deck.play", "params": {"deck": 1}})),
            call(8, "session_advance", json!({"seconds": 1})),
            call(9, "render_stop", json!({})),
        ],
    );
    let by_id = |id: u64| {
        replies.iter().find(|r| r["id"] == id).unwrap_or_else(|| panic!("no reply {id}: {replies:?}"))
    };
    assert!(by_id(2)["result"]["tools"].as_array().unwrap().len() > 50);
    assert_ne!(by_id(3)["result"]["isError"], true, "{}", by_id(3));
    assert_eq!(by_id(4)["result"]["isError"], true);
    assert_eq!(by_id(5)["result"]["isError"], true);
    assert!(!outside.join("x.wav").exists());
    for id in 6..=9 {
        assert_ne!(by_id(id)["result"]["isError"], true, "{}", by_id(id));
    }
    assert!(write.join("mix.wav").exists());
}

#[test]
fn timecode_generate_writes_a_signal_the_decoder_locks_onto() {
    use djcraft_dsp::timecode::{TimecodeConfig, TimecodeDecoder, TimecodeFormat};
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("djcraft-timecode.wav");
    let out = cli()
        .args(["timecode", "generate", "--minutes", "0.05", "--rate", "48000"])
        .arg(&file)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let mut reader = hound::WavReader::open(&file).unwrap();
    assert_eq!(reader.spec().sample_rate, 48_000);
    assert_eq!(reader.spec().channels, 2);
    let samples: Vec<f32> = reader.samples::<i16>().map(|s| f32::from(s.unwrap()) / 32768.0).collect();
    assert_eq!(samples.len(), 2 * 48_000 * 3);
    // Play it from 1.5 s on, as after a needle drop: the decoder finds the file's own time.
    let cfg = TimecodeConfig { format: TimecodeFormat::DjCraft, ..Default::default() };
    let mut d = TimecodeDecoder::new(48_000, cfg);
    let start = 48_000 * 3 / 2;
    d.process(&samples[start * 2..]);
    let pos = d.position_secs().expect("locked");
    assert!((pos - 3.0).abs() < 0.001, "decoded {pos} s at the end of a 3 s file");
    // Out-of-range requests fail without writing.
    let bad = dir.path().join("bad.wav");
    let out = cli().args(["timecode", "generate", "--minutes", "500"]).arg(&bad).output().unwrap();
    assert!(!out.status.success());
    assert!(!bad.exists());
}
