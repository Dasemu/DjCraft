//! DjCraft music library: SQLite database, folder scanning, tag reading, playlists,
//! cue storage and background analysis.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod build_info;
pub mod db;
pub mod model;
pub mod paths;
pub mod scanner;
pub mod tags;

pub use db::Library;
pub use model::{Playlist, SortBy, TrackQuery, TrackRow};
pub use scanner::{ScanEvent, Scanner};
