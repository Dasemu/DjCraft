//! Sampler pads UI.

use super::a11y::{self, Named};
use super::theme::hot_cue_colors;
use super::{theme, widgets};
use crate::app::DjCraftApp;
use djcraft_engine::NUM_SAMPLER_PADS;
use djcraft_i18n::{tr, trf};
use egui::{RichText, Vec2};
use serde_json::json;
use std::sync::atomic::Ordering;

pub fn panel(app: &mut DjCraftApp, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(tr("SAMPLER")).strong().color(theme::tokens().accent));
        let mut v = app.mixer.sampler_vol;
        let r = widgets::knob(ui, &mut v, 0.0, 1.0, 0.8, tr("Vol"), 26.0);
        a11y::slider(&r, &a11y::percent(tr("Vol: sampler volume"), v));
        if r.changed() {
            app.run("sampler.volume.set", json!({"value": v}));
        }
        ui.label(
            RichText::new(tr(
                "Click a pad to play · right-click to load/stop · drag a library track onto a pad",
            ))
            .small()
            .color(theme::tokens().dim),
        );
    });
    let cols = 4;
    let w = ((ui.available_width() - 6.0 * (cols as f32 - 1.0)) / cols as f32).clamp(60.0, 140.0);
    egui::Grid::new("sampler_grid").spacing([6.0, 6.0]).show(ui, |ui| {
        for i in 0..NUM_SAMPLER_PADS {
            let st = &app.engine.shared().pads[i];
            let playing = st.playing.load(Ordering::Relaxed);
            let loaded = st.loaded.load(Ordering::Relaxed);
            let name = if app.pads[i].loading {
                "…".to_string()
            } else if loaded {
                let n = &app.pads[i].name;
                if n.chars().count() > 14 {
                    format!("{}…", n.chars().take(13).collect::<String>())
                } else {
                    n.clone()
                }
            } else {
                trf!("Pad {pad}", pad = i + 1)
            };
            let colors = hot_cue_colors();
            let color = colors[i % colors.len()];
            let r = widgets::pad(ui, &name, color, playing, Vec2::new(w, 36.0));
            let full = if loaded {
                trf!("{name}: sampler pad {pad}", name = app.pads[i].name, pad = i + 1)
            } else {
                trf!("{name}: empty sampler pad, press to load a sample", name = name)
            };
            a11y::toggle(&r, &full, playing);
            a11y::describe(&r, tr("Shift+F10: menu (load, stop, loop, volume)"));
            if r.clicked() {
                if loaded {
                    app.run("sampler.pad.trigger", json!({"pad": i + 1}));
                } else if let Some(p) = rfd::FileDialog::new()
                    .add_filter(tr("Audio"), &["wav", "mp3", "flac", "ogg", "m4a", "aif", "aiff"])
                    .pick_file()
                {
                    app.run("sampler.pad.load", json!({"pad": i + 1, "path": super::dispatch::path_arg(&p)}));
                }
            }
            a11y::context_menu(ui, &r, &mut |ui| {
                if ui.button(tr("Load sample…")).clicked() {
                    if let Some(p) = rfd::FileDialog::new().pick_file() {
                        app.run(
                            "sampler.pad.load",
                            json!({"pad": i + 1, "path": super::dispatch::path_arg(&p)}),
                        );
                    }
                    ui.close_menu();
                }
                if ui.button(tr("Stop")).clicked() {
                    app.run("sampler.pad.stop", json!({"pad": i + 1}));
                    ui.close_menu();
                }
                let mut looped = app.pads[i].looped;
                if ui.checkbox(&mut looped, tr("Loop")).changed() {
                    app.run("sampler.pad.loop", json!({"pad": i + 1, "on": looped}));
                }
                let mut vol = app.pads[i].volume;
                if ui
                    .add(egui::Slider::new(&mut vol, 0.0..=1.0).text(tr("Volume")))
                    .labelled(&trf!("Volume, sampler pad {pad}", pad = i + 1))
                    .changed()
                {
                    app.run("sampler.pad.volume", json!({"pad": i + 1, "value": vol}));
                }
            });
            if let Some(id) = r.dnd_release_payload::<i64>() {
                if let Some(row) = app.browser.rows.iter().find(|t| t.id == *id).cloned() {
                    app.run("sampler.pad.load", json!({"pad": i + 1, "path": row.path}));
                }
            }
            if (i + 1) % cols == 0 {
                ui.end_row();
            }
        }
    });
}
