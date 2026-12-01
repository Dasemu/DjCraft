//! Finds (building it when needed) the test plugin library from `crates/clap-test-plugin` and
//! installs it as a `.clap` in a private folder.
//!
//! `cargo test` does not build a cdylib that a test merely loads, so the library is built here,
//! into this test's own target directory (the outer cargo holds a lock on the main one). Set
//! `DJCRAFT_CLAP_TEST_PLUGIN` to a prebuilt library to skip the build. When no library can be had,
//! the tests print why and skip instead of failing.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, MutexGuard, OnceLock};

fn library_name() -> String {
    format!("{}djcraft_clap_test_plugin{}", std::env::consts::DLL_PREFIX, std::env::consts::DLL_SUFFIX)
}

fn build() -> Result<PathBuf, String> {
    if let Some(p) = std::env::var_os("DJCRAFT_CLAP_TEST_PLUGIN") {
        let p = PathBuf::from(p);
        return if p.is_file() {
            Ok(p)
        } else {
            Err(format!("DJCRAFT_CLAP_TEST_PLUGIN={} is not a file", p.display()))
        };
    }
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join("Cargo.toml");
    let target = Path::new(env!("CARGO_TARGET_TMPDIR")).join("clap-test-plugin");
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let out = Command::new(cargo)
        .args(["build", "--quiet", "-p", "djcraft-clap-test-plugin", "--manifest-path"])
        .arg(&manifest)
        .arg("--target-dir")
        .arg(&target)
        .output()
        .map_err(|e| format!("cannot run cargo: {e}"))?;
    let built = target.join("debug").join(library_name());
    if out.status.success() && built.is_file() {
        return Ok(built);
    }
    // A workspace build may already have produced it next to this test binary's directory.
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let near = exe.parent().and_then(Path::parent).map(|d| d.join(library_name()));
    match near {
        Some(p) if p.is_file() => Ok(p),
        _ => Err(format!(
            "building the test plugin failed ({}): {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        )),
    }
}

fn install(lib: &Path) -> Result<PathBuf, String> {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("clap-plugins-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let copy = |dst: PathBuf| -> Result<(), String> {
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::copy(lib, &dst).map(|_| ()).map_err(|e| e.to_string())
    };
    if cfg!(target_os = "macos") {
        // A real macOS bundle, to exercise bundle resolution.
        copy(dir.join("vendor/DjCraftTest.clap/Contents/MacOS/DjCraftTest"))?;
    } else {
        copy(dir.join("vendor").join("DjCraftTest.clap"))?;
    }
    Ok(dir)
}

/// The folder holding the installed test plugin, or `None` (with a message) when it cannot be
/// built on this machine.
pub fn plugin_dir() -> Option<&'static Path> {
    static DIR: OnceLock<Result<PathBuf, String>> = OnceLock::new();
    match DIR.get_or_init(|| build().and_then(|lib| install(&lib))) {
        Ok(d) => Some(d.as_path()),
        Err(e) => {
            eprintln!("SKIPPED: the CLAP test plugin is not available: {e}");
            None
        }
    }
}

/// Serialises the tests that load plugins, so library counts are not disturbed by another test.
pub fn lock() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}
