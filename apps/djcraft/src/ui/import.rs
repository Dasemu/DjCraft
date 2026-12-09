//! Library import and playlist export UI: the "Import…" menu (Folders tab) and the M3U8 export
//! dialog. The work is the `library.import` and `library.export` commands (imports run in the
//! background of a live session and report in the status line).

use crate::app::DjCraftApp;
use djcraft_i18n::{tr, trf};
use djcraft_library::import::ImportKind;
use serde_json::json;

/// "Import…" menu button for the Folders tab.
pub fn menu(app: &mut DjCraftApp, ui: &mut egui::Ui) {
    let mut chosen: Option<(ImportKind, std::path::PathBuf)> = None;
    ui.menu_button(tr("⬇ Import…"), |ui| {
        for kind in
            [ImportKind::RekordboxXml, ImportKind::ItunesXml, ImportKind::SeratoFolder, ImportKind::M3u]
        {
            if ui.button(tr(kind.label())).clicked() {
                ui.close_menu();
                let dialog =
                    rfd::FileDialog::new().set_title(trf!("Import {source}", source = tr(kind.label())));
                let picked = match kind {
                    ImportKind::RekordboxXml | ImportKind::ItunesXml => {
                        dialog.add_filter("XML", &["xml"]).pick_file()
                    }
                    ImportKind::SeratoFolder => dialog.pick_folder(),
                    ImportKind::M3u => dialog.add_filter(tr("Playlist"), &["m3u", "m3u8"]).pick_file(),
                };
                if let Some(p) = picked {
                    chosen = Some((kind, p));
                }
            }
        }
    })
    .response
    .on_hover_text(tr("Import tracks, playlists, cues and beat grids from other software"));
    if let Some((kind, path)) = chosen {
        let kind = match kind {
            ImportKind::RekordboxXml => "rekordbox",
            ImportKind::ItunesXml => "itunes",
            ImportKind::M3u => "m3u",
            ImportKind::SeratoFolder => "serato",
        };
        app.run("library.import", json!({"kind": kind, "path": super::dispatch::path_arg(&path)}));
    }
}

/// Ask for a destination and export a playlist: `which` is `{"playlist": id}` or `{"smart": id}`.
pub fn export_dialog(app: &mut DjCraftApp, name: &str, which: serde_json::Value) {
    let file_name = format!("{}.m3u8", sanitize(name));
    let Some(dest) = rfd::FileDialog::new()
        .set_title(tr("Export playlist"))
        .set_file_name(file_name)
        .add_filter(tr("M3U8 playlist"), &["m3u8"])
        .save_file()
    else {
        return;
    };
    let mut params = which;
    if let Some(o) = params.as_object_mut() {
        o.insert("path".into(), json!(super::dispatch::path_arg(&dest)));
    }
    app.run("library.export", params);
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
