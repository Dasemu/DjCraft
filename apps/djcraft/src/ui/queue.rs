//! The Queue tab: automix controls and the ordered prepare list.

use super::{fmt_time_short, theme};
use crate::app::{deck_letter, DjCraftApp};
use crate::automix::{LengthUnit, Refill, RefillSource, StartMode, TransitionStyle};
use djcraft_i18n::{msg, tr, trf, trn, trnf};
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

/// Sync ranges offered (percent of tempo change).
const SYNC_RANGES: [f64; 5] = [4.0, 6.0, 8.0, 10.0, 16.0];

fn sync_range_label(v: f64) -> String {
    trf!("Sync within ±{percent} %", percent = format!("{v:.0}"))
}

fn refill_label(r: Refill) -> &'static str {
    match r {
        Refill::Off => tr("When empty: stop"),
        Refill::Repeat => tr("When empty: repeat list"),
        Refill::Shuffle => tr("When empty: shuffle list"),
        Refill::Smart => tr("When empty: pick matching tracks"),
    }
}

fn source_label(s: RefillSource) -> &'static str {
    match s {
        RefillSource::View => tr("From the list in view"),
        RefillSource::Library => tr("From the whole library"),
    }
}

fn length_label(unit: LengthUnit, v: f64) -> String {
    match unit {
        LengthUnit::Beats => trnf!(v.round() as u64, "{n} beat", "{n} beats"),
        LengthUnit::Seconds => trf!("{seconds} s", seconds = format!("{v:.0}")),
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
    ui.label(trn(app.queue.rows.len() as u64, "{n} track queued", "{n} tracks queued"));
    ui.label(
        RichText::new(trf!("Total {time}", time = fmt_time_short(app.queue.total_secs())))
            .small()
            .color(theme::tokens().dim),
    );
    ui.add_space(theme::tokens().space_md);
    ui.label(
        RichText::new(
            tr("Right-click a track: Add to queue / Play next.\nCtrl+Enter queues the selected track.\nDrag tracks from the Playlists tab onto the Queue tab."),
        )
        .small()
        .color(theme::tokens().dim),
    );
}

fn automix_strip(app: &mut DjCraftApp, ui: &mut egui::Ui) {
    let mut cfg = app.config.automix;
    let before = cfg;
    ui.horizontal_wrapped(|ui| {
        let label = if cfg.enabled { tr("● Automix ON") } else { tr("○ Automix off") };
        if ui.selectable_label(cfg.enabled, RichText::new(label).strong()).clicked() {
            cfg.enabled = !cfg.enabled;
        }
        let style = egui::ComboBox::from_id_salt("am_style")
            .selected_text(tr(cfg.style.label()))
            .width(theme::tokens().field_sm + theme::tokens().space_lg)
            .show_ui(ui, |ui| {
                for s in TransitionStyle::ALL {
                    ui.selectable_value(&mut cfg.style, s, tr(s.label()));
                }
            });
        super::a11y::combo(&style.response, tr("Transition style"), tr(before.style.label()));
        let length = egui::ComboBox::from_id_salt("am_len")
            .selected_text(length_label(cfg.unit, cfg.length))
            .width(theme::tokens().fx_select_w)
            .show_ui(ui, |ui| {
                for (u, v) in LENGTHS {
                    let sel = cfg.unit == u && (cfg.length - v).abs() < 1e-9;
                    if ui.selectable_label(sel, length_label(u, v)).clicked() {
                        cfg.unit = u;
                        cfg.length = v;
                    }
                }
            });
        super::a11y::combo(
            &length.response,
            tr("Transition length"),
            &length_label(before.unit, before.length),
        );
        ui.checkbox(&mut cfg.sync, tr("Sync"))
            .on_hover_text(tr("Tempo-sync the incoming track (key lock on)"));
        // Automix: tempo sanity, only within this range (double and half tempo count).
        let range = ui
            .add_enabled_ui(cfg.sync, |ui| {
                egui::ComboBox::from_id_salt("am_sync_range")
                    .selected_text(sync_range_label(cfg.sync_range))
                    .width(theme::tokens().field_sm)
                    .show_ui(ui, |ui| {
                        for v in SYNC_RANGES {
                            ui.selectable_value(&mut cfg.sync_range, v, sync_range_label(v));
                        }
                    })
            })
            .inner;
        super::a11y::combo(&range.response, tr("Sync range"), &sync_range_label(before.sync_range));
        range.response.on_hover_text(tr(
            "Tracks further apart in tempo are not synced: they are joined by a short crossfade",
        ));
        ui.add_enabled(cfg.sync, egui::Checkbox::new(&mut cfg.restore_tempo, tr("Restore tempo")))
            .on_hover_text(tr("Ease the new track back to its own tempo after the transition"));
        let start_text = match cfg.start {
            StartMode::Auto => tr("Start: at end − length").to_string(),
            StartMode::OutCue => tr("Start: at OUT cue (pad 8)").to_string(),
            StartMode::SecsBeforeEnd => {
                trf!("Start: {seconds} s before end", seconds = format!("{:.0}", cfg.start_secs))
            }
        };
        let start = egui::ComboBox::from_id_salt("am_start")
            .selected_text(start_text.clone())
            .width(1.25 * theme::tokens().field_sm)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut cfg.start, StartMode::Auto, tr("At end − length"));
                ui.selectable_value(&mut cfg.start, StartMode::OutCue, tr("At OUT cue (hot cue 8)"));
                ui.selectable_value(&mut cfg.start, StartMode::SecsBeforeEnd, tr("N seconds before end"));
            });
        super::a11y::combo(&start.response, tr("Transition start"), &start_text);
        ui.checkbox(&mut cfg.in_cue, tr("IN cue (hot cue 7)"))
            .on_hover_text(tr("Start the next track at its hot cue 7 instead of its mix-in point"));
        if cfg.start == StartMode::SecsBeforeEnd {
            ui.add(egui::DragValue::new(&mut cfg.start_secs).range(2.0..=120.0).suffix(" s"));
        }
        let refill = egui::ComboBox::from_id_salt("am_refill")
            .selected_text(refill_label(cfg.refill))
            .width(1.25 * theme::tokens().field_sm)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut cfg.refill, Refill::Off, tr("Stop after the last track"));
                ui.selectable_value(&mut cfg.refill, Refill::Repeat, tr("Repeat the track list"));
                ui.selectable_value(&mut cfg.refill, Refill::Shuffle, tr("Shuffle the track list"));
                ui.selectable_value(
                    &mut cfg.refill,
                    Refill::Smart,
                    tr("Pick matching tracks (key, tempo, energy, not played lately)"),
                );
            });
        super::a11y::combo(&refill.response, tr("When the queue is empty"), refill_label(before.refill));
        if cfg.refill != Refill::Off {
            let source = egui::ComboBox::from_id_salt("am_source")
                .selected_text(source_label(cfg.source))
                .width(1.25 * theme::tokens().field_sm)
                .show_ui(ui, |ui| {
                    for s in [RefillSource::View, RefillSource::Library] {
                        ui.selectable_value(&mut cfg.source, s, source_label(s));
                    }
                });
            super::a11y::combo(&source.response, tr("Refill source"), source_label(before.source));
        }
        if ui
            .add_enabled(cfg.enabled, egui::Button::new(tr("⏭ Skip now")))
            .on_hover_text(tr("Start the transition to the next track right away"))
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
    let status = msg(&app.automix_status());
    ui.label(RichText::new(status).small().color(if app.config.automix.enabled {
        theme::tokens().automix_active
    } else {
        theme::tokens().dim
    }));
    // Why: sync decisions, mix points, refill (rule 15).
    for line in app.automix_details() {
        ui.label(RichText::new(msg(&line)).small().color(theme::tokens().dim));
    }
}

/// Right pane while the Queue tab is selected.
pub fn panel(app: &mut DjCraftApp, ui: &mut egui::Ui) {
    automix_strip(app, ui);
    ui.separator();
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(trnf!(
                app.queue.rows.len(),
                "{n} track, {time}",
                "{n} tracks, {time}",
                time = fmt_time_short(app.queue.total_secs())
            ))
            .small()
            .color(theme::tokens().dim),
        );
        let has = !app.queue.rows.is_empty();
        for d in 0..2 {
            if ui
                .add_enabled(
                    has,
                    egui::Button::new(trf!("Load next to deck {deck}", deck = deck_letter(d))).small(),
                )
                .clicked()
            {
                app.run("queue.load", json!({"index": 1, "deck": d + 1}));
            }
        }
        if ui.add_enabled(has, egui::Button::new(tr("Clear")).small()).clicked() {
            app.run("queue.clear", json!({}));
        }
        // Automix this list: the tracks the browser shows, in order or shuffled.
        let view = !app.browser.rows.is_empty();
        if ui
            .add_enabled(view, egui::Button::new(tr("▶ Automix the list in view")).small())
            .on_hover_text(tr("Replace the queue with the tracks the library shows and start automix"))
            .clicked()
        {
            app.run("automix.start_list", json!({}));
        }
        if ui
            .add_enabled(view, egui::Button::new(tr("🔀 Shuffle and automix")).small())
            .on_hover_text(tr(
                "Replace the queue with the tracks the library shows, shuffled, and start automix",
            ))
            .clicked()
        {
            app.run("automix.start_list", json!({"shuffle": true}));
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
            ui.add_space(2.0 * theme::tokens().space_sm);
            ui.label(
                RichText::new(tr("The queue is empty. Right-click a track and choose \"Add to queue\", or press Ctrl+Enter."))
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
                    egui::Rect::from_min_size(rect.min, egui::vec2(theme::tokens().space_tight, row_h)),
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
                    theme::font(theme::tokens().font_list),
                    *color,
                );
                x += widths[c] + 8.0;
            }
            // Row buttons on the right.
            let bx = rect.right() - btn_w - 4.0;
            let mut b = 0.0;
            // Accessibility: each row is a table row with its cells; its buttons say which track.
            let columns = [tr("Position"), tr("Title"), tr("Artist"), tr("BPM"), tr("Key"), tr("Time")];
            let mut cx = rect.left() + 6.0;
            let cell_nodes: Vec<(String, String, egui::Rect)> = cells
                .iter()
                .enumerate()
                .map(|(c, (text, _))| {
                    let r = egui::Rect::from_min_size(egui::pos2(cx, rect.top()), egui::vec2(widths[c], row_h));
                    cx += widths[c] + 8.0;
                    (columns[c].to_string(), text.clone(), r)
                })
                .collect();
            let row_name = trf!("{n}. {title}, {artist}", n = i + 1, title = row.title, artist = row.artist);
            super::a11y::table::row(&resp, i, false, &row_name, &cell_nodes);
            super::a11y::describe(&resp, tr("Enter: load to the focused deck · Shift+F10: menu"));
            if resp.has_focus() && ui.input(|inp| inp.key_pressed(egui::Key::Enter)) {
                load = Some((i, app.focused_deck.min(1)));
            }
            let mut button = |ui: &mut egui::Ui, label: &str, tip: &str, enabled: bool| -> bool {
                let r = egui::Rect::from_min_size(egui::pos2(bx + b, rect.top() + 1.0), egui::vec2(theme::tokens().control_height, row_h - theme::tokens().space_xs));
                b += 24.0;
                let resp = ui.put(r, egui::Button::new(RichText::new(label).small()).small().frame(false).sense(if enabled { Sense::click() } else { Sense::hover() }));
                super::a11y::button(&resp, &trf!("{action}: {title}", action = tip, title = row.title));
                resp.on_hover_text(tip).clicked() && enabled
            };
            if button(ui, "↑", tr("Move up"), i > 0) {
                mv = Some((i, i - 1));
            }
            if button(ui, "↓", tr("Move down"), i + 1 < n) {
                mv = Some((i, i + 1));
            }
            if button(ui, "A", tr("Load to deck A and remove from the queue"), true) {
                load = Some((i, 0));
            }
            if button(ui, "B", tr("Load to deck B and remove from the queue"), true) {
                load = Some((i, 1));
            }
            if button(ui, "×", tr("Remove from the queue"), true) {
                remove = Some(i);
            }

            resp.dnd_set_drag_payload(QueueDrag(i));
            if resp.double_clicked() {
                load = Some((i, app.focused_deck.min(1)));
            }
            if resp.dnd_hover_payload::<QueueDrag>().is_some() || resp.dnd_hover_payload::<i64>().is_some() {
                ui.painter().hline(rect.x_range(), rect.top(), egui::Stroke::new(theme::tokens().stroke_medium, theme::tokens().accent));
            }
            if let Some(from) = resp.dnd_release_payload::<QueueDrag>() {
                mv = Some((from.0, i));
            } else if let Some(id) = resp.dnd_release_payload::<i64>() {
                insert = Some((i, *id));
            }
            super::a11y::context_menu(ui, &resp, &mut |ui| {
                if ui.button(tr("Load to deck A")).clicked() {
                    load = Some((i, 0));
                    ui.close_menu();
                }
                if ui.button(tr("Load to deck B")).clicked() {
                    load = Some((i, 1));
                    ui.close_menu();
                }
                if ui.button(tr("Move to front")).clicked() {
                    mv = Some((i, 0));
                    ui.close_menu();
                }
                if ui.button(tr("Remove")).clicked() {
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
            tr("Drop tracks here to add at the end"),
            theme::font(theme::tokens().font_body),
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
