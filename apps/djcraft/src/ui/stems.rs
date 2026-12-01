//! Per-deck stem strip (vocals / drums / bass / other) and the stem settings.

use super::theme;
use crate::app::DjCraftApp;
use crate::stems::DeckStems;
use djcraft_engine::{Stem, StemShortcut};
use egui::{Color32, RichText, Vec2};
use std::sync::atomic::Ordering;

/// Tooltip that says what the separator is.
const HONEST: &str = "Stems are estimated with signal processing (no trained model): expect parts of \
    one instrument in another stem. See docs/STEMS.md.";

/// Height the full strip needs (faders, mute and solo).
pub const STRIP_HEIGHT: f32 = 44.0;
/// Height of the one-line strip used when the panel is short (mute toggles and presets).
pub const STRIP_HEIGHT_COMPACT: f32 = 22.0;

/// Draw the stem strip for deck `d` (nothing when stems are off or no track is loaded).
pub fn strip(app: &mut DjCraftApp, ui: &mut egui::Ui, d: usize, accent: Color32) {
    if !app.config.stems.enabled {
        return;
    }
    let shared = app.engine.shared().clone();
    let Some(st) = shared.decks.get(d) else {
        return;
    };
    if !st.loaded.load(Ordering::Relaxed) {
        return;
    }
    let ready = st.stems.available.load(Ordering::Relaxed);
    match app.stems.status(d) {
        DeckStems::Working(p) if !ready => {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Stems").small().color(theme::DIM)).on_hover_text(HONEST);
                ui.add(
                    egui::ProgressBar::new(p)
                        .desired_width(160.0)
                        .desired_height(14.0)
                        .text(RichText::new(format!("separating {:.0}%", p * 100.0)).small()),
                )
                .on_hover_text(HONEST);
            });
            return;
        }
        DeckStems::Failed(e) if !ready => {
            if e != "cancelled" && e != "separation cancelled" {
                ui.label(RichText::new(format!("Stems unavailable: {e}")).small().color(theme::DIM));
            }
            return;
        }
        _ if !ready => return,
        _ => {}
    }

    if ui.available_height() < STRIP_HEIGHT {
        one_line(app, ui, d, accent, st);
        return;
    }
    let narrow = ui.available_width() < 430.0;
    let slider_w = if narrow { 34.0 } else { 54.0 };
    let any_solo = (0..4).any(|i| st.stems.solo[i].load(Ordering::Relaxed));
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(3.0, 2.0);
        for stem in Stem::ALL {
            let i = stem.index();
            let muted = st.stems.mute[i].load(Ordering::Relaxed);
            let solo = st.stems.solo[i].load(Ordering::Relaxed);
            let audible = if any_solo { solo } else { !muted };
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(2.0, 0.0);
                    let name_color = if audible { theme::TEXT } else { theme::DIM };
                    let short = if narrow { stem.label().get(..1).unwrap_or("") } else { stem.label() };
                    ui.label(RichText::new(short).small().color(name_color));
                    let m = super::widgets::toggle(ui, "M", muted, theme::RED).on_hover_text(format!(
                        "Mute {} (deck {})",
                        stem.label(),
                        crate::app::deck_letter(d)
                    ));
                    if m.clicked() {
                        crate::stems::toggle_mute(app, d, stem);
                    }
                    let s = super::widgets::toggle(ui, "S", solo, theme::YELLOW).on_hover_text(format!(
                        "Solo {} (deck {})",
                        stem.label(),
                        crate::app::deck_letter(d)
                    ));
                    if s.clicked() {
                        crate::stems::toggle_solo(app, d, stem);
                    }
                });
                let mut g = st.stems.gain[i].get();
                ui.spacing_mut().slider_width = slider_w;
                let r = ui
                    .add(egui::Slider::new(&mut g, 0.0..=1.0).show_value(false).trailing_fill(true))
                    .on_hover_text(format!("{} level: {:.0}%", stem.label(), g * 100.0));
                if r.double_clicked() {
                    crate::stems::set_gain(app, d, stem, 1.0);
                } else if r.changed() {
                    crate::stems::set_gain(app, d, stem, g);
                }
            });
            ui.add_space(2.0);
        }
        ui.separator();
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing = Vec2::new(2.0, 2.0);
            let aca = crate::stems::preset_active(app, d, StemShortcut::Acapella);
            if super::widgets::toggle(ui, if narrow { "Acap." } else { "Acapella" }, aca, accent)
                .on_hover_text("Vocals only (press again for the full mix)")
                .clicked()
            {
                crate::stems::shortcut(app, d, StemShortcut::Acapella);
            }
            let ins = crate::stems::preset_active(app, d, StemShortcut::Instrumental);
            if super::widgets::toggle(ui, if narrow { "Instr." } else { "Instrumental" }, ins, accent)
                .on_hover_text("Everything but the vocals (press again for the full mix)")
                .clicked()
            {
                crate::stems::shortcut(app, d, StemShortcut::Instrumental);
            }
        });
        ui.label(RichText::new("≈").color(theme::DIM)).on_hover_text(HONEST);
    });
}

/// One row: a toggle per stem (lit = audible, click = mute) and the two presets.
fn one_line(
    app: &mut DjCraftApp,
    ui: &mut egui::Ui,
    d: usize,
    accent: Color32,
    st: &djcraft_engine::DeckState,
) {
    let any_solo = (0..4).any(|i| st.stems.solo[i].load(Ordering::Relaxed));
    let narrow = ui.available_width() < 330.0;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(3.0, 0.0);
        for stem in Stem::ALL {
            let i = stem.index();
            let muted = st.stems.mute[i].load(Ordering::Relaxed);
            let solo = st.stems.solo[i].load(Ordering::Relaxed);
            let audible = if any_solo { solo } else { !muted };
            let label = if narrow { stem.label().get(..3).unwrap_or("") } else { stem.label() };
            let hint = format!(
                "{}: {} (click to {} on deck {})",
                stem.label(),
                if audible { "on" } else { "off" },
                if muted { "unmute" } else { "mute" },
                crate::app::deck_letter(d)
            );
            if super::widgets::toggle(ui, label, audible, theme::GREEN).on_hover_text(hint).clicked() {
                crate::stems::toggle_mute(app, d, stem);
            }
        }
        ui.add_space(4.0);
        let aca = crate::stems::preset_active(app, d, StemShortcut::Acapella);
        if super::widgets::toggle(ui, "Acap.", aca, accent).on_hover_text("Acapella: vocals only").clicked() {
            crate::stems::shortcut(app, d, StemShortcut::Acapella);
        }
        let ins = crate::stems::preset_active(app, d, StemShortcut::Instrumental);
        if super::widgets::toggle(ui, "Instr.", ins, accent)
            .on_hover_text("Instrumental: no vocals")
            .clicked()
        {
            crate::stems::shortcut(app, d, StemShortcut::Instrumental);
        }
        ui.label(RichText::new("≈").color(theme::DIM)).on_hover_text(HONEST);
    });
}

/// Settings section; returns `true` when the config changed.
pub fn settings_section(app: &mut DjCraftApp, ui: &mut egui::Ui) -> bool {
    let mut changed = false;
    ui.heading("Stems");
    ui.label(RichText::new(HONEST).small().color(theme::DIM));
    changed |= ui
        .checkbox(&mut app.config.stems.enabled, "Separate loaded tracks into vocals, drums, bass and other")
        .on_hover_text("Applies to the next track you load. Off saves CPU time and memory.")
        .changed();
    let per_min = crate::stems::memory_bytes(60.0, app.sample_rate()) as f64 / (1024.0 * 1024.0);
    ui.label(
        RichText::new(format!(
            "Memory: about {per_min:.0} MB per minute of track per deck, on top of the track itself."
        ))
        .small()
        .color(theme::DIM),
    );
    ui.horizontal(|ui| {
        ui.label("Disk cache limit");
        changed |= ui
            .add(
                egui::Slider::new(&mut app.config.stems.cache_limit_gib, 0.0..=64.0)
                    .suffix(" GiB")
                    .step_by(0.5),
            )
            .on_hover_text(
                "Separated tracks are kept here so each file is separated once. 0 turns caching off.",
            )
            .changed();
    });
    ui.horizontal(|ui| {
        let cache = crate::stems::cache(app);
        let used = cache.size_bytes() as f64 / (1024.0 * 1024.0 * 1024.0);
        ui.label(
            RichText::new(format!("Cache: {used:.2} GiB in {}", cache.dir().display()))
                .small()
                .color(theme::DIM),
        );
        if ui.button("Clear cache").clicked() {
            match cache.clear() {
                Ok(()) => app.set_status("Stem cache cleared"),
                Err(e) => app.set_status(format!("Could not clear the stem cache: {e}")),
            }
        }
    });
    if changed {
        // Apply a lower limit right away.
        let _ = crate::stems::cache(app).evict(None);
    }
    changed
}
