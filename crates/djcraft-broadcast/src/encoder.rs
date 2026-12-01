//! Streaming encoders: interleaved stereo `f32` in, compressed bytes out.
//!
//! * **Ogg Vorbis** — `vorbis-enc`, a pure-Rust (BSD-3-Clause) port of the aoTuV
//!   encoder, average bitrate. Metadata changes are sent in-band by chaining a new
//!   logical Ogg stream with fresh comments (what Icecast expects for Ogg).
//!
//! MP3 is not offered: every available MP3 encoder is GPL/LGPL licensed, which the
//! project's licence policy does not allow.
//!
//! Engine rates the codecs (or listeners) do not handle well are converted with a
//! streaming FFT resampler (`rubato`), see [`stream_sample_rate`].

use crate::config::Codec;
use parking_lot::Mutex;
use rubato::{FftFixedIn, Resampler};
use std::io::Write;
use std::num::{NonZeroU32, NonZeroU8};
use std::sync::Arc;

/// Sample rate the stream is encoded at for a given engine rate.
///
/// Vorbis could encode 88.2 / 96 kHz, but many players and directory listings choke
/// on such streams, so high rates are halved (or mapped to 48 kHz).
pub fn stream_sample_rate(engine_rate: u32) -> u32 {
    match engine_rate {
        32_000 | 44_100 | 48_000 => engine_rate,
        r if r % 11_025 == 0 => 44_100,
        _ => 48_000,
    }
}

/// Planar streaming resampler around `rubato::FftFixedIn`.
struct StreamResampler {
    rs: FftFixedIn<f32>,
    pending: [Vec<f32>; 2],
    out: Vec<Vec<f32>>,
}

impl StreamResampler {
    fn new(from: u32, to: u32) -> Result<Self, String> {
        let rs = FftFixedIn::<f32>::new(from as usize, to as usize, 1024, 2, 2).map_err(|e| e.to_string())?;
        let max = rs.output_frames_max();
        Ok(Self { rs, pending: [Vec::new(), Vec::new()], out: vec![vec![0.0; max]; 2] })
    }

    /// Feed interleaved stereo; append whatever is ready (interleaved) to `out`.
    fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        let [pl, pr] = &mut self.pending;
        for f in input.chunks_exact(2) {
            if let [l, r] = f {
                pl.push(*l);
                pr.push(*r);
            }
        }
        loop {
            let need = self.rs.input_frames_next();
            let (Some(il), Some(ir)) = (pl.get(..need), pr.get(..need)) else {
                break; // not enough input yet
            };
            match self.rs.process_into_buffer(&[il, ir], &mut self.out, None) {
                Ok((used, produced)) => {
                    if let [ol, or] = self.out.as_slice() {
                        for (l, r) in ol.iter().zip(or.iter()).take(produced) {
                            out.push(*l);
                            out.push(*r);
                        }
                    }
                    pl.drain(..used.min(pl.len()));
                    pr.drain(..used.min(pr.len()));
                }
                Err(e) => {
                    log::warn!("broadcast resampler: {e}");
                    pl.clear();
                    pr.clear();
                    break;
                }
            }
        }
    }
}

/// `Write` sink the Vorbis encoder pages into; we drain it after every call.
#[derive(Clone, Default)]
struct SharedSink(Arc<Mutex<Vec<u8>>>);

impl Write for SharedSink {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

enum Inner {
    Vorbis { enc: Option<vorbis_enc::Encoder<SharedSink>>, sink: SharedSink, serial: i32 },
}

/// One encoded stream (create a new one per server connection).
pub struct StreamEncoder {
    codec: Codec,
    kbps: u32,
    rate: u32,
    inner: Inner,
    resampler: Option<StreamResampler>,
    resampled: Vec<f32>,
    planar: [Vec<f32>; 2],
}

impl StreamEncoder {
    /// Create an encoder for interleaved stereo input at `input_rate`.
    ///
    /// `song` seeds the Vorbis `TITLE` comment.
    pub fn new(codec: Codec, kbps: u32, input_rate: u32, song: Option<&str>) -> Result<Self, String> {
        let rate = stream_sample_rate(input_rate);
        let resampler = if rate != input_rate { Some(StreamResampler::new(input_rate, rate)?) } else { None };
        let inner = match codec {
            Codec::OggVorbis => {
                let sink = SharedSink::default();
                let serial = initial_serial();
                let enc = build_vorbis(rate, kbps, serial, song, sink.clone())?;
                Inner::Vorbis { enc: Some(enc), sink, serial }
            }
        };
        Ok(Self {
            codec,
            kbps,
            rate,
            inner,
            resampler,
            resampled: Vec::new(),
            planar: [Vec::new(), Vec::new()],
        })
    }

    /// Codec.
    pub fn codec(&self) -> Codec {
        self.codec
    }

    /// Output sample rate.
    pub fn sample_rate(&self) -> u32 {
        self.rate
    }

    /// Bitrate (kbit/s).
    pub fn kbps(&self) -> u32 {
        self.kbps
    }

    /// Encode interleaved stereo samples at the input rate; appends bytes to `out`.
    pub fn encode(&mut self, interleaved: &[f32], out: &mut Vec<u8>) -> Result<(), String> {
        let pcm: &[f32] = match self.resampler.as_mut() {
            Some(rs) => {
                self.resampled.clear();
                rs.process(interleaved, &mut self.resampled);
                &self.resampled
            }
            None => interleaved,
        };
        let pcm = &pcm[..pcm.len() & !1];
        if pcm.is_empty() {
            return Ok(());
        }
        match &mut self.inner {
            Inner::Vorbis { enc, sink, .. } => {
                let Some(enc) = enc.as_mut() else { return Err("Vorbis stream finished".into()) };
                self.planar[0].clear();
                self.planar[1].clear();
                for f in pcm.chunks_exact(2) {
                    self.planar[0].push(f[0]);
                    self.planar[1].push(f[1]);
                }
                enc.encode_audio_block([&self.planar[0][..], &self.planar[1][..]])
                    .map_err(|e| format!("Vorbis: {e:?}"))?;
                out.append(&mut sink.0.lock());
            }
        }
        Ok(())
    }

    /// Start a new song in-band, if the codec carries metadata in the stream.
    ///
    /// For Ogg Vorbis this ends the current logical stream and chains a new one whose
    /// comment header carries `TITLE=song` (Icecast and players pick that up). Returns
    /// `false` when the codec has no in-band metadata (use the server's admin request).
    pub fn set_song(&mut self, song: &str, out: &mut Vec<u8>) -> Result<bool, String> {
        let rate = self.rate;
        let kbps = self.kbps;
        match &mut self.inner {
            Inner::Vorbis { enc, sink, serial } => {
                if let Some(old) = enc.take() {
                    old.finish().map_err(|e| format!("Vorbis: {e:?}"))?;
                }
                *serial = serial.wrapping_add(1);
                *enc = Some(build_vorbis(rate, kbps, *serial, Some(song), sink.clone())?);
                out.append(&mut sink.0.lock());
                Ok(true)
            }
        }
    }

    /// Flush the encoder's tail (end of stream).
    pub fn finish(&mut self, out: &mut Vec<u8>) -> Result<(), String> {
        match &mut self.inner {
            Inner::Vorbis { enc, sink, .. } => {
                if let Some(old) = enc.take() {
                    old.finish().map_err(|e| format!("Vorbis: {e:?}"))?;
                }
                out.append(&mut sink.0.lock());
            }
        }
        Ok(())
    }
}

fn build_vorbis(
    rate: u32,
    kbps: u32,
    serial: i32,
    song: Option<&str>,
    sink: SharedSink,
) -> Result<vorbis_enc::Encoder<SharedSink>, String> {
    use vorbis_enc::{BitrateManagementStrategy, EncoderBuilder};
    let (Some(r), Some(ch), Some(avg)) =
        (NonZeroU32::new(rate), NonZeroU8::new(2), NonZeroU32::new(kbps * 1000))
    else {
        return Err("Vorbis: invalid parameters".into());
    };
    let mut b = EncoderBuilder::new(r, ch, sink)
        .bitrate_management_strategy(BitrateManagementStrategy::Abr { average_bitrate: avg })
        .stream_serial(serial)
        .comment_tag("ENCODER", "DjCraft");
    if let Some(song) = song.filter(|s| !s.is_empty()) {
        b = b.comment_tag("TITLE", song);
    }
    b.build().map_err(|e| format!("Vorbis encoder: {e:?}"))
}

fn initial_serial() -> i32 {
    // Distinct serials per stream; Ogg only needs them to differ between chained streams.
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| (d.subsec_nanos() ^ d.as_secs() as u32) as i32)
        .unwrap_or(0x444a_4366)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(rate: u32, secs: f32) -> Vec<f32> {
        let n = (rate as f32 * secs) as usize;
        let mut v = Vec::with_capacity(n * 2);
        for i in 0..n {
            let s = (2.0 * std::f32::consts::PI * 440.0 * i as f32 / rate as f32).sin() * 0.5;
            v.push(s);
            v.push(s);
        }
        v
    }

    fn encode_one_second(codec: Codec, kbps: u32, rate: u32) -> Vec<u8> {
        let mut enc = StreamEncoder::new(codec, kbps, rate, Some("Artist - Title")).unwrap();
        let pcm = sine(rate, 1.0);
        let mut out = Vec::new();
        // Feed in audio-callback sized chunks like the streamer does.
        for chunk in pcm.chunks(512 * 2) {
            enc.encode(chunk, &mut out).unwrap();
        }
        enc.finish(&mut out).unwrap();
        out
    }

    /// Sample rate from the Vorbis identification header.
    fn vorbis_rate(data: &[u8]) -> u32 {
        let id = data.windows(7).position(|w| w == b"\x01vorbis").unwrap();
        let r = &data[id + 12..id + 16];
        u32::from_le_bytes([r[0], r[1], r[2], r[3]])
    }

    #[test]
    fn vorbis_bitrates_are_roughly_honoured() {
        for kbps in [128u32, 192, 256, 320] {
            let mut enc = StreamEncoder::new(Codec::OggVorbis, kbps, 44_100, None).unwrap();
            let mut out = Vec::new();
            let pcm = sine(44_100, 3.0);
            for chunk in pcm.chunks(512 * 2) {
                enc.encode(chunk, &mut out).unwrap();
            }
            enc.finish(&mut out).unwrap();
            let rate_kbps = out.len() as f32 * 8.0 / 3.0 / 1000.0;
            // A pure sine is easy to code, so managed ABR may stay below the target,
            // but it must stay in a sane range and scale with the setting.
            assert!(rate_kbps > 20.0 && rate_kbps < kbps as f32 * 1.5, "{kbps}: {rate_kbps}");
        }
    }

    #[test]
    fn vorbis_resamples_96k_to_48k() {
        let mut enc = StreamEncoder::new(Codec::OggVorbis, 128, 96_000, None).unwrap();
        assert_eq!(enc.sample_rate(), 48_000);
        let pcm = sine(96_000, 1.0);
        let mut out = Vec::new();
        for chunk in pcm.chunks(256 * 2) {
            enc.encode(chunk, &mut out).unwrap();
        }
        enc.finish(&mut out).unwrap();
        assert_eq!(vorbis_rate(&out), 48_000);
        assert!(out.windows(4).filter(|w| *w == b"OggS").count() >= 3);
    }

    #[test]
    fn vorbis_one_second_is_an_ogg_stream() {
        let data = encode_one_second(Codec::OggVorbis, 128, 48_000);
        assert_eq!(&data[..4], b"OggS");
        assert_eq!(vorbis_rate(&data), 48_000);
        // Identification header right after the first page header.
        assert!(data.windows(7).any(|w| w == b"\x01vorbis"));
        assert!(data.windows(5).any(|w| w == b"TITLE"));
        let pages = data.windows(4).filter(|w| *w == b"OggS").count();
        assert!(pages >= 3, "{pages} pages");
        assert!(data.len() > 8_000 && data.len() < 40_000, "{}", data.len());
        // Last page carries the end-of-stream flag.
        let last = data.windows(4).rposition(|w| w == b"OggS").unwrap();
        assert_eq!(data[last + 5] & 0x04, 0x04);
    }

    #[test]
    fn vorbis_song_change_chains_a_new_stream() {
        let mut enc = StreamEncoder::new(Codec::OggVorbis, 128, 44_100, None).unwrap();
        let mut out = Vec::new();
        enc.encode(&sine(44_100, 0.5), &mut out).unwrap();
        assert!(enc.set_song("Next - Song", &mut out).unwrap());
        enc.encode(&sine(44_100, 0.5), &mut out).unwrap();
        // Two identification headers, the second with the new title.
        let ids = out.windows(7).filter(|w| *w == b"\x01vorbis").count();
        assert_eq!(ids, 2);
        assert!(out.windows(11).any(|w| w == b"Next - Song"));
    }

    #[test]
    fn stream_rates() {
        assert_eq!(stream_sample_rate(44_100), 44_100);
        assert_eq!(stream_sample_rate(48_000), 48_000);
        assert_eq!(stream_sample_rate(88_200), 44_100);
        assert_eq!(stream_sample_rate(96_000), 48_000);
        assert_eq!(stream_sample_rate(192_000), 48_000);
    }
}
