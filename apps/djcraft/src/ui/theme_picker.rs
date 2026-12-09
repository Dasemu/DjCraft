//! Settings rows for the colour theme: picker, open the themes folder, export the current theme.

use super::theme;
use crate::app::DjCraftApp;
use djcraft_i18n::{tr, trf, trnf};
use egui::RichText;
use serde_json::json;

/// Grid rows for the theme controls.
pub fn rows(app: &mut DjCraftApp, ui: &mut egui::Ui) {
    let mut run: Vec<(&'static str, serde_json::Value)> = Vec::new();
    ui.label(tr("Theme"));
    ui.horizontal_wrapped(|ui| {
        let current = app.themes.current();
        let choices: Vec<(String, String)> = app
            .themes
            .entries()
            .iter()
            .map(|e| {
                (
                    e.id.clone(),
                    if e.user { trf!("{name} (file)", name = e.name) } else { tr(&e.name).to_string() },
                )
            })
            .collect();
        let combo_a11y = egui::ComboBox::from_id_salt("theme_picker")
            .selected_text(if current.user { current.name.as_str() } else { tr(&current.name) })
            .show_ui(ui, |ui| {
                for (id, label) in choices {
                    if ui.selectable_label(id == app.themes.selected_id(), label).clicked() {
                        run.push(("ui.theme.set", json!({"id": id})));
                    }
                }
            });
        super::a11y::combo(
            &combo_a11y.response,
            tr("Theme"),
            if current.user { current.name.as_str() } else { tr(&current.name) },
        );
        if ui
            .button(tr("Open themes folder"))
            .on_hover_text(tr("Theme files (*.toml) in this folder appear in the list and reload when saved"))
            .clicked()
        {
            run.push(("ui.theme.open_folder", json!({})));
        }
        if ui
            .button(tr("Export current theme…"))
            .on_hover_text(tr("Write the selected theme, in full, as a TOML file to edit"))
            .clicked()
        {
            let mut dialog =
                rfd::FileDialog::new().add_filter(tr("Theme file"), &["toml"]).set_file_name("my-theme.toml");
            if app.themes.dir().is_dir() {
                dialog = dialog.set_directory(app.themes.dir());
            }
            if let Some(path) = dialog.save_file() {
                run.push(("ui.theme.export", json!({"path": super::dispatch::path_arg(&path)})));
            }
        }
    });
    ui.end_row();
    let misses = super::theme_contrast::failures(&app.themes.current().tokens);
    if !misses.is_empty() {
        ui.label("");
        let list: Vec<String> = misses
            .iter()
            .map(|c| {
                trf!(
                    "{pair}: {ratio}:1 (needs {min}:1)",
                    pair = c.what,
                    ratio = format!("{:.1}", c.ratio),
                    min = format!("{:.1}", c.min)
                )
            })
            .collect();
        ui.label(
            RichText::new(trnf!(
                misses.len(),
                "{n} colour pair is below the readability minimum",
                "{n} colour pairs are below the readability minimum"
            ))
            .small()
            .color(theme::tokens().warn),
        )
        .on_hover_text(list.join("\n"));
        ui.end_row();
    }
    for (file, reason) in app.themes.problems() {
        ui.label("");
        ui.label(RichText::new(format!("{file}: {reason}")).small().color(theme::tokens().bad));
        ui.end_row();
    }
    for (id, params) in run {
        app.run(id, params);
    }
}
