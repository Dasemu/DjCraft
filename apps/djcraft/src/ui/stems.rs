//! Per-deck stem strip (vocals / drums / bass / other) and the stem settings.

use super::a11y::Named;
use super::theme;
use crate::app::DjCraftApp;
use crate::stems::DeckStems;
use djcraft_engine::{Stem, StemShortcut};
use djcraft_i18n::{later, msg, tr, trf};
use egui::{Color32, RichText, Vec2};
use serde_json::json;
use std::sync::atomic::Ordering;

/// Tooltip that says what the separator is.
const HONEST: &str = later(
    "Stems are estimated with signal processing (no trained model): expect parts of \
    one instrument in another stem. See docs/STEMS.md.",
);

/// Height the full strip needs (faders, mute and solo): two control rows.
pub fn strip_height() -> f32 {
    2.0 * theme::tokens().control_height
}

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
                ui.label(RichText::new(tr("Stems")).small().color(theme::tokens().dim))
                    .on_hover_text(tr(HONEST));
                ui.add(
                    egui::ProgressBar::new(p)
                        .desired_width(theme::tokens().master_meter_w)
                        .desired_height(theme::tokens().meter_h)
                        .text(
                            RichText::new(trf!(
                                "separating {percent}%",
                                percent = format!("{:.0}", p * 100.0)
                            ))
                            .small(),
                        ),
                )
                .on_hover_text(tr(HONEST));
                super::stem_fx::waiting_note(app, ui, d);
            });
            return;
        }
        DeckStems::Failed(e) if !ready => {
            if !crate::stems::StemJobs::is_cancellation(&e) {
                ui.label(
                    RichText::new(trf!("Stems unavailable: {e}", e = msg(&e)))
                        .small()
                        .color(theme::tokens().dim),
                );
                super::stem_fx::waiting_note(app, ui, d);
            }
            return;
        }
        _ if !ready => return,
        _ => {}
    }

    if ui.available_height() < strip_height() {
        one_line(app, ui, d, accent);
        return;
    }
    let t = theme::tokens();
    let narrow = ui.available_width() < 0.75 * t.deck_rows_w;
    let slider_w = if narrow { t.slider_sm } else { t.slider_md };
    let ctl = app.decks[d].stems.clone();
    let any_solo = ctl.solo.iter().any(|x| *x);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(t.space_tight, t.space_xs);
        for stem in Stem::ALL {
            let i = stem.index();
            let muted = ctl.mute[i];
            let solo = ctl.solo[i];
            let audible = if any_solo { solo } else { !muted };
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(t.space_xs, 0.0);
                    let name_color = if audible { theme::tokens().text } else { theme::tokens().dim };
                    let full = tr(stem.label());
                    let short: String =
                        if narrow { full.chars().take(1).collect() } else { full.to_string() };
                    ui.label(RichText::new(short).small().color(name_color));
                    let m =
                        super::widgets::toggle(ui, tr("M"), muted, theme::tokens().bad).on_hover_text(trf!(
                            "Mute {stem} (deck {deck})",
                            stem = tr(stem.label()),
                            deck = crate::app::deck_letter(d)
                        ));
                    let letter = crate::app::deck_letter(d);
                    let m_name = trf!("M: mute {stem}, deck {deck}", stem = full, deck = letter);
                    super::a11y::toggle(&m, &m_name, muted);
                    if m.clicked() {
                        app.run("deck.stem.mute", json!({"deck": d + 1, "stem": stem.id(), "on": !muted}));
                    }
                    let s =
                        super::widgets::toggle(ui, tr("S"), solo, theme::tokens().warn).on_hover_text(trf!(
                            "Solo {stem} (deck {deck})",
                            stem = tr(stem.label()),
                            deck = crate::app::deck_letter(d)
                        ));
                    let s_name = trf!("S: solo {stem}, deck {deck}", stem = full, deck = letter);
                    super::a11y::toggle(&s, &s_name, solo);
                    if s.clicked() {
                        app.run("deck.stem.solo", json!({"deck": d + 1, "stem": stem.id(), "on": !solo}));
                    }
                });
                let mut g = ctl.gain[i];
                ui.spacing_mut().slider_width = slider_w;
                let r = ui
                    .add(egui::Slider::new(&mut g, 0.0..=1.0).show_value(false).trailing_fill(true))
                    .labelled(&trf!(
                        "{stem} level, deck {deck}",
                        stem = tr(stem.label()),
                        deck = crate::app::deck_letter(d)
                    ))
                    .on_hover_text(trf!(
                        "{stem} level: {percent}%",
                        stem = tr(stem.label()),
                        percent = format!("{:.0}", g * 100.0)
                    ));
                super::a11y::value_text(&r, &trf!("{percent} %", percent = format!("{:.0}", g * 100.0)));
                if r.double_clicked() {
                    app.run("deck.stem.gain", json!({"deck": d + 1, "stem": stem.id(), "value": 1.0}));
                } else if r.changed() {
                    app.run("deck.stem.gain", json!({"deck": d + 1, "stem": stem.id(), "value": g}));
                }
            });
            ui.add_space(t.space_xs);
        }
        ui.separator();
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing = Vec2::splat(t.space_xs);
            let aca = ctl.preset_active(StemShortcut::Acapella);
            let r =
                super::widgets::toggle(ui, if narrow { tr("Acap.") } else { tr("Acapella") }, aca, accent)
                    .on_hover_text(tr("Vocals only (press again for the full mix)"));
            super::a11y::toggle(&r, &trf!("Acapella, deck {deck}", deck = crate::app::deck_letter(d)), aca);
            if r.clicked() {
                app.run("deck.stem.acapella", json!({"deck": d + 1}));
            }
            let ins = ctl.preset_active(StemShortcut::Instrumental);
            let r = super::widgets::toggle(
                ui,
                if narrow { tr("Instr.") } else { tr("Instrumental") },
                ins,
                accent,
            )
            .on_hover_text(tr("Everything but the vocals (press again for the full mix)"));
            super::a11y::toggle(
                &r,
                &trf!("Instrumental, deck {deck}", deck = crate::app::deck_letter(d)),
                ins,
            );
            if r.clicked() {
                app.run("deck.stem.instrumental", json!({"deck": d + 1}));
            }
            if ui
                .small_button(tr("Reset"))
                .named(&trf!("Reset stems, deck {deck}", deck = crate::app::deck_letter(d)))
                .on_hover_text(tr("Clear every mute and solo"))
                .clicked()
            {
                app.run("deck.stem.reset", json!({"deck": d + 1}));
            }
        });
        ui.label(RichText::new("≈").color(theme::tokens().dim)).on_hover_text(tr(HONEST));
        super::stem_fx::button(app, ui, d, accent, narrow);
    });
}

/// One row: a toggle per stem (lit = audible, click = mute) and the two presets.
fn one_line(app: &mut DjCraftApp, ui: &mut egui::Ui, d: usize, accent: Color32) {
    let ctl = app.decks[d].stems.clone();
    let any_solo = ctl.solo.iter().any(|x| *x);
    let t = theme::tokens();
    let narrow = ui.available_width() < 0.57 * t.deck_rows_w;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(t.space_tight, 0.0);
        for stem in Stem::ALL {
            let i = stem.index();
            let muted = ctl.mute[i];
            let solo = ctl.solo[i];
            let audible = if any_solo { solo } else { !muted };
            let full = tr(stem.label());
            let label: String = if narrow { full.chars().take(3).collect() } else { full.to_string() };
            let deck = crate::app::deck_letter(d);
            let hint = match (audible, muted) {
                (true, false) => trf!("{stem}: on (click to mute on deck {deck})", stem = full, deck = deck),
                (true, true) => trf!("{stem}: on (click to unmute on deck {deck})", stem = full, deck = deck),
                (false, false) => {
                    trf!("{stem}: off (click to mute on deck {deck})", stem = full, deck = deck)
                }
                (false, true) => {
                    trf!("{stem}: off (click to unmute on deck {deck})", stem = full, deck = deck)
                }
            };
            let r = super::widgets::toggle(ui, &label, audible, theme::tokens().good);
            super::a11y::toggle(&r, &trf!("{stem}, deck {deck}", stem = label, deck = deck), audible);
            if r.on_hover_text(hint).clicked() {
                app.run("deck.stem.mute", json!({"deck": d + 1, "stem": stem.id(), "on": !muted}));
            }
        }
        ui.add_space(t.space_sm);
        let aca = ctl.preset_active(StemShortcut::Acapella);
        let r =
            super::widgets::toggle(ui, tr("Acap."), aca, accent).on_hover_text(tr("Acapella: vocals only"));
        super::a11y::toggle(
            &r,
            &trf!("Acap.: acapella, deck {deck}", deck = crate::app::deck_letter(d)),
            aca,
        );
        if r.clicked() {
            app.run("deck.stem.acapella", json!({"deck": d + 1}));
        }
        let ins = ctl.preset_active(StemShortcut::Instrumental);
        let r = super::widgets::toggle(ui, tr("Instr."), ins, accent)
            .on_hover_text(tr("Instrumental: no vocals"));
        super::a11y::toggle(
            &r,
            &trf!("Instr.: instrumental, deck {deck}", deck = crate::app::deck_letter(d)),
            ins,
        );
        if r.clicked() {
            app.run("deck.stem.instrumental", json!({"deck": d + 1}));
        }
        if ui
            .small_button("↺")
            .named(&trf!("Reset stems, deck {deck}", deck = crate::app::deck_letter(d)))
            .on_hover_text(tr("Reset: clear every mute and solo"))
            .clicked()
        {
            app.run("deck.stem.reset", json!({"deck": d + 1}));
        }
        ui.label(RichText::new("≈").color(theme::tokens().dim)).on_hover_text(tr(HONEST));
        super::stem_fx::button(app, ui, d, accent, narrow);
    });
}

/// Settings section.
pub fn settings_section(app: &mut DjCraftApp, ui: &mut egui::Ui) {
    let before = app.config.stems.clone();
    let mut cfg = before.clone();
    ui.heading(tr("Stems"));
    ui.label(RichText::new(HONEST).small().color(theme::tokens().dim));
    ui.checkbox(&mut cfg.enabled, tr("Separate loaded tracks into vocals, drums, bass and other"))
        .on_hover_text(tr("Applies to the next track you load. Off saves CPU time and memory."));
    let per_min = crate::stems::memory_bytes(60.0, app.sample_rate()) as f64 / (1024.0 * 1024.0);
    ui.label(
        RichText::new(trf!(
            "Memory: about {size} MB per minute of track per deck, on top of the track itself.",
            size = format!("{per_min:.0}")
        ))
        .small()
        .color(theme::tokens().dim),
    );
    ui.horizontal(|ui| {
        ui.label(tr("Disk cache limit"));
        ui.add(egui::Slider::new(&mut cfg.cache_limit_gib, 0.0..=64.0).suffix(tr(" GiB")).step_by(0.5))
            .labelled(tr("Disk cache limit"))
            .on_hover_text(tr(
                "Separated tracks are kept here so each file is separated once. 0 turns caching off.",
            ));
    });
    let mut clear = false;
    ui.horizontal(|ui| {
        let cache = crate::stems::cache(app);
        let used = cache.size_bytes() as f64 / (1024.0 * 1024.0 * 1024.0);
        ui.label(
            RichText::new(trf!(
                "Cache: {size} GiB in {folder}",
                size = format!("{used:.2}"),
                folder = cache.dir().display()
            ))
            .small()
            .color(theme::tokens().dim),
        );
        clear = ui.button(tr("Clear cache")).clicked();
    });
    if clear {
        app.run("stems.cache.clear", json!({}));
    }
    if cfg.enabled != before.enabled {
        app.run("stems.enable", json!({"on": cfg.enabled}));
        cfg.enabled = before.enabled;
    }
    super::dispatch::set_changed(app, "stems", &before, &cfg);
}
