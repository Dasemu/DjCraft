//! Decoded pictures (`craft_video::frame::VideoFrame`, planar Y'CbCr, RGB or grey at 8 to 16
//! bits) to packed RGBA, with an optional nearest-neighbour downscale to the output size.
//!
//! The fixed-point Y'CbCr matrix follows ITU-T BT.601 / BT.709 / BT.2020 (Kr, Kb constants) and is
//! adapted from SoundCraft's `crates/video/src/convert.rs` (storytold, MIT OR Apache-2.0).

use craft_video::frame::{ColorFamily, Plane, Samples, VideoFrame};

/// A decoded picture as packed RGBA, 8 bits per channel, opaque.
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// `width * height * 4` bytes, rows top to bottom, alpha always 255.
    pub rgba: Vec<u8>,
    /// Presentation index of the picture in its track (0-based, display order).
    pub index: usize,
    /// Presentation time in seconds.
    pub time: f64,
}

impl Frame {
    /// The RGBA value of pixel (`x`, `y`), `None` outside the picture.
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let i = (y as usize).checked_mul(self.width as usize)?.checked_add(x as usize)?.checked_mul(4)?;
        let p = self.rgba.get(i..i.checked_add(4)?)?;
        Some([p[0], p[1], p[2], p[3]])
    }
}

/// Y'CbCr → R'G'B' coefficients in 1/65536 units.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Matrix {
    cr_r: i32,
    cb_g: i32,
    cr_g: i32,
    cb_b: i32,
    full_range: bool,
}

impl Matrix {
    fn with_k(kr: f64, kb: f64, full_range: bool) -> Matrix {
        let kg = 1.0 - kr - kb;
        let s = 65536.0;
        Matrix {
            cr_r: (2.0 * (1.0 - kr) * s).round() as i32,
            cb_b: (2.0 * (1.0 - kb) * s).round() as i32,
            cb_g: (2.0 * (1.0 - kb) * kb / kg * s).round() as i32,
            cr_g: (2.0 * (1.0 - kr) * kr / kg * s).round() as i32,
            full_range,
        }
    }

    /// The matrix for an ITU-T H.273 `MatrixCoefficients` code (1 BT.709, 5/6 BT.601, 9/10
    /// BT.2020); unspecified codes choose by picture height, as players do.
    pub(crate) fn for_code(code: u8, height: u32, full_range: bool) -> Matrix {
        match code {
            1 => Matrix::with_k(0.2126, 0.0722, full_range),
            5 | 6 => Matrix::with_k(0.299, 0.114, full_range),
            9 | 10 => Matrix::with_k(0.2627, 0.0593, full_range),
            _ if height >= 600 => Matrix::with_k(0.2126, 0.0722, full_range),
            _ => Matrix::with_k(0.299, 0.114, full_range),
        }
    }

    #[inline]
    pub(crate) fn rgb(&self, y: u8, cb: u8, cr: u8) -> [u8; 3] {
        let (y, cb, cr) = (i32::from(y), i32::from(cb) - 128, i32::from(cr) - 128);
        let (y, cb, cr) = if self.full_range {
            (y << 16, cb, cr)
        } else {
            // Expand 16..235 (luma) and 16..240 (chroma) to full range.
            ((y - 16) * 76_309, (cb * 74_606) >> 16, (cr * 74_606) >> 16)
        };
        let y = y + (1 << 15);
        let r = (y + self.cr_r * cr) >> 16;
        let g = (y - self.cb_g * cb - self.cr_g * cr) >> 16;
        let b = (y + self.cb_b * cb) >> 16;
        [r.clamp(0, 255) as u8, g.clamp(0, 255) as u8, b.clamp(0, 255) as u8]
    }
}

/// The size that fits `w` × `h` inside `max_w` × `max_h` keeping the aspect ratio, never larger
/// than the source and at least 1 × 1.
pub fn fit_size(w: u32, h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    if w == 0 || h == 0 {
        return (1, 1);
    }
    let s = (f64::from(max_w.max(1)) / f64::from(w)).min(f64::from(max_h.max(1)) / f64::from(h)).min(1.0);
    (((f64::from(w) * s).round() as u32).max(1), ((f64::from(h) * s).round() as u32).max(1))
}

/// One source row of a plane as 8-bit samples (16-bit storage keeps its top 8 significant bits).
enum Row<'a> {
    U8(&'a [u8]),
    U16(&'a [u16], u32),
    Missing,
}

impl Row<'_> {
    fn of(p: Option<&Plane>, y: u32) -> Row<'_> {
        let Some(p) = p else { return Row::Missing };
        match p.samples() {
            Samples::U8(_) => p.row_u8(y).map_or(Row::Missing, Row::U8),
            Samples::U16(_) => {
                p.row_u16(y).map_or(Row::Missing, |r| Row::U16(r, u32::from(p.bit_depth().saturating_sub(8))))
            }
        }
    }

    #[inline]
    fn get(&self, x: usize, default: u8) -> u8 {
        match self {
            Row::U8(r) => r.get(x).copied().unwrap_or(default),
            Row::U16(r, shift) => r.get(x).map_or(default, |&v| (u32::from(v) >> shift).min(255) as u8),
            Row::Missing => default,
        }
    }
}

/// Convert a decoded picture to RGBA, downscaled (nearest neighbour) to fit `max_w` × `max_h`.
/// Short or missing planes read as black / neutral chroma; nothing here panics on odd input.
pub fn to_rgba(f: &VideoFrame, max_w: u32, max_h: u32, index: usize, time: f64) -> Frame {
    let (sw, sh) = (f.width(), f.height());
    let (dw, dh) = fit_size(sw, sh, max_w, max_h);
    let mut rgba = vec![0u8; (dw as usize).saturating_mul(dh as usize).saturating_mul(4)];
    let sub = f.subsampling();
    let (shx, shy) = (u32::from(sub.x.min(3)), u32::from(sub.y.min(3)));
    let matrix = Matrix::for_code(f.color.matrix, sh, f.color.full_range);
    // Source column of each output column, computed once.
    let cols: Vec<usize> =
        (0..dw).map(|ox| (u64::from(ox) * u64::from(sw) / u64::from(dw.max(1))) as usize).collect();
    let family = f.family();
    for (oy, line) in rgba.chunks_exact_mut((dw as usize).max(1) * 4).enumerate().take(dh as usize) {
        let sy = (oy as u64 * u64::from(sh) / u64::from(dh.max(1))) as u32;
        let p0 = Row::of(f.plane(0), sy);
        let (p1, p2) = match family {
            ColorFamily::YCbCr => (Row::of(f.plane(1), sy >> shy), Row::of(f.plane(2), sy >> shy)),
            ColorFamily::Rgb => (Row::of(f.plane(1), sy), Row::of(f.plane(2), sy)),
            ColorFamily::Gray => (Row::Missing, Row::Missing),
        };
        for (px, &sx) in line.as_chunks_mut::<4>().0.iter_mut().zip(&cols) {
            let rgb = match family {
                ColorFamily::YCbCr => {
                    let cx = sx >> shx;
                    let luma_black = if matrix.full_range { 0 } else { 16 };
                    matrix.rgb(p0.get(sx, luma_black), p1.get(cx, 128), p2.get(cx, 128))
                }
                ColorFamily::Rgb => [p0.get(sx, 0), p1.get(sx, 0), p2.get(sx, 0)],
                ColorFamily::Gray => {
                    let g = p0.get(sx, 0);
                    if f.color.full_range {
                        [g; 3]
                    } else {
                        let v = ((i32::from(g) - 16) * 255 / 219).clamp(0, 255) as u8;
                        [v; 3]
                    }
                }
            };
            px.copy_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
        }
    }
    Frame { width: dw, height: dh, rgba, index, time }
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_video::frame::Subsampling;

    fn ycbcr_frame(w: u32, h: u32, y: u8, cb: u8, cr: u8) -> VideoFrame {
        let (cw, ch) = Subsampling::S420.chroma_size(w, h);
        let plane =
            |pw: u32, ph: u32, v: u8| Plane::packed(pw, ph, 8, Samples::U8(vec![v; (pw * ph) as usize]));
        let planes = vec![plane(w, h, y).unwrap(), plane(cw, ch, cb).unwrap(), plane(cw, ch, cr).unwrap()];
        VideoFrame::new(w, h, ColorFamily::YCbCr, Subsampling::S420, planes, None).unwrap()
    }

    #[test]
    fn limited_range_extremes_map_to_black_and_white() {
        let black = to_rgba(&ycbcr_frame(4, 4, 16, 128, 128), 64, 64, 0, 0.0);
        let white = to_rgba(&ycbcr_frame(4, 4, 235, 128, 128), 64, 64, 0, 0.0);
        assert_eq!(black.pixel(1, 1), Some([0, 0, 0, 255]));
        assert_eq!(white.pixel(1, 1), Some([255, 255, 255, 255]));
    }

    #[test]
    fn red_stays_red_in_every_matrix() {
        for code in [1u8, 5, 9] {
            let [r, g, b] = Matrix::for_code(code, 480, false).rgb(81, 90, 240);
            assert!(r > 200 && g < 60 && b < 60, "matrix {code}: {r} {g} {b}");
        }
    }

    #[test]
    fn downscale_fits_inside_and_keeps_aspect() {
        let f = to_rgba(&ycbcr_frame(64, 32, 128, 128, 128), 16, 16, 0, 0.0);
        assert!(f.width <= 16 && f.height <= 16);
        assert_eq!(f.width, 2 * f.height);
        assert_eq!(f.rgba.len(), (f.width * f.height * 4) as usize);
    }

    #[test]
    fn ten_bit_samples_convert_like_eight_bit() {
        let (w, h) = (4u32, 2u32);
        let (cw, ch) = Subsampling::S420.chroma_size(w, h);
        let plane = |pw: u32, ph: u32, v: u16| {
            Plane::packed(pw, ph, 10, Samples::U16(vec![v; (pw * ph) as usize])).unwrap()
        };
        let f = VideoFrame::new(
            w,
            h,
            ColorFamily::YCbCr,
            Subsampling::S420,
            vec![plane(w, h, 940), plane(cw, ch, 512), plane(cw, ch, 512)],
            None,
        )
        .unwrap();
        assert_eq!(to_rgba(&f, 8, 8, 0, 0.0).pixel(0, 0), Some([255, 255, 255, 255]));
    }
}
