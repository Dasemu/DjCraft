//! Where DjCraft keeps its files. The desktop app and the command-line tool both resolve their
//! folders here, so they always open the same library.

use std::path::PathBuf;

/// Reverse-DNS application id shared by packaging, desktop files and the window's app id.
pub const APP_ID: &str = "ai.storyteller.djcraft";

/// Environment variable that moves the configuration folder (tests, portable installs).
pub const CONFIG_DIR_ENV: &str = "DJCRAFT_CONFIG_DIR";
/// Environment variable that moves the data folder (library database, recordings fallback).
pub const DATA_DIR_ENV: &str = "DJCRAFT_DATA_DIR";

fn project_dirs() -> Option<directories::ProjectDirs> {
    directories::ProjectDirs::from("ai", "storyteller", "DjCraft")
}

fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// Folder for settings and controller mappings.
pub fn config_dir() -> PathBuf {
    env_dir(CONFIG_DIR_ENV)
        .or_else(|| project_dirs().map(|d| d.config_dir().to_path_buf()))
        .unwrap_or_else(|| PathBuf::from(".djcraft"))
}

/// Folder for the library database and other generated data.
pub fn data_dir() -> PathBuf {
    env_dir(DATA_DIR_ENV)
        .or_else(|| project_dirs().map(|d| d.data_dir().to_path_buf()))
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
}
