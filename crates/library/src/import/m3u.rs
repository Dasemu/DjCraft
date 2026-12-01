//! M3U / M3U8 playlist import.

use super::{file_url_to_path, ImportData, ImportedPlaylist, ImportedTrack, Result};
use std::path::{Path, PathBuf};

/// Decode playlist bytes: UTF-8 (with optional BOM), falling back to Latin-1 for legacy `.m3u`.
fn decode(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes);
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => bytes.iter().map(|b| *b as char).collect(),
    }
}

/// Read and parse a playlist file. Relative entries are resolved against its folder.
pub fn read(path: &Path) -> Result<ImportData> {
    let bytes = std::fs::read(path)?;
    let base = path.parent().unwrap_or_else(|| Path::new("."));
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("Playlist");
    Ok(parse(&bytes, base, stem))
}

/// Parse playlist bytes. `base` resolves relative entries, `default_name` names the playlist
/// when the file has no `#PLAYLIST:` line.
pub fn parse(bytes: &[u8], base: &Path, default_name: &str) -> ImportData {
    let text = decode(bytes);
    let mut data = ImportData::default();
    let mut name = default_name.to_string();
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut info: Option<(Option<f64>, String, String)> = None;

    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if let Some(rest) = line.strip_prefix('#') {
            if let Some(n) = rest.strip_prefix("PLAYLIST:") {
                if !n.trim().is_empty() {
                    name = n.trim().to_string();
                }
            } else if let Some(x) = rest.strip_prefix("EXTINF:") {
                let (dur, title) = x.split_once(',').unwrap_or((x, ""));
                let dur =
                    dur.split_whitespace().next().and_then(|d| d.parse::<f64>().ok()).filter(|d| *d > 0.0);
                let title = title.trim();
                let (artist, title) = match title.split_once(" - ") {
                    Some((a, t)) => (a.trim().to_string(), t.trim().to_string()),
                    None => (String::new(), title.to_string()),
                };
                info = Some((dur, artist, title));
            }
            continue;
        }
        let meta = info.take();
        let Some(path) = entry_path(line, base) else {
            data.unresolved += 1;
            continue;
        };
        let mut t = ImportedTrack::from_path(path.clone());
        if let Some((dur, artist, title)) = meta {
            t.duration_secs = dur;
            t.artist = artist;
            t.title = title;
        }
        if !data.tracks.iter().any(|x| x.path == path) {
            data.tracks.push(t);
        }
        paths.push(path);
    }
    data.playlists.push(ImportedPlaylist { name, paths });
    data
}

fn entry_path(line: &str, base: &Path) -> Option<PathBuf> {
    if line.get(..5).is_some_and(|h| h.eq_ignore_ascii_case("file:")) {
        return file_url_to_path(line);
    }
    if line.contains("://") {
        return None; // stream
    }
    let mut s = line.to_string();
    if s.contains('\\') && !s.contains('/') {
        s = s.replace('\\', "/");
    }
    let p = PathBuf::from(&s);
    let drive = s.as_bytes().get(1) == Some(&b':');
    Some(if p.is_absolute() || drive { p } else { base.join(p) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extended_playlist() {
        let m = "\u{feff}#EXTM3U\n#PLAYLIST:My Mix\n#EXTINF:215,Some Artist - Some Title\nsub/a.mp3\r\n\n#EXTINF:-1,Just Title\n/abs/b.flac\n# comment\nhttp://radio.example/stream\nfile:///C:/Music/c%20d.mp3\n";
        let d = parse(m.as_bytes(), Path::new("/lists"), "file");
        assert_eq!(d.playlists.len(), 1);
        assert_eq!(d.playlists[0].name, "My Mix");
        assert_eq!(d.unresolved, 1);
        // Compared as paths, not text: joining onto the playlist folder uses the platform's separator.
        let expected = ["/lists/sub/a.mp3", "/abs/b.flac", "C:/Music/c d.mp3"].map(PathBuf::from);
        assert_eq!(d.playlists[0].paths, expected);
        assert_eq!(d.tracks[0].artist, "Some Artist");
        assert_eq!(d.tracks[0].title, "Some Title");
        assert_eq!(d.tracks[0].duration_secs, Some(215.0));
        assert_eq!(d.tracks[1].title, "Just Title");
        assert_eq!(d.tracks[1].duration_secs, None);
        assert_eq!(d.tracks[2].title, "");
    }

    #[test]
    fn plain_latin1_windows_and_empty() {
        let d = parse(b"Music\\caf\xe9.mp3\nC:\\Users\\me\\x.mp3\n", Path::new("/b"), "old");
        assert_eq!(d.playlists[0].name, "old");
        assert_eq!(d.playlists[0].paths[0], Path::new("/b/Music/caf\u{e9}.mp3"));
        assert_eq!(d.playlists[0].paths[1], Path::new("C:/Users/me/x.mp3"));
        let e = parse(b"", Path::new("/b"), "empty");
        assert!(e.playlists[0].paths.is_empty() && e.tracks.is_empty());
        let only_header = parse(b"#EXTM3U\n#EXTINF:1,a\n", Path::new("/b"), "x");
        assert!(only_header.tracks.is_empty());
    }

    #[test]
    fn duplicate_entries_keep_order_but_one_track() {
        let d = parse(b"a.mp3\nb.mp3\na.mp3\n", Path::new("/"), "d");
        assert_eq!(d.tracks.len(), 2);
        assert_eq!(d.playlists[0].paths.len(), 3);
    }
}
