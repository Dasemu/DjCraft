//! Smart playlists in the Playlists sidebar tab, plus the rule editor window.

use super::{import, theme};
use crate::app::{DjCraftApp, SidebarTab};
use djcraft_i18n::{en, tr, trf, trn};
use djcraft_library::{Field, Operator, Rule, SmartPlaylist};
use egui::RichText;
use serde_json::json;

/// The rule editor's state (the saved lists and the selection are the session's).
#[derive(Default)]
pub struct SmartUi {
    editor: Option<Editor>,
}

impl SmartUi {
    /// Closes the rule editor without saving (Escape).
    pub fn close_editor(&mut self) {
        self.editor = None;
    }
}

struct Editor {
    sp: SmartPlaylist,
    /// Definition the count was computed for.
    evaluated: Option<SmartPlaylist>,
    count: usize,
}

const ICON: &str = "⚡";

/// Is a smart playlist currently feeding the track table?
fn active_id(app: &DjCraftApp) -> Option<i64> {
    if app.browser.tab == SidebarTab::Playlists && app.browser.query.playlist.is_none() {
        app.browser.smart_selected
    } else {
        None
    }
}

/// Sidebar section listing the smart playlists (below the normal playlists).
pub fn section(app: &mut DjCraftApp, ui: &mut egui::Ui) {
    ui.separator();
    let lists = app.browser.smart_lists.clone();
    let active = active_id(app);
    if lists.is_empty() {
        ui.label(RichText::new(tr("No smart playlists")).small().color(theme::tokens().dim));
    }
    for sp in lists {
        let r = ui.selectable_label(active == Some(sp.id), format!("{ICON} {}", sp.name));
        if r.clicked() {
            app.run("library.filter", json!({"smart": sp.id}));
        }
        super::a11y::context_menu(ui, &r, &mut |ui| {
            if ui.button(tr("Edit rules…")).clicked() {
                app.browser_ui.smart.editor = Some(Editor { sp: sp.clone(), evaluated: None, count: 0 });
                ui.close_menu();
            }
            if ui.button(tr("Export to M3U8…")).clicked() {
                import::export_dialog(app, &sp.name, json!({"smart": sp.id}));
                ui.close_menu();
            }
            // Automix this list
            if ui.button(tr("Automix this smart playlist")).clicked() {
                app.run("automix.start_list", json!({"smart": sp.id}));
                ui.close_menu();
            }
            if ui.button(tr("Delete")).clicked() {
                app.run("library.smart.delete", json!({"id": sp.id}));
                ui.close_menu();
            }
        });
    }
    if ui.button(trf!("{icon} New smart playlist…", icon = ICON)).clicked() {
        app.browser_ui.smart.editor =
            Some(Editor { sp: SmartPlaylist::new(tr("New smart playlist")), evaluated: None, count: 0 });
    }
}

/// The rule editor window (call every frame).
pub fn editor_window(app: &mut DjCraftApp, ctx: &egui::Context) {
    let Some(mut ed) = app.browser_ui.smart.editor.take() else { return };
    if ed.evaluated.as_ref() != Some(&ed.sp) {
        ed.count = app.library.lock().evaluate(&ed.sp).map(|r| r.len()).unwrap_or(0);
        ed.evaluated = Some(ed.sp.clone());
    }
    let mut open = true;
    let mut save = false;
    let mut cancel = false;
    let title = if ed.sp.id == 0 { tr("New smart playlist") } else { tr("Edit smart playlist") };
    let mut entry: Option<egui::Response> = None;
    let shown = egui::Window::new(title).open(&mut open).collapsible(false).resizable(true).default_width(theme::tokens().dialog_w + 4.0 * theme::tokens().space_lg).show(
        ctx,
        |ui| {
            ui.horizontal(|ui| {
                ui.label(tr("Name"));
                let r = ui.add(egui::TextEdit::singleline(&mut ed.sp.name).desired_width(theme::tokens().field_md + 2.0 * theme::tokens().space_lg));
                super::a11y::name(&r, tr("Name"));
                entry = Some(r);
            });
            ui.horizontal(|ui| {
                ui.label(tr("Match"));
                let label = if ed.sp.match_all { "all" } else { "any" };
                let combo =
                    egui::ComboBox::from_id_salt("sp_match").selected_text(label).width(theme::tokens().col_md).show_ui(ui, |ui| {
                        ui.selectable_value(&mut ed.sp.match_all, true, tr("all"));
                        ui.selectable_value(&mut ed.sp.match_all, false, tr("any"));
                    });
                let value = if ed.sp.match_all { tr("all") } else { tr("any") };
                super::a11y::combo(&combo.response, tr("Match all or any of the rules"), value);
                ui.label(tr("of these rules"));
            });
            ui.separator();
            let mut remove: Option<usize> = None;
            for (i, rule) in ed.sp.rules.iter_mut().enumerate() {
                ui.horizontal(|ui| rule_row(ui, i, rule, &mut remove));
            }
            if let Some(i) = remove {
                ed.sp.rules.remove(i);
            }
            if ui.button(tr("+ Add rule")).clicked() {
                ed.sp.rules.push(Rule::blank());
            }
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(tr("Sort"));
                let combo = egui::ComboBox::from_id_salt("sp_sort").selected_text(tr(ed.sp.sort.label())).width(theme::tokens().combo_w).show_ui(
                    ui,
                    |ui| {
                        for s in djcraft_library::SortBy::ALL {
                            ui.selectable_value(&mut ed.sp.sort, s, tr(s.label()));
                        }
                    },
                );
                super::a11y::combo(&combo.response, tr("Sort"), tr(ed.sp.sort.label()));
                ui.checkbox(&mut ed.sp.descending, tr("descending"));
                let mut limited = ed.sp.limit.is_some();
                if ui.checkbox(&mut limited, tr("limit to")).changed() {
                    ed.sp.limit = if limited { Some(100) } else { None };
                }
                if let Some(l) = ed.sp.limit.as_mut() {
                    let r = ui.add(egui::DragValue::new(l).range(1..=100_000).suffix(tr(" tracks")));
                    super::a11y::name(&r, tr("Number of tracks"));
                }
            });
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(RichText::new(trn(ed.count as u64, "{n} track matches", "{n} tracks match")).color(theme::tokens().dim));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let can_save = !ed.sp.name.trim().is_empty();
                    if ui.add_enabled(can_save, egui::Button::new(tr("Save"))).clicked() {
                        save = true;
                    }
                    if ui.button(tr("Cancel")).clicked() {
                        cancel = true;
                    }
                });
            });
            ui.label(
                RichText::new(tr("Incomplete rules are ignored. Days: Added/Last played use days ago; \"never\" works for Last played."))
                    .small()
                    .color(theme::tokens().dim),
            );
        },
    );
    if let (Some(w), Some(e)) = (shown, entry) {
        app.view.a11y.window(super::a11y::Window::SmartPlaylist, w.response.rect, &e);
    }
    if save {
        ed.sp.name = ed.sp.name.trim().to_string();
        let mut params = json!({"name": ed.sp.name, "definition": ed.sp});
        if ed.sp.id != 0 {
            params["id"] = json!(ed.sp.id);
        }
        // A failure keeps the editor open, with the reason in the status line.
        match app.execute("library.smart.save", &params) {
            Ok(_) => return,
            Err(e) => app.set_status(en!("Could not save smart playlist: {e}", e = e)),
        }
    }
    if open && !cancel {
        app.browser_ui.smart.editor = Some(ed);
    }
}

fn rule_row(ui: &mut egui::Ui, i: usize, rule: &mut Rule, remove: &mut Option<usize>) {
    let combo = egui::ComboBox::from_id_salt(("sp_field", i))
        .selected_text(tr(rule.field.label()))
        .width(1.25 * theme::tokens().field_sm)
        .show_ui(ui, |ui| {
            for f in Field::ALL {
                ui.selectable_value(&mut rule.field, f, tr(f.label()));
            }
        });
    super::a11y::combo(&combo.response, &trf!("Rule {n} field", n = i + 1), tr(rule.field.label()));
    let ops = rule.field.operators();
    if !ops.contains(&rule.op) {
        rule.op = ops.first().copied().unwrap_or(Operator::Is);
    }
    let combo = egui::ComboBox::from_id_salt(("sp_op", i))
        .selected_text(tr(rule.op.label()))
        .width(theme::tokens().field_sm)
        .show_ui(ui, |ui| {
            for op in ops {
                ui.selectable_value(&mut rule.op, *op, tr(op.label()));
            }
        });
    super::a11y::combo(&combo.response, &trf!("Rule {n} comparison", n = i + 1), tr(rule.op.label()));
    let hint = match rule.field {
        Field::Key => tr("8A or Am"),
        Field::Analyzed => tr("yes / no"),
        Field::LastPlayed => tr("days or never"),
        Field::Duration => tr("seconds or m:ss"),
        Field::Bpm | Field::Year | Field::Rating | Field::PlayCount | Field::Added => tr("number"),
        _ => tr("text"),
    };
    let r = ui.add(
        egui::TextEdit::singleline(&mut rule.value)
            .hint_text(hint)
            .desired_width(theme::tokens().field_sm - theme::tokens().space_lg),
    );
    super::a11y::name(&r, &trf!("Rule {n} value ({hint})", n = i + 1, hint = hint));
    if rule.op == Operator::Between {
        ui.label(tr("and"));
        let r = ui.add(
            egui::TextEdit::singleline(&mut rule.value2)
                .hint_text(hint)
                .desired_width(theme::tokens().combo_w),
        );
        super::a11y::name(&r, &trf!("Rule {n} second value ({hint})", n = i + 1, hint = hint));
    }
    let r = ui.small_button("✕").on_hover_text(tr("Remove rule"));
    super::a11y::button(&r, &trf!("Remove rule {n}", n = i + 1));
    if r.clicked() {
        *remove = Some(i);
    }
}
