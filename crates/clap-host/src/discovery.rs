//! Plugin discovery with a scan cache.
//!
//! Scanning a plugin means loading its library and running its entry point, which is slow for
//! some plugins and fatal for broken ones. The cache (a JSON file the application chooses) keeps
//! every bundle's descriptors, or the reason it failed, keyed by the bundle's size and modification
//! time, so unchanged bundles are never loaded again at startup. Before a bundle is loaded, the
//! cache records that it is being scanned; if DjCraft crashes inside the plugin, the next scan
//! finds that mark and lists the bundle as failed instead of loading it again. A forced rescan
//! retries everything.

use crate::ffi::Bundle;
use crate::scan;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

/// Cache format version; a cache of another version is ignored.
const CACHE_VERSION: u32 = 1;
/// Largest cache file read (hostile-input cap).
const MAX_CACHE_BYTES: u64 = 16 << 20;
/// A bundle that takes longer than this to scan is reported (and, like every result, cached).
const SLOW_SCAN: Duration = Duration::from_secs(3);

/// One plugin a scan found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginDescriptor {
    /// The CLAP plugin id (reverse-DNS, e.g. `com.vendor.reverb`).
    pub id: String,
    pub name: String,
    pub vendor: String,
    pub version: String,
    pub description: String,
    pub features: Vec<String>,
    /// The `.clap` file or bundle it lives in.
    pub path: PathBuf,
}

impl PluginDescriptor {
    fn has_feature(&self, f: &str) -> bool {
        self.features.iter().any(|x| x.eq_ignore_ascii_case(f))
    }

    /// Whether the plugin says it is an audio effect (DjCraft hosts effects only). Plugins that
    /// declare no features are given the benefit of the doubt; their audio ports decide when
    /// they are loaded.
    pub fn is_effect(&self) -> bool {
        self.has_feature("audio-effect") || (self.features.is_empty() && !self.has_feature("instrument"))
    }
}

/// A bundle that could not be scanned, or a plugin that cannot be used.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanFailure {
    pub path: PathBuf,
    pub reason: String,
}

/// The result of a scan.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScanReport {
    /// Every plugin found, sorted by name; the first bundle providing an id wins.
    pub plugins: Vec<PluginDescriptor>,
    pub failures: Vec<ScanFailure>,
    /// Bundles answered from the cache without loading them.
    pub cached: usize,
    /// Bundles loaded during this scan.
    pub loaded: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Fingerprint {
    size: u64,
    modified_ns: u128,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Entry {
    path: PathBuf,
    fingerprint: Fingerprint,
    result: Result<Vec<PluginDescriptor>, String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Cache {
    version: u32,
    entries: Vec<Entry>,
    /// The bundle being loaded when the cache was last written: set means that scan never
    /// finished, most likely because the plugin crashed the process.
    scanning: Option<PathBuf>,
}

impl Cache {
    fn read(path: &Path) -> Cache {
        let ok = std::fs::metadata(path).is_ok_and(|m| m.len() <= MAX_CACHE_BYTES);
        let text = if ok { std::fs::read_to_string(path).unwrap_or_default() } else { String::new() };
        match serde_json::from_str::<Cache>(&text) {
            Ok(c) if c.version == CACHE_VERSION => c,
            _ => Cache { version: CACHE_VERSION, ..Cache::default() },
        }
    }

    fn write(&self, path: &Path) {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match serde_json::to_string_pretty(self) {
            Ok(text) => {
                if let Err(e) = std::fs::write(path, text) {
                    log::warn!("cannot write the CLAP scan cache {}: {e}", path.display());
                }
            }
            Err(e) => log::warn!("cannot encode the CLAP scan cache: {e}"),
        }
    }
}

/// Size and modification time of the binary a bundle loads.
fn fingerprint(bundle: &Path) -> Option<Fingerprint> {
    let exe = scan::bundle_executable(bundle)?;
    let md = std::fs::metadata(exe).ok()?;
    let modified_ns =
        md.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
    Some(Fingerprint { size: md.len(), modified_ns })
}

/// Loads one bundle and reads its descriptors (main thread). The library is unloaded again when
/// nothing else uses it.
pub fn load_bundle(path: &Path) -> Result<Vec<PluginDescriptor>, String> {
    let bundle = Bundle::load(path).map_err(|e| e.to_string())?;
    let found: Vec<PluginDescriptor> = bundle
        .descriptors()
        .into_iter()
        .map(|d| PluginDescriptor {
            id: d.id,
            name: d.name,
            vendor: d.vendor,
            version: d.version,
            description: d.description,
            features: d.features,
            path: path.to_path_buf(),
        })
        .collect();
    if found.is_empty() {
        return Err("the bundle provides no plugins".into());
    }
    Ok(found)
}

/// Scans `dirs` for CLAP plugins, answering unchanged bundles from the cache at `cache_file`
/// (when given) and updating it. With `force`, every bundle is loaded again, including those that
/// crashed a previous scan. Runs plugin code: call on the main thread.
pub fn scan_plugins(dirs: &[PathBuf], cache_file: Option<&Path>, force: bool) -> ScanReport {
    let mut cache =
        cache_file.map(Cache::read).unwrap_or_else(|| Cache { version: CACHE_VERSION, ..Cache::default() });
    let crashed = cache.scanning.take();
    let mut report = ScanReport::default();
    let mut entries: Vec<Entry> = Vec::new();
    for path in scan::find_bundles(dirs) {
        let Some(fp) = fingerprint(&path) else {
            report.failures.push(ScanFailure { path, reason: "no loadable binary in the bundle".into() });
            continue;
        };
        let known = cache.entries.iter().find(|e| e.path == path && e.fingerprint == fp);
        let result = match known {
            Some(e) if !force => {
                report.cached += 1;
                e.result.clone()
            }
            _ if !force && crashed.as_deref() == Some(path.as_path()) => {
                Err("DjCraft stopped while scanning this plugin; it is skipped until you rescan".to_string())
            }
            _ => {
                if let Some(cf) = cache_file {
                    // Written before the plugin runs, so a crash inside it is remembered.
                    let mark = Cache {
                        version: CACHE_VERSION,
                        entries: entries.clone(),
                        scanning: Some(path.clone()),
                    };
                    mark.write(cf);
                }
                let started = Instant::now();
                let r = load_bundle(&path);
                if started.elapsed() > SLOW_SCAN {
                    log::warn!("CLAP plugin {} took {:?} to scan", path.display(), started.elapsed());
                }
                report.loaded += 1;
                r
            }
        };
        match &result {
            Ok(found) => {
                for d in found {
                    match report.plugins.iter().find(|p| p.id == d.id) {
                        Some(first) => report.failures.push(ScanFailure {
                            path: d.path.clone(),
                            reason: format!(
                                "duplicate plugin id {} (already in {})",
                                d.id,
                                first.path.display()
                            ),
                        }),
                        None => report.plugins.push(d.clone()),
                    }
                }
            }
            Err(reason) => report.failures.push(ScanFailure { path: path.clone(), reason: reason.clone() }),
        }
        entries.push(Entry { path, fingerprint: fp, result });
    }
    if let Some(cf) = cache_file {
        Cache { version: CACHE_VERSION, entries, scanning: None }.write(cf);
    }
    report.plugins.sort_by_key(|d| d.name.to_lowercase());
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("djcraft-clap-cache-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir(&d).unwrap();
        d
    }

    #[test]
    fn broken_bundles_are_failures_and_are_not_reloaded_while_unchanged() {
        let d = tmp("broken");
        let plugins = d.join("plugins");
        std::fs::create_dir(&plugins).unwrap();
        std::fs::write(plugins.join("garbage.clap"), b"\x7fELF this is not a plugin \x00\x01").unwrap();
        std::fs::write(plugins.join("empty.clap"), b"").unwrap();
        let cache = d.join("cache.json");
        let first = scan_plugins(std::slice::from_ref(&plugins), Some(&cache), false);
        assert!(first.plugins.is_empty());
        assert_eq!(first.failures.len(), 2);
        assert_eq!(first.loaded, 2);
        let again = scan_plugins(std::slice::from_ref(&plugins), Some(&cache), false);
        assert_eq!((again.loaded, again.cached), (0, 2), "answered from the cache");
        assert_eq!(again.failures, first.failures);
        let forced = scan_plugins(std::slice::from_ref(&plugins), Some(&cache), true);
        assert_eq!(forced.loaded, 2);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_bundle_that_crashed_the_last_scan_is_skipped_until_forced() {
        let d = tmp("crash");
        let plugins = d.join("plugins");
        std::fs::create_dir(&plugins).unwrap();
        let bad = plugins.join("crasher.clap");
        std::fs::write(&bad, b"not a plugin").unwrap();
        let cache = d.join("cache.json");
        // What the cache looks like when the process died while loading `bad`.
        Cache { version: CACHE_VERSION, entries: Vec::new(), scanning: Some(bad.clone()) }.write(&cache);
        let r = scan_plugins(std::slice::from_ref(&plugins), Some(&cache), false);
        assert_eq!(r.loaded, 0, "the crasher is not loaded again");
        assert!(r.failures.iter().any(|f| f.path == bad && f.reason.contains("rescan")));
        let forced = scan_plugins(std::slice::from_ref(&plugins), Some(&cache), true);
        assert_eq!(forced.loaded, 1);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_corrupt_cache_is_ignored() {
        let d = tmp("corrupt");
        let cache = d.join("cache.json");
        std::fs::write(&cache, b"{ not json").unwrap();
        let r = scan_plugins(&[d.join("none")], Some(&cache), false);
        assert_eq!(r, ScanReport::default());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn effects_are_told_apart_from_instruments() {
        let mut d = PluginDescriptor {
            id: "x".into(),
            name: "x".into(),
            vendor: String::new(),
            version: String::new(),
            description: String::new(),
            features: vec!["instrument".into(), "synthesizer".into()],
            path: PathBuf::new(),
        };
        assert!(!d.is_effect());
        d.features = vec!["audio-effect".into(), "reverb".into()];
        assert!(d.is_effect());
    }
}
