# Library: smart playlists and import/export

## Supported audio files

The scanner adds, and the decks load, files with these extensions (`djcraft_analysis::decode::
SUPPORTED_EXTENSIONS`); a file's contents, not its extension, decide how it is decoded:

| Format | Extensions | Decoded by |
| --- | --- | --- |
| WAV, AIFF | `.wav`, `.wave`, `.aif`, `.aiff` | Symphonia |
| FLAC | `.flac` | Symphonia |
| MP3 | `.mp3` | Symphonia |
| AAC-LC, ALAC in MP4 | `.m4a`, `.mp4`, `.m4v`, `.mov`, `.aac` | Symphonia (HE-AAC plays without its high band) |
| Ogg Vorbis | `.ogg`, `.oga` | Symphonia |
| Ogg Opus | `.opus`, `.ogg` | craft-audio |
| Matroska, WebM | `.mkv`, `.mka`, `.webm` | Vorbis, FLAC, AAC, MP3: Symphonia; Opus, AC-3, E-AC-3: craft-audio |
| Opus, AC-3, E-AC-3 in MP4 | `.mp4`, `.m4a`, `.m4v`, `.mov` | craft-audio |
| AC-3, E-AC-3 streams | `.ac3`, `.eac3` | craft-audio |

Surround files are folded down to stereo. Tags (title, artist, album, genre, year, BPM, key) and
the duration shown before analysis come from `lofty` (ID3, Vorbis comments including Ogg Opus,
MP4, AIFF, WAV); Matroska/WebM and raw AC-3 files have no tags it reads, so they are listed under
their file name and get their duration from the analysis. How the two decoders are chosen, and
why: [ARCHITECTURE.md](ARCHITECTURE.md#decoding).

## Smart playlists

A smart playlist is a saved rule set that is re-evaluated against the library every time it is
shown, so it always reflects new tracks, new ratings and new play counts.

Each smart playlist has:

- a name,
- **match all** (AND) or **match any** (OR) of its rules,
- an optional sort column (with a descending flag) and an optional track limit.

Every rule is `field + operator + value`:

| Field | Operators | Value |
| --- | --- | --- |
| Title, Artist, Album, Genre, Comment | contains, does not contain, is, is not, starts with | text (case-insensitive; `%` and `_` are literal) |
| BPM | is (within 0.5), is not, >, <, between | number |
| Key | is, is not, compatible with | Camelot code (`8A`) or note name (`Am`); "compatible with" = same number +-1 in the same mode, or the same number in the other mode |
| Year, Rating (0-5), Play count | is, is not, >, <, between | number |
| Duration | is (within 0.5 s), is not, >, <, between | seconds or `m:ss` |
| Added (days ago) | is, is not, >, <, between | days. `< 7` = added in the last week, `> 30` = older than 30 days |
| Last played (days ago) | same as Added, plus the value `never` | days or `never`; tracks that were never played count as "older than" any number of days |
| Analyzed | is, is not | `yes` / `no` |

Rules with an empty or unparsable value are ignored, so the editor can show a live result count
while you type. A smart playlist without usable rules matches the whole library.

### Using them

In the **Playlists** sidebar tab, smart playlists are listed below the normal playlists with a
lightning-bolt icon. Click one to show its tracks in the track table (the search box still
filters them). Use **New smart playlist...** or right-click an entry and choose **Edit rules...**
to open the editor: add and remove rule rows, pick field and operator from combo boxes, and watch
the "N tracks match" counter. Right-click also offers **Export to M3U8...** and **Delete**.

### Storage and API

Definitions are stored as JSON in the `smart_playlists` table, created with
`CREATE TABLE IF NOT EXISTS`, so existing databases upgrade on first start.
`djcraft_library::smart` provides `SmartPlaylist`, `Rule`, `Field`, `Operator` and the
`Library` methods `create_smart_playlist`, `update_smart_playlist`, `delete_smart_playlist`,
`smart_playlist`, `smart_playlists`, `evaluate` / `evaluate_at`. Evaluation builds one
parameterised SQL statement; user text is only bound as parameters, never concatenated.

## Importers

All importers live in `djcraft_library::import`. Each is a pure parser producing
`ImportData` (tracks with metadata, playlists, count of unresolved entries) followed by a shared
`apply` step that:

1. skips files that do not exist (counted as *missing*),
2. reads tags (imported title/artist/... only fill what the file's tags leave empty),
3. inserts tracks through `Library::upsert_track`, the same path the folder scanner uses,
4. stores imported BPM, key, beat grid, rating and cues,
5. creates playlists (a playlist with the same name is extended instead of duplicated, so
   re-importing is safe).

The import report shows tracks added, already present, missing files and playlists created.
Imported tracks are queued for background analysis afterwards.

**Imported BPM, key and beat grid are never replaced by later analysis.** They are recorded in
the `import_locks` table and `Library::set_analysis` leaves locked values alone. Re-importing
only fills gaps for tracks that are already in the library. Cues are only written when the track
has none yet.

| Source | What is read |
| --- | --- |
| **Rekordbox XML** (`DJ_PLAYLISTS`) | Location (`file://localhost/...`, percent-decoding, Windows drive paths), Name, Artist, Album, Genre, Comments, Year, TotalTime, AverageBpm (falls back to the first `TEMPO`), Tonality, Rating (0-255), first `TEMPO` `Inizio` as the beat grid anchor, `POSITION_MARK` entries (hot cues in slots 0-7, memory cues -> main cue, loops -> saved loop), the playlist tree (folders flattened to `Folder / Playlist`) |
| **iTunes / Apple Music `Library.xml`** | Name, Artist, Album, Genre, Comments, Year, Total Time, BPM, Rating (0-100), Location; playlists (folders flattened, "Library", system lists and folders themselves skipped). Streams and cloud-only tracks are counted as missing |
| **Serato** | `_Serato_/Subcrates/*.crate` (pick the `_Serato_` folder or the drive containing it). Crate paths are relative to the volume root and resolved against the folder containing `_Serato_` and its ancestors; `Parent%%Child.crate` becomes `Parent / Child` |
| **M3U / M3U8** | Plain and extended playlists, UTF-8 or Latin-1, `#PLAYLIST:`, `#EXTINF` (title/artist when the file has no tags), relative paths resolved against the playlist file, `file://` URLs. Streams are counted as missing |

Parsers treat input as hostile: no panics on truncated or malformed data, bounded nesting depth.

### Export

Playlists (and smart playlists) can be exported to M3U8 (UTF-8, `#EXTINF` lines, absolute paths)
from their context menu, or with `djcraft_library::import::export_playlist_m3u8`.

### In the app

- **Folders tab -> Import...** opens a file or folder dialog per source. The import runs on a
  background thread; the report appears in the status bar.
- **Playlists tab -> right-click a playlist -> Export to M3U8...**
- Command line (imports run in the background after start-up, in the order given):

```
djcraft --import-rekordbox export.xml
djcraft --import-itunes "iTunes Music Library.xml"
djcraft --import-m3u mix.m3u8
djcraft --import-serato /Volumes/USB          # or the _Serato_ folder itself
```

Rekordbox and Serato are trademarks of their respective owners; DjCraft only reads their
documented-by-observation export formats and is not affiliated with them.
