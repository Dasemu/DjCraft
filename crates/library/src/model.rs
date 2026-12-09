//! Library data types.

use djcraft_analysis::Key;
use serde::{Deserialize, Serialize};

/// A track row in the library.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrackRow {
    /// Database id.
    pub id: i64,
    /// Absolute path.
    pub path: String,
    /// Title (falls back to file name).
    pub title: String,
    /// Artist.
    pub artist: String,
    /// Album.
    pub album: String,
    /// Genre.
    pub genre: String,
    /// Year.
    pub year: Option<i32>,
    /// Duration in seconds.
    pub duration_secs: f64,
    /// Detected or tagged BPM.
    pub bpm: Option<f32>,
    /// Musical key.
    pub key: Option<Key>,
    /// Auto gain in dB.
    pub gain_db: f32,
    /// First beat in seconds (beat grid anchor).
    pub first_beat_secs: f64,
    /// Rating 0–5.
    pub rating: u8,
    /// Play count.
    pub play_count: u32,
    /// Last played (unix seconds).
    pub last_played: Option<i64>,
    /// Added (unix seconds).
    pub added: i64,
    /// Whether analysis has run.
    pub analyzed: bool,
    /// File size in bytes.
    pub file_size: u64,
    /// File modification time (unix seconds) at scan.
    pub mtime: i64,
    /// Bitrate in kbps if known.
    pub bitrate_kbps: Option<u32>,
    /// Comment tag.
    pub comment: String,
    /// Colour tag 0xRRGGBB (0 = none).
    pub color: u32,
    /// Library folders: the file was not found at the last scan of its folder (the row and
    /// everything attached to it are kept; see `docs/LIBRARY.md`).
    #[serde(default)]
    pub missing: bool,
}

impl TrackRow {
    /// Key as a Camelot string, or empty.
    pub fn camelot(&self) -> String {
        self.key.map(|k| k.camelot()).unwrap_or_default()
    }

    /// "Artist - Title" display string.
    pub fn display(&self) -> String {
        if self.artist.is_empty() {
            self.title.clone()
        } else {
            format!("{} - {}", self.artist, self.title)
        }
    }
}

/// Playlist.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Playlist {
    /// Id.
    pub id: i64,
    /// Name.
    pub name: String,
    /// Number of tracks.
    pub track_count: u32,
}

/// Sort column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SortBy {
    /// Title A–Z.
    Title,
    /// Artist A–Z.
    Artist,
    /// Album.
    Album,
    /// BPM ascending.
    Bpm,
    /// Key (Camelot order).
    Key,
    /// Duration.
    Duration,
    /// Date added (newest first).
    Added,
    /// Rating (highest first).
    Rating,
    /// Play count.
    PlayCount,
    /// Genre.
    Genre,
}

impl SortBy {
    /// All options in UI order.
    pub const ALL: [SortBy; 10] = [
        SortBy::Title,
        SortBy::Artist,
        SortBy::Album,
        SortBy::Genre,
        SortBy::Bpm,
        SortBy::Key,
        SortBy::Duration,
        SortBy::Added,
        SortBy::Rating,
        SortBy::PlayCount,
    ];

    /// Column label.
    pub fn label(self) -> &'static str {
        match self {
            SortBy::Title => "Title",
            SortBy::Artist => "Artist",
            SortBy::Album => "Album",
            SortBy::Bpm => "BPM",
            SortBy::Key => "Key",
            SortBy::Duration => "Time",
            SortBy::Added => "Added",
            SortBy::Rating => "Rating",
            SortBy::PlayCount => "Plays",
            SortBy::Genre => "Genre",
        }
    }

    /// ORDER BY expression, optionally reversed.
    pub(crate) fn order_sql(self, descending: bool) -> String {
        let base = self.sql();
        if descending {
            base.replace(" ASC", " \u{0}").replace(" DESC", " ASC").replace(" \u{0}", " DESC")
        } else {
            base.to_string()
        }
    }

    pub(crate) fn sql(self) -> &'static str {
        match self {
            SortBy::Title => "title COLLATE NOCASE ASC",
            SortBy::Artist => "artist COLLATE NOCASE ASC, title COLLATE NOCASE ASC",
            SortBy::Album => "album COLLATE NOCASE ASC, title COLLATE NOCASE ASC",
            SortBy::Bpm => "bpm IS NULL, bpm ASC",
            SortBy::Key => "key_camelot_num IS NULL, key_camelot_num ASC, key_minor ASC",
            SortBy::Duration => "duration ASC",
            SortBy::Added => "added DESC",
            SortBy::Rating => "rating DESC, title COLLATE NOCASE ASC",
            SortBy::PlayCount => "play_count DESC",
            SortBy::Genre => "genre COLLATE NOCASE ASC, title COLLATE NOCASE ASC",
        }
    }
}

/// Track search/filter.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrackQuery {
    /// Free text matched against title/artist/album/genre/comment.
    pub text: String,
    /// Restrict to a playlist.
    pub playlist: Option<i64>,
    /// Restrict to a folder prefix.
    pub folder: Option<String>,
    /// BPM range (inclusive).
    pub bpm_range: Option<(f32, f32)>,
    /// Only keys compatible with this one.
    pub compatible_key: Option<Key>,
    /// Sort column.
    pub sort: SortBy,
    /// Reverse the sort.
    pub descending: bool,
    /// Max rows.
    pub limit: usize,
    /// Library folders: only tracks whose file is missing.
    #[serde(default)]
    pub only_missing: bool,
}

impl TrackQuery {
    /// Most rows the browser lists at once (the default `limit`). A bigger collection is listed
    /// up to this many rows and the browser says how many match in all.
    pub const ROW_CAP: usize = 100_000;
}

impl Default for TrackQuery {
    fn default() -> Self {
        Self {
            text: String::new(),
            playlist: None,
            folder: None,
            bpm_range: None,
            compatible_key: None,
            sort: SortBy::Artist,
            descending: false,
            limit: Self::ROW_CAP,
            only_missing: false,
        }
    }
}

/// Stored cue points for a track.
///
/// Every field has a serde default so JSON written by older versions still loads.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StoredCues {
    /// Main cue (seconds).
    pub cue_secs: Option<f64>,
    /// Hot cues (seconds), `None` = empty slot.
    pub hot_cues: Vec<Option<f64>>,
    /// Last loop (start, end) in seconds.
    pub saved_loop: Option<(f64, f64)>,
    /// Per hot cue label/colour, parallel to `hot_cues` (may be shorter).
    pub hot_cue_meta: Vec<CueMeta>,
    /// Saved loop slots, `None` = empty slot.
    pub saved_loops: Vec<Option<SavedLoop>>,
}

/// Label and colour of a hot cue.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CueMeta {
    /// User label (empty = none).
    pub label: String,
    /// Colour as 0xRRGGBB; `None` = the pad's default colour.
    pub color: Option<u32>,
}

/// A saved loop slot.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedLoop {
    /// Loop start (seconds).
    pub start_secs: f64,
    /// Loop end (seconds).
    pub end_secs: f64,
    /// User label (empty = none).
    pub label: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_cues_old_json_still_loads() {
        let old = r#"{"cue_secs":1.5,"hot_cues":[2.0,null,3.0],"saved_loop":[4.0,6.0]}"#;
        let c: StoredCues = serde_json::from_str(old).unwrap();
        assert_eq!(c.cue_secs, Some(1.5));
        assert_eq!(c.hot_cues, vec![Some(2.0), None, Some(3.0)]);
        assert_eq!(c.saved_loop, Some((4.0, 6.0)));
        assert!(c.hot_cue_meta.is_empty());
        assert!(c.saved_loops.is_empty());
        // Even an empty object loads.
        let e: StoredCues = serde_json::from_str("{}").unwrap();
        assert_eq!(e, StoredCues::default());
    }

    #[test]
    fn stored_cues_roundtrip_with_meta_and_loops() {
        let c = StoredCues {
            cue_secs: None,
            hot_cues: vec![Some(1.0), None],
            saved_loop: None,
            hot_cue_meta: vec![CueMeta { label: "Drop".into(), color: Some(0xff0000) }, CueMeta::default()],
            saved_loops: vec![
                None,
                Some(SavedLoop { start_secs: 8.0, end_secs: 12.0, label: "Intro".into() }),
            ],
        };
        let json = serde_json::to_string(&c).unwrap();
        assert_eq!(serde_json::from_str::<StoredCues>(&json).unwrap(), c);
        // Partial meta (only a label) fills the colour with its default.
        let m: CueMeta = serde_json::from_str(r#"{"label":"x"}"#).unwrap();
        assert_eq!(m, CueMeta { label: "x".into(), color: None });
    }
}
