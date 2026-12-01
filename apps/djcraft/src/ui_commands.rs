//! Registered commands that only the window has (dialogs, full screen, quit). They share the
//! registry machinery with the session's commands; [`crate::app::DjCraftApp::execute`] runs both.

use crate::app::DjCraftApp;
use djcraft_session::registry::{always, opt, CommandSpec, Effect, ParamType};
use serde_json::json;

const SHOW: djcraft_session::ParamSpec = opt("show", ParamType::Bool, "show or hide; leave out to toggle");

fn toggle(flag: &mut bool, show: Option<bool>) -> serde_json::Value {
    *flag = show.unwrap_or(!*flag);
    json!({"shown": *flag})
}

/// The window's commands.
pub static COMMANDS: &[CommandSpec<DjCraftApp>] = &[
    CommandSpec {
        id: "ui.settings.toggle",
        label: "Settings",
        help: "Show or hide the settings window.",
        params: &[SHOW],
        effect: Effect::Changes,
        enabled: always,
        run: |app, a| Ok(toggle(&mut app.show_settings, a.opt_bool("show"))),
    },
    CommandSpec {
        id: "ui.midi.toggle",
        label: "MIDI controllers",
        help: "Show or hide the MIDI window.",
        params: &[SHOW],
        effect: Effect::Changes,
        enabled: always,
        run: |app, a| Ok(toggle(&mut app.show_midi, a.opt_bool("show"))),
    },
    CommandSpec {
        id: "ui.shortcuts.toggle",
        label: "Keyboard shortcuts",
        help: "Show or hide the shortcut list.",
        params: &[SHOW],
        effect: Effect::Changes,
        enabled: always,
        run: |app, a| Ok(toggle(&mut app.show_shortcuts, a.opt_bool("show"))),
    },
    CommandSpec {
        id: "ui.about.toggle",
        label: "About",
        help: "Show or hide the About window.",
        params: &[SHOW],
        effect: Effect::Changes,
        enabled: always,
        run: |app, a| Ok(toggle(&mut app.show_about, a.opt_bool("show"))),
    },
    CommandSpec {
        id: "ui.fullscreen.toggle",
        label: "Full screen",
        help: "Enter or leave full screen.",
        params: &[opt("on", ParamType::Bool, "full screen on or off; leave out to toggle")],
        effect: Effect::Changes,
        enabled: always,
        run: |app, a| {
            app.fullscreen = a.opt_bool("on").unwrap_or(!app.fullscreen);
            app.viewport_cmds.push(egui::ViewportCommand::Fullscreen(app.fullscreen));
            Ok(json!({"fullscreen": app.fullscreen}))
        },
    },
    CommandSpec {
        id: "app.quit",
        label: "Quit",
        help: "Close DjCraft (cues and settings are saved).",
        params: &[],
        effect: Effect::Changes,
        enabled: always,
        run: |app, _| {
            app.viewport_cmds.push(egui::ViewportCommand::Close);
            Ok(json!({"ok": true}))
        },
    },
];
