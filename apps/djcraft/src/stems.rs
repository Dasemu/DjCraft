//! Stems in the app: background separation after a deck loads, the on-disk cache,
//! settings and the controller actions (vocals / drums / bass / other with gain,
//! mute, solo, acapella and instrumental).
//!
//! The separator is a signal-processing approximation (see `docs/STEMS.md`); the UI
//! says so. A track keeps playing normally while its stems are computed; when they
//! are ready they are attached to the very `Arc<Track>` the deck plays, and the deck
//! picks them up on its next audio block (click-free, nothing freed on the audio thread).

use crate::app::DjCraftApp;
use djcraft_analysis::stems::cache::{content_hash, CacheKey, StemCache};
use djcraft_analysis::stems::dsp::DspSeparator;
use djcraft_analysis::stems::{separate_compact, SeparationControl, StemSeparator, Stems};
use djcraft_engine::{Command, Stem, StemShortcut, Track, NUM_DECKS};
use djcraft_midi::{Action, ControlEvent};
use serde::{Deserialize, Serialize};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};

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

struct Job {
    control: Arc<SeparationControl>,
    track: Weak<Track>,
}

enum JobDone {
    Ok { deck: usize, track: Weak<Track>, cached: bool, secs: f32 },
    Err { deck: usize, track: Weak<Track>, error: String },
}

/// Per-deck separation jobs.
pub struct StemsApp {
    jobs: [Option<Job>; NUM_DECKS],
    status: [DeckStems; NUM_DECKS],
    tx: crossbeam_channel::Sender<JobDone>,
    rx: crossbeam_channel::Receiver<JobDone>,
}

impl Default for StemsApp {
    fn default() -> Self {
        let (tx, rx) = crossbeam_channel::unbounded();
        Self { jobs: Default::default(), status: std::array::from_fn(|_| DeckStems::Idle), tx, rx }
    }
}

impl StemsApp {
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
}

/// The separator the app uses. A model-based backend would be chosen here.
fn separator() -> DspSeparator {
    DspSeparator::new()
}

/// Cache in the data folder.
pub fn cache(app: &DjCraftApp) -> StemCache {
    StemCache::new(app.paths.data_dir.join("stems"), app.config.stems.cache_limit_bytes())
}

/// Hook: a deck received a freshly loaded track. Starts separating it in the
/// background (or reads it from the cache).
pub fn on_track_loaded(app: &mut DjCraftApp, deck: usize, track: &Arc<Track>) {
    app.stems.cancel(deck);
    if !app.config.stems.enabled || deck >= NUM_DECKS {
        return;
    }
    let control = Arc::new(SeparationControl::new());
    app.stems.jobs[deck] = Some(Job { control: control.clone(), track: Arc::downgrade(track) });
    app.stems.status[deck] = DeckStems::Working(0.0);
    let track = track.clone();
    let cache = cache(app);
    let tx = app.stems.tx.clone();
    let spawned = std::thread::Builder::new().name("djcraft-stems".into()).spawn(move || {
        let weak = Arc::downgrade(&track);
        let started = std::time::Instant::now();
        let msg = match separate_track(&track, &cache, &control) {
            Ok(cached) => JobDone::Ok { deck, track: weak, cached, secs: started.elapsed().as_secs_f32() },
            Err(error) => JobDone::Err { deck, track: weak, error },
        };
        // Drop our reference before reporting: if the deck moved on, the track is freed here.
        drop(track);
        let _ = tx.send(msg);
    });
    if let Err(e) = spawned {
        app.stems.jobs[deck] = None;
        app.stems.status[deck] = DeckStems::Failed(format!("could not start: {e}"));
    }
}

/// Load from the cache or separate, then attach. Returns whether it came from the cache.
fn separate_track(track: &Track, cache: &StemCache, control: &SeparationControl) -> Result<bool, String> {
    let sep = separator();
    let key = content_hash(std::path::Path::new(&track.path)).ok().map(|h| CacheKey {
        content_hash: h,
        separator: sep.id(),
        version: sep.version(),
        sample_rate: track.sample_rate,
    });
    if let Some(stems) = key.as_ref().and_then(|k| cache.load(k, track.frames())) {
        attach(track, stems)?;
        return Ok(true);
    }
    if control.is_cancelled() {
        return Err("cancelled".into());
    }
    let stems =
        separate_compact(&sep, &track.samples, track.sample_rate, control).map_err(|e| e.to_string())?;
    if let Some(k) = &key {
        if let Err(e) = cache.store(k, &stems) {
            log::warn!("could not cache stems in {}: {e}", cache.dir().display());
        }
    }
    attach(track, stems)?;
    Ok(false)
}

fn attach(track: &Track, stems: Stems) -> Result<(), String> {
    track.set_stems(stems).map_err(str::to_string)
}

/// Per-frame housekeeping: collect finished jobs.
pub fn poll(app: &mut DjCraftApp) {
    let done: Vec<JobDone> = app.stems.rx.try_iter().collect();
    for msg in done {
        let (deck, track) = match &msg {
            JobDone::Ok { deck, track, .. } | JobDone::Err { deck, track, .. } => (*deck, track.clone()),
        };
        // Ignore results for a track the deck no longer has.
        let current =
            app.stems.jobs.get(deck).and_then(|j| j.as_ref()).is_some_and(|j| j.track.ptr_eq(&track));
        if !current {
            continue;
        }
        app.stems.jobs[deck] = None;
        match msg {
            JobDone::Ok { cached, secs, .. } => {
                app.stems.status[deck] = DeckStems::Ready;
                let how = if cached { "from cache".to_string() } else { format!("in {secs:.0} s") };
                app.set_status(format!("Stems ready on deck {} ({how})", crate::app::deck_letter(deck)));
            }
            JobDone::Err { error, .. } => {
                if error != "cancelled" && error != "separation cancelled" {
                    app.set_status(format!(
                        "Stems failed on deck {}: {error}",
                        crate::app::deck_letter(deck)
                    ));
                }
                app.stems.status[deck] = DeckStems::Failed(error);
            }
        }
    }
}

/// Stop every job (app exit).
pub fn shutdown(app: &mut DjCraftApp) {
    for d in 0..NUM_DECKS {
        app.stems.cancel(d);
    }
}

// ---------------------------------------------------------------------------
// Controls (shared by the UI strip and MIDI)
// ---------------------------------------------------------------------------

fn stem_state(app: &DjCraftApp, deck: usize) -> Option<&djcraft_engine::stems::StemState> {
    app.engine.shared().decks.get(deck).map(|d| &d.stems)
}

/// Set a stem's fader gain (0..1).
pub fn set_gain(app: &DjCraftApp, deck: usize, stem: Stem, gain: f32) {
    app.send(Command::SetStemGain(deck, stem, gain.clamp(0.0, 1.0)));
}

/// Toggle a stem's mute.
pub fn toggle_mute(app: &DjCraftApp, deck: usize, stem: Stem) {
    if let Some(st) = stem_state(app, deck) {
        let on = st.mute[stem.index()].load(Ordering::Relaxed);
        app.send(Command::SetStemMute(deck, stem, !on));
    }
}

/// Toggle a stem's solo.
pub fn toggle_solo(app: &DjCraftApp, deck: usize, stem: Stem) {
    if let Some(st) = stem_state(app, deck) {
        let on = st.solo[stem.index()].load(Ordering::Relaxed);
        app.send(Command::SetStemSolo(deck, stem, !on));
    }
}

/// Acapella / instrumental / reset.
pub fn shortcut(app: &DjCraftApp, deck: usize, s: StemShortcut) {
    app.send(Command::StemShortcut(deck, s));
}

/// Whether the deck's acapella (vocals only) or instrumental preset is active.
pub fn preset_active(app: &DjCraftApp, deck: usize, s: StemShortcut) -> bool {
    let Some(st) = stem_state(app, deck) else {
        return false;
    };
    let mute: [bool; 4] = std::array::from_fn(|i| st.mute[i].load(Ordering::Relaxed));
    let solo = (0..4).any(|i| st.solo[i].load(Ordering::Relaxed));
    !solo
        && match s {
            StemShortcut::Acapella => mute == [false, true, true, true],
            StemShortcut::Instrumental => mute == [true, false, false, false],
            StemShortcut::Reset => mute == [false; 4],
        }
}

/// Handle a stem controller action (called from `handle_control`).
pub fn handle_action(app: &mut DjCraftApp, ev: &ControlEvent) {
    let stem_of = |i: usize| Stem::from_index(i).unwrap_or(Stem::Other);
    match ev.action {
        Action::StemGain { deck, stem } => {
            let stem = stem_of(stem);
            let v = if ev.relative {
                stem_state(app, deck).map_or(1.0, |st| st.gain[stem.index()].get()) + ev.value * 0.02
            } else {
                ev.value
            };
            set_gain(app, deck, stem, v);
        }
        Action::StemMute { deck, stem } if ev.pressed => toggle_mute(app, deck, stem_of(stem)),
        Action::StemSolo { deck, stem } if ev.pressed => toggle_solo(app, deck, stem_of(stem)),
        Action::StemAcapella { deck } if ev.pressed => shortcut(app, deck, StemShortcut::Acapella),
        Action::StemInstrumental { deck } if ev.pressed => shortcut(app, deck, StemShortcut::Instrumental),
        _ => {}
    }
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
}
