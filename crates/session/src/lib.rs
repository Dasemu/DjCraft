#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unimplemented,
    clippy::todo,
    clippy::unreachable
)]
//! A DjCraft session without a window.
//!
//! [`Session`] owns everything an automation client needs: the engine and its audio stream (a
//! device, the silent driver, or an offline engine rendered on demand), the library, the track
//! loader, and the deck, mixer, FX and sampler parameters. The desktop app draws a `Session`;
//! the command registry ([`commands`]) changes it. Keyboard shortcuts, MIDI, the CLI, the MCP
//! server and the app's control channel all run the same registered commands, so each action has
//! one implementation and every feature works without the GUI.

pub mod access;
pub mod automix;
pub mod automix_commands; // Automix: state and "automix this list"
pub mod broadcast;
pub mod commands;
pub mod config;
pub mod control;
pub mod dvs;
pub mod grid;
pub mod hid;
pub mod import;
pub mod inspect;
pub mod language; // Translations
pub mod library_folders; // Library folders: status, checks, missing tracks
pub mod loader;
pub mod midi_bridge;
pub mod panel_commands;
pub mod performance;
pub mod plugins;
pub mod queue;
pub mod registry;
pub mod render;
pub mod settings;
pub mod state;
pub mod stem_fx;
pub mod stems;
pub mod timecode_job; // timecode file generation as a background job
pub mod video;
pub mod video_fx;

pub use access::FileAccess;
pub use config::{AppConfig, Paths, TEMPO_RANGES};
use djcraft_i18n::{en, enn};
pub use registry::{CommandError, CommandSpec, ParamSpec, ParamType};
pub use state::{
    deck_letter, eq_to_knob, fmt_time_short, knob_to_eq, Browser, Deck, FxSlot, Mixer, Pad, SidebarTab,
    AUTO_LOOP_SIZES,
};

use crate::loader::{LoadRequest, LoadResult, LoadTarget, Loader};
use djcraft_engine::audio_io::AudioStream;
use djcraft_engine::{Command, Engine, EngineHandle, FxTarget, NUM_DECKS, NUM_FX_SLOTS, NUM_SAMPLER_PADS};
use djcraft_library::{Library, ScanEvent, Scanner, TrackRow};
use parking_lot::Mutex;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How the session produces audio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioMode {
    /// The configured output device, or the silent driver when it cannot be opened.
    Device,
    /// The silent driver: real time, nothing is heard.
    Silent,
    /// No clock: the engine renders only when [`Session::advance`] asks it to. Deterministic,
    /// for scripted mixes and tests.
    Offline,
}

/// Where the library database lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LibraryLocation {
    /// The desktop app's database (`Paths::library_db`).
    Default,
    /// A database file.
    File(PathBuf),
    /// A fresh in-memory database.
    Memory,
}

/// How to open a session.
pub struct SessionOptions {
    pub paths: Paths,
    /// Settings; `None` loads them from `paths`.
    pub config: Option<AppConfig>,
    pub audio: AudioMode,
    pub library: LibraryLocation,
    pub access: FileAccess,
    /// Save settings changes (automix on/off, DVS settings) to the settings file.
    pub persist_config: bool,
    /// Analyse library tracks left unanalysed by an earlier run.
    pub analyse_pending: bool,
}

impl SessionOptions {
    /// The desktop app: saved settings, the audio device, the app's library.
    pub fn desktop() -> Self {
        Self {
            paths: Paths::detect(),
            config: None,
            audio: AudioMode::Device,
            library: LibraryLocation::Default,
            access: FileAccess::Unconfined,
            persist_config: true,
            analyse_pending: true,
        }
    }

    /// A headless, offline session with default settings that saves nothing but the library.
    pub fn headless(library: LibraryLocation, access: FileAccess) -> Self {
        Self {
            paths: Paths::detect(),
            config: Some(AppConfig::default()),
            audio: AudioMode::Offline,
            library,
            access,
            persist_config: false,
            analyse_pending: false,
        }
    }
}

/// A running DjCraft session.
pub struct Session {
    pub paths: Paths,
    pub config: AppConfig,
    pub engine: EngineHandle,
    pub stream: Option<AudioStream>,
    /// The engine itself when the session renders offline.
    offline: Option<Box<Engine>>,
    pub audio_mode: AudioMode,
    pub audio_error: Option<String>,
    pub library: Arc<Mutex<Library>>,
    pub loader: Loader,
    pub decks: Vec<Deck>,
    pub mixer: Mixer,
    pub master_fx: [FxSlot; NUM_FX_SLOTS],
    pub pads: Vec<Pad>,
    pub browser: Browser,
    pub focused_deck: usize,
    pub recording_path: Option<PathBuf>,
    pub status: String,
    pub status_time: Instant,
    pub audio_devices: Vec<djcraft_engine::AudioDeviceInfo>,
    pub last_cue_save: Instant,
    pub broadcast: broadcast::BroadcastUi,
    pub queue: queue::QueueState,
    pub dvs: dvs::DvsApp,
    /// Hosted CLAP effect plugins.
    pub plugins: plugins::PluginsApp,
    /// Video decks: per-deck movie players and the video mixer (`video.*` commands).
    pub video: video::VideoState,
    /// Library imports running in the background (live sessions).
    pub imports: import::ImportJobs,
    // ---- HID controllers ----
    /// HID controller connection, mapping and learn state.
    pub hid: hid::HidState,
    pub access: FileAccess,
    pub persist_config: bool,
    render: render::Render,
    /// Stem separation jobs per deck.
    pub stems: stems::StemJobs,
    // ---- timecode file generation (background job) ----
    pub timecode_jobs: timecode_job::TimecodeJobs,
}

impl Session {
    /// Open a session.
    pub fn open(opts: SessionOptions) -> Result<Session, String> {
        let SessionOptions { paths, config, audio, library, access, persist_config, analyse_pending } = opts;
        let config = config.unwrap_or_else(|| AppConfig::load(&paths));
        language::apply(&config.language); // Translations
        let library = match &library {
            LibraryLocation::Memory => Library::open_in_memory().map_err(|e| en!("library: {e}", e = e))?,
            LibraryLocation::Default | LibraryLocation::File(_) => {
                let path = match &library {
                    LibraryLocation::File(p) => p.clone(),
                    _ => paths.library_db(),
                };
                match Library::open(&path) {
                    Ok(l) => l,
                    Err(e) => {
                        log::error!("library open failed ({e}); using in-memory database");
                        Library::open_in_memory().map_err(|e| en!("library: {e}", e = e))?
                    }
                }
            }
        };
        let library = Arc::new(Mutex::new(library));
        let (stream, engine, offline, audio_error) = Self::open_audio(&config, audio);
        let (roots, playlists, track_count) = {
            let lib = library.lock();
            (
                lib.roots().unwrap_or_default(),
                lib.playlists().unwrap_or_default(),
                lib.track_count().unwrap_or(0),
            )
        };
        let mut session = Session {
            decks: (0..NUM_DECKS).map(|i| Deck::new(&config, i)).collect(),
            mixer: Mixer::default(),
            master_fx: [FxSlot::default(); NUM_FX_SLOTS],
            pads: (0..NUM_SAMPLER_PADS).map(|_| Pad { volume: 1.0, ..Default::default() }).collect(),
            browser: Browser::new(playlists, roots, track_count),
            focused_deck: 0,
            recording_path: None,
            status: String::new(),
            status_time: Instant::now(),
            audio_devices: if audio == AudioMode::Offline {
                Vec::new()
            } else {
                djcraft_engine::audio_io::list_output_devices()
            },
            last_cue_save: Instant::now(),
            broadcast: Default::default(),
            queue: queue::QueueState::new(config.automix),
            dvs: dvs::DvsApp::default(),
            plugins: Default::default(),
            video: Default::default(),
            imports: Default::default(),
            hid: Default::default(),
            paths,
            config,
            engine,
            stream,
            offline,
            audio_mode: audio,
            audio_error,
            library,
            loader: Loader::new(),
            access,
            persist_config,
            render: render::Render::default(),
            stems: Default::default(),
            timecode_jobs: Default::default(),
        };
        session.push_initial_state();
        session.init_hid(); // HID controllers
        if let Some(e) = session.audio_error.clone() {
            session.set_status(en!("No audio device ({e}). Running silently; check Settings → Audio", e = e));
        }
        // Library folders: the desktop app checks its folders on its own (start-up, every few minutes).
        library_folders::on_open(&mut session, analyse_pending);
        Ok(session)
    }

    fn open_audio(
        config: &AppConfig,
        mode: AudioMode,
    ) -> (Option<AudioStream>, EngineHandle, Option<Box<Engine>>, Option<String>) {
        let rate = config.audio.sample_rate.clamp(8_000, 384_000);
        match mode {
            AudioMode::Offline => {
                let (engine, h) = Engine::new(rate);
                (None, h, Some(Box::new(engine)), None)
            }
            AudioMode::Silent => {
                let (engine, h) = Engine::new(rate);
                match AudioStream::open_null(rate, engine) {
                    Ok(stream) => (Some(stream), h, None, None),
                    Err(e) => (None, h, None, Some(e.to_string())),
                }
            }
            AudioMode::Device => {
                let mut handle: Option<EngineHandle> = None;
                let opened = AudioStream::open(&config.audio, |sr, _ch| {
                    let (engine, h) = Engine::new(sr);
                    handle = Some(h);
                    engine
                });
                match (opened, handle) {
                    (Ok(stream), Some(h)) => {
                        log::info!(
                            "audio: {} @ {} Hz, {} ch",
                            stream.device_name,
                            stream.sample_rate,
                            stream.channels
                        );
                        (Some(stream), h, None, None)
                    }
                    (opened, _) => {
                        let e = match opened {
                            Ok(_) => en!("the audio device did not start the engine"),
                            Err(e) => e.to_string(),
                        };
                        log::error!("audio open failed: {e}; running the silent fallback driver");
                        let (engine, h) = Engine::new(rate);
                        match AudioStream::open_null(rate, engine) {
                            Ok(stream) => (Some(stream), h, None, Some(e)),
                            Err(fallback) => (None, h, None, Some(format!("{e}; {fallback}"))),
                        }
                    }
                }
            }
        }
    }

    /// Re-open the audio device with the current config and reload decks.
    pub fn restart_audio(&mut self) {
        self.save_all_cues();
        // The broadcast tap belongs to the old engine: stop, and resume on the new one.
        let was_live = broadcast::stop(self);
        self.stream = None;
        self.offline = None;
        let (stream, engine, offline, err) = Self::open_audio(&self.config, self.audio_mode);
        self.stream = stream;
        self.engine = engine;
        self.offline = offline;
        self.audio_error = err;
        self.push_initial_state();
        if was_live {
            broadcast::start(self);
        }
        // The decks' files were let in when they were loaded; restarting the audio does not
        // ask again (a confined session would otherwise drop the operator's own tracks).
        let access = std::mem::take(&mut self.access);
        for d in 0..NUM_DECKS {
            if let Some(path) = self.decks[d].path.clone() {
                self.load_path_to_deck(d, &path);
            }
        }
        self.access = access;
        if self.audio_mode != AudioMode::Offline {
            self.audio_devices = djcraft_engine::audio_io::list_output_devices();
        }
        match (&self.audio_error, &self.stream) {
            (Some(e), _) => self.set_status(en!("Audio error: {e} (running silently)", e = e)),
            (None, Some(s)) => {
                let msg = en!("Audio: {device} @ {rate} Hz", device = s.device_name, rate = s.sample_rate);
                self.set_status(msg);
            }
            _ => {}
        }
    }

    /// Send the session's parameters to a (fresh) engine.
    fn push_initial_state(&mut self) {
        let curve = self.config.crossfader_curve();
        self.send(Command::SetCrossfaderCurve(curve));
        self.send(Command::SetCrossfader(self.mixer.crossfader));
        self.send(Command::SetMasterVolume(self.mixer.master));
        self.send(Command::SetHeadphoneVolume(self.mixer.headphone_vol));
        self.send(Command::SetHeadphoneMix(self.mixer.headphone_mix));
        self.send(Command::SamplerMasterVolume(self.mixer.sampler_vol));
        self.send(Command::SetLimiter(self.config.limiter));
        for d in 0..NUM_DECKS {
            let deck = self.decks[d].clone();
            self.send(Command::SetGain(d, deck.gain_db));
            self.send(Command::SetEq(d, deck.eq[0], deck.eq[1], deck.eq[2]));
            self.send(Command::SetFilter(d, deck.filter));
            self.send(Command::SetVolume(d, deck.volume));
            self.send(Command::SetKeyLock(d, deck.keylock));
            self.send(Command::SetSlip(d, deck.slip));
            self.send(Command::SetQuantize(d, deck.quantize));
            self.send(Command::SetCrossfaderAssign(d, deck.xfader_assign));
            let range = self.config.tempo_range;
            self.send(Command::SetTempo(d, deck.tempo_ratio(range)));
            for (s, fx) in deck.fx.iter().enumerate() {
                self.push_fx(FxTarget::Deck(d), s, fx);
            }
            stems::push_state(self, d);
            // An offline engine has a bounded command queue and no clock: apply as we go.
            self.settle();
        }
        for (s, fx) in self.master_fx.iter().copied().enumerate() {
            self.push_fx(FxTarget::Master, s, &fx);
        }
        for (i, pad) in self.pads.iter().enumerate() {
            self.send(Command::SamplerVolume(i, pad.volume));
            self.send(Command::SamplerLoop(i, pad.looped));
        }
        dvs::on_engine_started(self);
        plugins::on_engine_started(self);
        self.settle();
    }

    fn push_fx(&self, target: FxTarget, slot: usize, fx: &FxSlot) {
        self.send(Command::FxSelect(target, slot, fx.kind));
        self.send(Command::FxParam(target, slot, 0, fx.params[0]));
        self.send(Command::FxParam(target, slot, 1, fx.params[1]));
        self.send(Command::FxMix(target, slot, fx.mix));
        self.send(Command::FxEnable(target, slot, fx.enabled));
    }

    #[inline]
    pub fn send(&self, cmd: Command) {
        self.engine.send(cmd);
    }

    /// Offline sessions: apply queued engine commands and publish the engine state now, without
    /// rendering audio. Live sessions: nothing (the audio thread does it every callback).
    pub fn settle(&mut self) {
        if let Some(engine) = self.offline.as_mut() {
            engine.process(&mut [], 2);
        }
    }

    /// Whether the session renders offline.
    pub fn is_offline(&self) -> bool {
        self.offline.is_some()
    }

    pub fn set_status(&mut self, msg: impl Into<String>) {
        self.status = msg.into();
        self.status_time = Instant::now();
    }

    pub fn sample_rate(&self) -> u32 {
        self.engine.sample_rate()
    }

    pub fn visible_decks(&self) -> usize {
        self.config.decks.clamp(2, 4)
    }

    /// Save the settings file, unless this session does not persist settings.
    pub fn save_config(&self) {
        if self.persist_config {
            self.config.save(&self.paths);
        }
    }

    // ------------------------------------------------------------------
    // Housekeeping
    // ------------------------------------------------------------------

    /// One step of background work: finished loads, scanner progress, played marks, automix,
    /// broadcast metadata, grid and cue persistence. The app calls it once per frame; headless
    /// drivers after each command and while rendering.
    pub fn tick(&mut self) {
        for res in self.loader.poll() {
            self.handle_load_result(res);
        }
        self.poll_scanner();
        library_folders::tick(self); // Library folders: automatic checks
        import::poll(self);
        stems::poll(self);
        timecode_job::poll(self);
        self.engine.collect_garbage();
        self.mark_played_if_needed();
        self.tick_automix();
        self.release_expired_jog_bend();
        broadcast::tick(self);
        plugins::tick(self);
        video::tick(self);
        self.hid_tick(); // HID controllers
        self.perf_housekeeping();
        if self.last_cue_save.elapsed() > Duration::from_secs(20) {
            self.save_all_cues();
            self.last_cue_save = Instant::now();
        }
        self.settle();
    }

    /// Render `secs` of audio on an offline session (feeding an active render file), running
    /// [`Session::tick`] every block. Returns the number of frames rendered.
    pub fn advance(&mut self, secs: f64) -> Result<u64, String> {
        if self.offline.is_none() {
            return Err(en!("advance needs an offline session; a live session runs on its own clock"));
        }
        if !secs.is_finite() || secs < 0.0 {
            return Err(en!("seconds must be a finite number ≥ 0"));
        }
        let sr = f64::from(self.sample_rate());
        let total = (secs * sr).round() as u64;
        let block = 1024usize;
        let mut buf = vec![0.0f32; block * 2];
        let mut done = 0u64;
        while done < total {
            let n = (total - done).min(block as u64) as usize;
            let out = &mut buf[..n * 2];
            if let Some(engine) = self.offline.as_mut() {
                engine.process(out, 2);
            }
            self.render.write(out)?;
            done += n as u64;
            // Automix: the offline session's clock.
            self.queue.offline_secs += n as f64 / sr;
            // Background work at roughly UI frame rate in audio time.
            if (done / block as u64).is_multiple_of(16) {
                self.tick();
            }
        }
        self.tick();
        Ok(total)
    }

    /// Refresh the browser rows when the library changed.
    pub fn refresh_browser_if_dirty(&mut self) {
        if self.browser.dirty {
            self.refresh_browser();
        }
    }

    fn mark_played_if_needed(&mut self) {
        for d in 0..NUM_DECKS {
            if self.decks[d].played_marked || self.decks[d].loading {
                continue;
            }
            let st = &self.engine.shared().decks[d];
            if st.playing.load(Ordering::Relaxed) && st.position.get() > self.sample_rate() as f64 * 5.0 {
                if let Some(id) = self.decks[d].library_id {
                    let _ = self.library.lock().mark_played(id, d);
                    self.browser.dirty = true;
                }
                self.decks[d].played_marked = true;
            }
        }
    }

    fn release_expired_jog_bend(&mut self) {
        for d in 0..NUM_DECKS {
            if let Some(t) = self.decks[d].jog_last_time {
                if t.elapsed() > Duration::from_millis(80) {
                    self.decks[d].jog_last_time = None;
                    if self.decks[d].bend_dir == 0 {
                        self.send(Command::SetBend(d, 1.0));
                    }
                }
            }
        }
    }

    /// Persist cues and settings and stop recording and streaming (on exit).
    pub fn shutdown(&mut self) {
        library_folders::shutdown(self); // Library folders: cancel a running scan
        stems::shutdown(self);
        self.save_all_cues();
        if self.engine.is_recording() {
            let _ = self.engine.stop_recording();
        }
        broadcast::stop(self);
        let _ = self.render.finish();
        plugins::on_exit(self);
        self.shutdown_hid(); // HID controllers
        self.save_config();
    }

    // ------------------------------------------------------------------
    // Loading
    // ------------------------------------------------------------------

    /// Hand a load to the loader (offline sessions load right away), unless the path may not be
    /// read; then the target reports the refusal.
    fn request_load(&mut self, req: LoadRequest) {
        if let Err(e) = self.access.read(&req.path) {
            self.handle_load_result(LoadResult {
                target: req.target,
                track: None,
                analysis: None,
                error: Some(e),
                mix_points: None,
            });
            return;
        }
        if self.offline.is_some() {
            let res = loader::load(req);
            self.handle_load_result(res);
        } else {
            self.loader.request(req);
        }
    }

    pub fn load_row_to_deck(&mut self, deck: usize, row: &TrackRow) {
        if deck >= NUM_DECKS {
            return;
        }
        // Re-read the row so an edited beat grid (BPM / first beat) is used.
        let fresh = self.library.lock().track(row.id).ok().flatten();
        let row = fresh.as_ref().unwrap_or(row);
        // Library folders: a track whose file is missing is not loaded (the deck keeps its track).
        if let Err(e) = library_folders::check_present(self, row) {
            self.set_status(e);
            return;
        }
        let waveform = if row.analyzed { self.library.lock().waveform(row.id).ok().flatten() } else { None };
        self.save_deck_cues(deck);
        self.decks[deck].perf.clear_track();
        let d = &mut self.decks[deck];
        d.loading = true;
        d.error = None;
        d.title = row.title.clone();
        d.artist = row.artist.clone();
        d.path = Some(PathBuf::from(&row.path));
        d.library_id = Some(row.id);
        d.played_marked = false;
        self.focused_deck = deck;
        let req = LoadRequest {
            target: LoadTarget::Deck(deck),
            path: PathBuf::from(&row.path),
            row: Some(row.clone()),
            waveform,
            engine_rate: self.sample_rate(),
            auto_gain: self.config.auto_gain,
        };
        self.request_load(req);
    }

    pub fn load_path_to_deck(&mut self, deck: usize, path: &Path) {
        if deck >= NUM_DECKS {
            return;
        }
        let row = self.library.lock().track_by_path(path).ok().flatten();
        match row {
            Some(r) => self.load_row_to_deck(deck, &r),
            None => {
                self.save_deck_cues(deck);
                self.decks[deck].perf.clear_track();
                let d = &mut self.decks[deck];
                d.loading = true;
                d.error = None;
                d.title = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                d.artist.clear();
                d.path = Some(path.to_path_buf());
                d.library_id = None;
                d.played_marked = false;
                let req = LoadRequest {
                    target: LoadTarget::Deck(deck),
                    path: path.to_path_buf(),
                    row: None,
                    waveform: None,
                    engine_rate: self.sample_rate(),
                    auto_gain: self.config.auto_gain,
                };
                self.request_load(req);
            }
        }
    }

    pub fn load_selected_to_deck(&mut self, deck: usize) {
        if let Some(row) = self.browser.selected.and_then(|i| self.browser.rows.get(i).cloned()) {
            self.load_row_to_deck(deck, &row);
        }
    }

    pub fn load_sample(&mut self, pad: usize, path: &Path) {
        if pad >= NUM_SAMPLER_PADS {
            return;
        }
        self.pads[pad].loading = true;
        self.pads[pad].path = Some(path.to_path_buf());
        self.pads[pad].name = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let req = LoadRequest {
            target: LoadTarget::SamplerPad(pad),
            path: path.to_path_buf(),
            row: None,
            waveform: None,
            engine_rate: self.sample_rate(),
            auto_gain: false,
        };
        self.request_load(req);
    }

    /// Eject a deck's track.
    pub fn eject(&mut self, d: usize) {
        if d >= NUM_DECKS {
            return;
        }
        self.save_deck_cues(d);
        self.send(Command::Eject(d));
        grid::on_eject(self, d);
        let ui = &mut self.decks[d];
        ui.title.clear();
        ui.artist.clear();
        ui.key = None;
        ui.waveform = None;
        ui.duration_secs = 0.0;
        ui.library_id = None;
        ui.path = None;
        ui.error = None;
        ui.loading = false;
        ui.played_marked = false;
    }

    fn handle_load_result(&mut self, res: LoadResult) {
        match res.target {
            LoadTarget::Deck(d) => {
                let Some(deck) = self.decks.get_mut(d) else {
                    return;
                };
                deck.loading = false;
                match res.track {
                    Some(track) => {
                        deck.title = track.title.clone();
                        deck.artist = track.artist.clone();
                        deck.key = track.key;
                        deck.waveform = Some(Arc::new(track.waveform.clone()));
                        deck.duration_secs = track.duration_secs();
                        deck.library_id = track.library_id;
                        let lib_id = track.library_id;
                        stems::on_track_loaded(self, d, &track);
                        // Automix: the track's mix points.
                        queue::on_deck_loaded(self, d, lib_id, res.mix_points);
                        // Variable-tempo beat grids: the session's copy of the grid, after the load.
                        let loaded = track.clone();
                        self.send(Command::LoadTrack(d, track));
                        grid::on_track_loaded(self, d, &loaded);
                        // Store fresh analysis and restore saved cues.
                        if let Some(id) = lib_id {
                            let mut lib = self.library.lock();
                            if let Some(a) = &res.analysis {
                                let _ = lib.set_analysis(id, a);
                                self.browser.dirty = true;
                            }
                            if let Ok(cues) = lib.cues(id) {
                                let sr = self.engine.sample_rate() as f64;
                                if let Some(c) = cues.cue_secs {
                                    self.engine.send(Command::SetCue(d, c * sr));
                                }
                                for (i, hc) in cues.hot_cues.iter().enumerate() {
                                    if let Some(secs) = hc {
                                        self.engine.send(Command::SetHotCue(d, i, secs * sr));
                                    }
                                }
                                self.decks[d].perf.restore(&cues);
                            }
                        }
                        self.set_status(en!("Loaded to deck {deck}", deck = deck_letter(d)));
                    }
                    None => {
                        deck.error = res.error.clone();
                        deck.path = None;
                        self.set_status(en!("Load failed: {error}", error = res.error.unwrap_or_default()));
                    }
                }
            }
            LoadTarget::SamplerPad(p) => {
                let Some(pad) = self.pads.get_mut(p) else {
                    return;
                };
                pad.loading = false;
                match res.track {
                    Some(t) => self.send(Command::SamplerLoad(p, t)),
                    None => {
                        pad.path = None;
                        pad.name.clear();
                        self.set_status(en!(
                            "Sample load failed: {error}",
                            error = res.error.unwrap_or_default()
                        ));
                    }
                }
            }
        }
        self.settle();
    }

    /// Persist the current cue points of a deck's track into the library.
    pub fn save_deck_cues(&self, deck: usize) {
        let Some(id) = self.decks.get(deck).and_then(|d| d.library_id) else {
            return;
        };
        let st = &self.engine.shared().decks[deck];
        // While loading, the engine still holds the previous track.
        if !st.loaded.load(Ordering::Relaxed) || self.decks[deck].loading {
            return;
        }
        self.save_deck_grid(deck);
        let sr = self.engine.sample_rate() as f64;
        let mut cues = djcraft_library::model::StoredCues {
            cue_secs: Some(st.cue.get() / sr),
            hot_cues: st
                .hot_cues
                .iter()
                .map(|c| {
                    let v = c.get();
                    if v.is_nan() {
                        None
                    } else {
                        Some(v / sr)
                    }
                })
                .collect(),
            saved_loop: {
                let (s, e) = (st.loop_start.get(), st.loop_end.get());
                if e > s {
                    Some((s / sr, e / sr))
                } else {
                    None
                }
            },
            ..Default::default()
        };
        self.decks[deck].perf.store(&mut cues);
        let _ = self.library.lock().set_cues(id, &cues);
    }

    pub fn save_all_cues(&self) {
        for d in 0..NUM_DECKS {
            self.save_deck_cues(d);
        }
    }

    // ------------------------------------------------------------------
    // Library
    // ------------------------------------------------------------------

    /// Re-read the browser rows, playlists, roots and history from the library.
    pub fn refresh_browser(&mut self) {
        let lib = self.library.lock();
        self.browser.rows = lib.query(&self.browser.query).unwrap_or_default();
        self.browser.playlists = lib.playlists().unwrap_or_default();
        self.browser.roots = lib.roots().unwrap_or_default();
        self.browser.track_count = lib.track_count().unwrap_or(0);
        self.browser.history = lib.history(200).unwrap_or_default();
        // A smart playlist feeds the table instead of the query while it is selected (the
        // search words still filter its tracks).
        if self.browser.query.playlist.is_some() {
            self.browser.smart_selected = None;
        }
        self.browser.smart_lists = lib.smart_playlists().unwrap_or_default();
        if self.browser.tab == SidebarTab::Playlists && self.browser.query.playlist.is_none() {
            if let Some(id) = self.browser.smart_selected {
                match self.browser.smart_lists.iter().find(|sp| sp.id == id) {
                    Some(sp) => {
                        let mut rows = lib.evaluate(sp).unwrap_or_default();
                        let words: Vec<String> =
                            self.browser.query.text.split_whitespace().map(|w| w.to_lowercase()).collect();
                        if !words.is_empty() {
                            rows.retain(|r| {
                                let hay =
                                    format!("{} {} {} {} {}", r.title, r.artist, r.album, r.genre, r.comment)
                                        .to_lowercase();
                                words.iter().all(|w| hay.contains(w))
                            });
                        }
                        self.browser.rows = rows;
                    }
                    None => self.browser.smart_selected = None,
                }
            }
        }
        drop(lib);
        library_folders::after_refresh(self); // Library folders: counts, status, subfolders
        if let Some(sel) = self.browser.selected {
            if sel >= self.browser.rows.len() {
                self.browser.selected =
                    if self.browser.rows.is_empty() { None } else { Some(self.browser.rows.len() - 1) };
            }
        }
        self.browser.dirty = false;
        self.browser.analyzed_since_refresh = 0;
    }

    /// Add a folder to the library and scan it.
    pub fn add_library_folder(&mut self, folder: PathBuf) {
        let folder = match self.access.read(&folder) {
            Ok(f) => f,
            Err(e) => {
                self.set_status(e);
                return;
            }
        };
        let _ = self.library.lock().add_root(&folder);
        self.browser.roots = self.library.lock().roots().unwrap_or_default();
        self.start_scan(vec![folder]);
    }

    /// Scan every library folder again (incremental: unchanged files are skipped; files that are
    /// gone are marked missing, never removed).
    pub fn rescan_all(&mut self) {
        let roots: Vec<PathBuf> = self.browser.roots.iter().map(PathBuf::from).collect();
        self.start_scan(roots);
    }

    pub(crate) fn start_scan(&mut self, roots: Vec<PathBuf>) {
        // Under confinement only the roots inside the read roots are scanned.
        let roots: Vec<PathBuf> = roots.into_iter().filter_map(|r| self.access.read(&r).ok()).collect();
        if let Some(s) = &self.browser.scanner {
            s.cancel();
        }
        self.new_scan_channel();
        library_folders::scan_started(self, &roots);
        self.browser.scan_status = en!("Scanning…");
        match Scanner::start(roots, self.library.clone(), self.browser.scan_tx.clone()) {
            Ok(scanner) => self.browser.scanner = Some(scanner),
            Err(e) => {
                self.browser.scanner = None;
                self.browser.scan_status = en!("Could not start the scan: {e}", e = e);
            }
        }
    }

    pub fn start_analysis_only(&mut self) {
        let pending = self.library.lock().unanalyzed().map(|v| v.len()).unwrap_or(0);
        if pending > 0 && self.browser.scanner.is_none() {
            self.new_scan_channel();
            self.browser.scan_status = enn!(pending, "Analysing {n} track…", "Analysing {n} tracks…");
            match Scanner::analyze_pending(self.library.clone(), self.browser.scan_tx.clone()) {
                Ok(scanner) => self.browser.scanner = Some(scanner),
                Err(e) => self.browser.scan_status = en!("Could not start the analysis: {e}", e = e),
            }
        }
    }

    /// A fresh event channel per scan, so a cancelled scan's late events are not taken for the new
    /// one's.
    fn new_scan_channel(&mut self) {
        let (tx, rx) = crossbeam_channel::unbounded();
        self.browser.scan_tx = tx;
        self.browser.scan_rx = rx;
    }

    fn poll_scanner(&mut self) {
        let events: Vec<ScanEvent> = self.browser.scan_rx.try_iter().collect();
        for ev in events {
            match ev {
                // Library folders: progress, folder status and the report.
                ScanEvent::Progress(p) => library_folders::on_progress(self, p),
                ScanEvent::Root { path, online } => library_folders::on_root(self, path, online),
                ScanEvent::IndexDone { to_analyze, progress, .. } => {
                    library_folders::on_index_done(self, progress, to_analyze);
                }
                ScanEvent::Analyzed { done, total, .. } => {
                    self.browser.scan_status = en!("Analysing {done}/{total}", done = done, total = total);
                    self.browser.analyzed_since_refresh += 1;
                    if self.browser.analyzed_since_refresh >= 10 && library_folders::refresh_due(self) {
                        self.browser.dirty = true;
                    }
                }
                ScanEvent::Failed { path, error } => {
                    log::warn!("analysis failed for {path}: {error}");
                }
                ScanEvent::Finished { cancelled } => {
                    self.browser.scan_status = if cancelled { en!("Scan cancelled") } else { String::new() };
                    self.browser.scanner = None;
                    self.browser.dirty = true;
                    library_folders::on_finished(self);
                }
            }
        }
    }

    /// Wait (polling) until a running scan finishes, at most `timeout`. Returns whether it did.
    pub fn wait_for_scan(&mut self, timeout: Duration) -> bool {
        let start = Instant::now();
        loop {
            self.poll_scanner();
            if self.browser.scanner.is_none() {
                return true;
            }
            if start.elapsed() >= timeout {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    pub fn browse_move(&mut self, delta: i32) {
        if self.browser.rows.is_empty() {
            self.browser.selected = None;
            return;
        }
        let cur = self.browser.selected.unwrap_or(0) as i64;
        let n = self.browser.rows.len() as i64;
        self.browser.selected = Some((cur + i64::from(delta)).clamp(0, n - 1) as usize);
    }

    // ------------------------------------------------------------------
    // Deck parameter setters (shared by panels and registered commands)
    // ------------------------------------------------------------------

    pub fn set_tempo_slider(&mut self, deck: usize, v: f64) {
        if deck >= NUM_DECKS {
            return;
        }
        let v = v.clamp(-1.0, 1.0);
        self.decks[deck].tempo_slider = v;
        let ratio = self.decks[deck].tempo_ratio(self.config.tempo_range);
        self.send(Command::SetTempo(deck, ratio));
    }

    pub fn set_volume(&mut self, deck: usize, v: f32) {
        if deck >= NUM_DECKS {
            return;
        }
        self.decks[deck].volume = v.clamp(0.0, 1.0);
        self.send(Command::SetVolume(deck, self.decks[deck].volume));
    }

    pub fn set_gain(&mut self, deck: usize, db: f32) {
        if deck >= NUM_DECKS {
            return;
        }
        self.decks[deck].gain_db = db.clamp(-24.0, 12.0);
        self.send(Command::SetGain(deck, self.decks[deck].gain_db));
    }

    pub fn set_eq(&mut self, deck: usize, band: usize, db: f32) {
        if deck >= NUM_DECKS {
            return;
        }
        self.decks[deck].eq[band.min(2)] = db.clamp(djcraft_dsp::eq::KILL_DB, djcraft_dsp::eq::MAX_BOOST_DB);
        let e = self.decks[deck].eq;
        self.send(Command::SetEq(deck, e[0], e[1], e[2]));
    }

    pub fn set_filter(&mut self, deck: usize, v: f32) {
        if deck >= NUM_DECKS {
            return;
        }
        self.decks[deck].filter = v.clamp(-1.0, 1.0);
        self.send(Command::SetFilter(deck, self.decks[deck].filter));
    }

    pub fn set_pitch_semis(&mut self, deck: usize, s: f32) {
        if deck >= NUM_DECKS {
            return;
        }
        self.decks[deck].pitch_semis = s.clamp(-12.0, 12.0);
        self.send(Command::SetPitchSemitones(deck, self.decks[deck].pitch_semis));
    }

    pub fn set_keylock(&mut self, deck: usize, on: bool) {
        if deck >= NUM_DECKS {
            return;
        }
        self.decks[deck].keylock = on;
        self.send(Command::SetKeyLock(deck, on));
    }

    pub fn set_slip(&mut self, deck: usize, on: bool) {
        if deck >= NUM_DECKS {
            return;
        }
        self.decks[deck].slip = on;
        self.send(Command::SetSlip(deck, on));
    }

    pub fn set_quantize(&mut self, deck: usize, on: bool) {
        if deck >= NUM_DECKS {
            return;
        }
        self.decks[deck].quantize = on;
        self.send(Command::SetQuantize(deck, on));
    }

    pub fn toggle_keylock(&mut self, deck: usize) {
        if let Some(on) = self.decks.get(deck).map(|d| !d.keylock) {
            self.set_keylock(deck, on);
        }
    }

    pub fn toggle_slip(&mut self, deck: usize) {
        if let Some(on) = self.decks.get(deck).map(|d| !d.slip) {
            self.set_slip(deck, on);
        }
    }

    pub fn toggle_quantize(&mut self, deck: usize) {
        if let Some(on) = self.decks.get(deck).map(|d| !d.quantize) {
            self.set_quantize(deck, on);
        }
    }

    pub fn set_bend(&mut self, deck: usize, dir: i8) {
        if deck >= NUM_DECKS {
            return;
        }
        self.decks[deck].bend_dir = dir;
        let mult = match dir {
            1 => 1.04,
            -1 => 0.96,
            _ => 1.0,
        };
        self.send(Command::SetBend(deck, mult));
    }

    /// Jog wheel ticks: scratch while the platter is touched, otherwise nudge the tempo briefly.
    pub fn jog(&mut self, deck: usize, ticks: f64) {
        if deck >= NUM_DECKS {
            return;
        }
        let st = &self.engine.shared().decks[deck];
        if st.scratching.load(Ordering::Relaxed) {
            // Typical controllers emit ~ 1 tick per degree; one revolution ≈ 1.8 s.
            let frames_per_tick = self.sample_rate() as f64 * 1.8 / 720.0;
            // Velocity in frames per output frame over a ~20 ms window.
            let v = ticks * frames_per_tick / (self.sample_rate() as f64 * 0.02);
            self.send(Command::ScratchVelocity(deck, v));
        } else {
            let mult = 1.0 + (ticks * 0.004).clamp(-0.5, 1.0);
            self.send(Command::SetBend(deck, mult));
            self.decks[deck].jog_last_time = Some(Instant::now());
        }
    }

    pub fn set_fx(&mut self, target: FxTarget, slot: usize, f: impl FnOnce(&mut FxSlot)) {
        if slot >= NUM_FX_SLOTS {
            return;
        }
        let fx = match target {
            FxTarget::Deck(d) => match self.decks.get_mut(d) {
                Some(deck) => &mut deck.fx[slot],
                None => return,
            },
            FxTarget::Master => &mut self.master_fx[slot],
        };
        let before = *fx;
        f(fx);
        let after = *fx;
        if before.kind != after.kind {
            self.send(Command::FxSelect(target, slot, after.kind));
        }
        if before.params[0] != after.params[0] {
            self.send(Command::FxParam(target, slot, 0, after.params[0]));
        }
        if before.params[1] != after.params[1] {
            self.send(Command::FxParam(target, slot, 1, after.params[1]));
        }
        if before.mix != after.mix {
            self.send(Command::FxMix(target, slot, after.mix));
        }
        if before.enabled != after.enabled {
            self.send(Command::FxEnable(target, slot, after.enabled));
        }
    }

    pub fn set_crossfader(&mut self, v: f32) {
        self.mixer.crossfader = v.clamp(0.0, 1.0);
        self.send(Command::SetCrossfader(self.mixer.crossfader));
    }

    pub fn set_master_volume(&mut self, v: f32) {
        self.mixer.master = v.clamp(0.0, 1.0);
        self.send(Command::SetMasterVolume(self.mixer.master));
    }

    pub fn set_headphone_volume(&mut self, v: f32) {
        self.mixer.headphone_vol = v.clamp(0.0, 1.0);
        self.send(Command::SetHeadphoneVolume(self.mixer.headphone_vol));
    }

    pub fn set_headphone_mix(&mut self, v: f32) {
        self.mixer.headphone_mix = v.clamp(0.0, 1.0);
        self.send(Command::SetHeadphoneMix(self.mixer.headphone_mix));
    }

    pub fn set_sampler_volume(&mut self, v: f32) {
        self.mixer.sampler_vol = v.clamp(0.0, 1.0);
        self.send(Command::SamplerMasterVolume(self.mixer.sampler_vol));
    }

    pub fn set_xfader_assign(&mut self, deck: usize, side: i8) {
        if deck >= NUM_DECKS {
            return;
        }
        self.decks[deck].xfader_assign = side.clamp(-1, 1);
        self.send(Command::SetCrossfaderAssign(deck, self.decks[deck].xfader_assign));
    }

    /// Start or stop recording the master to a WAV file in the recordings folder.
    pub fn toggle_recording(&mut self) {
        if self.engine.is_recording() {
            self.stop_recording();
        } else {
            let _ = self.start_recording(None);
        }
    }

    /// Start recording the master, to `path` or a new file in the recordings folder.
    pub fn start_recording(&mut self, path: Option<PathBuf>) -> Result<PathBuf, String> {
        if self.engine.is_recording() {
            return Err(en!("already recording"));
        }
        let path = match path {
            Some(p) => p,
            None => {
                let dir = self.config.recordings_dir.clone().unwrap_or_else(|| self.paths.recordings_dir());
                let name = format!("DjCraft {}.wav", chrono::Local::now().format("%Y-%m-%d %H-%M-%S"));
                dir.join(name)
            }
        };
        let result = self.access.write(&path).and_then(|path| {
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            self.engine.start_recording(&path).map(|()| path)
        });
        match &result {
            Ok(path) => {
                self.set_status(en!("Recording to {path}", path = path.display()));
                self.recording_path = Some(path.clone());
            }
            Err(e) => self.set_status(en!("Cannot record: {e}", e = e)),
        }
        result
    }

    /// Stop recording; the finished file, if one was written.
    pub fn stop_recording(&mut self) -> Option<PathBuf> {
        let saved = match self.engine.stop_recording() {
            Ok(Some(p)) => {
                self.set_status(en!("Recording saved: {path}", path = p.display()));
                Some(p)
            }
            Ok(None) => None,
            Err(e) => {
                self.set_status(en!("Recording error: {e}", e = e));
                None
            }
        };
        self.recording_path = None;
        saved
    }

    pub fn auto_loop_selected(&mut self, deck: usize) {
        let Some(d) = self.decks.get(deck) else {
            return;
        };
        let beats = AUTO_LOOP_SIZES.get(d.loop_size_idx).copied().unwrap_or(4.0);
        self.send(Command::AutoLoop(deck, beats));
    }

    pub fn tempo_range_index(&self) -> usize {
        TEMPO_RANGES.iter().position(|r| (*r - self.config.tempo_range).abs() < 1e-6).unwrap_or(1)
    }

    // ------------------------------------------------------------------
    // Offline render
    // ------------------------------------------------------------------

    /// Start writing what [`Session::advance`] renders to a WAV file (offline sessions only).
    pub fn start_render(&mut self, path: &Path) -> Result<PathBuf, String> {
        if self.offline.is_none() {
            return Err(en!("rendering to a file needs an offline session; record the master instead"));
        }
        let path = self.access.write(path)?;
        self.render.start(&path, self.sample_rate())?;
        Ok(path)
    }

    /// Finish the render file: its path, frames and peak.
    pub fn finish_render(&mut self) -> Result<Option<render::RenderSummary>, String> {
        self.render.finish()
    }

    /// The render file being written, if any.
    pub fn render_path(&self) -> Option<&Path> {
        self.render.path()
    }
}
