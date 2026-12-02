#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unimplemented,
    clippy::todo,
    clippy::unreachable
)]
//! DjCraft video decks: open music videos, decode their pictures in pure Rust, and keep each
//! deck's picture locked to its audio playhead; plus the video mixer's routing and transitions.
//!
//! - [`Media`]: MP4 / QuickTime and Matroska / WebM demuxing (craft-media's clean-room
//!   demuxers), the picture track's sample index and [`MediaInfo`].
//! - [`FrameDecoder`]: the picture at a presentation index, decoded forward from the keyframe
//!   before it (craft-video's `TrackDecoder`), converted to RGBA, with a bounded cache.
//! - [`VideoPlayer`]: a decoder thread per deck that follows the requested media time without
//!   ever blocking the caller.
//! - [`mix`]: which deck feeds each side of the video crossfader and how the pictures combine.
//! - [`composite`]: the CPU compositor for pattern and additive transitions and keyed pictures.
//! - [`lyrics`]: timed lyrics (LRC) for the karaoke line.
//! - [`synth`]: synthetic movies with frame numbers drawn into the pictures, for tests and demos.
//!
//! Decoded codecs: H.264 (8-bit 4:2:0, Baseline/Main/High), VP8, VP9, AV1 and Motion JPEG. A
//! file whose picture codec is not one of these still opens: [`MediaInfo::unsupported`] says why
//! and frame requests return [`VideoError::Unsupported`]. Hostile files return errors; nothing
//! here panics, picture sizes are capped at [`media::MAX_PIXELS`] and coded samples at
//! [`media::MAX_SAMPLE_BYTES`].

pub mod composite;
mod convert;
mod decoder;
pub mod lyrics;
pub mod media;
pub mod mix;
mod player;
pub mod synth;

pub use convert::{fit_size, Frame};
pub use decoder::{DecodeStats, FrameDecoder};
pub use media::{is_video_extension, probe, ContainerKind, Media, MediaInfo};
pub use player::{PlayerConfig, PlayerStatus, VideoPlayer};

/// Errors from opening or decoding a movie.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum VideoError {
    /// The file could not be read.
    #[error("cannot read the file: {0}")]
    Io(String),
    /// The container is damaged or not one DjCraft reads.
    #[error("not a readable movie: {0}")]
    Container(String),
    /// The file has no picture track.
    #[error("the file has no video track")]
    NoVideoTrack,
    /// The pictures cannot be decoded by this build.
    #[error("{0}")]
    Unsupported(String),
    /// A picture could not be decoded.
    #[error("could not decode the picture: {0}")]
    Decode(String),
    /// No picture at that index.
    #[error("no picture there")]
    OutOfRange,
    /// The request was superseded before it finished.
    #[error("cancelled")]
    Cancelled,
}

/// Result alias.
pub type Result<T> = std::result::Result<T, VideoError>;
