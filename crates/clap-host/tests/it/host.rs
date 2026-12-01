//! End to end with the test plugin: scan, instantiate, process, parameters, state, faults, unload.

use crate::fixture::{lock, plugin_dir};
use djcraft_clap_host::{
    instantiate, loaded_libraries, scan_plugins, ClapEffect, ClapError, EffectSettings, PluginDescriptor,
    PluginHandle,
};
use djcraft_dsp::effects::{FxContext, FxSlot};
use djcraft_dsp::plugin::{PluginEffect, PluginFault, PluginStatus};
use std::path::Path;

const GAIN: &str = "org.djcraft.test.gain";
const P_GAIN: u32 = 1;
const P_FAULT: u32 = 2;
const P_HIDDEN: u32 = 3;
const P_TEMPO: u32 = 4;
const P_THREAD_ERRORS: u32 = 5;

const SETTINGS: EffectSettings = EffectSettings { sample_rate: 48_000.0, max_block: 256 };

fn ctx() -> FxContext {
    FxContext { sample_rate: 48_000.0, bpm: 125.0, beat_phase: 0.0, beat_position: 8.0, playing: true }
}

fn find(dir: &Path, id: &str) -> PluginDescriptor {
    let report = scan_plugins(&[dir.to_path_buf()], None, false);
    report.plugins.into_iter().find(|p| p.id == id).unwrap()
}

fn load(dir: &Path, state: Option<&[u8]>) -> (ClapEffect, PluginHandle) {
    instantiate(&find(dir, GAIN), SETTINGS, state, &[]).unwrap()
}

fn signal(frames: usize) -> Vec<f32> {
    (0..frames * 2).map(|i| ((i / 2) as f32 * 0.01).sin() * 0.5).collect()
}

#[test]
fn the_scan_finds_the_plugins_caches_them_and_unloads_the_library() {
    let Some(dir) = plugin_dir() else { return };
    let _l = lock();
    let cache = dir.join("scan-cache.json");
    let _ = std::fs::remove_file(&cache);
    let r = scan_plugins(&[dir.to_path_buf()], Some(&cache), false);
    let ids: Vec<&str> = r.plugins.iter().map(|p| p.id.as_str()).collect();
    assert!(ids.contains(&GAIN) && ids.contains(&"org.djcraft.test.synth"), "{ids:?}");
    let gain = r.plugins.iter().find(|p| p.id == GAIN).unwrap();
    assert_eq!(gain.name, "DjCraft Test Gain");
    assert!(gain.is_effect());
    assert!(!r.plugins.iter().find(|p| p.id == "org.djcraft.test.synth").unwrap().is_effect());
    assert!(r.loaded > 0);
    assert_eq!(loaded_libraries(), 0, "scanning leaves no library loaded");
    let again = scan_plugins(&[dir.to_path_buf()], Some(&cache), false);
    assert_eq!(again.loaded, 0);
    assert_eq!(again.plugins, r.plugins);
}

#[test]
fn the_gain_plugin_processes_and_follows_its_parameters() {
    let Some(dir) = plugin_dir() else { return };
    let _l = lock();
    let (mut fx, mut handle) = load(dir, None);
    assert_eq!(handle.latency(), 32);
    let ids: Vec<u32> = handle.params().iter().map(|p| p.id).collect();
    assert!(ids.contains(&P_GAIN) && !ids.contains(&P_HIDDEN), "hidden parameters are left out: {ids:?}");
    assert!(handle.params().iter().find(|p| p.id == P_TEMPO).unwrap().read_only);

    // Longer than the activated block size: split into several plugin calls.
    let input = signal(1000);
    let mut buf = input.clone();
    assert_eq!(fx.process(&mut buf, &ctx()), PluginStatus::Ok);
    assert_eq!(buf, input, "unity gain");

    fx.set_param(P_GAIN, 0.5);
    let mut buf = input.clone();
    assert_eq!(fx.process(&mut buf, &ctx()), PluginStatus::Ok);
    for (out, inp) in buf.iter().zip(&input) {
        assert!((out - inp * 0.5).abs() < 1e-6);
    }
    assert_eq!(handle.value(P_GAIN), Some(0.5));
    assert_eq!(handle.value(P_TEMPO), Some(125.0), "the deck tempo reached the plugin");
    assert_eq!(handle.value(P_THREAD_ERRORS), Some(0.0), "every call came on the thread CLAP requires");
    assert!(handle.value_text(P_FAULT, 1.0).is_some_and(|t| t == "NaN"));
    let _ = handle.service();
    fx.stop();
    drop(fx);
    drop(handle);
    assert_eq!(loaded_libraries(), 0, "the library unloads with its last instance");
}

#[test]
fn state_round_trips_into_a_new_instance() {
    let Some(dir) = plugin_dir() else { return };
    let _l = lock();
    let (mut fx, handle) = load(dir, None);
    fx.set_param(P_GAIN, 1.5);
    let mut buf = signal(64);
    fx.process(&mut buf, &ctx());
    let state = handle.save_state().unwrap();
    drop((fx, handle));

    let (mut fx, handle) = load(dir, Some(&state));
    assert!(handle.state_warning().is_none());
    assert_eq!(handle.value(P_GAIN), Some(1.5));
    let input = signal(64);
    let mut buf = input.clone();
    fx.process(&mut buf, &ctx());
    assert!(buf.iter().zip(&input).all(|(o, i)| (o - i * 1.5).abs() < 1e-6));

    // A blob the plugin refuses is reported, and the plugin starts from its defaults.
    let (_fx, handle) = load(dir, Some(b"garbage"));
    assert!(handle.state_warning().is_some());
    assert_eq!(handle.value(P_GAIN), Some(1.0));
}

#[test]
fn in_an_effect_slot_bad_output_is_silenced_and_errors_bypass_the_plugin() {
    let Some(dir) = plugin_dir() else { return };
    let _l = lock();
    let (fx, handle) = load(dir, None);
    let mut slot = FxSlot::new(48_000.0, 256);
    slot.set_enabled(true);
    slot.set_mix(1.0);
    assert!(slot.set_plugin(Some(Box::new(fx))).is_none());

    slot.set_plugin_param(P_FAULT, 1.0);
    let mut buf = signal(512);
    slot.process(&mut buf, &ctx());
    assert!(buf.iter().all(|s| s.is_finite()));
    assert_eq!(handle.fault(), PluginFault::NonFinite);

    slot.set_plugin_param(P_FAULT, 2.0);
    let input = signal(512);
    let mut buf = input.clone();
    slot.process(&mut buf, &ctx());
    assert!(slot.plugin_failed());
    assert_eq!(handle.fault(), PluginFault::Error);
    let mut buf = input.clone();
    slot.process(&mut buf, &ctx());
    assert_eq!(buf, input, "a failed plugin is bypassed");

    // Retrying clears the fault, and the repaired plugin runs again.
    slot.retry_plugin();
    assert_eq!(handle.fault(), PluginFault::None);
    slot.set_plugin_param(P_FAULT, 0.0);
    slot.set_plugin_param(P_GAIN, 0.5);
    let mut buf = input.clone();
    slot.process(&mut buf, &ctx());
    assert!(!slot.plugin_failed());
    assert!(buf.iter().zip(&input).all(|(o, i)| o.abs() <= i.abs()), "the plugin's gain applies again");
    assert!(buf != input);

    let old = slot.set_plugin(None);
    drop(old);
    drop(handle);
    assert_eq!(loaded_libraries(), 0);
}

#[test]
fn plugins_without_a_stereo_or_mono_effect_layout_are_rejected() {
    let Some(dir) = plugin_dir() else { return };
    let _l = lock();
    for id in ["org.djcraft.test.surround", "org.djcraft.test.synth"] {
        let err = instantiate(&find(dir, id), SETTINGS, None, &[]).err();
        assert!(matches!(err, Some(ClapError::Unsupported(_))), "{id}: {err:?}");
    }
    let mut missing = find(dir, GAIN);
    missing.id = "org.djcraft.test.missing".into();
    assert!(matches!(instantiate(&missing, SETTINGS, None, &[]), Err(ClapError::Instantiate(..))));
    assert_eq!(loaded_libraries(), 0);
}
