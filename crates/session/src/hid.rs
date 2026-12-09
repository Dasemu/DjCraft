//! HID controllers on the session: device list, the active mapping, input events running the same
//! commands MIDI does, LED feedback, and the learn helpers.
//!
//! The parts that touch no device (decoder, feedback assembly, field detection, the Linux
//! backend) live in `djcraft-hid`. Everything here works headless: the `hid.*` commands in
//! [`crate::commands`] drive it, `session.state` shows it, and the window only draws it.
//!
//! A decoded report becomes the same [`djcraft_midi::ControlEvent`] a MIDI message does and runs
//! through [`crate::midi_bridge`], so a HID control and a MIDI control with the same action run
//! the same registered command.

use crate::Session;
use djcraft_hid::backend::{DeviceInfo, HidBackend};
use djcraft_hid::learn::{InputLearner, LearnKind, LedFinder, ReportMonitor};
use djcraft_hid::manager::{HidStatus, ManagerOptions};
use djcraft_hid::{Decoder, DeviceMatch, HidFeedback, HidManager, HidMapping};
use djcraft_i18n::{en, enn};
use djcraft_midi::{Action, FeedbackSnapshot, OutputState};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub use djcraft_hid::unsupported::UNSUPPORTED_MESSAGE;

/// How often to look for a device that a saved mapping matches while none is connected.
const AUTO_SCAN: Duration = Duration::from_secs(3);
/// How long the LED test keeps every bound output lit.
const LED_TEST: Duration = Duration::from_secs(1);
/// Most reports handled per tick (the rest wait for the next one).
const MAX_REPORTS_PER_TICK: usize = 512;
/// Most devices a listing returns.
const MAX_LISTED: usize = 256;

/// The names `hid.led.start` accepts, in the order of [`OutputState::ALL`].
pub const STATE_NAMES: [&str; 19] = [
    "playing",
    "cue",
    "sync",
    "master",
    "keylock",
    "slip",
    "quantize",
    "pfl",
    "loop_active",
    "hot_cue",
    "fx_enabled",
    "loaded",
    "end_warning",
    "beat",
    "vu",
    "vu_master",
    "recording",
    "sampler_pad",
    "shift",
];

/// The output state called `name` (see [`STATE_NAMES`]).
pub fn state_by_name(name: &str) -> Option<OutputState> {
    STATE_NAMES.iter().position(|n| *n == name).and_then(|i| OutputState::ALL.get(i).copied())
}

/// A running "learn this control" session.
pub struct LearnSession {
    /// Watches the reports and finds the field that moved.
    pub learner: InputLearner,
    /// The action being bound.
    pub action: Action,
    /// The action as mapping-file fields (deck and index 1-based).
    fields: Fields,
}

type Fields = (String, Option<usize>, Option<usize>, Option<f64>);

/// A running "find the LED" session.
pub struct LedSession {
    /// Steps through the candidate bits.
    pub finder: LedFinder,
    /// The state to bind.
    pub state: OutputState,
    /// 1-based index for indexed states.
    pub index: usize,
    /// 1-based deck for deck states.
    pub deck: usize,
}

/// Runtime state of HID support.
pub struct HidState {
    backend: Option<Arc<dyn HidBackend>>,
    /// A test supplied the backend; the operating system's support is then irrelevant.
    injected: bool,
    /// Last device list.
    pub devices: Vec<DeviceInfo>,
    /// Why the device list or the backend is unavailable (also "not supported on this OS").
    pub backend_error: Option<String>,
    manager: Option<HidManager>,
    /// The active mapping (may be empty while learning).
    pub mapping: HidMapping,
    /// File the active mapping was loaded from or saved to.
    pub mapping_path: Option<PathBuf>,
    /// Mappings found in the mappings folder.
    pub saved: Vec<(PathBuf, HidMapping)>,
    decoder: Decoder,
    feedback: HidFeedback,
    /// Connection state, refreshed every tick.
    pub status: HidStatus,
    generation_seen: u64,
    /// Live view of the reports the device sends.
    pub monitor: ReportMonitor,
    /// The first byte of every report is a report id (learn setting).
    pub numbered: bool,
    /// A control is being learned.
    pub learn: Option<LearnSession>,
    /// An LED is being searched for.
    pub led: Option<LedSession>,
    /// The last thing worth telling the user (a learn result, a refused file).
    pub message: Option<String>,
    /// When a report last arrived.
    pub activity: Instant,
    start: Instant,
    last_scan: Instant,
    test_until: Option<Instant>,
    cue_held: [bool; 8],
    /// The user closed the connection: do not reconnect on their own.
    closed: bool,
}

impl Default for HidState {
    fn default() -> Self {
        let now = Instant::now();
        Self {
            backend: None,
            injected: false,
            devices: Vec::new(),
            backend_error: None,
            manager: None,
            mapping: HidMapping::default(),
            mapping_path: None,
            saved: Vec::new(),
            decoder: Decoder::default(),
            feedback: HidFeedback::default(),
            status: HidStatus::default(),
            generation_seen: 0,
            monitor: ReportMonitor::new(),
            numbered: false,
            learn: None,
            led: None,
            message: None,
            activity: now.checked_sub(Duration::from_secs(60)).unwrap_or(now),
            start: now,
            last_scan: now,
            test_until: None,
            cue_held: [false; 8],
            closed: false,
        }
    }
}

impl HidState {
    fn now(&self) -> f64 {
        self.start.elapsed().as_secs_f64()
    }

    /// Clock the live view uses (seconds since start).
    pub fn monitor_now(&self) -> f64 {
        self.now()
    }

    /// Whether this operating system (or the test backend) can reach HID devices at all.
    pub fn supported(&self) -> bool {
        self.injected || djcraft_hid::SYSTEM_SUPPORTED
    }

    /// The text to show where a device list would be when HID is unsupported here.
    pub fn unsupported_reason(&self) -> Option<&'static str> {
        (!self.supported()).then_some(UNSUPPORTED_MESSAGE)
    }

    /// The connected device is the one the active mapping is for and the mapping has controls.
    pub fn dispatching(&self) -> bool {
        self.status.connected
            && !self.mapping.inputs.is_empty()
            && self.status.device.as_ref().is_some_and(|d| self.mapping.device.matches(d))
    }

    fn dispatching_outputs(&self) -> bool {
        self.status.connected
            && !self.mapping.outputs.is_empty()
            && self.status.device.as_ref().is_some_and(|d| self.mapping.device.matches(d))
    }

    /// Whether the LED test is lighting the outputs.
    pub fn testing(&self) -> bool {
        self.test_until.is_some()
    }

    /// Whether the cue button of deck `d` (0-based) is held on the HID controller.
    pub fn cue_held(&self, d: usize) -> bool {
        self.cue_held.get(d).copied().unwrap_or(false)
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

fn device_json(d: &DeviceInfo) -> Value {
    json!({
        "path": d.path,
        "label": d.label(),
        "vendor_id": d.vendor_id,
        "product_id": d.product_id,
        "product": d.product,
        "serial": d.serial,
        "usage_page": d.usage_page,
        "usage": d.usage,
        "interface": d.interface,
    })
}

impl Session {
    // ------------------------------------------------------------------
    // Backend and device list
    // ------------------------------------------------------------------

    /// Use another backend (tests drive the session with the fake one).
    pub fn set_hid_backend(&mut self, backend: Arc<dyn HidBackend>) {
        self.hid.backend = Some(backend);
        self.hid.injected = true;
    }

    fn hid_backend(&mut self) -> Arc<dyn HidBackend> {
        self.hid.backend.get_or_insert_with(djcraft_hid::system_backend).clone()
    }

    /// Startup: load saved mappings and reconnect to the last used one.
    pub fn init_hid(&mut self) {
        if !self.config.hid_enabled {
            return;
        }
        // A live session looks for saved mappings; a headless one only loads what it was told to.
        if !self.is_offline() {
            self.scan_hid_mappings();
        }
        if let Some(path) = self.config.hid_mapping.clone() {
            if let Err(e) = self.load_hid_mapping(&path) {
                self.hid.message = Some(en!("HID mapping not loaded: {e}", e = e));
            }
        }
    }

    /// List the HID interfaces currently attached. On an operating system without HID support the
    /// error says so: that is never an empty list.
    pub fn refresh_hid_devices(&mut self) -> Result<&[DeviceInfo], String> {
        self.hid.last_scan = Instant::now();
        if let Some(why) = self.hid.unsupported_reason() {
            self.hid.devices.clear();
            self.hid.backend_error = Some(why.into());
            return Err(why.into());
        }
        match self.hid_backend().enumerate() {
            Ok(mut list) => {
                list.sort_by(|a, b| {
                    (a.vendor_id, a.product_id, &a.path).cmp(&(b.vendor_id, b.product_id, &b.path))
                });
                list.truncate(MAX_LISTED);
                self.hid.devices = list;
                self.hid.backend_error = None;
                Ok(&self.hid.devices)
            }
            Err(e) => {
                let msg = en!("cannot list HID devices: {e}", e = e);
                self.hid.backend_error = Some(msg.clone());
                Err(msg)
            }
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

    // ------------------------------------------------------------------
    // Mapping and connection
    // ------------------------------------------------------------------

    /// Make `mapping` the active one and (re)connect to its device.
    pub fn activate_hid_mapping(&mut self, path: Option<PathBuf>, mapping: HidMapping) {
        self.hid.learn = None;
        self.hid.led = None;
        self.hid.closed = false;
        self.hid.decoder = Decoder::new(&mapping);
        self.hid.feedback = HidFeedback::new(&mapping);
        let matcher = mapping.device.clone();
        if self.hid.status.connected {
            self.hid_outputs_off();
        }
        self.hid.mapping = mapping;
        self.hid.mapping_path = path;
        self.hid.generation_seen = 0;
        if let Some(why) = self.hid.unsupported_reason() {
            self.hid.backend_error = Some(why.into());
            return;
        }
        match &self.hid.manager {
            Some(m) => m.set_matcher(matcher),
            None => {
                let b = self.hid_backend();
                self.hid.manager = Some(HidManager::start(b, matcher, ManagerOptions::default()));
            }
        }
    }

    /// Remember the mapping file for the next start.
    fn remember_hid_mapping(&mut self, path: Option<PathBuf>) {
        self.config.hid_mapping = path;
        self.save_config();
    }

    /// Load a mapping file (read through the session's file access) and make it active.
    pub fn load_hid_mapping(&mut self, path: &Path) -> Result<(), String> {
        let path = self.access.read(path)?;
        let mapping = HidMapping::load(&path).map_err(|e| e.to_string())?;
        self.remember_hid_mapping(Some(path.clone()));
        self.activate_hid_mapping(Some(path), mapping);
        Ok(())
    }

    /// Pick a device: use a saved or the active mapping when it is for this device, otherwise
    /// start a new, empty mapping for it (to learn).
    pub fn hid_select_device(&mut self, d: &DeviceInfo) {
        if let Some(why) = self.hid.unsupported_reason() {
            self.hid.message = Some(why.into());
            return;
        }
        if self.hid.mapping.device.matches(d) && self.hid.manager.is_some() && !self.hid.closed {
            return;
        }
        if let Some((p, m)) = self.hid.saved.iter().find(|(_, m)| m.device.matches(d)).cloned() {
            self.remember_hid_mapping(Some(p.clone()));
            self.activate_hid_mapping(Some(p), m);
            return;
        }
        let name = if d.product.is_empty() { "HID controller".to_string() } else { d.product.clone() };
        let m = HidMapping { name, device: DeviceMatch::for_device(d), ..Default::default() };
        self.activate_hid_mapping(None, m);
    }

    /// Disconnect (LEDs off) and stay disconnected until a device or mapping is chosen again.
    pub fn close_hid(&mut self) {
        let last = if self.hid.status.connected && self.hid.dispatching_outputs() {
            HidFeedback::all_off_reports(&self.hid.mapping)
        } else {
            Vec::new()
        };
        if let Some(m) = self.hid.manager.take() {
            m.shutdown(last);
        }
        self.hid.status = HidStatus::default();
        self.hid.learn = None;
        self.hid.led = None;
        self.hid.closed = true;
        self.hid.generation_seen = 0;
        self.remember_hid_mapping(None);
    }

    /// Where `save_hid_mapping` writes by default.
    pub fn default_hid_mapping_path(&self) -> PathBuf {
        self.paths.mappings_dir().join(format!("{}.hid.toml", file_stem(&self.hid.mapping.name)))
    }

    /// Save the active mapping to `path` (default: its own file or the mappings folder). Returns
    /// the file written. A path outside the write roots of a confined session is refused.
    pub fn save_hid_mapping(&mut self, path: Option<&Path>) -> Result<PathBuf, String> {
        let wanted = match path {
            Some(p) => p.to_path_buf(),
            None => self.hid.mapping_path.clone().unwrap_or_else(|| self.default_hid_mapping_path()),
        };
        let path = self.access.write(&wanted)?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|e| en!("cannot create {dir}: {e}", dir = dir.display(), e = e))?;
        }
        self.hid
            .mapping
            .save(&path)
            .map_err(|e| en!("cannot save {path}: {e}", path = path.display(), e = e))?;
        // Only a file in the mappings folder is loaded again by name; any other is an export.
        if path.parent() == Some(self.paths.mappings_dir().as_path()) {
            self.hid.mapping_path = Some(path.clone());
            self.remember_hid_mapping(Some(path.clone()));
            self.scan_hid_mappings();
        }
        Ok(path)
    }

    /// Rebuild decoder and feedback after the mapping was edited.
    pub fn hid_mapping_changed(&mut self) {
        self.hid.decoder = Decoder::new(&self.hid.mapping);
        self.hid.feedback.set_mapping(&self.hid.mapping);
    }

    /// Switch HID support on or off (off: disconnect and stop looking).
    pub fn set_hid_enabled(&mut self, on: bool) {
        self.config.hid_enabled = on;
        self.save_config();
        if on {
            self.hid.closed = false;
            self.init_hid();
        } else {
            self.close_hid_keep_mapping();
        }
    }

    /// Disconnect without forgetting which mapping to use when HID is enabled again.
    fn close_hid_keep_mapping(&mut self) {
        let remembered = self.config.hid_mapping.clone();
        self.close_hid();
        self.config.hid_mapping = remembered;
        self.save_config();
    }

    // ------------------------------------------------------------------
    // Learn
    // ------------------------------------------------------------------

    /// Begin learning the control for the action described by mapping-file fields (`deck` and
    /// `index` 1-based).
    pub fn start_hid_learn(
        &mut self,
        name: &str,
        deck: Option<usize>,
        index: Option<usize>,
        value: Option<f64>,
    ) -> Result<String, String> {
        if !self.hid.status.connected {
            return Err(en!("no HID device is connected: open one first (hid.open)"));
        }
        let action = Action::parse(name, deck, index, value)
            .filter(|a| *a != Action::None)
            .ok_or_else(|| en!("unknown action `{name}`", name = name))?;
        self.hid.led = None;
        let learner = InputLearner::new(learn_kind(action), self.hid.numbered, &self.hid.monitor.snapshot());
        let fields = (name.trim().to_ascii_lowercase(), deck, index, value);
        self.hid.learn = Some(LearnSession { learner, action, fields });
        self.hid.message = None;
        Ok(match learn_kind(action) {
            LearnKind::Button => en!("Press and release the button."),
            LearnKind::Absolute => en!("Move the fader or knob through its whole range."),
            LearnKind::Relative => en!("Turn the encoder a few clicks in one direction."),
            LearnKind::Jog => en!("Spin the jog wheel several full turns."),
        })
    }

    /// Stop learning.
    pub fn cancel_hid_learn(&mut self) {
        self.hid.learn = None;
    }

    fn finish_hid_learn(&mut self, now: f64) {
        let Some(s) = &self.hid.learn else { return };
        if !s.learner.ready(now) {
            return;
        }
        let action = s.action;
        let (name, deck, index, value) = s.fields.clone();
        let result = s.learner.propose(&name, deck, index, value);
        self.hid.learn = None;
        match result {
            Ok(input) => {
                let what = enn!(
                    input.width(),
                    "byte {byte} bit {bit} ({n} bit)",
                    "byte {byte} bit {bit} ({n} bits)",
                    byte = input.byte,
                    bit = input.bit
                );
                self.hid.mapping.bind_input(input);
                self.hid_mapping_changed();
                self.hid.message =
                    Some(en!("Learned {label}: {input}", label = action.label(), input = what));
                self.set_status(en!("Learned {label}", label = action.label()));
            }
            Err(e) => self.hid.message = Some(e),
        }
    }

    // ------------------------------------------------------------------
    // LED finder
    // ------------------------------------------------------------------

    /// Start the LED finder for `state` (`deck`, `index` 1-based).
    pub fn start_led_finder(
        &mut self,
        state: OutputState,
        deck: usize,
        index: usize,
        report: u8,
        length: usize,
    ) -> Result<(), String> {
        if !self.hid.status.connected {
            return Err(en!("no HID device is connected: open one first (hid.open)"));
        }
        self.hid.learn = None;
        let finder = LedFinder::new(report, length);
        self.hid.led = Some(LedSession { finder, state, index: index.max(1), deck: deck.max(1) });
        self.hid_led_show();
        Ok(())
    }

    fn hid_send(&self, report: djcraft_hid::OutReport) {
        if let Some(m) = &self.hid.manager {
            m.send(report);
        }
    }

    /// Send the finder's current candidate to the device.
    pub fn hid_led_show(&self) {
        if let Some(led) = &self.hid.led {
            self.hid_send(led.finder.lit_report());
        }
    }

    /// Turn the finder's LED off again.
    pub fn hid_led_dark(&self) {
        if let Some(led) = &self.hid.led {
            self.hid_send(led.finder.dark_report());
        }
    }

    /// Stop the finder and switch its LED off.
    pub fn stop_led_finder(&mut self) {
        self.hid_led_dark();
        self.hid.led = None;
    }

    /// Move the finder's candidate (`"next"`, `"previous"`, `"next_byte"`) and light it.
    pub fn step_led_finder(&mut self, step: &str) -> Result<(), String> {
        let led = self.hid.led.as_mut().ok_or(en!("no LED search is running (hid.led.start)"))?;
        match step {
            "previous" => led.finder.prev(),
            "next_byte" => led.finder.next_byte(),
            _ => led.finder.next(),
        }
        self.hid_led_show();
        Ok(())
    }

    /// The LED that is lit belongs to the state: bind it.
    pub fn accept_led_finder(&mut self) -> Result<(), String> {
        let led = self.hid.led.take().ok_or(en!("no LED search is running (hid.led.start)"))?;
        self.hid_send(led.finder.dark_report());
        let deck = led.state.needs_deck().then_some(led.deck);
        let index = led.state.needs_index().then_some(led.index);
        let mut out = led.finder.binding(led.state, deck, index);
        if led.state.is_level() {
            out.bits = Some(8);
        }
        self.hid.mapping.bind_output(out);
        if !self.hid.mapping.output_reports.iter().any(|s| s.id == led.finder.report) {
            self.hid.mapping.output_reports.push(djcraft_hid::mapping::OutReportSpec {
                id: led.finder.report,
                length: Some(led.finder.length),
                initial: Vec::new(),
                min_interval_ms: None,
            });
        }
        self.hid_mapping_changed();
        self.set_status(en!("Learned HID output: {label}", label = led.state.label()));
        Ok(())
    }

    /// Light every bound output for a second.
    pub fn start_hid_led_test(&mut self) -> Result<(), String> {
        if !self.hid.dispatching_outputs() {
            return Err(en!("the connected device has no outputs in the active mapping"));
        }
        self.hid.test_until = Some(Instant::now() + LED_TEST);
        self.hid.feedback.set_test(true);
        Ok(())
    }

    /// Remove an input (`true`) or output (`false`) binding by its 0-based position.
    pub fn remove_hid_binding(&mut self, input: bool, index: usize) -> Result<(), String> {
        let list_len = if input { self.hid.mapping.inputs.len() } else { self.hid.mapping.outputs.len() };
        if index >= list_len {
            return Err(en!("there are only {list_len} bindings in that list", list_len = list_len));
        }
        if input {
            self.hid.mapping.inputs.remove(index);
        } else {
            self.hid.mapping.outputs.remove(index);
        }
        self.hid_mapping_changed();
        Ok(())
    }

    /// Change a control binding (0-based position): `invert` makes a button active-low,
    /// `ticks_per_rev` sets the counter steps of one jog turn.
    pub fn set_hid_binding(
        &mut self,
        index: usize,
        invert: Option<bool>,
        ticks_per_rev: Option<u32>,
    ) -> Result<(), String> {
        let input =
            self.hid.mapping.inputs.get_mut(index).ok_or(en!("there is no control with that number"))?;
        if let Some(v) = invert {
            if input.kind != djcraft_hid::mapping::InputKind::Button {
                return Err(en!("only a button can be inverted"));
            }
            input.invert = v;
        }
        if let Some(t) = ticks_per_rev {
            if input.kind != djcraft_hid::mapping::InputKind::Jog {
                return Err(en!("only a jog wheel has steps per turn"));
            }
            input.ticks_per_rev = Some(t);
        }
        self.hid_mapping_changed();
        Ok(())
    }

    // ------------------------------------------------------------------
    // Per-tick work
    // ------------------------------------------------------------------

    /// Everything HID does each tick: read reports (feeding learn, the live view and the
    /// decoder), run the commands the controls stand for, and keep the LEDs in sync.
    pub(crate) fn hid_tick(&mut self) {
        self.poll_hid();
        self.update_hid_feedback();
    }

    fn poll_hid(&mut self) {
        if self.hid.manager.is_none() {
            self.hid_auto_select();
            return;
        }
        self.hid.status = self.hid.manager.as_ref().map(HidManager::status).unwrap_or_default();
        let reports =
            self.hid.manager.as_ref().map(|m| m.drain_reports(MAX_REPORTS_PER_TICK)).unwrap_or_default();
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
            if let Action::Cue { deck } = ev.action {
                if let Some(h) = self.hid.cue_held.get_mut(deck) {
                    *h = ev.pressed;
                }
            }
            // A deck number or value the mapping got wrong is refused by the command; the
            // controller keeps working.
            if let Err(e) = crate::midi_bridge::handle(self, &ev) {
                log::debug!("HID control refused: {e}");
            }
        }
        self.finish_hid_learn(now);
    }

    /// With nothing configured, connect to a device a saved mapping is for.
    fn hid_auto_select(&mut self) {
        if !self.config.hid_enabled
            || self.is_offline()
            || self.hid.closed
            || self.hid.saved.is_empty()
            || self.hid.last_scan.elapsed() < AUTO_SCAN
            || self.config.hid_mapping.is_some()
            || !self.hid.supported()
        {
            return;
        }
        if self.refresh_hid_devices().is_err() {
            return;
        }
        let found = self
            .hid
            .saved
            .iter()
            .find(|(_, m)| self.hid.devices.iter().any(|d| m.device.matches(d)))
            .cloned();
        if let Some((p, m)) = found {
            self.remember_hid_mapping(Some(p.clone()));
            self.set_status(en!("HID controller found: {name}", name = m.name));
            self.activate_hid_mapping(Some(p), m);
        }
    }

    fn update_hid_feedback(&mut self) {
        if self.hid.manager.is_none() {
            return;
        }
        let connected = self.hid.status.connected;
        let generation = self.hid.status.generation;
        if connected && generation != self.hid.generation_seen {
            // (Re)connected: the device may have moved and forgot its LEDs.
            self.hid.generation_seen = generation;
            self.hid.decoder.reset();
            self.hid.feedback.refresh();
            for r in HidFeedback::init_reports(&self.hid.mapping) {
                self.hid_send(r);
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
        let snap = self.feedback_snapshot(&self.hid.cue_held, self.hid.decoder.shift());
        let now = self.hid.now();
        let reports = self.hid.feedback.update(&snap, now);
        for r in reports {
            self.hid_send(r);
        }
    }

    fn hid_outputs_off(&self) {
        if self.hid.status.connected {
            for r in HidFeedback::all_off_reports(&self.hid.mapping) {
                self.hid_send(r);
            }
        }
    }

    /// Switch LEDs off and stop the HID thread (on exit).
    pub(crate) fn shutdown_hid(&mut self) {
        let last = if self.hid.status.connected && self.hid.dispatching_outputs() {
            HidFeedback::all_off_reports(&self.hid.mapping)
        } else {
            Vec::new()
        };
        if let Some(m) = self.hid.manager.take() {
            m.shutdown(last);
        }
    }

    /// What controllers show right now: engine state plus the session's own switches.
    /// `cue_held[i]` is the cue button of deck `i` held on a controller (the preview blink), and
    /// `shift` whether a controller's shift key is down.
    pub fn feedback_snapshot(&self, cue_held: &[bool; 8], shift: bool) -> FeedbackSnapshot {
        use djcraft_midi::DeckSnapshot;
        use std::sync::atomic::Ordering;
        let shared = self.engine.shared();
        let sr = f64::from(self.sample_rate());
        let decks = shared
            .decks
            .iter()
            .enumerate()
            .map(|(i, st)| {
                let playing = st.playing.load(Ordering::Relaxed);
                let loaded = st.loaded.load(Ordering::Relaxed);
                let pos = st.position.get();
                let mut hot = [false; 8];
                for (h, c) in hot.iter_mut().zip(st.hot_cues.iter()) {
                    *h = !c.get().is_nan();
                }
                let mut fx = [false; 3];
                if let Some(deck) = self.decks.get(i) {
                    for (f, u) in fx.iter_mut().zip(deck.fx.iter()) {
                        *f = u.enabled;
                    }
                }
                DeckSnapshot {
                    loaded,
                    playing,
                    at_cue: loaded && !playing && (pos - st.cue.get()).abs() < 0.02 * sr,
                    cue_preview: playing && cue_held.get(i).copied().unwrap_or(false),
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
            shift,
        }
    }
}

// ----------------------------------------------------------------------
// Inspect output
// ----------------------------------------------------------------------

/// The `hid` object of `session.state` and the result of `hid.state`.
pub fn inspect(s: &Session) -> Value {
    let h = &s.hid;
    let input = |i: usize, m: &djcraft_hid::mapping::InputMap| {
        json!({
            "number": i + 1,
            "action": m.parsed().label(),
            "kind": format!("{:?}", m.kind).to_lowercase(),
            "report": m.report,
            "byte": m.byte,
            "bit": m.bit,
            "bits": m.width(),
            "invert": m.invert,
            "steps_per_turn": m.ticks_per_rev,
        })
    };
    let output = |i: usize, o: &djcraft_hid::mapping::OutMap| json!({"number": i + 1, "state": o.state.label(), "report": o.report, "byte": o.byte, "bit": o.bit});
    json!({
        "supported": h.supported(),
        "unsupported_reason": h.unsupported_reason(),
        "enabled": s.config.hid_enabled,
        "connected": h.status.connected,
        "device": h.status.device.as_ref().map(device_json),
        "error": h.status.error.clone().or_else(|| h.backend_error.clone()),
        "message": h.message,
        "reports_received": h.status.received,
        "reports_dropped": h.status.dropped,
        "writes_dropped": h.status.dropped_writes,
        "write_errors": h.status.write_errors,
        "mapping": {
            "name": h.mapping.name,
            "path": h.mapping_path.as_ref().map(|p| p.display().to_string()),
            "active": h.dispatching(),
            "inputs": h.mapping.inputs.iter().enumerate().map(|(i, m)| input(i, m)).collect::<Vec<_>>(),
            "outputs": h.mapping.outputs.iter().enumerate().map(|(i, o)| output(i, o)).collect::<Vec<_>>(),
        },
        "learning": h.learn.as_ref().map(|l| l.action.label()),
        "led_search": h.led.as_ref().map(|l| {
            let (byte, bit) = l.finder.candidate();
            json!({"state": l.state.label(), "report": l.finder.report, "byte": byte, "bit": bit})
        }),
        "devices": h.devices.iter().map(device_json).collect::<Vec<_>>(),
    })
}

/// The device list as the `hid.devices` command returns it.
pub fn devices_json(s: &Session) -> Value {
    json!({"devices": s.hid.devices.iter().map(device_json).collect::<Vec<_>>()})
}

/// Saved mappings as the `hid.mapping.list` command returns them.
pub fn mappings_json(s: &Session) -> Value {
    json!({
        "mappings": s.hid.saved.iter().map(|(p, m)| json!({
            "path": p.display().to_string(),
            "name": m.name,
            "inputs": m.inputs.len(),
            "outputs": m.outputs.len(),
            "active": s.hid.mapping_path.as_deref() == Some(p.as_path()),
        })).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_names_follow_the_order_of_the_states() {
        for (name, state) in STATE_NAMES.iter().zip(OutputState::ALL) {
            assert_eq!(
                serde_json::to_value(state).ok().and_then(|v| v.as_str().map(String::from)).as_deref(),
                Some(*name)
            );
            assert_eq!(state_by_name(name), Some(state));
        }
        assert_eq!(state_by_name("nonsense"), None);
    }

    #[test]
    fn mapping_names_become_safe_file_names() {
        assert_eq!(file_stem("My Controller 2!"), "my-controller-2");
        assert_eq!(file_stem("../../etc"), "etc");
        assert_eq!(file_stem("!!!"), "controller");
    }
}
