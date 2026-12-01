//! Settings as commands: `settings.get` and `settings.set` read and change the persisted
//! configuration by dotted key (`audio.sample_rate`, `broadcast.host`, `dvs.decks.0.rpm45`), so
//! the settings window and an automation client use the same path.
//!
//! The key names are the names in the settings file ([`AppConfig`] as JSON). A value is checked
//! twice: against the range this module knows for the key, and by deserialising the whole
//! configuration again, so a value of the wrong type never gets in. Settings that belong to the
//! desktop window (`theme`, the MIDI device and mapping) have their own commands and are refused
//! here with a pointer to them.

use crate::{dvs, stems, AppConfig, Session, TEMPO_RANGES};
use djcraft_engine::Command;
use serde_json::{json, Value};

/// Keys (or key prefixes) that other commands own.
const ELSEWHERE: [(&str, &str); 5] = [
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
    format!("no setting `{key}`; settings.get without a key lists them")
}

fn check_range(key: &str, value: &Value) -> Result<(), String> {
    let bad = |what: &str| Err(format!("`{key}` must be {what}"));
    let num = value.as_f64();
    match key {
        "tempo_range" => match num {
            Some(x) if TEMPO_RANGES.iter().any(|r| (r - x).abs() < 1e-6) => Ok(()),
            _ => bad(&format!("one of {TEMPO_RANGES:?}")),
        },
        "ui_scale" => match num {
            Some(x) if (0.8..=1.6).contains(&x) => Ok(()),
            _ => bad("a number from 0.8 to 1.6"),
        },
        "decks" => match value.as_i64() {
            Some(2 | 4) => Ok(()),
            _ => bad("2 or 4"),
        },
        "crossfader_curve" => match value.as_str() {
            Some(c) if CURVES.contains(&c) => Ok(()),
            _ => bad(&format!("one of {}", CURVES.join(", "))),
        },
        "audio.sample_rate" => match value.as_i64() {
            Some(r) if SAMPLE_RATES.contains(&r) => Ok(()),
            _ => bad(&format!("one of {SAMPLE_RATES:?}")),
        },
        "audio.buffer_frames" => match value {
            Value::Null => Ok(()),
            v => match v.as_i64() {
                Some(0) => Ok(()),
                Some(n) if (16..=8192).contains(&n) => Ok(()),
                _ => bad("0 (device default) or 16 to 8192 samples"),
            },
        },
        "audio.input_channels" => match value.as_i64() {
            Some(2 | 4) => Ok(()),
            _ => bad("2 or 4"),
        },
        "stems.cache_limit_gib" => match num {
            Some(x) if (0.0..=1024.0).contains(&x) => Ok(()),
            _ => bad("a number from 0 to 1024"),
        },
        "broadcast.port" => match value.as_i64() {
            Some(p) if (1..=65_535).contains(&p) => Ok(()),
            _ => bad("a port from 1 to 65535"),
        },
        "automix.length" => match num {
            Some(x) if x > 0.0 && x <= 600.0 => Ok(()),
            _ => bad("a number above 0 up to 600"),
        },
        "automix.start_secs" => match num {
            Some(x) if (0.0..=600.0).contains(&x) => Ok(()),
            _ => bad("a number from 0 to 600"),
        },
        k if k.starts_with("dvs.decks.") && k.ends_with(".threshold_db") => match num {
            Some(x) if (-90.0..=-10.0).contains(&x) => Ok(()),
            _ => bad("a level from -90 to -10 dBFS"),
        },
        k if k.starts_with("dvs.decks.") && k.ends_with(".custom_hz") => match num {
            Some(x) if (100.0..=10_000.0).contains(&x) => Ok(()),
            _ => bad("a frequency from 100 to 10000 Hz"),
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
        return Err(format!("`{key}` is not changed here: {hint}"));
    }
    if top == "video" {
        return Err(format!("`{key}` has its own command (video.*); see video.state"));
    }
    if s.broadcast.broadcaster.is_some() && top == "broadcast" {
        return Err("disconnect the stream (broadcast.toggle) to change the broadcast settings".into());
    }
    check_range(key, value)?;
    if top == "dvs" {
        // The settings file may list fewer decks than the engine has.
        s.config.dvs.deck_mut(djcraft_engine::NUM_DECKS - 1);
    }
    let mut doc = serde_json::to_value(&s.config).map_err(|e| e.to_string())?;
    let slot = doc.pointer_mut(&pointer(key)).ok_or_else(|| unknown(key))?;
    // A setting that is an object or array is changed through its parts.
    if slot.is_object() || slot.is_array() {
        return Err(format!("`{key}` holds more settings; change them one by one (see settings.get)"));
    }
    // `buffer_frames` 0 means the device default.
    *slot =
        if key == "audio.buffer_frames" && value.as_i64() == Some(0) { Value::Null } else { value.clone() };
    let new: AppConfig =
        serde_json::from_value(doc).map_err(|e| format!("`{key}` does not accept that value: {e}"))?;
    let old = std::mem::replace(&mut s.config, new);
    apply(s, key, &old);
    s.save_config();
    get(s, Some(key))
}

/// Make a changed setting take effect.
fn apply(s: &mut Session, key: &str, old: &AppConfig) {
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
        "dvs" => {
            for d in 0..djcraft_engine::NUM_DECKS {
                if s.config.dvs.deck(d) != old.dvs.deck(d) {
                    dvs::apply_deck_settings(s, d);
                }
            }
        }
        "stems" => {
            // Apply a lower cache limit right away.
            let _ = stems::cache(s).evict(None);
        }
        _ => {}
    }
}
