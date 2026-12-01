//! Stereo stream encoders: PCM in, the bytes a listener receives out.
//!
//! * **Ogg Vorbis**: craft-audio's Vorbis I encoder; three header packets (identification,
//!   comment, setup; Vorbis I §4.2) on pages of their own, then audio pages (RFC 3533) whose
//!   granule position is the PCM sample count (Vorbis I §A.2).
//! * **Ogg Opus**: craft-audio's Opus encoder at 48 kHz; `OpusHead` and `OpusTags` on pages of
//!   their own (RFC 7845 §3, §5), granule positions in 48 kHz samples counting the pre-skip
//!   (RFC 7845 §4), and end trimming on the last page (§4.4).
//! * **MP3**: craft-audio's Layer III encoder; frames sent back to back, as an MP3 stream is.
//!
//! "Now playing" in an Ogg stream: the current logical stream is ended and a new one, with its
//! own serial number and a comment header holding the title, follows (RFC 3533 §4, chaining).
//! Each chain is decodable on its own, so a listener joining at a chain boundary hears it too.
//!
//! The engine's rate is converted to one the codec takes: Opus always runs at 48 kHz; Vorbis and
//! MP3 keep 32, 44.1 and 48 kHz and halve 88.2 / 96 kHz (and quarter 176.4 / 192 kHz).

use crate::config::Codec;
use crate::resample::Resampler;
use craft_audio::craft_media::ogg::{opus_tags, vorbis_comment, PageWriter};
use craft_audio::vorbis::encoder::{Encoder as VorbisEncoder, EncoderConfig};
use craft_audio::{CodecId, EncodeFormat, EncodeOptions, PacketEncoder};

/// The vendor string of the comment headers.
const VENDOR: &str = "DjCraft";

/// Ogg audio pages are closed at this many payload bytes, so a page leaves within a fraction
/// of a second at streaming bit rates.
const PAGE_BYTES: usize = 4096;
/// ... or at this many packets.
const PAGE_PACKETS: usize = 25;

/// The sample rate a codec runs at for input at `rate`.
pub fn codec_rate(codec: Codec, rate: u32) -> u32 {
    match codec {
        Codec::Opus => 48_000,
        Codec::Vorbis | Codec::Mp3 => match rate {
            32_000 | 44_100 | 48_000 => rate,
            88_200 | 176_400 => 44_100,
            96_000 | 192_000 => 48_000,
            _ => 48_000,
        },
    }
}

enum Inner {
    Vorbis { enc: Box<VorbisEncoder>, pages: PageWriter, first: bool },
    Opus { enc: Box<PacketEncoder>, pages: PageWriter },
    Mp3 { enc: Box<PacketEncoder> },
}

/// One stream's encoder. Not real-time safe (it allocates); it runs on the streaming thread.
pub struct StreamEncoder {
    codec: Codec,
    kbps: u32,
    rate: u32,
    resampler: Option<Resampler>,
    inner: Inner,
    /// Serial number of the current Ogg logical stream.
    serial: u32,
    title: String,
    /// Scratch for sanitised input.
    left: Vec<f32>,
    right: Vec<f32>,
}

fn err(e: impl std::fmt::Display) -> String {
    format!("encoder: {e}")
}

impl StreamEncoder {
    /// An encoder of `codec` at `kbps` for stereo input at `input_rate`, whose first comment
    /// header (Ogg) carries `title`.
    pub fn new(codec: Codec, kbps: u32, input_rate: u32, title: &str) -> Result<StreamEncoder, String> {
        if input_rate == 0 {
            return Err("encoder: the sample rate is 0".into());
        }
        let rate = codec_rate(codec, input_rate);
        let resampler = if rate == input_rate { None } else { Some(Resampler::new(input_rate, rate)?) };
        // A serial number that differs between runs, so a server never sees two chains with the
        // same one (RFC 3533 §6 asks for unique serials within a physical stream).
        let serial = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos() ^ (d.as_secs() as u32).rotate_left(16))
            .unwrap_or(0x444a_4372);
        let inner = Self::make(codec, kbps, rate, serial)?;
        Ok(StreamEncoder {
            codec,
            kbps,
            rate,
            resampler,
            inner,
            serial,
            title: title.to_string(),
            left: Vec::new(),
            right: Vec::new(),
        })
    }

    fn make(codec: Codec, kbps: u32, rate: u32, serial: u32) -> Result<Inner, String> {
        let pages = || PageWriter::new(serial).with_page_target(PAGE_BYTES, PAGE_PACKETS);
        Ok(match codec {
            Codec::Vorbis => {
                let quality = craft_audio::quality_for_bitrate(kbps, 2);
                let enc = VorbisEncoder::new(EncoderConfig::new(rate, 2, quality)).map_err(err)?;
                Inner::Vorbis { enc: Box::new(enc), pages: pages(), first: true }
            }
            Codec::Opus => {
                let opts = EncodeOptions::new(EncodeFormat::Ogg).with_bitrate(kbps.saturating_mul(1000));
                let enc = PacketEncoder::new(CodecId::Opus, &opts, rate, 2).map_err(err)?;
                Inner::Opus { enc: Box::new(enc), pages: pages() }
            }
            Codec::Mp3 => {
                let opts = EncodeOptions::new(EncodeFormat::Mp3).with_bitrate(kbps.saturating_mul(1000));
                let enc = PacketEncoder::new(CodecId::Mp3, &opts, rate, 2).map_err(err)?;
                Inner::Mp3 { enc: Box::new(enc) }
            }
        })
    }

    /// The format.
    pub fn codec(&self) -> Codec {
        self.codec
    }

    /// The rate the codec runs at.
    pub fn sample_rate(&self) -> u32 {
        self.rate
    }

    /// The comment-header tags for `title`.
    fn tags(title: &str) -> Vec<(&'static str, &str)> {
        let mut tags = vec![("ENCODER", VENDOR)];
        if !title.is_empty() {
            tags.push(("TITLE", title));
        }
        tags
    }

    /// The bytes that open the stream: the Ogg header pages (nothing for MP3). Call once,
    /// before the first [`encode`](Self::encode).
    pub fn begin(&mut self) -> Vec<u8> {
        let tags = Self::tags(&self.title);
        match &mut self.inner {
            Inner::Vorbis { enc, pages, .. } => {
                let mut out = pages.header(&enc.identification());
                out.extend(pages.header(&vorbis_comment(VENDOR, &tags)));
                out.extend(pages.header(&enc.setup()));
                out
            }
            Inner::Opus { enc, pages } => {
                let mut out = pages.header(&enc.extradata());
                out.extend(pages.header(&opus_tags(VENDOR, &tags)));
                out
            }
            Inner::Mp3 { .. } => Vec::new(),
        }
    }

    /// Encodes a block of stereo input at the input rate; returns the bytes completed.
    pub fn encode(&mut self, left: &[f32], right: &[f32]) -> Result<Vec<u8>, String> {
        let n = left.len().min(right.len());
        // The codecs refuse NaN and infinity; the master is limited to ±1 anyway.
        let clean = |s: f32| if s.is_finite() { s.clamp(-1.0, 1.0) } else { 0.0 };
        self.left.clear();
        self.right.clear();
        self.left.extend(left.iter().take(n).map(|&s| clean(s)));
        self.right.extend(right.iter().take(n).map(|&s| clean(s)));
        let (l, r) = match &mut self.resampler {
            Some(rs) => rs.process(&self.left, &self.right)?,
            None => (std::mem::take(&mut self.left), std::mem::take(&mut self.right)),
        };
        let out = self.encode_at_rate(&l, &r);
        if self.resampler.is_none() {
            // Keep the scratch buffers' capacity.
            self.left = l;
            self.right = r;
        }
        out
    }

    fn encode_at_rate(&mut self, l: &[f32], r: &[f32]) -> Result<Vec<u8>, String> {
        let mut out = Vec::new();
        if l.is_empty() {
            return Ok(out);
        }
        match &mut self.inner {
            Inner::Vorbis { enc, pages, first } => {
                for (packet, granule) in enc.encode(&[l, r]).map_err(err)? {
                    out.extend(pages.packet(&packet, granule));
                    // The first audio packet decodes to nothing: a page of its own, so the
                    // first audio page is not also the last (Vorbis I §A.2).
                    if std::mem::take(first) {
                        out.extend(pages.flush());
                    }
                }
            }
            Inner::Opus { enc, pages } => {
                for p in enc.encode(&[l, r], l.len()).map_err(err)? {
                    let end = p.pts.saturating_add(u64::from(p.duration));
                    out.extend(pages.packet(&p.data, i64::try_from(end).unwrap_or(i64::MAX)));
                }
            }
            Inner::Mp3 { enc } => {
                for p in enc.encode(&[l, r], l.len()).map_err(err)? {
                    out.extend_from_slice(&p.data);
                }
            }
        }
        Ok(out)
    }

    /// Ends the stream: the last packets, and for Ogg the end-of-stream page.
    pub fn end(&mut self) -> Vec<u8> {
        let mut out = Vec::new();
        match &mut self.inner {
            Inner::Vorbis { enc, pages, .. } => {
                for (packet, granule) in enc.finish().unwrap_or_default() {
                    out.extend(pages.packet(&packet, granule));
                }
                out.extend(pages.finish(None));
            }
            Inner::Opus { enc, pages } => {
                for p in enc.finish().unwrap_or_default() {
                    let end = p.pts.saturating_add(u64::from(p.duration));
                    out.extend(pages.packet(&p.data, i64::try_from(end).unwrap_or(i64::MAX)));
                }
                // End trimming: the last granule is the input's length plus the pre-skip.
                let last = enc.frames().saturating_add(u64::from(enc.priming()));
                out.extend(pages.finish(Some(i64::try_from(last).unwrap_or(i64::MAX))));
            }
            Inner::Mp3 { enc } => {
                for p in enc.finish().unwrap_or_default() {
                    out.extend_from_slice(&p.data);
                }
            }
        }
        out
    }

    /// Changes the title. For Ogg, ends the current logical stream and starts the next one
    /// with the new comment header, and returns those bytes; for MP3 nothing changes in the
    /// stream (the title goes through the server's metadata request) and nothing is returned.
    pub fn set_title(&mut self, title: &str) -> Result<Vec<u8>, String> {
        self.title = title.to_string();
        if !self.codec.metadata_in_stream() {
            return Ok(Vec::new());
        }
        let mut out = self.end();
        self.serial = self.serial.wrapping_add(1);
        self.inner = Self::make(self.codec, self.kbps, self.rate, self.serial)?;
        out.extend(self.begin());
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn high_engine_rates_map_to_rates_the_codecs_take() {
        for rate in [32_000, 44_100, 48_000, 88_200, 96_000, 176_400, 192_000, 22_050] {
            for codec in Codec::ALL {
                let r = codec_rate(codec, rate);
                assert!([32_000, 44_100, 48_000].contains(&r), "{codec:?} {rate} -> {r}");
            }
        }
        assert_eq!(codec_rate(Codec::Opus, 44_100), 48_000);
    }

    #[test]
    fn non_finite_input_does_not_break_the_stream() {
        for codec in Codec::ALL {
            let mut enc = StreamEncoder::new(codec, codec.default_bitrate(), 48_000, "t").unwrap();
            let mut bytes = enc.begin();
            let bad = vec![f32::NAN; 4096];
            let inf = vec![f32::INFINITY; 4096];
            bytes.extend(enc.encode(&bad, &inf).unwrap());
            bytes.extend(enc.end());
            assert!(!bytes.is_empty(), "{codec:?}");
        }
    }
}
