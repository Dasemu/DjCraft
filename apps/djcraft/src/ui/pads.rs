//! Performance pads (with mode selector) and the beat grid editor row.

use super::theme::hot_cue_colors;
use super::{theme, widgets};
use crate::app::DjCraftApp;
use crate::performance::{beats_label, color_to_u32, CueColors, PadMode, NUM_PADS};
use djcraft_engine::deck::{KEY_CUE_SEMITONES, LOOP_ROLL_BEATS};
use djcraft_engine::state::NO_SLICE;
use egui::{Color32, RichText, Vec2};
use serde_json::json;
use std::sync::atomic::Ordering;

/// Longest hot cue / saved loop label accepted.
const MAX_LABEL_CHARS: usize = 32;

/// Pad mode selector + 8 pads.
pub fn row(app: &mut DjCraftApp, ui: &mut egui::Ui, d: usize, compact: bool, accent: Color32) {
    let pad_size = Vec2::new(if compact { 36.0 } else { 46.0 }, if compact { 24.0 } else { 30.0 });
    ui.horizontal(|ui| {
        if compact {
            ui.spacing_mut().item_spacing.x = 4.0;
        }
        mode_selector(app, ui, d, compact);
        for i in 0..NUM_PADS {
            pad(app, ui, d, i, pad_size, accent);
        }
    });
}

fn mode_selector(app: &mut DjCraftApp, ui: &mut egui::Ui, d: usize, compact: bool) {
    let cur = app.decks[d].perf.pad_mode;
    let mut chosen = cur;
    egui::ComboBox::from_id_salt(("padmode", d))
        .width(if compact { 52.0 } else { 64.0 })
        .selected_text(RichText::new(cur.label()).size(theme::tokens().font_small).strong())
        .show_ui(ui, |ui| {
            for m in PadMode::ALL {
                ui.selectable_value(&mut chosen, m, m.label()).on_hover_text(m.help());
            }
        })
        .response
        .on_hover_text(cur.help());
    if chosen != cur {
        let name = djcraft_midi::action::PAD_MODE_NAMES.get(chosen.index()).copied().unwrap_or("hot_cue");
        app.run("deck.pad_mode.set", json!({"deck": d + 1, "mode": name}));
    }
}

fn pad(app: &mut DjCraftApp, ui: &mut egui::Ui, d: usize, i: usize, size: Vec2, accent: Color32) {
    let shared = app.engine.shared().clone();
    let Some(st) = shared.decks.get(d) else {
        return;
    };
    let perf = &app.decks[d].perf;
    let mode = perf.pad_mode;
    let cue_set = st.hot_cues.get(i).is_some_and(|c| !c.get().is_nan());
    let (label, color, lit) = match mode {
        PadMode::HotCue => {
            let l = perf.cue_label(i);
            let label = match (cue_set, l.is_empty()) {
                (false, _) => format!("+{}", i + 1),
                (true, true) => format!("{}", i + 1),
                (true, false) => short(l, 6),
            };
            (label, perf.cue_color(i), cue_set)
        }
        PadMode::Roll => (
            beats_label(LOOP_ROLL_BEATS[i]),
            theme::tokens().good,
            perf.held[i] && st.loop_roll.load(Ordering::Relaxed),
        ),
        PadMode::Slice => {
            let slice = st.slice.load(Ordering::Relaxed);
            ((i + 1).to_string(), accent, slice != NO_SLICE && slice as usize == i)
        }
        PadMode::Keys => {
            let s = KEY_CUE_SEMITONES[i];
            let label = if s > 0.0 { format!("+{s}") } else { format!("{s}") };
            let cue_color = perf.last_hot_cue.map(|c| perf.cue_color(c)).unwrap_or(theme::tokens().warn);
            (label, cue_color, perf.key_pad == Some(i) && st.key_cue.load(Ordering::Relaxed))
        }
        PadMode::SavedLoop => {
            let slot = &perf.saved_loops[i];
            let label = match slot {
                None => format!("+L{}", i + 1),
                Some(l) if l.label.is_empty() => format!("L{}", i + 1),
                Some(l) => short(&l.label, 6),
            };
            let color = if slot.is_some() { theme::tokens().good } else { theme::tokens().dim };
            (label, color, app.saved_loop_active(d, i))
        }
    };
    let r = widgets::pad(ui, &label, color, lit, size);
    let r = match mode {
        PadMode::HotCue if cue_set => r.on_hover_text(format!(
            "Hot cue {}{} · right-click: label, colour, delete",
            i + 1,
            if perf.cue_label(i).is_empty() { String::new() } else { format!(": {}", perf.cue_label(i)) }
        )),
        PadMode::HotCue => r.on_hover_text(format!("Set hot cue {}", i + 1)),
        PadMode::SavedLoop => {
            r.on_hover_text("Click: save active loop / recall · right-click: label, delete")
        }
        _ => r,
    };

    // Press/release edge detection (primary button, no shift).
    let shift = ui.input(|inp| inp.modifiers.shift);
    let down = r.is_pointer_button_down_on() && ui.input(|inp| inp.pointer.primary_down()) && !shift;
    let was = app.view.pad_held[d][i];
    let pad_cmd = |pressed: bool| json!({"deck": d + 1, "index": i + 1, "pressed": pressed});
    if down != was {
        app.view.pad_held[d][i] = down;
        app.run("deck.pad", pad_cmd(down));
    } else if !down && !was && !shift && r.clicked() {
        // Press and release inside one frame: still a tap.
        app.run("deck.pad", pad_cmd(true));
        app.run("deck.pad", pad_cmd(false));
    }
    if shift && r.clicked() {
        match mode {
            PadMode::HotCue => app.run("deck.hot_cue.delete", json!({"deck": d + 1, "index": i + 1})),
            PadMode::SavedLoop => app.run("deck.saved_loop.delete", json!({"deck": d + 1, "index": i + 1})),
            _ => {}
        }
    }

    match mode {
        PadMode::HotCue if cue_set => {
            r.context_menu(|ui| hot_cue_menu(app, ui, d, i));
        }
        PadMode::SavedLoop => {
            r.context_menu(|ui| saved_loop_menu(app, ui, d, i));
        }
        _ => {}
    }
}

fn hot_cue_menu(app: &mut DjCraftApp, ui: &mut egui::Ui, d: usize, i: usize) {
    ui.label(RichText::new(format!("Hot cue {}", i + 1)).strong());
    let Some(meta) = app.decks[d].perf.cue_meta.get(i).cloned() else {
        return;
    };
    let target = json!({"deck": d + 1, "index": i + 1});
    let with = |extra: serde_json::Value| {
        let mut p = target.clone();
        if let (Some(p), serde_json::Value::Object(e)) = (p.as_object_mut(), extra) {
            p.extend(e);
        }
        p
    };
    ui.horizontal(|ui| {
        ui.label("Label");
        let mut label = meta.label.clone();
        if ui
            .add(egui::TextEdit::singleline(&mut label).char_limit(MAX_LABEL_CHARS).desired_width(120.0))
            .changed()
        {
            app.run("deck.hot_cue.style", with(json!({"label": label})));
        }
    });
    ui.horizontal(|ui| {
        for (k, c) in hot_cue_colors().iter().enumerate() {
            let selected = meta.color.map(|v| v == color_to_u32(*c)).unwrap_or(k == i);
            let (rect, resp) = ui.allocate_exact_size(Vec2::splat(18.0), egui::Sense::click());
            ui.painter().rect_filled(rect, 3.0, *c);
            if selected {
                ui.painter().rect_stroke(
                    rect,
                    3.0,
                    (2.0, theme::tokens().focus_ring),
                    egui::StrokeKind::Inside,
                );
            }
            if resp.clicked() {
                let style =
                    if k == i { json!({"default_color": true}) } else { json!({"color": color_to_u32(*c)}) };
                app.run("deck.hot_cue.style", with(style));
            }
        }
    });
    ui.separator();
    if ui.button("Delete hot cue").clicked() {
        app.run("deck.hot_cue.delete", target);
        ui.close_menu();
    }
}

fn saved_loop_menu(app: &mut DjCraftApp, ui: &mut egui::Ui, d: usize, i: usize) {
    ui.label(RichText::new(format!("Saved loop {}", i + 1)).strong());
    let target = json!({"deck": d + 1, "index": i + 1});
    if let Some(Some(l)) = app.decks[d].perf.saved_loops.get(i).cloned() {
        ui.horizontal(|ui| {
            ui.label("Label");
            let mut label = l.label.clone();
            if ui
                .add(egui::TextEdit::singleline(&mut label).char_limit(MAX_LABEL_CHARS).desired_width(120.0))
                .changed()
            {
                app.run("deck.saved_loop.label", json!({"deck": d + 1, "index": i + 1, "label": label}));
            }
        });
        ui.label(
            RichText::new(format!("{:.2} s – {:.2} s", l.start_secs, l.end_secs))
                .small()
                .color(theme::tokens().dim),
        );
    }
    if ui.button("Save active loop here").clicked() {
        app.run("deck.saved_loop.save", target.clone());
        ui.close_menu();
    }
    if app.decks[d].perf.saved_loops.get(i).is_some_and(|l| l.is_some()) && ui.button("Delete").clicked() {
        app.run("deck.saved_loop.delete", target);
        ui.close_menu();
    }
}

/// Beat grid editor row: TAP, ×2, ÷2, anchor here, nudge, fine BPM.
pub fn grid_row(app: &mut DjCraftApp, ui: &mut egui::Ui, d: usize, compact: bool) {
    let shared = app.engine.shared().clone();
    let Some(st) = shared.decks.get(d) else {
        return;
    };
    let grid_bpm = st.track_bpm.get();
    let has_grid = grid_bpm > 0.0 && st.loaded.load(Ordering::Relaxed);
    ui.horizontal(|ui| {
        if compact {
            ui.spacing_mut().item_spacing.x = 3.0;
        } else {
            ui.label(RichText::new("GRID").small().strong().color(theme::tokens().dim));
        }
        let taps = app.decks[d].perf.tap.count();
        if widgets::toggle(ui, "TAP", false, theme::tokens().accent)
            .on_hover_text(format!("Tap tempo (average of up to 8 intervals) · taps: {taps}"))
            .clicked()
        {
            app.run("deck.grid.tap", json!({"deck": d + 1}));
        }
        ui.add_enabled_ui(has_grid, |ui| {
            if ui.small_button("×2").on_hover_text("Double the grid BPM").clicked() {
                app.run("deck.grid.scale", json!({"deck": d + 1, "factor": 2.0}));
            }
            if ui.small_button("÷2").on_hover_text("Halve the grid BPM").clicked() {
                app.run("deck.grid.scale", json!({"deck": d + 1, "factor": 0.5}));
            }
            if ui
                .small_button("1ST")
                .on_hover_text("Put the first beat (grid anchor) at the playhead")
                .clicked()
            {
                app.run("deck.grid.anchor", json!({"deck": d + 1}));
            }
            let nudge = |ui: &egui::Ui| if ui.input(|i| i.modifiers.shift) { 1.0 } else { 5.0 };
            if ui.small_button("◀").on_hover_text("Move the grid earlier (5 ms, shift: 1 ms)").clicked() {
                let ms = nudge(ui);
                app.run("deck.grid.shift", json!({"deck": d + 1, "ms": -ms}));
            }
            if ui.small_button("▶").on_hover_text("Move the grid later (5 ms, shift: 1 ms)").clicked() {
                let ms = nudge(ui);
                app.run("deck.grid.shift", json!({"deck": d + 1, "ms": ms}));
            }
            for (label, delta) in [("−.1", -0.1), ("−.01", -0.01)] {
                if ui.small_button(label).on_hover_text("Lower the grid BPM").clicked() {
                    app.run("deck.grid.bpm.adjust", json!({"deck": d + 1, "delta": delta}));
                }
            }
            ui.label(RichText::new(format!("{grid_bpm:.2}")).monospace().color(theme::tokens().text));
            for (label, delta) in [("+.01", 0.01), ("+.1", 0.1)] {
                if ui.small_button(label).on_hover_text("Raise the grid BPM").clicked() {
                    app.run("deck.grid.bpm.adjust", json!({"deck": d + 1, "delta": delta}));
                }
            }
        });
    });
}

/// Truncate a label to `n` characters (with an ellipsis).
fn short(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(n.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}
