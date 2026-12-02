//! Which files a session may read and write.
//!
//! The desktop app and the plain CLI are unconfined: the operator chose the paths. An automation
//! entry point that serves an agent (`djcraft-cli mcp`) confines the session to read and write
//! roots with the suite's [`craft_mcp::roots::Roots`]: every path a command reads (tracks, samples,
//! scanned folders, imports) must lie inside a read root and every path it writes (recordings,
//! renders) inside a write root. Paths are made absolute, `..` is resolved and links are followed
//! before the comparison, so traversal and symlink escapes are refused.

use craft_mcp::roots::{Access, Roots};
use djcraft_i18n::en;
use std::path::{Path, PathBuf};

/// File access policy of a session.
#[derive(Debug, Clone, Default)]
pub enum FileAccess {
    /// Any path the operator gives (desktop app, plain CLI).
    #[default]
    Unconfined,
    /// Only inside these roots (automation entry points).
    Confined(Roots),
    /// No file at all: every path is refused with this explanation. The desktop app's control
    /// channel uses it while no `--automation-*-root` was given.
    Refused(String),
}

impl FileAccess {
    /// Confine to these read and write roots (every folder must exist). A side given no folder
    /// refuses all paths of its kind.
    pub fn roots(read: &[PathBuf], write: &[PathBuf]) -> Result<FileAccess, String> {
        Roots::new(read, write).map(FileAccess::Confined).map_err(|e| e.to_string())
    }
    /// Whether paths are confined to roots.
    pub fn is_confined(&self) -> bool {
        matches!(self, FileAccess::Confined(_) | FileAccess::Refused(_))
    }

    /// Whether every path is refused (see [`FileAccess::Refused`]).
    pub fn is_refused(&self) -> bool {
        matches!(self, FileAccess::Refused(_))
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
                    Err(en!("an empty path names no file"))
                } else {
                    Ok(path.to_path_buf())
                }
            }
            FileAccess::Confined(roots) => {
                roots.check(path, access).map_err(|e| en!("automation path rejected: {e}", e = e))
            }
            FileAccess::Refused(why) => Err(en!("automation path rejected: {why}", why = why)),
        }
    }

    /// One line naming the roots, for logs and server instructions.
    pub fn describe(&self) -> String {
        match self {
            FileAccess::Unconfined => "file access is not confined".into(),
            FileAccess::Confined(roots) => roots.describe(),
            FileAccess::Refused(why) => why.clone(),
        }
    }
}
