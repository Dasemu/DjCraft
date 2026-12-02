//! Library folders in the window: the Folders tab of the library sidebar (each folder with its
//! track and missing counts and status, its subfolders, rescan and remove), the confirmation
//! before tracks are deleted, the empty library, and typed searches run at most every
//! [`SEARCH_PAUSE`] (the first key at once, the last one when the pause has passed).
//!
//! Every change goes through a registered command (`library.scan`, `library.filter`,
//! `library.root.remove`, `library.missing.remove`, `settings.set`); this file only keeps what
//! the window alone needs: which folders are expanded, the open confirmation, the typed search.

use super::a11y::{self, Named};
use super::theme;
use crate::app::DjCraftApp;
use djcraft_i18n::{tr, trf, trn};
use djcraft_session::library_folders::{FolderStatus, FolderView, CHECK_INTERVAL_RANGE};
use egui::RichText;
use serde_json::json;
use std::collections::HashSet;
use std::path::Path;
use std::time::{Duration, Instant};

/// Shortest time between two searches while typing (a big library re-reads its rows per search).
const SEARCH_PAUSE: Duration = Duration::from_millis(150);

/// What the confirmation window asks.
#[derive(Debug, Clone, PartialEq)]
enum Confirm {
    /// Remove a library folder: keep or remove its tracks.
    RemoveFolder { path: String, tracks: u64 },
    /// Delete the tracks whose file is missing (all, or under a folder).
    RemoveMissing { folder: Option<String>, count: u64 },
}

/// Window-only state of the library folders.
#[derive(Default)]
pub struct FoldersUi {
    /// Folders whose subfolders are shown.
    expanded: HashSet<String>,
    confirm: Option<Confirm>,
    /// Search text typed and not run yet.
    search: Option<String>,
    /// When the last typed search ran.
    last_search: Option<Instant>,
}

impl FoldersUi {
    /// Close the confirmation window without doing anything (Escape).
    pub fn close_confirm(&mut self) {
        self.confirm = None;
    }
}

fn folder_name(path: &str) -> String {
    Path::new(path).file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| path.to_string())
}

fn status_text(status: FolderStatus) -> &'static str {
    match status {
        FolderStatus::Unknown => tr("not checked yet"),
        FolderStatus::Scanning => tr("scanning"),
        FolderStatus::Online => tr("available"),
        FolderStatus::Offline => tr("not available"),
    }
}

fn pick_folder(app: &mut DjCraftApp) {
    if let Some(dir) = rfd::FileDialog::new().pick_folder() {
        app.run("library.scan", json!({"path": super::dispatch::path_arg(&dir)}));
    }
}

/// The Folders tab of the sidebar.
pub fn sidebar(app: &mut DjCraftApp, ui: &mut egui::Ui) {
    let t = theme::tokens();
    let all = app.browser.query.folder.is_none() && !app.browser.query.only_missing;
    let r = ui.selectable_label(all, trf!("All folders ({count})", count = app.browser.track_count));
    if r.clicked() {
        app.run("library.filter", json!({"folder": "", "missing": false}));
    }
    let folders = app.browser.folders.folders.clone();
    if folders.is_empty() {
        ui.label(
            RichText::new(tr("No music folders yet. Add one and DjCraft lists every track in it."))
                .small()
                .color(t.dim),
        );
    }
    for f in &folders {
        folder_row(app, ui, f);
    }
    ui.separator();
    if ui.button(tr("➕ Add music folder…")).clicked() {
        pick_folder(app);
    }
    if !folders.is_empty() && ui.button(tr("⟳ Rescan all")).clicked() {
        app.run("library.scan", json!({}));
    }
    if app.browser.scanner.is_some() && ui.button(tr("Cancel scan")).clicked() {
        app.run("library.scan.cancel", json!({}));
    }
    let missing = app.browser.folders.missing_total;
    if missing > 0 {
        let only = app.browser.query.only_missing;
        let r = ui.selectable_label(only, trn(missing, "⚠ {n} missing track", "⚠ {n} missing tracks"));
        let name = trn(missing, "{n} missing track: list it", "{n} missing tracks: list them");
        a11y::toggle(&r, &name, only);
        if r.clicked() {
            app.run("library.filter", json!({"missing": !only, "folder": ""}));
        }
        if ui.button(tr("Remove missing tracks…")).clicked() {
            app.browser_ui.folders.confirm = Some(Confirm::RemoveMissing { folder: None, count: missing });
        }
    }
    super::import::menu(app, ui);
    checks(app, ui);
}

/// One library folder: select it to list its tracks, expand it for its subfolders.
fn folder_row(app: &mut DjCraftApp, ui: &mut egui::Ui, f: &FolderView) {
    let t = theme::tokens();
    let name = folder_name(&f.path);
    let (subs, truncated) = app.browser.folders.tree.get(&f.path).cloned().unwrap_or_default();
    let open = app.browser_ui.folders.expanded.contains(&f.path);
    ui.horizontal(|ui| {
        if !subs.is_empty() {
            let r = ui.small_button(if open { "▼" } else { "▶" });
            a11y::toggle(&r, &trf!("Subfolders of {folder}", folder = name), open);
            if r.clicked() {
                toggle_expanded(app, &f.path);
            }
        }
        let selected = app.browser.query.folder.as_deref() == Some(f.path.as_str());
        let r = ui.selectable_label(selected, format!("📁 {name}")).on_hover_text(&f.path);
        // The status is words as well as a mark, never a colour alone.
        let status = status_text(f.status);
        let summary = if f.missing > 0 {
            trf!(
                "{tracks} tracks, {missing} missing, {status}",
                tracks = f.tracks,
                missing = f.missing,
                status = status
            )
        } else {
            trf!("{tracks} tracks, {status}", tracks = f.tracks, status = status)
        };
        a11y::toggle(&r, &trf!("{folder}: {summary}", folder = name, summary = summary), selected);
        if r.clicked() {
            app.run("library.filter", json!({"folder": f.path, "missing": false}));
        }
        a11y::context_menu(ui, &r, &mut |ui| {
            if ui.button(tr("Rescan this folder")).clicked() {
                app.run("library.scan", json!({"path": f.path}));
                ui.close_menu();
            }
            if f.missing > 0 {
                if ui.button(tr("Show missing tracks")).clicked() {
                    app.run("library.filter", json!({"folder": f.path, "missing": true}));
                    ui.close_menu();
                }
                if ui.button(tr("Remove missing tracks…")).clicked() {
                    app.browser_ui.folders.confirm =
                        Some(Confirm::RemoveMissing { folder: Some(f.path.clone()), count: f.missing });
                    ui.close_menu();
                }
            }
            if ui.button(tr("Remove from library…")).clicked() {
                app.browser_ui.folders.confirm =
                    Some(Confirm::RemoveFolder { path: f.path.clone(), tracks: f.tracks });
                ui.close_menu();
            }
        });
    });
    let mark = match f.status {
        FolderStatus::Offline => "⚠ ",
        FolderStatus::Scanning => "⟳ ",
        _ => "",
    };
    let line = if f.missing > 0 {
        trf!(
            "{mark}{tracks} tracks · {missing} missing · {status}",
            mark = mark,
            tracks = f.tracks,
            missing = f.missing,
            status = status_text(f.status)
        )
    } else {
        trf!(
            "{mark}{tracks} tracks · {status}",
            mark = mark,
            tracks = f.tracks,
            status = status_text(f.status)
        )
    };
    let color = if f.status == FolderStatus::Offline || f.missing > 0 { t.warn } else { t.dim };
    ui.label(RichText::new(line).small().color(color));
    if open {
        subfolders(app, ui, &subs, truncated);
    }
}

fn toggle_expanded(app: &mut DjCraftApp, path: &str) {
    let set = &mut app.browser_ui.folders.expanded;
    if !set.remove(path) {
        set.insert(path.to_string());
    }
}

/// The subfolders of an expanded folder, depth first; a subfolder's own subfolders show when it
/// is expanded too.
fn subfolders(
    app: &mut DjCraftApp,
    ui: &mut egui::Ui,
    subs: &[djcraft_library::FolderNode],
    truncated: bool,
) {
    let t = theme::tokens();
    // Depth of the shallowest collapsed folder above the current one: deeper nodes are hidden.
    let mut hidden_below: Option<usize> = None;
    for (i, n) in subs.iter().enumerate() {
        if let Some(d) = hidden_below {
            if n.depth > d {
                continue;
            }
            hidden_below = None;
        }
        let has_children = subs.get(i + 1).is_some_and(|next| next.depth > n.depth);
        let open = app.browser_ui.folders.expanded.contains(&n.path);
        ui.horizontal(|ui| {
            ui.add_space(t.space_lg * n.depth as f32);
            if has_children {
                let r = ui.small_button(if open { "▼" } else { "▶" });
                a11y::toggle(&r, &trf!("Subfolders of {folder}", folder = n.name), open);
                if r.clicked() {
                    toggle_expanded(app, &n.path);
                }
            }
            let selected = app.browser.query.folder.as_deref() == Some(n.path.as_str());
            let r = ui
                .selectable_label(selected, trf!("{folder} ({count})", folder = n.name, count = n.tracks))
                .on_hover_text(&n.path);
            a11y::toggle(&r, &trf!("{folder}: {count} tracks", folder = n.name, count = n.tracks), selected);
            if r.clicked() {
                app.run("library.filter", json!({"folder": n.path, "missing": false}));
            }
        });
        if has_children && !open {
            hidden_below = Some(n.depth);
        }
    }
    if truncated {
        ui.label(
            RichText::new(tr("More subfolders than can be listed: search to narrow it down."))
                .small()
                .color(t.dim),
        );
    }
}

/// The automatic folder checks (settings).
fn checks(app: &mut DjCraftApp, ui: &mut egui::Ui) {
    let before = app.config.library;
    let mut after = before;
    egui::CollapsingHeader::new(tr("Automatic checks")).id_salt("library-checks").show(ui, |ui| {
        ui.checkbox(&mut after.check_on_start, tr("Check the folders when DjCraft starts"));
        ui.horizontal(|ui| {
            ui.checkbox(&mut after.periodic_check, tr("Check every"));
            let r = ui.add_enabled(
                after.periodic_check,
                egui::DragValue::new(&mut after.check_interval_mins)
                    .range(CHECK_INTERVAL_RANGE.0..=CHECK_INTERVAL_RANGE.1)
                    .suffix(tr(" min")),
            );
            a11y::name(&r, tr("Minutes between two checks"));
        });
        ui.label(
            RichText::new(tr(
                "A check finds new, changed, moved and missing files. Unchanged files are skipped, so it is quick.",
            ))
            .small()
            .color(theme::tokens().dim),
        );
    });
    super::dispatch::set_changed(app, "library", &before, &after);
}

/// The confirmation window before tracks are deleted from the library.
pub fn confirm_window(app: &mut DjCraftApp, ctx: &egui::Context) {
    let Some(confirm) = app.browser_ui.folders.confirm.clone() else { return };
    let t = theme::tokens();
    let mut open = true;
    let mut action: Option<(&'static str, serde_json::Value)> = None;
    let mut close = false;
    let mut entry: Option<egui::Response> = None;
    let title = match &confirm {
        Confirm::RemoveFolder { .. } => tr("Remove library folder"),
        Confirm::RemoveMissing { .. } => tr("Remove missing tracks"),
    };
    let shown = egui::Window::new(title)
        .id(egui::Id::new("library-folders-confirm"))
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .default_width(t.dialog_w)
        .show(ctx, |ui| match &confirm {
            Confirm::RemoveFolder { path, tracks } => {
                ui.label(trf!("Remove {folder} from the library?", folder = path));
                ui.label(
                    RichText::new(trn(
                        *tracks,
                        "The files stay on disk. Its {n} track can stay in the library (with cues, ratings and playlists) or be removed with them.",
                        "The files stay on disk. Its {n} tracks can stay in the library (with cues, ratings and playlists) or be removed with them.",
                    ))
                    .color(t.dim),
                );
                ui.horizontal(|ui| {
                    let keep = ui.button(tr("Keep its tracks"));
                    if keep.clicked() {
                        action = Some(("library.root.remove", json!({"path": path, "tracks": "keep"})));
                    }
                    entry = Some(keep);
                    if ui.button(trn(*tracks, "Remove its {n} track", "Remove its {n} tracks")).clicked() {
                        action = Some(("library.root.remove", json!({"path": path, "tracks": "remove"})));
                    }
                    if ui.button(tr("Cancel")).clicked() {
                        close = true;
                    }
                });
            }
            Confirm::RemoveMissing { folder, count } => {
                ui.label(trn(
                    *count,
                    "Delete {n} track whose file is missing from the library?",
                    "Delete {n} tracks whose files are missing from the library?",
                ));
                ui.label(
                    RichText::new(tr(
                        "Their cues, ratings, playlist entries and history are deleted too. Files are not touched. If a drive is only unplugged, connect it and rescan instead.",
                    ))
                    .color(t.dim),
                );
                ui.horizontal(|ui| {
                    let cancel = ui.button(tr("Cancel"));
                    if cancel.clicked() {
                        close = true;
                    }
                    entry = Some(cancel);
                    if ui.button(trn(*count, "Delete {n} track", "Delete {n} tracks")).clicked() {
                        let params = match folder {
                            Some(f) => json!({"folder": f}),
                            None => json!({}),
                        };
                        action = Some(("library.missing.remove", params));
                    }
                });
            }
        });
    if let (Some(w), Some(e)) = (shown, entry) {
        app.view.a11y.window(a11y::Window::LibraryFolders, w.response.rect, &e);
    }
    if let Some((id, params)) = action {
        app.run(id, params);
        close = true;
    }
    if close || !open {
        app.browser_ui.folders.confirm = None;
    }
}

/// The table when it has no rows: an empty library (with the button that starts one), a scan
/// still finding the first tracks, or a filter nothing matches. Returns whether it drew.
pub fn empty_table(app: &mut DjCraftApp, ui: &mut egui::Ui) -> bool {
    if !app.browser.rows.is_empty() {
        return false;
    }
    let t = theme::tokens();
    ui.add_space(t.space_xl);
    if app.browser.track_count == 0 && app.browser.scanner.is_some() {
        ui.label(RichText::new(tr("Scanning your music folders…")).color(t.dim));
    } else if app.browser.track_count == 0 {
        ui.label(RichText::new(tr("Your library is empty")).strong());
        ui.label(
            RichText::new(tr(
                "Add a folder with music: DjCraft lists every track in it, keeps the list in its library database and checks the folder for new music.",
            ))
            .color(t.dim),
        );
        let r = ui.button(tr("➕ Add a music folder…")).named(tr("Add a music folder"));
        if r.clicked() {
            pick_folder(app);
        }
    } else {
        ui.label(RichText::new(tr("No tracks match")).color(t.dim));
        let filtered = !app.browser.query.text.is_empty()
            || app.browser.query.folder.is_some()
            || app.browser.query.only_missing
            || app.browser.query.compatible_key.is_some()
            || app.browser.query.bpm_range.is_some();
        if filtered && ui.button(tr("Show all tracks")).clicked() {
            app.browser_ui.folders.search = None;
            app.run("library.search", json!({"text": "", "limit": 1}));
            app.run(
                "library.filter",
                json!({"folder": "", "missing": false, "key_match": false, "bpm_match": false}),
            );
        }
    }
    true
}

/// Rows shown, or "Showing N of M" when the list is capped.
pub fn count_text(app: &DjCraftApp) -> String {
    let shown = app.browser.rows.len() as u64;
    let matching = app.browser.folders.matching;
    if matching > shown {
        trf!(
            "Showing {shown} of {total} tracks: search or pick a folder to see the rest",
            shown = shown,
            total = matching
        )
    } else {
        trf!("{count} shown", count = shown)
    }
}

/// The search text to show in the field: what is being typed, or the current query.
pub fn search_text(app: &DjCraftApp) -> String {
    match &app.browser_ui.folders.search {
        Some(text) => text.clone(),
        None => app.browser.query.text.clone(),
    }
}

/// The search text was typed: search now, or when the pause since the last search has passed.
pub fn search_typed(app: &mut DjCraftApp, text: String) {
    app.browser_ui.folders.search = Some(text);
    run_due_search(app);
}

fn run_due_search(app: &mut DjCraftApp) -> bool {
    let f = &mut app.browser_ui.folders;
    if f.last_search.is_some_and(|t| t.elapsed() < SEARCH_PAUSE) {
        return false;
    }
    let Some(text) = f.search.take() else { return true };
    f.last_search = Some(Instant::now());
    if text != app.browser.query.text {
        app.run("library.search", json!({"text": text, "limit": 1}));
    }
    true
}

/// Run a typed search that waited for the pause (each frame).
pub fn run_pending_search(app: &mut DjCraftApp, ctx: &egui::Context) {
    if app.browser_ui.folders.search.is_some() && !run_due_search(app) {
        ctx.request_repaint_after(SEARCH_PAUSE);
    }
}

/// Forget a typed search (the search was cleared another way).
pub fn clear_search(app: &mut DjCraftApp) {
    app.browser_ui.folders.search = None;
}

/// A track row's marker when its file is missing: drawn in the deck column, named for the row.
pub fn missing_mark(painter: &egui::Painter, rect: egui::Rect) {
    let t = theme::tokens();
    painter.text(rect.center(), egui::Align2::CENTER_CENTER, "⚠", theme::font(t.font_body), t.warn);
}

/// Hover text of a missing row.
pub fn missing_hover(resp: egui::Response, path: &str) -> egui::Response {
    resp.on_hover_text(trf!("File missing: {path}. Connect its drive or rescan its folder.", path = path))
}

// At the end of the file: the command coverage scan reads this file up to its first test item.
#[cfg(test)]
impl FoldersUi {
    /// Whether the confirmation window is open (the accessibility tests open and close it).
    pub fn is_confirming(&self) -> bool {
        self.confirm.is_some()
    }
}
