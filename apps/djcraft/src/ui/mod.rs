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
    // The UI scale is a setting (`settings.set ui_scale`); the zoom follows it.
    if (ctx.zoom_factor() - app.config.ui_scale).abs() > 1e-3 {
        ctx.set_zoom_factor(app.config.ui_scale);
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
            decks_area(app, ui);
        });
}

fn top_bar(app: &mut DjCraftApp, ctx: &egui::Context) {
    let panel = egui::TopBottomPanel::top("top")
        .frame(egui::Frame::new().fill(theme::tokens().panel).inner_margin(egui::Margin::symmetric(
            theme::tokens().margin_bar_x as i8,
            theme::tokens().margin_bar_y as i8,
        )))
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("DjCraft")
                        .size(theme::tokens().font_display)
                        .strong()
                        .color(theme::tokens().accent),
                );
                ui.add_space(12.0);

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
                ui.add_space(12.0);

                // Master section.
                let st = app.engine.shared().clone();
                let (pl, pr) = (st.master_peak_l.get(), st.master_peak_r.get());
                ui.label(RichText::new(tr("MASTER")).small().color(theme::tokens().dim));
                widgets::vu_horizontal(ui, pl, pr, 160.0, tr("Master level"));
                if st.master_clip.load(Ordering::Relaxed) {
                    let r = ui
                        .add(
                            egui::Button::new(
                                RichText::new(tr("CLIP")).color(theme::tokens().on_danger).small(),
                            )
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
                        RichText::new(trf!("LIM −{db} dB", db = format!("{gr:.1}")))
                            .small()
                            .color(theme::tokens().warn),
                    );
                }
                ui.add_space(6.0);
                let mut mv = app.mixer.master;
                let r = widgets::knob(ui, &mut mv, 0.0, 1.0, 0.8, tr("Vol"), 28.0);
                a11y::slider(&r, &a11y::percent(tr("Vol: master volume"), mv));
                if r.changed() {
                    app.run("mixer.master_volume.set", serde_json::json!({"value": mv}));
                }
                let mut hv = app.mixer.headphone_vol;
                let r = widgets::knob(ui, &mut hv, 0.0, 1.0, 0.8, tr("Phones"), 28.0);
                a11y::slider(&r, &a11y::percent(tr("Phones: headphone volume"), hv));
                if r.changed() {
                    app.run("mixer.headphone_volume.set", serde_json::json!({"value": hv}));
                }
                let mut hm = app.mixer.headphone_mix;
                let r = widgets::knob(ui, &mut hm, 0.0, 1.0, 0.0, tr("Cue/Mix"), 28.0);
                a11y::slider(&r, &a11y::percent(tr("Cue/Mix: headphones from cue to master"), hm));
                if r.changed() {
                    app.run("mixer.headphone_mix.set", serde_json::json!({"value": hm}));
                }

                ui.add_space(10.0);
                // Record.
                let recording = app.engine.is_recording();
                let rec_label = if recording {
                    let secs = app.engine.recording_frames() as f64 / app.sample_rate() as f64;
                    trf!("● REC {time}", time = fmt_time(secs))
                } else {
                    tr("● REC").to_string()
                };
                let fill =
                    if recording { theme::tokens().record_active } else { theme::tokens().panel_light };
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

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let r = ui.button(tr("⚙ Settings"));
                    a11y::button(&r, tr("Settings"));
                    if r.clicked() {
                        app.run("ui.settings.toggle", serde_json::json!({}));
                    }
                    let midi_on = app.midi.conn.is_some() || app.hid.status.connected; // MIDI or HID
                    let active = app.midi.activity.elapsed().as_millis() < 150
                        || app.hid.activity.elapsed().as_millis() < 150;
                    let midi_color = if active {
                        theme::tokens().good
                    } else if midi_on {
                        theme::tokens().text
                    } else {
                        theme::tokens().dim
                    };
                    let r = ui
                        .add(egui::Button::new(RichText::new(tr("MIDI")).color(midi_color)))
                        .on_hover_text(if midi_on {
                            tr("MIDI/HID controller connected (click for mapping)")
                        } else {
                            tr("No MIDI or HID controller (click to set up)")
                        });
                    // Connected also shows as a dot, not only as the label's colour.
                    if midi_on {
                        let c = egui::pos2(r.rect.right() - 4.0, r.rect.top() + 4.0);
                        ui.painter().circle_filled(c, 2.5, midi_color);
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
                    let load = st.cpu_load.get();
                    let xruns = st.xruns.load(Ordering::Relaxed);
                    let color = if load > 0.8 {
                        theme::tokens().bad
                    } else if load > 0.5 {
                        theme::tokens().warn
                    } else {
                        theme::tokens().dim
                    };
                    let info = match &app.stream {
                        Some(s) if s.is_null => tr("NO AUDIO DEVICE").to_string(),
                        Some(s) if xruns > 0 => trf!(
                            "{rate} Hz · {frames} smp · DSP {load}% · {xruns} xruns",
                            rate = s.sample_rate,
                            frames = st.buffer_frames.load(Ordering::Relaxed),
                            load = format!("{:>3.0}", load * 100.0),
                            xruns = xruns
                        ),
                        Some(s) => trf!(
                            "{rate} Hz · {frames} smp · DSP {load}%",
                            rate = s.sample_rate,
                            frames = st.buffer_frames.load(Ordering::Relaxed),
                            load = format!("{:>3.0}", load * 100.0)
                        ),
                        None => tr("NO AUDIO").to_string(),
                    };
                    let no_audio = app.stream.as_ref().map(|s| s.is_null).unwrap_or(true);
                    ui.label(RichText::new(info).small().monospace().color(if no_audio {
                        theme::tokens().bad
                    } else {
                        color
                    }));
                });
            });
        });
    app.view.a11y.region_rect(a11y::Region::TopBar, panel.response.rect);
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

fn decks_area(app: &mut DjCraftApp, ui: &mut egui::Ui) {
    let n = app.visible_decks();
    let avail = ui.available_size();
    // Four channel strips need about 88 px each (the A / thru / B selector is the widest row).
    let mixer_w = if n == 4 { 360.0 } else { 236.0 };
    let deck_w = ((avail.x - mixer_w - 24.0) / 2.0).max(300.0);
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(egui::vec2(deck_w, avail.y), Layout::top_down(Align::Min), |ui| {
            if n == 2 {
                deck::panel(app, ui, 0, avail.y);
            } else {
                let h = (avail.y - 6.0) / 2.0;
                deck::panel(app, ui, 0, h);
                ui.add_space(6.0);
                deck::panel(app, ui, 2, h);
            }
        });
        ui.allocate_ui_with_layout(egui::vec2(mixer_w, avail.y), Layout::top_down(Align::Min), |ui| {
            mixer::panel(app, ui, avail.y);
        });
        ui.allocate_ui_with_layout(egui::vec2(deck_w, avail.y), Layout::top_down(Align::Min), |ui| {
            if n == 2 {
                deck::panel(app, ui, 1, avail.y);
            } else {
                let h = (avail.y - 6.0) / 2.0;
                deck::panel(app, ui, 1, h);
                ui.add_space(6.0);
                deck::panel(app, ui, 3, h);
            }
        });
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
