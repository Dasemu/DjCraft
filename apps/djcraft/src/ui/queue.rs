//! The Queue tab: automix controls and the ordered prepare list.

use super::{fmt_time_short, theme};
use crate::app::{deck_letter, DjCraftApp};
use crate::automix::{LengthUnit, Refill, StartMode, TransitionStyle};
use egui::{RichText, Sense};
use serde_json::json;

/// Drag payload for reordering queue rows (index in the queue).
#[derive(Clone, Copy)]
pub struct QueueDrag(pub usize);

const LENGTHS: [(LengthUnit, f64); 7] = [
    (LengthUnit::Beats, 4.0),
    (LengthUnit::Beats, 8.0),
    (LengthUnit::Beats, 16.0),
    (LengthUnit::Beats, 32.0),
    (LengthUnit::Seconds, 5.0),
    (LengthUnit::Seconds, 10.0),
    (LengthUnit::Seconds, 20.0),
];

fn length_label(unit: LengthUnit, v: f64) -> String {
    match unit {
        LengthUnit::Beats => format!("{v:.0} beats"),
        LengthUnit::Seconds => format!("{v:.0} s"),
    }
}

/// Dropping a library track on the Queue tab appends it.
pub fn tab_drop(app: &mut DjCraftApp, r: &egui::Response) {
    if let Some(id) = r.dnd_release_payload::<i64>() {
        app.run("queue.add", json!({"track_id": *id}));
    }
}

/// Left column while the Queue tab is selected.
pub fn sidebar(app: &mut DjCraftApp, ui: &mut egui::Ui) {
    ui.label(format!("{} tracks queued", app.queue.rows.len()));
    ui.label(
        RichText::new(format!("Total {}", fmt_time_short(app.queue.total_secs())))
            .small()
            .color(theme::tokens().dim),
    );
    ui.add_space(6.0);
    ui.label(
        RichText::new(
            "Right-click a track: Add to queue / Play next.\nCtrl+Enter queues the selected track.\nDrag tracks from the Playlists tab onto the Queue tab.",
        )
        .small()
        .color(theme::tokens().dim),
    );
}

fn automix_strip(app: &mut DjCraftApp, ui: &mut egui::Ui) {
    let mut cfg = app.config.automix;
    let before = cfg;
    ui.horizontal_wrapped(|ui| {
        let label = if cfg.enabled { "● Automix ON" } else { "○ Automix off" };
        if ui.selectable_label(cfg.enabled, RichText::new(label).strong()).clicked() {
            cfg.enabled = !cfg.enabled;
        }
        egui::ComboBox::from_id_salt("am_style").selected_text(cfg.style.label()).width(130.0).show_ui(
            ui,
            |ui| {
                for s in TransitionStyle::ALL {
                    ui.selectable_value(&mut cfg.style, s, s.label());
                }
            },
        );
        egui::ComboBox::from_id_salt("am_len")
            .selected_text(length_label(cfg.unit, cfg.length))
            .width(80.0)
            .show_ui(ui, |ui| {
                for (u, v) in LENGTHS {
                    let sel = cfg.unit == u && (cfg.length - v).abs() < 1e-9;
                    if ui.selectable_label(sel, length_label(u, v)).clicked() {
                        cfg.unit = u;
                        cfg.length = v;
                    }
                }
            });
        ui.checkbox(&mut cfg.sync, "Sync").on_hover_text("Tempo-sync the incoming track (key lock on)");
        ui.add_enabled(cfg.sync, egui::Checkbox::new(&mut cfg.restore_tempo, "Restore tempo"))
            .on_hover_text("Ease the new track back to its own tempo after the transition");
        let start_text = match cfg.start {
            StartMode::Auto => "Start: at end − length".to_string(),
            StartMode::OutCue => "Start: at OUT cue (pad 8)".to_string(),
            StartMode::SecsBeforeEnd => format!("Start: {:.0} s before end", cfg.start_secs),
        };
        egui::ComboBox::from_id_salt("am_start").selected_text(start_text).width(150.0).show_ui(ui, |ui| {
            ui.selectable_value(&mut cfg.start, StartMode::Auto, "At end − length");
            ui.selectable_value(&mut cfg.start, StartMode::OutCue, "At OUT cue (hot cue 8)");
            ui.selectable_value(&mut cfg.start, StartMode::SecsBeforeEnd, "N seconds before end");
        });
        if cfg.start == StartMode::SecsBeforeEnd {
            ui.add(egui::DragValue::new(&mut cfg.start_secs).range(2.0..=120.0).suffix(" s"));
        }
        egui::ComboBox::from_id_salt("am_refill")
            .selected_text(match cfg.refill {
                Refill::Off => "When empty: stop",
                Refill::Repeat => "When empty: repeat list",
                Refill::Shuffle => "When empty: shuffle list",
            })
            .width(150.0)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut cfg.refill, Refill::Off, "Stop after the last track");
                ui.selectable_value(&mut cfg.refill, Refill::Repeat, "Repeat the track list in view");
                ui.selectable_value(&mut cfg.refill, Refill::Shuffle, "Shuffle the track list in view");
            });
        if ui
            .add_enabled(cfg.enabled, egui::Button::new("⏭ Skip now"))
            .on_hover_text("Start the transition to the next track right away")
            .clicked()
        {
            app.run("automix.skip", json!({}));
        }
    });
    if cfg.enabled != before.enabled {
        app.run("automix.toggle", json!({"on": cfg.enabled}));
        cfg.enabled = before.enabled;
    }
    super::dispatch::set_changed(app, "automix", &before, &cfg);
    let status = app.automix_status();
    ui.label(RichText::new(status).small().color(if app.config.automix.enabled {
        theme::tokens().automix_active
    } else {
        theme::tokens().dim
    }));
}

/// Right pane while the Queue tab is selected.
pub fn panel(app: &mut DjCraftApp, ui: &mut egui::Ui) {
    automix_strip(app, ui);
    ui.separator();
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!(
                "{} tracks, {}",
                app.queue.rows.len(),
                fmt_time_short(app.queue.total_secs())
            ))
            .small()
            .color(theme::tokens().dim),
        );
        let has = !app.queue.rows.is_empty();
        for d in 0..2 {
            if ui
                .add_enabled(has, egui::Button::new(format!("Load next to deck {}", deck_letter(d))).small())
                .clicked()
            {
                app.run("queue.load", json!({"index": 1, "deck": d + 1}));
            }
        }
        if ui.add_enabled(has, egui::Button::new("Clear").small()).clicked() {
            app.run("queue.clear", json!({}));
        }
    });

    let row_h = 22.0;
    let rows = app.queue.rows.clone();
    let avail = ui.available_width();
    let btn_w = 5.0 * 24.0;
    let fixed = 28.0 + 60.0 + 50.0 + 50.0 + btn_w + 8.0 * 7.0;
    let flex = ((avail - fixed) / 2.0).max(80.0);
    let widths = [28.0, flex, flex, 60.0, 50.0, 50.0];
    let mut remove: Option<usize> = None;
    let mut mv: Option<(usize, usize)> = None;
    let mut load: Option<(usize, usize)> = None;
    let mut insert: Option<(usize, i64)> = None;
    let mut append: Option<i64> = None;
    let n = rows.len();

    egui::ScrollArea::vertical().id_salt("queue_rows").auto_shrink([false, false]).show(ui, |ui| {
        if rows.is_empty() {
            ui.add_space(8.0);
            ui.label(
                RichText::new("The queue is empty. Right-click a track and choose \"Add to queue\", or press Ctrl+Enter.")
                    .color(theme::tokens().dim),
            );
        }
        for (i, row) in rows.iter().enumerate() {
            let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), row_h), Sense::click_and_drag());
            let bg = if i % 2 == 0 { theme::tokens().striped } else { theme::tokens().panel };
            let painter = ui.painter();
            painter.rect_filled(rect, egui::CornerRadius::ZERO, bg);
            if i == 0 {
                painter.rect_filled(
                    egui::Rect::from_min_size(rect.min, egui::vec2(3.0, row_h)),
                    egui::CornerRadius::ZERO,
                    theme::tokens().accent,
                );
            }
            let cells = [
                (format!("{}", i + 1), theme::tokens().dim),
                (row.title.clone(), theme::tokens().text),
                (row.artist.clone(), theme::tokens().dim),
                (row.bpm.map(|b| format!("{b:.1}")).unwrap_or_else(|| "–".into()), theme::tokens().text),
                (row.camelot(), theme::tokens().text),
                (fmt_time_short(row.duration_secs), theme::tokens().dim),
            ];
            let mut x = rect.left() + 6.0;
            for (c, (text, color)) in cells.iter().enumerate() {
                let clip = egui::Rect::from_min_size(egui::pos2(x, rect.top()), egui::vec2(widths[c], row_h));
                painter.with_clip_rect(clip).text(
                    egui::pos2(x, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    text,
                    egui::FontId::proportional(theme::tokens().font_list),
                    *color,
                );
                x += widths[c] + 8.0;
            }
            // Row buttons on the right.
            let bx = rect.right() - btn_w - 4.0;
            let mut b = 0.0;
            let mut button = |ui: &mut egui::Ui, label: &str, tip: &str, enabled: bool| -> bool {
                let r = egui::Rect::from_min_size(egui::pos2(bx + b, rect.top() + 1.0), egui::vec2(22.0, row_h - 2.0));
                b += 24.0;
                ui.put(r, egui::Button::new(RichText::new(label).small()).small().frame(false).sense(if enabled { Sense::click() } else { Sense::hover() }))
                    .on_hover_text(tip)
                    .clicked()
                    && enabled
            };
            if button(ui, "↑", "Move up", i > 0) {
                mv = Some((i, i - 1));
            }
            if button(ui, "↓", "Move down", i + 1 < n) {
                mv = Some((i, i + 1));
            }
            if button(ui, "A", "Load to deck A and remove from the queue", true) {
                load = Some((i, 0));
            }
            if button(ui, "B", "Load to deck B and remove from the queue", true) {
                load = Some((i, 1));
            }
            if button(ui, "×", "Remove from the queue", true) {
                remove = Some(i);
            }

            resp.dnd_set_drag_payload(QueueDrag(i));
            if resp.double_clicked() {
                load = Some((i, app.focused_deck.min(1)));
            }
            if resp.dnd_hover_payload::<QueueDrag>().is_some() || resp.dnd_hover_payload::<i64>().is_some() {
                ui.painter().hline(rect.x_range(), rect.top(), egui::Stroke::new(2.0_f32, theme::tokens().accent));
            }
            if let Some(from) = resp.dnd_release_payload::<QueueDrag>() {
                mv = Some((from.0, i));
            } else if let Some(id) = resp.dnd_release_payload::<i64>() {
                insert = Some((i, *id));
            }
            resp.context_menu(|ui| {
                if ui.button("Load to deck A").clicked() {
                    load = Some((i, 0));
                    ui.close_menu();
                }
                if ui.button("Load to deck B").clicked() {
                    load = Some((i, 1));
                    ui.close_menu();
                }
                if ui.button("Move to front").clicked() {
                    mv = Some((i, 0));
                    ui.close_menu();
                }
                if ui.button("Remove").clicked() {
                    remove = Some(i);
                    ui.close_menu();
                }
            });
        }
        // Drop zone below the list.
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 26.0), Sense::hover());
        let active = resp.dnd_hover_payload::<QueueDrag>().is_some() || resp.dnd_hover_payload::<i64>().is_some();
        ui.painter().rect_stroke(
            rect.shrink(2.0),
            egui::CornerRadius::same(theme::tokens().radius_md),
            egui::Stroke::new(1.0_f32, if active { theme::tokens().accent } else { theme::tokens().border }),
            egui::StrokeKind::Inside,
        );
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "Drop tracks here to add at the end",
            egui::FontId::proportional(theme::tokens().font_body),
            theme::tokens().dim,
        );
        if let Some(from) = resp.dnd_release_payload::<QueueDrag>() {
            mv = Some((from.0, usize::MAX));
        } else if let Some(id) = resp.dnd_release_payload::<i64>() {
            append = Some(*id);
        }
    });

    if let Some((i, d)) = load {
        app.run("queue.load", json!({"index": i + 1, "deck": d + 1}));
    } else if let Some(i) = remove {
        app.run("queue.remove", json!({"index": i + 1}));
    } else if let Some((from, to)) = mv {
        // `usize::MAX` means "to the end".
        app.run("queue.move", json!({"from": from + 1, "to": to.saturating_add(1).min(1_000_000)}));
    } else if let Some((i, id)) = insert {
        app.run("queue.insert", json!({"index": i + 1, "track_id": id}));
    } else if let Some(id) = append {
        app.run("queue.add", json!({"track_id": id}));
    }
}
