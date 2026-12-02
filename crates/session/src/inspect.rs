//! State dumps for automation clients: decks, mixer, engine statistics, library rows.

use crate::{deck_letter, Session};
use djcraft_engine::NUM_DECKS;
use djcraft_library::TrackRow;
use serde_json::{json, Value};
use std::sync::atomic::Ordering;

/// Seconds for a frame position (`null` for NaN: an unset cue).
fn secs(frames: f64, sr: f64) -> Value {
    if frames.is_finite() && sr > 0.0 {
        json!(frames / sr)
    } else {
        Value::Null
    }
}

fn fx_json(fx: &crate::FxSlot) -> Value {
    json!({"effect": fx.kind.name(), "enabled": fx.enabled, "params": fx.params, "mix": fx.mix})
}

fn assign_name(a: i8) -> &'static str {
    match a {
        a if a < 0 => "left",
        a if a > 0 => "right",
        _ => "thru",
    }
}

/// One deck: parameters, loaded track and transport.
pub fn deck(s: &Session, d: usize) -> Value {
    let (Some(deck), Some(st)) = (s.decks.get(d), s.engine.shared().decks.get(d)) else {
        return Value::Null;
    };
    let sr = f64::from(s.sample_rate());
    let loop_active = st.loop_active.load(Ordering::Relaxed);
    json!({
        "deck": d + 1,
        "letter": deck_letter(d).to_string(),
        "loaded": st.loaded.load(Ordering::Relaxed),
        "loading": deck.loading,
        "error": deck.error,
        "title": deck.title,
        "artist": deck.artist,
        "path": deck.path.as_ref().map(|p| p.display().to_string()),
        "library_id": deck.library_id,
        "key": deck.key.map(|k| k.name()),
        "camelot": deck.key.map(|k| k.camelot()),
        "duration_secs": secs(st.frames.get(), sr),
        "position_secs": secs(st.position.get(), sr),
        "playing": st.playing.load(Ordering::Relaxed),
        "ended": st.ended.load(Ordering::Relaxed),
        "bpm": st.bpm.get(),
        "track_bpm": st.track_bpm.get(),
        "tempo_ratio": st.tempo.get(),
        "tempo_slider": deck.tempo_slider,
        "pitch_semitones": deck.pitch_semis,
        "keylock": deck.keylock,
        "slip": deck.slip,
        "quantize": deck.quantize,
        "reverse": st.reverse.load(Ordering::Relaxed),
        "sync_master": st.master.load(Ordering::Relaxed),
        "synced": st.synced.load(Ordering::Relaxed),
        "loop": {
            "active": loop_active,
            "start_secs": secs(st.loop_start.get(), sr),
            "end_secs": secs(st.loop_end.get(), sr),
            "size_beats": crate::AUTO_LOOP_SIZES.get(deck.loop_size_idx),
        },
        "cue_secs": secs(st.cue.get(), sr),
        "hot_cues": st.hot_cues.iter().map(|c| secs(c.get(), sr)).collect::<Vec<_>>(),
        "pad_mode": deck.perf.pad_mode.label(),
        "gain_db": deck.gain_db,
        "eq_db": {"low": deck.eq[0], "mid": deck.eq[1], "high": deck.eq[2]},
        "filter": deck.filter,
        "volume": deck.volume,
        "pfl": st.pfl.load(Ordering::Relaxed),
        "crossfader_assign": assign_name(deck.xfader_assign),
        "fx": deck.fx.iter().map(fx_json).collect::<Vec<_>>(),
        "stems": crate::stems::inspect(s, d),
        "grid": crate::grid::inspect(s, d),
        "timecode": crate::dvs::inspect(s, d),
        "peak": st.peak_l.get().max(st.peak_r.get()),
    })
}

/// Mixer, master FX and sampler.
pub fn mixer(s: &Session) -> Value {
    let shared = s.engine.shared();
    json!({
        "crossfader": s.mixer.crossfader,
        "crossfader_curve": s.config.crossfader_curve,
        "master_volume": s.mixer.master,
        "headphone_volume": s.mixer.headphone_vol,
        "headphone_mix": s.mixer.headphone_mix,
        "sampler_volume": s.mixer.sampler_vol,
        "limiter": s.config.limiter,
        "master_peak": shared.master_peak_l.get().max(shared.master_peak_r.get()),
        "master_clipped": shared.master_clip.load(Ordering::Relaxed),
        "master_fx": s.master_fx.iter().map(fx_json).collect::<Vec<_>>(),
        "sampler": s.pads.iter().enumerate().map(|(i, p)| json!({
            "pad": i + 1,
            "name": p.name,
            "loaded": shared.pads.get(i).is_some_and(|x| x.loaded.load(Ordering::Relaxed)),
            "playing": shared.pads.get(i).is_some_and(|x| x.playing.load(Ordering::Relaxed)),
            "volume": p.volume,
            "loop": p.looped,
        })).collect::<Vec<_>>(),
    })
}

/// Engine health and output.
pub fn engine(s: &Session) -> Value {
    let st = s.engine.shared();
    json!({
        "sample_rate": s.sample_rate(),
        "audio": match (&s.stream, s.is_offline()) {
            (_, true) => "offline".to_string(),
            (Some(stream), _) => stream.device_name.clone(),
            (None, false) => "none".to_string(),
        },
        "silent": s.stream.as_ref().is_some_and(|x| x.is_null),
        "audio_error": s.audio_error,
        "cpu_load": st.cpu_load.get(),
        "xruns": st.xruns.load(Ordering::Relaxed),
        "buffer_frames": st.buffer_frames.load(Ordering::Relaxed),
        "dropped_commands": st.dropped_commands.load(Ordering::Relaxed),
        "limiter_reduction_db": st.limiter_gr_db.get(),
        "recording": s.engine.is_recording(),
        "recording_path": s.recording_path.as_ref().map(|p| p.display().to_string()),
        "recorded_secs": st.recorded_frames.load(Ordering::Relaxed) as f64 / f64::from(s.sample_rate().max(1)),
        "broadcasting": s.broadcast.broadcaster.is_some(),
        "broadcast": crate::broadcast::inspect(s),
        "rendering": s.render_path().map(|p| p.display().to_string()),
    })
}

/// A library row.
pub fn track(r: &TrackRow) -> Value {
    json!({
        "id": r.id,
        "path": r.path,
        "title": r.title,
        "artist": r.artist,
        "album": r.album,
        "genre": r.genre,
        "bpm": r.bpm,
        "key": r.key.map(|k| k.name()),
        "camelot": r.camelot(),
        "duration_secs": r.duration_secs,
        "rating": r.rating,
        "play_count": r.play_count,
        "analyzed": r.analyzed,
        "missing": r.missing, // Library folders
    })
}

/// Library summary and the browser's current rows.
pub fn library(s: &Session) -> Value {
    json!({
        "track_count": s.browser.track_count,
        "roots": s.browser.roots,
        "scanning": s.browser.scanner.is_some(),
        "scan_status": s.browser.scan_status,
        "query": s.browser.query.text,
        "selected": s.browser.selected.map(|i| i + 1),
        "rows": s.browser.rows.iter().take(200).map(track).collect::<Vec<_>>(),
        "row_count": s.browser.rows.len(),
        // Library folders: rows matching the query in all (more than `row_count` when capped),
        // missing tracks, the folders and the last scan.
        "matching": s.browser.folders.matching,
        "missing": s.browser.folders.missing_total,
        "folders": crate::library_folders::folders_json(s, false),
        "last_scan": s.browser.folders.progress,
        "playlists": s.browser.playlists.iter().map(|p| json!({"id": p.id, "name": p.name})).collect::<Vec<_>>(),
        "queue": s.queue.rows.iter().map(track).collect::<Vec<_>>(),
        "automix": {"enabled": s.config.automix.enabled, "status": s.automix_status(), "details": s.automix_details()},
    })
}

/// Everything at once (no pixels): what `session.state` returns.
pub fn session(s: &Session) -> Value {
    json!({
        "decks": (0..NUM_DECKS).map(|d| deck(s, d)).collect::<Vec<_>>(),
        "visible_decks": s.visible_decks(),
        "focused_deck": s.focused_deck + 1,
        "mixer": mixer(s),
        "engine": engine(s),
        "library": library(s),
        "status": s.status,
        "file_access": s.access.describe(),
        "video": crate::video::inspect(s),
        "hid": crate::hid::inspect(s),
    })
}
