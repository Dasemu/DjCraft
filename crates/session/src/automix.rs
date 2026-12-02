//! Automix: a pure decision state machine.
//!
//! Every UI frame the app builds an [`Input`] (a snapshot of decks A and B, the mixer
//! and the front of the queue) and calls [`Automix::tick`]. The machine answers with a
//! list of [`Action`]s which the app applies through the normal engine commands and
//! app methods. The machine never touches the engine or the library, so all of its
//! behaviour can be unit tested by feeding synthetic snapshots.
//!
//! The machine is deliberately conservative about the user: if the crossfader or a
//! channel fader is moved, a deck is stopped or a track is reloaded while a
//! transition runs, the transition is cancelled and not retried for that track.

use djcraft_i18n::later;
use serde::{Deserialize, Serialize};

/// Number of decks automix drives (A and B).
pub const DECKS: usize = 2;

/// How long a freshly loaded track must have been loaded before it counts as ready (s).
const READY_DELAY: f64 = 0.5;
/// How long a load may stay pending before it is considered failed (s).
const LOAD_TIMEOUT: f64 = 30.0;
/// How long a "skip now" request stays valid while waiting for the next track (s).
const SKIP_TIMEOUT: f64 = 15.0;
/// Tolerance when comparing a fader with the value automix last wrote.
const USER_MOVE_EPS: f32 = 0.02;
/// Time (s) the engine gets to report that a started deck is playing.
const IN_START_GRACE: f64 = 0.5;
/// Shortest overlap (s) for transitions that are not cuts.
const MIN_LEN: f64 = 0.25;

/// How the two tracks are blended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TransitionStyle {
    /// Move the crossfader smoothly over the transition length.
    #[default]
    Smooth,
    /// Switch instantly on the next beat of the outgoing track.
    Cut,
    /// Fade the outgoing track out, then fade the incoming one in (no overlap).
    FadeOutIn,
    /// Crossfade with the incoming bass killed for the first half, then swapped.
    BassSwap,
}

impl TransitionStyle {
    /// All styles, for UI lists.
    pub const ALL: [TransitionStyle; 4] = [
        TransitionStyle::Smooth,
        TransitionStyle::Cut,
        TransitionStyle::FadeOutIn,
        TransitionStyle::BassSwap,
    ];

    /// UI label.
    pub fn label(self) -> &'static str {
        match self {
            TransitionStyle::Smooth => later("Smooth crossfade"),
            TransitionStyle::Cut => later("Cut on the beat"),
            TransitionStyle::FadeOutIn => later("Fade out / fade in"),
            TransitionStyle::BassSwap => later("EQ bass swap"),
        }
    }
}

/// Unit of the transition length.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LengthUnit {
    /// Musical beats (needs a BPM on both tracks, otherwise a time is derived).
    #[default]
    Beats,
    /// Plain seconds.
    Seconds,
}

/// When the transition begins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum StartMode {
    /// `length` before the end of the outgoing track.
    #[default]
    Auto,
    /// At the OUT marker (hot cue 8) of the outgoing track, falling back to `Auto`.
    OutCue,
    /// `start_secs` before the end of the outgoing track.
    SecsBeforeEnd,
}

/// What to do when the queue runs dry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Refill {
    /// Stop after the current track.
    #[default]
    Off,
    /// Re-queue the current track list in order.
    Repeat,
    /// Re-queue the current track list in random order.
    Shuffle,
}

/// Persistent automix settings.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutomixConfig {
    /// Automix on/off.
    pub enabled: bool,
    /// Transition style.
    pub style: TransitionStyle,
    /// Unit of `length`.
    pub unit: LengthUnit,
    /// Transition length in `unit` (4/8/16/32 beats or 5/10/20 s).
    pub length: f64,
    /// Tempo-sync the incoming track to the outgoing one (key lock on).
    pub sync: bool,
    /// After a synced transition, ease the incoming track back to its own tempo.
    pub restore_tempo: bool,
    /// When the transition starts.
    pub start: StartMode,
    /// Seconds before the end, for [`StartMode::SecsBeforeEnd`].
    pub start_secs: f64,
    /// Queue refill policy.
    pub refill: Refill,
}

impl Default for AutomixConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            style: TransitionStyle::Smooth,
            unit: LengthUnit::Beats,
            length: 16.0,
            sync: true,
            restore_tempo: true,
            start: StartMode::Auto,
            start_secs: 20.0,
            refill: Refill::Off,
        }
    }
}

/// Snapshot of one deck.
#[derive(Debug, Clone, PartialEq)]
pub struct DeckSnap {
    /// A track is loaded in the engine.
    pub loaded: bool,
    /// A load is in flight.
    pub loading: bool,
    /// The last load failed.
    pub load_error: bool,
    /// Playing.
    pub playing: bool,
    /// The track ran to its end and auto-stopped.
    pub ended: bool,
    /// Position (s of track time).
    pub pos_secs: f64,
    /// Track length (s of track time).
    pub dur_secs: f64,
    /// Effective BPM (grid x tempo), 0 if unknown.
    pub bpm: f64,
    /// Original track BPM, 0 if unknown.
    pub track_bpm: f64,
    /// Phase within the beat, 0..1.
    pub beat_phase: f64,
    /// Library id of the loaded track.
    pub library_id: Option<i64>,
    /// Engine track generation (changes on every load/eject).
    pub generation: u64,
    /// Seconds since the track finished loading.
    pub since_load_secs: f64,
    /// Position of the OUT marker (hot cue 8) in seconds, if set.
    pub out_cue_secs: Option<f64>,
    /// Tempo ratio (1.0 = original speed).
    pub tempo: f64,
    /// Channel fader 0..1.
    pub volume: f32,
    /// Low EQ in dB.
    pub eq_low_db: f32,
    /// Crossfader side: -1 left, 0 thru, 1 right.
    pub xfader_assign: i8,
    /// Beat grid of the loaded track (beat-length transitions follow a variable tempo).
    pub grid: Option<std::sync::Arc<djcraft_analysis::TempoMap>>,
}

impl Default for DeckSnap {
    fn default() -> Self {
        Self {
            loaded: false,
            loading: false,
            load_error: false,
            playing: false,
            ended: false,
            pos_secs: 0.0,
            dur_secs: 0.0,
            bpm: 0.0,
            track_bpm: 0.0,
            beat_phase: 0.0,
            library_id: None,
            generation: 0,
            since_load_secs: 0.0,
            out_cue_secs: None,
            tempo: 1.0,
            volume: 1.0,
            eq_low_db: 0.0,
            xfader_assign: 0,
            grid: None,
        }
    }
}

/// Furthest (in bars) a transition start may move earlier to land on a phrase boundary.
const PHRASE_SLACK_BARS: f64 = 8.0;
/// A bar line this recently behind the playhead still counts as the moment to start.
const JUST_PASSED_SECS: f64 = 0.25;

impl DeckSnap {
    /// `until` (real seconds from now) moved earlier so that the start lands on a bar line of the
    /// track's grid: the boundary of the detected phrase length (or half of it) when one lies
    /// within [`PHRASE_SLACK_BARS`] bars, else the bar line at or before. A grid whose bar
    /// position is only guessed, or a bar line already behind the playhead, leaves it alone.
    fn bar_aligned_until(&self, until: f64) -> f64 {
        let Some(g) = self.grid.as_deref().filter(|g| !g.bars().is_guessed()) else {
            return until;
        };
        let rate = self.rate();
        if rate <= 0.0 || !until.is_finite() {
            return until;
        }
        let beat = g.beat_at(self.pos_secs + until * rate);
        let per = f64::from(g.beats_per_bar());
        let phrase = u32::from(g.bars().phrase_bars);
        let phrase_start = [phrase, phrase / 2]
            .into_iter()
            .filter(|p| *p >= 4)
            .map(|p| g.phrase_start_at_or_before(beat, p))
            .find(|start| (beat - start) / per <= PHRASE_SLACK_BARS);
        let start = g.secs_of_beat(phrase_start.unwrap_or_else(|| g.bar_start_at_or_before(beat)));
        if start <= self.pos_secs {
            // The bar line went by during the last tick: start now. One that went by long ago
            // (the next track was not ready, the DJ moved the playhead) is not waited for.
            return if (self.pos_secs - start) / rate <= JUST_PASSED_SECS { 0.0 } else { until };
        }
        ((start - self.pos_secs) / rate).clamp(0.0, until)
    }

    /// Playback speed relative to track time.
    fn rate(&self) -> f64 {
        if self.bpm > 0.0 && self.track_bpm > 0.0 {
            (self.bpm / self.track_bpm).clamp(0.25, 4.0)
        } else {
            1.0
        }
    }

    /// Real seconds left before the end of the track.
    fn real_remaining(&self) -> f64 {
        ((self.dur_secs - self.pos_secs) / self.rate()).max(0.0)
    }

    /// Whether this deck holds a fresh track that can be mixed in next.
    fn ready_next(&self) -> bool {
        self.loaded
            && !self.loading
            && !self.playing
            && !self.ended
            && self.dur_secs > 0.0
            && self.pos_secs < 0.5 * self.dur_secs
            && self.since_load_secs >= READY_DELAY
    }
}

/// Everything the machine needs to decide.
#[derive(Debug, Clone, PartialEq)]
pub struct Input {
    /// Monotonic time in seconds.
    pub now: f64,
    /// Decks A and B.
    pub decks: [DeckSnap; DECKS],
    /// Crossfader 0 (left) .. 1 (right).
    pub crossfader: f32,
    /// First queue entry, if any.
    pub queue_front: Option<i64>,
}

/// Something the app must do.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// Load library track `id` into `deck` (does not pop the queue).
    Load {
        /// Target deck.
        deck: usize,
        /// Library track id.
        id: i64,
    },
    /// Remove the first queue entry (it was handed to a deck).
    AdvanceQueue,
    /// Start playback.
    Play(usize),
    /// Make `master` the sync master and sync `deck` (tempo and phase) to it.
    Sync {
        /// Deck to sync.
        deck: usize,
        /// Deck to sync to.
        master: usize,
    },
    /// Key lock on/off.
    SetKeyLock(usize, bool),
    /// Crossfader position.
    SetCrossfader(f32),
    /// Tempo ratio (1.0 = original).
    SetTempo(usize, f64),
    /// Channel fader.
    SetVolume(usize, f32),
    /// Low EQ in dB.
    SetEqLow(usize, f32),
    /// Unload the deck.
    Eject(usize),
}

/// What the UI should say.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum InfoState {
    /// Automix is off.
    #[default]
    Off,
    /// Waiting for something to play (nothing queued or loading).
    Idle,
    /// Waiting for a track to load.
    Loading,
    /// A deck is playing; the transition has not started.
    Playing,
    /// A transition runs.
    Transitioning,
}

/// Status for the UI, refreshed on every tick.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Info {
    /// Current state.
    pub state: InfoState,
    /// Seconds until the transition starts (while `Playing`).
    pub next_in_secs: Option<f64>,
    /// Transition progress 0..1 (while `Transitioning`).
    pub progress: f32,
    /// Outgoing deck.
    pub out_deck: Option<usize>,
    /// Incoming deck.
    pub in_deck: Option<usize>,
    /// A next track is ready on the other deck.
    pub next_ready: bool,
}

#[derive(Debug, Clone, Copy)]
struct Pending {
    id: i64,
    sent: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Stage {
    /// Cut only: waiting for the next beat of the outgoing deck.
    WaitBeat {
        since: f64,
    },
    Running,
}

#[derive(Debug, Clone)]
struct Transition {
    out: usize,
    inn: usize,
    style: TransitionStyle,
    stage: Stage,
    started: f64,
    len: f64,
    out_gen: u64,
    in_gen: u64,
    /// Mix through the crossfader (decks on opposite sides) or through channel volumes.
    use_xfader: bool,
    from_xf: f32,
    to_xf: f32,
    orig_out_vol: f32,
    orig_in_vol: f32,
    orig_out_low: f32,
    orig_in_low: f32,
    orig_in_tempo: f64,
    synced: bool,
    in_started: bool,
    in_started_at: f64,
    swapped: bool,
    exp_xf: Option<f32>,
    exp_vol: [Option<f32>; DECKS],
}

#[derive(Debug, Clone, Copy)]
struct TempoRestore {
    deck: usize,
    gen: u64,
    from: f64,
    to: f64,
    start: f64,
    dur: f64,
    last: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CancelReason {
    UserMoved,
    Other,
    Disabled,
}

impl Transition {
    fn set_xf(&mut self, x: f32, acts: &mut Vec<Action>) {
        if self.exp_xf.is_none_or(|p| (p - x).abs() > 0.001) {
            acts.push(Action::SetCrossfader(x));
            self.exp_xf = Some(x);
        }
    }

    fn set_vol(&mut self, deck: usize, v: f32, acts: &mut Vec<Action>) {
        if self.exp_vol[deck].is_none_or(|p| (p - v).abs() > 0.001) {
            acts.push(Action::SetVolume(deck, v));
            self.exp_vol[deck] = Some(v);
        }
    }
}

fn ease(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn lerp(a: f32, b: f32, t: f64) -> f32 {
    a + (b - a) * t as f32
}

fn side_pos(assign: i8) -> f32 {
    if assign < 0 {
        0.0
    } else {
        1.0
    }
}

/// The automix state machine.
#[derive(Debug, Clone, Default)]
pub struct Automix {
    cfg: AutomixConfig,
    pending: [Option<Pending>; DECKS],
    /// Decks holding a track automix loaded and has not yet started.
    ours: [Option<u64>; DECKS],
    /// Start this deck as soon as its track is ready (nothing was playing).
    auto_play: Option<usize>,
    transition: Option<Transition>,
    restore: Option<TempoRestore>,
    /// Generation of an outgoing track whose transition was cancelled by the user.
    suppressed: Option<u64>,
    skip_since: Option<f64>,
    prev_playing: [bool; DECKS],
    prev_phase: [f64; DECKS],
    info: Info,
    now: f64,
}

impl Automix {
    /// New machine with the given configuration.
    pub fn new(cfg: AutomixConfig) -> Self {
        Self { cfg, ..Default::default() }
    }

    /// Replace the configuration (takes effect on the next tick).
    pub fn set_config(&mut self, cfg: AutomixConfig) {
        self.cfg = cfg;
    }

    /// Status for the UI.
    pub fn info(&self) -> Info {
        self.info
    }

    /// Whether a transition is running.
    #[cfg(test)]
    pub fn transitioning(&self) -> bool {
        self.transition.is_some()
    }

    /// Start the next transition now (or play the next track if nothing plays).
    pub fn request_skip(&mut self) {
        self.skip_since = Some(self.now);
        self.suppressed = None;
    }

    /// The app could not start a requested load (unknown track, unreadable file).
    pub fn load_failed(&mut self, deck: usize) {
        if deck < DECKS {
            self.pending[deck] = None;
            if self.auto_play == Some(deck) {
                self.auto_play = None;
            }
        }
    }

    /// Transition length in real seconds for the pair `(out, inn)`.
    fn length_secs(&self, out: &DeckSnap, inn: &DeckSnap) -> f64 {
        match self.cfg.unit {
            LengthUnit::Seconds => self.cfg.length.max(0.0),
            LengthUnit::Beats => {
                if out.bpm > 0.0 && out.track_bpm > 0.0 && inn.track_bpm > 0.0 {
                    match &out.grid {
                        // The outgoing track's next `length` beats, however its tempo moves.
                        Some(g) => {
                            let end = g.secs_of_beat(g.beat_at(out.pos_secs) + self.cfg.length);
                            ((end - out.pos_secs) / out.rate()).max(0.0)
                        }
                        None => self.cfg.length * 60.0 / out.bpm,
                    }
                } else {
                    // No tempo information: assume 120 BPM.
                    self.cfg.length * 0.5
                }
            }
        }
    }

    /// Advance the machine and return what the app should do now.
    pub fn tick(&mut self, input: &Input) -> Vec<Action> {
        let mut acts = Vec::new();
        self.now = input.now;
        self.info = Info::default();
        if !self.cfg.enabled {
            if let Some(tr) = self.transition.take() {
                Self::cancel(&tr, CancelReason::Disabled, &mut acts);
            }
            self.pending = [None; DECKS];
            self.ours = [None; DECKS];
            self.auto_play = None;
            self.restore = None;
            self.skip_since = None;
            self.remember(input);
            return acts;
        }
        if let Some(t) = self.skip_since {
            if input.now - t > SKIP_TIMEOUT {
                self.skip_since = None;
            }
        }
        self.resolve_pending(input, &mut acts);
        match self.transition.take() {
            Some(tr) => self.run_transition(tr, input, &mut acts),
            None => self.idle(input, &mut acts),
        }
        self.run_restore(input, &mut acts);
        self.remember(input);
        acts
    }

    fn remember(&mut self, input: &Input) {
        for d in 0..DECKS {
            self.prev_playing[d] = input.decks[d].playing;
            self.prev_phase[d] = input.decks[d].beat_phase;
        }
    }

    // ------------------------------------------------------------------
    // Loads
    // ------------------------------------------------------------------

    fn resolve_pending(&mut self, input: &Input, acts: &mut Vec<Action>) {
        for d in 0..DECKS {
            let Some(p) = self.pending[d] else { continue };
            let s = &input.decks[d];
            if s.load_error {
                self.pending[d] = None;
                if self.auto_play == Some(d) {
                    self.auto_play = None;
                }
            } else if s.library_id != Some(p.id) {
                // The user loaded something else: leave the deck alone.
                self.pending[d] = None;
                if self.auto_play == Some(d) {
                    self.auto_play = None;
                }
            } else if s.loaded && !s.loading && s.since_load_secs >= READY_DELAY {
                self.pending[d] = None;
                if self.auto_play == Some(d) {
                    self.auto_play = None;
                    self.start_alone(d, input, acts);
                } else {
                    self.ours[d] = Some(s.generation);
                }
            } else if input.now - p.sent > LOAD_TIMEOUT {
                self.pending[d] = None;
                if self.auto_play == Some(d) {
                    self.auto_play = None;
                }
            }
        }
    }

    /// Begin playing `deck` as the only audible deck.
    fn start_alone(&mut self, deck: usize, input: &Input, acts: &mut Vec<Action>) {
        let other = 1 - deck;
        let a = [input.decks[0].xfader_assign, input.decks[1].xfader_assign];
        if a[deck] * a[other] == -1 {
            acts.push(Action::SetCrossfader(side_pos(a[deck])));
        } else if a[deck] != 0 {
            // Both on one side: put the crossfader on that side.
            acts.push(Action::SetCrossfader(side_pos(a[deck])));
        }
        acts.push(Action::Play(deck));
        self.ours[deck] = None;
    }

    fn load_front(&mut self, deck: usize, input: &Input, acts: &mut Vec<Action>) -> bool {
        let Some(id) = input.queue_front else { return false };
        acts.push(Action::Load { deck, id });
        acts.push(Action::AdvanceQueue);
        self.pending[deck] = Some(Pending { id, sent: input.now });
        true
    }

    // ------------------------------------------------------------------
    // Idle (no transition running)
    // ------------------------------------------------------------------

    fn idle(&mut self, input: &Input, acts: &mut Vec<Action>) {
        let d = &input.decks;
        let playing: Vec<usize> = (0..DECKS).filter(|&i| d[i].loaded && d[i].playing).collect();
        let just_ended: Vec<bool> =
            (0..DECKS).map(|i| d[i].loaded && d[i].ended && !d[i].playing && self.prev_playing[i]).collect();
        let loading = (0..DECKS).any(|i| d[i].loading || self.pending[i].is_some());

        match playing.len() {
            0 => {
                // A track that finished: hand over to a prepared one, then clear the deck.
                if let Some(next) = (0..DECKS)
                    .find(|&i| just_ended[i])
                    .and_then(|e| (0..DECKS).find(|&i| i != e && self.is_ours_ready(i, input)))
                {
                    self.start_alone(next, input, acts);
                }
                for (i, s) in d.iter().enumerate() {
                    if s.loaded && s.ended && !s.playing {
                        acts.push(Action::Eject(i));
                    }
                }
                if !acts.is_empty() {
                    return;
                }
                if loading {
                    self.info.state = InfoState::Loading;
                    return;
                }
                let any_loaded = d.iter().any(|s| s.loaded);
                if self.skip_since.is_some() && any_loaded {
                    // "Skip" with a prepared deck sitting there: just play it.
                    if let Some(i) = (0..DECKS).find(|&i| d[i].ready_next()) {
                        self.skip_since = None;
                        self.start_alone(i, input, acts);
                        return;
                    }
                }
                if !any_loaded && input.queue_front.is_some() {
                    let target = (0..DECKS).find(|&i| !d[i].loading).unwrap_or(0);
                    if self.load_front(target, input, acts) {
                        self.auto_play = Some(target);
                        self.skip_since = None;
                        self.info.state = InfoState::Loading;
                        return;
                    }
                }
                self.info.state = InfoState::Idle;
            }
            1 => {
                let out = playing[0];
                let inn = 1 - out;
                self.playing_one(out, inn, input, acts);
            }
            _ => {
                // Both decks audible: the DJ is mixing by hand.
                self.info.state = InfoState::Playing;
            }
        }
    }

    fn is_ours_ready(&self, deck: usize, input: &Input) -> bool {
        let s = &input.decks[deck];
        self.ours[deck] == Some(s.generation) && s.ready_next()
    }

    fn playing_one(&mut self, out: usize, inn: usize, input: &Input, acts: &mut Vec<Action>) {
        let o = &input.decks[out];
        let n = &input.decks[inn];
        self.info.state = InfoState::Playing;
        self.info.out_deck = Some(out);
        self.info.in_deck = Some(inn);
        // A deck we prepared earlier but that no longer matches (user reloaded it) is forgotten.
        if self.ours[inn].is_some() && self.ours[inn] != Some(n.generation) {
            self.ours[inn] = None;
        }
        // Pre-load the next queue entry as early as possible so analysis has time.
        let empty = !n.loaded && !n.loading && self.pending[inn].is_none();
        if empty && self.load_front(inn, input, acts) {
            self.info.state = InfoState::Playing;
        }
        let candidate = n.ready_next() && self.pending[inn].is_none();
        self.info.next_ready = candidate;
        let rem = o.real_remaining();
        let len = if candidate { self.length_secs(o, n) } else { self.length_secs(o, o) };
        let until = match self.cfg.start {
            StartMode::OutCue => match o.out_cue_secs {
                Some(c) => {
                    let latest = (o.dur_secs - len * o.rate()).max(0.0);
                    Some(((c.min(latest) - o.pos_secs) / o.rate()).max(0.0))
                }
                None => Some((rem - len).max(0.0)),
            },
            StartMode::SecsBeforeEnd => Some((rem - self.cfg.start_secs).max(0.0)),
            StartMode::Auto => Some((rem - len).max(0.0)),
        };
        // Auto and "seconds before the end" start on a bar line (a phrase boundary when the
        // analysis is confident about phrases); an OUT marker is where the DJ put it.
        let until = match self.cfg.start {
            StartMode::OutCue if o.out_cue_secs.is_some() => until,
            _ => until.map(|u| o.bar_aligned_until(u)),
        };
        self.info.next_in_secs = until;
        let skipping = self.skip_since.is_some();
        let blocked = self.suppressed == Some(o.generation) && !skipping;
        if !candidate || blocked {
            return;
        }
        if skipping || until.is_some_and(|u| u <= 1e-9) {
            self.skip_since = None;
            self.begin(out, inn, input, acts);
        }
    }

    // ------------------------------------------------------------------
    // Transitions
    // ------------------------------------------------------------------

    fn begin(&mut self, out: usize, inn: usize, input: &Input, acts: &mut Vec<Action>) {
        let o = &input.decks[out];
        let n = &input.decks[inn];
        let style = self.cfg.style;
        let mut len = self.length_secs(o, n);
        // Never longer than what is left, or than half the incoming track.
        len = len.min(o.real_remaining()).min(0.5 * n.dur_secs / n.rate());
        if style == TransitionStyle::Cut {
            len = 0.0;
        } else {
            len = len.max(MIN_LEN);
        }
        let a = [input.decks[0].xfader_assign, input.decks[1].xfader_assign];
        let use_xfader = a[out] * a[inn] == -1 && style != TransitionStyle::FadeOutIn;
        let to_side = side_pos(a[inn]);
        let tr = Transition {
            out,
            inn,
            style,
            stage: Stage::Running,
            started: input.now,
            len,
            out_gen: o.generation,
            in_gen: n.generation,
            use_xfader,
            from_xf: input.crossfader,
            to_xf: to_side,
            orig_out_vol: o.volume,
            orig_in_vol: n.volume,
            orig_out_low: o.eq_low_db,
            orig_in_low: n.eq_low_db,
            orig_in_tempo: n.tempo,
            synced: false,
            in_started: false,
            in_started_at: 0.0,
            swapped: false,
            exp_xf: None,
            exp_vol: [None; DECKS],
        };
        if style == TransitionStyle::Cut && o.bpm > 0.0 {
            // Wait for the next beat of the outgoing deck.
            let tr = Transition { stage: Stage::WaitBeat { since: input.now }, ..tr };
            self.run_transition(tr, input, acts);
        } else {
            self.start_running(tr, input, acts);
        }
    }

    /// Emit the actions of the first running tick and continue the transition.
    fn start_running(&mut self, mut tr: Transition, input: &Input, acts: &mut Vec<Action>) {
        let o = &input.decks[tr.out];
        let n = &input.decks[tr.inn];
        tr.stage = Stage::Running;
        tr.started = input.now;
        self.ours[tr.inn] = None;
        self.restore = self.restore.filter(|r| r.deck != tr.out);
        if self.cfg.sync && tr.style != TransitionStyle::FadeOutIn && o.bpm > 0.0 && n.track_bpm > 0.0 {
            acts.push(Action::Sync { deck: tr.inn, master: tr.out });
            acts.push(Action::SetKeyLock(tr.inn, true));
            tr.synced = true;
        }
        if tr.style == TransitionStyle::BassSwap {
            acts.push(Action::SetEqLow(tr.inn, djcraft_dsp::eq::KILL_DB));
        }
        if tr.style != TransitionStyle::FadeOutIn {
            if !tr.use_xfader {
                acts.push(Action::SetVolume(tr.inn, 0.0));
                tr.exp_vol[tr.inn] = Some(0.0);
            }
            acts.push(Action::Play(tr.inn));
            tr.in_started = true;
            tr.in_started_at = input.now;
        }
        self.run_transition(tr, input, acts);
    }

    fn cancel(tr: &Transition, reason: CancelReason, acts: &mut Vec<Action>) {
        if tr.style == TransitionStyle::BassSwap {
            acts.push(Action::SetEqLow(tr.inn, tr.orig_in_low));
            acts.push(Action::SetEqLow(tr.out, tr.orig_out_low));
        }
        let volumes_touched = !tr.use_xfader;
        if volumes_touched && reason != CancelReason::UserMoved {
            acts.push(Action::SetVolume(tr.out, tr.orig_out_vol));
            acts.push(Action::SetVolume(tr.inn, tr.orig_in_vol));
        }
    }

    fn run_transition(&mut self, mut tr: Transition, input: &Input, acts: &mut Vec<Action>) {
        let o = &input.decks[tr.out];
        let n = &input.decks[tr.inn];
        self.info.state = InfoState::Transitioning;
        self.info.out_deck = Some(tr.out);
        self.info.in_deck = Some(tr.inn);

        // --- cancellation checks -------------------------------------------------
        let gone = !o.loaded || o.generation != tr.out_gen || !n.loaded || n.generation != tr.in_gen;
        let stopped_by_user = (!o.playing && !o.ended)
            || (tr.in_started && input.now - tr.in_started_at > IN_START_GRACE && !n.playing);
        let fresh = input.now <= tr.started;
        let moved = !fresh
            && (match (tr.exp_xf, tr.use_xfader) {
                (Some(x), true) => (input.crossfader - x).abs() > USER_MOVE_EPS,
                _ => false,
            } || (0..DECKS)
                .any(|i| tr.exp_vol[i].is_some_and(|v| (input.decks[i].volume - v).abs() > USER_MOVE_EPS)));
        if gone || stopped_by_user || moved {
            let reason = if moved { CancelReason::UserMoved } else { CancelReason::Other };
            Self::cancel(&tr, reason, acts);
            self.suppressed = Some(tr.out_gen);
            self.skip_since = None;
            self.info.state = InfoState::Playing;
            return;
        }

        // --- waiting for the beat (cut) -------------------------------------------
        if let Stage::WaitBeat { since } = tr.stage {
            let wrapped = self.prev_phase[tr.out] > o.beat_phase + 0.5;
            let beat_secs = 60.0 / o.bpm.max(1.0);
            if wrapped || input.now - since > (2.0 * beat_secs).min(2.0) || o.ended {
                self.start_running(tr, input, acts);
            } else {
                self.transition = Some(tr);
            }
            return;
        }

        // --- skip: finish immediately ---------------------------------------------
        let mut t = if tr.len <= 0.0 { 1.0 } else { ((input.now - tr.started) / tr.len).clamp(0.0, 1.0) };
        if self.skip_since.take().is_some() {
            t = 1.0;
        }
        if o.ended || !o.playing {
            t = 1.0;
        }
        self.info.progress = t as f32;

        // --- apply the mix --------------------------------------------------------
        let e = ease(t);
        match tr.style {
            TransitionStyle::Smooth | TransitionStyle::BassSwap | TransitionStyle::Cut => {
                if tr.use_xfader {
                    let x = if t >= 1.0 {
                        tr.exp_xf = None;
                        tr.to_xf
                    } else {
                        lerp(tr.from_xf, tr.to_xf, e)
                    };
                    tr.set_xf(x, acts);
                } else {
                    let (vo, vi) = (tr.orig_out_vol * (1.0 - e as f32), tr.orig_in_vol * e as f32);
                    tr.set_vol(tr.out, vo, acts);
                    tr.set_vol(tr.inn, vi, acts);
                }
                if tr.style == TransitionStyle::BassSwap && t >= 0.5 && !tr.swapped {
                    tr.swapped = true;
                    acts.push(Action::SetEqLow(tr.inn, tr.orig_in_low));
                    acts.push(Action::SetEqLow(tr.out, djcraft_dsp::eq::KILL_DB));
                }
            }
            TransitionStyle::FadeOutIn => {
                if t < 0.5 {
                    let v = tr.orig_out_vol * (1.0 - 2.0 * t as f32);
                    tr.set_vol(tr.out, v, acts);
                } else {
                    if !tr.in_started {
                        tr.in_started = true;
                        tr.in_started_at = input.now;
                        tr.set_vol(tr.out, 0.0, acts);
                        tr.set_vol(tr.inn, 0.0, acts);
                        let a = [input.decks[0].xfader_assign, input.decks[1].xfader_assign];
                        if a[tr.out] * a[tr.inn] == -1 {
                            tr.set_xf(tr.to_xf, acts);
                        }
                        acts.push(Action::Play(tr.inn));
                        self.ours[tr.inn] = None;
                    }
                    let v = tr.orig_in_vol * (2.0 * t as f32 - 1.0).clamp(0.0, 1.0);
                    tr.set_vol(tr.inn, v, acts);
                }
            }
        }

        // --- finish ---------------------------------------------------------------
        if t >= 1.0 {
            if tr.style == TransitionStyle::FadeOutIn && !tr.in_started {
                acts.push(Action::Play(tr.inn));
            }
            self.finish(&tr, input, acts);
        } else {
            self.transition = Some(tr);
        }
    }

    fn finish(&mut self, tr: &Transition, input: &Input, acts: &mut Vec<Action>) {
        let n = &input.decks[tr.inn];
        if tr.style == TransitionStyle::BassSwap {
            acts.push(Action::SetEqLow(tr.inn, tr.orig_in_low));
            acts.push(Action::SetEqLow(tr.out, tr.orig_out_low));
        }
        if !tr.use_xfader || tr.style == TransitionStyle::FadeOutIn {
            acts.push(Action::SetVolume(tr.out, tr.orig_out_vol));
            acts.push(Action::SetVolume(tr.inn, tr.orig_in_vol));
        }
        acts.push(Action::Eject(tr.out));
        if tr.synced {
            // Freeze the tempo (the sync master is about to disappear) and optionally ease back.
            acts.push(Action::SetTempo(tr.inn, n.tempo));
            if self.cfg.restore_tempo && (n.tempo - tr.orig_in_tempo).abs() > 1e-3 {
                self.restore = Some(TempoRestore {
                    deck: tr.inn,
                    gen: tr.in_gen,
                    from: n.tempo,
                    to: tr.orig_in_tempo,
                    start: input.now,
                    dur: tr.len.max(4.0),
                    last: Some(n.tempo),
                });
            }
        }
        self.transition = None;
        self.info.state = InfoState::Playing;
    }

    fn run_restore(&mut self, input: &Input, acts: &mut Vec<Action>) {
        let Some(mut r) = self.restore else { return };
        let s = &input.decks[r.deck];
        let user_changed = r.last.is_some_and(|l| (s.tempo - l).abs() > 2e-3);
        if !s.loaded || s.generation != r.gen || user_changed {
            self.restore = None;
            return;
        }
        let t = ((input.now - r.start) / r.dur).clamp(0.0, 1.0);
        let v = r.from + (r.to - r.from) * ease(t);
        if (Some(v) != r.last) && input.now > r.start {
            acts.push(Action::SetTempo(r.deck, v));
            r.last = Some(v);
        }
        self.restore = if t >= 1.0 { None } else { Some(r) };
    }
}

/// Order in which to refill an empty queue from the current track list.
///
/// `Repeat` continues after `current` (wrapping); `Shuffle` shuffles all other tracks
/// with a small deterministic generator seeded by `seed`.
pub fn refill_order(ids: &[i64], current: Option<i64>, mode: Refill, seed: u64) -> Vec<i64> {
    if ids.is_empty() || mode == Refill::Off {
        return Vec::new();
    }
    match mode {
        Refill::Off => Vec::new(),
        Refill::Repeat => {
            let start = current.and_then(|c| ids.iter().position(|&i| i == c)).map(|p| p + 1).unwrap_or(0);
            (0..ids.len()).map(|k| ids[(start + k) % ids.len()]).collect()
        }
        Refill::Shuffle => {
            let mut v: Vec<i64> = ids.iter().copied().filter(|&i| Some(i) != current).collect();
            if v.is_empty() {
                v = ids.to_vec();
            }
            let mut state = seed ^ 0x9E37_79B9_7F4A_7C15;
            for i in (1..v.len()).rev() {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                let j = (state % (i as u64 + 1)) as usize;
                v.swap(i, j);
            }
            v
        }
    }
}

#[cfg(test)]
mod tests;
