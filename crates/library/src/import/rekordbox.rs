//! Rekordbox XML (`DJ_PLAYLISTS`) parser.

use super::{file_url_to_path, ImportData, ImportError, ImportedPlaylist, ImportedTrack, Result};
use crate::model::StoredCues;
use roxmltree::{Document, Node, ParsingOptions};
use std::collections::HashMap;
use std::path::PathBuf;

const HOT_CUE_SLOTS: usize = 8;
/// Folders nested deeper than this are ignored (hostile input guard).
const MAX_DEPTH: usize = 32;

/// Parse a Rekordbox XML export.
pub fn parse(xml: &str) -> Result<ImportData> {
    let opts = ParsingOptions { allow_dtd: true, ..Default::default() };
    let doc = Document::parse_with_options(xml.trim_start_matches('\u{feff}'), opts)?;
    let root = doc.root_element();
    if root.tag_name().name() != "DJ_PLAYLISTS" {
        return Err(ImportError::Format("not a Rekordbox XML export (missing DJ_PLAYLISTS)".into()));
    }
    let mut data = ImportData::default();
    let mut by_id: HashMap<String, PathBuf> = HashMap::new();

    if let Some(coll) = child(root, "COLLECTION") {
        for t in coll.children().filter(|n| n.has_tag_name("TRACK")) {
            let Some(path) = t.attribute("Location").and_then(file_url_to_path) else {
                data.unresolved += 1;
                continue;
            };
            if let Some(id) = t.attribute("TrackID") {
                by_id.insert(id.to_string(), path.clone());
            }
            data.tracks.push(track(t, path));
        }
    }

    if let Some(pls) = child(root, "PLAYLISTS") {
        for top in pls.children().filter(|n| n.has_tag_name("NODE")) {
            if top.attribute("Type") == Some("1") {
                playlist(top, &[], &by_id, &mut data);
            } else {
                walk(top, &[], &by_id, &mut data, 0);
            }
        }
    }
    Ok(data)
}

fn child<'a, 'b>(n: Node<'a, 'b>, name: &str) -> Option<Node<'a, 'b>> {
    n.children().find(|c| c.has_tag_name(name))
}

fn num(n: Node, attr: &str) -> Option<f64> {
    n.attribute(attr).and_then(|v| v.trim().parse::<f64>().ok()).filter(|v| v.is_finite())
}

fn text(n: Node, attr: &str) -> String {
    n.attribute(attr).unwrap_or_default().trim().to_string()
}

fn track(t: Node, path: PathBuf) -> ImportedTrack {
    let tempo = child(t, "TEMPO");
    let avg = num(t, "AverageBpm").filter(|b| *b > 0.0);
    let tempo_bpm = tempo.and_then(|n| num(n, "Bpm")).filter(|b| *b > 0.0);
    let marks: Vec<Mark> = t
        .children()
        .filter(|n| n.has_tag_name("POSITION_MARK"))
        .filter_map(|m| {
            Some(Mark {
                kind: num(m, "Type").unwrap_or(0.0) as i64,
                start: num(m, "Start")?,
                end: num(m, "End"),
                num: num(m, "Num").unwrap_or(-1.0) as i64,
            })
        })
        .collect();
    ImportedTrack {
        path,
        title: text(t, "Name"),
        artist: text(t, "Artist"),
        album: text(t, "Album"),
        genre: text(t, "Genre"),
        comment: text(t, "Comments"),
        year: num(t, "Year").map(|y| y as i32).filter(|y| *y > 0),
        duration_secs: num(t, "TotalTime").filter(|d| *d > 0.0),
        bpm: avg.or(tempo_bpm).map(|b| b as f32),
        key: Some(text(t, "Tonality")).filter(|k| !k.is_empty()),
        rating: num(t, "Rating").map(|r| (r / 51.0).round().clamp(0.0, 5.0) as u8),
        first_beat: tempo.and_then(|n| num(n, "Inizio")).filter(|s| *s >= 0.0),
        // `Battito` is the beat of the bar the first marker sits on, `Metro` the metre ("4/4").
        first_beat_in_bar: tempo.and_then(|n| {
            let beat = num(n, "Battito")?;
            let per = n.attribute("Metro").and_then(|m| m.split('/').next()?.trim().parse::<u32>().ok())?;
            (beat >= 1.0 && beat <= f64::from(per)).then_some((beat as u32, per))
        }),
        cues: marks_to_cues(&marks),
    }
}

#[derive(Debug, Clone, Copy)]
struct Mark {
    /// 0 cue, 1 fade-in, 2 fade-out, 3 load, 4 loop.
    kind: i64,
    start: f64,
    end: Option<f64>,
    /// Hot cue slot, or -1 for a memory cue.
    num: i64,
}

fn marks_to_cues(marks: &[Mark]) -> Option<StoredCues> {
    let mut hot: Vec<Option<f64>> = vec![None; HOT_CUE_SLOTS];
    let mut memory: Option<f64> = None;
    let mut load: Option<f64> = None;
    let mut saved_loop = None;
    for m in marks.iter().filter(|m| m.start >= 0.0) {
        if m.kind == 4 {
            if let Some(end) = m.end.filter(|e| *e > m.start) {
                if saved_loop.is_none() {
                    saved_loop = Some((m.start, end));
                }
            }
        }
        if m.kind == 3 && load.is_none() {
            load = Some(m.start);
        }
        if m.kind != 0 && m.kind != 4 {
            continue;
        }
        match usize::try_from(m.num) {
            Ok(slot) => {
                if let Some(h) = hot.get_mut(slot) {
                    h.get_or_insert(m.start);
                }
            }
            Err(_) if m.kind == 0 => {
                memory = Some(memory.map_or(m.start, |c: f64| c.min(m.start)));
            }
            Err(_) => {}
        }
    }
    while hot.last() == Some(&None) {
        hot.pop();
    }
    let cue_secs = memory.or(load);
    if hot.is_empty() && cue_secs.is_none() && saved_loop.is_none() {
        return None;
    }
    Some(StoredCues { cue_secs, hot_cues: hot, saved_loop, ..Default::default() })
}

fn walk(
    node: Node,
    prefix: &[String],
    by_id: &HashMap<String, PathBuf>,
    data: &mut ImportData,
    depth: usize,
) {
    if depth > MAX_DEPTH {
        return;
    }
    for n in node.children().filter(|c| c.has_tag_name("NODE")) {
        if n.attribute("Type") == Some("1") {
            playlist(n, prefix, by_id, data);
        } else {
            let mut p = prefix.to_vec();
            p.push(text(n, "Name"));
            walk(n, &p, by_id, data, depth + 1);
        }
    }
}

fn playlist(n: Node, prefix: &[String], by_id: &HashMap<String, PathBuf>, data: &mut ImportData) {
    let mut parts: Vec<&str> = prefix.iter().map(|s| s.as_str()).filter(|s| !s.is_empty()).collect();
    let name = n.attribute("Name").unwrap_or("Playlist").trim();
    parts.push(if name.is_empty() { "Playlist" } else { name });
    let by_location = n.attribute("KeyType") == Some("1");
    let paths = n
        .children()
        .filter(|c| c.has_tag_name("TRACK"))
        .filter_map(|c| {
            let key = c.attribute("Key")?;
            if by_location {
                file_url_to_path(key)
            } else {
                by_id.get(key).cloned()
            }
        })
        .collect();
    data.playlists.push(ImportedPlaylist { name: parts.join(" / "), paths });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    const XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<DJ_PLAYLISTS Version="1.0.0">
  <PRODUCT Name="rekordbox" Version="6.0.0" Company="X"/>
  <COLLECTION Entries="4">
    <TRACK TrackID="1" Name="Song &amp; Dance" Artist="Art" Album="Alb" Genre="House" TotalTime="300"
           Year="2019" AverageBpm="128.00" Tonality="Am" Rating="204" Comments="nice"
           Location="file://localhost/C:/Users/Me/My%20Music/Song%20%26%20Dance.mp3">
      <TEMPO Inizio="0.123" Bpm="128.00" Metro="4/4" Battito="1"/>
      <TEMPO Inizio="60.5" Bpm="130.00" Metro="4/4" Battito="1"/>
      <POSITION_MARK Name="" Type="0" Start="1.5" Num="-1"/>
      <POSITION_MARK Name="" Type="0" Start="0.5" Num="-1"/>
      <POSITION_MARK Name="A" Type="0" Start="10.0" Num="0" Red="1"/>
      <POSITION_MARK Name="" Type="0" Start="20.0" Num="2"/>
      <POSITION_MARK Name="L" Type="4" Start="30.0" End="34.0" Num="-1"/>
      <POSITION_MARK Name="" Type="0" Start="99" Num="9"/>
    </TRACK>
    <TRACK TrackID="2" Location="file://localhost/Users/me/b.mp3"/>
    <TRACK TrackID="3" Name="No location"/>
    <TRACK TrackID="4" Name="Tempo only" AverageBpm="0.00" Location="file:///tmp/c.flac">
      <TEMPO Inizio="0.5" Bpm="90.00"/>
    </TRACK>
  </COLLECTION>
  <PLAYLISTS>
    <NODE Type="0" Name="ROOT" Count="3">
      <NODE Type="0" Name="Sets" Count="1">
        <NODE Name="Friday" Type="1" KeyType="0" Entries="3">
          <TRACK Key="2"/><TRACK Key="1"/><TRACK Key="999"/>
        </NODE>
      </NODE>
      <NODE Name="Empty" Type="1" KeyType="0" Entries="0"/>
      <NODE Name="ByLoc" Type="1" KeyType="1" Entries="1">
        <TRACK Key="file://localhost/tmp/c.flac"/>
      </NODE>
    </NODE>
  </PLAYLISTS>
</DJ_PLAYLISTS>"#;

    #[test]
    fn parses_tracks() {
        let d = parse(XML).unwrap();
        assert_eq!(d.tracks.len(), 3);
        assert_eq!(d.unresolved, 1);
        let t = &d.tracks[0];
        assert_eq!(t.path, Path::new("C:/Users/Me/My Music/Song & Dance.mp3"));
        assert_eq!(t.title, "Song & Dance");
        assert_eq!((t.artist.as_str(), t.album.as_str(), t.genre.as_str()), ("Art", "Alb", "House"));
        assert_eq!(t.year, Some(2019));
        assert_eq!(t.duration_secs, Some(300.0));
        assert_eq!(t.bpm, Some(128.0));
        assert_eq!(t.key.as_deref(), Some("Am"));
        assert_eq!(t.rating, Some(4));
        assert_eq!(t.comment, "nice");
        assert_eq!(t.first_beat, Some(0.123));
        assert_eq!(t.first_beat_in_bar, Some((1, 4)));
        let c = t.cues.as_ref().unwrap();
        assert_eq!(c.cue_secs, Some(0.5));
        assert_eq!(c.hot_cues, vec![Some(10.0), None, Some(20.0)]);
        assert_eq!(c.saved_loop, Some((30.0, 34.0)));
        // Missing attributes.
        let b = &d.tracks[1];
        assert_eq!(b.title, "");
        assert_eq!(b.bpm, None);
        assert_eq!(b.key, None);
        assert_eq!(b.cues, None);
        assert_eq!(b.path, Path::new("/Users/me/b.mp3"));
        // TEMPO fallback for BPM.
        assert_eq!(d.tracks[2].bpm, Some(90.0));
        assert_eq!(d.tracks[2].first_beat, Some(0.5));
    }

    #[test]
    fn parses_playlists() {
        let d = parse(XML).unwrap();
        let names: Vec<_> = d.playlists.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Sets / Friday", "Empty", "ByLoc"]);
        // Unknown track id 999 dropped, order preserved.
        assert_eq!(
            d.playlists[0].paths,
            vec![PathBuf::from("/Users/me/b.mp3"), PathBuf::from("C:/Users/Me/My Music/Song & Dance.mp3")]
        );
        assert!(d.playlists[1].paths.is_empty());
        assert_eq!(d.playlists[2].paths, vec![PathBuf::from("/tmp/c.flac")]);
    }

    #[test]
    fn rejects_other_documents_and_garbage() {
        assert!(matches!(parse("<plist/>"), Err(ImportError::Format(_))));
        assert!(matches!(parse("<DJ_PLAYLISTS><oops"), Err(ImportError::Xml(_))));
        assert!(parse("").is_err());
        let d = parse("<DJ_PLAYLISTS/>").unwrap();
        assert!(d.tracks.is_empty() && d.playlists.is_empty());
    }

    #[test]
    fn deep_nesting_is_bounded() {
        let mut xml = String::from("<DJ_PLAYLISTS><PLAYLISTS><NODE Type=\"0\" Name=\"ROOT\">");
        for _ in 0..200 {
            xml.push_str("<NODE Type=\"0\" Name=\"f\">");
        }
        xml.push_str("<NODE Type=\"1\" Name=\"deep\"/>");
        for _ in 0..200 {
            xml.push_str("</NODE>");
        }
        xml.push_str("</NODE></PLAYLISTS></DJ_PLAYLISTS>");
        let d = parse(&xml).unwrap();
        assert!(d.playlists.is_empty());
    }
}
