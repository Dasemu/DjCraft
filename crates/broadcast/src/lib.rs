#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unimplemented,
    clippy::todo,
    clippy::unreachable
)]
//! Live streaming of the master bus to an Icecast server (`docs/BROADCAST.md`).
//!
//! * [`Broadcaster`]: the streaming thread. It takes the engine's broadcast ring (interleaved
//!   stereo `f32`, filled push-or-drop by the audio thread), encodes and sends it, reconnects
//!   with backoff, and reports a [`BroadcastStatus`].
//! * [`StreamEncoder`]: Ogg Vorbis, Ogg Opus and MP3 from craft-audio's encoders
//!   (storytold/craft-libs), with craft-media's Ogg page writer.
//! * [`BroadcastConfig`]: the settings and their checks.
//!
//! Written from public specifications: the Icecast 2 documentation (source clients, admin
//! metadata request), RFC 9110 / RFC 9112 (HTTP), RFC 7617 (Basic authentication), RFC 4648
//! (base64), RFC 3986 (URI escaping), RFC 3533 (Ogg), RFC 7845 (Ogg Opus), the Vorbis I
//! specification (stream headers, Ogg mapping) and RFC 8446 via rustls (TLS).
//!
//! Not supported: the Shoutcast v1 (ICY) source protocol, for want of a public specification to
//! implement it from; AAC streams (the suite's apps do not ship an AAC encoder).

mod config;
mod encoder;
mod http;
mod resample;
mod source;
mod status;
mod stream;
mod transport;

pub use config::{BroadcastConfig, Codec, TLS_SUPPORTED};
pub use encoder::{codec_rate, StreamEncoder};
pub use source::Method;
pub use status::{BroadcastState, BroadcastStatus};
pub use stream::{next_backoff, Broadcaster, Timing};

/// "Artist - Title", or whichever of the two is set; empty when neither is.
pub fn format_song(artist: &str, title: &str) -> String {
    let (a, t) = (artist.trim(), title.trim());
    match (a.is_empty(), t.is_empty()) {
        (false, false) => format!("{a} - {t}"),
        (true, false) => t.to_string(),
        (false, true) => a.to_string(),
        (true, true) => String::new(),
    }
}
