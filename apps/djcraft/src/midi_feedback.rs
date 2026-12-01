//! Controller feedback (LEDs, meters): snapshot building, output connection and
//! the "learn output" / "LED test" helpers used by the MIDI window.

use crate::app::DjCraftApp;
use djcraft_midi::{
    ControlKind, DeckSnapshot, FeedbackEngine, FeedbackSnapshot, Mapping, MidiOut, OutputMap, OutputState,
};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

/// How long the "LED test" keeps every output lit.
const LED_TEST: Duration = Duration::from_secs(1);

/// Runtime state of MIDI feedback (lives in `MidiState`).
pub struct FeedbackRuntime {
    pub out: Option<MidiOut>,
    pub engine: FeedbackEngine,
    pub error: Option<String>,
    pub devices: Vec<String>,
    /// State being learned (waiting for the user to press a control).
    pub learn: Option<OutputState>,
    /// 1-based index used when learning indexed states.
    pub learn_index: usize,
    test_until: Option<Instant>,
    cue_held: [bool; 8],
    start: Instant,
    /// Mapping whose init/shutdown messages were sent on the open connection.
    sent_mapping: Option<Mapping>,
}

impl Default for FeedbackRuntime {
    fn default() -> Self {
        Self {
            out: None,
            engine: FeedbackEngine::default(),
            error: None,
            devices: djcraft_midi::list_outputs(),
            learn: None,
            learn_index: 1,
            test_until: None,
            cue_held: [false; 8],
            start: Instant::now(),
            sent_mapping: None,
        }
    }
}

impl FeedbackRuntime {
    /// Track cue button state (needed for the preview blink).
    pub fn observe(&mut self, ev: &djcraft_midi::ControlEvent) {
        if let djcraft_midi::Action::Cue { deck } = ev.action {
            if let Some(h) = self.cue_held.get_mut(deck) {
                *h = ev.pressed;
            }
        }
    }

    /// Start the 1 second LED test.
    pub fn start_test(&mut self) {
        self.test_until = Some(Instant::now() + LED_TEST);
        self.engine.set_test(true);
    }

    pub fn testing(&self) -> bool {
        self.test_until.is_some()
    }

    fn disconnect(&mut self) {
        if let (Some(out), Some(m)) = (&self.out, &self.sent_mapping) {
            out.send_all(&FeedbackEngine::all_off_messages(m));
        }
        self.out = None;
        self.sent_mapping = None;
    }

    /// Switch everything off and close the port (on exit).
    pub fn shutdown(&mut self) {
        self.disconnect();
    }
}

impl DjCraftApp {
    /// Output port to use: explicit setting, or the one matching the input device.
    /// An empty string disables feedback.
    pub fn midi_output_target(&self) -> Option<String> {
        match &self.config.midi_output_device {
            Some(s) if s.is_empty() => None,
            Some(s) => Some(s.clone()),
            None => {
                let input = self.config.midi_device.as_deref()?;
                let names = &self.midi.feedback.devices;
                // Prefer the output whose name equals the real input port name.
                let name = self.midi.conn.as_ref().map(|c| c.name.as_str()).unwrap_or(input);
                djcraft_midi::output::match_port(names, name)
                    .or_else(|| djcraft_midi::output::match_port(names, input))
                    .and_then(|i| names.get(i).cloned())
            }
        }
    }

    /// (Re)open the MIDI output and send the init messages.
    pub fn connect_midi_output(&mut self) {
        let fb = &mut self.midi.feedback;
        fb.disconnect();
        fb.error = None;
        fb.devices = djcraft_midi::list_outputs();
        let Some(name) = self.midi_output_target() else {
            return;
        };
        let fb = &mut self.midi.feedback;
        match MidiOut::open(&name) {
            Ok(o) => {
                log::info!("MIDI output connected: {}", o.name);
                o.send_all(&FeedbackEngine::init_messages(&self.midi.mapping));
                fb.out = Some(o);
                fb.sent_mapping = Some(self.midi.mapping.clone());
                fb.engine.set_outputs(&self.midi.mapping.outputs);
            }
            Err(e) => fb.error = Some(e.to_string()),
        }
    }

    fn feedback_snapshot(&self) -> FeedbackSnapshot {
        let shared = self.engine.shared();
        let sr = self.sample_rate() as f64;
        let decks = shared
            .decks
            .iter()
            .enumerate()
            .map(|(i, st)| {
                let playing = st.playing.load(Ordering::Relaxed);
                let loaded = st.loaded.load(Ordering::Relaxed);
                let pos = st.position.get();
                let ui = self.decks.get(i);
                let mut hot = [false; 8];
                for (h, c) in hot.iter_mut().zip(st.hot_cues.iter()) {
                    *h = !c.get().is_nan();
                }
                let mut fx = [false; 3];
                if let Some(ui) = ui {
                    for (f, u) in fx.iter_mut().zip(ui.fx.iter()) {
                        *f = u.enabled;
                    }
                }
                DeckSnapshot {
                    loaded,
                    playing,
                    at_cue: loaded && !playing && (pos - st.cue.get()).abs() < 0.02 * sr,
                    cue_preview: playing && self.midi.feedback.cue_held.get(i).copied().unwrap_or(false),
                    synced: st.synced.load(Ordering::Relaxed),
                    master: st.master.load(Ordering::Relaxed),
                    keylock: st.keylock.load(Ordering::Relaxed),
                    slip: st.slip.load(Ordering::Relaxed),
                    quantize: st.quantize.load(Ordering::Relaxed),
                    pfl: st.pfl.load(Ordering::Relaxed),
                    loop_active: st.loop_active.load(Ordering::Relaxed),
                    hot_cues: hot,
                    fx_enabled: fx,
                    remaining_secs: if loaded {
                        ((st.frames.get() - pos) / sr).max(0.0)
                    } else {
                        f64::INFINITY
                    },
                    beat_phase: st.beat_phase.get(),
                    level: st.peak_l.get().max(st.peak_r.get()),
                }
            })
            .collect();
        FeedbackSnapshot {
            decks,
            master_level: shared.master_peak_l.get().max(shared.master_peak_r.get()),
            recording: shared.recording.load(Ordering::Relaxed),
            pads_playing: shared.pads.iter().map(|p| p.playing.load(Ordering::Relaxed)).collect(),
            shift: self.midi.dispatcher.shift(),
        }
    }

    /// Run once per frame: keep the output in sync with the application state.
    pub fn update_midi_feedback(&mut self) {
        if self.midi.feedback.out.is_none() {
            return;
        }
        if self.midi.feedback.engine.outputs() != self.midi.mapping.outputs.as_slice() {
            self.midi.feedback.engine.set_outputs(&self.midi.mapping.outputs);
        }
        if let Some(t) = self.midi.feedback.test_until {
            if Instant::now() >= t {
                self.midi.feedback.test_until = None;
                self.midi.feedback.engine.set_test(false);
            }
        }
        let snap = self.feedback_snapshot();
        let fb = &mut self.midi.feedback;
        let now = fb.start.elapsed().as_secs_f64();
        let msgs = fb.engine.update(&snap, now);
        if let Some(out) = &fb.out {
            out.send_all(&msgs);
        }
    }

    /// Complete an output-learn: bind the learned state to the control just pressed.
    pub fn learn_output(&mut self, kind: ControlKind, channel: u8, number: u8) {
        let Some(state) = self.midi.feedback.learn.take() else {
            return;
        };
        let deck = state.needs_deck().then_some(self.midi.learn_deck + 1);
        let index = state.needs_index().then_some(self.midi.feedback.learn_index.max(1));
        if kind == ControlKind::PitchBend {
            return;
        }
        let mut out = OutputMap::new(state, kind, channel, number, deck, index);
        if state.is_level() {
            out.max = Some(127);
        }
        self.midi.mapping.bind_output(out);
        self.set_status(format!("Learned output: {}", state.label()));
    }

    /// Switch LEDs off (called on exit).
    pub fn shutdown_midi_feedback(&mut self) {
        self.midi.feedback.shutdown();
    }
}

/// "Controller feedback" section of the MIDI window.
pub fn output_ui(app: &mut DjCraftApp, ui: &mut egui::Ui) {
    use crate::ui::theme;
    use egui::RichText;
    ui.heading("Controller feedback (LEDs)");
    ui.horizontal(|ui| {
        ui.label("Output");
        let current = match &app.config.midi_output_device {
            None => "Auto (same as input)".to_string(),
            Some(s) if s.is_empty() => "Off".to_string(),
            Some(s) => s.clone(),
        };
        let mut chosen: Option<serde_json::Value> = None;
        egui::ComboBox::from_id_salt("midi_out_dev").selected_text(current).width(260.0).show_ui(ui, |ui| {
            if ui.selectable_label(app.config.midi_output_device.is_none(), "Auto (same as input)").clicked()
            {
                chosen = Some(serde_json::json!({"mode": "auto"}));
            }
            if ui.selectable_label(app.config.midi_output_device.as_deref() == Some(""), "Off").clicked() {
                chosen = Some(serde_json::json!({"mode": "off"}));
            }
            for d in &app.midi.feedback.devices {
                if ui
                    .selectable_label(app.config.midi_output_device.as_deref() == Some(d.as_str()), d)
                    .clicked()
                {
                    chosen = Some(serde_json::json!({"mode": "device", "name": d}));
                }
            }
        });
        if ui.button("⟳").on_hover_text("Refresh output list").clicked() {
            app.run("midi.output_devices.refresh", serde_json::json!({}));
        }
        if let Some(p) = chosen {
            app.run("midi.output_device.set", p);
        }
        match (&app.midi.feedback.out, &app.midi.feedback.error) {
            (Some(o), _) => {
                ui.label(RichText::new(format!("Connected: {}", o.name)).color(theme::tokens().good))
            }
            (None, Some(e)) => ui.label(RichText::new(e).color(theme::tokens().bad)),
            _ => ui.label(RichText::new("Not connected").color(theme::tokens().dim)),
        };
    });
    ui.horizontal(|ui| {
        let connected = app.midi.feedback.out.is_some();
        if ui
            .add_enabled(connected && !app.midi.feedback.testing(), egui::Button::new("LED test"))
            .on_hover_text("Light every mapped output for one second")
            .clicked()
        {
            app.run("midi.output.test", serde_json::json!({}));
        }
        ui.label(
            RichText::new(format!("{} mapped outputs", app.midi.mapping.outputs.len()))
                .small()
                .color(theme::tokens().dim),
        );
        if ui.small_button("Clear outputs").clicked() {
            app.run("midi.outputs.clear", serde_json::json!({}));
        }
    });
    ui.label(
        RichText::new("Learn output: pick a state, then press the control whose LED should show it.")
            .small()
            .color(theme::tokens().dim),
    );
    ui.horizontal_wrapped(|ui| {
        for state in OutputState::ALL {
            let active = app.midi.feedback.learn == Some(state);
            let label = match (state.needs_deck(), state.needs_index()) {
                (true, true) => {
                    format!("{} · deck {}", state.label(), crate::app::deck_letter(app.midi.learn_deck))
                }
                (true, false) => {
                    format!("{} · {}", state.label(), crate::app::deck_letter(app.midi.learn_deck))
                }
                _ => state.label().to_string(),
            };
            if ui.selectable_label(active, label).clicked() {
                if active {
                    app.run("midi.learn.cancel", serde_json::json!({}));
                } else {
                    let id = crate::window_commands::output_state_id(state);
                    app.run("midi.output.learn", serde_json::json!({"state": id}));
                }
            }
        }
    });
    if let Some(state) = app.midi.feedback.learn {
        ui.horizontal(|ui| {
            if state.needs_index() {
                ui.label("Index");
                let mut index = app.midi.feedback.learn_index;
                if ui.add(egui::DragValue::new(&mut index).range(1..=8)).changed() {
                    let id = crate::window_commands::output_state_id(state);
                    app.run("midi.output.learn", serde_json::json!({"state": id, "index": index}));
                }
            }
            ui.label(RichText::new("Waiting for a control…").color(theme::tokens().warn));
            if ui.button("Cancel").clicked() {
                app.run("midi.learn.cancel", serde_json::json!({}));
            }
        });
    }
    ui.label(
        RichText::new("The deck is the one selected under MIDI learn below.")
            .small()
            .color(theme::tokens().dim),
    );
}
