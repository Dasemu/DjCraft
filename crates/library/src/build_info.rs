//! Build identity, compiled in from the variables `packaging/env.sh` and the release workflow set
//! (`DJCRAFT_VERSION`, `DJCRAFT_BUILD_SHA`, `DJCRAFT_BUILD_DATE`). A plain `cargo build` has none
//! of them and reports the crate version alone.

/// The release version: `DJCRAFT_VERSION` at build time, else the workspace version.
pub const VERSION: &str = match option_env!("DJCRAFT_VERSION") {
    Some(v) if !v.is_empty() => v,
    _ => env!("CARGO_PKG_VERSION"),
};

/// The commit the build is from, when the build was told.
pub fn commit() -> Option<&'static str> {
    option_env!("DJCRAFT_BUILD_SHA").filter(|s| !s.is_empty())
}

/// The UTC build date (YYYY-MM-DD), when the build was told.
pub fn date() -> Option<&'static str> {
    option_env!("DJCRAFT_BUILD_DATE").filter(|s| !s.is_empty())
}

/// `VERSION`, followed by the short commit and the build date when they are known, e.g.
/// `0.2.0 (1a2b3c4d5e6f, 2026-12-01)`.
pub fn describe() -> String {
    let short = commit().map(|c| c.get(..12).unwrap_or(c));
    match (short, date()) {
        (Some(c), Some(d)) => format!("{VERSION} ({c}, {d})"),
        (Some(c), None) => format!("{VERSION} ({c})"),
        (None, Some(d)) => format!("{VERSION} ({d})"),
        (None, None) => VERSION.to_string(),
    }
}
