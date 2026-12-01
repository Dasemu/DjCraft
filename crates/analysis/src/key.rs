//! Musical key detection via chroma profiles (Krumhansl–Schmuckler) with Camelot output.

use crate::stft::Stft;
use serde::{Deserialize, Serialize};

// Large FFT: at 100 Hz a semitone is only ~6 Hz, so we need ~2.7 Hz bins.
const FFT_SIZE: usize = 16384;
const HOP: usize = 8192;

const NOTE_NAMES: [&str; 12] = ["C", "C#", "D", "Eb", "E", "F", "F#", "G", "Ab", "A", "Bb", "B"];

// Krumhansl–Kessler key profiles.
const MAJOR_PROFILE: [f32; 12] = [6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88];
const MINOR_PROFILE: [f32; 12] = [6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17];

/// A musical key: root pitch class (0 = C) and mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Key {
    /// Pitch class of the root, `0..12` with C = 0.
    pub root: u8,
    /// `true` for minor, `false` for major.
    pub minor: bool,
}

impl Key {
    /// Construct a key (root is wrapped into `0..12`).
    pub fn new(root: u8, minor: bool) -> Self {
        Self { root: root % 12, minor }
    }

    /// Standard name, e.g. `"F# minor"`.
    pub fn name(&self) -> String {
        format!("{} {}", NOTE_NAMES[self.root as usize], if self.minor { "minor" } else { "major" })
    }

    /// Short name, e.g. `"F#m"` / `"C"`.
    pub fn short_name(&self) -> String {
        if self.minor {
            format!("{}m", NOTE_NAMES[self.root as usize])
        } else {
            NOTE_NAMES[self.root as usize].to_string()
        }
    }

    /// Camelot wheel code, e.g. `"8A"` for A minor, `"8B"` for C major.
    pub fn camelot(&self) -> String {
        // Camelot number for major keys: C=8, moving by fifths adds 1.
        // Fifth steps from C: n fifths = root*7 mod 12 → number = (8 + n - 1) % 12 + 1.
        let root = if self.minor {
            // Relative major is three semitones up.
            (self.root + 3) % 12
        } else {
            self.root
        };
        // Number of fifths from C to `root`: solve root = 7*n mod 12 → n = root*7 mod 12
        let fifths = (root as u32 * 7) % 12;
        let number = (8 + fifths - 1) % 12 + 1;
        format!("{}{}", number, if self.minor { "A" } else { "B" })
    }

    /// Parse a Camelot code (`"8A"`, `"12B"`).
    pub fn from_camelot(code: &str) -> Option<Key> {
        let code = code.trim().to_ascii_uppercase();
        let (num, mode) = code.split_at(code.len().checked_sub(1)?);
        let number: u32 = num.parse().ok()?;
        if !(1..=12).contains(&number) {
            return None;
        }
        let minor = match mode {
            "A" => true,
            "B" => false,
            _ => return None,
        };
        // Invert: fifths = (number - 8) mod 12; root_major = fifths*7 mod 12.
        let fifths = (number + 12 - 8) % 12;
        let major_root = (fifths * 7) % 12;
        let root = if minor { (major_root + 9) % 12 } else { major_root };
        Some(Key::new(root as u8, minor))
    }

    /// Camelot-compatible keys (same number ±1, and the relative major/minor).
    pub fn is_compatible(&self, other: &Key) -> bool {
        let a = self.camelot();
        let b = other.camelot();
        let na: i32 = a[..a.len() - 1].parse().unwrap_or(0);
        let nb: i32 = b[..b.len() - 1].parse().unwrap_or(0);
        let diff = ((na - nb).rem_euclid(12)).min((nb - na).rem_euclid(12));
        if self.minor == other.minor {
            diff <= 1
        } else {
            diff == 0
        }
    }
}

impl std::fmt::Display for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({})", self.short_name(), self.camelot())
    }
}

/// Accumulate a 12-bin chroma vector over the whole signal.
pub fn chroma(mono: &[f32], sample_rate: u32) -> [f32; 12] {
    let mut chroma = [0.0f32; 12];
    if mono.len() < FFT_SIZE {
        return chroma;
    }
    let mut stft = Stft::new(FFT_SIZE);
    let bins = stft.bins();
    let mut mags = vec![0.0f32; bins];
    // Precompute bin -> pitch class and weight for 100 Hz .. 5 kHz. Below 100 Hz
    // the Hann main lobe is wider than a semitone, so bass is read via harmonics.
    let mut bin_pc: Vec<(usize, u8, f32)> = Vec::new();
    for k in 1..bins {
        let f = stft.bin_freq(k, sample_rate);
        if !(100.0..=5_000.0).contains(&f) {
            continue;
        }
        let midi = 69.0 + 12.0 * (f / 440.0).log2();
        let nearest = midi.round();
        // Only count bins within ±0.35 semitone of a note centre.
        if (midi - nearest).abs() > 0.35 {
            continue;
        }
        let pc = ((nearest as i32).rem_euclid(12)) as u8;
        // Flat up to 2 kHz, then roll off (upper harmonics confuse the result).
        let weight = if f < 2_000.0 { 1.0 } else { 1.0 / (1.0 + ((f - 2_000.0) / 1_500.0).powi(2)) };
        bin_pc.push((k, pc, weight));
    }
    // A full-scale sine yields a peak magnitude of ~N/4 with a Hann window.
    let norm = 4.0 / FFT_SIZE as f32;
    let n_frames = (mono.len() - FFT_SIZE) / HOP + 1;
    for fidx in 0..n_frames {
        let start = fidx * HOP;
        stft.magnitudes(&mono[start..start + FFT_SIZE], &mut mags);
        for &(k, pc, w) in &bin_pc {
            // Mild log compression: loud notes still dominate, noise doesn't.
            chroma[pc as usize] += (1.0 + 10.0 * mags[k] * norm).ln() * w;
        }
    }
    let max = chroma.iter().cloned().fold(0.0f32, f32::max);
    if max > 0.0 {
        chroma.iter_mut().for_each(|c| *c /= max);
    }
    chroma
}

/// Pearson correlation between two 12-vectors.
fn correlation(a: &[f32; 12], b: &[f32; 12]) -> f32 {
    let ma = a.iter().sum::<f32>() / 12.0;
    let mb = b.iter().sum::<f32>() / 12.0;
    let mut num = 0.0;
    let mut da = 0.0;
    let mut db = 0.0;
    for i in 0..12 {
        let x = a[i] - ma;
        let y = b[i] - mb;
        num += x * y;
        da += x * x;
        db += y * y;
    }
    num / (da * db).sqrt().max(1e-9)
}

/// Pick the key whose profile best matches a chroma vector.
pub fn key_from_chroma(chroma: &[f32; 12]) -> Option<Key> {
    if chroma.iter().all(|c| *c <= 0.0) {
        return None;
    }
    let mut best: Option<(f32, Key)> = None;
    for root in 0..12u8 {
        for (minor, profile) in [(false, &MAJOR_PROFILE), (true, &MINOR_PROFILE)] {
            let mut rotated = [0.0f32; 12];
            for i in 0..12 {
                rotated[(i + root as usize) % 12] = profile[i];
            }
            let c = correlation(chroma, &rotated);
            if best.map(|(b, _)| c > b).unwrap_or(true) {
                best = Some((c, Key::new(root, minor)));
            }
        }
    }
    best.map(|(_, k)| k)
}

/// Detect the key of a mono signal.
pub fn detect(mono: &[f32], sample_rate: u32) -> Option<Key> {
    let c = chroma(mono, sample_rate);
    key_from_chroma(&c)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chord(notes: &[(f32, f32)], sr: u32, secs: f32) -> Vec<f32> {
        let n = (sr as f32 * secs) as usize;
        (0..n)
            .map(|i| {
                let t = i as f32 / sr as f32;
                notes.iter().map(|(f, a)| (2.0 * std::f32::consts::PI * f * t).sin() * a).sum()
            })
            .collect()
    }

    #[test]
    fn camelot_mapping() {
        assert_eq!(Key::new(0, false).camelot(), "8B"); // C major
        assert_eq!(Key::new(9, true).camelot(), "8A"); // A minor
        assert_eq!(Key::new(7, false).camelot(), "9B"); // G major
        assert_eq!(Key::new(5, false).camelot(), "7B"); // F major
        assert_eq!(Key::new(6, true).camelot(), "11A"); // F# minor
        assert_eq!(Key::new(11, false).camelot(), "1B"); // B major
        for root in 0..12u8 {
            for minor in [false, true] {
                let k = Key::new(root, minor);
                assert_eq!(Key::from_camelot(&k.camelot()), Some(k));
            }
        }
    }

    #[test]
    fn compatibility() {
        let c = Key::new(0, false);
        assert!(c.is_compatible(&Key::new(9, true))); // Am
        assert!(c.is_compatible(&Key::new(7, false))); // G
        assert!(c.is_compatible(&Key::new(5, false))); // F
        assert!(!c.is_compatible(&Key::new(1, false))); // Db
    }

    #[test]
    fn detects_c_major_chord() {
        // Bass C, triad C E G, with the scale tones D F A B softly in the background.
        let s = chord(
            &[
                (65.41, 0.5),
                (130.81, 0.4),
                (164.81, 0.25),
                (196.0, 0.3),
                (261.63, 0.3),
                (329.63, 0.2),
                (392.0, 0.25),
                (293.66, 0.05),
                (349.23, 0.06),
                (440.0, 0.05),
                (493.88, 0.04),
            ],
            44_100,
            6.0,
        );
        assert_eq!(detect(&s, 44_100), Some(Key::new(0, false)));
    }

    #[test]
    fn detects_a_minor_chord() {
        // Bass A, triad A C E, natural minor scale tones B D F G softly.
        let s = chord(
            &[
                (55.0, 0.5),
                (110.0, 0.4),
                (130.81, 0.25),
                (164.81, 0.3),
                (220.0, 0.3),
                (261.63, 0.2),
                (329.63, 0.25),
                (246.94, 0.05),
                (293.66, 0.06),
                (349.23, 0.06),
                (392.0, 0.05),
            ],
            44_100,
            6.0,
        );
        assert_eq!(detect(&s, 44_100), Some(Key::new(9, true)));
    }

    #[test]
    fn silence_is_none() {
        assert_eq!(detect(&vec![0.0; 44_100 * 2], 44_100), None);
    }
}
