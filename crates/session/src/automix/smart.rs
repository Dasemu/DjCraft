//! Smart refill: when the queue runs dry, choose the next track the way a DJ would, one at a time.
//!
//! Each candidate is scored against the track that will play just before it (the reference):
//!
//! * **key** (weight [`KEY_WEIGHT`]): the same Camelot key scores best, then a neighbour on the
//!   wheel (one step, same letter), the relative major/minor (same number, other letter), a
//!   diagonal step, two steps; anything else scores nothing. Unknown keys are neutral.
//! * **tempo** (weight [`BPM_WEIGHT`]): the smallest tempo change that matches the reference,
//!   at the candidate's own, double or half tempo; within the sync range it scores high, and the
//!   score falls to nothing at three times the range.
//! * **energy** (weight [`ENERGY_WEIGHT`]): how close the two tracks' loudness is (their auto-gain
//!   values), so a quiet ballad does not follow a peak-time track.
//!
//! The total is lowered for tracks in the recent play history (most for the latest) and a small
//! jitter, fixed by a seed, varies the choice between equally good tracks. Tracks played in this
//! session, on a deck or queued are not chosen while anything else is left; tracks that were never
//! analysed (or whose analysis failed) are never chosen, and the caller skips files that are gone.
//!
//! Everything here is pure: the session glue gathers the rows, the history and the seed.

use super::tempo_match;
use djcraft_analysis::Key;
use std::collections::HashSet;

/// Weight of the key score.
pub const KEY_WEIGHT: f64 = 0.4;
/// Weight of the tempo score.
pub const BPM_WEIGHT: f64 = 0.4;
/// Weight of the energy (loudness) score.
pub const ENERGY_WEIGHT: f64 = 0.2;
/// Largest jitter added to a score.
const JITTER: f64 = 0.05;
/// History entries (newest first) that lower a candidate's score.
pub const RECENT: usize = 30;
/// Loudness difference (dB) at which the energy score reaches nothing.
const ENERGY_SPAN_DB: f64 = 9.0;

/// What the scorer knows about one track.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrackInfo {
    /// Library id.
    pub id: i64,
    /// Tempo, if known.
    pub bpm: Option<f64>,
    /// Key, if known.
    pub key: Option<Key>,
    /// Auto-gain value in dB (the track's loudness, mirrored), if analysed.
    pub gain_db: Option<f32>,
    /// Analysed successfully (decodable, with results).
    pub analysed: bool,
}

/// What to avoid.
#[derive(Debug, Clone, Default)]
pub struct Avoid {
    /// Recent play history, newest first.
    pub history: Vec<i64>,
    /// Played (or loaded by automix) in this session.
    pub session: HashSet<i64>,
    /// On a deck or in the queue right now.
    pub now: HashSet<i64>,
}

fn camelot(k: Key) -> (i32, bool) {
    let code = k.camelot();
    let num = code.get(..code.len().saturating_sub(1)).and_then(|n| n.parse().ok()).unwrap_or(0);
    (num, k.minor)
}

/// Harmonic compatibility of `b` following `a`, 0..1 (0.5 when either key is unknown).
pub fn key_score(a: Option<Key>, b: Option<Key>) -> f64 {
    let (Some(a), Some(b)) = (a, b) else { return 0.5 };
    let ((na, ma), (nb, mb)) = (camelot(a), camelot(b));
    let d = (na - nb).rem_euclid(12).min((nb - na).rem_euclid(12));
    match (ma == mb, d) {
        (true, 0) => 1.0,
        (true, 1) => 0.85,
        (false, 0) => 0.8,
        (false, 1) => 0.5,
        (true, 2) => 0.35,
        _ => 0.0,
    }
}

/// Tempo closeness, 0..1 (0.4 when either tempo is unknown), with double and half tempo.
pub fn bpm_score(a: Option<f64>, b: Option<f64>, range_pct: f64) -> f64 {
    let (Some(a), Some(b)) = (a, b) else { return 0.4 };
    let range = range_pct.max(0.5);
    // The smallest change at 1x, 2x or 0.5x, whether or not it is within the range.
    let d = match tempo_match(a, b, f64::INFINITY) {
        Some((_, r)) => (r - 1.0).abs() * 100.0,
        None => return 0.0,
    };
    if d <= range {
        1.0 - 0.4 * d / range
    } else {
        (0.6 * (1.0 - (d - range) / (2.0 * range))).max(0.0)
    }
}

/// Loudness closeness, 0..1 (0.5 when either is unknown).
pub fn energy_score(a: Option<f32>, b: Option<f32>) -> f64 {
    let (Some(a), Some(b)) = (a, b) else { return 0.5 };
    (1.0 - f64::from((a - b).abs()) / ENERGY_SPAN_DB).max(0.0)
}

/// How well `cand` follows `reference`, 0..1, before history and jitter.
pub fn score(reference: &TrackInfo, cand: &TrackInfo, range_pct: f64) -> f64 {
    KEY_WEIGHT * key_score(reference.key, cand.key)
        + BPM_WEIGHT * bpm_score(reference.bpm, cand.bpm, range_pct)
        + ENERGY_WEIGHT * energy_score(reference.gain_db, cand.gain_db)
}

/// A deterministic value in `0..1` for `id` under `seed`.
fn jitter(seed: u64, id: i64) -> f64 {
    let mut x = seed ^ (id as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xD1B5_4A32_D192_ED03;
    x ^= x >> 33;
    x = x.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
    x ^= x >> 33;
    x = x.wrapping_mul(0xC4CE_B9FE_1A85_EC53);
    x ^= x >> 33;
    (x >> 11) as f64 / (1u64 << 53) as f64
}

/// Candidates best first. Unanalysed tracks and those playing or queued are left out; tracks
/// played this session come last (after every other track), recent history lowers the score.
pub fn ranked(
    reference: &TrackInfo,
    cands: &[TrackInfo],
    avoid: &Avoid,
    range_pct: f64,
    seed: u64,
) -> Vec<i64> {
    let mut scored: Vec<(bool, f64, i64)> = cands
        .iter()
        .filter(|c| c.analysed && c.id != reference.id && !avoid.now.contains(&c.id))
        .map(|c| {
            let mut s = score(reference, c, range_pct);
            if let Some(i) = avoid.history.iter().take(RECENT).position(|h| *h == c.id) {
                s *= 0.2 + 0.8 * i as f64 / RECENT as f64;
            }
            s += JITTER * jitter(seed, c.id);
            (avoid.session.contains(&c.id), s, c.id)
        })
        .collect();
    scored.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.total_cmp(&a.1)).then(a.2.cmp(&b.2)));
    let mut seen = HashSet::new();
    scored.into_iter().map(|(_, _, id)| id).filter(|id| seen.insert(*id)).collect()
}

/// The best candidate whose file is still there (`exists` is asked best first, so a large
/// library is not checked file by file).
pub fn pick(
    reference: &TrackInfo,
    cands: &[TrackInfo],
    avoid: &Avoid,
    range_pct: f64,
    seed: u64,
    mut exists: impl FnMut(i64) -> bool,
) -> Option<i64> {
    ranked(reference, cands, avoid, range_pct, seed).into_iter().find(|id| exists(*id))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(id: i64, bpm: f64, camelot: &str, gain: f32) -> TrackInfo {
        TrackInfo { id, bpm: Some(bpm), key: Key::from_camelot(camelot), gain_db: Some(gain), analysed: true }
    }

    fn reference() -> TrackInfo {
        t(1, 124.0, "8A", -3.0)
    }

    #[test]
    fn compatible_keys_and_close_tempos_are_preferred() {
        let cands = [t(2, 124.0, "3B", -3.0), t(3, 124.0, "9A", -3.0), t(4, 124.0, "8A", -3.0)];
        let r = ranked(&reference(), &cands, &Avoid::default(), 8.0, 1);
        assert_eq!(r.first(), Some(&4), "same key first: {r:?}");
        assert_eq!(r.last(), Some(&2), "a clashing key last: {r:?}");
        assert!(
            key_score(Key::from_camelot("8A"), Key::from_camelot("8B"))
                > key_score(Key::from_camelot("8A"), Key::from_camelot("10A"))
        );
        // Tempo: a close one beats a far one; double tempo counts as close.
        let tempos = [t(5, 170.0, "8A", -3.0), t(6, 126.0, "8A", -3.0), t(7, 62.0, "8A", -3.0)];
        let r = ranked(&reference(), &tempos, &Avoid::default(), 8.0, 1);
        assert_eq!(r.last(), Some(&5), "{r:?}");
        assert!(bpm_score(Some(124.0), Some(62.0), 8.0) > bpm_score(Some(124.0), Some(100.0), 8.0));
        // Energy: a much quieter track loses against an equal one.
        assert!(energy_score(Some(-3.0), Some(-3.5)) > energy_score(Some(-3.0), Some(-10.0)));
    }

    #[test]
    fn recently_played_and_session_tracks_are_avoided() {
        let cands = [t(2, 124.0, "8A", -3.0), t(3, 124.0, "8A", -3.0), t(4, 124.0, "9A", -3.0)];
        let avoid = Avoid { history: vec![2], session: HashSet::from([3]), now: HashSet::new() };
        let r = ranked(&reference(), &cands, &avoid, 8.0, 1);
        assert_eq!(r.first(), Some(&4), "{r:?}");
        assert_eq!(r.last(), Some(&3), "played this session: only when nothing else is left: {r:?}");
        // Queued or on a deck: never.
        let avoid = Avoid { now: HashSet::from([2, 3, 4]), ..Default::default() };
        assert!(ranked(&reference(), &cands, &avoid, 8.0, 1).is_empty());
    }

    #[test]
    fn unanalysed_and_missing_files_are_never_picked() {
        let mut broken = t(2, 124.0, "8A", -3.0);
        broken.analysed = false;
        let cands = [broken, t(3, 124.0, "8A", -3.0), t(4, 130.0, "1B", -12.0)];
        assert_eq!(pick(&reference(), &cands, &Avoid::default(), 8.0, 1, |_| true), Some(3));
        // Track 3's file is gone: the next best is taken.
        assert_eq!(pick(&reference(), &cands, &Avoid::default(), 8.0, 1, |id| id != 3), Some(4));
        assert_eq!(pick(&reference(), &cands, &Avoid::default(), 8.0, 1, |_| false), None);
    }

    #[test]
    fn the_choice_is_deterministic_for_a_seed_and_varies_between_equals() {
        let cands: Vec<TrackInfo> = (2..40).map(|id| t(id, 124.0, "8A", -3.0)).collect();
        let a = ranked(&reference(), &cands, &Avoid::default(), 8.0, 7);
        assert_eq!(a, ranked(&reference(), &cands, &Avoid::default(), 8.0, 7));
        let firsts: HashSet<i64> = (0..20)
            .filter_map(|seed| ranked(&reference(), &cands, &Avoid::default(), 8.0, seed).first().copied())
            .collect();
        assert!(firsts.len() > 3, "equal tracks take turns: {firsts:?}");
        // The jitter never outweighs a real difference.
        let mut mixed = cands.clone();
        mixed.push(t(99, 124.0, "8A", -3.0));
        for c in mixed.iter_mut().filter(|c| c.id != 99) {
            c.key = Key::from_camelot("2B");
        }
        for seed in 0..20 {
            assert_eq!(ranked(&reference(), &mixed, &Avoid::default(), 8.0, seed).first(), Some(&99));
        }
    }
}
