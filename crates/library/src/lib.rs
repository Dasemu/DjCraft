#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unimplemented,
    clippy::todo,
    clippy::unreachable
)]
//! DjCraft music library: SQLite database, folder scanning, tag reading, playlists,
//! cue storage and background analysis.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod build_info;
pub mod db;
pub mod folders; // Library folders: missing tracks, relinking, folder tree
pub mod import;
pub mod mix_points;
pub mod model;
pub mod paths;
pub mod queue;
pub mod scanner;
pub mod smart;
pub mod tags;
pub mod tempo_maps;
pub mod video;

pub use db::Library;
pub use folders::{FolderNode, FolderStats};
pub use model::{Playlist, SortBy, TrackQuery, TrackRow};
pub use scanner::{ScanEvent, ScanProgress, Scanner};
pub use smart::{Field, Operator, Rule, SmartPlaylist};
