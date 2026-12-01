//! [`VideoPlayer`]: one deck's decoder thread. The UI tells it the deck's media time (from the
//! audio playhead, the master clock) as often as it likes; the thread decodes the picture for the
//! newest time it has seen and publishes it. It never blocks the caller: requests overwrite each
//! other (fast scrubbing drops the frames in between), the published frame is swapped under a
//! lock held only for a pointer copy, and while the playhead moves the thread decodes ahead in
//! the direction of travel into a bounded cache.

use crate::convert::fit_size;
use crate::decoder::{DecodeStats, FrameDecoder};
use crate::media::{Media, MediaInfo};
use crate::{Frame, VideoError};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// How a [`VideoPlayer`] decodes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlayerConfig {
    /// Frames are downscaled to fit this size (the output window's resolution).
    pub max_width: u32,
    /// See `max_width`.
    pub max_height: u32,
    /// Memory for decoded frames kept ahead of / behind the playhead.
    pub cache_bytes: usize,
}

impl Default for PlayerConfig {
    fn default() -> Self {
        PlayerConfig { max_width: 1920, max_height: 1080, cache_bytes: 160 << 20 }
    }
}

/// What the player knows about its file.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlayerStatus {
    /// Still reading the container index.
    pub opening: bool,
    /// The movie's description once opened.
    pub info: Option<MediaInfo>,
    /// Why no pictures can be shown (unsupported codec, unreadable file), or the last decode error.
    pub error: Option<String>,
    /// Decoding counters.
    pub stats: DecodeStats,
    /// How long the last picture took to produce, in milliseconds.
    pub last_decode_ms: f32,
}

struct Request {
    time: f64,
}

struct Output {
    frame: Option<Arc<Frame>>,
    serial: u64,
    status: PlayerStatus,
}

struct Shared {
    request: Mutex<Request>,
    wake: Condvar,
    request_serial: AtomicU64,
    output: Mutex<Output>,
    stop: AtomicBool,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Shared {
    fn requested_time(&self) -> f64 {
        lock(&self.request).time
    }

    fn set_status(&self, f: impl FnOnce(&mut PlayerStatus)) {
        f(&mut lock(&self.output).status);
    }
}

/// A deck's video decoder thread.
pub struct VideoPlayer {
    shared: Arc<Shared>,
}

impl std::fmt::Debug for VideoPlayer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VideoPlayer").finish_non_exhaustive()
    }
}

enum Source {
    Path(PathBuf),
    Media(Box<Media>),
}

impl VideoPlayer {
    /// Open `path` on a new thread and start following requests. Returns at once.
    pub fn open(path: PathBuf, config: PlayerConfig) -> std::io::Result<VideoPlayer> {
        Self::spawn(Source::Path(path), config)
    }

    /// Follow requests for an already opened movie.
    pub fn with_media(media: Media, config: PlayerConfig) -> std::io::Result<VideoPlayer> {
        Self::spawn(Source::Media(Box::new(media)), config)
    }

    fn spawn(source: Source, config: PlayerConfig) -> std::io::Result<VideoPlayer> {
        let shared = Arc::new(Shared {
            request: Mutex::new(Request { time: 0.0 }),
            wake: Condvar::new(),
            request_serial: AtomicU64::new(0),
            output: Mutex::new(Output {
                frame: None,
                serial: 0,
                status: PlayerStatus { opening: true, ..Default::default() },
            }),
            stop: AtomicBool::new(false),
        });
        let s = Arc::clone(&shared);
        std::thread::Builder::new().name("djcraft-video".into()).spawn(move || run(source, config, &s))?;
        Ok(VideoPlayer { shared })
    }

    /// Show the picture at `secs` of media time. Cheap; call it every UI frame.
    pub fn request(&self, secs: f64) {
        let secs = if secs.is_finite() { secs } else { 0.0 };
        {
            let mut r = lock(&self.shared.request);
            if r.time == secs {
                return;
            }
            r.time = secs;
            // Bumped under the request lock, so the thread cannot miss it between its check and
            // its wait.
            self.shared.request_serial.fetch_add(1, Ordering::AcqRel);
        }
        self.shared.wake.notify_one();
    }

    /// The newest decoded picture and a serial that changes whenever it does.
    pub fn latest(&self) -> Option<(u64, Arc<Frame>)> {
        let out = lock(&self.shared.output);
        out.frame.as_ref().map(|f| (out.serial, Arc::clone(f)))
    }

    /// The player's state.
    pub fn status(&self) -> PlayerStatus {
        lock(&self.shared.output).status.clone()
    }
}

impl Drop for VideoPlayer {
    fn drop(&mut self) {
        // The thread notices at its next poll (between coded samples) and exits; it is not joined
        // so that closing a deck never waits for a picture to finish decoding.
        self.shared.stop.store(true, Ordering::Release);
        self.shared.wake.notify_one();
    }
}

/// While the playhead moved this recently, the thread decodes ahead.
const MOVING_GRACE: Duration = Duration::from_millis(250);

fn run(source: Source, config: PlayerConfig, shared: &Shared) {
    let media = match source {
        Source::Media(m) => Ok(*m),
        Source::Path(p) => Media::open(&p),
    };
    let media = match media {
        Ok(m) => m,
        Err(e) => {
            let msg = match e {
                VideoError::NoVideoTrack => "this file has no pictures".to_string(),
                e => e.to_string(),
            };
            shared.set_status(|s| {
                s.opening = false;
                s.error = Some(msg);
            });
            return;
        }
    };
    let info = media.info().clone();
    shared.set_status(|s| {
        s.opening = false;
        s.error = info.unsupported.clone();
        s.info = Some(info.clone());
    });
    if info.unsupported.is_some() || media.is_empty() {
        return;
    }
    let (fw, fh) = fit_size(info.width.max(1), info.height.max(1), config.max_width, config.max_height);
    let frame_bytes = (fw as usize).saturating_mul(fh as usize).saturating_mul(4).max(1);
    let cap = (config.cache_bytes / frame_bytes).clamp(4, 120);
    let ahead = (cap / 3).max(2);
    let behind = cap.saturating_sub(2).max(2);
    let mut dec = FrameDecoder::new(media, config.max_width, config.max_height, cap);
    let last = dec.media().len().saturating_sub(1);

    let mut shown: Option<usize> = None;
    let mut last_time: Option<f64> = None;
    let mut forward = true;
    let mut moved_at: Option<Instant> = None;
    let mut seen_serial = u64::MAX;

    while !shared.stop.load(Ordering::Acquire) {
        let serial = shared.request_serial.load(Ordering::Acquire);
        let t = shared.requested_time();
        if serial != seen_serial {
            seen_serial = serial;
            if let Some(lt) = last_time {
                if (t - lt).abs() > 1e-4 {
                    forward = t > lt;
                    moved_at = Some(Instant::now());
                }
            }
            last_time = Some(t);
        }
        let target = dec.media().index_at(t);
        // The request stays on this picture while its time is inside [lo, hi).
        let span = |dec: &FrameDecoder, a: usize, b: usize| {
            let m = dec.media();
            let lo = if a == 0 { f64::NEG_INFINITY } else { m.time_of(a).unwrap_or(f64::NEG_INFINITY) };
            let hi = if b >= last { f64::INFINITY } else { m.time_of(b + 1).unwrap_or(f64::INFINITY) };
            (lo, hi)
        };
        if shown != Some(target) {
            let keep = if forward {
                target..=target.saturating_add(ahead).min(last)
            } else {
                target.saturating_sub(behind)..=target
            };
            let (lo, hi) = span(&dec, target, target);
            let started = Instant::now();
            let mut cancel =
                || shared.stop.load(Ordering::Acquire) || !(lo..hi).contains(&shared.requested_time());
            match dec.frame_keeping(target, keep, &mut cancel) {
                Ok(f) => {
                    let ms = started.elapsed().as_secs_f32() * 1000.0;
                    let stats = dec.stats();
                    let mut out = lock(&shared.output);
                    out.frame = Some(f);
                    out.serial = out.serial.wrapping_add(1);
                    out.status.stats = stats;
                    out.status.last_decode_ms = ms;
                    out.status.error = None;
                    drop(out);
                    shown = Some(target);
                }
                Err(VideoError::Cancelled) => {}
                Err(e) => {
                    log::debug!("video frame {target}: {e}");
                    shared.set_status(|s| s.error = Some(e.to_string()));
                    // Keep the previous picture; try again when the playhead reaches another one.
                    shown = Some(target);
                }
            }
            continue;
        }
        let moving = moved_at.is_some_and(|m| m.elapsed() < MOVING_GRACE);
        if moving {
            let next = if forward {
                (target + 1..=target.saturating_add(ahead).min(last)).find(|&i| !dec.is_cached(i))
            } else {
                (target.saturating_sub(behind)..target).rev().find(|&i| !dec.is_cached(i))
            };
            if let Some(n) = next {
                let (keep, (lo, hi)) = if forward {
                    (target..=n, span(&dec, target, n))
                } else {
                    (n.saturating_sub(behind)..=n, span(&dec, n, target))
                };
                let mut cancel =
                    || shared.stop.load(Ordering::Acquire) || !(lo..hi).contains(&shared.requested_time());
                match dec.frame_keeping(n, keep, &mut cancel) {
                    Ok(_) | Err(VideoError::Cancelled) => {}
                    Err(e) => {
                        log::debug!("video prefetch {n}: {e}");
                        // Do not spin on a picture that will not decode: wait for the next request.
                        moved_at = None;
                    }
                }
                continue;
            }
        }
        // Nothing to do: sleep until the next request (or briefly, to notice the end of motion).
        let guard = lock(&shared.request);
        if shared.request_serial.load(Ordering::Acquire) == seen_serial
            && !shared.stop.load(Ordering::Acquire)
        {
            let wait = if moving { Duration::from_millis(20) } else { Duration::from_millis(200) };
            let _ = shared.wake.wait_timeout(guard, wait);
        }
    }
}
