//! Effect chain UI (3 slots).

use super::{a11y, theme, widgets};
use crate::app::DjCraftApp;
use djcraft_dsp::effects::FxKind;
use djcraft_engine::{FxTarget, NUM_FX_SLOTS};
use djcraft_i18n::{tr, trf};
use egui::{Color32, RichText};
use serde_json::json;

pub fn chain(app: &mut DjCraftApp, ui: &mut egui::Ui, target: FxTarget, accent: Color32) {
    let tgt = super::dispatch::fx_target(target);
    // Accessibility: whose effects these are, for the controls' names.
    let owner = match target {
        FxTarget::Deck(d) => trf!("deck {deck}", deck = crate::app::deck_letter(d)),
        FxTarget::Master => tr("master").to_string(),
    };
    ui.horizontal_wrapped(|ui| {
        for slot in 0..NUM_FX_SLOTS {
            let fx = match target {
                FxTarget::Deck(d) => app.decks[d].fx[slot],
                FxTarget::Master => app.master_fx[slot],
            };
            egui::Frame::new()
                .fill(theme::tokens().panel_light)
                .corner_radius(egui::CornerRadius::same(theme::tokens().radius_md))
                .inner_margin(f32::from(theme::tokens().margin_tight))
                .show(ui, |ui| {
                    ui.vertical(|ui| {
                        // Hosted plugins (CLAP): the slot may hold a plugin instead.
                        let plugin = super::plugins::slot_plugin(app, target, slot);
                        let plugin_list = crate::plugins::effects(app);
                        let mut chosen_plugin: Option<String> = None;
                        ui.horizontal(|ui| {
                            let mut kind = fx.kind;
                            let mut builtin_clicked = false;
                            let selected = plugin.as_ref().map_or(tr(kind.name()), |(_, name)| name.as_str());
                            let selected_name = selected.to_string();
                            let combo = egui::ComboBox::from_id_salt(("fx", target, slot))
                                .selected_text(RichText::new(selected).small())
                                .width(theme::tokens().fx_select_w)
                                .show_ui(ui, |ui| {
                                    for k in FxKind::ALL {
                                        let on = plugin.is_none() && kind == k;
                                        if ui.selectable_label(on, tr(k.name())).clicked() {
                                            kind = k;
                                            builtin_clicked = true;
                                        }
                                    }
                                    super::plugins::selector_entries(
                                        ui,
                                        &plugin_list,
                                        &plugin,
                                        &mut chosen_plugin,
                                    );
                                });
                            a11y::combo(
                                &combo.response,
                                &trf!("Effect {slot}, {owner}", slot = slot + 1, owner = owner),
                                &selected_name,
                            );
                            if builtin_clicked && plugin.is_some() {
                                app.run("fx.plugin.unload", json!({"target": tgt, "slot": slot + 1}));
                            }
                            if kind != fx.kind {
                                app.run(
                                    "fx.slot.select",
                                    json!({"target": tgt, "slot": slot + 1, "effect": kind.name()}),
                                );
                            }
                            let on = widgets::toggle(ui, tr("ON"), fx.enabled, accent);
                            a11y::toggle(
                                &on,
                                &trf!("ON: effect {slot}, {owner}", slot = slot + 1, owner = owner),
                                fx.enabled,
                            );
                            if on.clicked() {
                                app.run(
                                    "fx.slot.enable",
                                    json!({"target": tgt, "slot": slot + 1, "on": !fx.enabled}),
                                );
                            }
                        });
                        if let Some(id) = chosen_plugin {
                            // A failure stays visible in the slot panel ("Plugin failed").
                            app.run("fx.plugin.load", json!({"target": tgt, "slot": slot + 1, "plugin": id}));
                        }
                        if plugin.is_some() {
                            super::plugins::slot_panel(app, ui, target, slot, fx.mix, accent);
                            super::stem_fx::slot_route(app, ui, target, slot, accent);
                            return;
                        }
                        ui.horizontal(|ui| {
                            let names = param_names(fx.kind);
                            let knob_name = |param: &str| {
                                trf!(
                                    "{param}: effect {slot}, {owner}",
                                    param = param,
                                    slot = slot + 1,
                                    owner = owner
                                )
                            };
                            let mut p0 = fx.params[0];
                            let r = widgets::knob_colored(
                                ui,
                                &mut p0,
                                0.0,
                                1.0,
                                0.5,
                                names[0],
                                theme::tokens().knob_xs,
                                accent,
                                false,
                            );
                            a11y::slider(&r, &a11y::percent(&knob_name(names[0]), p0));
                            if r.changed() {
                                app.run(
                                    "fx.slot.param.set",
                                    json!({"target": tgt, "slot": slot + 1, "index": 1, "value": p0}),
                                );
                            }
                            let mut p1 = fx.params[1];
                            let r = widgets::knob_colored(
                                ui,
                                &mut p1,
                                0.0,
                                1.0,
                                0.5,
                                names[1],
                                theme::tokens().knob_xs,
                                accent,
                                false,
                            );
                            a11y::slider(&r, &a11y::percent(&knob_name(names[1]), p1));
                            if r.changed() {
                                app.run(
                                    "fx.slot.param.set",
                                    json!({"target": tgt, "slot": slot + 1, "index": 2, "value": p1}),
                                );
                            }
                            let mut mix = fx.mix;
                            let r = widgets::knob_colored(
                                ui,
                                &mut mix,
                                0.0,
                                1.0,
                                0.5,
                                tr("Mix"),
                                theme::tokens().knob_xs,
                                accent,
                                false,
                            );
                            a11y::slider(&r, &a11y::percent(&knob_name(tr("Mix")), mix));
                            if r.changed() {
                                app.run(
                                    "fx.slot.mix.set",
                                    json!({"target": tgt, "slot": slot + 1, "value": mix}),
                                );
                            }
                        });
                        super::stem_fx::slot_route(app, ui, target, slot, accent);
                    });
                });
        }
    });
}

fn param_names(kind: FxKind) -> [&'static str; 2] {
    match kind {
        FxKind::Echo => [tr("Time"), tr("Feedbk")],
        FxKind::Flanger | FxKind::Phaser => [tr("Rate"), tr("Depth")],
        FxKind::Reverb => [tr("Size"), tr("Damp")],
        FxKind::BitCrusher => [tr("Rate"), tr("Bits")],
        FxKind::Gate => [tr("Rate"), tr("Duty")],
        FxKind::LowPass | FxKind::HighPass => [tr("Cutoff"), tr("Reso")],
        FxKind::Distortion => [tr("Drive"), tr("Tone")],
    }
}
