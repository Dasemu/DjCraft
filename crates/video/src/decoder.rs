//! [`FrameDecoder`]: the picture at a presentation index, decoded forward from the keyframe before
//! it, with a bounded cache of converted frames. Sequential requests keep decoding forward on the
//! same codec state; a jump past the next keyframe or backwards starts again from a keyframe.

use crate::convert::{to_rgba, Frame};
use crate::media::Media;
use crate::{Result, VideoError};
use craft_video::frame::VideoFrame;
use craft_video::TrackDecoder;
use std::collections::BTreeMap;
use std::ops::RangeInclusive;
use std::sync::Arc;

/// Most samples one request feeds without a picture coming out (reorder depth is at most 16; a
/// stream silent for this long will stay silent).
const MAX_SAMPLES_WITHOUT_PICTURE: usize = 256;
/// Most coded bytes one request reads (bounds a hostile sample table that repeats one payload).
const MAX_REQUEST_BYTES: usize = 1 << 30;

/// Decoding counters (for tests and the UI's statistics line).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DecodeStats {
    /// Coded samples fed to the codec.
    pub fed: u64,
    /// Pictures the codec returned.
    pub decoded: u64,
    /// Pictures converted to RGBA (kept in the cache).
    pub converted: u64,
    /// Times decoding restarted from a keyframe.
    pub restarts: u64,
}

struct Stream {
    dec: TrackDecoder,
    /// Decode-order sample the stream started from (a keyframe).
    start: usize,
    /// Next decode-order sample to feed.
    next: usize,
    /// End of stream reached and flushed.
    flushed: bool,
    /// Highest presentation index the codec returned.
    last_out: Option<usize>,
    /// Pictures the codec returned past the one requested, not converted yet (a codec that
    /// delays its output returns several at once).
    ready: BTreeMap<usize, VideoFrame>,
}

/// Unconverted pictures a stream holds at most.
const MAX_READY: usize = 24;

/// Decodes the pictures of one [`Media`] on demand.
pub struct FrameDecoder {
    media: Media,
    max_size: (u32, u32),
    stream: Option<Stream>,
    cache: BTreeMap<usize, Arc<Frame>>,
    cache_cap: usize,
    stats: DecodeStats,
}

impl std::fmt::Debug for FrameDecoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FrameDecoder")
            .field("media", &self.media)
            .field("stats", &self.stats)
            .finish_non_exhaustive()
    }
}

impl FrameDecoder {
    /// A decoder whose frames fit inside `max_w` × `max_h` (downscaled when larger), keeping at
    /// most `cache_frames` converted frames.
    pub fn new(media: Media, max_w: u32, max_h: u32, cache_frames: usize) -> FrameDecoder {
        FrameDecoder {
            media,
            max_size: (max_w.clamp(16, 4096), max_h.clamp(16, 4096)),
            stream: None,
            cache: BTreeMap::new(),
            cache_cap: cache_frames.clamp(2, 512),
            stats: DecodeStats::default(),
        }
    }

    /// The opened movie.
    pub fn media(&self) -> &Media {
        &self.media
    }

    /// Counters since the decoder was made.
    pub fn stats(&self) -> DecodeStats {
        self.stats
    }

    /// Whether picture `index` is cached (no decoding needed).
    pub fn is_cached(&self, index: usize) -> bool {
        self.cache.contains_key(&index)
    }

    /// Converted frames currently cached.
    pub fn cached_frames(&self) -> usize {
        self.cache.len()
    }

    /// The picture at presentation index `index`.
    pub fn frame(&mut self, index: usize) -> Result<Arc<Frame>> {
        self.frame_keeping(index, index..=index, &mut || false)
    }

    /// The picture at `index`, also keeping every picture of `keep` that the walk decodes (the
    /// frames ahead when playing forwards, behind when playing in reverse). `cancel` is polled
    /// between coded samples; when it returns true the walk stops with [`VideoError::Cancelled`]
    /// and the codec state is kept, so a later request can continue from where it stopped.
    pub fn frame_keeping(
        &mut self,
        index: usize,
        keep: RangeInclusive<usize>,
        cancel: &mut dyn FnMut() -> bool,
    ) -> Result<Arc<Frame>> {
        if let Some(why) = &self.media.info().unsupported {
            return Err(VideoError::Unsupported(why.clone()));
        }
        let sample = self.media.decode_index(index).ok_or(VideoError::OutOfRange)?;
        if let Some(f) = self.cache.get(&index) {
            return Ok(Arc::clone(f));
        }
        let key = self.media.keyframe_before(sample);
        let resumable = self.stream.as_ref().is_some_and(|st| {
            st.ready.contains_key(&index)
                || (!st.flushed
                    && st.start <= sample
                    && key <= st.next
                    && st.last_out.is_none_or(|lo| lo < index))
        });
        if !resumable {
            let dec =
                TrackDecoder::new(self.media.params()).map_err(|e| VideoError::Decode(e.to_string()))?;
            self.stream = Some(Stream {
                dec,
                start: key,
                next: key,
                flushed: false,
                last_out: None,
                ready: BTreeMap::new(),
            });
            self.stats.restarts += 1;
        }
        let total = self.media.len();
        let (mut fed_bytes, mut without_picture) = (0usize, 0usize);
        let mut last_err: Option<String> = None;
        // Bounded: each pass feeds one sample or flushes once.
        for _ in 0..=total.saturating_add(1) {
            if let Some(f) = self.cache.get(&index) {
                return Ok(Arc::clone(f));
            }
            if cancel() {
                return Err(VideoError::Cancelled);
            }
            let Some(st) = self.stream.as_mut() else { break };
            st.ready.retain(|&q, _| q >= index);
            if let Some(pic) = st.ready.remove(&index) {
                let Some(time) = self.media.time_of(index) else { break };
                let frame = to_rgba(&pic, self.max_size.0, self.max_size.1, index, time);
                self.stats.converted += 1;
                self.insert(Arc::new(frame), index);
                continue;
            }
            if st.last_out.is_some_and(|lo| lo > index) || st.flushed {
                // The codec went past the picture without returning it.
                break;
            }
            let (pictures, fed_rank) = if st.next < total {
                let s = st.next;
                st.next += 1;
                let rank = self.media.presentation_index(s).unwrap_or(0);
                let data = match self.media.read(s) {
                    Ok(d) => d,
                    Err(e) => {
                        last_err = Some(e.to_string());
                        without_picture += 1;
                        if without_picture > MAX_SAMPLES_WITHOUT_PICTURE {
                            break;
                        }
                        continue;
                    }
                };
                fed_bytes = fed_bytes.saturating_add(data.len());
                if fed_bytes > MAX_REQUEST_BYTES {
                    self.stream = None;
                    return Err(VideoError::Decode(format!(
                        "picture {index} needs more than 1 GiB of coded data"
                    )));
                }
                self.stats.fed += 1;
                let Some(st) = self.stream.as_mut() else { break };
                match st.dec.decode(&data, rank as i64) {
                    Ok(p) => (p, Some(rank)),
                    Err(e) => {
                        // A damaged sample: skip it (the codec conceals what it can).
                        last_err = Some(e.to_string());
                        (Vec::new(), Some(rank))
                    }
                }
            } else {
                st.flushed = true;
                match st.dec.flush() {
                    Ok(p) => (p, None),
                    Err(e) => {
                        last_err = Some(e.to_string());
                        (Vec::new(), None)
                    }
                }
            };
            without_picture = if pictures.is_empty() { without_picture + 1 } else { 0 };
            if without_picture > MAX_SAMPLES_WITHOUT_PICTURE {
                break;
            }
            for pic in pictures {
                let q = match pic.pts {
                    Some(p) => usize::try_from(p).unwrap_or(usize::MAX),
                    None => fed_rank.unwrap_or(usize::MAX),
                };
                self.stats.decoded += 1;
                if let Some(st) = self.stream.as_mut() {
                    st.last_out = Some(st.last_out.map_or(q, |lo| lo.max(q)));
                }
                if q == index || keep.contains(&q) {
                    let Some(time) = self.media.time_of(q) else { continue };
                    let frame = to_rgba(&pic, self.max_size.0, self.max_size.1, q, time);
                    self.stats.converted += 1;
                    self.insert(Arc::new(frame), index);
                } else if q > index {
                    if let Some(st) = self.stream.as_mut() {
                        st.ready.insert(q, pic);
                        while st.ready.len() > MAX_READY {
                            st.ready.pop_last();
                        }
                    }
                }
            }
        }
        if let Some(f) = self.cache.get(&index) {
            return Ok(Arc::clone(f));
        }
        Err(VideoError::Decode(last_err.unwrap_or_else(|| format!("picture {index} could not be decoded"))))
    }

    /// Cache a frame, evicting the frames farthest from `focus` past the cap.
    fn insert(&mut self, frame: Arc<Frame>, focus: usize) {
        self.cache.insert(frame.index, frame);
        while self.cache.len() > self.cache_cap {
            let far = self.cache.keys().copied().max_by_key(|&k| k.abs_diff(focus));
            match far {
                Some(k) => {
                    self.cache.remove(&k);
                }
                None => break,
            }
        }
    }
}
