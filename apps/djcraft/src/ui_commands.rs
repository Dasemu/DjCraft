//! Registered commands that only the window has (dialogs, full screen, quit). They share the
//! registry machinery with the session's commands; [`crate::app::DjCraftApp::execute`] runs both.

use crate::app::DjCraftApp;
use djcraft_i18n::en;
use djcraft_session::registry::{always, opt, req, CommandSpec, Effect, ParamType};
use serde_json::json;

const SHOW: djcraft_session::ParamSpec = opt("show", ParamType::Bool, "show or hide; leave out to toggle");

fn toggle(flag: &mut bool, show: Option<bool>) -> serde_json::Value {
    *flag = show.unwrap_or(!*flag);
    json!({"shown": *flag})
}

/// Every window command: these and the MIDI, theme-file and video window commands of
/// [`crate::window_commands`].
pub fn all() -> impl Iterator<Item = &'static CommandSpec<DjCraftApp>> {
    COMMANDS
        .iter()
        .chain(crate::window_commands::COMMANDS.iter())
        .chain(crate::layout_commands::COMMANDS.iter()) // Layout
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
    // Themes (see themes.rs).
    CommandSpec {
        id: "ui.theme.list",
        label: "List themes",
        help: "The available colour themes (built-in and user files) and the selected one.",
        params: &[],
        effect: Effect::Query,
        enabled: always,
        run: |app, _| {
            let themes: Vec<_> = app
                .themes
                .entries()
                .iter()
                .map(|e| json!({"id": e.id, "name": e.name, "user_file": e.user}))
                .collect();
            Ok(json!({"selected": app.themes.selected_id(), "themes": themes}))
        },
    },
    CommandSpec {
        id: "ui.theme.set",
        label: "Set theme",
        help: "Select a colour theme by id (`dark`, `club`, `light`, `colour-blind`, or `user:<file name>`) and save the choice.",
        params: &[req("id", ParamType::Text, "theme id from ui.theme.list")],
        effect: Effect::Changes,
        enabled: always,
        run: |app, a| {
            let id = a.opt_text("id").unwrap_or_default().to_string();
            if !app.themes.select(&id) {
                return Err(en!("no theme `{id}`; see ui.theme.list", id = id));
            }
            app.session.config.theme = id.clone();
            app.session.save_config();
            Ok(json!({"selected": id}))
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
