//! The broadcaster: a thread that takes the master from the engine's lock-free ring, encodes it
//! and sends it to the server, reconnecting with backoff when the connection drops.
//!
//! The audio thread only ever pushes into the ring (push or drop, never waits); everything here
//! (encoding, allocation, the network, locks) happens on the streaming thread. Audio arriving
//! while disconnected is discarded, so the stream stays close to real time; when the network is
//! slower than the stream, audio is left out *before* encoding once [`Timing::buffer_secs`] of
//! encoded data wait, so what listeners receive stays a valid stream.

use crate::config::BroadcastConfig;
use crate::encoder::{codec_rate, StreamEncoder};
use crate::source::{self, ConnectError, Method, StreamInfo};
use crate::status::{BroadcastState, BroadcastStatus, Shared};
use crate::transport::Transport;
use parking_lot::Mutex;
use rtrb::Consumer;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Timeouts, backoff and buffering of a broadcast.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Timing {
    /// Longest wait for a TCP connection, per address.
    pub connect_timeout: Duration,
    /// Longest wait for the server's answer to the request.
    pub response_timeout: Duration,
    /// A live connection that takes no data for this long counts as lost.
    pub stall_timeout: Duration,
    /// First wait before reconnecting; doubled after each failure.
    pub backoff_min: Duration,
    /// Longest wait before reconnecting.
    pub backoff_max: Duration,
    /// Seconds of encoded audio that may wait for the network before audio is left out.
    pub buffer_secs: f32,
}

impl Default for Timing {
    fn default() -> Self {
        Timing {
            connect_timeout: Duration::from_secs(4),
            response_timeout: Duration::from_secs(6),
            stall_timeout: Duration::from_secs(15),
            backoff_min: Duration::from_secs(1),
            backoff_max: Duration::from_secs(30),
            buffer_secs: 10.0,
        }
    }
}

/// The next reconnect wait after `current`.
pub fn next_backoff(current: Duration, timing: &Timing) -> Duration {
    current.saturating_mul(2).clamp(timing.backoff_min, timing.backoff_max.max(timing.backoff_min))
}

/// Samples taken from the ring per step (interleaved stereo).
const PULL: usize = 2 * 4096;
/// Title updates through the server's metadata request wait at most this long.
const METADATA_TIMEOUT: Duration = Duration::from_secs(5);

/// A running broadcast. Dropping it stops the thread without waiting; [`Broadcaster::stop`]
/// waits and hands the engine's ring back.
pub struct Broadcaster {
    shared: Arc<Shared>,
    stop: Arc<AtomicBool>,
    song: Arc<Mutex<Option<String>>>,
    thread: Option<JoinHandle<Consumer<f32>>>,
    config: BroadcastConfig,
}

impl Broadcaster {
    /// Starts streaming `tap` (interleaved stereo `f32` at `sample_rate`) with `config`. On
    /// failure the tap comes back with the reason.
    pub fn start(
        config: BroadcastConfig,
        sample_rate: u32,
        tap: Consumer<f32>,
    ) -> Result<Broadcaster, (String, Consumer<f32>)> {
        Self::start_with(config, sample_rate, tap, Timing::default())
    }

    /// [`Broadcaster::start`] with other timeouts (tests use short ones).
    pub fn start_with(
        config: BroadcastConfig,
        sample_rate: u32,
        tap: Consumer<f32>,
        timing: Timing,
    ) -> Result<Broadcaster, (String, Consumer<f32>)> {
        if let Err(e) = config.validate() {
            return Err((e, tap));
        }
        let kbps = config.bitrate_kbps();
        // Refuse a rate the codec cannot take now rather than on the thread.
        if let Err(e) = StreamEncoder::new(config.codec, kbps, sample_rate, "") {
            return Err((e, tap));
        }
        let shared = Arc::new(Shared::default());
        let stop = Arc::new(AtomicBool::new(false));
        let song = Arc::new(Mutex::new(None));
        // The tap travels through a channel, so it comes back if the thread cannot start.
        let (tx, rx) = mpsc::sync_channel::<Consumer<f32>>(1);
        if let Err(mpsc::TrySendError::Full(t) | mpsc::TrySendError::Disconnected(t)) = tx.try_send(tap) {
            return Err(("internal error starting the broadcast".into(), t));
        }
        let worker_rx = Arc::new(Mutex::new(Some(rx)));
        let thread_rx = Arc::clone(&worker_rx);
        let w = (config.clone(), Arc::clone(&shared), Arc::clone(&stop), Arc::clone(&song));
        let spawned = std::thread::Builder::new().name("djcraft-broadcast".into()).spawn(move || {
            let tap = thread_rx.lock().take().and_then(|rx| rx.recv().ok());
            let Some(tap) = tap else {
                // Unreachable in practice: the tap was sent before spawning.
                let (_, empty) = rtrb::RingBuffer::new(0);
                return empty;
            };
            let (cfg, shared, stop, song) = w;
            let mut worker = Worker::new(cfg, sample_rate, timing, tap, shared, stop, song);
            worker.run();
            worker.tap
        });
        match spawned {
            Ok(thread) => {
                log::info!("broadcast: streaming to {}", config.listen_url());
                Ok(Broadcaster { shared, stop, song, thread: Some(thread), config })
            }
            Err(e) => {
                let tap = worker_rx.lock().take().and_then(|rx| rx.recv().ok());
                match tap {
                    Some(t) => Err((format!("cannot start the streaming thread: {e}"), t)),
                    None => {
                        let (_, empty) = rtrb::RingBuffer::new(0);
                        Err((format!("cannot start the streaming thread: {e}"), empty))
                    }
                }
            }
        }
    }

    /// The settings this broadcast runs with.
    pub fn config(&self) -> &BroadcastConfig {
        &self.config
    }

    /// The current status.
    pub fn status(&self) -> BroadcastStatus {
        let mut s = self.shared.snapshot();
        if self.thread.as_ref().is_some_and(|t| t.is_finished()) && s.state != BroadcastState::Error {
            s.state = BroadcastState::Error;
            s.message = "The streaming thread ended unexpectedly.".into();
        }
        s
    }

    /// Sets the "now playing" title; sent when it differs from the last one.
    pub fn set_now_playing(&self, song: &str) {
        *self.song.lock() = Some(song.to_string());
    }

    /// Stops streaming and waits for the thread; returns the engine's ring, or `None` if the
    /// thread died.
    pub fn stop(mut self) -> Option<Consumer<f32>> {
        self.stop.store(true, Ordering::Relaxed);
        let t = self.thread.take()?;
        t.join().ok()
    }
}

impl Drop for Broadcaster {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

enum End {
    Stopped,
    Lost(String),
}

struct Worker {
    cfg: BroadcastConfig,
    rate: u32,
    timing: Timing,
    tap: Consumer<f32>,
    shared: Arc<Shared>,
    stop: Arc<AtomicBool>,
    song: Arc<Mutex<Option<String>>>,
    /// The title in the stream now.
    current: Option<String>,
    method: Method,
    left: Vec<f32>,
    right: Vec<f32>,
    meta_job: Option<JoinHandle<Result<(), String>>>,
    meta_pending: Option<String>,
}

impl Worker {
    fn new(
        cfg: BroadcastConfig,
        rate: u32,
        timing: Timing,
        tap: Consumer<f32>,
        shared: Arc<Shared>,
        stop: Arc<AtomicBool>,
        song: Arc<Mutex<Option<String>>>,
    ) -> Worker {
        Worker {
            cfg,
            rate,
            timing,
            tap,
            shared,
            stop,
            song,
            current: None,
            method: Method::Put,
            left: Vec::with_capacity(PULL / 2),
            right: Vec::with_capacity(PULL / 2),
            meta_job: None,
            meta_pending: None,
        }
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    fn run(&mut self) {
        let mut backoff = self.timing.backoff_min;
        let mut attempt = 0u32;
        let url = self.cfg.listen_url();
        loop {
            if self.stopped() {
                break;
            }
            let state = if attempt == 0 { BroadcastState::Connecting } else { BroadcastState::Reconnecting };
            if attempt > 0 {
                self.shared.update(|s| s.reconnects = s.reconnects.saturating_add(1));
            }
            attempt = attempt.saturating_add(1);
            self.shared.not_live(state, format!("Connecting to {url}"));
            match self.open() {
                Ok(t) => {
                    backoff = self.timing.backoff_min;
                    self.shared.went_live(self.method.name(), format!("Live on {url}"));
                    log::info!("broadcast: live on {url} ({})", self.method.name());
                    match self.stream(t) {
                        End::Stopped => break,
                        End::Lost(e) => {
                            log::warn!("broadcast: {e}");
                            self.shared.update(|s| s.last_error = Some(e.clone()));
                            self.shared
                                .not_live(BroadcastState::Reconnecting, format!("Connection lost: {e}"));
                        }
                    }
                }
                Err(e) if e.message == "stopped" => break,
                Err(e) if e.fatal => {
                    log::warn!("broadcast: {}", e.message);
                    self.shared.update(|s| s.last_error = Some(e.message.clone()));
                    self.shared.not_live(BroadcastState::Error, format!("Stopped: {}", e.message));
                    // Stay out of the way until the owner stops the broadcast.
                    while !self.stopped() {
                        self.discard();
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    break;
                }
                Err(e) => {
                    log::warn!("broadcast: {}", e.message);
                    let wait = backoff;
                    self.shared.update(|s| s.last_error = Some(e.message.clone()));
                    self.shared.not_live(
                        BroadcastState::Reconnecting,
                        format!("{}; trying again in {} s", e.message, wait.as_secs_f32().ceil()),
                    );
                    backoff = next_backoff(backoff, &self.timing);
                    self.wait(wait);
                    continue;
                }
            }
            // After a lost connection: a short pause before the first retry.
            let wait = backoff;
            backoff = next_backoff(backoff, &self.timing);
            self.wait(wait);
        }
        self.shared.not_live(BroadcastState::Idle, "Stopped".into());
    }

    /// Opens the stream, falling back from `PUT` to `SOURCE` for servers that do not know it.
    fn open(&mut self) -> Result<Transport, ConnectError> {
        let kbps = self.cfg.bitrate_kbps();
        let info = StreamInfo {
            content_type: self.cfg.codec.content_type(),
            sample_rate: codec_rate(self.cfg.codec, self.rate),
            kbps,
        };
        let (ct, rt) = (self.timing.connect_timeout, self.timing.response_timeout);
        match source::open(&self.cfg, &info, self.method, ct, rt, &self.stop) {
            Err(e) if e.method_refused && self.method == Method::Put => {
                log::info!("broadcast: {}; trying SOURCE", e.message);
                match source::open(&self.cfg, &info, Method::Source, ct, rt, &self.stop) {
                    Ok(t) => {
                        self.method = Method::Source;
                        Ok(t)
                    }
                    Err(e2) => Err(e2),
                }
            }
            other => other,
        }
    }

    /// Waits `d` while throwing away the audio that arrives.
    fn wait(&mut self, d: Duration) {
        let until = Instant::now() + d;
        while Instant::now() < until && !self.stopped() {
            self.discard();
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Drops what is in the ring, whole frames only.
    fn discard(&mut self) {
        let n = self.tap.slots() & !1;
        if let Ok(chunk) = self.tap.read_chunk(n) {
            chunk.commit_all();
        }
    }

    /// Takes up to [`PULL`] samples from the ring into `left` / `right`; returns the frames.
    fn pull(&mut self) -> usize {
        self.left.clear();
        self.right.clear();
        let n = (self.tap.slots() & !1).min(PULL);
        if n == 0 {
            return 0;
        }
        let Ok(chunk) = self.tap.read_chunk(n) else {
            return 0;
        };
        let (a, b) = chunk.as_slices();
        let mut it = a.iter().chain(b.iter());
        while let (Some(&l), Some(&r)) = (it.next(), it.next()) {
            self.left.push(l);
            self.right.push(r);
        }
        chunk.commit_all();
        self.left.len()
    }

    /// The newest title, if it differs from the one in the stream.
    fn new_title(&mut self) -> Option<String> {
        let latest = self.song.lock().clone()?;
        if self.current.as_deref() == Some(latest.as_str()) {
            None
        } else {
            Some(latest)
        }
    }

    /// Starts a title update through the server's metadata request, or collects the last one.
    fn poll_metadata(&mut self) {
        if let Some(job) = &self.meta_job {
            if !job.is_finished() {
                return;
            }
            let result = self.meta_job.take().map(|j| j.join());
            let err = match result {
                Some(Ok(Ok(()))) => None,
                Some(Ok(Err(e))) => Some(e),
                _ => Some("the title update failed".into()),
            };
            self.shared.update(|s| s.metadata_error = err);
        }
        if let Some(song) = self.meta_pending.take() {
            let cfg = self.cfg.clone();
            let job = std::thread::Builder::new()
                .name("djcraft-broadcast-meta".into())
                .spawn(move || source::send_metadata(&cfg, &song, METADATA_TIMEOUT));
            match job {
                Ok(j) => self.meta_job = Some(j),
                Err(e) => self.shared.update(|s| s.metadata_error = Some(format!("title update: {e}"))),
            }
        }
    }

    fn stream(&mut self, mut t: Transport) -> End {
        let codec = self.cfg.codec;
        let kbps = self.cfg.bitrate_kbps();
        self.current = self.song.lock().clone();
        let title = self.current.clone().unwrap_or_default();
        let mut enc = match StreamEncoder::new(codec, kbps, self.rate, &title) {
            Ok(e) => e,
            Err(e) => return End::Lost(e),
        };
        if self.current.is_some() {
            self.shared.update(|s| s.now_playing = self.current.clone());
            if !codec.metadata_in_stream() {
                self.meta_pending = self.current.clone();
            }
        }
        let cap = (kbps as f32 * 125.0 * self.timing.buffer_secs.max(0.5)) as usize;
        let mut out = enc.begin();
        let mut sent = 0usize;
        let mut last_progress = Instant::now();
        let mut last_report = Instant::now();
        loop {
            if self.stopped() {
                out.extend(enc.end());
                let rest = out.get(sent..).unwrap_or_default();
                let _ = t.write_all(rest, 5);
                t.close();
                return End::Stopped;
            }
            if let Some(song) = self.new_title() {
                self.current = Some(song.clone());
                self.shared.update(|s| s.now_playing = Some(song.clone()));
                if codec.metadata_in_stream() {
                    match enc.set_title(&song) {
                        Ok(bytes) => out.extend(bytes),
                        Err(e) => return End::Lost(e),
                    }
                } else {
                    self.meta_pending = Some(song);
                }
            }
            self.poll_metadata();
            let frames = self.pull();
            if frames > 0 {
                if out.len() - sent > cap {
                    self.shared.update(|s| s.dropped_frames = s.dropped_frames.saturating_add(frames as u64));
                } else {
                    match enc.encode(&self.left, &self.right) {
                        Ok(bytes) => out.extend(bytes),
                        Err(e) => return End::Lost(e),
                    }
                }
            }
            let pending = out.get(sent..).unwrap_or_default();
            if pending.is_empty() {
                last_progress = Instant::now();
                if frames == 0 {
                    std::thread::sleep(Duration::from_millis(10));
                }
            } else {
                match t.write_some(pending) {
                    Ok(0) => {
                        if last_progress.elapsed() > self.timing.stall_timeout {
                            t.close();
                            return End::Lost("the server stopped accepting data".into());
                        }
                    }
                    Ok(n) => {
                        sent += n;
                        last_progress = Instant::now();
                        self.shared.update(|s| s.bytes_sent = s.bytes_sent.saturating_add(n as u64));
                    }
                    Err(e) => return End::Lost(format!("connection lost ({e})")),
                }
            }
            if sent > 64 * 1024 && sent * 2 > out.len() {
                out.drain(..sent);
                sent = 0;
            }
            if last_report.elapsed() > Duration::from_millis(100) {
                let buffered = (out.len() - sent) as u64;
                self.shared.update(|s| s.buffered_bytes = buffered);
                last_report = Instant::now();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_doubles_up_to_the_limit() {
        let t = Timing::default();
        let mut d = t.backoff_min;
        let mut seen = vec![d];
        for _ in 0..10 {
            d = next_backoff(d, &t);
            seen.push(d);
        }
        assert!(seen.windows(2).all(|w| w[1] >= w[0]));
        assert!(seen[1] > seen[0]);
        assert_eq!(*seen.last().unwrap(), t.backoff_max);
    }
}
