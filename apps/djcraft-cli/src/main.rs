#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unimplemented,
    clippy::todo,
    clippy::unreachable
)]
//! `djcraft-cli`: DjCraft without the window.
//!
//! Everything here goes through the same crates as the desktop app, so a track analysed or a
//! folder scanned from the command line shows up in the app's library, and the other way round.

mod automation;
mod stems;
mod timecode;

use clap::{Parser, Subcommand};
use djcraft_library::{Library, ScanEvent, Scanner, TrackQuery};
use parking_lot::Mutex;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

#[derive(Parser)]
#[command(
    name = "djcraft-cli",
    version = djcraft_library::build_info::VERSION,
    about = "Analyse tracks and manage the DjCraft library without the GUI"
)]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Detect tempo, beat grid, key, loudness gain and duration of audio files.
    Analyze {
        /// Audio files to analyse.
        #[arg(required = true)]
        files: Vec<PathBuf>,
        /// Print one JSON object per file instead of text.
        #[arg(long)]
        json: bool,
    },
    /// Add folders to the library, read tags and analyse new tracks.
    Scan {
        /// Folders to scan recursively.
        #[arg(required = true)]
        folders: Vec<PathBuf>,
        /// Library database (default: the desktop app's database).
        #[arg(long)]
        db: Option<PathBuf>,
        /// Only print the final summary.
        #[arg(long)]
        quiet: bool,
    },
    /// List or search tracks in the library.
    List {
        /// Words to search for in title, artist, album, genre and comment.
        #[arg(long, default_value = "")]
        search: String,
        /// Library database (default: the desktop app's database).
        #[arg(long)]
        db: Option<PathBuf>,
        /// Print a JSON array instead of text.
        #[arg(long)]
        json: bool,
        /// Maximum number of tracks.
        #[arg(long, default_value_t = 200)]
        limit: usize,
    },
    /// Print where DjCraft keeps its settings and library.
    Paths,
    /// Split a file into vocals, drums, bass and other WAV files (signal-processing
    /// approximation, not a trained separator).
    Stems {
        /// Audio file to separate.
        file: PathBuf,
        /// Folder for `<name>.<stem>.wav` (created if missing).
        #[arg(long)]
        out: PathBuf,
        /// Do not print progress.
        #[arg(long)]
        quiet: bool,
    },
    /// The DjCraft timecode signal (absolute and relative DVS control; docs/DVS.md).
    Timecode {
        #[command(subcommand)]
        action: timecode::TimecodeCmd,
    },
    /// List the registered commands (ids, labels, parameters).
    Commands {
        /// Print JSON instead of text.
        #[arg(long)]
        json: bool,
    },
    /// Run commands in a headless, offline session; prints one JSON line per command.
    Run {
        /// A command: `<id> {json params}`, e.g. `deck.play {"deck":1}`. Repeat for more.
        #[arg(long = "cmd", value_name = "COMMAND", required = true)]
        cmds: Vec<String>,
        /// Library database (default: a fresh in-memory library).
        #[arg(long)]
        library: Option<PathBuf>,
        /// Write the master to this WAV file while `session.advance` renders.
        #[arg(long)]
        render: Option<PathBuf>,
        /// Run the remaining commands after one fails.
        #[arg(long)]
        keep_going: bool,
        /// Confine reads to this folder (repeatable).
        #[arg(long = "automation-read-root", value_name = "DIR")]
        read_roots: Vec<PathBuf>,
        /// Confine writes to this folder (repeatable).
        #[arg(long = "automation-write-root", value_name = "DIR")]
        write_roots: Vec<PathBuf>,
    },
    /// Serve the commands as MCP tools on stdin/stdout (headless, offline, confined to the roots).
    Mcp {
        /// Folder the server may read from (required, repeatable).
        #[arg(long = "automation-read-root", value_name = "DIR")]
        read_roots: Vec<PathBuf>,
        /// Folder the server may write to (required, repeatable).
        #[arg(long = "automation-write-root", value_name = "DIR")]
        write_roots: Vec<PathBuf>,
        /// Library database (default: a fresh in-memory library).
        #[arg(long)]
        library: Option<PathBuf>,
    },
}

#[derive(Serialize)]
struct AnalysisOut {
    path: String,
    duration_secs: f64,
    sample_rate: u32,
    bpm: Option<f32>,
    bpm_confidence: f32,
    first_beat_secs: f64,
    key: Option<String>,
    camelot: Option<String>,
    gain_db: f32,
    /// Variable beat grid (then `bpm` is its dominant tempo); absent for a steady tempo.
    #[serde(skip_serializing_if = "Option::is_none")]
    tempo_map: Option<djcraft_analysis::TempoMap>,
}

#[derive(Serialize)]
struct TrackOut {
    id: i64,
    path: String,
    title: String,
    artist: String,
    bpm: Option<f32>,
    camelot: String,
    duration_secs: f64,
    analyzed: bool,
}

fn analyze(files: &[PathBuf], json: bool) -> Result<(), String> {
    let mut failed = 0usize;
    for file in files {
        match djcraft_analysis::analyze_file(file) {
            Ok(a) => {
                let out = AnalysisOut {
                    path: file.display().to_string(),
                    duration_secs: a.duration_secs,
                    sample_rate: a.sample_rate,
                    bpm: a.bpm,
                    bpm_confidence: a.bpm_confidence,
                    first_beat_secs: a.first_beat_secs,
                    key: a.key.map(|k| k.name()),
                    camelot: a.key.map(|k| k.camelot()),
                    gain_db: a.gain_db,
                    tempo_map: a.tempo_map.clone(),
                };
                if json {
                    println!("{}", serde_json::to_string(&out).map_err(|e| e.to_string())?);
                } else {
                    println!(
                        "{}\n  duration {:.1} s · {} Hz\n  tempo    {}\n  key      {}\n  gain     {:+.1} dB",
                        out.path,
                        out.duration_secs,
                        out.sample_rate,
                        match (out.bpm, &out.tempo_map) {
                            (Some(b), Some(m)) => {
                                format!("{b:.2} BPM (dominant; the tempo varies, {} grid anchors)", m.len())
                            }
                            (Some(b), None) => format!("{b:.2} BPM"),
                            (None, _) => "not detected".to_string(),
                        },
                        match (&out.key, &out.camelot) {
                            (Some(k), Some(c)) => format!("{k} ({c})"),
                            _ => "not detected".to_string(),
                        },
                        out.gain_db
                    );
                }
            }
            Err(e) => {
                failed += 1;
                eprintln!("{}: {e}", file.display());
            }
        }
    }
    if failed == 0 {
        Ok(())
    } else {
        Err(format!("{failed} of {} files could not be analysed", files.len()))
    }
}

fn open_library(db: Option<&Path>) -> Result<Library, String> {
    let path = db.map_or_else(djcraft_library::paths::library_db, Path::to_path_buf);
    Library::open(&path).map_err(|e| format!("cannot open library {}: {e}", path.display()))
}

fn scan(folders: &[PathBuf], db: Option<&Path>, quiet: bool) -> Result<(), String> {
    for folder in folders {
        if !folder.is_dir() {
            return Err(format!("{} is not a folder", folder.display()));
        }
    }
    let mut library = open_library(db)?;
    for folder in folders {
        library.add_root(folder).map_err(|e| e.to_string())?;
    }
    let library = Arc::new(Mutex::new(library));
    let (tx, rx) = crossbeam_channel::unbounded();
    let _scanner = Scanner::start(folders.to_vec(), library.clone(), tx)
        .map_err(|e| format!("could not start the scan: {e}"))?;
    let mut failures = 0usize;
    for event in rx.iter() {
        match event {
            ScanEvent::Indexed { count } if !quiet => println!("indexed {count} files"),
            ScanEvent::IndexDone { total, to_analyze } if !quiet => {
                println!("indexed {total} files, analysing {to_analyze}");
            }
            ScanEvent::Analyzed { done, total, .. } if !quiet => println!("analysed {done}/{total}"),
            ScanEvent::Failed { path, error } => {
                failures += 1;
                eprintln!("{path}: {error}");
            }
            ScanEvent::Finished { .. } => break,
            _ => {}
        }
    }
    let count = library.lock().track_count().map_err(|e| e.to_string())?;
    println!("library has {count} tracks ({failures} could not be analysed)");
    Ok(())
}

fn list(search: &str, db: Option<&Path>, json: bool, limit: usize) -> Result<(), String> {
    let library = open_library(db)?;
    let query = TrackQuery { text: search.to_string(), limit: limit.max(1), ..Default::default() };
    let rows = library.query(&query).map_err(|e| e.to_string())?;
    let out: Vec<TrackOut> = rows
        .iter()
        .map(|t| TrackOut {
            id: t.id,
            path: t.path.clone(),
            title: t.title.clone(),
            artist: t.artist.clone(),
            bpm: t.bpm,
            camelot: t.camelot(),
            duration_secs: t.duration_secs,
            analyzed: t.analyzed,
        })
        .collect();
    if json {
        println!("{}", serde_json::to_string_pretty(&out).map_err(|e| e.to_string())?);
    } else {
        for t in &out {
            println!(
                "{:>6}  {:>6}  {:>3}  {}{}",
                t.id,
                t.bpm.map_or_else(|| "-".to_string(), |b| format!("{b:.1}")),
                if t.camelot.is_empty() { "-" } else { &t.camelot },
                if t.artist.is_empty() { String::new() } else { format!("{} - ", t.artist) },
                t.title
            );
        }
        println!("{} tracks", out.len());
    }
    Ok(())
}

fn paths() {
    println!("config   {}", djcraft_library::paths::config_dir().display());
    println!("data     {}", djcraft_library::paths::data_dir().display());
    println!("library  {}", djcraft_library::paths::library_db().display());
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match &cli.command {
        Cmd::Analyze { files, json } => analyze(files, *json),
        Cmd::Scan { folders, db, quiet } => scan(folders, db.as_deref(), *quiet),
        Cmd::List { search, db, json, limit } => list(search, db.as_deref(), *json, *limit),
        Cmd::Paths => {
            paths();
            Ok(())
        }
        Cmd::Stems { file, out, quiet } => stems::run(file, out, *quiet).map(|_| ()),
        Cmd::Timecode { action } => timecode::run(action),
        Cmd::Commands { json } => automation::list(*json),
        Cmd::Run { cmds, library, render, keep_going, read_roots, write_roots } => {
            automation::run(automation::RunOptions {
                cmds: cmds.clone(),
                library: library.clone(),
                render: render.clone(),
                keep_going: *keep_going,
                read_roots: read_roots.clone(),
                write_roots: write_roots.clone(),
            })
        }
        Cmd::Mcp { read_roots, write_roots, library } => {
            automation::mcp(library.clone(), read_roots, write_roots)
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("djcraft-cli: {e}");
            ExitCode::FAILURE
        }
    }
}
