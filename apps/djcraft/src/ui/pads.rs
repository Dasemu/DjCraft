//! Performance pads (with mode selector). The beat grid editor is in `grid_editor.rs`.

use super::a11y::{self, Named};
use super::theme::hot_cue_colors;
use super::{theme, widgets};
use crate::app::DjCraftApp;
use crate::performance::{beats_label, color_to_u32, CueColors, PadMode, NUM_PADS};
use djcraft_engine::deck::{KEY_CUE_SEMITONES, LOOP_ROLL_BEATS};
use djcraft_engine::state::NO_SLICE;
use djcraft_i18n::{tr, trf};
use egui::{Color32, RichText, Vec2};
use serde_json::json;
use std::sync::atomic::Ordering;

/// Longest hot cue / saved loop label accepted.
const MAX_LABEL_CHARS: usize = 32;

/// Pad mode selector + 8 pads.
pub fn row(app: &mut DjCraftApp, ui: &mut egui::Ui, d: usize, compact: bool, accent: Color32) {
    let t = theme::tokens();
    let pad_size =
        if compact { Vec2::new(t.pad_compact_w, t.pad_compact_h) } else { Vec2::new(t.pad_w, t.pad_h) };
    ui.horizontal_wrapped(|ui| {
        if compact {
            ui.spacing_mut().item_spacing.x = t.space_sm;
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
    let combo = egui::ComboBox::from_id_salt(("padmode", d))
        .width(if compact { theme::tokens().pad_mode_compact_w } else { theme::tokens().pad_mode_w })
        .selected_text(RichText::new(tr(cur.label())).size(theme::tokens().font_small).strong())
        .show_ui(ui, |ui| {
            for m in PadMode::ALL {
                ui.selectable_value(&mut chosen, m, tr(m.label())).on_hover_text(tr(m.help()));
            }
        })
        .response
        .on_hover_text(tr(cur.help()));
    a11y::combo(&combo, &trf!("Pad mode, deck {deck}", deck = crate::app::deck_letter(d)), tr(cur.label()));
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
                None => trf!("+L{n}", n = i + 1),
                Some(l) if l.label.is_empty() => trf!("L{n}", n = i + 1),
                Some(l) => short(&l.label, 6),
            };
            let color = if slot.is_some() { theme::tokens().good } else { theme::tokens().dim };
            (label, color, app.saved_loop_active(d, i))
        }
    };
    let r = widgets::pad(ui, &label, color, lit, size);
    // Accessibility: the pad's label, what it does in this mode, and the deck.
    let pad_name = trf!(
        "{label}: {mode} pad {n}, deck {deck}",
        label = label,
        mode = tr(mode.label()),
        n = i + 1,
        deck = crate::app::deck_letter(d)
    );
    a11y::toggle(&r, &pad_name, lit);
    a11y::describe(&r, tr("Space or Enter: press (hold to preview) · Delete: clear · Shift+F10: menu"));
    let r = match mode {
        PadMode::HotCue if cue_set => r.on_hover_text(if perf.cue_label(i).is_empty() {
            trf!("Hot cue {n} · right-click: label, colour, delete", n = i + 1)
        } else {
            trf!(
                "Hot cue {n}: {label} · right-click: label, colour, delete",
                n = i + 1,
                label = perf.cue_label(i)
            )
        }),
        PadMode::HotCue => r.on_hover_text(trf!("Set hot cue {n}", n = i + 1)),
        PadMode::SavedLoop => {
            r.on_hover_text(tr("Click: save active loop / recall · right-click: label, delete"))
        }
        _ => r,
    };

    // Press/release edge detection (primary button, no shift).
    let shift = ui.input(|inp| inp.modifiers.shift);
    // Space or Enter held on the focused pad press it as the mouse button does.
    a11y::key_hold(&r);
    let down = (r.is_pointer_button_down_on() && ui.input(|inp| inp.pointer.primary_down()) && !shift)
        || a11y::key_held(&r);
    let was = app.view.pad_held[d][i];
    let pad_cmd = |pressed: bool| json!({"deck": d + 1, "index": i + 1, "pressed": pressed});
    if down != was {
        app.view.pad_held[d][i] = down;
        app.run("deck.pad", pad_cmd(down));
    } else if !down && !was && !shift && r.clicked() && !a11y::clicked_by_key(&r) {
        // Press and release inside one frame: still a tap.
        app.run("deck.pad", pad_cmd(true));
        app.run("deck.pad", pad_cmd(false));
    }
    let delete_key = r.has_focus() && ui.input(|inp| inp.key_pressed(egui::Key::Delete));
    if (shift && r.clicked()) || delete_key {
        match mode {
            PadMode::HotCue => app.run("deck.hot_cue.delete", json!({"deck": d + 1, "index": i + 1})),
            PadMode::SavedLoop => app.run("deck.saved_loop.delete", json!({"deck": d + 1, "index": i + 1})),
            _ => {}
        }
    }

    match mode {
        PadMode::HotCue if cue_set => {
            a11y::context_menu(ui, &r, &mut |ui| hot_cue_menu(app, ui, d, i));
        }
        PadMode::SavedLoop => {
            a11y::context_menu(ui, &r, &mut |ui| saved_loop_menu(app, ui, d, i));
        }
        _ => {}
    }
}

fn hot_cue_menu(app: &mut DjCraftApp, ui: &mut egui::Ui, d: usize, i: usize) {
    ui.label(RichText::new(trf!("Hot cue {n}", n = i + 1)).strong());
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
        ui.label(tr("Label"));
        let mut label = meta.label.clone();
        if ui
            .add(
                egui::TextEdit::singleline(&mut label)
                    .char_limit(MAX_LABEL_CHARS)
                    .desired_width(theme::tokens().field_sm),
            )
            .labelled(&trf!("Hot cue {n} label", n = i + 1))
            .changed()
        {
            app.run("deck.hot_cue.style", with(json!({"label": label})));
        }
    });
    ui.horizontal(|ui| {
        for (k, c) in hot_cue_colors().iter().enumerate() {
            let selected = meta.color.map(|v| v == color_to_u32(*c)).unwrap_or(k == i);
            let (rect, resp) =
                ui.allocate_exact_size(Vec2::splat(theme::tokens().interact_h), egui::Sense::click());
            a11y::toggle(&resp, &trf!("Colour {n}", n = k + 1), selected);
            ui.painter().rect_filled(rect, theme::tokens().radius_sm, *c);
            if selected {
                ui.painter().rect_stroke(
                    rect,
                    theme::tokens().radius_sm,
                    (theme::tokens().stroke_medium, theme::tokens().focus_ring),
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
    if ui.button(tr("Delete hot cue")).clicked() {
        app.run("deck.hot_cue.delete", target);
        ui.close_menu();
    }
}

fn saved_loop_menu(app: &mut DjCraftApp, ui: &mut egui::Ui, d: usize, i: usize) {
    ui.label(RichText::new(trf!("Saved loop {n}", n = i + 1)).strong());
    let target = json!({"deck": d + 1, "index": i + 1});
    if let Some(Some(l)) = app.decks[d].perf.saved_loops.get(i).cloned() {
        ui.horizontal(|ui| {
            ui.label(tr("Label"));
            let mut label = l.label.clone();
            if ui
                .add(
                    egui::TextEdit::singleline(&mut label)
                        .char_limit(MAX_LABEL_CHARS)
                        .desired_width(theme::tokens().field_sm),
                )
                .labelled(&trf!("Saved loop {n} label", n = i + 1))
                .changed()
            {
                app.run("deck.saved_loop.label", json!({"deck": d + 1, "index": i + 1, "label": label}));
            }
        });
        ui.label(
            RichText::new(trf!(
                "{start} s – {end} s",
                start = format!("{:.2}", l.start_secs),
                end = format!("{:.2}", l.end_secs)
            ))
            .small()
            .color(theme::tokens().dim),
        );
    }
    if ui.button(tr("Save active loop here")).clicked() {
        app.run("deck.saved_loop.save", target.clone());
        ui.close_menu();
    }
    if app.decks[d].perf.saved_loops.get(i).is_some_and(|l| l.is_some()) && ui.button(tr("Delete")).clicked()
    {
        app.run("deck.saved_loop.delete", target);
        ui.close_menu();
    }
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
