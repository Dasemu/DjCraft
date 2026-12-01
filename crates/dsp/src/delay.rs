//! Fixed-capacity stereo delay line with fractional read.

/// Interleaved-stereo circular delay buffer.
#[derive(Debug, Clone)]
pub struct DelayLine {
    buf: Vec<f32>, // interleaved
    frames: usize,
    write: usize,
}

impl DelayLine {
    /// Allocate a delay line able to hold `max_frames` frames.
    pub fn new(max_frames: usize) -> Self {
        let frames = max_frames.max(2);
        Self { buf: vec![0.0; frames * 2], frames, write: 0 }
    }

    /// Capacity in frames.
    #[inline]
    pub fn capacity(&self) -> usize {
        self.frames
    }

    /// Clear contents.
    pub fn clear(&mut self) {
        self.buf.iter_mut().for_each(|s| *s = 0.0);
        self.write = 0;
    }

    /// Write one stereo frame and advance.
    #[inline]
    pub fn push(&mut self, l: f32, r: f32) {
        let i = self.write * 2;
        self.buf[i] = l;
        self.buf[i + 1] = r;
        self.write = (self.write + 1) % self.frames;
    }

    /// Read a frame `delay_frames` behind the write head (fractional, linear interp).
    #[inline]
    pub fn read(&self, delay_frames: f32) -> (f32, f32) {
        let d = delay_frames.clamp(1.0, (self.frames - 2) as f32);
        let di = d.floor() as usize;
        let frac = d - di as f32;
        let i0 = (self.write + self.frames - di) % self.frames;
        let i1 = (i0 + self.frames - 1) % self.frames;
        let l = self.buf[i0 * 2] + (self.buf[i1 * 2] - self.buf[i0 * 2]) * frac;
        let r = self.buf[i0 * 2 + 1] + (self.buf[i1 * 2 + 1] - self.buf[i0 * 2 + 1]) * frac;
        (l, r)
    }

    /// Read an integer delay without interpolation.
    #[inline]
    pub fn read_int(&self, delay_frames: usize) -> (f32, f32) {
        let d = delay_frames.clamp(1, self.frames - 1);
        let i = (self.write + self.frames - d) % self.frames;
        (self.buf[i * 2], self.buf[i * 2 + 1])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delays_by_requested_frames() {
        let mut d = DelayLine::new(64);
        for i in 0..32 {
            d.push(i as f32, -(i as f32));
        }
        // Last written was 31, so delay 1 reads 31, delay 5 reads 27.
        assert_eq!(d.read_int(1), (31.0, -31.0));
        assert_eq!(d.read_int(5), (27.0, -27.0));
        let (l, _) = d.read(5.5);
        assert!((l - 26.5).abs() < 1e-5);
    }
}
