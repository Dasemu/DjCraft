//! Synthetic drum tracks with known beat times: constant, drifting, a step change and rubato.

use super::*;

const SR: u32 = 44_100;

/// Beat times of a tempo curve `bpm(t)` from `start` to `dur` (integrates the beat phase).
fn beats_of(bpm: impl Fn(f64) -> f64, start: f64, dur: f64) -> Vec<f64> {
    let dt = 1e-4;
    let mut out = vec![start];
    let mut phase = 0.0;
    let mut t = start;
    while t < dur {
        let next = phase + bpm(t) / 60.0 * dt;
        if next.floor() > phase.floor() {
            // Linear interpolation of the crossing.
            let frac = (next.floor() - phase) / (next - phase);
            out.push(t + frac * dt);
        }
        phase = next;
        t += dt;
    }
    out
}

/// A drum loop on the given beats: a kick on every beat, a snare on 2 and 4, a hi-hat on the
/// off-beats, over a quiet noise floor (deterministic).
fn drums(beats: &[f64], dur: f64) -> Vec<f32> {
    let n = (dur * SR as f64) as usize;
    let mut v = vec![0.0f32; n];
    let mut seed = 0x1234_5678u32;
    let mut noise = move || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 9) as f32 / (1u32 << 23) as f32 - 1.0
    };
    for s in v.iter_mut() {
        *s = noise() * 0.01;
    }
    let mut add = |at: f64, len_s: f64, f: &mut dyn FnMut(f32) -> f32| {
        let start = (at * SR as f64) as usize;
        let len = (len_s * SR as f64) as usize;
        for i in 0..len {
            if let Some(s) = v.get_mut(start + i) {
                *s += f(i as f32 / SR as f32);
            }
        }
    };
    for (k, w) in beats.windows(2).enumerate() {
        let (b, next) = (w[0], w[1]);
        // Kick: falling sine with a beater click.
        let mut cs = 0x2545_f491u32.wrapping_add(k as u32);
        add(b, 0.15, &mut |t| {
            cs = cs.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let click = ((cs >> 9) as f32 / (1u32 << 23) as f32 - 1.0) * (-t * 400.0).exp() * 0.6;
            (2.0 * std::f32::consts::PI * (50.0 + 80.0 * (-t * 30.0).exp()) * t).sin()
                * (-t * 18.0).exp()
                * 0.8
                + click
        });
        if k % 2 == 1 {
            let mut ns = 0x9e37_79b9u32.wrapping_add(k as u32);
            add(b, 0.12, &mut |t| {
                ns = ns.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                ((ns >> 9) as f32 / (1u32 << 23) as f32 - 1.0) * (-t * 25.0).exp() * 0.4
            });
        }
        let off = 0.5 * (b + next);
        let mut hs = 0x51ed_27a3u32.wrapping_add(k as u32);
        add(off, 0.03, &mut |t| {
            hs = hs.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((hs >> 9) as f32 / (1u32 << 23) as f32 - 1.0) * (-t * 120.0).exp() * 0.06
        });
    }
    v
}

struct Outcome {
    map: TempoMap,
    /// Fraction of true beats (away from the ends) with a grid beat within 25 ms.
    hit_rate: f64,
    /// Median and 95th percentile timing error (seconds).
    median_err: f64,
    p95_err: f64,
}

fn analyse(beats: &[f64], dur: f64, mode: GridMode) -> Outcome {
    let audio = drums(beats, dur);
    let map = grid_from_mono(&audio, SR, mode).expect("a grid");
    let mut errs: Vec<f64> = beats
        .iter()
        .filter(|&&b| b > 2.0 && b < dur - 2.0)
        .map(|&b| (map.nearest_beat_secs(b) - b).abs())
        .collect();
    let bias = beats
        .iter()
        .filter(|&&b| b > 2.0 && b < dur - 2.0)
        .map(|&b| map.nearest_beat_secs(b) - b)
        .sum::<f64>()
        / errs.len() as f64;
    eprintln!("bias {:.1} ms", bias * 1e3);
    errs.sort_by(f64::total_cmp);
    let hit_rate = errs.iter().filter(|e| **e < 0.025).count() as f64 / errs.len() as f64;
    let median_err = errs[errs.len() / 2];
    let p95_err = errs[errs.len() * 95 / 100];
    eprintln!(
        "anchors {} hit {:.3} median {:.1} ms p95 {:.1} ms",
        map.len(),
        hit_rate,
        median_err * 1e3,
        p95_err * 1e3
    );
    Outcome { map, hit_rate, median_err, p95_err }
}

#[test]
fn steady_track_keeps_one_anchor() {
    let dur = 60.0;
    let beats = beats_of(|_| 124.0, 0.31, dur);
    let o = analyse(&beats, dur, GridMode::Auto);
    assert!(!o.map.is_variable(), "a steady track got {} anchors", o.map.len());
    assert!(o.hit_rate > 0.98 && o.p95_err < 0.02, "steady grid off the beats");
    // Re-analysing as variable may not invent detail on a steady track either.
    let v = analyse(&beats, dur, GridMode::Variable);
    assert!(v.map.len() <= 2, "variable re-analysis of a steady track: {} anchors", v.map.len());
}

#[test]
fn linear_drift_gets_a_variable_grid_on_the_beats() {
    let dur = 90.0;
    let beats = beats_of(|t| 120.0 + 6.0 * t / dur, 0.2, dur);
    let rigid = analyse(&beats, dur, GridMode::Steady);
    let o = analyse(&beats, dur, GridMode::Auto);
    assert!(o.map.is_variable(), "drift not detected");
    assert!(o.hit_rate > 0.95, "hit rate {}", o.hit_rate);
    assert!(o.median_err < rigid.median_err, "the variable grid must beat the rigid one");
    // The local tempo follows the drift.
    assert!(o.map.bpm_at(10.0) < o.map.bpm_at(80.0), "tempo should rise");
    assert!((o.map.bpm_at(10.0) - 120.7).abs() < 1.5 && (o.map.bpm_at(80.0) - 125.3).abs() < 1.5);
    // Not more detail than a drift needs.
    assert!(o.map.len() <= 12, "{} anchors", o.map.len());
}

#[test]
fn step_change_puts_an_anchor_at_the_change() {
    let dur = 80.0;
    let change = 40.0;
    let beats = beats_of(|t| if t < change { 120.0 } else { 100.0 }, 0.4, dur);
    let o = analyse(&beats, dur, GridMode::Auto);
    assert!(o.map.is_variable());
    assert!(o.hit_rate > 0.95, "hit rate {}", o.hit_rate);
    let near = o.map.anchors().iter().any(|a| (a.secs - change).abs() < 1.0);
    assert!(near, "no anchor near the change: {:?}", o.map.anchors());
    assert!(o.map.len() <= 4, "a single change needs few anchors: {:?}", o.map.anchors());
    assert!((o.map.bpm_at(20.0) - 120.0).abs() < 0.5 && (o.map.bpm_at(60.0) - 100.0).abs() < 0.5);
}

#[test]
fn rubato_section_is_followed() {
    let dur = 80.0;
    let tempo = |t: f64| {
        if (30.0..50.0).contains(&t) {
            110.0 * (1.0 + 0.06 * (2.0 * std::f64::consts::PI * (t - 30.0) / 10.0).sin())
        } else {
            110.0
        }
    };
    let beats = beats_of(tempo, 0.3, dur);
    let rigid = analyse(&beats, dur, GridMode::Steady);
    let o = analyse(&beats, dur, GridMode::Auto);
    assert!(o.map.is_variable());
    assert!(
        o.hit_rate > 0.9 && o.hit_rate > rigid.hit_rate,
        "hit {} vs rigid {}",
        o.hit_rate,
        rigid.hit_rate
    );
    // Detail goes where the tempo moves: most anchors are in or next to the rubato section.
    let inside = o.map.anchors().iter().filter(|a| (26.0..54.0).contains(&a.secs)).count();
    assert!(inside * 2 >= o.map.len(), "anchors {:?}", o.map.anchors());
}

#[test]
fn noise_has_no_variable_grid() {
    // No beat to follow: whatever the global detector says, no variable map is invented.
    let n = SR as usize * 30;
    let mut seed = 7u32;
    let audio: Vec<f32> = (0..n)
        .map(|_| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((seed >> 9) as f32 / (1u32 << 23) as f32 - 1.0) * 0.3
        })
        .collect();
    let map = grid_from_mono(&audio, SR, GridMode::Variable);
    assert!(map.is_none_or(|m| !m.is_variable()), "noise got a variable grid");
}
