//! DVS (timecode vinyl / CD control): persisted settings, the audio input stream,
//! the commands' logic (mode switch, settings, state, the timecode generator) and the glue
//! between the UI and the engine. Drawing lives in `ui/dvs.rs`; `docs/DVS.md` describes it.

use crate::Session;
use djcraft_dsp::timecode::{TimecodeConfig, TimecodeFormat, TimecodeRpm};
use djcraft_dsp::timecode_position::{CodeGenerator, PositionStatus, LEAD_IN_SECS, MAX_MINUTES};
use djcraft_engine::audio_io::{AudioDeviceInfo, InputStream};
use djcraft_engine::dvs::DvsMode;
use djcraft_engine::{Command, DvsDeckConfig, NUM_DECKS};
use djcraft_i18n::{en, later};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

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
    /// Control mode the deck starts in (`DvsMode::id`).
    pub mode: String,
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
            mode: DvsMode::Off.id().into(),
        }
    }

    /// Persisted mode (unknown → internal; absolute needs a timecode with a position code).
    pub fn mode(&self) -> DvsMode {
        match DvsMode::from_id(&self.mode).unwrap_or_default() {
            DvsMode::Absolute if !self.format().has_position_code() => DvsMode::Relative,
            m => m,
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
}

/// Push the DVS settings to a fresh engine and (re)open the input stream.
/// Called whenever the engine is (re)created.
pub fn on_engine_started(app: &mut Session) {
    for d in 0..NUM_DECKS {
        let s = app.config.dvs.deck(d);
        app.send(Command::SetDvsConfig(d, s.to_engine()));
        if s.mode() != DvsMode::Off {
            app.send(Command::SetDvsMode(d, s.mode()));
        }
    }
    reopen_input(app);
}

/// Send one deck's settings to the engine and save the config.
pub fn apply_deck_settings(app: &mut Session, d: usize) {
    let cfg = app.config.dvs.deck(d).to_engine();
    app.send(Command::SetDvsConfig(d, cfg));
    app.save_config();
}

/// Re-scan input devices.
pub fn refresh_devices(app: &mut Session) {
    app.dvs.devices = djcraft_engine::audio_io::list_input_devices();
    app.dvs.devices_scanned = true;
}

/// Close and (if configured) re-open the audio input. Failure is reported in
/// the status bar and Settings; decks keep working without input.
pub fn reopen_input(app: &mut Session) {
    // Dropping the stream hands the ring back to the engine handle first.
    app.dvs.input = None;
    app.dvs.error = None;
    let Some(device) = app.config.audio.input_device.clone() else {
        return;
    };
    let Some(feeder) = app.engine.dvs_input().take_feeder() else {
        app.dvs.error = Some(en!("input ring busy"));
        return;
    };
    let sr = app.sample_rate();
    let channels = if app.config.audio.input_channels >= 4 { 4 } else { 2 };
    match InputStream::open(Some(&device), sr, channels, app.config.audio.buffer_frames, feeder) {
        Ok(s) => {
            log::info!("audio input: {} @ {} Hz, {} ch", s.device_name, s.sample_rate, s.channels);
            if s.sample_rate != sr {
                log::info!("audio input runs at {} Hz, converted to {sr} Hz", s.sample_rate);
            }
            app.dvs.input = Some(s);
        }
        Err(e) => {
            log::warn!("audio input '{device}' failed: {e}");
            let msg = en!("Audio input '{device}' unavailable: {e}", device = device, e = e);
            app.dvs.error = Some(e.to_string());
            app.set_status(msg);
        }
    }
}

// ---------------------------------------------------------------------------
// Commands: mode switch, settings, state, generator
// ---------------------------------------------------------------------------

/// Mode ids accepted by `deck.dvs_mode.set`.
pub const MODE_IDS: [&str; 4] = ["internal", "absolute", "relative", "through"];
/// Timecode format ids accepted by `deck.dvs.configure`.
pub const FORMAT_IDS: [&str; 6] =
    ["djcraft_v1", "serato_cv02", "traktor_mk1", "traktor_mk2", "mixvibes", "custom"];
/// Input pair choices.
pub const INPUT_IDS: [&str; 3] = ["none", "1/2", "3/4"];

const NEEDS_CODE: &str = later("Absolute mode needs the DjCraft timecode signal (set this deck's timecode to DjCraft). Commercial timecode records work in relative mode only.");

/// Set a deck's control mode and remember it.
pub fn set_mode(s: &mut Session, d: usize, mode: DvsMode) -> Result<(), String> {
    if mode == DvsMode::Absolute && !s.config.dvs.deck(d).format().has_position_code() {
        return Err(NEEDS_CODE.into());
    }
    s.send(Command::SetDvsMode(d, mode));
    s.config.dvs.deck_mut(d).mode = mode.id().into();
    s.save_config();
    Ok(())
}

/// Step a deck's mode (internal → absolute → relative → through; absolute only with a
/// position code).
pub fn cycle_mode(s: &mut Session, d: usize) -> DvsMode {
    let abs = s.config.dvs.deck(d).format().has_position_code();
    let next = current_mode(s, d).next(abs);
    // Cannot fail: absolute is only chosen when the format has a position code.
    let _ = set_mode(s, d, next);
    next
}

/// The mode the engine reports for a deck.
pub fn current_mode(s: &Session, d: usize) -> DvsMode {
    s.engine.shared().dvs.decks.get(d).map(|x| x.mode()).unwrap_or_default()
}

/// Optional settings for [`configure`] (`None` = unchanged).
#[derive(Debug, Default, Clone)]
pub struct DeckChanges {
    pub timecode: Option<String>,
    pub rpm45: Option<bool>,
    pub swap: Option<bool>,
    pub invert: Option<bool>,
    pub software_pitch: Option<bool>,
    pub input_pair: Option<Option<u8>>,
    pub threshold_db: Option<f32>,
    pub custom_hz: Option<f32>,
}

/// Change a deck's DVS settings, apply them and save. A deck left in absolute mode with a
/// timecode that has no position code moves to relative mode.
pub fn configure(s: &mut Session, d: usize, c: DeckChanges) {
    let st = s.config.dvs.deck_mut(d);
    if let Some(v) = c.timecode {
        st.timecode = v;
    }
    if let Some(v) = c.rpm45 {
        st.rpm45 = v;
    }
    if let Some(v) = c.swap {
        st.swap = v;
    }
    if let Some(v) = c.invert {
        st.invert = v;
    }
    if let Some(v) = c.software_pitch {
        st.software_pitch = v;
    }
    if let Some(v) = c.input_pair {
        st.input_pair = v;
    }
    if let Some(v) = c.threshold_db {
        st.threshold_db = v;
    }
    if let Some(v) = c.custom_hz {
        st.custom_hz = v;
    }
    let code = st.format().has_position_code();
    apply_deck_settings(s, d);
    if !code && current_mode(s, d) == DvsMode::Absolute {
        let _ = set_mode(s, d, DvsMode::Relative);
    }
}

/// What a deck's timecode control is doing, for automation clients and the UI.
pub fn inspect(s: &Session, d: usize) -> Value {
    let Some(st) = s.engine.shared().dvs.decks.get(d) else {
        return Value::Null;
    };
    let cfg = s.config.dvs.deck(d);
    let mode = st.mode();
    let following = st.following.load(Ordering::Relaxed);
    let signal = st.signal.load(Ordering::Relaxed);
    let active = match mode {
        DvsMode::Off => "internal",
        DvsMode::Through => "through",
        DvsMode::Relative => "relative",
        DvsMode::Absolute if following => "absolute",
        DvsMode::Absolute => "relative_fallback",
    };
    let record = st.record_position();
    json!({
        "mode": mode.id(),
        "active": active,
        "timecode": cfg.format().id(),
        "position_code": cfg.format().has_position_code(),
        "signal": signal,
        "speed": st.speed.get(),
        "level_db": st.level_db.get(),
        "quality": st.quality.get(),
        "position": {
            "status": st.position_status().id(),
            "record_secs": record,
            "track_secs": record.map(|r| (r - LEAD_IN_SECS).max(0.0)),
            "confidence": st.confidence.get(),
            "locks": st.locks.load(Ordering::Relaxed),
            "wiring": st.wiring().map(|w| w.id()),
            "wiring_note": st.wiring().map(|w| w.describe()),
        },
        "user_jumps_to_relative": st.user_jumps.load(Ordering::Relaxed),
        "input_pair": cfg.input_pair.map(|p| INPUT_IDS.get(p as usize + 1).copied().unwrap_or("none")),
    })
}

/// The audio input's state: device, rates, latency, drift correction and xruns.
pub fn input_state(s: &Session) -> Value {
    let dvs = &s.engine.shared().dvs;
    let device_rate = s.dvs.input.as_ref().map(|i| i.sample_rate);
    json!({
        "device": s.dvs.input.as_ref().map(|i| i.device_name.clone()),
        "error": s.dvs.error,
        "device_rate": device_rate,
        "engine_rate": s.sample_rate(),
        "resampling": device_rate.is_some_and(|r| r != s.sample_rate()),
        "active": dvs.input_active.load(Ordering::Relaxed),
        "latency_ms": dvs.input_latency_ms.get(),
        "target_ms": dvs.input_target_ms.get(),
        "drift_ppm": (dvs.input_correction.get() as f64 * 1e6).round(),
        "underruns": dvs.input_underruns.load(Ordering::Relaxed),
        "overruns": dvs.input_overruns.load(Ordering::Relaxed),
        "dropped_blocks": dvs.input_overflows.load(Ordering::Relaxed),
    })
}

/// Sample rates the generator writes.
pub const GENERATOR_RATES: std::ops::RangeInclusive<u32> = 32_000..=192_000;

/// Summary of a generated timecode file.
#[derive(Debug, Clone, Serialize)]
pub struct GeneratedTimecode {
    pub path: String,
    pub minutes: f64,
    pub sample_rate: u32,
    pub frames: u64,
    pub lead_in_secs: f64,
}

/// Largest WAV file the generator may write: the data chunk's length is a 32-bit field.
pub const MAX_WAV_BYTES: u64 = u32::MAX as u64;

/// Frames of `minutes` of signal at `sample_rate`.
fn timecode_frames(minutes: f64, sample_rate: u32) -> u64 {
    (minutes * 60.0 * f64::from(sample_rate)).round().max(0.0) as u64
}

/// Size in bytes of the WAV file for `minutes` at `sample_rate` (16-bit stereo plus the header).
pub fn timecode_file_bytes(minutes: f64, sample_rate: u32) -> u64 {
    44 + 4 * timecode_frames(minutes, sample_rate)
}

/// `bytes` as a short size: `850 KB`, `12.3 MB`, `1.27 GB` (decimal units, as file managers show).
pub fn format_bytes(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1e9 {
        format!("{:.2} GB", b / 1e9)
    } else if b >= 1e6 {
        format!("{:.1} MB", b / 1e6)
    } else {
        format!("{:.0} KB", (b / 1e3).max(1.0))
    }
}

/// Check a request for a timecode file before anything is written.
pub fn check_timecode_request(minutes: f64, sample_rate: u32) -> Result<(), String> {
    if !(minutes.is_finite() && minutes > 0.0 && minutes <= MAX_MINUTES as f64) {
        return Err(en!("minutes must be between 0 and {MAX_MINUTES}", MAX_MINUTES = MAX_MINUTES));
    }
    if !GENERATOR_RATES.contains(&sample_rate) {
        return Err(en!(
            "sample rate must be between {start} and {end} Hz",
            start = GENERATOR_RATES.start(),
            end = GENERATOR_RATES.end()
        ));
    }
    let bytes = timecode_file_bytes(minutes, sample_rate);
    if bytes > MAX_WAV_BYTES {
        return Err(en!(
            "that file would be about {size}, more than a WAV file can hold (4 GiB): use fewer minutes or a lower sample rate",
            size = format_bytes(bytes)
        ));
    }
    Ok(())
}

/// A write error in plain words: what went wrong with `path` and what to do about it.
fn write_error(path: &Path, e: &std::io::Error, bytes: u64) -> String {
    use std::io::ErrorKind;
    match e.kind() {
        ErrorKind::PermissionDenied => {
            en!("no permission to write {path}: choose a folder you can write to", path = path.display())
        }
        ErrorKind::StorageFull => en!(
            "the disk is full: {path} needs about {size} of free space",
            path = path.display(),
            size = format_bytes(bytes)
        ),
        ErrorKind::NotFound => en!("the folder for {path} does not exist", path = path.display()),
        ErrorKind::ReadOnlyFilesystem => en!("{path} is on a read-only disk", path = path.display()),
        _ => en!("cannot write {path}: {e}", path = path.display(), e = e),
    }
}

/// [`write_error`] for hound's error type.
fn wav_error(path: &Path, e: hound::Error, bytes: u64) -> String {
    match e {
        hound::Error::IoError(io) => write_error(path, &io, bytes),
        other => en!("cannot write {path}: {e}", path = path.display(), e = other),
    }
}

/// How a timecode file write ended.
#[derive(Debug, Clone)]
pub enum TimecodeWrite {
    /// The file is complete at its final name.
    Written(GeneratedTimecode),
    /// `progress` returned `false`; no file was kept.
    Cancelled,
}

/// The name a file is written under until it is complete.
pub fn partial_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(".djcraft-partial");
    path.with_file_name(name)
}

/// Write `minutes` of the DjCraft timecode signal as a 16-bit stereo WAV file, from record time 0
/// (the lead-in first). It is written to [`partial_path`] and renamed at the end, so an error or
/// a cancel leaves nothing behind (and an existing file at `path` is untouched until the new one
/// is complete). `progress` gets the fraction done about once per second of audio, then 1.0; it
/// returns `false` to cancel. Not for the audio thread: writes the whole file.
pub fn generate_timecode_with(
    path: &Path,
    minutes: f64,
    sample_rate: u32,
    progress: &mut dyn FnMut(f64) -> bool,
) -> Result<TimecodeWrite, String> {
    check_timecode_request(minutes, sample_rate)?;
    let bytes = timecode_file_bytes(minutes, sample_rate);
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let partial = partial_path(path);
    // A leftover of a crashed earlier write has this name too and is ours to replace.
    let _ = std::fs::remove_file(&partial);
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&partial)
        .map_err(|e| write_error(path, &e, bytes))?;
    let frames = timecode_frames(minutes, sample_rate);
    let written = (|| -> Result<bool, String> {
        let mut w = hound::WavWriter::new(std::io::BufWriter::new(file), spec)
            .map_err(|e| wav_error(path, e, bytes))?;
        let mut g = CodeGenerator::new(sample_rate);
        let q = |v: f32| (v * 32767.0).round().clamp(-32768.0, 32767.0) as i16;
        let step = u64::from(sample_rate).max(1);
        let mut done = 0u64;
        while done < frames {
            if !progress(done as f64 / frames as f64) {
                return Ok(false);
            }
            let end = (done + step).min(frames);
            for _ in done..end {
                let (l, r) = g.next(1.0);
                w.write_sample(q(l)).map_err(|e| wav_error(path, e, bytes))?;
                w.write_sample(q(r)).map_err(|e| wav_error(path, e, bytes))?;
            }
            done = end;
        }
        if !progress(1.0) {
            return Ok(false);
        }
        w.finalize().map_err(|e| wav_error(path, e, bytes))?;
        Ok(true)
    })();
    match written {
        Ok(true) => {
            if let Err(e) = std::fs::rename(&partial, path) {
                let _ = std::fs::remove_file(&partial);
                return Err(write_error(path, &e, bytes));
            }
            Ok(TimecodeWrite::Written(GeneratedTimecode {
                path: path.display().to_string(),
                minutes,
                sample_rate,
                frames,
                lead_in_secs: LEAD_IN_SECS,
            }))
        }
        Ok(false) => {
            let _ = std::fs::remove_file(&partial);
            Ok(TimecodeWrite::Cancelled)
        }
        Err(e) => {
            let _ = std::fs::remove_file(&partial);
            Err(e)
        }
    }
}

/// Write `minutes` of the DjCraft timecode signal to `path` and wait for it (the CLI's
/// `timecode generate`); see [`generate_timecode_with`].
pub fn generate_timecode(path: &Path, minutes: f64, sample_rate: u32) -> Result<GeneratedTimecode, String> {
    match generate_timecode_with(path, minutes, sample_rate, &mut |_| true)? {
        TimecodeWrite::Written(g) => Ok(g),
        TimecodeWrite::Cancelled => Err(en!("cancelled")),
    }
}

/// Whether a deck shows an absolute position right now (for the UI).
pub fn following(s: &Session, d: usize) -> bool {
    s.engine.shared().dvs.decks.get(d).is_some_and(|x| {
        x.mode() == DvsMode::Absolute
            && x.following.load(Ordering::Relaxed)
            && x.position_status() == PositionStatus::Locked
    })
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
