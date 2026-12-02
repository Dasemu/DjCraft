//! Automix end to end on the offline engine: two synthetic tracks with silent heads and tails are
//! scanned, queued and mixed unattended, and the rendered master never falls silent.

use super::{run, session};
use djcraft_session::FileAccess;
use serde_json::json;
use std::path::Path;

const RATE: u32 = 44_100;

/// A 120 BPM click over a tone: `head` s of silence, `music` s of sound, `tail` s of silence.
fn write_track(path: &Path, head: f64, music: f64, tail: f64, tone_hz: f64) {
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: RATE,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(path, spec).unwrap();
    let total = ((head + music + tail) * f64::from(RATE)) as u64;
    let beat = f64::from(RATE) * 0.5;
    for i in 0..total {
        let t = i as f64 / f64::from(RATE);
        let v = if t >= head && t < head + music {
            let since = (i as f64 - head * f64::from(RATE)).rem_euclid(beat);
            let click = if since < 300.0 { 0.8 * (1.0 - since / 300.0) } else { 0.0 };
            click * (t * 2000.0 * std::f64::consts::TAU).sin()
                + 0.25 * (t * tone_hz * std::f64::consts::TAU).sin()
        } else {
            0.0
        };
        let v = (v * 30_000.0) as i16;
        w.write_sample(v).unwrap();
        w.write_sample(v).unwrap();
    }
    w.finalize().unwrap();
}

/// RMS level in dBFS of each 100 ms window of a float WAV render.
fn window_levels(path: &Path) -> Vec<f64> {
    let mut r = hound::WavReader::open(path).unwrap();
    let rate = r.spec().sample_rate as usize;
    let samples: Vec<f32> = r.samples::<f32>().map(Result::unwrap).collect();
    samples
        .chunks(rate / 10 * 2)
        .map(|c| {
            let p = c.iter().map(|s| f64::from(*s) * f64::from(*s)).sum::<f64>() / c.len().max(1) as f64;
            10.0 * (p + 1e-12).log10()
        })
        .collect()
}

#[test]
fn automix_bridges_silent_tails_without_dead_air() {
    let dir = tempfile::tempdir().unwrap();
    let music = dir.path().join("music");
    std::fs::create_dir(&music).unwrap();
    // Track A: 2 s of silence, 20 s of music, 10 s of silence. Track B: 3 s, 24 s, 10 s.
    write_track(&music.join("a.wav"), 2.0, 20.0, 10.0, 110.0);
    write_track(&music.join("b.wav"), 3.0, 24.0, 10.0, 165.0);
    let mut s = session(FileAccess::Unconfined);
    run(&mut s, "library.scan", json!({"path": music}));
    let rows = run(&mut s, "library.state", json!({}))["rows"].as_array().unwrap().clone();
    let id = |name: &str| {
        rows.iter().find(|r| r["path"].as_str().unwrap().ends_with(name)).unwrap()["id"].as_i64().unwrap()
    };
    let (a, b) = (id("a.wav"), id("b.wav"));
    run(&mut s, "queue.add", json!({"track_id": a}));
    run(&mut s, "queue.add", json!({"track_id": b}));

    let out = dir.path().join("mix.wav");
    run(&mut s, "render.start", json!({"path": out}));
    run(&mut s, "automix.toggle", json!({"on": true}));
    let mut saw_plan = false;
    let mut a_gone_at = None;
    for step in 0..400 {
        run(&mut s, "session.advance", json!({"seconds": 0.1}));
        let st = run(&mut s, "automix.state", json!({}));
        saw_plan |= st["plan"]["sync"] == "synced" && st["plan"]["out_point"] == "mix_points";
        let decks = run(&mut s, "session.state", json!({}))["decks"].clone();
        if a_gone_at.is_none() && step > 50 && decks[0]["title"].as_str().is_some_and(str::is_empty) {
            a_gone_at = Some(f64::from(step) * 0.1);
        }
    }
    run(&mut s, "render.stop", json!({}));
    // Deck A's file lasts 32 s; it was mixed out by the end of its music (about 20 s in).
    let gone = a_gone_at.expect("deck A was mixed out");
    assert!(gone < 23.0, "deck A left at {gone} s");

    let levels = window_levels(&out);
    assert!(levels.len() > 300, "{} windows", levels.len());
    // Sound from the start (the head silence is skipped) until track B's music ends (about 36 s).
    // (Automix lets a fresh load settle for half a second before it plays; the 2 s of silence
    // at the head of track A are skipped.)
    let first = levels.iter().position(|l| *l > -40.0).unwrap();
    assert!(first <= 10, "the set starts with music, not silence: window {first}");
    let quiet_runs = levels[first..340].windows(5).filter(|w| w.iter().all(|l| *l < -40.0)).count();
    assert_eq!(quiet_runs, 0, "half a second or more of silence in the mix: {levels:?}");
    assert!(saw_plan, "automix planned a synced transition from the measured mix points");
}

#[test]
fn automix_skips_a_queued_track_whose_file_is_missing() {
    let dir = tempfile::tempdir().unwrap();
    let music = dir.path().join("music");
    std::fs::create_dir(&music).unwrap();
    for (name, tone) in [("a.wav", 110.0), ("gone.wav", 130.0), ("b.wav", 165.0)] {
        write_track(&music.join(name), 0.0, 12.0, 0.0, tone);
    }
    let mut s = session(FileAccess::Unconfined);
    run(&mut s, "library.scan", json!({"path": music}));
    let rows = run(&mut s, "library.state", json!({}))["rows"].as_array().unwrap().clone();
    let id = |name: &str| {
        rows.iter().find(|r| r["path"].as_str().unwrap().ends_with(name)).unwrap()["id"].as_i64().unwrap()
    };
    for name in ["a.wav", "gone.wav", "b.wav"] {
        run(&mut s, "queue.add", json!({"track_id": id(name)}));
    }
    // The file goes away after the scan (the library does not know yet).
    std::fs::remove_file(music.join("gone.wav")).unwrap();
    run(&mut s, "automix.toggle", json!({"on": true}));
    let mut skipped_said = false;
    for _ in 0..30 {
        run(&mut s, "session.advance", json!({"seconds": 0.1}));
        let st = run(&mut s, "automix.state", json!({}));
        skipped_said |=
            st["details"].as_array().unwrap().iter().any(|d| d.as_str().unwrap().contains("gone"));
    }
    let decks = run(&mut s, "session.state", json!({}))["decks"].clone();
    let titles: Vec<&str> = decks.as_array().unwrap().iter().filter_map(|d| d["title"].as_str()).collect();
    assert!(
        titles.contains(&"a") && titles.contains(&"b"),
        "the next track after the missing one is prepared: {titles:?}"
    );
    assert!(!titles.contains(&"gone"));
    assert!(skipped_said, "the status says which track was skipped and why");
    assert_eq!(run(&mut s, "queue.list", json!({}))["rows"].as_array().unwrap().len(), 0);
}
