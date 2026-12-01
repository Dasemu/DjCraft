//! DjCraft — open-source DJ software.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod automix;
mod broadcast;
mod config;
mod dvs;
mod keyboard;
mod loader;
mod midi_feedback;
mod performance;
mod plugins;
mod queue_ctl;
mod ui;

/// Command-line options.
#[derive(Debug, Default, Clone)]
pub struct CliArgs {
    /// Audio files to load into decks A, B, C, D in order.
    pub files: Vec<std::path::PathBuf>,
    /// Folders to add to the library and scan at startup.
    pub add_folders: Vec<std::path::PathBuf>,
    /// Library imports requested on the command line, in order.
    pub imports: Vec<(djcraft_library::import::ImportKind, std::path::PathBuf)>,
}

fn parse_args() -> CliArgs {
    let mut out = CliArgs::default();
    let mut args = std::env::args_os().skip(1);
    while let Some(a) = args.next() {
        let s = a.to_string_lossy();
        match s.as_ref() {
            "-h" | "--help" => {
                println!(
                    "DjCraft {}\n\nUsage: djcraft [OPTIONS] [FILES...]\n\n  FILES               audio files to load into decks A, B, C, D\n  --add-folder <DIR>  add a folder to the library and scan it\n  --import-rekordbox <XML>  import a Rekordbox XML export\n  --import-itunes <XML>     import an iTunes / Apple Music Library.xml\n  --import-m3u <FILE>       import an M3U / M3U8 playlist\n  --import-serato <DIR>     import Serato crates (_Serato_ folder or its drive)\n  -h, --help          show this help\n  -V, --version       show version",
                    env!("CARGO_PKG_VERSION")
                );
                std::process::exit(0);
            }
            "-V" | "--version" => {
                println!("djcraft {}", djcraft_library::build_info::describe());
                std::process::exit(0);
            }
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
            .with_min_inner_size([1100.0, 680.0])
            .with_app_id(djcraft_library::paths::APP_ID),
        vsync: true,
        ..Default::default()
    };
    eframe::run_native("DjCraft", options, Box::new(move |cc| Ok(Box::new(app::DjCraftApp::new(cc, cli)))))
}
