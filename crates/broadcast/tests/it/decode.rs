//! Decoding what the fake server recorded, with craft-audio's decoders, to check the stream.

use craft_audio::craft_media::ogg::{self, Codec as OggCodec};

/// One logical stream of a recorded Ogg stream: its title and its left channel.
pub struct Chain {
    pub title: Option<String>,
    pub serial: u32,
    pub left: Vec<f32>,
    pub sample_rate: u32,
}

/// The value of `NAME=` in a comment header's comments (`OpusTags` or Vorbis comment).
fn comment(packet: &[u8], skip: usize, name: &str) -> Option<String> {
    let mut at = skip;
    let u32_at =
        |p: &[u8], i: usize| p.get(i..i + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
    let vendor = u32_at(packet, at)?;
    at += 4 + vendor;
    let count = u32_at(packet, at)?;
    at += 4;
    for _ in 0..count {
        let len = u32_at(packet, at)?;
        let text = std::str::from_utf8(packet.get(at + 4..at + 4 + len)?).ok()?;
        at += 4 + len;
        if let Some((k, v)) = text.split_once('=') {
            if k.eq_ignore_ascii_case(name) {
                return Some(v.to_string());
            }
        }
    }
    None
}

/// Every logical stream of an Ogg Vorbis or Ogg Opus recording, decoded.
pub fn ogg_chains(data: &[u8]) -> Vec<Chain> {
    let file = ogg::open(data).expect("a valid Ogg stream");
    assert!(file.warnings.is_empty(), "Ogg damage: {:?}", file.warnings);
    let mut out = Vec::new();
    for (index, s) in file.streams.iter().enumerate() {
        let packets: Vec<Vec<u8>> =
            (0..s.packets.len()).map(|i| file.read_packet(data, index, i).expect("packet")).collect();
        match s.codec {
            OggCodec::Vorbis => {
                let [id, com, setup, ..] = s.headers.as_slice() else { panic!("Vorbis headers") };
                let mut dec =
                    craft_audio::vorbis::decoder::Decoder::new(id, com, setup).expect("Vorbis decoder");
                let mut left = Vec::new();
                for p in &packets {
                    let pcm = dec.decode_packet(p).expect("Vorbis packet");
                    left.extend_from_slice(&pcm[0]);
                }
                if let Some(total) = s.last_granule.and_then(|g| usize::try_from(g).ok()) {
                    left.truncate(total);
                }
                out.push(Chain {
                    title: comment(com, 7, "TITLE"),
                    serial: s.serial,
                    left,
                    sample_rate: dec.identification().sample_rate,
                });
            }
            OggCodec::Opus => {
                let head = &s.headers[0];
                let pre_skip = u16::from_le_bytes([head[10], head[11]]) as usize;
                let mut dec = craft_audio::opus::StreamDecoder::new(48_000, 2).expect("Opus decoder");
                let mut inter = Vec::new();
                for p in &packets {
                    dec.decode_interleaved(Some(p), &mut inter).expect("Opus packet");
                }
                let mut left: Vec<f32> = inter.chunks(2).map(|f| f[0]).collect();
                if let Some(total) = s.last_granule.and_then(|g| usize::try_from(g).ok()) {
                    left.truncate(total);
                }
                left.drain(..pre_skip.min(left.len()));
                out.push(Chain {
                    title: comment(&s.headers[1], 8, "TITLE"),
                    serial: s.serial,
                    left,
                    sample_rate: 48_000,
                });
            }
            other => panic!("unexpected codec {other:?}"),
        }
    }
    out
}

/// The left channel of an MP3 recording, and its sample rate.
pub fn mp3(data: &[u8]) -> (Vec<f32>, u32) {
    let mut dec = craft_audio::mp3::Decoder::new();
    let mut left = Vec::new();
    let mut rate = 0;
    let mut at = 0;
    while at + 4 < data.len() {
        let Ok(frame) = dec.decode(&data[at..]) else { break };
        assert!(frame.header.frame_bytes > 0);
        at += frame.header.frame_bytes;
        rate = frame.header.sample_rate;
        left.extend_from_slice(&frame.channels[0]);
    }
    // Only a cut-off last frame may be left over.
    assert!(data.len() - at < 2000, "{} bytes not decodable", data.len() - at);
    (left, rate)
}

/// Power of `x` at `freq` Hz (Goertzel), normalised by length.
pub fn power_at(x: &[f32], rate: u32, freq: f32) -> f32 {
    let w = std::f32::consts::TAU * freq / rate as f32;
    let k = 2.0 * w.cos();
    let (mut s1, mut s2) = (0.0f32, 0.0f32);
    for &v in x {
        let s0 = v + k * s1 - s2;
        s2 = s1;
        s1 = s0;
    }
    (s1 * s1 + s2 * s2 - k * s1 * s2) / (x.len() as f32 * x.len() as f32)
}

/// Root mean square.
pub fn rms(x: &[f32]) -> f32 {
    (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt()
}
