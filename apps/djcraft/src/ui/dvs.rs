//! DVS UI: the per-deck mode button and the Settings → Audio "Inputs / DVS" section
//! with an X/Y signal scope.

use super::{deck_color, theme};
use crate::app::{deck_letter, DjCraftApp};
use djcraft_dsp::timecode::TimecodeFormat;
use djcraft_engine::dvs::{DvsMode, INPUT_PAIRS};
use djcraft_engine::{EngineHandle, NUM_DECKS};
use egui::{Color32, CornerRadius, RichText, Sense, Stroke, Vec2};
use serde_json::json;
use std::sync::atomic::Ordering;

fn mode_color(mode: DvsMode) -> Color32 {
    match mode {
        DvsMode::Off => theme::tokens().dim,
        DvsMode::Relative => theme::tokens().dvs_relative,
        DvsMode::Through => theme::tokens().dvs_through,
    }
}

/// Small DVS mode button (INT/REL/THRU) with a signal LED, for the deck header.
/// Returns true when it was clicked (the caller runs `deck.dvs_mode.cycle`).
pub fn deck_button(ui: &mut egui::Ui, engine: &EngineHandle, d: usize) -> bool {
    let Some(st) = engine.shared().dvs.decks.get(d) else {
        return false;
    };
    let mode = st.mode();
    let signal = st.signal.load(Ordering::Relaxed);
    let label = RichText::new(mode.short_label()).small().strong().color(if mode == DvsMode::Off {
        theme::tokens().dim
    } else {
        theme::readable_on(mode_color(mode))
    });
    let mut btn = egui::Button::new(label).min_size(Vec2::new(34.0, 16.0));
    if mode != DvsMode::Off {
        btn = btn.fill(mode_color(mode));
    }
    let resp = ui.add(btn).on_hover_text(format!(
        "Timecode control: {}\nClick to cycle internal → relative (timecode) → through (input audio)\n{}",
        match mode {
            DvsMode::Off => "internal transport",
            DvsMode::Relative => "relative timecode",
            DvsMode::Through => "input pass-through",
        },
        if signal {
            format!("Signal OK, speed {:+.3}×", st.speed.get())
        } else {
            "No timecode signal".into()
        }
    ));
    let clicked = resp.clicked();
    if mode != DvsMode::Off {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(9.0), Sense::hover());
        let c = if signal { theme::tokens().dvs_signal } else { theme::tokens().dvs_lost };
        if signal {
            ui.painter().circle_filled(rect.center(), 3.5, c);
        } else {
            // Hollow when the signal is lost, so the state does not rest on colour alone.
            ui.painter().circle_stroke(rect.center(), 3.0, Stroke::new(1.5_f32, c));
        }
    }
    clicked
}

/// Settings → Audio → Inputs / DVS.
pub fn settings_section(app: &mut DjCraftApp, ui: &mut egui::Ui) {
    ui.separator();
    let active = app.config.audio.input_device.is_some();
    egui::CollapsingHeader::new(RichText::new("Inputs / DVS").heading())
        .id_salt("dvs_section")
        .default_open(active)
        .show(ui, |ui| section_body(app, ui));
}

fn section_body(app: &mut DjCraftApp, ui: &mut egui::Ui) {
    ui.label(
        RichText::new(
            "Control decks with timecode records or CDs. Inputs 1/2 feed deck A, 3/4 deck B (configurable).",
        )
        .small()
        .color(theme::tokens().dim),
    );
    if !app.dvs.devices_scanned {
        app.run("dvs.devices.refresh", json!({}));
    }
    egui::Grid::new("dvs_input_grid").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
        ui.label("Input device");
        let current = app.config.audio.input_device.clone().unwrap_or_else(|| "None (no input)".into());
        egui::ComboBox::from_id_salt("dvs_in_dev").selected_text(&current).width(300.0).show_ui(ui, |ui| {
            if ui.selectable_label(app.config.audio.input_device.is_none(), "None (no input)").clicked() {
                super::dispatch::set_setting(app, "audio.input_device", serde_json::Value::Null);
            }
            for d in app.dvs.devices.clone() {
                let label = format!("{} ({} ch)", d.name, d.max_channels);
                if ui
                    .selectable_label(app.config.audio.input_device.as_deref() == Some(&d.name), label)
                    .clicked()
                {
                    super::dispatch::set_setting(app, "audio.input_device", d.name.clone());
                }
            }
        });
        ui.end_row();

        ui.label("Input channels");
        ui.horizontal(|ui| {
            for (ch, label) in [(2u16, "2 (deck A)"), (4u16, "4 (decks A + B)")] {
                if ui.selectable_label(app.config.audio.input_channels == ch, label).clicked()
                    && app.config.audio.input_channels != ch
                {
                    super::dispatch::set_setting(app, "audio.input_channels", ch);
                }
            }
        });
        ui.end_row();

        ui.label("Input status");
        let shared = app.engine.shared().clone();
        let xruns = shared.dvs.total_xruns();
        match (&app.dvs.input, &app.dvs.error) {
            (Some(s), _) => {
                let active = shared.dvs.input_active.load(Ordering::Relaxed);
                ui.label(
                    RichText::new(format!(
                        "{} · {} Hz · {} ch · {} · xruns {xruns}",
                        s.device_name,
                        s.sample_rate,
                        s.channels,
                        if active { "receiving" } else { "waiting for samples" }
                    ))
                    .color(if active {
                        theme::tokens().good
                    } else {
                        theme::tokens().warn
                    }),
                );
            }
            (None, Some(e)) => {
                ui.label(RichText::new(format!("Not available: {e}")).color(theme::tokens().bad));
            }
            (None, None) => {
                ui.label(RichText::new("No input selected").color(theme::tokens().dim));
            }
        }
        ui.end_row();
    });
    ui.horizontal(|ui| {
        if ui.button("Reconnect input").clicked() {
            app.run("dvs.input.reopen", json!({}));
        }
        if ui.button("Rescan devices").clicked() {
            app.run("dvs.devices.refresh", json!({}));
        }
    });

    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label("Deck");
        for d in 0..app.visible_decks().min(NUM_DECKS) {
            ui.selectable_value(&mut app.view.dvs_deck, d, deck_letter(d).to_string());
        }
    });
    let d = app.view.dvs_deck.min(NUM_DECKS - 1);
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_max_width(330.0);
            deck_settings(app, ui, d);
        });
        ui.add_space(8.0);
        scope(app, ui, d);
    });
    ui.ctx().request_repaint();
}

fn deck_settings(app: &mut DjCraftApp, ui: &mut egui::Ui, d: usize) {
    let mut s = app.config.dvs.deck(d);
    let before = s.clone();
    egui::Grid::new(("dvs_deck_grid", d)).num_columns(2).spacing([10.0, 5.0]).show(ui, |ui| {
        ui.label("Mode");
        ui.horizontal(|ui| {
            let mode = app.engine.shared().dvs.decks.get(d).map(|s| s.mode()).unwrap_or_default();
            for m in [DvsMode::Off, DvsMode::Relative, DvsMode::Through] {
                if ui.selectable_label(mode == m, m.short_label()).clicked() {
                    let name = match m {
                        DvsMode::Off => "off",
                        DvsMode::Relative => "relative",
                        DvsMode::Through => "through",
                    };
                    app.run("deck.dvs_mode.set", json!({"deck": d + 1, "mode": name}));
                }
            }
        });
        ui.end_row();

        ui.label("Input");
        let pair_label = |p: Option<u8>| match p {
            Some(p) => format!("Inputs {}/{}", p * 2 + 1, p * 2 + 2),
            None => "None".to_string(),
        };
        egui::ComboBox::from_id_salt(("dvs_pair", d)).selected_text(pair_label(s.input_pair)).show_ui(
            ui,
            |ui| {
                ui.selectable_value(&mut s.input_pair, None, "None");
                for p in 0..INPUT_PAIRS as u8 {
                    ui.selectable_value(&mut s.input_pair, Some(p), pair_label(Some(p)));
                }
            },
        );
        ui.end_row();

        ui.label("Timecode");
        let fmt = s.format();
        egui::ComboBox::from_id_salt(("dvs_fmt", d)).selected_text(fmt.label()).width(240.0).show_ui(
            ui,
            |ui| {
                for f in TimecodeFormat::ALL {
                    if ui.selectable_label(fmt == f, f.label()).clicked() {
                        s.timecode = f.id().into();
                    }
                }
            },
        );
        ui.end_row();

        if s.format() == TimecodeFormat::Custom {
            ui.label("Carrier");
            ui.add(egui::DragValue::new(&mut s.custom_hz).range(100.0..=10_000.0).speed(5.0).suffix(" Hz"));
            ui.end_row();
        }

        ui.label("Record speed");
        ui.horizontal(|ui| {
            ui.selectable_value(&mut s.rpm45, false, "33⅓ rpm");
            ui.selectable_value(&mut s.rpm45, true, "45 rpm");
        });
        ui.end_row();

        ui.label("Channels");
        ui.horizontal(|ui| {
            ui.checkbox(&mut s.swap, "Swap L/R");
            ui.checkbox(&mut s.invert, "Invert phase");
        });
        ui.end_row();

        ui.label("Pitch");
        ui.checkbox(&mut s.software_pitch, "Tempo slider multiplies record speed")
            .on_hover_text("Off: the record has full control of speed (default).");
        ui.end_row();

        ui.label("Threshold");
        ui.add(egui::Slider::new(&mut s.threshold_db, -80.0..=-20.0).suffix(" dBFS")).on_hover_text(
            "Minimum input level accepted as timecode. Lower it for quiet phono-level inputs.",
        );
        ui.end_row();
    });
    super::dispatch::set_changed(app, &format!("dvs.decks.{d}"), &before, &s);
}

/// X/Y Lissajous scope of the deck's input pair plus decoded speed and level.
fn scope(app: &DjCraftApp, ui: &mut egui::Ui, d: usize) {
    let Some(st) = app.engine.shared().dvs.decks.get(d) else {
        return;
    };
    let signal = st.signal.load(Ordering::Relaxed);
    let level = st.level_db.get();
    let quality = st.quality.get();
    let speed = st.speed.get();
    ui.vertical(|ui| {
        let size = 150.0;
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
        let p = ui.painter_at(rect);
        p.rect_filled(rect, CornerRadius::same(theme::tokens().radius_md), theme::tokens().well);
        let c = rect.center();
        let r = size * 0.3;
        let grid = Stroke::new(1.0_f32, theme::tokens().border);
        p.circle_stroke(c, r, grid);
        p.line_segment([egui::pos2(rect.left(), c.y), egui::pos2(rect.right(), c.y)], grid);
        p.line_segment([egui::pos2(c.x, rect.top()), egui::pos2(c.x, rect.bottom())], grid);
        let dot = if signal { deck_color(d) } else { theme::tokens().dim };
        for (x, y) in st.scope.iter() {
            // Right channel up, left channel to the right: forward play turns counter-clockwise.
            let pt = egui::pos2(c.x + x.get() * r, c.y - y.get() * r);
            if rect.contains(pt) {
                p.circle_filled(pt, 1.3, dot);
            }
        }
        ui.label(
            RichText::new(if signal { format!("{speed:+.3}×") } else { "no signal".into() })
                .monospace()
                .strong()
                .color(if signal { theme::tokens().dvs_signal } else { theme::tokens().dvs_lost }),
        );
        ui.label(
            RichText::new(format!("level {level:5.1} dBFS")).small().monospace().color(theme::tokens().dim),
        );
        ui.label(
            RichText::new(format!("quality {:3.0} %", quality * 100.0))
                .small()
                .monospace()
                .color(theme::tokens().dim),
        );
    });
}
