//! Per-deck, mixer, sampler and browser state of a session.
//!
//! This is the one copy of the parameters the engine is driven with (fader positions, EQ, FX
//! slots, tempo slider, …). The desktop app draws it and the command registry changes it, so the
//! GUI and automation can never disagree about a value.

use crate::config::AppConfig;
use crate::performance::PerfUi;
use crossbeam_channel::{Receiver, Sender};
use djcraft_analysis::{Key, WaveformSummary};
use djcraft_dsp::effects::FxKind;
use djcraft_engine::NUM_FX_SLOTS;
use djcraft_library::{Playlist, ScanEvent, Scanner, SmartPlaylist, TrackQuery, TrackRow};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

/// Auto loop lengths (beats) the loop size selector steps through.
pub const AUTO_LOOP_SIZES: [f64; 9] = [0.125, 0.25, 0.5, 1.0, 2.0, 4.0, 8.0, 16.0, 32.0];

/// One effect slot (deck or master).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FxSlot {
    pub kind: FxKind,
    pub enabled: bool,
    pub params: [f32; 2],
    pub mix: f32,
}

impl Default for FxSlot {
    fn default() -> Self {
        Self { kind: FxKind::Echo, enabled: false, params: [0.5, 0.5], mix: 0.5 }
    }
}

/// One deck: its parameters, the loaded track's metadata and some view state the GUI keeps with
/// the deck (FX row shown, waveform zoom).
#[derive(Debug, Clone)]
pub struct Deck {
    pub gain_db: f32,
    pub eq: [f32; 3],
    pub filter: f32,
    pub volume: f32,
    pub fx: [FxSlot; NUM_FX_SLOTS],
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
    pub jog_last_time: Option<Instant>,
    pub bend_dir: i8,
    pub show_fx: bool,
    pub zoom_secs: f32,
    pub xfader_assign: i8,
    /// Pad modes, cue labels/colours, saved loops, grid editor.
    pub perf: PerfUi,
    /// Stem gain, mute and solo.
    pub stems: crate::stems::StemControls,
    /// Variable-tempo beat grids: the grid the deck plays.
    pub grid: crate::grid::DeckGrid,
}

impl Deck {
    pub fn new(cfg: &AppConfig, idx: usize) -> Self {
        Self {
            gain_db: 0.0,
            eq: [0.0; 3],
            filter: 0.0,
            volume: 1.0,
            fx: [FxSlot::default(); NUM_FX_SLOTS],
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
            jog_last_time: None,
            bend_dir: 0,
            show_fx: true,
            zoom_secs: cfg.waveform_zoom_secs,
            xfader_assign: if idx.is_multiple_of(2) { -1 } else { 1 },
            perf: Default::default(),
            stems: Default::default(),
            grid: Default::default(),
        }
    }

    pub fn tempo_ratio(&self, range_pct: f64) -> f64 {
        1.0 + self.tempo_slider * range_pct / 100.0
    }
}

/// Mixer section.
#[derive(Debug, Clone)]
pub struct Mixer {
    pub crossfader: f32,
    pub master: f32,
    pub headphone_vol: f32,
    pub headphone_mix: f32,
    pub sampler_vol: f32,
}

impl Default for Mixer {
    fn default() -> Self {
        Self { crossfader: 0.5, master: 0.8, headphone_vol: 0.8, headphone_mix: 0.0, sampler_vol: 0.8 }
    }
}

/// One sampler pad.
#[derive(Debug, Clone, Default)]
pub struct Pad {
    pub name: String,
    pub volume: f32,
    pub looped: bool,
    pub path: Option<PathBuf>,
    pub loading: bool,
}

/// Sidebar tab of the library browser.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarTab {
    Playlists,
    Folders,
    Sampler,
    History,
    Queue,
}

/// The library browser: the current query, its rows and selection, and the scanner.
pub struct Browser {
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
    /// Saved smart playlists, and the one feeding the track table (only while no normal playlist
    /// is selected).
    pub smart_lists: Vec<SmartPlaylist>,
    pub smart_selected: Option<i64>,
    pub tab: SidebarTab,
    pub track_count: u64,
    pub analyzed_since_refresh: usize,
    pub history: Vec<TrackRow>,
    /// Library folders: status, counts, subfolders and the automatic checks.
    pub folders: crate::library_folders::FolderState,
}

impl Browser {
    pub fn new(playlists: Vec<Playlist>, roots: Vec<String>, track_count: u64) -> Self {
        let (scan_tx, scan_rx) = crossbeam_channel::unbounded();
        Self {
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
            smart_lists: Vec::new(),
            smart_selected: None,
            tab: SidebarTab::Playlists,
            track_count,
            analyzed_since_refresh: 0,
            history: Vec::new(),
            folders: Default::default(),
        }
    }
}

/// Deck letter (A, B, C, D).
pub fn deck_letter(d: usize) -> char {
    (b'A' + (d % 26) as u8) as char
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

/// `m:ss` for a duration in seconds.
pub fn fmt_time_short(secs: f64) -> String {
    let secs = secs.max(0.0);
    let m = (secs / 60.0).floor() as u64;
    let s = (secs % 60.0).floor() as u64;
    format!("{m}:{s:02}")
}
