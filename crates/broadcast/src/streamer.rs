//! The streaming thread: ring → encoder → bounded buffer → socket, with reconnects.

use crate::config::{BroadcastConfig, ServerType};
use crate::encoder::StreamEncoder;
use crate::protocol::{open_source, send_metadata, BroadcastError, StreamInfo};
use crate::status::{BroadcastState, BroadcastStatus, StatusSnapshot};
use parking_lot::Mutex;
use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Frames pulled from the ring per loop iteration.
const CHUNK_FRAMES: usize = 4096;
/// Seconds of encoded audio the send buffer may hold before input is dropped.
const BUFFER_SECS: usize = 10;

/// Timing knobs (defaults suit real servers; tests shorten them).
#[derive(Debug, Clone, Copy)]
pub struct ReconnectPolicy {
    /// First retry delay.
    pub initial_backoff: Duration,
    /// Retry delay cap (the delay doubles after each failed attempt).
    pub max_backoff: Duration,
    /// TCP connect + handshake timeout.
    pub connect_timeout: Duration,
    /// A connection that accepts no data for this long is considered dead.
    pub stall_timeout: Duration,
}

impl Default for ReconnectPolicy {
    fn default() -> Self {
        Self {
            initial_backoff: Duration::from_secs(1),
            max_backoff: Duration::from_secs(30),
            connect_timeout: Duration::from_secs(5),
            stall_timeout: Duration::from_secs(15),
        }
    }
}

impl ReconnectPolicy {
    /// Delay before retry number `attempt` (0-based): doubling, capped.
    pub fn backoff(&self, attempt: u32) -> Duration {
        let factor = 1u32.checked_shl(attempt.min(16)).unwrap_or(u32::MAX);
        self.initial_backoff.checked_mul(factor).unwrap_or(self.max_backoff).min(self.max_backoff)
    }
}

#[derive(Default)]
struct SongSlot {
    generation: u64,
    song: Option<String>,
}

/// A running broadcast. Dropping it stops the stream (prefer [`Broadcaster::stop`]
/// to get the ring consumer back).
pub struct Broadcaster {
    stop: Arc<AtomicBool>,
    song: Arc<Mutex<SongSlot>>,
    status: Arc<BroadcastStatus>,
    handle: Option<JoinHandle<rtrb::Consumer<f32>>>,
}

impl Broadcaster {
    /// Start streaming interleaved stereo `f32` from `consumer` (at `sample_rate`).
    ///
    /// On invalid settings the consumer is handed back with the error message.
    pub fn start(
        cfg: BroadcastConfig,
        sample_rate: u32,
        consumer: rtrb::Consumer<f32>,
    ) -> Result<Broadcaster, (String, rtrb::Consumer<f32>)> {
        Self::start_with_policy(cfg, sample_rate, consumer, ReconnectPolicy::default())
    }

    /// [`Broadcaster::start`] with explicit timing.
    pub fn start_with_policy(
        cfg: BroadcastConfig,
        sample_rate: u32,
        consumer: rtrb::Consumer<f32>,
        policy: ReconnectPolicy,
    ) -> Result<Broadcaster, (String, rtrb::Consumer<f32>)> {
        if let Err(e) = cfg.validate() {
            return Err((e, consumer));
        }
        if sample_rate == 0 {
            return Err(("invalid sample rate".into(), consumer));
        }
        let stop = Arc::new(AtomicBool::new(false));
        let song = Arc::new(Mutex::new(SongSlot::default()));
        let status = Arc::new(BroadcastStatus::new());
        status.set(BroadcastState::Connecting, format!("connecting to {}:{}", cfg.host, cfg.source_port()));
        // The consumer moves into the thread; if spawning fails we cannot get it back,
        // so build the worker first and hand it over through a slot.
        let slot = Arc::new(Mutex::new(Some(consumer)));
        let worker_slot = slot.clone();
        let (stop2, song2, status2) = (stop.clone(), song.clone(), status.clone());
        let spawned = std::thread::Builder::new().name("djcraft-broadcast".into()).spawn(move || {
            let Some(consumer) = worker_slot.lock().take() else {
                // Unreachable in practice; return an empty ring so the type checks.
                return rtrb::RingBuffer::new(2).1;
            };
            let mut w = Worker::new(cfg, sample_rate, consumer, stop2, song2, status2, policy);
            w.run();
            w.consumer
        });
        match spawned {
            Ok(handle) => Ok(Broadcaster { stop, song, status, handle: Some(handle) }),
            Err(e) => match slot.lock().take() {
                Some(c) => Err((format!("cannot start broadcast thread: {e}"), c)),
                None => Err((format!("cannot start broadcast thread: {e}"), rtrb::RingBuffer::new(2).1)),
            },
        }
    }

    /// Set the "now playing" text; sent once when it changes.
    pub fn set_now_playing(&self, song: &str) {
        let mut g = self.song.lock();
        if g.song.as_deref() != Some(song) {
            g.song = Some(song.to_string());
            g.generation += 1;
        }
    }

    /// Status snapshot.
    pub fn status(&self) -> StatusSnapshot {
        self.status.snapshot()
    }

    /// Shared status handle.
    pub fn status_handle(&self) -> Arc<BroadcastStatus> {
        self.status.clone()
    }

    /// Stop streaming (flushes the encoder tail, closes the socket) and return the
    /// ring consumer. `None` only if the thread died abnormally.
    pub fn stop(mut self) -> Option<rtrb::Consumer<f32>> {
        self.shutdown()
    }

    fn shutdown(&mut self) -> Option<rtrb::Consumer<f32>> {
        self.stop.store(true, Ordering::Relaxed);
        let consumer = self.handle.take().and_then(|h| h.join().ok());
        self.status.set(BroadcastState::Idle, "");
        consumer
    }
}

impl Drop for Broadcaster {
    fn drop(&mut self) {
        if self.handle.is_some() {
            let _ = self.shutdown();
        }
    }
}

enum SessionEnd {
    Stopped,
    Lost(BroadcastError),
}

struct Worker {
    cfg: BroadcastConfig,
    rate: u32,
    consumer: rtrb::Consumer<f32>,
    stop: Arc<AtomicBool>,
    song: Arc<Mutex<SongSlot>>,
    status: Arc<BroadcastStatus>,
    policy: ReconnectPolicy,
    pcm: Vec<f32>,
}

impl Worker {
    fn new(
        cfg: BroadcastConfig,
        rate: u32,
        consumer: rtrb::Consumer<f32>,
        stop: Arc<AtomicBool>,
        song: Arc<Mutex<SongSlot>>,
        status: Arc<BroadcastStatus>,
        policy: ReconnectPolicy,
    ) -> Self {
        Self { cfg, rate, consumer, stop, song, status, policy, pcm: Vec::with_capacity(CHUNK_FRAMES * 2) }
    }

    fn stopping(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// Pull up to one chunk of whole frames from the ring into `self.pcm`.
    fn pull(&mut self) -> usize {
        self.pcm.clear();
        let n = self.consumer.slots().min(CHUNK_FRAMES * 2) & !1;
        if n == 0 {
            return 0;
        }
        if let Ok(chunk) = self.consumer.read_chunk(n) {
            let (a, b) = chunk.as_slices();
            self.pcm.extend_from_slice(a);
            self.pcm.extend_from_slice(b);
            chunk.commit_all();
        }
        self.pcm.len()
    }

    /// Throw away everything queued (used while not connected so the audio
    /// thread never sees a full ring, and to start a session close to "now").
    fn discard_pending(&mut self) {
        let n = self.consumer.slots();
        if let Ok(chunk) = self.consumer.read_chunk(n) {
            chunk.commit_all();
        }
    }

    fn sleep_draining(&mut self, d: Duration) {
        let until = Instant::now() + d;
        while !self.stopping() && Instant::now() < until {
            self.discard_pending();
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn run(&mut self) {
        let mut attempt: u32 = 0;
        let mut was_live = false;
        // Why the last attempt failed. A connection attempt can take seconds, so the status keeps
        // saying why DjCraft is reconnecting instead of only that it is.
        let mut last_error: Option<String> = None;
        while !self.stopping() {
            let state = if attempt == 0 { BroadcastState::Connecting } else { BroadcastState::Reconnecting };
            let msg = match (attempt, &last_error) {
                (0, _) => format!("connecting to {}:{}", self.cfg.host, self.cfg.source_port()),
                (_, Some(why)) => format!("reconnecting (attempt {attempt}): {why}"),
                (_, None) => format!("reconnecting (attempt {attempt})"),
            };
            self.status.set(state, msg);
            let info = StreamInfo {
                content_type: self.cfg.codec.content_type(),
                sample_rate: crate::encoder::stream_sample_rate(self.rate),
                kbps: self.cfg.bitrate_kbps(),
            };
            let err = match open_source(&self.cfg, info, self.policy.connect_timeout) {
                Ok(stream) => {
                    if was_live {
                        self.status.add_reconnect();
                    }
                    was_live = true;
                    attempt = 0;
                    log::info!(
                        "broadcast: live on {}:{}{}",
                        self.cfg.host,
                        self.cfg.source_port(),
                        self.mount_suffix()
                    );
                    match self.session(stream) {
                        SessionEnd::Stopped => break,
                        SessionEnd::Lost(e) => e,
                    }
                }
                Err(e) => e,
            };
            if err.is_fatal() {
                log::warn!("broadcast: {err}");
                self.status.set(BroadcastState::Error, err.to_string());
                // Keep draining so the engine's tap never overflows, until stopped.
                while !self.stopping() {
                    self.sleep_draining(Duration::from_millis(100));
                }
                break;
            }
            let wait = self.policy.backoff(attempt);
            log::warn!("broadcast: {err}; retrying in {:.1} s", wait.as_secs_f32());
            self.status.set(
                BroadcastState::Reconnecting,
                format!("{err}; retrying in {:.0} s", wait.as_secs_f32().ceil()),
            );
            last_error = Some(err.to_string());
            self.sleep_draining(wait);
            attempt = attempt.saturating_add(1);
        }
        self.status.set_buffered(0);
    }

    fn mount_suffix(&self) -> String {
        match self.cfg.server {
            ServerType::Icecast => self.cfg.mount_path(),
            ServerType::Shoutcast => String::new(),
        }
    }

    /// Whether "now playing" must (also) go through the server's admin interface.
    /// Ogg carries its own comments, which Icecast reads; ICY servers want updinfo.
    fn admin_metadata(&self, in_band: bool) -> bool {
        !in_band || self.cfg.server == ServerType::Shoutcast
    }

    fn spawn_metadata(&self, song: String) {
        let cfg = self.cfg.clone();
        let status = self.status.clone();
        let timeout = self.policy.connect_timeout;
        let r = std::thread::Builder::new().name("djcraft-broadcast-meta".into()).spawn(move || {
            let res = send_metadata(&cfg, &song, timeout).map_err(|e| e.to_string());
            if let Err(e) = &res {
                log::warn!("broadcast metadata: {e}");
            }
            status.set_metadata(&song, res);
        });
        if let Err(e) = r {
            self.status.set_metadata("", Err(format!("cannot start metadata thread: {e}")));
        }
    }

    fn session(&mut self, mut stream: TcpStream) -> SessionEnd {
        self.discard_pending();
        let (mut sent_gen, song) = {
            let g = self.song.lock();
            (g.generation, g.song.clone())
        };
        let mut enc =
            match StreamEncoder::new(self.cfg.codec, self.cfg.bitrate_kbps(), self.rate, song.as_deref()) {
                Ok(e) => e,
                Err(e) => return SessionEnd::Lost(BroadcastError::Encoder(e)),
            };
        if let Err(e) = stream.set_nonblocking(true) {
            return SessionEnd::Lost(BroadcastError::Io(e.to_string()));
        }
        let cap = (enc.kbps() as usize * 1000 / 8).saturating_mul(BUFFER_SECS);
        let mut buf: Vec<u8> = Vec::with_capacity(cap + 64 * 1024);
        let mut off = 0usize;
        self.status.set(BroadcastState::Live, "");
        if let Some(s) = song.filter(|s| !s.is_empty()) {
            if self.admin_metadata(true) {
                self.spawn_metadata(s);
            } else {
                self.status.set_metadata(&s, Ok(()));
            }
        }
        let mut last_progress = Instant::now();
        let mut last_eof_check = Instant::now();
        let mut scratch = [0u8; 512];

        loop {
            if self.stopping() {
                let _ = enc.finish(&mut buf);
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
                let _ = stream.write_all(buf.get(off..).unwrap_or_default());
                let _ = stream.shutdown(Shutdown::Both);
                return SessionEnd::Stopped;
            }

            // Metadata change.
            let changed = {
                let g = self.song.lock();
                (g.generation != sent_gen).then(|| (g.generation, g.song.clone()))
            };
            if let Some((gen, Some(s))) = changed {
                sent_gen = gen;
                let in_band = match enc.set_song(&s, &mut buf) {
                    Ok(b) => b,
                    Err(e) => return SessionEnd::Lost(BroadcastError::Encoder(e)),
                };
                if self.admin_metadata(in_band) {
                    self.spawn_metadata(s);
                } else {
                    self.status.set_metadata(&s, Ok(()));
                }
            }

            // Audio in.
            let pulled = self.pull();
            if pulled > 0 {
                if buf.len() - off < cap {
                    let pcm = std::mem::take(&mut self.pcm);
                    let r = enc.encode(&pcm, &mut buf);
                    self.pcm = pcm;
                    if let Err(e) = r {
                        return SessionEnd::Lost(BroadcastError::Encoder(e));
                    }
                } else {
                    // Network is not keeping up: drop input (keeps the stream valid).
                    self.status.add_dropped((pulled / 2) as u64);
                }
            }

            // Bytes out.
            let mut wrote = 0usize;
            while off < buf.len() {
                match stream.write(buf.get(off..).unwrap_or_default()) {
                    Ok(0) => return SessionEnd::Lost(BroadcastError::Io("connection closed".into())),
                    Ok(k) => {
                        off += k;
                        wrote += k;
                    }
                    Err(e) if e.kind() == ErrorKind::Interrupted => {}
                    Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                    Err(e) => return SessionEnd::Lost(BroadcastError::Io(e.to_string())),
                }
            }
            if wrote > 0 {
                self.status.add_sent(wrote as u64);
                last_progress = Instant::now();
            }
            if off == buf.len() {
                buf.clear();
                off = 0;
                last_progress = Instant::now();
            } else if off > 256 * 1024 {
                buf.drain(..off);
                off = 0;
            }
            self.status.set_buffered((buf.len() - off) as u64);
            if off < buf.len() && last_progress.elapsed() > self.policy.stall_timeout {
                return SessionEnd::Lost(BroadcastError::Io("server stopped accepting data".into()));
            }

            // Detect the server hanging up (it never sends anything during a session).
            if last_eof_check.elapsed() > Duration::from_millis(100) {
                last_eof_check = Instant::now();
                match stream.read(&mut scratch) {
                    Ok(0) => {
                        return SessionEnd::Lost(BroadcastError::Io("server closed the connection".into()))
                    }
                    Ok(_) => {}
                    Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
                    Err(e) => return SessionEnd::Lost(BroadcastError::Io(e.to_string())),
                }
            }

            if pulled == 0 && wrote == 0 {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_doubles_and_is_capped() {
        let p = ReconnectPolicy::default();
        assert_eq!(p.backoff(0), Duration::from_secs(1));
        assert_eq!(p.backoff(1), Duration::from_secs(2));
        assert_eq!(p.backoff(4), Duration::from_secs(16));
        assert_eq!(p.backoff(5), Duration::from_secs(30));
        assert_eq!(p.backoff(u32::MAX), Duration::from_secs(30));
    }

    #[test]
    fn invalid_settings_hand_the_consumer_back() {
        let (_tx, rx) = rtrb::RingBuffer::<f32>::new(16);
        let cfg = BroadcastConfig { password: String::new(), ..Default::default() };
        let (msg, rx) = Broadcaster::start(cfg, 48_000, rx).err().unwrap();
        assert!(msg.contains("password"));
        assert_eq!(rx.buffer().capacity(), 16);
    }
}
