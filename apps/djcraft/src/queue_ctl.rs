//! Glue between the queue / automix state machine and the rest of the app.

use crate::app::{deck_letter, DjCraftApp};
use crate::automix::{self, Action, Automix, DeckSnap, Info, InfoState, Input, DECKS};
use djcraft_engine::Command;
use djcraft_library::TrackRow;
use std::sync::atomic::Ordering;
use std::time::Instant;

/// Queue + automix runtime state kept inside the app.
pub struct QueueState {
    /// Queue contents (cached from the library).
    pub rows: Vec<TrackRow>,
    /// Reload `rows` from the database.
    pub dirty: bool,
    /// The automix state machine.
    pub automix: Automix,
    start: Instant,
    gen_seen: [u64; DECKS],
    gen_time: [Instant; DECKS],
}

impl QueueState {
    /// Fresh state.
    pub fn new(cfg: automix::AutomixConfig) -> Self {
        let now = Instant::now();
        Self {
            rows: Vec::new(),
            dirty: true,
            automix: Automix::new(cfg),
            start: now,
            gen_seen: [0; DECKS],
            gen_time: [now; DECKS],
        }
    }

    /// Total duration of the queue in seconds.
    pub fn total_secs(&self) -> f64 {
        self.rows.iter().map(|r| r.duration_secs).sum()
    }
}

impl DjCraftApp {
    pub fn refresh_queue(&mut self) {
        self.queue.rows = self.library.lock().queue().unwrap_or_default();
        self.queue.dirty = false;
    }

    /// Add a library track at the end of the queue, or at the front ("play next").
    pub fn queue_add(&mut self, id: i64, next: bool) {
        let res = {
            let mut lib = self.library.lock();
            if next {
                lib.queue_push_front(id)
            } else {
                lib.queue_push_back(id)
            }
        };
        match res {
            Ok(()) => {
                self.queue.dirty = true;
                self.set_status(if next { "Playing next" } else { "Added to queue" });
            }
            Err(e) => self.set_status(format!("Queue error: {e}")),
        }
    }

    /// `Ctrl+Enter`: queue the selected library track.
    pub fn queue_add_selected(&mut self) {
        if let Some(id) = self.browser.selected.and_then(|i| self.browser.rows.get(i)).map(|r| r.id) {
            self.queue_add(id, false);
        }
    }

    pub fn queue_insert(&mut self, index: usize, id: i64) {
        let _ = self.library.lock().queue_insert(index, id);
        self.queue.dirty = true;
    }

    pub fn queue_remove(&mut self, index: usize) {
        let _ = self.library.lock().queue_remove_at(index);
        self.queue.dirty = true;
        self.refresh_queue();
    }

    pub fn queue_move(&mut self, from: usize, to: usize) {
        let _ = self.library.lock().queue_move(from, to);
        self.queue.dirty = true;
        self.refresh_queue();
    }

    pub fn queue_clear(&mut self) {
        let _ = self.library.lock().queue_clear();
        self.queue.dirty = true;
        self.refresh_queue();
    }

    /// Load queue entry `index` to `deck` and remove it from the queue.
    pub fn queue_load_to_deck(&mut self, index: usize, deck: usize) {
        if let Some(row) = self.queue.rows.get(index).cloned() {
            self.load_row_to_deck(deck, &row);
            self.queue_remove(index);
        }
    }

    pub fn toggle_automix(&mut self) {
        self.config.automix.enabled = !self.config.automix.enabled;
        let on = self.config.automix.enabled;
        self.set_status(if on { "Automix on" } else { "Automix off" });
        self.config.save(&self.paths);
    }

    pub fn automix_skip(&mut self) {
        if self.config.automix.enabled {
            self.queue.automix.request_skip();
            self.set_status("Automix: skipping to the next track");
        } else {
            self.set_status("Automix is off");
        }
    }

    /// One-line description of what automix is doing, for the Queue tab.
    pub fn automix_status(&self) -> String {
        let info: Info = self.queue.automix.info();
        if !self.config.automix.enabled {
            return "Automix is off".into();
        }
        let next_title = |app: &DjCraftApp| -> Option<String> {
            let inn = info.in_deck?;
            if info.next_ready && !app.decks[inn].title.is_empty() {
                return Some(app.decks[inn].title.clone());
            }
            app.queue.rows.first().map(|r| r.display())
        };
        match info.state {
            InfoState::Off => "Automix is off".into(),
            InfoState::Idle => {
                if self.queue.rows.is_empty() {
                    "Waiting: the queue is empty".into()
                } else {
                    "Waiting to start".into()
                }
            }
            InfoState::Loading => "Loading the next track…".into(),
            InfoState::Playing => match (next_title(self), info.next_in_secs) {
                (Some(t), Some(s)) => format!("Next: {t} in {}", crate::ui::fmt_time_short(s)),
                _ => "Last track: automix stops when it ends".into(),
            },
            InfoState::Transitioning => {
                let (o, i) = (info.out_deck.unwrap_or(0), info.in_deck.unwrap_or(1));
                format!("Mixing {} → {} ({:.0}%)", deck_letter(o), deck_letter(i), info.progress * 100.0)
            }
        }
    }

    fn maybe_refill(&mut self) {
        let cfg = self.config.automix;
        if !cfg.enabled || cfg.refill == automix::Refill::Off || !self.queue.rows.is_empty() {
            return;
        }
        let st = self.engine.shared().clone();
        let playing = (0..DECKS).find(|&d| {
            st.decks[d].loaded.load(Ordering::Relaxed) && st.decks[d].playing.load(Ordering::Relaxed)
        });
        let Some(p) = playing else { return };
        let ids: Vec<i64> = self.browser.rows.iter().map(|r| r.id).collect();
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(1);
        let order = automix::refill_order(&ids, self.decks[p].library_id, cfg.refill, seed);
        if order.is_empty() {
            return;
        }
        let _ = self.library.lock().queue_set(&order);
        self.refresh_queue();
    }

    fn automix_input(&mut self) -> Input {
        let sr = self.engine.sample_rate() as f64;
        let shared = self.engine.shared().clone();
        let now = Instant::now();
        let mut decks: [DeckSnap; DECKS] = Default::default();
        for (d, snap) in decks.iter_mut().enumerate() {
            let st = &shared.decks[d];
            let ui = &self.decks[d];
            let gen = st.track_generation.load(Ordering::Relaxed);
            if gen != self.queue.gen_seen[d] {
                self.queue.gen_seen[d] = gen;
                self.queue.gen_time[d] = now;
            }
            let hot = st.hot_cues[7].get();
            *snap = DeckSnap {
                loaded: st.loaded.load(Ordering::Relaxed),
                loading: ui.loading,
                load_error: ui.error.is_some() && !ui.loading,
                playing: st.playing.load(Ordering::Relaxed),
                ended: st.ended.load(Ordering::Relaxed),
                pos_secs: st.position.get() / sr,
                dur_secs: st.frames.get() / sr,
                bpm: st.bpm.get() as f64,
                track_bpm: st.track_bpm.get() as f64,
                beat_phase: st.beat_phase.get() as f64,
                library_id: ui.library_id,
                generation: gen,
                since_load_secs: now.duration_since(self.queue.gen_time[d]).as_secs_f64(),
                out_cue_secs: (!hot.is_nan()).then_some(hot / sr),
                tempo: st.tempo.get(),
                volume: ui.volume,
                eq_low_db: ui.eq[0],
                xfader_assign: ui.xfader_assign,
            };
        }
        Input {
            now: now.duration_since(self.queue.start).as_secs_f64(),
            decks,
            crossfader: self.mixer.crossfader,
            queue_front: self.queue.rows.first().map(|r| r.id),
        }
    }

    /// Run one automix step; called once per frame.
    pub fn tick_automix(&mut self) {
        if self.queue.dirty {
            self.refresh_queue();
        }
        self.queue.automix.set_config(self.config.automix);
        self.maybe_refill();
        let input = self.automix_input();
        let actions = self.queue.automix.tick(&input);
        for a in actions {
            self.apply_automix(a);
        }
    }

    fn apply_automix(&mut self, a: Action) {
        match a {
            Action::Load { deck, id } => {
                let row = self.library.lock().track(id).ok().flatten();
                match row {
                    Some(row) => {
                        let focus = self.focused_deck;
                        self.load_row_to_deck(deck, &row);
                        self.focused_deck = focus;
                    }
                    None => {
                        self.queue.automix.load_failed(deck);
                        self.set_status("Automix: track not found in the library, skipped");
                    }
                }
            }
            Action::AdvanceQueue => {
                let _ = self.library.lock().queue_pop_front();
                self.refresh_queue();
            }
            Action::Play(d) => self.send(Command::Play(d)),
            Action::Sync { deck, master } => {
                self.send(Command::SetMaster(master));
                self.send(Command::Sync(deck));
            }
            Action::SetKeyLock(d, on) => {
                self.decks[d].keylock = on;
                self.send(Command::SetKeyLock(d, on));
            }
            Action::SetCrossfader(x) => self.set_crossfader(x),
            Action::SetTempo(d, ratio) => {
                // The ratio may lie outside the slider range right after a sync: send it
                // raw and only clamp the displayed slider.
                let range = self.config.tempo_range.max(1.0);
                self.decks[d].tempo_slider = ((ratio - 1.0) * 100.0 / range).clamp(-1.0, 1.0);
                self.send(Command::SetTempo(d, ratio));
            }
            Action::SetVolume(d, v) => self.set_volume(d, v),
            Action::SetEqLow(d, db) => self.set_eq(d, 0, db),
            Action::Eject(d) => {
                self.save_deck_cues(d);
                self.send(Command::Eject(d));
                let ui = &mut self.decks[d];
                ui.title.clear();
                ui.artist.clear();
                ui.key = None;
                ui.waveform = None;
                ui.duration_secs = 0.0;
                ui.library_id = None;
                ui.path = None;
                ui.error = None;
                ui.loading = false;
                ui.played_marked = false;
            }
        }
    }
}
