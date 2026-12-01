//! Separator tests on synthetic mixes whose sources are known.

use super::cache::{content_hash, CacheKey, StemCache};
use super::dsp::DspSeparator;
use super::*;
use std::f32::consts::PI;

const SR: u32 = 44_100;

/// Deterministic white noise in -1..1.
struct Lcg(u32);
impl Lcg {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (self.0 >> 8) as f32 / (1u32 << 23) as f32 - 1.0
    }
}

/// Four known sources (interleaved stereo), indexed like [`Stem::index`]:
/// a centre-panned vibrato "voice" melody, a kick + hi-hat pattern, a bass line
/// and a sustained, stereo-wide chord.
fn sources(secs: f32) -> [Vec<f32>; 4] {
    let frames = (SR as f32 * secs) as usize;
    let mut out: [Vec<f32>; 4] = std::array::from_fn(|_| vec![0.0; frames * 2]);
    let beat = SR as f32 * 60.0 / 120.0;
    let mut noise = Lcg(1);
    let melody = [440.0f32, 493.9, 523.3, 587.3, 523.3, 659.3, 587.3, 493.9];
    let bass_notes = [55.0f32, 55.0, 73.4, 82.4];
    let chord = [261.6f32, 329.6, 392.0, 523.3];
    let (mut voice_phase, mut bass_phase) = (0.0f32, 0.0f32);
    for i in 0..frames {
        let t = i as f32 / SR as f32;
        // Voice: melody note every half second, 5.5 Hz vibrato of ±40 cents, 8 harmonics.
        let note = melody[((t * 2.0) as usize) % melody.len()];
        let f0 = note * 2f32.powf(0.4 / 12.0 * (2.0 * PI * 5.5 * t).sin());
        voice_phase = (voice_phase + f0 / SR as f32).fract();
        let in_note = (t * 2.0).fract();
        let env = (in_note * 20.0).min(1.0) * ((1.0 - in_note) * 20.0).min(1.0);
        let v: f32 =
            (1..=8).map(|k| (2.0 * PI * k as f32 * voice_phase).sin() / k as f32).sum::<f32>() * 0.12 * env;
        out[0][2 * i] = v;
        out[0][2 * i + 1] = v;

        // Drums: kick on every beat (pitch sweep 150 → 45 Hz + click), hat on off-beats.
        let in_beat = (i as f32 % beat) / SR as f32;
        // Phase of an exponential sweep 150 → 45 Hz (integral of the frequency).
        let kick_phase = 2.0 * PI * (45.0 * in_beat + 105.0 * 0.02 * (1.0 - (-in_beat / 0.02).exp()));
        let kick = (kick_phase.sin() * (-in_beat / 0.12).exp() * 0.6)
            + if in_beat < 0.003 { noise.next() * 0.4 } else { 0.0 };
        let off = ((i as f32 + beat / 2.0) % beat) / SR as f32;
        let hat = if off < 0.03 { noise.next() * 0.15 * (-off / 0.01).exp() } else { 0.0 };
        out[1][2 * i] = kick + hat;
        out[1][2 * i + 1] = kick + hat;

        // Bass: one note per beat, 3 harmonics, plucked envelope.
        let bn = bass_notes[((i as f32 / beat) as usize) % bass_notes.len()];
        bass_phase = (bass_phase + bn / SR as f32).fract();
        let benv = 0.3 + 0.7 * (-in_beat / 0.3).exp();
        let b = ((2.0 * PI * bass_phase).sin()
            + 0.4 * (4.0 * PI * bass_phase).sin()
            + 0.2 * (6.0 * PI * bass_phase).sin())
            * 0.25
            * benv;
        out[2][2 * i] = b;
        out[2][2 * i + 1] = b;

        // Pad: sustained chord, detuned and phase-shifted between channels (wide).
        let (mut l, mut r) = (0.0, 0.0);
        for (j, f) in chord.iter().enumerate() {
            l += (2.0 * PI * f * 1.002 * t + j as f32).sin();
            r += (2.0 * PI * f * 0.998 * t + 2.0 * j as f32 + 1.0).sin();
        }
        out[3][2 * i] = l * 0.05;
        out[3][2 * i + 1] = r * 0.05;
    }
    out
}

fn mix(src: &[Vec<f32>; 4]) -> Vec<f32> {
    (0..src[0].len()).map(|i| src.iter().map(|s| s[i]).sum()).collect()
}

fn dot(a: &[f32], b: &[f32]) -> f64 {
    a.iter().zip(b).map(|(x, y)| *x as f64 * *y as f64).sum()
}

fn separate(audio: &[f32]) -> F32Stems {
    let mut sink = F32Stems::default();
    DspSeparator::new().separate(audio, SR, &SeparationControl::new(), &mut sink).unwrap();
    sink
}

#[test]
fn stems_sum_back_to_the_mix() {
    let src = sources(3.0);
    let m = mix(&src);
    let out = separate(&m);
    for s in &out.stems {
        assert_eq!(s.len(), m.len());
    }
    let peak = m.iter().fold(0.0f32, |a, v| a.max(v.abs()));
    let err = (0..m.len())
        .map(|i| (out.stems.iter().map(|s| s[i]).sum::<f32>() - m[i]).abs())
        .fold(0.0f32, f32::max);
    assert!(err < peak * 1e-4, "reconstruction error {err} (peak {peak})");
}

#[test]
fn block_size_does_not_change_the_result() {
    let src = sources(2.0);
    let m = mix(&src);
    let a = separate(&m);
    let mut b = F32Stems::default();
    DspSeparator::with_block_frames(7).separate(&m, SR, &SeparationControl::new(), &mut b).unwrap();
    for (x, y) in a.stems.iter().zip(&b.stems) {
        let d = x.iter().zip(y).map(|(p, q)| (p - q).abs()).fold(0.0f32, f32::max);
        assert!(d < 1e-4, "blocked result differs by {d}");
    }
}

/// Each source ends up mostly in its own stem. Also prints the measured separation
/// (`cargo test -p djcraft-analysis stems -- --nocapture`), quoted in docs/STEMS.md.
#[test]
fn each_stem_holds_its_source() {
    let src = sources(8.0);
    let m = mix(&src);
    let out = separate(&m);
    // share[x][j]: fraction of source j (by projection) that went into stem x.
    let mut share = [[0.0f64; 4]; 4];
    for x in 0..4 {
        for j in 0..4 {
            share[x][j] = dot(&out.stems[x], &src[j]) / dot(&src[j], &src[j]);
        }
    }
    for stem in Stem::ALL {
        let x = stem.index();
        let e = dot(&src[x], &src[x]);
        let diff: Vec<f32> = out.stems[x].iter().zip(&src[x]).map(|(a, b)| a - b).collect();
        let sdr = 10.0 * (e / dot(&diff, &diff)).log10();
        eprintln!(
            "{:>7}: SDR {sdr:5.1} dB, share of vocals/drums/bass/other sources = {:.2} {:.2} {:.2} {:.2}",
            stem.label(),
            share[x][0],
            share[x][1],
            share[x][2],
            share[x][3]
        );
    }
    for stem in Stem::ALL {
        let j = stem.index();
        // Most of each source lands in its own stem...
        assert!(share[j][j] > 0.5, "{}: own share {:.2}", stem.label(), share[j][j]);
        for x in 0..4 {
            if x != j {
                // ...and far less of it in any other stem.
                assert!(
                    share[j][j] > 2.0 * share[x][j],
                    "{} source leaks into {}: {:.2} vs {:.2}",
                    stem.label(),
                    Stem::ALL[x].label(),
                    share[x][j],
                    share[j][j]
                );
            }
        }
    }
}

#[test]
fn compact_stems_match_and_derive_other() {
    let src = sources(1.5);
    let m = mix(&src);
    let full = separate(&m);
    let stems = separate_compact(&DspSeparator::new(), &m, SR, &SeparationControl::new()).unwrap();
    assert_eq!(stems.frames(), m.len() / 2);
    assert!(stems.memory_bytes() < m.len() * 4 * 2, "compact form is smaller than two f32 copies");
    for stem in Stem::ALL {
        let r = stems.render(stem, &m);
        let peak = full.stems[stem.index()].iter().fold(1e-3f32, |a, v| a.max(v.abs()));
        let d = r.iter().zip(&full.stems[stem.index()]).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
        assert!(d < peak * 1e-3, "{}: compact differs by {d}", stem.label());
    }
    assert_eq!(stems.frame_at(Stem::Vocals, -1), (0.0, 0.0));
    assert_eq!(stems.frame_at(Stem::Vocals, stems.frames() as i64), (0.0, 0.0));
}

#[test]
fn cancel_stops_the_job() {
    let m = mix(&sources(1.0));
    let ctl = SeparationControl::new();
    ctl.cancel();
    let r = DspSeparator::new().separate(&m, SR, &ctl, &mut F32Stems::default());
    assert!(matches!(r, Err(StemError::Cancelled)));
    assert!(matches!(
        DspSeparator::new().separate(&[], SR, &SeparationControl::new(), &mut F32Stems::default()),
        Err(StemError::Empty)
    ));
}

#[test]
fn hostile_samples_do_not_poison_the_output() {
    let mut m = mix(&sources(0.5));
    m[1000] = f32::NAN;
    m[2001] = f32::INFINITY;
    let stems = separate_compact(&DspSeparator::new(), &m, SR, &SeparationControl::new()).unwrap();
    for stem in [Stem::Vocals, Stem::Drums, Stem::Bass] {
        assert!(stems.render(stem, &m).iter().all(|v| v.is_finite()));
    }
}

#[test]
fn cache_roundtrip_rejects_bad_files_and_evicts_oldest() {
    let dir = tempfile::tempdir().unwrap();
    let m = mix(&sources(0.5));
    let stems = separate_compact(&DspSeparator::new(), &m, SR, &SeparationControl::new()).unwrap();
    let frames = stems.frames();
    let key = |h: u128| CacheKey { content_hash: h, separator: "dsp", version: 1, sample_rate: SR };
    let cache = StemCache::new(dir.path().to_path_buf(), stems.memory_bytes() as u64 * 2 + 1024);

    cache.store(&key(1), &stems).unwrap();
    let back = cache.load(&key(1), frames).expect("cached");
    assert_eq!(back.render(Stem::Drums, &m), stems.render(Stem::Drums, &m));
    assert!(cache.load(&key(2), frames).is_none(), "a different key is a miss");

    // A truncated file is rejected (and removed).
    cache.store(&key(3), &stems).unwrap();
    let p3 = dir.path().join(format!("{:032x}-dsp-v1-{SR}.stems", 3u128));
    let bytes = std::fs::read(&p3).unwrap();
    std::fs::write(&p3, &bytes[..bytes.len() / 2]).unwrap();
    assert!(cache.load(&key(3), frames).is_none());
    assert!(!p3.exists());

    // Room for two entries: storing a third evicts the least recently used.
    cache.store(&key(4), &stems).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    let _ = cache.load(&key(1), frames); // key 1 is now the most recent
    cache.store(&key(5), &stems).unwrap();
    assert!(cache.size_bytes() <= stems.memory_bytes() as u64 * 2 + 1024);
    assert!(cache.load(&key(5), frames).is_some(), "newest entry kept");
    assert!(cache.load(&key(4), frames).is_none(), "least recently used entry evicted");
    assert!(cache.load(&key(1), frames).is_some(), "recently used entry kept");
    // An entry whose length does not match the track is a miss.
    assert!(cache.load(&key(5), frames + 1).is_none());
}

#[test]
fn content_hash_follows_content() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b, c) = (dir.path().join("a"), dir.path().join("b"), dir.path().join("c"));
    std::fs::write(&a, b"same bytes").unwrap();
    std::fs::write(&b, b"same bytes").unwrap();
    std::fs::write(&c, b"other bytes").unwrap();
    assert_eq!(content_hash(&a).unwrap(), content_hash(&b).unwrap());
    assert_ne!(content_hash(&a).unwrap(), content_hash(&c).unwrap());
}

#[test]
fn stem_ids_round_trip() {
    for s in Stem::ALL {
        assert_eq!(Stem::parse(s.id()), Some(s));
        assert_eq!(Stem::from_index(s.index()), Some(s));
    }
    assert_eq!(Stem::parse("nope"), None);
}
