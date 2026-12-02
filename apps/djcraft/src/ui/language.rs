//! Settings row for the interface language: follow the system, or one of the languages this
//! build has catalogs for. The choice runs `language.set`, which takes effect on the next frame.

use crate::app::DjCraftApp;
use djcraft_i18n::{tr, trf};
use egui::RichText;
use serde_json::json;

/// Grid row for the language picker.
pub fn rows(app: &mut DjCraftApp, ui: &mut egui::Ui) {
    let languages = djcraft_i18n::languages();
    let system = djcraft_i18n::system_language();
    let system_name = languages.iter().find(|(code, _)| *code == system).map_or(system, |(_, name)| *name);
    let auto = trf!("Automatic (system: {language})", language = system_name);
    let setting = app.config.language.clone();
    let shown = if setting.eq_ignore_ascii_case(djcraft_i18n::AUTO) {
        auto.clone()
    } else {
        languages
            .iter()
            .find(|(code, _)| code.eq_ignore_ascii_case(&setting))
            .map_or_else(|| setting.clone(), |(_, name)| (*name).to_string())
    };
    let mut chosen: Option<String> = None;
    ui.label(tr("Language"));
    ui.horizontal_wrapped(|ui| {
        let shown_name = shown.clone();
        let combo_a11y =
            egui::ComboBox::from_id_salt("language_picker").selected_text(shown).show_ui(ui, |ui| {
                let is_auto = setting.eq_ignore_ascii_case(djcraft_i18n::AUTO);
                if ui.selectable_label(is_auto, auto.as_str()).clicked() {
                    chosen = Some(djcraft_i18n::AUTO.to_string());
                }
                for (code, name) in &languages {
                    if ui.selectable_label(!is_auto && code.eq_ignore_ascii_case(&setting), *name).clicked() {
                        chosen = Some((*code).to_string());
                    }
                }
            });
        super::a11y::combo(&combo_a11y.response, tr("Language"), &shown_name);
        if languages.len() < 2 {
            ui.label(
                RichText::new(tr("This build has no translations; the interface is in English."))
                    .small()
                    .color(super::theme::tokens().dim),
            );
        }
    });
    ui.end_row();
    if let Some(language) = chosen {
        app.run("language.set", json!({"language": language}));
    }
}
