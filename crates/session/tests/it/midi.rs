//! Controller actions run as registered commands.

use crate::session;
use djcraft_midi::{Action, ControlEvent};
use djcraft_session::{midi_bridge, FileAccess};

fn ev(action: Action, value: f32, pressed: bool, relative: bool) -> ControlEvent {
    ControlEvent { action, value, relative, pressed, shift: false }
}

/// One of every action, on deck B / slot 2 / index 3 where they take one.
fn all_actions() -> Vec<Action> {
    let (deck, slot, index) = (1, 1, 2);
    vec![
        Action::Play { deck },
        Action::Cue { deck },
        Action::CuePlay { deck },
        Action::Sync { deck },
        Action::Master { deck },
        Action::HotCue { deck, index },
        Action::DeleteHotCue { deck, index },
        Action::AutoLoop { deck, beats: 4.0 },
        Action::LoopIn { deck },
        Action::LoopOut { deck },
        Action::Reloop { deck },
        Action::LoopHalve { deck },
        Action::LoopDouble { deck },
        Action::BeatJump { deck, beats: -4 },
        Action::KeyLock { deck },
        Action::Slip { deck },
        Action::Quantize { deck },
        Action::Reverse { deck },
        Action::Tempo { deck },
        Action::TempoReset { deck },
        Action::BendUp { deck },
        Action::BendDown { deck },
        Action::Jog { deck },
        Action::JogTouch { deck },
        Action::Volume { deck },
        Action::Gain { deck },
        Action::EqLow { deck },
        Action::EqMid { deck },
        Action::EqHigh { deck },
        Action::Filter { deck },
        Action::Pfl { deck },
        Action::Crossfader,
        Action::MasterVolume,
        Action::HeadphoneVolume,
        Action::HeadphoneMix,
        Action::FxEnable { deck, slot },
        Action::FxParam { deck, slot, index: 1 },
        Action::FxMix { deck, slot },
        Action::FxNext { deck, slot },
        Action::SamplerPad { index },
        Action::SamplerStop { index },
        Action::SamplerVolume,
        Action::BrowseScroll,
        Action::BrowseUp,
        Action::BrowseDown,
        Action::Automix,
        Action::DvsMode { deck },
        Action::DvsModeSet { deck, mode: 2 },
        Action::PadMode { deck, mode: 1 },
        Action::PadModeNext { deck },
        Action::Pad { deck, index },
        Action::StemGain { deck, stem: 0 },
        Action::StemMute { deck, stem: 1 },
        Action::StemSolo { deck, stem: 3 },
        Action::StemAcapella { deck },
        Action::StemInstrumental { deck },
        Action::VideoCrossfader,
        Action::VideoTransition,
        Action::VideoOutput,
        Action::VideoLink,
    ]
}

#[test]
fn every_controller_action_maps_to_a_command_that_accepts_its_parameters() {
    let mut s = session(FileAccess::Unconfined);
    for a in all_actions() {
        for (value, relative) in [(0.0, false), (1.0, false), (0.5, false), (3.0, true), (-3.0, true)] {
            let e = ev(a, value, true, relative);
            if let Some((id, params)) = midi_bridge::translate(&e) {
                assert!(
                    djcraft_session::registry::find(djcraft_session::commands::COMMANDS, id).is_some(),
                    "{id}"
                );
                let out = djcraft_session::commands::execute(&mut s, id, &params);
                // Disabled is fine (automix.skip with automix off); bad parameters are not.
                assert!(
                    !matches!(out, Err(djcraft_session::CommandError::BadParams { .. })),
                    "{a:?} → {id} {params}: {out:?}"
                );
            }
        }
    }
}

#[test]
fn knobs_reach_the_session_state() {
    let mut s = session(FileAccess::Unconfined);
    midi_bridge::handle(&mut s, &ev(Action::Volume { deck: 2 }, 0.25, true, false)).unwrap();
    assert!((s.decks[2].volume - 0.25).abs() < 1e-6);
    midi_bridge::handle(&mut s, &ev(Action::EqLow { deck: 0 }, 0.0, true, false)).unwrap();
    assert!(s.decks[0].eq[0] < -50.0);
    // A controller value past the end stop is clamped, not refused.
    midi_bridge::handle(&mut s, &ev(Action::Crossfader, 1.3, true, false)).unwrap();
    assert!((s.mixer.crossfader - 1.0).abs() < 1e-6);
    // A deck the session does not have is an error, not a panic.
    assert!(midi_bridge::handle(&mut s, &ev(Action::Play { deck: 9 }, 1.0, true, false)).is_err());
    // Keylock toggles on press only.
    let before = s.decks[1].keylock;
    midi_bridge::handle(&mut s, &ev(Action::KeyLock { deck: 1 }, 1.0, true, false)).unwrap();
    midi_bridge::handle(&mut s, &ev(Action::KeyLock { deck: 1 }, 0.0, false, false)).unwrap();
    assert_ne!(s.decks[1].keylock, before);
}
