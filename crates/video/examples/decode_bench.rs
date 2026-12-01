//! Development tool: encode a moving test picture with craft-video's H.264 encoder (B-frames,
//! CABAC, a keyframe every 2 s), mux it into MP4, then time DjCraft's decode + RGBA conversion
//! playing forward, the way a deck does.
//!
//! `cargo run --release -p djcraft-video --example decode_bench -- [WIDTH HEIGHT FRAMES]`
//! (defaults: 1280 720 120 and 1920 1080 120)
//!
//! `... --example decode_bench -- --write OUT.mov WIDTH HEIGHT FRAMES` writes such a movie with a
//! PCM tone track instead, to load on a deck and measure the app's output frame rate.

use craft_media::isobmff::{
    AvcConfig, Brand, Mp4Writer, PcmConfig, SampleEntry, TrackConfig, WriteSample, WriterOptions,
};
use craft_video::h264::{Encoder, EncoderConfig, PacketFormat};
use djcraft_video::{FrameDecoder, Media};
use std::io::Cursor;
use std::time::Instant;

fn movie(w: u32, h: u32, n: usize, audio: bool) -> Result<Vec<u8>, String> {
    let mut cfg = EncoderConfig::new(w, h, 30, 1);
    cfg.format = PacketFormat::LengthPrefixed;
    cfg.keyint = 60;
    cfg.bframes = 2;
    let mut enc = Encoder::new(cfg).map_err(|e| e.to_string())?;
    let (wu, hu) = (w as usize, h as usize);
    let mut packets = Vec::new();
    for i in 0..n {
        let y: Vec<u8> = (0..wu * hu).map(|p| (((p % wu) + (p / wu) + i * 4) % 220 + 16) as u8).collect();
        let u: Vec<u8> = (0..wu * hu / 4).map(|p| ((p % (wu / 2) + i) % 200 + 28) as u8).collect();
        let v = vec![128u8; wu * hu / 4];
        let f = craft_video::h264::YuvFrame { y: &y, u: &u, v: &v, y_stride: wu, uv_stride: wu / 2 };
        packets.extend(enc.encode(&f, i as i64).map_err(|e| e.to_string())?);
    }
    packets.extend(enc.flush());
    let (sps, pps) = enc.sps_pps();
    let brand = if audio { Brand::Mov } else { Brand::Mp4 };
    let mut mw =
        Mp4Writer::new(Cursor::new(Vec::new()), WriterOptions::new(brand)).map_err(|e| e.to_string())?;
    let t = mw
        .add_track(TrackConfig::new(
            SampleEntry::avc(AvcConfig::new(vec![sps], vec![pps], 4), w as u16, h as u16),
            30,
        ))
        .map_err(|e| e.to_string())?;
    for p in &packets {
        let ws = WriteSample {
            data: &p.data,
            duration: 1,
            composition_offset: (p.pts - p.dts) as i32,
            is_sync: p.keyframe,
        };
        mw.write_sample(t, ws).map_err(|e| e.to_string())?;
    }
    if audio {
        let cfg = PcmConfig {
            bits: 16,
            float: false,
            big_endian: false,
            signed: true,
            channels: 2,
            sample_rate: 48_000.0,
        };
        let at = mw.add_track(TrackConfig::new(SampleEntry::pcm(cfg), 48_000)).map_err(|e| e.to_string())?;
        let pcm = djcraft_video::synth::tone_pcm(n as f64 / 30.0);
        for chunk in pcm.chunks(4800 * 4) {
            mw.write_sample(
                at,
                WriteSample { data: chunk, duration: 0, composition_offset: 0, is_sync: true },
            )
            .map_err(|e| e.to_string())?;
        }
    }
    Ok(mw.finish().map_err(|e| e.to_string())?.into_inner())
}

fn bench(w: u32, h: u32, n: usize) -> Result<(), String> {
    let bytes = movie(w, h, n, false)?;
    let media = Media::from_bytes(bytes).map_err(|e| e.to_string())?;
    let mut dec = FrameDecoder::new(media, 1920, 1080, 8);
    let t0 = Instant::now();
    for i in 0..n {
        dec.frame(i).map_err(|e| format!("frame {i}: {e}"))?;
    }
    let el = t0.elapsed().as_secs_f64();
    println!(
        "{w}x{h}: {n} frames decoded + converted in {el:.2} s = {:.1} fps ({:?})",
        n as f64 / el,
        dec.stats()
    );
    Ok(())
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if let [flag, out, w, h, n] = a.as_slice() {
        if flag == "--write" {
            let r =
                movie(w.parse().unwrap_or(1920), h.parse().unwrap_or(1080), n.parse().unwrap_or(300), true)
                    .and_then(|b| std::fs::write(out, b).map_err(|e| e.to_string()));
            if let Err(e) = r {
                eprintln!("decode_bench: {e}");
                std::process::exit(2);
            }
            return;
        }
    }
    let sizes: Vec<(u32, u32, usize)> = match a.as_slice() {
        [w, h, n] => vec![(w.parse().unwrap_or(1280), h.parse().unwrap_or(720), n.parse().unwrap_or(120))],
        _ => vec![(1280, 720, 120), (1920, 1080, 120)],
    };
    for (w, h, n) in sizes {
        if let Err(e) = bench(w, h, n) {
            eprintln!("decode_bench: {e}");
            std::process::exit(2);
        }
    }
}
