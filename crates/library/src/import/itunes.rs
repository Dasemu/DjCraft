//! iTunes / Apple Music `Library.xml` (property list) parser.

use super::{file_url_to_path, ImportData, ImportError, ImportedPlaylist, ImportedTrack, Result};
use roxmltree::{Document, Node, ParsingOptions};
use std::collections::HashMap;
use std::path::PathBuf;

const MAX_DEPTH: usize = 16;

#[derive(Debug, Clone, PartialEq)]
enum Plist {
    Dict(Vec<(String, Plist)>),
    Array(Vec<Plist>),
    Text(String),
    Int(i64),
    Real(f64),
    Bool(bool),
    Other,
}

impl Plist {
    fn get(&self, key: &str) -> Option<&Plist> {
        match self {
            Plist::Dict(d) => d.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    fn text(&self, key: &str) -> String {
        match self.get(key) {
            Some(Plist::Text(s)) => s.trim().to_string(),
            _ => String::new(),
        }
    }
    fn int(&self, key: &str) -> Option<i64> {
        match self.get(key) {
            Some(Plist::Int(i)) => Some(*i),
            Some(Plist::Real(r)) if r.is_finite() => Some(*r as i64),
            _ => None,
        }
    }
    fn flag(&self, key: &str) -> bool {
        matches!(self.get(key), Some(Plist::Bool(true)))
    }
}

fn value(n: Node, depth: usize) -> Plist {
    if depth > MAX_DEPTH {
        return Plist::Other;
    }
    let txt = || n.text().unwrap_or_default().trim().to_string();
    match n.tag_name().name() {
        "dict" => {
            let mut out = Vec::new();
            let mut key: Option<String> = None;
            for c in n.children().filter(|c| c.is_element()) {
                if c.has_tag_name("key") {
                    key = Some(c.text().unwrap_or_default().to_string());
                } else if let Some(k) = key.take() {
                    out.push((k, value(c, depth + 1)));
                }
            }
            Plist::Dict(out)
        }
        "array" => {
            Plist::Array(n.children().filter(|c| c.is_element()).map(|c| value(c, depth + 1)).collect())
        }
        "string" => Plist::Text(n.text().unwrap_or_default().to_string()),
        "integer" => txt().parse().map(Plist::Int).unwrap_or(Plist::Other),
        "real" => txt().parse().map(Plist::Real).unwrap_or(Plist::Other),
        "true" => Plist::Bool(true),
        "false" => Plist::Bool(false),
        _ => Plist::Other,
    }
}

/// Parse an iTunes / Apple Music library export.
pub fn parse(xml: &str) -> Result<ImportData> {
    let opts = ParsingOptions { allow_dtd: true, ..Default::default() };
    let doc = Document::parse_with_options(xml.trim_start_matches('\u{feff}'), opts)?;
    let root = doc.root_element();
    if root.tag_name().name() != "plist" {
        return Err(ImportError::Format("not an iTunes library (missing plist)".into()));
    }
    let Some(top) = root.children().find(|c| c.is_element()).map(|c| value(c, 0)) else {
        return Err(ImportError::Format("empty property list".into()));
    };
    let mut data = ImportData::default();
    let mut by_id: HashMap<i64, PathBuf> = HashMap::new();

    if let Some(Plist::Dict(tracks)) = top.get("Tracks") {
        for (_, t) in tracks {
            let path = match t.get("Location") {
                Some(Plist::Text(loc)) => file_url_to_path(loc),
                _ => None,
            };
            let Some(path) = path else {
                data.unresolved += 1;
                continue;
            };
            if let Some(id) = t.int("Track ID") {
                by_id.insert(id, path.clone());
            }
            data.tracks.push(ImportedTrack {
                path,
                title: t.text("Name"),
                artist: t.text("Artist"),
                album: t.text("Album"),
                genre: t.text("Genre"),
                comment: t.text("Comments"),
                year: t.int("Year").and_then(|y| i32::try_from(y).ok()).filter(|y| *y > 0),
                duration_secs: t.int("Total Time").filter(|ms| *ms > 0).map(|ms| ms as f64 / 1000.0),
                bpm: t.int("BPM").filter(|b| *b > 0).map(|b| b as f32),
                rating: t.int("Rating").map(|r| (r / 20).clamp(0, 5) as u8),
                ..Default::default()
            });
        }
    }

    if let Some(Plist::Array(lists)) = top.get("Playlists") {
        let mut names: HashMap<String, (String, String)> = HashMap::new();
        for l in lists {
            let pid = l.text("Playlist Persistent ID");
            if !pid.is_empty() {
                names.insert(pid, (l.text("Name"), l.text("Parent Persistent ID")));
            }
        }
        for l in lists {
            if l.flag("Folder") || l.flag("Master") || l.int("Distinguished Kind").is_some() {
                continue;
            }
            let mut parts = vec![l.text("Name")];
            let mut parent = l.text("Parent Persistent ID");
            for _ in 0..MAX_DEPTH {
                let Some((name, up)) = names.get(&parent) else { break };
                parts.push(name.clone());
                parent = up.clone();
            }
            parts.reverse();
            parts.retain(|p| !p.is_empty());
            let name = if parts.is_empty() { "Playlist".to_string() } else { parts.join(" / ") };
            let paths = match l.get("Playlist Items") {
                Some(Plist::Array(items)) => items
                    .iter()
                    .filter_map(|i| i.int("Track ID"))
                    .filter_map(|id| by_id.get(&id).cloned())
                    .collect(),
                _ => Vec::new(),
            };
            data.playlists.push(ImportedPlaylist { name, paths });
        }
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    const XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Major Version</key><integer>1</integer>
  <key>Tracks</key>
  <dict>
    <key>101</key>
    <dict>
      <key>Track ID</key><integer>101</integer>
      <key>Name</key><string>Tom &amp; Jerry</string>
      <key>Artist</key><string>Cat</string>
      <key>Album</key><string>Chase</string>
      <key>Genre</key><string>Pop</string>
      <key>Year</key><integer>1999</integer>
      <key>Total Time</key><integer>215500</integer>
      <key>BPM</key><integer>120</integer>
      <key>Rating</key><integer>80</integer>
      <key>Comments</key><string>hi</string>
      <key>Location</key><string>file://localhost/C:/Users/Me/Music/Tom%20&amp;%20Jerry.mp3</string>
    </dict>
    <key>102</key>
    <dict>
      <key>Track ID</key><integer>102</integer>
      <key>Name</key><string>Plain</string>
      <key>Location</key><string>file:///Users/me/Music/plain.m4a</string>
    </dict>
    <key>103</key>
    <dict>
      <key>Track ID</key><integer>103</integer>
      <key>Name</key><string>Radio</string>
      <key>Location</key><string>http://example.com/stream</string>
    </dict>
    <key>104</key>
    <dict><key>Track ID</key><integer>104</integer><key>Name</key><string>Cloud</string></dict>
  </dict>
  <key>Playlists</key>
  <array>
    <dict>
      <key>Name</key><string>Library</string>
      <key>Master</key><true/>
      <key>Playlist Persistent ID</key><string>AA</string>
      <key>Playlist Items</key><array><dict><key>Track ID</key><integer>101</integer></dict></array>
    </dict>
    <dict>
      <key>Name</key><string>Music</string>
      <key>Distinguished Kind</key><integer>4</integer>
      <key>Playlist Persistent ID</key><string>BB</string>
    </dict>
    <dict>
      <key>Name</key><string>Parties</string>
      <key>Playlist Persistent ID</key><string>F1</string>
      <key>Folder</key><true/>
    </dict>
    <dict>
      <key>Name</key><string>Summer</string>
      <key>Playlist Persistent ID</key><string>P1</string>
      <key>Parent Persistent ID</key><string>F1</string>
      <key>Playlist Items</key>
      <array>
        <dict><key>Track ID</key><integer>102</integer></dict>
        <dict><key>Track ID</key><integer>101</integer></dict>
        <dict><key>Track ID</key><integer>103</integer></dict>
      </array>
    </dict>
    <dict>
      <key>Name</key><string>Empty</string>
      <key>Playlist Persistent ID</key><string>P2</string>
    </dict>
  </array>
</dict>
</plist>"#;

    #[test]
    fn parses_tracks_and_playlists() {
        let d = parse(XML).unwrap();
        assert_eq!(d.tracks.len(), 2);
        assert_eq!(d.unresolved, 2); // stream + no location
        let t = &d.tracks[0];
        assert_eq!(t.path, Path::new("C:/Users/Me/Music/Tom & Jerry.mp3"));
        assert_eq!(t.title, "Tom & Jerry");
        assert_eq!(t.year, Some(1999));
        assert_eq!(t.duration_secs, Some(215.5));
        assert_eq!(t.bpm, Some(120.0));
        assert_eq!(t.rating, Some(4));
        assert_eq!(d.tracks[1].rating, None);
        assert_eq!(d.tracks[1].path, Path::new("/Users/me/Music/plain.m4a"));
        let names: Vec<_> = d.playlists.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Parties / Summer", "Empty"]);
        assert_eq!(d.playlists[0].paths.len(), 2);
        assert_eq!(d.playlists[0].paths[0], Path::new("/Users/me/Music/plain.m4a"));
        assert!(d.playlists[1].paths.is_empty());
    }

    #[test]
    fn rejects_garbage_and_survives_cycles() {
        assert!(matches!(parse("<DJ_PLAYLISTS/>"), Err(ImportError::Format(_))));
        assert!(parse("<plist><dict>").is_err());
        assert!(matches!(parse("<plist></plist>"), Err(ImportError::Format(_))));
        let cyc = r#"<plist><dict><key>Playlists</key><array>
          <dict><key>Name</key><string>A</string><key>Playlist Persistent ID</key><string>1</string><key>Parent Persistent ID</key><string>2</string></dict>
          <dict><key>Name</key><string>B</string><key>Playlist Persistent ID</key><string>2</string><key>Parent Persistent ID</key><string>1</string></dict>
        </array></dict></plist>"#;
        assert_eq!(parse(cyc).unwrap().playlists.len(), 2);
        // Dict without Tracks / Playlists.
        assert!(parse("<plist><dict/></plist>").unwrap().tracks.is_empty());
    }
}
