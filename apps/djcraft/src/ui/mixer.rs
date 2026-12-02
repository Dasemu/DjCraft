//! Mixer panel: channel strips (gain, EQ, filter, fader, PFL) + crossfader.

use super::{a11y, deck_color, theme, widgets};
use crate::app::{deck_letter, eq_to_knob, knob_to_eq, DjCraftApp};
use djcraft_i18n::{tr, trf};
use egui::{Align, CornerRadius, Layout, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use serde_json::json;
use std::sync::atomic::Ordering;

pub fn panel(app: &mut DjCraftApp, ui: &mut egui::Ui, height: f32) {
    // Accessibility: the mixer is a named region of the tree (and an F6 stop).
    let region = a11y::Region::Mixer;
    let ctx = ui.ctx().clone();
    let resp = a11y::group(&ctx, region.id(), egui::accesskit::Role::Region, &region.name(), || {
        panel_body(app, ui, height)
    });
    app.view.a11y.region_rect(region, resp.response.rect);
}

fn panel_body(app: &mut DjCraftApp, ui: &mut egui::Ui, height: f32) -> egui::InnerResponse<()> {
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
            ui.label(RichText::new(tr("Curve")).small().color(theme::tokens().dim));
            for (label, key) in
                [(tr("Smooth"), "equal_power"), (tr("Linear"), "linear"), (tr("Cut"), "sharp")]
            {
                let on = app.config.crossfader_curve == key;
                let r = ui.selectable_label(on, RichText::new(label).small());
                a11y::toggle(&r, &trf!("{curve}: crossfader curve", curve = label), on);
                if r.clicked() {
                    app.run("mixer.crossfader_curve.set", json!({"curve": key}));
                }
            }
        });
    })
}

/// The filter knob's value in words: off, or how far low-pass or high-pass it is.
pub(super) fn filter_text(v: f32) -> String {
    let pct = format!("{:.0}", v.abs() * 100.0);
    if v.abs() < 0.005 {
        tr("off").to_string()
    } else if v < 0.0 {
        trf!("low-pass {percent} %", percent = pct)
    } else {
        trf!("high-pass {percent} %", percent = pct)
    }
}

fn strip(app: &mut DjCraftApp, ui: &mut egui::Ui, d: usize, fader_h: f32) {
    let accent = deck_color(d);
    let knob = 34.0;
    let letter = deck_letter(d);
    ui.label(RichText::new(format!("{}", crate::app::deck_letter(d))).strong().color(accent));
    let mut gain = app.decks[d].gain_db;
    let r = widgets::knob_colored(ui, &mut gain, -24.0, 12.0, 0.0, tr("Gain"), knob, accent, true);
    app.view.a11y.region_entry(a11y::Region::Mixer, r.id);
    a11y::slider(&r, &a11y::decibels(&trf!("Gain, deck {deck}", deck = letter), gain, -24.0, 12.0));
    if r.changed() {
        app.run("deck.gain.set", json!({"deck": d + 1, "db": gain}));
    }
    let names = [
        trf!("Low: low EQ, deck {deck}", deck = letter),
        trf!("Mid: mid EQ, deck {deck}", deck = letter),
        trf!("Hi: high EQ, deck {deck}", deck = letter),
    ];
    for (band, label) in [tr("Hi"), tr("Mid"), tr("Low")].iter().enumerate().map(|(i, l)| (2 - i, l)) {
        let mut k = eq_to_knob(app.decks[d].eq[band]);
        let r = widgets::knob_colored(ui, &mut k, 0.0, 1.0, 0.5, label, knob, accent, true);
        let db = knob_to_eq(k);
        let mut v = a11y::decibels(&names[band], db, -26.0, djcraft_dsp::eq::MAX_BOOST_DB);
        (v.value, v.min, v.max, v.step) = (f64::from(k), 0.0, 1.0, 0.02);
        if db <= djcraft_dsp::eq::KILL_DB {
            v.text = tr("kill").to_string();
        }
        a11y::slider(&r, &v);
        if r.changed() {
            let band = ["low", "mid", "high"][band];
            app.run("mixer.channel.eq.set", json!({"deck": d + 1, "band": band, "db": knob_to_eq(k)}));
        }
    }
    let mut filter = app.decks[d].filter;
    let r = widgets::knob_colored(
        ui,
        &mut filter,
        -1.0,
        1.0,
        0.0,
        tr("Filter"),
        knob,
        theme::tokens().filter,
        true,
    );
    a11y::slider(
        &r,
        &a11y::SliderValue {
            name: &trf!("Filter, deck {deck}", deck = letter),
            value: f64::from(filter),
            min: -1.0,
            max: 1.0,
            step: 0.04,
            text: filter_text(filter),
        },
    );
    if r.changed() {
        app.run("mixer.channel.filter.set", json!({"deck": d + 1, "value": filter}));
    }
    // PFL.
    let shared = app.engine.shared().clone();
    let st = &shared.decks[d];
    let pfl = st.pfl.load(Ordering::Relaxed);
    let r = widgets::toggle(ui, "🎧", pfl, theme::tokens().good).on_hover_text(tr("Headphone cue"));
    a11y::toggle(&r, &trf!("Headphone cue, deck {deck}", deck = letter), pfl);
    if r.clicked() {
        app.run("mixer.channel.pfl", json!({"deck": d + 1, "on": !pfl}));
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
                app.run("mixer.channel.volume.set", json!({"deck": d + 1, "value": t}));
            }
        }
        if response.double_clicked() {
            app.run("mixer.channel.volume.set", json!({"deck": d + 1, "value": 1.0}));
        }
        a11y::slider(&response, &a11y::percent(&trf!("Volume, deck {deck}", deck = letter), v));
        if let Some(t) = a11y::slider_keys(&response, v, 0.0, 1.0, 1.0, a11y::Steps::of_range(0.0, 1.0)) {
            app.run("mixer.channel.volume.set", json!({"deck": d + 1, "value": t}));
        }
        let (l, r) = (st.peak_l.get(), st.peak_r.get());
        widgets::vu_vertical(ui, l, r, Vec2::new(12.0, fader_h), &trf!("Level, deck {deck}", deck = letter));
    });
    // Crossfader assignment.
    let assign = app.decks[d].xfader_assign;
    ui.horizontal(|ui| {
        let names = [
            trf!("A: crossfader side A, deck {deck}", deck = letter),
            trf!("Thru: not on the crossfader, deck {deck}", deck = letter),
            trf!("B: crossfader side B, deck {deck}", deck = letter),
        ];
        for (i, (label, side, name)) in
            [("A", -1i8, "left"), ("—", 0, "thru"), ("B", 1, "right")].into_iter().enumerate()
        {
            let r = ui.selectable_label(assign == side, RichText::new(label).small());
            a11y::toggle(&r, &names[i], assign == side);
            if r.clicked() {
                app.run("mixer.channel.crossfader_assign", json!({"deck": d + 1, "side": name}));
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
            app.run("mixer.crossfader.set", json!({"value": t}));
        }
    }
    if response.double_clicked() {
        app.run("mixer.crossfader.set", json!({"value": 0.5}));
    }
    // Accessibility: a slider from A (0 %) to B (100 %); Delete centres it.
    let x = app.mixer.crossfader;
    let text = if (x - 0.5).abs() < 0.005 {
        tr("centre").to_string()
    } else {
        trf!("{percent} % towards B", percent = format!("{:.0}", x * 100.0))
    };
    a11y::slider(
        &response,
        &a11y::SliderValue {
            name: tr("Crossfader"),
            value: f64::from(x),
            min: 0.0,
            max: 1.0,
            step: 0.02,
            text,
        },
    );
    if let Some(t) = a11y::slider_keys(&response, x, 0.0, 1.0, 0.5, a11y::Steps::of_range(0.0, 1.0)) {
        app.run("mixer.crossfader.set", json!({"value": t}));
    }
}
