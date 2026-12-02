//! Simulated-time tests for the automix state machine.

use super::*;
use std::collections::{HashMap, HashSet};

const DT: f64 = 0.05;

struct World {
    now: f64,
    decks: [DeckSnap; DECKS],
    load_done: [Option<(f64, i64)>; DECKS],
    xf: f32,
    queue: Vec<i64>,
    /// id -> (duration, bpm)
    tracks: HashMap<i64, (f64, f64)>,
    fail: HashSet<i64>,
    gen: u64,
    log: Vec<(f64, Action)>,
    am: Automix,
    /// id -> mix points and grid given to the deck on load.
    extras: HashMap<i64, (Option<MixPoints>, Option<std::sync::Arc<djcraft_analysis::TempoMap>>)>,
}

impl World {
    fn new(cfg: AutomixConfig) -> Self {
        let mut decks: [DeckSnap; DECKS] = Default::default();
        decks[0].xfader_assign = -1;
        decks[1].xfader_assign = 1;
        Self {
            now: 0.0,
            decks,
            load_done: [None; DECKS],
            xf: 0.5,
            queue: vec![],
            tracks: HashMap::new(),
            fail: HashSet::new(),
            gen: 0,
            log: vec![],
            am: Automix::new(AutomixConfig { enabled: true, ..cfg }),
            extras: HashMap::new(),
        }
    }

    fn track(&mut self, id: i64, dur: f64, bpm: f64) {
        self.tracks.insert(id, (dur, bpm));
    }

    fn input(&self) -> Input {
        Input {
            now: self.now,
            decks: self.decks.clone(),
            crossfader: self.xf,
            queue_front: self.queue.first().copied(),
        }
    }

    fn step(&mut self) -> Vec<Action> {
        // Complete loads.
        for d in 0..DECKS {
            if let Some((at, id)) = self.load_done[d] {
                if self.now >= at {
                    self.load_done[d] = None;
                    let s = &mut self.decks[d];
                    s.loading = false;
                    if self.fail.contains(&id) {
                        s.load_error = true;
                        s.loaded = false;
                    } else {
                        let (dur, bpm) = self.tracks[&id];
                        self.gen += 1;
                        s.loaded = true;
                        s.generation = self.gen;
                        s.dur_secs = dur;
                        s.track_bpm = bpm;
                        s.tempo = 1.0;
                        s.bpm = bpm;
                        s.pos_secs = 0.0;
                        s.ended = false;
                        s.since_load_secs = 0.0;
                        if let Some((mix, grid)) = self.extras.get(&id) {
                            s.mix = *mix;
                            s.grid = grid.clone();
                        }
                    }
                }
            }
        }
        let acts = self.am.tick(&self.input());
        for a in &acts {
            self.log.push((self.now, a.clone()));
            self.apply(a);
        }
        // Advance playback.
        for s in self.decks.iter_mut() {
            if s.loaded {
                s.since_load_secs += DT;
            }
            if s.playing {
                s.pos_secs += DT * s.tempo;
                if s.pos_secs >= s.dur_secs {
                    s.pos_secs = s.dur_secs;
                    s.playing = false;
                    s.ended = true;
                }
            }
            if s.loaded && s.track_bpm > 0.0 {
                s.beat_phase = (s.pos_secs * s.track_bpm / 60.0).fract();
            }
        }
        self.now += DT;
        acts
    }

    fn apply(&mut self, a: &Action) {
        match *a {
            Action::Load { deck, id } => {
                let s = &mut self.decks[deck];
                *s = DeckSnap {
                    loading: true,
                    library_id: Some(id),
                    xfader_assign: s.xfader_assign,
                    ..Default::default()
                };
                self.load_done[deck] = Some((self.now + 0.3, id));
            }
            Action::AdvanceQueue => {
                if !self.queue.is_empty() {
                    self.queue.remove(0);
                }
            }
            Action::Play(d) => {
                if self.decks[d].loaded {
                    self.decks[d].playing = true;
                    self.decks[d].ended = false;
                }
            }
            Action::Sync { deck, master } => {
                let m = self.decks[master].bpm;
                let t = self.decks[deck].track_bpm;
                if m > 0.0 && t > 0.0 {
                    self.decks[deck].tempo = m / t;
                    self.decks[deck].bpm = m;
                }
            }
            Action::SetKeyLock(..) => {}
            Action::SetCrossfader(x) => self.xf = x,
            Action::SetTempo(d, r) => {
                self.decks[d].tempo = r;
                self.decks[d].bpm = self.decks[d].track_bpm * r;
            }
            Action::SetVolume(d, v) => self.decks[d].volume = v,
            Action::SetEqLow(d, db) => self.decks[d].eq_low_db = db,
            Action::Eject(d) => {
                let assign = self.decks[d].xfader_assign;
                self.decks[d] = DeckSnap { xfader_assign: assign, ..Default::default() };
            }
            Action::Seek(d, secs) => {
                if self.decks[d].loaded {
                    self.decks[d].pos_secs = secs.clamp(0.0, self.decks[d].dur_secs);
                }
            }
        }
    }

    fn run(&mut self, secs: f64) {
        let n = (secs / DT).round() as usize;
        for _ in 0..n {
            self.step();
        }
    }

    fn run_until(&mut self, limit: f64, mut cond: impl FnMut(&World) -> bool) -> bool {
        let n = (limit / DT).round() as usize;
        for _ in 0..n {
            if cond(self) {
                return true;
            }
            self.step();
        }
        cond(self)
    }

    fn count(&self, f: impl Fn(&Action) -> bool) -> usize {
        self.log.iter().filter(|(_, a)| f(a)).count()
    }

    fn first_time(&self, f: impl Fn(&Action) -> bool) -> Option<f64> {
        self.log.iter().find(|(_, a)| f(a)).map(|(t, _)| *t)
    }

    /// Start with deck A playing track 1 and track 2 queued.
    fn playing_a(cfg: AutomixConfig, dur: f64, bpm: f64) -> World {
        let mut w = World::new(cfg);
        w.track(1, dur, bpm);
        w.track(2, dur, bpm);
        w.queue = vec![1, 2];
        w.xf = 0.0;
        assert!(w.run_until(5.0, |w| w.decks[0].playing));
        w
    }
}

fn cfg(style: TransitionStyle) -> AutomixConfig {
    AutomixConfig { style, unit: LengthUnit::Seconds, length: 4.0, ..Default::default() }
}

#[test]
fn disabled_does_nothing() {
    let mut w = World::new(AutomixConfig::default());
    w.am.set_config(AutomixConfig { enabled: false, ..Default::default() });
    w.track(1, 60.0, 120.0);
    w.queue = vec![1];
    w.run(5.0);
    assert!(w.log.is_empty());
    assert_eq!(w.am.info().state, InfoState::Off);
}

#[test]
fn nothing_playing_loads_front_to_a_and_plays() {
    let mut w = World::new(cfg(TransitionStyle::Smooth));
    w.track(1, 60.0, 120.0);
    w.queue = vec![1];
    w.xf = 1.0; // wrong side
    assert!(w.run_until(5.0, |w| w.decks[0].playing));
    assert_eq!(w.log[0].1, Action::Load { deck: 0, id: 1 });
    assert_eq!(w.log[1].1, Action::AdvanceQueue);
    assert!(w.queue.is_empty());
    assert_eq!(w.xf, 0.0, "crossfader moved to deck A's side so the track is audible");
}

#[test]
fn preloads_next_track_as_soon_as_a_deck_plays() {
    let mut w = World::playing_a(cfg(TransitionStyle::Smooth), 120.0, 120.0);
    assert!(w.run_until(3.0, |w| w.decks[1].loaded));
    assert_eq!(w.decks[1].library_id, Some(2));
    assert!(w.decks[0].pos_secs < 10.0, "preloaded early, deck A barely started");
    assert!(!w.decks[1].playing);
    assert!(w.queue.is_empty());
}

#[test]
fn smooth_crossfade_timeline() {
    let mut w = World::playing_a(cfg(TransitionStyle::Smooth), 30.0, 120.0);
    assert!(w.run_until(40.0, |w| w.count(|a| matches!(a, Action::Eject(0))) == 1));
    // Started when 4 s were left.
    let start = w.first_time(|a| matches!(a, Action::Play(1))).unwrap();
    let eject = w.first_time(|a| matches!(a, Action::Eject(0))).unwrap();
    assert!((start - 26.3).abs() < 0.5 || (start - 26.0).abs() < 1.0, "start {start}");
    assert!((eject - start - 4.0).abs() < 0.2, "length {}", eject - start);
    // Crossfader moves monotonically 0 -> 1.
    let xs: Vec<f32> = w
        .log
        .iter()
        .filter_map(|(_, a)| if let Action::SetCrossfader(x) = a { Some(*x) } else { None })
        .collect();
    assert!(xs.len() > 10);
    assert!(xs.windows(2).all(|p| p[1] >= p[0]), "{xs:?}");
    assert_eq!(*xs.last().unwrap(), 1.0);
    assert!(w.count(|a| matches!(a, Action::Sync { deck: 1, master: 0 })) == 1);
    assert!(w.decks[1].playing && !w.decks[0].loaded);
    // The next track (none queued) is not loaded: queue is empty.
    assert_eq!(w.count(|a| matches!(a, Action::Load { .. })), 2);
}

#[test]
fn continues_with_following_tracks_ping_pong() {
    let mut w = World::playing_a(cfg(TransitionStyle::Smooth), 20.0, 120.0);
    w.track(3, 20.0, 120.0);
    w.queue = vec![2, 3];
    w.queue.clear();
    w.queue.extend([2, 3]);
    // Track 2 was already consumed by the preload in playing_a? Queue was replaced, so reload.
    assert!(w.run_until(80.0, |w| w.count(|a| matches!(a, Action::Eject(_))) >= 2));
    assert!(w.count(|a| matches!(a, Action::Load { deck: 0, id: 3 } | Action::Load { deck: 1, id: 3 })) == 1);
}

#[test]
fn queue_empty_finishes_track_and_stops() {
    let mut w = World::new(cfg(TransitionStyle::Smooth));
    w.track(1, 10.0, 120.0);
    w.queue = vec![1];
    w.run(20.0);
    assert!(!w.decks[0].loaded, "ended track is ejected");
    assert!(!w.decks.iter().any(|d| d.playing));
    assert_eq!(w.count(|a| matches!(a, Action::Load { .. })), 1);
    assert_eq!(w.count(|a| matches!(a, Action::SetCrossfader(_))), 1);
    // Nothing more happens afterwards.
    let n = w.log.len();
    w.run(5.0);
    assert_eq!(w.log.len(), n);
    assert_eq!(w.am.info().state, InfoState::Idle);
    // Queueing a track later restarts playback.
    w.queue = vec![1];
    assert!(w.run_until(5.0, |w| w.decks.iter().any(|d| d.playing)));
}

#[test]
fn cut_switches_on_the_beat_without_overlap() {
    let mut c = cfg(TransitionStyle::Cut);
    c.unit = LengthUnit::Seconds;
    c.length = 4.0;
    let mut w = World::playing_a(c, 30.0, 120.0);
    // Step until the cut and check the outgoing deck is right on a beat boundary.
    let mut phase_at_cut = None;
    for _ in 0..(40.0 / DT) as usize {
        let acts = w.step();
        if acts.contains(&Action::Play(1)) {
            phase_at_cut = Some(w.decks[0].beat_phase);
        }
        if w.count(|a| matches!(a, Action::Eject(0))) == 1 {
            break;
        }
    }
    let p = phase_at_cut.unwrap();
    assert!(p < 0.3 || p > 0.95, "cut was not on a beat: {p}");
    let xs: Vec<f32> = w
        .log
        .iter()
        .filter_map(|(_, a)| if let Action::SetCrossfader(x) = a { Some(*x) } else { None })
        .collect();
    assert_eq!(xs, vec![0.0, 1.0], "one initial placement, then a single jump");
    let t = w.first_time(|a| matches!(a, Action::Play(1))).unwrap();
    assert!((26.0..29.0).contains(&t), "{t}");
    assert_eq!(w.log.iter().filter(|(_, a)| matches!(a, Action::Play(1))).count(), 1);
    assert!(w.decks[1].playing);
}

#[test]
fn fade_out_in_never_overlaps() {
    let mut w = World::playing_a(cfg(TransitionStyle::FadeOutIn), 30.0, 120.0);
    let mut max_sum = 0.0f32;
    let mut in_started = false;
    for _ in 0..(40.0 / DT) as usize {
        w.step();
        if w.decks[1].playing {
            in_started = true;
        }
        if w.decks[0].playing && w.decks[1].playing {
            // Audible level of each deck at this instant.
            max_sum = max_sum.max(w.decks[0].volume.min(w.decks[1].volume));
        }
        if w.count(|a| matches!(a, Action::Eject(0))) == 1 {
            break;
        }
    }
    assert!(in_started);
    assert!(max_sum < 0.05, "decks overlapped audibly: {max_sum}");
    assert_eq!(w.decks[1].volume, 1.0);
    assert_eq!(
        w.log.iter().filter(|(_, a)| matches!(a, Action::Sync { .. })).count(),
        0,
        "no sync without overlap"
    );
    // Outgoing fader restored for the next track on that deck.
    assert_eq!(w.decks[0].volume, 1.0);
}

#[test]
fn bass_swap_kills_incoming_low_then_swaps() {
    let mut w = World::playing_a(cfg(TransitionStyle::BassSwap), 30.0, 120.0);
    let mut saw_kill_in = false;
    let mut saw_swap = false;
    for _ in 0..(40.0 / DT) as usize {
        w.step();
        if w.decks[1].playing
            && w.decks[1].eq_low_db <= djcraft_dsp::eq::KILL_DB + 0.1
            && w.decks[0].eq_low_db == 0.0
        {
            saw_kill_in = true;
        }
        if w.decks[0].eq_low_db <= djcraft_dsp::eq::KILL_DB + 0.1 && w.decks[1].eq_low_db == 0.0 {
            saw_swap = true;
        }
        if w.count(|a| matches!(a, Action::Eject(0))) == 1 {
            break;
        }
    }
    assert!(saw_kill_in && saw_swap);
    assert_eq!(w.decks[1].eq_low_db, 0.0, "incoming bass restored");
    assert_eq!(w.log.iter().filter(|(_, a)| matches!(a, Action::Eject(0))).count(), 1);
}

#[test]
fn beats_length_uses_bpm() {
    let mut c = cfg(TransitionStyle::Smooth);
    c.unit = LengthUnit::Beats;
    c.length = 8.0; // 8 beats at 120 BPM = 4 s
    let mut w = World::playing_a(c, 30.0, 120.0);
    assert!(w.run_until(40.0, |w| w.count(|a| matches!(a, Action::Eject(0))) == 1));
    let start = w.first_time(|a| matches!(a, Action::Play(1))).unwrap();
    let end = w.first_time(|a| matches!(a, Action::Eject(0))).unwrap();
    assert!((end - start - 4.0).abs() < 0.2);
}

#[test]
fn beats_length_follows_a_variable_grid() {
    let mut c = cfg(TransitionStyle::Smooth);
    c.unit = LengthUnit::Beats;
    c.length = 8.0;
    let mut w = World::playing_a(c, 30.0, 120.0);
    // The outgoing track slows to 80 BPM after 10 s: its last 8 beats take 6 s, not 4 s.
    let grid = djcraft_analysis::TempoMap::new(&[(0.0, 0.0), (10.0, 20.0)], 80.0).map(std::sync::Arc::new);
    w.decks[0].grid = grid;
    assert!(w.run_until(40.0, |w| w.count(|a| matches!(a, Action::Eject(0))) == 1));
    let start = w.first_time(|a| matches!(a, Action::Play(1))).unwrap();
    let end = w.first_time(|a| matches!(a, Action::Eject(0))).unwrap();
    assert!((end - start - 6.0).abs() < 0.2, "{}", end - start);
}

#[test]
fn beats_without_bpm_falls_back_to_seconds() {
    let mut c = cfg(TransitionStyle::Smooth);
    c.unit = LengthUnit::Beats;
    c.length = 16.0; // assumed 120 BPM => 8 s
    let mut w = World::playing_a(c, 30.0, 0.0);
    assert!(w.run_until(40.0, |w| w.count(|a| matches!(a, Action::Eject(0))) == 1));
    let start = w.first_time(|a| matches!(a, Action::Play(1))).unwrap();
    let end = w.first_time(|a| matches!(a, Action::Eject(0))).unwrap();
    assert!((end - start - 8.0).abs() < 0.2, "{}", end - start);
    assert_eq!(w.count(|a| matches!(a, Action::Sync { .. })), 0, "no sync without BPM");
}

#[test]
fn sync_matches_tempo_then_restores_it() {
    let mut w = World::new(cfg(TransitionStyle::Smooth));
    w.track(1, 30.0, 128.0);
    w.track(2, 60.0, 120.0);
    w.queue = vec![1, 2];
    w.xf = 0.0;
    assert!(w.run_until(40.0, |w| w.count(|a| matches!(a, Action::Eject(0))) == 1));
    // Incoming was synced to 128 BPM.
    assert!((w.decks[1].tempo - 128.0 / 120.0).abs() < 1e-9);
    assert_eq!(w.count(|a| matches!(a, Action::SetKeyLock(1, true))), 1);
    // Ease back to the track's own tempo.
    assert!(w.run_until(20.0, |w| (w.decks[1].tempo - 1.0).abs() < 1e-9));
    let tempos: Vec<f64> = w
        .log
        .iter()
        .filter_map(|(_, a)| if let Action::SetTempo(1, r) = a { Some(*r) } else { None })
        .collect();
    assert!(tempos.windows(2).all(|p| p[1] <= p[0] + 1e-12), "{tempos:?}");
}

#[test]
fn no_restore_keeps_synced_tempo() {
    let mut c = cfg(TransitionStyle::Smooth);
    c.restore_tempo = false;
    let mut w = World::new(c);
    w.track(1, 30.0, 128.0);
    w.track(2, 60.0, 120.0);
    w.queue = vec![1, 2];
    w.xf = 0.0;
    assert!(w.run_until(40.0, |w| w.count(|a| matches!(a, Action::Eject(0))) == 1));
    w.run(15.0);
    assert!((w.decks[1].tempo - 128.0 / 120.0).abs() < 1e-9);
}

#[test]
fn sync_off_leaves_tempo_alone() {
    let mut c = cfg(TransitionStyle::Smooth);
    c.sync = false;
    let mut w = World::new(c);
    w.track(1, 30.0, 128.0);
    w.track(2, 60.0, 120.0);
    w.queue = vec![1, 2];
    w.xf = 0.0;
    assert!(w.run_until(40.0, |w| w.count(|a| matches!(a, Action::Eject(0))) == 1));
    assert_eq!(w.count(|a| matches!(a, Action::Sync { .. } | Action::SetTempo(..))), 0);
}

#[test]
fn failed_load_is_skipped() {
    let mut w = World::new(cfg(TransitionStyle::Smooth));
    w.track(1, 30.0, 120.0);
    w.track(3, 30.0, 120.0);
    w.fail.insert(2);
    w.queue = vec![1, 2, 3];
    w.xf = 0.0;
    assert!(w.run_until(5.0, |w| w.decks[0].playing));
    assert!(w.run_until(5.0, |w| w.decks[1].loaded));
    assert_eq!(w.decks[1].library_id, Some(3), "unplayable track 2 skipped");
    assert!(w.queue.is_empty());
}

#[test]
fn failed_first_load_moves_on_to_next() {
    let mut w = World::new(cfg(TransitionStyle::Smooth));
    w.track(2, 30.0, 120.0);
    w.fail.insert(1);
    w.queue = vec![1, 2];
    assert!(w.run_until(10.0, |w| w.decks.iter().any(|d| d.playing)));
    assert!(w.decks.iter().any(|d| d.playing && d.library_id == Some(2)));
}

#[test]
fn app_reported_load_failure_clears_pending() {
    let mut w = World::new(cfg(TransitionStyle::Smooth));
    w.track(2, 30.0, 120.0);
    w.queue = vec![1, 2];
    w.step();
    w.am.load_failed(0);
    // Pretend the app never started the load of 1.
    w.decks[0] = DeckSnap { xfader_assign: -1, ..Default::default() };
    w.load_done[0] = None;
    assert!(w.run_until(10.0, |w| w.decks.iter().any(|d| d.playing)));
    assert!(w.decks.iter().any(|d| d.playing && d.library_id == Some(2)));
}

#[test]
fn user_moving_crossfader_cancels_and_is_not_retried() {
    let mut w = World::playing_a(cfg(TransitionStyle::Smooth), 30.0, 120.0);
    assert!(w.run_until(40.0, |w| w.am.transitioning()));
    w.run(1.0);
    let before = w.xf;
    assert!(before > 0.0 && before < 1.0);
    w.xf = 0.1; // user grabs the fader
    w.run(2.0);
    assert!(!w.am.transitioning());
    assert_eq!(w.xf, 0.1, "automix does not fight the fader");
    assert_eq!(w.count(|a| matches!(a, Action::Eject(_))), 0);
    // Not retried for the same outgoing track.
    assert_eq!(w.count(|a| matches!(a, Action::Play(1))), 1);
    // Both decks run until the user acts: automix keeps hands off.
    let n = w.log.len();
    w.run(3.0);
    assert_eq!(w.log.len(), n);
}

#[test]
fn user_stopping_a_deck_cancels_transition() {
    let mut w = World::playing_a(cfg(TransitionStyle::BassSwap), 30.0, 120.0);
    assert!(w.run_until(40.0, |w| w.am.transitioning()));
    w.run(0.5);
    w.decks[1].playing = false; // user stops the incoming deck
    w.step();
    assert!(!w.am.transitioning());
    assert_eq!(w.decks[1].eq_low_db, 0.0, "bass kill is undone on cancel");
    assert_eq!(w.count(|a| matches!(a, Action::Eject(_))), 0);
}

#[test]
fn user_reloading_outgoing_deck_cancels() {
    let mut w = World::playing_a(cfg(TransitionStyle::Smooth), 30.0, 120.0);
    assert!(w.run_until(40.0, |w| w.am.transitioning()));
    w.gen += 1;
    w.decks[0].generation = w.gen;
    w.step();
    assert!(!w.am.transitioning());
    assert_eq!(w.count(|a| matches!(a, Action::Eject(_))), 0);
}

#[test]
fn disabling_mid_transition_cancels_and_restores_eq() {
    let mut w = World::playing_a(cfg(TransitionStyle::BassSwap), 30.0, 120.0);
    assert!(w.run_until(40.0, |w| w.am.transitioning()));
    w.am.set_config(AutomixConfig { enabled: false, ..cfg(TransitionStyle::BassSwap) });
    w.step();
    assert!(!w.am.transitioning());
    assert_eq!(w.decks[1].eq_low_db, 0.0);
}

#[test]
fn next_track_shorter_than_transition_clamps_length() {
    let mut c = cfg(TransitionStyle::Smooth);
    c.length = 10.0;
    let mut w = World::new(c);
    w.track(1, 40.0, 120.0);
    w.track(2, 6.0, 120.0);
    w.queue = vec![1, 2];
    w.xf = 0.0;
    assert!(w.run_until(60.0, |w| w.count(|a| matches!(a, Action::Eject(0))) == 1));
    let start = w.first_time(|a| matches!(a, Action::Play(1))).unwrap();
    let end = w.first_time(|a| matches!(a, Action::Eject(0))).unwrap();
    assert!(end - start <= 3.2, "{}", end - start);
    assert!(w.decks[1].playing);
}

#[test]
fn outgoing_track_shorter_than_transition_starts_immediately() {
    let mut c = cfg(TransitionStyle::Smooth);
    c.length = 10.0;
    let mut w = World::new(c);
    w.track(1, 6.0, 120.0);
    w.track(2, 60.0, 120.0);
    w.queue = vec![1, 2];
    w.xf = 0.0;
    assert!(w.run_until(30.0, |w| w.count(|a| matches!(a, Action::Eject(0))) == 1));
    let start = w.first_time(|a| matches!(a, Action::Play(1))).unwrap();
    assert!(start < 3.0, "{start}");
    assert!(w.decks[1].playing);
    assert!(w.decks[1].pos_secs < 10.0);
}

#[test]
fn skip_now_starts_transition_immediately() {
    let mut w = World::playing_a(cfg(TransitionStyle::Smooth), 300.0, 120.0);
    assert!(w.run_until(5.0, |w| w.decks[1].loaded && w.decks[1].since_load_secs > 1.0));
    assert_eq!(w.count(|a| matches!(a, Action::Play(1))), 0);
    w.am.request_skip();
    assert!(w.run_until(1.0, |w| w.am.transitioning()));
    assert!(w.run_until(10.0, |w| w.count(|a| matches!(a, Action::Eject(0))) == 1));
    assert!(w.decks[1].playing);
    assert!(w.decks[0].pos_secs < 30.0);
}

#[test]
fn skip_loads_the_next_track_when_none_is_ready() {
    let mut w = World::new(cfg(TransitionStyle::Smooth));
    w.track(1, 300.0, 120.0);
    w.track(2, 300.0, 120.0);
    w.queue = vec![1];
    w.xf = 0.0;
    assert!(w.run_until(5.0, |w| w.decks[0].playing));
    w.queue.push(2);
    w.am.request_skip();
    assert!(w.run_until(10.0, |w| w.count(|a| matches!(a, Action::Eject(0))) == 1));
    assert_eq!(w.decks[1].library_id, Some(2));
}

#[test]
fn skip_with_nothing_playing_starts_the_queue() {
    let mut w = World::new(cfg(TransitionStyle::Smooth));
    w.track(1, 30.0, 120.0);
    w.run(1.0);
    w.queue = vec![1];
    w.am.request_skip();
    assert!(w.run_until(5.0, |w| w.decks[0].playing));
}

#[test]
fn out_cue_start_mode() {
    let mut c = cfg(TransitionStyle::Smooth);
    c.start = StartMode::OutCue;
    let mut w = World::playing_a(c, 100.0, 120.0);
    w.decks[0].out_cue_secs = Some(40.0);
    assert!(w.run_until(120.0, |w| w.count(|a| matches!(a, Action::Play(1))) == 1));
    let t = w.first_time(|a| matches!(a, Action::Play(1))).unwrap();
    assert!((t - 40.0).abs() < 1.0, "{t}");
}

#[test]
fn out_cue_missing_falls_back_to_auto() {
    let mut c = cfg(TransitionStyle::Smooth);
    c.start = StartMode::OutCue;
    let mut w = World::playing_a(c, 30.0, 120.0);
    assert!(w.run_until(40.0, |w| w.count(|a| matches!(a, Action::Play(1))) == 1));
    let t = w.first_time(|a| matches!(a, Action::Play(1))).unwrap();
    assert!((t - 26.0).abs() < 1.5, "{t}");
}

#[test]
fn secs_before_end_start_mode() {
    let mut c = cfg(TransitionStyle::Smooth);
    c.start = StartMode::SecsBeforeEnd;
    c.start_secs = 12.0;
    let mut w = World::playing_a(c, 40.0, 120.0);
    assert!(w.run_until(60.0, |w| w.count(|a| matches!(a, Action::Play(1))) == 1));
    let t = w.first_time(|a| matches!(a, Action::Play(1))).unwrap();
    assert!((t - 28.0).abs() < 1.5, "{t}");
    // Overlap is limited to the configured length.
    assert!(w.run_until(20.0, |w| w.count(|a| matches!(a, Action::Eject(0))) == 1));
    let e = w.first_time(|a| matches!(a, Action::Eject(0))).unwrap();
    assert!((e - t - 4.0).abs() < 0.3);
}

#[test]
fn user_loaded_track_on_other_deck_is_used_not_replaced() {
    let mut w = World::new(cfg(TransitionStyle::Smooth));
    w.track(1, 30.0, 120.0);
    w.track(2, 30.0, 120.0);
    w.track(9, 60.0, 120.0);
    w.queue = vec![1, 2];
    w.xf = 0.0;
    assert!(w.run_until(5.0, |w| w.decks[0].playing));
    // User drops track 9 on deck B before automix preloads (or replaces the preloaded one).
    w.run_until(3.0, |w| w.decks[1].loaded);
    w.apply(&Action::Load { deck: 1, id: 9 });
    w.step();
    assert!(w.run_until(60.0, |w| w.count(|a| matches!(a, Action::Eject(0))) == 1));
    assert_eq!(w.decks[1].library_id, Some(9));
    assert_eq!(w.count(|a| matches!(a, Action::Load { id: 9, .. })), 0);
}

#[test]
fn does_not_take_over_when_user_pauses_the_only_deck() {
    let mut w = World::playing_a(cfg(TransitionStyle::Smooth), 300.0, 120.0);
    assert!(w.run_until(5.0, |w| w.decks[1].loaded && w.decks[1].since_load_secs > 1.0));
    w.decks[0].playing = false; // user pauses
    let n = w.log.len();
    w.run(5.0);
    assert_eq!(w.log.len(), n, "prepared track is not started behind the user's back");
}

#[test]
fn end_of_track_hands_over_to_prepared_deck_when_no_transition_happened() {
    let mut w = World::playing_a(cfg(TransitionStyle::Smooth), 30.0, 120.0);
    assert!(w.run_until(5.0, |w| w.decks[1].loaded && w.decks[1].since_load_secs > 1.0));
    w.decks[0].pos_secs = 29.9; // user jumps to the very end
    assert!(w.run_until(5.0, |w| w.decks[1].playing));
    assert!(w.run_until(5.0, |w| !w.decks[0].loaded));
}

#[test]
fn same_side_assignment_mixes_with_channel_faders() {
    let mut w = World::playing_a(cfg(TransitionStyle::Smooth), 30.0, 120.0);
    w.decks[1].xfader_assign = -1;
    assert!(w.run_until(40.0, |w| w.am.transitioning()));
    w.run(2.0);
    assert!(
        w.decks[0].volume < 1.0 && w.decks[1].volume > 0.0,
        "{} {}",
        w.decks[0].volume,
        w.decks[1].volume
    );
    assert!(w.run_until(10.0, |w| w.count(|a| matches!(a, Action::Eject(0))) == 1));
    assert_eq!(w.decks[1].volume, 1.0);
    assert_eq!(w.decks[0].volume, 1.0);
}

#[test]
fn reversed_crossfader_assignment_is_respected() {
    let mut w = World::new(cfg(TransitionStyle::Smooth));
    w.decks[0].xfader_assign = 1;
    w.decks[1].xfader_assign = -1;
    w.track(1, 30.0, 120.0);
    w.track(2, 30.0, 120.0);
    w.queue = vec![1, 2];
    assert!(w.run_until(5.0, |w| w.decks[0].playing));
    assert_eq!(w.xf, 1.0);
    assert!(w.run_until(40.0, |w| w.count(|a| matches!(a, Action::Eject(0))) == 1));
    assert_eq!(w.xf, 0.0);
}

#[test]
fn info_reports_countdown() {
    let mut w = World::playing_a(cfg(TransitionStyle::Smooth), 100.0, 120.0);
    w.run(2.0);
    let i = w.am.info();
    assert_eq!(i.state, InfoState::Playing);
    let n = i.next_in_secs.unwrap();
    assert!((n - (100.0 - w.decks[0].pos_secs - 4.0)).abs() < 1.0, "{n}");
    assert!(i.next_ready);
}

#[test]
fn refill_orders() {
    let ids = [1, 2, 3, 4];
    assert!(refill_order(&ids, Some(2), Refill::Off, 1).is_empty());
    assert!(refill_order(&[], None, Refill::Repeat, 1).is_empty());
    assert_eq!(refill_order(&ids, Some(2), Refill::Repeat, 1), vec![3, 4, 1, 2]);
    assert_eq!(refill_order(&ids, None, Refill::Repeat, 1), vec![1, 2, 3, 4]);
    assert_eq!(refill_order(&ids, Some(9), Refill::Repeat, 1), vec![1, 2, 3, 4]);
    let s = refill_order(&ids, Some(2), Refill::Shuffle, 42);
    assert_eq!(s.len(), 3);
    assert!(!s.contains(&2));
    let mut sorted = s.clone();
    sorted.sort();
    assert_eq!(sorted, vec![1, 3, 4]);
    assert_eq!(s, refill_order(&ids, Some(2), Refill::Shuffle, 42), "deterministic per seed");
    assert_eq!(refill_order(&[7], Some(7), Refill::Shuffle, 3), vec![7]);
}

#[test]
fn config_roundtrips_through_toml_with_defaults() {
    let c =
        AutomixConfig { style: TransitionStyle::BassSwap, start: StartMode::OutCue, ..Default::default() };
    let s = toml::to_string(&c).unwrap();
    let back: AutomixConfig = toml::from_str(&s).unwrap();
    assert_eq!(c, back);
    let partial: AutomixConfig = toml::from_str("enabled = true").unwrap();
    assert!(partial.enabled);
    assert_eq!(partial.style, TransitionStyle::Smooth);
}

/// Deck A's grid: 120 BPM with beat 0 at 0.3 s (bars of 2 s from 0.3, 2.3, ...).
fn barred(
    source: djcraft_analysis::BarSource,
    phrase_bars: u8,
) -> Option<std::sync::Arc<djcraft_analysis::TempoMap>> {
    djcraft_analysis::TempoMap::constant(120.0, 0.3).map(|m| {
        std::sync::Arc::new(m.with_bars(djcraft_analysis::BarInfo {
            source,
            phrase_bars,
            ..Default::default()
        }))
    })
}

fn start_of_transition(grid: Option<std::sync::Arc<djcraft_analysis::TempoMap>>) -> f64 {
    let mut w = World::playing_a(cfg(TransitionStyle::Smooth), 30.0, 120.0);
    w.decks[0].grid = grid;
    assert!(w.run_until(40.0, |w| w.count(|a| matches!(a, Action::Play(1))) == 1));
    w.first_time(|a| matches!(a, Action::Play(1))).unwrap()
}

#[test]
fn transitions_start_on_a_bar_line_when_the_bars_are_known() {
    use djcraft_analysis::BarSource;
    // Without bars the transition starts 4 s before the end (26 s of the track, plus the
    // moment the first track began to play).
    let loose = start_of_transition(barred(BarSource::Guessed, 0));
    let aligned = start_of_transition(barred(BarSource::Detected, 0));
    let started = loose - 26.0;
    // The bar line at or before 26 s of track time is 24.3 s.
    assert!((aligned - started - 24.3).abs() < 0.15, "aligned {aligned} loose {loose}");
    assert!(aligned < loose, "never later than the natural start");
}

#[test]
fn transitions_prefer_a_confident_phrase_boundary() {
    use djcraft_analysis::BarSource;
    let plain = start_of_transition(barred(BarSource::Detected, 0));
    let phrase = start_of_transition(barred(BarSource::Detected, 8));
    // 8-bar phrases are 16 s long from 0.3 s: the boundary before 26 s is at 16.3 s.
    assert!((plain - phrase - (24.3 - 16.3)).abs() < 0.15, "plain {plain} phrase {phrase}");
    // A 16-bar phrase boundary (0.3 s) is more than 8 bars back, so the 8-bar one is used.
    let long = start_of_transition(barred(BarSource::Detected, 16));
    assert!((long - phrase).abs() < 0.15, "long {long} phrase {phrase}");
}

// ----------------------------------------------------------------------------------------------
// Mix points, tempo sanity, one-press start
// ----------------------------------------------------------------------------------------------

/// Mix points without a grid: music from `start` to `end`.
fn points(start: f64, end: f64) -> MixPoints {
    MixPoints { audible_start: start, audible_end: end, fade_out_start: None, mix_in: start, mix_out: end }
}

/// When deck A started playing, and the track time of deck A when it was ejected.
fn out_times(w: &World) -> (f64, f64) {
    let t0 = w.first_time(|a| matches!(a, Action::Play(0))).unwrap();
    let eject = w.first_time(|a| matches!(a, Action::Eject(0))).unwrap();
    (t0, eject - t0)
}

/// Deck A: track 1 (40 s file, music until 30 s); deck B: track 2 (music from 3 s).
fn silent_tails(cfg: AutomixConfig) -> World {
    let mut w = World::new(cfg);
    w.track(1, 40.0, 120.0);
    w.track(2, 40.0, 120.0);
    w.extras.insert(1, (Some(points(0.0, 30.0)), None));
    w.extras.insert(2, (Some(points(3.0, 37.0)), None));
    w.queue = vec![1, 2];
    w.xf = 0.0;
    w
}

#[test]
fn the_transition_is_over_by_the_outgoing_audible_end() {
    let mut w = silent_tails(cfg(TransitionStyle::Smooth));
    assert!(w.run_until(60.0, |w| w.count(|a| matches!(a, Action::Eject(0))) == 1));
    let (_, out_at_eject) = out_times(&w);
    assert!(out_at_eject <= 30.0 + 2.0 * DT, "over after the music ended: {out_at_eject}");
    assert!(out_at_eject > 30.0 - 1.0, "not needlessly early: {out_at_eject}");
    // Without mix points the same tracks mix during the silent tail.
    let mut plain = silent_tails(cfg(TransitionStyle::Smooth));
    plain.extras.clear();
    assert!(plain.run_until(60.0, |w| w.count(|a| matches!(a, Action::Eject(0))) == 1));
    assert!(out_times(&plain).1 > 30.0 + 1.0, "fallback: the end of the file");
}

#[test]
fn the_incoming_track_starts_at_its_mix_in_point() {
    let mut w = silent_tails(cfg(TransitionStyle::Smooth));
    assert!(w.run_until(60.0, |w| w.count(|a| matches!(a, Action::Play(1))) == 1));
    let i = w.log.iter().position(|(_, a)| matches!(a, Action::Play(1))).unwrap();
    let seek =
        w.log[..i].iter().rev().find_map(|(_, a)| if let Action::Seek(1, p) = a { Some(*p) } else { None });
    assert_eq!(seek, Some(3.0), "seek to the mix-in point before playing");
    w.step();
    assert!(w.decks[1].pos_secs >= 3.0);
    // The first track of a set skips its leading silence too.
    let mut first = World::new(cfg(TransitionStyle::Smooth));
    first.track(2, 40.0, 120.0);
    first.extras.insert(2, (Some(points(3.0, 37.0)), None));
    first.queue = vec![2];
    assert!(first.run_until(5.0, |w| w.decks[0].playing));
    assert!(first.decks[0].pos_secs >= 3.0);
}

#[test]
fn an_in_cue_wins_over_the_mix_in_point_when_switched_on() {
    let mut c = cfg(TransitionStyle::Smooth);
    c.in_cue = true;
    let mut w = silent_tails(c);
    assert!(w.run_until(5.0, |w| w.decks[1].loaded));
    w.decks[1].in_cue_secs = Some(8.0);
    assert!(w.run_until(60.0, |w| w.count(|a| matches!(a, Action::Play(1))) == 1));
    assert_eq!(w.count(|a| matches!(a, Action::Seek(1, p) if (*p - 8.0).abs() < 1e-9)), 1);
    assert_eq!(w.am.info().plan.map(|p| p.in_point), Some(InPoint::InCue));
}

#[test]
fn a_short_track_shortens_the_transition_to_end_in_time() {
    let mut c = cfg(TransitionStyle::Smooth);
    c.length = 20.0;
    let mut w = World::new(c);
    w.track(1, 60.0, 120.0);
    w.track(2, 60.0, 120.0);
    w.extras.insert(1, (Some(points(0.0, 12.0)), None));
    w.queue = vec![1, 2];
    w.xf = 0.0;
    assert!(w.run_until(60.0, |w| w.count(|a| matches!(a, Action::Eject(0))) == 1));
    let (_, out_at_eject) = out_times(&w);
    assert!(out_at_eject <= 12.0 + 2.0 * DT, "{out_at_eject}");
    assert!(w.decks[1].playing);
}

#[test]
fn out_of_range_tempos_are_not_synced() {
    let mut c = cfg(TransitionStyle::BassSwap);
    c.unit = LengthUnit::Beats;
    c.length = 32.0;
    let mut w = World::new(c);
    w.track(1, 60.0, 92.0);
    w.track(2, 60.0, 128.0);
    w.queue = vec![1, 2];
    w.xf = 0.0;
    assert!(w.run_until(60.0, |w| w.am.info().plan.is_some()));
    assert!(matches!(w.am.info().plan.unwrap().sync, SyncPlan::OutOfRange { .. }));
    assert!(w.run_until(80.0, |w| w.count(|a| matches!(a, Action::Eject(0))) == 1));
    assert_eq!(
        w.count(|a| matches!(a, Action::Sync { .. } | Action::SetTempo(..) | Action::SetEqLow(..))),
        0
    );
    assert!((w.decks[1].tempo - 1.0).abs() < 1e-9, "the incoming track keeps its tempo");
    let start = w.first_time(|a| matches!(a, Action::Play(1))).unwrap();
    let end = w.first_time(|a| matches!(a, Action::Eject(0))).unwrap();
    assert!(end - start < 32.0 * 60.0 / 92.0 / 2.0, "a short crossfade, not 32 beats: {}", end - start);
}

#[test]
fn double_and_half_tempo_are_matched_without_pitching_an_octave() {
    let mut w = World::new(cfg(TransitionStyle::Smooth));
    w.track(1, 30.0, 140.0);
    w.track(2, 60.0, 72.0);
    w.queue = vec![1, 2];
    w.xf = 0.0;
    assert!(w.run_until(40.0, |w| w.count(|a| matches!(a, Action::Eject(0))) == 1));
    assert_eq!(w.count(|a| matches!(a, Action::Sync { .. })), 0, "the engine sync would double the tempo");
    let tempo =
        w.log.iter().find_map(|(_, a)| if let Action::SetTempo(1, r) = a { Some(*r) } else { None }).unwrap();
    assert!((tempo - 140.0 / 144.0).abs() < 1e-9, "{tempo}");
    assert_eq!(tempo_match(140.0, 72.0, 8.0).map(|m| m.0), Some(2.0));
    assert_eq!(tempo_match(70.0, 140.0, 8.0).map(|m| m.0), Some(0.5));
    assert_eq!(tempo_match(92.0, 128.0, 8.0), None);
    assert_eq!(tempo_match(124.0, 128.0, 8.0).map(|m| m.0), Some(1.0));
    assert_eq!(tempo_match(124.0, 0.0, 8.0), None);
}

#[test]
fn the_incoming_track_keeps_the_outgoing_place_in_the_bar() {
    use djcraft_analysis::{BarInfo, BarSource, TempoMap};
    let grid = || {
        TempoMap::constant(120.0, 0.0).map(|m| {
            std::sync::Arc::new(m.with_bars(BarInfo { source: BarSource::Detected, ..Default::default() }))
        })
    };
    let mut w = World::new(cfg(TransitionStyle::Smooth));
    w.track(1, 300.0, 120.0);
    w.track(2, 300.0, 120.0);
    w.extras.insert(1, (None, grid()));
    w.extras.insert(2, (Some(MixPoints { mix_in: 4.0, ..points(3.5, 290.0) }), grid()));
    w.queue = vec![1, 2];
    w.xf = 0.0;
    // Skip when deck A is two beats (1 s) past its bar line at 10 s.
    assert!(w.run_until(20.0, |w| w.decks[0].pos_secs >= 11.0 - 1e-9));
    w.am.request_skip();
    assert!(w.run_until(1.0, |w| w.count(|a| matches!(a, Action::Play(1))) == 1));
    let seek =
        w.log.iter().find_map(|(_, a)| if let Action::Seek(1, p) = a { Some(*p) } else { None }).unwrap();
    let into_bar = w.decks[0].pos_secs - DT - 10.0;
    assert!((seek - 4.0 - into_bar).abs() < 0.06, "seek {seek}, deck A {into_bar} s into its bar");
}

#[test]
fn switching_on_starts_a_loaded_deck_or_the_queue_with_one_press() {
    let mut w = World::new(cfg(TransitionStyle::Smooth));
    w.am.set_config(AutomixConfig { enabled: false, ..cfg(TransitionStyle::Smooth) });
    w.track(9, 60.0, 120.0);
    w.track(1, 60.0, 120.0);
    w.apply(&Action::Load { deck: 0, id: 9 });
    w.run(1.0);
    w.queue = vec![1];
    w.am.set_config(AutomixConfig { enabled: true, ..cfg(TransitionStyle::Smooth) });
    assert!(w.run_until(2.0, |w| w.decks[0].playing), "the loaded track plays");
    // Stopped half-way through a track, with the queue waiting: the queue starts on the free deck.
    let mut w = World::new(cfg(TransitionStyle::Smooth));
    w.am.set_config(AutomixConfig { enabled: false, ..cfg(TransitionStyle::Smooth) });
    w.track(9, 60.0, 120.0);
    w.track(1, 60.0, 120.0);
    w.apply(&Action::Load { deck: 0, id: 9 });
    w.run(1.0);
    w.decks[0].pos_secs = 45.0;
    w.queue = vec![1];
    w.am.set_config(AutomixConfig { enabled: true, ..cfg(TransitionStyle::Smooth) });
    assert!(w.run_until(3.0, |w| w.decks[1].playing));
    assert_eq!(w.decks[1].library_id, Some(1));
}

#[test]
fn the_plan_says_when_there_are_no_mix_points() {
    let mut w = World::playing_a(cfg(TransitionStyle::Smooth), 100.0, 120.0);
    assert!(w.run_until(5.0, |w| w.am.info().plan.is_some()));
    let plan = w.am.info().plan.unwrap();
    assert_eq!(
        (plan.out_point, plan.in_point, plan.sync),
        (OutPoint::FileEnd, InPoint::FileStart, SyncPlan::Synced)
    );
    let left = w.decks[0].dur_secs - w.decks[0].pos_secs;
    assert!((plan.before_end_secs - 4.0).abs() < 0.5 && plan.before_end_secs < left, "{plan:?}");
}

#[test]
fn a_track_loaded_later_is_not_started_by_switching_on() {
    // Automix on with an empty queue; the DJ loads a track a few seconds later.
    let mut w = World::new(cfg(TransitionStyle::Smooth));
    w.track(9, 60.0, 120.0);
    w.run(3.0);
    w.apply(&Action::Load { deck: 0, id: 9 });
    w.run(3.0);
    assert!(w.decks[0].loaded && !w.decks[0].playing);
    assert_eq!(w.count(|a| matches!(a, Action::Play(_))), 0);
}
