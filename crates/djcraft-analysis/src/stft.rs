//! Short-time Fourier transform helper (magnitude spectra) built on `realfft`.

use realfft::{num_complex::Complex, RealFftPlanner, RealToComplex};
use std::sync::Arc;

/// Reusable STFT analyser producing magnitude spectra.
pub struct Stft {
    size: usize,
    fft: Arc<dyn RealToComplex<f32>>,
    window: Vec<f32>,
    input: Vec<f32>,
    output: Vec<Complex<f32>>,
    scratch: Vec<Complex<f32>>,
}

impl Stft {
    /// Create an analyser with a Hann window of `size` samples.
    pub fn new(size: usize) -> Self {
        let mut planner = RealFftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(size);
        let window = (0..size)
            .map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / size as f32).cos())
            .collect();
        let input = fft.make_input_vec();
        let output = fft.make_output_vec();
        let scratch = fft.make_scratch_vec();
        Self { size, fft, window, input, output, scratch }
    }

    /// Window size.
    pub fn size(&self) -> usize {
        self.size
    }

    /// Number of magnitude bins (`size / 2 + 1`).
    pub fn bins(&self) -> usize {
        self.size / 2 + 1
    }

    /// Compute magnitudes of `frame` (zero-padded if shorter than `size`) into `out`.
    pub fn magnitudes(&mut self, frame: &[f32], out: &mut [f32]) {
        let n = frame.len().min(self.size);
        for i in 0..n {
            self.input[i] = frame[i] * self.window[i];
        }
        for i in n..self.size {
            self.input[i] = 0.0;
        }
        // realfft returns an error only on size mismatch, which cannot happen here.
        let _ = self.fft.process_with_scratch(&mut self.input, &mut self.output, &mut self.scratch);
        for (o, c) in out.iter_mut().zip(self.output.iter()) {
            *o = c.norm();
        }
    }

    /// Frequency (Hz) of bin `k` at the given sample rate.
    #[inline]
    pub fn bin_freq(&self, k: usize, sample_rate: u32) -> f32 {
        k as f32 * sample_rate as f32 / self.size as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peak_bin_matches_tone() {
        let sr = 48_000u32;
        let mut stft = Stft::new(4096);
        let frame: Vec<f32> =
            (0..4096).map(|i| (2.0 * std::f32::consts::PI * 1_000.0 * i as f32 / sr as f32).sin()).collect();
        let mut mags = vec![0.0; stft.bins()];
        stft.magnitudes(&frame, &mut mags);
        let (k, _) = mags.iter().enumerate().max_by(|a, b| a.1.partial_cmp(b.1).unwrap()).unwrap();
        assert!((stft.bin_freq(k, sr) - 1_000.0).abs() < 15.0);
    }
}
