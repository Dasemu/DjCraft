//! Custom widgets: rotary knob, VU meters, pads, toggle buttons.

use super::theme;
use egui::{
    epaint::PathShape, Align2, Color32, CornerRadius, FontId, Pos2, Rect, Response, Sense, Stroke, Ui, Vec2,
};
use std::f32::consts::PI;

/// Rotary knob. Drag vertically (or horizontally) to change; double-click resets.
pub fn knob(
    ui: &mut Ui,
    value: &mut f32,
    min: f32,
    max: f32,
    default: f32,
    label: &str,
    size: f32,
) -> Response {
    knob_colored(ui, value, min, max, default, label, size, theme::tokens().accent, false)
}

/// Knob with custom colour; `bipolar` draws the arc from the centre.
#[allow(clippy::too_many_arguments)]
pub fn knob_colored(
    ui: &mut Ui,
    value: &mut f32,
    min: f32,
    max: f32,
    default: f32,
    label: &str,
    size: f32,
    color: Color32,
    bipolar: bool,
) -> Response {
    let total = Vec2::new(size.max(34.0), size + 14.0);
    let (rect, mut response) = ui.allocate_exact_size(total, Sense::click_and_drag());
    let knob_rect =
        Rect::from_center_size(Pos2::new(rect.center().x, rect.top() + size / 2.0), Vec2::splat(size));
    let range = (max - min).max(1e-6);

    if response.double_clicked() {
        *value = default;
        response.mark_changed();
    } else if response.dragged() {
        let d = response.drag_delta();
        let delta = (-d.y + d.x) / 150.0 * range;
        let speed = if ui.input(|i| i.modifiers.shift) { 0.2 } else { 1.0 };
        let new = (*value + delta * speed).clamp(min, max);
        if new != *value {
            *value = new;
            response.mark_changed();
        }
    }
    let scroll = ui.input(|i| i.raw_scroll_delta.y);
    if response.hovered() && scroll != 0.0 {
        let new = (*value + scroll.signum() * range * 0.02).clamp(min, max);
        if new != *value {
            *value = new;
            response.mark_changed();
        }
    }

    let painter = ui.painter();
    let center = knob_rect.center();
    let radius = size / 2.0 - 2.0;
    let start = 0.75 * PI;
    let sweep = 1.5 * PI;
    let t = ((*value - min) / range).clamp(0.0, 1.0);
    // Background arc.
    arc(painter, center, radius, start, start + sweep, Stroke::new(3.0_f32, theme::tokens().knob_track));
    // Value arc.
    if bipolar {
        let mid = start + sweep * 0.5;
        let end = start + sweep * t;
        arc(painter, center, radius, mid.min(end), mid.max(end), Stroke::new(3.0_f32, color));
    } else {
        arc(painter, center, radius, start, start + sweep * t, Stroke::new(3.0_f32, color));
    }
    // Body + pointer.
    let body_r = radius - 5.0;
    painter.circle_filled(
        center,
        body_r,
        if response.hovered() { theme::tokens().knob_hover } else { theme::tokens().knob_body },
    );
    painter.circle_stroke(center, body_r, Stroke::new(1.0_f32, theme::tokens().border));
    let angle = start + sweep * t;
    let dir = Vec2::new(angle.cos(), angle.sin());
    painter.line_segment(
        [center + dir * (body_r * 0.35), center + dir * (body_r - 1.0)],
        Stroke::new(2.0_f32, theme::tokens().knob_pointer),
    );
    painter.text(
        Pos2::new(rect.center().x, rect.bottom() - 6.0),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(theme::tokens().font_small),
        theme::tokens().dim,
    );
    if response.hovered() || response.dragged() {
        response = response.on_hover_text(format!("{label}: {value:.2}"));
    }
    response
}

fn arc(painter: &egui::Painter, center: Pos2, radius: f32, from: f32, to: f32, stroke: Stroke) {
    if to <= from {
        return;
    }
    let n = ((to - from) / (PI / 24.0)).ceil().max(2.0) as usize;
    let pts: Vec<Pos2> = (0..=n)
        .map(|i| {
            let a = from + (to - from) * i as f32 / n as f32;
            center + Vec2::new(a.cos(), a.sin()) * radius
        })
        .collect();
    painter.add(PathShape::line(pts, stroke));
}

fn level_color(t: f32) -> Color32 {
    if t > 0.93 {
        theme::tokens().meter_high
    } else if t > 0.75 {
        theme::tokens().meter_mid
    } else {
        theme::tokens().meter_low
    }
}

fn db_to_meter(peak: f32) -> f32 {
    // Map -60 dB..0 dB onto 0..1.
    let db = 20.0 * peak.max(1e-6).log10();
    ((db + 60.0) / 60.0).clamp(0.0, 1.0)
}

/// Vertical stereo VU meter.
pub fn vu_vertical(ui: &mut Ui, left: f32, right: f32, size: Vec2) {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(theme::tokens().radius_xs), theme::tokens().well);
    let w = (rect.width() - 3.0) / 2.0;
    for (i, lvl) in [left, right].iter().enumerate() {
        let x0 = rect.left() + 1.0 + i as f32 * (w + 1.0);
        let t = db_to_meter(*lvl);
        let segments = 24;
        for s in 0..segments {
            let st = s as f32 / segments as f32;
            if st > t {
                break;
            }
            let y1 = rect.bottom() - 1.0 - st * (rect.height() - 2.0);
            let y0 = y1 - (rect.height() - 2.0) / segments as f32 + 1.0;
            painter.rect_filled(
                Rect::from_min_max(Pos2::new(x0, y0), Pos2::new(x0 + w, y1)),
                CornerRadius::ZERO,
                level_color(st),
            );
        }
    }
}

/// Horizontal stereo VU meter.
pub fn vu_horizontal(ui: &mut Ui, left: f32, right: f32, width: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 14.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(theme::tokens().radius_xs), theme::tokens().well);
    let h = (rect.height() - 3.0) / 2.0;
    for (i, lvl) in [left, right].iter().enumerate() {
        let y0 = rect.top() + 1.0 + i as f32 * (h + 1.0);
        let t = db_to_meter(*lvl);
        let segments = 32;
        for s in 0..segments {
            let st = s as f32 / segments as f32;
            if st > t {
                break;
            }
            let x0 = rect.left() + 1.0 + st * (rect.width() - 2.0);
            let x1 = x0 + (rect.width() - 2.0) / segments as f32 - 1.0;
            painter.rect_filled(
                Rect::from_min_max(Pos2::new(x0, y0), Pos2::new(x1, y0 + h)),
                CornerRadius::ZERO,
                level_color(st),
            );
        }
    }
}

/// A coloured performance pad. Returns the response (use `is_pointer_button_down_on`
/// for momentary behaviour).
pub fn pad(ui: &mut Ui, label: &str, color: Color32, lit: bool, size: Vec2) -> Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let painter = ui.painter();
    let pressed = response.is_pointer_button_down_on();
    let fill = if lit || pressed { color } else { theme::with_alpha(color, 40) };
    painter.rect_filled(rect, CornerRadius::same(theme::tokens().radius_md), fill);
    painter.rect_stroke(
        rect,
        CornerRadius::same(theme::tokens().radius_md),
        Stroke::new(1.0_f32, if response.hovered() { theme::tokens().focus_ring } else { color }),
        egui::StrokeKind::Inside,
    );
    let text_color = if lit || pressed { theme::readable_on(color) } else { theme::tokens().text };
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(theme::tokens().font_body),
        text_color,
    );
    response
}

/// Toggle-style button that lights up when active.
pub fn toggle(ui: &mut Ui, label: &str, active: bool, color: Color32) -> Response {
    let fill = if active { color } else { theme::tokens().panel_light };
    let text = if active { theme::readable_on(color) } else { theme::tokens().text };
    ui.add(
        egui::Button::new(egui::RichText::new(label).color(text).size(theme::tokens().font_body))
            .fill(fill)
            .min_size(Vec2::new(0.0, theme::tokens().control_height)),
    )
}

/// Momentary button sized for transport controls.
pub fn big_button(ui: &mut Ui, label: &str, active: bool, color: Color32, size: Vec2) -> Response {
    let fill = if active { color } else { theme::tokens().panel_light };
    let text = if active { theme::readable_on(color) } else { theme::tokens().text };
    ui.add_sized(
        size,
        egui::Button::new(egui::RichText::new(label).color(text).size(theme::tokens().font_label).strong())
            .fill(fill),
    )
}
