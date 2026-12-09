//! HID tab of the controller window: device picker, live report view, learn and LED finder.
//!
//! Drawing only: every change goes through a registered `hid.*` command
//! (`djcraft_session::commands`), so the tab can do nothing automation cannot; the state is
//! `session.hid`.

use super::theme;
use crate::app::{action_to_fields, deck_letter, DjCraftApp};
use djcraft_hid::mapping::InputKind;
use djcraft_i18n::{msg, tr, trf};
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
/// The MIDI / HID tabs; returns the first one (the window's first control, which takes focus
/// when the window opens).
pub fn tab_bar(app: &mut DjCraftApp, ui: &mut Ui) -> egui::Response {
    let first = ui.horizontal(|ui| {
        let midi = ui.selectable_label(!app.hid_ui.tab, tr("MIDI"));
        super::a11y::toggle(&midi, tr("MIDI controllers tab"), !app.hid_ui.tab);
        if midi.clicked() {
            app.hid_ui.tab = false;
        }
        let hid = ui.selectable_label(app.hid_ui.tab, tr("HID"));
        super::a11y::toggle(&hid, tr("HID controllers tab"), app.hid_ui.tab);
        if hid.clicked() {
            app.hid_ui.tab = true;
            if app.hid.devices.is_empty() {
                call(app, "hid.devices", json!({}));
            }
        }
        midi
    });
    ui.separator();
    first.inner
}

fn kind_hint(action: Action) -> &'static str {
    match djcraft_session::hid::learn_kind(action) {
        djcraft_hid::learn::LearnKind::Button => tr("Press and release the button."),
        djcraft_hid::learn::LearnKind::Absolute => tr("Move the fader or knob through its whole range."),
        djcraft_hid::learn::LearnKind::Relative => tr("Turn the encoder a few clicks in one direction."),
        djcraft_hid::learn::LearnKind::Jog => tr("Spin the jog wheel several full turns."),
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
        ui.label(tr("Device"));
        let current = app
            .hid
            .status
            .device
            .as_ref()
            .map(|d| d.label())
            .unwrap_or_else(|| tr("Pick a device").to_string());
        let mut picked = None;
        let current_name = current.clone();
        let combo_a11y = egui::ComboBox::from_id_salt("hid_dev")
            .selected_text(current)
            .width(theme::tokens().field_lg + 2.0 * theme::tokens().space_lg)
            .show_ui(ui, |ui| {
                for d in &app.hid.devices {
                    let sel = app.hid.status.device.as_ref().is_some_and(|c| c.path == d.path);
                    if ui.selectable_label(sel, d.label()).clicked() {
                        picked = Some(d.path.clone());
                    }
                }
            });
        super::a11y::combo(&combo_a11y.response, tr("HID device"), &current_name);
        if let Some(path) = picked {
            call(app, "hid.open", json!({"device": path}));
        }
        if ui.button("⟳").on_hover_text(tr("Refresh device list")).clicked() {
            call(app, "hid.devices", json!({}));
        }
        if app.hid.status.connected && ui.button(tr("Disconnect")).clicked() {
            call(app, "hid.close", json!({}));
        }
    });
    let h = &app.hid;
    let line = if let Some(e) = &h.backend_error {
        RichText::new(msg(e)).color(tk.bad)
    } else if let (true, Some(d)) = (h.status.connected, &h.status.device) {
        RichText::new(if h.status.dropped > 0 {
            trf!(
                "Connected: {device} · {received} reports · {dropped} dropped",
                device = d.label(),
                received = h.status.received,
                dropped = h.status.dropped
            )
        } else {
            trf!("Connected: {device} · {received} reports", device = d.label(), received = h.status.received)
        })
        .color(tk.good)
    } else if let Some(e) = &h.status.error {
        RichText::new(msg(e)).color(tk.bad)
    } else if h.status.generation > 0 || !h.mapping.inputs.is_empty() || h.mapping_path.is_some() {
        RichText::new(tr("Waiting for the device to be plugged in…")).color(tk.warn)
    } else {
        RichText::new(tr("Not connected")).color(tk.dim)
    };
    ui.label(line);
    if app.hid.status.connected
        && !app.hid.mapping.device.matches(app.hid.status.device.as_ref().unwrap_or(&Default::default()))
    {
        ui.label(
            RichText::new(tr("The mapping is for another device; its controls are not active."))
                .color(tk.warn),
        );
    }
}

fn mapping_row(app: &mut DjCraftApp, ui: &mut Ui) {
    let tk = theme::tokens();
    ui.horizontal(|ui| {
        ui.label(RichText::new(trf!("Mapping: {name}", name = app.hid.mapping.name)).strong());
        ui.label(
            RichText::new(trf!(
                "{controls} controls · {outputs} outputs",
                controls = app.hid.mapping.inputs.len(),
                outputs = app.hid.mapping.outputs.len()
            ))
            .small()
            .color(tk.dim),
        );
    });
    ui.horizontal(|ui| {
        if ui.button(tr("Save")).on_hover_text(tr("Saved next to the MIDI mappings as *.hid.toml and loaded automatically when the device is found")).clicked() {
            if let Some(v) = call(app, "hid.mapping.save", json!({})) {
                app.hid_ui.message = Some(match v["path"].as_str() {
                    Some(path) => trf!("Saved {path}", path = path),
                    None => tr("Saved the mapping").to_string(),
                });
            }
        }
        if ui.button(tr("Load…")).clicked() {
            if let Some(p) = rfd::FileDialog::new().add_filter("TOML", &["toml"]).pick_file() {
                call(app, "hid.mapping.load", json!({"path": p}));
            }
        }
        if ui.button(tr("Export…")).clicked() {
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
            let combo_a11y = egui::ComboBox::from_id_salt("hid_saved").selected_text(tr("Saved mappings")).show_ui(ui, |ui| {
                for (p, name) in saved {
                    if ui.selectable_label(app.hid.mapping_path.as_ref() == Some(&p), &name).clicked() {
                        call(app, "hid.mapping.load", json!({"path": p}));
                    }
                }
            });
            super::a11y::combo(&combo_a11y.response, tr("Saved mappings"), "");
        }
        let mut enabled = app.config.hid_enabled;
        if ui.checkbox(&mut enabled, tr("Enable HID")).changed() {
            call(app, "hid.enable", json!({"on": enabled}));
        }
    });
    if let Some(m) = app.hid_ui.message.as_ref().or(app.hid.message.as_ref()) {
        ui.label(RichText::new(m).small().color(tk.warn));
    }
}

fn live_view(app: &mut DjCraftApp, ui: &mut Ui) {
    ui.heading(tr("Input reports"));
    ui.label(
        RichText::new(
            tr("Live bytes of the device's reports. Bits that just changed are highlighted: move a control and watch which one lights up."),
        )
        .small()
        .color(theme::tokens().dim),
    );
    let streams = app.hid.monitor.streams();
    if streams.is_empty() {
        ui.label(
            RichText::new(tr("No reports yet: move a control on the device.")).color(theme::tokens().dim),
        );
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
        ui.checkbox(&mut app.hid_ui.follow_latest, tr("Follow latest report"));
        for (i, (k, n)) in streams.iter().enumerate() {
            let label = trf!(
                "id/first byte {id} · {bytes} bytes · {reports} reports",
                id = format!("{:02X}", k.first),
                bytes = k.len,
                reports = n
            );
            if ui.selectable_label(app.hid_ui.stream == i, label).clicked() {
                app.hid_ui.stream = i;
                app.hid_ui.follow_latest = false;
            }
        }
    });
    let now = app.hid.monitor_now();
    let stream = app.hid_ui.stream;
    let bytes = app.hid.monitor.bytes(stream).to_vec();
    egui::ScrollArea::vertical().id_salt("hid_bytes").max_height(0.75 * theme::tokens().list_h).show(
        ui,
        |ui| {
            ui.horizontal_wrapped(|ui| {
                for (i, b) in bytes.iter().enumerate() {
                    let recent = app.hid.monitor.recent_bits(stream, i, now);
                    ui.vertical(|ui| {
                        ui.set_width(theme::tokens().col_md - theme::tokens().space_xs);
                        let text = RichText::new(format!("{i:>3} {b:02X}")).monospace().small();
                        ui.label(if recent != 0 {
                            text.color(theme::tokens().warn).strong()
                        } else {
                            text.color(theme::tokens().text)
                        });
                        let (rect, resp) = ui.allocate_exact_size(
                            egui::vec2(
                                theme::tokens().col_md - theme::tokens().space_sm,
                                2.0 * theme::tokens().space_sm,
                            ),
                            Sense::hover(),
                        );
                        for bit in 0..8u8 {
                            let on = b >> (7 - bit) & 1 == 1;
                            let hot = recent >> (7 - bit) & 1 == 1;
                            let r = egui::Rect::from_min_size(
                                rect.min + egui::vec2(f32::from(bit) * 7.0, 0.0),
                                egui::vec2(theme::tokens().space_md, 2.0 * theme::tokens().space_sm),
                            );
                            let fill: egui::Color32 =
                                if on { theme::tokens().accent } else { theme::tokens().panel_light };
                            ui.painter().rect_filled(r, 1.0, fill);
                            if hot {
                                ui.painter().rect_stroke(
                                    r,
                                    1.0,
                                    Stroke::new(0.75 * theme::tokens().stroke_medium, theme::tokens().warn),
                                    egui::StrokeKind::Outside,
                                );
                            }
                        }
                        resp.on_hover_text(trf!(
                            "byte {i}: {hex} = {bits} (bit 7 on the left)",
                            i = i,
                            hex = format!("{b:#04x}"),
                            bits = format!("{b:08b}")
                        ));
                    });
                }
            });
        },
    );
}

fn learn_section(app: &mut DjCraftApp, ui: &mut Ui) {
    ui.heading(tr("HID learn"));
    ui.label(
        RichText::new(
            tr("Pick an action, then move the control. Wiggle the other controls once first so the idle state is known."),
        )
        .small()
        .color(theme::tokens().dim),
    );
    ui.horizontal(|ui| {
        ui.label(tr("Deck"));
        for d in 0..app.visible_decks() {
            if ui.selectable_label(app.midi.learn_deck == d, deck_letter(d).to_string()).clicked() {
                app.run("midi.learn.deck", json!({"deck": d + 1}));
            }
        }
        ui.checkbox(&mut app.hid_ui.numbered, tr("Reports start with a report id"))
            .on_hover_text(tr("Tick when the first byte of every report is a report id (numbered reports)"));
    });
    if let Some(s) = &app.hid.learn {
        let hint = kind_hint(s.action);
        let label = s.action.label();
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(trf!("Learning {control}: {hint}", control = label, hint = hint))
                    .color(theme::tokens().warn),
            );
            if ui.button(tr("Cancel")).clicked() {
                call(app, "hid.learn.cancel", json!({}));
            }
        });
    }
    let deck = app.midi.learn_deck;
    let mut list: Vec<(String, Action)> = vec![
        (tr("Shift").into(), Action::Shift),
        (tr("Play").into(), Action::Play { deck }),
        (tr("Cue").into(), Action::Cue { deck }),
        (tr("Sync").into(), Action::Sync { deck }),
        (tr("Key lock").into(), Action::KeyLock { deck }),
        (tr("Loop in").into(), Action::LoopIn { deck }),
        (tr("Loop out").into(), Action::LoopOut { deck }),
        (tr("Reloop").into(), Action::Reloop { deck }),
        (tr("Tempo fader").into(), Action::Tempo { deck }),
        (tr("Jog").into(), Action::Jog { deck }),
        (tr("Jog touch").into(), Action::JogTouch { deck }),
        (tr("Volume").into(), Action::Volume { deck }),
        (tr("Gain").into(), Action::Gain { deck }),
        (tr("EQ high").into(), Action::EqHigh { deck }),
        (tr("EQ mid").into(), Action::EqMid { deck }),
        (tr("EQ low").into(), Action::EqLow { deck }),
        (tr("Filter").into(), Action::Filter { deck }),
        (tr("PFL").into(), Action::Pfl { deck }),
        (tr("Load").into(), Action::LoadTrack { deck }),
        (tr("Crossfader").into(), Action::Crossfader),
        (tr("Master vol").into(), Action::MasterVolume),
        (tr("Browse").into(), Action::BrowseScroll),
        (tr("Record").into(), Action::Record),
    ];
    for i in 0..8 {
        list.push((trf!("Hot cue {n}", n = i + 1), Action::HotCue { deck, index: i }));
    }
    egui::ScrollArea::vertical().id_salt("hid_learn_actions").max_height(0.6 * theme::tokens().list_h).show(
        ui,
        |ui| {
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
        },
    );
}

fn led_section(app: &mut DjCraftApp, ui: &mut Ui) {
    ui.heading(tr("Controller feedback (LEDs)"));
    ui.label(
        RichText::new(
            tr("LED finder: pick a state and the output report, then step through bits until the right LED lights. Only for devices that accept output reports (feature reports are not supported)."),
        )
        .small()
        .color(theme::tokens().dim),
    );
    ui.horizontal(|ui| {
        if ui
            .add_enabled(app.hid.status.connected && !app.hid.testing(), egui::Button::new(tr("LED test")))
            .on_hover_text(tr("Light every mapped output for one second"))
            .clicked()
        {
            call(app, "hid.led.test", json!({}));
        }
        if ui.small_button(tr("Clear outputs")).clicked() {
            for _ in 0..app.hid.mapping.outputs.len() {
                call(app, "hid.binding.remove", json!({"list": "output", "number": 1}));
            }
        }
    });
    if app.hid.led.is_none() {
        ui.horizontal_wrapped(|ui| {
            let form = &mut app.hid_ui;
            let combo_a11y = egui::ComboBox::from_id_salt("hid_led_state")
                .selected_text(tr(form.led_state.label()))
                .show_ui(ui, |ui| {
                    for s in OutputState::ALL {
                        ui.selectable_value(&mut form.led_state, s, tr(s.label()));
                    }
                });
            super::a11y::combo(&combo_a11y.response, tr("LED state"), tr(form.led_state.label()));
            if form.led_state.needs_index() {
                ui.label(tr("Index"));
                let r = ui.add(egui::DragValue::new(&mut form.led_index).range(1..=8));
                super::a11y::name(&r, tr("Index"));
            }
            ui.label(tr("Report id"));
            let r = ui.add(egui::DragValue::new(&mut form.led_report).range(0..=255));
            super::a11y::name(&r, tr("Report id"));
            ui.label(tr("Length"));
            let r = ui.add(egui::DragValue::new(&mut form.led_length).range(1..=256));
            super::a11y::name(&r, tr("Length"));
            if ui.add_enabled(app.hid.status.connected, egui::Button::new(tr("Start finder"))).clicked() {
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
            RichText::new(trf!(
                "Lighting byte {byte}, bit {bit} for “{state}”. Is the LED on?",
                byte = byte,
                bit = bit,
                state = tr(led.state.label())
            ))
            .color(theme::tokens().warn),
        );
        ui.horizontal(|ui| {
            if ui.button(tr("◀ Previous")).clicked() {
                step = Some("hid.led.step previous");
            }
            if ui.button(tr("Next ▶")).clicked() {
                step = Some("hid.led.step next");
            }
            if ui.button(tr("Next byte ⏭")).clicked() {
                step = Some("hid.led.step next_byte");
            }
            if ui.button(tr("Yes, bind it")).clicked() {
                step = Some("hid.led.accept");
            }
            if ui.button(tr("Stop")).clicked() {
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
    ui.collapsing(tr("Current bindings"), |ui| {
        egui::ScrollArea::vertical().id_salt("hid_bindings").max_height(1.1 * theme::tokens().list_h).show(
            ui,
            |ui| {
                let mut remove: Option<(&str, usize)> = None;
                let mut set: Option<(usize, Value)> = None;
                for (i, c) in app.hid.mapping.inputs.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(
                                [
                                    c.report.map(|r| trf!("id {id}", id = r)).unwrap_or_default(),
                                    trf!(
                                        "byte {byte} bit {bit} ×{width} {kind}",
                                        byte = format!("{:<3}", c.byte),
                                        bit = c.bit,
                                        width = format!("{:<2}", c.width()),
                                        kind = format!("{:?}", c.kind)
                                    ),
                                    if c.shift == Some(true) {
                                        tr("[shift]").to_string()
                                    } else {
                                        String::new()
                                    },
                                ]
                                .iter()
                                .filter(|s| !s.is_empty())
                                .cloned()
                                .collect::<Vec<_>>()
                                .join(" "),
                            )
                            .monospace()
                            .small(),
                        );
                        ui.label(RichText::new(c.parsed().label()).small());
                        let mut invert = c.invert;
                        if c.kind == InputKind::Button && ui.checkbox(&mut invert, tr("inverted")).changed() {
                            set = Some((i, json!({"invert": invert})));
                        }
                        if c.kind == InputKind::Jog {
                            let mut t = c.ticks_per_rev.unwrap_or(360);
                            ui.label(tr("steps/turn"));
                            let r = ui.add(egui::DragValue::new(&mut t).range(1..=65535));
                            super::a11y::name(&r, &trf!("Steps per turn, input {n}", n = i + 1));
                            if r.changed() {
                                set = Some((i, json!({"steps_per_turn": t})));
                            }
                        }
                        let r = ui.small_button("✕");
                        super::a11y::button(
                            &r,
                            &trf!("Remove input {n}: {action}", n = i + 1, action = c.parsed().label()),
                        );
                        if r.clicked() {
                            remove = Some(("input", i));
                        }
                    });
                }
                for (i, o) in app.hid.mapping.outputs.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(trf!(
                                "out id {id} byte {byte} bit {bit}",
                                id = o.report,
                                byte = o.byte,
                                bit = o.bit
                            ))
                            .monospace()
                            .small(),
                        );
                        ui.label(RichText::new(tr(o.state.label())).small());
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
            },
        );
    });
}
