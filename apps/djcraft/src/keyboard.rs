//! Keyboard shortcuts. See docs/KEYBOARD.md.

use crate::app::DjCraftApp;
use djcraft_engine::Command;
use djcraft_midi::{Action, ControlEvent};
use egui::Key;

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

    for key in pressed {
        // Global shortcuts.
        if mods.ctrl || mods.command {
            match key {
                Key::L => app.load_selected_to_deck(0),
                Key::R => app.load_selected_to_deck(1),
                Key::Comma => app.show_settings = !app.show_settings,
                Key::M => app.show_midi = !app.show_midi,
                Key::Enter => app.queue_add_selected(),
                Key::Q => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                _ => {}
            }
            continue;
        }
        match key {
            Key::Space => {
                let d = app.focused_deck;
                app.send(Command::TogglePlay(d));
                continue;
            }
            Key::Tab => {
                app.focused_deck = (app.focused_deck + 1) % app.visible_decks();
                continue;
            }
            Key::Enter => {
                let d = app.focused_deck;
                app.load_selected_to_deck(d);
                continue;
            }
            Key::ArrowUp => {
                app.browse_move(-1);
                continue;
            }
            Key::ArrowDown => {
                app.browse_move(1);
                continue;
            }
            Key::PageUp => {
                app.browse_move(-10);
                continue;
            }
            Key::PageDown => {
                app.browse_move(10);
                continue;
            }
            Key::ArrowLeft => {
                let v = app.mixer.crossfader - 0.05;
                app.set_crossfader(v);
                continue;
            }
            Key::ArrowRight => {
                let v = app.mixer.crossfader + 0.05;
                app.set_crossfader(v);
                continue;
            }
            Key::F11 => {
                app.fullscreen = !app.fullscreen;
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(app.fullscreen));
                continue;
            }
            Key::F1 => {
                app.show_shortcuts = !app.show_shortcuts;
                continue;
            }
            Key::A => {
                app.set_bend(left_deck, -1);
                continue;
            }
            Key::S => {
                app.set_bend(left_deck, 1);
                continue;
            }
            Key::OpenBracket => {
                app.set_bend(right_deck, -1);
                continue;
            }
            Key::CloseBracket => {
                app.set_bend(right_deck, 1);
                continue;
            }
            Key::F5 => {
                app.toggle_recording();
                continue;
            }
            Key::Escape => {
                app.browser.query.text.clear();
                app.browser.dirty = true;
                continue;
            }
            _ => {}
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
            Key::A | Key::S => app.set_bend(left_deck, 0),
            Key::OpenBracket | Key::CloseBracket => app.set_bend(right_deck, 0),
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
