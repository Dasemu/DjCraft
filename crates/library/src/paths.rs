//! Where DjCraft keeps its files. The desktop app and the command-line tool both resolve their
//! folders here, so they always open the same library.

use std::path::{Path, PathBuf};

/// Reverse-DNS application id shared by packaging, desktop files and the window's app id.
pub const APP_ID: &str = "dev.ferro.djcraft";

/// Environment variable that moves the configuration folder (tests, portable installs).
pub const CONFIG_DIR_ENV: &str = "DJCRAFT_CONFIG_DIR";
/// Environment variable that moves the data folder (library database, recordings fallback).
pub const DATA_DIR_ENV: &str = "DJCRAFT_DATA_DIR";

fn project_dirs() -> Option<directories::ProjectDirs> {
    directories::ProjectDirs::from("dev", "ferro", "DjCraft")
}

/// The folders of releases up to 1.0.x, under the old `ai.storyteller` id. Same as the new ones on
/// Linux; different on macOS and Windows, where [`adopt_legacy`] moves them on first use.
fn legacy_project_dirs() -> Option<directories::ProjectDirs> {
    directories::ProjectDirs::from("ai", "storyteller", "DjCraft")
}

/// The folder to use: `new`, after moving `legacy` there when only `legacy` exists. If the move
/// fails, `legacy` is kept in use, so settings and the library are never lost.
fn adopt_legacy(new: PathBuf, legacy: Option<PathBuf>) -> PathBuf {
    let Some(legacy) = legacy.filter(|l| *l != new && l.is_dir()) else { return new };
    if new.exists() {
        return new;
    }
    if new.parent().is_some_and(|p| std::fs::create_dir_all(p).is_ok())
        && std::fs::rename(&legacy, &new).is_ok()
    {
        return new;
    }
    legacy
}

fn resolve(new: Option<&Path>, legacy: Option<&Path>) -> Option<PathBuf> {
    new.map(|n| adopt_legacy(n.to_path_buf(), legacy.map(Path::to_path_buf)))
}

fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// Folder for settings and controller mappings.
pub fn config_dir() -> PathBuf {
    env_dir(CONFIG_DIR_ENV)
        .or_else(|| {
            let legacy = legacy_project_dirs();
            resolve(project_dirs().as_ref().map(|d| d.config_dir()), legacy.as_ref().map(|d| d.config_dir()))
        })
        .unwrap_or_else(|| PathBuf::from(".djcraft"))
}

/// Folder for the library database and other generated data.
pub fn data_dir() -> PathBuf {
    env_dir(DATA_DIR_ENV)
        .or_else(|| {
            let legacy = legacy_project_dirs();
            resolve(project_dirs().as_ref().map(|d| d.data_dir()), legacy.as_ref().map(|d| d.data_dir()))
        })
        .unwrap_or_else(|| PathBuf::from(".djcraft"))
}

/// Path of the library database.
pub fn library_db() -> PathBuf {
    data_dir().join("library.sqlite")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn database_lives_in_the_data_folder() {
        assert!(library_db().starts_with(data_dir()));
    }

    #[test]
    fn legacy_folder_moves_to_the_new_one_with_its_files() {
        let root = tempfile::tempdir().unwrap();
        let legacy = root.path().join("old/DjCraft");
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::write(legacy.join("library.sqlite"), b"x").unwrap();
        let new = root.path().join("new/DjCraft");
        assert_eq!(adopt_legacy(new.clone(), Some(legacy.clone())), new);
        assert!(new.join("library.sqlite").is_file());
        assert!(!legacy.exists());
    }

    #[test]
    fn existing_new_folder_wins_over_the_legacy_one() {
        let root = tempfile::tempdir().unwrap();
        let legacy = root.path().join("old");
        let new = root.path().join("new");
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::create_dir_all(&new).unwrap();
        assert_eq!(adopt_legacy(new.clone(), Some(legacy.clone())), new);
        assert!(legacy.exists());
    }
}
