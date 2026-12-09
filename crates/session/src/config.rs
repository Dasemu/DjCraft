//! Persistent application configuration (TOML in the OS config directory).

use djcraft_engine::audio_io::AudioConfig;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

// Layout: the interface scale range and the library height.
/// Smallest interface scale (`ui_scale`).
pub const UI_SCALE_MIN: f32 = 0.8;
/// Largest interface scale (`ui_scale`).
pub const UI_SCALE_MAX: f32 = 2.0;
/// One step of the interface scale (Ctrl+plus / Ctrl+minus).
pub const UI_SCALE_STEP: f32 = 0.1;
/// Range of the remembered library height, in points (the window clamps it to what fits).
pub const LIBRARY_HEIGHT_RANGE: (f32, f32) = (80.0, 4000.0);

/// Tempo slider range options (±%).
pub const TEMPO_RANGES: [f64; 5] = [6.0, 8.0, 10.0, 16.0, 50.0];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AppConfig {
    pub audio: AudioConfig,
    /// MIDI input port name (substring match).
    pub midi_device: Option<String>,
    /// MIDI output port for controller feedback (substring match). `None` = the port
    /// matching the input device, empty string = feedback off.
    pub midi_output_device: Option<String>,
    /// Path to the active MIDI mapping file.
    pub midi_mapping: Option<PathBuf>,
    /// HID controller support (mappings in the mappings folder, `*.hid.toml`).
    pub hid_enabled: bool,
    /// Path to the active HID mapping file.
    pub hid_mapping: Option<PathBuf>,
    /// Number of visible decks (2 or 4).
    pub decks: usize,
    /// Tempo range in percent.
    pub tempo_range: f64,
    /// Crossfader curve: "equal_power" | "linear" | "sharp".
    pub crossfader_curve: String,
    /// Key lock enabled by default on load.
    pub keylock_default: bool,
    /// Quantise enabled by default.
    pub quantize_default: bool,
    /// Waveform zoom (seconds visible).
    pub waveform_zoom_secs: f32,
    /// Where recordings go.
    pub recordings_dir: Option<PathBuf>,
    /// Auto-gain on load.
    pub auto_gain: bool,
    /// UI scale factor.
    pub ui_scale: f32,
    /// Colour theme: a built-in id (`dark`, `club`, `light`, `colour-blind`) or `user:<file>`.
    pub theme: String,
    /// Master limiter.
    pub limiter: bool,
    /// Live streaming (Icecast / Shoutcast). The password is stored here in plain text.
    pub broadcast: djcraft_broadcast::BroadcastConfig,
    /// Automix / queue settings.
    pub automix: crate::automix::AutomixConfig,
    /// DVS (timecode control) per-deck settings.
    pub dvs: crate::dvs::DvsSettings,
    /// Hosted CLAP effect plugins: folders and slot assignments.
    pub plugins: crate::plugins::PluginSettings,
    /// Stems: separation on/off and the disk cache limit.
    pub stems: crate::stems::StemSettings,
    /// Video decks: mixer and output window settings.
    pub video: crate::video::VideoSettings,
    // Layout: begin
    /// Height of the library panel in points, as last set by its splitter (the window keeps it
    /// between the library's minimum and what leaves the decks their minimum).
    pub library_height: f32,
    // Layout: end
    /// Library folders: the automatic checks for new, changed and missing files.
    pub library: crate::library_folders::LibrarySettings,
    // Translations: begin
    /// Interface language: `auto` (the system language) or a language code (`es`, `pt-br`).
    pub language: String,
    // Translations: end
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            audio: AudioConfig::default(),
            midi_device: None,
            midi_output_device: None,
            midi_mapping: None,
            hid_enabled: true,
            hid_mapping: None,
            decks: 2,
            tempo_range: 8.0,
            crossfader_curve: "equal_power".into(),
            keylock_default: true,
            quantize_default: true,
            waveform_zoom_secs: 8.0,
            recordings_dir: None,
            auto_gain: true,
            ui_scale: 1.0,
            theme: "dark".into(),
            limiter: true,
            broadcast: djcraft_broadcast::BroadcastConfig::default(),
            automix: crate::automix::AutomixConfig::default(),
            dvs: crate::dvs::DvsSettings::default(),
            plugins: crate::plugins::PluginSettings::default(),
            stems: crate::stems::StemSettings::default(),
            video: crate::video::VideoSettings::default(),
            library: Default::default(),         // Library folders
            library_height: 300.0,               // Layout
            language: djcraft_i18n::AUTO.into(), // Translations
        }
    }
}

pub struct Paths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
}

impl Paths {
    pub fn detect() -> Paths {
        Paths {
            config_dir: djcraft_library::paths::config_dir(),
            data_dir: djcraft_library::paths::data_dir(),
        }
    }

    pub fn config_file(&self) -> PathBuf {
        self.config_dir.join("config.toml")
    }

    pub fn library_db(&self) -> PathBuf {
        self.data_dir.join("library.sqlite")
    }

    pub fn themes_dir(&self) -> PathBuf {
        self.config_dir.join("themes")
    }

    pub fn mappings_dir(&self) -> PathBuf {
        self.config_dir.join("mappings")
    }

    pub fn recordings_dir(&self) -> PathBuf {
        directories::UserDirs::new()
            .and_then(|u| u.audio_dir().map(|p| p.join("DjCraft Recordings")))
            .unwrap_or_else(|| self.data_dir.join("recordings"))
    }
}

impl AppConfig {
    pub fn load(paths: &Paths) -> AppConfig {
        match std::fs::read_to_string(paths.config_file()) {
            Ok(text) => toml::from_str(&text).unwrap_or_else(|e| {
                log::warn!("config parse error, using defaults: {e}");
                AppConfig::default()
            }),
            Err(_) => AppConfig::default(),
        }
    }

    pub fn save(&self, paths: &Paths) {
        let _ = std::fs::create_dir_all(&paths.config_dir);
        if let Ok(text) = toml::to_string_pretty(self) {
            if let Err(e) = std::fs::write(paths.config_file(), text) {
                log::warn!("could not save config: {e}");
            }
        }
    }

    pub fn crossfader_curve(&self) -> djcraft_dsp::util::CrossfaderCurve {
        use djcraft_dsp::util::CrossfaderCurve::*;
        match self.crossfader_curve.as_str() {
            "linear" => Linear,
            "sharp" => Sharp,
            _ => EqualPower,
        }
    }
}
