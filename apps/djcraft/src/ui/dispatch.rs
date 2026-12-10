//! How panels change anything: through the command registry. These helpers build the parameters
//! of the commands the panels run most; the rule (AGENTS.md rule 14) is that a panel never calls a
//! session setter, sends an engine command or edits settings itself, so anything a panel does
//! an automation client can do with the same command id. `tests` (below) fail when UI code
//! reaches around the registry.

use crate::app::DjCraftApp;
use djcraft_engine::FxTarget;
use serde::Serialize;
use serde_json::{json, Value};

/// The `target` parameter of the FX commands.
pub fn fx_target(target: FxTarget) -> Value {
    match target {
        FxTarget::Deck(d) => json!(d + 1),
        FxTarget::Master => json!("master"),
    }
}

/// Run `settings.set` for one key.
pub fn set_setting(app: &mut DjCraftApp, key: &str, value: impl Serialize) {
    let value = serde_json::to_value(value).unwrap_or(Value::Null);
    app.run("settings.set", json!({"key": key, "value": value}));
}

/// Run `settings.set` for every field of `after` that differs from `before`, under the dotted
/// `prefix` (`broadcast`, `dvs.decks.0`). A settings section edits a copy of its struct with
/// ordinary widgets and calls this once. Returns whether anything differed.
pub fn set_changed<T: Serialize>(app: &mut DjCraftApp, prefix: &str, before: &T, after: &T) -> bool {
    let (Ok(Value::Object(b)), Ok(Value::Object(a))) =
        (serde_json::to_value(before), serde_json::to_value(after))
    else {
        return false;
    };
    let mut any = false;
    for (field, new) in a {
        if b.get(&field) != Some(&new) {
            any = true;
            app.run("settings.set", json!({"key": format!("{prefix}.{field}"), "value": new}));
        }
    }
    any
}

/// A path as the command parameter (paths the user picked in a dialog).
pub fn path_arg(p: &std::path::Path) -> String {
    p.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    //! AGENTS.md rule 14: the panels change state only through registered commands. The compiler
    //! already keeps UI code from calling the session's `&mut self` setters (`DjCraftApp` has
    //! `Deref` to the session but no `DerefMut`). This scan covers what the compiler cannot:
    //! the `&self` ways around the registry (engine commands, atomics, library writes, saving
    //! settings). It lists no exceptions; a panel that needs one more command adds it to the
    //! registry instead.

    use std::path::{Path, PathBuf};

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

    /// Library methods that change the database.
    const LIBRARY_WRITES: [&str; 14] = [
        "create_",
        "add_",
        "remove_",
        "delete_",
        "rename_",
        "set_",
        "update_",
        "mark_",
        "queue_push",
        "queue_insert",
        "queue_move",
        "queue_clear",
        "import",
        "clear",
    ];

    /// What the engine handle may be asked for from a panel (reads).
    const ENGINE_READS: [&str; 4] = ["shared", "sample_rate", "is_recording", "recording_frames"];

    fn problems(file: &str, text: &str) -> Vec<String> {
        let mut out = Vec::new();
        // Test modules at the end of a file are not panel code.
        let code = text.split("#[cfg(test)]").next().unwrap_or(text);
        for (n, line) in code.lines().enumerate() {
            let t = line.trim_start();
            if t.starts_with("//") {
                continue;
            }
            let at = |what: &str| out_line(file, n, what, line);
            if line.contains(".send(") {
                out.push(at("sends an engine command; run a registered command instead"));
            }
            for (i, _) in line.match_indices("Command::") {
                if !line[..i].ends_with("Viewport") {
                    out.push(at("uses an engine Command; run a registered command instead"));
                }
            }
            if line.contains(".store(") {
                out.push(at("writes an engine atomic; run a registered command instead"));
            }
            if line.contains(".save_config(") || line.contains(".config.save(") {
                out.push(at("saves settings itself; settings.set saves"));
            }
            if line.contains(".save_deck_cues(") || line.contains(".save_all_cues(") {
                out.push(at("saves cues itself"));
            }
            for (i, _) in line.match_indices(".library.lock().") {
                let call = &line[i + ".library.lock().".len()..];
                if LIBRARY_WRITES.iter().any(|w| call.starts_with(w)) {
                    out.push(at("changes the library itself; run a registered command instead"));
                }
            }
            for (i, _) in line.match_indices(".engine.") {
                let call = &line[i + ".engine.".len()..];
                if !ENGINE_READS.iter().any(|r| call.starts_with(r)) {
                    out.push(at("calls the engine handle; run a registered command instead"));
                }
            }
        }
        out
    }

    fn out_line(file: &str, n: usize, what: &str, line: &str) -> String {
        format!("{file}:{}: {what}: {}", n + 1, line.trim())
    }

    #[test]
    fn panels_change_state_only_through_registered_commands() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        rust_files(&root.join("ui"), &mut files);
        files.push(root.join("keyboard.rs"));
        assert!(files.len() > 15, "the panel sources were not found");
        let mut found = Vec::new();
        for f in &files {
            let text = std::fs::read_to_string(f).unwrap_or_default();
            let name = f.strip_prefix(&root).unwrap_or(f).display().to_string();
            found.extend(problems(&name, &text));
        }
        assert!(found.is_empty(), "UI code reaches around the command registry:\n{}", found.join("\n"));
    }

    #[test]
    fn the_scan_notices_each_way_around_the_registry() {
        let bad = [
            "app.send(Command::Cue(d));",
            "app.engine.send(x);",
            "st.master_clip.store(false, Ordering::Relaxed);",
            "app.config.save(&app.paths);",
            "let _ = app.library.lock().add_to_playlist(1, 2);",
            "app.save_config();",
        ];
        for line in bad {
            assert!(!problems("x.rs", line).is_empty(), "{line}");
        }
        let fine = [
            "app.run(\"deck.play\", json!({}));",
            "let rows = app.library.lock().query(&q);",
            "ctx.send_viewport_cmd(egui::ViewportCommand::Close);",
            "let st = app.engine.shared().clone();",
            "// app.send(x)",
        ];
        for line in fine {
            assert!(problems("x.rs", line).is_empty(), "{line}");
        }
    }
}
