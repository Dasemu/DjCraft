//! HID controllers: connection, polling next to MIDI, feedback, learn and mapping files.
//!
//! The pure parts (decoder, feedback assembly, field detection) live in `djcraft-hid`; this
//! module only wires them to the application: events go to `handle_control` like MIDI events,
//! feedback comes from the same snapshot as MIDI feedback.

use crate::app::DjCraftApp;
use djcraft_hid::backend::{DeviceInfo, HidBackend};
use djcraft_hid::hidapi_backend::HidApiBackend;
use djcraft_hid::learn::{InputLearner, LearnKind, LedFinder, ReportMonitor};
use djcraft_hid::manager::{HidStatus, ManagerOptions};
use djcraft_hid::{Decoder, DeviceMatch, HidFeedback, HidManager, HidMapping};
use djcraft_midi::{Action, OutputState};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How often to look for a device that a saved mapping matches while none is connected.
const AUTO_SCAN: Duration = Duration::from_secs(3);
/// How long the LED test keeps every bound output lit.
const LED_TEST: Duration = Duration::from_secs(1);
/// Most reports handled per frame (the rest wait for the next frame).
const MAX_REPORTS_PER_FRAME: usize = 512;

/// A running "learn this control" session.
pub struct LearnSession {
    pub learner: InputLearner,
    pub action: Action,
}

/// A running "find the LED" session.
pub struct LedSession {
    pub finder: LedFinder,
    pub state: OutputState,
    pub index: usize,
}

/// Runtime state of HID support (lives in `DjCraftApp`).
pub struct HidState {
    backend: Option<Arc<dyn HidBackend>>,
    pub backend_error: Option<String>,
    pub devices: Vec<DeviceInfo>,
    pub manager: Option<HidManager>,
    pub mapping: HidMapping,
    pub mapping_path: Option<PathBuf>,
    /// Mappings found in the mappings folder.
    pub saved: Vec<(PathBuf, HidMapping)>,
    pub decoder: Decoder,
    pub feedback: HidFeedback,
    pub status: HidStatus,
    generation_seen: u64,
    pub monitor: ReportMonitor,
    pub stream: usize,
    /// First byte of each report is a report id (learn setting).
    pub numbered: bool,
    pub learn: Option<LearnSession>,
    pub led: Option<LedSession>,
    pub led_report: u8,
    pub led_length: usize,
    pub led_feature: bool,
    pub led_state: OutputState,
    pub led_index: usize,
    pub message: Option<String>,
    /// Controller window shows the HID tab.
    pub tab: bool,
    /// Live view follows the stream that received the latest report.
    pub follow_latest: bool,
    pub activity: Instant,
    start: Instant,
    last_scan: Instant,
    test_until: Option<Instant>,
}

impl HidState {
    pub fn new() -> Self {
        let now = Instant::now();
        Self {
            backend: None,
            backend_error: None,
            devices: Vec::new(),
            manager: None,
            mapping: HidMapping::default(),
            mapping_path: None,
            saved: Vec::new(),
            decoder: Decoder::default(),
            feedback: HidFeedback::default(),
            status: HidStatus::default(),
            generation_seen: 0,
            monitor: ReportMonitor::new(),
            stream: 0,
            numbered: false,
            learn: None,
            led: None,
            led_report: 0,
            led_length: 8,
            led_feature: false,
            led_state: OutputState::Playing,
            led_index: 1,
            message: None,
            tab: false,
            follow_latest: true,
            activity: now - Duration::from_secs(60),
            start: now,
            last_scan: now,
            test_until: None,
        }
    }

    fn now(&self) -> f64 {
        self.start.elapsed().as_secs_f64()
    }

    /// The connected device is the one the active mapping is for.
    pub fn dispatching(&self) -> bool {
        self.status.connected
            && !self.mapping.inputs.is_empty()
            && self.status.device.as_ref().is_some_and(|d| self.mapping.device.matches(d))
    }

    /// Clock the monitor uses (seconds since start).
    pub fn monitor_now(&self) -> f64 {
        self.now()
    }

    pub fn testing(&self) -> bool {
        self.test_until.is_some()
    }

    pub fn start_test(&mut self) {
        self.test_until = Some(Instant::now() + LED_TEST);
        self.feedback.set_test(true);
    }
}

/// File name for a mapping called `name`.
fn file_stem(name: &str) -> String {
    let s: String =
        name.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    let s = s.trim_matches('-').to_string();
    if s.is_empty() {
        "controller".into()
    } else {
        s
    }
}

/// How the learn flow should interpret an action.
pub fn learn_kind(action: Action) -> LearnKind {
    if matches!(action, Action::Jog { .. }) {
        LearnKind::Jog
    } else if action == Action::BrowseScroll {
        LearnKind::Relative
    } else if action.is_continuous() {
        LearnKind::Absolute
    } else {
        LearnKind::Button
    }
}

impl DjCraftApp {
    /// Startup: load saved mappings and reconnect to the last used one.
    pub fn init_hid(&mut self) {
        if !self.config.hid_enabled {
            return;
        }
        self.scan_hid_mappings();
        if let Some(path) = self.config.hid_mapping.clone() {
            match HidMapping::load(&path) {
                Ok(m) => self.activate_hid_mapping(Some(path), m),
                Err(e) => self.hid.message = Some(format!("HID mapping not loaded: {e}")),
            }
        }
    }

    fn hid_backend(&mut self) -> Option<Arc<dyn HidBackend>> {
        if self.hid.backend.is_none() {
            match HidApiBackend::new() {
                Ok(b) => {
                    let b: Arc<dyn HidBackend> = Arc::new(b);
                    self.hid.backend = Some(b);
                    self.hid.backend_error = None;
                }
                Err(e) => self.hid.backend_error = Some(format!("HID unavailable: {e}")),
            }
        }
        self.hid.backend.clone()
    }

    /// List the HID interfaces currently attached.
    pub fn refresh_hid_devices(&mut self) {
        self.hid.last_scan = Instant::now();
        let Some(b) = self.hid_backend() else { return };
        match b.enumerate() {
            Ok(mut list) => {
                list.sort_by(|a, b| {
                    (a.vendor_id, a.product_id, &a.path).cmp(&(b.vendor_id, b.product_id, &b.path))
                });
                self.hid.devices = list;
                self.hid.backend_error = None;
            }
            Err(e) => self.hid.backend_error = Some(format!("Cannot list HID devices: {e}")),
        }
    }

    /// Read every `*.hid.toml` in the mappings folder.
    pub fn scan_hid_mappings(&mut self) {
        let mut found = Vec::new();
        if let Ok(rd) = std::fs::read_dir(self.paths.mappings_dir()) {
            for e in rd.flatten() {
                let p = e.path();
                let is_hid = p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.ends_with(".hid.toml"));
                if is_hid {
                    match HidMapping::load(&p) {
                        Ok(m) => found.push((p, m)),
                        Err(e) => log::warn!("HID mapping skipped: {e}"),
                    }
                }
            }
        }
        found.sort_by(|a, b| a.0.cmp(&b.0));
        self.hid.saved = found;
    }

    /// Make `mapping` the active one and (re)connect to its device.
    pub fn activate_hid_mapping(&mut self, path: Option<PathBuf>, mapping: HidMapping) {
        self.hid.learn = None;
        self.hid.led = None;
        self.hid.decoder = Decoder::new(&mapping);
        self.hid.feedback = HidFeedback::new(&mapping);
        let matcher = mapping.device.clone();
        let was_connected = self.hid.manager.as_ref().map(|m| m.status().connected).unwrap_or(false);
        if was_connected {
            self.shutdown_hid_outputs();
        }
        self.hid.mapping = mapping;
        self.hid.mapping_path = path;
        match &self.hid.manager {
            Some(m) => m.set_matcher(matcher),
            None => {
                if let Some(b) = self.hid_backend() {
                    self.hid.manager = Some(HidManager::start(b, matcher, ManagerOptions::default()));
                }
            }
        }
        self.hid.generation_seen = 0;
    }

    /// Pick a device in the learn tab: use a saved or the active mapping when it is for this
    /// device, otherwise start a new mapping for it.
    pub fn hid_select_device(&mut self, d: &DeviceInfo) {
        if self.hid.mapping.device.matches(d) && self.hid.manager.is_some() {
            return;
        }
        if let Some((p, m)) = self.hid.saved.iter().find(|(_, m)| m.device.matches(d)).cloned() {
            self.activate_hid_mapping(Some(p), m);
            return;
        }
        let name = if d.product.is_empty() { "HID controller".to_string() } else { d.product.clone() };
        let m = HidMapping { name, device: DeviceMatch::for_device(d), ..Default::default() };
        self.activate_hid_mapping(None, m);
    }

    /// Save the active mapping into the mappings folder (or over its file).
    pub fn save_hid_mapping(&mut self) {
        let path = self.hid.mapping_path.clone().unwrap_or_else(|| {
            self.paths.mappings_dir().join(format!("{}.hid.toml", file_stem(&self.hid.mapping.name)))
        });
        let _ = std::fs::create_dir_all(path.parent().unwrap_or(std::path::Path::new(".")));
        match self.hid.mapping.save(&path) {
            Ok(()) => {
                self.hid.mapping_path = Some(path.clone());
                self.config.hid_mapping = Some(path);
                self.config.save(&self.paths);
                self.scan_hid_mappings();
                self.set_status("HID mapping saved");
            }
            Err(e) => self.set_status(format!("HID mapping save failed: {e}")),
        }
    }

    /// Rebuild decoder and feedback after the mapping was edited.
    pub fn hid_mapping_changed(&mut self) {
        self.hid.decoder = Decoder::new(&self.hid.mapping);
        self.hid.feedback.set_mapping(&self.hid.mapping);
    }

    /// Begin learning the control for `action`.
    pub fn start_hid_learn(&mut self, action: Action) {
        self.hid.led = None;
        let learner = InputLearner::new(learn_kind(action), self.hid.numbered, &self.hid.monitor.snapshot());
        self.hid.learn = Some(LearnSession { learner, action });
        self.hid.message = None;
    }

    /// Start the LED finder for the chosen state.
    pub fn start_led_finder(&mut self) {
        self.hid.learn = None;
        let h = &self.hid;
        let finder = LedFinder::new(h.led_report, h.led_length, h.led_feature);
        let (state, index) = (h.led_state, h.led_index);
        self.hid.led = Some(LedSession { finder, state, index });
        self.hid_led_show();
    }

    /// Send the finder's current candidate to the device.
    pub fn hid_led_show(&mut self) {
        if let (Some(led), Some(m)) = (&self.hid.led, &self.hid.manager) {
            m.send(led.finder.lit_report());
        }
    }

    /// Turn the finder's LED off again.
    pub fn hid_led_dark(&mut self) {
        if let (Some(led), Some(m)) = (&self.hid.led, &self.hid.manager) {
            m.send(led.finder.dark_report());
        }
    }

    /// The LED that is lit belongs to the state: bind it.
    pub fn hid_led_accept(&mut self) {
        let Some(led) = self.hid.led.take() else { return };
        self.hid_led_dark_for(&led);
        let deck = led.state.needs_deck().then_some(self.midi.learn_deck + 1);
        let index = led.state.needs_index().then_some(led.index.max(1));
        let mut out = led.finder.binding(led.state, deck, index);
        if led.state.is_level() {
            out.bits = Some(8);
        }
        self.hid.mapping.bind_output(out);
        if !self.hid.mapping.output_reports.iter().any(|s| s.id == led.finder.report) {
            self.hid.mapping.output_reports.push(djcraft_hid::mapping::OutReportSpec {
                id: led.finder.report,
                feature: led.finder.feature,
                length: Some(led.finder.length),
                initial: Vec::new(),
                min_interval_ms: None,
            });
        }
        self.hid_mapping_changed();
        self.set_status(format!("Learned HID output: {}", led.state.label()));
    }

    fn hid_led_dark_for(&self, led: &LedSession) {
        if let Some(m) = &self.hid.manager {
            m.send(led.finder.dark_report());
        }
    }

    /// Once per frame, before feedback: read reports, feed learn and decoder.
    pub fn poll_hid(&mut self) {
        if self.hid.manager.is_none() {
            self.hid_auto_select();
            return;
        }
        self.hid.status = self.hid.manager.as_ref().map(HidManager::status).unwrap_or_default();
        let reports =
            self.hid.manager.as_ref().map(|m| m.drain_reports(MAX_REPORTS_PER_FRAME)).unwrap_or_default();
        let now = self.hid.now();
        let mut events = Vec::new();
        for r in &reports {
            self.hid.activity = Instant::now();
            self.hid.monitor.observe(r, now);
            if let Some(l) = &mut self.hid.learn {
                l.learner.observe(r, now);
            } else if self.hid.dispatching() && self.hid.led.is_none() {
                events.extend(self.hid.decoder.process(r));
            }
        }
        if self.hid.learn.is_none() && self.hid.dispatching() {
            events.extend(self.hid.decoder.tick(now));
        }
        for ev in events {
            self.midi.feedback.observe(&ev);
            self.handle_control(ev);
        }
        self.finish_hid_learn(now);
    }

    fn finish_hid_learn(&mut self, now: f64) {
        let Some(s) = &self.hid.learn else { return };
        if !s.learner.ready(now) {
            return;
        }
        let action = s.action;
        let (name, deck, index, value) = crate::app::action_to_fields(action);
        let result = s.learner.propose(&name, deck, index, value);
        self.hid.learn = None;
        match result {
            Ok(input) => {
                let what = format!(
                    "byte {} bit {} ({} bit{})",
                    input.byte,
                    input.bit,
                    input.width(),
                    if input.width() == 1 { "" } else { "s" }
                );
                self.hid.mapping.bind_input(input);
                self.hid_mapping_changed();
                self.hid.message = Some(format!("Learned {action:?}: {what}"));
                self.set_status(format!("Learned {action:?}"));
            }
            Err(e) => self.hid.message = Some(e),
        }
    }

    /// With nothing configured, connect to a device a saved mapping is for.
    fn hid_auto_select(&mut self) {
        if !self.config.hid_enabled
            || self.hid.saved.is_empty()
            || self.hid.last_scan.elapsed() < AUTO_SCAN
            || self.config.hid_mapping.is_some()
        {
            return;
        }
        self.refresh_hid_devices();
        let found = self
            .hid
            .saved
            .iter()
            .find(|(_, m)| self.hid.devices.iter().any(|d| m.device.matches(d)))
            .cloned();
        if let Some((p, m)) = found {
            self.config.hid_mapping = Some(p.clone());
            self.config.save(&self.paths);
            self.set_status(format!("HID controller found: {}", m.name));
            self.activate_hid_mapping(Some(p), m);
        }
    }

    /// Once per frame: keep the device LEDs in sync with the application state.
    pub fn update_hid_feedback(&mut self) {
        let Some(m) = &self.hid.manager else { return };
        let connected = self.hid.status.connected;
        let gen = self.hid.status.generation;
        if connected && gen != self.hid.generation_seen {
            // (Re)connected: the device may have moved and forgot its LEDs.
            self.hid.generation_seen = gen;
            self.hid.decoder.reset();
            self.hid.feedback.refresh();
            for r in HidFeedback::init_reports(&self.hid.mapping) {
                m.send(r);
            }
        }
        if !connected || self.hid.led.is_some() || !self.hid.dispatching_outputs() {
            return;
        }
        if let Some(t) = self.hid.test_until {
            if Instant::now() >= t {
                self.hid.test_until = None;
                self.hid.feedback.set_test(false);
            }
        }
        let mut snap = self.feedback_snapshot();
        snap.shift |= self.hid.decoder.shift();
        let now = self.hid.now();
        for r in self.hid.feedback.update(&snap, now) {
            if let Some(m) = &self.hid.manager {
                m.send(r);
            }
        }
    }

    fn shutdown_hid_outputs(&self) {
        if let Some(m) = &self.hid.manager {
            if self.hid.status.connected {
                for r in HidFeedback::all_off_reports(&self.hid.mapping) {
                    m.send(r);
                }
            }
        }
    }

    /// Switch LEDs off and stop the HID thread (on exit).
    pub fn shutdown_hid(&mut self) {
        let last = if self.hid.status.connected && self.hid.dispatching_outputs() {
            HidFeedback::all_off_reports(&self.hid.mapping)
        } else {
            Vec::new()
        };
        if let Some(m) = self.hid.manager.take() {
            m.shutdown(last);
        }
    }
}

impl HidState {
    /// The connected device is the mapping's and the mapping has outputs.
    fn dispatching_outputs(&self) -> bool {
        self.status.connected
            && !self.mapping.outputs.is_empty()
            && self.status.device.as_ref().is_some_and(|d| self.mapping.device.matches(d))
    }
}
