//! Live streaming glue: starts/stops the broadcaster on the engine's broadcast tap
//! and keeps the "now playing" metadata in sync with the deck that is on air.

use crate::app::DjCraftApp;
use djcraft_broadcast::{format_song, Broadcaster};
use djcraft_engine::NUM_DECKS;
use std::sync::atomic::Ordering;

/// Below this (fader × crossfader side gain) a deck counts as inaudible.
const AUDIBLE: f32 = 0.02;

/// UI-side broadcast state.
#[derive(Default)]
pub struct BroadcastUi {
    pub broadcaster: Option<Broadcaster>,
    /// Deck currently considered on air.
    pub on_air: Option<usize>,
    /// Last "now playing" text handed to the broadcaster.
    pub last_song: Option<String>,
}

/// What the on-air selection needs to know about a deck.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct DeckAudibility {
    pub loaded: bool,
    pub playing: bool,
    /// Channel fader 0..1.
    pub volume: f32,
    /// Crossfader assignment: −1 left, 0 thru, 1 right.
    pub xfader_assign: i8,
}

/// How loud a deck is on the master, roughly (0 = inaudible).
fn audibility(d: &DeckAudibility, crossfader: f32) -> f32 {
    if !d.loaded || !d.playing {
        return 0.0;
    }
    let xf = crossfader.clamp(0.0, 1.0);
    let side = match d.xfader_assign {
        a if a < 0 => 1.0 - xf,
        a if a > 0 => xf,
        _ => 1.0,
    };
    let score = d.volume.clamp(0.0, 1.0) * side;
    if score < AUDIBLE {
        0.0
    } else {
        score
    }
}

/// Pick the deck that is on air: playing, fader up, crossfader not fully away.
///
/// During a blend the `current` deck keeps the title until the other one is clearly
/// louder (twice as loud) or the current one becomes inaudible, so the metadata does
/// not flap back and forth.
pub fn select_on_air(decks: &[DeckAudibility], crossfader: f32, current: Option<usize>) -> Option<usize> {
    let scores: Vec<f32> = decks.iter().map(|d| audibility(d, crossfader)).collect();
    let (best, best_score) =
        scores
            .iter()
            .copied()
            .enumerate()
            .fold((None, 0.0f32), |(bi, bs), (i, s)| if s > bs { (Some(i), s) } else { (bi, bs) });
    let best = best?;
    if let Some(c) = current {
        let cs = scores.get(c).copied().unwrap_or(0.0);
        if cs > 0.0 && cs * 2.0 >= best_score {
            return Some(c);
        }
    }
    Some(best)
}

fn deck_song(app: &DjCraftApp, d: usize) -> Option<String> {
    let deck = app.decks.get(d)?;
    let song = format_song(&deck.artist, &deck.title);
    if !song.is_empty() {
        return Some(song);
    }
    deck.path.as_ref().and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().into_owned())
}

/// Connect or disconnect.
pub fn toggle(app: &mut DjCraftApp) {
    if app.broadcast.broadcaster.is_some() {
        stop(app);
        app.set_status("Broadcast stopped");
    } else {
        start(app);
    }
}

/// Start streaming with the current settings.
pub fn start(app: &mut DjCraftApp) {
    if app.broadcast.broadcaster.is_some() {
        return;
    }
    let tap = match app.engine.take_broadcast_tap() {
        Ok(t) => t,
        Err(e) => {
            app.set_status(format!("Cannot go live: {e}"));
            return;
        }
    };
    match Broadcaster::start(app.config.broadcast.clone(), app.sample_rate(), tap) {
        Ok(b) => {
            app.broadcast.broadcaster = Some(b);
            app.broadcast.last_song = None;
            app.broadcast.on_air = None;
            let cfg = &app.config.broadcast;
            let msg = format!("Broadcast: connecting to {}:{}", cfg.host, cfg.source_port());
            app.set_status(msg);
        }
        Err((e, tap)) => {
            app.engine.return_broadcast_tap(tap);
            app.set_status(format!("Cannot go live: {e}"));
        }
    }
}

/// Stop streaming. Returns whether a broadcast was running.
pub fn stop(app: &mut DjCraftApp) -> bool {
    let Some(b) = app.broadcast.broadcaster.take() else {
        return false;
    };
    match b.stop() {
        Some(tap) => app.engine.return_broadcast_tap(tap),
        // The streaming thread died; at least switch the engine tap off.
        None => {
            app.send(djcraft_engine::Command::SetBroadcasting(false));
        }
    }
    true
}

/// Per-frame update: follow the on-air deck and push metadata changes.
pub fn tick(app: &mut DjCraftApp) {
    if app.broadcast.broadcaster.is_none() || !app.config.broadcast.send_metadata {
        return;
    }
    let st = app.engine.shared().clone();
    let decks: Vec<DeckAudibility> = (0..NUM_DECKS)
        .map(|d| DeckAudibility {
            loaded: st.decks[d].loaded.load(Ordering::Relaxed),
            playing: st.decks[d].playing.load(Ordering::Relaxed),
            volume: app.decks[d].volume,
            xfader_assign: app.decks[d].xfader_assign,
        })
        .collect();
    let on_air = select_on_air(&decks, app.mixer.crossfader, app.broadcast.on_air);
    app.broadcast.on_air = on_air;
    let Some(song) = on_air.and_then(|d| deck_song(app, d)) else {
        return;
    };
    if app.broadcast.last_song.as_deref() != Some(song.as_str()) {
        if let Some(b) = &app.broadcast.broadcaster {
            b.set_now_playing(&song);
        }
        app.broadcast.last_song = Some(song);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deck(playing: bool, volume: f32, assign: i8) -> DeckAudibility {
        DeckAudibility { loaded: true, playing, volume, xfader_assign: assign }
    }

    #[test]
    fn picks_the_audible_deck() {
        // A left, B right; crossfader fully left → only A is on air.
        let decks = [deck(true, 1.0, -1), deck(true, 1.0, 1)];
        assert_eq!(select_on_air(&decks, 0.0, None), Some(0));
        assert_eq!(select_on_air(&decks, 1.0, None), Some(1));
        // Nothing playing → nothing on air.
        let idle = [deck(false, 1.0, -1), deck(false, 1.0, 1)];
        assert_eq!(select_on_air(&idle, 0.5, None), None);
        // Fader down.
        let down = [deck(true, 0.0, -1), deck(true, 1.0, 1)];
        assert_eq!(select_on_air(&down, 0.0, None), None);
        assert_eq!(select_on_air(&down, 0.5, None), Some(1));
        // Thru decks ignore the crossfader.
        let thru = [deck(true, 1.0, -1), deck(true, 0.8, 0)];
        assert_eq!(select_on_air(&thru, 1.0, None), Some(1));
        // Unloaded decks never count.
        let unloaded = [DeckAudibility { loaded: false, playing: true, volume: 1.0, xfader_assign: 0 }];
        assert_eq!(select_on_air(&unloaded, 0.5, None), None);
    }

    #[test]
    fn blend_keeps_the_current_deck_until_clearly_overtaken() {
        let decks = [deck(true, 1.0, -1), deck(true, 1.0, 1)];
        // Centre: both equal; the current deck keeps the title.
        assert_eq!(select_on_air(&decks, 0.5, Some(0)), Some(0));
        assert_eq!(select_on_air(&decks, 0.5, Some(1)), Some(1));
        // At 0.6 B (0.6) is not yet twice A (0.4); at 0.8 it is.
        assert_eq!(select_on_air(&decks, 0.6, Some(0)), Some(0));
        assert_eq!(select_on_air(&decks, 0.8, Some(0)), Some(1));
        // Current deck stopped → switch immediately.
        let stopped = [deck(false, 1.0, -1), deck(true, 0.3, 1)];
        assert_eq!(select_on_air(&stopped, 0.5, Some(0)), Some(1));
        // Out-of-range current index is ignored.
        assert_eq!(select_on_air(&decks, 0.0, Some(9)), Some(0));
    }
}
