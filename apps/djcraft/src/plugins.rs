//! Hosted CLAP effect plugins: persisted settings (plugin folders, slot assignments with plugin
//! state), the scan, and the glue that creates plugin instances on the UI thread and moves them
//! into the engine's effect slots. Drawing lives in `ui/plugins.rs` and `ui/fx.rs`.

use crate::app::DjCraftApp;
use djcraft_clap_host::{EffectSettings, PluginDescriptor, PluginHandle, ScanReport};
use djcraft_dsp::plugin::PluginFault;
use djcraft_engine::{Command, FxTarget, NUM_DECKS, NUM_FX_SLOTS};
use serde::{Deserialize, Serialize};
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

fn cache_file(app: &DjCraftApp) -> PathBuf {
    app.paths.data_dir.join("clap-scan-cache.json")
}

/// Scans the plugin folders (from the cache unless `force`). Runs plugin code on the UI thread.
pub fn rescan(app: &mut DjCraftApp, force: bool) {
    let mut dirs = djcraft_clap_host::default_search_paths();
    dirs.extend(app.config.plugins.folders.iter().cloned());
    app.plugins.report = djcraft_clap_host::scan_plugins(&dirs, Some(&cache_file(app)), force);
    app.plugins.scanned = true;
}

/// Effect plugins offered in the slot selectors.
pub fn effects(app: &DjCraftApp) -> Vec<PluginDescriptor> {
    app.plugins.report.plugins.iter().filter(|p| p.is_effect()).cloned().collect()
}

/// Creates the plugin and moves it into the slot. On failure the slot is disabled and keeps the
/// assignment, with the reason shown in its panel.
fn start(app: &mut DjCraftApp, cfg: &PluginSlotConfig) {
    let key = (cfg.target, cfg.slot);
    let desc = app.plugins.report.plugins.iter().find(|p| p.id == cfg.plugin_id).cloned();
    let mut slot = PluginSlot {
        plugin_id: cfg.plugin_id.clone(),
        name: desc.as_ref().map_or_else(|| cfg.plugin_id.clone(), |d| d.name.clone()),
        handle: None,
        values: HashMap::new(),
        error: None,
    };
    // Whatever was there before leaves the engine first.
    app.send(Command::FxUnloadPlugin(cfg.target, cfg.slot));
    let Some(desc) = desc else {
        slot.error = Some("Plugin not found. Check the plugin folders in Settings and rescan.".into());
        app.set_fx(cfg.target, cfg.slot, |f| f.enabled = false);
        app.plugins.slots.insert(key, slot);
        return;
    };
    let settings = EffectSettings { sample_rate: f64::from(app.sample_rate()), max_block: MAX_BLOCK };
    let state = unhex(&cfg.state).filter(|s| !s.is_empty());
    match djcraft_clap_host::instantiate(&desc, settings, state.as_deref(), &cfg.params) {
        Ok((effect, handle)) => {
            for p in handle.params() {
                let v = cfg.params.iter().find(|(id, _)| *id == p.id).map(|(_, v)| *v);
                let v = v.or_else(|| handle.value(p.id)).unwrap_or(p.default);
                slot.values.insert(p.id, v);
            }
            slot.error = handle.state_warning().map(str::to_string);
            slot.handle = Some(handle);
            app.send(Command::FxLoadPlugin(cfg.target, cfg.slot, Box::new(effect)));
        }
        Err(e) => {
            log::warn!("{e}");
            slot.error = Some(format!("Plugin failed to load: {e}"));
            app.set_fx(cfg.target, cfg.slot, |f| f.enabled = false);
        }
    }
    app.plugins.slots.insert(key, slot);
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
pub fn store(app: &mut DjCraftApp) {
    let mut slots: Vec<PluginSlotConfig> =
        app.plugins.slots.iter().map(|(&(t, s), slot)| snapshot(t, s, slot)).collect();
    slots.sort_by_key(|c| (matches!(c.target, FxTarget::Master), format!("{:?}", c.target), c.slot));
    app.config.plugins.slots = slots;
}

/// A (new) engine started: put the configured plugins in its slots. The first call also scans.
pub fn on_engine_started(app: &mut DjCraftApp) {
    if !app.plugins.scanned {
        rescan(app, false);
    }
    // After an audio restart, keep the live plugins' latest state.
    if !app.plugins.slots.is_empty() {
        store(app);
    }
    app.plugins.slots.clear();
    for cfg in app.config.plugins.slots.clone() {
        if valid_slot(cfg.target, cfg.slot) {
            start(app, &cfg);
        }
    }
}

/// Puts plugin `plugin_id` in a slot (replacing what was there).
pub fn assign(app: &mut DjCraftApp, target: FxTarget, slot: usize, plugin_id: &str) {
    if !valid_slot(target, slot) {
        return;
    }
    let cfg = PluginSlotConfig {
        target,
        slot,
        plugin_id: plugin_id.to_string(),
        state: String::new(),
        params: Vec::new(),
    };
    start(app, &cfg);
    store(app);
}

/// Removes a slot's plugin; the slot returns to its built-in effect.
pub fn unassign(app: &mut DjCraftApp, target: FxTarget, slot: usize) {
    if app.plugins.slots.remove(&(target, slot)).is_some() {
        app.send(Command::FxUnloadPlugin(target, slot));
        store(app);
    }
}

/// Sets a plugin parameter from the UI.
pub fn set_param(app: &mut DjCraftApp, target: FxTarget, slot: usize, id: u32, value: f64) {
    if let Some(s) = app.plugins.slots.get_mut(&(target, slot)) {
        s.values.insert(id, value);
        app.send(Command::FxPluginParam(target, slot, id, value));
    }
}

/// Clears a slot's failure and runs its plugin again.
pub fn retry(app: &mut DjCraftApp, target: FxTarget, slot: usize) {
    if let Some(h) = app.plugins.slots.get(&(target, slot)).and_then(|s| s.handle.as_ref()) {
        h.clear_fault();
        app.send(Command::FxPluginRetry(target, slot));
    }
}

/// Once per UI frame: main-thread plugin housekeeping, and reloading plugins that ask for a
/// restart (with their state).
pub fn tick(app: &mut DjCraftApp) {
    let mut restart = Vec::new();
    for (&key, slot) in app.plugins.slots.iter_mut() {
        if let Some(h) = slot.handle.as_mut() {
            if h.service().restart {
                restart.push(snapshot(key.0, key.1, slot));
            }
        }
    }
    for cfg in restart {
        start(app, &cfg);
    }
}

/// Before the config is saved at exit.
pub fn on_exit(app: &mut DjCraftApp) {
    store(app);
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
