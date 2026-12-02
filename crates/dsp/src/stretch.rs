//! WSOLA time-stretching for key lock ("master tempo").
//!
//! The deck plays a track at `tempo` (e.g. 1.06 = +6 %). Without key lock the pitch
//! changes with tempo, exactly like vinyl. With key lock we want the *speed* to change
//! but the *pitch* to stay — that is a time-stretch problem.
//!
//! [`Wsola`] implements Waveform-Similarity Overlap-Add: it cuts the source into
//! overlapping Hann-windowed grains, picks the position of each new grain within a
//! small tolerance so that it is maximally similar to the natural continuation of the
//! previous grain, and overlap-adds them. The result is low-latency (one hop),
//! allocation-free in the hot path, and sounds good on rhythmic material, which is
//! what matters for DJing.
//!
//! The stretcher is agnostic about where samples come from: it reads through the
//! [`SampleSource`] trait with a fractional `pitch` step, so a combined pitch shift
//! (e.g. "+2 semitones at the same tempo") is just `pitch = 2^(2/12)`.

use crate::interp::SampleSource;

/// Real-time WSOLA time stretcher for interleaved stereo audio.
#[derive(Debug, Clone)]
pub struct Wsola {
    frame: usize,
    hop: usize,
    tolerance: usize,
    window: Vec<f32>,
    grain: Vec<f32>,
    ola: Vec<f32>,
    region: Vec<f32>,
    reference: Vec<f32>,
    out: Vec<f32>,
    out_read: usize,
    out_avail: usize,
    prev_pos: Option<f64>,
    pos: f64,
    /// Follower lanes: extra signals cut at the same grain positions as the main one (see
    /// [`Self::process_lanes`]).
    lanes: Vec<Lane>,
    /// Lane overlap state is consistent with the main one (every lane has seen the grains the
    /// main overlap buffer holds).
    lanes_ready: bool,
    lane_grains: u8,
}

/// One follower signal: its grain, overlap and output buffers.
#[derive(Debug, Clone)]
struct Lane {
    grain: Vec<f32>,
    ola: Vec<f32>,
    out: Vec<f32>,
}

impl Wsola {
    /// Decimation factor used during the similarity search.
    const DECIM: usize = 4;

    /// Create a stretcher. `frame` is the grain size in frames (2048 is a good
    /// default at 44.1/48 kHz: ~45 ms), `tolerance` the search radius in frames.
    pub fn new(frame: usize, tolerance: usize) -> Self {
        let frame = frame.max(64) & !1;
        let hop = frame / 2;
        let window: Vec<f32> = (0..frame)
            .map(|i| {
                let x = std::f32::consts::PI * i as f32 / frame as f32;
                x.sin() * x.sin() // Hann (sin² form), sums to 1 at 50 % overlap
            })
            .collect();
        let region_len = 2 * tolerance + hop;
        Self {
            frame,
            hop,
            tolerance,
            window,
            grain: vec![0.0; frame * 2],
            ola: vec![0.0; frame * 2],
            region: vec![0.0; region_len],
            reference: vec![0.0; hop],
            out: vec![0.0; frame * 2],
            out_read: 0,
            out_avail: 0,
            prev_pos: None,
            pos: 0.0,
            lanes: Vec::new(),
            lanes_ready: true,
            lane_grains: 0,
        }
    }

    /// Allocate `n` follower lanes (see [`Self::process_lanes`]). Call at construction: the
    /// buffers are sized here so the audio path never allocates.
    pub fn with_lanes(mut self, n: usize) -> Self {
        let len = self.frame * 2;
        self.lanes = (0..n)
            .map(|_| Lane { grain: vec![0.0; len], ola: vec![0.0; len], out: vec![0.0; len] })
            .collect();
        self
    }

    /// Whether the follower lanes hold exactly the grains the main output holds, so their
    /// output can replace it without a dip. True after [`Self::reset`] and, after
    /// [`Self::clear_lanes`], once two grains have passed through the lanes.
    pub fn lanes_ready(&self) -> bool {
        self.lanes_ready
    }

    /// Empty the lanes' overlap buffers (call before they are used again after a pause); they
    /// are consistent with the main output again after two grains.
    pub fn clear_lanes(&mut self) {
        for l in self.lanes.iter_mut() {
            l.ola.iter_mut().for_each(|s| *s = 0.0);
        }
        self.lanes_ready = self.lanes.is_empty();
        self.lane_grains = 0;
    }

    /// Create a stretcher tuned for the given sample rate (~46 ms grains, ~9 ms search).
    pub fn for_sample_rate(sample_rate: u32) -> Self {
        let frame = ((sample_rate as f32 * 0.046) as usize).next_power_of_two();
        let tol = (sample_rate as f32 * 0.009) as usize;
        Self::new(frame, tol)
    }

    /// Output latency in frames (frames buffered but not yet emitted, plus one hop).
    pub fn latency_frames(&self) -> usize {
        self.hop
    }

    /// Current read position in the source (frames). Lags the audible position by
    /// roughly [`Self::latency_frames`] × tempo.
    #[inline]
    pub fn position(&self) -> f64 {
        self.pos
    }

    /// Frames of output currently buffered and ready to be pulled.
    #[inline]
    pub fn buffered(&self) -> usize {
        self.out_avail
    }

    /// Reset state and move the playhead to `pos` (source frames). Call on seeks.
    pub fn reset(&mut self, pos: f64) {
        self.pos = pos;
        self.prev_pos = None;
        self.ola.iter_mut().for_each(|s| *s = 0.0);
        for l in self.lanes.iter_mut() {
            l.ola.iter_mut().for_each(|s| *s = 0.0);
        }
        self.lanes_ready = true;
        self.lane_grains = 0;
        self.out_read = 0;
        self.out_avail = 0;
    }

    /// Set the playhead without clearing the overlap state (used for tiny nudges).
    pub fn set_position(&mut self, pos: f64) {
        let delta = pos - self.pos;
        self.pos = pos;
        if let Some(p) = self.prev_pos.as_mut() {
            *p += delta;
        }
    }

    /// Produce `out.len()/2` frames of time-stretched audio.
    ///
    /// * `tempo`: playback speed (source frames consumed per output frame). Must be > 0.
    /// * `pitch`: pitch ratio applied to the output (1.0 = original pitch).
    pub fn process<S: SampleSource + ?Sized>(&mut self, source: &S, tempo: f64, pitch: f64, out: &mut [f32]) {
        self.process_lanes(source, &[], tempo, pitch, out, &mut []);
    }

    /// Like [`Self::process`], and also cut the grains of the `lanes` sources at the very same
    /// positions, writing each lane's stretched audio to the matching slice of `lane_out`
    /// (each as long as `out`). The grain positions are searched on `source` alone, so lanes
    /// that add up to `source` (stems of one track) stay phase-coherent with each other and
    /// with the main output. At most as many lanes as [`Self::with_lanes`] allocated are used.
    pub fn process_lanes<S: SampleSource + ?Sized>(
        &mut self,
        source: &S,
        lanes: &[&dyn SampleSource],
        tempo: f64,
        pitch: f64,
        out: &mut [f32],
        lane_out: &mut [&mut [f32]],
    ) {
        let tempo = tempo.max(1e-3);
        let pitch = pitch.clamp(0.25, 4.0);
        let lanes = &lanes[..lanes.len().min(self.lanes.len())];
        let mut written = 0usize;
        let total = out.len() / 2;
        while written < total {
            if self.out_avail == 0 {
                self.generate_grain(source, lanes, tempo, pitch);
            }
            let n = (total - written).min(self.out_avail);
            let src = &self.out[self.out_read * 2..(self.out_read + n) * 2];
            out[written * 2..(written + n) * 2].copy_from_slice(src);
            for (lane, dst) in self.lanes.iter().zip(lane_out.iter_mut()) {
                let from = &lane.out[self.out_read * 2..(self.out_read + n) * 2];
                if let Some(to) = dst.get_mut(written * 2..(written + n) * 2) {
                    to.copy_from_slice(from);
                }
            }
            self.out_read += n;
            self.out_avail -= n;
            written += n;
        }
    }

    fn generate_grain<S: SampleSource + ?Sized>(
        &mut self,
        source: &S,
        lanes: &[&dyn SampleSource],
        tempo: f64,
        pitch: f64,
    ) {
        let nominal = self.pos;
        let start = match self.prev_pos {
            None => nominal,
            Some(prev) => {
                // Natural continuation of the previous grain (one hop later).
                let natural = prev + self.hop as f64 * pitch;
                let search_len = self.hop;
                // Reference: what would naturally follow (mono).
                let mut p = natural;
                for r in self.reference.iter_mut() {
                    let (l, rr) = source.frame_interp(p);
                    *r = l + rr;
                    p += pitch;
                }
                // Region around the nominal position (mono).
                let region_start = nominal - self.tolerance as f64 * pitch;
                let mut p = region_start;
                for r in self.region.iter_mut() {
                    let (l, rr) = source.frame_interp(p);
                    *r = l + rr;
                    p += pitch;
                }
                // Coarse search, decimated.
                let mut best_off = self.tolerance;
                let mut best_score = f32::NEG_INFINITY;
                let mut off = 0;
                while off + search_len <= self.region.len() {
                    let s = Self::score(&self.region[off..off + search_len], &self.reference, Self::DECIM);
                    if s > best_score {
                        best_score = s;
                        best_off = off;
                    }
                    off += Self::DECIM;
                }
                // Fine search around the best coarse offset.
                let lo = best_off.saturating_sub(Self::DECIM);
                let hi = (best_off + Self::DECIM).min(self.region.len() - search_len);
                for off in lo..=hi {
                    let s = Self::score(&self.region[off..off + search_len], &self.reference, 1);
                    if s > best_score {
                        best_score = s;
                        best_off = off;
                    }
                }
                region_start + best_off as f64 * pitch
            }
        };

        // Read the grain and overlap-add it.
        source.read_interp(start, pitch, &mut self.grain);
        for i in 0..self.frame {
            let w = self.window[i];
            self.ola[i * 2] += self.grain[i * 2] * w;
            self.ola[i * 2 + 1] += self.grain[i * 2 + 1] * w;
        }
        // Follower lanes: the same grain position, their own overlap-add.
        let (frame, hop) = (self.frame, self.hop);
        for (lane, src) in self.lanes.iter_mut().zip(lanes) {
            src.read_interp(start, pitch, &mut lane.grain);
            for i in 0..frame * 2 {
                lane.ola[i] += lane.grain[i] * self.window[i / 2];
            }
            lane.out[..hop * 2].copy_from_slice(&lane.ola[..hop * 2]);
            lane.ola.copy_within(hop * 2.., 0);
            let tail = lane.ola.len() - hop * 2;
            lane.ola[tail..].iter_mut().for_each(|s| *s = 0.0);
        }
        if !lanes.is_empty() && !self.lanes_ready {
            self.lane_grains = self.lane_grains.saturating_add(1);
            self.lanes_ready = self.lane_grains >= 2;
        }
        // The first `hop` frames are complete: emit them.
        self.out[..self.hop * 2].copy_from_slice(&self.ola[..self.hop * 2]);
        self.out_read = 0;
        self.out_avail = self.hop;
        // Shift the overlap buffer.
        self.ola.copy_within(self.hop * 2.., 0);
        let tail = self.ola.len() - self.hop * 2;
        self.ola[tail..].iter_mut().for_each(|s| *s = 0.0);

        self.prev_pos = Some(start);
        self.pos += self.hop as f64 * tempo;
    }

    /// Normalised cross-correlation (decimated) between two equal-length slices.
    #[inline]
    fn score(a: &[f32], b: &[f32], decim: usize) -> f32 {
        let mut dot = 0.0f32;
        let mut ea = 0.0f32;
        let mut eb = 0.0f32;
        let mut i = 0;
        while i < a.len() {
            let x = a[i];
            let y = b[i];
            dot += x * y;
            ea += x * x;
            eb += y * y;
            i += decim;
        }
        dot / (ea * eb).sqrt().max(1e-9)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(freq: f32, sr: f32, frames: usize) -> Vec<f32> {
        (0..frames)
            .flat_map(|i| {
                let s = (2.0 * std::f32::consts::PI * freq * i as f32 / sr).sin();
                [s, s]
            })
            .collect()
    }

    fn zero_crossings(buf: &[f32]) -> usize {
        let mut n = 0;
        for i in 2..buf.len() / 2 {
            if (buf[i * 2] >= 0.0) != (buf[(i - 1) * 2] >= 0.0) {
                n += 1;
            }
        }
        n
    }

    #[test]
    fn keeps_pitch_when_tempo_changes() {
        let sr = 48_000.0;
        let src = tone(440.0, sr, 48_000 * 4);
        let mut w = Wsola::for_sample_rate(48_000);
        w.reset(0.0);
        let mut out = vec![0.0f32; 48_000 * 2];
        w.process(&src, 1.25, 1.0, &mut out);
        // One second of output: ~880 zero crossings for 440 Hz regardless of tempo.
        let zc = zero_crossings(&out);
        assert!((zc as i64 - 880).abs() < 30, "zero crossings {zc}");
        // Playhead advanced 1.25 s worth of source frames (± one hop).
        let expected = 48_000.0 * 1.25;
        assert!((w.position() - expected).abs() <= w.hop as f64 * 1.25 + 1.0);
    }

    #[test]
    fn pitch_shift_changes_frequency() {
        let sr = 48_000.0;
        let src = tone(440.0, sr, 48_000 * 4);
        let mut w = Wsola::for_sample_rate(48_000);
        let mut out = vec![0.0f32; 48_000 * 2];
        w.process(&src, 1.0, 2.0, &mut out);
        let zc = zero_crossings(&out);
        assert!((zc as i64 - 1760).abs() < 50, "zero crossings {zc}");
    }

    #[test]
    fn unity_is_near_transparent() {
        let sr = 48_000.0;
        let src = tone(1_000.0, sr, 48_000);
        let mut w = Wsola::for_sample_rate(48_000);
        let mut out = vec![0.0f32; 24_000 * 2];
        w.process(&src, 1.0, 1.0, &mut out);
        // Steady-state amplitude should be preserved by the Hann OLA.
        let rms = (out[8_000..].iter().map(|s| s * s).sum::<f32>() / (out.len() - 8_000) as f32).sqrt();
        assert!((rms - 0.707).abs() < 0.08, "rms {rms}");
    }

    #[test]
    fn lanes_that_add_up_to_the_source_add_up_in_the_output() {
        let sr = 48_000.0;
        let a = tone(220.0, sr, 48_000 * 3);
        let b = tone(1_330.0, sr, 48_000 * 3);
        let mix: Vec<f32> = a.iter().zip(&b).map(|(x, y)| x + y).collect();
        let mut w = Wsola::for_sample_rate(48_000).with_lanes(2);
        w.reset(0.0);
        let (mut out, mut oa, mut ob) = (vec![0.0f32; 20_000], vec![0.0f32; 20_000], vec![0.0f32; 20_000]);
        let lanes: [&dyn SampleSource; 2] = [&a, &b];
        for _ in 0..4 {
            w.process_lanes(&mix, &lanes, 1.2, 1.0, &mut out, &mut [&mut oa, &mut ob]);
            let err = (0..out.len()).map(|i| (out[i] - oa[i] - ob[i]).abs()).fold(0.0f32, f32::max);
            assert!(err < 1e-4, "lanes drift from the main output by {err}");
        }
        assert!(w.lanes_ready());
    }

    #[test]
    fn cleared_lanes_are_ready_again_after_two_grains() {
        let src = tone(300.0, 48_000.0, 48_000 * 3);
        let mut w = Wsola::for_sample_rate(48_000).with_lanes(1);
        w.reset(0.0);
        let mut out = vec![0.0f32; 4_000];
        let mut lane = vec![0.0f32; 4_000];
        let lanes: [&dyn SampleSource; 1] = [&src];
        w.process_lanes(&src, &lanes, 1.0, 1.0, &mut out, &mut [&mut lane]);
        w.clear_lanes();
        assert!(!w.lanes_ready());
        for _ in 0..4 {
            w.process_lanes(&src, &lanes, 1.0, 1.0, &mut out, &mut [&mut lane]);
        }
        assert!(w.lanes_ready());
    }
}
