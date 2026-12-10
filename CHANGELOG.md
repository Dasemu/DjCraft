# Changelog

## Unreleased

- DjCraft is now part of FerroApps instead of the ArtCraft family: application id
  `dev.ferro.djcraft` (macOS and Windows move the old settings and library folders on first start;
  Linux keeps `~/.config/djcraft`), Windows installs under `FerroApps\DjCraft`, links point to
  `FerroApps/DjCraft`, and `AGENTS.md` holds DjCraft's own rules.
- ArtCraft suite conventions: `apps/` + `crates/<name>` layout, MIT OR Apache-2.0, shared rules in
  `AGENTS.md`, shared CI and release workflows, `cargo xtask`, application id `ai.storyteller.djcraft`.
  The settings folder moved; minimum Rust is 1.95 (the craft-libs crates need it).
- `djcraft-cli`: `analyze`, `scan`, `list`, `paths`.
- Beat grid editor, memory cues and saved loops with labels and colours, pad modes.
- Smart playlists; import from Rekordbox XML, iTunes XML, Serato crates and M3U; M3U8 export.
- Queue and automix.
- Live streaming to Icecast (Ogg Vorbis).
- MIDI output feedback for controller LEDs and meters.
- Timecode control (relative mode) and input pass-through.
- Auto gain from EBU R128 integrated loudness; loudness range and true peak are measured.
- Packaging for Linux (AppImage, deb, rpm, tar.gz, Flatpak, Arch), Windows (MSI, zip) and macOS (DMG).
- Command registry: every action is a registered command that the keyboard, MIDI, the CLI and
  automation clients dispatch. The application logic moved to the headless `djcraft-session` crate.
- Automation: `djcraft-cli commands`, `run` and `mcp` (file access confined to
  `--automation-read-root` / `--automation-write-root`), and `djcraft --control PORT`.
- Stems (vocals, drums, bass, other) with per-stem gain, mute, solo, acapella and instrumental;
  `djcraft-cli stems`.
- CLAP effect plugins in the FX slots.
- Video decks: music videos on any deck, a video mixer with cut, fade and wipe transitions, and an
  output window. Decoding uses the suite's `craft-media` and `craft-video`.
- Theme tokens; dark, club, light and colour-blind themes; user themes as TOML files.
- Variable-tempo beat grids: analysis, sync, loops, quantise and the grid editor follow a tempo map.
- Timecode: input resampling with drift compensation; absolute mode with DjCraft's own timecode
  signal and `djcraft-cli timecode generate`.
- HID controllers on Linux, with our own hidraw backend.
- Live streaming rewritten: Ogg Opus and MP3 besides Ogg Vorbis, and TLS. The Shoutcast server type
  is gone.
- Opus and AC-3 files load on a deck, also inside WebM/Matroska and MP4.
- Every panel acts through the command registry; `djcraft --control` takes
  `--automation-read-root` / `--automation-write-root` and refuses file commands without them.
- Video: pattern, additive and cut-on-the-beat transitions, luma and chroma keys, overlay text,
  lyrics from `.lrc` files in time with the deck, saved output window placements.
- Interface text goes through the translation system; a language setting follows the
  system language by default. No DjCraft translations exist yet, so the interface is English.
- `unwrap`, `expect` and `panic` are compile errors outside tests; a failed thread start in the
  scanner or the silent audio driver is reported instead of aborting.
- Accessibility: the window publishes an accessibility tree (names, roles, values, states), drawn
  controls work from the keyboard, focus is visible and returns when a window closes, changes are
  announced. Tab now moves focus between controls; F6 moves between decks and regions. Lit toggles
  and pads show a bar besides their colour.
- Per-stem effects: each deck FX slot can process chosen stems only, and each stem has a filter.
- Sizes and fonts are theme tokens; an interface scale from 80 % to 200 % (Ctrl with +, - or 0);
  the layout adapts to the window from 1024x640 to 4K, folding deck rows behind tabs; the library
  resizes by drag or keyboard. The minimum window size is 1024x640.
- Bar detection: the analysis estimates the downbeat with a confidence; loops, bar jumps, the
  slicer and automix snap to bar lines when it is known. The grid editor sets beat 1 and the beats
  per bar.
- The DjCraft timecode file can be written from Settings, in the background, with progress and
  cancel.
- The default dark theme meets the contrast minimum: borders, the red status text and one pad
  colour are brighter.
- Library folders: rescans read only new or changed files and write in batches; folders are checked
  at start-up and every 15 minutes (settings); a file that disappears is marked missing and keeps its
  cues, playlists and history instead of being deleted, an unavailable folder changes nothing, and
  removing missing tracks or a folder's tracks is an explicit command; moved or renamed files keep
  their track when the match is unambiguous; the Folders tab shows counts, status and a subfolder
  tree; the table lists up to 100,000 tracks (was 5,000) and says when it shows fewer; tags are
  merged from every tag a file carries, including ID3 and MP4 tempo.
- Automix: mix points from the analysis (audible start and end, fade-out, bar-aligned mix-in and
  mix-out; measured on load for tracks analysed before); tempo sync only within a range (±8 % by
  default, half and double tempo included); a "pick matching tracks" refill by key, tempo and
  loudness from the list in view or the whole library; "Automix this list"; one press starts from
  silence; the panel and `automix.state` say what automix plans and why; missing files are skipped.
- Arrows and other symbols in interface text no longer draw as boxes.

## 0.1.0 — initial release

- Lock-free real-time engine: 4 decks, 3-band EQ with kill, bipolar filter, 3 FX slots per deck + master,
  crossfader curves, headphone cue bus (4-channel output), master limiter, sampler (12 pads), WAV recording.
- Key lock via WSOLA time-stretch, independent key shift, pitch bend, scratch, reverse, slip mode.
- Cue/hot cues (8), manual + auto loops (1/8–32 beats), loop halve/double, beat jump, quantise,
  sync with master tempo following and phase alignment.
- Analysis: BPM + beat grid, musical key (Camelot), colour waveform, auto gain.
- Library: SQLite, folder scanning, tag reading, playlists, history, ratings, search, key/BPM filters.
- MIDI: TOML mappings, MIDI learn, generic 2-deck mapping.
- Keyboard shortcuts, 2/4 deck layouts, persistent settings and cue points.
