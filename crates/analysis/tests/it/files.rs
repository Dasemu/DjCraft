//! Synthetic audio files in every format the decoder reads, written with craft-audio's encoders
//! and craft-media's muxers.

use craft_audio::craft_media::isobmff::{
    Brand, CodecConfig, FourCc, Mp4Writer, OpusConfig, SampleEntry, TrackConfig, WriteSample, WriterOptions,
};
use craft_audio::craft_media::matroska::{MkvWriter, MuxOptions, TrackKind, TrackSpec};
use craft_audio::craft_media::ogg::{opus_tags, PageWriter};
use craft_audio::{
    encode, AudioBuffer, BitDepth, CodecId, EncodeFormat, EncodeOptions, EncodedPacket, PacketEncoder,
};
use std::io::Cursor;

/// A stereo test signal: a 440 Hz tone at 0.5 on the left, 220 Hz at 0.1 on the right, with a
/// 2 kHz click every beat of `bpm` on both.
pub fn signal(rate: u32, secs: f64, bpm: f64) -> AudioBuffer {
    let n = (f64::from(rate) * secs) as usize;
    let beat = f64::from(rate) * 60.0 / bpm;
    let tau = std::f64::consts::TAU;
    let (mut l, mut r) = (Vec::with_capacity(n), Vec::with_capacity(n));
    for i in 0..n {
        let t = i as f64 / f64::from(rate);
        let since = i as f64 % beat;
        let click = if since < 400.0 { 0.4 * (1.0 - since / 400.0) * (tau * 2000.0 * t).sin() } else { 0.0 };
        l.push((0.5 * (tau * 440.0 * t).sin() + click) as f32);
        r.push((0.1 * (tau * 220.0 * t).sin() + click) as f32);
    }
    AudioBuffer { sample_rate: rate, channels: vec![l, r] }
}

/// A file written by craft-audio's `encode` (WAV, FLAC, MP3, AC-3).
pub fn encoded(buf: &AudioBuffer, format: EncodeFormat) -> Vec<u8> {
    let opts = match format {
        EncodeFormat::Wav | EncodeFormat::Flac => EncodeOptions::new(format).with_bit_depth(BitDepth::Int16),
        _ => EncodeOptions::new(format).with_bitrate(192_000),
    };
    encode(buf, &opts).unwrap()
}

/// Opus packets for a 48 kHz buffer, with the stream's `OpusHead` and pre-skip.
pub struct Opus {
    pub packets: Vec<EncodedPacket>,
    pub head: Vec<u8>,
    pub pre_skip: u32,
    pub frames: u64,
}

pub fn opus(buf: &AudioBuffer) -> Opus {
    assert_eq!(buf.sample_rate, 48_000, "Opus is encoded at 48 kHz");
    let frames = buf.frames();
    let mut enc =
        PacketEncoder::new(CodecId::Opus, &EncodeOptions::default().with_bitrate(128_000), 48_000, 2)
            .unwrap();
    let mut packets = enc.encode(&buf.channels, frames).unwrap();
    packets.extend(enc.finish().unwrap());
    Opus {
        head: enc.codec_params().extradata.clone(),
        pre_skip: enc.priming(),
        packets,
        frames: frames as u64,
    }
}

/// Ogg Opus (`.opus`, RFC 7845), trimmed to the input's length.
pub fn ogg_opus(o: &Opus) -> Vec<u8> {
    let mut w = PageWriter::new(0x00D1_C0DE);
    let mut out = w.header(&o.head);
    out.extend(w.header(&opus_tags("djcraft-tests", &[("TITLE", "Opus test")])));
    for p in &o.packets {
        out.extend(w.packet(&p.data, (p.pts + u64::from(p.duration)) as i64));
    }
    out.extend(w.finish(Some((u64::from(o.pre_skip) + o.frames) as i64)));
    out
}

fn ns(samples: u64) -> u64 {
    samples * 1_000_000_000 / 48_000
}

/// A WebM "music video": a VP9 picture track (placeholder frames, never decoded here) and the
/// Opus sound, interleaved in time order as a muxer writes them.
pub fn webm_opus(o: &Opus) -> Vec<u8> {
    let mut video = TrackSpec::new(TrackKind::Video, "V_VP9");
    video.video_size = Some((64, 32));
    video.default_duration_ns = Some(40_000_000);
    let mut audio = TrackSpec::new(TrackKind::Audio, "A_OPUS");
    audio.codec_private = o.head.clone();
    audio.audio = Some((48_000.0, 2, None));
    audio.codec_delay_ns = ns(u64::from(o.pre_skip));
    audio.seek_pre_roll_ns = 80_000_000;
    let opts = MuxOptions { doc_type: "webm".into(), ..MuxOptions::default() };
    let mut w = MkvWriter::new(Cursor::new(Vec::new()), vec![video, audio], opts).unwrap();
    let end = ns(u64::from(o.pre_skip) + o.frames);
    let mut next_video = 0u64;
    for p in &o.packets {
        let at = ns(p.pts);
        while next_video <= at && next_video < end {
            w.write_frame(
                0,
                next_video as i64,
                next_video.is_multiple_of(1_000_000_000),
                &[0x82, 0x49, 0x83, 0x42, 0x00],
                None,
            )
            .unwrap();
            next_video += 40_000_000;
        }
        w.write_frame(1, at as i64, true, &p.data, Some(ns(u64::from(p.duration)))).unwrap();
    }
    w.finish().unwrap().into_inner()
}

/// Opus in MP4 (`dOps`), with an edit list that skips the pre-skip and ends at the input's end.
pub fn mp4_opus(o: &Opus) -> Vec<u8> {
    let cfg = OpusConfig {
        output_channels: 2,
        pre_skip: o.pre_skip as u16,
        input_sample_rate: 48_000,
        output_gain: 0,
        channel_mapping_family: 0,
        channel_mapping: Vec::new(),
    };
    let entry = SampleEntry::audio(FourCc(*b"Opus"), CodecConfig::Opus(cfg), 2, 48_000.0, 16);
    let mut track = TrackConfig::new(entry, 48_000);
    track.media_start = Some(i64::from(o.pre_skip));
    let mut w = Mp4Writer::new(Cursor::new(Vec::new()), WriterOptions::new(Brand::Mp4)).unwrap();
    let t = w.add_track(track).unwrap();
    for p in &o.packets {
        w.write_sample(
            t,
            WriteSample { data: &p.data, duration: p.duration, composition_offset: 0, is_sync: true },
        )
        .unwrap();
    }
    w.finish().unwrap().into_inner()
}
