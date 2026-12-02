//! Automix commands beyond on/off and skip (`commands.rs`): what automix is doing and why
//! (`automix.state`), and "automix this list" (`automix.start_list`). See `docs/AUTOMIX.md`.

use crate::automix::{InPoint, InfoState, OutPoint, SyncPlan, DECKS};
use crate::registry::{always, opt, CommandSpec, Effect, ParamType};
use crate::{queue, Session};
use djcraft_i18n::en;
use serde_json::{json, Value};

const ID: ParamType = ParamType::Int { min: 1, max: i64::MAX };

fn state_name(s: InfoState) -> &'static str {
    match s {
        InfoState::Off => "off",
        InfoState::Idle => "idle",
        InfoState::Loading => "loading",
        InfoState::Playing => "playing",
        InfoState::Transitioning => "transitioning",
    }
}

/// Everything automix knows: state, status line and its reasons, the planned transition and the
/// mix points of the tracks on decks A and B.
pub fn state(s: &Session) -> Value {
    let info = s.queue.automix.info();
    let plan = info.plan.map(|p| {
        let (sync, bpms) = match p.sync {
            SyncPlan::Synced => ("synced", None),
            SyncPlan::HalfDouble => ("double_or_half", None),
            SyncPlan::OutOfRange { out_bpm, in_bpm } => ("out_of_range", Some((out_bpm, in_bpm))),
            SyncPlan::NoTempo => ("no_tempo", None),
            SyncPlan::Off => ("off", None),
            SyncPlan::NotNeeded => ("not_needed", None),
        };
        json!({
            "sync": sync,
            "out_bpm": bpms.map(|b| b.0),
            "in_bpm": bpms.map(|b| b.1),
            "out_point": match p.out_point {
                OutPoint::MixPoints => "mix_points",
                OutPoint::OutCue => "out_cue",
                OutPoint::FileEnd => "file_end",
            },
            "in_point": match p.in_point {
                InPoint::MixIn => "mix_in",
                InPoint::InCue => "in_cue",
                InPoint::Playhead => "playhead",
                InPoint::FileStart => "file_start",
            },
            "before_end_secs": p.before_end_secs,
            "length_secs": p.len_secs,
        })
    });
    let decks: Vec<Value> = (0..DECKS)
        .map(|d| {
            let mix = queue::deck_mix_points(s, d).map(|m| {
                json!({
                    "audible_start": m.audible_start,
                    "audible_end": m.audible_end,
                    "fade_out_start": m.fade_out_start,
                    "mix_in": m.mix_in,
                    "mix_out": m.mix_out,
                })
            });
            json!({"deck": d + 1, "title": s.decks[d].title, "mix_points": mix})
        })
        .collect();
    json!({
        "enabled": s.config.automix.enabled,
        "state": state_name(info.state),
        "status": s.automix_status(),
        "details": s.automix_details(),
        "next_in_secs": info.next_in_secs,
        "progress": info.progress,
        "out_deck": info.out_deck.map(|d| d + 1),
        "in_deck": info.in_deck.map(|d| d + 1),
        "plan": plan,
        "decks": decks,
        "queue_length": s.queue.rows.len(),
        "settings": serde_json::to_value(s.config.automix).unwrap_or(Value::Null),
    })
}

/// Automix commands (chained into [`crate::commands::all`]).
pub const COMMANDS: &[CommandSpec<Session>] = &[
    CommandSpec {
        id: "automix.state",
        label: "Automix state",
        help: "What automix is doing and why: the status line, its reasons (sync decision, mix points, refill), the planned transition and the mix points of the tracks on decks A and B.",
        params: &[],
        effect: Effect::Query,
        enabled: always,
        run: |s, _| {
            s.refresh_queue();
            Ok(state(s))
        },
    },
    CommandSpec {
        id: "automix.start_list",
        label: "Automix this list",
        help: "Fill the queue with a list and switch automix on: the playlist `playlist`, the smart playlist `smart`, or (neither) the tracks the browser shows. `shuffle` shuffles them; `append` adds them after what is queued instead of replacing it.",
        params: &[
            opt("playlist", ID, "playlist id"),
            opt("smart", ID, "smart playlist id"),
            opt("shuffle", ParamType::Bool, "shuffle the list (default false)"),
            opt("append", ParamType::Bool, "add after the queued tracks (default false: replace the queue)"),
        ],
        effect: Effect::Changes,
        enabled: always,
        run: |s, a| {
            let rows = match (a.opt_int("playlist"), a.opt_int("smart")) {
                (Some(_), Some(_)) => return Err(en!("give `playlist` or `smart`, not both")),
                (Some(id), None) => {
                    let lib = s.library.lock();
                    if !lib.playlists().map_err(|e| e.to_string())?.iter().any(|p| p.id == id) {
                        return Err(en!("no playlist with id {id}", id = id));
                    }
                    let q = djcraft_library::TrackQuery {
                        playlist: Some(id),
                        sort: djcraft_library::SortBy::Added,
                        limit: 100_000,
                        ..Default::default()
                    };
                    lib.query(&q).map_err(|e| e.to_string())?
                }
                (None, Some(id)) => {
                    let lib = s.library.lock();
                    let sp = lib
                        .smart_playlist(id)
                        .map_err(|e| e.to_string())?
                        .ok_or_else(|| en!("no smart playlist with id {id}", id = id))?;
                    lib.evaluate(&sp).map_err(|e| e.to_string())?
                }
                (None, None) => {
                    s.refresh_browser_if_dirty();
                    s.browser.rows.clone()
                }
            };
            let ids: Vec<i64> = rows.iter().map(|r| r.id).collect();
            if ids.is_empty() {
                return Err(en!("the list is empty"));
            }
            let n = s.automix_list(&ids, a.bool_or("shuffle", false), a.bool_or("append", false))?;
            Ok(json!({"queue_length": n, "automix": s.config.automix.enabled}))
        },
    },
];
