//! Channel faders, crossfader, master and headphone (cue) buses.

use djcraft_dsp::dynamics::Limiter;
use djcraft_dsp::meter::PeakMeter;
use djcraft_dsp::util::{crossfader_gains, CrossfaderCurve, Smoother};

/// Per-channel mixer settings.
#[derive(Debug, Clone)]
pub struct ChannelStrip {
    /// Fader 0..1 (smoothed).
    pub volume: Smoother,
    /// Crossfader assignment: −1 = A (left), 0 = thru, 1 = B (right).
    pub xfader: i8,
}

/// The mixer: combines deck outputs into master and cue buses.
pub struct Mixer {
    channels: Vec<ChannelStrip>,
    crossfader: Smoother,
    curve: CrossfaderCurve,
    master_volume: Smoother,
    headphone_volume: Smoother,
    headphone_mix: Smoother,
    limiter: Limiter,
    limiter_on: bool,
    master_meter: PeakMeter,
}

impl Mixer {
    /// Create a mixer for `channels` decks.
    pub fn new(channels: usize, sample_rate: u32) -> Self {
        let sr = sample_rate as f32;
        Self {
            channels: (0..channels)
                .map(|i| ChannelStrip {
                    volume: Smoother::new(1.0, 10.0, sr),
                    xfader: if i % 2 == 0 { -1 } else { 1 },
                })
                .collect(),
            crossfader: Smoother::new(0.5, 5.0, sr),
            curve: CrossfaderCurve::EqualPower,
            master_volume: Smoother::new(0.8, 10.0, sr),
            headphone_volume: Smoother::new(0.8, 10.0, sr),
            headphone_mix: Smoother::new(0.0, 10.0, sr),
            limiter: Limiter::new(-0.3, 80.0, sr),
            limiter_on: true,
            master_meter: PeakMeter::default(),
        }
    }

    /// Set a channel fader.
    pub fn set_volume(&mut self, ch: usize, v: f32) {
        if let Some(c) = self.channels.get_mut(ch) {
            c.volume.set_target(v.clamp(0.0, 1.0));
        }
    }
    /// Set a channel's crossfader side.
    pub fn set_xfader_assign(&mut self, ch: usize, side: i8) {
        if let Some(c) = self.channels.get_mut(ch) {
            c.xfader = side.clamp(-1, 1);
        }
    }
    /// Set crossfader position 0..1.
    pub fn set_crossfader(&mut self, pos: f32) {
        self.crossfader.set_target(pos.clamp(0.0, 1.0));
    }
    /// Set crossfader curve.
    pub fn set_curve(&mut self, curve: CrossfaderCurve) {
        self.curve = curve;
    }
    /// Master volume 0..1.
    pub fn set_master_volume(&mut self, v: f32) {
        self.master_volume.set_target(v.clamp(0.0, 1.0));
    }
    /// Headphone volume.
    pub fn set_headphone_volume(&mut self, v: f32) {
        self.headphone_volume.set_target(v.clamp(0.0, 1.0));
    }
    /// Headphone cue/master mix (0 = cue, 1 = master).
    pub fn set_headphone_mix(&mut self, v: f32) {
        self.headphone_mix.set_target(v.clamp(0.0, 1.0));
    }
    /// Limiter on/off.
    pub fn set_limiter(&mut self, on: bool) {
        self.limiter_on = on;
    }
    /// Master meter.
    pub fn master_meter(&self) -> &PeakMeter {
        &self.master_meter
    }
    /// Limiter gain reduction (dB).
    pub fn limiter_gr_db(&self) -> f32 {
        if self.limiter_on {
            self.limiter.gain_reduction_db()
        } else {
            0.0
        }
    }

    /// Gain applied to channel `ch` by the crossfader at the current position.
    #[inline]
    fn xfader_gain(&self, ch: usize, pos: f32) -> f32 {
        let (a, b) = crossfader_gains(pos, self.curve);
        match self.channels[ch].xfader {
            -1 => a,
            1 => b,
            _ => 1.0,
        }
    }

    /// Mix deck buffers into `master` (pre-limiter) and `cue`.
    ///
    /// * `decks`: one pre-fader buffer per channel.
    /// * `pfl`: per-channel headphone cue flags.
    /// * `extra`: additional buffers (e.g. sampler) summed into master at unity.
    pub fn mix(
        &mut self,
        decks: &[&[f32]],
        pfl: &[bool],
        extra: &[&[f32]],
        master: &mut [f32],
        cue: &mut [f32],
    ) {
        let frames = master.len() / 2;
        master.iter_mut().for_each(|s| *s = 0.0);
        cue.iter_mut().for_each(|s| *s = 0.0);

        let xf = self.crossfader.advance(frames);
        for (ch, buf) in decks.iter().enumerate() {
            if ch >= self.channels.len() {
                break;
            }
            let fader = self.channels[ch].volume.advance(frames);
            let g = fader * self.xfader_gain(ch, xf);
            if g > 1e-5 {
                for (m, s) in master.iter_mut().zip(buf.iter()) {
                    *m += *s * g;
                }
            }
            if pfl.get(ch).copied().unwrap_or(false) {
                for (c, s) in cue.iter_mut().zip(buf.iter()) {
                    *c += *s;
                }
            }
        }
        for buf in extra {
            for (m, s) in master.iter_mut().zip(buf.iter()) {
                *m += *s;
            }
        }
    }

    /// Apply master volume + limiter to `master` and build the headphone output
    /// (`cue` is mixed with master according to the headphone mix).
    pub fn finalize(&mut self, master: &mut [f32], cue: &mut [f32]) {
        let frames = master.len() / 2;
        let mv = self.master_volume.advance(frames);
        master.iter_mut().for_each(|s| *s *= mv);
        if self.limiter_on {
            self.limiter.process(master);
        }
        self.master_meter.process(master, 0.85);

        let hv = self.headphone_volume.advance(frames);
        let hm = self.headphone_mix.advance(frames);
        for (c, m) in cue.iter_mut().zip(master.iter()) {
            *c = (*c * (1.0 - hm) + *m * hm) * hv;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crossfader_isolates_sides() {
        let mut m = Mixer::new(2, 48_000);
        m.set_crossfader(0.0);
        m.set_master_volume(1.0);
        // Let smoothers settle.
        let a = vec![0.5f32; 1024];
        let b = vec![0.25f32; 1024];
        let mut master = vec![0.0f32; 1024];
        let mut cue = vec![0.0f32; 1024];
        for _ in 0..50 {
            m.mix(&[&a, &b], &[false, true], &[], &mut master, &mut cue);
        }
        assert!((master[100] - 0.5).abs() < 1e-3, "{}", master[100]);
        assert!((cue[100] - 0.25).abs() < 1e-6);
        m.set_crossfader(1.0);
        for _ in 0..200 {
            m.mix(&[&a, &b], &[false, false], &[], &mut master, &mut cue);
        }
        assert!((master[100] - 0.25).abs() < 1e-3, "{}", master[100]);
    }
}
