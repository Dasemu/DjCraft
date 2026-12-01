//! Small synthetic movies made in code, for tests, demos and screenshots (no binary video is
//! committed). Every picture carries its own frame number: the top half of the picture is 16
//! vertical stripes, white for a 1 bit and black for a 0 bit (most significant bit on the left),
//! which [`frame_number`] reads back from a decoded [`Frame`], also after downscaling.
//!
//! - [`mjpeg_mkv`]: Motion JPEG pictures (craft-video's encoder) in Matroska, every picture a
//!   keyframe.
//! - [`h264_mov`]: H.264 pictures of I_PCM macroblocks (samples known exactly, no encoder
//!   needed) in a QuickTime movie with an IDR picture every `gop` frames, optionally with PCM
//!   audio. The bitstream layout follows ITU-T H.264 §7.3 and is adapted from SoundCraft's
//!   `crates/video/src/synth.rs` (storytold, MIT OR Apache-2.0).

use crate::convert::Frame;
use crate::{Result, VideoError};
use craft_media::bitstream::{escape_rbsp, BitWriter};
use craft_media::isobmff::{
    AvcConfig, Brand, Mp4Writer, PcmConfig, SampleEntry, TrackConfig, WriteSample, WriterOptions,
};
use craft_media::matroska::{MkvWriter, MuxOptions, TrackKind, TrackSpec};
use std::io::Cursor;

/// Bits of the frame number drawn into every picture.
pub const CODE_BITS: u32 = 16;
/// Sample rate of the synthetic audio track.
pub const AUDIO_RATE: u32 = 48_000;
/// Most pictures a synthetic movie has.
const MAX_FRAMES: usize = 20_000;

fn err(e: impl std::fmt::Display) -> VideoError {
    VideoError::Container(e.to_string())
}

/// Whether the code stripe `x` (of `width` pixels) is a 1 bit of `n`.
fn code_bit(n: usize, x: usize, width: usize) -> bool {
    let bit = (x * CODE_BITS as usize) / width.max(1);
    let shift = CODE_BITS as usize - 1 - bit.min(CODE_BITS as usize - 1);
    (n >> shift) & 1 == 1
}

/// Grey level of the bottom half of picture `n`, so neighbouring pictures also differ there.
pub fn grey_of(n: usize) -> u8 {
    (40 + (n * 37) % 180) as u8
}

/// The frame number drawn into a synthetic picture, read from the middle of each stripe.
pub fn frame_number(f: &Frame) -> Option<u32> {
    if f.width < CODE_BITS || f.height < 4 {
        return None;
    }
    let y = f.height / 4;
    let mut n = 0u32;
    for b in 0..CODE_BITS {
        let x = ((2 * b + 1) * f.width) / (2 * CODE_BITS);
        let [r, g, bl, _] = f.pixel(x, y)?;
        let luma = (u32::from(r) + u32::from(g) + u32::from(bl)) / 3;
        n = (n << 1) | u32::from(luma > 128);
    }
    Some(n)
}

/// Interleaved signed 16-bit little-endian stereo: a 440 Hz tone, `secs` long.
pub fn tone_pcm(secs: f64) -> Vec<u8> {
    let frames = (secs.clamp(0.0, 3600.0) * f64::from(AUDIO_RATE)) as usize;
    let mut out = Vec::with_capacity(frames * 4);
    for i in 0..frames {
        let s = ((i as f64 * 440.0 * std::f64::consts::TAU / f64::from(AUDIO_RATE)).sin() * 8000.0) as i16;
        out.extend_from_slice(&s.to_le_bytes());
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

/// RGB pixels (`w` × `h`) of synthetic picture `n`.
fn picture_rgb(n: usize, w: usize, h: usize) -> Vec<u8> {
    let mut px = Vec::with_capacity(w * h * 3);
    let grey = grey_of(n);
    for y in 0..h {
        for x in 0..w {
            let v = if y < h / 2 {
                if code_bit(n, x, w) {
                    255
                } else {
                    0
                }
            } else {
                grey
            };
            px.extend_from_slice(&[v, v, v]);
        }
    }
    px
}

/// A Matroska movie of `n` Motion JPEG pictures (128 × 32) at `fps`, pictures only. (A PCM
/// track would not help: Symphonia, which decodes deck audio, reads no PCM from Matroska.)
pub fn mjpeg_mkv(n: usize, fps: u32) -> Result<Vec<u8>> {
    let (w, h) = (128u32, 32u32);
    let fps = fps.clamp(1, 240);
    let n = n.min(MAX_FRAMES);
    let frame_ns = 1_000_000_000u64 / u64::from(fps);
    let mut video = TrackSpec::new(TrackKind::Video, "V_MJPEG");
    video.video_size = Some((w, h));
    video.default_duration_ns = Some(frame_ns);
    let mut mw = MkvWriter::new(Cursor::new(Vec::new()), vec![video], MuxOptions::default()).map_err(err)?;
    let encoder = craft_video::mjpeg::Encoder::new(craft_video::mjpeg::EncoderConfig {
        quality: 92,
        ..Default::default()
    })
    .map_err(err)?;
    for i in 0..n {
        let jpg = encoder.encode(w, h, 3, &picture_rgb(i, w as usize, h as usize)).map_err(err)?;
        mw.write_frame(0, (i as u64 * frame_ns) as i64, true, &jpg, Some(frame_ns)).map_err(err)?;
    }
    Ok(mw.finish().map_err(err)?.into_inner())
}

fn nal(ref_idc: u8, t: u8, rbsp: &[u8]) -> Vec<u8> {
    let mut v = vec![(ref_idc << 5) | t];
    v.extend(escape_rbsp(rbsp));
    v
}

fn sps(mb_w: usize, mb_h: usize, reorder_hint: bool) -> Vec<u8> {
    let mut w = BitWriter::new();
    w.write_bits(66, 8); // profile_idc: Baseline
    w.write_bits(0, 8); // constraint flags
    w.write_bits(30, 8); // level_idc
    w.write_ue(0); // seq_parameter_set_id
    w.write_ue(0); // log2_max_frame_num_minus4
    w.write_ue(2); // pic_order_cnt_type 2: output order = decode order
    w.write_ue(1); // max_num_ref_frames
    w.write_bit(false); // gaps_in_frame_num_value_allowed_flag
    w.write_ue(mb_w.saturating_sub(1) as u32);
    w.write_ue(mb_h.saturating_sub(1) as u32);
    w.write_bit(true); // frame_mbs_only_flag
    w.write_bit(true); // direct_8x8_inference_flag
    w.write_bit(false); // frame_cropping_flag
    w.write_bit(reorder_hint); // vui_parameters_present_flag (Annex E), for the reorder limits only
    if !reorder_hint {
        w.rbsp_trailing();
        return nal(3, 7, &w.finish());
    }
    for _ in 0..8 {
        // aspect_ratio_info, overscan_info, video_signal_type, chroma_loc_info, timing_info,
        // nal_hrd and vcl_hrd parameters, pic_struct: none present
        w.write_bit(false);
    }
    w.write_bit(true); // bitstream_restriction_flag
    w.write_bit(true); // motion_vectors_over_pic_boundaries_flag
    w.write_ue(0); // max_bytes_per_pic_denom
    w.write_ue(0); // max_bits_per_mb_denom
    w.write_ue(16); // log2_max_mv_length_horizontal
    w.write_ue(16); // log2_max_mv_length_vertical
    w.write_ue(0); // max_num_reorder_frames: pictures come out as they are decoded
    w.write_ue(1); // max_dec_frame_buffering
    w.rbsp_trailing();
    nal(3, 7, &w.finish())
}

fn pps() -> Vec<u8> {
    let mut w = BitWriter::new();
    w.write_ue(0); // pic_parameter_set_id
    w.write_ue(0); // seq_parameter_set_id
    w.write_bit(false); // entropy_coding_mode_flag: CAVLC
    w.write_bit(false); // bottom_field_pic_order_in_frame_present_flag
    w.write_ue(0); // num_slice_groups_minus1
    w.write_ue(0); // num_ref_idx_l0_default_active_minus1
    w.write_ue(0); // num_ref_idx_l1_default_active_minus1
    w.write_bit(false); // weighted_pred_flag
    w.write_bits(0, 2); // weighted_bipred_idc
    w.write_se(0); // pic_init_qp_minus26
    w.write_se(0); // pic_init_qs_minus26
    w.write_se(0); // chroma_qp_index_offset
    w.write_bit(true); // deblocking_filter_control_present_flag
    w.write_bit(false); // constrained_intra_pred_flag
    w.write_bit(false); // redundant_pic_cnt_present_flag
    w.rbsp_trailing();
    nal(3, 8, &w.finish())
}

/// One I picture (IDR or not) of I_PCM macroblocks; `luma(mb_x, mb_y)` gives each one's grey.
fn pcm_picture(
    idr: bool,
    frame_num: u32,
    mb_w: usize,
    mb_h: usize,
    luma: &dyn Fn(usize, usize) -> u8,
) -> Vec<u8> {
    let mut w = BitWriter::new();
    w.write_ue(0); // first_mb_in_slice
    w.write_ue(7); // slice_type: I (all slices of the picture)
    w.write_ue(0); // pic_parameter_set_id
    w.write_bits(frame_num % 16, 4); // frame_num
    if idr {
        w.write_ue(0); // idr_pic_id
        w.write_bit(false); // no_output_of_prior_pics_flag
        w.write_bit(false); // long_term_reference_flag
    } else {
        w.write_bit(false); // adaptive_ref_pic_marking_mode_flag
    }
    w.write_se(0); // slice_qp_delta
    w.write_ue(1); // disable_deblocking_filter_idc: off
    for my in 0..mb_h {
        for mx in 0..mb_w {
            let y = luma(mx, my);
            w.write_ue(25); // mb_type I_PCM
            w.align_zero();
            let mut mb = vec![y; 256];
            mb.extend([128u8; 128]);
            w.write_bytes(&mb);
        }
    }
    w.rbsp_trailing();
    nal(3, if idr { 5 } else { 1 }, &w.finish())
}

fn length_prefixed(n: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(n.len() + 4);
    v.extend(u32::try_from(n.len()).unwrap_or(u32::MAX).to_be_bytes());
    v.extend(n);
    v
}

/// A QuickTime movie of `n` H.264 pictures (256 × 32, I_PCM) at `fps`, an IDR picture every
/// `gop` pictures, with `audio` adding a PCM tone track as long as the pictures.
pub fn h264_mov(n: usize, gop: usize, fps: u32, audio: bool) -> Result<Vec<u8>> {
    h264_mov_with(n, gop, fps, audio, true)
}

/// [`h264_mov`] with or without the stream's reorder limits. Without them a decoder must hold
/// pictures back until its picture buffer fills, so pictures come out many samples late.
pub fn h264_mov_with(n: usize, gop: usize, fps: u32, audio: bool, reorder_hint: bool) -> Result<Vec<u8>> {
    let (mb_w, mb_h) = (16usize, 2usize);
    let fps = fps.clamp(1, 240);
    let n = n.min(MAX_FRAMES);
    let avcc = AvcConfig::new(vec![sps(mb_w, mb_h, reorder_hint)], vec![pps()], 4);
    let mut mw = Mp4Writer::new(Cursor::new(Vec::new()), WriterOptions::new(Brand::Mov)).map_err(err)?;
    let vt = mw
        .add_track(TrackConfig::new(
            SampleEntry::avc(avcc, (mb_w * 16) as u16, (mb_h * 16) as u16),
            fps * 100,
        ))
        .map_err(err)?;
    let at = if audio {
        let cfg = PcmConfig {
            bits: 16,
            float: false,
            big_endian: false,
            signed: true,
            channels: 2,
            sample_rate: f64::from(AUDIO_RATE),
        };
        Some(mw.add_track(TrackConfig::new(SampleEntry::pcm(cfg), AUDIO_RATE)).map_err(err)?)
    } else {
        None
    };
    let mut frame_num = 0;
    for i in 0..n {
        let idr = i % gop.max(1) == 0;
        if idr {
            frame_num = 0;
        }
        let grey = grey_of(i);
        let pic = pcm_picture(idr, frame_num, mb_w, mb_h, &|x, y| {
            if y == 0 {
                if code_bit(i, x * 16, mb_w * 16) {
                    235
                } else {
                    16
                }
            } else {
                grey
            }
        });
        frame_num += 1;
        let au = length_prefixed(&pic);
        mw.write_sample(vt, WriteSample { data: &au, duration: 100, composition_offset: 0, is_sync: idr })
            .map_err(err)?;
    }
    if let Some(at) = at {
        let pcm = tone_pcm(n as f64 / f64::from(fps));
        for chunk in pcm.chunks(AUDIO_RATE as usize / 10 * 4) {
            mw.write_sample(
                at,
                WriteSample { data: chunk, duration: 0, composition_offset: 0, is_sync: true },
            )
            .map_err(err)?;
        }
    }
    Ok(mw.finish().map_err(err)?.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_round_trips_through_a_picture() {
        for n in [0usize, 1, 2, 255, 4097, 65_535] {
            let (w, h) = (64usize, 8usize);
            let rgb = picture_rgb(n, w, h);
            let rgba: Vec<u8> = rgb.as_chunks::<3>().0.iter().flat_map(|p| [p[0], p[1], p[2], 255]).collect();
            let f = Frame { width: w as u32, height: h as u32, rgba, index: 0, time: 0.0 };
            assert_eq!(frame_number(&f), Some(n as u32));
        }
    }
}
