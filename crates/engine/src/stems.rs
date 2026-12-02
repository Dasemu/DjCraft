//! Per-stem playback control: gains, mute and solo for the four stems of a track.
//!
//! The deck mixes the stems into the source it reads from, *before* rate
//! conversion, so every transport feature (variable rate, key lock, loops, loop
//! roll, slicer, scratch, reverse, slip, timecode) treats the stem mix exactly like
//! the original track. Only vocals, drums and bass are stored; "other" is the mix
//! minus those three, so the read is
//!
//! ```text
//! out = g_other · mix + Σ_{s ∈ vocals, drums, bass} (g_s − g_other) · stem_s
//! ```
//!
//! With every gain at unity the deck reads the original track directly (bit-exact
//! bypass). Gains are smoothed per sample (≈15 ms one-pole) so mutes and solos are
//! click-free; until a track's stems arrive the smoothed gains are held at unity,
//! so the switch-over when separation finishes is click-free too.

use crate::state::AtomicF32;
use crate::track::Track;
pub use djcraft_analysis::stems::{Stem, Stems};
use djcraft_dsp::interp::SampleSource;
use std::sync::atomic::{AtomicBool, Ordering};

/// One-shot stem presets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StemShortcut {
    /// Toggle: vocals only (mutes drums, bass and other).
    Acapella,
    /// Toggle: everything but the vocals.
    Instrumental,
    /// Unmute and unsolo everything (fader levels are kept).
    Reset,
}

/// Per-deck stem state published to the UI.
#[derive(Debug)]
pub struct StemState {
    /// The loaded track has stems.
    pub available: AtomicBool,
    /// Fader gain per stem (0..1), indexed by [`Stem::index`].
    pub gain: [AtomicF32; 4],
    /// Mute per stem.
    pub mute: [AtomicBool; 4],
    /// Solo per stem.
    pub solo: [AtomicBool; 4],
    /// Per-stem effects: FX slot routing and stem filters.
    pub fx: crate::stemfx::StemFxState,
}

impl Default for StemState {
    fn default() -> Self {
        Self {
            available: AtomicBool::new(false),
            gain: std::array::from_fn(|_| AtomicF32::new(1.0)),
            mute: Default::default(),
            solo: Default::default(),
            fx: Default::default(),
        }
    }
}

impl StemState {
    /// Gain of `stem` after mute and solo, as the deck applies it (0..1).
    pub fn effective_gain(&self, stem: Stem) -> f32 {
        let mute = std::array::from_fn(|i| self.mute[i].load(Ordering::Relaxed));
        let solo = std::array::from_fn(|i| self.solo[i].load(Ordering::Relaxed));
        let gain = std::array::from_fn(|i| self.gain[i].get());
        effective(&gain, &mute, &solo)[stem.index()]
    }
}

fn effective(gain: &[f32; 4], mute: &[bool; 4], solo: &[bool; 4]) -> [f32; 4] {
    let any_solo = solo.iter().any(|s| *s);
    std::array::from_fn(|i| {
        let audible = if any_solo { solo[i] } else { !mute[i] };
        if audible {
            gain[i]
        } else {
            0.0
        }
    })
}

/// Deck-side stem controls (lives on the audio thread).
#[derive(Debug, Clone)]
pub struct StemMix {
    gain: [f32; 4],
    mute: [bool; 4],
    solo: [bool; 4],
    /// Smoothed applied gains.
    current: [f32; 4],
    /// Gains at the start of the block being rendered.
    block_start: [f32; 4],
    /// One-pole coefficient per sample.
    coeff: f32,
}

/// Snap distance for the smoother (reaching exactly the target enables bypass).
const SNAP: f32 = 1e-5;

impl StemMix {
    /// Controls at unity for `sample_rate`.
    pub fn new(sample_rate: u32) -> Self {
        let tau = 0.015 * sample_rate.max(1) as f32;
        Self {
            gain: [1.0; 4],
            mute: [false; 4],
            solo: [false; 4],
            current: [1.0; 4],
            block_start: [1.0; 4],
            coeff: (-1.0 / tau).exp(),
        }
    }

    /// Fader gain (clamped 0..1).
    pub fn set_gain(&mut self, stem: Stem, g: f32) {
        self.gain[stem.index()] = if g.is_finite() { g.clamp(0.0, 1.0) } else { 1.0 };
    }
    /// Mute.
    pub fn set_mute(&mut self, stem: Stem, on: bool) {
        self.mute[stem.index()] = on;
    }
    /// Solo.
    pub fn set_solo(&mut self, stem: Stem, on: bool) {
        self.solo[stem.index()] = on;
    }

    /// Apply a preset.
    pub fn shortcut(&mut self, s: StemShortcut) {
        const ACAPELLA: [bool; 4] = [false, true, true, true];
        const INSTRUMENTAL: [bool; 4] = [true, false, false, false];
        let pattern = match s {
            StemShortcut::Acapella => ACAPELLA,
            StemShortcut::Instrumental => INSTRUMENTAL,
            StemShortcut::Reset => [false; 4],
        };
        let active = self.mute == pattern && !self.solo.iter().any(|x| *x);
        self.solo = [false; 4];
        self.mute = if active { [false; 4] } else { pattern };
    }

    /// Reset mutes and solos (new track); fader levels stay where the DJ left them.
    pub fn reset_for_new_track(&mut self) {
        self.mute = [false; 4];
        self.solo = [false; 4];
        self.current = [1.0; 4];
        self.block_start = [1.0; 4];
    }

    fn targets(&self) -> [f32; 4] {
        effective(&self.gain, &self.mute, &self.solo)
    }

    /// Advance the smoother by `frames`; call once per block before reading. Without
    /// stems the gains are held at unity so stems that arrive later fade in from the
    /// original.
    pub fn begin_block(&mut self, frames: usize, has_stems: bool) {
        if !has_stems {
            self.current = [1.0; 4];
            self.block_start = [1.0; 4];
            return;
        }
        self.block_start = self.current;
        let targets = self.targets();
        let decay = self.coeff.powi(frames.min(i32::MAX as usize) as i32);
        for (c, t) in self.current.iter_mut().zip(targets) {
            *c = t + (*c - t) * decay;
            if (*c - t).abs() < SNAP {
                *c = t;
            }
        }
    }

    /// Whether the block can read the original track directly.
    #[inline]
    pub fn bypass(&self) -> bool {
        self.block_start == [1.0; 4] && self.current == [1.0; 4]
    }

    /// Gains at fraction `t` (0..=1) through the current block.
    #[inline]
    pub fn gains_at(&self, t: f32) -> [f32; 4] {
        std::array::from_fn(|i| self.block_start[i] + (self.current[i] - self.block_start[i]) * t)
    }

    /// Gains at the end of the current block.
    #[inline]
    pub fn gains_end(&self) -> [f32; 4] {
        self.current
    }

    /// Publish to the shared state.
    pub fn publish(&self, has_stems: bool, st: &StemState) {
        st.available.store(has_stems, Ordering::Relaxed);
        for i in 0..4 {
            st.gain[i].set(self.gain[i]);
            st.mute[i].store(self.mute[i], Ordering::Relaxed);
            st.solo[i].store(self.solo[i], Ordering::Relaxed);
        }
    }
}

/// A track read through the stem mix. Without stems (or with `gains == [1; 4]`)
/// it reads the track unchanged.
pub struct StemSource<'a> {
    track: &'a Track,
    stems: Option<&'a Stems>,
    /// `g_other` and `g_s − g_other` for vocals, drums and bass.
    w_mix: f32,
    w: [f32; 3],
}

impl<'a> StemSource<'a> {
    /// Source for `track` with per-stem `gains` (indexed by [`Stem::index`]).
    #[inline]
    pub fn new(track: &'a Track, gains: [f32; 4]) -> Self {
        let stems = track.stems().filter(|_| gains != [1.0; 4]);
        let g_o = gains[Stem::Other.index()];
        Self {
            track,
            stems,
            w_mix: g_o,
            w: [
                gains[Stem::Vocals.index()] - g_o,
                gains[Stem::Drums.index()] - g_o,
                gains[Stem::Bass.index()] - g_o,
            ],
        }
    }

    /// Plain read of the track.
    #[inline]
    pub fn original(track: &'a Track) -> Self {
        Self { track, stems: None, w_mix: 1.0, w: [0.0; 3] }
    }
}

impl SampleSource for StemSource<'_> {
    #[inline]
    fn frames(&self) -> usize {
        self.track.frames()
    }

    #[inline]
    fn frame_at(&self, pos: i64) -> (f32, f32) {
        let Some(stems) = self.stems else {
            return self.track.frame_at(pos);
        };
        let (ml, mr) = if self.w_mix != 0.0 { self.track.frame_at(pos) } else { (0.0, 0.0) };
        let mut l = ml * self.w_mix;
        let mut r = mr * self.w_mix;
        for (w, stem) in self.w.iter().zip([Stem::Vocals, Stem::Drums, Stem::Bass]) {
            if *w != 0.0 {
                let (sl, sr) = stems.frame_at(stem, pos);
                l += w * sl;
                r += w * sr;
            }
        }
        (l, r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solo_overrides_mute_and_shortcuts_toggle() {
        let mut m = StemMix::new(48_000);
        m.set_mute(Stem::Vocals, true);
        assert_eq!(m.targets(), [0.0, 1.0, 1.0, 1.0]);
        m.set_solo(Stem::Bass, true);
        assert_eq!(m.targets(), [0.0, 0.0, 1.0, 0.0]);
        m.shortcut(StemShortcut::Acapella);
        assert_eq!(m.targets(), [1.0, 0.0, 0.0, 0.0]);
        m.shortcut(StemShortcut::Acapella);
        assert_eq!(m.targets(), [1.0; 4], "pressing again returns to the full mix");
        m.shortcut(StemShortcut::Instrumental);
        assert_eq!(m.targets(), [0.0, 1.0, 1.0, 1.0]);
        m.shortcut(StemShortcut::Acapella);
        assert_eq!(m.targets(), [1.0, 0.0, 0.0, 0.0], "switching presets goes straight across");
    }

    #[test]
    fn gains_ramp_instead_of_jumping() {
        let mut m = StemMix::new(48_000);
        m.begin_block(64, true);
        assert!(m.bypass());
        m.set_mute(Stem::Drums, true);
        m.begin_block(64, true);
        let g = m.gains_end()[Stem::Drums.index()];
        assert!(g > 0.5 && g < 1.0, "first block only starts the fade: {g}");
        for _ in 0..100 {
            m.begin_block(512, true);
        }
        assert_eq!(m.gains_end()[Stem::Drums.index()], 0.0);
        // Without stems the gains are held at unity (nothing to fade from).
        m.begin_block(512, false);
        assert!(m.bypass());
    }

    // ---- deck integration ----

    use crate::deck::Deck;
    use djcraft_analysis::stems::{StemSink, StemsBuilder};
    use djcraft_analysis::TempoMap;
    use std::sync::Arc;

    const SR: u32 = 48_000;

    /// Four known parts (interleaved stereo) indexed by `Stem::index`.
    fn parts(secs: f32) -> [Vec<f32>; 4] {
        let frames = (SR as f32 * secs) as usize;
        let freqs = [440.0f32, 97.0, 55.0, 261.0];
        std::array::from_fn(|p| {
            let mut v = Vec::with_capacity(frames * 2);
            for i in 0..frames {
                let t = i as f32 / SR as f32;
                let s = (2.0 * std::f32::consts::PI * freqs[p] * t).sin() * 0.2;
                v.push(s);
                v.push(s * 0.9);
            }
            v
        })
    }

    fn track_of(samples: Vec<f32>) -> Track {
        let frames = samples.len() / 2;
        let mut t = Track::silent(frames, SR);
        t.samples = samples;
        t.beatgrid = TempoMap::constant(120.0, 0.0).map(Arc::new);
        t
    }

    fn sum(p: &[&Vec<f32>]) -> Vec<f32> {
        (0..p[0].len()).map(|i| p.iter().map(|v| v[i]).sum()).collect()
    }

    fn stems_of(p: &[Vec<f32>; 4]) -> Stems {
        let mut b = StemsBuilder::new(SR, p[0].len() / 2);
        b.write([&p[0], &p[1], &p[2], &p[3]]).unwrap();
        b.finish()
    }

    /// Run a transport script on a deck and collect the output.
    fn render(track: Arc<Track>, setup: impl Fn(&mut Deck)) -> Vec<f32> {
        let mut d = Deck::new(SR, 512);
        d.load(track);
        setup(&mut d);
        let mut out = Vec::new();
        let mut buf = vec![0.0; 512 * 2];
        // Let any stem fade settle while paused, then play through a set of features.
        for _ in 0..40 {
            d.process(&mut buf);
        }
        d.play();
        for step in 0..120 {
            match step {
                10 => d.set_tempo(1.07),
                30 => d.set_keylock(true),
                50 => d.auto_loop(1.0),
                70 => d.exit_loop(),
                80 => {
                    d.set_keylock(false);
                    d.set_reverse(true);
                }
                95 => {
                    d.set_reverse(false);
                    d.set_scratching(true);
                    d.set_scratch_velocity(-1.7);
                }
                110 => d.set_scratching(false),
                _ => {}
            }
            d.process(&mut buf);
            out.extend_from_slice(&buf);
        }
        out
    }

    #[test]
    fn unity_stems_play_the_original_exactly() {
        let p = parts(4.0);
        let mix = sum(&[&p[0], &p[1], &p[2], &p[3]]);
        let plain = Arc::new(track_of(mix.clone()));
        let with = track_of(mix);
        with.set_stems(stems_of(&p)).unwrap();
        let with = Arc::new(with);
        assert!(with.stems().is_some());
        // Unity gains, and also a round trip through mute that returns to unity.
        let a = render(plain, |_| {});
        let b = render(with.clone(), |_| {});
        assert_eq!(a, b, "bit-exact bypass at unity");
        let c = render(with, |d| {
            d.stem_mix_mut().set_mute(Stem::Drums, true);
            d.stem_mix_mut().set_mute(Stem::Drums, false);
        });
        assert_eq!(a, c);
    }

    #[test]
    fn muted_stem_matches_a_track_without_that_part() {
        let p = parts(4.0);
        let full = track_of(sum(&[&p[0], &p[1], &p[2], &p[3]]));
        full.set_stems(stems_of(&p)).unwrap();
        let full = Arc::new(full);
        let reference = Arc::new(track_of(sum(&[&p[0], &p[2], &p[3]])));
        let muted = render(full.clone(), |d| d.stem_mix_mut().set_mute(Stem::Drums, true));
        let expect = render(reference, |_| {});
        let err = muted.iter().zip(&expect).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
        assert!(err < 2e-3, "muted drums differ from the drum-less track by {err}");

        // Acapella keeps only the vocal part.
        let acapella = render(full, |d| d.stem_mix_mut().shortcut(StemShortcut::Acapella));
        let vocals = render(Arc::new(track_of(p[0].clone())), |_| {});
        let err = acapella.iter().zip(&vocals).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
        assert!(err < 2e-3, "acapella differs from the vocal part by {err}");
    }

    #[test]
    fn stems_arriving_mid_play_do_not_click() {
        let p = parts(3.0);
        let track = Arc::new(track_of(sum(&[&p[0], &p[1], &p[2], &p[3]])));
        let mut d = Deck::new(SR, 256);
        d.load(track.clone());
        d.stem_mix_mut().set_mute(Stem::Vocals, true);
        d.play();
        let mut buf = vec![0.0; 256 * 2];
        let max_step = |b: &[f32]| {
            b.chunks(2)
                .map(|f| f[0])
                .collect::<Vec<_>>()
                .windows(2)
                .map(|w| (w[1] - w[0]).abs())
                .fold(0.0f32, f32::max)
        };
        let mut before = 0.0f32;
        let mut last = 0.0f32;
        for _ in 0..20 {
            d.process(&mut buf);
            before = before.max(max_step(&buf));
            last = buf[buf.len() - 2];
        }
        track.set_stems(stems_of(&p)).unwrap();
        let mut after = 0.0f32;
        for _ in 0..40 {
            d.process(&mut buf);
            after = after.max(max_step(&buf)).max((buf[0] - last).abs());
            last = buf[buf.len() - 2];
        }
        assert!(after <= before * 1.5, "step after stems arrive {after} vs {before}");
        // ...and the vocal part is now gone.
        let st = crate::state::DeckState::new();
        d.publish(&st);
        assert!(st.stems.available.load(Ordering::Relaxed));
        assert!(st.stems.effective_gain(Stem::Vocals) == 0.0);
    }

    #[test]
    fn mismatched_stems_are_rejected() {
        let p = parts(1.0);
        let short = track_of(vec![0.0; 100]);
        assert!(short.set_stems(stems_of(&p)).is_err());
    }
}
