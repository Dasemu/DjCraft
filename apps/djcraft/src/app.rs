//! Application state and the per-frame update loop.

use crate::config::{AppConfig, Paths, TEMPO_RANGES};
use crate::loader::{LoadRequest, LoadResult, LoadTarget, Loader};
use crossbeam_channel::{Receiver, Sender};
use djcraft_analysis::{Key, WaveformSummary};
use djcraft_dsp::effects::FxKind;
use djcraft_engine::audio_io::AudioStream;
use djcraft_engine::{Command, Engine, EngineHandle, FxTarget, NUM_DECKS, NUM_FX_SLOTS, NUM_SAMPLER_PADS};
use djcraft_library::{Library, Playlist, ScanEvent, Scanner, TrackQuery, TrackRow};
use djcraft_midi::{Action, ControlEvent, Dispatcher, Mapping, MidiConnection, RawMidi};
use parking_lot::Mutex;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Accent colours per deck (A, B, C, D).
pub const DECK_COLORS: [egui::Color32; 4] = [
    egui::Color32::from_rgb(0x2f, 0xb7, 0xf5),
    egui::Color32::from_rgb(0xff, 0x7a, 0x2f),
    egui::Color32::from_rgb(0x5f, 0xd9, 0x7a),
    egui::Color32::from_rgb(0xd9, 0x5f, 0xe0),
];

/// Hot cue pad colours.
pub const HOT_CUE_COLORS: [egui::Color32; 8] = [
    egui::Color32::from_rgb(0xe5, 0x39, 0x35),
    egui::Color32::from_rgb(0xff, 0x8f, 0x00),
    egui::Color32::from_rgb(0xfd, 0xd8, 0x35),
    egui::Color32::from_rgb(0x43, 0xa0, 0x47),
    egui::Color32::from_rgb(0x00, 0xac, 0xc1),
    egui::Color32::from_rgb(0x1e, 0x88, 0xe5),
    egui::Color32::from_rgb(0x8e, 0x24, 0xaa),
    egui::Color32::from_rgb(0xec, 0x40, 0x7a),
];

pub const AUTO_LOOP_SIZES: [f64; 9] = [0.125, 0.25, 0.5, 1.0, 2.0, 4.0, 8.0, 16.0, 32.0];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FxUi {
    pub kind: FxKind,
    pub enabled: bool,
    pub params: [f32; 2],
    pub mix: f32,
}

impl Default for FxUi {
    fn default() -> Self {
        Self { kind: FxKind::Echo, enabled: false, params: [0.5, 0.5], mix: 0.5 }
    }
}

#[derive(Debug, Clone)]
pub struct DeckUi {
    pub gain_db: f32,
    pub eq: [f32; 3],
    pub filter: f32,
    pub volume: f32,
    pub fx: [FxUi; NUM_FX_SLOTS],
    /// Tempo slider −1..1 (mapped through the tempo range).
    pub tempo_slider: f64,
    pub pitch_semis: f32,
    pub loop_size_idx: usize,
    pub loading: bool,
    pub title: String,
    pub artist: String,
    pub key: Option<Key>,
    pub waveform: Option<Arc<WaveformSummary>>,
    pub duration_secs: f64,
    pub library_id: Option<i64>,
    pub path: Option<PathBuf>,
    pub error: Option<String>,
    pub keylock: bool,
    pub slip: bool,
    pub quantize: bool,
    pub played_marked: bool,
    pub jog_last_angle: Option<f32>,
    pub jog_last_time: Option<Instant>,
    pub bend_dir: i8,
    pub show_fx: bool,
    pub zoom_secs: f32,
    pub xfader_assign: i8,
    /// Pad modes, cue labels/colours, saved loops, grid editor.
    pub perf: crate::performance::PerfUi,
}

impl DeckUi {
    fn new(cfg: &AppConfig, idx: usize) -> Self {
        Self {
            gain_db: 0.0,
            eq: [0.0; 3],
            filter: 0.0,
            volume: 1.0,
            fx: [FxUi::default(); NUM_FX_SLOTS],
            tempo_slider: 0.0,
            pitch_semis: 0.0,
            loop_size_idx: 5,
            loading: false,
            title: String::new(),
            artist: String::new(),
            key: None,
            waveform: None,
            duration_secs: 0.0,
            library_id: None,
            path: None,
            error: None,
            keylock: cfg.keylock_default,
            slip: false,
            quantize: cfg.quantize_default,
            played_marked: false,
            jog_last_angle: None,
            jog_last_time: None,
            bend_dir: 0,
            show_fx: true,
            zoom_secs: cfg.waveform_zoom_secs,
            xfader_assign: if idx.is_multiple_of(2) { -1 } else { 1 },
            perf: Default::default(),
        }
    }

    pub fn tempo_ratio(&self, range_pct: f64) -> f64 {
        1.0 + self.tempo_slider * range_pct / 100.0
    }
}

#[derive(Debug, Clone)]
pub struct MixerUi {
    pub crossfader: f32,
    pub master: f32,
    pub headphone_vol: f32,
    pub headphone_mix: f32,
    pub sampler_vol: f32,
}

#[derive(Debug, Clone, Default)]
pub struct PadUi {
    pub name: String,
    pub volume: f32,
    pub looped: bool,
    pub path: Option<PathBuf>,
    pub loading: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarTab {
    Playlists,
    Folders,
    Sampler,
    History,
    Queue,
}

pub struct BrowserUi {
    pub query: TrackQuery,
    pub rows: Vec<TrackRow>,
    pub selected: Option<usize>,
    pub playlists: Vec<Playlist>,
    pub roots: Vec<String>,
    pub dirty: bool,
    pub scan_status: String,
    pub scanner: Option<Scanner>,
    pub scan_rx: Receiver<ScanEvent>,
    pub scan_tx: Sender<ScanEvent>,
    pub new_playlist_name: String,
    pub tab: SidebarTab,
    pub track_count: u64,
    pub analyzed_since_refresh: usize,
    pub history: Vec<TrackRow>,
    pub editing_playlist: Option<i64>,
    pub rename_buf: String,
    pub smart: crate::ui::smart_playlists::SmartUi,
    pub import: crate::ui::import::ImportUi,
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
    pub paths: Paths,
    pub config: AppConfig,
    pub engine: EngineHandle,
    pub stream: Option<AudioStream>,
    pub audio_error: Option<String>,
    pub library: Arc<Mutex<Library>>,
    pub loader: Loader,
    pub decks: Vec<DeckUi>,
    pub mixer: MixerUi,
    pub master_fx: [FxUi; NUM_FX_SLOTS],
    pub pads: Vec<PadUi>,
    pub browser: BrowserUi,
    pub midi: MidiState,
    pub focused_deck: usize,
    pub show_settings: bool,
    pub show_midi: bool,
    pub show_about: bool,
    pub show_shortcuts: bool,
    pub recording_path: Option<PathBuf>,
    pub status: String,
    pub status_time: Instant,
    pub fullscreen: bool,
    pub audio_devices: Vec<djcraft_engine::AudioDeviceInfo>,
    pub last_cue_save: Instant,
    pub frame_count: u64,
    pub broadcast: crate::broadcast::BroadcastUi,
    pub queue: crate::queue_ctl::QueueState,
    pub dvs: crate::dvs::DvsApp,
    /// Stem separation jobs per deck.
    pub stems: crate::stems::StemsApp,
}

impl DjCraftApp {
    pub fn new(cc: &eframe::CreationContext<'_>, cli: crate::CliArgs) -> Self {
        let paths = Paths::detect();
        let config = AppConfig::load(&paths);
        crate::ui::theme::apply(&cc.egui_ctx, config.ui_scale);

        let library = match Library::open(&paths.library_db()) {
            Ok(l) => l,
            Err(e) => {
                log::error!("library open failed ({e}); using in-memory database");
                Library::open_in_memory().expect("in-memory library")
            }
        };
        let library = Arc::new(Mutex::new(library));

        let (stream, engine, audio_error) = Self::open_audio(&config);
        let (scan_tx, scan_rx) = crossbeam_channel::unbounded();
        let (midi_tx, midi_rx) = crossbeam_channel::bounded(4096);

        let roots = library.lock().roots().unwrap_or_default();
        let playlists = library.lock().playlists().unwrap_or_default();
        let track_count = library.lock().track_count().unwrap_or(0);

        let mut app = Self {
            decks: (0..NUM_DECKS).map(|i| DeckUi::new(&config, i)).collect(),
            mixer: MixerUi {
                crossfader: 0.5,
                master: 0.8,
                headphone_vol: 0.8,
                headphone_mix: 0.0,
                sampler_vol: 0.8,
            },
            master_fx: [FxUi::default(); NUM_FX_SLOTS],
            pads: (0..NUM_SAMPLER_PADS).map(|_| PadUi { volume: 1.0, ..Default::default() }).collect(),
            browser: BrowserUi {
                query: TrackQuery::default(),
                rows: Vec::new(),
                selected: None,
                playlists,
                roots,
                dirty: true,
                scan_status: String::new(),
                scanner: None,
                scan_rx,
                scan_tx,
                new_playlist_name: String::new(),
                tab: SidebarTab::Playlists,
                track_count,
                analyzed_since_refresh: 0,
                history: Vec::new(),
                editing_playlist: None,
                rename_buf: String::new(),
                smart: Default::default(),
                import: Default::default(),
            },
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
            focused_deck: 0,
            show_settings: false,
            show_midi: false,
            show_about: false,
            show_shortcuts: false,
            recording_path: None,
            status: String::new(),
            status_time: Instant::now(),
            fullscreen: false,
            audio_devices: djcraft_engine::audio_io::list_output_devices(),
            last_cue_save: Instant::now(),
            frame_count: 0,
            broadcast: Default::default(),
            queue: crate::queue_ctl::QueueState::new(config.automix),
            dvs: crate::dvs::DvsApp::default(),
            stems: Default::default(),
            paths,
            config,
            engine,
            stream,
            audio_error,
            library,
            loader: Loader::new(),
        };
        app.load_midi_mapping();
        app.connect_midi();
        app.push_initial_state();
        if let Some(e) = app.audio_error.clone() {
            app.set_status(format!("No audio device ({e}). Running silently; check Settings → Audio"));
        }
        // Analyse anything left over from a previous session.
        app.start_analysis_only();
        for folder in cli.add_folders {
            app.add_library_folder(folder);
        }
        // Imports run one after another on a background thread.
        app.run_cli_imports(cli.imports);
        for (i, file) in cli.files.into_iter().enumerate().take(NUM_DECKS) {
            if i >= app.visible_decks() {
                app.config.decks = 4;
            }
            app.load_path_to_deck(i, &file);
        }
        app
    }

    fn open_audio(config: &AppConfig) -> (Option<AudioStream>, EngineHandle, Option<String>) {
        let mut handle: Option<EngineHandle> = None;
        match AudioStream::open(&config.audio, |sr, _ch| {
            let (engine, h) = Engine::new(sr);
            handle = Some(h);
            engine
        }) {
            Ok(stream) => {
                log::info!(
                    "audio: {} @ {} Hz, {} ch",
                    stream.device_name,
                    stream.sample_rate,
                    stream.channels
                );
                (Some(stream), handle.expect("engine handle"), None)
            }
            Err(e) => {
                log::error!("audio open failed: {e}; running the silent fallback driver");
                let (engine, h) = Engine::new(config.audio.sample_rate);
                let stream = AudioStream::open_null(config.audio.sample_rate, engine);
                (Some(stream), h, Some(e.to_string()))
            }
        }
    }

    /// Re-open the audio device with the current config and reload decks.
    pub fn restart_audio(&mut self) {
        self.save_all_cues();
        // The broadcast tap belongs to the old engine: stop, and resume on the new one.
        let was_live = crate::broadcast::stop(self);
        self.stream = None;
        let (stream, engine, err) = Self::open_audio(&self.config);
        self.stream = stream;
        self.engine = engine;
        self.audio_error = err;
        self.push_initial_state();
        if was_live {
            crate::broadcast::start(self);
        }
        for d in 0..NUM_DECKS {
            if let Some(path) = self.decks[d].path.clone() {
                self.load_path_to_deck(d, &path);
            }
        }
        self.audio_devices = djcraft_engine::audio_io::list_output_devices();
        match (&self.audio_error, &self.stream) {
            (Some(e), _) => self.set_status(format!("Audio error: {e} (running silently)")),
            (None, Some(s)) => {
                let msg = format!("Audio: {} @ {} Hz", s.device_name, s.sample_rate);
                self.set_status(msg);
            }
            _ => {}
        }
    }

    /// Send the UI-side parameters to a (fresh) engine.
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
        }
        for (s, fx) in self.master_fx.iter().copied().enumerate() {
            self.push_fx(FxTarget::Master, s, &fx);
        }
        for (i, pad) in self.pads.iter().enumerate() {
            self.send(Command::SamplerVolume(i, pad.volume));
            self.send(Command::SamplerLoop(i, pad.looped));
        }
        crate::dvs::on_engine_started(self);
    }

    fn push_fx(&self, target: FxTarget, slot: usize, fx: &FxUi) {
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

    // ------------------------------------------------------------------
    // Loading
    // ------------------------------------------------------------------

    pub fn load_row_to_deck(&mut self, deck: usize, row: &TrackRow) {
        if deck >= NUM_DECKS {
            return;
        }
        // Re-read the row so an edited beat grid (BPM / first beat) is used.
        let fresh = self.library.lock().track(row.id).ok().flatten();
        let row = fresh.as_ref().unwrap_or(row);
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
        self.loader.request(LoadRequest {
            target: LoadTarget::Deck(deck),
            path: PathBuf::from(&row.path),
            row: Some(row.clone()),
            waveform,
            engine_rate: self.sample_rate(),
            auto_gain: self.config.auto_gain,
        });
        self.focused_deck = deck;
    }

    pub fn load_path_to_deck(&mut self, deck: usize, path: &Path) {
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
                self.loader.request(LoadRequest {
                    target: LoadTarget::Deck(deck),
                    path: path.to_path_buf(),
                    row: None,
                    waveform: None,
                    engine_rate: self.sample_rate(),
                    auto_gain: self.config.auto_gain,
                });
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
        self.loader.request(LoadRequest {
            target: LoadTarget::SamplerPad(pad),
            path: path.to_path_buf(),
            row: None,
            waveform: None,
            engine_rate: self.sample_rate(),
            auto_gain: false,
        });
    }

    fn handle_load_result(&mut self, res: LoadResult) {
        match res.target {
            LoadTarget::Deck(d) => {
                let deck = &mut self.decks[d];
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
                        crate::stems::on_track_loaded(self, d, &track);
                        self.send(Command::LoadTrack(d, track));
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
                        self.set_status(format!("Loaded to deck {}", deck_letter(d)));
                    }
                    None => {
                        deck.error = res.error.clone();
                        deck.path = None;
                        self.set_status(format!("Load failed: {}", res.error.unwrap_or_default()));
                    }
                }
            }
            LoadTarget::SamplerPad(p) => {
                self.pads[p].loading = false;
                match res.track {
                    Some(t) => self.send(Command::SamplerLoad(p, t)),
                    None => {
                        self.pads[p].path = None;
                        self.pads[p].name.clear();
                        self.set_status(format!("Sample load failed: {}", res.error.unwrap_or_default()));
                    }
                }
            }
        }
    }

    /// Persist the current cue points of a deck's track into the library.
    pub fn save_deck_cues(&self, deck: usize) {
        let Some(id) = self.decks[deck].library_id else {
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

    pub fn refresh_browser(&mut self) {
        let lib = self.library.lock();
        self.browser.rows = lib.query(&self.browser.query).unwrap_or_default();
        self.browser.playlists = lib.playlists().unwrap_or_default();
        self.browser.roots = lib.roots().unwrap_or_default();
        self.browser.track_count = lib.track_count().unwrap_or(0);
        self.browser.history = lib.history(200).unwrap_or_default();
        drop(lib);
        crate::ui::smart_playlists::refresh(self);
        if let Some(sel) = self.browser.selected {
            if sel >= self.browser.rows.len() {
                self.browser.selected =
                    if self.browser.rows.is_empty() { None } else { Some(self.browser.rows.len() - 1) };
            }
        }
        self.browser.dirty = false;
        self.browser.analyzed_since_refresh = 0;
    }

    /// Run `--import-*` command-line requests (sequentially, in the background).
    fn run_cli_imports(&mut self, imports: Vec<(djcraft_library::import::ImportKind, PathBuf)>) {
        if imports.is_empty() {
            return;
        }
        let lib = self.library.clone();
        let tx = self.browser.import.sender();
        self.browser.import.mark_running();
        self.set_status("Importing…");
        let _ = std::thread::Builder::new().name("djcraft-import".into()).spawn(move || {
            let mut total = djcraft_library::import::ImportReport::default();
            for (kind, path) in imports {
                match djcraft_library::import::run_import(&lib, kind, &path) {
                    Ok(r) => total.merge(&r),
                    Err(e) => {
                        let _ = tx.send(Err(format!("{}: {e}", path.display())));
                        return;
                    }
                }
            }
            let _ = tx.send(Ok(total));
        });
    }

    pub fn add_library_folder(&mut self, folder: PathBuf) {
        let _ = self.library.lock().add_root(&folder);
        self.browser.roots = self.library.lock().roots().unwrap_or_default();
        self.start_scan(vec![folder]);
    }

    pub fn rescan_all(&mut self) {
        let roots: Vec<PathBuf> = self.browser.roots.iter().map(PathBuf::from).collect();
        let removed = self.library.lock().remove_missing().unwrap_or(0);
        if removed > 0 {
            self.set_status(format!("Removed {removed} missing tracks"));
        }
        self.start_scan(roots);
    }

    fn start_scan(&mut self, roots: Vec<PathBuf>) {
        if let Some(s) = &self.browser.scanner {
            s.cancel();
        }
        self.browser.scan_status = "Scanning…".into();
        self.browser.scanner =
            Some(Scanner::start(roots, self.library.clone(), self.browser.scan_tx.clone()));
    }

    pub(crate) fn start_analysis_only(&mut self) {
        let pending = self.library.lock().unanalyzed().map(|v| v.len()).unwrap_or(0);
        if pending > 0 && self.browser.scanner.is_none() {
            self.browser.scan_status = format!("Analysing {pending} tracks…");
            self.browser.scanner =
                Some(Scanner::analyze_pending(self.library.clone(), self.browser.scan_tx.clone()));
        }
    }

    fn poll_scanner(&mut self) {
        let events: Vec<ScanEvent> = self.browser.scan_rx.try_iter().collect();
        for ev in events {
            match ev {
                ScanEvent::Indexed { count } => {
                    self.browser.scan_status = format!("Indexed {count} files…");
                    if count % 200 == 0 {
                        self.browser.dirty = true;
                    }
                }
                ScanEvent::IndexDone { total, to_analyze } => {
                    self.browser.scan_status = format!("Indexed {total}, analysing {to_analyze}…");
                    self.browser.dirty = true;
                }
                ScanEvent::Analyzed { done, total, .. } => {
                    self.browser.scan_status = format!("Analysing {done}/{total}");
                    self.browser.analyzed_since_refresh += 1;
                    if self.browser.analyzed_since_refresh >= 10 {
                        self.browser.dirty = true;
                    }
                }
                ScanEvent::Failed { path, error } => {
                    log::warn!("analysis failed for {path}: {error}");
                }
                ScanEvent::Finished { cancelled } => {
                    self.browser.scan_status =
                        if cancelled { "Scan cancelled".into() } else { String::new() };
                    self.browser.scanner = None;
                    self.browser.dirty = true;
                }
            }
        }
    }

    // ------------------------------------------------------------------
    // Deck parameter setters (shared by UI, keyboard and MIDI)
    // ------------------------------------------------------------------

    pub fn set_tempo_slider(&mut self, deck: usize, v: f64) {
        let v = v.clamp(-1.0, 1.0);
        self.decks[deck].tempo_slider = v;
        let ratio = self.decks[deck].tempo_ratio(self.config.tempo_range);
        self.send(Command::SetTempo(deck, ratio));
    }

    pub fn set_volume(&mut self, deck: usize, v: f32) {
        self.decks[deck].volume = v.clamp(0.0, 1.0);
        self.send(Command::SetVolume(deck, self.decks[deck].volume));
    }

    pub fn set_gain(&mut self, deck: usize, db: f32) {
        self.decks[deck].gain_db = db.clamp(-24.0, 12.0);
        self.send(Command::SetGain(deck, self.decks[deck].gain_db));
    }

    pub fn set_eq(&mut self, deck: usize, band: usize, db: f32) {
        self.decks[deck].eq[band.min(2)] = db.clamp(djcraft_dsp::eq::KILL_DB, djcraft_dsp::eq::MAX_BOOST_DB);
        let e = self.decks[deck].eq;
        self.send(Command::SetEq(deck, e[0], e[1], e[2]));
    }

    pub fn set_filter(&mut self, deck: usize, v: f32) {
        self.decks[deck].filter = v.clamp(-1.0, 1.0);
        self.send(Command::SetFilter(deck, self.decks[deck].filter));
    }

    pub fn set_pitch_semis(&mut self, deck: usize, s: f32) {
        self.decks[deck].pitch_semis = s.clamp(-12.0, 12.0);
        self.send(Command::SetPitchSemitones(deck, self.decks[deck].pitch_semis));
    }

    pub fn toggle_keylock(&mut self, deck: usize) {
        self.decks[deck].keylock = !self.decks[deck].keylock;
        self.send(Command::SetKeyLock(deck, self.decks[deck].keylock));
    }

    pub fn toggle_slip(&mut self, deck: usize) {
        self.decks[deck].slip = !self.decks[deck].slip;
        self.send(Command::SetSlip(deck, self.decks[deck].slip));
    }

    pub fn toggle_quantize(&mut self, deck: usize) {
        self.decks[deck].quantize = !self.decks[deck].quantize;
        self.send(Command::SetQuantize(deck, self.decks[deck].quantize));
    }

    pub fn set_bend(&mut self, deck: usize, dir: i8) {
        self.decks[deck].bend_dir = dir;
        let mult = match dir {
            1 => 1.04,
            -1 => 0.96,
            _ => 1.0,
        };
        self.send(Command::SetBend(deck, mult));
    }

    pub fn set_fx(&mut self, target: FxTarget, slot: usize, f: impl FnOnce(&mut FxUi)) {
        let fx = match target {
            FxTarget::Deck(d) => &mut self.decks[d].fx[slot],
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

    pub fn toggle_recording(&mut self) {
        if self.engine.is_recording() {
            match self.engine.stop_recording() {
                Ok(Some(p)) => self.set_status(format!("Recording saved: {}", p.display())),
                Ok(None) => {}
                Err(e) => self.set_status(format!("Recording error: {e}")),
            }
            self.recording_path = None;
        } else {
            let dir = self.config.recordings_dir.clone().unwrap_or_else(|| self.paths.recordings_dir());
            let _ = std::fs::create_dir_all(&dir);
            let name = format!("DjCraft {}.wav", chrono::Local::now().format("%Y-%m-%d %H-%M-%S"));
            let path = dir.join(name);
            match self.engine.start_recording(&path) {
                Ok(()) => {
                    self.set_status(format!("Recording to {}", path.display()));
                    self.recording_path = Some(path);
                }
                Err(e) => self.set_status(format!("Cannot record: {e}")),
            }
        }
    }

    pub fn auto_loop_selected(&mut self, deck: usize) {
        let beats = AUTO_LOOP_SIZES[self.decks[deck].loop_size_idx];
        self.send(Command::AutoLoop(deck, beats));
    }

    pub fn tempo_range_index(&self) -> usize {
        TEMPO_RANGES.iter().position(|r| (*r - self.config.tempo_range).abs() < 1e-6).unwrap_or(1)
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
                    self.midi.error = Some(format!("mapping load failed: {e}"));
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
                self.config.midi_mapping = Some(path);
                self.config.save(&self.paths);
                self.set_status("MIDI mapping saved");
            }
            Err(e) => self.set_status(format!("Mapping save failed: {e}")),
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
                    self.set_status(format!("Learned {action:?}"));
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

    /// Apply a controller event (also used by keyboard shortcuts).
    pub fn handle_control(&mut self, ev: ControlEvent) {
        use Action::{
            AutoLoop, BeatJump, BendDown, BendUp, BrowseDown, BrowseScroll, BrowseUp, Crossfader, Cue,
            CuePlay, DeleteHotCue, EqHigh, EqLow, EqMid, Filter, FxEnable, FxMix, FxNext, FxParam, Gain,
            HeadphoneMix, HeadphoneVolume, HotCue, Jog, JogTouch, KeyLock, LoadTrack, LoopDouble, LoopHalve,
            LoopIn, LoopOut, Master, MasterVolume, Pfl, Play, Quantize, Record, Reloop, Reverse, SamplerPad,
            SamplerStop, SamplerVolume, Shift, Slip, Sync, Tempo, TempoReset, Volume,
        };
        let range = self.config.tempo_range;
        let on = ev.pressed;
        match ev.action {
            Play { deck } => {
                if on {
                    self.send(Command::TogglePlay(deck));
                    self.focused_deck = deck;
                }
            }
            Cue { deck } => {
                if on {
                    self.send(Command::Cue(deck));
                } else {
                    self.send(Command::CuePreview(deck, false));
                }
            }
            CuePlay { deck } => {
                if on {
                    self.send(Command::CuePlay(deck));
                }
            }
            Sync { deck } => {
                if on {
                    self.send(Command::Sync(deck));
                }
            }
            Master { deck } => {
                if on {
                    self.send(Command::SetMaster(deck));
                }
            }
            HotCue { deck, index } => {
                if on {
                    self.hot_cue_used(deck, index);
                    self.send(Command::HotCue(deck, index));
                } else {
                    self.send(Command::CuePreview(deck, false));
                }
            }
            DeleteHotCue { deck, index } => {
                if on {
                    self.delete_hot_cue(deck, index);
                }
            }
            // ---- performance pads ----
            Action::PadMode { deck, mode } => {
                if on {
                    self.set_pad_mode(deck, crate::performance::PadMode::from_index(mode));
                }
            }
            Action::PadModeNext { deck } => {
                if on && deck < NUM_DECKS {
                    let next =
                        (self.decks[deck].perf.pad_mode.index() + 1) % crate::performance::PadMode::ALL.len();
                    self.set_pad_mode(deck, crate::performance::PadMode::from_index(next));
                }
            }
            Action::Pad { deck, index } => self.pad(deck, index, on),
            // ---- stems ----
            Action::StemGain { .. }
            | Action::StemMute { .. }
            | Action::StemSolo { .. }
            | Action::StemAcapella { .. }
            | Action::StemInstrumental { .. } => crate::stems::handle_action(self, &ev),
            AutoLoop { deck, beats } => {
                if on {
                    self.send(Command::AutoLoop(deck, beats));
                }
            }
            LoopIn { deck } => {
                if on {
                    self.send(Command::LoopIn(deck));
                }
            }
            LoopOut { deck } => {
                if on {
                    self.send(Command::LoopOut(deck));
                }
            }
            Reloop { deck } => {
                if on {
                    self.send(Command::Reloop(deck));
                }
            }
            LoopHalve { deck } => {
                if on {
                    self.send(Command::LoopHalve(deck));
                    if self.decks[deck].loop_size_idx > 0 {
                        self.decks[deck].loop_size_idx -= 1;
                    }
                }
            }
            LoopDouble { deck } => {
                if on {
                    self.send(Command::LoopDouble(deck));
                    if self.decks[deck].loop_size_idx + 1 < AUTO_LOOP_SIZES.len() {
                        self.decks[deck].loop_size_idx += 1;
                    }
                }
            }
            BeatJump { deck, beats } => {
                if on {
                    self.send(Command::BeatJump(deck, beats));
                }
            }
            KeyLock { deck } => {
                if on {
                    self.toggle_keylock(deck);
                }
            }
            Slip { deck } => {
                if on {
                    self.toggle_slip(deck);
                }
            }
            Quantize { deck } => {
                if on {
                    self.toggle_quantize(deck);
                }
            }
            Reverse { deck } => self.send(Command::SetReverse(deck, on)),
            Tempo { deck } => {
                if ev.relative {
                    let v = self.decks[deck].tempo_slider + ev.value as f64 * 0.01;
                    self.set_tempo_slider(deck, v);
                } else {
                    // Fader up = slower on most hardware (like a turntable pitch fader).
                    self.set_tempo_slider(deck, (0.5 - ev.value as f64) * 2.0);
                }
            }
            TempoReset { deck } => {
                if on {
                    self.set_tempo_slider(deck, 0.0);
                }
            }
            BendUp { deck } => self.set_bend(deck, if on { 1 } else { 0 }),
            BendDown { deck } => self.set_bend(deck, if on { -1 } else { 0 }),
            Jog { deck } => {
                // Jog ticks: scratch if touched, otherwise nudge tempo briefly.
                let st = &self.engine.shared().decks[deck];
                if st.scratching.load(Ordering::Relaxed) {
                    // Typical controllers emit ~ 1 tick per degree; one revolution ≈ 1.8 s.
                    let frames_per_tick = self.sample_rate() as f64 * 1.8 / 720.0;
                    // Velocity in frames per output frame over a ~20 ms window.
                    let v = ev.value as f64 * frames_per_tick / (self.sample_rate() as f64 * 0.02);
                    self.send(Command::ScratchVelocity(deck, v));
                } else {
                    let mult = 1.0 + (ev.value as f64 * 0.004).clamp(-0.5, 1.0);
                    self.send(Command::SetBend(deck, mult));
                    self.decks[deck].jog_last_time = Some(Instant::now());
                }
            }
            JogTouch { deck } => self.send(Command::SetScratching(deck, on)),
            Volume { deck } => self.set_volume(deck, ev.value),
            Gain { deck } => self.set_gain(deck, -24.0 + ev.value * 36.0),
            EqLow { deck } => self.set_eq(deck, 0, knob_to_eq(ev.value)),
            EqMid { deck } => self.set_eq(deck, 1, knob_to_eq(ev.value)),
            EqHigh { deck } => self.set_eq(deck, 2, knob_to_eq(ev.value)),
            Filter { deck } => self.set_filter(deck, ev.value * 2.0 - 1.0),
            Pfl { deck } => {
                if on {
                    let cur = self.engine.shared().decks[deck].pfl.load(Ordering::Relaxed);
                    self.send(Command::SetPfl(deck, !cur));
                }
            }
            Crossfader => self.set_crossfader(ev.value),
            MasterVolume => {
                self.mixer.master = ev.value;
                self.send(Command::SetMasterVolume(ev.value));
            }
            HeadphoneVolume => {
                self.mixer.headphone_vol = ev.value;
                self.send(Command::SetHeadphoneVolume(ev.value));
            }
            HeadphoneMix => {
                self.mixer.headphone_mix = ev.value;
                self.send(Command::SetHeadphoneMix(ev.value));
            }
            FxEnable { deck, slot } => {
                if on && slot < NUM_FX_SLOTS && deck < NUM_DECKS {
                    self.set_fx(FxTarget::Deck(deck), slot, |f| f.enabled = !f.enabled);
                }
            }
            FxParam { deck, slot, index } => {
                if slot < NUM_FX_SLOTS && deck < NUM_DECKS {
                    self.set_fx(FxTarget::Deck(deck), slot, |f| f.params[index.min(1)] = ev.value);
                }
            }
            FxMix { deck, slot } => {
                if slot < NUM_FX_SLOTS && deck < NUM_DECKS {
                    self.set_fx(FxTarget::Deck(deck), slot, |f| f.mix = ev.value);
                }
            }
            FxNext { deck, slot } => {
                if on && slot < NUM_FX_SLOTS && deck < NUM_DECKS {
                    self.set_fx(FxTarget::Deck(deck), slot, |f| {
                        f.kind = FxKind::from_index(f.kind.index() + 1)
                    });
                }
            }
            SamplerPad { index } => {
                if on {
                    self.send(Command::SamplerTrigger(index));
                }
            }
            SamplerStop { index } => {
                if on {
                    self.send(Command::SamplerStop(index));
                }
            }
            SamplerVolume => {
                self.mixer.sampler_vol = ev.value;
                self.send(Command::SamplerMasterVolume(ev.value));
            }
            LoadTrack { deck } => {
                if on {
                    self.load_selected_to_deck(deck);
                }
            }
            BrowseScroll => {
                let delta = if ev.relative { ev.value.round() as i32 } else { 0 };
                self.browse_move(delta);
            }
            BrowseUp => {
                if on {
                    self.browse_move(-1);
                }
            }
            BrowseDown => {
                if on {
                    self.browse_move(1);
                }
            }
            Record => {
                if on {
                    self.toggle_recording();
                }
            }
            Action::Broadcast => {
                if on {
                    crate::broadcast::toggle(self);
                }
            }
            Action::Automix => {
                if on {
                    self.toggle_automix();
                }
            }
            Action::AutomixSkip => {
                if on {
                    self.automix_skip();
                }
            }
            Action::DvsMode { deck } => {
                if on && deck < NUM_DECKS {
                    self.send(Command::CycleDvsMode(deck));
                }
            }
            Shift | Action::None => {}
        }
        let _ = range;
    }

    pub fn browse_move(&mut self, delta: i32) {
        if self.browser.rows.is_empty() {
            self.browser.selected = None;
            return;
        }
        let cur = self.browser.selected.unwrap_or(0) as i32;
        let n = self.browser.rows.len() as i32;
        self.browser.selected = Some((cur + delta).clamp(0, n - 1) as usize);
    }

    // ------------------------------------------------------------------
    // Housekeeping
    // ------------------------------------------------------------------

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
}

impl eframe::App for DjCraftApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.frame_count += 1;
        for res in self.loader.poll() {
            self.handle_load_result(res);
        }
        self.poll_midi();
        self.update_midi_feedback();
        self.poll_scanner();
        crate::stems::poll(self);
        self.engine.collect_garbage();
        self.mark_played_if_needed();
        self.tick_automix();
        self.release_expired_jog_bend();
        crate::broadcast::tick(self);
        self.perf_housekeeping();
        if self.browser.dirty {
            self.refresh_browser();
        }
        if self.last_cue_save.elapsed() > Duration::from_secs(20) {
            self.save_all_cues();
            self.last_cue_save = Instant::now();
        }

        crate::keyboard::handle(self, ctx);
        crate::ui::draw(self, ctx);

        // Smooth animation: redraw continuously (waveforms, meters).
        ctx.request_repaint_after(Duration::from_millis(16));
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        crate::stems::shutdown(self);
        self.shutdown_midi_feedback();
        self.save_all_cues();
        if self.engine.is_recording() {
            let _ = self.engine.stop_recording();
        }
        crate::broadcast::stop(self);
        self.config.save(&self.paths);
    }
}

pub fn deck_letter(d: usize) -> char {
    (b'A' + d as u8) as char
}

/// Map a 0..1 knob to EQ dB: left half kills, centre is 0, right boosts.
pub fn knob_to_eq(v: f32) -> f32 {
    if v < 0.5 {
        let t = v / 0.5; // 0..1
        if t < 0.02 {
            djcraft_dsp::eq::KILL_DB
        } else {
            -26.0 * (1.0 - t)
        }
    } else {
        (v - 0.5) / 0.5 * djcraft_dsp::eq::MAX_BOOST_DB
    }
}

/// Inverse of [`knob_to_eq`] for drawing knobs from dB.
pub fn eq_to_knob(db: f32) -> f32 {
    if db >= 0.0 {
        0.5 + (db / djcraft_dsp::eq::MAX_BOOST_DB) * 0.5
    } else if db <= -26.0 {
        0.0
    } else {
        (1.0 + db / 26.0) * 0.5
    }
}

fn action_to_fields(a: Action) -> (String, Option<usize>, Option<usize>, Option<f64>) {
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
        Action::PadMode { deck, mode } => ("pad_mode".into(), d(deck), None, Some(mode as f64 + 1.0)),
        Action::PadModeNext { deck } => ("pad_mode_next".into(), d(deck), None, None),
        Action::Pad { deck, index } => ("pad".into(), d(deck), i(index), None),
        a @ (Action::StemGain { .. }
        | Action::StemMute { .. }
        | Action::StemSolo { .. }
        | Action::StemAcapella { .. }
        | Action::StemInstrumental { .. }) => crate::stems::action_fields(a),
        Action::None => ("none".into(), None, None, None),
    }
}
