//! Hosted CLAP effect plugins: persisted settings (plugin folders, slot assignments with plugin
//! state), the scan, and the glue that creates plugin instances on the UI thread and moves them
//! into the engine's effect slots. The desktop app draws it (`apps/djcraft/src/ui/plugins.rs`,
//! `ui/fx.rs`); the `fx.plugin.*` commands drive it headless.

use crate::Session;
use djcraft_clap_host::{EffectSettings, PluginDescriptor, PluginHandle, ScanReport};
use djcraft_dsp::plugin::PluginFault;
use djcraft_engine::{Command, FxTarget, NUM_DECKS, NUM_FX_SLOTS};
use djcraft_i18n::en;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;

/// Largest block an effect slot hands a plugin (the engine's `MAX_BLOCK_FRAMES`); a plugin
/// activated for fewer frames would still work, it splits longer blocks itself.
const MAX_BLOCK: usize = 4096;
/// Largest plugin state kept in the config file (hex doubles it); bigger states are not saved
/// and the slot falls back to its parameter values.
const MAX_SAVED_STATE: usize = 1 << 20;

/// One slot's persisted plugin.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PluginSlotConfig {
    pub target: FxTarget,
    pub slot: usize,
    /// The CLAP plugin id.
    pub plugin_id: String,
    /// The plugin's own state (`clap.state`), hex encoded.
    #[serde(default)]
    pub state: String,
    /// Parameter values `(id, value)`, for plugins whose state cannot be saved.
    #[serde(default)]
    pub params: Vec<(u32, f64)>,
}

/// Persisted plugin settings.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct PluginSettings {
    /// Extra folders to search, besides the standard CLAP folders and `CLAP_PATH`.
    pub folders: Vec<PathBuf>,
    /// Slots holding a plugin.
    pub slots: Vec<PluginSlotConfig>,
}

/// A slot assigned to a plugin, loaded or not.
pub struct PluginSlot {
    pub plugin_id: String,
    pub name: String,
    /// `None` when the plugin could not be loaded (see `error`).
    pub handle: Option<PluginHandle>,
    /// Current value per parameter id, as the UI last set or read it.
    pub values: HashMap<u32, f64>,
    /// Why the plugin is not running, or a warning about it.
    pub error: Option<String>,
}

impl PluginSlot {
    /// The slot's fault as the audio thread reported it.
    pub fn fault(&self) -> PluginFault {
        self.handle.as_ref().map_or(PluginFault::None, PluginHandle::fault)
    }
}

/// Runtime plugin state of the app.
#[derive(Default)]
pub struct PluginsApp {
    pub report: ScanReport,
    pub scanned: bool,
    pub slots: HashMap<(FxTarget, usize), PluginSlot>,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) || s.len() > MAX_SAVED_STATE * 2 {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| s.get(i..i + 2).and_then(|b| u8::from_str_radix(b, 16).ok())).collect()
}

fn valid_slot(target: FxTarget, slot: usize) -> bool {
    slot < NUM_FX_SLOTS
        && match target {
            FxTarget::Deck(d) => d < NUM_DECKS,
            FxTarget::Master => true,
        }
}

fn cache_file(s: &Session) -> Option<PathBuf> {
    // Sessions that save no settings (headless automation) keep no scan cache either.
    s.persist_config.then(|| s.paths.data_dir.join("clap-scan-cache.json"))
}

/// The folders a scan may load plugins from: the standard CLAP folders, `CLAP_PATH` and the
/// configured folders. A confined (automation) session keeps only those inside its read roots.
fn scan_dirs(s: &Session) -> Vec<PathBuf> {
    let mut dirs = djcraft_clap_host::default_search_paths();
    dirs.extend(s.config.plugins.folders.iter().cloned());
    if s.access.is_confined() {
        dirs.retain(|d| s.access.read(d).is_ok());
    }
    dirs
}

/// Scans the plugin folders (from the cache unless `force`). Runs plugin code on the calling
/// (main) thread.
pub fn rescan(s: &mut Session, force: bool) {
    let dirs = scan_dirs(s);
    s.plugins.report = djcraft_clap_host::scan_plugins(&dirs, cache_file(s).as_deref(), force);
    s.plugins.scanned = true;
}

/// Adds a folder to the plugin search (refused outside the read roots of a confined session).
/// Call [`rescan`] after.
pub fn add_folder(s: &mut Session, folder: PathBuf) -> Result<(), String> {
    let folder = s.access.read(&folder)?;
    if !folder.is_dir() {
        return Err(en!("{folder} is not a folder", folder = folder.display()));
    }
    if !s.config.plugins.folders.contains(&folder) {
        s.config.plugins.folders.push(folder);
        s.save_config();
    }
    Ok(())
}

/// Removes a configured plugin folder and rescans.
pub fn remove_folder(s: &mut Session, index: usize) {
    if index < s.config.plugins.folders.len() {
        s.config.plugins.folders.remove(index);
        s.save_config();
        rescan(s, false);
    }
}

/// Effect plugins offered in the slot selectors.
pub fn effects(s: &Session) -> Vec<PluginDescriptor> {
    s.plugins.report.plugins.iter().filter(|p| p.is_effect()).cloned().collect()
}

/// Creates the plugin and moves it into the slot. On failure the slot is disabled and keeps the
/// assignment, with the reason shown in its panel (and returned).
fn start(s: &mut Session, cfg: &PluginSlotConfig) -> Result<(), String> {
    let key = (cfg.target, cfg.slot);
    let desc = s.plugins.report.plugins.iter().find(|p| p.id == cfg.plugin_id).cloned();
    let mut slot = PluginSlot {
        plugin_id: cfg.plugin_id.clone(),
        name: desc.as_ref().map_or_else(|| cfg.plugin_id.clone(), |d| d.name.clone()),
        handle: None,
        values: HashMap::new(),
        error: None,
    };
    // Whatever was there before leaves the engine first.
    s.send(Command::FxUnloadPlugin(cfg.target, cfg.slot));
    let desc = match desc {
        Some(d) => s.access.read(&d.path).map(|_| d),
        None => Err(en!("Plugin not found. Check the plugin folders in Settings and rescan.")),
    };
    let result = desc.and_then(|desc| {
        let settings = EffectSettings { sample_rate: f64::from(s.sample_rate()), max_block: MAX_BLOCK };
        let state = unhex(&cfg.state).filter(|b| !b.is_empty());
        djcraft_clap_host::instantiate(&desc, settings, state.as_deref(), &cfg.params).map_err(|e| {
            log::warn!("{e}");
            en!("Plugin failed to load: {e}", e = e)
        })
    });
    let out = match result {
        Ok((effect, handle)) => {
            for p in handle.params() {
                let v = cfg.params.iter().find(|(id, _)| *id == p.id).map(|(_, v)| *v);
                let v = v.or_else(|| handle.value(p.id)).unwrap_or(p.default);
                slot.values.insert(p.id, v);
            }
            slot.error = handle.state_warning().map(str::to_string);
            slot.handle = Some(handle);
            s.send(Command::FxLoadPlugin(cfg.target, cfg.slot, Box::new(effect)));
            Ok(())
        }
        Err(e) => {
            slot.error = Some(e.clone());
            s.set_fx(cfg.target, cfg.slot, |f| f.enabled = false);
            Err(e)
        }
    };
    s.plugins.slots.insert(key, slot);
    out
}

/// The persisted form of a live slot (state saved now).
fn snapshot(target: FxTarget, slot_idx: usize, slot: &PluginSlot) -> PluginSlotConfig {
    let state =
        slot.handle.as_ref().and_then(PluginHandle::save_state).filter(|s| s.len() <= MAX_SAVED_STATE);
    let mut params: Vec<(u32, f64)> = slot.values.iter().map(|(k, v)| (*k, *v)).collect();
    params.sort_by_key(|(k, _)| *k);
    PluginSlotConfig {
        target,
        slot: slot_idx,
        plugin_id: slot.plugin_id.clone(),
        state: state.map(|s| hex(&s)).unwrap_or_default(),
        params,
    }
}

/// Writes every slot (with fresh plugin state) into the config.
pub fn store(s: &mut Session) {
    let mut slots: Vec<PluginSlotConfig> =
        s.plugins.slots.iter().map(|(&(t, i), slot)| snapshot(t, i, slot)).collect();
    slots.sort_by_key(|c| (matches!(c.target, FxTarget::Master), format!("{:?}", c.target), c.slot));
    s.config.plugins.slots = slots;
}

/// A (new) engine started: put the configured plugins in its slots. The first call scans, unless
/// the session is offline with no plugin configured (headless automation scans on request).
pub fn on_engine_started(s: &mut Session) {
    if !s.plugins.scanned && (!s.is_offline() || !s.config.plugins.slots.is_empty()) {
        rescan(s, false);
    }
    // After an audio restart, keep the live plugins' latest state.
    if !s.plugins.slots.is_empty() {
        store(s);
    }
    s.plugins.slots.clear();
    for cfg in s.config.plugins.slots.clone() {
        if valid_slot(cfg.target, cfg.slot) {
            let _ = start(s, &cfg);
        }
    }
}

/// Puts plugin `plugin_id` in a slot (replacing what was there). The slot keeps the assignment
/// even when the plugin fails to load, and the error says why.
pub fn assign(s: &mut Session, target: FxTarget, slot: usize, plugin_id: &str) -> Result<(), String> {
    if !valid_slot(target, slot) {
        return Err(en!("no such effect slot"));
    }
    let cfg = PluginSlotConfig {
        target,
        slot,
        plugin_id: plugin_id.to_string(),
        state: String::new(),
        params: Vec::new(),
    };
    let out = start(s, &cfg);
    store(s);
    out
}

/// Removes a slot's plugin; the slot returns to its built-in effect. `false` when the slot held
/// no plugin.
pub fn unassign(s: &mut Session, target: FxTarget, slot: usize) -> bool {
    if s.plugins.slots.remove(&(target, slot)).is_some() {
        s.send(Command::FxUnloadPlugin(target, slot));
        store(s);
        true
    } else {
        false
    }
}

/// Sets a plugin parameter (clamped to its range; stepped parameters are rounded).
pub fn set_param(s: &mut Session, target: FxTarget, slot: usize, id: u32, value: f64) -> Result<f64, String> {
    let ps = s.plugins.slots.get_mut(&(target, slot)).ok_or(en!("the slot holds no plugin"))?;
    let h = ps.handle.as_ref().ok_or(en!("the plugin is not loaded"))?;
    let p = h.params().iter().find(|p| p.id == id).ok_or(en!("the plugin has no such parameter"))?;
    if p.read_only {
        return Err(en!("this parameter is read-only"));
    }
    if !value.is_finite() {
        return Err(en!("the value must be a finite number"));
    }
    let mut v = value.clamp(p.min, p.max);
    if p.stepped {
        v = v.round();
    }
    ps.values.insert(id, v);
    s.send(Command::FxPluginParam(target, slot, id, v));
    Ok(v)
}

/// Clears a slot's failure and runs its plugin again.
pub fn retry(s: &mut Session, target: FxTarget, slot: usize) -> Result<(), String> {
    let h = s
        .plugins
        .slots
        .get(&(target, slot))
        .and_then(|p| p.handle.as_ref())
        .ok_or(en!("the slot has no loaded plugin"))?;
    h.clear_fault();
    s.send(Command::FxPluginRetry(target, slot));
    Ok(())
}

/// Once per tick: main-thread plugin housekeeping, and reloading plugins that ask for a restart
/// (with their state).
pub fn tick(s: &mut Session) {
    let mut restart = Vec::new();
    for (&key, slot) in s.plugins.slots.iter_mut() {
        if let Some(h) = slot.handle.as_mut() {
            if h.service().restart {
                restart.push(snapshot(key.0, key.1, slot));
            }
        }
    }
    for cfg in restart {
        let _ = start(s, &cfg);
    }
}

/// Before the config is saved at exit.
pub fn on_exit(s: &mut Session) {
    store(s);
}

fn fault_name(f: PluginFault) -> &'static str {
    match f {
        PluginFault::None => "none",
        PluginFault::Error => "error (bypassed)",
        PluginFault::NonFinite => "non-finite output (silenced)",
    }
}

/// The scan result, for automation.
pub fn list_json(s: &Session) -> Value {
    let r = &s.plugins.report;
    json!({
        "scanned": s.plugins.scanned,
        "folders": s.config.plugins.folders,
        "plugins": r.plugins.iter().map(|p| json!({
            "id": p.id, "name": p.name, "vendor": p.vendor, "version": p.version,
            "effect": p.is_effect(), "path": p.path,
        })).collect::<Vec<_>>(),
        "failures": r.failures.iter().map(|f| json!({"path": f.path, "reason": f.reason})).collect::<Vec<_>>(),
        "loaded": r.loaded,
        "cached": r.cached,
    })
}

/// A slot's plugin, for automation (`null` without one).
pub fn slot_json(s: &Session, target: FxTarget, slot: usize) -> Value {
    let Some(ps) = s.plugins.slots.get(&(target, slot)) else { return Value::Null };
    let params: Vec<Value> = ps
        .handle
        .as_ref()
        .map(|h| {
            h.params()
                .iter()
                .map(|p| {
                    let v = if p.read_only { h.value(p.id) } else { ps.values.get(&p.id).copied() };
                    json!({"id": p.id, "name": p.name, "min": p.min, "max": p.max, "default": p.default,
                           "stepped": p.stepped, "read_only": p.read_only, "value": v})
                })
                .collect()
        })
        .unwrap_or_default();
    json!({
        "plugin": ps.plugin_id,
        "name": ps.name,
        "loaded": ps.handle.is_some(),
        "fault": fault_name(ps.fault()),
        "latency_samples": ps.handle.as_ref().map_or(0, PluginHandle::latency),
        "error": ps.error,
        "params": params,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_hex_round_trips_and_rejects_garbage() {
        let blob: Vec<u8> = (0..=255).collect();
        assert_eq!(unhex(&hex(&blob)), Some(blob));
        assert_eq!(unhex("abc"), None);
        assert_eq!(unhex("zz"), None);
    }

    #[test]
    fn slot_settings_survive_the_config_file() {
        let cfg = crate::config::AppConfig {
            plugins: PluginSettings {
                folders: vec![PathBuf::from("plugins")],
                slots: vec![
                    PluginSlotConfig {
                        target: FxTarget::Deck(1),
                        slot: 2,
                        plugin_id: "com.example.delay".into(),
                        state: "00ff".into(),
                        params: vec![(3, 0.25)],
                    },
                    PluginSlotConfig {
                        target: FxTarget::Master,
                        slot: 0,
                        plugin_id: "com.example.verb".into(),
                        state: String::new(),
                        params: Vec::new(),
                    },
                ],
            },
            ..Default::default()
        };
        let text = toml::to_string_pretty(&cfg).unwrap();
        let back: crate::config::AppConfig = toml::from_str(&text).unwrap();
        assert_eq!(back.plugins, cfg.plugins);
    }
}
