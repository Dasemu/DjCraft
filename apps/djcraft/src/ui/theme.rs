//! Dark DJ-booth theme.

use egui::{Color32, CornerRadius, Stroke, Visuals};

pub const BG: Color32 = Color32::from_rgb(0x12, 0x13, 0x17);
pub const PANEL: Color32 = Color32::from_rgb(0x1b, 0x1d, 0x23);
pub const PANEL_LIGHT: Color32 = Color32::from_rgb(0x26, 0x29, 0x31);
pub const BORDER: Color32 = Color32::from_rgb(0x33, 0x37, 0x42);
pub const TEXT: Color32 = Color32::from_rgb(0xe6, 0xe8, 0xee);
pub const DIM: Color32 = Color32::from_rgb(0x8a, 0x90, 0x9e);
pub const ACCENT: Color32 = Color32::from_rgb(0x2f, 0xb7, 0xf5);
pub const GREEN: Color32 = Color32::from_rgb(0x4c, 0xd9, 0x64);
pub const YELLOW: Color32 = Color32::from_rgb(0xf5, 0xc1, 0x2f);
pub const RED: Color32 = Color32::from_rgb(0xe5, 0x39, 0x35);
pub const WAVE_LOW: Color32 = Color32::from_rgb(0x2a, 0x5c, 0xd6);
pub const WAVE_MID: Color32 = Color32::from_rgb(0xe8, 0x8a, 0x2e);
pub const WAVE_HIGH: Color32 = Color32::from_rgb(0xf2, 0xf4, 0xf8);

pub fn apply(ctx: &egui::Context, scale: f32) {
    let mut v = Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = PANEL;
    v.extreme_bg_color = Color32::from_rgb(0x0c, 0x0d, 0x10);
    v.faint_bg_color = PANEL_LIGHT;
    v.widgets.noninteractive.bg_fill = PANEL;
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    v.widgets.inactive.bg_fill = PANEL_LIGHT;
    v.widgets.inactive.weak_bg_fill = PANEL_LIGHT;
    v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    v.widgets.hovered.bg_fill = Color32::from_rgb(0x32, 0x36, 0x40);
    v.widgets.hovered.weak_bg_fill = Color32::from_rgb(0x32, 0x36, 0x40);
    v.widgets.active.bg_fill = ACCENT;
    v.widgets.active.weak_bg_fill = ACCENT;
    v.selection.bg_fill = Color32::from_rgb(0x1f, 0x4e, 0x6b);
    v.selection.stroke = Stroke::new(1.0_f32, ACCENT);
    v.window_corner_radius = CornerRadius::same(6);
    v.widgets.inactive.corner_radius = CornerRadius::same(4);
    v.widgets.hovered.corner_radius = CornerRadius::same(4);
    v.widgets.active.corner_radius = CornerRadius::same(4);
    v.window_stroke = Stroke::new(1.0_f32, BORDER);
    ctx.set_visuals(v);
    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = egui::vec2(6.0, 4.0);
    style.spacing.button_padding = egui::vec2(8.0, 4.0);
    ctx.set_style(style);
    ctx.set_zoom_factor(scale.clamp(0.7, 2.0));
}

pub fn panel_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(PANEL)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(6.0)
}
