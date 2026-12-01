//! Smart playlists in the Playlists sidebar tab, plus the rule editor window.

use super::{import, theme};
use crate::app::{DjCraftApp, SidebarTab};
use djcraft_library::{Field, Operator, Rule, SmartPlaylist, SortBy, TrackRow};
use egui::RichText;

/// Smart playlist state held by the browser.
#[derive(Default)]
pub struct SmartUi {
    /// Saved smart playlists.
    pub lists: Vec<SmartPlaylist>,
    /// Selected smart playlist (only effective while the Playlists tab shows "no playlist").
    pub selected: Option<i64>,
    editor: Option<Editor>,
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
        app.browser_ui.smart.selected
    } else {
        None
    }
}

/// Reload the list and, when one is selected, replace the browser rows with its tracks
/// (the search box still filters them). Called from `refresh_browser`.
pub fn refresh(app: &mut DjCraftApp) {
    if app.browser.query.playlist.is_some() {
        app.browser_ui.smart.selected = None;
    }
    let lib = app.session.library.lock();
    app.browser_ui.smart.lists = lib.smart_playlists().unwrap_or_default();
    let Some(id) = active_id(app) else { return };
    let Some(sp) = app.browser_ui.smart.lists.iter().find(|s| s.id == id) else {
        app.browser_ui.smart.selected = None;
        return;
    };
    let mut rows = lib.evaluate(sp).unwrap_or_default();
    let words: Vec<String> = app.browser.query.text.split_whitespace().map(|w| w.to_lowercase()).collect();
    if !words.is_empty() {
        rows.retain(|r| {
            let hay =
                format!("{} {} {} {} {}", r.title, r.artist, r.album, r.genre, r.comment).to_lowercase();
            words.iter().all(|w| hay.contains(w))
        });
    }
    app.session.browser.rows = rows;
}

/// Sidebar section listing the smart playlists (below the normal playlists).
pub fn section(app: &mut DjCraftApp, ui: &mut egui::Ui) {
    ui.separator();
    let lists = app.browser_ui.smart.lists.clone();
    let active = active_id(app);
    if lists.is_empty() {
        ui.label(RichText::new("No smart playlists").small().color(theme::tokens().dim));
    }
    for sp in lists {
        let r = ui.selectable_label(active == Some(sp.id), format!("{ICON} {}", sp.name));
        if r.clicked() {
            app.browser_ui.smart.selected = Some(sp.id);
            app.browser.query.playlist = None;
            app.browser.dirty = true;
        }
        r.context_menu(|ui| {
            if ui.button("Edit rules…").clicked() {
                app.browser_ui.smart.editor = Some(Editor { sp: sp.clone(), evaluated: None, count: 0 });
                ui.close_menu();
            }
            if ui.button("Export to M3U8…").clicked() {
                let rows: Vec<TrackRow> = app.library.lock().evaluate(&sp).unwrap_or_default();
                import::export_dialog(app, &sp.name, &rows);
                ui.close_menu();
            }
            if ui.button("Delete").clicked() {
                let _ = app.library.lock().delete_smart_playlist(sp.id);
                if app.browser_ui.smart.selected == Some(sp.id) {
                    app.browser_ui.smart.selected = None;
                }
                app.browser.dirty = true;
                ui.close_menu();
            }
        });
    }
    if ui.button(format!("{ICON} New smart playlist…")).clicked() {
        app.browser_ui.smart.editor =
            Some(Editor { sp: SmartPlaylist::new("New smart playlist"), evaluated: None, count: 0 });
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
    let title = if ed.sp.id == 0 { "New smart playlist" } else { "Edit smart playlist" };
    egui::Window::new(title).open(&mut open).collapsible(false).resizable(true).default_width(560.0).show(
        ctx,
        |ui| {
            ui.horizontal(|ui| {
                ui.label("Name");
                ui.add(egui::TextEdit::singleline(&mut ed.sp.name).desired_width(240.0));
            });
            ui.horizontal(|ui| {
                ui.label("Match");
                let label = if ed.sp.match_all { "all" } else { "any" };
                egui::ComboBox::from_id_salt("sp_match").selected_text(label).width(60.0).show_ui(ui, |ui| {
                    ui.selectable_value(&mut ed.sp.match_all, true, "all");
                    ui.selectable_value(&mut ed.sp.match_all, false, "any");
                });
                ui.label("of these rules");
            });
            ui.separator();
            let mut remove: Option<usize> = None;
            for (i, rule) in ed.sp.rules.iter_mut().enumerate() {
                ui.horizontal(|ui| rule_row(ui, i, rule, &mut remove));
            }
            if let Some(i) = remove {
                ed.sp.rules.remove(i);
            }
            if ui.button("+ Add rule").clicked() {
                ed.sp.rules.push(Rule::blank());
            }
            ui.separator();
            ui.horizontal(|ui| {
                ui.label("Sort");
                egui::ComboBox::from_id_salt("sp_sort").selected_text(ed.sp.sort.label()).width(90.0).show_ui(
                    ui,
                    |ui| {
                        for s in SortBy::ALL {
                            ui.selectable_value(&mut ed.sp.sort, s, s.label());
                        }
                    },
                );
                ui.checkbox(&mut ed.sp.descending, "descending");
                let mut limited = ed.sp.limit.is_some();
                if ui.checkbox(&mut limited, "limit to").changed() {
                    ed.sp.limit = if limited { Some(100) } else { None };
                }
                if let Some(l) = ed.sp.limit.as_mut() {
                    ui.add(egui::DragValue::new(l).range(1..=100_000).suffix(" tracks"));
                }
            });
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("{} tracks match", ed.count)).color(theme::tokens().dim));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let can_save = !ed.sp.name.trim().is_empty();
                    if ui.add_enabled(can_save, egui::Button::new("Save")).clicked() {
                        save = true;
                    }
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                });
            });
            ui.label(
                RichText::new("Incomplete rules are ignored. Days: Added/Last played use days ago; \"never\" works for Last played.")
                    .small()
                    .color(theme::tokens().dim),
            );
        },
    );
    if save {
        ed.sp.name = ed.sp.name.trim().to_string();
        let res = if ed.sp.id == 0 {
            app.library.lock().create_smart_playlist(&ed.sp).map(Some)
        } else {
            app.library.lock().update_smart_playlist(&ed.sp).map(|_| None)
        };
        match res {
            Ok(new_id) => {
                app.browser_ui.smart.selected = new_id.or(Some(ed.sp.id));
                app.browser.query.playlist = None;
                app.browser.tab = SidebarTab::Playlists;
                app.browser.dirty = true;
                return;
            }
            Err(e) => app.set_status(format!("Could not save smart playlist: {e}")),
        }
    }
    if open && !cancel && !save {
        app.browser_ui.smart.editor = Some(ed);
    } else if save {
        // Save failed: keep the editor open.
        app.browser_ui.smart.editor = Some(ed);
    }
}

fn rule_row(ui: &mut egui::Ui, i: usize, rule: &mut Rule, remove: &mut Option<usize>) {
    egui::ComboBox::from_id_salt(("sp_field", i)).selected_text(rule.field.label()).width(150.0).show_ui(
        ui,
        |ui| {
            for f in Field::ALL {
                ui.selectable_value(&mut rule.field, f, f.label());
            }
        },
    );
    let ops = rule.field.operators();
    if !ops.contains(&rule.op) {
        rule.op = ops.first().copied().unwrap_or(Operator::Is);
    }
    egui::ComboBox::from_id_salt(("sp_op", i)).selected_text(rule.op.label()).width(120.0).show_ui(
        ui,
        |ui| {
            for op in ops {
                ui.selectable_value(&mut rule.op, *op, op.label());
            }
        },
    );
    let hint = match rule.field {
        Field::Key => "8A or Am",
        Field::Analyzed => "yes / no",
        Field::LastPlayed => "days or never",
        Field::Duration => "seconds or m:ss",
        Field::Bpm | Field::Year | Field::Rating | Field::PlayCount | Field::Added => "number",
        _ => "text",
    };
    ui.add(egui::TextEdit::singleline(&mut rule.value).hint_text(hint).desired_width(110.0));
    if rule.op == Operator::Between {
        ui.label("and");
        ui.add(egui::TextEdit::singleline(&mut rule.value2).hint_text(hint).desired_width(90.0));
    }
    if ui.small_button("✕").on_hover_text("Remove rule").clicked() {
        *remove = Some(i);
    }
}
