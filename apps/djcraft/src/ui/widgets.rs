//! Custom widgets: rotary knob, VU meters, pads, toggle buttons.
//!
//! Accessibility (rule 21): each widget exposes a role, its label as a first name, its value or
//! state, and works from the keyboard when focused (`ui::a11y`); callers give it a full name
//! that says which deck or channel it belongs to.

use super::{a11y, theme};
use egui::{epaint::PathShape, Align2, Color32, CornerRadius, Pos2, Rect, Response, Sense, Stroke, Ui, Vec2};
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
    let t = theme::tokens();
    let total = Vec2::new(size.max(t.knob_cell), size + t.font_small + t.space_sm);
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
    // Keyboard: arrows, PageUp/PageDown, Home/End, Delete resets (as a double-click does).
    if let Some(new) =
        a11y::slider_keys(&response, *value, min, max, default, a11y::Steps::of_range(min, max))
    {
        *value = new;
        response.mark_changed();
    }
    a11y::slider(
        &response,
        &a11y::SliderValue {
            name: label,
            value: f64::from(*value),
            min: f64::from(min),
            max: f64::from(max),
            step: f64::from(range / 50.0),
            text: format!("{value:.2}"),
        },
    );

    let painter = ui.painter();
    let center = knob_rect.center();
    let radius = (size / 2.0 - t.stroke_medium).max(1.0);
    let start = 0.75 * PI;
    let sweep = 1.5 * PI;
    let frac = ((*value - min) / range).clamp(0.0, 1.0);
    // Background arc.
    arc(painter, center, radius, start, start + sweep, Stroke::new(t.stroke_thick, t.knob_track));
    // Value arc.
    if bipolar {
        let mid = start + sweep * 0.5;
        let end = start + sweep * frac;
        arc(painter, center, radius, mid.min(end), mid.max(end), Stroke::new(t.stroke_thick, color));
    } else {
        arc(painter, center, radius, start, start + sweep * frac, Stroke::new(t.stroke_thick, color));
    }
    // Body + pointer.
    let body_r = (radius - t.stroke_thick - t.stroke_medium).max(1.0);
    painter.circle_filled(center, body_r, if response.hovered() { t.knob_hover } else { t.knob_body });
    painter.circle_stroke(center, body_r, Stroke::new(t.stroke_thin, t.border));
    let angle = start + sweep * frac;
    let dir = Vec2::new(angle.cos(), angle.sin());
    painter.line_segment(
        [center + dir * (body_r * 0.35), center + dir * (body_r - t.stroke_thin)],
        Stroke::new(t.stroke_medium, t.knob_pointer),
    );
    painter.text(
        Pos2::new(rect.center().x, rect.bottom() - (t.font_small + t.space_sm) / 2.0 + t.space_xs / 2.0),
        Align2::CENTER_CENTER,
        label,
        theme::font(t.font_small),
        t.dim,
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

/// The louder channel's peak in dBFS, for the meter's accessibility value.
fn peak_db(left: f32, right: f32) -> f32 {
    20.0 * left.max(right).max(1e-6).log10()
}

/// Vertical stereo VU meter (`name` is its accessible name).
pub fn vu_vertical(ui: &mut Ui, left: f32, right: f32, size: Vec2, name: &str) {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    a11y::meter(ui.ctx(), resp.id, rect, name, peak_db(left, right));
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

/// Horizontal stereo VU meter (`name` is its accessible name).
pub fn vu_horizontal(ui: &mut Ui, left: f32, right: f32, width: f32, name: &str) {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, theme::tokens().meter_h), Sense::hover());
    a11y::meter(ui.ctx(), resp.id, rect, name, peak_db(left, right));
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
        Stroke::new(
            theme::tokens().stroke_thin,
            if response.hovered() { theme::tokens().focus_ring } else { color },
        ),
        egui::StrokeKind::Inside,
    );
    let text_color = if lit || pressed { theme::readable_on(color) } else { theme::tokens().text };
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        theme::font(theme::tokens().font_body),
        text_color,
    );
    if lit {
        active_mark(ui, rect, text_color);
    }
    a11y::toggle(&response, label, lit);
    response
}

/// The shape that says "on" besides the fill colour (rule 21: colour is not the only signal): a
/// short bar along the bottom edge, in the label colour.
fn active_mark(ui: &Ui, rect: Rect, color: Color32) {
    let t = theme::tokens();
    let w = (rect.width() * 0.4).clamp(t.space_md, 2.0 * t.space_xl);
    let bar = Rect::from_center_size(
        Pos2::new(rect.center().x, rect.bottom() - 1.75 * t.stroke_medium),
        Vec2::new(w, t.stroke_medium),
    );
    ui.painter().rect_filled(bar, CornerRadius::same(t.radius_xs / 2), color);
}

/// Toggle-style button that lights up when active.
pub fn toggle(ui: &mut Ui, label: &str, active: bool, color: Color32) -> Response {
    let fill = if active { color } else { theme::tokens().panel_light };
    let text = if active { theme::readable_on(color) } else { theme::tokens().text };
    let r = ui.add(
        egui::Button::new(egui::RichText::new(label).color(text).size(theme::tokens().font_body))
            .fill(fill)
            .min_size(Vec2::new(0.0, theme::tokens().control_height)),
    );
    if active {
        active_mark(ui, r.rect, text);
    }
    a11y::toggle(&r, label, active);
    r
}

/// Momentary button sized for transport controls.
pub fn big_button(ui: &mut Ui, label: &str, active: bool, color: Color32, size: Vec2) -> Response {
    let fill = if active { color } else { theme::tokens().panel_light };
    let text = if active { theme::readable_on(color) } else { theme::tokens().text };
    let r = ui.add_sized(
        size,
        egui::Button::new(egui::RichText::new(label).color(text).size(theme::tokens().font_label).strong())
            .fill(fill),
    );
    if active {
        active_mark(ui, r.rect, text);
    }
    r
}
