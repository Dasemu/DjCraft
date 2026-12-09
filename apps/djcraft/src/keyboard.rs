//! Keyboard shortcuts. See docs/KEYBOARD.md.

use crate::app::DjCraftApp;
use crate::ui::a11y;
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

/// Keys a focused control uses itself (buttons: Space and Enter; sliders, knobs, rows: the
/// arrows, PageUp/PageDown, Home/End). Their global shortcuts apply only when no control has
/// keyboard focus (docs/KEYBOARD.md, "Focus and shortcuts").
fn used_by_focused_control(key: Key) -> bool {
    matches!(
        key,
        Key::Space
            | Key::Enter
            | Key::Tab
            | Key::ArrowUp
            | Key::ArrowDown
            | Key::ArrowLeft
            | Key::ArrowRight
            | Key::PageUp
            | Key::PageDown
            | Key::Home
            | Key::End
    )
}

/// Closes a window by its registered command (Escape).
fn close_window(app: &mut DjCraftApp, w: a11y::Window) {
    let hide = json!({"show": false});
    match w {
        a11y::Window::Settings => app.run("ui.settings.toggle", hide),
        a11y::Window::Midi => app.run("ui.midi.toggle", hide),
        a11y::Window::Shortcuts => app.run("ui.shortcuts.toggle", hide),
        a11y::Window::About => app.run("ui.about.toggle", hide),
        a11y::Window::VideoMixer => app.run("ui.video_mixer.toggle", hide),
        a11y::Window::VideoOutput => app.run("video.output.show", hide),
        // The smart playlist editor is window state with nothing to save: closing it cancels.
        a11y::Window::SmartPlaylist => app.browser_ui.smart.close_editor(),
        // Library folders: closing the confirmation does nothing.
        a11y::Window::LibraryFolders => app.browser_ui.folders.close_confirm(),
    }
}

pub fn handle(app: &mut DjCraftApp, ctx: &egui::Context) {
    // F6 / Shift+F6 move between regions from anywhere, a text field included.
    let f6 = ctx.input(|i| {
        i.events.iter().find_map(|e| match e {
            egui::Event::Key { key: Key::F6, pressed: true, repeat: false, modifiers, .. } => {
                Some(modifiers.shift)
            }
            _ => None,
        })
    });
    if let Some(backwards) = f6 {
        a11y::cycle_region(app, ctx, backwards);
    }
    // Don't steal keys from text fields.
    if a11y::editing_text(ctx) {
        return;
    }
    // Accessibility: a focused control keeps its own keys (see `used_by_focused_control`).
    // Escape: egui has already taken focus off the control that had it this frame.
    let control_focused = ctx.memory(|m| m.focused()).is_some();
    let had_focus = app.view.a11y.last_focus.is_some();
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
                // Layout: the interface scale.
                Key::Plus | Key::Equals => app.run("ui.scale.step", json!({"steps": 1})),
                Key::Minus => app.run("ui.scale.step", json!({"steps": -1})),
                Key::Num0 => app.run("ui.scale.step", json!({"reset": true})),
                _ => {}
            }
            continue;
        }
        match key {
            // F6 / Shift+F6: the next / previous region (deck, mixer, library); the deck there
            // becomes the focused deck.
            Key::F6 => continue, // handled above
            // Escape: closes the window focus is in (focus goes back to what opened it); with
            // no window and no focused control, clears the search.
            Key::Escape => {
                if let Some(w) = a11y::escape_target(app, ctx) {
                    close_window(app, w);
                } else if !had_focus {
                    app.run("library.search", json!({"text": ""}));
                }
                continue;
            }
            k if control_focused && used_by_focused_control(k) => continue,
            _ => {}
        }
        let global = match key {
            Key::Space => Some(("deck.play", json!({"deck": deck_json(app.focused_deck)}))),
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
