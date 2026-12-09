//! Hosted plugins (CLAP) in the deck and master effect slots.
//!
//! A plugin is created and activated on the UI thread and moves into the engine inside
//! [`Command::FxLoadPlugin`](crate::Command::FxLoadPlugin). It never leaves the audio thread by
//! being dropped there: a plugin that leaves its slot is stopped and pushed to the plugin garbage
//! queue, which [`EngineHandle::collect_plugin_garbage`] drains on the UI thread.

use super::{Engine, EngineHandle};
use crate::commands::FxTarget;
use djcraft_dsp::plugin::PluginEffect;

impl Engine {
    pub(super) fn load_plugin(&mut self, target: FxTarget, slot: usize, plugin: Box<dyn PluginEffect>) {
        let old = match self.fx_slot(target, slot) {
            Some(s) => s.set_plugin(Some(plugin)),
            // No such slot: the plugin goes straight back.
            None => Some(plugin),
        };
        self.discard_plugin(old);
    }

    pub(super) fn unload_plugin(&mut self, target: FxTarget, slot: usize) {
        let old = self.fx_slot(target, slot).and_then(|s| s.set_plugin(None));
        self.discard_plugin(old);
    }

    /// Hand a plugin back to the UI thread. Should the queue ever be full, the plugin is leaked
    /// rather than destroyed here: destroying a plugin is a main-thread operation that may block.
    fn discard_plugin(&mut self, plugin: Option<Box<dyn PluginEffect>>) {
        if let Some(mut p) = plugin {
            p.stop();
            if let Err(rtrb::PushError::Full(p)) = self.plugin_garbage_tx.push(p) {
                std::mem::forget(p);
            }
        }
    }

    /// Song position and play state of the deck that drives the master chain (the same deck
    /// [`Engine::master_bpm_phase`] follows).
    pub(super) fn master_transport(&self) -> (f64, bool) {
        let id = self
            .master_deck
            .filter(|m| self.decks.get(*m).is_some_and(|d| d.grid().is_some()))
            .or_else(|| self.decks.iter().position(|k| k.is_playing() && k.grid().is_some()));
        match id.and_then(|i| self.decks.get(i)) {
            Some(d) => (d.beat_position(), d.is_playing()),
            None => (0.0, false),
        }
    }
}

impl EngineHandle {
    /// Drop the hosted plugins that left their slots. Call on the UI (main) thread: CLAP plugins
    /// are deactivated and destroyed when dropped. Returns how many were dropped.
    pub fn collect_plugin_garbage(&self) -> usize {
        let mut rx = self.plugin_garbage_rx.lock();
        let mut n = 0;
        while let Ok(p) = rx.pop() {
            drop(p);
            n += 1;
        }
        n
    }
}

#[cfg(test)]
mod tests {
    use crate::track::Track;
    use crate::{Command, Engine, FxTarget};
    use djcraft_analysis::TempoMap;
    use djcraft_dsp::effects::FxContext;
    use djcraft_dsp::plugin::{PluginEffect, PluginFault, PluginStatus};
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Seen {
        gain: f32,
        stopped: bool,
        dropped_on: Option<std::thread::ThreadId>,
        last_ctx: Option<(f32, f64, bool)>,
    }

    struct Gain(Arc<Mutex<Seen>>);

    impl PluginEffect for Gain {
        fn process(&mut self, buf: &mut [f32], ctx: &FxContext) -> PluginStatus {
            let mut s = self.0.lock().unwrap();
            s.last_ctx = Some((ctx.bpm, ctx.beat_position, ctx.playing));
            buf.iter_mut().for_each(|x| *x *= s.gain);
            PluginStatus::Ok
        }
        fn set_param(&mut self, _id: u32, value: f64) {
            self.0.lock().unwrap().gain = value as f32;
        }
        fn reset(&mut self) {}
        fn stop(&mut self) {
            self.0.lock().unwrap().stopped = true;
        }
        fn report_fault(&mut self, _fault: PluginFault) {}
    }

    impl Drop for Gain {
        fn drop(&mut self) {
            if let Ok(mut s) = self.0.lock() {
                s.dropped_on = Some(std::thread::current().id());
            }
        }
    }

    fn tone(sr: u32) -> Arc<Track> {
        let frames = sr as usize * 2;
        let mut t = Track::silent(frames, sr);
        for (i, s) in t.samples.iter_mut().enumerate() {
            *s = ((i / 2) as f32 * 0.03).sin() * 0.25;
        }
        t.beatgrid = TempoMap::constant(125.0, 0.0).map(Arc::new);
        Arc::new(t)
    }

    fn peak(engine: &mut Engine, blocks: usize) -> f32 {
        let mut out = vec![0.0f32; 512 * 2];
        let mut p = 0.0f32;
        for _ in 0..blocks {
            engine.process(&mut out, 2);
            p = out.iter().fold(0.0, |a, s| a.max(s.abs()));
        }
        p
    }

    #[test]
    fn a_plugin_in_a_deck_slot_shapes_the_deck_and_sees_its_transport() {
        let (mut engine, handle) = Engine::new(48_000);
        handle.send(Command::LoadTrack(0, tone(48_000)));
        handle.send(Command::Play(0));
        handle.send(Command::SetCrossfader(0.0));
        handle.send(Command::SetMasterVolume(1.0));
        handle.send(Command::SetLimiter(false));
        let dry = peak(&mut engine, 20);

        let seen = Arc::new(Mutex::new(Seen { gain: 0.1, ..Seen::default() }));
        let target = FxTarget::Deck(0);
        handle.send(Command::FxLoadPlugin(target, 0, Box::new(Gain(seen.clone()))));
        handle.send(Command::FxMix(target, 0, 1.0));
        handle.send(Command::FxEnable(target, 0, true));
        let quiet = peak(&mut engine, 20);
        assert!(quiet < dry * 0.5, "plugin gain applied: {quiet} vs {dry}");
        let (bpm, beats, playing) = seen.lock().unwrap().last_ctx.unwrap();
        assert!((bpm - 125.0).abs() < 0.01 && beats > 0.0 && playing);

        handle.send(Command::FxPluginParam(target, 0, 0, 1.0));
        let unity = peak(&mut engine, 20);
        assert!(unity > quiet * 2.0, "parameter reached the plugin: {unity}");

        // Unloading stops the plugin and hands it back; it is dropped by the handle's thread.
        handle.send(Command::FxUnloadPlugin(target, 0));
        let mut out = vec![0.0f32; 64];
        let worker = std::thread::spawn(move || {
            engine.process(&mut out, 2);
            engine
        });
        let engine = worker.join().unwrap();
        assert!(seen.lock().unwrap().stopped);
        assert!(seen.lock().unwrap().dropped_on.is_none(), "not dropped on the audio thread");
        assert_eq!(handle.collect_plugin_garbage(), 1);
        assert_eq!(seen.lock().unwrap().dropped_on, Some(std::thread::current().id()));
        drop(engine);
    }

    #[test]
    fn replacing_or_misaddressing_a_plugin_returns_it_through_the_garbage_queue() {
        let (mut engine, handle) = Engine::new(48_000);
        let a = Arc::new(Mutex::new(Seen::default()));
        let b = Arc::new(Mutex::new(Seen::default()));
        let c = Arc::new(Mutex::new(Seen::default()));
        handle.send(Command::FxLoadPlugin(FxTarget::Master, 1, Box::new(Gain(a.clone()))));
        handle.send(Command::FxLoadPlugin(FxTarget::Master, 1, Box::new(Gain(b.clone()))));
        handle.send(Command::FxLoadPlugin(FxTarget::Deck(99), 0, Box::new(Gain(c.clone()))));
        let mut out = vec![0.0f32; 64];
        engine.process(&mut out, 2);
        assert_eq!(handle.collect_plugin_garbage(), 2);
        assert!(a.lock().unwrap().dropped_on.is_some() && c.lock().unwrap().dropped_on.is_some());
        assert!(b.lock().unwrap().dropped_on.is_none(), "the new plugin stays in the slot");
    }
}
