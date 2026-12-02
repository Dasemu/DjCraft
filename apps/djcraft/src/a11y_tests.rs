//! Accessibility of the window, read from its AccessKit tree (AGENTS.md rule 21,
//! docs/ACCESSIBILITY.md): every focusable node has a role and a name, names tell the decks
//! apart, Tab visits every control in order and comes back, Escape closes each window and gives
//! focus back, and changes made away from focus reach the live region.

use crate::a11y_tree::{flatten, to_json};
use crate::app::DjCraftApp;
use crate::CliArgs;
use djcraft_session::{AudioMode, LibraryLocation, Session, SessionOptions};
use egui::{Event, Key, Modifiers};
use serde_json::{json, Value};

/// The app on a silent, in-memory session, and the context its frames run in.
pub(crate) struct Rig {
    _tmp: tempfile::TempDir,
    pub app: DjCraftApp,
    pub ctx: egui::Context,
    /// The last frame's tree.
    pub tree: Value,
    /// The window size in screen points before the interface scale (layout tests change it).
    pub size: egui::Vec2,
}

pub(crate) fn rig(decks: usize) -> Rig {
    let tmp = tempfile::tempdir().expect("temp dir");
    let mut opts = SessionOptions::headless(LibraryLocation::Memory, djcraft_session::FileAccess::Unconfined);
    opts.audio = AudioMode::Silent;
    opts.paths =
        djcraft_session::Paths { config_dir: tmp.path().join("config"), data_dir: tmp.path().join("data") };
    let session = Session::open(opts).expect("session");
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut app = DjCraftApp::build(&ctx, session, CliArgs::default());
    app.run("settings.set", json!({"key": "decks", "value": decks}));
    let mut rig = Rig { _tmp: tmp, app, ctx, tree: Value::Null, size: egui::vec2(1600.0, 1000.0) };
    // Windows and the deferred decks area settle in a few frames.
    for _ in 0..3 {
        rig.frame(vec![]);
    }
    rig
}

pub(crate) fn key(key: Key, pressed: bool, modifiers: Modifiers) -> Event {
    Event::Key { key, physical_key: None, pressed, repeat: false, modifiers }
}

impl Rig {
    /// One frame of the window with `events`, as eframe runs it: shortcuts, then the panels.
    pub fn frame(&mut self, events: Vec<Event>) -> Value {
        // egui reads held modifiers from the input, not from each key event.
        let modifiers = events
            .iter()
            .find_map(|e| match e {
                Event::Key { modifiers, .. } => Some(*modifiers),
                _ => None,
            })
            .unwrap_or_default();
        let input = egui::RawInput {
            // eframe gives egui the window in points, after the zoom (the interface scale).
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                self.size / self.ctx.zoom_factor(),
            )),
            events,
            modifiers,
            ..Default::default()
        };
        let app = &mut self.app;
        let out = self.ctx.run(input, |ctx| {
            crate::keyboard::handle(app, ctx);
            crate::ui::draw(app, ctx);
        });
        let update = out.platform_output.accesskit_update.expect("AccessKit is on");
        self.tree = to_json(&update);
        self.tree.clone()
    }

    /// Presses and releases `k`, then lets the next frame settle focus.
    pub fn press(&mut self, k: Key, modifiers: Modifiers) -> Value {
        self.frame(vec![key(k, true, modifiers), key(k, false, modifiers)]);
        self.frame(vec![])
    }

    pub fn nodes(&self) -> Vec<Value> {
        flatten(&self.tree)
    }

    pub fn focused(&self) -> Option<Value> {
        self.nodes().into_iter().find(|n| n["focused"] == json!(true) && n["role"] != json!("Window"))
    }

    pub fn find(&self, name_starts: &str) -> Option<Value> {
        self.nodes().into_iter().find(|n| n["name"].as_str().is_some_and(|s| s.starts_with(name_starts)))
    }

    /// Focuses the node whose name starts with `name`, as a screen reader's focus action does.
    pub fn focus(&mut self, name: &str) {
        let id = self.find(name).and_then(|n| n["id"].as_u64()).unwrap_or_else(|| panic!("no node {name}"));
        self.frame(vec![Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
            action: egui::accesskit::Action::Focus,
            target: egui::accesskit::NodeId(id),
            data: None,
        })]);
        self.frame(vec![]);
    }
}

fn focusable(nodes: &[Value]) -> Vec<&Value> {
    nodes.iter().filter(|n| n["focusable"] == json!(true)).collect()
}

fn name_of(n: &Value) -> String {
    n["name"].as_str().unwrap_or_default().to_string()
}

#[test]
fn every_focusable_control_has_a_role_and_a_name_that_tells_the_decks_apart() {
    for decks in [2, 4] {
        let r = rig(decks);
        let nodes = r.nodes();
        let focusable = focusable(&nodes);
        assert!(focusable.len() > 50, "{decks} decks: the window has its controls ({})", focusable.len());
        let unnamed: Vec<String> = focusable
            .iter()
            .filter(|n| n["role"] == json!("Unknown") || name_of(n).trim().is_empty())
            .map(|n| format!("{} at {}", n["role"], n["bounds"]))
            .collect();
        assert!(unnamed.is_empty(), "{decks} decks: controls without a role or a name: {unnamed:?}");
        let mut seen = std::collections::BTreeMap::new();
        for n in &focusable {
            *seen.entry(name_of(n)).or_insert(0) += 1;
        }
        let repeated: Vec<_> = seen.iter().filter(|(_, c)| **c > 1).collect();
        assert!(repeated.is_empty(), "{decks} decks: names that do not tell controls apart: {repeated:?}");
        // Each visible deck's own controls say which deck they are on.
        for d in 0..decks {
            let letter = crate::app::deck_letter(d);
            let own = focusable.iter().filter(|n| name_of(n).contains(&format!("deck {letter}"))).count();
            assert!(own > 20, "{decks} decks: deck {letter} has {own} named controls");
        }
    }
}

#[test]
fn sliders_knobs_and_meters_publish_their_value_and_range() {
    let r = rig(2);
    let nodes = r.nodes();
    let sliders: Vec<&Value> = nodes.iter().filter(|n| n["role"] == json!("Slider")).collect();
    assert!(sliders.len() > 20);
    for s in &sliders {
        assert!(s["value"].as_str().is_some_and(|v| !v.is_empty()), "slider without a value text: {s}");
        assert_eq!(s["adjustable"], json!(true), "{s}");
        let num = &s["numeric"];
        let (v, min, max) = (num["value"].as_f64(), num["min"].as_f64(), num["max"].as_f64());
        assert!(matches!((v, min, max), (Some(v), Some(lo), Some(hi)) if lo <= v && v <= hi), "{s}");
    }
    let meters: Vec<&Value> = nodes.iter().filter(|n| n["role"] == json!("Meter")).collect();
    assert!(meters.len() >= 3, "the master and channel meters: {}", meters.len());
    assert!(meters.iter().all(|m| !name_of(m).is_empty() && m["value"].is_string()));
}

#[test]
fn tab_visits_every_control_once_in_visual_order_and_comes_back() {
    for decks in [2, 4] {
        let mut r = rig(decks);
        let expected = focusable(&r.nodes()).len();
        let mut order: Vec<(u64, String)> = Vec::new();
        for _ in 0..expected + 3 {
            r.press(Key::Tab, Modifiers::NONE);
            let Some(f) = r.focused() else { continue };
            let id = f["id"].as_u64().unwrap_or_default();
            if order.first().is_some_and(|(first, _)| *first == id) {
                break;
            }
            assert!(!order.iter().any(|(seen, _)| *seen == id), "{decks} decks: Tab came back early to {f}");
            order.push((id, name_of(&f)));
        }
        assert_eq!(order.len(), expected, "{decks} decks: Tab reaches every focusable control");
        let first = |needle: &str| {
            order
                .iter()
                .position(|(_, n)| n.contains(needle))
                .unwrap_or_else(|| panic!("{needle} not reached"))
        };
        // Top bar, deck A (and C), mixer, deck B (and D), library: the visual order.
        assert!(first("master volume") < first("Deck A waveform"));
        assert!(first("Deck A waveform") < first("Crossfader"));
        assert!(first("Crossfader") < first("Deck B waveform"));
        assert!(first("Deck B waveform") < first("Search title"));
        if decks == 4 {
            assert!(first("Deck A waveform") < first("Deck C waveform"));
            assert!(first("Deck C waveform") < first("Crossfader"));
            assert!(first("Deck B waveform") < first("Deck D waveform"));
        }
    }
}

#[test]
fn f6_moves_between_regions_and_the_focused_deck_follows() {
    let mut r = rig(4);
    let mut visited = Vec::new();
    for _ in 0..7 {
        r.press(Key::F6, Modifiers::NONE);
        let f = r.focused().expect("F6 puts focus on a control");
        visited.push((name_of(&f), r.app.focused_deck));
    }
    let names: Vec<&str> = visited.iter().map(|(n, _)| n.as_str()).collect();
    let at = |needle: &str| names.iter().position(|n| n.contains(needle)).unwrap_or(usize::MAX);
    assert!(at("Deck A waveform") < at("Deck C waveform"), "{names:?}");
    assert!(at("Deck C waveform") < at("Gain, deck"), "{names:?}");
    assert!(at("Gain, deck") < at("Deck B waveform"), "{names:?}");
    assert!(at("Deck D waveform") < at("Search title"), "{names:?}");
    for (name, deck) in &visited {
        for d in 0..4 {
            if name.contains(&format!("Deck {} waveform", crate::app::deck_letter(d))) {
                assert_eq!(*deck, d, "the deck focus follows the region");
            }
        }
    }
    // Shift+F6 goes back.
    let before = r.focused().map(|f| name_of(&f));
    r.press(Key::F6, Modifiers::SHIFT);
    assert_ne!(r.focused().map(|f| name_of(&f)), before);
}

/// A window: its name, how to open it, and whether it is open.
type WindowCase = (&'static str, fn(&mut Rig), fn(&DjCraftApp) -> bool);

/// The windows Escape closes.
fn windows() -> Vec<WindowCase> {
    vec![
        ("Settings", |r| r.app.run("ui.settings.toggle", json!({"show": true})), |a| a.show_settings),
        ("MIDI", |r| r.app.run("ui.midi.toggle", json!({"show": true})), |a| a.show_midi),
        (
            "Keyboard shortcuts",
            |r| r.app.run("ui.shortcuts.toggle", json!({"show": true})),
            |a| a.show_shortcuts,
        ),
        ("About", |r| r.app.run("ui.about.toggle", json!({"show": true})), |a| a.show_about),
        (
            "Video mixer",
            |r| r.app.run("ui.video_mixer.toggle", json!({"show": true})),
            |a| a.video.show_mixer,
        ),
        (
            // Library folders: the confirmation before missing tracks are deleted.
            "Remove missing tracks",
            |r| {
                {
                    let mut lib = r.app.session.library.lock();
                    let (id, _) = lib
                        .upsert_track(std::path::Path::new("gone.wav"), &Default::default(), 1, 1)
                        .expect("track");
                    lib.set_missing(id, true).expect("mark missing");
                }
                r.app.run("library.tab", json!({"tab": "folders"}));
                r.app.refresh_browser();
                r.frame(vec![]);
                let id = r.find("Remove missing tracks").and_then(|n| n["id"].as_u64()).expect("the button");
                r.frame(vec![Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
                    action: egui::accesskit::Action::Click,
                    target: egui::accesskit::NodeId(id),
                    data: None,
                })]);
            },
            |a| a.browser_ui.folders.is_confirming(),
        ),
        (
            "Smart playlist",
            |r| {
                let id = r.find("⚡").and_then(|n| n["id"].as_u64()).expect("the new smart playlist button");
                r.frame(vec![Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
                    action: egui::accesskit::Action::Click,
                    target: egui::accesskit::NodeId(id),
                    data: None,
                })]);
            },
            |a| !a.view.a11y.open_windows().is_empty(),
        ),
    ]
}

#[test]
fn each_window_takes_focus_when_it_opens_and_escape_closes_it_and_gives_focus_back() {
    for (what, open, is_open) in windows() {
        let mut r = rig(2);
        r.focus("Settings");
        let opener = r.focused().map(|f| f["id"].clone());
        assert!(opener.is_some(), "{what}: the opener has focus first");
        open(&mut r);
        for _ in 0..3 {
            r.frame(vec![]);
        }
        assert!(is_open(&r.app), "{what} opened");
        let inside = r.focused().map(|f| f["id"].clone());
        assert!(inside.is_some() && inside != opener, "{what}: focus moved into the window");
        r.press(Key::Escape, Modifiers::NONE);
        r.frame(vec![]);
        assert!(!is_open(&r.app), "{what}: Escape closed it");
        assert_eq!(r.focused().map(|f| f["id"].clone()), opener, "{what}: focus is back on the opener");
    }
}

#[test]
fn focused_sliders_move_by_keyboard_through_their_commands() {
    let mut r = rig(2);
    r.focus("Crossfader");
    let start = r.app.mixer.crossfader;
    r.press(Key::ArrowRight, Modifiers::NONE);
    assert!(r.app.mixer.crossfader > start, "Right moves the crossfader towards B");
    let one = r.app.mixer.crossfader - start;
    r.press(Key::ArrowLeft, Modifiers::SHIFT);
    assert!(r.app.mixer.crossfader > start && r.app.mixer.crossfader < start + one, "Shift is a finer step");
    r.press(Key::Home, Modifiers::NONE);
    assert!(r.app.mixer.crossfader <= 0.0, "Home: all the way to A");
    r.press(Key::Delete, Modifiers::NONE);
    assert!((r.app.mixer.crossfader - start).abs() < 1e-6, "Delete resets, as a double-click does");
    // Focus stays on the slider: the arrows did not move it.
    assert!(r.focused().is_some_and(|f| name_of(&f) == "Crossfader"));

    r.focus("Tempo, deck A");
    r.press(Key::ArrowUp, Modifiers::NONE);
    assert!(r.app.decks[0].tempo_slider > 0.0, "Up raises the tempo");
    r.press(Key::PageDown, Modifiers::NONE);
    assert!(r.app.decks[0].tempo_slider < 0.0, "PageDown is a bigger step down");

    r.focus("Volume, deck B");
    let v = r.app.decks[1].volume;
    r.press(Key::ArrowDown, Modifiers::NONE);
    assert!(r.app.decks[1].volume < v);
    assert!(r.app.decks[0].volume >= v, "only deck B's fader moved");

    r.focus("Hi: high EQ, deck A");
    r.press(Key::PageUp, Modifiers::NONE);
    assert!(r.app.decks[0].eq[2] > 0.0, "PageUp boosts the high band");
}

#[test]
fn shortcuts_leave_text_fields_and_a_focused_controls_keys_alone() {
    let mut r = rig(2);
    // No focus: the arrows are the crossfader shortcut.
    let start = r.app.mixer.crossfader;
    r.press(Key::ArrowRight, Modifiers::NONE);
    assert!(r.app.mixer.crossfader > start);
    let moved = r.app.mixer.crossfader;
    // A focused button keeps the arrows (they move focus); letter shortcuts still work.
    r.focus("Settings");
    r.press(Key::ArrowRight, Modifiers::NONE);
    assert_eq!(r.app.mixer.crossfader, moved, "the arrows belong to the focused control");
    r.focus("Settings");
    let lock = r.app.decks[0].keylock;
    r.press(Key::R, Modifiers::NONE);
    assert_ne!(r.app.decks[0].keylock, lock, "R (deck A key lock) works while a button has focus");
    // A text field being edited gets every key.
    r.focus("Search title");
    let lock = r.app.decks[0].keylock;
    r.frame(vec![
        key(Key::R, true, Modifiers::NONE),
        Event::Text("r".into()),
        key(Key::R, false, Modifiers::NONE),
    ]);
    r.frame(vec![]);
    assert_eq!(r.app.decks[0].keylock, lock, "typing r in the search field is not a shortcut");
    assert_eq!(r.app.browser.query.text, "r", "the letter went into the search");
}

#[test]
fn a_change_made_away_from_focus_is_announced_in_the_polite_live_region() {
    let mut r = rig(2);
    let live = |r: &Rig| {
        r.nodes()
            .into_iter()
            .find(|n| n["states"]["live"] == json!("polite"))
            .expect("the window has a polite live region")
    };
    assert_eq!(live(&r)["value"], json!(""), "nothing is said at start");
    // A command's error goes to the status line (here from a shortcut with nothing to load).
    r.press(Key::L, Modifiers::CTRL);
    let said = live(&r)["value"].as_str().unwrap_or_default().to_string();
    assert!(!said.is_empty(), "the failure is announced");
    assert!(
        said.contains(&super::ui::status_text(&r.app.status)),
        "it says what the status line says: {said}"
    );
    // Values that change every frame are not announced: a few frames with nothing new say nothing new.
    let count = r.app.view.a11y.announcer.count;
    for _ in 0..5 {
        r.frame(vec![]);
    }
    assert_eq!(r.app.view.a11y.announcer.count, count);
}

#[test]
fn track_rows_are_table_rows_with_named_cells_and_the_keyboard_moves_the_selection() {
    let mut r = rig(2);
    for name in ["alpha", "beta", "gamma"] {
        let path = std::path::PathBuf::from(format!("{name}.wav"));
        r.app.session.library.lock().upsert_track(&path, &Default::default(), 1, 1).expect("track");
    }
    r.app.refresh_browser();
    for _ in 0..3 {
        r.frame(vec![]);
    }
    let nodes = r.nodes();
    let rows: Vec<&Value> = nodes.iter().filter(|n| n["role"] == json!("Row")).collect();
    assert_eq!(rows.len(), 3, "one row per track");
    let cells: Vec<&Value> = nodes.iter().filter(|n| n["role"] == json!("Cell")).collect();
    assert!(
        cells.iter().any(|c| name_of(c).starts_with(djcraft_i18n::tr("Title"))),
        "cells say their column"
    );
    let headers: Vec<&Value> = nodes.iter().filter(|n| n["role"] == json!("ColumnHeader")).collect();
    assert!(headers.iter().any(|h| h["states"]["sort"].is_string()), "the sorted column says so");
    assert!(nodes.iter().any(|n| n["role"] == json!("Table")));

    let first = name_of(rows[0]);
    r.focus(&first);
    r.press(Key::ArrowDown, Modifiers::NONE);
    r.frame(vec![]);
    assert_eq!(r.app.browser.selected, Some(1), "Down selects the next row");
    let f = r.focused().expect("a row has focus");
    assert_eq!(f["role"], json!("Row"));
    assert_eq!(f["states"]["selected"], json!(true), "focus moved with the selection");
}

/// Library folders: an empty library offers its first step, a missing track says so in its row's
/// name (not by colour alone), and the Folders tab names each folder with its counts and status.
#[test]
fn an_empty_library_a_missing_track_and_the_folders_tab_are_named() {
    let mut r = rig(2);
    let add =
        r.find(djcraft_i18n::tr("Add a music folder")).expect("the empty library offers to add a folder");
    assert_eq!(add["focusable"], json!(true), "keyboard reachable");

    let root = std::path::PathBuf::from("music");
    {
        let mut lib = r.app.session.library.lock();
        lib.add_root(&root).expect("root");
        for name in ["alpha", "beta"] {
            lib.upsert_track(&root.join(format!("{name}.wav")), &Default::default(), 1, 1).expect("track");
        }
        let gone = lib.track_by_path(&root.join("beta.wav")).expect("query").expect("track").id;
        lib.set_missing(gone, true).expect("mark missing");
    }
    r.app.run("library.tab", json!({"tab": "folders"}));
    r.app.refresh_browser();
    for _ in 0..3 {
        r.frame(vec![]);
    }
    let nodes = r.nodes();
    let rows: Vec<String> = nodes.iter().filter(|n| n["role"] == json!("Row")).map(name_of).collect();
    assert_eq!(rows.len(), 2);
    let missing = djcraft_i18n::tr("file missing");
    assert_eq!(rows.iter().filter(|n| n.contains(missing)).count(), 1, "{rows:?}");
    let folder = r.find("music:").expect("the folder is named first");
    assert!(name_of(&folder).contains("1 missing"), "{}", name_of(&folder));
    // Still every focusable control named, and no name repeated.
    let focusable = focusable(&nodes);
    let unnamed: Vec<String> = focusable
        .iter()
        .filter(|n| n["role"] == json!("Unknown") || name_of(n).trim().is_empty())
        .map(|n| format!("{} at {}", n["role"], n["bounds"]))
        .collect();
    assert!(unnamed.is_empty(), "controls without a role or a name: {unnamed:?}");
    let mut seen = std::collections::BTreeMap::new();
    for n in &focusable {
        *seen.entry(name_of(n)).or_insert(0) += 1;
    }
    assert!(seen.values().all(|c| *c == 1), "{:?}", seen.iter().filter(|(_, c)| **c > 1).collect::<Vec<_>>());
}

/// Keyboard ways into what the mouse reaches by right-click: every context menu in the panels is
/// the keyboard-capable one (Shift+F10), and every right-click action has a key.
#[test]
fn right_click_menus_and_actions_have_a_keyboard_way_in() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ui");
    for entry in std::fs::read_dir(&dir).expect("ui sources").flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "rs") || path.ends_with("a11y.rs") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let code = text.split("#[cfg(test)]").next().unwrap_or(&text);
        for (n, line) in code.lines().enumerate() {
            let bare_menu = line.contains(".context_menu(") && !line.contains("a11y::context_menu");
            assert!(
                !bare_menu,
                "{}:{}: a context menu needs a11y::context_menu (Shift+F10)",
                path.display(),
                n + 1
            );
            if line.contains("secondary_clicked()") {
                assert!(
                    line.contains("a11y::secondary_key") || code.contains("a11y::context_menu"),
                    "{}:{}: a right-click action needs a key (a11y::secondary_key)",
                    path.display(),
                    n + 1
                );
            }
        }
    }
}

#[test]
fn the_accessibility_tree_command_gives_automation_the_same_tree_and_focus() {
    let mut r = rig(2);
    r.focus("Crossfader");
    let before = r.tree["focus"].clone();
    let out = r.app.execute("ui.accessibility_tree", &json!({"focusable": true})).expect("the tree");
    let nodes = out["nodes"].as_array().cloned().unwrap_or_default();
    assert_eq!(nodes.len(), focusable(&r.nodes()).len(), "the command sees the controls the window has");
    let focused: Vec<&Value> = nodes.iter().filter(|n| n["focused"] == json!(true)).collect();
    assert_eq!(focused.len(), 1);
    assert_eq!(name_of(focused[0]), "Crossfader", "it reports where focus is");
    // Rendering the tree off screen changes nothing a frame would see.
    let after = r.frame(vec![]);
    assert_eq!(after["focus"], before);
    assert!(r.focused().is_some_and(|f| name_of(&f) == "Crossfader"));
}

#[test]
fn a_stem_routing_menu_opens_from_the_keyboard_names_its_chips_and_escape_gives_focus_back() {
    let mut r = rig(2);
    r.app.run("settings.set", json!({"key": "stems.enabled", "value": true}));
    r.frame(vec![]);
    let button = "Stems: All: what effect 1 processes, deck A";
    r.focus(button);
    r.press(Key::Enter, Modifiers::NONE);
    let chip = "All: effect 1 processes every stem, deck A";
    assert!(
        r.find(chip).is_some_and(|c| c["states"]["pressed"] == json!(true)),
        "the menu opened with named chips"
    );
    assert!(r.find("Vocals: effect 1 processes it, deck A").is_some());
    r.press(Key::Tab, Modifiers::NONE);
    assert!(r.focused().is_some_and(|f| name_of(&f).contains("effect 1")), "Tab moves into the menu");
    r.press(Key::Escape, Modifiers::NONE);
    assert!(r.find(chip).is_none(), "Escape closed the menu");
    assert!(r.focused().is_some_and(|f| name_of(&f) == button), "focus is back on the menu's button");
}
