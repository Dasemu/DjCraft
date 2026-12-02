//! Settings as commands: `settings.get` and `settings.set` read and change the persisted
//! configuration by dotted key (`audio.sample_rate`, `broadcast.host`, `automix.length`), so
//! the settings window and an automation client use the same path.
//!
//! The key names are the names in the settings file ([`AppConfig`] as JSON). A value is checked
//! twice: against the range this module knows for the key, and by deserialising the whole
//! configuration again, so a value of the wrong type never gets in. Settings that belong to the
//! desktop window (`theme`, the MIDI device and mapping) have their own commands and are refused
//! here with a pointer to them.

use crate::config::{LIBRARY_HEIGHT_RANGE, UI_SCALE_MAX, UI_SCALE_MIN};
use crate::{dvs, stems, AppConfig, Session, TEMPO_RANGES};
use djcraft_engine::Command;
use djcraft_i18n::en;
use serde_json::{json, Value};

/// Keys (or key prefixes) that other commands own.
const ELSEWHERE: [(&str, &str); 8] = [
    ("language", "use language.set"),
    ("broadcast", "use broadcast.configure"),
    ("dvs", "use deck.dvs.configure and deck.dvs_mode.set"),
    ("theme", "use ui.theme.set"),
    ("midi_device", "use midi.device.set (desktop app)"),
    ("midi_output_device", "use midi.output_device.set (desktop app)"),
    ("midi_mapping", "use midi.mapping.load (desktop app)"),
    ("plugins", "use fx.plugin.scan and fx.plugin.folder.remove"),
];

/// Values never shown by `settings.get`.
const SECRET: [&str; 1] = ["broadcast.password"];

const SAMPLE_RATES: [i64; 4] = [44_100, 48_000, 88_200, 96_000];
const CURVES: [&str; 3] = ["equal_power", "linear", "sharp"];

/// The configuration as JSON with secrets replaced by `"***"` (or `""` when empty).
pub fn redacted(config: &AppConfig) -> Value {
    let mut v = serde_json::to_value(config).unwrap_or(Value::Null);
    for key in SECRET {
        if let Some(slot) = v.pointer_mut(&pointer(key)) {
            if slot.as_str().is_some_and(|s| !s.is_empty()) {
                *slot = json!("***");
            }
        }
    }
    v
}

fn pointer(key: &str) -> String {
    let mut p = String::new();
    for part in key.split('.') {
        p.push('/');
        p.push_str(&part.replace('~', "~0").replace('/', "~1"));
    }
    p
}

/// One setting, or (without a key) all of them, with secrets hidden.
pub fn get(s: &Session, key: Option<&str>) -> Result<Value, String> {
    let all = redacted(&s.config);
    match key {
        None => Ok(all),
        Some(k) => all.pointer(&pointer(k)).cloned().ok_or_else(|| unknown(k)),
    }
}

fn unknown(key: &str) -> String {
    let key: String = key.chars().take(64).collect();
    en!("no setting `{key}`; settings.get without a key lists them", key = key)
}

fn check_range(key: &str, value: &Value) -> Result<(), String> {
    let num = value.as_f64();
    match key {
        "tempo_range" => match num {
            Some(x) if TEMPO_RANGES.iter().any(|r| (r - x).abs() < 1e-6) => Ok(()),
            _ => Err(en!("`{key}` must be one of {values}", key = key, values = format!("{TEMPO_RANGES:?}"))),
        },
        // Layout: the interface scale and the library height.
        "ui_scale" => match num {
            Some(x) if (f64::from(UI_SCALE_MIN)..=f64::from(UI_SCALE_MAX)).contains(&x) => Ok(()),
            _ => Err(en!(
                "`{key}` must be a number from {min} to {max}",
                key = key,
                min = UI_SCALE_MIN,
                max = UI_SCALE_MAX
            )),
        },
        "library_height" => match num {
            Some(x)
                if (f64::from(LIBRARY_HEIGHT_RANGE.0)..=f64::from(LIBRARY_HEIGHT_RANGE.1)).contains(&x) =>
            {
                Ok(())
            }
            _ => Err(en!(
                "`{key}` must be a number from {min} to {max}",
                key = key,
                min = LIBRARY_HEIGHT_RANGE.0,
                max = LIBRARY_HEIGHT_RANGE.1
            )),
        },
        "decks" => match value.as_i64() {
            Some(2 | 4) => Ok(()),
            _ => Err(en!("`{key}` must be 2 or 4", key = key)),
        },
        "crossfader_curve" => match value.as_str() {
            Some(c) if CURVES.contains(&c) => Ok(()),
            _ => Err(en!("`{key}` must be one of {values}", key = key, values = CURVES.join(", "))),
        },
        "audio.sample_rate" => match value.as_i64() {
            Some(r) if SAMPLE_RATES.contains(&r) => Ok(()),
            _ => Err(en!("`{key}` must be one of {values}", key = key, values = format!("{SAMPLE_RATES:?}"))),
        },
        "audio.buffer_frames" => match value {
            Value::Null => Ok(()),
            v => match v.as_i64() {
                Some(0) => Ok(()),
                Some(n) if (16..=8192).contains(&n) => Ok(()),
                _ => Err(en!("`{key}` must be 0 (device default) or 16 to 8192 samples", key = key)),
            },
        },
        "audio.input_channels" => match value.as_i64() {
            Some(2 | 4) => Ok(()),
            _ => Err(en!("`{key}` must be 2 or 4", key = key)),
        },
        "stems.cache_limit_gib" => match num {
            Some(x) if (0.0..=1024.0).contains(&x) => Ok(()),
            _ => Err(en!("`{key}` must be a number from 0 to 1024", key = key)),
        },
        "automix.length" => match num {
            Some(x) if x > 0.0 && x <= 600.0 => Ok(()),
            _ => Err(en!("`{key}` must be a number above 0 up to 600", key = key)),
        },
        "automix.sync_range" => match num {
            Some(x) if (0.0..=50.0).contains(&x) => Ok(()),
            _ => Err(en!("`{key}` must be a number from 0 to 50", key = key)),
        },
        // Library folders: minutes between two automatic checks.
        "library.check_interval_mins" => {
            let (min, max) = crate::library_folders::CHECK_INTERVAL_RANGE;
            match value.as_i64() {
                Some(x) if (i64::from(min)..=i64::from(max)).contains(&x) => Ok(()),
                _ => Err(en!(
                    "`{key}` must be a whole number from {min} to {max}",
                    key = key,
                    min = min,
                    max = max
                )),
            }
        }
        "automix.start_secs" => match num {
            Some(x) if (0.0..=600.0).contains(&x) => Ok(()),
            _ => Err(en!("`{key}` must be a number from 0 to 600", key = key)),
        },
        _ => Ok(()),
    }
}

/// Change one setting, apply it and save the settings file. Returns the new value.
pub fn set(s: &mut Session, key: &str, value: &Value) -> Result<Value, String> {
    if key.is_empty() || key.len() > 128 || key.split('.').any(str::is_empty) {
        return Err(unknown(key));
    }
    let top = key.split('.').next().unwrap_or("");
    if let Some((_, hint)) = ELSEWHERE.iter().find(|(k, _)| *k == top) {
        return Err(en!("`{key}` is not changed here: {hint}", key = key, hint = hint));
    }
    if top == "video" {
        return Err(en!("`{key}` has its own command (video.*); see video.state", key = key));
    }
    check_range(key, value)?;
    let mut doc = serde_json::to_value(&s.config).map_err(|e| e.to_string())?;
    let slot = doc.pointer_mut(&pointer(key)).ok_or_else(|| unknown(key))?;
    // A setting that is an object or array is changed through its parts.
    if slot.is_object() || slot.is_array() {
        return Err(en!("`{key}` holds more settings; change them one by one (see settings.get)", key = key));
    }
    // `buffer_frames` 0 means the device default.
    *slot =
        if key == "audio.buffer_frames" && value.as_i64() == Some(0) { Value::Null } else { value.clone() };
    let new: AppConfig = serde_json::from_value(doc)
        .map_err(|e| en!("`{key}` does not accept that value: {e}", key = key, e = e))?;
    s.config = new;
    apply(s, key);
    s.save_config();
    get(s, Some(key))
}

/// Make a changed setting take effect.
fn apply(s: &mut Session, key: &str) {
    let top = key.split('.').next().unwrap_or("");
    match top {
        "audio" if key.starts_with("audio.input_") => dvs::reopen_input(s),
        "audio" => {
            s.save_config();
            s.restart_audio();
        }
        "tempo_range" => {
            for d in 0..djcraft_engine::NUM_DECKS {
                let v = s.decks[d].tempo_slider;
                s.set_tempo_slider(d, v);
            }
        }
        "limiter" => s.send(Command::SetLimiter(s.config.limiter)),
        "crossfader_curve" => s.send(Command::SetCrossfaderCurve(s.config.crossfader_curve())),
        "automix" => s.queue.automix.set_config(s.config.automix),
        "library" => crate::library_folders::settings_changed(s), // Library folders
        "stems" => {
            // Apply a lower cache limit right away.
            let _ = stems::cache(s).evict(None);
        }
        _ => {}
    }
}
