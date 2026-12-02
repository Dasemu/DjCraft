//! Integration tests of the headless session and its command registry.

mod access;
mod automix;
mod broadcast;
mod commands;
mod control;
mod docs;
mod dvs;
mod grid;
mod hid;
mod hostile;
mod language; // Translations
mod library_folders;
mod midi;
mod opus;
mod panels;
mod plugins;
mod stem_fx;
mod video;

use djcraft_session::{commands as cmds, FileAccess, LibraryLocation, Session, SessionOptions};
use serde_json::{json, Value};
use std::path::Path;

/// An offline session with an in-memory library.
pub fn session(access: FileAccess) -> Session {
    let mut opts = SessionOptions::headless(LibraryLocation::Memory, access);
    // Never touch the user's folders from a test.
    let dir = std::env::temp_dir().join("djcraft-session-tests");
    opts.paths = djcraft_session::Paths { config_dir: dir.join("config"), data_dir: dir.join("data") };
    Session::open(opts).unwrap()
}

/// Run a command that must succeed.
pub fn run(s: &mut Session, id: &str, params: Value) -> Value {
    match cmds::execute(s, id, &params) {
        Ok(v) => v,
        Err(e) => panic!("{id} {params}: {e}"),
    }
}

/// A click track at `bpm`, `secs` long, with a quiet tone under it.
pub fn write_click_track(path: &Path, bpm: f64, secs: u32) {
    let rate = 44_100u32;
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(path, spec).unwrap();
    let beat = f64::from(rate) * 60.0 / bpm;
    for i in 0..rate * secs {
        let t = f64::from(i) / f64::from(rate);
        let since = f64::from(i) % beat;
        let click = if since < 300.0 { 0.8 * (1.0 - since / 300.0) } else { 0.0 };
        let v = click * (t * 2000.0 * std::f64::consts::TAU).sin()
            + 0.2 * (t * 110.0 * std::f64::consts::TAU).sin();
        let v = (v * 30_000.0) as i16;
        w.write_sample(v).unwrap();
        w.write_sample(v).unwrap();
    }
    w.finalize().unwrap();
}

/// Peak of a float WAV file.
pub fn wav_peak(path: &Path) -> f32 {
    let mut r = hound::WavReader::open(path).unwrap();
    r.samples::<f32>().map(Result::unwrap).fold(0.0, |m, s| m.max(s.abs()))
}

pub fn empty() -> Value {
    json!({})
}
