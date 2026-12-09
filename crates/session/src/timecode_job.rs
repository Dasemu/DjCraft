//! Writing the DjCraft timecode file as a background job.
//!
//! The file can be 2.7 GB, so on a live session (the desktop app) it is written on its own thread:
//! [`start`], watch [`status`] (progress 0..1, then done, failed or cancelled with the reason),
//! [`cancel`]. One job runs at a time. The file is written under a temporary name next to the
//! target and renamed when complete, so a cancelled or failed job leaves nothing behind, and the
//! path goes through [`Session::access`] like every path a command takes.
//!
//! An **offline session** (the CLI's `run`, `mcp`, tests) does not return until the job is done,
//! so scripts stay deterministic, exactly as stem separation and library imports do there; its
//! `dvs.timecode.generate` returns the finished file's summary. A live session returns at once with
//! `{"started": true}` and the result arrives through `dvs.timecode.state` and the status line.

use crate::dvs::{self, GeneratedTimecode, TimecodeWrite};
use crate::registry::{always, opt, req, CommandSpec, Effect, ParamSpec, ParamType};
use crate::Session;
use crossbeam_channel::{unbounded, Receiver, Sender};
use djcraft_i18n::en;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;

/// Progress and cancellation shared with the writer thread.
#[derive(Default)]
struct Shared {
    /// Progress as `f32` bits (0..=1).
    progress: AtomicU32,
    cancel: AtomicBool,
}

impl Shared {
    fn progress(&self) -> f32 {
        f32::from_bits(self.progress.load(Ordering::Relaxed))
    }
}

/// How a finished job ended.
#[derive(Debug, Clone)]
pub enum Finished {
    /// The file was written.
    Done(GeneratedTimecode),
    /// Writing failed; nothing is left on disk.
    Failed(String),
    /// Cancelled by the user; nothing is left on disk.
    Cancelled,
}

type Outcome = Result<TimecodeWrite, String>;

/// The job being written.
#[derive(Debug, Clone)]
struct Running {
    path: PathBuf,
    minutes: f64,
    sample_rate: u32,
    bytes: u64,
}

/// What the session knows about timecode file jobs.
pub struct TimecodeJobs {
    shared: Arc<Shared>,
    tx: Sender<Outcome>,
    rx: Receiver<Outcome>,
    running: Option<Running>,
    /// The last job's request and how it ended.
    last: Option<(Running, Finished)>,
}

impl Default for TimecodeJobs {
    fn default() -> Self {
        let (tx, rx) = unbounded();
        Self { shared: Arc::new(Shared::default()), tx, rx, running: None, last: None }
    }
}

impl TimecodeJobs {
    /// A job is being written.
    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }
}

/// Start writing `minutes` of timecode at `sample_rate` to `path` (checked against the session's
/// file access first). Refused while a job runs. Offline sessions wait for the result.
pub fn start(s: &mut Session, path: &Path, minutes: f64, sample_rate: u32) -> Result<Value, String> {
    let wait = s.is_offline();
    begin(s, path, minutes, sample_rate, None, wait)
}

/// [`start`] with a choice of whether to wait for the result (`wait`) and, for the writer thread,
/// a `gate` to wait for (a message or its sender dropping) before it writes anything. Tests use
/// the gate to look at a job that has started but not run.
fn begin(
    s: &mut Session,
    path: &Path,
    minutes: f64,
    sample_rate: u32,
    gate: Option<Receiver<()>>,
    wait: bool,
) -> Result<Value, String> {
    if s.timecode_jobs.running.is_some() {
        return Err(en!("a timecode file is already being written; wait for it or cancel it first"));
    }
    dvs::check_timecode_request(minutes, sample_rate)?;
    let path = s.access.write(path)?;
    let bytes = dvs::timecode_file_bytes(minutes, sample_rate);
    let job = Running { path: path.clone(), minutes, sample_rate, bytes };
    let shared = Arc::new(Shared::default());
    s.timecode_jobs.shared = shared.clone();
    let tx = s.timecode_jobs.tx.clone();
    let work = move || {
        if let Some(g) = gate {
            let _ = g.recv();
        }
        let mut cancelled = |p: f64| {
            shared.progress.store((p as f32).clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
            !shared.cancel.load(Ordering::Relaxed)
        };
        let outcome = dvs::generate_timecode_with(&path, minutes, sample_rate, &mut cancelled);
        let _ = tx.send(outcome);
    };
    s.timecode_jobs.running = Some(job.clone());
    s.timecode_jobs.last = None;
    if wait {
        // Scripts wait: write on this thread and report the result as the command's answer.
        work();
        poll(s);
        return match s.timecode_jobs.last.as_ref().map(|(_, f)| f.clone()) {
            Some(Finished::Done(g)) => serde_json::to_value(g).map_err(|e| e.to_string()),
            Some(Finished::Failed(e)) => Err(e),
            _ => Err(en!("the timecode file was not written")),
        };
    }
    let spawned = std::thread::Builder::new().name("djcraft-timecode".into()).spawn(work);
    if let Err(e) = spawned {
        s.timecode_jobs.running = None;
        return Err(en!("could not start writing the file: {e}", e = e));
    }
    s.set_status(en!("Writing the timecode file…"));
    Ok(json!({
        "started": true,
        "path": job.path.display().to_string(),
        "minutes": minutes,
        "sample_rate": sample_rate,
        "estimated_bytes": bytes,
    }))
}

/// Ask the running job to stop. It removes its partial file and ends as cancelled; the answer says
/// whether there was a job to cancel.
pub fn cancel(s: &mut Session) -> Result<Value, String> {
    if s.timecode_jobs.running.is_none() {
        return Err(en!("no timecode file is being written"));
    }
    s.timecode_jobs.shared.cancel.store(true, Ordering::Relaxed);
    Ok(json!({"cancelling": true}))
}

/// Collect the finished job (called by [`Session::tick`]).
pub fn poll(s: &mut Session) {
    while let Ok(outcome) = s.timecode_jobs.rx.try_recv() {
        let Some(job) = s.timecode_jobs.running.take() else {
            continue;
        };
        let finished = match outcome {
            Ok(TimecodeWrite::Written(g)) => {
                s.set_status(en!("Timecode file written: {path}", path = g.path));
                Finished::Done(g)
            }
            Ok(TimecodeWrite::Cancelled) => {
                s.set_status(en!("Writing the timecode file was cancelled; nothing was saved"));
                Finished::Cancelled
            }
            Err(e) => {
                s.set_status(en!("The timecode file could not be written: {error}", error = e));
                Finished::Failed(e)
            }
        };
        s.timecode_jobs.last = Some((job, finished));
    }
}

/// The job as automation and the window see it: `state` is `idle`, `running`, `done`, `failed` or
/// `cancelled`; `progress` runs 0..1.
pub fn status(s: &Session) -> Value {
    let jobs = &s.timecode_jobs;
    if let Some(r) = &jobs.running {
        return json!({
            "state": "running",
            "progress": jobs.shared.progress(),
            "path": r.path.display().to_string(),
            "minutes": r.minutes,
            "sample_rate": r.sample_rate,
            "estimated_bytes": r.bytes,
        });
    }
    match &jobs.last {
        None => json!({"state": "idle", "progress": 0.0}),
        Some((r, f)) => {
            let (state, progress, error, result) = match f {
                Finished::Done(g) => {
                    ("done", 1.0, Value::Null, serde_json::to_value(g).unwrap_or(Value::Null))
                }
                Finished::Failed(e) => ("failed", jobs.shared.progress(), json!(e), Value::Null),
                Finished::Cancelled => ("cancelled", jobs.shared.progress(), Value::Null, Value::Null),
            };
            json!({
                "state": state,
                "progress": progress,
                "path": r.path.display().to_string(),
                "minutes": r.minutes,
                "sample_rate": r.sample_rate,
                "estimated_bytes": r.bytes,
                "error": error,
                "result": result,
            })
        }
    }
}

// ----------------------------------------------------------------------
// Commands
// ----------------------------------------------------------------------

const PATH: ParamSpec = req("path", ParamType::Path, "WAV file to write");
const MINUTES: ParamSpec = req("minutes", ParamType::Number { min: 0.01, max: 120.0 }, "length in minutes");
const RATE: ParamSpec =
    opt("sample_rate", ParamType::Int { min: 32_000, max: 192_000 }, "sample rate (default 44100)");

/// `dvs.timecode.generate`.
pub const GENERATE: CommandSpec<Session> = CommandSpec {
    id: "dvs.timecode.generate",
    label: "Generate timecode",
    help: "Write the DjCraft timecode signal (relative and absolute control) as a 16-bit stereo WAV \
           file to burn to CD, play from a media player or cut to vinyl. The file is written in the \
           background under a temporary name and renamed when complete, one at a time: the window \
           shows progress, and `dvs.timecode.state` and `dvs.timecode.cancel` do the same for \
           automation. An offline session (djcraft-cli run or mcp) waits and answers with the \
           finished file's summary.",
    params: &[PATH, MINUTES, RATE],
    effect: Effect::Files,
    enabled: always,
    run: |s, a| {
        let rate = a.opt_int("sample_rate").unwrap_or(44_100) as u32;
        start(s, &a.path("path")?, a.number("minutes")?, rate)
    },
};

/// `dvs.timecode.state`.
pub const STATE: CommandSpec<Session> = CommandSpec {
    id: "dvs.timecode.state",
    label: "Timecode file progress",
    help: "The timecode file job: `state` (idle, running, done, failed or cancelled), `progress` 0..1, \
           the file, its estimated size and, when it ended, the result or the error.",
    params: &[],
    effect: Effect::Query,
    enabled: always,
    run: |s, _| Ok(status(s)),
};

/// `dvs.timecode.cancel`.
pub const CANCEL: CommandSpec<Session> = CommandSpec {
    id: "dvs.timecode.cancel",
    label: "Cancel timecode file",
    help: "Stop writing the timecode file; the partial file is removed.",
    params: &[],
    effect: Effect::Changes,
    enabled: |s| {
        if s.timecode_jobs.is_running() {
            Ok(())
        } else {
            Err(en!("no timecode file is being written"))
        }
    },
    run: |s, _| cancel(s),
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FileAccess, LibraryLocation, SessionOptions};
    use djcraft_dsp::timecode::{TimecodeConfig, TimecodeDecoder, TimecodeFormat};
    use std::time::Duration;

    /// A session whose commands run as in the window: jobs run on their own thread (the test
    /// opens an offline session, then clears the flag the job checks).
    fn session() -> Session {
        let mut opts = SessionOptions::headless(LibraryLocation::Memory, FileAccess::Unconfined);
        let dir = std::env::temp_dir().join("djcraft-session-tests");
        opts.paths = crate::Paths { config_dir: dir.join("config"), data_dir: dir.join("data") };
        Session::open(opts).unwrap()
    }

    /// Wait (without assuming how long it takes) until the job has finished and was collected.
    fn finish(s: &mut Session) {
        for _ in 0..2000 {
            s.tick();
            if !s.timecode_jobs.is_running() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the timecode job did not finish");
    }

    #[test]
    fn an_offline_session_waits_and_the_decoder_locks_onto_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("tc.wav");
        let mut s = session();
        let out = start(&mut s, &file, 0.05, 48_000).unwrap();
        assert_eq!(out["frames"], 48_000 * 3);
        assert_eq!(status(&s)["state"], "done");
        assert_eq!(status(&s)["progress"], 1.0);
        assert!(!partial_exists(&file), "the temporary file is gone");
        let mut reader = hound::WavReader::open(&file).unwrap();
        let samples: Vec<f32> = reader.samples::<i16>().map(|v| f32::from(v.unwrap()) / 32768.0).collect();
        let cfg = TimecodeConfig { format: TimecodeFormat::DjCraft, ..Default::default() };
        let mut d = TimecodeDecoder::new(48_000, cfg);
        d.process(&samples[48_000..]); // from 1 s on, as after a needle drop
        let pos = d.position_secs().expect("locked");
        assert!((pos - 3.0).abs() < 0.001, "decoded {pos} s at the end of a 3 s file");
    }

    fn partial_exists(file: &Path) -> bool {
        dvs::partial_path(file).exists()
    }

    /// Run a job on its own thread, held until the test lets it go.
    fn start_held(s: &mut Session, file: &Path, minutes: f64) -> crossbeam_channel::Sender<()> {
        let (tx, rx) = crossbeam_channel::bounded(1);
        // The window's behaviour: the job runs on its own thread and the command returns.
        begin(s, file, minutes, 44_100, Some(rx), false).unwrap();
        tx
    }

    #[test]
    fn a_second_start_is_refused_while_one_runs_and_allowed_after() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = session();
        let gate = start_held(&mut s, &dir.path().join("a.wav"), 0.05);
        assert_eq!(status(&s)["state"], "running");
        let err = start(&mut s, &dir.path().join("b.wav"), 0.05, 44_100).unwrap_err();
        assert!(err.contains("already"), "{err}");
        assert!(!dir.path().join("b.wav").exists());
        drop(gate);
        finish(&mut s);
        assert_eq!(status(&s)["state"], "done");
        assert!(dir.path().join("a.wav").exists());
        // Nothing runs now: a new job starts.
        start(&mut s, &dir.path().join("b.wav"), 0.02, 44_100).unwrap();
        assert!(dir.path().join("b.wav").exists());
    }

    #[test]
    fn cancel_leaves_no_file_not_even_a_partial_one() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("tc.wav");
        let mut s = session();
        let gate = start_held(&mut s, &file, 1.0);
        cancel(&mut s).unwrap();
        drop(gate); // the job now runs, sees the request at its first check and stops
        finish(&mut s);
        assert_eq!(status(&s)["state"], "cancelled");
        assert!(!file.exists() && !partial_exists(&file));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0, "the folder is as it was");
        assert!(cancel(&mut s).is_err(), "nothing left to cancel");
    }

    #[test]
    fn a_failed_job_reports_the_reason_and_leaves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("missing-folder").join("tc.wav");
        let mut s = session();
        let err = start(&mut s, &file, 0.02, 44_100).unwrap_err();
        assert!(err.contains("does not exist"), "{err}");
        assert_eq!(status(&s)["state"], "failed");
        assert_eq!(status(&s)["error"], json!(err));
        // An existing file is kept when a later write fails or is cancelled.
        let keep = dir.path().join("keep.wav");
        std::fs::write(&keep, b"old").unwrap();
        let mut stop = |_: f64| false;
        let r = dvs::generate_timecode_with(&keep, 0.02, 44_100, &mut stop).unwrap();
        assert!(matches!(r, dvs::TimecodeWrite::Cancelled));
        assert_eq!(std::fs::read(&keep).unwrap(), b"old");
        assert!(!partial_exists(&keep));
    }

    #[test]
    fn progress_only_moves_forward_and_ends_at_one() {
        let dir = tempfile::tempdir().unwrap();
        let mut seen = Vec::new();
        let mut record = |p: f64| {
            seen.push(p);
            true
        };
        dvs::generate_timecode_with(&dir.path().join("p.wav"), 0.1, 32_000, &mut record).unwrap();
        assert!(seen.len() >= 5, "reported about once per second of audio: {seen:?}");
        assert!(seen.windows(2).all(|w| w[0] <= w[1]), "{seen:?}");
        assert_eq!(seen.last().copied(), Some(1.0));
        assert!(seen.first().copied().is_some_and(|p| p == 0.0));
    }

    #[test]
    fn requests_are_checked_before_anything_is_written() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = session();
        assert!(start(&mut s, &dir.path().join("a.wav"), 500.0, 44_100).is_err());
        assert!(start(&mut s, &dir.path().join("a.wav"), 1.0, 8_000).is_err());
        // 120 minutes at 192 kHz is more than a WAV file can hold.
        let err = start(&mut s, &dir.path().join("a.wav"), 120.0, 192_000).unwrap_err();
        assert!(err.contains("4 GiB"), "{err}");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        assert!(dvs::timecode_file_bytes(30.0, 44_100) > 300_000_000);
        assert_eq!(dvs::format_bytes(1_270_000_000), "1.27 GB");
    }
}
