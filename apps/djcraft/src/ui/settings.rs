//! Settings, MIDI mapping, shortcuts and about windows.

use super::theme;
use crate::app::{deck_letter, DjCraftApp};
use crate::config::TEMPO_RANGES;
use djcraft_midi::Action;
use egui::RichText;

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
    let mut restart_audio = false;
    let mut save = false;
    egui::Window::new("Settings").open(&mut open).default_width(520.0).collapsible(false).show(ctx, |ui| {
        ui.heading("Audio");
        egui::Grid::new("audio_grid").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
            ui.label("Output device");
            let current = app.config.audio.device.clone().unwrap_or_else(|| "System default".into());
            egui::ComboBox::from_id_salt("device").selected_text(&current).width(300.0).show_ui(ui, |ui| {
                if ui.selectable_label(app.config.audio.device.is_none(), "System default").clicked() {
                    app.config.audio.device = None;
                    restart_audio = true;
                }
                let devices = app.audio_devices.clone();
                for d in devices {
                    let label = format!("{} ({} ch)", d.name, d.max_channels);
                    if ui
                        .selectable_label(app.config.audio.device.as_deref() == Some(&d.name), label)
                        .clicked()
                    {
                        app.config.audio.device = Some(d.name.clone());
                        restart_audio = true;
                    }
                }
            });
            ui.end_row();

            ui.label("Sample rate");
            let mut sr = app.config.audio.sample_rate;
            egui::ComboBox::from_id_salt("sr").selected_text(format!("{sr} Hz")).show_ui(ui, |ui| {
                for r in [44_100u32, 48_000, 88_200, 96_000] {
                    ui.selectable_value(&mut sr, r, format!("{r} Hz"));
                }
            });
            if sr != app.config.audio.sample_rate {
                app.config.audio.sample_rate = sr;
                restart_audio = true;
            }
            ui.end_row();

            ui.label("Buffer size");
            let mut buf = app.config.audio.buffer_frames.unwrap_or(0);
            egui::ComboBox::from_id_salt("buf")
                .selected_text(if buf == 0 {
                    "Device default".to_string()
                } else {
                    format!(
                        "{buf} samples ({:.1} ms)",
                        buf as f32 * 1000.0 / app.config.audio.sample_rate as f32
                    )
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut buf, 0, "Device default");
                    for b in [64u32, 128, 256, 512, 1024, 2048] {
                        ui.selectable_value(&mut buf, b, format!("{b} samples"));
                    }
                });
            let new = if buf == 0 { None } else { Some(buf) };
            if new != app.config.audio.buffer_frames {
                app.config.audio.buffer_frames = new;
                restart_audio = true;
            }
            ui.end_row();

            ui.label("Headphones");
            if ui
                .checkbox(
                    &mut app.config.audio.headphone_channels,
                    "Use channels 3/4 for headphone cue when available",
                )
                .changed()
            {
                restart_audio = true;
            }
            ui.end_row();

            ui.label("Status");
            match (&app.stream, &app.audio_error) {
                (Some(s), None) => ui.label(
                    RichText::new(format!(
                        "{} · {} Hz · {} channels",
                        s.device_name, s.sample_rate, s.channels
                    ))
                    .color(theme::tokens().good),
                ),
                (_, Some(e)) => ui.label(
                    RichText::new(format!("No device, running silently: {e}")).color(theme::tokens().bad),
                ),
                _ => ui.label("–"),
            };
            ui.end_row();
        });
        if ui.button("Apply audio settings / reconnect").clicked() {
            restart_audio = true;
        }
        super::dvs::settings_section(app, ui);
        super::plugins::settings_section(app, ui);

        ui.separator();
        ui.heading("Mixing");
        egui::Grid::new("mix_grid").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
            ui.label("Tempo range");
            ui.horizontal(|ui| {
                for r in TEMPO_RANGES {
                    if ui
                        .selectable_label((app.config.tempo_range - r).abs() < 1e-6, format!("±{r}%"))
                        .clicked()
                    {
                        app.config.tempo_range = r;
                        save = true;
                        for d in 0..djcraft_engine::NUM_DECKS {
                            let v = app.decks[d].tempo_slider;
                            app.set_tempo_slider(d, v);
                        }
                    }
                }
            });
            ui.end_row();
            ui.label("Defaults");
            ui.vertical(|ui| {
                save |= ui.checkbox(&mut app.config.keylock_default, "Key lock on by default").changed();
                save |= ui.checkbox(&mut app.config.quantize_default, "Quantise on by default").changed();
                save |=
                    ui.checkbox(&mut app.config.auto_gain, "Auto gain (loudness match) on load").changed();
                if ui.checkbox(&mut app.config.limiter, "Master limiter").changed() {
                    save = true;
                    app.send(djcraft_engine::Command::SetLimiter(app.config.limiter));
                }
            });
            ui.end_row();
            ui.label("UI scale");
            let mut scale = app.config.ui_scale;
            if ui.add(egui::Slider::new(&mut scale, 0.8..=1.6).step_by(0.1)).changed() {
                app.config.ui_scale = scale;
                ctx.set_zoom_factor(scale);
                save = true;
            }
            ui.end_row();
            // Theme picker (see theme_picker.rs).
            save |= super::theme_picker::rows(app, ui);
            ui.label("Recordings folder");
            ui.horizontal(|ui| {
                let dir = app.config.recordings_dir.clone().unwrap_or_else(|| app.paths.recordings_dir());
                ui.label(RichText::new(dir.display().to_string()).small());
                if ui.button("Change…").clicked() {
                    if let Some(d) = rfd::FileDialog::new().pick_folder() {
                        app.config.recordings_dir = Some(d);
                        save = true;
                    }
                }
            });
            ui.end_row();
        });

        ui.separator();
        save |= super::broadcast::settings_section(app, ui);
        ui.separator();
        save |= super::stems::settings_section(app, ui);

        ui.separator();
        ui.heading("Library");
        ui.horizontal(|ui| {
            if ui.button("Add music folder…").clicked() {
                if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                    app.add_library_folder(dir);
                }
            }
            if ui.button("Rescan & analyse").clicked() {
                app.rescan_all();
            }
            ui.label(
                RichText::new(format!("Database: {}", app.paths.library_db().display()))
                    .small()
                    .color(theme::tokens().dim),
            );
        });
        ui.separator();
        ui.horizontal(|ui| {
            if ui.button("About DjCraft").clicked() {
                app.show_about = true;
            }
            ui.label(
                RichText::new(format!("Config: {}", app.paths.config_file().display()))
                    .small()
                    .color(theme::tokens().dim),
            );
        });
    });
    app.show_settings = open;
    if restart_audio {
        app.config.save(&app.paths);
        app.restart_audio();
    } else if save {
        app.config.save(&app.paths);
    }
}

fn midi_window(app: &mut DjCraftApp, ctx: &egui::Context) {
    let mut open = app.show_midi;
    egui::Window::new("MIDI controller").open(&mut open).default_width(560.0).collapsible(false).show(
        ctx,
        |ui| {
            // HID controllers: tab bar; the HID tab replaces the MIDI content.
            crate::ui::hid::tab_bar(app, ui);
            if app.hid_ui.tab {
                crate::ui::hid::hid_tab(app, ui);
                return;
            }
            ui.horizontal(|ui| {
                ui.label("Device");
                let current = app.config.midi_device.clone().unwrap_or_else(|| "None".into());
                let mut changed = false;
                egui::ComboBox::from_id_salt("midi_dev").selected_text(&current).width(260.0).show_ui(
                    ui,
                    |ui| {
                        if ui.selectable_label(app.config.midi_device.is_none(), "None").clicked() {
                            app.config.midi_device = None;
                            changed = true;
                        }
                        let devs = app.midi.devices.clone();
                        for d in devs {
                            if ui
                                .selectable_label(app.config.midi_device.as_deref() == Some(&d), &d)
                                .clicked()
                            {
                                app.config.midi_device = Some(d.clone());
                                changed = true;
                            }
                        }
                    },
                );
                if ui.button("⟳").on_hover_text("Refresh device list").clicked() {
                    app.midi.devices = djcraft_midi::list_inputs();
                }
                if changed {
                    app.config.save(&app.paths);
                    app.connect_midi();
                }
                match (&app.midi.conn, &app.midi.error) {
                    (Some(c), _) => {
                        ui.label(RichText::new(format!("Connected: {}", c.name)).color(theme::tokens().good))
                    }
                    (None, Some(e)) => ui.label(RichText::new(e).color(theme::tokens().bad)),
                    _ => ui.label(RichText::new("Not connected").color(theme::tokens().dim)),
                };
            });
            if let Some((msg, t)) = app.midi.last_msg {
                if t.elapsed().as_secs() < 5 {
                    ui.label(
                        RichText::new(format!(
                            "Last message: status 0x{:02X} data {} {}",
                            msg.status, msg.data1, msg.data2
                        ))
                        .monospace()
                        .small()
                        .color(theme::tokens().dim),
                    );
                }
            }
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("Mapping: {}", app.midi.mapping.name)).strong());
                ui.label(
                    RichText::new(format!("{} controls", app.midi.mapping.controls.len()))
                        .small()
                        .color(theme::tokens().dim),
                );
                if ui.button("Save").clicked() {
                    app.save_midi_mapping();
                }
                if ui.button("Load…").clicked() {
                    if let Some(p) = rfd::FileDialog::new().add_filter("TOML", &["toml"]).pick_file() {
                        app.config.midi_mapping = Some(p);
                        app.config.save(&app.paths);
                        app.load_midi_mapping();
                    }
                }
                if ui.button("Export…").clicked() {
                    if let Some(p) = rfd::FileDialog::new()
                        .add_filter("TOML", &["toml"])
                        .set_file_name("djcraft-mapping.toml")
                        .save_file()
                    {
                        let _ = app.midi.mapping.save(&p);
                    }
                }
                if ui.button("Reset to default").clicked() {
                    app.midi.mapping = djcraft_midi::mapping::default_mapping();
                    app.midi.dispatcher = djcraft_midi::Dispatcher::new(&app.midi.mapping);
                }
            });
            ui.separator();
            crate::midi_feedback::output_ui(app, ui);
            ui.separator();
            ui.heading("MIDI learn");
            ui.label(
                RichText::new("Pick an action, then move/press the control on your device.")
                    .small()
                    .color(theme::tokens().dim),
            );
            ui.horizontal(|ui| {
                ui.label("Deck");
                for d in 0..app.visible_decks() {
                    ui.selectable_value(&mut app.midi.learn_deck, d, deck_letter(d).to_string());
                }
                if app.midi.learn.is_some() {
                    ui.label(RichText::new("Waiting for MIDI…").color(theme::tokens().warn));
                    if ui.button("Cancel").clicked() {
                        app.midi.learn = None;
                    }
                }
            });
            let deck = app.midi.learn_deck;
            let learnables: Vec<(&str, Action)> = vec![
                ("Play", Action::Play { deck }),
                ("Cue", Action::Cue { deck }),
                ("Sync", Action::Sync { deck }),
                ("Key lock", Action::KeyLock { deck }),
                ("Slip", Action::Slip { deck }),
                ("Loop in", Action::LoopIn { deck }),
                ("Loop out", Action::LoopOut { deck }),
                ("Reloop", Action::Reloop { deck }),
                ("Loop ½", Action::LoopHalve { deck }),
                ("Loop ×2", Action::LoopDouble { deck }),
                ("Auto loop 4", Action::AutoLoop { deck, beats: 4.0 }),
                ("Beat jump −4", Action::BeatJump { deck, beats: -4 }),
                ("Beat jump +4", Action::BeatJump { deck, beats: 4 }),
                ("Tempo fader", Action::Tempo { deck }),
                ("Bend −", Action::BendDown { deck }),
                ("Bend +", Action::BendUp { deck }),
                ("Jog", Action::Jog { deck }),
                ("Jog touch", Action::JogTouch { deck }),
                ("Volume", Action::Volume { deck }),
                ("Gain", Action::Gain { deck }),
                ("EQ high", Action::EqHigh { deck }),
                ("EQ mid", Action::EqMid { deck }),
                ("EQ low", Action::EqLow { deck }),
                ("Filter", Action::Filter { deck }),
                ("PFL", Action::Pfl { deck }),
                ("Load", Action::LoadTrack { deck }),
                ("FX1 on", Action::FxEnable { deck, slot: 0 }),
                ("FX1 param 1", Action::FxParam { deck, slot: 0, index: 0 }),
                ("FX1 mix", Action::FxMix { deck, slot: 0 }),
                ("Crossfader", Action::Crossfader),
                ("Master vol", Action::MasterVolume),
                ("Phones vol", Action::HeadphoneVolume),
                ("Browse", Action::BrowseScroll),
                ("Record", Action::Record),
                ("Broadcast", Action::Broadcast),
                ("DVS mode", Action::DvsMode { deck }),
                // Video decks.
                ("Video fader", Action::VideoCrossfader),
                ("Video transition", Action::VideoTransition),
                ("Video output", Action::VideoOutput),
                ("Video link", Action::VideoLink),
                ("Shift", Action::Shift),
            ];
            egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for (label, action) in &learnables {
                        let active = app.midi.learn == Some(*action);
                        if ui.selectable_label(active, *label).clicked() {
                            app.midi.learn = if active { None } else { Some(*action) };
                            app.midi.feedback.learn = None;
                        }
                    }
                    for i in 0..8 {
                        let a = Action::HotCue { deck, index: i };
                        let active = app.midi.learn == Some(a);
                        if ui.selectable_label(active, format!("Hot cue {}", i + 1)).clicked() {
                            app.midi.learn = if active { None } else { Some(a) };
                            app.midi.feedback.learn = None;
                        }
                    }
                    for i in 0..8 {
                        let a = Action::SamplerPad { index: i };
                        let active = app.midi.learn == Some(a);
                        if ui.selectable_label(active, format!("Pad {}", i + 1)).clicked() {
                            app.midi.learn = if active { None } else { Some(a) };
                            app.midi.feedback.learn = None;
                        }
                    }
                });
            });
            ui.separator();
            ui.collapsing("Current bindings", |ui| {
                egui::ScrollArea::vertical().max_height(200.0).show(ui, |ui| {
                    let mut remove: Option<usize> = None;
                    for (i, c) in app.midi.mapping.controls.iter().enumerate() {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!(
                                    "{:?} ch{} #{:<3} {:?}{}",
                                    c.kind,
                                    c.channel + 1,
                                    c.number,
                                    c.mode,
                                    match c.shift {
                                        Some(true) => " [shift]",
                                        _ => "",
                                    }
                                ))
                                .monospace()
                                .small(),
                            );
                            ui.label(RichText::new(c.parsed().label()).small());
                            if ui.small_button("✕").clicked() {
                                remove = Some(i);
                            }
                        });
                    }
                    if let Some(i) = remove {
                        app.midi.mapping.controls.remove(i);
                        app.midi.dispatcher = djcraft_midi::Dispatcher::new(&app.midi.mapping);
                    }
                });
            });
        },
    );
    app.show_midi = open;
}

fn shortcuts_window(app: &mut DjCraftApp, ctx: &egui::Context) {
    let mut open = app.show_shortcuts;
    egui::Window::new("Keyboard shortcuts").open(&mut open).collapsible(false).show(ctx, |ui| {
        egui::Grid::new("keys").num_columns(3).spacing([18.0, 4.0]).striped(true).show(ui, |ui| {
            ui.label(RichText::new("Action").strong());
            ui.label(RichText::new("Deck A").strong());
            ui.label(RichText::new("Deck B").strong());
            ui.end_row();
            for (a, l, r) in [
                ("Play / pause", "Q", "P"),
                ("Cue", "W", "O"),
                ("Sync", "E", "I"),
                ("Key lock", "R", "K"),
                ("Loop in / out", "T / Y", "H / J"),
                ("Reloop / exit", "U", "L"),
                ("Hot cues 1–4", "1 2 3 4", "7 8 9 0"),
                ("Beat jump −4 / +4", "Z / X", "N / M"),
                ("Loop ½ / ×2", "C / V", ", / ."),
                ("Pitch bend − / +", "A / S", "[ / ]"),
                ("Headphone cue", "F", ";"),
                ("Slip", "G", "/"),
                ("Load selected track", "Ctrl+L", "Ctrl+R"),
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
                ("Play/pause focused deck", "Space"),
                ("Focus next deck", "Tab"),
                ("Load selected to focused deck", "Enter"),
                ("Add selected track to the queue", "Ctrl+Enter"),
                ("Browse library", "↑ ↓ PgUp PgDn"),
                ("Crossfader", "← →"),
                ("Record", "F5"),
                ("Fullscreen", "F11"),
                ("Settings / MIDI", "Ctrl+, / Ctrl+M"),
                ("Shift (4 decks): keys target decks C/D", "Shift"),
                ("Waveform: drag = scratch, wheel = nudge, Ctrl+wheel = zoom", ""),
                ("Jog: inner = scratch, rim = nudge", ""),
                ("Knobs: drag, wheel, double-click = reset, Shift = fine", ""),
            ] {
                ui.label(a);
                ui.label(RichText::new(k).monospace());
                ui.end_row();
            }
        });
    });
    app.show_shortcuts = open;
}

fn about_window(app: &mut DjCraftApp, ctx: &egui::Context) {
    let mut open = app.show_about;
    egui::Window::new("About DjCraft").open(&mut open).collapsible(false).show(ctx, |ui| {
        ui.label(
            RichText::new("DjCraft").size(theme::tokens().font_hero).strong().color(theme::tokens().accent),
        );
        ui.label(format!("Version {}", djcraft_library::build_info::describe()));
        ui.label("Open-source DJ software written in Rust.");
        ui.label("Lock-free real-time engine · WSOLA key lock · BPM & key analysis · MIDI learn");
        ui.hyperlink_to("github.com/Dasemu/DjCraft", "https://github.com/Dasemu/DjCraft");
        ui.label(RichText::new("MIT OR Apache-2.0").small().color(theme::tokens().dim));
    });
    app.show_about = open;
}
