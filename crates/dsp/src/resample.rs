//! Offline high-quality resampling (used when loading tracks whose rate differs
//! from the engine rate). Not for use on the audio thread.

use rubato::{Resampler, SincFixedIn, SincInterpolationParameters, SincInterpolationType, WindowFunction};

/// Resample interleaved stereo audio from `from_rate` to `to_rate` using a
/// windowed-sinc resampler. Returns interleaved stereo.
pub fn resample_stereo(input: &[f32], from_rate: u32, to_rate: u32) -> Vec<f32> {
    if from_rate == to_rate || input.is_empty() {
        return input.to_vec();
    }
    let frames = input.len() / 2;
    let params = SincInterpolationParameters {
        sinc_len: 128,
        f_cutoff: 0.95,
        interpolation: SincInterpolationType::Linear,
        oversampling_factor: 128,
        window: WindowFunction::BlackmanHarris2,
    };
    let chunk = 4096;
    let ratio = to_rate as f64 / from_rate as f64;
    let mut rs = match SincFixedIn::<f32>::new(ratio, 1.0, params, chunk, 2) {
        Ok(r) => r,
        Err(_) => return input.to_vec(),
    };

    // De-interleave.
    let mut left = Vec::with_capacity(frames);
    let mut right = Vec::with_capacity(frames);
    for f in input.as_chunks::<2>().0.iter() {
        left.push(f[0]);
        right.push(f[1]);
    }
    let expected = (frames as f64 * ratio) as usize + chunk;
    let mut out_l: Vec<f32> = Vec::with_capacity(expected);
    let mut out_r: Vec<f32> = Vec::with_capacity(expected);
    let delay = rs.output_delay();

    let mut pos = 0usize;
    let mut in_l = vec![0.0f32; chunk];
    let mut in_r = vec![0.0f32; chunk];
    while pos < frames {
        let n = (frames - pos).min(chunk);
        in_l[..n].copy_from_slice(&left[pos..pos + n]);
        in_r[..n].copy_from_slice(&right[pos..pos + n]);
        if n < chunk {
            in_l[n..].iter_mut().for_each(|s| *s = 0.0);
            in_r[n..].iter_mut().for_each(|s| *s = 0.0);
        }
        if let Ok(out) = rs.process(&[&in_l, &in_r], None) {
            out_l.extend_from_slice(&out[0]);
            out_r.extend_from_slice(&out[1]);
        }
        pos += n;
    }
    // Flush: one more zero chunk so the sinc tail is emitted.
    in_l.iter_mut().for_each(|s| *s = 0.0);
    in_r.iter_mut().for_each(|s| *s = 0.0);
    if let Ok(out) = rs.process(&[&in_l, &in_r], None) {
        out_l.extend_from_slice(&out[0]);
        out_r.extend_from_slice(&out[1]);
    }

    let target_frames = (frames as f64 * ratio).round() as usize;
    let start = delay.min(out_l.len());
    let end = (start + target_frames).min(out_l.len());
    let mut out = Vec::with_capacity((end - start) * 2);
    for i in start..end {
        out.push(out_l[i]);
        out.push(out_r[i]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resample_preserves_duration_and_tone() {
        let from = 44_100u32;
        let to = 48_000u32;
        let n = 44_100;
        let input: Vec<f32> = (0..n)
            .flat_map(|i| {
                let s = (2.0 * std::f32::consts::PI * 1_000.0 * i as f32 / from as f32).sin();
                [s, s]
            })
            .collect();
        let out = resample_stereo(&input, from, to);
        let frames = out.len() / 2;
        assert!((frames as i64 - 48_000).abs() < 4, "frames {frames}");
        // Zero crossings per second should match 1 kHz tone (~2000 crossings).
        // Measure in the steady-state middle (skip sinc edge transients).
        let mut crossings = 0;
        for i in 4_001..frames - 4_000 {
            if (out[i * 2] >= 0.0) != (out[(i - 1) * 2] >= 0.0) {
                crossings += 1;
            }
        }
        let expected = 2000.0 * (frames - 8_000) as f32 / 48_000.0;
        assert!((crossings as f32 - expected).abs() < 12.0, "crossings {crossings} expected {expected}");
    }
}
