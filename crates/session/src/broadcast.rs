//! Live streaming glue: starts/stops the broadcaster on the engine's broadcast tap
//! and keeps the "now playing" metadata in sync with the deck that is on air. The
//! `broadcast.*` commands call into this module.

use crate::Session;
use djcraft_broadcast::{format_song, BroadcastConfig, BroadcastState, Broadcaster, Codec};
use djcraft_engine::NUM_DECKS;
use djcraft_i18n::en;
use serde_json::{json, Value};
use std::sync::atomic::Ordering;

/// Format identifiers accepted by `broadcast.configure` (the order of [`Codec::ALL`]).
pub const CODEC_IDS: [&str; 3] = ["vorbis", "opus", "mp3"];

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
    /// A title set by hand (`broadcast.now_playing`); while set, the on-air deck is not followed.
    pub title_override: Option<String>,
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

fn deck_song(app: &Session, d: usize) -> Option<String> {
    let deck = app.decks.get(d)?;
    let song = format_song(&deck.artist, &deck.title);
    if !song.is_empty() {
        return Some(song);
    }
    deck.path.as_ref().and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().into_owned())
}

/// Connect or disconnect.
pub fn toggle(app: &mut Session) {
    if app.broadcast.broadcaster.is_some() {
        stop(app);
        app.set_status(en!("Broadcast stopped"));
    } else {
        start(app);
    }
}

/// Start streaming with the current settings.
pub fn start(app: &mut Session) {
    if app.broadcast.broadcaster.is_some() {
        return;
    }
    if let Err(e) = app.config.broadcast.validate() {
        app.set_status(en!("Cannot go live: {e}", e = e));
        return;
    }
    let tap = match app.engine.take_broadcast_tap() {
        Ok(t) => t,
        Err(e) => {
            app.set_status(en!("Cannot go live: {e}", e = e));
            return;
        }
    };
    match Broadcaster::start(app.config.broadcast.clone(), app.sample_rate(), tap) {
        Ok(b) => {
            app.broadcast.broadcaster = Some(b);
            app.broadcast.last_song = None;
            app.broadcast.on_air = None;
            let cfg = &app.config.broadcast;
            let msg = en!("Broadcast: connecting to {url}", url = cfg.listen_url());
            app.set_status(msg);
        }
        Err((e, tap)) => {
            app.engine.return_broadcast_tap(tap);
            app.set_status(en!("Cannot go live: {e}", e = e));
        }
    }
}

/// Stop streaming. Returns whether a broadcast was running.
pub fn stop(app: &mut Session) -> bool {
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
pub fn tick(app: &mut Session) {
    if app.broadcast.broadcaster.is_none() || !app.config.broadcast.send_metadata {
        return;
    }
    if let Some(title) = app.broadcast.title_override.clone() {
        push_song(app, title);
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
    push_song(app, song);
}

/// Hands `song` to the broadcaster when it differs from the last one.
fn push_song(app: &mut Session, song: String) {
    if app.broadcast.last_song.as_deref() != Some(song.as_str()) {
        if let Some(b) = &app.broadcast.broadcaster {
            b.set_now_playing(&song);
        }
        app.broadcast.last_song = Some(song);
    }
}

/// Sets (or with `None` / empty text clears) a title that replaces the on-air deck's.
pub fn set_title_override(app: &mut Session, text: Option<&str>) {
    let text = text.map(str::trim).filter(|t| !t.is_empty());
    app.broadcast.title_override = text.map(|t| t.chars().filter(|c| !c.is_control()).take(256).collect());
    // Followed again from the next tick.
    app.broadcast.last_song = None;
}

/// The settings as automation sees them; the password only as whether it is set.
pub fn config_json(cfg: &BroadcastConfig) -> Value {
    json!({
        "host": cfg.host,
        "port": cfg.port,
        "tls": cfg.tls,
        "mount": cfg.mount_path(),
        "user": cfg.user,
        "password_set": !cfg.password.is_empty(),
        "name": cfg.name,
        "description": cfg.description,
        "genre": cfg.genre,
        "url": cfg.url,
        "format": cfg.codec.id(),
        "bitrate_kbps": cfg.bitrate_kbps(),
        "public": cfg.public,
        "send_metadata": cfg.send_metadata,
        "listen_url": cfg.listen_url(),
        "ready": cfg.validate().is_ok(),
        "problem": cfg.validate().err(),
    })
}

/// Broadcast state for `session.state` and `broadcast.status`.
pub fn inspect(app: &Session) -> Value {
    let status = app.broadcast.broadcaster.as_ref().map(|b| b.status());
    let state = status.as_ref().map(|s| s.state).unwrap_or(BroadcastState::Idle);
    let mut v = json!({
        "state": state.id(),
        "live": state == BroadcastState::Live,
        "now_playing": app.broadcast.last_song,
        "title_override": app.broadcast.title_override,
        "config": config_json(&app.config.broadcast),
    });
    if let (Some(s), Some(obj)) = (status, v.as_object_mut()) {
        obj.insert("uptime_secs".into(), json!(s.uptime.map(|u| u.as_secs_f64())));
        obj.insert("kbps".into(), json!(s.kbps));
        obj.insert("bytes_sent".into(), json!(s.bytes_sent));
        obj.insert("buffered_bytes".into(), json!(s.buffered_bytes));
        obj.insert("dropped_frames".into(), json!(s.dropped_frames));
        obj.insert("reconnects".into(), json!(s.reconnects));
        obj.insert("method".into(), json!(s.method));
        obj.insert("message".into(), json!(s.message));
        obj.insert("last_error".into(), json!(s.last_error));
        obj.insert("metadata_error".into(), json!(s.metadata_error));
    }
    v
}

/// `broadcast.configure`: changes the settings named in `args`, saves them, and returns them.
/// Refused while live.
pub fn configure(app: &mut Session, a: &crate::registry::Args) -> Result<Value, String> {
    if app.broadcast.broadcaster.is_some() {
        return Err(en!("disconnect before changing the broadcast settings"));
    }
    let mut cfg = app.config.broadcast.clone();
    let text = |name: &str| a.opt_text(name).map(str::to_string);
    if let Some(v) = text("host") {
        cfg.host = v;
    }
    if let Some(v) = a.opt_int("port") {
        cfg.port = u16::try_from(v).map_err(|_| en!("port must be 1–65535"))?;
    }
    if let Some(v) = a.opt_bool("tls") {
        cfg.tls = v;
    }
    if let Some(v) = text("mount") {
        cfg.mount = v;
    }
    if let Some(v) = text("user") {
        cfg.user = v;
    }
    if let Some(v) = text("password") {
        cfg.password = v;
    }
    if let Some(v) = text("name") {
        cfg.name = v;
    }
    if let Some(v) = text("description") {
        cfg.description = v;
    }
    if let Some(v) = text("genre") {
        cfg.genre = v;
    }
    if let Some(v) = text("url") {
        cfg.url = v;
    }
    if let Some(v) = a.opt_text("format") {
        cfg.codec = Codec::from_id(v).ok_or_else(|| en!("unknown format {format}", format = v))?;
        cfg.bitrate = cfg.codec.nearest_bitrate(cfg.bitrate);
    }
    if let Some(v) = a.opt_int("bitrate") {
        let kbps = u32::try_from(v).map_err(|_| en!("bitrate out of range"))?;
        cfg.bitrate = cfg.codec.nearest_bitrate(kbps);
    }
    if let Some(v) = a.opt_bool("public") {
        cfg.public = v;
    }
    if let Some(v) = a.opt_bool("send_metadata") {
        cfg.send_metadata = v;
    }
    // Text that would break a request is refused now, not at connect time.
    for v in
        [&cfg.host, &cfg.mount, &cfg.user, &cfg.password, &cfg.name, &cfg.description, &cfg.genre, &cfg.url]
    {
        if v.chars().any(char::is_control) {
            return Err(en!("settings cannot contain line breaks or control characters"));
        }
    }
    app.config.broadcast = cfg;
    app.save_config();
    Ok(config_json(&app.config.broadcast))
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
