//! The beat grid editor rows under a deck's pads (shown with the GRID button).
//!
//! Every control runs a registered `deck.grid.*` command (`djcraft_session::grid`), so each edit
//! also works from the keyboard layer, a controller mapping and automation. Buttons are plain
//! egui buttons: Tab reaches them and Space/Enter presses them.

use super::a11y::{self, Named};
use super::{theme, widgets};
use crate::app::DjCraftApp;
use djcraft_analysis::BarSource;
use djcraft_i18n::{tr, trf};
use egui::{RichText, Ui};
use serde_json::json;
use std::sync::atomic::Ordering;

/// Grid editor: the tempo row (tap, ×2/÷2, beat at playhead, move, fine tempo) and the anchor
/// row (add/move/delete anchors, segment tempo, re-analysis).
pub fn rows(app: &mut DjCraftApp, ui: &mut Ui, d: usize, compact: bool) {
    let deck_no = d + 1;
    let loaded = app.engine.shared().decks.get(d).is_some_and(|st| st.loaded.load(Ordering::Relaxed));
    let map = app.deck_grid(d).cloned();
    let pos = app.playhead_secs(d);
    let has_grid = loaded && map.is_some();
    let local_bpm = map.as_deref().map(|m| m.bpm_at(pos)).unwrap_or(0.0);
    let variable = map.as_deref().is_some_and(|m| m.is_variable());
    let fine = |ui: &Ui| ui.input(|i| i.modifiers.shift);
    // Accessibility: names say what each short or symbol label does, and on which deck.
    let letter = crate::app::deck_letter(d);

    ui.horizontal(|ui| {
        if compact {
            ui.spacing_mut().item_spacing.x = 3.0;
        } else {
            ui.label(RichText::new(tr("GRID")).small().strong().color(theme::tokens().dim));
        }
        let taps = app.decks[d].perf.tap.count();
        let tap = widgets::toggle(ui, tr("TAP"), false, theme::tokens().accent);
        a11y::button(&tap, &trf!("TAP: tap the grid tempo, deck {deck}", deck = letter));
        if tap
            .on_hover_text(trf!(
                "Tap tempo for the grid segment at the playhead (average of up to 8 intervals) · taps: {taps}",
                taps = taps
            ))
            .clicked()
        {
            app.run("deck.grid.tap", json!({"deck": deck_no}));
        }
        ui.add_enabled_ui(has_grid, |ui| {
            if ui.small_button("×2").named(&trf!("Double the grid tempo, deck {deck}", deck = letter)).on_hover_text(tr("Double every tempo of the grid")).clicked() {
                app.run("deck.grid.scale", json!({"deck": deck_no, "factor": "double"}));
            }
            if ui.small_button("÷2").named(&trf!("Halve the grid tempo, deck {deck}", deck = letter)).on_hover_text(tr("Halve every tempo of the grid")).clicked() {
                app.run("deck.grid.scale", json!({"deck": deck_no, "factor": "halve"}));
            }
            if ui
                .small_button(tr("1ST"))
                .named(&trf!("1ST: put a beat at the playhead, deck {deck}", deck = letter))
                .on_hover_text(tr("Put a beat at the playhead (a steady grid moves its first beat here)"))
                .clicked()
            {
                app.run("deck.grid.first_beat_here", json!({"deck": deck_no}));
            }
            if ui.small_button("◀").named(&trf!("Move the grid earlier, deck {deck}", deck = letter)).on_hover_text(tr("Move the whole grid earlier (5 ms, shift: 1 ms)")).clicked()
            {
                let ms = if fine(ui) { -1.0 } else { -5.0 };
                app.run("deck.grid.shift", json!({"deck": deck_no, "ms": ms}));
            }
            if ui.small_button("▶").named(&trf!("Move the grid later, deck {deck}", deck = letter)).on_hover_text(tr("Move the whole grid later (5 ms, shift: 1 ms)")).clicked()
            {
                let ms = if fine(ui) { 1.0 } else { 5.0 };
                app.run("deck.grid.shift", json!({"deck": deck_no, "ms": ms}));
            }
            for (label, delta) in [("−.1", -0.1), ("−.01", -0.01)] {
                if ui
                    .small_button(label)
                    .named(&trf!("{step}: lower the segment tempo, deck {deck}", step = label, deck = letter))
                    .on_hover_text(tr("Lower the tempo of the segment at the playhead"))
                    .clicked()
                {
                    app.run("deck.grid.bpm.adjust", json!({"deck": deck_no, "delta": delta}));
                }
            }
            ui.label(RichText::new(format!("{local_bpm:.2}")).monospace().color(theme::tokens().text))
                .on_hover_text(tr("Grid tempo at the playhead"));
            for (label, delta) in [("+.01", 0.01), ("+.1", 0.1)] {
                if ui
                    .small_button(label)
                    .named(&trf!("{step}: raise the segment tempo, deck {deck}", step = label, deck = letter))
                    .on_hover_text(tr("Raise the tempo of the segment at the playhead"))
                    .clicked()
                {
                    app.run("deck.grid.bpm.adjust", json!({"deck": deck_no, "delta": delta}));
                }
            }
        });
    });

    ui.horizontal(|ui| {
        if compact {
            ui.spacing_mut().item_spacing.x = 3.0;
        } else {
            ui.label(RichText::new(tr("ANCHORS")).small().strong().color(theme::tokens().dim));
        }
        let count = map.as_deref().map(|m| m.len()).unwrap_or(0);
        ui.label(RichText::new(count.to_string()).monospace().color(theme::tokens().text)).on_hover_text(
            if variable {
                tr("Anchors in the grid: the tempo changes at each one")
            } else {
                tr("One anchor: the tempo is steady")
            },
        );
        ui.add_enabled_ui(has_grid, |ui| {
            if ui
                .small_button(tr("ADD"))
                .named(&trf!("ADD: anchor the nearest beat at the playhead, deck {deck}", deck = letter))
                .on_hover_text(tr(
                    "Add an anchor: pin the nearest beat to the playhead (put the playhead on a beat first)",
                ))
                .clicked()
            {
                app.run("deck.grid.anchor.add", json!({"deck": deck_no}));
            }
            if ui
                .small_button("A◀")
                .named(&trf!("Move the nearest anchor earlier, deck {deck}", deck = letter))
                .on_hover_text(tr("Move the anchor nearest the playhead earlier (5 ms, shift: 1 ms)"))
                .clicked()
            {
                let ms = if fine(ui) { -1.0 } else { -5.0 };
                app.run("deck.grid.anchor.move", json!({"deck": deck_no, "ms": ms}));
            }
            if ui
                .small_button("A▶")
                .named(&trf!("Move the nearest anchor later, deck {deck}", deck = letter))
                .on_hover_text(tr("Move the anchor nearest the playhead later (5 ms, shift: 1 ms)"))
                .clicked()
            {
                let ms = if fine(ui) { 1.0 } else { 5.0 };
                app.run("deck.grid.anchor.move", json!({"deck": deck_no, "ms": ms}));
            }
            ui.add_enabled_ui(variable, |ui| {
                if ui
                    .small_button(tr("DEL"))
                    .named(&trf!("DEL: delete the nearest anchor, deck {deck}", deck = letter))
                    .on_hover_text(tr("Delete the anchor nearest the playhead"))
                    .clicked()
                {
                    app.run("deck.grid.anchor.delete", json!({"deck": deck_no}));
                }
            });
            // Segment tempo: follows the playhead until edited, then SET (or Enter) applies it.
            let id = egui::Id::new(("grid_segment_bpm", d));
            let (mut bpm, edited) =
                ui.data_mut(|m| m.get_temp::<(f64, bool)>(id)).unwrap_or((local_bpm, false));
            if !edited {
                bpm = local_bpm.clamp(20.0, 400.0);
            }
            let resp = ui
                .add(egui::DragValue::new(&mut bpm).range(20.0..=400.0).speed(0.05).max_decimals(2))
                .labelled(&trf!("Segment tempo in BPM, deck {deck}", deck = letter))
                .on_hover_text(tr("Segment tempo: the BPM SET gives the grid segment at the playhead"));
            let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let set = ui
                .small_button(tr("SET"))
                .named(&trf!("SET: give the segment this tempo, deck {deck}", deck = letter))
                .on_hover_text(tr("Give the segment at the playhead this tempo"))
                .clicked();
            let edited = (edited || resp.changed()) && !(set || enter);
            ui.data_mut(|m| m.insert_temp(id, (bpm, edited)));
            if set || enter {
                app.run("deck.grid.bpm.set", json!({"deck": deck_no, "bpm": bpm}));
            }
        });
        ui.add_enabled_ui(loaded && !app.decks[d].grid.analysing(), |ui| {
            if ui
                .small_button(tr("STEADY"))
                .named(&trf!("STEADY: re-analyse as one tempo, deck {deck}", deck = letter))
                .on_hover_text(tr("Re-analyse the grid as one steady tempo"))
                .clicked()
            {
                app.run("deck.grid.reanalyze", json!({"deck": deck_no, "mode": "steady"}));
            }
            if ui
                .small_button(tr("VARIABLE"))
                .named(&trf!("VARIABLE: re-analyse following the tempo, deck {deck}", deck = letter))
                .on_hover_text(tr(
                    "Re-analyse the grid following a tempo that moves (live recordings, tempo changes)",
                ))
                .clicked()
            {
                app.run("deck.grid.reanalyze", json!({"deck": deck_no, "mode": "variable"}));
            }
        });
        if app.decks[d].grid.analysing() {
            ui.label(RichText::new(tr("Analysing…")).small().color(theme::tokens().dim));
        }
    });

    bars_row(app, ui, d, compact);
}

/// Height a bars row needs (points).
const BARS_ROW_HEIGHT: f32 = 22.0;

/// Bars row: where beat 1 is (with "bar position guessed" when nothing detected or set it),
/// "beat 1 here", shifting the bar lines, and the beats per bar.
fn bars_row(app: &mut DjCraftApp, ui: &mut Ui, d: usize, compact: bool) {
    // A compact (4-deck) panel shows this row only when it would be drawn in full (the panel
    // below is not covered by the library), as for the FX row and the stem strip;
    // `deck.grid.downbeat`, `deck.grid.bar_shift` and `deck.grid.beats_per_bar` do the same
    // without it.
    if compact && ui.clip_rect().bottom() - ui.cursor().top() < BARS_ROW_HEIGHT {
        return;
    }
    let deck_no = d + 1;
    let letter = crate::app::deck_letter(d);
    let loaded = app.engine.shared().decks.get(d).is_some_and(|st| st.loaded.load(Ordering::Relaxed));
    let map = app.deck_grid(d).cloned();
    let has_grid = loaded && map.is_some();
    let bars = map.as_deref().map(|m| *m.bars()).unwrap_or_default();
    let beat_in_bar = map
        .as_deref()
        .map(|m| m.beat_in_bar(m.beat_at(app.playhead_secs(d))).floor() as u32 + 1)
        .unwrap_or(1);
    ui.horizontal(|ui| {
        if compact {
            ui.spacing_mut().item_spacing.x = 3.0;
        } else {
            ui.label(RichText::new(tr("BARS")).small().strong().color(theme::tokens().dim));
        }
        let status = match bars.source {
            BarSource::Guessed => tr("bar position guessed").to_string(),
            BarSource::Detected => {
                trf!("bars detected ({percent}% sure)", percent = (bars.confidence * 100.0).round() as u32)
            }
            BarSource::Imported => tr("bars imported").to_string(),
            BarSource::Manual => tr("bars set by hand").to_string(),
        };
        let colour = if bars.is_guessed() { theme::tokens().warn } else { theme::tokens().dim };
        let shown =
            if has_grid { format!("{beat_in_bar}/{}", bars.beats_per_bar) } else { String::from("–") };
        ui.label(RichText::new(shown).monospace().color(theme::tokens().text))
            .on_hover_text(tr("Beat of the bar at the playhead, and beats per bar"));
        ui.label(RichText::new(if has_grid { status } else { String::new() }).small().color(colour));
        ui.add_enabled_ui(has_grid, |ui| {
            if ui
                .small_button(tr("BEAT 1"))
                .named(&trf!(
                    "BEAT 1: make the nearest beat the first beat of a bar, deck {deck}",
                    deck = letter
                ))
                .on_hover_text(tr("Make the beat nearest the playhead beat 1 of a bar"))
                .clicked()
            {
                app.run("deck.grid.downbeat", json!({"deck": deck_no}));
            }
            if ui
                .small_button("B◀")
                .named(&trf!("Move the bar lines one beat earlier, deck {deck}", deck = letter))
                .on_hover_text(tr("Move the bar lines one beat earlier"))
                .clicked()
            {
                app.run("deck.grid.bar_shift", json!({"deck": deck_no, "beats": -1}));
            }
            if ui
                .small_button("B▶")
                .named(&trf!("Move the bar lines one beat later, deck {deck}", deck = letter))
                .on_hover_text(tr("Move the bar lines one beat later"))
                .clicked()
            {
                app.run("deck.grid.bar_shift", json!({"deck": deck_no, "beats": 1}));
            }
            let mut per = u32::from(bars.beats_per_bar);
            let resp = ui
                .add(egui::DragValue::new(&mut per).range(2..=12).speed(0.05))
                .labelled(&trf!("Beats per bar, deck {deck}", deck = letter))
                .on_hover_text(tr("Beats in a bar (4 unless the track is in 3/4 or another metre)"));
            if resp.changed() && per != u32::from(bars.beats_per_bar) {
                app.run("deck.grid.beats_per_bar", json!({"deck": deck_no, "beats": per}));
            }
        });
    });
}
