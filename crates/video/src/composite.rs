//! The CPU compositor for what two texture layers cannot draw: pattern (luma) transitions, the
//! additive dissolve and keyed pictures (a luma or chroma key that lets the other side show
//! through). Both pictures are sampled (nearest neighbour, letterboxed) onto one canvas and
//! blended row by row in integer arithmetic; the result is one RGBA picture that the output
//! uploads like any deck's.
//!
//! Pixels outside both pictures (letterbox bars, or where both sides are keyed out) come out
//! transparent, so the output's own background shows there.
//!
//! The patterns are generated in code ([`LumaPattern`]); nothing is loaded from files.

use crate::mix::Cover;
use crate::Frame;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;

/// Largest canvas edge (pixels): the decoders never produce more, so this only bounds a hostile
/// caller.
const MAX_EDGE: u32 = 4096;
/// Width of the soft edge of a pattern transition and of a key, in 8-bit steps.
const SOFT: i32 = 20;

/// A greyscale pattern for [`crate::mix::Transition::Luma`]: B appears first where the pattern
/// is darkest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum LumaPattern {
    /// A diagonal gradient from the top left corner.
    #[default]
    Linear,
    /// A circle growing from the centre.
    Radial,
    /// Eight horizontal blinds that open together.
    Blinds,
    /// A radar sweep clockwise from twelve o'clock.
    Clock,
    /// A diamond growing from the centre.
    Diamond,
    /// Blocks in a fixed pseudo-random order.
    Noise,
}

impl LumaPattern {
    /// Every pattern, in the order of the UI.
    pub const ALL: [LumaPattern; 6] = [
        LumaPattern::Linear,
        LumaPattern::Radial,
        LumaPattern::Blinds,
        LumaPattern::Clock,
        LumaPattern::Diamond,
        LumaPattern::Noise,
    ];

    /// The name used in commands and settings.
    pub fn id(self) -> &'static str {
        match self {
            LumaPattern::Linear => "linear",
            LumaPattern::Radial => "radial",
            LumaPattern::Blinds => "blinds",
            LumaPattern::Clock => "clock",
            LumaPattern::Diamond => "diamond",
            LumaPattern::Noise => "noise",
        }
    }

    /// Display name.
    pub fn name(self) -> &'static str {
        match self {
            LumaPattern::Linear => "Diagonal",
            LumaPattern::Radial => "Circle",
            LumaPattern::Blinds => "Blinds",
            LumaPattern::Clock => "Clock sweep",
            LumaPattern::Diamond => "Diamond",
            LumaPattern::Noise => "Noise blocks",
        }
    }

    /// The pattern a command name selects.
    pub fn from_id(id: &str) -> Option<LumaPattern> {
        Self::ALL.iter().copied().find(|p| p.id() == id)
    }

    /// The pattern's value, 0 (appears first) to 255, at pixel (`x`, `y`) of a `w` by `h` canvas.
    pub fn value(self, x: u32, y: u32, w: u32, h: u32) -> u8 {
        let (w, h) = (w.max(1) as f32, h.max(1) as f32);
        let (nx, ny) = ((x as f32 + 0.5) / w, (y as f32 + 0.5) / h);
        let v = match self {
            LumaPattern::Linear => (nx + ny) * 0.5,
            LumaPattern::Radial => {
                let (dx, dy) = ((nx - 0.5) * w, (ny - 0.5) * h);
                let far = (w * w + h * h).sqrt() * 0.5;
                (dx * dx + dy * dy).sqrt() / far
            }
            LumaPattern::Blinds => (ny * 8.0).fract(),
            LumaPattern::Clock => {
                // Angle from twelve o'clock, clockwise, as a fraction of a turn.
                let (dx, dy) = (nx - 0.5, ny - 0.5);
                let turn = dx.atan2(-dy) / std::f32::consts::TAU;
                if turn < 0.0 {
                    turn + 1.0
                } else {
                    turn
                }
            }
            LumaPattern::Diamond => ((nx - 0.5).abs() * w + (ny - 0.5).abs() * h) / ((w + h) * 0.5),
            LumaPattern::Noise => {
                let cell = (h / 90.0).max(2.0) as u32;
                let hash = hash2(x / cell, y / cell);
                return (hash >> 24) as u8;
            }
        };
        (v.clamp(0.0, 1.0) * 255.0) as u8
    }
}

/// A fixed-seed integer hash of two coordinates (splitmix-style finaliser).
fn hash2(x: u32, y: u32) -> u32 {
    let mut z = (u64::from(x) << 32 | u64::from(y)).wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    (z ^ (z >> 31)) as u32
}

/// How a picture is keyed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum KeyMode {
    /// The picture is opaque.
    #[default]
    Off,
    /// Pixels as bright as the key colour (within the tolerance) become transparent: key out
    /// black, or white.
    Luma,
    /// Pixels of the key colour's hue (within the tolerance), whatever their brightness,
    /// become transparent: key out a green or blue screen.
    Chroma,
}

impl KeyMode {
    /// Every mode.
    pub const ALL: [KeyMode; 3] = [KeyMode::Off, KeyMode::Luma, KeyMode::Chroma];

    /// The name used in commands and settings.
    pub fn id(self) -> &'static str {
        match self {
            KeyMode::Off => "off",
            KeyMode::Luma => "luma",
            KeyMode::Chroma => "chroma",
        }
    }

    /// Display name.
    pub fn name(self) -> &'static str {
        match self {
            KeyMode::Off => "No key",
            KeyMode::Luma => "Brightness key",
            KeyMode::Chroma => "Colour key",
        }
    }

    /// The mode a command name selects.
    pub fn from_id(id: &str) -> Option<KeyMode> {
        Self::ALL.iter().copied().find(|m| m.id() == id)
    }
}

/// A key on one side's picture.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Key {
    /// How the picture is keyed.
    pub mode: KeyMode,
    /// The colour to key out.
    pub color: [u8; 3],
    /// How far from the key colour still counts, 0 (exact) to 1 (everything).
    pub tolerance: f32,
}

impl Key {
    /// No key.
    pub const OFF: Key = Key { mode: KeyMode::Off, color: [0, 255, 0], tolerance: 0.3 };

    /// Whether the key does anything.
    pub fn active(&self) -> bool {
        self.mode != KeyMode::Off
    }
}

#[inline]
fn luma(r: i32, g: i32, b: i32) -> i32 {
    (54 * r + 183 * g + 19 * b) >> 8
}

/// Opacity 0..=256 of a pixel under `key` (`kl` is the key colour's brightness, `kcb`/`kcr` its
/// chroma, `tol` the tolerance in the unit of the distance).
struct KeyKernel {
    mode: KeyMode,
    kl: i32,
    kcb: i32,
    kcr: i32,
    tol: i32,
}

impl KeyKernel {
    fn new(key: &Key) -> KeyKernel {
        let [r, g, b] = key.color.map(i32::from);
        let t = if key.tolerance.is_finite() { key.tolerance.clamp(0.0, 1.0) } else { 0.0 };
        let scale = if key.mode == KeyMode::Chroma { 181.0 } else { 255.0 };
        KeyKernel {
            mode: key.mode,
            kl: luma(r, g, b),
            kcb: (-43 * r - 85 * g + 128 * b) >> 8,
            kcr: (128 * r - 107 * g - 21 * b) >> 8,
            tol: (t * scale) as i32,
        }
    }

    #[inline]
    fn alpha(&self, p: &[u8]) -> i32 {
        let (r, g, b) = (i32::from(p[0]), i32::from(p[1]), i32::from(p[2]));
        let d = match self.mode {
            KeyMode::Off => return 256,
            KeyMode::Luma => (luma(r, g, b) - self.kl).abs(),
            KeyMode::Chroma => {
                let cb = (-43 * r - 85 * g + 128 * b) >> 8;
                let cr = (128 * r - 107 * g - 21 * b) >> 8;
                let (dx, dy) = ((cb - self.kcb) as f32, (cr - self.kcr) as f32);
                (dx * dx + dy * dy).sqrt() as i32
            }
        };
        // Transparent within the tolerance, opaque beyond it plus the soft edge.
        ((d - self.tol) * 256 / SOFT).clamp(0, 256)
    }
}

/// Where the picture of one side lands on the canvas.
struct Fit {
    /// Left edge, top edge, width and height of the picture on the canvas.
    x0: usize,
    y0: usize,
    w: usize,
    h: usize,
}

impl Fit {
    fn new(src: &Frame, cw: usize, ch: usize) -> Fit {
        let (sw, sh) = (src.width.max(1) as usize, src.height.max(1) as usize);
        // Largest size with the picture's aspect that fits (integer maths, no overflow: both
        // edges are at most MAX_EDGE).
        let (w, h) =
            if sw * ch > sh * cw { (cw, (sh * cw / sw).max(1)) } else { ((sw * ch / sh).max(1), ch) };
        Fit { x0: (cw - w.min(cw)) / 2, y0: (ch - h.min(ch)) / 2, w: w.min(cw), h: h.min(ch) }
    }
}

/// One composition: the pictures, where they sit, how B covers A and the keys.
#[derive(Clone, Copy)]
struct Job<'a> {
    a: &'a Frame,
    b: &'a Frame,
    fit_a: &'a Fit,
    fit_b: &'a Fit,
    cover: Cover,
    map: Option<&'a [u8]>,
    key_a: Key,
    key_b: Key,
}

/// Blends pairs of pictures; keeps its scratch buffers, the generated patterns and the output
/// buffer between calls so that steady-state calls allocate nothing.
#[derive(Default)]
pub struct Compositor {
    maps: HashMap<(LumaPattern, u32, u32), Arc<Vec<u8>>>,
    out: Option<Arc<Frame>>,
    row_a: Vec<u8>,
    row_b: Vec<u8>,
    xmap_a: Vec<u32>,
    xmap_b: Vec<u32>,
    cov: Vec<u16>,
    alpha_a: Vec<u16>,
    alpha_b: Vec<u16>,
}

impl Compositor {
    /// A compositor with no cached state.
    pub fn new() -> Compositor {
        Compositor::default()
    }

    /// The canvas for two pictures: as large as the larger of each edge.
    pub fn canvas_size(a: &Frame, b: &Frame) -> (u32, u32) {
        (a.width.max(b.width).clamp(1, MAX_EDGE), a.height.max(b.height).clamp(1, MAX_EDGE))
    }

    fn map(&mut self, pattern: LumaPattern, w: u32, h: u32) -> Arc<Vec<u8>> {
        if let Some(m) = self.maps.get(&(pattern, w, h)) {
            return m.clone();
        }
        if self.maps.len() >= 8 {
            self.maps.clear();
        }
        let mut v = Vec::with_capacity(w as usize * h as usize);
        for y in 0..h {
            for x in 0..w {
                v.push(pattern.value(x, y, w, h));
            }
        }
        let m = Arc::new(v);
        self.maps.insert((pattern, w, h), m.clone());
        m
    }

    /// Combine picture `a` (side A) and `b` (side B) as `cover` says, with the pattern for
    /// [`Cover::Luma`] and optional keys on each side. The result is on a canvas of
    /// [`Compositor::canvas_size`].
    pub fn compose(
        &mut self,
        a: &Frame,
        b: &Frame,
        cover: Cover,
        pattern: LumaPattern,
        key_a: Key,
        key_b: Key,
    ) -> Arc<Frame> {
        let (cw, ch) = Self::canvas_size(a, b);
        let (cwu, chu) = (cw as usize, ch as usize);
        let fit_a = Fit::new(a, cwu, chu);
        let fit_b = Fit::new(b, cwu, chu);
        let map = matches!(cover, Cover::Luma(_)).then(|| self.map(pattern, cw, ch));

        // The output buffer: reused unless something still holds the previous picture.
        let reusable =
            self.out.take().filter(|arc| Arc::strong_count(arc) == 1 && arc.width == cw && arc.height == ch);
        let mut out = reusable.unwrap_or_else(|| {
            Arc::new(Frame { width: cw, height: ch, rgba: vec![0; cwu * chu * 4], index: 0, time: 0.0 })
        });
        if let Some(f) = Arc::get_mut(&mut out) {
            f.index = b.index;
            f.time = b.time;
            let job = Job {
                a,
                b,
                fit_a: &fit_a,
                fit_b: &fit_b,
                cover,
                map: map.as_deref().map(Vec::as_slice),
                key_a,
                key_b,
            };
            self.blend_into(f, &job);
        }
        self.out = Some(out.clone());
        out
    }

    fn blend_into(&mut self, out: &mut Frame, job: &Job) {
        let Job { a, b, fit_a, fit_b, cover, map, key_a, key_b } = *job;
        let (cw, ch) = (out.width as usize, out.height as usize);
        let row_bytes = cw * 4;
        // Column tables: canvas column -> source column (u32::MAX outside the picture).
        fill_xmap(&mut self.xmap_a, a, fit_a, cw);
        fill_xmap(&mut self.xmap_b, b, fit_b, cw);
        self.row_a.resize(row_bytes, 0);
        self.row_b.resize(row_bytes, 0);
        self.cov.resize(cw, 0);
        self.alpha_a.resize(cw, 256);
        self.alpha_b.resize(cw, 256);
        let (ka, kb) = (KeyKernel::new(&key_a), KeyKernel::new(&key_b));
        let (keyed_a, keyed_b) = (key_a.active(), key_b.active());

        // Coverage of B as 0..=256, by pattern value for the pattern transition.
        let mut lut = [0u16; 256];
        let mut constant: Option<u16> = None;
        let mut split: Option<(usize, u16, u16)> = None; // column where coverage changes, left, right
        let add = matches!(cover, Cover::Add(_));
        match cover {
            Cover::Side(b_side) => constant = Some(if b_side { 256 } else { 0 }),
            Cover::Mix(p) | Cover::Add(p) => constant = Some(to_256(p)),
            Cover::FromRight(x) => split = Some((frac_col(x, cw), 0, 256)),
            Cover::FromLeft(x) => split = Some((frac_col(x, cw), 256, 0)),
            Cover::Luma(p) => {
                let p = if p.is_finite() { p.clamp(0.0, 1.0) } else { 0.0 };
                let t = (p * (255 + SOFT) as f32) as i32;
                for (m, l) in lut.iter_mut().enumerate() {
                    *l = ((t - m as i32) * 256 / SOFT).clamp(0, 256) as u16;
                }
            }
        }

        let rows = out.rgba.chunks_exact_mut(row_bytes);
        for (y, orow) in rows.enumerate().take(ch) {
            let ra = source_row(&mut self.row_a, a, fit_a, &self.xmap_a, y);
            let rb = source_row(&mut self.row_b, b, fit_b, &self.xmap_b, y);
            // Coverage of B per pixel.
            if let Some(c) = constant {
                self.cov.fill(c);
            } else if let Some((col, left, right)) = split {
                for (x, c) in self.cov.iter_mut().enumerate() {
                    *c = if x < col { left } else { right };
                }
            } else if let Some(m) = map {
                if let Some(mrow) = m.get(y * cw..(y + 1) * cw) {
                    for (c, v) in self.cov.iter_mut().zip(mrow) {
                        *c = lut[usize::from(*v)];
                    }
                }
            }
            if keyed_a {
                for (al, p) in self.alpha_a.iter_mut().zip(ra.as_chunks::<4>().0.iter()) {
                    *al = ka.alpha(p) as u16;
                }
            }
            if keyed_b {
                for (al, p) in self.alpha_b.iter_mut().zip(rb.as_chunks::<4>().0.iter()) {
                    *al = kb.alpha(p) as u16;
                }
            }
            let px = orow
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(ra.as_chunks::<4>().0.iter())
                .zip(rb.as_chunks::<4>().0.iter());
            for (i, ((o, pa), pb)) in px.enumerate() {
                let w = i32::from(self.cov.get(i).copied().unwrap_or(0));
                let (wa, wb) = if add {
                    let mut wa = (2 * (256 - w)).min(256);
                    let mut wb = (2 * w).min(256);
                    if keyed_a {
                        wa = (wa * i32::from(self.alpha_a.get(i).copied().unwrap_or(256))) >> 8;
                    }
                    if keyed_b {
                        wb = (wb * i32::from(self.alpha_b.get(i).copied().unwrap_or(256))) >> 8;
                    }
                    (wa, wb)
                } else {
                    let (mut wa, mut wb) = (256 - w, w);
                    match (keyed_a, keyed_b) {
                        (false, false) => {}
                        (true, false) => {
                            wa = (wa * i32::from(self.alpha_a.get(i).copied().unwrap_or(256))) >> 8;
                            wb = 256 - wa;
                        }
                        (false, true) => {
                            wb = (wb * i32::from(self.alpha_b.get(i).copied().unwrap_or(256))) >> 8;
                            wa = 256 - wb;
                        }
                        (true, true) => {
                            wa = (wa * i32::from(self.alpha_a.get(i).copied().unwrap_or(256))) >> 8;
                            wb = (wb * i32::from(self.alpha_b.get(i).copied().unwrap_or(256))) >> 8;
                        }
                    }
                    (wa, wb)
                };
                // Letterbox bars are transparent: weight them out so the output's background
                // shows instead of black.
                let (pa_in, pb_in) = (pa[3] != 0, pb[3] != 0);
                let (wa, wb) = (if pa_in { wa } else { 0 }, if pb_in { wb } else { 0 });
                let sum = (wa + wb).clamp(0, 256);
                if sum >= 256 || add && sum > 0 {
                    for k in 0..3 {
                        let v = (i32::from(pa[k]) * wa + i32::from(pb[k]) * wb) >> 8;
                        o[k] = v.clamp(0, 255) as u8;
                    }
                    o[3] = 255;
                } else if sum == 0 {
                    o.copy_from_slice(&[0, 0, 0, 0]);
                } else {
                    // Partly transparent: un-premultiply the colour.
                    for k in 0..3 {
                        let v = (i32::from(pa[k]) * wa + i32::from(pb[k]) * wb) / sum;
                        o[k] = v.clamp(0, 255) as u8;
                    }
                    o[3] = (sum * 255 / 256) as u8;
                }
            }
        }
    }
}

fn to_256(p: f32) -> u16 {
    if p.is_finite() {
        (p.clamp(0.0, 1.0) * 256.0) as u16
    } else {
        0
    }
}

fn frac_col(x: f32, cw: usize) -> usize {
    if x.is_finite() {
        ((x.clamp(0.0, 1.0) * cw as f32) as usize).min(cw)
    } else {
        0
    }
}

/// Canvas column -> source column for a picture placed by `fit`.
fn fill_xmap(map: &mut Vec<u32>, src: &Frame, fit: &Fit, cw: usize) {
    map.clear();
    map.extend((0..cw).map(|x| {
        if x < fit.x0 || x >= fit.x0 + fit.w {
            u32::MAX
        } else {
            let sx = (x - fit.x0) * src.width as usize / fit.w.max(1);
            sx.min(src.width.saturating_sub(1) as usize) as u32
        }
    }));
}

/// The canvas row `y` of a picture as RGBA: a direct slice when the picture fills the canvas,
/// else sampled into `scratch` with transparent letterbox bars.
fn source_row<'a>(scratch: &'a mut Vec<u8>, src: &'a Frame, fit: &Fit, xmap: &[u32], y: usize) -> &'a [u8] {
    let cw = xmap.len();
    let sw = src.width as usize;
    if fit.w == cw && sw == cw && fit.h == src.height as usize && fit.y0 == 0 {
        let start = y * cw * 4;
        return src.rgba.get(start..start + cw * 4).unwrap_or(&[]);
    }
    scratch.clear();
    scratch.resize(cw * 4, 0);
    if y >= fit.y0 && y < fit.y0 + fit.h {
        let sy =
            ((y - fit.y0) * src.height as usize / fit.h.max(1)).min(src.height.saturating_sub(1) as usize);
        let base = sy * sw * 4;
        for (x, o) in scratch.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let sx = xmap.get(x).copied().unwrap_or(u32::MAX);
            if sx != u32::MAX {
                let i = base + sx as usize * 4;
                if let Some(p) = src.rgba.get(i..i + 4) {
                    o.copy_from_slice(p);
                }
            }
        }
    }
    scratch
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: u32, h: u32, rgb: [u8; 3]) -> Frame {
        let mut rgba = Vec::new();
        for _ in 0..w * h {
            rgba.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
        }
        Frame { width: w, height: h, rgba, index: 0, time: 0.0 }
    }

    const RED: [u8; 3] = [255, 0, 0];
    const BLUE: [u8; 3] = [0, 0, 255];

    /// How many pixels of `f` are blue, as a fraction.
    fn blue_share(f: &Frame) -> f32 {
        let n = f.rgba.as_chunks::<4>().0.iter().filter(|p| p[2] > 127 && p[0] < 128).count();
        n as f32 / (f.width * f.height) as f32
    }

    #[test]
    fn patterns_start_at_a_end_at_b_and_only_grow() {
        let (a, b) = (solid(64, 36, RED), solid(64, 36, BLUE));
        let mut c = Compositor::new();
        for pattern in LumaPattern::ALL {
            let at =
                |c: &mut Compositor, p: f32| c.compose(&a, &b, Cover::Luma(p), pattern, Key::OFF, Key::OFF);
            let first = at(&mut c, 0.0);
            assert!(
                first.rgba.as_chunks::<4>().0.iter().all(|p| p[0] == 255 && p[2] == 0),
                "{pattern:?} at 0 is not A"
            );
            let last = at(&mut c, 1.0);
            assert!(
                last.rgba.as_chunks::<4>().0.iter().all(|p| p[2] == 255 && p[0] == 0),
                "{pattern:?} at 1 is not B"
            );
            let mut prev = 0.0;
            for i in 1..20 {
                let share = blue_share(&at(&mut c, i as f32 / 20.0));
                assert!(share >= prev, "{pattern:?}: B shrank at step {i}");
                prev = share;
            }
            let mid = blue_share(&at(&mut c, 0.5));
            assert!(mid > 0.15 && mid < 0.85, "{pattern:?}: halfway shows {mid} of B");
        }
    }

    #[test]
    fn patterns_differ_from_each_other() {
        let (w, h) = (32, 18);
        let maps: Vec<Vec<u8>> = LumaPattern::ALL
            .iter()
            .map(|p| (0..h).flat_map(|y| (0..w).map(move |x| p.value(x, y, w, h))).collect())
            .collect();
        for i in 0..maps.len() {
            for j in i + 1..maps.len() {
                assert_ne!(
                    maps[i],
                    maps[j],
                    "{:?} and {:?} are the same",
                    LumaPattern::ALL[i],
                    LumaPattern::ALL[j]
                );
            }
        }
        // The noise is the same every time (fixed seed).
        assert_eq!(LumaPattern::Noise.value(5, 7, 64, 36), LumaPattern::Noise.value(5, 7, 64, 36));
    }

    #[test]
    fn additive_dissolve_ends_on_the_pictures_and_brightens_between() {
        let (a, b) = (solid(8, 8, [100, 100, 100]), solid(8, 8, [100, 100, 100]));
        let mut c = Compositor::new();
        let mid = c.compose(&a, &b, Cover::Add(0.5), LumaPattern::Linear, Key::OFF, Key::OFF);
        assert!(mid.rgba[0] > 150, "the middle should be brighter than either picture");
        let at_a = c.compose(&a, &b, Cover::Add(0.0), LumaPattern::Linear, Key::OFF, Key::OFF);
        assert_eq!(&at_a.rgba[..3], &[100, 100, 100]);
        let at_b = c.compose(&a, &b, Cover::Add(1.0), LumaPattern::Linear, Key::OFF, Key::OFF);
        assert_eq!(&at_b.rgba[..3], &[100, 100, 100]);
    }

    #[test]
    fn a_chroma_key_lets_the_other_side_show_through() {
        // B is a green screen with a red square; A is blue. B keyed, fader fully on B.
        let a = solid(32, 32, BLUE);
        let mut b = solid(32, 32, [0, 255, 0]);
        for y in 8..24 {
            for x in 8..24 {
                let i = (y * 32 + x) * 4;
                b.rgba[i..i + 3].copy_from_slice(&RED);
            }
        }
        let key = Key { mode: KeyMode::Chroma, color: [0, 255, 0], tolerance: 0.3 };
        let mut c = Compositor::new();
        let out = c.compose(&a, &b, Cover::Side(true), LumaPattern::Linear, Key::OFF, key);
        assert_eq!(out.pixel(16, 16).map(|p| p[0]), Some(255), "the square stays");
        assert_eq!(out.pixel(2, 2).map(|p| p[2]), Some(255), "the green shows A instead");
        // Unkeyed, the same fader position shows all of B.
        let plain = c.compose(&a, &b, Cover::Side(true), LumaPattern::Linear, Key::OFF, Key::OFF);
        assert_eq!(plain.pixel(2, 2).map(|p| p[1]), Some(255));
        // Fader on A: the keyed B is not visible at all.
        let at_a = c.compose(&a, &b, Cover::Side(false), LumaPattern::Linear, Key::OFF, key);
        assert!(at_a.rgba.as_chunks::<4>().0.iter().all(|p| p[2] == 255));
    }

    #[test]
    fn a_brightness_key_removes_black_or_white() {
        let a = solid(4, 4, [10, 200, 10]);
        let mut b = solid(4, 4, [0, 0, 0]);
        b.rgba[..4].copy_from_slice(&[255, 255, 255, 255]);
        let black = Key { mode: KeyMode::Luma, color: [0, 0, 0], tolerance: 0.2 };
        let mut c = Compositor::new();
        let out = c.compose(&a, &b, Cover::Side(true), LumaPattern::Linear, Key::OFF, black);
        assert_eq!(out.pixel(0, 0).map(|p| p[0]), Some(255), "white stays");
        assert_eq!(out.pixel(3, 3).map(|p| p[1]), Some(200), "black shows A");
    }

    #[test]
    fn pictures_of_different_shapes_are_letterboxed_with_transparent_bars() {
        let wide = solid(64, 36, RED);
        let square = solid(36, 36, BLUE);
        let mut c = Compositor::new();
        // Fully B: a square picture on a 64 x 36 canvas leaves bars at the sides.
        let out = c.compose(&wide, &square, Cover::Side(true), LumaPattern::Linear, Key::OFF, Key::OFF);
        assert_eq!((out.width, out.height), (64, 36));
        assert_eq!(out.pixel(0, 18).map(|p| p[3]), Some(0));
        assert_eq!(out.pixel(32, 18).map(|p| p[2]), Some(255));
    }

    #[test]
    fn hostile_parameters_do_not_panic() {
        let (a, b) = (solid(16, 9, RED), solid(7, 5, BLUE));
        let empty = Frame { width: 0, height: 0, rgba: Vec::new(), index: 0, time: 0.0 };
        let short = Frame { width: 16, height: 9, rgba: vec![0; 10], index: 0, time: 0.0 };
        let mut c = Compositor::new();
        let key = Key { mode: KeyMode::Chroma, color: [1, 2, 3], tolerance: f32::NAN };
        for cover in
            [Cover::Luma(f32::NAN), Cover::Mix(-4.0), Cover::Add(9.0), Cover::FromLeft(f32::INFINITY)]
        {
            for (x, y) in [(&a, &b), (&empty, &b), (&a, &empty), (&short, &b), (&a, &short)] {
                let _ = c.compose(x, y, cover, LumaPattern::Noise, key, key);
            }
        }
    }
}
