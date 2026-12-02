//! Library browser: sidebar (playlists / folders / sampler / history) + track table.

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
    egui::TopBottomPanel::bottom("browser")
        .resizable(true)
        .default_height(300.0)
        .min_height(140.0)
        .frame(
            egui::Frame::new()
                .fill(theme::tokens().panel)
                .inner_margin(f32::from(theme::tokens().margin_panel)),
        )
        .show(ctx, |ui| {
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(
                    egui::vec2(230.0, ui.available_height()),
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
        });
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
        r.context_menu(|ui| {
            if ui.button(tr("Rename")).clicked() {
                app.view.renaming = Some(pl.id);
                app.view.rename_text = pl.name.clone();
                ui.close_menu();
            }
            if ui.button(tr("Export to M3U8…")).clicked() {
                super::import::export_dialog(app, &pl.name, json!({"playlist": pl.id}));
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
                .desired_width(140.0),
        );
        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if (ui.button("+").clicked() || enter) && !app.view.new_playlist.trim().is_empty() {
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
        r.context_menu(|ui| {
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
    ui.horizontal(|ui| {
        let mut text = app.browser.query.text.clone();
        let r = ui.add(
            egui::TextEdit::singleline(&mut text)
                .hint_text(tr("🔍 Search title, artist, album, genre…"))
                .desired_width(260.0),
        );
        if r.changed() {
            app.run("library.search", json!({"text": text, "limit": 1}));
        }
        if !app.browser.query.text.is_empty() && ui.small_button("✕").clicked() {
            app.run("library.search", json!({"text": "", "limit": 1}));
        }
        ui.label(RichText::new(tr("Sort")).small().color(theme::tokens().dim));
        let mut sort = app.browser.query.sort;
        egui::ComboBox::from_id_salt("sort").selected_text(tr(sort.label())).width(90.0).show_ui(ui, |ui| {
            for s in SortBy::ALL {
                ui.selectable_value(&mut sort, s, tr(s.label()));
            }
        });
        if sort != app.browser.query.sort {
            let desc = app.browser.query.descending;
            app.run("library.sort", json!({"by": sort_id(sort), "descending": desc}));
        }
        if ui.selectable_label(app.browser.query.descending, "⇅").on_hover_text(tr("Reverse order")).clicked()
        {
            let (by, desc) = (sort_id(app.browser.query.sort), !app.browser.query.descending);
            app.run("library.sort", json!({"by": by, "descending": desc}));
        }
        // Key-compatible filter against the focused deck.
        let active = app.browser.query.compatible_key.is_some();
        if ui
            .selectable_label(active, RichText::new(tr("♯ Key match")).small())
            .on_hover_text(tr("Only show tracks harmonically compatible with the focused deck"))
            .clicked()
        {
            app.run("library.filter", json!({"key_match": !active}));
        }
        let bpm_active = app.browser.query.bpm_range.is_some();
        if ui
            .selectable_label(bpm_active, RichText::new(tr("± BPM")).small())
            .on_hover_text(tr("Only show tracks within ±8% of the focused deck's BPM"))
            .clicked()
        {
            app.run("library.filter", json!({"bpm_match": !bpm_active}));
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if app.browser.roots.is_empty()
                && app.browser.track_count == 0
                && ui.button(tr("➕ Add music folder…")).clicked()
            {
                if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                    app.run("library.scan", json!({"path": super::dispatch::path_arg(&dir)}));
                }
            }
            if ui
                .button(tr("Open file…"))
                .on_hover_text(tr("Load a file directly to the focused deck"))
                .clicked()
            {
                if let Some(p) = rfd::FileDialog::new()
                    .add_filter(
                        tr("Audio"),
                        &["mp3", "flac", "wav", "ogg", "m4a", "aac", "aif", "aiff", "opus"],
                    )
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
        });
    });

    // Header.
    let cols: [(&str, f32); 7] = [
        ("", 26.0),
        (tr("Title"), 0.0),
        (tr("Artist"), 0.0),
        (tr("BPM"), 60.0),
        (tr("Key"), 50.0),
        (tr("Time"), 50.0),
        ("★", 60.0),
    ];
    let total_fixed: f32 = cols.iter().map(|c| c.1).sum::<f32>() + 8.0 * cols.len() as f32;
    let flex = ((ui.available_width() - total_fixed) / 2.0).max(80.0);
    let widths: Vec<f32> = cols.iter().map(|c| if c.1 == 0.0 { flex } else { c.1 }).collect();
    ui.horizontal(|ui| {
        for (i, (label, _)) in cols.iter().enumerate() {
            let (rect, resp) = ui.allocate_exact_size(egui::vec2(widths[i], 18.0), Sense::click());
            ui.painter().text(
                rect.left_center(),
                egui::Align2::LEFT_CENTER,
                *label,
                egui::FontId::proportional(theme::tokens().font_body),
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
            if let (true, Some(s)) = (resp.clicked(), sort) {
                let desc = app.browser.query.sort == s && !app.browser.query.descending;
                app.run("library.sort", json!({"by": sort_id(s), "descending": desc}));
            }
        }
    });

    let row_h = 22.0;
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
            scroll = scroll.vertical_scroll_offset((y - 100.0).max(0.0));
        }
    }
    scroll.show_rows(ui, row_h, rows.len(), |ui, range| {
        for i in range {
            let row = &rows[i];
            let is_sel = selected == Some(i);
            let (rect, resp) =
                ui.allocate_exact_size(egui::vec2(ui.available_width(), row_h), Sense::click());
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
                        egui::pos2(x + 4.0, rect.top() + 3.0),
                        egui::vec2(16.0, row_h - 6.0),
                    ),
                    egui::CornerRadius::same(theme::tokens().radius_sm),
                    deck_colors()[d],
                );
                painter.text(
                    egui::pos2(x + 12.0, rect.center().y),
                    egui::Align2::CENTER_CENTER,
                    crate::app::deck_letter(d),
                    egui::FontId::proportional(theme::tokens().font_body),
                    theme::readable_on(deck_colors()[d]),
                );
            } else if row.color != 0 {
                painter.circle_filled(
                    egui::pos2(x + 12.0, rect.center().y),
                    5.0,
                    Color32::from_rgb((row.color >> 16) as u8, (row.color >> 8) as u8, row.color as u8), // user colour
                );
            }
            x += widths[0] + 8.0;
            let text_color = if row.analyzed { theme::tokens().text } else { theme::tokens().dim };
            let key_ok = match (focused_key, row.key) {
                (Some(a), Some(b)) => a.is_compatible(&b),
                _ => false,
            };
            let cells = [
                (super::video::browser_title(&video_ids, row), text_color),
                (row.artist.clone(), theme::tokens().dim),
                (row.bpm.map(|b| format!("{b:.1}")).unwrap_or_else(|| "–".into()), text_color),
                (row.camelot(), if key_ok { theme::tokens().good } else { text_color }),
                (fmt_time_short(row.duration_secs), theme::tokens().dim),
                ("★".repeat(row.rating as usize), theme::tokens().warn),
            ];
            for (c, (text, color)) in cells.iter().enumerate() {
                let w = widths[c + 1];
                let clip = egui::Rect::from_min_size(egui::pos2(x, rect.top()), egui::vec2(w, row_h));
                painter.with_clip_rect(clip).text(
                    egui::pos2(x, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    text,
                    egui::FontId::proportional(theme::tokens().font_list),
                    *color,
                );
                x += w + 8.0;
            }
            if resp.clicked() || resp.secondary_clicked() {
                new_selected = Some(i);
            }
            if resp.double_clicked() {
                load_to = Some((focused, row.clone()));
            }
            resp.dnd_set_drag_payload(row.id);
            resp.context_menu(|ui| {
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

    if new_selected != selected {
        if let Some(i) = new_selected {
            app.run("library.select", json!({"index": i + 1}));
        }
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
