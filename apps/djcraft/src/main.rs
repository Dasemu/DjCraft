#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unimplemented,
    clippy::todo,
    clippy::unreachable
)]
//! DjCraft — open-source DJ software.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

// Accessibility: the tree as JSON (`ui.accessibility_tree`) and its tests.
#[cfg(test)]
mod a11y_tests;
mod a11y_tree;
mod app;
#[cfg(test)]
mod command_coverage;
#[cfg(test)]
mod control_tests;
// Translations: the English key list for craft-i18n (`i18n/en/djcraft.tsv`).
#[cfg(test)]
mod i18n_keys;
mod keyboard;
mod layout_commands; // Layout: interface scale, deck sections, window size
#[cfg(test)]
mod layout_tests;
mod midi_feedback;
mod performance;
mod themes;
mod ui;
mod ui_commands;
mod video;
mod window_commands;

// Session modules the window code uses by their old paths (`crate::config::…`).
use djcraft_session::{automix, config, plugins, stems};

/// Command-line options.
#[derive(Debug, Default, Clone)]
pub struct CliArgs {
    /// Audio files to load into decks A, B, C, D in order.
    pub files: Vec<std::path::PathBuf>,
    /// Folders to add to the library and scan at startup.
    pub add_folders: Vec<std::path::PathBuf>,
    /// Library imports requested on the command line, in order.
    pub imports: Vec<(djcraft_library::import::ImportKind, std::path::PathBuf)>,
    /// `--control PORT`: serve the control channel on 127.0.0.1 (off by default).
    pub control_port: Option<u16>,
    /// `--automation-read-root DIR` (repeatable): folders the control channel may read.
    pub read_roots: Vec<std::path::PathBuf>,
    /// `--automation-write-root DIR` (repeatable): folders the control channel may write.
    pub write_roots: Vec<std::path::PathBuf>,
}

fn parse_args() -> CliArgs {
    let mut out = CliArgs::default();
    let mut args = std::env::args_os().skip(1);
    while let Some(a) = args.next() {
        let s = a.to_string_lossy();
        match s.as_ref() {
            "-h" | "--help" => {
                djcraft_i18n::set_language(djcraft_i18n::AUTO).ok();
                println!(
                    "{}",
                    djcraft_i18n::trf!(
                        "DjCraft {version}\n\nUsage: djcraft [OPTIONS] [FILES...]\n\n  FILES               audio files to load into decks A, B, C, D\n  --add-folder <DIR>  add a folder to the library and scan it\n  --import-rekordbox <XML>  import a Rekordbox XML export\n  --import-itunes <XML>     import an iTunes / Apple Music Library.xml\n  --import-m3u <FILE>       import an M3U / M3U8 playlist\n  --import-serato <DIR>     import Serato crates (_Serato_ folder or its drive)\n  --control <PORT>    serve the JSON control channel on 127.0.0.1 (0 = any free port)\n  --automation-read-root <DIR>   folder the control channel may read (repeatable)\n  --automation-write-root <DIR>  folder the control channel may write (repeatable)\n  -h, --help          show this help\n  -V, --version       show version",
                        version = env!("CARGO_PKG_VERSION")
                    )
                );
                std::process::exit(0);
            }
            "-V" | "--version" => {
                println!("djcraft {}", djcraft_library::build_info::describe());
                std::process::exit(0);
            }
            "--control" => match args.next().and_then(|p| p.to_string_lossy().parse::<u16>().ok()) {
                Some(port) => out.control_port = Some(port),
                None => {
                    eprintln!(
                        "djcraft: {}",
                        djcraft_i18n::tr("--control needs a port number (0 = any free port)")
                    );
                    std::process::exit(2);
                }
            },
            "--automation-read-root" | "--automation-write-root" => match args.next() {
                Some(d) if s.as_ref() == "--automation-read-root" => out.read_roots.push(d.into()),
                Some(d) => out.write_roots.push(d.into()),
                None => {
                    eprintln!("djcraft: {}", djcraft_i18n::trf!("{option} needs a folder", option = s));
                    std::process::exit(2);
                }
            },
            "--add-folder" => {
                if let Some(d) = args.next() {
                    out.add_folders.push(d.into());
                }
            }
            "--import-rekordbox" | "--import-itunes" | "--import-m3u" | "--import-serato" => {
                use djcraft_library::import::ImportKind;
                let kind = match s.as_ref() {
                    "--import-rekordbox" => ImportKind::RekordboxXml,
                    "--import-itunes" => ImportKind::ItunesXml,
                    "--import-m3u" => ImportKind::M3u,
                    _ => ImportKind::SeratoFolder,
                };
                if let Some(p) = args.next() {
                    out.imports.push((kind, p.into()));
                }
            }
            _ => out.files.push(a.into()),
        }
    }
    out
}

fn main() -> eframe::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info,wgpu=warn,naga=warn"))
        .init();
    let cli = parse_args();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("DjCraft")
            .with_inner_size([1600.0, 920.0])
            .with_min_inner_size([ui::layout::MIN_WINDOW_W, ui::layout::MIN_WINDOW_H])
            .with_app_id(djcraft_library::paths::APP_ID),
        vsync: true,
        ..Default::default()
    };
    eframe::run_native("DjCraft", options, Box::new(move |cc| Ok(Box::new(app::DjCraftApp::new(cc, cli)))))
}
