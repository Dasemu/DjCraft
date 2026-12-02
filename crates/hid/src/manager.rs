//! Owns the connection to the controller: finds it, opens it, delivers input reports through a
//! bounded channel, writes output reports from the same thread and reconnects by itself when the
//! device is unplugged and plugged back in.
//!
//! One I/O thread does both directions because HID handles are not safe to share between
//! threads on every platform. It never blocks the caller: reports that do not fit the channel
//! are dropped and counted, and writes are queued (and dropped when the queue is full).

use crate::backend::{DeviceInfo, HidBackend, OutReport, MAX_REPORT};
use crate::mapping::DeviceMatch;
use crossbeam_channel::{bounded, Receiver, RecvTimeoutError, Sender, TrySendError};
use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Tunables of the I/O thread.
#[derive(Debug, Clone, Copy)]
pub struct ManagerOptions {
    /// How often to look for the device while it is not connected.
    pub rescan: Duration,
    /// Read timeout; also the worst-case latency of a queued write.
    pub read_timeout_ms: i32,
    /// Capacity of the input report channel.
    pub report_queue: usize,
    /// Capacity of the write queue.
    pub write_queue: usize,
}

impl Default for ManagerOptions {
    fn default() -> Self {
        Self { rescan: Duration::from_secs(1), read_timeout_ms: 4, report_queue: 1024, write_queue: 256 }
    }
}

/// A snapshot of the connection state.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HidStatus {
    /// A device is open.
    pub connected: bool,
    /// The open device.
    pub device: Option<DeviceInfo>,
    /// Incremented on every (re)connect: when it changes the application re-sends init reports
    /// and refreshes feedback.
    pub generation: u64,
    /// Input reports received.
    pub received: u64,
    /// Input reports dropped because the application did not keep up.
    pub dropped: u64,
    /// Output reports dropped because the write queue was full.
    pub dropped_writes: u64,
    /// Output reports the device refused.
    pub write_errors: u64,
    /// Why the last connection attempt, read or write failed.
    pub error: Option<String>,
}

enum Cmd {
    Write(OutReport),
    SetMatcher(DeviceMatch),
    Shutdown,
}

#[derive(Default)]
struct Shared {
    connected: AtomicBool,
    generation: AtomicU64,
    received: AtomicU64,
    dropped: AtomicU64,
    dropped_writes: AtomicU64,
    write_errors: AtomicU64,
    device: Mutex<Option<DeviceInfo>>,
    error: Mutex<Option<String>>,
}

/// Handle to the I/O thread.
pub struct HidManager {
    cmd: Sender<Cmd>,
    reports: Receiver<Vec<u8>>,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl HidManager {
    /// Start looking for a device matching `matcher` (an empty matcher connects to nothing).
    pub fn start(backend: Arc<dyn HidBackend>, matcher: DeviceMatch, opts: ManagerOptions) -> Self {
        let (cmd_tx, cmd_rx) = bounded(opts.write_queue.max(8));
        let (rep_tx, rep_rx) = bounded(opts.report_queue.max(8));
        let shared = Arc::new(Shared::default());
        let worker = Worker { backend, matcher, opts, shared: shared.clone(), cmd: cmd_rx, reports: rep_tx };
        let thread = std::thread::Builder::new()
            .name("djcraft-hid".into())
            .spawn(move || worker.run())
            .map_err(|e| log::error!("cannot start the HID thread: {e}"))
            .ok();
        if thread.is_none() {
            *shared.error.lock() = Some("cannot start the HID thread".into());
        }
        Self { cmd: cmd_tx, reports: rep_rx, shared, thread }
    }

    /// Change the device to look for; the current connection is closed and a scan starts at once.
    pub fn set_matcher(&self, matcher: DeviceMatch) {
        // Blocking send is fine: the queue is only ever full of writes and the worker drains it.
        let _ = self.cmd.send_timeout(Cmd::SetMatcher(matcher), Duration::from_millis(200));
    }

    /// Take the input reports received so far (at most `max`), oldest first.
    pub fn drain_reports(&self, max: usize) -> Vec<Vec<u8>> {
        self.reports.try_iter().take(max).collect()
    }

    /// Queue an output report. Never blocks; returns `false` when the queue is full.
    pub fn send(&self, report: OutReport) -> bool {
        match self.cmd.try_send(Cmd::Write(report)) {
            Ok(()) => true,
            Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => {
                self.shared.dropped_writes.fetch_add(1, Ordering::Relaxed);
                false
            }
        }
    }

    /// Current state.
    pub fn status(&self) -> HidStatus {
        let s = &self.shared;
        HidStatus {
            connected: s.connected.load(Ordering::Acquire),
            device: s.device.lock().clone(),
            generation: s.generation.load(Ordering::Acquire),
            received: s.received.load(Ordering::Relaxed),
            dropped: s.dropped.load(Ordering::Relaxed),
            dropped_writes: s.dropped_writes.load(Ordering::Relaxed),
            write_errors: s.write_errors.load(Ordering::Relaxed),
            error: s.error.lock().clone(),
        }
    }

    /// Send `last` (queued behind everything already queued) and stop the thread.
    pub fn shutdown(mut self, last: Vec<OutReport>) {
        for r in last {
            // The queue may be full of stale feedback; a shutdown report is worth waiting for.
            let _ = self.cmd.send_timeout(Cmd::Write(r), Duration::from_millis(200));
        }
        self.stop();
    }

    fn stop(&mut self) {
        let _ = self.cmd.send_timeout(Cmd::Shutdown, Duration::from_millis(500));
        if let Some(t) = self.thread.take() {
            if t.join().is_err() {
                log::error!("the HID thread panicked");
            }
        }
    }
}

impl Drop for HidManager {
    fn drop(&mut self) {
        self.stop();
    }
}

struct Worker {
    backend: Arc<dyn HidBackend>,
    matcher: DeviceMatch,
    opts: ManagerOptions,
    shared: Arc<Shared>,
    cmd: Receiver<Cmd>,
    reports: Sender<Vec<u8>>,
}

enum Flow {
    Continue,
    Stop,
}

impl Worker {
    fn set_error(&self, e: Option<String>) {
        *self.shared.error.lock() = e;
    }

    fn run(mut self) {
        let mut handle: Option<Box<dyn crate::backend::HidHandle>> = None;
        let mut next_scan = Instant::now();
        let mut buf = vec![0u8; MAX_REPORT];
        loop {
            // Commands first: they are cheap and keep writes and shutdown prompt.
            loop {
                match self.cmd.try_recv() {
                    Ok(cmd) => match self.apply(cmd, &mut handle) {
                        Flow::Stop => return self.disconnect(&mut handle),
                        Flow::Continue => {
                            if handle.is_none() {
                                next_scan = Instant::now();
                            }
                        }
                    },
                    Err(crossbeam_channel::TryRecvError::Empty) => break,
                    Err(crossbeam_channel::TryRecvError::Disconnected) => {
                        return self.disconnect(&mut handle);
                    }
                }
            }
            match handle.as_mut() {
                Some(h) => match h.read(&mut buf, self.opts.read_timeout_ms) {
                    Ok(0) => {}
                    Ok(n) => {
                        self.shared.received.fetch_add(1, Ordering::Relaxed);
                        let report = buf.get(..n.min(buf.len())).unwrap_or_default().to_vec();
                        if let Err(TrySendError::Full(_)) = self.reports.try_send(report) {
                            self.shared.dropped.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                    Err(e) => {
                        log::info!("HID device lost: {e}");
                        self.set_error(Some(format!("device disconnected: {e}")));
                        self.disconnect(&mut handle);
                        next_scan = Instant::now() + self.opts.rescan;
                    }
                },
                None => {
                    let now = Instant::now();
                    if now >= next_scan {
                        handle = self.try_connect();
                        next_scan = Instant::now() + self.opts.rescan;
                    } else {
                        let wait = (next_scan - now).min(Duration::from_millis(50));
                        match self.cmd.recv_timeout(wait) {
                            Ok(cmd) => {
                                if let Flow::Stop = self.apply(cmd, &mut handle) {
                                    return self.disconnect(&mut handle);
                                }
                                if handle.is_none() {
                                    next_scan = Instant::now();
                                }
                            }
                            Err(RecvTimeoutError::Timeout) => {}
                            Err(RecvTimeoutError::Disconnected) => return self.disconnect(&mut handle),
                        }
                    }
                }
            }
        }
    }

    fn apply(&mut self, cmd: Cmd, handle: &mut Option<Box<dyn crate::backend::HidHandle>>) -> Flow {
        match cmd {
            Cmd::Shutdown => return Flow::Stop,
            Cmd::SetMatcher(m) => {
                self.disconnect(handle);
                self.set_error(None);
                self.matcher = m;
            }
            Cmd::Write(r) => {
                if let Some(h) = handle.as_mut() {
                    if let Err(e) = h.write(&r) {
                        self.shared.write_errors.fetch_add(1, Ordering::Relaxed);
                        self.set_error(Some(format!("write failed: {e}")));
                    }
                }
            }
        }
        Flow::Continue
    }

    fn try_connect(&self) -> Option<Box<dyn crate::backend::HidHandle>> {
        if !self.matcher.is_specified() {
            return None;
        }
        let list = match self.backend.enumerate() {
            Ok(l) => l,
            Err(e) => {
                self.set_error(Some(format!("cannot list HID devices: {e}")));
                return None;
            }
        };
        let mut failure = None;
        for d in list.iter().filter(|d| self.matcher.matches(d)) {
            match self.backend.open(&d.path) {
                Ok(h) => {
                    log::info!("HID device connected: {}", d.label());
                    *self.shared.device.lock() = Some(d.clone());
                    self.shared.generation.fetch_add(1, Ordering::AcqRel);
                    self.shared.connected.store(true, Ordering::Release);
                    self.set_error(None);
                    return Some(h);
                }
                Err(e) => failure = Some(format!("cannot open {}: {e}", d.label())),
            }
        }
        if failure.is_some() {
            self.set_error(failure);
        }
        None
    }

    fn disconnect(&self, handle: &mut Option<Box<dyn crate::backend::HidHandle>>) {
        *handle = None;
        self.shared.connected.store(false, Ordering::Release);
        *self.shared.device.lock() = None;
    }
}
