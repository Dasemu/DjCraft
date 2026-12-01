//! Library import UI: the "Import…" menu (Folders tab), background import threads and
//! M3U8 export. All heavy work runs off the UI thread; results arrive in the status bar.

use crate::app::DjCraftApp;
use crossbeam_channel::{unbounded, Receiver, Sender};
use djcraft_library::import::{self, ImportKind, ImportReport};
use std::path::{Path, PathBuf};

/// Outcome sent from an import thread.
type Outcome = Result<ImportReport, String>;

/// Import state held by the browser.
pub struct ImportUi {
    tx: Sender<Outcome>,
    rx: Receiver<Outcome>,
    running: bool,
}

impl Default for ImportUi {
    fn default() -> Self {
        let (tx, rx) = unbounded();
        Self { tx, rx, running: false }
    }
}

impl ImportUi {
    /// Sender for imports started outside the menu (command line).
    pub fn sender(&self) -> Sender<Outcome> {
        self.tx.clone()
    }

    /// Mark an import as running (disables the menu until it finishes).
    pub fn mark_running(&mut self) {
        self.running = true;
    }
}

/// "Import…" menu button for the Folders tab.
pub fn menu(app: &mut DjCraftApp, ui: &mut egui::Ui) {
    let mut chosen: Option<(ImportKind, PathBuf)> = None;
    ui.add_enabled_ui(!app.browser_ui.import.running, |ui| {
        ui.menu_button("⬇ Import…", |ui| {
            for kind in
                [ImportKind::RekordboxXml, ImportKind::ItunesXml, ImportKind::SeratoFolder, ImportKind::M3u]
            {
                if ui.button(kind.label()).clicked() {
                    ui.close_menu();
                    let dialog = rfd::FileDialog::new().set_title(format!("Import {}", kind.label()));
                    let picked = match kind {
                        ImportKind::RekordboxXml | ImportKind::ItunesXml => {
                            dialog.add_filter("XML", &["xml"]).pick_file()
                        }
                        ImportKind::SeratoFolder => dialog.pick_folder(),
                        ImportKind::M3u => dialog.add_filter("Playlist", &["m3u", "m3u8"]).pick_file(),
                    };
                    if let Some(p) = picked {
                        chosen = Some((kind, p));
                    }
                }
            }
        })
        .response
        .on_hover_text("Import tracks, playlists, cues and beat grids from other software");
    });
    if let Some((kind, path)) = chosen {
        start(app, kind, path);
    }
}

/// Start an import on a background thread.
pub fn start(app: &mut DjCraftApp, kind: ImportKind, path: PathBuf) {
    if app.browser_ui.import.running {
        app.set_status("An import is already running");
        return;
    }
    app.browser_ui.import.running = true;
    app.set_status(format!("Importing {}…", kind.label()));
    let lib = app.library.clone();
    let tx = app.browser_ui.import.tx.clone();
    let spawned = std::thread::Builder::new().name("djcraft-import".into()).spawn(move || {
        let outcome = import::run_import(&lib, kind, &path).map_err(|e| e.to_string());
        let _ = tx.send(outcome);
    });
    if let Err(e) = spawned {
        app.browser_ui.import.running = false;
        app.set_status(format!("Import failed to start: {e}"));
    }
}

/// Collect finished imports (call every frame).
pub fn poll(app: &mut DjCraftApp) {
    while let Ok(outcome) = app.browser_ui.import.rx.try_recv() {
        app.browser_ui.import.running = false;
        match outcome {
            Ok(report) => {
                app.set_status(report.summary());
                for p in report.missing_examples.iter().take(3) {
                    log::info!("import: missing file {p}");
                }
                app.browser.dirty = true;
                // Analyse the newly added tracks (imported BPM / key / grids are protected).
                app.start_analysis_only();
            }
            Err(e) => app.set_status(format!("Import failed: {e}")),
        }
    }
}

/// Ask for a destination and export a playlist's tracks.
pub fn export_dialog(app: &mut DjCraftApp, name: &str, rows: &[djcraft_library::TrackRow]) {
    let file_name = format!("{}.m3u8", sanitize(name));
    let Some(dest) = rfd::FileDialog::new()
        .set_title("Export playlist")
        .set_file_name(file_name)
        .add_filter("M3U8 playlist", &["m3u8"])
        .save_file()
    else {
        return;
    };
    match import::write_m3u8(name, rows, &dest) {
        Ok(()) => app.set_status(format!("Exported {} tracks to {}", rows.len(), short(&dest))),
        Err(e) => app.set_status(format!("Export failed: {e}")),
    }
}

/// Export a regular playlist.
pub fn export_playlist(app: &mut DjCraftApp, id: i64, name: &str) {
    let q = djcraft_library::TrackQuery {
        playlist: Some(id),
        sort: djcraft_library::SortBy::Added,
        limit: 1_000_000,
        ..Default::default()
    };
    let rows = app.library.lock().query(&q).unwrap_or_default();
    export_dialog(app, name, &rows);
}

fn short(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| p.display().to_string())
}

fn sanitize(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') { '_' } else { c })
        .collect();
    if s.trim().is_empty() {
        "playlist".into()
    } else {
        s
    }
}
