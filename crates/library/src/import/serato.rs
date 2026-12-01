//! Serato crate importer (`_Serato_/Subcrates/*.crate`).
//!
//! A crate is a sequence of records: a 4-byte ASCII tag, a big-endian `u32` length and the
//! payload. `otrk` records contain nested records; the one tagged `ptrk` holds the track
//! path as UTF-16BE, relative to the volume root.

use super::{ImportData, ImportError, ImportedPlaylist, ImportedTrack, Result};
use std::path::{Path, PathBuf};

const MAX_CRATE_BYTES: u64 = 256 * 1024 * 1024;

/// Iterate `(tag, payload)` records; stops at the first truncated record.
fn records(mut buf: &[u8]) -> Vec<([u8; 4], &[u8])> {
    let mut out = Vec::new();
    while let (Some(tag), Some(len)) = (buf.get(..4), buf.get(4..8)) {
        let len = u32::from_be_bytes([len[0], len[1], len[2], len[3]]) as usize;
        let Some(body) = buf.get(8..).and_then(|b| b.get(..len)) else { break };
        out.push(([tag[0], tag[1], tag[2], tag[3]], body));
        buf = buf.get(8 + len..).unwrap_or_default();
    }
    out
}

fn utf16be(b: &[u8]) -> String {
    let units: Vec<u16> = b.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
    String::from_utf16_lossy(&units).trim_end_matches('\0').to_string()
}

/// Parse the track paths (as stored, volume-relative) from a crate file's bytes.
pub fn parse_crate(bytes: &[u8]) -> Vec<String> {
    records(bytes)
        .into_iter()
        .filter(|(tag, _)| tag == b"otrk")
        .filter_map(|(_, body)| {
            records(body).into_iter().find(|(t, _)| t == b"ptrk").map(|(_, p)| utf16be(p))
        })
        .filter(|p| !p.is_empty())
        .collect()
}

/// Crate file name to playlist name (`Parent%%Child.crate` becomes `Parent / Child`).
pub fn crate_name(file_stem: &str) -> String {
    file_stem.split("%%").collect::<Vec<_>>().join(" / ")
}

/// Resolve a volume-relative crate path. Candidates are the folder containing `_Serato_` and
/// each of its ancestors (internal drives store paths relative to `/` or `C:\`, external
/// drives relative to the drive that holds `_Serato_`); the first existing file wins, else the
/// folder containing `_Serato_` is assumed.
pub fn resolve_path(serato_dir: &Path, stored: &str) -> PathBuf {
    let rel = stored.replace('\\', "/");
    let rel = rel.trim_start_matches('/');
    let looks_absolute = rel.as_bytes().get(1) == Some(&b':');
    if looks_absolute {
        return PathBuf::from(rel);
    }
    let Some(volume) = serato_dir.parent() else {
        return PathBuf::from(rel);
    };
    for base in volume.ancestors() {
        let cand = base.join(rel);
        if cand.exists() {
            return cand;
        }
    }
    volume.join(rel)
}

/// Import every crate below `dir`, which may be the `_Serato_` folder or the folder
/// (drive) that contains it.
pub fn scan(dir: &Path) -> Result<ImportData> {
    let serato = if dir.file_name().is_some_and(|n| n == "_Serato_") {
        dir.to_path_buf()
    } else if dir.join("_Serato_").is_dir() {
        dir.join("_Serato_")
    } else {
        return Err(ImportError::Format(format!("no _Serato_ folder found in {}", dir.display())));
    };
    let sub = serato.join("Subcrates");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&sub)
        .map_err(|e| ImportError::Format(format!("cannot read {}: {e}", sub.display())))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("crate")))
        .collect();
    files.sort();
    let mut data = ImportData::default();
    for f in files {
        let too_big = std::fs::metadata(&f).map(|m| m.len() > MAX_CRATE_BYTES).unwrap_or(false);
        let Ok(bytes) = std::fs::read(&f).map_err(|e| log::warn!("serato crate {}: {e}", f.display())) else {
            continue;
        };
        if too_big {
            continue;
        }
        let stem = f.file_stem().and_then(|s| s.to_str()).unwrap_or("Crate");
        let paths: Vec<PathBuf> = parse_crate(&bytes).iter().map(|p| resolve_path(&serato, p)).collect();
        data.tracks.extend(paths.iter().cloned().map(ImportedTrack::from_path));
        data.playlists.push(ImportedPlaylist { name: crate_name(stem), paths });
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(tag: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut v = tag.to_vec();
        v.extend((body.len() as u32).to_be_bytes());
        v.extend(body);
        v
    }

    fn u16be(s: &str) -> Vec<u8> {
        s.encode_utf16().flat_map(|u| u.to_be_bytes()).collect()
    }

    fn track(path: &str) -> Vec<u8> {
        let mut inner = rec(b"ptrk", &u16be(path));
        inner.extend(rec(b"tvcn", &u16be("ignored")));
        rec(b"otrk", &inner)
    }

    fn crate_bytes(paths: &[&str]) -> Vec<u8> {
        let mut v = rec(b"vrsn", &u16be("1.0/Serato ScratchLive Crate"));
        v.extend(rec(b"osrt", &[0, 0, 0, 1]));
        for p in paths {
            v.extend(track(p));
        }
        v
    }

    #[test]
    fn parses_records() {
        let b = crate_bytes(&["Music/a.mp3", "Music/\u{e9}\u{4e16}.flac"]);
        assert_eq!(parse_crate(&b), ["Music/a.mp3", "Music/\u{e9}\u{4e16}.flac"]);
        assert!(parse_crate(&[]).is_empty());
        assert!(parse_crate(&crate_bytes(&[])).is_empty());
    }

    #[test]
    fn truncated_and_hostile_input() {
        let b = crate_bytes(&["Music/a.mp3", "Music/b.mp3"]);
        for cut in 0..b.len() {
            let _ = parse_crate(&b[..cut]); // never panics
        }
        assert_eq!(parse_crate(&b[..b.len() - 3]), ["Music/a.mp3"]);
        // Absurd length.
        let mut bad = b"otrk".to_vec();
        bad.extend(u32::MAX.to_be_bytes());
        bad.extend([1, 2, 3]);
        assert!(parse_crate(&bad).is_empty());
        // Odd-length UTF-16 and lone surrogates do not panic.
        let odd = rec(b"otrk", &rec(b"ptrk", &[0, b'a', 0xd8]));
        assert_eq!(parse_crate(&odd), ["a"]);
        let lone = rec(b"otrk", &rec(b"ptrk", &[0xd8, 0x00, 0, b'a']));
        assert_eq!(parse_crate(&lone).len(), 1);
    }

    #[test]
    fn names() {
        assert_eq!(crate_name("House%%Deep"), "House / Deep");
        assert_eq!(crate_name("Plain"), "Plain");
    }

    #[test]
    fn scans_drive_with_serato_folder() {
        let drive = tempfile::tempdir().unwrap();
        let sub = drive.path().join("_Serato_").join("Subcrates");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::create_dir_all(drive.path().join("Music")).unwrap();
        std::fs::write(drive.path().join("Music/a.mp3"), b"x").unwrap();
        std::fs::write(sub.join("House%%Deep.crate"), crate_bytes(&["Music/a.mp3", "Music\\gone.mp3"]))
            .unwrap();
        std::fs::write(sub.join("Empty.crate"), crate_bytes(&[])).unwrap();
        std::fs::write(sub.join("notes.txt"), b"ignore").unwrap();
        for dir in [drive.path().to_path_buf(), drive.path().join("_Serato_")] {
            let d = scan(&dir).unwrap();
            let names: Vec<_> = d.playlists.iter().map(|p| p.name.as_str()).collect();
            assert_eq!(names, ["Empty", "House / Deep"]);
            let deep = &d.playlists[1].paths;
            assert_eq!(deep[0], drive.path().join("Music/a.mp3"));
            assert_eq!(deep[1], drive.path().join("Music/gone.mp3"));
            assert_eq!(d.tracks.len(), 2);
        }
        assert!(scan(&drive.path().join("Music")).is_err());
    }

    #[test]
    fn windows_drive_paths_are_kept() {
        let r = resolve_path(Path::new("/x/_Serato_"), "C:\\Music\\a.mp3");
        assert_eq!(r, Path::new("C:/Music/a.mp3"));
    }
}
