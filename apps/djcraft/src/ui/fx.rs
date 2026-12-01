//! Effect chain UI (3 slots).

use super::{theme, widgets};
use crate::app::DjCraftApp;
use djcraft_dsp::effects::FxKind;
use djcraft_engine::{FxTarget, NUM_FX_SLOTS};
use egui::{Color32, RichText};

pub fn chain(app: &mut DjCraftApp, ui: &mut egui::Ui, target: FxTarget, accent: Color32) {
    ui.horizontal(|ui| {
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
                        ui.horizontal(|ui| {
                            let mut kind = fx.kind;
                            egui::ComboBox::from_id_salt(("fx", target, slot))
                                .selected_text(RichText::new(kind.name()).small())
                                .width(80.0)
                                .show_ui(ui, |ui| {
                                    for k in FxKind::ALL {
                                        ui.selectable_value(&mut kind, k, k.name());
                                    }
                                });
                            if kind != fx.kind {
                                app.set_fx(target, slot, |f| f.kind = kind);
                            }
                            if widgets::toggle(ui, "ON", fx.enabled, accent).clicked() {
                                app.set_fx(target, slot, |f| f.enabled = !f.enabled);
                            }
                        });
                        ui.horizontal(|ui| {
                            let names = param_names(fx.kind);
                            let mut p0 = fx.params[0];
                            if widgets::knob_colored(
                                ui, &mut p0, 0.0, 1.0, 0.5, names[0], 24.0, accent, false,
                            )
                            .changed()
                            {
                                app.set_fx(target, slot, |f| f.params[0] = p0);
                            }
                            let mut p1 = fx.params[1];
                            if widgets::knob_colored(
                                ui, &mut p1, 0.0, 1.0, 0.5, names[1], 24.0, accent, false,
                            )
                            .changed()
                            {
                                app.set_fx(target, slot, |f| f.params[1] = p1);
                            }
                            let mut mix = fx.mix;
                            if widgets::knob_colored(ui, &mut mix, 0.0, 1.0, 0.5, "Mix", 24.0, accent, false)
                                .changed()
                            {
                                app.set_fx(target, slot, |f| f.mix = mix);
                            }
                        });
                    });
                });
        }
    });
}

fn param_names(kind: FxKind) -> [&'static str; 2] {
    match kind {
        FxKind::Echo => ["Time", "Feedbk"],
        FxKind::Flanger | FxKind::Phaser => ["Rate", "Depth"],
        FxKind::Reverb => ["Size", "Damp"],
        FxKind::BitCrusher => ["Rate", "Bits"],
        FxKind::Gate => ["Rate", "Duty"],
        FxKind::LowPass | FxKind::HighPass => ["Cutoff", "Reso"],
        FxKind::Distortion => ["Drive", "Tone"],
    }
}
