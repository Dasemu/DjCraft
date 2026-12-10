//! Settings, MIDI mapping, shortcuts and about windows.

use super::a11y::{self, Named};
use super::dispatch::set_setting;
use super::theme;
use crate::app::{deck_letter, DjCraftApp};
use crate::config::TEMPO_RANGES;
use djcraft_i18n::{msg, tr, trf, trn};
use egui::RichText;
use serde_json::{json, Value};

pub fn windows(app: &mut DjCraftApp, ctx: &egui::Context) {
    if app.show_settings {
        settings_window(app, ctx);
    }
    if app.show_midi {
        midi_window(app, ctx);
    }
    if app.show_shortcuts {
        shortcuts_window(app, ctx);
    }
    if app.show_about {
        about_window(app, ctx);
    }
}

fn settings_window(app: &mut DjCraftApp, ctx: &egui::Context) {
    let mut open = app.show_settings;
    let title = tr("Settings");
    // Accessibility: the first control takes focus when the window opens.
    let mut entry: Option<egui::Response> = None;
    let shown = egui::Window::new(title)
        .open(&mut open)
        .default_width(theme::tokens().dialog_w)
        .collapsible(false)
        .show(ctx, |ui| {
            ui.heading(tr("Audio"));
            egui::Grid::new("audio_grid").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                ui.label(tr("Output device"));
                let current = app.config.audio.device.clone().unwrap_or_else(|| tr("System default").into());
                let combo = egui::ComboBox::from_id_salt("device")
                    .selected_text(&current)
                    .width(theme::tokens().field_lg)
                    .show_ui(ui, |ui| {
                        if ui
                            .selectable_label(app.config.audio.device.is_none(), tr("System default"))
                            .clicked()
                        {
                            set_setting(app, "audio.device", Value::Null);
                        }
                        let devices = app.audio_devices.clone();
                        for d in devices {
                            let label =
                                trf!("{device} ({channels} ch)", device = d.name, channels = d.max_channels);
                            if ui
                                .selectable_label(app.config.audio.device.as_deref() == Some(&d.name), label)
                                .clicked()
                            {
                                set_setting(app, "audio.device", d.name.clone());
                            }
                        }
                    });
                a11y::combo(&combo.response, tr("Output device"), &current);
                entry = Some(combo.response);
                ui.end_row();

                ui.label(tr("Sample rate"));
                let mut sr = app.config.audio.sample_rate;
                let combo = egui::ComboBox::from_id_salt("sr")
                    .selected_text(trf!("{sr} Hz", sr = sr))
                    .show_ui(ui, |ui| {
                        for r in [44_100u32, 48_000, 88_200, 96_000] {
                            ui.selectable_value(&mut sr, r, trf!("{sr} Hz", sr = r));
                        }
                    });
                a11y::combo(
                    &combo.response,
                    tr("Sample rate"),
                    &trf!("{sr} Hz", sr = app.config.audio.sample_rate),
                );
                if sr != app.config.audio.sample_rate {
                    set_setting(app, "audio.sample_rate", sr);
                }
                ui.end_row();

                ui.label(tr("Buffer size"));
                let mut buf = app.config.audio.buffer_frames.unwrap_or(0);
                let combo = egui::ComboBox::from_id_salt("buf")
                    .selected_text(if buf == 0 {
                        tr("Device default").to_string()
                    } else {
                        trf!(
                            "{frames} samples ({ms} ms)",
                            frames = buf,
                            ms = format!("{:.1}", buf as f32 * 1000.0 / app.config.audio.sample_rate as f32)
                        )
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut buf, 0, tr("Device default"));
                        for b in [64u32, 128, 256, 512, 1024, 2048] {
                            ui.selectable_value(&mut buf, b, trf!("{frames} samples", frames = b));
                        }
                    });
                let buf_text = match app.config.audio.buffer_frames {
                    None | Some(0) => tr("Device default").to_string(),
                    Some(b) => trf!("{frames} samples", frames = b),
                };
                a11y::combo(&combo.response, tr("Buffer size"), &buf_text);
                let new = if buf == 0 { None } else { Some(buf) };
                if new != app.config.audio.buffer_frames {
                    set_setting(app, "audio.buffer_frames", buf);
                }
                ui.end_row();

                ui.label(tr("Headphones"));
                let mut phones = app.config.audio.headphone_channels;
                if ui.checkbox(&mut phones, tr("Use channels 3/4 for headphone cue when available")).changed()
                {
                    set_setting(app, "audio.headphone_channels", phones);
                }
                ui.end_row();

                ui.label(tr("Status"));
                match (&app.stream, &app.audio_error) {
                    (Some(s), None) => ui.label(
                        RichText::new(trf!(
                            "{device} · {rate} Hz · {channels} channels",
                            device = s.device_name,
                            rate = s.sample_rate,
                            channels = s.channels
                        ))
                        .color(theme::tokens().good),
                    ),
                    (_, Some(e)) => ui.label(
                        RichText::new(trf!("No device, running silently: {e}", e = msg(e)))
                            .color(theme::tokens().bad),
                    ),
                    _ => ui.label("–"),
                };
                ui.end_row();
            });
            if ui.button(tr("Apply audio settings / reconnect")).clicked() {
                app.run("audio.restart", json!({}));
            }
            super::dvs::settings_section(app, ui);
            super::plugins::settings_section(app, ui);

            ui.separator();
            ui.heading(tr("Mixing"));
            egui::Grid::new("mix_grid").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                ui.label(tr("Tempo range"));
                ui.horizontal(|ui| {
                    for r in TEMPO_RANGES {
                        let on = (app.config.tempo_range - r).abs() < 1e-6;
                        let resp = ui.selectable_label(on, format!("±{r}%"));
                        a11y::toggle(&resp, &trf!("{range}: tempo range", range = format!("±{r}%")), on);
                        if resp.clicked() {
                            set_setting(app, "tempo_range", r);
                        }
                    }
                });
                ui.end_row();
                ui.label(tr("Defaults"));
                ui.vertical(|ui| {
                    for (key, label) in [
                        ("keylock_default", tr("Key lock on by default")),
                        ("quantize_default", tr("Quantise on by default")),
                        ("auto_gain", tr("Auto gain (loudness match) on load")),
                        ("limiter", tr("Master limiter")),
                    ] {
                        let mut on = match key {
                            "keylock_default" => app.config.keylock_default,
                            "quantize_default" => app.config.quantize_default,
                            "auto_gain" => app.config.auto_gain,
                            _ => app.config.limiter,
                        };
                        if ui.checkbox(&mut on, label).changed() {
                            set_setting(app, key, on);
                        }
                    }
                });
                ui.end_row();
                // Layout: the interface scale, on top of the system's (Ctrl+plus / minus / 0).
                ui.label(tr("UI scale"));
                ui.vertical(|ui| {
                    let mut scale = super::layout::clamp_scale(app.config.ui_scale);
                    let range = djcraft_session::config::UI_SCALE_MIN..=djcraft_session::config::UI_SCALE_MAX;
                    if ui
                        .add(egui::Slider::new(&mut scale, range).step_by(0.1))
                        .labelled(tr("UI scale"))
                        .changed()
                    {
                        // The zoom follows the setting every frame (see `ui::draw`).
                        set_setting(app, "ui_scale", scale);
                    }
                    let system = ui.ctx().native_pixels_per_point().unwrap_or(1.0);
                    ui.label(
                        RichText::new(trf!(
                            "System scale {system} %, shown at {total} % · Ctrl+plus / Ctrl+minus / Ctrl+0",
                            system = format!("{:.0}", system * 100.0),
                            total = format!("{:.0}", system * scale * 100.0)
                        ))
                        .small()
                        .color(theme::tokens().dim),
                    );
                });
                ui.end_row();
                // Theme picker (see theme_picker.rs).
                super::theme_picker::rows(app, ui);
                super::language::rows(app, ui); // Translations
                ui.label(tr("Recordings folder"));
                ui.horizontal(|ui| {
                    let dir = app.config.recordings_dir.clone().unwrap_or_else(|| app.paths.recordings_dir());
                    ui.label(RichText::new(dir.display().to_string()).small());
                    if ui.button(tr("Change…")).clicked() {
                        if let Some(d) = rfd::FileDialog::new().pick_folder() {
                            set_setting(app, "recordings_dir", super::dispatch::path_arg(&d));
                        }
                    }
                });
                ui.end_row();
            });

            ui.separator();
            super::broadcast::settings_section(app, ui);
            ui.separator();
            super::stems::settings_section(app, ui);

            ui.separator();
            ui.heading(tr("Library"));
            ui.horizontal(|ui| {
                if ui.button(tr("Add music folder…")).clicked() {
                    if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                        app.run("library.scan", json!({"path": super::dispatch::path_arg(&dir)}));
                    }
                }
                if ui.button(tr("Rescan & analyse")).clicked() {
                    app.run("library.scan", json!({}));
                }
                ui.label(
                    RichText::new(trf!("Database: {path}", path = app.paths.library_db().display()))
                        .small()
                        .color(theme::tokens().dim),
                );
            });
            ui.separator();
            ui.horizontal(|ui| {
                if ui.button(tr("About DjCraft")).clicked() {
                    app.run("ui.about.toggle", json!({"show": true}));
                }
                ui.label(
                    RichText::new(trf!("Config: {path}", path = app.paths.config_file().display()))
                        .small()
                        .color(theme::tokens().dim),
                );
            });
        });
    if let (Some(w), Some(e)) = (shown, entry) {
        app.view.a11y.window(a11y::Window::Settings, w.response.rect, &e);
    }
    if !open {
        app.run("ui.settings.toggle", json!({"show": false}));
    }
}

fn midi_window(app: &mut DjCraftApp, ctx: &egui::Context) {
    let mut open = app.show_midi;
    let mut entry: Option<egui::Response> = None;
    let shown = egui::Window::new(tr("MIDI controller"))
        .open(&mut open)
        .default_width(theme::tokens().dialog_w + 4.0 * theme::tokens().space_lg)
        .collapsible(false)
        .show(ctx, |ui| {
            // HID controllers: tab bar; the HID tab replaces the MIDI content.
            entry = Some(crate::ui::hid::tab_bar(app, ui));
            if app.hid_ui.tab {
                crate::ui::hid::hid_tab(app, ui);
                return;
            }
            ui.horizontal(|ui| {
                ui.label(tr("Device"));
                let current = app.config.midi_device.clone().unwrap_or_else(|| tr("None").into());
                let mut chosen: Option<Option<String>> = None;
                let combo = egui::ComboBox::from_id_salt("midi_dev")
                    .selected_text(&current)
                    .width(theme::tokens().field_md + 4.0 * theme::tokens().space_lg)
                    .show_ui(ui, |ui| {
                        if ui.selectable_label(app.config.midi_device.is_none(), tr("None")).clicked() {
                            chosen = Some(None);
                        }
                        for d in &app.midi.devices {
                            if ui
                                .selectable_label(app.config.midi_device.as_deref() == Some(d.as_str()), d)
                                .clicked()
                            {
                                chosen = Some(Some(d.clone()));
                            }
                        }
                    });
                a11y::combo(&combo.response, tr("MIDI input device"), &current);
                if ui
                    .button("⟳")
                    .named(tr("Refresh the device list"))
                    .on_hover_text(tr("Refresh device list"))
                    .clicked()
                {
                    app.run("midi.devices.refresh", json!({}));
                }
                if let Some(name) = chosen {
                    app.run("midi.device.set", json!({"name": name}));
                }
                match (&app.midi.conn, &app.midi.error) {
                    (Some(c), _) => ui.label(
                        RichText::new(trf!("Connected: {device}", device = c.name))
                            .color(theme::tokens().good),
                    ),
                    (None, Some(e)) => ui.label(RichText::new(msg(e)).color(theme::tokens().bad)),
                    _ => ui.label(RichText::new(tr("Not connected")).color(theme::tokens().dim)),
                };
            });
            if let Some((msg, t)) = app.midi.last_msg {
                if t.elapsed().as_secs() < 5 {
                    ui.label(
                        RichText::new(trf!(
                            "Last message: status 0x{status} data {data1} {data2}",
                            status = format!("{:02X}", msg.status),
                            data1 = msg.data1,
                            data2 = msg.data2
                        ))
                        .monospace()
                        .small()
                        .color(theme::tokens().dim),
                    );
                }
            }
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(RichText::new(trf!("Mapping: {name}", name = app.midi.mapping.name)).strong());
                ui.label(
                    RichText::new(trn(app.midi.mapping.controls.len() as u64, "{n} control", "{n} controls"))
                        .small()
                        .color(theme::tokens().dim),
                );
                if ui.button(tr("Save")).clicked() {
                    app.run("midi.mapping.save", json!({}));
                }
                if ui.button(tr("Load…")).clicked() {
                    if let Some(p) = rfd::FileDialog::new().add_filter("TOML", &["toml"]).pick_file() {
                        app.run("midi.mapping.load", json!({"path": super::dispatch::path_arg(&p)}));
                    }
                }
                if ui.button(tr("Export…")).clicked() {
                    if let Some(p) = rfd::FileDialog::new()
                        .add_filter("TOML", &["toml"])
                        .set_file_name("djcraft-mapping.toml")
                        .save_file()
                    {
                        app.run("midi.mapping.export", json!({"path": super::dispatch::path_arg(&p)}));
                    }
                }
                if ui.button(tr("Reset to default")).clicked() {
                    app.run("midi.mapping.reset", json!({}));
                }
            });
            ui.separator();
            crate::midi_feedback::output_ui(app, ui);
            ui.separator();
            ui.heading(tr("MIDI learn"));
            ui.label(
                RichText::new(tr("Pick an action, then move/press the control on your device."))
                    .small()
                    .color(theme::tokens().dim),
            );
            ui.horizontal(|ui| {
                ui.label(tr("Deck"));
                for d in 0..app.visible_decks() {
                    let on = app.midi.learn_deck == d;
                    let r = ui.selectable_label(on, deck_letter(d).to_string());
                    a11y::toggle(&r, &trf!("{deck}: learn for deck {deck}", deck = deck_letter(d)), on);
                    if r.clicked() {
                        app.run("midi.learn.deck", json!({"deck": d + 1}));
                    }
                }
                if app.midi.learn.is_some() {
                    ui.label(RichText::new(tr("Waiting for MIDI…")).color(theme::tokens().warn));
                    if ui.button(tr("Cancel")).clicked() {
                        app.run("midi.learn.cancel", json!({}));
                    }
                }
            });
            let deck = app.midi.learn_deck;
            egui::ScrollArea::vertical().max_height(0.9 * theme::tokens().list_h).show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for l in crate::window_commands::LEARNABLES {
                        let pads = if l.indexed { 1..=8usize } else { 1..=1 };
                        for n in pads {
                            let action = (l.make)(deck, n - 1);
                            let active = app.midi.learn == Some(action);
                            let label = if l.indexed {
                                format!("{} {n}", tr(l.label))
                            } else {
                                tr(l.label).to_string()
                            };
                            if ui.selectable_label(active, label).clicked() {
                                if active {
                                    app.run("midi.learn.cancel", json!({}));
                                } else {
                                    let mut p = json!({"action": l.id, "deck": deck + 1});
                                    if l.indexed {
                                        p["index"] = json!(n);
                                    }
                                    app.run("midi.learn", p);
                                }
                            }
                        }
                    }
                });
            });
            ui.separator();
            ui.collapsing(tr("Current bindings"), |ui| {
                egui::ScrollArea::vertical().max_height(theme::tokens().list_h).show(ui, |ui| {
                    let mut remove: Option<usize> = None;
                    for (i, c) in app.midi.mapping.controls.iter().enumerate() {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(match c.shift {
                                    Some(true) => trf!(
                                        "{kind} ch{channel} #{number} {mode} [shift]",
                                        kind = format!("{:?}", c.kind),
                                        channel = c.channel + 1,
                                        number = format!("{:<3}", c.number),
                                        mode = format!("{:?}", c.mode)
                                    ),
                                    _ => trf!(
                                        "{kind} ch{channel} #{number} {mode}",
                                        kind = format!("{:?}", c.kind),
                                        channel = c.channel + 1,
                                        number = format!("{:<3}", c.number),
                                        mode = format!("{:?}", c.mode)
                                    ),
                                })
                                .monospace()
                                .small(),
                            );
                            ui.label(RichText::new(c.parsed().label()).small());
                            if ui
                                .small_button("✕")
                                .named(&trf!(
                                    "Remove binding {n}: {action}",
                                    n = i + 1,
                                    action = c.parsed().label()
                                ))
                                .clicked()
                            {
                                remove = Some(i);
                            }
                        });
                    }
                    if let Some(i) = remove {
                        app.run("midi.binding.remove", json!({"index": i + 1}));
                    }
                });
            });
        });
    if let (Some(w), Some(e)) = (shown, entry) {
        app.view.a11y.window(a11y::Window::Midi, w.response.rect, &e);
    }
    if !open {
        app.run("ui.midi.toggle", json!({"show": false}));
    }
}

fn shortcuts_window(app: &mut DjCraftApp, ctx: &egui::Context) {
    let mut open = app.show_shortcuts;
    let mut close = false;
    let mut entry: Option<egui::Response> = None;
    let shown =
        egui::Window::new(tr("Keyboard shortcuts")).open(&mut open).collapsible(false).show(ctx, |ui| {
            // Accessibility: a focusable first control, so the window takes focus and Escape works.
            let e = ui.button(tr("Close"));
            close = e.clicked();
            entry = Some(e);
            egui::Grid::new("keys").num_columns(3).spacing([18.0, 4.0]).striped(true).show(ui, |ui| {
                ui.label(RichText::new(tr("Action")).strong());
                ui.label(RichText::new(tr("Deck A")).strong());
                ui.label(RichText::new(tr("Deck B")).strong());
                ui.end_row();
                for (a, l, r) in [
                    (tr("Play / pause"), "Q", "P"),
                    (tr("Cue"), "W", "O"),
                    (tr("Sync"), "E", "I"),
                    (tr("Key lock"), "R", "K"),
                    (tr("Loop in / out"), "T / Y", "H / J"),
                    (tr("Reloop / exit"), "U", "L"),
                    (tr("Hot cues 1–4"), "1 2 3 4", "7 8 9 0"),
                    (tr("Beat jump −4 / +4"), "Z / X", "N / M"),
                    (tr("Loop ½ / ×2"), "C / V", ", / ."),
                    (tr("Pitch bend − / +"), "A / S", "[ / ]"),
                    (tr("Headphone cue"), "F", ";"),
                    (tr("Slip"), "G", "/"),
                    (tr("Load selected track"), "Ctrl+L", "Ctrl+R"),
                ] {
                    ui.label(a);
                    ui.label(RichText::new(l).monospace());
                    ui.label(RichText::new(r).monospace());
                    ui.end_row();
                }
            });
            ui.separator();
            egui::Grid::new("keys2").num_columns(2).spacing([18.0, 4.0]).striped(true).show(ui, |ui| {
                for (a, k) in [
                    (tr("Play/pause focused deck"), "Space"),
                    (tr("Next / previous control"), "Tab / Shift+Tab"),
                    (tr("Next / previous region (deck, mixer, library)"), "F6 / Shift+F6"),
                    (tr("Leave a control / close a window"), "Esc"),
                    (tr("Menu of the focused control"), "Shift+F10"),
                    (tr("Load selected to focused deck"), "Enter"),
                    (tr("Add selected track to the queue"), "Ctrl+Enter"),
                    (tr("Browse library"), "↑ ↓ PgUp PgDn"),
                    (tr("Crossfader"), "← →"),
                    (tr("Record"), "F5"),
                    (tr("Fullscreen"), "F11"),
                    (tr("Settings / MIDI"), "Ctrl+, / Ctrl+M"),
                    (tr("Interface scale larger / smaller / 100 %"), "Ctrl++ / Ctrl+- / Ctrl+0"),
                    (tr("Shift (4 decks): keys target decks C/D"), "Shift"),
                    (tr("Waveform: drag = scratch, wheel = nudge, Ctrl+wheel = zoom"), ""),
                    (tr("Jog: inner = scratch, rim = nudge"), ""),
                    (tr("Knobs: drag, wheel, double-click = reset, Shift = fine"), ""),
                    (tr("Focused knob, fader or slider: arrows, PgUp/PgDn, Home/End, Delete = reset"), ""),
                    (tr("Focused waveform: ← → seek, PgUp/PgDn beat jump, + − zoom"), ""),
                    (tr("Focused jog wheel: hold ← → to bend, Shift+← → to move"), ""),
                ] {
                    ui.label(a);
                    ui.label(RichText::new(k).monospace());
                    ui.end_row();
                }
            });
        });
    if let (Some(w), Some(e)) = (shown, entry) {
        app.view.a11y.window(a11y::Window::Shortcuts, w.response.rect, &e);
    }
    if !open || close {
        app.run("ui.shortcuts.toggle", json!({"show": false}));
    }
}

fn about_window(app: &mut DjCraftApp, ctx: &egui::Context) {
    let mut open = app.show_about;
    let mut entry: Option<egui::Response> = None;
    let shown = egui::Window::new(tr("About DjCraft")).open(&mut open).collapsible(false).show(ctx, |ui| {
        ui.label(
            RichText::new("DjCraft").size(theme::tokens().font_hero).strong().color(theme::tokens().accent),
        );
        ui.label(trf!("Version {version}", version = djcraft_library::build_info::describe()));
        ui.label(tr("Open-source DJ software written in Rust."));
        ui.label(tr("Lock-free real-time engine · WSOLA key lock · BPM & key analysis · MIDI learn"));
        entry = Some(ui.hyperlink_to("github.com/FerroApps/DjCraft", "https://github.com/FerroApps/DjCraft"));
        ui.label(RichText::new(tr("MIT OR Apache-2.0")).small().color(theme::tokens().dim));
    });
    if let (Some(w), Some(e)) = (shown, entry) {
        app.view.a11y.window(a11y::Window::About, w.response.rect, &e);
    }
    if !open {
        app.run("ui.about.toggle", json!({"show": false}));
    }
}
