//! Waveform rendering: scrolling detail view and full-track overview.

use super::theme::hot_cue_colors;
use super::{a11y, fmt_time, theme};
use djcraft_analysis::{TempoMap, WaveformSummary};
use djcraft_i18n::{tr, trf};
use egui::{Color32, CornerRadius, Pos2, Rect, Stroke, Ui};

pub struct WaveMarkers {
    pub cue: Option<f64>,
    pub hot_cues: Vec<Option<f64>>,
    pub loop_region: Option<(f64, f64)>,
    /// The deck's beat grid (constant or variable).
    pub grid: Option<std::sync::Arc<TempoMap>>,
    /// Mark the grid's anchors (while the grid editor is open).
    pub show_anchors: bool,
    pub slip_position: Option<f64>,
    /// Per hot cue colour (parallel to `hot_cues`; falls back to the pad colour).
    pub hot_cue_colors: Vec<Color32>,
    /// Per hot cue label (empty = none).
    pub hot_cue_labels: Vec<String>,
    /// Saved loops (start, end, label) in seconds.
    pub saved_loops: Vec<(f64, f64, String)>,
}

impl WaveMarkers {
    fn cue_color(&self, i: usize) -> Color32 {
        let defaults = hot_cue_colors();
        self.hot_cue_colors.get(i).copied().unwrap_or(defaults[i % defaults.len()])
    }
}

/// Draw the scrolling waveform centred on `position` (seconds) showing `window_secs`.
#[allow(clippy::too_many_arguments)]
pub fn scrolling(
    ui: &mut Ui,
    rect: Rect,
    wave: Option<&WaveformSummary>,
    position: f64,
    duration: f64,
    window_secs: f64,
    accent: Color32,
    markers: &WaveMarkers,
) {
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, CornerRadius::same(theme::tokens().radius_md), theme::tokens().wave_bg);
    let Some(wave) = wave else {
        return;
    };
    if wave.is_empty() || duration <= 0.0 {
        return;
    }
    let px_per_sec = rect.width() as f64 / window_secs;
    let t0 = position - window_secs / 2.0;
    let bps = wave.bins_per_second as f64;
    let mid_y = rect.center().y;
    let half_h = rect.height() / 2.0 - 2.0;

    // Loop region shading.
    if let Some((s, e)) = markers.loop_region {
        if e > s {
            let x0 = rect.left() + ((s - t0) * px_per_sec) as f32;
            let x1 = rect.left() + ((e - t0) * px_per_sec) as f32;
            let r = Rect::from_min_max(
                Pos2::new(x0.max(rect.left()), rect.top()),
                Pos2::new(x1.min(rect.right()), rect.bottom()),
            );
            if r.width() > 0.0 {
                painter.rect_filled(r, CornerRadius::ZERO, theme::with_alpha(theme::tokens().wave_loop, 36));
            }
        }
    }

    // Bins: one column per bin, but never more than ~2 columns per pixel.
    let bin_px = (px_per_sec / bps) as f32;
    let step = if bin_px < 0.5 { (0.5 / bin_px).ceil() as usize } else { 1 };
    let first_bin = ((t0 * bps).floor() as i64).max(0) as usize;
    let last_bin = (((t0 + window_secs) * bps).ceil() as usize).min(wave.len());
    let mut b = first_bin;
    while b < last_bin {
        let x = rect.left() + (((b as f64 / bps) - t0) * px_per_sec) as f32;
        let w = (bin_px * step as f32).max(1.0);
        // Aggregate `step` bins.
        let end = (b + step).min(last_bin);
        let (mut lo, mut mi, mut hi) = (0u32, 0u32, 0u32);
        for i in b..end {
            lo = lo.max(wave.low[i] as u32);
            mi = mi.max(wave.mid[i] as u32);
            hi = hi.max(wave.high[i] as u32);
        }
        let lo_h = lo as f32 / 255.0 * half_h;
        let mi_h = mi as f32 / 255.0 * half_h;
        let hi_h = hi as f32 / 255.0 * half_h;
        // Draw tallest first so smaller bands overlay.
        let mut bands = [
            (lo_h, theme::tokens().wave_low),
            (mi_h, theme::tokens().wave_mid),
            (hi_h, theme::tokens().wave_high),
        ];
        bands.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        for (h, c) in bands {
            if h < 0.5 {
                continue;
            }
            painter.rect_filled(
                Rect::from_min_max(Pos2::new(x, mid_y - h), Pos2::new(x + w, mid_y + h)),
                CornerRadius::ZERO,
                c,
            );
        }
        b = end;
    }

    // Beat grid: the real beat positions of the tempo map (a variable grid's beats are not
    // evenly spaced).
    if let Some(grid) = markers.grid.as_deref() {
        let first = grid.beat_at(t0).floor() as i64;
        let last = grid.beat_at(t0 + window_secs).ceil() as i64;
        let mut seg = 0usize;
        if (last - first) < 400 {
            for k in first..=last {
                let t = grid.secs_of_beat_hinted(k as f64, &mut seg);
                let x = rect.left() + ((t - t0) * px_per_sec) as f32;
                if x < rect.left() || x > rect.right() {
                    continue;
                }
                let downbeat = k.rem_euclid(4) == 0;
                let (c, h) = if downbeat {
                    (theme::with_alpha(theme::tokens().wave_beat, 140), rect.height())
                } else {
                    (theme::with_alpha(theme::tokens().wave_beat, 50), rect.height() * 0.5)
                };
                painter.line_segment(
                    [Pos2::new(x, mid_y - h / 2.0), Pos2::new(x, mid_y + h / 2.0)],
                    Stroke::new(1.0_f32, c),
                );
            }
        }
        // Anchors (grid editor open): a line with a flag at the top.
        if markers.show_anchors {
            let c = theme::tokens().warn;
            for a in grid.anchors() {
                let x = rect.left() + ((a.secs - t0) * px_per_sec) as f32;
                if x < rect.left() || x > rect.right() {
                    continue;
                }
                painter.line_segment(
                    [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
                    Stroke::new(0.75 * theme::tokens().stroke_medium, theme::with_alpha(c, 200)),
                );
                painter.add(egui::Shape::convex_polygon(
                    vec![
                        Pos2::new(x, rect.top()),
                        Pos2::new(x + 7.0, rect.top() + 4.0),
                        Pos2::new(x, rect.top() + 8.0),
                    ],
                    c,
                    Stroke::NONE,
                ));
            }
        }
    }

    // Saved loops: faint outline band at the bottom with the label.
    for (s, e, label) in &markers.saved_loops {
        let x0 = rect.left() + ((s - t0) * px_per_sec) as f32;
        let x1 = rect.left() + ((e - t0) * px_per_sec) as f32;
        if x1 < rect.left() || x0 > rect.right() {
            continue;
        }
        let band = Rect::from_min_max(
            Pos2::new(x0.max(rect.left()), rect.bottom() - 5.0),
            Pos2::new(x1.min(rect.right()), rect.bottom()),
        );
        painter.rect_filled(band, CornerRadius::ZERO, theme::with_alpha(theme::tokens().wave_loop, 90));
        if !label.is_empty() && x0 >= rect.left() {
            painter.text(
                Pos2::new(x0 + 3.0, rect.bottom() - 7.0),
                egui::Align2::LEFT_BOTTOM,
                label,
                theme::font(theme::tokens().font_tiny),
                theme::with_alpha(theme::tokens().wave_loop, 200),
            );
        }
    }

    // Cue markers.
    let marker = |t: f64, color: Color32, label: Option<String>, name: &str| {
        let x = rect.left() + ((t - t0) * px_per_sec) as f32;
        if x >= rect.left() && x <= rect.right() {
            painter.line_segment(
                [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
                Stroke::new(theme::tokens().stroke_medium, color),
            );
            painter.rect_filled(
                Rect::from_min_size(
                    Pos2::new(x, rect.top()),
                    egui::vec2(
                        theme::tokens().fader_handle,
                        theme::tokens().fader_handle - theme::tokens().space_xs,
                    ),
                ),
                CornerRadius::same(theme::tokens().radius_xs),
                color,
            );
            if let Some(l) = label {
                painter.text(
                    Pos2::new(x + 7.0, rect.top() + 6.0),
                    egui::Align2::CENTER_CENTER,
                    l,
                    theme::font(theme::tokens().font_tiny),
                    theme::readable_on(color),
                );
            }
            if !name.is_empty() {
                let galley =
                    painter.layout_no_wrap(name.to_string(), theme::font(theme::tokens().font_small), color);
                let bg = Rect::from_min_size(
                    Pos2::new(x + 15.0, rect.top()),
                    galley.size() + egui::vec2(theme::tokens().space_sm, 0.0),
                );
                painter.rect_filled(
                    bg,
                    CornerRadius::same(theme::tokens().radius_xs),
                    theme::with_alpha(theme::tokens().wave_scrim, 160),
                );
                painter.galley(Pos2::new(x + 17.0, rect.top()), galley, color);
            }
        }
    };
    if let Some(c) = markers.cue {
        marker(c, theme::tokens().wave_cue, Some("C".into()), "");
    }
    for (i, hc) in markers.hot_cues.iter().enumerate() {
        if let Some(t) = hc {
            let name = markers.hot_cue_labels.get(i).map(String::as_str).unwrap_or("");
            marker(*t, markers.cue_color(i), Some((i + 1).to_string()), name);
        }
    }
    if let Some(sp) = markers.slip_position {
        let x = rect.left() + ((sp - t0) * px_per_sec) as f32;
        if x >= rect.left() && x <= rect.right() {
            painter.line_segment(
                [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
                Stroke::new(1.0_f32, theme::with_alpha(theme::tokens().wave_slip, 110)),
            );
        }
    }

    // Playhead.
    let cx = rect.center().x;
    painter.line_segment(
        [Pos2::new(cx, rect.top()), Pos2::new(cx, rect.bottom())],
        Stroke::new(theme::tokens().stroke_medium, accent),
    );

    // Beyond end of track shading.
    let end_x = rect.left() + ((duration - t0) * px_per_sec) as f32;
    if end_x < rect.right() {
        painter.rect_filled(
            Rect::from_min_max(Pos2::new(end_x.max(rect.left()), rect.top()), rect.max),
            CornerRadius::ZERO,
            theme::with_alpha(theme::tokens().wave_scrim, 120),
        );
    }
}

/// What the waveform's beat grid says, for its accessibility description, with the keys.
pub fn describe_grid(grid: Option<&TempoMap>, loaded: bool) -> String {
    let keys = tr("Left/Right: move 1 s (Shift: 0.1 s) · PageUp/PageDown: jump 4 beats · Home/End: start/end · + and −: zoom");
    match grid {
        Some(g) if g.is_variable() => trf!("Variable beat grid. {keys}", keys = keys),
        Some(g) => trf!("Beat grid at {bpm} BPM. {keys}", bpm = format!("{:.2}", g.bpm_at(0.0)), keys = keys),
        None if loaded => trf!("No beat grid. {keys}", keys = keys),
        None => tr("No track loaded").to_string(),
    }
}

/// The cue, hot cue and loop markers of the overview as accessibility nodes under it ("Hot cue 1
/// at 0:32.0"), so they are not only coloured lines.
pub fn marker_nodes(ctx: &egui::Context, parent: &egui::Response, markers: &WaveMarkers, duration: f64) {
    if duration <= 0.0 {
        return;
    }
    let rect = parent.rect;
    let at = |t: f64| {
        let x = rect.left() + (t / duration).clamp(0.0, 1.0) as f32 * rect.width();
        Rect::from_min_max(Pos2::new(x - 1.0, rect.top()), Pos2::new(x + 1.0, rect.bottom()))
    };
    let mut nodes: Vec<(egui::Id, Rect, String)> = Vec::new();
    if let Some(c) = markers.cue {
        nodes.push((parent.id.with("cue"), at(c), trf!("Cue at {time}", time = fmt_time(c))));
    }
    for (i, hc) in markers.hot_cues.iter().enumerate() {
        if let Some(t) = hc {
            let label = markers.hot_cue_labels.get(i).map(String::as_str).unwrap_or("");
            let name = if label.is_empty() {
                trf!("Hot cue {n} at {time}", n = i + 1, time = fmt_time(*t))
            } else {
                trf!("Hot cue {n} at {time}: {label}", n = i + 1, time = fmt_time(*t), label = label)
            };
            nodes.push((parent.id.with(("hot_cue", i)), at(*t), name));
        }
    }
    if let Some((s, e)) = markers.loop_region {
        nodes.push((
            parent.id.with("loop"),
            at(s).union(at(e)),
            trf!("Active loop from {start} to {end}", start = fmt_time(s), end = fmt_time(e)),
        ));
    }
    for (i, (s, e, _)) in markers.saved_loops.iter().enumerate() {
        nodes.push((
            parent.id.with(("saved_loop", i)),
            at(*s).union(at(*e)),
            trf!("Saved loop from {start} to {end}", start = fmt_time(*s), end = fmt_time(*e)),
        ));
    }
    ctx.with_accessibility_parent(parent.id, || {
        for (id, r, name) in nodes {
            a11y::surface(ctx, id, r, egui::accesskit::Role::Label, &name, None);
        }
    });
}

/// Draw the whole-track overview with the current position; returns a click
/// position as a fraction if the user clicked/dragged, and the overview's response.
#[allow(clippy::too_many_arguments)]
pub fn overview(
    ui: &mut Ui,
    id_salt: usize,
    rect: Rect,
    wave: Option<&WaveformSummary>,
    position_frac: f64,
    accent: Color32,
    markers: &WaveMarkers,
    duration: f64,
) -> (Option<f64>, egui::Response) {
    let response = ui.interact(rect, ui.id().with(("overview", id_salt)), egui::Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, CornerRadius::same(theme::tokens().radius_sm), theme::tokens().wave_bg);
    if let Some(wave) = wave {
        if !wave.is_empty() {
            let n = wave.len();
            let cols = rect.width().max(1.0) as usize;
            let mid_y = rect.center().y;
            let half_h = rect.height() / 2.0 - 1.0;
            for c in 0..cols {
                let b0 = c * n / cols;
                let b1 = ((c + 1) * n / cols).max(b0 + 1).min(n);
                let (mut lo, mut mi, mut hi) = (0u32, 0u32, 0u32);
                for i in b0..b1 {
                    lo = lo.max(wave.low[i] as u32);
                    mi = mi.max(wave.mid[i] as u32);
                    hi = hi.max(wave.high[i] as u32);
                }
                let x = rect.left() + c as f32;
                let played = (c as f64 / cols as f64) < position_frac;
                let dim = |col: Color32| if played { col } else { col.gamma_multiply(0.45) };
                let mut bands = [
                    (lo as f32 / 255.0 * half_h, theme::tokens().wave_low),
                    (mi as f32 / 255.0 * half_h, theme::tokens().wave_mid),
                    (hi as f32 / 255.0 * half_h, theme::tokens().wave_high),
                ];
                bands.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
                for (h, col) in bands {
                    if h < 0.5 {
                        continue;
                    }
                    painter.line_segment(
                        [Pos2::new(x, mid_y - h), Pos2::new(x, mid_y + h)],
                        Stroke::new(1.0_f32, dim(col)),
                    );
                }
            }
            // Cue markers on the overview.
            if duration > 0.0 {
                let mark = |t: f64, col: Color32| {
                    let x = rect.left() + (t / duration) as f32 * rect.width();
                    painter.line_segment(
                        [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
                        Stroke::new(1.0_f32, col),
                    );
                };
                if let Some(c) = markers.cue {
                    mark(c, theme::tokens().wave_cue);
                }
                for (s, e, _) in &markers.saved_loops {
                    let x0 = rect.left() + (s / duration) as f32 * rect.width();
                    let x1 = rect.left() + (e / duration) as f32 * rect.width();
                    painter.rect_filled(
                        Rect::from_min_max(
                            Pos2::new(x0, rect.top()),
                            Pos2::new(x1.max(x0 + 1.0), rect.bottom()),
                        ),
                        CornerRadius::ZERO,
                        theme::with_alpha(theme::tokens().wave_loop, 28),
                    );
                }
                for (i, hc) in markers.hot_cues.iter().enumerate() {
                    if let Some(t) = hc {
                        mark(*t, markers.cue_color(i));
                    }
                }
                if let Some((s, e)) = markers.loop_region {
                    let x0 = rect.left() + (s / duration) as f32 * rect.width();
                    let x1 = rect.left() + (e / duration) as f32 * rect.width();
                    painter.rect_filled(
                        Rect::from_min_max(Pos2::new(x0, rect.top()), Pos2::new(x1, rect.bottom())),
                        CornerRadius::ZERO,
                        theme::with_alpha(theme::tokens().wave_loop, 60),
                    );
                }
            }
        }
    }
    let px = rect.left() + position_frac as f32 * rect.width();
    painter.line_segment(
        [Pos2::new(px, rect.top()), Pos2::new(px, rect.bottom())],
        Stroke::new(theme::tokens().stroke_medium, accent),
    );

    if response.clicked() || response.dragged() {
        if let Some(p) = response.interact_pointer_pos() {
            return (Some(((p.x - rect.left()) / rect.width()).clamp(0.0, 1.0) as f64), response);
        }
    }
    (None, response)
}
