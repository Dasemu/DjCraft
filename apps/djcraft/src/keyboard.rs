//! Keyboard shortcuts. See docs/KEYBOARD.md.

use crate::app::DjCraftApp;
use djcraft_midi::{Action, ControlEvent};
use egui::Key;
use serde_json::json;

fn ev(action: Action, pressed: bool) -> ControlEvent {
    ControlEvent { action, value: if pressed { 1.0 } else { 0.0 }, relative: false, pressed, shift: false }
}

/// Deck-specific bindings: (key, action builder). Deck A uses the left hand side of
/// the keyboard, deck B the right.
fn deck_bindings(deck: usize) -> Vec<(Key, Action)> {
    if deck == 0 {
        vec![
            (Key::Q, Action::Play { deck }),
            (Key::W, Action::Cue { deck }),
            (Key::E, Action::Sync { deck }),
            (Key::R, Action::KeyLock { deck }),
            (Key::T, Action::LoopIn { deck }),
            (Key::Y, Action::LoopOut { deck }),
            (Key::U, Action::Reloop { deck }),
            (Key::Num1, Action::HotCue { deck, index: 0 }),
            (Key::Num2, Action::HotCue { deck, index: 1 }),
            (Key::Num3, Action::HotCue { deck, index: 2 }),
            (Key::Num4, Action::HotCue { deck, index: 3 }),
            (Key::Z, Action::BeatJump { deck, beats: -4 }),
            (Key::X, Action::BeatJump { deck, beats: 4 }),
            (Key::C, Action::LoopHalve { deck }),
            (Key::V, Action::LoopDouble { deck }),
            (Key::F, Action::Pfl { deck }),
            (Key::G, Action::Slip { deck }),
        ]
    } else {
        vec![
            (Key::P, Action::Play { deck }),
            (Key::O, Action::Cue { deck }),
            (Key::I, Action::Sync { deck }),
            (Key::K, Action::KeyLock { deck }),
            (Key::H, Action::LoopIn { deck }),
            (Key::J, Action::LoopOut { deck }),
            (Key::L, Action::Reloop { deck }),
            (Key::Num7, Action::HotCue { deck, index: 0 }),
            (Key::Num8, Action::HotCue { deck, index: 1 }),
            (Key::Num9, Action::HotCue { deck, index: 2 }),
            (Key::Num0, Action::HotCue { deck, index: 3 }),
            (Key::N, Action::BeatJump { deck, beats: -4 }),
            (Key::M, Action::BeatJump { deck, beats: 4 }),
            (Key::Comma, Action::LoopHalve { deck }),
            (Key::Period, Action::LoopDouble { deck }),
            (Key::Semicolon, Action::Pfl { deck }),
            (Key::Slash, Action::Slip { deck }),
        ]
    }
}

pub fn handle(app: &mut DjCraftApp, ctx: &egui::Context) {
    // Don't steal keys from text fields.
    if ctx.wants_keyboard_input() {
        return;
    }
    let (pressed, released, mods) = ctx.input(|i| {
        let mut p = Vec::new();
        let mut r = Vec::new();
        for e in &i.events {
            if let egui::Event::Key { key, pressed, repeat, .. } = e {
                if *repeat {
                    continue;
                }
                if *pressed {
                    p.push(*key);
                } else {
                    r.push(*key);
                }
            }
        }
        (p, r, i.modifiers)
    });

    // Second deck keys map to deck B (or D when shift held in 4-deck mode).
    let right_deck = if mods.shift && app.visible_decks() == 4 { 3 } else { 1 };
    let left_deck = if mods.shift && app.visible_decks() == 4 { 2 } else { 0 };

    let deck_json = |d: usize| json!(d + 1);
    for key in pressed {
        // Global shortcuts.
        if mods.ctrl || mods.command {
            match key {
                Key::L => app.run("deck.load.selected", json!({"deck": 1})),
                Key::R => app.run("deck.load.selected", json!({"deck": 2})),
                Key::Comma => app.run("ui.settings.toggle", json!({})),
                Key::M => app.run("ui.midi.toggle", json!({})),
                Key::Enter => app.run("queue.add.selected", json!({})),
                Key::Q => app.run("app.quit", json!({})),
                _ => {}
            }
            continue;
        }
        let global = match key {
            Key::Space => Some(("deck.play", json!({"deck": deck_json(app.focused_deck)}))),
            Key::Tab => {
                let next = (app.focused_deck + 1) % app.visible_decks();
                Some(("deck.focus", json!({"deck": deck_json(next)})))
            }
            Key::Enter => Some(("deck.load.selected", json!({"deck": deck_json(app.focused_deck)}))),
            Key::ArrowUp => Some(("library.browse", json!({"delta": -1}))),
            Key::ArrowDown => Some(("library.browse", json!({"delta": 1}))),
            Key::PageUp => Some(("library.browse", json!({"delta": -10}))),
            Key::PageDown => Some(("library.browse", json!({"delta": 10}))),
            Key::ArrowLeft => Some((
                "mixer.crossfader.set",
                json!({"value": (app.mixer.crossfader - 0.05).clamp(0.0, 1.0)}),
            )),
            Key::ArrowRight => Some((
                "mixer.crossfader.set",
                json!({"value": (app.mixer.crossfader + 0.05).clamp(0.0, 1.0)}),
            )),
            Key::F11 => Some(("ui.fullscreen.toggle", json!({}))),
            Key::F1 => Some(("ui.shortcuts.toggle", json!({}))),
            Key::A => Some(("deck.bend", json!({"deck": deck_json(left_deck), "direction": -1}))),
            Key::S => Some(("deck.bend", json!({"deck": deck_json(left_deck), "direction": 1}))),
            Key::OpenBracket => Some(("deck.bend", json!({"deck": deck_json(right_deck), "direction": -1}))),
            Key::CloseBracket => Some(("deck.bend", json!({"deck": deck_json(right_deck), "direction": 1}))),
            Key::F5 => Some(("record.toggle", json!({}))),
            Key::Escape => Some(("library.search", json!({"text": ""}))),
            _ => None,
        };
        if let Some((id, params)) = global {
            app.run(id, params);
            continue;
        }
        for (k, a) in deck_bindings(0) {
            if k == key {
                let a = retarget(a, left_deck);
                app.handle_control(ev(a, true));
            }
        }
        for (k, a) in deck_bindings(1) {
            if k == key {
                let a = retarget(a, right_deck);
                app.handle_control(ev(a, true));
            }
        }
    }
    for key in released {
        match key {
            Key::A | Key::S => app.run("deck.bend", json!({"deck": deck_json(left_deck), "direction": 0})),
            Key::OpenBracket | Key::CloseBracket => {
                app.run("deck.bend", json!({"deck": deck_json(right_deck), "direction": 0}))
            }
            _ => {}
        }
        for (k, a) in deck_bindings(0) {
            if k == key && matches!(a, Action::Cue { .. } | Action::HotCue { .. }) {
                app.handle_control(ev(retarget(a, left_deck), false));
            }
        }
        for (k, a) in deck_bindings(1) {
            if k == key && matches!(a, Action::Cue { .. } | Action::HotCue { .. }) {
                app.handle_control(ev(retarget(a, right_deck), false));
            }
        }
    }
}

/// Re-point a deck action at another deck.
fn retarget(a: Action, deck: usize) -> Action {
    use Action::*;
    match a {
        Play { .. } => Play { deck },
        Cue { .. } => Cue { deck },
        Sync { .. } => Sync { deck },
        KeyLock { .. } => KeyLock { deck },
        LoopIn { .. } => LoopIn { deck },
        LoopOut { .. } => LoopOut { deck },
        Reloop { .. } => Reloop { deck },
        HotCue { index, .. } => HotCue { deck, index },
        BeatJump { beats, .. } => BeatJump { deck, beats },
        LoopHalve { .. } => LoopHalve { deck },
        LoopDouble { .. } => LoopDouble { deck },
        Pfl { .. } => Pfl { deck },
        Slip { .. } => Slip { deck },
        other => other,
    }
}
