//! Integration tests of the library crate: folder scans, missing and moved files, the folder
//! tree, database upgrades and tag reading. Audio is synthesised; nothing is committed.

mod folders;
mod migration;
mod scan;
mod tags;

use djcraft_library::Library;
use parking_lot::Mutex;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

/// A WAV file of `secs` seconds of a tone at `hz` (the length sets the file size).
pub fn wav(path: &Path, secs: f32, hz: f32) {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).unwrap();
    }
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 8_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(path, spec).unwrap();
    let n = (secs * 8_000.0) as usize;
    for i in 0..n {
        let s = (i as f32 * hz * std::f32::consts::TAU / 8_000.0).sin();
        w.write_sample((s * 12_000.0) as i16).unwrap();
    }
    w.finalize().unwrap();
}

/// Scan `roots` on this thread.
pub fn index(lib: &Mutex<Library>, roots: &[&Path]) -> djcraft_library::ScanProgress {
    let roots: Vec<PathBuf> = roots.iter().map(|p| p.to_path_buf()).collect();
    djcraft_library::scanner::index(&roots, lib, None, &AtomicBool::new(false))
}

/// A library with `roots` added.
pub fn library(roots: &[&Path]) -> Mutex<Library> {
    let mut lib = Library::open_in_memory().unwrap();
    for r in roots {
        lib.add_root(r).unwrap();
    }
    Mutex::new(lib)
}

/// The text of a path, as the library stores it.
pub fn text(p: &Path) -> String {
    p.to_string_lossy().to_string()
}
