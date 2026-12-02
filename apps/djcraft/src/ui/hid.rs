//! HID tab of the controller window: device picker, live report view, learn and LED finder.
//!
//! Drawing only: every change goes through a registered `hid.*` command
//! (`djcraft_session::commands`), so the tab can do nothing automation cannot; the state is
//! `session.hid`.

use super::theme;
use crate::app::{action_to_fields, deck_letter, DjCraftApp};
use djcraft_hid::mapping::InputKind;
use djcraft_midi::{Action, OutputState};
use djcraft_session::hid::STATE_NAMES;
use egui::{RichText, Sense, Stroke, Ui};
use serde_json::{json, Value};

/// Window-only state of the HID tab.
pub struct HidUi {
    /// The controller window shows the HID tab.
    pub tab: bool,
    /// The live view follows the stream that received the latest report.
    pub follow_latest: bool,
    /// Stream shown in the live view.
    pub stream: usize,
    /// LED finder form: output report id.
    pub led_report: u8,
    /// LED finder form: report length.
    pub led_length: usize,
    /// LED finder form: state to bind.
    pub led_state: OutputState,
    /// LED finder form: hot cue, FX slot or pad number.
    pub led_index: usize,
    /// Learn form: reports start with a report id (sent with `hid.learn.start`).
    pub numbered: bool,
    /// What the last refused or finished command said (the session's own message is separate).
    pub message: Option<String>,
}

impl Default for HidUi {
    fn default() -> Self {
        Self {
            tab: false,
            follow_latest: true,
            stream: 0,
            led_report: 0,
            led_length: 8,
            led_state: OutputState::Playing,
            led_index: 1,
            numbered: false,
            message: None,
        }
    }
}

/// Run a `hid.*` command; a refusal is shown in the tab.
fn call(app: &mut DjCraftApp, id: &str, params: Value) -> Option<Value> {
    match app.execute(id, &params) {
        Ok(v) => Some(v),
        Err(e) => {
            app.hid_ui.message = Some(e.to_string());
            None
        }
    }
}

/// "MIDI | HID" switch at the top of the controller window.
pub fn tab_bar(app: &mut DjCraftApp, ui: &mut Ui) {
    ui.horizontal(|ui| {
        if ui.selectable_label(!app.hid_ui.tab, "MIDI").clicked() {
            app.hid_ui.tab = false;
        }
        if ui.selectable_label(app.hid_ui.tab, "HID").clicked() {
            app.hid_ui.tab = true;
            if app.hid.devices.is_empty() {
                call(app, "hid.devices", json!({}));
            }
        }
    });
    ui.separator();
}

fn kind_hint(action: Action) -> &'static str {
    match djcraft_session::hid::learn_kind(action) {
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
    let tk = theme::tokens();
    if let Some(why) = app.hid.unsupported_reason() {
        // Never an empty list that looks like "no controller plugged in".
        ui.label(RichText::new(why).color(tk.warn));
        return;
    }
    ui.horizontal(|ui| {
        ui.label("Device");
        let current =
            app.hid.status.device.as_ref().map(|d| d.label()).unwrap_or_else(|| "Pick a device".to_string());
        let mut picked = None;
        egui::ComboBox::from_id_salt("hid_dev").selected_text(current).width(320.0).show_ui(ui, |ui| {
            for d in &app.hid.devices {
                let sel = app.hid.status.device.as_ref().is_some_and(|c| c.path == d.path);
                if ui.selectable_label(sel, d.label()).clicked() {
                    picked = Some(d.path.clone());
                }
            }
        });
        if let Some(path) = picked {
            call(app, "hid.open", json!({"device": path}));
        }
        if ui.button("⟳").on_hover_text("Refresh device list").clicked() {
            call(app, "hid.devices", json!({}));
        }
        if app.hid.status.connected && ui.button("Disconnect").clicked() {
            call(app, "hid.close", json!({}));
        }
    });
    let h = &app.hid;
    let line = if let Some(e) = &h.backend_error {
        RichText::new(e).color(tk.bad)
    } else if let (true, Some(d)) = (h.status.connected, &h.status.device) {
        RichText::new(format!(
            "Connected: {} · {} reports{}",
            d.label(),
            h.status.received,
            if h.status.dropped > 0 { format!(" · {} dropped", h.status.dropped) } else { String::new() }
        ))
        .color(tk.good)
    } else if let Some(e) = &h.status.error {
        RichText::new(e).color(tk.bad)
    } else if h.status.generation > 0 || !h.mapping.inputs.is_empty() || h.mapping_path.is_some() {
        RichText::new("Waiting for the device to be plugged in…").color(tk.warn)
    } else {
        RichText::new("Not connected").color(tk.dim)
    };
    ui.label(line);
    if app.hid.status.connected
        && !app.hid.mapping.device.matches(app.hid.status.device.as_ref().unwrap_or(&Default::default()))
    {
        ui.label(
            RichText::new("The mapping is for another device; its controls are not active.").color(tk.warn),
        );
    }
}

fn mapping_row(app: &mut DjCraftApp, ui: &mut Ui) {
    let tk = theme::tokens();
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("Mapping: {}", app.hid.mapping.name)).strong());
        ui.label(
            RichText::new(format!(
                "{} controls · {} outputs",
                app.hid.mapping.inputs.len(),
                app.hid.mapping.outputs.len()
            ))
            .small()
            .color(tk.dim),
        );
    });
    ui.horizontal(|ui| {
        if ui.button("Save").on_hover_text("Saved next to the MIDI mappings as *.hid.toml and loaded automatically when the device is found").clicked() {
            if let Some(v) = call(app, "hid.mapping.save", json!({})) {
                app.hid_ui.message = Some(format!("Saved {}", v["path"].as_str().unwrap_or("the mapping")));
            }
        }
        if ui.button("Load…").clicked() {
            if let Some(p) = rfd::FileDialog::new().add_filter("TOML", &["toml"]).pick_file() {
                call(app, "hid.mapping.load", json!({"path": p}));
            }
        }
        if ui.button("Export…").clicked() {
            if let Some(p) = rfd::FileDialog::new()
                .add_filter("TOML", &["toml"])
                .set_file_name("controller.hid.toml")
                .save_file()
            {
                call(app, "hid.mapping.save", json!({"path": p}));
            }
        }
        if !app.hid.saved.is_empty() {
            let saved: Vec<_> = app.hid.saved.iter().map(|(p, m)| (p.clone(), m.name.clone())).collect();
            egui::ComboBox::from_id_salt("hid_saved").selected_text("Saved mappings").show_ui(ui, |ui| {
                for (p, name) in saved {
                    if ui.selectable_label(app.hid.mapping_path.as_ref() == Some(&p), &name).clicked() {
                        call(app, "hid.mapping.load", json!({"path": p}));
                    }
                }
            });
        }
        let mut enabled = app.config.hid_enabled;
        if ui.checkbox(&mut enabled, "Enable HID").changed() {
            call(app, "hid.enable", json!({"on": enabled}));
        }
    });
    if let Some(m) = app.hid_ui.message.as_ref().or(app.hid.message.as_ref()) {
        ui.label(RichText::new(m).small().color(tk.warn));
    }
}

fn live_view(app: &mut DjCraftApp, ui: &mut Ui) {
    ui.heading("Input reports");
    ui.label(
        RichText::new(
            "Live bytes of the device's reports. Bits that just changed are highlighted: move a control and watch which one lights up.",
        )
        .small()
        .color(theme::tokens().dim),
    );
    let streams = app.hid.monitor.streams();
    if streams.is_empty() {
        ui.label(RichText::new("No reports yet: move a control on the device.").color(theme::tokens().dim));
        return;
    }
    if app.hid_ui.stream >= streams.len() {
        app.hid_ui.stream = 0;
    }
    if let Some(l) = app.hid.monitor.latest() {
        if app.hid_ui.follow_latest {
            app.hid_ui.stream = l;
        }
    }
    ui.horizontal(|ui| {
        ui.checkbox(&mut app.hid_ui.follow_latest, "Follow latest report");
        for (i, (k, n)) in streams.iter().enumerate() {
            let label = format!("id/first byte {:02X} · {} bytes · {} reports", k.first, k.len, n);
            if ui.selectable_label(app.hid_ui.stream == i, label).clicked() {
                app.hid_ui.stream = i;
                app.hid_ui.follow_latest = false;
            }
        }
    });
    let now = app.hid.monitor_now();
    let stream = app.hid_ui.stream;
    let bytes = app.hid.monitor.bytes(stream).to_vec();
    egui::ScrollArea::vertical().id_salt("hid_bytes").max_height(150.0).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            for (i, b) in bytes.iter().enumerate() {
                let recent = app.hid.monitor.recent_bits(stream, i, now);
                ui.vertical(|ui| {
                    ui.set_width(58.0);
                    let text = RichText::new(format!("{i:>3} {b:02X}")).monospace().small();
                    ui.label(if recent != 0 {
                        text.color(theme::tokens().warn).strong()
                    } else {
                        text.color(theme::tokens().text)
                    });
                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(56.0, 8.0), Sense::hover());
                    for bit in 0..8u8 {
                        let on = b >> (7 - bit) & 1 == 1;
                        let hot = recent >> (7 - bit) & 1 == 1;
                        let r = egui::Rect::from_min_size(
                            rect.min + egui::vec2(f32::from(bit) * 7.0, 0.0),
                            egui::vec2(6.0, 8.0),
                        );
                        let fill: egui::Color32 =
                            if on { theme::tokens().accent } else { theme::tokens().panel_light };
                        ui.painter().rect_filled(r, 1.0, fill);
                        if hot {
                            ui.painter().rect_stroke(
                                r,
                                1.0,
                                Stroke::new(1.5_f32, theme::tokens().warn),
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
        .color(theme::tokens().dim),
    );
    ui.horizontal(|ui| {
        ui.label("Deck");
        for d in 0..app.visible_decks() {
            if ui.selectable_label(app.midi.learn_deck == d, deck_letter(d).to_string()).clicked() {
                app.run("midi.learn.deck", json!({"deck": d + 1}));
            }
        }
        ui.checkbox(&mut app.hid_ui.numbered, "Reports start with a report id")
            .on_hover_text("Tick when the first byte of every report is a report id (numbered reports)");
    });
    if let Some(s) = &app.hid.learn {
        let hint = kind_hint(s.action);
        let label = s.action.label();
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("Learning {label}: {hint}")).color(theme::tokens().warn));
            if ui.button("Cancel").clicked() {
                call(app, "hid.learn.cancel", json!({}));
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
                        call(app, "hid.learn.cancel", json!({}));
                    } else {
                        let (name, deck, index, value) = action_to_fields(action);
                        let mut params = json!({"action": name, "numbered": app.hid_ui.numbered});
                        if let Some(d) = deck {
                            params["deck"] = json!(d);
                        }
                        if let Some(i) = index {
                            params["index"] = json!(i);
                        }
                        if let Some(v) = value {
                            params["value"] = json!(v);
                        }
                        call(app, "hid.learn.start", params);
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
            "LED finder: pick a state and the output report, then step through bits until the right LED lights. Only for devices that accept output reports (feature reports are not supported).",
        )
        .small()
        .color(theme::tokens().dim),
    );
    ui.horizontal(|ui| {
        if ui
            .add_enabled(app.hid.status.connected && !app.hid.testing(), egui::Button::new("LED test"))
            .on_hover_text("Light every mapped output for one second")
            .clicked()
        {
            call(app, "hid.led.test", json!({}));
        }
        if ui.small_button("Clear outputs").clicked() {
            for _ in 0..app.hid.mapping.outputs.len() {
                call(app, "hid.binding.remove", json!({"list": "output", "number": 1}));
            }
        }
    });
    if app.hid.led.is_none() {
        ui.horizontal_wrapped(|ui| {
            let form = &mut app.hid_ui;
            egui::ComboBox::from_id_salt("hid_led_state").selected_text(form.led_state.label()).show_ui(
                ui,
                |ui| {
                    for s in OutputState::ALL {
                        ui.selectable_value(&mut form.led_state, s, s.label());
                    }
                },
            );
            if form.led_state.needs_index() {
                ui.label("Index");
                ui.add(egui::DragValue::new(&mut form.led_index).range(1..=8));
            }
            ui.label("Report id");
            ui.add(egui::DragValue::new(&mut form.led_report).range(0..=255));
            ui.label("Length");
            ui.add(egui::DragValue::new(&mut form.led_length).range(1..=256));
            if ui.add_enabled(app.hid.status.connected, egui::Button::new("Start finder")).clicked() {
                let f = &app.hid_ui;
                let name = OutputState::ALL
                    .iter()
                    .position(|s| *s == f.led_state)
                    .and_then(|i| STATE_NAMES.get(i))
                    .copied()
                    .unwrap_or("playing");
                let params = json!({
                    "state": name,
                    "deck": app.midi.learn_deck + 1,
                    "index": f.led_index,
                    "report": f.led_report,
                    "length": f.led_length,
                });
                call(app, "hid.led.start", params);
            }
        });
        return;
    }
    let mut step = None;
    if let Some(led) = &app.hid.led {
        let (byte, bit) = led.finder.candidate();
        ui.label(
            RichText::new(format!(
                "Lighting byte {byte}, bit {bit} for “{}”. Is the LED on?",
                led.state.label()
            ))
            .color(theme::tokens().warn),
        );
        ui.horizontal(|ui| {
            if ui.button("◀ Previous").clicked() {
                step = Some("hid.led.step previous");
            }
            if ui.button("Next ▶").clicked() {
                step = Some("hid.led.step next");
            }
            if ui.button("Next byte ⏭").clicked() {
                step = Some("hid.led.step next_byte");
            }
            if ui.button("Yes, bind it").clicked() {
                step = Some("hid.led.accept");
            }
            if ui.button("Stop").clicked() {
                step = Some("hid.led.stop");
            }
        });
    }
    match step.and_then(|s| s.split_once(' ').map(|(id, m)| (id, Some(m))).or(Some((s, None)))) {
        Some((id, Some(m))) => {
            call(app, id, json!({"move": m}));
        }
        Some((id, None)) => {
            call(app, id, json!({}));
        }
        None => {}
    }
}

fn bindings(app: &mut DjCraftApp, ui: &mut Ui) {
    ui.collapsing("Current bindings", |ui| {
        egui::ScrollArea::vertical().id_salt("hid_bindings").max_height(220.0).show(ui, |ui| {
            let mut remove: Option<(&str, usize)> = None;
            let mut set: Option<(usize, Value)> = None;
            for (i, c) in app.hid.mapping.inputs.iter().enumerate() {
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
                    let mut invert = c.invert;
                    if c.kind == InputKind::Button && ui.checkbox(&mut invert, "inverted").changed() {
                        set = Some((i, json!({"invert": invert})));
                    }
                    if c.kind == InputKind::Jog {
                        let mut t = c.ticks_per_rev.unwrap_or(360);
                        ui.label("steps/turn");
                        if ui.add(egui::DragValue::new(&mut t).range(1..=65535)).changed() {
                            set = Some((i, json!({"steps_per_turn": t})));
                        }
                    }
                    if ui.small_button("✕").clicked() {
                        remove = Some(("input", i));
                    }
                });
            }
            for (i, o) in app.hid.mapping.outputs.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("out id {} byte {} bit {}", o.report, o.byte, o.bit))
                            .monospace()
                            .small(),
                    );
                    ui.label(RichText::new(o.state.label()).small());
                    if ui.small_button("✕").clicked() {
                        remove = Some(("output", i));
                    }
                });
            }
            if let Some((i, mut params)) = set {
                params["number"] = json!(i + 1);
                call(app, "hid.binding.set", params);
            }
            if let Some((list, i)) = remove {
                call(app, "hid.binding.remove", json!({"list": list, "number": i + 1}));
            }
        });
    });
}
