//! Library imports on a live session: they run one after another on a background thread, so the
//! window stays responsive, and report in the status line when they finish. An offline session
//! (CLI, MCP) imports inside the command instead and returns the report.

use crate::Session;
use crossbeam_channel::{unbounded, Receiver, Sender};
use djcraft_i18n::en;
use djcraft_library::import::{self, ImportKind, ImportReport};
use std::collections::VecDeque;
use std::path::PathBuf;

type Outcome = Result<ImportReport, String>;

/// Background import state of a session.
pub struct ImportJobs {
    tx: Sender<Outcome>,
    rx: Receiver<Outcome>,
    waiting: VecDeque<(ImportKind, PathBuf)>,
    /// An import thread is running.
    pub running: bool,
}

impl Default for ImportJobs {
    fn default() -> Self {
        let (tx, rx) = unbounded();
        Self { tx, rx, waiting: VecDeque::new(), running: false }
    }
}

impl ImportJobs {
    /// Imports started and not yet finished (the running one and those waiting).
    pub fn pending(&self) -> usize {
        self.waiting.len() + usize::from(self.running)
    }
}

/// Queue an import (the path has been checked by the caller). Returns how many imports are
/// pending, this one included.
pub fn start(s: &mut Session, kind: ImportKind, path: PathBuf) -> usize {
    s.imports.waiting.push_back((kind, path));
    if !s.imports.running {
        spawn_next(s);
    }
    s.imports.pending()
}

fn spawn_next(s: &mut Session) {
    let Some((kind, path)) = s.imports.waiting.pop_front() else {
        return;
    };
    s.set_status(en!("Importing {label}…", label = kind.label()));
    let lib = s.library.clone();
    let tx = s.imports.tx.clone();
    let spawned = std::thread::Builder::new().name("djcraft-import".into()).spawn(move || {
        let outcome = import::run_import(&lib, kind, &path).map_err(|e| format!("{}: {e}", path.display()));
        let _ = tx.send(outcome);
    });
    match spawned {
        Ok(_) => s.imports.running = true,
        Err(e) => s.set_status(en!("Import failed to start: {e}", e = e)),
    }
}

/// Collect a finished import and start the next one (called by [`Session::tick`]).
pub fn poll(s: &mut Session) {
    while let Ok(outcome) = s.imports.rx.try_recv() {
        s.imports.running = false;
        match outcome {
            Ok(report) => {
                s.set_status(report.summary());
                for p in report.missing_examples.iter().take(3) {
                    log::info!("import: missing file {p}");
                }
                s.browser.dirty = true;
                // Analyse the newly added tracks (imported BPM / key / grids are protected).
                s.start_analysis_only();
            }
            Err(e) => {
                s.set_status(en!("Import failed: {e}", e = e));
                // One failure ends the rest of the queue, as an operator would expect.
                s.imports.waiting.clear();
            }
        }
        spawn_next(s);
    }
}
