//! Controller actions run as registered commands.

use crate::session;
use djcraft_midi::{Action, ControlEvent};
use djcraft_session::{midi_bridge, FileAccess};

fn ev(action: Action, value: f32, pressed: bool, relative: bool) -> ControlEvent {
    ControlEvent { action, value, relative, pressed, shift: false }
}

/// One of every action, except those that start a recording or a stream.
fn all_actions() -> Vec<Action> {
    midi_bridge::all_actions()
        .into_iter()
        .filter(|a| !matches!(a, Action::Record | Action::Broadcast))
        .collect()
}

#[test]
fn every_controller_action_maps_to_a_command_that_accepts_its_parameters() {
    let mut s = session(FileAccess::Unconfined);
    for a in all_actions() {
        for (value, relative) in [(0.0, false), (1.0, false), (0.5, false), (3.0, true), (-3.0, true)] {
            let e = ev(a, value, true, relative);
            if let Some((id, params)) = midi_bridge::translate(&e) {
                assert!(djcraft_session::commands::find(id).is_some(), "{id}");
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
