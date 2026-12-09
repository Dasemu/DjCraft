//! Open a movie file (MP4 / QuickTime MOV or Matroska / WebM), find its picture track, and build
//! the sample index the decoder walks: samples in decode order with their presentation index,
//! keyframe flags and presentation times.

use crate::{Result, VideoError};
use craft_media::{isobmff, matroska, ByteSource, CodecId, CodecParams};
use std::path::Path;
use std::sync::Arc;

/// A random-access byte source shared with the decoder thread.
pub type SharedSource = Arc<dyn ByteSource + Send + Sync>;

/// Largest picture accepted from a container (bounds every allocation derived from the file):
/// 4096 × 2304, a little above UHD.
pub const MAX_PIXELS: u64 = 4096 * 2304;
/// Largest single coded sample read from a file.
pub const MAX_SAMPLE_BYTES: u32 = 64 << 20;
/// Most samples a track may index (about 4.6 hours at 60 frames per second).
pub const MAX_SAMPLES: usize = 1_000_000;

/// Which container a file is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContainerKind {
    /// ISO base media file (MP4, M4V).
    Mp4,
    /// QuickTime movie.
    Mov,
    /// Matroska.
    Matroska,
    /// WebM (the Matroska subset).
    WebM,
}

impl ContainerKind {
    /// Display name.
    pub fn name(self) -> &'static str {
        match self {
            ContainerKind::Mp4 => "MP4",
            ContainerKind::Mov => "QuickTime",
            ContainerKind::Matroska => "Matroska",
            ContainerKind::WebM => "WebM",
        }
    }
}

/// The picture codecs this build decodes.
pub const DECODABLE: &[CodecId] = &[CodecId::H264, CodecId::Vp8, CodecId::Vp9, CodecId::Av1, CodecId::Mjpeg];

/// Human-readable codec name.
pub fn codec_name(id: CodecId) -> &'static str {
    match id {
        CodecId::H264 => "H.264",
        CodecId::Hevc => "H.265 / HEVC",
        CodecId::Vp8 => "VP8",
        CodecId::Vp9 => "VP9",
        CodecId::Av1 => "AV1",
        CodecId::Mjpeg => "Motion JPEG",
        CodecId::ProRes => "ProRes",
        CodecId::Mpeg2Video => "MPEG-2 video",
        CodecId::Mpeg4Video => "MPEG-4 Part 2",
        CodecId::Theora => "Theora",
        CodecId::Ffv1 => "FFV1",
        CodecId::Dnxhd => "DNxHD",
        _ => "an unknown codec",
    }
}

/// What a movie's picture is, and whether DjCraft can decode it.
#[derive(Debug, Clone, PartialEq)]
pub struct MediaInfo {
    /// Container.
    pub container: ContainerKind,
    /// Picture size from the container, in pixels (0 when the container does not say).
    pub width: u32,
    /// Picture height in pixels.
    pub height: u32,
    /// Picture track length in seconds.
    pub duration: f64,
    /// Nominal frame rate.
    pub frame_rate: f64,
    /// Number of pictures.
    pub frame_count: usize,
    /// Codec of the picture track.
    pub codec: CodecId,
    /// `None` when the pictures can be decoded; otherwise why not, in words for the user.
    pub unsupported: Option<String>,
    /// The file also has an audio track.
    pub has_audio: bool,
}

impl MediaInfo {
    /// Whether frames can be decoded.
    pub fn decodable(&self) -> bool {
        self.unsupported.is_none()
    }

    /// One line for the UI, e.g. "H.264 1280×720 25 fps (MP4)".
    pub fn summary(&self) -> String {
        format!(
            "{} {}×{} {:.3} fps ({})",
            codec_name(self.codec),
            self.width,
            self.height,
            self.frame_rate,
            self.container.name()
        )
        .replace(".000 fps", " fps")
    }
}

/// One coded picture in decode order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SampleRef {
    /// Index of the sample in the container's own table.
    pub table: usize,
    pub keyframe: bool,
}

enum Demux {
    Mp4(Box<isobmff::Mp4File>),
    Mkv(Box<matroska::MkvFile>),
}

/// What a container gives [`Media::build`].
struct Parts {
    demux: Demux,
    track: usize,
    container: ContainerKind,
    params: CodecParams,
    size: (u32, u32),
    has_audio: bool,
}

/// An opened movie: its source, container index and picture-track sample order.
pub struct Media {
    src: SharedSource,
    demux: Demux,
    track: usize,
    info: MediaInfo,
    params: CodecParams,
    /// Samples in decode order.
    pub(crate) samples: Vec<SampleRef>,
    /// Presentation index → decode-order sample.
    pub(crate) order: Vec<u32>,
    /// Decode-order sample → presentation index.
    pub(crate) rank: Vec<u32>,
    /// Presentation index → time in seconds, ascending.
    pub(crate) times: Vec<f64>,
    /// Decode-order indices of the keyframes, ascending.
    pub(crate) keyframes: Vec<u32>,
}

impl std::fmt::Debug for Media {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Media").field("info", &self.info).finish_non_exhaustive()
    }
}

fn sniff(src: &dyn ByteSource) -> Option<ContainerKind> {
    let n = src.len().min(16) as usize;
    let mut head = [0u8; 16];
    src.read_at(0, &mut head[..n]).ok()?;
    if head.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        return Some(ContainerKind::Matroska);
    }
    let fourcc = head.get(4..8)?;
    match fourcc {
        b"ftyp" if head.get(8..12) == Some(b"qt  ") => Some(ContainerKind::Mov),
        b"ftyp" | b"styp" => Some(ContainerKind::Mp4),
        b"moov" | b"mdat" | b"wide" | b"free" | b"skip" | b"pnot" => Some(ContainerKind::Mov),
        _ => None,
    }
}

/// Whether a file extension names a container that can hold pictures (the library probes these).
pub fn is_video_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| matches!(e.to_ascii_lowercase().as_str(), "mp4" | "m4v" | "mov" | "mkv" | "webm"))
        .unwrap_or(false)
}

/// Whether the file at `path` has a picture track, and its description, reading only the
/// container index. `Ok(None)` for a movie container without pictures (an audio-only MP4).
pub fn probe(path: &Path) -> Result<Option<MediaInfo>> {
    match Media::open(path) {
        Ok(m) => Ok(Some(m.info)),
        Err(VideoError::NoVideoTrack) => Ok(None),
        Err(e) => Err(e),
    }
}

impl Media {
    /// Open a file, reading only the container index.
    pub fn open(path: &Path) -> Result<Media> {
        let reader = craft_media::FileReader::open(path).map_err(|e| VideoError::Io(e.to_string()))?;
        Media::from_source(Arc::new(reader))
    }

    /// Open a movie held in memory.
    pub fn from_bytes(bytes: Vec<u8>) -> Result<Media> {
        Media::from_source(Arc::new(bytes))
    }

    /// Open from any random-access source.
    pub fn from_source(src: SharedSource) -> Result<Media> {
        let kind = sniff(&*src)
            .ok_or_else(|| VideoError::Container("not an MP4, QuickTime, Matroska or WebM file".into()))?;
        match kind {
            ContainerKind::Matroska | ContainerKind::WebM => Self::open_mkv(src),
            ContainerKind::Mp4 | ContainerKind::Mov => Self::open_mp4(src),
        }
    }

    fn open_mp4(src: SharedSource) -> Result<Media> {
        let mp4 = isobmff::open(&*src).map_err(|e| VideoError::Container(e.to_string()))?;
        let usable = |t: &isobmff::Track| t.kind == isobmff::TrackKind::Video && !t.samples.is_empty();
        let track = mp4
            .tracks
            .iter()
            .position(|t| usable(t) && t.enabled)
            .or_else(|| mp4.tracks.iter().position(usable))
            .ok_or(VideoError::NoVideoTrack)?;
        let has_audio =
            mp4.tracks.iter().any(|t| t.kind == isobmff::TrackKind::Audio && !t.samples.is_empty());
        let t = mp4.tracks.get(track).ok_or(VideoError::NoVideoTrack)?;
        if t.samples.len() > MAX_SAMPLES {
            return Err(VideoError::Unsupported(format!("more than {MAX_SAMPLES} pictures")));
        }
        let ts = f64::from(t.timescale.max(1));
        let entries: Vec<(f64, f64, bool)> = (0..t.samples.len())
            .map(|i| {
                let s = t.samples.get(i);
                let pts = t.presentation_pts(i).unwrap_or(0) as f64 / ts;
                let dur = s.map_or(0.0, |s| f64::from(s.duration) / ts);
                (pts, dur, s.is_some_and(|s| s.is_sync))
            })
            .collect();
        let params =
            if t.has_mixed_descriptions() { CodecParams::new(CodecId::Unknown) } else { t.codec_params() };
        let (mut w, mut h) = (params.width.unwrap_or(0), params.height.unwrap_or(0));
        if w == 0 || h == 0 {
            (w, h) = (t.width >> 16, t.height >> 16);
        }
        let container = if mp4.is_quicktime { ContainerKind::Mov } else { ContainerKind::Mp4 };
        let mixed = t.has_mixed_descriptions();
        let parts =
            Parts { demux: Demux::Mp4(Box::new(mp4)), track, container, params, size: (w, h), has_audio };
        let mut media = Self::build(src, parts, &entries)?;
        if mixed {
            media.info.unsupported =
                Some("the picture track changes format midway, which is not supported".into());
        }
        Ok(media)
    }

    fn open_mkv(src: SharedSource) -> Result<Media> {
        let mkv = matroska::open(&*src).map_err(|e| VideoError::Container(e.to_string()))?;
        let usable = |t: &matroska::Track| t.kind == matroska::TrackKind::Video && !t.samples.is_empty();
        let track = mkv
            .tracks
            .iter()
            .position(|t| usable(t) && t.enabled && t.default)
            .or_else(|| mkv.tracks.iter().position(usable))
            .ok_or(VideoError::NoVideoTrack)?;
        let has_audio =
            mkv.tracks.iter().any(|t| t.kind == matroska::TrackKind::Audio && !t.samples.is_empty());
        let t = mkv.tracks.get(track).ok_or(VideoError::NoVideoTrack)?;
        if t.samples.len() > MAX_SAMPLES {
            return Err(VideoError::Unsupported(format!("more than {MAX_SAMPLES} pictures")));
        }
        let to_secs = |ticks: i64| t.ticks_to_ns(ticks) as f64 / 1e9;
        let default_dur = t.default_duration_ns.map_or(0.0, |ns| ns as f64 / 1e9);
        let entries: Vec<(f64, f64, bool)> = t
            .samples
            .iter()
            .map(|s| {
                let dur = if s.duration > 0 {
                    to_secs(i64::try_from(s.duration).unwrap_or(i64::MAX))
                } else {
                    default_dur
                };
                (to_secs(s.pts), dur, s.keyframe)
            })
            .collect();
        let params = t.codec_params();
        let (w, h) = t.video.as_ref().map_or((0, 0), |v| (v.pixel_width, v.pixel_height));
        let container = if mkv.doc_type == "webm" { ContainerKind::WebM } else { ContainerKind::Matroska };
        let readable = t.frames_readable();
        let parts =
            Parts { demux: Demux::Mkv(Box::new(mkv)), track, container, params, size: (w, h), has_audio };
        let mut media = Self::build(src, parts, &entries)?;
        if !readable {
            media.info.unsupported =
                Some("the picture track is compressed or encrypted inside the container".into());
        }
        Ok(media)
    }

    fn build(src: SharedSource, parts: Parts, entries: &[(f64, f64, bool)]) -> Result<Media> {
        let Parts { demux, track, container, params, size: (width, height), has_audio } = parts;
        if u64::from(width) * u64::from(height) > MAX_PIXELS {
            return Err(VideoError::Unsupported(format!(
                "{width}×{height} pictures are larger than DjCraft decodes (4096×2304)"
            )));
        }
        let n = entries.len();
        let mut order: Vec<u32> = (0..n as u32).collect();
        order.sort_by(|&a, &b| {
            let ta = entries.get(a as usize).map_or(0.0, |e| e.0);
            let tb = entries.get(b as usize).map_or(0.0, |e| e.0);
            ta.total_cmp(&tb).then(a.cmp(&b))
        });
        let mut rank = vec![0u32; n];
        for (p, &i) in order.iter().enumerate() {
            if let Some(r) = rank.get_mut(i as usize) {
                *r = p as u32;
            }
        }
        let first = order.first().and_then(|&i| entries.get(i as usize)).map_or(0.0, |e| e.0);
        let times: Vec<f64> = order
            .iter()
            .map(|&i| entries.get(i as usize).map_or(0.0, |e| e.0))
            .map(|t| if t.is_finite() { t } else { 0.0 })
            .collect();
        let end = entries.iter().map(|e| e.0 + e.1).filter(|t| t.is_finite()).fold(0.0f64, f64::max);
        let duration = (end - first.min(0.0)).max(0.0);
        // Nominal rate: the median spacing of presentation times.
        let mut gaps: Vec<f64> = times.windows(2).map(|w| w[1] - w[0]).filter(|g| *g > 1e-6).collect();
        gaps.sort_by(f64::total_cmp);
        let frame_rate = match gaps.get(gaps.len() / 2) {
            Some(g) => 1.0 / g,
            None if duration > 0.0 => n as f64 / duration,
            None => 0.0,
        };
        let samples: Vec<SampleRef> =
            entries.iter().enumerate().map(|(i, e)| SampleRef { table: i, keyframe: e.2 }).collect();
        let mut keyframes: Vec<u32> =
            samples.iter().enumerate().filter(|(_, s)| s.keyframe).map(|(i, _)| i as u32).collect();
        if keyframes.first() != Some(&0) && !samples.is_empty() {
            // Decoding has to start somewhere: treat the first sample as a random access point.
            keyframes.insert(0, 0);
        }
        let unsupported = if DECODABLE.contains(&params.codec) {
            None
        } else {
            Some(format!(
                "video codec not supported: {} (DjCraft decodes H.264, VP8, VP9, AV1 and Motion JPEG)",
                codec_name(params.codec)
            ))
        };
        let info = MediaInfo {
            container,
            width,
            height,
            duration,
            frame_rate,
            frame_count: n,
            codec: params.codec,
            unsupported,
            has_audio,
        };
        Ok(Media { src, demux, track, info, params, samples, order, rank, times, keyframes })
    }

    /// The movie's description.
    pub fn info(&self) -> &MediaInfo {
        &self.info
    }

    pub(crate) fn params(&self) -> &CodecParams {
        &self.params
    }

    /// Number of pictures.
    pub fn len(&self) -> usize {
        self.samples.len()
    }

    /// Whether the track has no pictures.
    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    /// The presentation index of the picture shown at `secs`: the last one starting at or before
    /// it, the first one before the start and the last one after the end (a deck before or after
    /// the picture track holds the nearest picture).
    pub fn index_at(&self, secs: f64) -> usize {
        if !secs.is_finite() {
            return 0;
        }
        // Allow for rounding of times computed from sample positions.
        let k = self.times.partition_point(|&t| t <= secs + 1e-6);
        k.saturating_sub(1).min(self.times.len().saturating_sub(1))
    }

    /// Presentation time of picture `index` in seconds.
    pub fn time_of(&self, index: usize) -> Option<f64> {
        self.times.get(index).copied()
    }

    /// The decode-order sample of presentation index `index`.
    pub(crate) fn decode_index(&self, index: usize) -> Option<usize> {
        self.order.get(index).map(|&i| i as usize)
    }

    /// The presentation index of decode-order sample `sample`.
    pub(crate) fn presentation_index(&self, sample: usize) -> Option<usize> {
        self.rank.get(sample).map(|&i| i as usize)
    }

    /// The keyframe at or before decode-order sample `sample`.
    pub(crate) fn keyframe_before(&self, sample: usize) -> usize {
        let k = self.keyframes.partition_point(|&i| i as usize <= sample);
        k.checked_sub(1).and_then(|k| self.keyframes.get(k)).map_or(0, |&i| i as usize)
    }

    /// The coded bytes of decode-order sample `sample`.
    pub(crate) fn read(&self, sample: usize) -> Result<Vec<u8>> {
        let s = self.samples.get(sample).ok_or(VideoError::OutOfRange)?;
        match &self.demux {
            Demux::Mp4(f) => {
                let size =
                    f.tracks.get(self.track).and_then(|t| t.samples.get(s.table)).map_or(0, |x| x.size);
                if size > MAX_SAMPLE_BYTES {
                    return Err(VideoError::Decode("a coded picture is larger than 64 MiB".into()));
                }
                f.read_sample(&*self.src, self.track, s.table)
                    .map_err(|e| VideoError::Container(e.to_string()))
            }
            Demux::Mkv(f) => {
                let size = f.tracks.get(self.track).and_then(|t| t.sample_size(s.table)).unwrap_or(0);
                if size > u64::from(MAX_SAMPLE_BYTES) {
                    return Err(VideoError::Decode("a coded picture is larger than 64 MiB".into()));
                }
                f.read_sample(&*self.src, self.track, s.table)
                    .map_err(|e| VideoError::Container(e.to_string()))
            }
        }
    }
}
