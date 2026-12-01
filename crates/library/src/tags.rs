//! Metadata (ID3/Vorbis/MP4) reading via `lofty`.

use lofty::file::{AudioFile, TaggedFileExt};
use lofty::tag::{Accessor, ItemKey};
use std::path::Path;

/// Tags read from a file.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FileTags {
    /// Title.
    pub title: String,
    /// Artist.
    pub artist: String,
    /// Album.
    pub album: String,
    /// Genre.
    pub genre: String,
    /// Year.
    pub year: Option<i32>,
    /// Comment.
    pub comment: String,
    /// BPM from tags.
    pub bpm: Option<f32>,
    /// Initial key from tags (raw string).
    pub key: Option<String>,
    /// Duration in seconds from the container.
    pub duration_secs: f64,
    /// Bitrate in kbps.
    pub bitrate_kbps: Option<u32>,
}

/// Read tags from a file. Never fails hard: missing tags yield defaults and the
/// title falls back to the file stem.
pub fn read_tags(path: &Path) -> FileTags {
    let mut out = FileTags {
        title: path.file_stem().and_then(|s| s.to_str()).unwrap_or("Unknown").to_string(),
        ..Default::default()
    };
    let Ok(tagged) = lofty::read_from_path(path) else {
        return out;
    };
    let props = tagged.properties();
    out.duration_secs = props.duration().as_secs_f64();
    out.bitrate_kbps = props.audio_bitrate();
    let tag = tagged.primary_tag().or_else(|| tagged.first_tag());
    if let Some(tag) = tag {
        if let Some(t) = tag.title() {
            if !t.trim().is_empty() {
                out.title = t.to_string();
            }
        }
        out.artist = tag.artist().map(|s| s.to_string()).unwrap_or_default();
        out.album = tag.album().map(|s| s.to_string()).unwrap_or_default();
        out.genre = tag.genre().map(|s| s.to_string()).unwrap_or_default();
        out.year = tag.year().map(|y| y as i32);
        out.comment = tag.comment().map(|s| s.to_string()).unwrap_or_default();
        out.bpm =
            tag.get_string(&ItemKey::Bpm).and_then(|s| s.trim().parse::<f32>().ok()).filter(|b| *b > 0.0);
        out.key =
            tag.get_string(&ItemKey::InitialKey).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    }
    out
}

/// Parse an `initialkey` tag (`"Am"`, `"F#m"`, `"Dbmaj"`, `"8A"`) into a key.
pub fn parse_key_tag(s: &str) -> Option<djcraft_analysis::Key> {
    use djcraft_analysis::Key;
    let s = s.trim();
    if let Some(k) = Key::from_camelot(s) {
        return Some(k);
    }
    let mut chars = s.chars();
    let root_letter = chars.next()?.to_ascii_uppercase();
    let mut root: i32 = match root_letter {
        'C' => 0,
        'D' => 2,
        'E' => 4,
        'F' => 5,
        'G' => 7,
        'A' => 9,
        'B' => 11,
        _ => return None,
    };
    let rest: String = chars.collect();
    let mut rest = rest.as_str();
    if let Some(r) = rest.strip_prefix('#') {
        root += 1;
        rest = r;
    } else if let Some(r) = rest.strip_prefix('b') {
        root -= 1;
        rest = r;
    } else if let Some(r) = rest.strip_prefix('♯') {
        root += 1;
        rest = r;
    } else if let Some(r) = rest.strip_prefix('♭') {
        root -= 1;
        rest = r;
    }
    let rest = rest.trim().to_ascii_lowercase();
    let minor = rest == "m" || rest.starts_with("min") || rest == "-";
    Some(Key::new(root.rem_euclid(12) as u8, minor))
}

#[cfg(test)]
mod tests {
    use super::*;
    use djcraft_analysis::Key;

    #[test]
    fn parses_key_tags() {
        assert_eq!(parse_key_tag("Am"), Some(Key::new(9, true)));
        assert_eq!(parse_key_tag("F#m"), Some(Key::new(6, true)));
        assert_eq!(parse_key_tag("Db"), Some(Key::new(1, false)));
        assert_eq!(parse_key_tag("Dbmaj"), Some(Key::new(1, false)));
        assert_eq!(parse_key_tag("8A"), Some(Key::new(9, true)));
        assert_eq!(parse_key_tag("Cmin"), Some(Key::new(0, true)));
        assert_eq!(parse_key_tag("X"), None);
    }

    #[test]
    fn untagged_wav_falls_back_to_filename() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("My Song.wav");
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: 44_100,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut w = hound::WavWriter::create(&path, spec).unwrap();
        for _ in 0..44_100 {
            w.write_sample(0i16).unwrap();
            w.write_sample(0i16).unwrap();
        }
        w.finalize().unwrap();
        let t = read_tags(&path);
        assert_eq!(t.title, "My Song");
        assert!((t.duration_secs - 1.0).abs() < 0.05);
    }
}
