//! Beat grids on the session side: the one copy of each deck's tempo map, its edits, tap tempo,
//! re-analysis and library persistence, and the registered `deck.grid.*` commands.
//!
//! The engine never edits a grid: every edit here builds a new [`TempoMap`] from the current one
//! and the playhead, keeps it, and hands it to the deck with `Command::SetGrid` (the engine
//! returns the old map through its garbage queue). The desktop app draws the same map, so the
//! waveform, the deck readouts and automation always see the grid the deck plays.

use crate::registry::{always, opt, req, CommandSpec, Effect, ParamSpec, ParamType};
use crate::state::deck_letter;
use crate::Session;
use crossbeam_channel::{Receiver, TryRecvError};
use djcraft_analysis::tempo_map::{MAX_ANCHORS, MAX_BPM, MIN_BPM};
use djcraft_analysis::tempo_track::{self, GridMode};
use djcraft_analysis::TempoMap;
use djcraft_engine::{Command, Track};
use serde_json::{json, Value};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;

/// A re-analysis running in the background (live sessions).
#[derive(Debug, Clone)]
struct Pending {
    rx: Receiver<Option<TempoMap>>,
    track: Arc<Track>,
    mode: GridMode,
}

/// A deck's beat grid as the session knows it.
#[derive(Debug, Clone, Default)]
pub struct DeckGrid {
    /// The grid the deck plays (`None`: no tempo known).
    pub map: Option<Arc<TempoMap>>,
    /// The loaded track (its audio, for re-analysis).
    track: Option<Arc<Track>>,
    pending: Option<Pending>,
}

impl DeckGrid {
    /// A re-analysis is running.
    pub fn analysing(&self) -> bool {
        self.pending.is_some()
    }
}

/// The track was handed to deck `d` (after `Command::LoadTrack`): take its grid, or the variable
/// grid stored in the library for it.
pub fn on_track_loaded(s: &mut Session, d: usize, track: &Arc<Track>) {
    let stored = track.library_id.and_then(|id| s.library.lock().tempo_map(id).ok().flatten());
    let Some(deck) = s.decks.get_mut(d) else {
        return;
    };
    deck.grid.track = Some(track.clone());
    deck.grid.pending = None;
    match stored {
        Some(map) => {
            let map = Arc::new(map);
            deck.grid.map = Some(map.clone());
            s.send(Command::SetGrid(d, Some(map)));
        }
        None => deck.grid.map = track.beatgrid.clone(),
    }
}

/// The deck was ejected.
pub fn on_eject(s: &mut Session, d: usize) {
    if let Some(deck) = s.decks.get_mut(d) {
        deck.grid = DeckGrid::default();
    }
}

/// The grid of deck `d` for `session.state` / `deck.grid.get`.
pub fn inspect(s: &Session, d: usize) -> Value {
    let Some(deck) = s.decks.get(d) else {
        return Value::Null;
    };
    let Some(map) = deck.grid.map.as_deref() else {
        return json!({"analysing": deck.grid.analysing(), "anchors": []});
    };
    let pos = s.playhead_secs(d);
    json!({
        "variable": map.is_variable(),
        "local_bpm": map.bpm_at(pos),
        "dominant_bpm": map.dominant_bpm(deck.duration_secs),
        "beat": map.beat_at(pos),
        "analysing": deck.grid.analysing(),
        "anchors": map.anchors().iter().map(|a| json!({"secs": a.secs, "beat": a.beat, "bpm": a.bpm})).collect::<Vec<_>>(),
    })
}

/// Mono mix of a track (for re-analysis).
fn mono(track: &Track) -> Vec<f32> {
    track.samples.as_chunks::<2>().0.iter().map(|f| 0.5 * (f[0] + f[1])).collect()
}

impl Session {
    /// Playhead of deck `d` in seconds.
    pub fn playhead_secs(&self, d: usize) -> f64 {
        let sr = f64::from(self.sample_rate()).max(1.0);
        self.engine.shared().decks.get(d).map(|st| st.position.get() / sr).unwrap_or(0.0)
    }

    /// The beat grid deck `d` plays.
    pub fn deck_grid(&self, d: usize) -> Option<&Arc<TempoMap>> {
        self.decks.get(d).and_then(|k| k.grid.map.as_ref())
    }

    fn loaded(&self, d: usize) -> Result<(), String> {
        let st = self.engine.shared().decks.get(d).ok_or("no such deck")?;
        if !st.loaded.load(Ordering::Relaxed) || self.decks.get(d).is_none_or(|k| k.loading) {
            return Err(format!("deck {} has no track loaded", deck_letter(d)));
        }
        Ok(())
    }

    /// Hand deck `d` a new grid and remember to persist it.
    pub fn set_deck_grid(&mut self, d: usize, map: TempoMap) {
        let map = Arc::new(map);
        if let Some(deck) = self.decks.get_mut(d) {
            deck.grid.map = Some(map.clone());
            deck.perf.grid_dirty.set(true);
            deck.perf.grid_edit_time = Some(Instant::now());
        }
        self.send(Command::SetGrid(d, Some(map)));
    }

    /// Edit deck `d`'s grid: `edit` gets the current map and the playhead (seconds) and returns
    /// the new map or why it cannot.
    pub fn grid_edit(
        &mut self,
        d: usize,
        edit: impl FnOnce(&TempoMap, f64) -> Result<TempoMap, String>,
    ) -> Result<Value, String> {
        self.loaded(d)?;
        let map = self
            .deck_grid(d)
            .cloned()
            .ok_or("the track has no beat grid: tap the tempo or re-analyse it first")?;
        let new = edit(&map, self.playhead_secs(d))?;
        self.set_deck_grid(d, new);
        Ok(inspect(self, d))
    }

    /// Tap tempo: sets the tempo of the grid segment at the playhead (or creates a grid).
    pub fn tap_tempo(&mut self, d: usize) -> Result<Value, String> {
        self.loaded(d)?;
        let deck = self.decks.get_mut(d).ok_or("no such deck")?;
        let Some(bpm) = deck.perf.tap.tap() else {
            return Ok(json!({"taps": deck.perf.tap.count()}));
        };
        if !(MIN_BPM..=MAX_BPM).contains(&bpm) {
            return Ok(json!({"taps": deck.perf.tap.count()}));
        }
        let bpm = (bpm * 100.0).round() / 100.0;
        match self.deck_grid(d).cloned() {
            Some(map) => {
                let pos = self.playhead_secs(d);
                if let Some(new) = map.with_segment_bpm(pos, bpm) {
                    self.set_deck_grid(d, new);
                }
            }
            None => {
                if let Some(new) = TempoMap::constant(bpm, 0.0) {
                    self.set_deck_grid(d, new);
                }
            }
        }
        Ok(json!({"tapped_bpm": bpm, "grid": inspect(self, d)}))
    }

    /// Re-analyse the loaded track's grid. Offline sessions wait for the result; live ones run it
    /// in the background and apply it when it is done (if the track is still loaded).
    pub fn grid_reanalyse(&mut self, d: usize, mode: GridMode) -> Result<Value, String> {
        self.loaded(d)?;
        let track =
            self.decks.get(d).and_then(|k| k.grid.track.clone()).ok_or("the track is still loading")?;
        if self.is_offline() {
            let map = tempo_track::grid_from_mono(&mono(&track), track.sample_rate, mode);
            return self.apply_reanalysis(d, map, mode);
        }
        let (tx, rx) = crossbeam_channel::bounded(1);
        let job = track.clone();
        std::thread::Builder::new()
            .name("djcraft-grid".into())
            .spawn(move || {
                let _ = tx.send(tempo_track::grid_from_mono(&mono(&job), job.sample_rate, mode));
            })
            .map_err(|e| format!("could not start the analysis: {e}"))?;
        if let Some(deck) = self.decks.get_mut(d) {
            deck.grid.pending = Some(Pending { rx, track, mode });
        }
        self.set_status(format!("Analysing the beat grid of deck {}…", deck_letter(d)));
        Ok(json!({"analysing": true}))
    }

    fn apply_reanalysis(&mut self, d: usize, map: Option<TempoMap>, mode: GridMode) -> Result<Value, String> {
        let Some(map) = map else {
            self.set_status(format!("Deck {}: no steady beat found; the grid is unchanged", deck_letter(d)));
            return Err("no beat found to build a grid from; the grid is unchanged".into());
        };
        let variable = map.is_variable();
        let anchors = map.len();
        self.set_deck_grid(d, map);
        let msg = match (mode, variable) {
            (GridMode::Variable, false) => {
                format!("Deck {}: the tempo is steady, so the grid has one anchor", deck_letter(d))
            }
            (_, true) => format!("Deck {}: variable grid with {anchors} anchors", deck_letter(d)),
            (_, false) => format!("Deck {}: steady grid", deck_letter(d)),
        };
        self.set_status(msg);
        Ok(inspect(self, d))
    }

    /// Apply finished background re-analyses and persist settled edits.
    pub(crate) fn grid_housekeeping(&mut self) {
        for d in 0..self.decks.len() {
            let Some(p) = self.decks[d].grid.pending.clone() else {
                continue;
            };
            match p.rx.try_recv() {
                Ok(map) => {
                    self.decks[d].grid.pending = None;
                    let same = self.decks[d].grid.track.as_ref().is_some_and(|t| Arc::ptr_eq(t, &p.track));
                    if same {
                        let _ = self.apply_reanalysis(d, map, p.mode);
                    }
                }
                Err(TryRecvError::Disconnected) => {
                    self.decks[d].grid.pending = None;
                    self.set_status("The beat grid analysis stopped unexpectedly");
                }
                Err(TryRecvError::Empty) => {}
            }
        }
    }

    /// Write an edited beat grid to the library (dominant BPM, first beat and, for a variable
    /// grid, the whole map).
    pub fn save_deck_grid(&self, d: usize) {
        let Some(deck) = self.decks.get(d) else {
            return;
        };
        let (Some(id), Some(map), Some(st)) =
            (deck.library_id, deck.grid.map.as_deref(), self.engine.shared().decks.get(d))
        else {
            return;
        };
        if !deck.perf.grid_dirty.get() || deck.loading || !st.loaded.load(Ordering::Relaxed) {
            return;
        }
        let duration = deck.duration_secs;
        if self.library.lock().set_grid(id, map, duration).is_ok() {
            deck.perf.grid_dirty.set(false);
        } else {
            log::warn!("could not save the beat grid of track {id}");
        }
    }
}

// ----------------------------------------------------------------------
// Commands
// ----------------------------------------------------------------------

const DECK: ParamSpec = req("deck", ParamType::Deck, "the deck");
const INDEX: ParamSpec = opt(
    "index",
    ParamType::Int { min: 1, max: MAX_ANCHORS as i64 },
    "anchor number (1 = first); leave out for the anchor nearest the playhead",
);
const MODES: [&str; 3] = ["auto", "steady", "variable"];
const SCALES: [&str; 2] = ["double", "halve"];

fn anchor_index(s: &Session, d: usize, a: &crate::registry::Args) -> Result<usize, String> {
    let map = s.deck_grid(d).ok_or("the track has no beat grid")?;
    match a.opt_int("index") {
        Some(i) => {
            let i = usize::try_from(i - 1).map_err(|_| "anchor numbers start at 1".to_string())?;
            if i >= map.len() {
                return Err(format!("the grid has {} anchor(s)", map.len()));
            }
            Ok(i)
        }
        None => Ok(map.nearest_anchor(s.playhead_secs(d))),
    }
}

/// `deck.grid.get`.
pub const GRID_GET: CommandSpec<Session> = CommandSpec {
    id: "deck.grid.get",
    label: "Beat grid",
    help: "The deck's beat grid: its anchors (time, beat, tempo), the tempo at the playhead and the dominant tempo.",
    params: &[DECK],
    effect: Effect::Query,
    enabled: always,
    run: |s, a| Ok(inspect(s, a.deck("deck")?)),
};

/// `deck.grid.bpm.set`.
pub const GRID_BPM_SET: CommandSpec<Session> = CommandSpec {
    id: "deck.grid.bpm.set",
    label: "Set grid tempo",
    help: "Set the tempo of the grid segment at the playhead (the whole grid when it has one anchor). A segment between two anchors keeps a whole number of beats, so it gets the nearest possible tempo.",
    params: &[DECK, req("bpm", ParamType::Number { min: MIN_BPM, max: MAX_BPM }, "beats per minute")],
    effect: Effect::Changes,
    enabled: always,
    run: |s, a| {
        let bpm = a.number("bpm")?;
        s.grid_edit(a.deck("deck")?, |m, pos| {
            m.with_segment_bpm(pos, bpm)
                .ok_or_else(|| "that tempo does not change this segment (its anchors fix its beat count)".to_string())
        })
    },
};

/// `deck.grid.bpm.adjust`.
pub const GRID_BPM_ADJUST: CommandSpec<Session> = CommandSpec {
    id: "deck.grid.bpm.adjust",
    label: "Adjust grid tempo",
    help: "Raise or lower the tempo of the grid segment at the playhead by `delta` BPM (fine adjust).",
    params: &[
        DECK,
        req("delta", ParamType::Number { min: -50.0, max: 50.0 }, "BPM to add (negative: lower)"),
    ],
    effect: Effect::Changes,
    enabled: always,
    run: |s, a| {
        let delta = a.number("delta")?;
        s.grid_edit(a.deck("deck")?, |m, pos| {
            m.with_bpm_adjusted(pos, delta).ok_or_else(|| {
                "this segment's tempo is fixed by its anchors; move an anchor, or set a tempo with a different beat count"
                    .to_string()
            })
        })
    },
};

/// `deck.grid.scale`.
pub const GRID_SCALE: CommandSpec<Session> = CommandSpec {
    id: "deck.grid.scale",
    label: "Double / halve grid",
    help: "Double or halve every tempo of the grid (fixes a grid at half or double speed).",
    params: &[DECK, req("factor", ParamType::Choice(&SCALES), "double or halve")],
    effect: Effect::Changes,
    enabled: always,
    run: |s, a| {
        let f = if a.text("factor")? == "halve" { 0.5 } else { 2.0 };
        s.grid_edit(a.deck("deck")?, |m, _| {
            m.scaled(f).ok_or_else(|| "the tempo would leave 20–400 BPM".to_string())
        })
    },
};

/// `deck.grid.shift`.
pub const GRID_SHIFT: CommandSpec<Session> = CommandSpec {
    id: "deck.grid.shift",
    label: "Move grid",
    help: "Move the whole grid earlier (negative) or later by `ms` milliseconds.",
    params: &[DECK, req("ms", ParamType::Number { min: -2000.0, max: 2000.0 }, "milliseconds")],
    effect: Effect::Changes,
    enabled: always,
    run: |s, a| {
        let secs = a.number("ms")? / 1000.0;
        s.grid_edit(a.deck("deck")?, |m, _| m.shifted(secs).ok_or_else(|| "cannot move the grid".to_string()))
    },
};

/// `deck.grid.first_beat_here`.
pub const GRID_FIRST_BEAT_HERE: CommandSpec<Session> = CommandSpec {
    id: "deck.grid.first_beat_here",
    label: "Beat at playhead",
    help: "Put a beat at the playhead: a steady grid moves its anchor (first beat) here; a variable grid moves as a whole.",
    params: &[DECK],
    effect: Effect::Changes,
    enabled: always,
    run: |s, a| {
        s.grid_edit(a.deck("deck")?, |m, pos| m.with_first_beat_at(pos).ok_or_else(|| "cannot move the grid".to_string()))
    },
};

/// `deck.grid.tap`.
pub const GRID_TAP: CommandSpec<Session> = CommandSpec {
    id: "deck.grid.tap",
    label: "Tap tempo",
    help: "Tap along with the beat: from the second tap the tempo of the grid segment at the playhead follows the taps (average of up to 8 intervals; 2 s without a tap starts over).",
    params: &[DECK],
    effect: Effect::Changes,
    enabled: always,
    run: |s, a| s.tap_tempo(a.deck("deck")?),
};

/// `deck.grid.anchor.add`.
pub const GRID_ANCHOR_ADD: CommandSpec<Session> = CommandSpec {
    id: "deck.grid.anchor.add",
    label: "Add grid anchor",
    help: "Pin the grid's nearest beat to the playhead (or `seconds`): the tempo on either side follows, so the grid bends to where the music really is.",
    params: &[DECK, opt("seconds", ParamType::Number { min: 0.0, max: 86_400.0 }, "track time; default: the playhead")],
    effect: Effect::Changes,
    enabled: always,
    run: |s, a| {
        let at = a.opt_number("seconds");
        s.grid_edit(a.deck("deck")?, |m, pos| {
            m.with_anchor_added(at.unwrap_or(pos)).ok_or_else(|| {
                "no anchor added: too close to another anchor, on a beat another anchor holds, or the tempo would leave 20–400 BPM"
                    .to_string()
            })
        })
    },
};

/// `deck.grid.anchor.move`.
pub const GRID_ANCHOR_MOVE: CommandSpec<Session> = CommandSpec {
    id: "deck.grid.anchor.move",
    label: "Move grid anchor",
    help: "Move an anchor to `seconds`, or by `ms` milliseconds; its beat stays, the tempo on either side follows.",
    params: &[
        DECK,
        INDEX,
        opt("seconds", ParamType::Number { min: 0.0, max: 86_400.0 }, "new track time"),
        opt("ms", ParamType::Number { min: -10_000.0, max: 10_000.0 }, "milliseconds to move by (negative: earlier)"),
    ],
    effect: Effect::Changes,
    enabled: always,
    run: |s, a| {
        let d = a.deck("deck")?;
        let i = anchor_index(s, d, a)?;
        let (to, by) = (a.opt_number("seconds"), a.opt_number("ms"));
        s.grid_edit(d, |m, _| {
            let cur = m.anchors().get(i).map(|x| x.secs).ok_or("no such anchor")?;
            let t = match (to, by) {
                (Some(t), None) => t,
                (None, Some(ms)) => cur + ms / 1000.0,
                _ => return Err("give either `seconds` or `ms`".to_string()),
            };
            m.with_anchor_moved(i, t).ok_or_else(|| {
                "the anchor cannot pass or come within 50 ms of its neighbours, and the tempo must stay in 20–400 BPM"
                    .to_string()
            })
        })
    },
};

/// `deck.grid.anchor.delete`.
pub const GRID_ANCHOR_DELETE: CommandSpec<Session> = CommandSpec {
    id: "deck.grid.anchor.delete",
    label: "Delete grid anchor",
    help: "Delete an anchor (the one nearest the playhead unless `index` says); the tempo between its neighbours follows. A grid keeps at least one anchor.",
    params: &[DECK, INDEX],
    effect: Effect::Changes,
    enabled: always,
    run: |s, a| {
        let d = a.deck("deck")?;
        let i = anchor_index(s, d, a)?;
        s.grid_edit(d, |m, _| {
            m.with_anchor_removed(i).ok_or_else(|| "a grid keeps at least one anchor".to_string())
        })
    },
};

/// `deck.grid.editor`.
pub const GRID_EDITOR: CommandSpec<Session> = CommandSpec {
    id: "deck.grid.editor",
    label: "Grid editor",
    help: "Show or hide the deck's beat grid editor (and the grid's anchors on the waveform); toggles unless `on` is given.",
    params: &[DECK, opt("on", ParamType::Bool, "on or off; leave out to toggle")],
    effect: Effect::Changes,
    enabled: always,
    run: |s, a| {
        let d = a.deck("deck")?;
        let deck = s.decks.get_mut(d).ok_or("no such deck")?;
        let on = a.opt_bool("on").unwrap_or(!deck.perf.show_grid);
        deck.perf.show_grid = on;
        Ok(json!({"editor": on}))
    },
};

/// `deck.grid.reanalyze`.
pub const GRID_REANALYZE: CommandSpec<Session> = CommandSpec {
    id: "deck.grid.reanalyze",
    label: "Re-analyse grid",
    help: "Detect the beat grid again: `steady` gives one tempo, `variable` follows a tempo that moves (one anchor if it does not), `auto` decides. Live sessions analyse in the background.",
    params: &[DECK, req("mode", ParamType::Choice(&MODES), "auto, steady or variable")],
    effect: Effect::Changes,
    enabled: always,
    run: |s, a| {
        let mode = match a.text("mode")? {
            "steady" => GridMode::Steady,
            "variable" => GridMode::Variable,
            _ => GridMode::Auto,
        };
        s.grid_reanalyse(a.deck("deck")?, mode)
    },
};
