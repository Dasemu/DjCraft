//! Registered commands for the window's own state: the MIDI device, mapping and learn windows,
//! theme files, the video mixer window. They sit beside [`crate::ui_commands`]; both are run by
//! [`crate::app::DjCraftApp::execute`], and the panels use no other way to change this state.
//! Commands that name a file go through the session's file access, so the control channel's
//! roots apply to them too.

use crate::app::DjCraftApp;
use djcraft_i18n::en;
use djcraft_midi::{Action, OutputState};
use djcraft_session::registry::{always, opt, req, CommandSpec, Effect, ParamType};
use serde_json::{json, Value};

/// A controller action the MIDI learn window offers: its id, its label, whether it takes a
/// pad number (1–8) and how to build it from a deck and that number (both 0-based).
pub struct Learnable {
    pub id: &'static str,
    pub label: &'static str,
    pub indexed: bool,
    pub make: fn(usize, usize) -> Action,
}

const fn learnable(id: &'static str, label: &'static str, make: fn(usize, usize) -> Action) -> Learnable {
    Learnable { id, label, indexed: false, make }
}

const fn indexed(id: &'static str, label: &'static str, make: fn(usize, usize) -> Action) -> Learnable {
    Learnable { id, label, indexed: true, make }
}

/// Everything the MIDI learn window offers, in display order.
pub static LEARNABLES: &[Learnable] = &[
    learnable("play", "Play", |deck, _| Action::Play { deck }),
    learnable("cue", "Cue", |deck, _| Action::Cue { deck }),
    learnable("sync", "Sync", |deck, _| Action::Sync { deck }),
    learnable("keylock", "Key lock", |deck, _| Action::KeyLock { deck }),
    learnable("slip", "Slip", |deck, _| Action::Slip { deck }),
    learnable("loop_in", "Loop in", |deck, _| Action::LoopIn { deck }),
    learnable("loop_out", "Loop out", |deck, _| Action::LoopOut { deck }),
    learnable("reloop", "Reloop", |deck, _| Action::Reloop { deck }),
    learnable("loop_halve", "Loop ½", |deck, _| Action::LoopHalve { deck }),
    learnable("loop_double", "Loop ×2", |deck, _| Action::LoopDouble { deck }),
    learnable("auto_loop_4", "Auto loop 4", |deck, _| Action::AutoLoop { deck, beats: 4.0 }),
    learnable("beat_jump_back", "Beat jump −4", |deck, _| Action::BeatJump { deck, beats: -4 }),
    learnable("beat_jump_forward", "Beat jump +4", |deck, _| Action::BeatJump { deck, beats: 4 }),
    learnable("tempo", "Tempo fader", |deck, _| Action::Tempo { deck }),
    learnable("bend_down", "Bend −", |deck, _| Action::BendDown { deck }),
    learnable("bend_up", "Bend +", |deck, _| Action::BendUp { deck }),
    learnable("jog", "Jog", |deck, _| Action::Jog { deck }),
    learnable("jog_touch", "Jog touch", |deck, _| Action::JogTouch { deck }),
    learnable("volume", "Volume", |deck, _| Action::Volume { deck }),
    learnable("gain", "Gain", |deck, _| Action::Gain { deck }),
    learnable("eq_high", "EQ high", |deck, _| Action::EqHigh { deck }),
    learnable("eq_mid", "EQ mid", |deck, _| Action::EqMid { deck }),
    learnable("eq_low", "EQ low", |deck, _| Action::EqLow { deck }),
    learnable("filter", "Filter", |deck, _| Action::Filter { deck }),
    learnable("pfl", "PFL", |deck, _| Action::Pfl { deck }),
    learnable("load", "Load", |deck, _| Action::LoadTrack { deck }),
    learnable("fx1_on", "FX1 on", |deck, _| Action::FxEnable { deck, slot: 0 }),
    learnable("fx1_param1", "FX1 param 1", |deck, _| Action::FxParam { deck, slot: 0, index: 0 }),
    learnable("fx1_mix", "FX1 mix", |deck, _| Action::FxMix { deck, slot: 0 }),
    learnable("crossfader", "Crossfader", |_, _| Action::Crossfader),
    learnable("master_volume", "Master vol", |_, _| Action::MasterVolume),
    learnable("headphone_volume", "Phones vol", |_, _| Action::HeadphoneVolume),
    learnable("browse", "Browse", |_, _| Action::BrowseScroll),
    learnable("record", "Record", |_, _| Action::Record),
    learnable("broadcast", "Broadcast", |_, _| Action::Broadcast),
    learnable("dvs_mode", "DVS mode", |deck, _| Action::DvsMode { deck }),
    learnable("video_fader", "Video fader", |_, _| Action::VideoCrossfader),
    learnable("video_transition", "Video transition", |_, _| Action::VideoTransition),
    learnable("video_output", "Video output", |_, _| Action::VideoOutput),
    learnable("video_link", "Video link", |_, _| Action::VideoLink),
    learnable("video_overlay", "Video text overlay", |_, _| Action::VideoOverlay),
    learnable("shift", "Shift", |_, _| Action::Shift),
    indexed("hot_cue", "Hot cue", |deck, index| Action::HotCue { deck, index }),
    indexed("sampler_pad", "Pad", |_, index| Action::SamplerPad { index }),
];

/// The learnable action with this id.
pub fn learnable_by_id(id: &str) -> Option<&'static Learnable> {
    LEARNABLES.iter().find(|l| l.id == id)
}

/// The id a controller output state goes by in commands (its name in mapping files).
pub fn output_state_id(state: OutputState) -> String {
    serde_json::to_value(state).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()
}

fn output_state(id: &str) -> Result<OutputState, String> {
    OutputState::ALL.into_iter().find(|s| output_state_id(*s) == id).ok_or_else(|| {
        let ids: Vec<String> = OutputState::ALL.iter().map(|s| output_state_id(*s)).collect();
        en!(
            "unknown output state `{state}`; one of {states}",
            state = id.chars().take(40).collect::<String>(),
            states = ids.join(", ")
        )
    })
}

fn ok() -> Result<Value, String> {
    Ok(json!({"ok": true}))
}

const OUTPUT_MODES: [&str; 3] = ["auto", "off", "device"];

/// The window's commands for MIDI, theme files and the video mixer window.
pub static COMMANDS: &[CommandSpec<DjCraftApp>] = &[
    CommandSpec {
        id: "midi.device.set",
        label: "MIDI input device",
        help: "Connect the MIDI input whose name contains `name` (leave out to disconnect) and remember it.",
        params: &[opt("name", ParamType::Text, "device name; leave out for none")],
        effect: Effect::Changes,
        enabled: always,
        run: |app, a| {
            app.session.config.midi_device = a.opt_text("name").filter(|n| !n.is_empty()).map(str::to_string);
            app.session.save_config();
            app.connect_midi();
            Ok(json!({"connected": app.midi.conn.as_ref().map(|c| c.name.clone()), "error": app.midi.error}))
        },
    },
    CommandSpec {
        id: "midi.devices.refresh",
        label: "Refresh MIDI inputs",
        help: "Look for MIDI input devices again.",
        params: &[],
        effect: Effect::Query,
        enabled: always,
        run: |app, _| {
            app.midi.devices = djcraft_midi::list_inputs();
            Ok(json!({"devices": app.midi.devices}))
        },
    },
    CommandSpec {
        id: "midi.output_device.set",
        label: "MIDI output device",
        help: "Where controller feedback (LEDs) goes: `auto` (the output matching the input), `off`, or the output whose name contains `name`.",
        params: &[
            req("mode", ParamType::Choice(&OUTPUT_MODES), "auto, off or device"),
            opt("name", ParamType::Text, "device name, for mode device"),
        ],
        effect: Effect::Changes,
        enabled: always,
        run: |app, a| {
            app.session.config.midi_output_device = match a.text("mode")? {
                "off" => Some(String::new()),
                "device" => Some(
                    a.opt_text("name")
                        .filter(|n| !n.is_empty())
                        .ok_or(en!("mode device needs a `name`"))?
                        .to_string(),
                ),
                _ => None,
            };
            app.session.save_config();
            app.connect_midi_output();
            Ok(json!({"connected": app.midi.feedback.out.as_ref().map(|o| o.name.clone()), "error": app.midi.feedback.error}))
        },
    },
    CommandSpec {
        id: "midi.output_devices.refresh",
        label: "Refresh MIDI outputs",
        help: "Look for MIDI output devices again.",
        params: &[],
        effect: Effect::Query,
        enabled: always,
        run: |app, _| {
            app.midi.feedback.devices = djcraft_midi::list_outputs();
            Ok(json!({"devices": app.midi.feedback.devices}))
        },
    },
    CommandSpec {
        id: "midi.mapping.save",
        label: "Save MIDI mapping",
        help: "Save the controller mapping in the mappings folder and use it from now on.",
        params: &[],
        effect: Effect::Changes,
        enabled: always,
        run: |app, _| {
            app.save_midi_mapping();
            ok()
        },
    },
    CommandSpec {
        id: "midi.mapping.load",
        label: "Load MIDI mapping",
        help: "Use the controller mapping in a TOML file (see docs/MIDI.md) and remember it.",
        params: &[req("path", ParamType::Path, "mapping file")],
        effect: Effect::Files,
        enabled: always,
        run: |app, a| {
            let path = app.session.access.read(&a.path("path")?)?;
            djcraft_midi::Mapping::load(&path).map_err(|e| en!("mapping load failed: {e}", e = e))?;
            app.session.config.midi_mapping = Some(path);
            app.session.save_config();
            app.load_midi_mapping();
            Ok(json!({"name": app.midi.mapping.name, "controls": app.midi.mapping.controls.len()}))
        },
    },
    CommandSpec {
        id: "midi.mapping.export",
        label: "Export MIDI mapping",
        help: "Write the controller mapping in use to a TOML file.",
        params: &[req("path", ParamType::Path, "file to write")],
        effect: Effect::Files,
        enabled: always,
        run: |app, a| {
            let path = app.session.access.write(&a.path("path")?)?;
            app.midi.mapping.save(&path).map_err(|e| en!("mapping export failed: {e}", e = e))?;
            Ok(json!({"path": path.display().to_string()}))
        },
    },
    CommandSpec {
        id: "midi.mapping.reset",
        label: "Reset MIDI mapping",
        help: "Go back to the built-in controller mapping (not saved until midi.mapping.save).",
        params: &[],
        effect: Effect::Changes,
        enabled: always,
        run: |app, _| {
            app.midi.mapping = djcraft_midi::mapping::default_mapping();
            app.midi.dispatcher = djcraft_midi::Dispatcher::new(&app.midi.mapping);
            ok()
        },
    },
    CommandSpec {
        id: "midi.binding.remove",
        label: "Remove MIDI binding",
        help: "Remove control binding `index` (1 = the first) from the mapping.",
        params: &[req("index", ParamType::Int { min: 1, max: 100_000 }, "binding number")],
        effect: Effect::Changes,
        enabled: always,
        run: |app, a| {
            let i = a.index("index")?;
            if i >= app.midi.mapping.controls.len() {
                return Err(en!("the mapping has {n} bindings", n = app.midi.mapping.controls.len()));
            }
            app.midi.mapping.controls.remove(i);
            app.midi.dispatcher = djcraft_midi::Dispatcher::new(&app.midi.mapping);
            ok()
        },
    },
    CommandSpec {
        id: "midi.learn.deck",
        label: "MIDI learn deck",
        help: "Choose the deck that MIDI learn and output learn bind next.",
        params: &[req("deck", ParamType::Deck, "the deck")],
        effect: Effect::Changes,
        enabled: always,
        run: |app, a| {
            app.midi.learn_deck = a.deck("deck")?;
            ok()
        },
    },
    CommandSpec {
        id: "midi.learn",
        label: "MIDI learn",
        help: "Wait for a control on the MIDI device and bind it to an action (`action` is an id from the MIDI window: play, cue, hot_cue, …; hot_cue and sampler_pad take `index`).",
        params: &[
            req("action", ParamType::Text, "action id"),
            opt("deck", ParamType::Deck, "deck (the learn deck when left out)"),
            opt("index", ParamType::Int { min: 1, max: 8 }, "pad number, for hot_cue and sampler_pad"),
        ],
        effect: Effect::Changes,
        enabled: always,
        run: |app, a| {
            let id = a.text("action")?;
            let l = learnable_by_id(id).ok_or_else(|| {
                en!("unknown action `{action}`; the MIDI window lists them", action = id.chars().take(40).collect::<String>())
            })?;
            let deck = a.opt_deck("deck").unwrap_or(app.midi.learn_deck);
            let index = if l.indexed { a.opt_int("index").ok_or(en!("this action needs an `index`"))? as usize - 1 } else { 0 };
            app.midi.learn = Some((l.make)(deck, index));
            app.midi.feedback.learn = None;
            Ok(json!({"waiting": true}))
        },
    },
    CommandSpec {
        id: "midi.learn.cancel",
        label: "Cancel MIDI learn",
        help: "Stop waiting for a control (input or output learn).",
        params: &[],
        effect: Effect::Changes,
        enabled: always,
        run: |app, _| {
            app.midi.learn = None;
            app.midi.feedback.learn = None;
            ok()
        },
    },
    CommandSpec {
        id: "midi.output.learn",
        label: "Learn controller output",
        help: "Wait for a control on the MIDI device and bind a feedback state (LED) to it. `state` is a name from the mapping file format (playing, cue, hot_cue, …).",
        params: &[
            req("state", ParamType::Text, "output state"),
            opt("index", ParamType::Int { min: 1, max: 8 }, "pad or slot number, for states that need one"),
        ],
        effect: Effect::Changes,
        enabled: always,
        run: |app, a| {
            let state = output_state(a.text("state")?)?;
            if let Some(i) = a.opt_int("index") {
                app.midi.feedback.learn_index = i as usize;
            }
            app.midi.feedback.learn = Some(state);
            app.midi.learn = None;
            Ok(json!({"waiting": true}))
        },
    },
    CommandSpec {
        id: "midi.output.test",
        label: "LED test",
        help: "Light every mapped controller output for one second.",
        params: &[],
        effect: Effect::Changes,
        enabled: |app| {
            if app.midi.feedback.out.is_some() {
                Ok(())
            } else {
                Err(en!("no MIDI output is connected"))
            }
        },
        run: |app, _| {
            app.midi.feedback.start_test();
            ok()
        },
    },
    CommandSpec {
        id: "midi.outputs.clear",
        label: "Clear controller outputs",
        help: "Remove every feedback output from the mapping.",
        params: &[],
        effect: Effect::Changes,
        enabled: always,
        run: |app, _| {
            app.midi.mapping.outputs.clear();
            ok()
        },
    },
    CommandSpec {
        id: "ui.theme.export",
        label: "Export theme",
        help: "Write the selected theme, in full, as a TOML file to edit (see docs/THEMES.md).",
        params: &[req("path", ParamType::Path, "file to write")],
        effect: Effect::Files,
        enabled: always,
        run: |app, a| {
            let path = app.session.access.write(&a.path("path")?)?;
            app.themes.export_current(&path)?;
            app.set_status(en!("Theme exported to {path}", path = path.display()));
            Ok(json!({"path": path.display().to_string()}))
        },
    },
    CommandSpec {
        id: "ui.theme.open_folder",
        label: "Open themes folder",
        help: "Open the folder of theme files in the system's file manager.",
        params: &[],
        effect: Effect::Changes,
        enabled: always,
        run: |app, _| {
            app.themes.open_folder()?;
            let dir = app.themes.dir().display().to_string();
            app.set_status(en!("Themes folder: {dir}", dir = dir));
            Ok(json!({"folder": dir}))
        },
    },
    CommandSpec {
        id: "ui.video_output.geometry",
        label: "Remember video output window",
        help: "Remember where the video output window is and how big (a window event, saved when the window closes or settings are next saved).",
        params: &[
            req("x", ParamType::Number { min: -100_000.0, max: 100_000.0 }, "left edge"),
            req("y", ParamType::Number { min: -100_000.0, max: 100_000.0 }, "top edge"),
            req("width", ParamType::Number { min: 1.0, max: 100_000.0 }, "width"),
            req("height", ParamType::Number { min: 1.0, max: 100_000.0 }, "height"),
            opt("monitor_width", ParamType::Number { min: 1.0, max: 100_000.0 }, "width of the screen the window is on"),
            opt("monitor_height", ParamType::Number { min: 1.0, max: 100_000.0 }, "height of the screen the window is on"),
        ],
        effect: Effect::Changes,
        enabled: always,
        run: |app, a| {
            let (x, y) = (a.number("x")? as f32, a.number("y")? as f32);
            let (w, h) = (a.number("width")? as f32, a.number("height")? as f32);
            app.session.config.video.output_pos = Some([x, y]);
            app.session.config.video.output_size = Some([w, h]);
            if let (Some(mw), Some(mh)) = (a.opt_number("monitor_width"), a.opt_number("monitor_height")) {
                app.session.video.fx.output_monitor = Some([mw as f32, mh as f32]);
            }
            ok()
        },
    },
    // Accessibility: the window's accessibility tree (rule 21; docs/ACCESSIBILITY.md).
    CommandSpec {
        id: "ui.accessibility_tree",
        label: "Accessibility tree",
        help: "The window's accessibility tree, as screen readers get it: each node's role, name, value, states (pressed, checked, disabled, expanded, selected, live), whether it is editable, adjustable and focusable, and its bounds in points. `flat` lists the nodes without nesting; `focusable` keeps only the nodes that take keyboard focus (and implies `flat`).",
        params: &[
            opt("flat", ParamType::Bool, "a list of nodes instead of a tree"),
            opt("focusable", ParamType::Bool, "only the nodes that take focus"),
        ],
        effect: Effect::Query,
        enabled: always,
        run: |app, a| {
            let tree = crate::a11y_tree::capture(app)?;
            let focusable = a.opt_bool("focusable").unwrap_or(false);
            if !focusable && !a.opt_bool("flat").unwrap_or(false) {
                return Ok(tree);
            }
            let nodes: Vec<Value> = crate::a11y_tree::flatten(&tree)
                .into_iter()
                .filter(|n| !focusable || n["focusable"] == json!(true))
                .collect();
            Ok(json!({"focus": tree["focus"], "nodes": nodes}))
        },
    },
    CommandSpec {
        id: "ui.video_mixer.toggle",
        label: "Video mixer window",
        help: "Show or hide the video mixer window.",
        params: &[opt("show", ParamType::Bool, "show or hide; leave out to toggle")],
        effect: Effect::Changes,
        enabled: always,
        run: |app, a| {
            app.video.show_mixer = a.opt_bool("show").unwrap_or(!app.video.show_mixer);
            Ok(json!({"shown": app.video.show_mixer}))
        },
    },
];
