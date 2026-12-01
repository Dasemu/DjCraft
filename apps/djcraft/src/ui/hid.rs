//! HID tab of the controller window: device picker, live report view, learn and LED finder.

use super::theme;
use crate::app::{deck_letter, DjCraftApp};
use djcraft_hid::mapping::InputKind;
use djcraft_hid::HidMapping;
use djcraft_midi::{Action, OutputState};
use egui::{Color32, RichText, Sense, Stroke, Ui};

/// "MIDI | HID" switch at the top of the controller window.
pub fn tab_bar(app: &mut DjCraftApp, ui: &mut Ui) {
    ui.horizontal(|ui| {
        if ui.selectable_label(!app.hid.tab, "MIDI").clicked() {
            app.hid.tab = false;
        }
        if ui.selectable_label(app.hid.tab, "HID").clicked() {
            app.hid.tab = true;
            if app.hid.devices.is_empty() {
                app.refresh_hid_devices();
            }
        }
    });
    ui.separator();
}

fn kind_hint(action: Action) -> &'static str {
    match crate::hid::learn_kind(action) {
        djcraft_hid::learn::LearnKind::Button => "Press and release the button.",
        djcraft_hid::learn::LearnKind::Absolute => "Move the fader or knob through its whole range.",
        djcraft_hid::learn::LearnKind::Relative => "Turn the encoder a few clicks in one direction.",
        djcraft_hid::learn::LearnKind::Jog => "Spin the jog wheel several full turns.",
    }
}

/// The whole HID tab.
pub fn hid_tab(app: &mut DjCraftApp, ui: &mut Ui) {
    device_row(app, ui);
    mapping_row(app, ui);
    ui.separator();
    live_view(app, ui);
    ui.separator();
    learn_section(app, ui);
    ui.separator();
    led_section(app, ui);
    ui.separator();
    bindings(app, ui);
}

fn device_row(app: &mut DjCraftApp, ui: &mut Ui) {
    ui.horizontal(|ui| {
        ui.label("Device");
        let current =
            app.hid.status.device.as_ref().map(|d| d.label()).unwrap_or_else(|| "Pick a device".to_string());
        let mut picked = None;
        egui::ComboBox::from_id_salt("hid_dev").selected_text(current).width(320.0).show_ui(ui, |ui| {
            for d in &app.hid.devices {
                let sel = app.hid.status.device.as_ref().is_some_and(|c| c.path == d.path);
                if ui.selectable_label(sel, d.label()).clicked() {
                    picked = Some(d.clone());
                }
            }
        });
        if let Some(d) = picked {
            app.hid_select_device(&d);
        }
        if ui.button("⟳").on_hover_text("Refresh device list").clicked() {
            app.refresh_hid_devices();
        }
    });
    let h = &app.hid;
    let line = if let Some(e) = &h.backend_error {
        RichText::new(e).color(theme::RED)
    } else if let (true, Some(d)) = (h.status.connected, &h.status.device) {
        RichText::new(format!(
            "Connected: {} · {} reports{}",
            d.label(),
            h.status.received,
            if h.status.dropped > 0 { format!(" · {} dropped", h.status.dropped) } else { String::new() }
        ))
        .color(theme::GREEN)
    } else if let Some(e) = &h.status.error {
        RichText::new(e).color(theme::RED)
    } else if h.manager.is_some() {
        RichText::new("Waiting for the device to be plugged in…").color(theme::YELLOW)
    } else {
        RichText::new("Not connected").color(theme::DIM)
    };
    ui.label(line);
    if app.hid.status.connected
        && !app.hid.mapping.device.matches(app.hid.status.device.as_ref().unwrap_or(&Default::default()))
    {
        ui.label(
            RichText::new("The mapping is for another device; its controls are not active.")
                .color(theme::YELLOW),
        );
    }
    if cfg!(target_os = "linux") && app.hid.status.error.as_deref().is_some_and(|e| e.contains("cannot open"))
    {
        ui.label(
            RichText::new("Permission problem? See docs/HID.md (Linux udev rule) and replug the device.")
                .small()
                .color(theme::DIM),
        );
    }
}

fn mapping_row(app: &mut DjCraftApp, ui: &mut Ui) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("Mapping: {}", app.hid.mapping.name)).strong());
        ui.label(
            RichText::new(format!(
                "{} controls · {} outputs",
                app.hid.mapping.inputs.len(),
                app.hid.mapping.outputs.len()
            ))
            .small()
            .color(theme::DIM),
        );
    });
    ui.horizontal(|ui| {
        if ui.button("Save").on_hover_text("Saved next to the MIDI mappings as *.hid.toml and loaded automatically when the device is found").clicked() {
            app.save_hid_mapping();
        }
        if ui.button("Load…").clicked() {
            if let Some(p) = rfd::FileDialog::new().add_filter("TOML", &["toml"]).pick_file() {
                match HidMapping::load(&p) {
                    Ok(m) => {
                        app.config.hid_mapping = Some(p.clone());
                        app.config.save(&app.paths);
                        app.activate_hid_mapping(Some(p), m);
                    }
                    Err(e) => app.hid.message = Some(format!("Load failed: {e}")),
                }
            }
        }
        if ui.button("Export…").clicked() {
            if let Some(p) = rfd::FileDialog::new()
                .add_filter("TOML", &["toml"])
                .set_file_name("controller.hid.toml")
                .save_file()
            {
                if let Err(e) = app.hid.mapping.save(&p) {
                    app.hid.message = Some(format!("Export failed: {e}"));
                }
            }
        }
        let saved: Vec<_> = app.hid.saved.iter().map(|(p, m)| (p.clone(), m.clone())).collect();
        if !saved.is_empty() {
            egui::ComboBox::from_id_salt("hid_saved").selected_text("Saved mappings").show_ui(ui, |ui| {
                for (p, m) in saved {
                    if ui.selectable_label(app.hid.mapping_path.as_ref() == Some(&p), &m.name).clicked() {
                        app.config.hid_mapping = Some(p.clone());
                        app.config.save(&app.paths);
                        app.activate_hid_mapping(Some(p), m);
                    }
                }
            });
        }
        let mut enabled = app.config.hid_enabled;
        if ui.checkbox(&mut enabled, "Enable HID").changed() {
            app.config.hid_enabled = enabled;
            app.config.save(&app.paths);
            if enabled {
                app.init_hid();
            } else {
                app.shutdown_hid();
            }
        }
    });
    if let Some(m) = &app.hid.message {
        ui.label(RichText::new(m).small().color(theme::YELLOW));
    }
}

fn live_view(app: &mut DjCraftApp, ui: &mut Ui) {
    ui.heading("Input reports");
    ui.label(
        RichText::new(
            "Live bytes of the device's reports. Bits that just changed are highlighted: move a control and watch which one lights up.",
        )
        .small()
        .color(theme::DIM),
    );
    let streams = app.hid.monitor.streams();
    if streams.is_empty() {
        ui.label(RichText::new("No reports yet: move a control on the device.").color(theme::DIM));
        return;
    }
    if app.hid.stream >= streams.len() {
        app.hid.stream = 0;
    }
    if let Some(l) = app.hid.monitor.latest() {
        if app.hid.follow_latest {
            app.hid.stream = l;
        }
    }
    ui.horizontal(|ui| {
        ui.checkbox(&mut app.hid.follow_latest, "Follow latest report");
        for (i, (k, n)) in streams.iter().enumerate() {
            let label = format!("id/first byte {:02X} · {} bytes · {} reports", k.first, k.len, n);
            if ui.selectable_label(app.hid.stream == i, label).clicked() {
                app.hid.stream = i;
                app.hid.follow_latest = false;
            }
        }
    });
    let now = app.hid.monitor_now();
    let stream = app.hid.stream;
    let bytes = app.hid.monitor.bytes(stream).to_vec();
    egui::ScrollArea::vertical().id_salt("hid_bytes").max_height(150.0).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            for (i, b) in bytes.iter().enumerate() {
                let recent = app.hid.monitor.recent_bits(stream, i, now);
                ui.vertical(|ui| {
                    ui.set_width(58.0);
                    let text = RichText::new(format!("{i:>3} {b:02X}")).monospace().small();
                    ui.label(if recent != 0 {
                        text.color(theme::YELLOW).strong()
                    } else {
                        text.color(theme::TEXT)
                    });
                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(56.0, 8.0), Sense::hover());
                    for bit in 0..8u8 {
                        let on = b >> (7 - bit) & 1 == 1;
                        let hot = recent >> (7 - bit) & 1 == 1;
                        let r = egui::Rect::from_min_size(
                            rect.min + egui::vec2(f32::from(bit) * 7.0, 0.0),
                            egui::vec2(6.0, 8.0),
                        );
                        let fill: Color32 = if on { theme::ACCENT } else { theme::PANEL_LIGHT };
                        ui.painter().rect_filled(r, 1.0, fill);
                        if hot {
                            ui.painter().rect_stroke(
                                r,
                                1.0,
                                Stroke::new(1.5_f32, theme::YELLOW),
                                egui::StrokeKind::Outside,
                            );
                        }
                    }
                    resp.on_hover_text(format!("byte {i}: {b:#04x} = {b:08b} (bit 7 on the left)"));
                });
            }
        });
    });
}

fn learn_section(app: &mut DjCraftApp, ui: &mut Ui) {
    ui.heading("HID learn");
    ui.label(
        RichText::new(
            "Pick an action, then move the control. Wiggle the other controls once first so the idle state is known.",
        )
        .small()
        .color(theme::DIM),
    );
    ui.horizontal(|ui| {
        ui.label("Deck");
        for d in 0..app.visible_decks() {
            ui.selectable_value(&mut app.midi.learn_deck, d, deck_letter(d).to_string());
        }
        ui.checkbox(&mut app.hid.numbered, "Reports start with a report id")
            .on_hover_text("Tick when the first byte of every report is a report id (numbered reports)");
    });
    if let Some(s) = &app.hid.learn {
        let hint = kind_hint(s.action);
        let action = s.action;
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("Learning {action:?}: {hint}")).color(theme::YELLOW));
            if ui.button("Cancel").clicked() {
                app.hid.learn = None;
            }
        });
    }
    let deck = app.midi.learn_deck;
    let mut list: Vec<(String, Action)> = vec![
        ("Shift".into(), Action::Shift),
        ("Play".into(), Action::Play { deck }),
        ("Cue".into(), Action::Cue { deck }),
        ("Sync".into(), Action::Sync { deck }),
        ("Key lock".into(), Action::KeyLock { deck }),
        ("Loop in".into(), Action::LoopIn { deck }),
        ("Loop out".into(), Action::LoopOut { deck }),
        ("Reloop".into(), Action::Reloop { deck }),
        ("Tempo fader".into(), Action::Tempo { deck }),
        ("Jog".into(), Action::Jog { deck }),
        ("Jog touch".into(), Action::JogTouch { deck }),
        ("Volume".into(), Action::Volume { deck }),
        ("Gain".into(), Action::Gain { deck }),
        ("EQ high".into(), Action::EqHigh { deck }),
        ("EQ mid".into(), Action::EqMid { deck }),
        ("EQ low".into(), Action::EqLow { deck }),
        ("Filter".into(), Action::Filter { deck }),
        ("PFL".into(), Action::Pfl { deck }),
        ("Load".into(), Action::LoadTrack { deck }),
        ("Crossfader".into(), Action::Crossfader),
        ("Master vol".into(), Action::MasterVolume),
        ("Browse".into(), Action::BrowseScroll),
        ("Record".into(), Action::Record),
    ];
    for i in 0..8 {
        list.push((format!("Hot cue {}", i + 1), Action::HotCue { deck, index: i }));
    }
    egui::ScrollArea::vertical().id_salt("hid_learn_actions").max_height(120.0).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            for (label, action) in list {
                let active = app.hid.learn.as_ref().is_some_and(|s| s.action == action);
                if ui
                    .add_enabled(app.hid.status.connected, egui::SelectableLabel::new(active, label))
                    .clicked()
                {
                    if active {
                        app.hid.learn = None;
                    } else {
                        app.start_hid_learn(action);
                    }
                }
            }
        });
    });
}

fn led_section(app: &mut DjCraftApp, ui: &mut Ui) {
    ui.heading("Controller feedback (LEDs)");
    ui.label(
        RichText::new(
            "LED finder: pick a state and the output report, then step through bits until the right LED lights. Only for devices that accept output reports.",
        )
        .small()
        .color(theme::DIM),
    );
    ui.horizontal(|ui| {
        if ui
            .add_enabled(app.hid.status.connected && !app.hid.testing(), egui::Button::new("LED test"))
            .on_hover_text("Light every mapped output for one second")
            .clicked()
        {
            app.hid.start_test();
        }
        if ui.small_button("Clear outputs").clicked() {
            app.hid.mapping.outputs.clear();
            app.hid_mapping_changed();
        }
    });
    if app.hid.led.is_none() {
        ui.horizontal_wrapped(|ui| {
            egui::ComboBox::from_id_salt("hid_led_state").selected_text(app.hid.led_state.label()).show_ui(
                ui,
                |ui| {
                    for s in OutputState::ALL {
                        ui.selectable_value(&mut app.hid.led_state, s, s.label());
                    }
                },
            );
            if app.hid.led_state.needs_index() {
                ui.label("Index");
                ui.add(egui::DragValue::new(&mut app.hid.led_index).range(1..=8));
            }
            ui.label("Report id");
            ui.add(egui::DragValue::new(&mut app.hid.led_report).range(0..=255));
            ui.label("Length");
            ui.add(egui::DragValue::new(&mut app.hid.led_length).range(1..=256));
            ui.checkbox(&mut app.hid.led_feature, "Feature report");
            if ui.add_enabled(app.hid.status.connected, egui::Button::new("Start finder")).clicked() {
                app.start_led_finder();
            }
        });
        return;
    }
    let mut action = None;
    if let Some(led) = &app.hid.led {
        let (byte, bit) = led.finder.candidate();
        ui.label(
            RichText::new(format!(
                "Lighting byte {byte}, bit {bit} for “{}”. Is the LED on?",
                led.state.label()
            ))
            .color(theme::YELLOW),
        );
        ui.horizontal(|ui| {
            if ui.button("◀ Previous").clicked() {
                action = Some(0);
            }
            if ui.button("Next ▶").clicked() {
                action = Some(1);
            }
            if ui.button("Next byte ⏭").clicked() {
                action = Some(2);
            }
            if ui.button("Yes, bind it").clicked() {
                action = Some(3);
            }
            if ui.button("Stop").clicked() {
                action = Some(4);
            }
        });
    }
    if let Some(a) = action {
        if let Some(led) = &mut app.hid.led {
            match a {
                0 => led.finder.prev(),
                1 => led.finder.next(),
                2 => led.finder.next_byte(),
                _ => {}
            }
        }
        match a {
            3 => app.hid_led_accept(),
            4 => {
                app.hid_led_dark();
                app.hid.led = None;
            }
            _ => app.hid_led_show(),
        }
    }
}

fn bindings(app: &mut DjCraftApp, ui: &mut Ui) {
    ui.collapsing("Current bindings", |ui| {
        egui::ScrollArea::vertical().id_salt("hid_bindings").max_height(220.0).show(ui, |ui| {
            let mut remove_in = None;
            let mut changed = false;
            for (i, c) in app.hid.mapping.inputs.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "{}byte {:<3} bit {} ×{:<2} {:?}{}",
                            c.report.map(|r| format!("id {r} ")).unwrap_or_default(),
                            c.byte,
                            c.bit,
                            c.width(),
                            c.kind,
                            if c.shift == Some(true) { " [shift]" } else { "" }
                        ))
                        .monospace()
                        .small(),
                    );
                    ui.label(RichText::new(c.parsed().label()).small());
                    if c.kind == InputKind::Button && ui.checkbox(&mut c.invert, "inverted").changed() {
                        changed = true;
                    }
                    if c.kind == InputKind::Jog {
                        let mut t = c.ticks_per_rev.unwrap_or(360);
                        ui.label("steps/turn");
                        if ui.add(egui::DragValue::new(&mut t).range(1..=65535)).changed() {
                            c.ticks_per_rev = Some(t);
                            changed = true;
                        }
                    }
                    if ui.small_button("✕").clicked() {
                        remove_in = Some(i);
                    }
                });
            }
            if let Some(i) = remove_in {
                app.hid.mapping.inputs.remove(i);
                changed = true;
            }
            let mut remove_out = None;
            for (i, o) in app.hid.mapping.outputs.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("out id {} byte {} bit {}", o.report, o.byte, o.bit))
                            .monospace()
                            .small(),
                    );
                    ui.label(RichText::new(o.state.label()).small());
                    if ui.small_button("✕").clicked() {
                        remove_out = Some(i);
                    }
                });
            }
            if let Some(i) = remove_out {
                app.hid.mapping.outputs.remove(i);
                changed = true;
            }
            if changed {
                app.hid_mapping_changed();
            }
        });
    });
}
