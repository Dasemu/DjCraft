//! Every registered command has a way in from the window or a controller, or says why not; and
//! `docs/automation.md` lists the window's commands. (The session's own commands are checked
//! against the document in `crates/session/tests/it/docs.rs`.)

use crate::ui_commands;
use djcraft_session::{commands, midi_bridge, registry};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Commands only automation uses, with the reason. A command is reachable from a keyboard
/// shortcut, a panel or a MIDI control, or it is listed here.
const AUTOMATION_ONLY: &[(&str, &str)] = &[
    ("deck.state", "a query: the panels draw the same state"),
    ("mixer.state", "a query: the panels draw the same state"),
    ("library.track", "a query: the browser draws the rows"),
    ("library.state", "a query: the browser draws the same state"),
    ("library.folders", "a query: the Folders tab draws the same state"),
    ("queue.list", "a query: the Queue tab draws the list"),
    ("automix.state", "a query: the Queue tab shows the same status and reasons"),
    ("session.state", "a query for the whole session"),
    ("engine.stats", "a query: the top bar shows the load"),
    ("fx.plugin.list", "a query: Settings lists the plugins"),
    ("fx.plugin.state", "a query: the slot panel draws the plugin's state"),
    ("video.state", "a query: the video mixer window draws the same state"),
    (
        "video.lyrics.load",
        "no panel control: lyrics load by themselves from the .lrc beside a track; this names another file",
    ),
    ("video.lyrics.clear", "no panel control: the karaoke switch hides lyrics; this forgets a deck's file"),
    ("deck.stem.state", "a query: the stem strip draws the same state"),
    ("deck.grid.get", "a query: the grid editor and the waveform draw the same grid"),
    ("hid.state", "a query: the HID tab draws the same state"),
    ("deck.dvs.state", "a query: the DVS settings and the deck button draw the same state"),
    ("dvs.timecode.state", "a query: the timecode file panel draws the same state"),
    ("hid.mapping.list", "a query: the HID tab lists the mappings"),
    ("broadcast.status", "a query: the LIVE button and its tooltip show the same state"),
    ("broadcast.now_playing", "no panel control yet: an override of the title sent to listeners"),
    ("settings.get", "a query: the settings window draws the same state"),
    ("ui.theme.list", "a query: the theme picker lists them"),
    ("ui.accessibility_tree", "a query: assistive technology reads the same tree from the platform"),
    (
        "ui.window.size",
        "the window is resized by its frame; automation sets a size for screenshots and tests",
    ),
    ("language.list", "a query: the language picker in Settings lists them"),
    ("session.advance", "renders time in an offline session; the window runs in real time"),
    ("render.start", "offline sessions only; the window records with record.toggle"),
    ("render.stop", "offline sessions only; the window records with record.toggle"),
    (
        "deck.loop.exit",
        "RELOOP (panel, keyboard, controller) already leaves a loop; this one only ever leaves it",
    ),
];

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            rust_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// The command ids the panels and shortcuts name (string literals in their sources).
fn window_ids() -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_files(&root.join("ui"), &mut files);
    for f in ["keyboard.rs", "midi_feedback.rs"] {
        files.push(root.join(f));
    }
    let mut all = String::new();
    for f in files {
        let text = std::fs::read_to_string(&f).unwrap_or_default();
        // Not the tests at the end, which name ids to prove the scan works.
        all.push_str(text.split("#[cfg(test)]").next().unwrap_or(&text));
    }
    all
}

fn all_ids() -> BTreeSet<&'static str> {
    commands::all().map(|c| c.id).chain(ui_commands::all().map(|c| c.id)).collect()
}

#[test]
fn every_command_is_reachable_from_a_panel_a_shortcut_or_a_controller_or_is_listed_as_automation_only() {
    let midi = midi_bridge::reachable_command_ids();
    let source = window_ids();
    let named = |id: &str| source.contains(&format!("\"{id}\"")) || source.contains(&format!("\"{id} "));
    let mut missing = Vec::new();
    for id in all_ids() {
        let reachable = midi.contains(id) || named(id);
        let listed = AUTOMATION_ONLY.iter().any(|(x, _)| *x == id);
        if !reachable && !listed {
            missing.push(id);
        }
        if reachable && listed {
            panic!("{id} is reachable from the window or a controller; take it off the automation-only list");
        }
    }
    assert!(
        missing.is_empty(),
        "no panel, shortcut or controller action runs these commands (add a control, or list them as automation-only with the reason): {missing:?}"
    );
    let ids = all_ids();
    for (id, why) in AUTOMATION_ONLY {
        assert!(ids.contains(id), "{id} is on the automation-only list but is not a command");
        assert!(why.len() > 10, "{id} needs a reason");
    }
}

#[test]
fn window_command_ids_do_not_clash_with_session_commands() {
    let session: BTreeSet<&str> = commands::all().map(|c| c.id).collect();
    let mut seen = BTreeSet::new();
    for c in ui_commands::all() {
        assert!(!session.contains(c.id), "{} is both a session and a window command", c.id);
        assert!(seen.insert(c.id), "{} is registered twice", c.id);
    }
}

#[test]
fn the_window_command_table_in_the_docs_is_the_registry() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/automation.md");
    // A Windows checkout may hold the file with CRLF line endings; the generated text has LF.
    let doc = std::fs::read_to_string(&path).unwrap_or_default().replace("\r\n", "\n");
    let body = format!(
        "{} window commands (`djcraft --control` and the keyboard run them; `djcraft-cli` has no window).\nGenerated like the table above: `DJCRAFT_UPDATE_DOCS=1 cargo test -p djcraft command_coverage`.\n\n{}",
        ui_commands::all().count(),
        registry::markdown_table(ui_commands::all())
    );
    let updated = registry::replace_block(&doc, "commands:window", &body).expect("markers in automation.md");
    if std::env::var_os("DJCRAFT_UPDATE_DOCS").is_some() {
        std::fs::write(&path, &updated).unwrap_or_default();
        return;
    }
    assert_eq!(
        doc, updated,
        "docs/automation.md does not list the window commands; run with DJCRAFT_UPDATE_DOCS=1 to rewrite it"
    );
}
