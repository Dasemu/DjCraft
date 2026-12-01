//! Signal-processing stem separator (no trained model).
//!
//! Techniques, all from the published literature:
//!
//! * **Harmonic/percussive separation by median filtering** (D. FitzGerald,
//!   "Harmonic/Percussive Separation using Median Filtering", DAFx 2010): a median
//!   across time of the magnitude spectrogram keeps sustained (harmonic) partials, a
//!   median across frequency keeps broadband transients (drums).
//! * **Soft masks with Wiener-style power weighting** (FitzGerald 2010; A. Liutkus and
//!   R. Badeau, "Generalized Wiener filtering with fractional power spectrograms",
//!   ICASSP 2015): every source gets an estimated power per bin and the mask is its
//!   share of the total, so the masks sum to one and the stems sum back to the mix.
//! * **Two time scales for the voice** (H. Tachibana, N. Ono, S. Sagayama, "Singing
//!   voice enhancement in monaural music signals based on two-stage harmonic/percussive
//!   sound separation on multiple resolution spectrograms", IEEE/ACM TASLP 2014): sung
//!   notes are stable over a few hundred milliseconds but change (melody, vibrato) over
//!   a couple of seconds, unlike pads and held chords. Harmonic energy that the short
//!   median keeps but a long median removes is counted as voice-like.
//! * **Centre-channel cue** (C. Avendano and J.-M. Jot, "Frequency-domain techniques for
//!   stereo to multichannel upmix", AES 22nd Int. Conf., 2002): lead vocals are usually
//!   panned to the centre, so the per-bin left/right similarity weights the voice estimate.
//! * **A low band split for bass**: harmonic energy below ~150 Hz goes to the bass stem,
//!   with a raised-cosine crossover to ~300 Hz.
//!
//! The STFT uses a periodic Hann window for analysis and synthesis at 75 % overlap
//! (constant overlap-add, Σw² = 1.5). Long tracks are processed in blocks of frames
//! with enough context on each side for the medians, several blocks in parallel on the
//! `rayon` pool, and the finished samples are streamed to the sink in order, so working
//! memory does not grow with the track length.

use super::{SeparationControl, Stem, StemError, StemSeparator, StemSink};
use rayon::prelude::*;
use realfft::{num_complex::Complex, ComplexToReal, RealFftPlanner, RealToComplex};
use std::sync::Arc;

/// Short (harmonic) median length in frames (FitzGerald's 17).
const H_LEN: usize = 17;
/// Percussive median length in bins.
const P_LEN: usize = 17;
/// Long median: number of taps and the stride between them in frames (21 taps × 4
/// frames ≈ 1.8 s at 48 kHz / hop 1024).
const L_TAPS: usize = 21;
const L_STRIDE: usize = 4;
/// Exponent on the centre measure (higher = only very centred bins count as voice).
const CENTRE_POW: i32 = 4;
/// Share of centred, *stable* harmonic energy counted as voice (held sung notes).
const STABLE_VOICE: f32 = 0.3;
/// Small constant against division by zero in mask ratios.
const EPS: f32 = 1e-12;

/// Overlap-add normalisation: Σ w² over 4 hops of a periodic Hann window.
const OLA_NORM: f32 = 1.5;

/// The signal-processing separator. See the module docs for the method.
#[derive(Debug, Clone)]
pub struct DspSeparator {
    /// STFT frames per processing block (before context margins).
    block_frames: usize,
}

impl Default for DspSeparator {
    fn default() -> Self {
        Self { block_frames: 128 }
    }
}

impl DspSeparator {
    /// Separator with the default block size.
    pub fn new() -> Self {
        Self::default()
    }

    /// Separator with a custom block size in STFT frames (tests compare block sizes).
    pub fn with_block_frames(block_frames: usize) -> Self {
        Self { block_frames: block_frames.clamp(4, 4096) }
    }
}

/// Fixed analysis geometry for one sample rate.
struct Geometry {
    n: usize,
    hop: usize,
    bins: usize,
    /// Samples before frame 0's hop position (frame k starts at k·hop − pre).
    pre: usize,
    window: Vec<f32>,
    bass_w: Vec<f32>,
    voice_w: Vec<f32>,
    /// Low band where energy above the harmonic median counts as percussive.
    transient_w: Vec<f32>,
}

impl Geometry {
    fn new(sample_rate: u32) -> Self {
        // ≈ 85 ms frames: fine enough frequency resolution for harmonic partials.
        let n = if sample_rate <= 50_000 {
            4096
        } else if sample_rate <= 100_000 {
            8192
        } else {
            16_384
        };
        let hop = n / 4;
        let bins = n / 2 + 1;
        let window =
            (0..n).map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / n as f32).cos()).collect();
        let hz = |k: usize| k as f32 * sample_rate as f32 / n as f32;
        // Raised-cosine step: 1 below `a`, 0 above `b`.
        let fall = |f: f32, a: f32, b: f32| {
            if f <= a {
                1.0
            } else if f >= b {
                0.0
            } else {
                0.5 + 0.5 * (std::f32::consts::PI * (f - a) / (b - a)).cos()
            }
        };
        let bass_w = (0..bins).map(|k| fall(hz(k), 150.0, 300.0)).collect();
        // Voice band: up from ~150 Hz, full 250 Hz–7 kHz, tapering to 30 % by 12 kHz.
        let voice_w = (0..bins)
            .map(|k| {
                let f = hz(k);
                let up = 1.0 - fall(f, 150.0, 250.0);
                let down = 0.3 + 0.7 * fall(f, 7_000.0, 12_000.0);
                up * down
            })
            .collect();
        let transient_w = (0..bins).map(|k| fall(hz(k), 200.0, 400.0)).collect();
        Self { n, hop, bins, pre: n - hop, window, bass_w, voice_w, transient_w }
    }
}

struct Ffts {
    fwd: Arc<dyn RealToComplex<f32>>,
    inv: Arc<dyn ComplexToReal<f32>>,
}

/// Output of one block: four interleaved stereo buffers starting at `first_sample`
/// (may be negative: the first frames start before the track).
struct BlockOut {
    first_sample: i64,
    data: [Vec<f32>; 4],
}

impl StemSeparator for DspSeparator {
    fn id(&self) -> &'static str {
        "dsp"
    }

    fn version(&self) -> u32 {
        1
    }

    fn description(&self) -> &'static str {
        "Signal-processing approximation (median-filter harmonic/percussive split, low-band bass, \
         centre and stability cues for vocals). Not a trained separator: expect leakage between stems."
    }

    fn separate(
        &self,
        audio: &[f32],
        sample_rate: u32,
        control: &SeparationControl,
        sink: &mut dyn StemSink,
    ) -> Result<(), StemError> {
        let len = audio.len() / 2;
        if len == 0 {
            return Err(StemError::Empty);
        }
        if !(8_000..=384_000).contains(&sample_rate) {
            return Err(StemError::SampleRate(sample_rate));
        }
        let audio = &audio[..len * 2];
        let geo = Geometry::new(sample_rate);
        let mut planner = RealFftPlanner::<f32>::new();
        let ffts = Ffts { fwd: planner.plan_fft_forward(geo.n), inv: planner.plan_fft_inverse(geo.n) };

        // Frame k covers samples [k·hop − pre, k·hop − pre + n); with `pre = n − hop`
        // every sample of the track is covered by four full frames.
        let total_frames = (len - 1 + geo.pre) / geo.hop + 1;
        let bf = self.block_frames;
        let blocks = total_frames.div_ceil(bf);
        let threads = rayon::current_num_threads().max(1);

        let mut acc = Accumulator::new(len);
        let mut b0 = 0;
        while b0 < blocks {
            if control.is_cancelled() {
                return Err(StemError::Cancelled);
            }
            let b1 = (b0 + threads).min(blocks);
            let outs: Vec<BlockOut> = (b0..b1)
                .into_par_iter()
                .map(|b| {
                    let f0 = b * bf;
                    let f1 = ((b + 1) * bf).min(total_frames);
                    process_block(audio, &geo, &ffts, f0, f1, total_frames)
                })
                .collect();
            for out in outs {
                acc.add(&out);
                // Everything before the next block's first sample is final.
                let next_first = (out.first_sample + (bf * geo.hop) as i64).max(0) as usize;
                acc.flush_until(next_first.min(len), sink)?;
            }
            b0 = b1;
            control.set_progress(b0 as f32 / blocks as f32);
        }
        acc.flush_until(len, sink)?;
        control.set_progress(1.0);
        Ok(())
    }
}

/// Overlap-add accumulator that streams finished samples to the sink.
struct Accumulator {
    len: usize,
    /// First frame (track sample index) held in `buf`.
    start: usize,
    buf: [Vec<f32>; 4],
}

impl Accumulator {
    fn new(len: usize) -> Self {
        Self { len, start: 0, buf: Default::default() }
    }

    fn add(&mut self, out: &BlockOut) {
        let frames = out.data[0].len() / 2;
        // Clip the block to [start, len).
        let lo = out.first_sample.max(self.start as i64);
        let hi = (out.first_sample + frames as i64).min(self.len as i64);
        if hi <= lo {
            return;
        }
        let need = (hi as usize - self.start) * 2;
        for s in 0..4 {
            if self.buf[s].len() < need {
                self.buf[s].resize(need, 0.0);
            }
            let src_off = ((lo - out.first_sample) as usize) * 2;
            let dst_off = (lo as usize - self.start) * 2;
            let n = (hi - lo) as usize * 2;
            for (d, v) in self.buf[s][dst_off..dst_off + n].iter_mut().zip(&out.data[s][src_off..src_off + n])
            {
                *d += v;
            }
        }
    }

    fn flush_until(&mut self, until: usize, sink: &mut dyn StemSink) -> Result<(), StemError> {
        if until <= self.start {
            return Ok(());
        }
        let n = (until - self.start) * 2;
        for s in 0..4 {
            if self.buf[s].len() < n {
                self.buf[s].resize(n, 0.0);
            }
        }
        sink.write([&self.buf[0][..n], &self.buf[1][..n], &self.buf[2][..n], &self.buf[3][..n]])?;
        for s in 0..4 {
            self.buf[s].drain(..n);
        }
        self.start = until;
        Ok(())
    }
}

/// Median of a small slice (reorders it). Returns 0 for an empty slice.
#[inline]
fn median(v: &mut [f32]) -> f32 {
    if v.is_empty() {
        return 0.0;
    }
    let mid = v.len() / 2;
    let (_, m, _) = v.select_nth_unstable_by(mid, f32::total_cmp);
    *m
}

/// Separate frames `f0..f1` (with context from the neighbours) into four stems.
fn process_block(audio: &[f32], geo: &Geometry, ffts: &Ffts, f0: usize, f1: usize, total: usize) -> BlockOut {
    let n = geo.n;
    let bins = geo.bins;
    let len = (audio.len() / 2) as i64;
    let margin = (H_LEN / 2).max(L_TAPS / 2 * L_STRIDE) + 1;
    let fa = f0.saturating_sub(margin);
    let fb = (f1 + margin).min(total);
    let nf = fb - fa;

    // ---- analysis -------------------------------------------------------
    let mut spec_l = vec![Complex::new(0.0f32, 0.0); nf * bins];
    let mut spec_r = vec![Complex::new(0.0f32, 0.0); nf * bins];
    let mut mag = vec![0.0f32; nf * bins];
    let mut centre = vec![0.0f32; nf * bins];
    let mut in_l = ffts.fwd.make_input_vec();
    let mut in_r = ffts.fwd.make_input_vec();
    let mut scratch = ffts.fwd.make_scratch_vec();
    for fi in 0..nf {
        let start = ((fa + fi) * geo.hop) as i64 - geo.pre as i64;
        for i in 0..n {
            let t = start + i as i64;
            let (l, r) = if t >= 0 && t < len {
                let j = t as usize * 2;
                (audio[j], audio[j + 1])
            } else {
                (0.0, 0.0)
            };
            let w = geo.window[i];
            in_l[i] = if l.is_finite() { l * w } else { 0.0 };
            in_r[i] = if r.is_finite() { r * w } else { 0.0 };
        }
        let row = fi * bins..(fi + 1) * bins;
        // realfft errors only on length mismatch, which the planner rules out.
        let _ = ffts.fwd.process_with_scratch(&mut in_l, &mut spec_l[row.clone()], &mut scratch);
        let _ = ffts.fwd.process_with_scratch(&mut in_r, &mut spec_r[row.clone()], &mut scratch);
        for k in row {
            let (a, b) = (spec_l[k].norm(), spec_r[k].norm());
            mag[k] = 0.5 * (a + b);
            let diff = (spec_l[k] - spec_r[k]).norm();
            centre[k] = (1.0 - diff / (a + b + EPS)).clamp(0.0, 1.0);
        }
    }

    // ---- masks and synthesis for the central frames ----------------------
    let out_frames = (f1 - f0 - 1) * geo.hop + n;
    let mut out: [Vec<f32>; 4] = std::array::from_fn(|_| vec![0.0f32; out_frames * 2]);
    let mut stem_l = ffts.inv.make_input_vec();
    let mut stem_r = ffts.inv.make_input_vec();
    let mut time_l = ffts.inv.make_output_vec();
    let mut time_r = ffts.inv.make_output_vec();
    let mut iscratch = ffts.inv.make_scratch_vec();
    let mut masks = vec![[0.0f32; 4]; bins];
    let mut tmp_h = [0.0f32; H_LEN];
    let mut tmp_p = [0.0f32; P_LEN];
    let mut tmp_l = [0.0f32; L_TAPS];
    let norm = 1.0 / (n as f32 * OLA_NORM);

    for f in f0..f1 {
        let fi = f - fa;
        for k in 0..bins {
            // Harmonic: median across time.
            let lo = fi.saturating_sub(H_LEN / 2);
            let hi = (fi + H_LEN / 2 + 1).min(nf);
            let mut c = 0;
            for t in lo..hi {
                tmp_h[c] = mag[t * bins + k];
                c += 1;
            }
            let h = median(&mut tmp_h[..c]);
            // Percussive: median across frequency.
            let lo = k.saturating_sub(P_LEN / 2);
            let hi = (k + P_LEN / 2 + 1).min(bins);
            let mut c = 0;
            for q in lo..hi {
                tmp_p[c] = mag[fi * bins + q];
                c += 1;
            }
            // Low partials are too sparse for a median across frequency to see a kick
            // drum's body; there, energy well above the harmonic median is a transient.
            let s_now = mag[fi * bins + k];
            let p = median(&mut tmp_p[..c]).max(geo.transient_w[k] * (s_now - h).max(0.0));
            // Long-term stability: sparse median over ~2 s.
            let mut c = 0;
            for j in 0..L_TAPS {
                let off = (j as i64 - (L_TAPS / 2) as i64) * L_STRIDE as i64;
                let t = fi as i64 + off;
                if t >= 0 && (t as usize) < nf {
                    tmp_l[c] = mag[t as usize * bins + k];
                    c += 1;
                }
            }
            let hl = median(&mut tmp_l[..c]);
            // Centre measure, averaged over three frames to tame per-bin noise.
            let c_lo = fi.saturating_sub(1);
            let c_hi = (fi + 2).min(nf);
            let cen = (c_lo..c_hi).map(|t| centre[t * bins + k]).sum::<f32>() / (c_hi - c_lo) as f32;

            let fluct = ((h - hl).max(0.0) / (h + EPS)).min(1.0);
            let voiceness = cen.powi(CENTRE_POW) * (STABLE_VOICE + (1.0 - STABLE_VOICE) * fluct);
            let wb = geo.bass_w[k];
            let wv = (1.0 - wb) * geo.voice_w[k] * voiceness;
            let wo = (1.0 - wb - wv).max(0.0);
            let e_d = p * p;
            let e_b = (wb * h) * (wb * h);
            let e_v = (wv * h) * (wv * h);
            let e_o = (wo * h) * (wo * h);
            let total_e = e_d + e_b + e_v + e_o;
            let m = if total_e > EPS {
                let md = e_d / total_e;
                let mb = e_b / total_e;
                let mv = e_v / total_e;
                [mv, md, mb, (1.0 - mv - md - mb).max(0.0)]
            } else {
                [0.0, 0.0, 0.0, 1.0]
            };
            masks[k] = m;
        }

        let row = fi * bins..(fi + 1) * bins;
        let out_off = (f - f0) * geo.hop;
        for stem in Stem::ALL {
            let s = stem.index();
            for (k, (cl, cr)) in spec_l[row.clone()].iter().zip(&spec_r[row.clone()]).enumerate() {
                let g = masks[k][s];
                stem_l[k] = cl * g;
                stem_r[k] = cr * g;
            }
            // DC and Nyquist must be real for the inverse real FFT.
            for v in [&mut stem_l, &mut stem_r] {
                v[0].im = 0.0;
                if let Some(last) = v.last_mut() {
                    last.im = 0.0;
                }
            }
            let _ = ffts.inv.process_with_scratch(&mut stem_l, &mut time_l, &mut iscratch);
            let _ = ffts.inv.process_with_scratch(&mut stem_r, &mut time_r, &mut iscratch);
            let dst = &mut out[s][out_off * 2..(out_off + n) * 2];
            for i in 0..n {
                let w = geo.window[i] * norm;
                dst[2 * i] += time_l[i] * w;
                dst[2 * i + 1] += time_r[i] * w;
            }
        }
    }

    BlockOut { first_sample: (f0 * geo.hop) as i64 - geo.pre as i64, data: out }
}
