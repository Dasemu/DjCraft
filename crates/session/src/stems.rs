//! Stems in a session: per-deck stem controls (gain, mute, solo, acapella and instrumental),
//! separation after a deck loads, and the on-disk stem cache.
//!
//! The separator is a signal-processing approximation (see `docs/STEMS.md`). A track keeps
//! playing normally while its stems are computed on a background thread; when they are ready they
//! are attached to the very `Arc<Track>` the deck plays, and the deck picks them up on its next
//! audio block (click-free, nothing freed on the audio thread). Offline sessions separate right
//! away, so scripted mixes are deterministic.

use crate::Session;
use djcraft_analysis::stems::cache::{content_hash, CacheKey, StemCache};
use djcraft_analysis::stems::dsp::DspSeparator;
use djcraft_analysis::stems::{separate_compact, SeparationControl, StemSeparator, Stems};
use djcraft_engine::{Command, Stem, StemShortcut, Track, NUM_DECKS};
use djcraft_i18n::en;
use djcraft_midi::Action;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};

/// Stem ids in [`Stem::index`] order, as commands and mapping files spell them.
pub const STEM_IDS: [&str; 4] = ["vocals", "drums", "bass", "other"];

/// Stem settings (stored in the app config).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct StemSettings {
    /// Separate tracks into stems after loading. Off saves CPU and memory
    /// (stems add 1.5× the size of the decoded track per deck).
    pub enabled: bool,
    /// Disk cache limit in GiB (0 = do not cache).
    pub cache_limit_gib: f32,
}

impl Default for StemSettings {
    fn default() -> Self {
        Self { enabled: true, cache_limit_gib: 4.0 }
    }
}

impl StemSettings {
    /// Cache limit in bytes.
    pub fn cache_limit_bytes(&self) -> u64 {
        let gib =
            if self.cache_limit_gib.is_finite() { self.cache_limit_gib.clamp(0.0, 1024.0) } else { 0.0 };
        (gib as f64 * 1024.0 * 1024.0 * 1024.0) as u64
    }
}

/// A deck's stem controls (the session's copy of what the engine is driven with).
#[derive(Debug, Clone, PartialEq)]
pub struct StemControls {
    /// Fader gain 0..1 per stem, indexed by [`Stem::index`].
    pub gain: [f32; 4],
    pub mute: [bool; 4],
    pub solo: [bool; 4],
    // ---- per-stem effects (see `stem_fx.rs`) ----
    /// Stems each FX slot processes, as bits by [`Stem::index`] (all four = the whole signal).
    pub fx_routing: [u8; djcraft_engine::NUM_FX_SLOTS],
    /// Filter knob per stem (−1..1, 0 = off).
    pub filter: [f32; 4],
}

impl Default for StemControls {
    fn default() -> Self {
        Self {
            gain: [1.0; 4],
            mute: [false; 4],
            solo: [false; 4],
            fx_routing: [crate::stem_fx::ALL; djcraft_engine::NUM_FX_SLOTS],
            filter: [0.0; 4],
        }
    }
}

const ACAPELLA: [bool; 4] = [false, true, true, true];
const INSTRUMENTAL: [bool; 4] = [true, false, false, false];

impl StemControls {
    /// Routing back to "all" and the stem filters off (a new track does this with mutes and solos).
    pub fn reset_fx(&mut self) {
        self.fx_routing = [crate::stem_fx::ALL; djcraft_engine::NUM_FX_SLOTS];
        self.filter = [0.0; 4];
    }

    /// Whether `stem` is heard (mute and solo applied; the fader level aside).
    pub fn audible(&self, stem: Stem) -> bool {
        let i = stem.index();
        if self.solo.iter().any(|s| *s) {
            self.solo[i]
        } else {
            !self.mute[i]
        }
    }

    /// Whether a preset is what the mutes currently are.
    pub fn preset_active(&self, s: StemShortcut) -> bool {
        let pattern = match s {
            StemShortcut::Acapella => ACAPELLA,
            StemShortcut::Instrumental => INSTRUMENTAL,
            StemShortcut::Reset => [false; 4],
        };
        self.mute == pattern && !self.solo.iter().any(|x| *x)
    }

    /// Apply a preset the way the engine does: pressing the active one returns to the full mix.
    fn apply(&mut self, s: StemShortcut) {
        let pattern = match s {
            StemShortcut::Acapella => ACAPELLA,
            StemShortcut::Instrumental => INSTRUMENTAL,
            StemShortcut::Reset => [false; 4],
        };
        let active = self.preset_active(s);
        self.solo = [false; 4];
        self.mute = if active { [false; 4] } else { pattern };
    }
}

/// Where a deck's separation stands.
#[derive(Debug, Clone, PartialEq)]
pub enum DeckStems {
    /// No track, or stems are switched off.
    Idle,
    /// Separating; progress 0..1.
    Working(f32),
    /// Stems are attached to the playing track.
    Ready,
    /// Separation failed.
    Failed(String),
}

impl DeckStems {
    fn label(&self) -> &'static str {
        match self {
            DeckStems::Idle => "idle",
            DeckStems::Working(_) => "separating",
            DeckStems::Ready => "ready",
            DeckStems::Failed(_) => "failed",
        }
    }
}

struct Job {
    control: Arc<SeparationControl>,
    track: Weak<Track>,
}

enum JobDone {
    Ok { deck: usize, track: Weak<Track>, cached: bool, secs: f32 },
    Err { deck: usize, track: Weak<Track>, error: String },
}

/// Per-deck separation jobs.
pub struct StemJobs {
    jobs: [Option<Job>; NUM_DECKS],
    status: [DeckStems; NUM_DECKS],
    tx: crossbeam_channel::Sender<JobDone>,
    rx: crossbeam_channel::Receiver<JobDone>,
}

impl Default for StemJobs {
    fn default() -> Self {
        let (tx, rx) = crossbeam_channel::unbounded();
        Self { jobs: Default::default(), status: std::array::from_fn(|_| DeckStems::Idle), tx, rx }
    }
}

impl StemJobs {
    /// Status of a deck, with live progress while working.
    pub fn status(&self, deck: usize) -> DeckStems {
        match (self.status.get(deck), self.jobs.get(deck)) {
            (Some(DeckStems::Working(_)), Some(Some(job))) => DeckStems::Working(job.control.progress()),
            (Some(s), _) => s.clone(),
            _ => DeckStems::Idle,
        }
    }

    fn cancel(&mut self, deck: usize) {
        if let Some(Some(job)) = self.jobs.get_mut(deck).map(Option::take) {
            job.control.cancel();
        }
        if let Some(s) = self.status.get_mut(deck) {
            *s = DeckStems::Idle;
        }
    }

    /// Whether a separation was cancelled (not worth telling the user about).
    pub fn is_cancellation(error: &str) -> bool {
        error == "cancelled" || error == "separation cancelled"
    }
}

/// The separator sessions use. A model-based backend would be chosen here.
fn separator() -> DspSeparator {
    DspSeparator::new()
}

/// Cache in the data folder (whatever the session may touch or not).
pub fn cache(s: &Session) -> StemCache {
    StemCache::new(s.paths.data_dir.join("stems"), s.config.stems.cache_limit_bytes())
}

/// The cache a separation job may use: only sessions that persist their data (not headless runs)
/// and only where the session's file access allows reading and writing the cache folder.
fn job_cache(s: &Session) -> Option<StemCache> {
    let c = cache(s);
    (s.persist_config && s.access.read(c.dir()).is_ok() && s.access.write(c.dir()).is_ok()).then_some(c)
}

/// Hook: a deck received a freshly loaded track. Resets the deck's mutes and solos (as the
/// engine does on load) and starts separating the track, or reads it from the cache.
pub fn on_track_loaded(s: &mut Session, deck: usize, track: &Arc<Track>) {
    if deck >= NUM_DECKS {
        return;
    }
    s.stems.cancel(deck);
    let c = &mut s.decks[deck].stems;
    c.mute = [false; 4];
    c.solo = [false; 4];
    c.reset_fx(); // the engine resets its copy on load as well
    if !s.config.stems.enabled {
        return;
    }
    let control = Arc::new(SeparationControl::new());
    s.stems.jobs[deck] = Some(Job { control: control.clone(), track: Arc::downgrade(track) });
    s.stems.status[deck] = DeckStems::Working(0.0);
    let cache = job_cache(s);
    if s.is_offline() {
        // Deterministic for scripted sessions: separate now.
        let started = std::time::Instant::now();
        let msg = match separate_track(track, cache.as_ref(), &control) {
            Ok(cached) => JobDone::Ok {
                deck,
                track: Arc::downgrade(track),
                cached,
                secs: started.elapsed().as_secs_f32(),
            },
            Err(error) => JobDone::Err { deck, track: Arc::downgrade(track), error },
        };
        let _ = s.stems.tx.send(msg);
        poll(s);
        return;
    }
    let track = track.clone();
    let tx = s.stems.tx.clone();
    let spawned = std::thread::Builder::new().name("djcraft-stems".into()).spawn(move || {
        let weak = Arc::downgrade(&track);
        let started = std::time::Instant::now();
        let msg = match separate_track(&track, cache.as_ref(), &control) {
            Ok(cached) => JobDone::Ok { deck, track: weak, cached, secs: started.elapsed().as_secs_f32() },
            Err(error) => JobDone::Err { deck, track: weak, error },
        };
        // Drop our reference before reporting: if the deck moved on, the track is freed here.
        drop(track);
        let _ = tx.send(msg);
    });
    if let Err(e) = spawned {
        s.stems.jobs[deck] = None;
        s.stems.status[deck] = DeckStems::Failed(en!("could not start: {e}", e = e));
    }
}

/// Load from the cache or separate, then attach. Returns whether it came from the cache.
fn separate_track(
    track: &Track,
    cache: Option<&StemCache>,
    control: &SeparationControl,
) -> Result<bool, String> {
    let sep = separator();
    let key = cache.and_then(|_| content_hash(std::path::Path::new(&track.path)).ok()).map(|h| CacheKey {
        content_hash: h,
        separator: sep.id(),
        version: sep.version(),
        sample_rate: track.sample_rate,
    });
    if let (Some(c), Some(k)) = (cache, &key) {
        if let Some(stems) = c.load(k, track.frames()) {
            attach(track, stems)?;
            return Ok(true);
        }
    }
    if control.is_cancelled() {
        return Err(en!("cancelled"));
    }
    let stems =
        separate_compact(&sep, &track.samples, track.sample_rate, control).map_err(|e| e.to_string())?;
    if let (Some(c), Some(k)) = (cache, &key) {
        if let Err(e) = c.store(k, &stems) {
            log::warn!("could not cache stems in {}: {e}", c.dir().display());
        }
    }
    attach(track, stems)?;
    Ok(false)
}

fn attach(track: &Track, stems: Stems) -> Result<(), String> {
    track.set_stems(stems).map_err(str::to_string)
}

/// Housekeeping (from [`Session::tick`]): collect finished jobs.
pub fn poll(s: &mut Session) {
    let done: Vec<JobDone> = s.stems.rx.try_iter().collect();
    for msg in done {
        let (deck, track) = match &msg {
            JobDone::Ok { deck, track, .. } | JobDone::Err { deck, track, .. } => (*deck, track.clone()),
        };
        // Ignore results for a track the deck no longer has.
        let current = s.stems.jobs.get(deck).and_then(|j| j.as_ref()).is_some_and(|j| j.track.ptr_eq(&track));
        if !current {
            continue;
        }
        s.stems.jobs[deck] = None;
        match msg {
            JobDone::Ok { cached, secs, .. } => {
                s.stems.status[deck] = DeckStems::Ready;
                s.set_status(if cached {
                    en!("Stems ready on deck {deck} (from cache)", deck = crate::deck_letter(deck))
                } else {
                    en!(
                        "Stems ready on deck {deck} (in {seconds} s)",
                        deck = crate::deck_letter(deck),
                        seconds = format!("{secs:.0}")
                    )
                });
            }
            JobDone::Err { error, .. } => {
                if !StemJobs::is_cancellation(&error) {
                    s.set_status(en!(
                        "Stems failed on deck {deck}: {error}",
                        deck = crate::deck_letter(deck),
                        error = error
                    ));
                }
                s.stems.status[deck] = DeckStems::Failed(error);
            }
        }
    }
}

/// Stop every job (session shutdown).
pub fn shutdown(s: &mut Session) {
    for d in 0..NUM_DECKS {
        s.stems.cancel(d);
    }
}

/// Send a deck's stem controls to a (fresh) engine.
pub fn push_state(s: &Session, deck: usize) {
    let Some(c) = s.decks.get(deck).map(|d| d.stems.clone()) else {
        return;
    };
    for stem in Stem::ALL {
        let i = stem.index();
        s.send(Command::SetStemGain(deck, stem, c.gain[i]));
        s.send(Command::SetStemMute(deck, stem, c.mute[i]));
        s.send(Command::SetStemSolo(deck, stem, c.solo[i]));
    }
    crate::stem_fx::push_state(s, deck);
}

impl Session {
    // ---- stems ----

    /// Stem fader level (0..1).
    pub fn set_stem_gain(&mut self, deck: usize, stem: Stem, gain: f32) {
        let Some(d) = self.decks.get_mut(deck) else {
            return;
        };
        let g = if gain.is_finite() { gain.clamp(0.0, 1.0) } else { 1.0 };
        d.stems.gain[stem.index()] = g;
        self.send(Command::SetStemGain(deck, stem, g));
    }

    /// Mute a stem.
    pub fn set_stem_mute(&mut self, deck: usize, stem: Stem, on: bool) {
        let Some(d) = self.decks.get_mut(deck) else {
            return;
        };
        d.stems.mute[stem.index()] = on;
        self.send(Command::SetStemMute(deck, stem, on));
    }

    /// Solo a stem (any solo silences the stems that are not soloed).
    pub fn set_stem_solo(&mut self, deck: usize, stem: Stem, on: bool) {
        let Some(d) = self.decks.get_mut(deck) else {
            return;
        };
        d.stems.solo[stem.index()] = on;
        self.send(Command::SetStemSolo(deck, stem, on));
    }

    /// Acapella / instrumental (toggles) or reset.
    pub fn stem_shortcut(&mut self, deck: usize, s: StemShortcut) {
        let Some(d) = self.decks.get_mut(deck) else {
            return;
        };
        d.stems.apply(s);
        let c = d.stems.clone();
        for stem in Stem::ALL {
            self.send(Command::SetStemMute(deck, stem, c.mute[stem.index()]));
            self.send(Command::SetStemSolo(deck, stem, c.solo[stem.index()]));
        }
    }

    /// Whether the deck's track has its stems attached.
    pub fn stems_available(&self, deck: usize) -> bool {
        self.engine.shared().decks.get(deck).is_some_and(|d| d.stems.available.load(Ordering::Relaxed))
    }
}

/// Stem state for `inspect::deck`.
pub fn inspect(s: &Session, deck: usize) -> Value {
    let Some(d) = s.decks.get(deck) else {
        return Value::Null;
    };
    let status = s.stems.status(deck);
    let per_stem: serde_json::Map<String, Value> = Stem::ALL
        .iter()
        .map(|st| {
            let i = st.index();
            (
                st.id().to_string(),
                json!({"gain": d.stems.gain[i], "mute": d.stems.mute[i], "solo": d.stems.solo[i],
                       "audible": d.stems.audible(*st)}),
            )
        })
        .collect();
    json!({
        "enabled": s.config.stems.enabled,
        "available": s.stems_available(deck),
        "status": status.label(),
        "progress": match &status { DeckStems::Working(p) => json!(p), _ => Value::Null },
        "error": match &status { DeckStems::Failed(e) => json!(e), _ => Value::Null },
        "acapella": d.stems.preset_active(StemShortcut::Acapella),
        "instrumental": d.stems.preset_active(StemShortcut::Instrumental),
        "stems": per_stem,
        "fx": crate::stem_fx::inspect(s, deck),
        "method": separator().description(),
    })
}

/// Mapping-file fields of a stem action (for saving learned mappings).
pub fn action_fields(a: Action) -> (String, Option<usize>, Option<usize>, Option<f64>) {
    let d = |x: usize| Some(x + 1);
    match a {
        Action::StemGain { deck, stem } => ("stem_gain".into(), d(deck), Some(stem + 1), None),
        Action::StemMute { deck, stem } => ("stem_mute".into(), d(deck), Some(stem + 1), None),
        Action::StemSolo { deck, stem } => ("stem_solo".into(), d(deck), Some(stem + 1), None),
        Action::StemAcapella { deck } => ("stem_acapella".into(), d(deck), None, None),
        Action::StemInstrumental { deck } => ("stem_instrumental".into(), d(deck), None, None),
        _ => ("none".into(), None, None, None),
    }
}

/// Memory the stems of a track of `secs` seconds take at `sample_rate`.
pub fn memory_bytes(secs: f64, sample_rate: u32) -> u64 {
    (secs.max(0.0) * sample_rate as f64) as u64 * Stems::BYTES_PER_FRAME as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn learned_stem_actions_parse_back() {
        for a in [
            Action::StemGain { deck: 1, stem: 2 },
            Action::StemMute { deck: 0, stem: 3 },
            Action::StemSolo { deck: 3, stem: 0 },
            Action::StemAcapella { deck: 2 },
            Action::StemInstrumental { deck: 1 },
        ] {
            let (name, deck, index, value) = action_fields(a);
            assert_eq!(Action::parse(&name, deck, index, value), Some(a));
        }
    }

    #[test]
    fn presets_toggle_like_the_engine() {
        let mut c = StemControls::default();
        c.apply(StemShortcut::Acapella);
        assert!(c.audible(Stem::Vocals) && !c.audible(Stem::Drums));
        c.apply(StemShortcut::Instrumental);
        assert!(!c.audible(Stem::Vocals) && c.audible(Stem::Other), "switches straight across");
        c.apply(StemShortcut::Instrumental);
        assert!(Stem::ALL.iter().all(|s| c.audible(*s)), "pressing again restores the full mix");
    }
}
