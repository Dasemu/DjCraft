# Roadmap

Feature parity with commercial DJ suites is the goal; this is where DjCraft stands.

## Done (0.1.0)

- Real-time engine, 4 decks, EQ/filter/FX, crossfader, cue bus, limiter, recording
- Key lock (WSOLA), key shift, bend, scratch, slip, reverse
- Cues, hot cues, loops, beat jump, quantise, sync + phase alignment
- BPM/key/waveform/gain analysis, SQLite library, playlists, search, filters
- MIDI mappings + learn, keyboard shortcuts, settings persistence

## Done since 0.1.0

- **Beat grid editor**: tap tempo, nudge, ×2 / ÷2, fine BPM, saved per track (`docs/PERFORMANCE.md`)
- **Memory cues and saved loops** with labels and colours, shown in the waveform
- **Pad modes**: hot cue, roll, slice, keys, saved loops
- **Smart playlists** and import from Rekordbox XML, iTunes XML, Serato crates and M3U; M3U8 export
  (`docs/LIBRARY.md`)
- **Queue and automix** with four transition styles (`docs/AUTOMIX.md`)
- **Live streaming** to Icecast as Ogg Vorbis (`docs/BROADCAST.md`)
- **Controller feedback**: MIDI output for LEDs and meters (`docs/MIDI.md`)
- **Timecode control (DVS)**, relative mode, and input pass-through (`docs/DVS.md`)
- **Loudness**: auto gain from EBU R128 integrated loudness, with loudness range and true peak
- **Release pipeline**: Linux x86_64 tarball on every release tag (`docs/releasing.md`), and the
  `djcraft-cli` headless tool
- **Command registry and automation**: every action is a registered command; `djcraft-cli run` and
  `mcp`, and the app's control channel (`docs/automation.md`, `docs/control-protocol.md`)
- **Stems** (vocals/drums/bass/other) with per-stem gain, mute and solo (`docs/STEMS.md`)
- **Plugin effects**: CLAP effect plugins in the FX slots (`docs/PLUGINS.md`)
- **Video decks**: music videos on any deck, video mixer with cut, fade and wipe transitions, output
  window (`docs/VIDEO.md`)
- **Themes** from tokens, four built in, user themes in TOML (`docs/THEMES.md`)
- **Variable-tempo beat grids** for live recordings (`docs/PERFORMANCE.md`)
- **Timecode**: input resampling, and absolute mode with DjCraft's own timecode signal (`docs/DVS.md`)
- **HID controllers** on Linux (`docs/HID.md`)
- **Streaming**: Ogg Opus, MP3 and TLS, in a clean-room rewrite of the client (`docs/BROADCAST.md`)
- **Opus and AC-3 decoding** through `craft-audio`
- **Panels through commands**, and a confined control channel (`docs/automation.md`)
- **Video**: pattern, additive and on-the-beat transitions, keys, overlay text and synced lyrics
  from `.lrc` files (`docs/VIDEO.md`)
- **Translations**: every interface string goes through craft-i18n with English keys; the key list
  for translators is `i18n/en/djcraft.tsv` (`docs/development.md`)
- **Accessibility**: names, roles, values, keyboard operation, focus and announcements for every
  control (`docs/ACCESSIBILITY.md`)
- **Per-stem effects**: FX slots routed to chosen stems, a filter per stem (`docs/STEMS.md`)
- **Size and font tokens, interface scale and an adaptive layout** from 1024x640 to 4K
  (`docs/THEMES.md`)
- **Bar detection** with a confidence, and bar-aware loops, jumps and automix (`docs/PERFORMANCE.md`)
- **Timecode file** written from the desktop app in the background (`docs/DVS.md`)
- **Library folders**: incremental and automatic rescans, missing tracks kept, moved files relinked,
  folder tree, no 5,000-row cap (`docs/LIBRARY.md`)
- **Automix mix points**, tempo-sync range, matching-track refill and "Automix this list"
  (`docs/AUTOMIX.md`)
- **Never-crash lints**: `unwrap`, `expect`, `panic`, `todo`, `unimplemented` and `unreachable` are
  denied outside tests in every crate

## Next

- **Automix and library**: checked with a real collection and real music (only synthetic tracks so
  far); file-system notifications instead of the periodic check
- **Beat grids**: bar detection checked against real music (only synthetic patterns so far);
  metres other than 4/4 and 3/4 are set by hand
- **Stems**: a neural separation backend behind the existing `StemSeparator` trait
- **Video**: a real monitor list for the output window (egui exposes none today; placements are
  saved by position), word-level lyric timing
- **Streaming**: AAC (craft-audio has no AAC encoder yet)
- **HID**: Windows and macOS backends; feature reports; screens and jog displays
- **Plugins**: plugin windows (GUIs), instruments, and formats other than CLAP

## FerroApps integration

DjCraft follows the FerroApps branch, versioning and release flow. Still to do, in this order:

- **Install and updates** like the other FerroApps: `install.sh` and an in-app updater from the
  GitHub releases
- **Packages** for Windows and macOS again (the scripts in `packaging/` still build them; the
  release workflow only ships the Linux tarball)

- **Shared libraries**: `craft-audio` decodes Opus and AC-3 and encodes the streams; the other
  formats stay on Symphonia, and loudness and resampling stay local, until the shared versions are
  as fast (measurements in `docs/ARCHITECTURE.md`). Reuse craft-libs UI components where they exist
- **Translations**: a Spanish catalog, starting with the interface (it is English until one
  exists); error details from the lower crates are not translated yet
- **Accessibility**: a test with real screen readers on each system; remappable single-key
  shortcuts; following the system's high-contrast, text-size and reduced-motion settings
- **Web build** (`apps/djcraft-web`) once the engine has a Web Audio backend

## Non-goals

- Formats and signals with no public specification: the cue and loop metadata some DJ programs
  write into files, the position codes of commercial timecode records, and the legacy Shoutcast
  source protocol. The clean-room rules (AGENTS.md rule 23) do not allow implementing them from memory.
- Proprietary content delivery or subscriptions. Streaming-service catalogues depend on the services'
  terms and are not planned unless an open API exists.
