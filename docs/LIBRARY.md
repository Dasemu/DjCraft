# Library

DjCraft keeps a list of your music in a local SQLite database (`library.sqlite` in the data
folder `djcraft-cli paths` prints). You add folders; DjCraft lists every audio file in them,
reads its tags, analyses it in the background and keeps the list up to date. This page covers
folders and scanning, missing and moved files, smart playlists, and import/export.

## Library folders

Add a folder in the **Folders** tab of the library (**➕ Add music folder…**), with the button an
empty library shows in the track table, with `djcraft --add-folder DIR`, `djcraft-cli scan DIR` or
the `library.scan` command. The Folders tab lists each folder with:

- its number of tracks and how many of them are missing,
- its status in words (and a mark, never colour alone): *available*, *not available* (offline),
  *scanning*, or *not checked yet*,
- its subfolders (▶ shows them), built from the paths in the database, not by reading the disk.
  Click a folder or subfolder to list its tracks; **All folders** lists everything.

Right-click a folder (or Shift+F10) for **Rescan this folder**, **Show missing tracks**,
**Remove missing tracks…** and **Remove from library…**. Removing a folder asks what to do with
its tracks: **Keep its tracks** (they stay in the library with their cues, ratings and
playlists; the default) or **Remove its tracks** (they are deleted from the database; tracks
that are also under another library folder stay). The files on disk are never touched.

Every one of these is a registered command, so it works headless too (`djcraft-cli run`, `mcp`):
`library.scan`, `library.folders`, `library.filter {folder | missing}`, `library.root.remove
{path, tracks: keep | remove}`, `library.missing.remove {folder?}`
([automation.md](automation.md#library-folders)).

## Scanning

A scan walks the library folders (following links, skipping files with unsupported extensions)
and compares each file with the database:

| The file… | What happens |
| --- | --- |
| is new | its tags are read and it is added (or it takes over a missing track, see *Moved files*) |
| has the same size and modification time as stored | nothing: no tag read, no database write |
| has a different size or modification time | its tags are read again and it is analysed again |
| belonged to a missing track and is back | the track is unmarked |
| is gone (its folder is reachable) | the track is **marked missing** |

Tags are read without holding the library lock; changes are written in transactions of 256 rows,
so the window, the loader and the analysis never wait long for the database. Indexing 5,000 small
files takes about a tenth of a second on a laptop core, and a rescan of the same files about a
hundredth (tag reading dominates on real files). Progress (files seen, new, changed, unchanged,
missing, back, moved) is in the status bar, in `library.state` (`last_scan`) and in
`djcraft-cli scan`'s output.

After indexing, tracks that need it are analysed (tempo, beat grid, key, loudness, waveform) on a
thread pool with every core but one, so the audio thread and the window always have a core. A
file that changes while it is analysed is analysed again at the next scan; a deck that loads a
file whose size or modification time no longer match the database analyses it again instead of
using the stored analysis.

### Automatic checks

The desktop app checks its folders on its own: a few seconds after it starts (in the background,
once the window is up) and then every 15 minutes while it runs. A check is an ordinary incremental
scan, so new music appears without you doing anything and a check of an unchanged collection
costs a `stat` per file. **Folders → Automatic checks** turns either off and sets the interval
(settings `library.check_on_start`, `library.periodic_check`, `library.check_interval_mins`).
Checks run on the scanner's thread and stop when the app closes (the scan is cancelled and
finishes its current batch). Headless sessions (`djcraft-cli run`, `mcp`) never scan on their
own. DjCraft polls instead of using operating system file notifications: polling needs no extra
dependency, works the same on every system and on network and removable drives, and a check is
cheap.

## Missing and offline

A track whose file is gone is **kept**: the row, its cues, loops, rating, colour, playlist
entries, history, beat grid and analysis stay. It is listed with a ⚠ mark in the deck column, dim
text, a tooltip with its path, and "file missing" in its accessible name. Loading it is refused
with a message that says why (the deck keeps what it has); it is not analysed. As soon as a scan
finds the file again (the drive is back), the mark goes. **Show missing tracks** lists them.

A **library folder that is not available** (the drive is not connected, the network share is
down, no permission) is reported as *not available* and nothing under it is marked missing. The
same holds for a folder that is reachable but has no audio file at all while the library has
tracks there: an unplugged drive often leaves its empty mount point behind. Reconnect the drive
and rescan (or wait for the next check).

Missing tracks are deleted only when you ask: **Remove missing tracks…** (all, or a folder's)
shows how many and deletes them after you confirm, with their cues, playlist entries and history.
No scan ever deletes a track.

Databases from earlier versions gain the `missing` column (and two indexes) the first time they
are opened; nothing else changes.

## Moved files

When a scan finds a new file and a missing track is clearly the same recording, the track's row
moves to the new path: it keeps its id, analysis, cues, playlists, history and rating, and no
duplicate appears. The rule is deliberately conservative. A new file matches a missing track when:

- the file size is the same, byte for byte, and the extension is the same,
- title, artist and album are equal (for a file without tags the title is its file name, so an
  untagged file is recognised when it moves to another folder, not when it is renamed),
- the durations agree within one second when both are known.

It is relinked only when exactly one missing track matches the file **and** that track matches no
other new file of the same scan. Anything ambiguous (two copies of a song, two moved files that
look alike) becomes a new track, and the old ones stay marked missing for you to remove. Moves
are recognised between library folders too, when the scan covers both (a rescan of all folders,
or a check).

## Large libraries

The track table lists the whole collection (it draws only the visible rows), up to 100,000 rows
at a time; when more tracks match, the count says "Showing N of M" and a search or a folder
narrows it down. Searches while typing run at most every 150 ms. With 50,000 tracks a search or a
sort reads its rows in about 20 to 70 ms in a development build (folder filters use the path
index and take a few milliseconds).

## What is stored per track

From the file's tags (ID3v1/v2, Vorbis comments, MP4, RIFF INFO, AIFF; read with `lofty`): title,
artist (the album artist when there is no artist), album, genre, year, comment, BPM (`TBPM`,
`tmpo` or `BPM`) and initial key. A file can carry several tags (ID3v2 and ID3v1, RIFF INFO and
ID3): each field comes from the primary tag and, where that is empty, from the others. Duration
and bitrate come from the audio properties, so they are known before analysis. A file without a
title is listed under its file name. Analysis adds tempo, beat grid, key, gain and the waveform;
see the formats below for files whose tags `lofty` cannot read.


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
