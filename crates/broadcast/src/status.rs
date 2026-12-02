//! What the streaming thread reports: connection state, counters, the last error.

use parking_lot::Mutex;
use std::time::{Duration, Instant};

/// Connection state of a broadcast.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum BroadcastState {
    /// Not streaming.
    #[default]
    Idle,
    /// First connection attempt in progress.
    Connecting,
    /// Connection lost or refused; waiting to try again.
    Reconnecting,
    /// Sending audio.
    Live,
    /// Stopped trying (for example wrong credentials); the message says why.
    Error,
}

impl BroadcastState {
    /// A word for the user.
    pub fn label(self) -> &'static str {
        match self {
            BroadcastState::Idle => "off",
            BroadcastState::Connecting => "connecting",
            BroadcastState::Reconnecting => "reconnecting",
            BroadcastState::Live => "live",
            BroadcastState::Error => "error",
        }
    }

    /// The identifier used in automation output.
    pub fn id(self) -> &'static str {
        match self {
            BroadcastState::Idle => "idle",
            BroadcastState::Connecting => "connecting",
            BroadcastState::Reconnecting => "reconnecting",
            BroadcastState::Live => "live",
            BroadcastState::Error => "error",
        }
    }
}

/// A snapshot of a broadcast for the UI and automation.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BroadcastStatus {
    pub state: BroadcastState,
    /// Time since the current connection went live.
    pub uptime: Option<Duration>,
    /// Average rate sent on the current connection, kbit/s.
    pub kbps: f64,
    /// Bytes sent since the broadcast started (all connections).
    pub bytes_sent: u64,
    /// Encoded bytes waiting to be sent.
    pub buffered_bytes: u64,
    /// Frames (at the engine rate) left out because the network could not keep up.
    pub dropped_frames: u64,
    /// Connections lost or refused after the first attempt.
    pub reconnects: u32,
    /// The request method the server accepted (`PUT` or `SOURCE`).
    pub method: Option<&'static str>,
    /// The title last sent.
    pub now_playing: Option<String>,
    /// Why the last title update failed, if it did.
    pub metadata_error: Option<String>,
    /// The last connection error, kept while live again.
    pub last_error: Option<String>,
    /// What is happening, as a sentence.
    pub message: String,
}

/// Shared between the streaming thread and the owner.
#[derive(Default)]
pub(crate) struct Shared {
    inner: Mutex<(BroadcastStatus, Option<Instant>, u64)>,
}

impl Shared {
    /// Changes the status under the lock.
    pub fn update(&self, f: impl FnOnce(&mut BroadcastStatus)) {
        f(&mut self.inner.lock().0);
    }

    /// Marks the start of a live connection.
    pub fn went_live(&self, method: &'static str, message: String) {
        let mut g = self.inner.lock();
        g.0.state = BroadcastState::Live;
        g.0.method = Some(method);
        g.0.message = message;
        g.1 = Some(Instant::now());
        g.2 = g.0.bytes_sent;
    }

    /// Marks the end of a live connection.
    pub fn not_live(&self, state: BroadcastState, message: String) {
        let mut g = self.inner.lock();
        g.0.state = state;
        g.0.message = message;
        g.1 = None;
    }

    pub fn snapshot(&self) -> BroadcastStatus {
        let g = self.inner.lock();
        let mut s = g.0.clone();
        if let Some(since) = g.1 {
            let up = since.elapsed();
            s.uptime = Some(up);
            let secs = up.as_secs_f64();
            if secs > 0.5 {
                s.kbps = s.bytes_sent.saturating_sub(g.2) as f64 * 8.0 / secs / 1000.0;
            }
        }
        s
    }
}
