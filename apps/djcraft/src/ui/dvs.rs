//! DVS UI: the per-deck mode button and the Settings → Audio "Inputs / DVS" section
//! with an X/Y signal scope, the absolute-position readout and the input's conversion state.
//! Every change runs a registered command: `deck.dvs_mode.cycle` / `deck.dvs_mode.set` for the
//! mode, `deck.dvs.configure` for a deck's timecode settings, `settings.set` for the input
//! device and channels, `dvs.input.reopen` / `dvs.devices.refresh`.

use super::{deck_color, theme};
use crate::app::{deck_letter, DjCraftApp};
use djcraft_dsp::timecode::TimecodeFormat;
use djcraft_dsp::timecode_position::{PositionStatus, LEAD_IN_SECS};
use djcraft_engine::dvs::{DvsDeckShared, DvsMode, INPUT_PAIRS};
use djcraft_engine::{EngineHandle, NUM_DECKS};
use djcraft_i18n::{msg, tr, trf};
use djcraft_session::dvs::DvsDeckSettings;
use egui::{Color32, CornerRadius, RichText, Sense, Stroke, Vec2};
use serde_json::json;
use std::sync::atomic::Ordering;

fn mode_color(mode: DvsMode) -> Color32 {
    match mode {
        DvsMode::Off => theme::tokens().dim,
        DvsMode::Relative => theme::tokens().dvs_relative,
        DvsMode::Through => theme::tokens().dvs_through,
        DvsMode::Absolute => theme::tokens().dvs_absolute,
    }
}

/// The mode that is actually in effect: absolute mode without a confirmed position works
/// like relative mode, and says so.
fn effective(st: &DvsDeckShared) -> (DvsMode, &'static str) {
    match st.mode() {
        DvsMode::Absolute if st.following.load(Ordering::Relaxed) => (DvsMode::Absolute, tr("ABS")),
        DvsMode::Absolute => (DvsMode::Relative, tr("ABS›REL")),
        m => (m, tr(m.short_label())),
    }
}

fn mode_description(st: &DvsDeckShared) -> &'static str {
    match st.mode() {
        DvsMode::Off => tr("Timecode control: internal transport."),
        DvsMode::Relative => tr("Timecode control: relative (the record sets speed and direction)."),
        DvsMode::Through => tr("Timecode control: input pass-through (the input audio replaces the track)."),
        DvsMode::Absolute if st.following.load(Ordering::Relaxed) => {
            tr("Timecode control: absolute (the needle position sets the track position).")
        }
        DvsMode::Absolute => {
            tr("Timecode control: absolute, but the needle position is not known yet, so the deck follows speed and direction only (relative).")
        }
    }
}

/// Small DVS mode button (INT/ABS/REL/THRU) with a signal LED, for the deck header.
/// Returns true when it was clicked (the caller runs `deck.dvs_mode.cycle`).
pub fn deck_button(ui: &mut egui::Ui, engine: &EngineHandle, d: usize) -> bool {
    let Some(st) = engine.shared().dvs.decks.get(d) else {
        return false;
    };
    let mode = st.mode();
    let (shown, text) = effective(st);
    let signal = st.signal.load(Ordering::Relaxed);
    let label = RichText::new(text).small().strong().color(if mode == DvsMode::Off {
        theme::tokens().dim
    } else {
        theme::readable_on(mode_color(shown))
    });
    let mut btn = egui::Button::new(label).min_size(Vec2::new(
        theme::tokens().knob_cell,
        theme::tokens().interact_h - theme::tokens().space_xs,
    ));
    if mode != DvsMode::Off {
        btn = btn.fill(mode_color(shown));
    }
    if mode == DvsMode::Absolute && shown != DvsMode::Absolute {
        // Requested absolute, running relative: outline in the absolute colour.
        btn = btn.stroke(Stroke::new(0.75 * theme::tokens().stroke_medium, mode_color(DvsMode::Absolute)));
    }
    let resp = ui.add(btn).on_hover_text(trf!(
        "{mode}\nClick to cycle internal → absolute (DjCraft timecode) → relative → through.\n{signal}",
        mode = mode_description(st),
        signal = if signal {
            trf!("Signal OK, speed {speed}×", speed = format!("{:+.3}", st.speed.get()))
        } else {
            tr("No timecode signal").to_string()
        }
    ));
    // Accessibility: the mode text, the deck, and the signal in words (not only the LED).
    let name = trf!("{mode}: timecode control, deck {deck}", mode = text, deck = crate::app::deck_letter(d));
    super::a11y::button(&resp, &name);
    let signal_text = if mode == DvsMode::Off {
        String::new()
    } else if signal {
        tr("Signal OK.").to_string()
    } else {
        tr("No timecode signal.").to_string()
    };
    super::a11y::describe(&resp, &format!("{} {signal_text}", mode_description(st)));
    let clicked = resp.clicked();
    if mode != DvsMode::Off {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(1.5 * theme::tokens().space_md), Sense::hover());
        let c = if signal { theme::tokens().dvs_signal } else { theme::tokens().dvs_lost };
        if signal {
            ui.painter().circle_filled(rect.center(), 3.5, c);
        } else {
            // Hollow when the signal is lost, so the state does not rest on colour alone.
            ui.painter().circle_stroke(
                rect.center(),
                3.0,
                Stroke::new(0.75 * theme::tokens().stroke_medium, c),
            );
        }
    }
    clicked
}

/// Settings → Audio → Inputs / DVS.
pub fn settings_section(app: &mut DjCraftApp, ui: &mut egui::Ui) {
    ui.separator();
    let active = app.config.audio.input_device.is_some();
    egui::CollapsingHeader::new(RichText::new(tr("Inputs / DVS")).heading())
        .id_salt("dvs_section")
        .default_open(active)
        .show(ui, |ui| section_body(app, ui));
}

fn section_body(app: &mut DjCraftApp, ui: &mut egui::Ui) {
    ui.label(
        RichText::new(tr(
            "Control decks with timecode records or CDs. Inputs 1/2 feed deck A, 3/4 deck B (configurable).",
        ))
        .small()
        .color(theme::tokens().dim),
    );
    if !app.dvs.devices_scanned {
        app.run("dvs.devices.refresh", json!({}));
    }
    egui::Grid::new("dvs_input_grid").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
        ui.label(tr("Input device"));
        let current = app.config.audio.input_device.clone().unwrap_or_else(|| tr("None (no input)").into());
        let combo_a11y = egui::ComboBox::from_id_salt("dvs_in_dev").selected_text(&current).width(theme::tokens().field_lg).show_ui(ui, |ui| {
            if ui.selectable_label(app.config.audio.input_device.is_none(), tr("None (no input)")).clicked() {
                super::dispatch::set_setting(app, "audio.input_device", serde_json::Value::Null);
            }
            for d in app.dvs.devices.clone() {
                let label = trf!("{device} ({channels} ch)", device = d.name, channels = d.max_channels);
                if ui
                    .selectable_label(app.config.audio.input_device.as_deref() == Some(&d.name), label)
                    .clicked()
                {
                    super::dispatch::set_setting(app, "audio.input_device", d.name.clone());
                }
            }
        });
        super::a11y::combo(&combo_a11y.response, tr("Timecode input device"), &current);
        ui.end_row();

        ui.label(tr("Input channels"));
        ui.horizontal(|ui| {
            for (ch, label) in [(2u16, tr("2 (deck A)")), (4u16, tr("4 (decks A + B)"))] {
                if ui.selectable_label(app.config.audio.input_channels == ch, label).clicked()
                    && app.config.audio.input_channels != ch
                {
                    super::dispatch::set_setting(app, "audio.input_channels", ch);
                }
            }
        });
        ui.end_row();

        ui.label(tr("Input status"));
        let shared = app.engine.shared().clone();
        let xruns = shared.dvs.total_xruns();
        match (&app.dvs.input, &app.dvs.error) {
            (Some(s), _) => {
                let active = shared.dvs.input_active.load(Ordering::Relaxed);
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new(trf!(
                            "{device} · {rate} Hz · {channels} ch · {state} · xruns {xruns}",
                            device = s.device_name,
                            rate = s.sample_rate,
                            channels = s.channels,
                            state = if active { tr("receiving") } else { tr("waiting for samples") },
                            xruns = xruns
                        ))
                        .color(if active {
                            theme::tokens().good
                        } else {
                            theme::tokens().warn
                        }),
                    );
                    let d = &shared.dvs;
                    let conversion = if s.sample_rate == app.sample_rate() {
                        tr("same rate as the output").to_string()
                    } else {
                        trf!("converted to {rate} Hz", rate = app.sample_rate())
                    };
                    ui.label(
                        RichText::new(trf!(
                            "Latency {latency} ms (target {target} ms) · {conversion} · clock drift {drift} ppm · underruns {underruns} · overruns {overruns} · dropped blocks {dropped}",
                            latency = format!("{:.1}", d.input_latency_ms.get()),
                            target = format!("{:.1}", d.input_target_ms.get()),
                            conversion = conversion,
                            drift = format!("{:+.0}", d.input_correction.get() as f64 * 1e6),
                            underruns = d.input_underruns.load(Ordering::Relaxed),
                            overruns = d.input_overruns.load(Ordering::Relaxed),
                            dropped = d.input_overflows.load(Ordering::Relaxed),
                        ))
                        .small()
                        .color(theme::tokens().dim),
                    );
                });
            }
            (None, Some(e)) => {
                ui.label(RichText::new(trf!("Not available: {e}", e = msg(e))).color(theme::tokens().bad));
            }
            (None, None) => {
                ui.label(RichText::new(tr("No input selected")).color(theme::tokens().dim));
            }
        }
        ui.end_row();
    });
    ui.horizontal(|ui| {
        if ui.button(tr("Reconnect input")).clicked() {
            app.run("dvs.input.reopen", json!({}));
        }
        if ui.button(tr("Rescan devices")).clicked() {
            app.run("dvs.devices.refresh", json!({}));
        }
    });
    super::timecode_file::section(app, ui);

    ui.add_space(theme::tokens().space_sm);
    ui.horizontal(|ui| {
        ui.label(tr("Deck"));
        for d in 0..app.visible_decks().min(NUM_DECKS) {
            ui.selectable_value(&mut app.view.dvs_deck, d, deck_letter(d).to_string());
        }
    });
    let d = app.view.dvs_deck.min(NUM_DECKS - 1);
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_max_width(1.1 * theme::tokens().field_lg);
            deck_settings(app, ui, d);
        });
        ui.add_space(2.0 * theme::tokens().space_sm);
        scope(app, ui, d);
    });
    ui.ctx().request_repaint();
}

fn deck_settings(app: &mut DjCraftApp, ui: &mut egui::Ui, d: usize) {
    let mut s = app.config.dvs.deck(d);
    let before = s.clone();
    let mut mode_request = None;
    egui::Grid::new(("dvs_deck_grid", d)).num_columns(2).spacing([10.0, 5.0]).show(ui, |ui| {
        ui.label(tr("Mode"));
        ui.horizontal(|ui| {
            let mode = app.engine.shared().dvs.decks.get(d).map(|s| s.mode()).unwrap_or_default();
            let code = s.format().has_position_code();
            for m in DvsMode::ALL {
                let enabled = m != DvsMode::Absolute || code;
                let resp = ui.add_enabled(enabled, egui::SelectableLabel::new(mode == m, m.short_label()));
                let resp = if enabled {
                    resp.on_hover_text(tr(m.label()))
                } else {
                    resp.on_disabled_hover_text(
                        tr("Absolute mode needs the DjCraft timecode signal. Commercial timecode records work in relative mode only."),
                    )
                };
                if resp.clicked() {
                    mode_request = Some(m);
                }
            }
        });
        ui.end_row();

        ui.label(tr("Input"));
        let pair_label = |p: Option<u8>| match p {
            Some(p) => trf!("Inputs {first}/{second}", first = p * 2 + 1, second = p * 2 + 2),
            None => tr("None").to_string(),
        };
        let combo_a11y = egui::ComboBox::from_id_salt(("dvs_pair", d)).selected_text(pair_label(s.input_pair)).show_ui(
            ui,
            |ui| {
                ui.selectable_value(&mut s.input_pair, None, tr("None"));
                for p in 0..INPUT_PAIRS as u8 {
                    ui.selectable_value(&mut s.input_pair, Some(p), pair_label(Some(p)));
                }
            },
        );
        super::a11y::combo(&combo_a11y.response, &trf!("Timecode input, deck {deck}", deck = crate::app::deck_letter(d)), &pair_label(s.input_pair));
        ui.end_row();

        ui.label(tr("Timecode"));
        let fmt = s.format();
        let combo_a11y = egui::ComboBox::from_id_salt(("dvs_fmt", d)).selected_text(tr(fmt.label())).width(theme::tokens().field_md + 2.0 * theme::tokens().space_lg).show_ui(
            ui,
            |ui| {
                for f in TimecodeFormat::ALL {
                    if ui.selectable_label(fmt == f, tr(f.label())).clicked() {
                        s.timecode = f.id().into();
                    }
                }
            },
        );
        super::a11y::combo(&combo_a11y.response, &trf!("Timecode format, deck {deck}", deck = crate::app::deck_letter(d)), tr(s.format().label()));
        ui.end_row();

        if s.format() == TimecodeFormat::Custom {
            ui.label(tr("Carrier"));
            let r = ui.add(egui::DragValue::new(&mut s.custom_hz).range(100.0..=10_000.0).speed(5.0).suffix(" Hz"));
            super::a11y::name(&r, &trf!("Carrier frequency, deck {deck}", deck = crate::app::deck_letter(d)));
            ui.end_row();
        }

        ui.label(tr("Record speed"));
        ui.horizontal(|ui| {
            ui.selectable_value(&mut s.rpm45, false, tr("33⅓ rpm"));
            ui.selectable_value(&mut s.rpm45, true, tr("45 rpm"));
        });
        ui.end_row();

        ui.label(tr("Channels"));
        ui.horizontal(|ui| {
            ui.checkbox(&mut s.swap, tr("Swap L/R"));
            ui.checkbox(&mut s.invert, tr("Invert phase"));
        });
        ui.end_row();

        ui.label(tr("Pitch"));
        ui.checkbox(&mut s.software_pitch, tr("Tempo slider multiplies record speed"))
            .on_hover_text(tr("Off: the record has full control of speed (default)."));
        ui.end_row();

        ui.label(tr("Threshold"));
        let r = ui.add(egui::Slider::new(&mut s.threshold_db, -80.0..=-20.0).suffix(tr(" dBFS")));
        super::a11y::name(&r, &trf!("Threshold, deck {deck}", deck = crate::app::deck_letter(d)));
        r.on_hover_text(
            tr("Minimum input level accepted as timecode. Lower it for quiet phono-level inputs."),
        );
        ui.end_row();
    });
    if let Some(params) = configure_params(d, &before, &s) {
        app.run("deck.dvs.configure", params);
    }
    if let Some(m) = mode_request {
        app.run("deck.dvs_mode.set", json!({"deck": d + 1, "mode": m.id()}));
    }
}

/// `deck.dvs.configure` parameters for the fields that changed (`None`: nothing changed).
fn configure_params(
    d: usize,
    before: &DvsDeckSettings,
    after: &DvsDeckSettings,
) -> Option<serde_json::Value> {
    let mut p = serde_json::Map::new();
    if after.timecode != before.timecode {
        p.insert("timecode".into(), json!(after.timecode));
    }
    if after.custom_hz != before.custom_hz {
        p.insert("custom_hz".into(), json!(after.custom_hz));
    }
    if after.rpm45 != before.rpm45 {
        p.insert("rpm".into(), json!(if after.rpm45 { "45" } else { "33" }));
    }
    if after.swap != before.swap {
        p.insert("swap".into(), json!(after.swap));
    }
    if after.invert != before.invert {
        p.insert("invert".into(), json!(after.invert));
    }
    if after.software_pitch != before.software_pitch {
        p.insert("software_pitch".into(), json!(after.software_pitch));
    }
    if after.input_pair != before.input_pair {
        let input = djcraft_session::dvs::INPUT_IDS.get(after.input_pair.map_or(0, |i| i as usize + 1));
        p.insert("input".into(), json!(input.copied().unwrap_or("none")));
    }
    if after.threshold_db != before.threshold_db {
        p.insert("threshold_db".into(), json!(after.threshold_db));
    }
    if p.is_empty() {
        return None;
    }
    p.insert("deck".into(), json!(d + 1));
    Some(serde_json::Value::Object(p))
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
            RichText::new(if signal { format!("{speed:+.3}×") } else { tr("no signal").into() })
                .monospace()
                .strong()
                .color(if signal { theme::tokens().dvs_signal } else { theme::tokens().dvs_lost }),
        );
        ui.label(
            RichText::new(trf!("level {level} dBFS", level = format!("{level:5.1}")))
                .small()
                .monospace()
                .color(theme::tokens().dim),
        );
        ui.label(
            RichText::new(trf!("quality {percent} %", percent = format!("{:3.0}", quality * 100.0)))
                .small()
                .monospace()
                .color(theme::tokens().dim),
        );
        position_readout(ui, st);
    });
}

/// Absolute position, its confidence and the wiring the position code revealed.
fn position_readout(ui: &mut egui::Ui, st: &DvsDeckShared) {
    let status = st.position_status();
    if status == PositionStatus::Unsupported {
        return;
    }
    let (shown, _) = effective(st);
    let text = match (status, st.record_position()) {
        (PositionStatus::Locked, Some(rec)) => {
            let t = rec - LEAD_IN_SECS;
            if t < 0.0 {
                trf!("lead-in {seconds} s", seconds = format!("{:.1}", -t))
            } else {
                trf!("needle {time}", time = format!("{}:{:06.3}", (t / 60.0).floor() as u64, t % 60.0))
            }
        }
        (PositionStatus::NoSignal, _) => tr("needle: no signal").into(),
        _ => tr("needle: reading position…").into(),
    };
    let color = if shown == DvsMode::Absolute { theme::tokens().dvs_absolute } else { theme::tokens().dim };
    ui.label(RichText::new(text).small().monospace().color(color));
    if status == PositionStatus::Locked {
        ui.label(
            RichText::new(trf!(
                "confidence {percent} %",
                percent = format!("{:3.0}", st.confidence.get() * 100.0)
            ))
            .small()
            .monospace()
            .color(theme::tokens().dim),
        );
    }
    if let Some(w) = st.wiring().filter(|w| w.reversed()) {
        ui.label(RichText::new(w.describe()).small().color(theme::tokens().warn));
    }
}
