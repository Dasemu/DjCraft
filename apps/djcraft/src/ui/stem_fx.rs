//! Per-stem effects panel: which stems each FX slot of a deck processes and a filter on every
//! stem. It sits behind one small button in the stem strip (so the 4-deck layout does not grow)
//! and a compact routing button in each FX slot. Every change is a `deck.stem.*` command.

use super::a11y::{self, Named};
use super::{theme, widgets};
use crate::app::{deck_letter, DjCraftApp};
use djcraft_engine::{Stem, NUM_FX_SLOTS};
use djcraft_i18n::{msg, tr, trf};
use egui::{Color32, RichText};
use serde_json::json;
use std::sync::atomic::Ordering;

/// Routing bits of "all stems" (see `djcraft_session::stem_fx`).
const ALL: u8 = djcraft_session::stem_fx::ALL;

/// Whether the deck has any stem routing or stem filter set.
fn any_set(app: &DjCraftApp, d: usize) -> bool {
    let c = &app.decks[d].stems;
    c.fx_routing.iter().any(|b| *b & ALL != ALL) || c.filter.iter().any(|p| *p != 0.0)
}

fn stems_ready(app: &DjCraftApp, d: usize) -> bool {
    app.engine.shared().decks.get(d).is_some_and(|s| s.stems.available.load(Ordering::Relaxed))
}

/// Short name of a routing for a small button: `All`, or the initials of the stems.
fn summary(bits: u8) -> String {
    if bits & ALL == ALL {
        return tr("All").to_string();
    }
    Stem::ALL
        .iter()
        .filter(|s| bits & (1 << s.index()) != 0)
        .map(|s| tr(s.label()).chars().take(1).collect::<String>())
        .collect::<Vec<_>>()
        .join("+")
}

/// The sentence shown wherever a routing cannot act because the stems are not there yet.
fn inactive_note() -> String {
    msg("Stem routing is inactive until the stems are ready; the effects process the whole deck signal.")
}

/// One row of chips: `All` and a toggle per stem. A click sends `deck.stem.fx.route`.
fn route_chips(app: &mut DjCraftApp, ui: &mut egui::Ui, d: usize, slot: usize, accent: Color32) {
    let bits = app.decks[d].stems.fx_routing[slot];
    let letter = deck_letter(d);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = theme::tokens().space_tight;
        let all = widgets::toggle(ui, tr("All"), bits & ALL == ALL, accent)
            .on_hover_text(tr("Process the whole deck signal"));
        a11y::toggle(
            &all,
            &trf!("All: effect {slot} processes every stem, deck {deck}", slot = slot + 1, deck = letter),
            bits & ALL == ALL,
        );
        if all.clicked() {
            app.run("deck.stem.fx.route", json!({"deck": d + 1, "slot": slot + 1, "stems": "all"}));
        }
        for stem in Stem::ALL {
            let on = bits & ALL != ALL && bits & (1 << stem.index()) != 0;
            let r = widgets::toggle(ui, tr(stem.label()), on, accent).on_hover_text(trf!(
                "Process {stem} in this effect (more than one can be chosen)",
                stem = tr(stem.label())
            ));
            a11y::toggle(
                &r,
                &trf!(
                    "{stem}: effect {slot} processes it, deck {deck}",
                    stem = tr(stem.label()),
                    slot = slot + 1,
                    deck = letter
                ),
                on,
            );
            if r.clicked() {
                app.run("deck.stem.fx.route", json!({"deck": d + 1, "slot": slot + 1, "stem": stem.id()}));
            }
        }
    });
}

/// Content of the stem effects popup: a filter per stem and the routing of every slot.
fn panel(app: &mut DjCraftApp, ui: &mut egui::Ui, d: usize, accent: Color32) {
    let ready = stems_ready(app, d);
    ui.label(RichText::new(tr("Stem filters")).strong());
    let filters = app.decks[d].stems.filter;
    for stem in Stem::ALL {
        let mut v = filters[stem.index()];
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr(stem.label())).small()).on_hover_text(tr(
                "Filter on this stem only: left of the centre is a low-pass, right of it a high-pass.",
            ));
            ui.spacing_mut().slider_width = theme::tokens().slider_lg;
            let r = ui.add(egui::Slider::new(&mut v, -1.0..=1.0).show_value(false)).on_hover_text(trf!(
                "{stem} filter: {value} (double-click to switch it off)",
                stem = tr(stem.label()),
                value = format!("{v:+.2}")
            ));
            // Accessibility: egui's slider takes the arrow keys; Delete switches it off, as a
            // double-click does.
            a11y::name(
                &r,
                &trf!("{stem} filter, deck {deck}", stem = tr(stem.label()), deck = deck_letter(d)),
            );
            a11y::value_text(&r, &super::mixer::filter_text(v));
            let off_key = r.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Delete));
            if r.double_clicked() || off_key {
                app.run("deck.stem.filter", json!({"deck": d + 1, "stem": stem.id(), "value": 0.0}));
            } else if r.changed() {
                app.run("deck.stem.filter", json!({"deck": d + 1, "stem": stem.id(), "value": v}));
            }
        });
    }
    ui.separator();
    ui.label(RichText::new(tr("Effect slots process")).strong());
    for slot in 0..NUM_FX_SLOTS {
        ui.horizontal(|ui| {
            ui.label(RichText::new(trf!("Slot {n}", n = slot + 1)).small());
            route_chips(app, ui, d, slot, accent);
        });
    }
    ui.add_space(theme::tokens().space_xs);
    ui.horizontal(|ui| {
        if ui
            .small_button(tr("Reset"))
            .named(&trf!("Reset the stem effects, deck {deck}", deck = deck_letter(d)))
            .on_hover_text(tr("Every slot back to all stems, filters off"))
            .clicked()
        {
            app.run("deck.stem.fx.reset", json!({"deck": d + 1}));
        }
        if !ready {
            ui.label(RichText::new(inactive_note()).small().color(theme::tokens().warn));
        }
    });
}

/// The button in the stem strip. Lit while a routing or filter is set.
pub fn button(app: &mut DjCraftApp, ui: &mut egui::Ui, d: usize, accent: Color32, narrow: bool) {
    let set = any_set(app, d);
    let text = if narrow { tr("FX") } else { tr("Stem FX") };
    let mut label = RichText::new(text).small();
    if set {
        label = label.strong().color(accent);
    }
    let (mut escape, mut drawn) = (false, false);
    let r = ui.menu_button(label, |ui| {
        drawn = true;
        panel(app, ui, d, accent);
        escape = close_on_escape(ui);
    });
    // Accessibility: the visible label first, then what it opens and on which deck.
    let name = trf!("{label}: stem effects, deck {deck}", label = text, deck = deck_letter(d));
    a11y::button(&r.response, &name);
    a11y::menu_focus_back(&r.response, drawn && !escape);
    let mut hint =
        tr("Effects on single stems: a filter per stem and which stems each effect slot processes")
            .to_string();
    if set && !stems_ready(app, d) {
        hint = format!("{hint}\n{}", inactive_note());
    }
    r.response.on_hover_text(hint);
}

/// Under the progress bar or the failure message: a set routing waits for the stems.
pub fn waiting_note(app: &DjCraftApp, ui: &mut egui::Ui, d: usize) {
    if any_set(app, d) {
        ui.label(RichText::new(inactive_note()).small().color(theme::tokens().dim));
    }
}

/// The routing button of FX slot `slot` for a deck's FX unit (nothing for the master unit or when
/// stems are off).
pub fn slot_route(
    app: &mut DjCraftApp,
    ui: &mut egui::Ui,
    target: djcraft_engine::FxTarget,
    slot: usize,
    accent: Color32,
) {
    let djcraft_engine::FxTarget::Deck(d) = target else {
        return;
    };
    if app.config.stems.enabled {
        slot_button(app, ui, d, slot, accent);
    }
}

/// A routing button for FX slot `slot` of deck `d`, drawn under the slot's knobs.
pub fn slot_button(app: &mut DjCraftApp, ui: &mut egui::Ui, d: usize, slot: usize, accent: Color32) {
    let bits = app.decks[d].stems.fx_routing[slot];
    let ready = stems_ready(app, d);
    let inactive = bits & ALL != ALL && !ready;
    let mut label = RichText::new(trf!("Stems: {which}", which = summary(bits))).small();
    if inactive {
        label = label.color(theme::tokens().dim);
    } else if bits & ALL != ALL {
        label = label.strong().color(accent);
    }
    let (mut escape, mut drawn) = (false, false);
    let r = ui.menu_button(label, |ui| {
        drawn = true;
        route_chips(app, ui, d, slot, accent);
        if !ready {
            ui.label(RichText::new(inactive_note()).small().color(theme::tokens().warn));
        }
        escape = close_on_escape(ui);
    });
    let name = trf!(
        "Stems: {which}: what effect {slot} processes, deck {deck}",
        which = summary(bits),
        slot = slot + 1,
        deck = deck_letter(d)
    );
    a11y::button(&r.response, &name);
    a11y::menu_focus_back(&r.response, drawn && !escape);
    let mut hint = tr("Which stems this effect processes; the others pass it untouched").to_string();
    if inactive {
        hint = format!("{hint}\n{}", inactive_note());
    }
    r.response.on_hover_text(hint);
}

/// Escape in an open stem menu closes it; the caller gives focus back to the menu's button.
fn close_on_escape(ui: &mut egui::Ui) -> bool {
    let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
    if esc {
        ui.close_menu();
    }
    esc
}
