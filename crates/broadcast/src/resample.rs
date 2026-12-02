//! Stereo sample-rate conversion for the stream, on the streaming thread (rubato's FFT
//! resampler, which takes fixed input blocks; input of any length is collected into them).

use rubato::{FftFixedIn, Resampler as _};

/// Input frames per conversion block.
const CHUNK: usize = 1024;

/// Converts stereo audio from one rate to another, block by block.
pub struct Resampler {
    inner: FftFixedIn<f32>,
    /// Input not yet converted, per channel.
    pending: [Vec<f32>; 2],
}

impl Resampler {
    /// A converter from `from` Hz to `to` Hz.
    pub fn new(from: u32, to: u32) -> Result<Resampler, String> {
        let inner = FftFixedIn::<f32>::new(from as usize, to as usize, CHUNK, 2, 2)
            .map_err(|e| format!("resampler: {e}"))?;
        Ok(Resampler { inner, pending: [Vec::new(), Vec::new()] })
    }

    /// Converts what it can of the input so far plus `left` / `right`; the rest waits for the
    /// next call.
    pub fn process(&mut self, left: &[f32], right: &[f32]) -> Result<(Vec<f32>, Vec<f32>), String> {
        let [pl, pr] = &mut self.pending;
        pl.extend_from_slice(left);
        pr.extend_from_slice(right);
        let mut out = (Vec::new(), Vec::new());
        let mut at = 0;
        loop {
            let need = self.inner.input_frames_next();
            let (Some(l), Some(r)) = (pl.get(at..at + need), pr.get(at..at + need)) else {
                break;
            };
            let block = self.inner.process(&[l, r], None).map_err(|e| format!("resampler: {e}"))?;
            if let [bl, br] = block.as_slice() {
                out.0.extend_from_slice(bl);
                out.1.extend_from_slice(br);
            }
            at += need;
        }
        pl.drain(..at.min(pl.len()));
        pr.drain(..at.min(pr.len()));
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_length_follows_the_rate_ratio() {
        let mut rs = Resampler::new(44_100, 48_000).unwrap();
        let input = vec![0.1f32; 44_100];
        let mut total = 0;
        for chunk in input.chunks(333) {
            total += rs.process(chunk, chunk).unwrap().0.len();
        }
        // About one second out, short of at most a block still pending.
        assert!(total > 48_000 - 2 * CHUNK * 48 / 44 && total <= 48_000, "{total}");
    }
}
