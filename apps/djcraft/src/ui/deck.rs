//! Deck panel: header, waveforms, jog wheel, transport, hot cues, loops, tempo, FX.

use super::layout::{self, Section};
use super::{a11y, deck_color, deck_name, fmt_time, theme, waveform, widgets};
use crate::app::deck_letter;
use crate::app::{DjCraftApp, AUTO_LOOP_SIZES};
use crate::config::TEMPO_RANGES;
use crate::performance::CueColors;
use djcraft_i18n::{msg, tr, trf, trn};
use egui::{Align, Color32, CornerRadius, Layout, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use serde_json::json;
use std::sync::atomic::Ordering;

pub fn panel(app: &mut DjCraftApp, ui: &mut egui::Ui, d: usize, height: f32) {
    let accent = deck_color(d);
    let t = theme::tokens();
    let focused = app.focused_deck == d;
    let frame = theme::panel_frame().stroke(Stroke::new(
        if focused { t.stroke_medium } else { t.stroke_thin },
        if focused { accent } else { t.border },
    ));
    let width = ui.available_width();
    // Layout: what fits this panel (`ui::layout::deck_plan`).
    let plan = plan(app, d, height, width);
    if (app.view.layout.deck_min_h[d] - plan.min_h).abs() > 0.5 {
        app.view.layout.deck_min_h[d] = plan.min_h;
        ui.ctx().request_repaint();
    }
    let inner_h = (height - layout::frame_overhead(t)).max(0.0);
    // Accessibility: the deck is a named region of the tree (and an F6 stop).
    let region = a11y::Region::Deck(d);
    let ctx = ui.ctx().clone();
    let resp = a11y::group(&ctx, region.id(), egui::accesskit::Role::Region, &region.name(), || {
        frame.show(ui, |ui| {
            ui.set_min_height(inner_h);
            ui.set_max_height(inner_h);
            ui.set_max_width(width - layout::frame_overhead(t));
            let top = ui.cursor().top();
            header(app, ui, d, accent);
            super::video::deck_preview(app, ui, d);
            let top_h = ui.cursor().top() - top;
            if (app.view.layout.top_h[d] - top_h).abs() > 0.5 {
                app.view.layout.top_h[d] = top_h;
                ui.ctx().request_repaint();
            }
            waveforms(app, ui, d, accent, &plan);
            ui.add_space(t.space_sm);
            controls(app, ui, d, accent, &plan);
        })
    });
    app.view.a11y.region_rect(region, resp.response.rect);
    // Drag & drop a browser row onto the deck.
    let r = ui.interact(resp.response.rect, ui.id().with(("deckdrop", d)), Sense::hover());
    if let Some(id) = r.dnd_release_payload::<i64>() {
        app.run("deck.load", json!({"deck": d + 1, "track_id": *id}));
    }
    if r.hovered() && ui.input(|i| i.pointer.any_click()) && !ui.ctx().is_using_pointer() {
        app.run("deck.focus", json!({"deck": d + 1}));
    }
    // Drop external files.
    let dropped: Vec<_> = ui.input(|i| i.raw.dropped_files.clone());
    if !dropped.is_empty() && r.hovered() {
        if let Some(p) = dropped.first().and_then(|f| f.path.clone()) {
            app.run("deck.load", json!({"deck": d + 1, "path": super::dispatch::path_arg(&p)}));
        }
    }
}

/// The deck's layout from the panel size and last frame's measurements.
fn plan(app: &DjCraftApp, d: usize, height: f32, width: f32) -> layout::DeckPlan {
    let t = theme::tokens();
    let lv = &app.view.layout;
    let compact = height < t.deck_compact_h;
    let loaded = app.engine.shared().decks.get(d).is_some_and(|st| st.loaded.load(Ordering::Relaxed));
    let deck = &app.decks[d];
    let mut wanted = [false; 5];
    wanted[Section::Pads.index()] = true;
    wanted[Section::Loops.index()] = true;
    wanted[Section::Grid.index()] = deck.perf.show_grid;
    wanted[Section::Fx.index()] = deck.show_fx;
    wanted[Section::Stems.index()] = app.config.stems.enabled && loaded;
    let estimate = |s: Section| match s {
        Section::Pads => {
            if compact {
                t.pad_compact_h
            } else {
                t.pad_h
            }
        }
        Section::Loops => t.control_height,
        // Tempo, anchor and bars rows.
        Section::Grid => 3.0 * t.control_height + 2.0 * t.space_item_y,
        Section::Fx => t.knob_md + t.font_small + 2.0 * t.control_height,
        Section::Stems => super::stems::strip_height(),
    };
    let measured = |v: f32, e: f32| if v > 0.0 { v } else { e };
    let mut input = layout::DeckInput {
        height,
        width,
        top_h: measured(lv.top_h[d], t.font_readout + 3.0 * t.space_item_y),
        transport_h: measured(lv.transport_h[d], if compact { t.transport_compact_h } else { t.transport_h }),
        tabs_h: measured(lv.tabs_h[d], t.control_height),
        wanted,
        row_h: [0.0; 5],
        pinned: lv.pinned[d],
    };
    // Two passes: the rows' wrapped heights depend on the width the first pass gives them.
    let mut rows_w = width;
    for _ in 0..2 {
        for s in Section::ALL {
            input.row_h[s.index()] = lv.row_h(d, s, rows_w, estimate(s), t.control_height);
        }
        rows_w = layout::deck_plan(&input, t).rows_w;
    }
    layout::deck_plan(&input, t)
}

fn header(app: &mut DjCraftApp, ui: &mut egui::Ui, d: usize, accent: Color32) {
    let st = &app.engine.shared().decks[d];
    let sr = app.sample_rate() as f64;
    let pos = st.position.get() / sr;
    let frames = st.frames.get();
    let dur = frames / sr;
    let remaining = (dur - pos).max(0.0);
    let bpm = st.bpm.get();
    let loaded = st.loaded.load(Ordering::Relaxed);
    let deck = &app.decks[d];
    let variable_grid = loaded && deck.grid.map.as_deref().is_some_and(|g| g.is_variable());
    let mut dvs_click = false;
    let mut eject = false;

    // Layout: the readouts (time, BPM, key) sit right of the title, or on a second line when
    // the deck is too narrow for both; the title is cut short with an ellipsis, never overlapped.
    let t = theme::tokens();
    let readouts_w = app.view.layout.readouts_w[d];
    let two_lines = loaded && ui.available_width() - readouts_w < 0.5 * t.deck_min_w;
    let readouts = |ui: &mut egui::Ui| -> f32 {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if loaded {
                let key = deck
                    .key
                    .map(|k| format!("{} {}", k.camelot(), k.short_name()))
                    .unwrap_or_else(|| "–".into());
                let semis = deck.pitch_semis;
                let key_label = match deck.key {
                    Some(k) if semis.abs() > 0.01 => {
                        let shifted = djcraft_analysis::Key::new(
                            ((k.root as i32 + semis.round() as i32).rem_euclid(12)) as u8,
                            k.minor,
                        );
                        format!("{} → {}", key, shifted.camelot())
                    }
                    _ => key,
                };
                ui.label(RichText::new(key_label).monospace().color(theme::tokens().accent));
                ui.label(
                    RichText::new(if bpm > 0.0 { format!("{bpm:6.2} BPM") } else { "   –   BPM".into() })
                        .monospace()
                        .strong()
                        .size(theme::tokens().font_readout),
                );
                // Variable-tempo beat grids: the BPM is the tempo at the playhead.
                if variable_grid {
                    ui.label(RichText::new(tr("VAR")).small().strong().color(theme::tokens().warn))
                        .on_hover_text(tr("Variable tempo: the BPM shown is the tempo at the playhead"));
                }
                ui.label(
                    RichText::new(format!("-{}", fmt_time(remaining))).monospace().color(theme::tokens().dim),
                );
                ui.label(
                    RichText::new(fmt_time(pos)).monospace().strong().size(theme::tokens().font_readout),
                );
            }
            ui.min_rect().width()
        })
        .inner
    };
    let mut measured = None;
    ui.horizontal(|ui| {
        ui.label(RichText::new(deck_name(d)).strong().color(accent).size(t.font_label));
        dvs_click = super::dvs::deck_button(ui, &app.engine, d);
        if st.master.load(Ordering::Relaxed) {
            ui.label(RichText::new(tr("MASTER")).small().color(t.warn).strong());
        }
        ui.add_space(t.space_md);
        let title = if deck.loading {
            tr("Loading…").to_string()
        } else if let Some(e) = &deck.error {
            format!("⚠ {}", msg(e))
        } else if loaded {
            deck.title.clone()
        } else {
            tr("No track loaded — drag a track here or press Enter").to_string()
        };
        let title_text = title.clone();
        let reserve = if two_lines || !loaded { 0.0 } else { readouts_w + t.space_md };
        let title_w = (ui.available_width() - reserve).max(0.0);
        let row = Vec2::new(title_w, t.interact_h);
        ui.allocate_ui_with_layout(row, Layout::left_to_right(Align::Center), |ui| {
            ui.set_max_width(title_w);
            let title_label = ui.add(
                egui::Label::new(RichText::new(title).strong().size(t.font_title).color(t.text))
                    .truncate()
                    .sense(Sense::click()),
            );
            a11y::name(
                &title_label,
                &trf!("{title}, deck {deck}", title = title_text, deck = deck_letter(d)),
            );
            a11y::describe(&title_label, tr("Shift+F10: menu (eject)"));
            a11y::context_menu(ui, &title_label, &mut |ui| {
                if ui.add_enabled(loaded || deck.loading, egui::Button::new(tr("Eject track"))).clicked() {
                    eject = true;
                    ui.close_menu();
                }
            });
            if !deck.artist.is_empty() && loaded {
                ui.add(egui::Label::new(RichText::new(&deck.artist).color(t.dim)).truncate());
            }
        });
        if !two_lines {
            measured = Some(readouts(ui));
        }
    });
    if two_lines {
        measured = Some(ui.horizontal(|ui| readouts(ui)).inner);
    }
    if let Some(w) = measured.filter(|_| loaded) {
        if (app.view.layout.readouts_w[d] - w).abs() > 0.5 {
            app.view.layout.readouts_w[d] = w;
            ui.ctx().request_repaint();
        }
    }
    if dvs_click {
        app.run("deck.dvs_mode.cycle", json!({"deck": d + 1}));
    }
    if eject {
        app.run("deck.eject", json!({"deck": d + 1}));
    }
}

fn waveforms(app: &mut DjCraftApp, ui: &mut egui::Ui, d: usize, accent: Color32, plan: &layout::DeckPlan) {
    let st = &app.engine.shared().decks[d];
    let sr = app.sample_rate() as f64;
    let pos = st.position.get() / sr;
    let frames = st.frames.get();
    let dur = frames / sr;
    let loaded = st.loaded.load(Ordering::Relaxed);
    let markers = waveform::WaveMarkers {
        cue: loaded.then(|| st.cue.get() / sr),
        hot_cues: st
            .hot_cues
            .iter()
            .map(|c| {
                let v = c.get();
                if v.is_nan() {
                    None
                } else {
                    Some(v / sr)
                }
            })
            .collect(),
        loop_region: if st.loop_active.load(Ordering::Relaxed) {
            Some((st.loop_start.get() / sr, st.loop_end.get() / sr))
        } else {
            None
        },
        grid: if loaded { app.deck_grid(d).cloned() } else { None },
        show_anchors: app.decks[d].perf.show_grid,
        slip_position: if (st.slip.load(Ordering::Relaxed) || st.loop_roll.load(Ordering::Relaxed))
            && st.playing.load(Ordering::Relaxed)
        {
            Some(st.slip_position.get() / sr)
        } else {
            None
        },
        hot_cue_colors: (0..st.hot_cues.len()).map(|i| app.decks[d].perf.cue_color(i)).collect(),
        hot_cue_labels: (0..st.hot_cues.len()).map(|i| app.decks[d].perf.cue_label(i).to_string()).collect(),
        saved_loops: app.decks[d]
            .perf
            .saved_loops
            .iter()
            .flatten()
            .map(|l| (l.start_secs, l.end_secs, l.label.clone()))
            .collect(),
    };
    let wave = app.decks[d].waveform.clone();
    let zoom = app.decks[d].zoom_secs as f64;

    // Scrolling waveform.
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), plan.wave_h), Sense::click_and_drag());
    waveform::scrolling(ui, rect, wave.as_deref(), pos, dur, zoom, accent, &markers);
    // Accessibility: the waveform is the deck's position slider; its keys seek and zoom.
    app.view.a11y.region_entry(a11y::Region::Deck(d), resp.id);
    a11y::slider(
        &resp,
        &a11y::SliderValue {
            name: &trf!("Deck {deck} waveform", deck = deck_letter(d)),
            value: pos,
            min: 0.0,
            max: dur.max(0.0),
            step: 1.0,
            text: trf!("{position} of {duration}", position = fmt_time(pos), duration = fmt_time(dur)),
        },
    );
    a11y::describe(&resp, &waveform::describe_grid(markers.grid.as_deref(), loaded));
    for (id, params) in waveform_keys(&resp, d, app.decks[d].zoom_secs) {
        app.run(id, params);
    }
    // Drag on the waveform = nudge/scratch; wheel = zoom (ctrl) or nudge.
    if resp.drag_started() {
        app.run("deck.jog.touch", json!({"deck": d + 1, "on": true}));
    }
    if resp.dragged() {
        let dx = resp.drag_delta().x as f64;
        let secs_per_px = zoom / rect.width() as f64;
        // Moving the waveform right = moving backwards in time.
        let frames_per_frame = -dx * secs_per_px * sr / (sr / 60.0);
        app.run("deck.scratch", json!({"deck": d + 1, "velocity": frames_per_frame.clamp(-16.0, 16.0)}));
    }
    if resp.drag_stopped() {
        app.run("deck.jog.touch", json!({"deck": d + 1, "on": false}));
    }
    if resp.hovered() {
        let scroll = ui.input(|i| i.raw_scroll_delta.y);
        if scroll != 0.0 {
            if ui.input(|i| i.modifiers.ctrl) {
                let z = (app.decks[d].zoom_secs * if scroll > 0.0 { 0.8 } else { 1.25 }).clamp(1.0, 60.0);
                app.run("deck.view", json!({"deck": d + 1, "zoom_secs": z}));
            } else {
                app.run("deck.seek.relative", json!({"deck": d + 1, "seconds": -(scroll as f64) * 0.01}));
            }
        }
    }

    // Overview.
    let (orect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), plan.overview_h), Sense::hover());
    let frac = if dur > 0.0 { pos / dur } else { 0.0 };
    let (seek, oresp) = waveform::overview(ui, d, orect, wave.as_deref(), frac, accent, &markers, dur);
    if let Some(f) = seek {
        app.run("deck.seek", json!({"deck": d + 1, "fraction": f.clamp(0.0, 1.0)}));
    }
    // Accessibility: the overview is a position slider in per cent of the track.
    let name = trf!("Deck {deck} track overview", deck = deck_letter(d));
    let text = trf!("{percent} % played", percent = format!("{:.0}", frac * 100.0));
    a11y::slider(
        &oresp,
        &a11y::SliderValue { name: &name, value: frac, min: 0.0, max: 1.0, step: 0.01, text },
    );
    waveform::marker_nodes(ui.ctx(), &oresp, &markers, dur);
    if let Some(f) = a11y::slider_keys(
        &oresp,
        frac as f32,
        0.0,
        1.0,
        0.0,
        a11y::Steps { step: 0.01, fine: 0.001, page: 0.1 },
    ) {
        app.run("deck.seek", json!({"deck": d + 1, "fraction": f64::from(f).clamp(0.0, 1.0)}));
    }
}

/// Keys of the focused scrolling waveform: Left/Right move the playhead a second (Shift: a tenth),
/// PageUp/PageDown jump four beats, Home/End go to the start/end, + and − zoom.
fn waveform_keys(resp: &egui::Response, d: usize, zoom: f32) -> Vec<(&'static str, serde_json::Value)> {
    let mut out = Vec::new();
    let deck = d + 1;
    let (inc, dec) = resp.ctx.input(|i| {
        (
            i.has_accesskit_action_request(resp.id, egui::accesskit::Action::Increment),
            i.has_accesskit_action_request(resp.id, egui::accesskit::Action::Decrement),
        )
    });
    if inc || dec {
        out.push(("deck.seek.relative", json!({"deck": deck, "seconds": if inc { 1.0 } else { -1.0 }})));
    }
    if !resp.has_focus() {
        return out;
    }
    a11y::keep_arrows(resp);
    resp.ctx.input(|i| {
        let step = if i.modifiers.shift { 0.1 } else { 1.0 };
        let right = (i.num_presses(egui::Key::ArrowRight) + i.num_presses(egui::Key::ArrowUp)) as f64;
        let left = (i.num_presses(egui::Key::ArrowLeft) + i.num_presses(egui::Key::ArrowDown)) as f64;
        if right != left {
            out.push(("deck.seek.relative", json!({"deck": deck, "seconds": (right - left) * step})));
        }
        if i.key_pressed(egui::Key::PageUp) {
            out.push(("deck.beat_jump", json!({"deck": deck, "beats": 4})));
        }
        if i.key_pressed(egui::Key::PageDown) {
            out.push(("deck.beat_jump", json!({"deck": deck, "beats": -4})));
        }
        if i.key_pressed(egui::Key::Home) {
            out.push(("deck.seek", json!({"deck": deck, "fraction": 0.0})));
        }
        if i.key_pressed(egui::Key::End) {
            out.push(("deck.seek", json!({"deck": deck, "fraction": 1.0})));
        }
        let zoom_in = i.key_pressed(egui::Key::Plus) || i.key_pressed(egui::Key::Equals);
        let zoom_out = i.key_pressed(egui::Key::Minus);
        if zoom_in || zoom_out {
            let z = (zoom * if zoom_in { 0.8 } else { 1.25 }).clamp(1.0, 60.0);
            out.push(("deck.view", json!({"deck": deck, "zoom_secs": z})));
        }
    });
    out
}

fn controls(app: &mut DjCraftApp, ui: &mut egui::Ui, d: usize, accent: Color32, plan: &layout::DeckPlan) {
    let t = theme::tokens();
    let compact = plan.compact;
    ui.horizontal_top(|ui| {
        jog_wheel(app, ui, d, accent, plan.jog);
        ui.add_space(t.space_md);

        // Middle: transport, then the sections that fit (the others behind the section tabs).
        let size = Vec2::new(plan.rows_w, plan.controls_h);
        ui.allocate_ui_with_layout(size, Layout::top_down(Align::Min), |ui| {
            ui.set_max_width(plan.rows_w);
            let h = ui.scope(|ui| transport(app, ui, d, accent, compact)).response.rect.height();
            remember(ui, &mut app.view.layout.transport_h[d], h);
            if plan.tabs {
                ui.add_space(t.space_sm);
                let h = ui.scope(|ui| section_tabs(app, ui, d, plan)).response.rect.height();
                remember(ui, &mut app.view.layout.tabs_h[d], h);
            }
            for s in Section::ALL {
                if !plan.shows(s) {
                    continue;
                }
                ui.add_space(t.space_sm);
                let h = ui
                    .scope(|ui| match s {
                        Section::Pads => super::pads::row(app, ui, d, compact, accent),
                        Section::Loops => loops(app, ui, d, accent),
                        Section::Grid => super::grid_editor::rows(app, ui, d, compact),
                        Section::Fx => super::fx::chain(app, ui, djcraft_engine::FxTarget::Deck(d), accent),
                        Section::Stems => super::stems::strip(app, ui, d, accent),
                    })
                    .response
                    .rect
                    .height();
                if app.view.layout.measure(d, s, h, plan.rows_w) {
                    ui.ctx().request_repaint();
                }
            }
        });

        // Right: tempo slider.
        ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
            tempo_slider(app, ui, d, accent, plan.controls_h);
        });
    });
}

/// Stores a measured height; a change asks for another frame so the layout settles.
fn remember(ui: &egui::Ui, slot: &mut f32, h: f32) {
    if (*slot - h).abs() > 0.5 {
        *slot = h;
        ui.ctx().request_repaint();
    }
}

/// The tabs that open collapsed sections: one per section with something to show, lit when it is
/// shown. Choosing one pins it (`ui.deck.section`), so it shows first.
fn section_tabs(app: &mut DjCraftApp, ui: &mut egui::Ui, d: usize, plan: &layout::DeckPlan) {
    let letter = deck_letter(d);
    let deck = &app.decks[d];
    let loaded = app.engine.shared().decks.get(d).is_some_and(|st| st.loaded.load(Ordering::Relaxed));
    let mut chosen = None;
    ui.horizontal_wrapped(|ui| {
        for s in Section::ALL {
            let (label, name, wanted) = match s {
                Section::Pads => (tr("Pads"), trf!("Pads: show the pads, deck {deck}", deck = letter), true),
                Section::Loops => {
                    (tr("Loops"), trf!("Loops: show the loop row, deck {deck}", deck = letter), true)
                }
                Section::Grid => (
                    tr("Grid"),
                    trf!("Grid: show the beat grid editor, deck {deck}", deck = letter),
                    deck.perf.show_grid,
                ),
                Section::Fx => (
                    tr("Effects"),
                    trf!("Effects: show the effect row, deck {deck}", deck = letter),
                    deck.show_fx,
                ),
                Section::Stems => (
                    tr("Stems"),
                    trf!("Stems: show the stem strip, deck {deck}", deck = letter),
                    app.config.stems.enabled && loaded,
                ),
            };
            if !wanted {
                continue;
            }
            let on = plan.shows(s);
            let r = widgets::toggle(ui, label, on, theme::tokens().accent)
                .on_hover_text(tr("Not every row fits this deck: choose the one to show"));
            a11y::toggle(&r, &name, on);
            if r.clicked() {
                chosen = Some(s);
            }
        }
    });
    if let Some(s) = chosen {
        app.run("ui.deck.section", json!({"deck": d + 1, "section": s.id()}));
    }
}

fn jog_wheel(app: &mut DjCraftApp, ui: &mut egui::Ui, d: usize, accent: Color32, size: f32) {
    let st = &app.engine.shared().decks[d];
    let sr = app.sample_rate() as f64;
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click_and_drag());
    let center = rect.center();
    let t = theme::tokens();
    let radius = (size / 2.0 - t.stroke_medium).max(0.0);
    let painter = ui.painter();
    painter.circle_filled(center, radius, t.jog_rim);
    painter.circle_stroke(
        center,
        radius,
        Stroke::new(t.stroke_medium, if response.hovered() { accent } else { t.border }),
    );
    painter.circle_filled(center, radius * 0.62, t.jog_platter);
    painter.circle_stroke(center, radius * 0.62, Stroke::new(t.stroke_thin, t.border));
    // Platter position marker: one revolution every 1.8 s (33⅓ rpm), like vinyl.
    let pos_secs = st.position.get() / sr;
    let angle = (pos_secs / 1.8 * std::f32::consts::TAU as f64) as f32 - std::f32::consts::FRAC_PI_2;
    let dir = Vec2::new(angle.cos(), angle.sin());
    painter.line_segment(
        [center + dir * (radius * 0.66), center + dir * (radius * 0.95)],
        Stroke::new(t.stroke_thick, accent),
    );
    // Beat phase indicator (inner ring fill by bar phase).
    let bar = st.bar_phase.get();
    if st.loaded.load(Ordering::Relaxed) && st.track_bpm.get() > 0.0 {
        // One dot per beat of the bar, the one under the playhead lit.
        let n = st.beats_per_bar.load(Ordering::Relaxed).clamp(1, 12) as usize;
        let n = if st.beats_per_bar.load(Ordering::Relaxed) == 0 { 4 } else { n };
        for i in 0..n {
            let a0 = -std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU * i as f32 / n as f32;
            let lit = ((bar * n as f32) as usize).min(n - 1) == i;
            let p = center + Vec2::new(a0.cos(), a0.sin()) * (radius * 0.5);
            painter.circle_filled(p, 1.75 * t.stroke_medium, if lit { accent } else { t.border });
        }
    }
    let label = if st.scratching.load(Ordering::Relaxed) {
        tr("SCRATCH")
    } else if st.playing.load(Ordering::Relaxed) {
        tr("PLAY")
    } else {
        ""
    };
    painter.text(center, egui::Align2::CENTER_CENTER, label, theme::font(t.font_small), t.dim);

    // Interaction: inner area scratches, outer rim nudges.
    let scratching = st.scratching.load(Ordering::Relaxed);
    let playing_now = st.playing.load(Ordering::Relaxed);
    let track_secs = (st.frames.get() / sr).max(0.0);
    let bend_held = app.decks[d].bend_dir != 0;
    let mut cmds: Vec<(&'static str, serde_json::Value)> = Vec::new();
    if response.drag_started() {
        if let Some(p) = response.interact_pointer_pos() {
            let v = p - center;
            let inner = v.length() < radius * 0.62;
            app.view.jog_angle[d] = Some(v.y.atan2(v.x));
            if inner {
                cmds.push(("deck.jog.touch", json!({"deck": d + 1, "on": true})));
            }
        }
    }
    if response.dragged() {
        if let (Some(p), Some(last)) = (response.interact_pointer_pos(), app.view.jog_angle[d]) {
            let v = p - center;
            let a = v.y.atan2(v.x);
            let mut delta = a - last;
            if delta > std::f32::consts::PI {
                delta -= std::f32::consts::TAU;
            } else if delta < -std::f32::consts::PI {
                delta += std::f32::consts::TAU;
            }
            app.view.jog_angle[d] = Some(a);
            let dt = ui.input(|i| i.stable_dt).max(1.0 / 240.0) as f64;
            // Fraction of a revolution → seconds of audio (1.8 s per rev).
            let secs = delta as f64 / std::f64::consts::TAU * 1.8;
            if scratching {
                let velocity = secs / dt; // playback rate multiplier
                cmds.push(("deck.scratch", json!({"deck": d + 1, "velocity": velocity.clamp(-20.0, 20.0)})));
            } else {
                // Nudge: temporary bend proportional to the turn speed.
                let mult = (1.0 + (secs / dt) * 0.25).clamp(0.5, 2.0);
                cmds.push(("deck.nudge", json!({"deck": d + 1, "rate": mult})));
            }
        }
    }
    if response.drag_stopped() {
        app.view.jog_angle[d] = None;
        if scratching {
            cmds.push(("deck.jog.touch", json!({"deck": d + 1, "on": false})));
        } else if !bend_held {
            cmds.push(("deck.nudge", json!({"deck": d + 1, "rate": 1.0})));
        }
    }
    // Accessibility: the jog wheel by keyboard. Left/Right held bend the tempo (as the rim does);
    // Shift+Left/Right move the playhead a little (as turning the platter does).
    let state = if scratching {
        tr("scratching")
    } else if playing_now {
        tr("playing")
    } else {
        tr("stopped")
    };
    a11y::slider(
        &response,
        &a11y::SliderValue {
            name: &trf!("Deck {deck} jog wheel", deck = deck_letter(d)),
            value: pos_secs,
            min: 0.0,
            max: track_secs,
            step: 0.05,
            text: trf!("{position}, {state}", position = fmt_time(pos_secs), state = state),
        },
    );
    a11y::describe(
        &response,
        tr("Left/Right held: bend the tempo · Shift+Left/Right: move the playhead a little"),
    );
    if let Some(dir) = a11y::arrow_hold(&response) {
        cmds.push(("deck.bend", json!({"deck": d + 1, "direction": dir})));
    }
    if response.has_focus() {
        let (back, fwd) = response.ctx.input(|i| {
            if i.modifiers.shift {
                (i.num_presses(egui::Key::ArrowLeft), i.num_presses(egui::Key::ArrowRight))
            } else {
                (0, 0)
            }
        });
        if back != fwd {
            let secs = (fwd as f64 - back as f64) * 0.05;
            cmds.push(("deck.seek.relative", json!({"deck": d + 1, "seconds": secs})));
        }
    }
    for (id, params) in cmds {
        app.run(id, params);
    }
}

fn transport(app: &mut DjCraftApp, ui: &mut egui::Ui, d: usize, accent: Color32, compact: bool) {
    let shared = app.engine.shared().clone();
    let st = &shared.decks[d];
    let playing = st.playing.load(Ordering::Relaxed);
    // Narrower transport buttons on compact decks, so the row fits beside the jog and tempo slider.
    let t = theme::tokens();
    let size = if compact {
        Vec2::new(t.transport_compact_w, t.transport_compact_h)
    } else {
        Vec2::new(t.transport_w, t.transport_h)
    };
    // Commands run after the row is drawn, so the widgets read one consistent state.
    let mut cmds: Vec<(&'static str, serde_json::Value)> = Vec::new();
    let letter = deck_letter(d);
    ui.horizontal_wrapped(|ui| {
        let cue = widgets::big_button(ui, tr("CUE"), false, theme::tokens().warn, size);
        a11y::button(&cue, &trf!("CUE, deck {deck}", deck = letter));
        // Keyboard: Space or Enter held on the focused button holds the cue, as the mouse does.
        let cue_key = a11y::key_hold(&cue);
        if cue.drag_started() || (cue.clicked() && !a11y::clicked_by_key(&cue)) || cue_key == Some(true) {
            cmds.push(("deck.cue", json!({"deck": d + 1, "pressed": true})));
        }
        if cue.drag_stopped() || cue_key == Some(false) {
            cmds.push(("deck.cue", json!({"deck": d + 1, "pressed": false})));
        }
        let play = widgets::big_button(ui, if playing { "⏸" } else { "▶" }, playing, accent, size);
        a11y::toggle(&play, &trf!("Play, deck {deck}", deck = letter), playing);
        app.view.a11y.transport_ids[d] = [Some(play.id), Some(cue.id)];
        if play.clicked() {
            cmds.push(("deck.play", json!({"deck": d + 1})));
        }
        let synced = st.synced.load(Ordering::Relaxed);
        let sync = widgets::big_button(
            ui,
            tr("SYNC"),
            synced,
            theme::tokens().good,
            Vec2::new(if compact { t.transport_compact_w } else { t.sync_w }, size.y),
        );
        a11y::toggle(&sync, &trf!("SYNC, deck {deck}", deck = letter), synced);
        a11y::describe(&sync, tr("Shift+F10: make this deck the master"));
        if sync.clicked() {
            cmds.push(("deck.sync", json!({"deck": d + 1})));
        }
        if sync.secondary_clicked() || a11y::secondary_key(&sync) {
            cmds.push(("deck.master", json!({"deck": d + 1})));
        }
        sync.on_hover_text(tr("Click: sync to master · Right-click: make master"));
        let deck = &app.decks[d];
        let toggles = [
            (
                tr("KEY"),
                deck.keylock,
                tr("Key lock (master tempo)"),
                trf!("KEY: key lock, deck {deck}", deck = letter),
            ),
            (tr("SLIP"), deck.slip, tr("Slip mode"), trf!("SLIP: slip mode, deck {deck}", deck = letter)),
            (
                tr("Q"),
                deck.quantize,
                tr("Quantise cues & loops to the beat grid"),
                trf!("Q: quantise, deck {deck}", deck = letter),
            ),
            (
                tr("FX"),
                deck.show_fx,
                tr("Show effects"),
                trf!("FX: show effects, deck {deck}", deck = letter),
            ),
            (
                tr("GRID"),
                deck.perf.show_grid,
                tr("Beat grid editor: tempo, anchors and re-analysis"),
                trf!("GRID: beat grid editor, deck {deck}", deck = letter),
            ),
        ];
        for (i, (label, on, tip, name)) in toggles.into_iter().enumerate() {
            let r = widgets::toggle(ui, label, on, theme::tokens().accent).on_hover_text(tip);
            a11y::toggle(&r, &name, on);
            if r.clicked() {
                cmds.push(match i {
                    0 => ("deck.keylock", json!({"deck": d + 1})),
                    1 => ("deck.slip", json!({"deck": d + 1})),
                    2 => ("deck.quantize", json!({"deck": d + 1})),
                    3 => ("deck.view", json!({"deck": d + 1, "fx": !on})),
                    _ => ("deck.view", json!({"deck": d + 1, "grid": !on})),
                });
                // Layout: a row just turned on shows first, even on a short deck.
                if i >= 3 && !on {
                    let section = if i == 3 { "fx" } else { "grid" };
                    cmds.push(("ui.deck.section", json!({"deck": d + 1, "section": section})));
                }
            }
        }
        let reversing = st.reverse.load(Ordering::Relaxed);
        let r =
            widgets::toggle(ui, "◀◀", reversing, theme::tokens().accent).on_hover_text(tr("Reverse (hold)"));
        a11y::toggle(&r, &trf!("Reverse, deck {deck} (hold)", deck = letter), reversing);
        let key = a11y::key_hold(&r);
        if r.drag_started() || r.is_pointer_button_down_on() || key == Some(true) {
            cmds.push(("deck.reverse", json!({"deck": d + 1, "on": true})));
        } else if r.drag_stopped()
            || key == Some(false)
            || (!r.is_pointer_button_down_on() && !a11y::key_held(&r) && reversing)
        {
            cmds.push(("deck.reverse", json!({"deck": d + 1, "on": false})));
        }
    });
    for (id, params) in cmds {
        app.run(id, params);
    }
}

fn loops(app: &mut DjCraftApp, ui: &mut egui::Ui, d: usize, accent: Color32) {
    let st = &app.engine.shared().decks[d];
    let active = st.loop_active.load(Ordering::Relaxed);
    let mut cmds: Vec<(&'static str, serde_json::Value)> = Vec::new();
    let deck = json!({"deck": d + 1});
    let letter = deck_letter(d);
    let t = theme::tokens();
    ui.horizontal_wrapped(|ui| {
        let r = widgets::toggle(ui, tr("IN"), false, theme::tokens().good);
        a11y::button(&r, &trf!("IN: loop in, deck {deck}", deck = letter));
        if r.clicked() {
            cmds.push(("deck.loop.in", deck.clone()));
        }
        let r = widgets::toggle(ui, tr("OUT"), false, theme::tokens().good);
        a11y::button(&r, &trf!("OUT: loop out, deck {deck}", deck = letter));
        if r.clicked() {
            cmds.push(("deck.loop.out", deck.clone()));
        }
        let r = widgets::toggle(ui, tr("RELOOP"), active, theme::tokens().good)
            .on_hover_text(tr("Exit / re-enter loop"));
        a11y::toggle(&r, &trf!("RELOOP: loop on, deck {deck}", deck = letter), active);
        if r.clicked() {
            cmds.push(("deck.loop.reloop", deck.clone()));
        }
        ui.add_space(t.space_md);
        let r = ui.small_button("½");
        a11y::button(&r, &trf!("Halve the loop, deck {deck}", deck = letter));
        if r.clicked() {
            cmds.push(("deck.loop.halve", deck.clone()));
        }
        let beats = AUTO_LOOP_SIZES[app.decks[d].loop_size_idx];
        let label = if beats < 1.0 { format!("1/{}", (1.0 / beats) as u32) } else { format!("{beats}") };
        let r = widgets::big_button(
            ui,
            &trf!("LOOP {beats}", beats = label),
            active,
            theme::tokens().good,
            Vec2::new(t.loop_w, t.control_height),
        );
        a11y::toggle(&r, &trf!("LOOP {beats}: auto loop, deck {deck}", beats = label, deck = letter), active);
        if r.clicked() {
            cmds.push(("deck.loop.auto", deck.clone()));
        }
        let r = ui.small_button("×2");
        a11y::button(&r, &trf!("Double the loop, deck {deck}", deck = letter));
        if r.clicked() {
            cmds.push(("deck.loop.double", deck.clone()));
        }
        ui.add_space(t.space_md);
        let r = ui.small_button("◀ 4").on_hover_text(tr("Beat jump back"));
        a11y::button(&r, &trf!("Beat jump back 4, deck {deck}", deck = letter));
        if r.clicked() {
            cmds.push(("deck.beat_jump", json!({"deck": d + 1, "beats": -4})));
        }
        let r = ui.small_button("4 ▶").on_hover_text(tr("Beat jump forward"));
        a11y::button(&r, &trf!("Beat jump forward 4, deck {deck}", deck = letter));
        if r.clicked() {
            cmds.push(("deck.beat_jump", json!({"deck": d + 1, "beats": 4})));
        }
        let _ = accent;
    });
    for (id, params) in cmds {
        app.run(id, params);
    }
}

fn tempo_slider(app: &mut DjCraftApp, ui: &mut egui::Ui, d: usize, accent: Color32, avail_h: f32) {
    let t = theme::tokens();
    ui.vertical(|ui| {
        ui.set_width(t.tempo_w);
        let range = app.config.tempo_range;
        let pct = app.decks[d].tempo_slider * range;
        ui.label(RichText::new(format!("{pct:+.2}%")).monospace().small().color(if pct.abs() < 0.005 {
            theme::tokens().dim
        } else {
            accent
        }));
        // The readout above and the range button and key knob below take the rest.
        let h = (avail_h - layout::tempo_column_fixed(t)).max(2.0 * t.fader_handle);
        let (rect, response) = ui.allocate_exact_size(Vec2::new(t.tempo_fader_w, h), Sense::click_and_drag());
        let painter = ui.painter();
        let track = Rect::from_center_size(rect.center(), Vec2::new(t.space_md, rect.height() - t.space_lg));
        painter.rect_filled(track, CornerRadius::same(theme::tokens().radius_sm), theme::tokens().well);
        painter.line_segment(
            [
                Pos2::new(rect.left() + 2.0 * t.space_sm, rect.center().y),
                Pos2::new(rect.right() - 2.0 * t.space_sm, rect.center().y),
            ],
            Stroke::new(t.stroke_thin, t.dim),
        );
        // Slider value: top = slower (−), like hardware pitch faders.
        let frac = (app.decks[d].tempo_slider as f32 + 1.0) / 2.0; // 0..1, 0 = -range
        let y = track.bottom() - frac * track.height();
        let handle = Rect::from_center_size(
            Pos2::new(rect.center().x, y),
            Vec2::new(t.tempo_fader_w - t.space_lg, t.fader_handle - t.space_xs),
        );
        painter.rect_filled(
            handle,
            CornerRadius::same(theme::tokens().radius_sm),
            if response.hovered() { accent } else { theme::tokens().panel_light },
        );
        painter.rect_stroke(
            handle,
            CornerRadius::same(theme::tokens().radius_sm),
            Stroke::new(t.stroke_thin, t.border),
            egui::StrokeKind::Inside,
        );
        if response.dragged() || response.clicked() {
            if let Some(p) = response.interact_pointer_pos() {
                let frac = ((track.bottom() - p.y) / track.height()).clamp(0.0, 1.0) as f64;
                let mut v = frac * 2.0 - 1.0;
                if v.abs() < 0.02 {
                    v = 0.0; // centre detent
                }
                app.run("deck.tempo.set", json!({"deck": d + 1, "slider": v}));
            }
        }
        if response.double_clicked() {
            app.run("deck.tempo.set", json!({"deck": d + 1, "slider": 0.0}));
        }
        // Accessibility: the tempo fader by keyboard, in steps of 0.1 % (Shift: 0.01 %, page: 1 %).
        let letter = deck_letter(d);
        let slider = app.decks[d].tempo_slider as f32;
        let r = range.max(0.01) as f32;
        a11y::slider(
            &response,
            &a11y::SliderValue {
                name: &trf!("Tempo, deck {deck}", deck = letter),
                value: pct,
                min: -range,
                max: range,
                step: 0.1,
                text: trf!("{value} %", value = format!("{pct:+.2}")),
            },
        );
        let steps = a11y::Steps { step: 0.1 / r, fine: 0.01 / r, page: 1.0 / r };
        if let Some(v) = a11y::slider_keys(&response, slider, -1.0, 1.0, 0.0, steps) {
            app.run("deck.tempo.set", json!({"deck": d + 1, "slider": f64::from(v)}));
        }
        // Range selector.
        let idx = app.tempo_range_index();
        let range_label = format!("±{}%", TEMPO_RANGES[idx]);
        // A full control height, so the button is not crowded under the fader (target spacing).
        let rr = ui
            .add(
                egui::Button::new(range_label.as_str())
                    .small()
                    .wrap_mode(egui::TextWrapMode::Extend)
                    .min_size(Vec2::new(0.0, t.control_height)),
            )
            .on_hover_text(tr("Tempo range"));
        a11y::button(&rr, &trf!("{range}: tempo range, deck {deck}", range = range_label, deck = letter));
        if rr.clicked() {
            let next = TEMPO_RANGES[(idx + 1) % TEMPO_RANGES.len()];
            super::dispatch::set_setting(app, "tempo_range", next);
        }
        // Pitch (key shift) in semitones when key lock is on.
        let mut semis = app.decks[d].pitch_semis;
        let kr = widgets::knob_colored(ui, &mut semis, -12.0, 12.0, 0.0, tr("Key"), t.knob_sm, accent, true);
        let shift = semis.round() as i64;
        let text = match shift {
            0 => tr("no key shift").to_string(),
            s if s > 0 => trn(s.unsigned_abs(), "{n} semitone up", "{n} semitones up"),
            s => trn(s.unsigned_abs(), "{n} semitone down", "{n} semitones down"),
        };
        a11y::slider(
            &kr,
            &a11y::SliderValue {
                name: &trf!("Key: key shift, deck {deck}", deck = letter),
                value: f64::from(semis),
                min: -12.0,
                max: 12.0,
                step: 1.0,
                text,
            },
        );
        if kr.changed() {
            let before = app.decks[d].pitch_semis;
            let mut target = semis.round();
            // A key step is a whole semitone (the knob's own step is a fiftieth of its range).
            if kr.has_focus() && target == before.round() && semis != before {
                target = (before.round() + (semis - before).signum()).clamp(-12.0, 12.0);
            }
            app.run("deck.pitch.set", json!({"deck": d + 1, "semitones": target}));
        }
    });
}
