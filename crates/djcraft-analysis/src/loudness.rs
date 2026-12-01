//! Loudness estimation for automatic gain ("auto gain" / ReplayGain-like).

/// Target loudness in dBFS RMS for the loud sections of a track.
pub const TARGET_RMS_DB: f32 = -12.0;

/// Estimate the RMS level (dBFS) of the loud parts of a track.
///
/// Uses 400 ms windows and returns the 95th percentile, like ReplayGain, so that
/// intros and breakdowns don't skew the result.
pub fn loud_rms_db(mono: &[f32], sample_rate: u32) -> f32 {
    let win = (sample_rate as usize * 2 / 5).max(1);
    let mut levels: Vec<f32> = mono
        .chunks(win)
        .filter(|c| c.len() >= win / 2)
        .map(|c| {
            let e: f32 = c.iter().map(|s| s * s).sum::<f32>() / c.len() as f32;
            e
        })
        .filter(|e| *e > 1e-10) // ignore digital silence
        .collect();
    if levels.is_empty() {
        return -120.0;
    }
    levels.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let idx = ((levels.len() as f32 * 0.95) as usize).min(levels.len() - 1);
    10.0 * levels[idx].log10()
}

/// Gain in dB to bring the track to [`TARGET_RMS_DB`], clamped to ±12 dB.
pub fn auto_gain_db(mono: &[f32], sample_rate: u32) -> f32 {
    let level = loud_rms_db(mono, sample_rate);
    if level <= -100.0 {
        return 0.0;
    }
    ((TARGET_RMS_DB - level) * 10.0).round() / 10.0_f32.clamp(-12.0, 12.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_scale_sine_needs_attenuation() {
        let s: Vec<f32> = (0..44_100 * 5).map(|i| ((i as f32) * 0.1).sin()).collect();
        let g = auto_gain_db(&s, 44_100);
        // Full-scale sine is -3 dBFS RMS → gain ≈ -9 dB.
        assert!((g + 9.0).abs() < 0.5, "gain {g}");
    }

    #[test]
    fn quiet_track_is_boosted() {
        let s: Vec<f32> = (0..44_100 * 5).map(|i| ((i as f32) * 0.1).sin() * 0.1).collect();
        let g = auto_gain_db(&s, 44_100);
        assert!(g > 8.0, "gain {g}");
    }
}
