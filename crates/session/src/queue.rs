//! Glue between the queue / automix state machine and the rest of the app.
//!
//! The machine ([`crate::automix`]) is pure; this file gathers its input (deck snapshots with the
//! tracks' mix points aligned to their current grids, the session clock), applies its actions
//! through the normal engine commands, refills the queue, and words its status for the Queue tab
//! and for automation (`automix.state`).

use crate::automix::{
    self, smart, Action, Automix, DeckSnap, InPoint, Info, InfoState, Input, OutPoint, Refill, RefillSource,
    SyncPlan, DECKS,
};
use crate::{deck_letter, fmt_time_short, Session};
use djcraft_analysis::MixPoints;
use djcraft_engine::{Command, NUM_DECKS};
use djcraft_i18n::en;
use djcraft_library::{TrackQuery, TrackRow};
use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::Instant;

/// Most library tracks a refill looks at ("the whole library").
const LIBRARY_LIMIT: usize = 50_000;
/// How long the note about a skipped missing track stays in the status (s).
const SKIPPED_NOTE_SECS: f64 = 30.0;
/// A refill that found nothing is tried again after this long (s).
const REFILL_RETRY_SECS: f64 = 10.0;
/// Hot cue (0-based) that marks where automix starts a track (IN marker, hot cue 7).
pub const IN_CUE: usize = 6;
/// Hot cue (0-based) that marks where automix mixes out of a track (OUT marker, hot cue 8).
pub const OUT_CUE: usize = 7;

/// Queue + automix runtime state kept inside the app.
pub struct QueueState {
    /// Queue contents (cached from the library).
    pub rows: Vec<TrackRow>,
    /// Reload `rows` from the database.
    pub dirty: bool,
    /// The automix state machine.
    pub automix: Automix,
    start: Instant,
    /// Audio time rendered by an offline session (its clock; a live session uses the wall clock).
    pub offline_secs: f64,
    gen_seen: [u64; DECKS],
    gen_time: [f64; DECKS],
    /// Mix points of the track each deck loaded last (with its library id).
    deck_mix: [Option<(Option<i64>, MixPoints)>; NUM_DECKS],
    /// Tracks played (or started by automix) in this session, for the smart refill.
    session_played: HashSet<i64>,
    /// Why the last refill found nothing, and when it tried.
    refill_note: Option<(f64, String)>,
    /// The last track automix skipped because its file is missing, and when.
    skipped_note: Option<(f64, String)>,
    smart_seed: u64,
    last_state: InfoState,
}

impl QueueState {
    /// Fresh state.
    pub fn new(cfg: automix::AutomixConfig) -> Self {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(1);
        Self {
            rows: Vec::new(),
            dirty: true,
            automix: Automix::new(cfg),
            start: Instant::now(),
            offline_secs: 0.0,
            gen_seen: [0; DECKS],
            gen_time: [0.0; DECKS],
            deck_mix: [None; NUM_DECKS],
            session_played: HashSet::new(),
            refill_note: None,
            skipped_note: None,
            smart_seed: seed,
            last_state: InfoState::Off,
        }
    }

    /// Total duration of the queue in seconds.
    pub fn total_secs(&self) -> f64 {
        self.rows.iter().map(|r| r.duration_secs).sum()
    }
}

/// A deck finished loading: remember the track's mix points and store them in the library (the
/// loader measured them from the decoded audio when the library had none, so tracks analysed
/// before mix points existed get them the first time they are loaded).
pub fn on_deck_loaded(s: &mut Session, deck: usize, library_id: Option<i64>, mix: Option<MixPoints>) {
    if let (Some(id), Some(m)) = (library_id, mix.as_ref()) {
        let _ = s.library.lock().set_mix_points(id, Some(m));
    }
    if let Some(slot) = s.queue.deck_mix.get_mut(deck) {
        *slot = mix.map(|m| (library_id, m));
    }
}

/// The mix points of the track on `deck`, aligned to the deck's current grid.
pub fn deck_mix_points(s: &Session, deck: usize) -> Option<MixPoints> {
    let (id, m) = s.queue.deck_mix.get(deck).copied().flatten()?;
    let ui = s.decks.get(deck)?;
    (id == ui.library_id).then(|| m.aligned(ui.grid.map.as_deref()))
}

impl Session {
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
                self.set_status(if next { en!("Playing next") } else { en!("Added to queue") });
            }
            Err(e) => self.set_status(en!("Queue error: {e}", e = e)),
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
        self.set_status(if on { en!("Automix on") } else { en!("Automix off") });
        self.save_config();
    }

    pub fn automix_skip(&mut self) {
        if self.config.automix.enabled {
            self.queue.automix.request_skip();
            self.set_status(en!("Automix: skipping to the next track"));
        } else {
            self.set_status(en!("Automix is off"));
        }
    }

    /// "Automix this list": put `ids` in the queue (after what is queued with `append`), shuffled
    /// with `shuffle`, and switch automix on. Returns the queue length.
    pub fn automix_list(&mut self, ids: &[i64], shuffle: bool, append: bool) -> Result<usize, String> {
        let mut order: Vec<i64> = ids.to_vec();
        if shuffle {
            self.queue.smart_seed = self.queue.smart_seed.wrapping_add(1);
            order = automix::refill_order(&order, None, Refill::Shuffle, self.queue.smart_seed);
        }
        if append {
            self.refresh_queue();
            order = self.queue.rows.iter().map(|r| r.id).chain(order).collect();
        }
        self.library.lock().queue_set(&order).map_err(|e| e.to_string())?;
        self.refresh_queue();
        if !self.config.automix.enabled {
            self.toggle_automix();
        }
        self.set_status(en!("Automix: {count} tracks queued", count = self.queue.rows.len()));
        Ok(self.queue.rows.len())
    }

    /// The session clock automix runs on (seconds): audio time offline, wall time live.
    fn automix_clock(&self) -> f64 {
        if self.is_offline() {
            self.queue.offline_secs
        } else {
            self.queue.start.elapsed().as_secs_f64()
        }
    }

    /// The title automix calls the next track by.
    fn automix_next_title(&self, info: &Info) -> Option<String> {
        let inn = info.in_deck?;
        if info.next_ready && !self.decks[inn].title.is_empty() {
            return Some(self.decks[inn].title.clone());
        }
        self.queue.rows.first().map(|r| r.display())
    }

    /// One-line description of what automix is doing, for the Queue tab.
    pub fn automix_status(&self) -> String {
        let info: Info = self.queue.automix.info();
        if !self.config.automix.enabled {
            return en!("Automix is off");
        }
        match info.state {
            InfoState::Off => en!("Automix is off"),
            InfoState::Idle => {
                if self.queue.rows.is_empty() {
                    en!("Waiting: the queue is empty")
                } else {
                    en!("Waiting to start")
                }
            }
            InfoState::Loading => en!("Loading the next track…"),
            InfoState::Playing => match (self.automix_next_title(&info), info.next_in_secs, info.plan) {
                (Some(t), Some(s), Some(plan)) => {
                    let (time, before) = (fmt_time_short(s), fmt_time_short(plan.before_end_secs));
                    match plan.sync {
                        SyncPlan::Synced => en!(
                            "Next: {title} in {time}, {before} before the end, tempo synced",
                            title = t,
                            time = time,
                            before = before
                        ),
                        SyncPlan::HalfDouble => en!(
                            "Next: {title} in {time}, {before} before the end, synced at double or half tempo",
                            title = t,
                            time = time,
                            before = before
                        ),
                        _ => en!(
                            "Next: {title} in {time}, {before} before the end, not synced",
                            title = t,
                            time = time,
                            before = before
                        ),
                    }
                }
                (Some(t), Some(s), None) => {
                    en!("Next: {title} in {time}", title = t, time = fmt_time_short(s))
                }
                _ => en!("Last track: automix stops when it ends"),
            },
            InfoState::Transitioning => {
                let (o, i) = (info.out_deck.unwrap_or(0), info.in_deck.unwrap_or(1));
                en!(
                    "Mixing {out} → {incoming} ({percent}%)",
                    out = deck_letter(o),
                    incoming = deck_letter(i),
                    percent = format!("{:.0}", info.progress * 100.0)
                )
            }
        }
    }

    /// Why automix does what it does: sync decisions, mix points, refill (rule 15). Shown under
    /// the status line and returned by `automix.state`.
    pub fn automix_details(&self) -> Vec<String> {
        let cfg = self.config.automix;
        let mut out = Vec::new();
        if !cfg.enabled {
            return out;
        }
        let info = self.queue.automix.info();
        if let Some(plan) = info.plan {
            match plan.sync {
                SyncPlan::OutOfRange { out_bpm, in_bpm } => out.push(en!(
                    "Not syncing: {from} BPM to {to} BPM is outside ±{range} %; a short crossfade is used instead",
                    from = format!("{out_bpm:.0}"),
                    to = format!("{in_bpm:.0}"),
                    range = format!("{:.0}", cfg.sync_range)
                )),
                SyncPlan::NoTempo => out.push(en!("Not syncing: a track has no BPM")),
                SyncPlan::HalfDouble => {
                    out.push(en!("The next track is matched at double or half its tempo"))
                }
                SyncPlan::Synced | SyncPlan::Off | SyncPlan::NotNeeded => {}
            }
            match plan.out_point {
                OutPoint::FileEnd => {
                    out.push(en!("No mix points for the playing track, using the end of the file"))
                }
                OutPoint::OutCue => out.push(en!("Mixing out at the OUT cue (hot cue 8)")),
                OutPoint::MixPoints => {}
            }
            match plan.in_point {
                InPoint::FileStart => {
                    out.push(en!("No mix points for the next track, it starts at the beginning"))
                }
                InPoint::InCue => out.push(en!("The next track starts at its IN cue (hot cue 7)")),
                InPoint::Playhead => out.push(en!("The next track starts where its playhead is")),
                InPoint::MixIn => {}
            }
        }
        if cfg.refill != Refill::Off && self.queue.rows.is_empty() {
            out.push(match cfg.source {
                RefillSource::View => en!("Queue empty, picking from the list in view"),
                RefillSource::Library => en!("Queue empty, picking from the whole library"),
            });
        }
        if let Some((_, note)) = &self.queue.refill_note {
            out.push(note.clone());
        }
        if let Some((at, note)) = &self.queue.skipped_note {
            if self.automix_clock() - at < SKIPPED_NOTE_SECS {
                out.push(note.clone());
            }
        }
        out
    }

    /// The tracks a refill draws from.
    fn refill_source_rows(&self, source: RefillSource) -> Vec<TrackRow> {
        match source {
            RefillSource::View => self.browser.rows.clone(),
            RefillSource::Library => self
                .library
                .lock()
                .query(&TrackQuery { limit: LIBRARY_LIMIT, ..Default::default() })
                .unwrap_or_default(),
        }
    }

    fn maybe_refill(&mut self) {
        let cfg = self.config.automix;
        if !cfg.enabled || cfg.refill == Refill::Off || !self.queue.rows.is_empty() {
            self.queue.refill_note = None;
            return;
        }
        let now = self.automix_clock();
        if self.queue.refill_note.as_ref().is_some_and(|(t, _)| now - t < REFILL_RETRY_SECS) {
            return;
        }
        let st = self.engine.shared().clone();
        let playing = (0..DECKS).find(|&d| {
            st.decks[d].loaded.load(Ordering::Relaxed) && st.decks[d].playing.load(Ordering::Relaxed)
        });
        let Some(p) = playing else { return };
        let rows = self.refill_source_rows(cfg.source);
        let order = match cfg.refill {
            Refill::Off => Vec::new(),
            Refill::Repeat | Refill::Shuffle => {
                let ids: Vec<i64> = rows.iter().map(|r| r.id).collect();
                self.queue.smart_seed = self.queue.smart_seed.wrapping_add(1);
                automix::refill_order(&ids, self.decks[p].library_id, cfg.refill, self.queue.smart_seed)
            }
            Refill::Smart => self.smart_pick(p, &rows).into_iter().collect(),
        };
        if order.is_empty() {
            let note = match cfg.source {
                RefillSource::View => en!("Nothing left to pick from the list in view"),
                RefillSource::Library => en!("Nothing left to pick from the library"),
            };
            self.queue.refill_note = Some((now, note));
            return;
        }
        self.queue.refill_note = None;
        let _ = self.library.lock().queue_set(&order);
        self.refresh_queue();
    }

    /// The smart refill's choice to follow the track that plays last: the one prepared on the
    /// other deck, else the one playing on `playing`.
    fn smart_pick(&mut self, playing: usize, rows: &[TrackRow]) -> Option<i64> {
        let st = self.engine.shared().clone();
        let other = 1 - playing.min(1);
        let prepared = st.decks[other].loaded.load(Ordering::Relaxed)
            && !st.decks[other].playing.load(Ordering::Relaxed);
        let ref_id =
            if prepared { self.decks[other].library_id } else { None }.or(self.decks[playing].library_id);
        let lib = self.library.lock();
        let ref_row = ref_id.and_then(|id| lib.track(id).ok().flatten());
        let info = |r: &TrackRow| smart::TrackInfo {
            id: r.id,
            bpm: r.bpm.map(f64::from).filter(|b| *b > 0.0),
            key: r.key,
            gain_db: r.analyzed.then_some(r.gain_db),
            // Library folders: a track whose file is known to be missing is never picked.
            analysed: r.analyzed && !r.missing,
        };
        let reference = match &ref_row {
            Some(r) => info(r),
            None => smart::TrackInfo { id: 0, bpm: None, key: None, gain_db: None, analysed: false },
        };
        let avoid = smart::Avoid {
            history: lib.history(smart::RECENT).unwrap_or_default().iter().map(|r| r.id).collect(),
            session: self.queue.session_played.clone(),
            now: self.decks.iter().filter_map(|d| d.library_id).collect(),
        };
        drop(lib);
        let cands: Vec<smart::TrackInfo> = rows.iter().map(info).collect();
        self.queue.smart_seed = self.queue.smart_seed.wrapping_add(1);
        // Files that are gone are skipped (asked best first, so only a few are checked).
        let exists = |id: i64| rows.iter().find(|r| r.id == id).is_some_and(|r| Path::new(&r.path).is_file());
        smart::pick(&reference, &cands, &avoid, self.config.automix.sync_range, self.queue.smart_seed, exists)
    }

    fn automix_input(&mut self) -> Input {
        let sr = self.engine.sample_rate() as f64;
        let shared = self.engine.shared().clone();
        let now = self.automix_clock();
        let mut decks: [DeckSnap; DECKS] = Default::default();
        for (d, snap) in decks.iter_mut().enumerate() {
            let st = &shared.decks[d];
            let ui = &self.decks[d];
            let gen = st.track_generation.load(Ordering::Relaxed);
            if gen != self.queue.gen_seen[d] {
                self.queue.gen_seen[d] = gen;
                self.queue.gen_time[d] = now;
            }
            let cue = |i: usize| st.hot_cues.get(i).map(|c| c.get()).filter(|c| !c.is_nan()).map(|c| c / sr);
            let loaded = st.loaded.load(Ordering::Relaxed);
            let playing = st.playing.load(Ordering::Relaxed);
            if let Some(id) = ui.library_id.filter(|_| loaded && playing) {
                self.queue.session_played.insert(id);
            }
            *snap = DeckSnap {
                loaded,
                loading: ui.loading,
                load_error: ui.error.is_some() && !ui.loading,
                playing,
                ended: st.ended.load(Ordering::Relaxed),
                pos_secs: st.position.get() / sr,
                dur_secs: st.frames.get() / sr,
                bpm: st.bpm.get() as f64,
                track_bpm: st.track_bpm.get() as f64,
                beat_phase: st.beat_phase.get() as f64,
                library_id: ui.library_id,
                generation: gen,
                since_load_secs: (now - self.queue.gen_time[d]).max(0.0),
                out_cue_secs: cue(OUT_CUE),
                tempo: st.tempo.get(),
                volume: ui.volume,
                eq_low_db: ui.eq[0],
                xfader_assign: ui.xfader_assign,
                grid: ui.grid.map.clone(),
                mix: if loaded { deck_mix_points(self, d) } else { None },
                in_cue_secs: cue(IN_CUE),
            };
        }
        Input {
            now,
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
        // A transition that starts is announced in the status line (and so the live region).
        let info = self.queue.automix.info();
        if info.state == InfoState::Transitioning && self.queue.last_state != InfoState::Transitioning {
            let inn = info.in_deck.unwrap_or(1);
            let title = self.decks.get(inn).map(|d| d.title.clone()).unwrap_or_default();
            self.set_status(en!(
                "Automix: mixing into {title} on deck {deck}",
                title = title,
                deck = deck_letter(inn)
            ));
        }
        self.queue.last_state = info.state;
    }

    fn apply_automix(&mut self, a: Action) {
        match a {
            Action::Load { deck, id } => {
                let row = self.library.lock().track(id).ok().flatten();
                // A track whose file is missing is skipped (the machine drops its queue entry and
                // moves on to the next one), never waited for.
                let gone = row.as_ref().and_then(|r| {
                    let present = crate::library_folders::check_present(self, r).is_ok()
                        && Path::new(&r.path).is_file();
                    (!present).then(|| r.title.clone())
                });
                if let Some(title) = gone {
                    self.queue.automix.load_failed(deck);
                    let note = en!("Automix skipped {title}: its file is missing", title = title);
                    self.queue.skipped_note = Some((self.automix_clock(), note.clone()));
                    self.set_status(note);
                    return;
                }
                match row {
                    Some(row) => {
                        let focus = self.focused_deck;
                        self.load_row_to_deck(deck, &row);
                        self.focused_deck = focus;
                    }
                    None => {
                        self.queue.automix.load_failed(deck);
                        self.set_status(en!("Automix: track not found in the library, skipped"));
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
            Action::Eject(d) => self.eject(d),
            Action::Seek(d, secs) => {
                let sr = f64::from(self.sample_rate());
                self.send(Command::Seek(d, secs * sr));
            }
        }
    }
}
