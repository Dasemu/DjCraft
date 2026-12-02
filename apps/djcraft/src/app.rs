//! The desktop application: a [`Session`] plus windows, MIDI devices and the control channel.
//!
//! All engine, library, deck and mixer state lives in the session (`djcraft-session`), which the
//! app reaches through `Deref`, so `app.decks`, `app.set_eq(..)` and the like are the session's.
//! User-visible actions are registered commands: keyboard shortcuts and MIDI dispatch them
//! through [`DjCraftApp::handle_control`] and [`DjCraftApp::execute`].

use crate::config::Paths;
use crossbeam_channel::{Receiver, Sender};
use djcraft_i18n::en;
use djcraft_midi::{Action, ControlEvent, Dispatcher, Mapping, MidiConnection, RawMidi};
use djcraft_session::control::ControlServer;
use djcraft_session::{FileAccess, Session, SessionOptions};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub use djcraft_session::{deck_letter, eq_to_knob, knob_to_eq, SidebarTab, AUTO_LOOP_SIZES};

// Deck accent colours and hot cue pad colours are theme tokens: `ui::theme::deck_colors()` and
// `ui::theme::hot_cue_colors()`.

/// Browser state that only the window has (the smart playlist editor).
#[derive(Default)]
pub struct BrowserView {
    pub smart: crate::ui::smart_playlists::SmartUi,
    /// Library folders: expanded folders, the open confirmation, the typed search.
    pub folders: crate::ui::library_folders::FoldersUi,
}

/// File access of the control channel from the command line: the `--automation-*-root` folders,
/// or a refusal of every path when none was given.
fn control_access(cli: &crate::CliArgs) -> FileAccess {
    if cli.read_roots.is_empty() && cli.write_roots.is_empty() {
        return FileAccess::Refused(
            "the control channel has no file access: start djcraft with --automation-read-root and \
             --automation-write-root to let it read and write files in those folders"
                .into(),
        );
    }
    match FileAccess::roots(&cli.read_roots, &cli.write_roots) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("djcraft: {e}");
            std::process::exit(2);
        }
    }
}

pub struct MidiState {
    pub conn: Option<MidiConnection>,
    pub rx: Receiver<RawMidi>,
    pub tx: Sender<RawMidi>,
    pub dispatcher: Dispatcher,
    pub mapping: Mapping,
    pub mapping_path: Option<PathBuf>,
    pub learn: Option<Action>,
    pub learn_deck: usize,
    pub last_msg: Option<(RawMidi, Instant)>,
    pub devices: Vec<String>,
    pub error: Option<String>,
    pub activity: Instant,
    pub feedback: crate::midi_feedback::FeedbackRuntime,
}

pub struct DjCraftApp {
    /// Engine, library, decks, mixer: everything automation shares with the window.
    pub session: Session,
    pub browser_ui: BrowserView,
    pub midi: MidiState,
    // ---- HID controllers ----
    /// Window state of the HID tab (the HID state itself is `session.hid`).
    pub hid_ui: crate::ui::hid::HidUi,
    pub show_settings: bool,
    pub show_midi: bool,
    pub show_about: bool,
    pub show_shortcuts: bool,
    pub fullscreen: bool,
    pub frame_count: u64,
    /// View-only state of the panels (held pads, text being typed).
    pub view: crate::ui::view_state::ViewState,
    /// Viewport commands from registered window commands, sent on the next frame.
    pub viewport_cmds: Vec<egui::ViewportCommand>,
    /// The `--control` channel, when enabled.
    pub control: Option<ControlServer>,
    /// What files the control channel may touch: the `--automation-*-root` folders, or nothing.
    /// The operator's own clicks and keys are never confined; see `docs/control-protocol.md`.
    pub control_access: FileAccess,
    // Themes.
    pub themes: crate::themes::ThemeManager,
    /// Video decks: textures and the output window (decoding and mixing live on `Session`).
    pub video: crate::video::VideoApp,
    /// Accessibility: the window's context, for `ui.accessibility_tree`.
    pub egui_ctx: Option<egui::Context>,
}

impl std::ops::Deref for DjCraftApp {
    type Target = Session;
    fn deref(&self) -> &Session {
        &self.session
    }
}

impl DjCraftApp {
    pub fn new(cc: &eframe::CreationContext<'_>, cli: crate::CliArgs) -> Self {
        Self::build(&cc.egui_ctx, Self::open_session(), cli)
    }

    /// The app around an open session (tests give it a headless one).
    pub(crate) fn build(ctx: &egui::Context, session: Session, cli: crate::CliArgs) -> Self {
        let cli_imports = cli.imports.clone();
        // Themes: tokens, user theme files and hot reload (see themes.rs).
        let mut themes = crate::themes::ThemeManager::new(session.paths.themes_dir(), &session.config.theme);
        themes.activate(ctx, session.config.ui_scale);
        // Fonts: symbols the interface font lacks fall back to the bundled monospace font.
        crate::ui::theme::install_fonts(ctx);
        // Layout: Ctrl+plus/minus/0 are the registered `ui.scale.step` (keyboard.rs), not egui's
        // own zoom keys, so the scale is saved and goes through the same range.
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        let (midi_tx, midi_rx) = crossbeam_channel::bounded(4096);
        let mut app = Self {
            session,
            browser_ui: BrowserView::default(),
            midi: MidiState {
                conn: None,
                rx: midi_rx,
                tx: midi_tx,
                dispatcher: Dispatcher::new(&djcraft_midi::mapping::default_mapping()),
                mapping: djcraft_midi::mapping::default_mapping(),
                mapping_path: None,
                learn: None,
                learn_deck: 0,
                last_msg: None,
                devices: djcraft_midi::list_inputs(),
                error: None,
                activity: Instant::now() - Duration::from_secs(10),
                feedback: Default::default(),
            },
            show_settings: false,
            hid_ui: Default::default(),
            show_midi: false,
            show_about: false,
            show_shortcuts: false,
            fullscreen: false,
            frame_count: 0,
            view: Default::default(),
            viewport_cmds: Vec::new(),
            control: None,
            control_access: control_access(&cli),
            themes,
            video: crate::video::VideoApp::default(),
            egui_ctx: Some(ctx.clone()),
        };
        app.load_midi_mapping();
        app.connect_midi();
        if let Some(port) = cli.control_port {
            app.start_control(port, &Paths::detect().config_dir.join("control-token"));
        }
        for folder in cli.add_folders {
            app.session.add_library_folder(folder);
        }
        // Imports run one after another on a background thread.
        app.run_cli_imports(cli_imports);
        for (i, file) in cli.files.into_iter().enumerate().take(djcraft_engine::NUM_DECKS) {
            if i >= app.visible_decks() {
                app.session.config.decks = 4;
            }
            app.session.load_path_to_deck(i, &file);
        }
        app
    }

    fn open_session() -> Session {
        match Session::open(SessionOptions::desktop()) {
            Ok(s) => s,
            Err(e) => {
                // Only an in-memory database can fail here; try once more without the device.
                log::error!("session: {e}");
                let mut opts = SessionOptions::desktop();
                opts.library = djcraft_session::LibraryLocation::Memory;
                opts.audio = djcraft_session::AudioMode::Silent;
                match Session::open(opts) {
                    Ok(s) => s,
                    Err(e) => {
                        eprintln!("djcraft: cannot start: {e}");
                        std::process::exit(1);
                    }
                }
            }
        }
    }

    /// Open the control channel on `127.0.0.1:port` and print where clients find it.
    pub(crate) fn start_control(&mut self, port: u16, token_file: &Path) {
        match ControlServer::start(port, token_file) {
            Ok(server) => {
                println!("DJCRAFT_CONTROL_PORT={}", server.port);
                println!("DJCRAFT_CONTROL_TOKEN_FILE={}", server.token_file.display());
                log::info!("control channel on {}; files: {}", server.addr, self.control_access.describe());
                self.control = Some(server);
            }
            Err(e) => {
                log::error!("{e}");
                self.set_status(en!("Control channel not started: {e}", e = e));
            }
        }
    }

    /// Answer control channel requests (once per frame).
    pub(crate) fn poll_control(&mut self) {
        let Some(server) = self.control.take() else {
            return;
        };
        server.poll(|method, params| self.handle_control_confined(method, params));
        self.control = Some(server);
    }

    /// Run one control channel request with the session's file access set to what the channel
    /// may touch, then give the operator's own (unconfined) access back.
    fn handle_control_confined(&mut self, method: &str, params: &Value) -> Value {
        let own = std::mem::replace(&mut self.session.access, self.control_access.clone());
        let reply = self.handle_control_request(method, params);
        self.session.access = own;
        reply
    }

    fn handle_control_request(&mut self, method: &str, params: &Value) -> Value {
        use djcraft_session::control::{reply_err, reply_ok};
        match method {
            "engine.execute" | "command" => {
                let Some(id) = params.get("command").and_then(Value::as_str) else {
                    return reply_err("`engine.execute` needs a string `command`");
                };
                let p = params.get("params").cloned().unwrap_or(Value::Null);
                match self.execute(id, &p) {
                    Ok(v) => reply_ok(v),
                    Err(e) => reply_err(e.to_string()),
                }
            }
            "engine.commands" => {
                let filter = params.get("filter").and_then(Value::as_str).unwrap_or("").to_string();
                let list: Vec<Value> = self
                    .list_commands()
                    .into_iter()
                    .filter(|c| c["id"].as_str().is_some_and(|id| id.contains(&filter)))
                    .collect();
                reply_ok(Value::Array(list))
            }
            "ui.inspect" => reply_ok(serde_json::json!({
                "settings": self.show_settings,
                "midi": self.show_midi,
                "about": self.show_about,
                "shortcuts": self.show_shortcuts,
                "fullscreen": self.fullscreen,
                "frames": self.frame_count,
                "midi_input": self.midi.conn.as_ref().map(|c| c.name.clone()),
            })),
            "app.quit" => {
                self.viewport_cmds.push(egui::ViewportCommand::Close);
                reply_ok(serde_json::json!({"ok": true}))
            }
            _ => match djcraft_session::control::handle_session(&mut self.session, method, params) {
                Some(reply) => reply,
                None => {
                    reply_err(format!("unknown method `{}`", method.chars().take(64).collect::<String>()))
                }
            },
        }
    }

    /// Run a registered command: a window command, otherwise a session command.
    pub fn execute(&mut self, id: &str, params: &Value) -> Result<Value, djcraft_session::CommandError> {
        if let Some(spec) = crate::ui_commands::all().find(|c| c.id == id) {
            return djcraft_session::registry::execute_spec(spec, self, params);
        }
        djcraft_session::commands::execute(&mut self.session, id, params)
    }

    /// Show a message in the status line (not engine or library state, so panels may write it).
    pub fn set_status(&mut self, msg: impl Into<String>) {
        self.session.set_status(msg);
    }

    /// Run a command for a shortcut or control; failures go to the status bar.
    pub fn run(&mut self, id: &str, params: Value) {
        if let Err(e) = self.execute(id, &params) {
            log::debug!("{e}");
            self.set_status(e.to_string());
        }
    }

    /// Every command: the window's and the session's.
    pub fn list_commands(&self) -> Vec<Value> {
        let mut out: Vec<Value> = crate::ui_commands::all().map(|c| c.describe(self)).collect();
        out.extend(djcraft_session::commands::list(&self.session));
        out
    }

    /// Re-read the browser and the smart playlists.
    pub fn refresh_browser(&mut self) {
        self.session.refresh_browser();
    }

    /// Run `--import-*` command-line requests (one after another, in the background). These are
    /// the operator's own paths, so they skip the command registry's JSON (and its UTF-8 paths).
    fn run_cli_imports(&mut self, imports: Vec<(djcraft_library::import::ImportKind, PathBuf)>) {
        for (kind, path) in imports {
            djcraft_session::import::start(&mut self.session, kind, path);
        }
    }

    // ------------------------------------------------------------------
    // MIDI
    // ------------------------------------------------------------------

    pub fn load_midi_mapping(&mut self) {
        let path = self.config.midi_mapping.clone().or_else(|| {
            let p = self.paths.mappings_dir().join("default.toml");
            p.exists().then_some(p)
        });
        let mapping = match &path {
            Some(p) => match Mapping::load(p) {
                Ok(m) => m,
                Err(e) => {
                    self.midi.error = Some(en!("Mapping load failed: {e}", e = e));
                    djcraft_midi::mapping::default_mapping()
                }
            },
            None => djcraft_midi::mapping::default_mapping(),
        };
        self.midi.dispatcher = Dispatcher::new(&mapping);
        self.midi.mapping = mapping;
        self.midi.mapping_path = path;
    }

    pub fn save_midi_mapping(&mut self) {
        let path =
            self.midi.mapping_path.clone().unwrap_or_else(|| self.paths.mappings_dir().join("default.toml"));
        let _ = std::fs::create_dir_all(path.parent().unwrap_or(Path::new(".")));
        match self.midi.mapping.save(&path) {
            Ok(()) => {
                self.midi.mapping_path = Some(path.clone());
                self.session.config.midi_mapping = Some(path);
                self.session.save_config();
                self.set_status(en!("MIDI mapping saved"));
            }
            Err(e) => self.set_status(en!("Mapping save failed: {e}", e = e)),
        }
    }

    pub fn connect_midi(&mut self) {
        self.midi.conn = None;
        self.midi.error = None;
        if let Some(name) = self.config.midi_device.clone() {
            match MidiConnection::open(&name, self.midi.tx.clone()) {
                Ok(c) => {
                    log::info!("MIDI connected: {}", c.name);
                    self.midi.conn = Some(c);
                }
                Err(e) => self.midi.error = Some(e.to_string()),
            }
        }
        self.connect_midi_output();
    }

    fn poll_midi(&mut self) {
        let msgs: Vec<RawMidi> = self.midi.rx.try_iter().collect();
        for msg in msgs {
            self.midi.activity = Instant::now();
            self.midi.last_msg = Some((msg, Instant::now()));
            if self.midi.feedback.learn.is_some() {
                if let Some((kind, channel, number, _v, pressed)) = Dispatcher::decode(&msg) {
                    if pressed || kind != djcraft_midi::ControlKind::Note {
                        self.learn_output(kind, channel, number);
                    }
                }
                continue;
            }
            if let Some(action) = self.midi.learn {
                if let Some((kind, channel, number, _v, pressed)) = Dispatcher::decode(&msg) {
                    if !pressed && kind == djcraft_midi::ControlKind::Note {
                        continue; // bind on press, not release
                    }
                    let (name, deck, index, value) = action_to_fields(action);
                    let mode = if action.is_continuous() {
                        if action == (Action::Jog { deck: deck.unwrap_or(1) - 1 }) {
                            djcraft_midi::Mode::Jog
                        } else if action == Action::BrowseScroll {
                            djcraft_midi::Mode::Relative
                        } else {
                            djcraft_midi::Mode::Absolute
                        }
                    } else {
                        djcraft_midi::Mode::Button
                    };
                    let control = djcraft_midi::ControlMap {
                        kind,
                        channel,
                        number,
                        action: name,
                        deck,
                        index,
                        value,
                        mode,
                        shift: None,
                        sensitivity: None,
                    };
                    self.midi.mapping.bind(kind, channel, number, None, control);
                    self.midi.dispatcher = Dispatcher::new(&self.midi.mapping);
                    self.midi.learn = None;
                    self.set_status(en!("Learned {action}", action = format!("{action:?}")));
                }
                continue;
            }
            let events = self.midi.dispatcher.dispatch(&msg);
            for ev in events {
                self.midi.feedback.observe(&ev);
                self.handle_control(ev);
            }
        }
    }

    /// Apply a controller event (MIDI, and keyboard shortcuts) through the command registry.
    pub fn handle_control(&mut self, ev: ControlEvent) {
        if let Some((id, params)) = djcraft_session::midi_bridge::translate(&ev) {
            self.run(id, params);
        }
    }
}

impl eframe::App for DjCraftApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.frame_count += 1;
        self.session.tick();
        self.poll_midi();
        self.update_midi_feedback();
        self.poll_control();
        if self.browser.dirty {
            self.refresh_browser();
        }
        for cmd in self.viewport_cmds.drain(..) {
            ctx.send_viewport_cmd(cmd);
        }

        // Themes: hot reload of user theme files.
        if let Some(msg) = self.themes.poll(ctx, self.config.ui_scale) {
            self.set_status(msg);
        }

        crate::keyboard::handle(self, ctx);
        crate::video::tick(self, ctx);
        crate::ui::draw(self, ctx);

        // Smooth animation: redraw continuously (waveforms, meters).
        ctx.request_repaint_after(Duration::from_millis(16));
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.shutdown_midi_feedback();
        self.session.shutdown();
    }
}

pub(crate) fn action_to_fields(a: Action) -> (String, Option<usize>, Option<usize>, Option<f64>) {
    use Action::{
        AutoLoop, BeatJump, BendDown, BendUp, BrowseDown, BrowseScroll, BrowseUp, Crossfader, Cue, CuePlay,
        DeleteHotCue, EqHigh, EqLow, EqMid, Filter, FxEnable, FxMix, FxNext, FxParam, Gain, HeadphoneMix,
        HeadphoneVolume, HotCue, Jog, JogTouch, KeyLock, LoadTrack, LoopDouble, LoopHalve, LoopIn, LoopOut,
        Master, MasterVolume, Pfl, Play, Quantize, Record, Reloop, Reverse, SamplerPad, SamplerStop,
        SamplerVolume, Shift, Slip, Sync, Tempo, TempoReset, Volume,
    };
    let d = |x: usize| Some(x + 1);
    let i = |x: usize| Some(x + 1);
    match a {
        Play { deck } => ("play".into(), d(deck), None, None),
        Cue { deck } => ("cue".into(), d(deck), None, None),
        CuePlay { deck } => ("cue_play".into(), d(deck), None, None),
        Sync { deck } => ("sync".into(), d(deck), None, None),
        Master { deck } => ("master".into(), d(deck), None, None),
        HotCue { deck, index } => ("hot_cue".into(), d(deck), i(index), None),
        DeleteHotCue { deck, index } => ("delete_hot_cue".into(), d(deck), i(index), None),
        AutoLoop { deck, beats } => ("auto_loop".into(), d(deck), None, Some(beats)),
        LoopIn { deck } => ("loop_in".into(), d(deck), None, None),
        LoopOut { deck } => ("loop_out".into(), d(deck), None, None),
        Reloop { deck } => ("reloop".into(), d(deck), None, None),
        LoopHalve { deck } => ("loop_halve".into(), d(deck), None, None),
        LoopDouble { deck } => ("loop_double".into(), d(deck), None, None),
        BeatJump { deck, beats } => ("beat_jump".into(), d(deck), None, Some(beats as f64)),
        KeyLock { deck } => ("keylock".into(), d(deck), None, None),
        Slip { deck } => ("slip".into(), d(deck), None, None),
        Quantize { deck } => ("quantize".into(), d(deck), None, None),
        Reverse { deck } => ("reverse".into(), d(deck), None, None),
        Tempo { deck } => ("tempo".into(), d(deck), None, None),
        TempoReset { deck } => ("tempo_reset".into(), d(deck), None, None),
        BendUp { deck } => ("bend_up".into(), d(deck), None, None),
        BendDown { deck } => ("bend_down".into(), d(deck), None, None),
        Jog { deck } => ("jog".into(), d(deck), None, None),
        JogTouch { deck } => ("jog_touch".into(), d(deck), None, None),
        Volume { deck } => ("volume".into(), d(deck), None, None),
        Gain { deck } => ("gain".into(), d(deck), None, None),
        EqLow { deck } => ("eq_low".into(), d(deck), None, None),
        EqMid { deck } => ("eq_mid".into(), d(deck), None, None),
        EqHigh { deck } => ("eq_high".into(), d(deck), None, None),
        Filter { deck } => ("filter".into(), d(deck), None, None),
        Pfl { deck } => ("pfl".into(), d(deck), None, None),
        Crossfader => ("crossfader".into(), None, None, None),
        MasterVolume => ("master_volume".into(), None, None, None),
        HeadphoneVolume => ("headphone_volume".into(), None, None, None),
        HeadphoneMix => ("headphone_mix".into(), None, None, None),
        FxEnable { deck, slot } => ("fx_enable".into(), d(deck), i(slot), None),
        FxParam { deck, slot, index } => ("fx_param".into(), d(deck), i(slot), Some(index as f64 + 1.0)),
        FxMix { deck, slot } => ("fx_mix".into(), d(deck), i(slot), None),
        FxNext { deck, slot } => ("fx_next".into(), d(deck), i(slot), None),
        SamplerPad { index } => ("sampler_pad".into(), None, i(index), None),
        SamplerStop { index } => ("sampler_stop".into(), None, i(index), None),
        SamplerVolume => ("sampler_volume".into(), None, None, None),
        LoadTrack { deck } => ("load".into(), d(deck), None, None),
        BrowseScroll => ("browse".into(), None, None, None),
        BrowseUp => ("browse_up".into(), None, None, None),
        BrowseDown => ("browse_down".into(), None, None, None),
        Record => ("record".into(), None, None, None),
        Action::Broadcast => ("broadcast".into(), None, None, None),
        Shift => ("shift".into(), None, None, None),
        Action::Automix => ("automix".into(), None, None, None),
        Action::AutomixSkip => ("automix_skip".into(), None, None, None),
        Action::DvsMode { deck } => ("dvs_mode".into(), d(deck), None, None),
        Action::DvsModeSet { deck, mode } => {
            let name = ["dvs_internal", "dvs_absolute", "dvs_relative", "dvs_through"].get(mode).copied();
            (name.unwrap_or("dvs_internal").into(), d(deck), None, None)
        }
        Action::PadMode { deck, mode } => ("pad_mode".into(), d(deck), None, Some(mode as f64 + 1.0)),
        Action::PadModeNext { deck } => ("pad_mode_next".into(), d(deck), None, None),
        Action::Pad { deck, index } => ("pad".into(), d(deck), i(index), None),
        a @ (Action::StemGain { .. }
        | Action::StemMute { .. }
        | Action::StemSolo { .. }
        | Action::StemAcapella { .. }
        | Action::StemInstrumental { .. }) => crate::stems::action_fields(a),
        a @ (Action::StemFilter { .. } | Action::StemFxRoute { .. } | Action::StemFxReset { .. }) => {
            djcraft_session::stem_fx::action_fields(a)
        }
        Action::VideoCrossfader => ("video_crossfader".into(), None, None, None),
        Action::VideoTransition => ("video_transition".into(), None, None, None),
        Action::VideoOutput => ("video_output".into(), None, None, None),
        Action::VideoLink => ("video_link".into(), None, None, None),
        Action::VideoOverlay => ("video_overlay".into(), None, None, None),
        Action::None => ("none".into(), None, None, None),
    }
}
