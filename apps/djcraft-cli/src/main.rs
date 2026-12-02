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
// Translations: the command-line tool's section of the English key list.
#[cfg(test)]
mod i18n_keys;
mod stems;
mod timecode;

use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};
use djcraft_i18n::{en, msg, tr, trf, trn, trnf};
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
    /// Which beat starts a bar (absent without a tempo); `source` says whether it is detected or
    /// only the default guess.
    #[serde(skip_serializing_if = "Option::is_none")]
    bars: Option<djcraft_analysis::BarInfo>,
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

/// Time of the first bar line of an analysis' grid.
fn first_downbeat(a: &djcraft_analysis::TrackAnalysis) -> f64 {
    a.grid().map(|g| g.first_downbeat_secs()).unwrap_or(0.0)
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
                    bars: a.bars,
                };
                if json {
                    println!("{}", serde_json::to_string(&out).map_err(|e| e.to_string())?);
                } else {
                    println!(
                        "{}",
                        trf!(
                            "{path}\n  duration {duration} s · {rate} Hz\n  tempo    {tempo}\n  bars     {bars}\n  key      {key}\n  gain     {gain} dB",
                            path = out.path,
                            duration = format!("{:.1}", out.duration_secs),
                            rate = out.sample_rate,
                            tempo = match (out.bpm, &out.tempo_map) {
                                (Some(b), Some(m)) => trnf!(
                                    m.len(),
                                    "{bpm} BPM (dominant; the tempo varies, {n} grid anchor)",
                                    "{bpm} BPM (dominant; the tempo varies, {n} grid anchors)",
                                    bpm = format!("{b:.2}")
                                ),
                                (Some(b), None) => format!("{b:.2} BPM"),
                                (None, _) => tr("not detected").to_string(),
                            },
                            bars = match &out.bars {
                                Some(b) if !b.is_guessed() => trf!(
                                    "{per} beats to the bar, first downbeat at {secs} s ({percent}% sure)",
                                    per = b.beats_per_bar,
                                    secs = format!("{:.3}", first_downbeat(&a)),
                                    percent = (b.confidence * 100.0).round() as u32
                                ),
                                Some(_) => tr("bar position guessed").to_string(),
                                None => tr("not detected").to_string(),
                            },
                            key = match (&out.key, &out.camelot) {
                                (Some(k), Some(c)) => format!("{k} ({c})"),
                                _ => tr("not detected").to_string(),
                            },
                            gain = format!("{:+.1}", out.gain_db)
                        )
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
        Err(en!("{failed} of {total} files could not be analysed", failed = failed, total = files.len()))
    }
}

fn open_library(db: Option<&Path>) -> Result<Library, String> {
    let path = db.map_or_else(djcraft_library::paths::library_db, Path::to_path_buf);
    Library::open(&path).map_err(|e| en!("cannot open library {path}: {e}", path = path.display(), e = e))
}

fn scan(folders: &[PathBuf], db: Option<&Path>, quiet: bool) -> Result<(), String> {
    for folder in folders {
        if !folder.is_dir() {
            return Err(en!("{path} is not a folder", path = folder.display()));
        }
    }
    let mut library = open_library(db)?;
    for folder in folders {
        library.add_root(folder).map_err(|e| e.to_string())?;
    }
    let library = Arc::new(Mutex::new(library));
    let (tx, rx) = crossbeam_channel::unbounded();
    let _scanner = Scanner::start(folders.to_vec(), library.clone(), tx)
        .map_err(|e| en!("could not start the scan: {e}", e = e))?;
    let mut failures = 0usize;
    for event in rx.iter() {
        match event {
            ScanEvent::Progress(p) if !quiet => {
                println!("{}", trn(p.seen as u64, "found {n} file", "found {n} files"))
            }
            ScanEvent::Root { path, online: false } => {
                eprintln!("{}", trf!("{path}: not available; its tracks are kept as they were", path = path));
            }
            ScanEvent::IndexDone { total, to_analyze, progress: p } if !quiet => {
                println!(
                    "{}",
                    trnf!(
                        total,
                        "indexed {n} file ({new} new, {updated} changed, {unchanged} unchanged, {missing} missing, {relinked} moved), analysing {analyse}",
                        "indexed {n} files ({new} new, {updated} changed, {unchanged} unchanged, {missing} missing, {relinked} moved), analysing {analyse}",
                        new = p.new,
                        updated = p.updated,
                        unchanged = p.unchanged,
                        missing = p.missing,
                        relinked = p.relinked,
                        analyse = to_analyze
                    )
                );
            }
            ScanEvent::Analyzed { done, total, .. } if !quiet => {
                println!("{}", trf!("analysed {done}/{total}", done = done, total = total))
            }
            ScanEvent::Failed { path, error } => {
                failures += 1;
                eprintln!("{path}: {error}");
            }
            ScanEvent::Finished { .. } => break,
            _ => {}
        }
    }
    let count = library.lock().track_count().map_err(|e| e.to_string())?;
    println!(
        "{}",
        trnf!(
            count,
            "library has {n} track ({failures} could not be analysed)",
            "library has {n} tracks ({failures} could not be analysed)",
            failures = failures
        )
    );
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
        println!("{}", trn(out.len() as u64, "{n} track", "{n} tracks"));
    }
    Ok(())
}

fn paths() {
    println!("{}", trf!("config   {path}", path = djcraft_library::paths::config_dir().display()));
    println!("{}", trf!("data     {path}", path = djcraft_library::paths::data_dir().display()));
    println!("{}", trf!("library  {path}", path = djcraft_library::paths::library_db().display()));
}

/// The command-line interface with its help text in the interface language: clap's derived
/// about and help strings are the English keys.
fn localized(mut cmd: clap::Command) -> clap::Command {
    if let Some(about) = cmd.get_about().map(ToString::to_string) {
        cmd = cmd.about(tr(&about).to_string());
    }
    if let Some(long) = cmd.get_long_about().map(ToString::to_string) {
        cmd = cmd.long_about(tr(&long).to_string());
    }
    cmd = cmd.mut_args(|arg| {
        let help = arg.get_help().map(ToString::to_string);
        let long = arg.get_long_help().map(ToString::to_string);
        let arg = match help {
            Some(h) => arg.help(tr(&h).to_string()),
            None => arg,
        };
        match long {
            Some(h) => arg.long_help(tr(&h).to_string()),
            None => arg,
        }
    });
    cmd.mut_subcommands(localized)
}

/// Every help text of the command line, in English: the keys [`localized`] looks up.
#[cfg(test)]
fn help_keys(cmd: &clap::Command, out: &mut Vec<String>) {
    out.extend(cmd.get_about().map(ToString::to_string));
    out.extend(cmd.get_long_about().map(ToString::to_string));
    for arg in cmd.get_arguments() {
        out.extend(arg.get_help().map(ToString::to_string));
        out.extend(arg.get_long_help().map(ToString::to_string));
    }
    for sub in cmd.get_subcommands() {
        help_keys(sub, out);
    }
}

fn main() -> ExitCode {
    // The interface language of the settings file (or the system's), for help and messages.
    djcraft_session::language::apply(
        &djcraft_session::AppConfig::load(&djcraft_session::Paths::detect()).language,
    );
    let matches = localized(Cli::command()).get_matches();
    let cli = match Cli::from_arg_matches(&matches) {
        Ok(cli) => cli,
        Err(e) => e.exit(),
    };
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
            eprintln!("djcraft-cli: {}", msg(&e));
            ExitCode::FAILURE
        }
    }
}
