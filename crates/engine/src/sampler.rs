//! Sample pads: one-shot / looped playback of short clips mixed into the master.

use crate::track::Track;
use djcraft_dsp::interp::SampleSource;
use std::sync::Arc;

/// One pad.
pub struct Pad {
    sample: Option<Arc<Track>>,
    position: f64,
    playing: bool,
    looped: bool,
    volume: f32,
}

impl Default for Pad {
    fn default() -> Self {
        Self { sample: None, position: 0.0, playing: false, looped: false, volume: 1.0 }
    }
}

/// A bank of sample pads.
pub struct Sampler {
    pads: Vec<Pad>,
    master_volume: f32,
}

impl Sampler {
    /// Create a sampler with `pads` pads.
    pub fn new(pads: usize) -> Self {
        Self { pads: (0..pads).map(|_| Pad::default()).collect(), master_volume: 0.8 }
    }

    /// Load a sample. Returns the old sample for off-thread dropping.
    pub fn load(&mut self, pad: usize, sample: Arc<Track>) -> Option<Arc<Track>> {
        let p = self.pads.get_mut(pad)?;
        p.playing = false;
        p.position = 0.0;
        p.sample.replace(sample)
    }

    /// Trigger (restart) a pad.
    pub fn trigger(&mut self, pad: usize) {
        if let Some(p) = self.pads.get_mut(pad) {
            if p.sample.is_some() {
                p.position = 0.0;
                p.playing = true;
            }
        }
    }

    /// Stop a pad.
    pub fn stop(&mut self, pad: usize) {
        if let Some(p) = self.pads.get_mut(pad) {
            p.playing = false;
        }
    }

    /// Stop all pads.
    pub fn stop_all(&mut self) {
        self.pads.iter_mut().for_each(|p| p.playing = false);
    }

    /// Pad volume.
    pub fn set_volume(&mut self, pad: usize, v: f32) {
        if let Some(p) = self.pads.get_mut(pad) {
            p.volume = v.clamp(0.0, 1.0);
        }
    }

    /// Pad loop flag.
    pub fn set_loop(&mut self, pad: usize, on: bool) {
        if let Some(p) = self.pads.get_mut(pad) {
            p.looped = on;
        }
    }

    /// Sampler master volume.
    pub fn set_master_volume(&mut self, v: f32) {
        self.master_volume = v.clamp(0.0, 1.0);
    }

    /// Pad progress 0..1 and playing flag.
    pub fn pad_status(&self, pad: usize) -> (bool, bool, f32) {
        match self.pads.get(pad) {
            Some(p) => {
                let len = p.sample.as_ref().map(|s| s.frames() as f64).unwrap_or(1.0);
                (p.sample.is_some(), p.playing, (p.position / len.max(1.0)) as f32)
            }
            None => (false, false, 0.0),
        }
    }

    /// Render all playing pads (summed) into `out`.
    pub fn process(&mut self, out: &mut [f32]) {
        out.iter_mut().for_each(|s| *s = 0.0);
        let mv = self.master_volume;
        for p in self.pads.iter_mut() {
            if !p.playing {
                continue;
            }
            let Some(s) = p.sample.as_ref() else {
                p.playing = false;
                continue;
            };
            let len = s.frames() as f64;
            let g = p.volume * mv;
            // Sample rate matches the engine (resampled at load).
            for frame in out.as_chunks_mut::<2>().0.iter_mut() {
                if p.position >= len {
                    if p.looped {
                        p.position -= len;
                    } else {
                        p.playing = false;
                        break;
                    }
                }
                let (l, r) = s.frame_at(p.position as i64);
                frame[0] += l * g;
                frame[1] += r * g;
                p.position += 1.0;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_shot_stops_at_end() {
        let mut s = Sampler::new(2);
        let mut t = Track::silent(100, 48_000);
        t.samples.iter_mut().for_each(|x| *x = 0.5);
        s.load(0, Arc::new(t));
        s.set_master_volume(1.0);
        s.trigger(0);
        let mut out = vec![0.0; 150 * 2];
        s.process(&mut out);
        assert!((out[0] - 0.5).abs() < 1e-6);
        assert_eq!(out[120 * 2], 0.0);
        assert!(!s.pad_status(0).1);
        s.set_loop(0, true);
        s.trigger(0);
        s.process(&mut out);
        assert!((out[120 * 2] - 0.5).abs() < 1e-6);
        assert!(s.pad_status(0).1);
    }
}
