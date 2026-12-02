//! Downbeat detection on synthesised drum patterns with a known downbeat: kick on beat 1, snare
//! on 2 and 4, a bass note change every bar; variants with a pick-up before the first bar, a
//! breakdown without kick, a tempo change, a waltz and an unaccented metronome.

use djcraft_analysis::bars::BarSource;
use djcraft_analysis::downbeat::{self, MIN_CONFIDENCE};
use djcraft_analysis::TempoMap;

const SR: u32 = 44_100;
const TAU: f32 = std::f32::consts::TAU;

#[derive(Clone, Copy, PartialEq)]
enum Kick {
    /// Kick on beat 1 only.
    One,
    /// Kick on beats 1 and 3, the third a little softer.
    OneThree,
    /// Kick on every beat.
    Floor,
    /// Kick on beats 1 and 3 at the same strength (beats 1 and 3 cannot be told apart).
    OneThreeEven,
    /// No accents at all: an identical click on every beat.
    Metronome,
}

#[derive(Clone)]
struct Pattern {
    name: &'static str,
    bars: usize,
    beats_per_bar: usize,
    /// Beats before the first bar (hi-hats only).
    pickup: usize,
    kick: Kick,
    snare: bool,
    hats: bool,
    bass_change: bool,
    /// Bars (inclusive start, exclusive end) without kick.
    breakdown: Option<(usize, usize)>,
    /// Bars per section: the pad/bass line and the hats change every section.
    section_bars: Option<usize>,
}

impl Pattern {
    fn new(name: &'static str) -> Pattern {
        Pattern {
            name,
            bars: 24,
            beats_per_bar: 4,
            pickup: 0,
            kick: Kick::OneThree,
            snare: true,
            hats: true,
            bass_change: true,
            breakdown: None,
            section_bars: None,
        }
    }
}

struct Noise(u32);
impl Noise {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (self.0 >> 9) as f32 / (1u32 << 23) as f32 - 1.0
    }
}

/// Render `p` on the beats of `grid` (beat number 0 is the first beat of the pick-up).
fn render(p: &Pattern, grid: &TempoMap, seed: u32) -> Vec<f32> {
    let total_beats = p.pickup + p.bars * p.beats_per_bar;
    let end = grid.secs_of_beat(total_beats as f64) + 1.0;
    let mut v = vec![0.0f32; (end * f64::from(SR)) as usize];
    let mut noise = Noise(seed);
    for s in v.iter_mut() {
        *s = noise.next() * 0.005;
    }
    let mut add = |at: f64, len_s: f32, f: &mut dyn FnMut(f32) -> f32| {
        let start = (at * f64::from(SR)) as usize;
        for i in 0..(len_s * SR as f32) as usize {
            if let Some(s) = v.get_mut(start + i) {
                *s += f(i as f32 / SR as f32);
            }
        }
    };
    let roots = [55.0f32, 43.65, 65.41, 49.0];
    for k in 0..total_beats {
        let t = grid.secs_of_beat(k as f64);
        let next = grid.secs_of_beat(k as f64 + 1.0);
        if k < p.pickup {
            // Pick-up: closed hats on the beat, nothing else.
            let mut n = Noise(seed ^ k as u32);
            add(t, 0.05, &mut |t| (n.next() - 0.5) * (-t * 100.0).exp() * 0.2);
            continue;
        }
        let j = k - p.pickup;
        let (bar, pos) = (j / p.beats_per_bar, j % p.beats_per_bar);
        let section = p.section_bars.map(|s| bar / s).unwrap_or(0);
        let in_breakdown = p.breakdown.is_some_and(|(a, b)| bar >= a && bar < b);
        if p.kick == Kick::Metronome {
            add(t, 0.01, &mut |t| (TAU * 2000.0 * t).sin() * (1.0 - t / 0.01) * 0.5);
            continue;
        }
        let kick_amp = match (p.kick, pos) {
            (_, _) if in_breakdown => 0.0,
            (Kick::One, 0) => 0.9,
            (Kick::OneThree, 0) => 0.9,
            (Kick::OneThree, 2) if p.beats_per_bar == 4 => 0.65,
            (Kick::OneThreeEven, 0 | 2) => 0.9,
            (Kick::Floor, _) => 0.85,
            _ => 0.0,
        };
        if kick_amp > 0.0 {
            add(t, 0.15, &mut |t| {
                (TAU * (50.0 + 80.0 * (-t * 30.0).exp()) * t).sin() * (-t * 18.0).exp() * kick_amp
            });
        }
        let backbeat = if p.beats_per_bar == 4 { pos == 1 || pos == 3 } else { pos != 0 };
        if p.snare && backbeat && !in_breakdown {
            let mut n = Noise(seed ^ (k as u32).wrapping_mul(7919));
            add(t, 0.15, &mut |t| {
                n.next() * (-t * 25.0).exp() * 0.5 + (TAU * 190.0 * t).sin() * (-t * 30.0).exp() * 0.3
            });
        }
        if p.hats {
            let mut n = Noise(seed ^ (k as u32).wrapping_mul(104_729));
            let mut prev = 0.0f32;
            add(t + (next - t) * 0.5, 0.04, &mut |t| {
                let x = n.next();
                let hp = x - prev;
                prev = x;
                hp * (-t * 120.0).exp() * if section % 2 == 1 { 0.3 } else { 0.15 }
            });
        }
        // A bass note per bar, from a four-chord loop; a new section moves the loop.
        if pos == 0 {
            let root = if p.bass_change { roots[(bar + section) % 4] } else { roots[0] };
            let len = (grid.secs_of_beat((k + p.beats_per_bar) as f64) - t) as f32;
            let amp = if section % 2 == 1 { 0.25 } else { 0.35 };
            add(t, len, &mut |t| {
                let env = (t / 0.01).min(1.0) * (1.0 - 0.3 * t / len);
                ((TAU * root * t).sin() + 0.4 * (TAU * 2.0 * root * t).sin()) * env * amp
            });
            // Odd sections bring in a pad chord (a new layer, as a phrase change would).
            if section % 2 == 1 {
                add(t, len, &mut |t| {
                    let env = (t / 0.05).min(1.0);
                    ((TAU * 220.0 * t).sin() + (TAU * 261.6 * t).sin() + (TAU * 329.6 * t).sin()) * env * 0.12
                });
            }
        }
    }
    v
}

fn constant(bpm: f64) -> TempoMap {
    TempoMap::constant(bpm, 0.31).unwrap()
}

struct Outcome {
    hit: bool,
    detected: bool,
    confidence: f32,
    metre_ok: bool,
}

fn run(p: &Pattern, grid: &TempoMap, seed: u32) -> Outcome {
    let audio = render(p, grid, seed);
    let est = downbeat::estimate_detailed(&audio, SR, grid);
    let want = (p.pickup % p.beats_per_bar) as u8;
    Outcome {
        hit: est.bars.offset == want && est.bars.beats_per_bar as usize == p.beats_per_bar,
        detected: est.bars.source == BarSource::Detected,
        confidence: est.bars.confidence,
        metre_ok: est.bars.beats_per_bar as usize == p.beats_per_bar,
    }
}

fn clear_patterns() -> Vec<Pattern> {
    let mut v = vec![
        Pattern::new("kick 1+3, snare 2+4, bass"),
        Pattern { kick: Kick::One, ..Pattern::new("kick on 1, snare 2+4, bass") },
        Pattern { kick: Kick::Floor, ..Pattern::new("four on the floor, clap 2+4, bass") },
        Pattern { kick: Kick::Floor, hats: false, ..Pattern::new("four on the floor, no hats") },
    ];
    for n in 1..=3 {
        let name = ["pick-up 1 beat", "pick-up 2 beats", "pick-up 3 beats"][n - 1];
        v.push(Pattern { pickup: n, ..Pattern::new(name) });
    }
    v.push(Pattern { breakdown: Some((8, 16)), ..Pattern::new("8-bar breakdown without kick") });
    v.push(Pattern { beats_per_bar: 3, snare: true, ..Pattern::new("3/4 waltz (kick 1, snare 2+3)") });
    v.push(Pattern {
        beats_per_bar: 3,
        pickup: 1,
        kick: Kick::One,
        ..Pattern::new("3/4 waltz with a 1-beat pick-up")
    });
    v.push(Pattern { bars: 48, section_bars: Some(8), ..Pattern::new("8-bar sections") });
    v
}

#[test]
fn downbeat_hit_rate_on_synthetic_patterns() {
    let mut total = 0;
    let mut hits = 0;
    println!("{:<44} {:>6} {:>6} {:>8}", "pattern", "hits", "of", "min conf");
    for p in clear_patterns() {
        let (mut h, mut n, mut min_conf) = (0, 0, 1.0f32);
        for (i, bpm) in [92.0, 110.0, 124.0, 138.0, 150.0].into_iter().enumerate() {
            let o = run(&p, &constant(bpm), 17 + i as u32 * 31);
            n += 1;
            h += usize::from(o.hit && o.detected);
            min_conf = min_conf.min(o.confidence);
            assert!(
                o.hit || !o.detected,
                "{}: detected the wrong downbeat at {bpm} BPM (metre ok: {})",
                p.name,
                o.metre_ok
            );
        }
        println!("{:<44} {:>6} {:>6} {:>8.2}", p.name, h, n, min_conf);
        total += n;
        hits += h;
        assert_eq!(h, n, "{}: every clear case must be found", p.name);
    }
    println!("downbeat hit rate: {hits}/{total}");
}

#[test]
fn ambiguous_patterns_are_not_reported_as_detected_when_wrong() {
    // Kicks and snares identical on beats 1 and 3 and no bass movement: beat level evidence
    // cannot separate the two phases, so the answer is either right or low confidence.
    let (mut wrong, mut guessed, mut right, mut n) = (0, 0, 0, 0);
    for (i, bpm) in [96.0, 110.0, 124.0, 138.0].into_iter().enumerate() {
        for pickup in [0usize, 1, 2, 3] {
            let p =
                Pattern { kick: Kick::OneThreeEven, bass_change: false, pickup, ..Pattern::new("ambiguous") };
            let o = run(&p, &constant(bpm), 40 + i as u32);
            n += 1;
            match (o.detected, o.hit) {
                (true, true) => right += 1,
                (true, false) => wrong += 1,
                _ => guessed += 1,
            }
        }
    }
    println!("ambiguous kick 1+3, no bass change: {right} right, {guessed} left as a guess, {wrong} confidently wrong, of {n}");
    assert_eq!(wrong, 0);
}

#[test]
fn an_unaccented_metronome_has_low_confidence() {
    let p = Pattern { kick: Kick::Metronome, ..Pattern::new("metronome") };
    for bpm in [100.0, 128.0, 140.0] {
        let grid = constant(bpm);
        let est = downbeat::estimate_detailed(&render(&p, &grid, 5), SR, &grid);
        println!("metronome {bpm}: confidence {:.3} margin {:.3}", est.bars.confidence, est.margin);
        assert!(est.bars.confidence < MIN_CONFIDENCE, "{bpm} BPM: {}", est.bars.confidence);
        assert!(est.bars.is_guessed(), "low confidence stays a guess");
        assert_eq!((est.bars.offset, est.bars.beats_per_bar), (0, 4), "today's behaviour");
    }
}

#[test]
fn the_downbeat_holds_across_a_tempo_change() {
    // 124 BPM for 12 bars, then 112 BPM; one pick-up beat.
    let grid = TempoMap::new(&[(0.31, 0.0), (0.31 + 49.0 * 60.0 / 124.0, 49.0)], 112.0).unwrap();
    let p = Pattern { pickup: 1, bars: 28, ..Pattern::new("tempo change") };
    let audio = render(&p, &grid, 3);
    let est = downbeat::estimate_detailed(&audio, SR, &grid);
    assert_eq!(est.bars.source, BarSource::Detected, "confidence {}", est.bars.confidence);
    assert_eq!(est.bars.offset, 1);
    // One value for the whole map: both sides of the anchor agree.
    let g = grid.with_bars(est.bars);
    assert!(g.is_downbeat(1) && g.is_downbeat(49 + 4 * 3) && g.is_downbeat(1 + 4 * 20));
}

#[test]
fn phrase_boundaries_are_found_when_sections_are_regular() {
    let mut found = 0;
    let mut tried = 0;
    for (i, bpm) in [100.0, 118.0, 128.0, 140.0].into_iter().enumerate() {
        let p = Pattern { bars: 56, section_bars: Some(8), pickup: i % 4, ..Pattern::new("8-bar sections") };
        let grid = constant(bpm);
        let est = downbeat::estimate_detailed(&render(&p, &grid, 9 + i as u32), SR, &grid);
        tried += 1;
        // Bars are counted from the grid's beat zero; the first bar starts after the pick-up.
        let bar0 = (p.pickup as i64 - i64::from(est.bars.offset)).div_euclid(4);
        let phase = (i64::from(est.bars.phrase_offset) - bar0).rem_euclid(8);
        if est.bars.phrase_bars == 8 && phase == 0 {
            found += 1;
        }
        println!(
            "sections at {bpm}: phrase {} offset {} (want phase 0, got {phase})",
            est.bars.phrase_bars, est.bars.phrase_offset
        );
    }
    println!("phrase hit rate: {found}/{tried}");
    assert_eq!(found, tried);
    // Sixteen-bar sections read as 16-bar phrases.
    let p = Pattern { bars: 96, section_bars: Some(16), ..Pattern::new("16-bar sections") };
    let grid = constant(124.0);
    let est = downbeat::estimate_detailed(&render(&p, &grid, 2), SR, &grid);
    assert_eq!((est.bars.phrase_bars, est.bars.phrase_offset), (16, 0), "{:?}", est.bars);
}

#[test]
fn the_whole_pipeline_reports_detected_bars() {
    let p = Pattern { pickup: 2, ..Pattern::new("pipeline") };
    let grid = constant(126.0);
    let audio = djcraft_analysis::DecodedAudio {
        samples: render(&p, &grid, 11).iter().flat_map(|s| [*s, *s]).collect(),
        sample_rate: SR,
    };
    let a = djcraft_analysis::analyze_audio(&audio).unwrap();
    let bars = a.bars.unwrap();
    assert_eq!(bars.source, BarSource::Detected, "{bars:?}");
    let g = a.grid().unwrap();
    // The downbeat is the third beat of the grid, whatever beat the tempo tracker called first.
    let t = grid.secs_of_beat(2.0);
    assert!(
        (g.nearest_downbeat_secs(t) - t).abs() < 0.03,
        "downbeat {} want {t}",
        g.nearest_downbeat_secs(t)
    );
    assert!(!g.bars().is_guessed());
}
