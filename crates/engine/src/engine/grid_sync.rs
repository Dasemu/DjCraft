//! Beat grids in the engine: handing a deck a new grid, and tempo sync that stays on the beat
//! when the tempo of either track moves.
//!
//! A synced deck plays at `master effective BPM / own local BPM`, recomputed every block, so it
//! follows a master whose grid changes tempo and its own grid's changes alike. Because a tempo
//! that changes inside a block is followed a block late, a phase lock adds a small rate
//! correction (at most ±4 %, closing the beat-phase error in about a quarter second) that keeps
//! the deck on the master's beat. A pitch bend on the synced deck suspends the lock and the
//! offset it leaves becomes the new target, so nudging a deck into place still works. While either
//! deck loops, scratches or is driven by timecode only the tempo follows.

use super::{Engine, EngineHandle};
use crate::commands::DeckId;
use djcraft_analysis::TempoMap;
use std::sync::Arc;

/// Seconds the phase lock takes to close a beat-phase error.
const PHASE_LOCK_SECS: f64 = 0.25;
/// Largest phase-lock rate correction (fraction of the rate).
const MAX_NUDGE: f64 = 0.04;

/// Shortest signed distance between two phases in `0..1` (in `-0.5..0.5`).
#[inline]
fn wrap_phase(d: f64) -> f64 {
    let d = d.rem_euclid(1.0);
    if d > 0.5 {
        d - 1.0
    } else {
        d
    }
}

impl Engine {
    /// Drop a beat grid off the audio thread.
    pub(super) fn discard_grid(&mut self, grid: Option<Arc<TempoMap>>) {
        if let Some(g) = grid {
            // If the garbage queue is full we have no choice but to drop here.
            let _ = self.grid_garbage_tx.push(g);
        }
    }

    /// Give a deck a new beat grid (`Command::SetGrid`).
    pub(super) fn set_deck_grid(&mut self, d: DeckId, grid: Option<Arc<TempoMap>>) {
        let old = match self.decks.get_mut(d) {
            Some(deck) if deck.track().is_some() => deck.set_grid(grid),
            // No track: the grid has nowhere to go.
            _ => grid,
        };
        self.discard_grid(old);
    }

    /// Match deck `d`'s tempo (with `tempo_too`) and beat phase to the master.
    pub(super) fn sync_deck(&mut self, d: DeckId, tempo_too: bool) {
        if self.decks.get(d).is_none_or(|k| k.grid().is_none()) {
            return;
        }
        let Some(m) = self.resolve_master(d) else {
            // Nobody to sync to: become the master.
            self.set_master(d);
            return;
        };
        let master_bpm = self.decks[m].effective_bpm();
        let master_phase = self.decks[m].beat_phase();
        let deck = &mut self.decks[d];
        let local = deck.local_bpm();
        if tempo_too && master_bpm > 0.0 && local > 0.0 {
            deck.set_tempo(master_bpm / local);
            deck.set_synced(true);
        }
        // Phase align by the shortest path, along the deck's own grid.
        let delta = wrap_phase(master_phase - deck.beat_phase());
        if delta.abs() > 1e-4 {
            if let Some(target) = deck.frame_plus_beats(deck.position(), delta) {
                deck.seek(target);
            }
        }
        deck.set_sync_offset(0.0);
        if self.master_deck.is_none() {
            self.set_master(m);
        }
    }

    /// Keep synced decks on the master's tempo and beat. Runs once per rendered block.
    pub(super) fn follow_master(&mut self) {
        let Some(m) = self.master_deck else {
            return;
        };
        let Some(master) = self.decks.get(m) else {
            return;
        };
        let master_bpm = master.effective_bpm();
        if master_bpm <= 0.0 {
            return;
        }
        let master_phase = master.beat_phase();
        // A loop can be any length, and its wrap jumps the beat phase: no phase lock while either
        // side loops (or rolls), only the tempo follows.
        let master_moving = master.is_playing() && !master.scratching() && !master.loop_state().active;
        for (i, deck) in self.decks.iter_mut().enumerate() {
            if i == m || !deck.is_synced() {
                continue;
            }
            let local = deck.local_bpm();
            if local <= 0.0 {
                continue;
            }
            let want = master_bpm / local;
            if (want - deck.tempo()).abs() > 1e-9 {
                deck.set_tempo(want);
            }
            let lockable = master_moving
                && deck.is_playing()
                && !deck.scratching()
                && deck.external_rate().is_none()
                && !deck.loop_state().active;
            if !lockable {
                deck.set_sync_nudge(1.0);
                continue;
            }
            let err = wrap_phase(master_phase - deck.beat_phase());
            if (deck.bend() - 1.0).abs() > 1e-9 {
                // The DJ is nudging: hold whatever offset the bend leaves.
                deck.set_sync_offset(err);
                deck.set_sync_nudge(1.0);
                continue;
            }
            let err = wrap_phase(err - deck.sync_offset());
            let beats_per_sec = deck.effective_bpm() / 60.0;
            let nudge = if beats_per_sec > 0.0 {
                (err / (beats_per_sec * PHASE_LOCK_SECS)).clamp(-MAX_NUDGE, MAX_NUDGE)
            } else {
                0.0
            };
            deck.set_sync_nudge(1.0 + nudge);
        }
    }
}

impl EngineHandle {
    /// Drop the beat grids the audio thread has released (called by `collect_garbage`).
    pub(super) fn collect_grid_garbage(&self) -> usize {
        let mut rx = self.grid_garbage_rx.lock();
        let mut n = 0;
        while rx.pop().is_ok() {
            n += 1;
        }
        n
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Command, Track};

    const SR: u32 = 48_000;

    fn track(secs: f64, grid: Option<TempoMap>) -> Arc<Track> {
        let mut t = Track::silent((secs * SR as f64) as usize, SR);
        t.beatgrid = grid.map(Arc::new);
        Arc::new(t)
    }

    /// Render `secs` of audio in 10 ms callbacks; returns the worst beat-phase difference between
    /// decks 0 and 1 seen after `settle` seconds.
    fn run(engine: &mut Engine, secs: f64, settle: f64) -> f64 {
        run_blocks(engine, secs, settle, 480)
    }

    /// [`run`] with callbacks of `frames` frames.
    fn run_blocks(engine: &mut Engine, secs: f64, settle: f64, frames: usize) -> f64 {
        let mut out = vec![0.0f32; frames * 2];
        let mut worst = 0.0f64;
        let blocks = (secs * SR as f64 / frames as f64) as usize;
        for i in 0..blocks {
            engine.process(&mut out, 2);
            if (i * frames) as f64 / SR as f64 >= settle {
                let (a, b) = (engine.deck(0).unwrap(), engine.deck(1).unwrap());
                worst = worst.max(wrap_phase(a.beat_phase() - b.beat_phase()).abs());
            }
        }
        worst
    }

    #[test]
    fn synced_deck_stays_on_a_master_whose_tempo_changes() {
        let (mut engine, handle) = Engine::new(SR);
        // Master: 124 BPM, then from 6 s (beat 12.4) 96 BPM.
        let master = TempoMap::new(&[(0.0, 0.0), (6.0, 12.4)], 96.0);
        handle.send(Command::LoadTrack(0, track(30.0, master)));
        handle.send(Command::LoadTrack(1, track(30.0, TempoMap::constant(128.0, 0.1))));
        handle.send(Command::SetMaster(0));
        handle.send(Command::Play(0));
        handle.send(Command::Seek(1, 4321.0));
        handle.send(Command::Play(1));
        handle.send(Command::Sync(1));
        // Through the change and well after it.
        let worst = run(&mut engine, 12.0, 0.0);
        assert!(worst < 0.01, "beat phase drifted by {worst} beat");
        let d1 = engine.deck(1).unwrap();
        assert!((d1.effective_bpm() - 96.0).abs() < 0.01, "follower at {}", d1.effective_bpm());
        assert!(d1.is_synced());
    }

    #[test]
    fn variable_follower_stays_on_a_steady_master() {
        let (mut engine, handle) = Engine::new(SR);
        // Follower: a live recording speeding up from 120 to about 135 BPM, a new tempo every
        // 2 s (a tempo change inside a callback is followed one callback late).
        let mut pts = vec![(0.0, 0.0)];
        for k in 1..16 {
            let (t, b) = pts[k - 1];
            pts.push((t + 2.0, b + 4.0 + 0.04 * k as f64));
        }
        let follower = TempoMap::new(&pts, 135.0);
        assert!(follower.as_ref().is_some_and(|f| f.is_variable()));
        handle.send(Command::LoadTrack(0, track(30.0, TempoMap::constant(126.0, 0.0))));
        handle.send(Command::LoadTrack(1, track(30.0, follower)));
        handle.send(Command::SetMaster(0));
        handle.send(Command::Play(0));
        handle.send(Command::Play(1));
        handle.send(Command::Sync(1));
        // Large (85 ms) callbacks, as a busy live session or an offline render may use.
        let worst = run_blocks(&mut engine, 30.0, 0.0, 4096);
        // Following the tempo alone drifts by more than 0.01 beat here; the phase lock holds it.
        assert!(worst < 0.006, "beat phase drifted by {worst} beat");
        assert!((engine.deck(1).unwrap().effective_bpm() - 126.0).abs() < 0.01);
    }

    #[test]
    fn a_pitch_bend_moves_the_locked_phase() {
        let (mut engine, handle) = Engine::new(SR);
        handle.send(Command::LoadTrack(0, track(30.0, TempoMap::constant(120.0, 0.0))));
        handle.send(Command::LoadTrack(1, track(30.0, TempoMap::constant(120.0, 0.0))));
        handle.send(Command::SetMaster(0));
        handle.send(Command::Play(0));
        handle.send(Command::Play(1));
        handle.send(Command::Sync(1));
        run(&mut engine, 1.0, 0.0);
        handle.send(Command::SetBend(1, 1.04));
        run(&mut engine, 0.5, 0.0);
        handle.send(Command::SetBend(1, 1.0));
        run(&mut engine, 2.0, 0.0);
        // The nudge (about 0.04 beat) is kept, not pulled back.
        let (a, b) = (engine.deck(0).unwrap(), engine.deck(1).unwrap());
        let d = wrap_phase(b.beat_phase() - a.beat_phase());
        assert!(d > 0.02, "offset {d}");
    }

    #[test]
    fn grid_swap_goes_through_the_garbage_queue() {
        let (mut engine, handle) = Engine::new(SR);
        handle.send(Command::LoadTrack(0, track(4.0, TempoMap::constant(120.0, 0.0))));
        let edited =
            TempoMap::constant(120.0, 0.0).and_then(|g| g.shifted(-0.001)).and_then(|g| g.scaled(0.5));
        handle.send(Command::SetGrid(0, edited.map(Arc::new)));
        let mut out = vec![0.0f32; 256 * 2];
        engine.process(&mut out, 2);
        let st = &handle.shared().decks[0];
        assert!((st.track_bpm.get() - 60.0).abs() < 1e-3, "{}", st.track_bpm.get());
        assert!((st.grid_anchor.get() + 48.0).abs() < 1e-6, "{}", st.grid_anchor.get());
        // The track's own grid (still referenced by the track) came back; so does a grid sent to
        // an empty deck.
        handle.send(Command::SetGrid(2, TempoMap::constant(100.0, 0.0).map(Arc::new)));
        engine.process(&mut out, 2);
        assert_eq!(handle.collect_grid_garbage(), 2);
    }
}
