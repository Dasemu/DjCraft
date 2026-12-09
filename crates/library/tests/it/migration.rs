//! A database written by an older DjCraft opens, keeps its data and gains the missing flag.

use djcraft_library::{Library, TrackQuery};

/// The `tracks`, `cues`, `playlists` and `roots` tables as DjCraft created them before tracks
/// could be marked missing.
const OLD_SCHEMA: &str = r#"
CREATE TABLE tracks (
    id INTEGER PRIMARY KEY,
    path TEXT NOT NULL UNIQUE,
    title TEXT NOT NULL DEFAULT '',
    artist TEXT NOT NULL DEFAULT '',
    album TEXT NOT NULL DEFAULT '',
    genre TEXT NOT NULL DEFAULT '',
    year INTEGER,
    duration REAL NOT NULL DEFAULT 0,
    bpm REAL,
    key_root INTEGER,
    key_minor INTEGER,
    key_camelot_num INTEGER,
    gain_db REAL NOT NULL DEFAULT 0,
    first_beat REAL NOT NULL DEFAULT 0,
    rating INTEGER NOT NULL DEFAULT 0,
    play_count INTEGER NOT NULL DEFAULT 0,
    last_played INTEGER,
    added INTEGER NOT NULL,
    analyzed INTEGER NOT NULL DEFAULT 0,
    file_size INTEGER NOT NULL DEFAULT 0,
    mtime INTEGER NOT NULL DEFAULT 0,
    bitrate INTEGER,
    comment TEXT NOT NULL DEFAULT '',
    color INTEGER NOT NULL DEFAULT 0,
    waveform BLOB
);
CREATE TABLE playlists (id INTEGER PRIMARY KEY, name TEXT NOT NULL, position INTEGER NOT NULL DEFAULT 0);
CREATE TABLE playlist_tracks (
    playlist_id INTEGER NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
    track_id INTEGER NOT NULL REFERENCES tracks(id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    PRIMARY KEY (playlist_id, track_id)
);
CREATE TABLE cues (track_id INTEGER PRIMARY KEY REFERENCES tracks(id) ON DELETE CASCADE, data TEXT NOT NULL);
CREATE TABLE roots (path TEXT PRIMARY KEY);
INSERT INTO tracks (id, path, title, artist, added, rating) VALUES (7, '/m/old.mp3', 'Old', 'Band', 1, 3);
INSERT INTO cues (track_id, data) VALUES (7, '{"cue_secs":1.5}');
INSERT INTO playlists (id, name) VALUES (1, 'Kept');
INSERT INTO playlist_tracks VALUES (1, 7, 1);
INSERT INTO roots VALUES ('/m');
"#;

#[test]
fn an_old_database_is_upgraded_in_place() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("library.sqlite");
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(OLD_SCHEMA).unwrap();
    }
    let mut lib = Library::open(&path).unwrap();
    let row = lib.track(7).unwrap().expect("the old track is still there");
    assert_eq!((row.title.as_str(), row.rating, row.missing), ("Old", 3, false));
    assert_eq!(lib.cues(7).unwrap().cue_secs, Some(1.5));
    assert_eq!(lib.playlists().unwrap()[0].track_count, 1);
    lib.set_missing(7, true).unwrap();
    drop(lib);

    // Opening again keeps the flag (the upgrade runs once and is harmless after).
    let lib = Library::open(&path).unwrap();
    assert!(lib.track(7).unwrap().unwrap().missing);
    let only = lib.query(&TrackQuery { only_missing: true, ..Default::default() }).unwrap();
    assert_eq!(only.len(), 1);
    assert_eq!(lib.folder_stats().unwrap()[0].missing, 1);
}
