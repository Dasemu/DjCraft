//! Theme selection, user theme files and hot reload.
//!
//! User themes are `*.toml` files in `<config dir>/themes/` (see `ui::theme_format` and
//! `docs/THEMES.md`). The folder is polled about once a second by modification time and length;
//! a changed file is re-read, and a broken one is reported and leaves the previous version of
//! that theme in use.

use crate::ui::theme::{self, Tokens};
use crate::ui::theme_format::{self, MAX_FILE_BYTES};
use djcraft_i18n::en;
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// How often the themes folder is checked.
pub const POLL_INTERVAL: Duration = Duration::from_secs(1);
/// Most user theme files read.
const MAX_USER_THEMES: usize = 64;
/// Most directory entries looked at.
const MAX_DIR_ENTRIES: usize = 1024;
/// Id of the default theme.
pub const DEFAULT_THEME: &str = "dark";
const USER_PREFIX: &str = "user:";
/// Between the theme messages joined into one status line; the status bar translates each part.
pub const MESSAGE_SEPARATOR: &str = " | ";

/// A theme in the picker.
#[derive(Debug, Clone)]
pub struct ThemeEntry {
    /// Stored in the settings: a built-in id, or `user:<file name without .toml>`.
    pub id: String,
    pub name: String,
    pub tokens: Tokens,
    pub user: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Stamp {
    modified: Option<SystemTime>,
    len: u64,
}

pub struct ThemeManager {
    dir: PathBuf,
    entries: Vec<ThemeEntry>,
    selected: String,
    stamps: BTreeMap<PathBuf, Stamp>,
    /// Files that currently fail to load, with the reason.
    errors: BTreeMap<PathBuf, String>,
    pending: Vec<String>,
    applied: Option<Tokens>,
    last_poll: Option<Instant>,
}

impl ThemeManager {
    /// Loads the built-in themes and the user themes in `dir`, selecting `selected`.
    pub fn new(dir: PathBuf, selected: &str) -> ThemeManager {
        let entries = theme_format::builtins()
            .into_iter()
            .map(|b| ThemeEntry { id: b.id.into(), name: b.name.into(), tokens: b.tokens, user: false })
            .collect();
        let mut m = ThemeManager {
            dir,
            entries,
            selected: selected.to_string(),
            stamps: BTreeMap::new(),
            errors: BTreeMap::new(),
            pending: Vec::new(),
            applied: None,
            last_poll: None,
        };
        m.scan();
        m.fix_selection();
        m
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn entries(&self) -> &[ThemeEntry] {
        &self.entries
    }

    pub fn selected_id(&self) -> &str {
        &self.selected
    }

    /// The selected theme (the default when the selection is missing).
    pub fn current(&self) -> ThemeEntry {
        self.entries
            .iter()
            .find(|e| e.id == self.selected)
            .or_else(|| self.entries.first())
            .cloned()
            .unwrap_or(ThemeEntry {
                id: DEFAULT_THEME.into(),
                name: "Dark".into(),
                tokens: Tokens::dark(),
                user: false,
            })
    }

    /// Files in the themes folder that fail to load, `(file name, reason)`.
    pub fn problems(&self) -> Vec<(String, String)> {
        self.errors
            .iter()
            .map(|(p, e)| {
                (p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), e.clone())
            })
            .collect()
    }

    /// Selects a theme by id. Returns false (and changes nothing) when there is none.
    pub fn select(&mut self, id: &str) -> bool {
        if self.entries.iter().any(|e| e.id == id) {
            self.selected = id.to_string();
            true
        } else {
            false
        }
    }

    /// Makes the selected theme the active one on `ctx`.
    pub fn activate(&mut self, ctx: &egui::Context, scale: f32) {
        let tokens = self.current().tokens;
        match theme::activate(ctx, tokens.clone(), scale) {
            Ok(()) => self.applied = Some(tokens),
            Err(e) => self.pending.push(e),
        }
    }

    /// Call every frame: re-reads changed theme files about once a second and applies the
    /// selected theme when it changed. Returns a message for the status bar when there is one.
    pub fn poll(&mut self, ctx: &egui::Context, scale: f32) -> Option<String> {
        let due = self.last_poll.is_none_or(|t| t.elapsed() >= POLL_INTERVAL);
        if due {
            self.last_poll = Some(Instant::now());
            self.scan();
            self.fix_selection();
        }
        if self.applied.as_ref() != Some(&self.current().tokens) {
            self.activate(ctx, scale);
        }
        if self.pending.is_empty() {
            None
        } else {
            Some(std::mem::take(&mut self.pending).join(MESSAGE_SEPARATOR))
        }
    }

    fn fix_selection(&mut self) {
        if !self.entries.iter().any(|e| e.id == self.selected) {
            if self.selected != DEFAULT_THEME {
                self.pending.push(en!(
                    "Theme `{theme}` not found; using {default}",
                    theme = clip(&self.selected),
                    default = DEFAULT_THEME
                ));
            }
            self.selected = DEFAULT_THEME.into();
        }
    }

    /// Reads the themes folder and updates the user entries that changed.
    pub fn scan(&mut self) {
        let mut found: BTreeMap<PathBuf, Stamp> = BTreeMap::new();
        if let Ok(rd) = std::fs::read_dir(&self.dir) {
            for e in rd.flatten().take(MAX_DIR_ENTRIES) {
                let path = e.path();
                let is_toml = path.extension().is_some_and(|x| x.eq_ignore_ascii_case("toml"));
                if !is_toml || found.len() >= MAX_USER_THEMES {
                    continue;
                }
                let Ok(md) = e.metadata() else { continue };
                if md.is_file() {
                    found.insert(path, Stamp { modified: md.modified().ok(), len: md.len() });
                }
            }
        }
        // Removed files.
        let gone: Vec<PathBuf> = self.stamps.keys().filter(|p| !found.contains_key(*p)).cloned().collect();
        for p in gone {
            self.stamps.remove(&p);
            self.errors.remove(&p);
            let id = user_id(&p);
            if self.entries.iter().any(|e| e.id == id) {
                self.entries.retain(|e| e.id != id);
                self.pending.push(en!("Theme file {file} removed", file = file_name(&p)));
            }
        }
        // New and changed files.
        for (path, stamp) in found {
            if self.stamps.get(&path) == Some(&stamp) {
                continue;
            }
            self.stamps.insert(path.clone(), stamp);
            match load_file(&path) {
                Ok((name, tokens, warnings)) => {
                    self.errors.remove(&path);
                    let id = user_id(&path);
                    let name = if name.is_empty() { file_stem(&path) } else { name };
                    match self.entries.iter_mut().find(|e| e.id == id) {
                        Some(e) => {
                            e.name = name;
                            e.tokens = tokens;
                        }
                        None => self.entries.push(ThemeEntry { id, name, tokens, user: true }),
                    }
                    if let Some(w) = warnings.first() {
                        self.pending.push(en!(
                            "Theme {file}: {warning}",
                            file = file_name(&path),
                            warning = w
                        ));
                    }
                }
                Err(e) => {
                    let keeps = self.entries.iter().any(|x| x.id == user_id(&path));
                    self.pending.push(if keeps {
                        en!(
                            "Theme {file} not loaded: {e} (keeping the previous version)",
                            file = file_name(&path),
                            e = e
                        )
                    } else {
                        en!("Theme {file} not loaded: {e}", file = file_name(&path), e = e)
                    });
                    self.errors.insert(path, e);
                }
            }
        }
    }

    /// Writes the selected theme, in full, to `path` as a theme file.
    pub fn export_current(&self, path: &Path) -> Result<(), String> {
        let cur = self.current();
        std::fs::write(path, theme_format::to_toml(&cur.name, &cur.tokens)).map_err(|e| e.to_string())
    }

    /// Opens the themes folder in the system file manager, creating it first.
    pub fn open_folder(&self) -> Result<(), String> {
        std::fs::create_dir_all(&self.dir)
            .map_err(|e| format!("cannot create {}: {e}", self.dir.display()))?;
        #[cfg(target_os = "macos")]
        let program = "open";
        #[cfg(target_os = "windows")]
        let program = "explorer";
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        let program = "xdg-open";
        let mut child = std::process::Command::new(program)
            .arg(&self.dir)
            .spawn()
            .map_err(|e| format!("cannot start {program}: {e}"))?;
        // Reap the child without blocking the UI.
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    }
}

fn load_file(path: &Path) -> Result<(String, Tokens, Vec<String>), String> {
    let file = std::fs::File::open(path).map_err(|e| format!("cannot read: {e}"))?;
    let mut text = String::new();
    file.take(MAX_FILE_BYTES + 1).read_to_string(&mut text).map_err(|e| format!("cannot read: {e}"))?;
    let doc = theme_format::parse(&text, theme_format::builtin)?;
    Ok((doc.name, doc.tokens, doc.warnings))
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| clip(&n.to_string_lossy())).unwrap_or_default()
}

fn file_stem(p: &Path) -> String {
    p.file_stem().map(|n| clip(&n.to_string_lossy())).unwrap_or_default()
}

fn user_id(p: &Path) -> String {
    format!("{USER_PREFIX}{}", p.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
}

fn clip(s: &str) -> String {
    s.chars().take(48).filter(|c| !c.is_control()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, name: &str, text: &str) {
        std::fs::write(dir.join(name), text).expect("write theme");
    }

    #[test]
    fn user_themes_load_and_unknown_selection_falls_back() {
        let tmp = tempfile::tempdir().expect("tempdir");
        write(tmp.path(), "night.toml", "name = \"Night\"\n[surface]\nbackground = \"#010203\"\n");
        let m = ThemeManager::new(tmp.path().to_path_buf(), "user:night");
        assert_eq!(m.current().name, "Night");
        assert_ne!(m.current().tokens.bg, Tokens::dark().bg);
        assert!(m.entries().iter().any(|e| e.id == "light"));

        let mut m = ThemeManager::new(tmp.path().to_path_buf(), "user:missing");
        assert_eq!(m.selected_id(), DEFAULT_THEME);
        assert!(m.pending.iter().any(|p| p.contains("not found")));
        assert!(!m.select("user:missing"));
        assert!(m.select("club"));
    }

    #[test]
    fn broken_file_keeps_the_previous_version_and_reports() {
        let tmp = tempfile::tempdir().expect("tempdir");
        write(tmp.path(), "t.toml", "[surface]\nbackground = \"#010203\"\n");
        let mut m = ThemeManager::new(tmp.path().to_path_buf(), "user:t");
        let good = m.current().tokens;
        write(tmp.path(), "t.toml", "[surface]\nbackground = \"not a colour at all\"\n");
        m.scan();
        assert_eq!(m.current().tokens, good, "the previous theme stays in use");
        assert_eq!(m.problems().len(), 1);
        assert!(m.pending.iter().any(|p| p.contains("t.toml") && p.contains("previous")));
        // Fixing the file clears the problem and picks up the change.
        write(tmp.path(), "t.toml", "[surface]\nbackground = \"#040506\"\n");
        m.scan();
        assert!(m.problems().is_empty());
        assert_ne!(m.current().tokens, good);
    }

    #[test]
    fn removing_the_selected_file_falls_back_to_default() {
        let tmp = tempfile::tempdir().expect("tempdir");
        write(tmp.path(), "t.toml", "[surface]\nbackground = \"#010203\"\n");
        let mut m = ThemeManager::new(tmp.path().to_path_buf(), "user:t");
        std::fs::remove_file(tmp.path().join("t.toml")).expect("remove");
        m.scan();
        m.fix_selection();
        assert_eq!(m.selected_id(), DEFAULT_THEME);
    }

    #[test]
    fn hostile_files_do_not_panic_or_load() {
        let tmp = tempfile::tempdir().expect("tempdir");
        write(tmp.path(), "huge.toml", &"a = 1\n".repeat(100_000));
        std::fs::write(tmp.path().join("binary.toml"), [0xff_u8, 0xfe, 0x00, 0x80]).expect("write");
        write(tmp.path(), "deep.toml", &format!("{}\n", "[a.b.c.d.e]".repeat(2000)));
        std::fs::create_dir(tmp.path().join("dir.toml")).expect("dir named like a theme");
        let m = ThemeManager::new(tmp.path().to_path_buf(), DEFAULT_THEME);
        assert_eq!(m.problems().len(), 3);
        assert!(m.entries().iter().all(|e| !e.user));
    }

    #[test]
    fn export_is_loadable_as_a_user_theme() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let mut m = ThemeManager::new(tmp.path().to_path_buf(), "club");
        let out = tmp.path().join("exported.toml");
        assert!(m.export_current(&out).is_ok());
        m.scan();
        let e = m.entries().iter().find(|e| e.id == "user:exported").cloned();
        assert_eq!(e.map(|e| e.tokens), Some(m.current().tokens));
    }
}
