//! Which files a session may read and write.
//!
//! The desktop app and the plain CLI are unconfined: the operator chose the paths. An automation
//! entry point that serves an agent (`djcraft-cli mcp`) confines the session to read and write
//! roots with the suite's [`craft_mcp::roots::Roots`]: every path a command reads (tracks, samples,
//! scanned folders, imports) must lie inside a read root and every path it writes (recordings,
//! renders) inside a write root. Paths are made absolute, `..` is resolved and links are followed
//! before the comparison, so traversal and symlink escapes are refused.

use craft_mcp::roots::{Access, Roots};
use std::path::{Path, PathBuf};

/// File access policy of a session.
#[derive(Debug, Clone, Default)]
pub enum FileAccess {
    /// Any path the operator gives (desktop app, plain CLI).
    #[default]
    Unconfined,
    /// Only inside these roots (automation entry points).
    Confined(Roots),
}

impl FileAccess {
    /// Whether paths are confined to roots.
    pub fn is_confined(&self) -> bool {
        matches!(self, FileAccess::Confined(_))
    }

    /// The path to read, or why it may not be read.
    pub fn read(&self, path: &Path) -> Result<PathBuf, String> {
        self.check(path, Access::Read)
    }

    /// The path to write, or why it may not be written.
    pub fn write(&self, path: &Path) -> Result<PathBuf, String> {
        self.check(path, Access::Write)
    }

    fn check(&self, path: &Path, access: Access) -> Result<PathBuf, String> {
        match self {
            FileAccess::Unconfined => {
                if path.as_os_str().is_empty() {
                    Err("an empty path names no file".into())
                } else {
                    Ok(path.to_path_buf())
                }
            }
            FileAccess::Confined(roots) => {
                roots.check(path, access).map_err(|e| format!("automation path rejected: {e}"))
            }
        }
    }

    /// One line naming the roots, for logs and server instructions.
    pub fn describe(&self) -> String {
        match self {
            FileAccess::Unconfined => "file access is not confined".into(),
            FileAccess::Confined(roots) => roots.describe(),
        }
    }
}
