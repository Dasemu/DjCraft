//! UI composition.

// Accessibility (rule 21): names, keys, focus, live region.
pub mod a11y;
pub mod broadcast;
pub mod browser;
pub mod deck;
pub mod dispatch;
pub mod dvs;
pub mod fx;
pub mod grid_editor;
pub mod hid;
pub mod import;
pub mod language; // Translations: the language picker in Settings
pub mod layout; // Layout: size tokens, adaptive panels
pub mod library_folders; // Library folders: Folders tab, confirmations, empty library
pub mod mixer;
pub mod pads;
pub mod plugins;
pub mod queue;
pub mod sampler;
pub mod settings;
pub mod smart_playlists;
pub mod stem_fx;
pub mod stems;
pub mod theme;
pub mod theme_contrast;
pub mod theme_format;
pub mod theme_picker;
pub mod timecode_file;
pub mod video;
pub mod view_state;
pub mod waveform;
pub mod widgets;

use crate::app::{deck_letter, DjCraftApp};
use djcraft_i18n::{msg, tr, trf, trn};
use egui::{Align, Color32, Layout, RichText};
use std::sync::atomic::Ordering;

pub fn draw(app: &mut DjCraftApp, ctx: &egui::Context) {
    a11y::begin_frame(app, ctx);
    // The UI scale is a setting (`settings.set ui_scale`); the zoom follows it (a broken value
    // in the settings file is brought into the supported range).
    let scale = layout::clamp_scale(app.config.ui_scale);
    if (ctx.zoom_factor() - scale).abs() > 1e-3 {
        ctx.set_zoom_factor(scale);
    }
    let top = ctx.clone();
    a11y::group(
        &top,
        a11y::Region::TopBar.id(),
        egui::accesskit::Role::Toolbar,
        &a11y::Region::TopBar.name(),
        || top_bar(app, ctx),
    );
    // Accessibility: Tab follows the visual order (decks and mixer, then the library), so the
    // decks area is drawn before the bottom panels, in the rect they left last frame.
    let central = app.view.a11y.central_rect;
    if let Some(rect) = central {
        central_area(app, ctx, rect);
    }
    status_bar(app, ctx);
    browser::panel(app, ctx);
    let avail = egui::emath::GuiRounding::round_ui(ctx.available_rect());
    match central {
        None => central_area(app, ctx, avail),
        Some(rect) if rect != avail => ctx.request_repaint(),
        Some(_) => {}
    }
    app.view.a11y.central_rect = Some(avail);
    settings::windows(app, ctx);
    video::windows(app, ctx);
    a11y::end_frame(app, ctx);
}

/// The decks and the mixer, as a central panel at `rect`.
fn central_area(app: &mut DjCraftApp, ctx: &egui::Context, rect: egui::Rect) {
    let mut ui = egui::Ui::new(
        ctx.clone(),
        egui::Id::new((ctx.viewport_id(), "central_panel")),
        egui::UiBuilder::new().layer_id(egui::LayerId::background()).max_rect(rect),
    );
    ui.set_clip_rect(ctx.screen_rect());
    egui::CentralPanel::default()
        .frame(
            egui::Frame::new().fill(theme::tokens().bg).inner_margin(f32::from(theme::tokens().margin_panel)),
        )
        .show_inside(&mut ui, |ui| {
            // Layout: below the decks' minimum size the area scrolls instead of clipping.
            let n = app.visible_decks();
            let (min_w, min_h) = layout::min_decks_area(n, theme::tokens(), app.view.layout.deck_need(n));
            let size = ui.available_size();
            let scroll = size.x + 0.5 < min_w || size.y + 0.5 < min_h;
            app.view.layout.decks_scrolled = scroll;
            if scroll {
                egui::ScrollArea::both().id_salt("decks_scroll").auto_shrink([false, false]).show(ui, |ui| {
                    decks_area(app, ui, egui::vec2(size.x.max(min_w), size.y.max(min_h)));
                });
            } else {
                decks_area(app, ui, size);
            }
        });
}

fn top_bar(app: &mut DjCraftApp, ctx: &egui::Context) {
    let t = theme::tokens();
    // Layout: the bar fits its width by narrowing the master meter, then shortening the engine
    // readout, then putting the right-hand group on a second line.
    let avail = ctx.screen_rect().width() - 2.0 * f32::from(t.margin_bar_x);
    let gap = t.space_lg;
    let (long, short) = engine_info(app);
    // The readout is `.small().monospace()`: the monospace style is the one that applies.
    let font = egui::TextStyle::Monospace.resolve(&ctx.style());
    let text_w = |s: &str| ctx.fonts(|f| f.layout_no_wrap(s.to_string(), font.clone(), t.dim).size().x);
    let (long_w, short_w) = (text_w(&long), text_w(&short));
    let (left_rest, right_rest) = (app.view.layout.top_left_w, app.view.layout.top_right_w);
    let need = |meter: f32, info: f32| left_rest + meter + right_rest + info + gap;
    let meter_min = t.master_meter_w.min(1.5 * t.interact_w);
    let meter_w = (t.master_meter_w - (need(t.master_meter_w, long_w) - avail).max(0.0)).max(meter_min);
    let use_short = need(meter_w, long_w) > avail;
    let wrap = use_short && need(meter_w, short_w) > avail;
    let (meter_w, use_short) = if wrap { (t.master_meter_w, false) } else { (meter_w, use_short) };
    let info = if use_short { short } else { long };
    let panel = egui::TopBottomPanel::top("top")
        .frame(
            egui::Frame::new()
                .fill(t.panel)
                .inner_margin(egui::Margin::symmetric(t.margin_bar_x as i8, t.margin_bar_y as i8)),
        )
        .show(ctx, |ui| {
            let right = |app: &mut DjCraftApp, ui: &mut egui::Ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let info_w = top_right(app, ui, &info);
                    app.view.layout.top_right_w = ui.min_rect().width() - info_w;
                });
            };
            if wrap {
                ui.horizontal(|ui| {
                    top_left(app, ui, meter_w);
                    app.view.layout.top_left_w = ui.min_rect().width() - meter_w;
                });
                ui.horizontal(|ui| right(app, ui));
            } else {
                ui.horizontal(|ui| {
                    top_left(app, ui, meter_w);
                    app.view.layout.top_left_w = ui.min_rect().width() - meter_w;
                    right(app, ui);
                });
            }
        });
    app.view.a11y.region_rect(a11y::Region::TopBar, panel.response.rect);
}

/// The top bar's left group: logo, deck count, master section, record, live, video.
fn top_left(app: &mut DjCraftApp, ui: &mut egui::Ui, meter_w: f32) {
    ui.label(
        RichText::new("DjCraft").size(theme::tokens().font_display).strong().color(theme::tokens().accent),
    );
    ui.add_space(theme::tokens().space_xl);

    // Deck count toggle.
    let two = app.visible_decks() == 2;
    let r = ui.selectable_label(two, tr("2 decks"));
    app.view.a11y.region_entry(a11y::Region::TopBar, r.id);
    if r.clicked() {
        dispatch::set_setting(app, "decks", 2);
    }
    if ui.selectable_label(!two, tr("4 decks")).clicked() {
        dispatch::set_setting(app, "decks", 4);
    }
    ui.add_space(theme::tokens().space_xl);

    // Master section.
    let st = app.engine.shared().clone();
    let (pl, pr) = (st.master_peak_l.get(), st.master_peak_r.get());
    ui.label(RichText::new(tr("MASTER")).small().color(theme::tokens().dim));
    widgets::vu_horizontal(ui, pl, pr, meter_w, tr("Master level"));
    if st.master_clip.load(Ordering::Relaxed) {
        let r = ui
            .add(
                egui::Button::new(RichText::new(tr("CLIP")).color(theme::tokens().on_danger).small())
                    .fill(theme::tokens().bad),
            )
            .on_hover_text(tr("Click to reset"));
        a11y::button(&r, tr("CLIP: the master clipped; press to reset"));
        if r.clicked() {
            app.run("mixer.clip.reset", serde_json::json!({}));
        }
    }
    let gr = st.limiter_gr_db.get();
    if gr > 0.1 {
        ui.label(
            RichText::new(trf!("LIM −{db} dB", db = format!("{gr:.1}"))).small().color(theme::tokens().warn),
        );
    }
    ui.add_space(theme::tokens().space_md);
    let mut mv = app.mixer.master;
    let r = widgets::knob(ui, &mut mv, 0.0, 1.0, 0.8, tr("Vol"), theme::tokens().knob_md);
    a11y::slider(&r, &a11y::percent(tr("Vol: master volume"), mv));
    if r.changed() {
        app.run("mixer.master_volume.set", serde_json::json!({"value": mv}));
    }
    let mut hv = app.mixer.headphone_vol;
    let r = widgets::knob(ui, &mut hv, 0.0, 1.0, 0.8, tr("Phones"), theme::tokens().knob_md);
    a11y::slider(&r, &a11y::percent(tr("Phones: headphone volume"), hv));
    if r.changed() {
        app.run("mixer.headphone_volume.set", serde_json::json!({"value": hv}));
    }
    let mut hm = app.mixer.headphone_mix;
    let r = widgets::knob(ui, &mut hm, 0.0, 1.0, 0.0, tr("Cue/Mix"), theme::tokens().knob_md);
    a11y::slider(&r, &a11y::percent(tr("Cue/Mix: headphones from cue to master"), hm));
    if r.changed() {
        app.run("mixer.headphone_mix.set", serde_json::json!({"value": hm}));
    }

    ui.add_space(theme::tokens().space_lg);
    // Record.
    let recording = app.engine.is_recording();
    let rec_label = if recording {
        let secs = app.engine.recording_frames() as f64 / app.sample_rate() as f64;
        trf!("● REC {time}", time = fmt_time(secs))
    } else {
        tr("● REC").to_string()
    };
    let fill = if recording { theme::tokens().record_active } else { theme::tokens().panel_light };
    let rec_text = if recording { theme::readable_on(fill) } else { theme::tokens().text_strong };
    let r = ui
        .add(egui::Button::new(RichText::new(rec_label).color(rec_text)).fill(fill))
        .on_hover_text(tr("Record master to WAV (F5)"));
    a11y::toggle(&r, tr("REC: record the master to a WAV file"), recording);
    if r.clicked() {
        app.run("record.toggle", serde_json::json!({}));
    }
    broadcast::live_button(app, ui);
    video::top_bar_button(app, ui);
}

/// The engine readout in its long and short forms.
fn engine_info(app: &DjCraftApp) -> (String, String) {
    let st = app.engine.shared();
    let load = st.cpu_load.get();
    let xruns = st.xruns.load(Ordering::Relaxed);
    let pct = format!("{:>3.0}", load * 100.0);
    let long = match &app.stream {
        Some(s) if s.is_null => tr("NO AUDIO DEVICE").to_string(),
        Some(s) if xruns > 0 => trf!(
            "{rate} Hz · {frames} smp · DSP {load}% · {xruns} xruns",
            rate = s.sample_rate,
            frames = st.buffer_frames.load(Ordering::Relaxed),
            load = pct.clone(),
            xruns = xruns
        ),
        Some(s) => trf!(
            "{rate} Hz · {frames} smp · DSP {load}%",
            rate = s.sample_rate,
            frames = st.buffer_frames.load(Ordering::Relaxed),
            load = pct.clone()
        ),
        None => tr("NO AUDIO").to_string(),
    };
    let short = match &app.stream {
        Some(s) if s.is_null => tr("NO AUDIO").to_string(),
        Some(_) => trf!("DSP {load}%", load = pct),
        None => tr("NO AUDIO").to_string(),
    };
    (long, short)
}

/// The top bar's right group (drawn right to left): settings, MIDI, shortcuts, the engine
/// readout `info`. Returns the readout's width.
fn top_right(app: &mut DjCraftApp, ui: &mut egui::Ui, info: &str) -> f32 {
    let r = ui.button(tr("⚙ Settings"));
    a11y::button(&r, tr("Settings"));
    if r.clicked() {
        app.run("ui.settings.toggle", serde_json::json!({}));
    }
    let midi_on = app.midi.conn.is_some() || app.hid.status.connected; // MIDI or HID
    let active =
        app.midi.activity.elapsed().as_millis() < 150 || app.hid.activity.elapsed().as_millis() < 150;
    let midi_color = if active {
        theme::tokens().good
    } else if midi_on {
        theme::tokens().text
    } else {
        theme::tokens().dim
    };
    let r =
        ui.add(egui::Button::new(RichText::new(tr("MIDI")).color(midi_color))).on_hover_text(if midi_on {
            tr("MIDI/HID controller connected (click for mapping)")
        } else {
            tr("No MIDI or HID controller (click to set up)")
        });
    // Connected also shows as a dot, not only as the label's colour.
    if midi_on {
        let inset = theme::tokens().space_sm;
        let c = egui::pos2(r.rect.right() - inset, r.rect.top() + inset);
        ui.painter().circle_filled(c, 0.625 * inset, midi_color);
    }
    a11y::button(
        &r,
        if midi_on {
            tr("MIDI: controller connected; opens the mapping")
        } else {
            tr("MIDI: no controller; opens the set-up")
        },
    );
    if r.clicked() {
        app.run("ui.midi.toggle", serde_json::json!({}));
    }
    let r = ui.button("?").on_hover_text(tr("Keyboard shortcuts (F1)"));
    a11y::button(&r, tr("Keyboard shortcuts"));
    if r.clicked() {
        app.run("ui.shortcuts.toggle", serde_json::json!({}));
    }
    // Engine stats.
    let st = app.engine.shared();
    let load = st.cpu_load.get();
    let color = if load > 0.8 {
        theme::tokens().bad
    } else if load > 0.5 {
        theme::tokens().warn
    } else {
        theme::tokens().dim
    };
    let no_audio = app.stream.as_ref().map(|s| s.is_null).unwrap_or(true);
    let r = ui.label(RichText::new(info).small().monospace().color(if no_audio {
        theme::tokens().bad
    } else {
        color
    }));
    r.rect.width()
}

fn status_bar(app: &mut DjCraftApp, ctx: &egui::Context) {
    egui::TopBottomPanel::bottom("status")
        .frame(egui::Frame::new().fill(theme::tokens().panel).inner_margin(egui::Margin::symmetric(
            theme::tokens().margin_bar_x as i8,
            theme::tokens().margin_status_y as i8,
        )))
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                let show = app.status_time.elapsed().as_secs() < 8;
                let text = if show { status_text(&app.status) } else { String::new() };
                ui.label(RichText::new(text).small().color(theme::tokens().dim));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    // Layout: say so when the window is too small and the decks area scrolls.
                    if app.view.layout.decks_scrolled {
                        let (w, h) = layout::min_window(app.visible_decks());
                        ui.label(
                            RichText::new(trf!(
                                "The window is smaller than {width} × {height} points: the decks scroll",
                                width = w,
                                height = h
                            ))
                            .small()
                            .color(theme::tokens().warn),
                        );
                    }
                    if !app.browser.scan_status.is_empty() {
                        ui.spinner();
                        ui.label(
                            RichText::new(msg(&app.browser.scan_status)).small().color(theme::tokens().dim),
                        );
                    }
                    ui.label(
                        RichText::new(trn(app.browser.track_count, "{n} track", "{n} tracks"))
                            .small()
                            .color(theme::tokens().dim),
                    );
                });
            });
        });
}

/// The decks and the mixer in an area `size` big: columns by `layout::columns`, two rows of
/// decks in the 4-deck view (the same deck layout rules either way).
fn decks_area(app: &mut DjCraftApp, ui: &mut egui::Ui, size: egui::Vec2) {
    let n = app.visible_decks();
    let t = theme::tokens();
    let cols = layout::columns(size.x, n, t);
    let deck_h = if n == 4 { (size.y - t.space_md) / 2.0 } else { size.y };
    let column = |app: &mut DjCraftApp, ui: &mut egui::Ui, decks: &[usize]| {
        ui.allocate_ui_with_layout(egui::vec2(cols.deck_w, size.y), Layout::top_down(Align::Min), |ui| {
            for (i, d) in decks.iter().enumerate() {
                if i > 0 {
                    ui.add_space(t.space_md);
                }
                deck::panel(app, ui, *d, deck_h);
            }
        });
    };
    ui.horizontal_top(|ui| {
        column(app, ui, if n == 4 { &[0, 2] } else { &[0] });
        ui.allocate_ui_with_layout(egui::vec2(cols.mixer_w, size.y), Layout::top_down(Align::Min), |ui| {
            mixer::panel(app, ui, size.y);
        });
        column(app, ui, if n == 4 { &[1, 3] } else { &[1] });
    });
}

/// The status line in the interface language: each message of a joined line (theme reloads put
/// several in one) is translated on its own, since a translation matches one whole message.
pub fn status_text(status: &str) -> String {
    let sep = crate::themes::MESSAGE_SEPARATOR;
    status.split(sep).map(msg).collect::<Vec<_>>().join(sep)
}

pub fn fmt_time(secs: f64) -> String {
    let secs = secs.max(0.0);
    let m = (secs / 60.0).floor() as u64;
    let s = (secs % 60.0).floor() as u64;
    let ms = ((secs - secs.floor()) * 10.0).floor() as u64;
    format!("{m:02}:{s:02}.{ms}")
}

pub fn fmt_time_short(secs: f64) -> String {
    let secs = secs.max(0.0);
    let m = (secs / 60.0).floor() as u64;
    let s = (secs % 60.0).floor() as u64;
    format!("{m}:{s:02}")
}

pub fn deck_color(d: usize) -> Color32 {
    let colors = theme::deck_colors();
    colors[d % colors.len()]
}

pub fn deck_name(d: usize) -> String {
    trf!("DECK {deck}", deck = deck_letter(d))
}

// Translations: the scan that keeps interface text going through the lookup. (At the end: the
// other source scans stop at the first test module.)
#[cfg(test)]
mod text_scan;
