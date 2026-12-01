//! Live streaming ("broadcasting") of the DjCraft master bus to Icecast 2 and
//! Shoutcast v1 servers.
//!
//! # Pipeline
//!
//! ```text
//!  audio thread                       broadcast thread (std::thread, blocking I/O)
//!  ────────────                       ─────────────────────────────────────────────
//!  master bus ──push-or-drop──▶ rtrb ──▶ resample (rubato, only if needed)
//!                                         → encode (Ogg Vorbis)
//!                                         → bounded send buffer
//!                                         → TCP source connection (PUT / SOURCE / ICY)
//! ```
//!
//! The audio thread never waits for the network: it pushes into a lock-free ring
//! (see `djcraft-engine`'s broadcast tap) and drops samples when the ring is full.
//! The [`Broadcaster`] thread drains that ring, encodes, and writes to the socket
//! with short timeouts so it stays responsive. Connection loss triggers a
//! reconnect with capped exponential backoff; status is published through
//! [`BroadcastStatus`] for the UI.
//!
//! No async runtime and no TLS (plain TCP, like most Icecast source setups).

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod config;
pub mod encoder;
pub mod protocol;
pub mod status;
pub mod streamer;
mod text;

pub use config::{BroadcastConfig, Codec, ServerType, BITRATES, CODECS};
pub use encoder::{stream_sample_rate, StreamEncoder};
pub use protocol::{format_song, BroadcastError};
pub use status::{BroadcastState, BroadcastStatus, StatusSnapshot};
pub use streamer::{Broadcaster, ReconnectPolicy};
