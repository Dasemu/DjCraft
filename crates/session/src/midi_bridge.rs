//! Controller actions as registered commands.
//!
//! A MIDI control (or a keyboard shortcut, which the desktop app turns into the same
//! [`ControlEvent`]) becomes a command id and parameters here, and runs through the registry like
//! every other caller. Values a controller sends slightly outside a range are clamped first, so a
//! knob at its end stop is never refused.

use crate::{knob_to_eq, Session};
use djcraft_midi::{Action, ControlEvent};
use serde_json::{json, Value};

/// 1-based deck number for JSON.
fn deck(d: usize) -> Value {
    json!(d + 1)
}

fn unit(v: f32) -> f64 {
    if v.is_finite() {
        f64::from(v.clamp(0.0, 1.0))
    } else {
        0.0
    }
}

/// The command a controller event runs, if any (`None`: nothing to do, e.g. a release of a
/// button that only acts on press, or shift).
pub fn translate(ev: &ControlEvent) -> Option<(&'static str, Value)> {
    let on = ev.pressed;
    let press = |id: &'static str, params: Value| on.then_some((id, params));
    let v = unit(ev.value);
    match ev.action {
        Action::Play { deck: d } => press("deck.play", json!({"deck": deck(d)})),
        Action::Cue { deck: d } => Some(("deck.cue", json!({"deck": deck(d), "pressed": on}))),
        Action::CuePlay { deck: d } => press("deck.cue_play", json!({"deck": deck(d)})),
        Action::Sync { deck: d } => press("deck.sync", json!({"deck": deck(d)})),
        Action::Master { deck: d } => press("deck.master", json!({"deck": deck(d)})),
        Action::HotCue { deck: d, index } => {
            Some(("deck.hot_cue", json!({"deck": deck(d), "index": index + 1, "pressed": on})))
        }
        Action::DeleteHotCue { deck: d, index } => {
            press("deck.hot_cue.delete", json!({"deck": deck(d), "index": index + 1}))
        }
        Action::PadMode { deck: d, mode } => {
            let name = djcraft_midi::action::PAD_MODE_NAMES.get(mode).copied().unwrap_or("hot_cue");
            press("deck.pad_mode.set", json!({"deck": deck(d), "mode": name}))
        }
        Action::PadModeNext { deck: d } => press("deck.pad_mode.next", json!({"deck": deck(d)})),
        Action::Pad { deck: d, index } => {
            Some(("deck.pad", json!({"deck": deck(d), "index": index + 1, "pressed": on})))
        }
        Action::AutoLoop { deck: d, beats } => {
            let beats = if beats.is_finite() { beats.clamp(1.0 / 32.0, 64.0) } else { 4.0 };
            press("deck.loop.auto", json!({"deck": deck(d), "beats": beats}))
        }
        Action::LoopIn { deck: d } => press("deck.loop.in", json!({"deck": deck(d)})),
        Action::LoopOut { deck: d } => press("deck.loop.out", json!({"deck": deck(d)})),
        Action::Reloop { deck: d } => press("deck.loop.reloop", json!({"deck": deck(d)})),
        Action::LoopHalve { deck: d } => press("deck.loop.halve", json!({"deck": deck(d)})),
        Action::LoopDouble { deck: d } => press("deck.loop.double", json!({"deck": deck(d)})),
        Action::BeatJump { deck: d, beats } => {
            press("deck.beat_jump", json!({"deck": deck(d), "beats": beats.clamp(-256, 256)}))
        }
        Action::KeyLock { deck: d } => press("deck.keylock", json!({"deck": deck(d)})),
        Action::Slip { deck: d } => press("deck.slip", json!({"deck": deck(d)})),
        Action::Quantize { deck: d } => press("deck.quantize", json!({"deck": deck(d)})),
        Action::Reverse { deck: d } => Some(("deck.reverse", json!({"deck": deck(d), "on": on}))),
        Action::Tempo { deck: d } => {
            if ev.relative {
                let delta = if ev.value.is_finite() { f64::from(ev.value) * 0.01 } else { 0.0 };
                Some(("deck.tempo.nudge", json!({"deck": deck(d), "delta": delta.clamp(-2.0, 2.0)})))
            } else {
                // Fader up = slower on most hardware (like a turntable pitch fader).
                Some((
                    "deck.tempo.set",
                    json!({"deck": deck(d), "slider": ((0.5 - v) * 2.0).clamp(-1.0, 1.0)}),
                ))
            }
        }
        Action::TempoReset { deck: d } => press("deck.tempo.reset", json!({"deck": deck(d)})),
        Action::BendUp { deck: d } => {
            Some(("deck.bend", json!({"deck": deck(d), "direction": i32::from(on)})))
        }
        Action::BendDown { deck: d } => {
            Some(("deck.bend", json!({"deck": deck(d), "direction": -i32::from(on)})))
        }
        Action::Jog { deck: d } => {
            let ticks =
                if ev.value.is_finite() { f64::from(ev.value).clamp(-10_000.0, 10_000.0) } else { 0.0 };
            Some(("deck.jog", json!({"deck": deck(d), "ticks": ticks})))
        }
        Action::JogTouch { deck: d } => Some(("deck.jog.touch", json!({"deck": deck(d), "on": on}))),
        Action::Volume { deck: d } => {
            Some(("mixer.channel.volume.set", json!({"deck": deck(d), "value": v})))
        }
        Action::Gain { deck: d } => Some(("deck.gain.set", json!({"deck": deck(d), "db": -24.0 + v * 36.0}))),
        Action::EqLow { deck: d } => eq(d, "low", v),
        Action::EqMid { deck: d } => eq(d, "mid", v),
        Action::EqHigh { deck: d } => eq(d, "high", v),
        Action::Filter { deck: d } => {
            Some(("mixer.channel.filter.set", json!({"deck": deck(d), "value": v * 2.0 - 1.0})))
        }
        Action::Pfl { deck: d } => press("mixer.channel.pfl", json!({"deck": deck(d)})),
        Action::Crossfader => Some(("mixer.crossfader.set", json!({"value": v}))),
        Action::MasterVolume => Some(("mixer.master_volume.set", json!({"value": v}))),
        Action::HeadphoneVolume => Some(("mixer.headphone_volume.set", json!({"value": v}))),
        Action::HeadphoneMix => Some(("mixer.headphone_mix.set", json!({"value": v}))),
        Action::FxEnable { deck: d, slot } => {
            press("fx.slot.enable", json!({"target": deck(d), "slot": slot + 1}))
        }
        Action::FxParam { deck: d, slot, index } => Some((
            "fx.slot.param.set",
            json!({"target": deck(d), "slot": slot + 1, "index": index.min(1) + 1, "value": v}),
        )),
        Action::FxMix { deck: d, slot } => {
            Some(("fx.slot.mix.set", json!({"target": deck(d), "slot": slot + 1, "value": v})))
        }
        Action::FxNext { deck: d, slot } => {
            press("fx.slot.next", json!({"target": deck(d), "slot": slot + 1}))
        }
        Action::SamplerPad { index } => press("sampler.pad.trigger", json!({"pad": index + 1})),
        Action::SamplerStop { index } => press("sampler.pad.stop", json!({"pad": index + 1})),
        Action::SamplerVolume => Some(("sampler.volume.set", json!({"value": v}))),
        Action::LoadTrack { deck: d } => press("deck.load.selected", json!({"deck": deck(d)})),
        Action::BrowseScroll => {
            let delta = if ev.relative && ev.value.is_finite() { ev.value.round() as i64 } else { 0 };
            (delta != 0).then(|| ("library.browse", json!({"delta": delta.clamp(-100_000, 100_000)})))
        }
        Action::BrowseUp => press("library.browse", json!({"delta": -1})),
        Action::BrowseDown => press("library.browse", json!({"delta": 1})),
        Action::Record => press("record.toggle", json!({})),
        Action::Broadcast => press("broadcast.toggle", json!({})),
        Action::Automix => press("automix.toggle", json!({})),
        Action::AutomixSkip => press("automix.skip", json!({})),
        Action::DvsMode { deck: d } => press("deck.dvs_mode.cycle", json!({"deck": deck(d)})),
        Action::DvsModeSet { deck: d, mode } => {
            let mode = crate::dvs::MODE_IDS.get(mode).copied().unwrap_or("internal");
            press("deck.dvs_mode.set", json!({"deck": deck(d), "mode": mode}))
        }
        // ---- stems ----
        Action::StemGain { deck: d, stem } => {
            let stem = stem_id(stem);
            if ev.relative {
                let delta =
                    if ev.value.is_finite() { (f64::from(ev.value) * 0.02).clamp(-1.0, 1.0) } else { 0.0 };
                Some(("deck.stem.gain", json!({"deck": deck(d), "stem": stem, "delta": delta})))
            } else {
                Some(("deck.stem.gain", json!({"deck": deck(d), "stem": stem, "value": v})))
            }
        }
        Action::StemMute { deck: d, stem } => {
            press("deck.stem.mute", json!({"deck": deck(d), "stem": stem_id(stem)}))
        }
        Action::StemSolo { deck: d, stem } => {
            press("deck.stem.solo", json!({"deck": deck(d), "stem": stem_id(stem)}))
        }
        Action::StemAcapella { deck: d } => press("deck.stem.acapella", json!({"deck": deck(d)})),
        Action::StemInstrumental { deck: d } => press("deck.stem.instrumental", json!({"deck": deck(d)})),
        // Video decks.
        Action::VideoCrossfader => Some(("video.fader.set", json!({"value": v}))),
        Action::VideoTransition => press("video.transition.next", json!({})),
        Action::VideoOutput => press("video.output.show", json!({})),
        Action::VideoLink => press("video.link", json!({})),
        Action::Shift | Action::None => None,
    }
}

fn stem_id(i: usize) -> &'static str {
    crate::stems::STEM_IDS.get(i).copied().unwrap_or("other")
}

fn eq(d: usize, band: &str, v: f64) -> Option<(&'static str, Value)> {
    let db = f64::from(knob_to_eq(v as f32))
        .clamp(f64::from(djcraft_dsp::eq::KILL_DB), f64::from(djcraft_dsp::eq::MAX_BOOST_DB));
    Some(("mixer.channel.eq.set", json!({"deck": deck(d), "band": band, "db": db})))
}

/// Run a controller event through the registry. Errors (a deck number the mapping got wrong, a
/// disabled command) are returned for logging; they never panic.
pub fn handle(s: &mut Session, ev: &ControlEvent) -> Result<(), crate::CommandError> {
    match translate(ev) {
        Some((id, params)) => crate::commands::execute(s, id, &params).map(|_| ()),
        None => Ok(()),
    }
}
