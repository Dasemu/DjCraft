//! Mixer panel: channel strips (gain, EQ, filter, fader, PFL) + crossfader.

use super::{deck_color, theme, widgets};
use crate::app::{eq_to_knob, knob_to_eq, DjCraftApp};
use djcraft_engine::Command;
use egui::{Align, CornerRadius, Layout, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use std::sync::atomic::Ordering;

pub fn panel(app: &mut DjCraftApp, ui: &mut egui::Ui, height: f32) {
    theme::panel_frame().show(ui, |ui| {
        ui.set_min_height(height - 14.0);
        ui.set_max_height(height - 14.0);
        let n = app.visible_decks();
        let order: Vec<usize> = if n == 2 { vec![0, 1] } else { vec![2, 0, 1, 3] };
        let strip_w = (ui.available_width() - 6.0 * (n as f32 - 1.0)) / n as f32;
        let fader_h = (height - 14.0 - 392.0).max(80.0);
        ui.horizontal_top(|ui| {
            for d in order {
                ui.allocate_ui_with_layout(
                    Vec2::new(strip_w, height - 60.0),
                    Layout::top_down(Align::Center),
                    |ui| {
                        strip(app, ui, d, fader_h);
                    },
                );
            }
        });
        ui.add_space(4.0);
        crossfader(app, ui);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Curve").small().color(theme::tokens().dim));
            for (label, key) in [("Smooth", "equal_power"), ("Linear", "linear"), ("Cut", "sharp")] {
                if ui
                    .selectable_label(app.config.crossfader_curve == key, RichText::new(label).small())
                    .clicked()
                {
                    app.config.crossfader_curve = key.into();
                    app.config.save(&app.paths);
                    let c = app.config.crossfader_curve();
                    app.send(Command::SetCrossfaderCurve(c));
                }
            }
        });
    });
}

fn strip(app: &mut DjCraftApp, ui: &mut egui::Ui, d: usize, fader_h: f32) {
    let accent = deck_color(d);
    let knob = 34.0;
    ui.label(RichText::new(format!("{}", crate::app::deck_letter(d))).strong().color(accent));
    let mut gain = app.decks[d].gain_db;
    if widgets::knob_colored(ui, &mut gain, -24.0, 12.0, 0.0, "Gain", knob, accent, true).changed() {
        app.set_gain(d, gain);
    }
    for (band, label) in ["Hi", "Mid", "Low"].iter().enumerate().map(|(i, l)| (2 - i, l)) {
        let mut k = eq_to_knob(app.decks[d].eq[band]);
        if widgets::knob_colored(ui, &mut k, 0.0, 1.0, 0.5, label, knob, accent, true).changed() {
            app.set_eq(d, band, knob_to_eq(k));
        }
    }
    let mut filter = app.decks[d].filter;
    if widgets::knob_colored(ui, &mut filter, -1.0, 1.0, 0.0, "Filter", knob, theme::tokens().filter, true)
        .changed()
    {
        app.set_filter(d, filter);
    }
    // PFL.
    let shared = app.engine.shared().clone();
    let st = &shared.decks[d];
    let pfl = st.pfl.load(Ordering::Relaxed);
    if widgets::toggle(ui, "🎧", pfl, theme::tokens().good).on_hover_text("Headphone cue").clicked() {
        app.send(Command::SetPfl(d, !pfl));
    }
    // Fader + meter.
    ui.horizontal(|ui| {
        let (rect, response) = ui.allocate_exact_size(Vec2::new(26.0, fader_h), Sense::click_and_drag());
        let painter = ui.painter();
        let track = Rect::from_center_size(rect.center(), Vec2::new(6.0, rect.height() - 10.0));
        painter.rect_filled(track, CornerRadius::same(theme::tokens().radius_sm), theme::tokens().well);
        let v = app.decks[d].volume;
        let y = track.bottom() - v * track.height();
        let handle = Rect::from_center_size(Pos2::new(rect.center().x, y), Vec2::new(24.0, 14.0));
        painter.rect_filled(
            handle,
            CornerRadius::same(theme::tokens().radius_sm),
            if response.hovered() { accent } else { theme::tokens().panel_light },
        );
        painter.rect_stroke(
            handle,
            CornerRadius::same(theme::tokens().radius_sm),
            Stroke::new(1.0_f32, theme::tokens().border),
            egui::StrokeKind::Inside,
        );
        if response.dragged() || response.clicked() {
            if let Some(p) = response.interact_pointer_pos() {
                let t = ((track.bottom() - p.y) / track.height()).clamp(0.0, 1.0);
                app.set_volume(d, t);
            }
        }
        if response.double_clicked() {
            app.set_volume(d, 1.0);
        }
        let (l, r) = (st.peak_l.get(), st.peak_r.get());
        widgets::vu_vertical(ui, l, r, Vec2::new(12.0, fader_h));
    });
    // Crossfader assignment.
    let assign = app.decks[d].xfader_assign;
    ui.horizontal(|ui| {
        for (label, side) in [("A", -1i8), ("—", 0), ("B", 1)] {
            if ui.selectable_label(assign == side, RichText::new(label).small()).clicked() {
                app.decks[d].xfader_assign = side;
                app.send(Command::SetCrossfaderAssign(d, side));
            }
        }
    });
}

fn crossfader(app: &mut DjCraftApp, ui: &mut egui::Ui) {
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), Sense::click_and_drag());
    let painter = ui.painter();
    let track = Rect::from_center_size(rect.center(), Vec2::new(rect.width() - 16.0, 6.0));
    painter.rect_filled(track, CornerRadius::same(theme::tokens().radius_sm), theme::tokens().well);
    let x = track.left() + app.mixer.crossfader * track.width();
    let handle = Rect::from_center_size(Pos2::new(x, rect.center().y), Vec2::new(18.0, 26.0));
    painter.rect_filled(
        handle,
        CornerRadius::same(theme::tokens().radius_sm),
        if response.hovered() { theme::tokens().accent } else { theme::tokens().panel_light },
    );
    painter.rect_stroke(
        handle,
        CornerRadius::same(theme::tokens().radius_sm),
        Stroke::new(1.0_f32, theme::tokens().border),
        egui::StrokeKind::Inside,
    );
    painter.text(
        Pos2::new(rect.left() + 4.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        "A",
        egui::FontId::proportional(theme::tokens().font_small),
        theme::tokens().dim,
    );
    painter.text(
        Pos2::new(rect.right() - 4.0, rect.center().y),
        egui::Align2::RIGHT_CENTER,
        "B",
        egui::FontId::proportional(theme::tokens().font_small),
        theme::tokens().dim,
    );
    if response.dragged() || response.clicked() {
        if let Some(p) = response.interact_pointer_pos() {
            let t = ((p.x - track.left()) / track.width()).clamp(0.0, 1.0);
            app.set_crossfader(t);
        }
    }
    if response.double_clicked() {
        app.set_crossfader(0.5);
    }
}
