//! Broadcast status shared between the streaming thread (writer) and the UI (reader).

use parking_lot::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Connection state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BroadcastState {
    /// Not streaming.
    #[default]
    Idle,
    /// First connection attempt in progress.
    Connecting,
    /// Audio is flowing to the server.
    Live,
    /// Connection lost or refused; waiting to retry.
    Reconnecting,
    /// Stopped retrying (e.g. wrong password); see the message.
    Error,
}

impl BroadcastState {
    /// Short label.
    pub fn label(self) -> &'static str {
        match self {
            BroadcastState::Idle => "off",
            BroadcastState::Connecting => "connecting",
            BroadcastState::Live => "live",
            BroadcastState::Reconnecting => "reconnecting",
            BroadcastState::Error => "error",
        }
    }
}

#[derive(Debug, Default)]
struct Inner {
    state: BroadcastState,
    message: String,
    live_since: Option<Instant>,
    session_bytes: u64,
    now_playing: Option<String>,
    metadata_error: Option<String>,
}

/// Thread-safe status; cheap to read every UI frame.
#[derive(Debug, Default)]
pub struct BroadcastStatus {
    inner: Mutex<Inner>,
    bytes_sent: AtomicU64,
    dropped_frames: AtomicU64,
    reconnects: AtomicU64,
    buffered_bytes: AtomicU64,
}

/// A copy of the status at one instant.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StatusSnapshot {
    /// State.
    pub state: BroadcastState,
    /// Last error / informational message (empty when none).
    pub message: String,
    /// Total encoded bytes written to the server (all sessions).
    pub bytes_sent: u64,
    /// Time since the current session went live.
    pub uptime: Option<Duration>,
    /// Average bitrate actually sent in this session (kbit/s).
    pub kbps: f32,
    /// Audio frames dropped by the streamer because the network could not keep up.
    pub dropped_frames: u64,
    /// Successful reconnections after a lost connection.
    pub reconnects: u64,
    /// Encoded bytes waiting to be sent.
    pub buffered_bytes: u64,
    /// Last "now playing" text sent.
    pub now_playing: Option<String>,
    /// Last metadata update error, if the most recent one failed.
    pub metadata_error: Option<String>,
}

impl BroadcastStatus {
    /// Fresh idle status.
    pub fn new() -> Self {
        Self::default()
    }

    /// Snapshot for display.
    pub fn snapshot(&self) -> StatusSnapshot {
        let g = self.inner.lock();
        let uptime = g.live_since.map(|t| t.elapsed());
        let kbps = match uptime {
            Some(u) if u.as_secs_f32() > 0.5 => g.session_bytes as f32 * 8.0 / 1000.0 / u.as_secs_f32(),
            _ => 0.0,
        };
        StatusSnapshot {
            state: g.state,
            message: g.message.clone(),
            bytes_sent: self.bytes_sent.load(Ordering::Relaxed),
            uptime,
            kbps,
            dropped_frames: self.dropped_frames.load(Ordering::Relaxed),
            reconnects: self.reconnects.load(Ordering::Relaxed),
            buffered_bytes: self.buffered_bytes.load(Ordering::Relaxed),
            now_playing: g.now_playing.clone(),
            metadata_error: g.metadata_error.clone(),
        }
    }

    /// Current state.
    pub fn state(&self) -> BroadcastState {
        self.inner.lock().state
    }

    pub(crate) fn set(&self, state: BroadcastState, message: impl Into<String>) {
        let mut g = self.inner.lock();
        g.state = state;
        g.message = message.into();
        if state == BroadcastState::Live {
            g.live_since = Some(Instant::now());
            g.session_bytes = 0;
        } else {
            g.live_since = None;
        }
    }

    pub(crate) fn add_sent(&self, n: u64) {
        self.bytes_sent.fetch_add(n, Ordering::Relaxed);
        self.inner.lock().session_bytes += n;
    }

    pub(crate) fn add_dropped(&self, frames: u64) {
        self.dropped_frames.fetch_add(frames, Ordering::Relaxed);
    }

    pub(crate) fn add_reconnect(&self) {
        self.reconnects.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn set_buffered(&self, n: u64) {
        self.buffered_bytes.store(n, Ordering::Relaxed);
    }

    pub(crate) fn set_metadata(&self, song: &str, result: Result<(), String>) {
        let mut g = self.inner.lock();
        match result {
            Ok(()) => {
                g.now_playing = Some(song.to_string());
                g.metadata_error = None;
            }
            Err(e) => g.metadata_error = Some(e),
        }
    }
}
