#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unimplemented,
    clippy::todo,
    clippy::unreachable
)]
//! Repository tasks, run as `cargo xtask <task>`.
//!
//! * `ci`: everything the pull-request gate runs (fmt, clippy, tests, assets, layers, licences)
//! * `test`: the workspace test suite
//! * `layers`: the crate layering rules (see `LAYERS`)
//! * `assets`: every committed asset has a row in `ATTRIBUTION.md`
//! * `licences`: every dependency's licence is on the suite allowlist
//! * `version [set X.Y.Z]`: print or set the workspace version (`docs/releasing.md`)
//! * `ico` / `icns`: pack rendered PNGs into the Windows and macOS icon files (`packaging/icons.sh`)

mod icons;
mod licences;
mod version;

use serde_json::Value;
use std::process::{Command, ExitCode};

/// Crate layers. A crate may depend only on workspace crates in a strictly lower layer, and only
/// the top layer may depend on a windowing or UI toolkit, so the engine stays usable headless.
/// A new workspace crate must be added here.
const LAYERS: &[(&str, u8)] = &[
    ("djcraft-dsp", 0),
    ("djcraft-midi", 0),
    ("djcraft-i18n", 0), // interface text and translations
    ("djcraft-hid", 1),  // HID controllers
    ("djcraft-analysis", 1),
    // Hosted plugins (CLAP): the FFI host, and the test plugin its tests load (never shipped).
    ("djcraft-clap-host", 1),
    ("djcraft-clap-test-plugin", 0),
    // Video decks.
    ("djcraft-video", 1),
    ("djcraft-broadcast", 2),
    ("djcraft-engine", 2),
    ("djcraft-library", 2),
    ("djcraft-session", 3),
    ("djcraft-cli", 5),
    ("djcraft", 6),
];

/// Toolkits that only the top layer may use.
const UI_CRATES: &[&str] = &["egui", "eframe", "winit", "rfd"];
const UI_LAYER: u8 = 6;

fn cargo(args: &[&str]) -> Result<(), String> {
    let status = Command::new(env!("CARGO"))
        .args(args)
        .status()
        .map_err(|e| format!("could not run cargo {}: {e}", args.join(" ")))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("cargo {} failed", args.join(" ")))
    }
}

pub(crate) fn metadata() -> Result<Value, String> {
    let out = Command::new(env!("CARGO"))
        .args(["metadata", "--format-version", "1", "--locked"])
        .output()
        .map_err(|e| format!("could not run cargo metadata: {e}"))?;
    if !out.status.success() {
        return Err(format!("cargo metadata failed: {}", String::from_utf8_lossy(&out.stderr)));
    }
    serde_json::from_slice(&out.stdout).map_err(|e| format!("cargo metadata output: {e}"))
}

fn layer_of(name: &str) -> Option<u8> {
    LAYERS.iter().find(|(n, _)| *n == name).map(|(_, l)| *l)
}

fn test() -> Result<(), String> {
    cargo(&["test", "--workspace", "--locked"])
}

fn layers() -> Result<(), String> {
    let meta = metadata()?;
    let packages = meta["packages"].as_array().ok_or("cargo metadata: no packages")?;
    let mut errors = Vec::new();
    for pkg in packages {
        // Workspace members have no registry or git source.
        if !pkg["source"].is_null() {
            continue;
        }
        let name = pkg["name"].as_str().unwrap_or_default();
        if name == "xtask" {
            continue;
        }
        let Some(layer) = layer_of(name) else {
            errors.push(format!("{name}: not registered in LAYERS (xtask/src/main.rs)"));
            continue;
        };
        for dep in pkg["dependencies"].as_array().map(Vec::as_slice).unwrap_or_default() {
            // Dev-dependencies do not ship; only normal and build dependencies count.
            if dep["kind"].as_str() == Some("dev") {
                continue;
            }
            let dep_name = dep["name"].as_str().unwrap_or_default();
            if let Some(dep_layer) = layer_of(dep_name) {
                if dep_layer >= layer {
                    errors.push(format!("{name} (L{layer}) must not depend on {dep_name} (L{dep_layer})"));
                }
            }
            if layer < UI_LAYER && UI_CRATES.contains(&dep_name) {
                errors.push(format!("{name} (L{layer}) must not depend on the UI toolkit crate {dep_name}"));
            }
        }
    }
    if errors.is_empty() {
        println!("layers: ok ({} crates)", LAYERS.len());
        Ok(())
    } else {
        Err(format!("layering violations:\n  {}", errors.join("\n  ")))
    }
}

fn assets() -> Result<(), String> {
    let out = Command::new("git")
        .args(["ls-files", "assets", "docs/images", "docs/screenshot.png"])
        .output()
        .map_err(|e| format!("could not run git ls-files: {e}"))?;
    if !out.status.success() {
        return Err("git ls-files failed".into());
    }
    let attribution =
        std::fs::read_to_string("ATTRIBUTION.md").map_err(|e| format!("cannot read ATTRIBUTION.md: {e}"))?;
    let files = String::from_utf8_lossy(&out.stdout);
    let missing: Vec<&str> =
        files.lines().filter(|f| !f.is_empty() && !attribution.contains(&format!("`{f}`"))).collect();
    if missing.is_empty() {
        println!("assets: ok ({} files)", files.lines().count());
        Ok(())
    } else {
        Err(format!("assets without a row in ATTRIBUTION.md:\n  {}", missing.join("\n  ")))
    }
}

fn ci() -> Result<(), String> {
    type Step = (&'static str, fn() -> Result<(), String>);
    let steps: [Step; 6] = [
        ("fmt", || cargo(&["fmt", "--all", "--", "--check"])),
        ("clippy", || cargo(&["clippy", "--workspace", "--all-targets", "--locked", "--", "-D", "warnings"])),
        ("test", test),
        ("assets", assets),
        ("layers", layers),
        ("licences", licences::check),
    ];
    let mut summary = Vec::new();
    for (name, step) in steps {
        match step() {
            Ok(()) => summary.push(format!("ok    {name}")),
            Err(e) => {
                summary.push(format!("FAIL  {name}"));
                println!("{}", summary.join("\n"));
                return Err(e);
            }
        }
    }
    println!("{}", summary.join("\n"));
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("ci") => ci(),
        Some("test") => test(),
        Some("layers") => layers(),
        Some("assets") => assets(),
        Some("licences" | "licenses") => licences::check(),
        Some("version") => version::run(args.get(1..).unwrap_or_default()),
        Some(kind @ ("ico" | "icns")) => icons::run(kind, args.get(1..).unwrap_or_default()),
        _ => Err("usage: cargo xtask <ci|test|layers|assets|licences|version|ico|icns>".into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("xtask: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_layer_entry_is_unique() {
        for (i, (name, _)) in LAYERS.iter().enumerate() {
            assert!(LAYERS.iter().skip(i + 1).all(|(n, _)| n != name), "{name} listed twice");
        }
    }
}
