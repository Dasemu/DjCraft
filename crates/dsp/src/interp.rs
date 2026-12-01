//! Fractional sample reading with 4-point cubic Hermite interpolation.
//!
//! Hermite interpolation is the standard choice for variable-speed playback: it is
//! far smoother than linear interpolation (no high-frequency roll-off / aliasing
//! artefacts at ±8 % pitch) and much cheaper than windowed-sinc.

/// 4-point, 3rd-order Hermite interpolation between `y1` and `y2`.
///
/// `t` is the fractional position in `0.0..1.0` between `y1` and `y2`.
#[inline(always)]
pub fn hermite(y0: f32, y1: f32, y2: f32, y3: f32, t: f32) -> f32 {
    let c0 = y1;
    let c1 = 0.5 * (y2 - y0);
    let c2 = y0 - 2.5 * y1 + 2.0 * y2 - 0.5 * y3;
    let c3 = 0.5 * (y3 - y0) + 1.5 * (y1 - y2);
    ((c3 * t + c2) * t + c1) * t + c0
}

/// A read-only source of interleaved stereo audio addressed in frames.
///
/// Implementors return silence for out-of-range positions, which lets playback code
/// read across the start/end of a track without bounds branches everywhere.
pub trait SampleSource {
    /// Number of frames available.
    fn frames(&self) -> usize;

    /// Read the raw stereo frame at integer position `pos` (zero outside range).
    fn frame_at(&self, pos: i64) -> (f32, f32);

    /// Read an interpolated stereo frame at fractional position `pos`.
    #[inline]
    fn frame_interp(&self, pos: f64) -> (f32, f32) {
        let i = pos.floor();
        let t = (pos - i) as f32;
        let i = i as i64;
        let (l0, r0) = self.frame_at(i - 1);
        let (l1, r1) = self.frame_at(i);
        let (l2, r2) = self.frame_at(i + 1);
        let (l3, r3) = self.frame_at(i + 2);
        (hermite(l0, l1, l2, l3, t), hermite(r0, r1, r2, r3, t))
    }

    /// Fill `out` (interleaved stereo) by reading `out.len()/2` frames starting at
    /// `start`, advancing `step` frames per output frame. Returns the position after
    /// the last frame read.
    fn read_interp(&self, start: f64, step: f64, out: &mut [f32]) -> f64 {
        let mut pos = start;
        for frame in out.as_chunks_mut::<2>().0.iter_mut() {
            let (l, r) = self.frame_interp(pos);
            frame[0] = l;
            frame[1] = r;
            pos += step;
        }
        pos
    }
}

/// Interleaved stereo slice implementing [`SampleSource`].
impl SampleSource for [f32] {
    #[inline]
    fn frames(&self) -> usize {
        self.len() / 2
    }

    #[inline]
    fn frame_at(&self, pos: i64) -> (f32, f32) {
        if pos < 0 {
            return (0.0, 0.0);
        }
        let i = (pos as usize) * 2;
        if i + 1 < self.len() {
            (self[i], self[i + 1])
        } else {
            (0.0, 0.0)
        }
    }
}

impl SampleSource for Vec<f32> {
    #[inline]
    fn frames(&self) -> usize {
        self.as_slice().frames()
    }

    #[inline]
    fn frame_at(&self, pos: i64) -> (f32, f32) {
        self.as_slice().frame_at(pos)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hermite_passes_through_knots() {
        assert!((hermite(0.0, 1.0, 2.0, 3.0, 0.0) - 1.0).abs() < 1e-6);
        assert!((hermite(0.0, 1.0, 2.0, 3.0, 1.0) - 2.0).abs() < 1e-5);
        // Linear data stays linear.
        assert!((hermite(0.0, 1.0, 2.0, 3.0, 0.5) - 1.5).abs() < 1e-6);
    }

    #[test]
    fn slice_source_bounds() {
        let v = vec![1.0, 2.0, 3.0, 4.0];
        assert_eq!(v.frames(), 2);
        assert_eq!(v.frame_at(-1), (0.0, 0.0));
        assert_eq!(v.frame_at(0), (1.0, 2.0));
        assert_eq!(v.frame_at(1), (3.0, 4.0));
        assert_eq!(v.frame_at(2), (0.0, 0.0));
    }

    #[test]
    fn read_interp_advances() {
        let v: Vec<f32> = (0..32).flat_map(|i| [i as f32, i as f32]).collect();
        let mut out = vec![0.0; 8];
        let end = v.read_interp(2.0, 0.5, &mut out);
        assert!((end - 4.0).abs() < 1e-9);
        assert!((out[0] - 2.0).abs() < 1e-5);
        assert!((out[2] - 2.5).abs() < 1e-5);
    }
}
