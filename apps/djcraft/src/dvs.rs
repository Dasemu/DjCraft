//! DVS (timecode vinyl / CD control): persisted settings, the audio input stream
//! and the glue between the UI and the engine. Drawing lives in `ui/dvs.rs`.

use crate::app::DjCraftApp;
use djcraft_dsp::timecode::{TimecodeConfig, TimecodeFormat, TimecodeRpm};
use djcraft_engine::audio_io::{AudioDeviceInfo, InputStream};
use djcraft_engine::{Command, DvsDeckConfig, NUM_DECKS};
use serde::{Deserialize, Serialize};

/// Persisted DVS settings of one deck.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct DvsDeckSettings {
    /// Timecode format id (see `TimecodeFormat::id`).
    pub timecode: String,
    /// Carrier frequency at 33⅓ rpm for the custom format.
    pub custom_hz: f32,
    /// Record is cut for 45 rpm.
    pub rpm45: bool,
    /// Swap left/right inputs.
    pub swap: bool,
    /// Invert the polarity of the right input.
    pub invert: bool,
    /// Tempo slider multiplies the record speed.
    pub software_pitch: bool,
    /// Input pair: 0 = inputs 1/2, 1 = inputs 3/4, `None` = no input.
    pub input_pair: Option<u8>,
    /// Signal detection threshold (dBFS RMS).
    pub threshold_db: f32,
}

impl DvsDeckSettings {
    /// Defaults for a deck (A ← 1/2, B ← 3/4).
    pub fn for_deck(d: usize) -> Self {
        let e = DvsDeckConfig::for_deck(d);
        Self {
            timecode: e.timecode.format.id().into(),
            custom_hz: e.timecode.custom_hz,
            rpm45: false,
            swap: false,
            invert: false,
            software_pitch: false,
            input_pair: e.input_pair,
            threshold_db: e.timecode.threshold_db,
        }
    }

    /// Format parsed from the id.
    pub fn format(&self) -> TimecodeFormat {
        TimecodeFormat::from_id(&self.timecode)
    }

    /// Engine configuration.
    pub fn to_engine(&self) -> DvsDeckConfig {
        DvsDeckConfig {
            timecode: TimecodeConfig {
                format: self.format(),
                custom_hz: if self.custom_hz.is_finite() {
                    self.custom_hz.clamp(100.0, 10_000.0)
                } else {
                    1000.0
                },
                rpm: if self.rpm45 { TimecodeRpm::Rpm45 } else { TimecodeRpm::Rpm33 },
                swap: self.swap,
                invert: self.invert,
                threshold_db: if self.threshold_db.is_finite() {
                    self.threshold_db.clamp(-90.0, -10.0)
                } else {
                    -54.0
                },
            },
            input_pair: self.input_pair.filter(|p| (*p as usize) < djcraft_engine::dvs::INPUT_PAIRS),
            software_pitch: self.software_pitch,
        }
    }
}

impl Default for DvsDeckSettings {
    fn default() -> Self {
        Self::for_deck(NUM_DECKS)
    }
}

/// Persisted DVS settings (input device/channels live in `AudioConfig`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct DvsSettings {
    /// Per-deck settings.
    pub decks: Vec<DvsDeckSettings>,
}

impl Default for DvsSettings {
    fn default() -> Self {
        Self { decks: (0..NUM_DECKS).map(DvsDeckSettings::for_deck).collect() }
    }
}

impl DvsSettings {
    /// Settings for a deck (defaults if the file had fewer decks).
    pub fn deck(&self, d: usize) -> DvsDeckSettings {
        self.decks.get(d).cloned().unwrap_or_else(|| DvsDeckSettings::for_deck(d))
    }

    /// Mutable settings for a deck, growing the list if needed.
    pub fn deck_mut(&mut self, d: usize) -> &mut DvsDeckSettings {
        while self.decks.len() <= d {
            let n = self.decks.len();
            self.decks.push(DvsDeckSettings::for_deck(n));
        }
        &mut self.decks[d]
    }
}

/// Runtime DVS state of the app.
#[derive(Default)]
pub struct DvsApp {
    /// Running input stream, if any.
    pub input: Option<InputStream>,
    /// Last input error (shown in Settings).
    pub error: Option<String>,
    /// Input devices found at the last refresh.
    pub devices: Vec<AudioDeviceInfo>,
    /// Devices have been enumerated at least once.
    pub devices_scanned: bool,
    /// Deck whose settings/scope are shown in Settings.
    pub selected_deck: usize,
}

/// Push the DVS settings to a fresh engine and (re)open the input stream.
/// Called whenever the engine is (re)created.
pub fn on_engine_started(app: &mut DjCraftApp) {
    for d in 0..NUM_DECKS {
        let cfg = app.config.dvs.deck(d).to_engine();
        app.send(Command::SetDvsConfig(d, cfg));
    }
    reopen_input(app);
}

/// Send one deck's settings to the engine and save the config.
pub fn apply_deck_settings(app: &mut DjCraftApp, d: usize) {
    let cfg = app.config.dvs.deck(d).to_engine();
    app.send(Command::SetDvsConfig(d, cfg));
    app.config.save(&app.paths);
}

/// Re-scan input devices.
pub fn refresh_devices(app: &mut DjCraftApp) {
    app.dvs.devices = djcraft_engine::audio_io::list_input_devices();
    app.dvs.devices_scanned = true;
}

/// Close and (if configured) re-open the audio input. Failure is reported in
/// the status bar and Settings; decks keep working without input.
pub fn reopen_input(app: &mut DjCraftApp) {
    // Dropping the stream hands the ring back to the engine handle first.
    app.dvs.input = None;
    app.dvs.error = None;
    let Some(device) = app.config.audio.input_device.clone() else {
        return;
    };
    let Some(feeder) = app.engine.dvs_input().take_feeder() else {
        app.dvs.error = Some("input ring busy".into());
        return;
    };
    let sr = app.sample_rate();
    let channels = if app.config.audio.input_channels >= 4 { 4 } else { 2 };
    match InputStream::open(Some(&device), sr, channels, app.config.audio.buffer_frames, feeder) {
        Ok(s) => {
            log::info!("audio input: {} @ {} Hz, {} ch", s.device_name, s.sample_rate, s.channels);
            app.dvs.input = Some(s);
        }
        Err(e) => {
            log::warn!("audio input '{device}' failed: {e}");
            let msg = format!("Audio input '{device}' unavailable: {e}");
            app.dvs.error = Some(e.to_string());
            app.set_status(msg);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_roundtrip_and_defaults() {
        let s = DvsSettings::default();
        assert_eq!(s.deck(0).input_pair, Some(0));
        assert_eq!(s.deck(1).input_pair, Some(1));
        assert_eq!(s.deck(2).input_pair, None);
        let text = toml::to_string(&s).unwrap();
        let back: DvsSettings = toml::from_str(&text).unwrap();
        assert_eq!(back, s);
        // Missing fields and junk values fall back safely.
        let partial: DvsDeckSettings =
            toml::from_str("timecode = \"bogus\"\nthreshold_db = 5.0\ninput_pair = 9").unwrap();
        let e = partial.to_engine();
        assert_eq!(e.timecode.format, TimecodeFormat::SeratoCv02);
        assert_eq!(e.timecode.threshold_db, -10.0);
        assert_eq!(e.input_pair, None);
        let mut s = DvsSettings { decks: vec![] };
        s.deck_mut(3).rpm45 = true;
        assert_eq!(s.decks.len(), 4);
        assert_eq!(s.deck(3).to_engine().timecode.rpm, TimecodeRpm::Rpm45);
    }
}
