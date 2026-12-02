//! Deck panel: header, waveforms, jog wheel, transport, hot cues, loops, tempo, FX.

use super::{deck_color, deck_name, fmt_time, theme, waveform, widgets};
use crate::app::{DjCraftApp, AUTO_LOOP_SIZES};
use crate::config::TEMPO_RANGES;
use crate::performance::CueColors;
use djcraft_engine::Command;
use egui::{Align, Color32, CornerRadius, Layout, Pos2, Rect, RichText, Sense, Stroke, Vec2};
use std::sync::atomic::Ordering;
use std::time::Instant;

pub fn panel(app: &mut DjCraftApp, ui: &mut egui::Ui, d: usize, height: f32) {
    let accent = deck_color(d);
    let focused = app.focused_deck == d;
    let frame = theme::panel_frame().stroke(Stroke::new(
        if focused { 2.0_f32 } else { 1.0_f32 },
        if focused { accent } else { theme::tokens().border },
    ));
    let compact = height < 420.0;
    let width = ui.available_width();
    let resp = frame.show(ui, |ui| {
        ui.set_min_height(height - 14.0);
        ui.set_max_height(height - 14.0);
        ui.set_max_width(width - 14.0);
        header(app, ui, d, accent);
        super::video::deck_preview(app, ui, d);
        waveforms(app, ui, d, accent, compact, height);
        ui.add_space(4.0);
        controls(app, ui, d, accent, compact);
    });
    // Drag & drop a browser row onto the deck.
    let r = ui.interact(resp.response.rect, ui.id().with(("deckdrop", d)), Sense::hover());
    if let Some(id) = r.dnd_release_payload::<i64>() {
        let row = app.browser.rows.iter().find(|t| t.id == *id).cloned();
        if let Some(row) = row {
            app.load_row_to_deck(d, &row);
        }
    }
    if r.hovered() && ui.input(|i| i.pointer.any_click()) && !ui.ctx().is_using_pointer() {
        app.focused_deck = d;
    }
    // Drop external files.
    let dropped: Vec<_> = ui.input(|i| i.raw.dropped_files.clone());
    if !dropped.is_empty() && r.hovered() {
        if let Some(p) = dropped.first().and_then(|f| f.path.clone()) {
            app.load_path_to_deck(d, &p);
        }
    }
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

    ui.horizontal(|ui| {
        ui.label(RichText::new(deck_name(d)).strong().color(accent).size(theme::tokens().font_label));
        super::dvs::deck_button(ui, &app.engine, d);
        if st.master.load(Ordering::Relaxed) {
            ui.label(RichText::new("MASTER").small().color(theme::tokens().warn).strong());
        }
        ui.add_space(6.0);
        let title = if deck.loading {
            "Loading…".to_string()
        } else if let Some(e) = &deck.error {
            format!("⚠ {e}")
        } else if loaded {
            deck.title.clone()
        } else {
            "No track loaded — drag a track here or press Enter".to_string()
        };
        ui.label(RichText::new(title).strong().size(theme::tokens().font_title).color(theme::tokens().text));
        if !deck.artist.is_empty() && loaded {
            ui.label(RichText::new(&deck.artist).color(theme::tokens().dim));
        }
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
                    ui.label(RichText::new("VAR").small().strong().color(theme::tokens().warn))
                        .on_hover_text("Variable tempo: the BPM shown is the tempo at the playhead");
                }
                ui.label(
                    RichText::new(format!("-{}", fmt_time(remaining))).monospace().color(theme::tokens().dim),
                );
                ui.label(
                    RichText::new(fmt_time(pos)).monospace().strong().size(theme::tokens().font_readout),
                );
            }
        });
    });
}

fn waveforms(app: &mut DjCraftApp, ui: &mut egui::Ui, d: usize, accent: Color32, compact: bool, height: f32) {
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
    let h = if compact { 64.0 } else { (height * 0.24).clamp(96.0, 170.0) };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), h), Sense::click_and_drag());
    waveform::scrolling(ui, rect, wave.as_deref(), pos, dur, zoom, accent, &markers);
    // Drag on the waveform = nudge/scratch; wheel = zoom (ctrl) or nudge.
    if resp.drag_started() {
        app.send(Command::SetScratching(d, true));
    }
    if resp.dragged() {
        let dx = resp.drag_delta().x as f64;
        let secs_per_px = zoom / rect.width() as f64;
        // Moving the waveform right = moving backwards in time.
        let frames_per_frame = -dx * secs_per_px * sr / (sr / 60.0);
        app.send(Command::ScratchVelocity(d, frames_per_frame.clamp(-16.0, 16.0)));
    }
    if resp.drag_stopped() {
        app.send(Command::SetScratching(d, false));
    }
    if resp.hovered() {
        let scroll = ui.input(|i| i.raw_scroll_delta.y);
        if scroll != 0.0 {
            if ui.input(|i| i.modifiers.ctrl) {
                let z = (app.decks[d].zoom_secs * if scroll > 0.0 { 0.8 } else { 1.25 }).clamp(1.0, 60.0);
                app.decks[d].zoom_secs = z;
            } else {
                app.send(Command::SeekRelative(d, -(scroll as f64) * sr * 0.01));
            }
        }
    }

    // Overview.
    let (orect, _) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), if compact { 18.0 } else { 26.0 }),
        Sense::hover(),
    );
    let frac = if dur > 0.0 { pos / dur } else { 0.0 };
    if let Some(f) = waveform::overview(ui, d, orect, wave.as_deref(), frac, accent, &markers, dur) {
        app.send(Command::SeekFraction(d, f));
    }
}

fn controls(app: &mut DjCraftApp, ui: &mut egui::Ui, d: usize, accent: Color32, compact: bool) {
    let avail_h = ui.available_height();
    ui.horizontal_top(|ui| {
        // Jog wheel.
        // Leave room for the control column (~440 px with FX shown) and the tempo slider.
        // (+70 for the pad mode selector)
        let needed = if app.decks[d].show_fx { 440.0 } else { 400.0 } + 70.0 + 70.0;
        let max_by_width = (ui.available_width() - needed).max(96.0);
        let jog_size = if compact {
            110.0_f32.min(max_by_width)
        } else {
            (avail_h - 10.0).clamp(96.0, 220.0).min(max_by_width)
        };
        jog_wheel(app, ui, d, accent, jog_size);
        ui.add_space(6.0);

        // Middle: transport + pads + loops.
        ui.vertical(|ui| {
            transport(app, ui, d, accent, compact);
            ui.add_space(4.0);
            super::pads::row(app, ui, d, compact, accent);
            ui.add_space(4.0);
            loops(app, ui, d, accent);
            let show_grid = app.decks[d].perf.show_grid;
            if show_grid {
                ui.add_space(4.0);
                super::grid_editor::rows(app, ui, d, compact);
            }
            // Compact (4-deck) panels have no room for both secondary rows, and none for the
            // FX row when the panel is short: the FX toggle then only takes effect in 2-deck view.
            if app.decks[d].show_fx && !(compact && (show_grid || avail_h < 170.0)) {
                ui.add_space(4.0);
                super::fx::chain(app, ui, djcraft_engine::FxTarget::Deck(d), accent);
            }
            // Stems: only when there is room left under the other rows.
            if ui.available_height() >= super::stems::STRIP_HEIGHT_COMPACT {
                ui.add_space(4.0);
                super::stems::strip(app, ui, d, accent);
            }
        });

        // Right: tempo slider.
        ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
            tempo_slider(app, ui, d, accent, avail_h);
        });
    });
}

fn jog_wheel(app: &mut DjCraftApp, ui: &mut egui::Ui, d: usize, accent: Color32, size: f32) {
    let st = &app.session.engine.shared().decks[d];
    let sr = app.sample_rate() as f64;
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click_and_drag());
    let center = rect.center();
    let radius = size / 2.0 - 2.0;
    let painter = ui.painter();
    painter.circle_filled(center, radius, theme::tokens().jog_rim);
    painter.circle_stroke(
        center,
        radius,
        Stroke::new(2.0_f32, if response.hovered() { accent } else { theme::tokens().border }),
    );
    painter.circle_filled(center, radius * 0.62, theme::tokens().jog_platter);
    painter.circle_stroke(center, radius * 0.62, Stroke::new(1.0_f32, theme::tokens().border));
    // Platter position marker: one revolution every 1.8 s (33⅓ rpm), like vinyl.
    let pos_secs = st.position.get() / sr;
    let angle = (pos_secs / 1.8 * std::f32::consts::TAU as f64) as f32 - std::f32::consts::FRAC_PI_2;
    let dir = Vec2::new(angle.cos(), angle.sin());
    painter.line_segment(
        [center + dir * (radius * 0.66), center + dir * (radius * 0.95)],
        Stroke::new(3.0_f32, accent),
    );
    // Beat phase indicator (inner ring fill by bar phase).
    let bar = st.bar_phase.get();
    if st.loaded.load(Ordering::Relaxed) && st.track_bpm.get() > 0.0 {
        let n = 4;
        for i in 0..n {
            let a0 = -std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU * i as f32 / n as f32;
            let lit = (bar * n as f32) as usize == i;
            let p = center + Vec2::new(a0.cos(), a0.sin()) * (radius * 0.5);
            painter.circle_filled(p, 3.5, if lit { accent } else { theme::tokens().border });
        }
    }
    let label = if st.scratching.load(Ordering::Relaxed) {
        "SCRATCH"
    } else if st.playing.load(Ordering::Relaxed) {
        "PLAY"
    } else {
        ""
    };
    painter.text(
        center,
        egui::Align2::CENTER_CENTER,
        label,
        egui::FontId::proportional(theme::tokens().font_small),
        theme::tokens().dim,
    );

    // Interaction: inner area scratches, outer rim nudges.
    let deck = &mut app.session.decks[d];
    if response.drag_started() {
        if let Some(p) = response.interact_pointer_pos() {
            let v = p - center;
            let inner = v.length() < radius * 0.62;
            deck.jog_last_angle = Some(v.y.atan2(v.x));
            deck.jog_last_time = None;
            if inner {
                app.session.engine.send(Command::SetScratching(d, true));
            }
        }
    }
    if response.dragged() {
        if let (Some(p), Some(last)) = (response.interact_pointer_pos(), deck.jog_last_angle) {
            let v = p - center;
            let a = v.y.atan2(v.x);
            let mut delta = a - last;
            if delta > std::f32::consts::PI {
                delta -= std::f32::consts::TAU;
            } else if delta < -std::f32::consts::PI {
                delta += std::f32::consts::TAU;
            }
            deck.jog_last_angle = Some(a);
            let dt = ui.input(|i| i.stable_dt).max(1.0 / 240.0) as f64;
            // Fraction of a revolution → seconds of audio (1.8 s per rev).
            let secs = delta as f64 / std::f64::consts::TAU * 1.8;
            if st.scratching.load(Ordering::Relaxed) {
                let velocity = secs / dt; // playback rate multiplier
                app.session.engine.send(Command::ScratchVelocity(d, velocity.clamp(-20.0, 20.0)));
            } else {
                // Nudge: temporary bend proportional to the turn speed.
                let mult = (1.0 + (secs / dt) * 0.25).clamp(0.5, 2.0);
                app.session.engine.send(Command::SetBend(d, mult));
                deck.jog_last_time = Some(Instant::now());
            }
        }
    }
    if response.drag_stopped() {
        deck.jog_last_angle = None;
        if st.scratching.load(Ordering::Relaxed) {
            app.session.engine.send(Command::SetScratching(d, false));
        } else if deck.bend_dir == 0 {
            app.session.engine.send(Command::SetBend(d, 1.0));
        }
    }
}

fn transport(app: &mut DjCraftApp, ui: &mut egui::Ui, d: usize, accent: Color32, compact: bool) {
    let shared = app.engine.shared().clone();
    let st = &shared.decks[d];
    let playing = st.playing.load(Ordering::Relaxed);
    // Narrower transport buttons in the 4-deck view, so the row fits beside the jog and tempo slider.
    let size = if compact { Vec2::new(50.0, 30.0) } else { Vec2::new(64.0, 34.0) };
    ui.horizontal(|ui| {
        let cue = widgets::big_button(ui, "CUE", false, theme::tokens().warn, size);
        if cue.is_pointer_button_down_on() && cue.drag_started() || cue.clicked() && !cue.dragged() {
            // handled below
        }
        if cue.drag_started() || (cue.clicked()) {
            app.engine.send(Command::Cue(d));
        }
        if cue.drag_stopped() {
            app.engine.send(Command::CuePreview(d, false));
        }
        if widgets::big_button(ui, if playing { "⏸" } else { "▶" }, playing, accent, size).clicked() {
            app.engine.send(Command::TogglePlay(d));
            app.focused_deck = d;
        }
        let synced = st.synced.load(Ordering::Relaxed);
        let sync = widgets::big_button(
            ui,
            "SYNC",
            synced,
            theme::tokens().good,
            Vec2::new(if compact { 50.0 } else { 56.0 }, size.y),
        );
        if sync.clicked() {
            app.engine.send(Command::Sync(d));
        }
        if sync.secondary_clicked() {
            app.engine.send(Command::SetMaster(d));
        }
        sync.on_hover_text("Click: sync to master · Right-click: make master");
        let deck = &app.decks[d];
        if widgets::toggle(ui, "KEY", deck.keylock, theme::tokens().accent)
            .on_hover_text("Key lock (master tempo)")
            .clicked()
        {
            app.toggle_keylock(d);
        }
        if widgets::toggle(ui, "SLIP", app.decks[d].slip, theme::tokens().accent)
            .on_hover_text("Slip mode")
            .clicked()
        {
            app.toggle_slip(d);
        }
        if widgets::toggle(ui, "Q", app.decks[d].quantize, theme::tokens().accent)
            .on_hover_text("Quantise cues & loops to the beat grid")
            .clicked()
        {
            app.toggle_quantize(d);
        }
        if widgets::toggle(ui, "FX", app.decks[d].show_fx, theme::tokens().accent)
            .on_hover_text("Show effects")
            .clicked()
        {
            app.decks[d].show_fx = !app.decks[d].show_fx;
        }
        if widgets::toggle(ui, "GRID", app.decks[d].perf.show_grid, theme::tokens().accent)
            .on_hover_text("Beat grid editor: tempo, anchors and re-analysis")
            .clicked()
        {
            app.run("deck.grid.editor", serde_json::json!({"deck": d + 1}));
        }
        let r = widgets::toggle(ui, "◀◀", false, theme::tokens().accent).on_hover_text("Reverse (hold)");
        if r.drag_started() || r.is_pointer_button_down_on() {
            app.engine.send(Command::SetReverse(d, true));
        } else if r.drag_stopped() || (!r.is_pointer_button_down_on() && st.reverse.load(Ordering::Relaxed)) {
            app.engine.send(Command::SetReverse(d, false));
        }
    });
}

fn loops(app: &mut DjCraftApp, ui: &mut egui::Ui, d: usize, accent: Color32) {
    let st = &app.engine.shared().decks[d];
    let active = st.loop_active.load(Ordering::Relaxed);
    ui.horizontal(|ui| {
        if widgets::toggle(ui, "IN", false, theme::tokens().good).clicked() {
            app.engine.send(Command::LoopIn(d));
        }
        if widgets::toggle(ui, "OUT", false, theme::tokens().good).clicked() {
            app.engine.send(Command::LoopOut(d));
        }
        if widgets::toggle(ui, "RELOOP", active, theme::tokens().good)
            .on_hover_text("Exit / re-enter loop")
            .clicked()
        {
            app.engine.send(Command::Reloop(d));
        }
        ui.add_space(6.0);
        if ui.small_button("½").clicked() {
            if app.decks[d].loop_size_idx > 0 {
                app.decks[d].loop_size_idx -= 1;
            }
            if active {
                app.engine.send(Command::LoopHalve(d));
            }
        }
        let beats = AUTO_LOOP_SIZES[app.decks[d].loop_size_idx];
        let label = if beats < 1.0 { format!("1/{}", (1.0 / beats) as u32) } else { format!("{beats}") };
        let r = widgets::big_button(
            ui,
            &format!("LOOP {label}"),
            active,
            theme::tokens().good,
            Vec2::new(78.0, 22.0),
        );
        if r.clicked() {
            app.auto_loop_selected(d);
        }
        if ui.small_button("×2").clicked() {
            if app.decks[d].loop_size_idx + 1 < AUTO_LOOP_SIZES.len() {
                app.decks[d].loop_size_idx += 1;
            }
            if active {
                app.engine.send(Command::LoopDouble(d));
            }
        }
        ui.add_space(6.0);
        if ui.small_button("◀ 4").on_hover_text("Beat jump back").clicked() {
            app.engine.send(Command::BeatJump(d, -4));
        }
        if ui.small_button("4 ▶").on_hover_text("Beat jump forward").clicked() {
            app.engine.send(Command::BeatJump(d, 4));
        }
        let _ = accent;
    });
}

fn tempo_slider(app: &mut DjCraftApp, ui: &mut egui::Ui, d: usize, accent: Color32, avail_h: f32) {
    let st = &app.engine.shared().decks[d];
    ui.vertical(|ui| {
        ui.set_width(54.0);
        let range = app.config.tempo_range;
        let pct = app.decks[d].tempo_slider * range;
        ui.label(RichText::new(format!("{pct:+.2}%")).monospace().small().color(if pct.abs() < 0.005 {
            theme::tokens().dim
        } else {
            accent
        }));
        let h = (avail_h - 64.0).max(60.0);
        let (rect, response) = ui.allocate_exact_size(Vec2::new(40.0, h), Sense::click_and_drag());
        let painter = ui.painter();
        let track = Rect::from_center_size(rect.center(), Vec2::new(6.0, rect.height() - 10.0));
        painter.rect_filled(track, CornerRadius::same(theme::tokens().radius_sm), theme::tokens().well);
        painter.line_segment(
            [Pos2::new(rect.left() + 8.0, rect.center().y), Pos2::new(rect.right() - 8.0, rect.center().y)],
            Stroke::new(1.0_f32, theme::tokens().dim),
        );
        // Slider value: top = slower (−), like hardware pitch faders.
        let t = (app.decks[d].tempo_slider as f32 + 1.0) / 2.0; // 0..1, 0 = -range
        let y = track.bottom() - t * track.height();
        let handle = Rect::from_center_size(Pos2::new(rect.center().x, y), Vec2::new(30.0, 12.0));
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
                let t = ((track.bottom() - p.y) / track.height()).clamp(0.0, 1.0) as f64;
                let mut v = t * 2.0 - 1.0;
                if v.abs() < 0.02 {
                    v = 0.0; // centre detent
                }
                app.set_tempo_slider(d, v);
            }
        }
        if response.double_clicked() {
            app.set_tempo_slider(d, 0.0);
        }
        // Range selector.
        let idx = app.tempo_range_index();
        if ui.small_button(format!("±{}%", TEMPO_RANGES[idx])).on_hover_text("Tempo range").clicked() {
            let next = TEMPO_RANGES[(idx + 1) % TEMPO_RANGES.len()];
            app.config.tempo_range = next;
            app.config.save(&app.paths);
            for i in 0..djcraft_engine::NUM_DECKS {
                let v = app.decks[i].tempo_slider;
                app.set_tempo_slider(i, v);
            }
        }
        // Pitch (key shift) in semitones when key lock is on.
        let mut semis = app.decks[d].pitch_semis;
        if widgets::knob_colored(ui, &mut semis, -12.0, 12.0, 0.0, "Key", 26.0, accent, true).changed() {
            app.set_pitch_semis(d, semis.round());
        }
        let _ = st;
    });
}
