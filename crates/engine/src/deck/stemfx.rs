//! Deck side of the per-stem effects: rendering the four stem buses (see
//! [`crate::stemfx`] for the design).

use super::{Deck, LoopedSource, Track};
use crate::stemfx::Mode;
use crate::stems::{Stem, StemSource, Stems};
use djcraft_dsp::interp::SampleSource;
use std::sync::Arc;

/// One stem of a track at a fixed gain; "other" is the mix minus the three stored stems.
struct LaneSource<'a> {
    track: &'a Track,
    stems: &'a Stems,
    stem: Stem,
    gain: f32,
}

impl SampleSource for LaneSource<'_> {
    #[inline]
    fn frames(&self) -> usize {
        self.track.frames()
    }

    #[inline]
    fn frame_at(&self, pos: i64) -> (f32, f32) {
        if self.gain == 0.0 {
            return (0.0, 0.0);
        }
        let (l, r) = if self.stem == Stem::Other {
            let (mut l, mut r) = self.track.frame_at(pos);
            for s in [Stem::Vocals, Stem::Drums, Stem::Bass] {
                let (sl, sr) = self.stems.frame_at(s, pos);
                l -= sl;
                r -= sr;
            }
            (l, r)
        } else {
            self.stems.frame_at(self.stem, pos)
        };
        (l * self.gain, r * self.gain)
    }
}

/// A stored stem as a source (no gain).
struct StemChannel<'a> {
    stems: &'a Stems,
    frames: usize,
    stem: Stem,
}

impl SampleSource for StemChannel<'_> {
    #[inline]
    fn frames(&self) -> usize {
        self.frames
    }

    #[inline]
    fn frame_at(&self, pos: i64) -> (f32, f32) {
        self.stems.frame_at(self.stem, pos)
    }
}

impl Deck {
    /// Start of a block: decide whether the stems are rendered apart (and warm the stretcher's
    /// lanes when they start to be).
    pub(super) fn stemfx_begin_block(&mut self, frames: usize, has_stems: bool) -> Mode {
        let before = self.stemfx.mode();
        let ready = !self.wsola_active || self.wsola.lanes_ready();
        let mode = self.stemfx.begin_block(frames, has_stems, ready);
        if before == Mode::Off && mode != Mode::Off {
            self.wsola.clear_lanes();
        }
        mode
    }

    /// Variable-rate playback into the four stem buses (and their sum into `out`).
    pub(super) fn render_direct_lanes(&mut self, track: &Arc<Track>, out: &mut [f32], target_rate: f64) {
        let Some(stems) = track.stems() else {
            self.render_direct(track, out, target_rate);
            return;
        };
        let frames = out.len() / 2;
        let inv = 1.0 / frames.max(1) as f32;
        let mix = self.stem_mix.clone();
        let chan = |stem| StemChannel { stems, frames: track.frames(), stem };
        let (cv, cd, cb) = (chan(Stem::Vocals), chan(Stem::Drums), chan(Stem::Bass));
        // The buses move out of the deck for the block (no allocation: `take` leaves empty
        // vectors) because the playhead borrows the deck.
        let mut bus = std::mem::take(&mut self.stemfx.bus);
        self.direct_core(track.frames() as f64, frames, target_rate, |i, pos| {
            let j = i * 2;
            let Some(pos) = pos else {
                for b in bus.iter_mut() {
                    b[j] = 0.0;
                    b[j + 1] = 0.0;
                }
                return;
            };
            let g = mix.gains_at((i + 1) as f32 * inv);
            let (ml, mr) = track.frame_interp(pos);
            let v = cv.frame_interp(pos);
            let d = cd.frame_interp(pos);
            let b3 = cb.frame_interp(pos);
            let o = (ml - v.0 - d.0 - b3.0, mr - v.1 - d.1 - b3.1);
            for (k, (l, r)) in [v, d, b3, o].into_iter().enumerate() {
                bus[k][j] = l * g[k];
                bus[k][j + 1] = r * g[k];
            }
        });
        self.stemfx.bus = bus;
        self.stemfx.sum_into(out);
    }

    /// Key-locked playback: the stretcher finds its grain positions on the stem mix and cuts
    /// the four stems with them, so the buses stay in phase with each other.
    pub(super) fn render_keylock_lanes(
        &mut self,
        track: &Arc<Track>,
        out: &mut [f32],
        rate: f64,
        mode: Mode,
    ) {
        let Some(stems) = track.stems() else {
            self.render_keylock(track, out, rate);
            return;
        };
        let pitch = self.pitch_ratio();
        let ls = self.loop_state;
        let (start, end) = if ls.active { (ls.start, ls.end) } else { (0.0, 0.0) };
        let gains = self.stem_mix.gains_end();
        let sources = Stem::ALL.map(|stem| LaneSource { track, stems, stem, gain: gains[stem.index()] });
        let mixed = StemSource::new(track, gains);
        let mix = LoopedSource { track: &mixed, start, end };
        let n = out.len();
        let mut bus = std::mem::take(&mut self.stemfx.bus);
        {
            let [b0, b1, b2, b3] = &mut bus;
            let mut lane_out: [&mut [f32]; 4] = [&mut b0[..n], &mut b1[..n], &mut b2[..n], &mut b3[..n]];
            let lanes: [LoopedSource<LaneSource>; 4] =
                std::array::from_fn(|i| LoopedSource { track: &sources[i], start, end });
            let refs: [&dyn SampleSource; 4] = [&lanes[0], &lanes[1], &lanes[2], &lanes[3]];
            self.wsola.process_lanes(&mix, &refs, rate, pitch, out, &mut lane_out);
        }
        self.stemfx.bus = bus;
        if mode == Mode::On {
            self.stemfx.sum_into(out);
        }
        self.keylock_finish(track, rate);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stemfx::{Mode, StemMask};
    use djcraft_analysis::stems::{StemSink, StemsBuilder};
    use djcraft_analysis::TempoMap;
    use djcraft_dsp::effects::FxKind;

    const SR: u32 = 48_000;
    const BLOCK: usize = 256;

    /// Four known parts (interleaved stereo): distinct frequencies per stem.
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

    fn track_with_stems(secs: f32) -> Arc<Track> {
        let p = parts(secs);
        let mix: Vec<f32> = (0..p[0].len()).map(|i| p.iter().map(|v| v[i]).sum()).collect();
        let mut t = Track::silent(mix.len() / 2, SR);
        t.samples = mix;
        t.beatgrid = TempoMap::constant(120.0, 0.0).map(Arc::new);
        let mut b = StemsBuilder::new(SR, p[0].len() / 2);
        b.write([&p[0], &p[1], &p[2], &p[3]]).unwrap();
        t.set_stems(b.finish()).unwrap();
        Arc::new(t)
    }

    fn track_without_stems(secs: f32) -> Arc<Track> {
        let t = track_with_stems(secs);
        let mut plain = Track::silent(t.frames(), SR);
        plain.samples = t.samples.clone();
        plain.beatgrid = t.beatgrid.clone();
        Arc::new(plain)
    }

    /// A playing deck with an echo in slot 0 routed to `mask` (enabled or not).
    fn deck_with_echo(track: Arc<Track>, mask: u8, echo_on: bool, keylock: bool) -> Deck {
        let mut d = Deck::new(SR, BLOCK);
        d.load(track);
        let fx = d.fx_mut(0).unwrap();
        fx.set_kind(FxKind::Echo);
        fx.set_mix(1.0);
        fx.set_enabled(echo_on);
        d.stemfx_mut().set_routing(0, StemMask::from_bits(mask));
        if keylock {
            d.set_tempo(1.04);
            d.set_keylock(true);
        }
        d.play();
        d
    }

    fn run(d: &mut Deck, blocks: usize) -> Vec<f32> {
        let mut out = Vec::new();
        let mut buf = vec![0.0; BLOCK * 2];
        for _ in 0..blocks {
            d.process(&mut buf);
            out.extend_from_slice(&buf);
        }
        out
    }

    fn max_step(x: &[f32]) -> f32 {
        let l: Vec<f32> = x.chunks(2).map(|f| f[0]).collect();
        l.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max)
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt()
    }

    #[test]
    fn echo_on_one_stem_leaves_the_others_bit_identical() {
        for keylock in [false, true] {
            let track = track_with_stems(6.0);
            let mut wet = deck_with_echo(track.clone(), 0b0001, true, keylock);
            let mut dry = deck_with_echo(track, 0b0001, false, keylock);
            run(&mut wet, 120);
            run(&mut dry, 120);
            assert_eq!(wet.stemfx().mode(), Mode::On, "keylock {keylock}");
            let mut differs = false;
            for _ in 0..200 {
                run(&mut wet, 1);
                run(&mut dry, 1);
                for s in [Stem::Drums, Stem::Bass, Stem::Other] {
                    assert_eq!(
                        wet.stemfx().bus[s.index()],
                        dry.stemfx().bus[s.index()],
                        "{s:?} must not be touched (keylock {keylock})"
                    );
                }
                differs |= wet.stemfx().bus[Stem::Vocals.index()] != dry.stemfx().bus[Stem::Vocals.index()];
            }
            assert!(differs, "the routed stem does carry the echo (keylock {keylock})");
        }
    }

    #[test]
    fn routing_every_stem_matches_the_whole_signal_chain() {
        for keylock in [false, true] {
            let track = track_with_stems(6.0);
            // Reference: the old path (routing all, nothing wanted).
            let mut old = deck_with_echo(track.clone(), 0b1111, true, keylock);
            // Split path: a second, disabled slot routed to one stem forces the stem buses,
            // while slot 0 still processes every stem.
            let mut split = deck_with_echo(track, 0b1111, true, keylock);
            split.fx_mut(1).unwrap().set_enabled(false);
            split.stemfx_mut().set_routing(1, StemMask::from_bits(0b0010));
            assert_eq!(old.stemfx().mode(), Mode::Off);
            let a = run(&mut old, 400);
            let b = run(&mut split, 400);
            assert_eq!(split.stemfx().mode(), Mode::On);
            let err = a.iter().zip(&b).map(|(x, y)| (x - y).abs()).fold(0.0f32, f32::max);
            assert!(
                err < 2e-4,
                "split chain differs from the whole-signal chain by {err} (keylock {keylock})"
            );
        }
    }

    #[test]
    fn without_stems_the_routing_falls_back_to_the_whole_signal() {
        let plain = track_without_stems(4.0);
        let mut routed = deck_with_echo(plain.clone(), 0b0001, true, false);
        let mut all = deck_with_echo(plain, 0b1111, true, false);
        let a = run(&mut routed, 200);
        let b = run(&mut all, 200);
        assert_eq!(a, b, "no stems: routed slot equals the whole-signal slot");
        assert_eq!(routed.stemfx().mode(), Mode::Off);
        assert!(rms(&a) > 0.05, "never silence");
    }

    #[test]
    fn changing_routing_or_muting_mid_tail_does_not_click_and_the_tail_decays() {
        let track = track_with_stems(14.0);
        let mut fx = deck_with_echo(track.clone(), 0b0001, true, false);
        let mut plain = deck_with_echo(track, 0b1111, false, false);
        run(&mut fx, 150);
        run(&mut plain, 150);
        let reference = max_step(&run(&mut plain, 100));
        let steady = max_step(&run(&mut fx, 100));
        // Re-route the running echo to the drums, then mute the vocals, then back to all.
        let mut worst = steady;
        fx.stemfx_mut().set_routing(0, StemMask::from_bits(0b0010));
        worst = worst.max(max_step(&run(&mut fx, 60)));
        fx.stem_mix_mut().set_mute(Stem::Vocals, true);
        worst = worst.max(max_step(&run(&mut fx, 60)));
        fx.stemfx_mut().set_routing(0, StemMask::ALL);
        worst = worst.max(max_step(&run(&mut fx, 100)));
        assert!(worst < reference * 2.5, "step {worst} against {reference} of the plain mix");
        // Tail: silence every stem; only the effect rings, and it dies away.
        let mut d = deck_with_echo(track_with_stems(14.0), 0b0001, true, false);
        run(&mut d, 150);
        for s in Stem::ALL {
            d.stem_mix_mut().set_mute(s, true);
        }
        run(&mut d, 20);
        let early = rms(&run(&mut d, 100));
        run(&mut d, 600);
        let late = rms(&run(&mut d, 100));
        assert!(early > 1e-3, "the echo keeps ringing after the stem is muted: {early}");
        assert!(late < early * 0.2, "and decays: {early} then {late}");
    }

    #[test]
    fn stem_filter_changes_only_its_stem_and_leaving_it_restores_the_dry_signal() {
        let track = track_with_stems(8.0);
        let mut filtered = deck_with_echo(track.clone(), 0b1111, false, false);
        // Reference on the same stem buses with nothing audible; `plain` stays on the old path.
        let mut reference = deck_with_echo(track.clone(), 0b0001, false, false);
        let mut plain = deck_with_echo(track, 0b1111, false, false);
        filtered.stemfx_mut().set_filter(Stem::Vocals, -0.9);
        run(&mut filtered, 150);
        run(&mut reference, 150);
        run(&mut plain, 150);
        assert_eq!(filtered.stemfx().mode(), Mode::On);
        for s in [Stem::Drums, Stem::Bass, Stem::Other] {
            assert_eq!(filtered.stemfx().bus[s.index()], reference.stemfx().bus[s.index()], "{s:?}");
        }
        let (f, r) = (&filtered.stemfx().bus[0], &reference.stemfx().bus[0]);
        assert!(rms(f) < rms(r) * 0.2, "the 440 Hz vocal is filtered away: {} against {}", rms(f), rms(r));
        // Knob back to the centre: it fades out, the split is dropped and the output is the
        // dry mix again, sample for sample.
        filtered.stemfx_mut().set_filter(Stem::Vocals, 0.0);
        run(&mut filtered, 100);
        run(&mut plain, 100);
        assert_eq!(filtered.stemfx().mode(), Mode::Off);
        assert_eq!(run(&mut filtered, 20), run(&mut plain, 20));
    }

    #[test]
    fn entering_and_leaving_the_split_does_not_click() {
        for keylock in [false, true] {
            let track = track_with_stems(14.0);
            let mut d = deck_with_echo(track, 0b1111, true, keylock);
            let before = max_step(&run(&mut d, 150));
            let mut worst = 0.0f32;
            // Whole-signal echo -> vocals only (Off -> Warm -> On), and back.
            d.stemfx_mut().set_routing(0, StemMask::from_bits(0b0001));
            for _ in 0..40 {
                worst = worst.max(max_step(&run(&mut d, 5)));
            }
            assert_eq!(d.stemfx().mode(), Mode::On);
            d.stemfx_mut().set_routing(0, StemMask::ALL);
            let mut last = 0.0;
            for _ in 0..80 {
                let o = run(&mut d, 5);
                worst = worst.max(max_step(&o));
                last = max_step(&o);
            }
            assert_eq!(d.stemfx().mode(), Mode::Off, "settled back to the old path (keylock {keylock})");
            assert!(
                worst < before * 2.5,
                "step {worst} against steady {before} (keylock {keylock}, last {last})"
            );
        }
    }

    #[test]
    fn audio_path_buffers_do_not_move_while_modes_change() {
        let track = track_with_stems(8.0);
        let mut d = deck_with_echo(track, 0b0001, true, true);
        let sig = d.stemfx().buffer_signature();
        let wsola_ptrs = |d: &Deck| d.stemfx().bus.iter().map(|b| b.len()).collect::<Vec<_>>();
        let lens = wsola_ptrs(&d);
        run(&mut d, 200);
        d.stemfx_mut().set_routing(0, StemMask::ALL);
        run(&mut d, 200);
        d.stemfx_mut().set_filter(Stem::Bass, 0.8);
        d.set_keylock(false);
        run(&mut d, 200);
        d.stemfx_mut().reset();
        run(&mut d, 200);
        assert_eq!(sig, d.stemfx().buffer_signature(), "buffers neither moved nor grew");
        assert_eq!(lens, wsola_ptrs(&d));
    }
}
