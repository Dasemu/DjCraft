//! CPU cost of the per-stem effects on one deck: `cargo run --release -p djcraft-engine --example stemfx_bench`.
//!
//! Renders 20 s of a synthetic four-stem track in 512-frame blocks and prints the time per
//! second of audio and the share of one core, for 0, 1 and 3 routed FX slots (three effects
//! enabled in every case), with and without key lock.

use djcraft_analysis::stems::{StemSink, StemsBuilder};
use djcraft_analysis::TempoMap;
use djcraft_dsp::effects::FxKind;
use djcraft_engine::deck::Deck;
use djcraft_engine::stemfx::StemMask;
use djcraft_engine::track::Track;
use std::sync::Arc;
use std::time::Instant;

const SR: u32 = 48_000;
const BLOCK: usize = 512;
const SECS: usize = 20;

fn track() -> Arc<Track> {
    let frames = SR as usize * 30;
    let freqs = [440.0f32, 97.0, 55.0, 261.0];
    let parts: Vec<Vec<f32>> = freqs
        .iter()
        .map(|f| {
            (0..frames * 2)
                .map(|i| (2.0 * std::f32::consts::PI * f * (i / 2) as f32 / SR as f32).sin() * 0.2)
                .collect()
        })
        .collect();
    let mut t = Track::silent(frames, SR);
    t.samples = (0..frames * 2).map(|i| parts.iter().map(|p| p[i]).sum()).collect();
    t.beatgrid = TempoMap::constant(120.0, 0.0).map(Arc::new);
    let mut b = StemsBuilder::new(SR, frames);
    if b.write([&parts[0], &parts[1], &parts[2], &parts[3]]).is_err() {
        return Arc::new(t);
    }
    let _ = t.set_stems(b.finish());
    Arc::new(t)
}

/// Best of three runs (the machine is shared, the minimum is the least disturbed).
fn bench(track: &Arc<Track>, routed: usize, fx: bool, keylock: bool) -> f64 {
    (0..3).map(|_| bench_once(track, routed, fx, keylock)).fold(f64::MAX, f64::min)
}

fn bench_once(track: &Arc<Track>, routed: usize, fx: bool, keylock: bool) -> f64 {
    let mut d = Deck::new(SR, BLOCK);
    d.load(track.clone());
    if fx {
        for (i, kind) in [FxKind::Echo, FxKind::Reverb, FxKind::Flanger].into_iter().enumerate() {
            if let Some(s) = d.fx_mut(i) {
                s.set_kind(kind);
                s.set_mix(0.5);
                s.set_enabled(true);
            }
        }
    }
    for slot in 0..routed {
        d.stemfx_mut().set_routing(slot, StemMask::from_bits(1 << slot));
    }
    if keylock {
        d.set_tempo(1.04);
        d.set_keylock(true);
    }
    d.play();
    let mut buf = vec![0.0f32; BLOCK * 2];
    // Warm up (reach the split) before timing.
    for _ in 0..300 {
        d.process(&mut buf);
    }
    let blocks = SR as usize * SECS / BLOCK;
    let start = Instant::now();
    for _ in 0..blocks {
        d.process(&mut buf);
    }
    start.elapsed().as_secs_f64() / SECS as f64
}

fn main() {
    let track = track();
    println!("per deck, seconds of CPU per second of audio (share of one core):");
    for keylock in [false, true] {
        let label = if keylock { "key lock" } else { "direct  " };
        let base = bench(&track, 0, false, keylock);
        println!("{label} no effects, stems at unity   {:.4} ({:.2} %)", base, base * 100.0);
        let unrouted = bench(&track, 0, true, keylock);
        for routed in [0usize, 1, 3] {
            let t = if routed == 0 { unrouted } else { bench(&track, routed, true, keylock) };
            println!(
                "{label} 3 effects, {routed} routed          {:.4} ({:.2} %)   +{:.2} % over no routing",
                t,
                t * 100.0,
                (t - unrouted) * 100.0
            );
        }
    }
}
