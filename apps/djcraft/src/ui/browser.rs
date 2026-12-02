//! Library browser: sidebar (playlists / folders / sampler / history) + track table.

use super::a11y::{self, Named};
use super::theme::deck_colors;
use super::{fmt_time_short, theme, widgets};
use crate::app::{DjCraftApp, SidebarTab};
use djcraft_i18n::{tr, trf};
use djcraft_library::{SortBy, TrackRow};
use djcraft_session::panel_commands::sort_id;
use egui::{Align, Color32, Layout, RichText, Sense};
use serde_json::json;
use std::path::PathBuf;

pub fn panel(app: &mut DjCraftApp, ctx: &egui::Context) {
    super::smart_playlists::editor_window(app, ctx);
    let region = a11y::Region::Browser;
    let a11y_ctx = ctx.clone();
    let panel = a11y::group(&a11y_ctx, region.id(), egui::accesskit::Role::Region, &region.name(), || {
        panel_body(app, ctx)
    });
    app.view.a11y.region_rect(region, panel.response.rect);
}

fn panel_body(app: &mut DjCraftApp, ctx: &egui::Context) -> egui::InnerResponse<()> {
    let t = theme::tokens();
    // Layout: the height its splitter set (while dragging, the dragged one), within what leaves
    // the decks their minimum.
    let wanted = app.view.layout.library_drag.unwrap_or(app.config.library_height);
    let avail_h = ctx.available_rect().height();
    let need = app.view.layout.deck_need(app.visible_decks());
    let height = super::layout::library_height(avail_h, wanted, app.visible_decks(), t, need);
    egui::TopBottomPanel::bottom("browser")
        .resizable(false)
        .exact_height(height)
        .frame(egui::Frame::new().fill(t.panel).inner_margin(f32::from(t.margin_panel)))
        .show(ctx, |ui| {
            splitter(app, ui, height, avail_h);
            let sidebar_w = t.sidebar_w.min(ui.available_width() * 0.25);
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(
                    egui::vec2(sidebar_w, ui.available_height()),
                    Layout::top_down(Align::Min),
                    |ui| {
                        sidebar(app, ui);
                    },
                );
                ui.separator();
                ui.vertical(|ui| {
                    if app.browser.tab == SidebarTab::Sampler {
                        super::sampler::panel(app, ui);
                    } else if app.browser.tab == SidebarTab::Queue {
                        super::queue::panel(app, ui);
                    } else {
                        track_table(app, ui);
                    }
                });
            });
        })
}

/// The handle at the top of the library: drag it, or focus it (Tab) and use the arrow keys, to
/// change the library's height. The height is saved (`settings.set library_height`) when a drag
/// ends and on each key. It is a strip of its own, so it keeps clear of the controls above and
/// below (target spacing, WCAG 2.5.8).
fn splitter(app: &mut DjCraftApp, ui: &mut egui::Ui, height: f32, avail_h: f32) {
    let t = theme::tokens();
    let (band, resp) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), t.space_xl + t.space_sm),
        Sense::click_and_drag(),
    );
    let active = resp.hovered() || resp.dragged() || resp.has_focus();
    if active {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
    }
    let grip = egui::Rect::from_center_size(band.center(), egui::vec2(t.field_sm / 2.0, t.stroke_medium));
    ui.painter().rect_filled(
        grip,
        egui::CornerRadius::same(t.radius_xs),
        if active { t.accent } else { t.border },
    );
    let need = app.view.layout.deck_need(app.visible_decks());
    let most = super::layout::library_height(avail_h, f32::MAX, app.visible_decks(), t, need);
    if resp.dragged() {
        let now = app.view.layout.library_drag.unwrap_or(height);
        app.view.layout.library_drag = Some((now - resp.drag_delta().y).clamp(t.library_min, most));
    }
    let mut save = None;
    if resp.drag_stopped() {
        save = app.view.layout.library_drag.take();
    }
    let name = tr("Library height");
    let text = trf!("{points} points", points = format!("{height:.0}"));
    a11y::slider(
        &resp,
        &a11y::SliderValue {
            name,
            value: f64::from(height),
            min: f64::from(t.library_min),
            max: f64::from(most.max(height)),
            step: 10.0,
            text: text.clone(),
        },
    );
    a11y::surface(ui.ctx(), resp.id, band, egui::accesskit::Role::Splitter, name, Some(&text));
    a11y::describe(
        &resp,
        tr("Up/Down: taller or shorter (Shift: finer) · PageUp/PageDown: big steps · Home/End: shortest/tallest"),
    );
    let steps = a11y::Steps { step: 10.0, fine: 1.0, page: 100.0 };
    if let Some(v) =
        a11y::slider_keys(&resp, height, t.library_min, most.max(t.library_min), t.library_h, steps)
    {
        save = Some(v);
    }
    if let Some(h) = save {
        let range = djcraft_session::config::LIBRARY_HEIGHT_RANGE;
        super::dispatch::set_setting(app, "library_height", h.round().clamp(range.0, range.1));
    }
}

fn sidebar(app: &mut DjCraftApp, ui: &mut egui::Ui) {
    ui.horizontal_wrapped(|ui| {
        for (tab, label) in [
            (SidebarTab::Playlists, tr("Playlists")),
            (SidebarTab::Folders, tr("Folders")),
            (SidebarTab::History, tr("History")),
            (SidebarTab::Sampler, tr("Sampler")),
            (SidebarTab::Queue, tr("Queue")),
        ] {
            let r = ui.selectable_label(app.browser.tab == tab, RichText::new(label).small());
            if tab == SidebarTab::Queue {
                super::queue::tab_drop(app, &r);
            }
            if r.clicked() {
                let id = match tab {
                    SidebarTab::Playlists => "playlists",
                    SidebarTab::Folders => "folders",
                    SidebarTab::History => "history",
                    SidebarTab::Sampler => "sampler",
                    SidebarTab::Queue => "queue",
                };
                app.run("library.tab", json!({"tab": id}));
            }
        }
    });
    ui.separator();
    egui::ScrollArea::vertical().id_salt("sidebar").show(ui, |ui| match app.browser.tab {
        SidebarTab::Playlists => playlists(app, ui),
        SidebarTab::Folders => folders(app, ui),
        SidebarTab::History => history(app, ui),
        SidebarTab::Sampler => {
            ui.label(
                RichText::new(tr("12 pads, mixed into the master bus.")).small().color(theme::tokens().dim),
            );
        }
        SidebarTab::Queue => super::queue::sidebar(app, ui),
    });
}

fn playlists(app: &mut DjCraftApp, ui: &mut egui::Ui) {
    let all = app.browser.query.playlist.is_none();
    if ui.selectable_label(all, trf!("All tracks ({count})", count = app.browser.track_count)).clicked() {
        app.run("library.filter", json!({"playlist": 0, "smart": 0}));
    }
    let playlists = app.browser.playlists.clone();
    for pl in playlists {
        let selected = app.browser.query.playlist == Some(pl.id);
        if app.view.renaming == Some(pl.id) {
            let r = ui.text_edit_singleline(&mut app.view.rename_text);
            a11y::name(&r, &trf!("New name for {playlist}", playlist = pl.name));
            if r.lost_focus() {
                if ui.input(|i| i.key_pressed(egui::Key::Enter)) && !app.view.rename_text.trim().is_empty() {
                    let name = app.view.rename_text.trim().to_string();
                    app.run("library.playlist.rename", json!({"playlist": pl.id, "name": name}));
                }
                app.view.renaming = None;
            }
            r.request_focus();
            continue;
        }
        let r = ui.selectable_label(selected, format!("♪ {} ({})", pl.name, pl.track_count));
        if r.clicked() {
            app.run("library.filter", json!({"playlist": pl.id}));
        }
        // Drop a track onto the playlist.
        if let Some(id) = r.dnd_release_payload::<i64>() {
            app.run("library.playlist.add", json!({"playlist": pl.id, "track_id": *id}));
        }
        a11y::context_menu(ui, &r, &mut |ui| {
            if ui.button(tr("Rename")).clicked() {
                app.view.renaming = Some(pl.id);
                app.view.rename_text = pl.name.clone();
                ui.close_menu();
            }
            if ui.button(tr("Export to M3U8…")).clicked() {
                super::import::export_dialog(app, &pl.name, json!({"playlist": pl.id}));
                ui.close_menu();
            }
            // Automix this list
            if ui.button(tr("Automix this playlist")).clicked() {
                app.run("automix.start_list", json!({"playlist": pl.id}));
                ui.close_menu();
            }
            if ui.button(tr("Delete")).clicked() {
                app.run("library.playlist.delete", json!({"playlist": pl.id}));
                ui.close_menu();
            }
        });
    }
    super::smart_playlists::section(app, ui);
    ui.separator();
    ui.horizontal(|ui| {
        let r = ui.add(
            egui::TextEdit::singleline(&mut app.view.new_playlist)
                .hint_text(tr("New playlist"))
                .desired_width(theme::tokens().field_sm + 2.0 * theme::tokens().space_lg),
        );
        a11y::name(&r, tr("New playlist name"));
        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if (ui.button("+").named(tr("Create the playlist")).clicked() || enter)
            && !app.view.new_playlist.trim().is_empty()
        {
            let name = app.view.new_playlist.trim().to_string();
            app.run("library.playlist.create", json!({"name": name}));
            app.view.new_playlist.clear();
        }
    });
}

fn folders(app: &mut DjCraftApp, ui: &mut egui::Ui) {
    if ui.selectable_label(app.browser.query.folder.is_none(), tr("All folders")).clicked() {
        app.run("library.filter", json!({"folder": ""}));
    }
    let roots = app.browser.roots.clone();
    for root in roots {
        let selected = app.browser.query.folder.as_deref() == Some(root.as_str());
        let name = PathBuf::from(&root)
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| root.clone());
        let r = ui.selectable_label(selected, format!("📁 {name}")).on_hover_text(&root);
        if r.clicked() {
            app.run("library.filter", json!({"folder": root}));
        }
        a11y::context_menu(ui, &r, &mut |ui| {
            if ui.button(tr("Rescan")).clicked() {
                app.run("library.scan", json!({}));
                ui.close_menu();
            }
            if ui.button(tr("Remove from library")).clicked() {
                app.run("library.root.remove", json!({"path": root}));
                ui.close_menu();
            }
        });
    }
    ui.separator();
    if ui.button(tr("➕ Add music folder…")).clicked() {
        if let Some(dir) = rfd::FileDialog::new().pick_folder() {
            app.run("library.scan", json!({"path": super::dispatch::path_arg(&dir)}));
        }
    }
    if ui.button(tr("⟳ Rescan all")).clicked() {
        app.run("library.scan", json!({}));
    }
    super::import::menu(app, ui);
    if app.browser.scanner.is_some() && ui.button(tr("Cancel scan")).clicked() {
        app.run("library.scan.cancel", json!({}));
    }
}

fn history(app: &mut DjCraftApp, ui: &mut egui::Ui) {
    let hist = app.browser.history.clone();
    if hist.is_empty() {
        ui.label(RichText::new(tr("Nothing played yet")).small().color(theme::tokens().dim));
    }
    for row in hist.iter().take(100) {
        let r =
            ui.add(egui::Label::new(RichText::new(row.display()).small()).sense(Sense::click()).truncate());
        if r.double_clicked() {
            app.run("deck.load", json!({"deck": app.focused_deck + 1, "track_id": row.id}));
        }
        r.dnd_set_drag_payload(row.id);
    }
}

fn track_table(app: &mut DjCraftApp, ui: &mut egui::Ui) {
    // Layout: the file buttons sit at the right of the search row, or under it when the row is
    // too narrow for both (measured at the last frame).
    let (left_w, right_w) = (app.view.layout.library_left_w, app.view.layout.library_right_w);
    let wrap = left_w + right_w + theme::tokens().space_lg > ui.available_width();
    if wrap {
        let w = ui.horizontal_wrapped(|ui| toolbar_left(app, ui)).response.rect.width();
        app.view.layout.library_left_w = w;
        let w = ui.horizontal(|ui| toolbar_right(app, ui)).inner;
        app.view.layout.library_right_w = w;
    } else {
        ui.horizontal(|ui| {
            toolbar_left(app, ui);
            app.view.layout.library_left_w = ui.min_rect().width();
            app.view.layout.library_right_w = toolbar_right(app, ui);
        });
    }
    track_rows(app, ui);
}

/// Search, sort and the key and tempo filters.
fn toolbar_left(app: &mut DjCraftApp, ui: &mut egui::Ui) {
    let mut text = app.browser.query.text.clone();
    let r = ui.add(
        egui::TextEdit::singleline(&mut text)
            .hint_text(tr("🔍 Search title, artist, album, genre…"))
            .desired_width(theme::tokens().search_w),
    );
    // Accessibility: the hint is the visible label; F6 lands here.
    a11y::name(&r, tr("Search title, artist, album, genre"));
    app.view.a11y.region_entry(a11y::Region::Browser, r.id);
    if r.changed() {
        app.run("library.search", json!({"text": text, "limit": 1}));
    }
    if !app.browser.query.text.is_empty() && ui.small_button("✕").named(tr("Clear the search")).clicked() {
        app.run("library.search", json!({"text": "", "limit": 1}));
    }
    ui.label(RichText::new(tr("Sort")).small().color(theme::tokens().dim));
    let mut sort = app.browser.query.sort;
    let combo = egui::ComboBox::from_id_salt("sort")
        .selected_text(tr(sort.label()))
        .width(theme::tokens().combo_w)
        .show_ui(ui, |ui| {
            for s in SortBy::ALL {
                ui.selectable_value(&mut sort, s, tr(s.label()));
            }
        });
    a11y::combo(&combo.response, tr("Sort"), tr(app.browser.query.sort.label()));
    if sort != app.browser.query.sort {
        let desc = app.browser.query.descending;
        app.run("library.sort", json!({"by": sort_id(sort), "descending": desc}));
    }
    let rev = ui.selectable_label(app.browser.query.descending, "⇅").on_hover_text(tr("Reverse order"));
    a11y::toggle(&rev, tr("Reverse order"), app.browser.query.descending);
    if rev.clicked() {
        let (by, desc) = (sort_id(app.browser.query.sort), !app.browser.query.descending);
        app.run("library.sort", json!({"by": by, "descending": desc}));
    }
    // Key-compatible filter against the focused deck.
    let active = app.browser.query.compatible_key.is_some();
    let r = ui
        .selectable_label(active, RichText::new(tr("♯ Key match")).small())
        .on_hover_text(tr("Only show tracks harmonically compatible with the focused deck"));
    a11y::toggle(&r, tr("Key match: only tracks in a key compatible with the focused deck"), active);
    if r.clicked() {
        app.run("library.filter", json!({"key_match": !active}));
    }
    let bpm_active = app.browser.query.bpm_range.is_some();
    let r = ui
        .selectable_label(bpm_active, RichText::new(tr("± BPM")).small())
        .on_hover_text(tr("Only show tracks within ±8% of the focused deck's BPM"));
    a11y::toggle(&r, tr("BPM match: only tracks within 8 % of the focused deck's tempo"), bpm_active);
    if r.clicked() {
        app.run("library.filter", json!({"bpm_match": !bpm_active}));
    }
}

/// Add a folder, open a file, the count (right-aligned); returns its width.
fn toolbar_right(app: &mut DjCraftApp, ui: &mut egui::Ui) -> f32 {
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        if app.browser.roots.is_empty()
            && app.browser.track_count == 0
            && ui.button(tr("➕ Add music folder…")).clicked()
        {
            if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                app.run("library.scan", json!({"path": super::dispatch::path_arg(&dir)}));
            }
        }
        if ui.button(tr("Open file…")).on_hover_text(tr("Load a file directly to the focused deck")).clicked()
        {
            if let Some(p) = rfd::FileDialog::new()
                .add_filter(tr("Audio"), &["mp3", "flac", "wav", "ogg", "m4a", "aac", "aif", "aiff", "opus"])
                .add_filter(tr("Video"), &["mp4", "m4v", "mov", "mkv", "webm"]) // Video decks.
                .pick_file()
            {
                let d = app.focused_deck;
                app.run("deck.load", json!({"deck": d + 1, "path": super::dispatch::path_arg(&p)}));
            }
        }
        ui.label(
            RichText::new(trf!("{count} shown", count = app.browser.rows.len()))
                .small()
                .color(theme::tokens().dim),
        );
        ui.min_rect().width()
    })
    .inner
}

fn track_rows(app: &mut DjCraftApp, ui: &mut egui::Ui) {
    // Header.
    let t = theme::tokens();
    let cols: [(&str, f32); 7] = [
        ("", t.col_xs),
        (tr("Title"), 0.0),
        (tr("Artist"), 0.0),
        (tr("BPM"), t.col_md),
        (tr("Key"), t.col_sm),
        (tr("Time"), t.col_sm),
        ("★", t.col_md),
    ];
    let col_gap = 2.0 * t.space_sm;
    let total_fixed: f32 = cols.iter().map(|c| c.1).sum::<f32>() + col_gap * cols.len() as f32;
    let flex = ((ui.available_width() - total_fixed) / 2.0).max(t.col_md + 2.0 * t.space_lg);
    let widths: Vec<f32> = cols.iter().map(|c| if c.1 == 0.0 { flex } else { c.1 }).collect();
    // Accessibility: the column names, for the header and for each cell.
    let col_names = [tr("Deck"), tr("Title"), tr("Artist"), tr("BPM"), tr("Key"), tr("Time"), tr("Rating")];
    ui.horizontal(|ui| {
        for (i, (label, _)) in cols.iter().enumerate() {
            let (rect, resp) = ui.allocate_exact_size(egui::vec2(widths[i], t.interact_h), Sense::click());
            ui.painter().text(
                rect.left_center(),
                egui::Align2::LEFT_CENTER,
                *label,
                theme::font(theme::tokens().font_body),
                theme::tokens().dim,
            );
            let sort = match i {
                1 => Some(SortBy::Title),
                2 => Some(SortBy::Artist),
                3 => Some(SortBy::Bpm),
                4 => Some(SortBy::Key),
                5 => Some(SortBy::Duration),
                6 => Some(SortBy::Rating),
                _ => None,
            };
            let sorted = sort.filter(|s| *s == app.browser.query.sort).map(|_| app.browser.query.descending);
            a11y::table::header(&resp, col_names[i], i, sorted);
            if let (true, Some(s)) = (resp.clicked(), sort) {
                let desc = app.browser.query.sort == s && !app.browser.query.descending;
                app.run("library.sort", json!({"by": sort_id(s), "descending": desc}));
            }
        }
    });

    let row_h = t.list_row;
    let rows = app.browser.rows.clone();
    let selected = app.browser.selected;
    let mut load_to: Option<(usize, TrackRow)> = None;
    let mut add_to_playlist: Option<(i64, i64)> = None;
    let mut remove_from_playlist: Option<(i64, i64)> = None;
    let mut rating: Option<(i64, u8)> = None;
    let mut queue_add: Option<(i64, bool)> = None;
    let mut new_selected = selected;
    let playlist_ctx = app.browser.query.playlist;
    let playlists = app.browser.playlists.clone();
    let focused = app.focused_deck;
    let n_decks = app.visible_decks();
    let focused_key = app.decks[focused].key;
    let loaded_ids: Vec<Option<i64>> = app.decks.iter().map(|d| d.library_id).collect();
    let video_ids = app.video.library_ids.clone(); // Video decks: rows with pictures get a marker.

    let mut scroll = egui::ScrollArea::vertical().id_salt("tracks").auto_shrink([false, false]);
    if let Some(sel) = selected {
        if ui.input(|i| i.key_pressed(egui::Key::ArrowDown) || i.key_pressed(egui::Key::ArrowUp)) {
            let y = sel as f32 * row_h;
            scroll = scroll.vertical_scroll_offset((y - 4.0 * row_h).max(0.0));
        }
    }
    let table_top = ui.cursor().min;
    let mut focus_row: Option<usize> = None;
    let mut key_load = false;
    scroll.show_rows(ui, row_h, rows.len(), |ui, range| {
        for i in range {
            let row = &rows[i];
            let is_sel = selected == Some(i);
            // A stable id per track, so keyboard focus stays on a row as the list scrolls.
            let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), row_h), Sense::hover());
            let resp = ui.interact(rect, egui::Id::new(("track-row", row.id)), Sense::click());
            let painter = ui.painter();
            let deck_idx = loaded_ids.iter().position(|id| *id == Some(row.id));
            let bg = if is_sel {
                theme::tokens().accent.gamma_multiply(0.35)
            } else if i % 2 == 0 {
                theme::tokens().striped
            } else {
                theme::tokens().panel
            };
            painter.rect_filled(rect, egui::CornerRadius::ZERO, bg);
            let mut x = rect.left();
            // Deck indicator / colour tag.
            if let Some(d) = deck_idx {
                painter.rect_filled(
                    egui::Rect::from_min_size(
                        egui::pos2(x + t.space_sm, rect.top() + t.space_tight),
                        egui::vec2(t.col_xs - 2.5 * t.space_sm, row_h - 2.0 * t.space_tight),
                    ),
                    egui::CornerRadius::same(theme::tokens().radius_sm),
                    deck_colors()[d],
                );
                painter.text(
                    egui::pos2(x + t.col_xs / 2.0 - t.space_xs / 2.0, rect.center().y),
                    egui::Align2::CENTER_CENTER,
                    crate::app::deck_letter(d),
                    theme::font(t.font_body),
                    theme::readable_on(deck_colors()[d]),
                );
            } else if row.color != 0 {
                painter.circle_filled(
                    egui::pos2(x + t.col_xs / 2.0 - t.space_xs / 2.0, rect.center().y),
                    t.space_md - t.stroke_thin,
                    Color32::from_rgb((row.color >> 16) as u8, (row.color >> 8) as u8, row.color as u8), // user colour
                );
            }
            x += widths[0] + col_gap;
            let text_color = if row.analyzed { theme::tokens().text } else { theme::tokens().dim };
            let key_ok = match (focused_key, row.key) {
                (Some(a), Some(b)) => a.is_compatible(&b),
                _ => false,
            };
            // A compatible key is marked with ✓ as well as the colour.
            let key_text = if key_ok { format!("{} ✓", row.camelot()) } else { row.camelot() };
            let cells = [
                (super::video::browser_title(&video_ids, row), text_color),
                (row.artist.clone(), theme::tokens().dim),
                (row.bpm.map(|b| format!("{b:.1}")).unwrap_or_else(|| "–".into()), text_color),
                (key_text, if key_ok { theme::tokens().good } else { text_color }),
                (fmt_time_short(row.duration_secs), theme::tokens().dim),
                ("★".repeat(row.rating as usize), theme::tokens().warn),
            ];
            let state = RowState { index: i, selected: is_sel, deck: deck_idx, key_ok };
            row_node(&resp, state, row, &cells, &widths, &col_names);
            if resp.has_focus() {
                a11y::keep_arrows(&resp);
                let (up, down, enter) = ui.input(|inp| {
                    (
                        inp.key_pressed(egui::Key::ArrowUp),
                        inp.key_pressed(egui::Key::ArrowDown),
                        inp.key_pressed(egui::Key::Enter) && !inp.modifiers.ctrl && !inp.modifiers.command,
                    )
                });
                if up && i > 0 {
                    focus_row = Some(i - 1);
                } else if down && i + 1 < rows.len() {
                    focus_row = Some(i + 1);
                }
                if enter {
                    new_selected = Some(i);
                    key_load = true;
                }
            }
            for (c, (text, color)) in cells.iter().enumerate() {
                let w = widths[c + 1];
                let clip = egui::Rect::from_min_size(egui::pos2(x, rect.top()), egui::vec2(w, row_h));
                painter.with_clip_rect(clip).text(
                    egui::pos2(x, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    text,
                    theme::font(theme::tokens().font_list),
                    *color,
                );
                x += w + col_gap;
            }
            if resp.clicked() || resp.secondary_clicked() {
                new_selected = Some(i);
            }
            if resp.double_clicked() {
                load_to = Some((focused, row.clone()));
            }
            resp.dnd_set_drag_payload(row.id);
            a11y::context_menu(ui, &resp, &mut |ui| {
                for d in 0..n_decks {
                    if ui.button(trf!("Load to deck {deck}", deck = crate::app::deck_letter(d))).clicked() {
                        load_to = Some((d, row.clone()));
                        ui.close_menu();
                    }
                }
                ui.separator();
                if ui.button(tr("Add to queue")).clicked() {
                    queue_add = Some((row.id, false));
                    ui.close_menu();
                }
                if ui.button(tr("Play next")).clicked() {
                    queue_add = Some((row.id, true));
                    ui.close_menu();
                }
                ui.menu_button(tr("Add to playlist"), |ui| {
                    for pl in &playlists {
                        if ui.button(&pl.name).clicked() {
                            add_to_playlist = Some((pl.id, row.id));
                            ui.close_menu();
                        }
                    }
                    if playlists.is_empty() {
                        ui.label(tr("No playlists yet"));
                    }
                });
                if let Some(pl) = playlist_ctx {
                    if ui.button(tr("Remove from this playlist")).clicked() {
                        remove_from_playlist = Some((pl, row.id));
                        ui.close_menu();
                    }
                }
                ui.menu_button(tr("Rating"), |ui| {
                    for r in 0..=5u8 {
                        if ui
                            .button(if r == 0 { tr("none").to_string() } else { "★".repeat(r as usize) })
                            .clicked()
                        {
                            rating = Some((row.id, r));
                            ui.close_menu();
                        }
                    }
                });
                ui.separator();
                ui.label(RichText::new(&row.path).small().color(theme::tokens().dim));
            });
        }
    });

    a11y::table::frame(
        ui.ctx(),
        ui.id().with("track-table"),
        egui::Rect::from_min_max(table_top, ui.min_rect().max),
        tr("Tracks"),
        rows.len(),
        col_names.len(),
    );
    // Keyboard: Up/Down on a focused row select and focus the next one; Enter loads it.
    if let Some(i) = focus_row {
        new_selected = Some(i);
        if let Some(row) = rows.get(i) {
            ui.memory_mut(|m| m.request_focus(egui::Id::new(("track-row", row.id))));
        }
    }
    if new_selected != selected {
        if let Some(i) = new_selected {
            app.run("library.select", json!({"index": i + 1}));
        }
    }
    if key_load {
        app.run("deck.load.selected", json!({"deck": app.focused_deck + 1}));
    }
    if let Some((d, row)) = load_to {
        app.run("deck.load", json!({"deck": d + 1, "track_id": row.id}));
    }
    if let Some((id, next)) = queue_add {
        app.run("queue.add", json!({"track_id": id, "next": next}));
    }
    if let Some((pl, id)) = add_to_playlist {
        app.run("library.playlist.add", json!({"playlist": pl, "track_id": id}));
    }
    if let Some((pl, id)) = remove_from_playlist {
        app.run("library.playlist.remove", json!({"playlist": pl, "track_id": id}));
    }
    if let Some((id, r)) = rating {
        app.run("library.rating.set", json!({"track_id": id, "rating": r}));
    }
    let _ = widgets::toggle; // keep module import used in all builds
}

/// Where a row is and what marks it.
struct RowState {
    index: usize,
    selected: bool,
    /// The deck the track is loaded on.
    deck: Option<usize>,
    /// Its key is compatible with the focused deck's.
    key_ok: bool,
}

/// A track row's accessibility node: the row (selected or not) and a cell per column.
fn row_node(
    resp: &egui::Response,
    state: RowState,
    row: &TrackRow,
    cells: &[(String, Color32); 6],
    widths: &[f32],
    columns: &[&str; 7],
) {
    let mut x = resp.rect.left();
    let mut nodes = Vec::with_capacity(7);
    let RowState { index: i, selected, deck, key_ok } = state;
    let deck_text =
        deck.map(|d| trf!("on deck {deck}", deck = crate::app::deck_letter(d))).unwrap_or_default();
    for (c, w) in widths.iter().enumerate() {
        let r = egui::Rect::from_min_size(egui::pos2(x, resp.rect.top()), egui::vec2(*w, resp.rect.height()));
        x += w + 2.0 * theme::tokens().space_sm;
        let value = if c == 0 {
            deck_text.clone()
        } else {
            cells.get(c - 1).map(|(t, _)| t.clone()).unwrap_or_default()
        };
        nodes.push((columns[c].to_string(), value, r));
    }
    let mut name = trf!("{title}, {artist}", title = row.title, artist = row.artist);
    if !deck_text.is_empty() {
        name = trf!("{track}, {deck}", track = name, deck = deck_text);
    }
    if key_ok {
        name = trf!("{track}, key compatible", track = name);
    }
    a11y::table::row(resp, i, selected, &name, &nodes);
    a11y::describe(resp, tr("Up/Down: select · Enter: load to the focused deck · Ctrl+Enter: add to the queue · Shift+F10: menu"));
}
