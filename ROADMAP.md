# Roadmap

Feature parity with commercial DJ suites is the goal; this is where 0.1.0 stands.

## Done (0.1.0)

- Real-time engine, 4 decks, EQ/filter/FX, crossfader, cue bus, limiter, recording
- Key lock (WSOLA), key shift, bend, scratch, slip, reverse
- Cues, hot cues, loops, beat jump, quantise, sync + phase alignment
- BPM/key/waveform/gain analysis, SQLite library, playlists, search, filters
- MIDI mappings + learn, keyboard shortcuts, settings persistence

## Next

- **Beat grid editor**: tap tempo, nudge grid, variable-tempo grids for live recordings
- **Saved loops & memory cues** with labels and colours in the waveform
- **Smart playlists** and iTunes/Rekordbox/Serato library import
- **Stems** (vocals/drums/bass/other) via an open ONNX model, with per-stem faders and FX
- **Automix** with transition profiles, and a **prepare/queue list**
- **Video mixing** (decoding via ffmpeg/gstreamer, GPU compositing, transitions, text/karaoke)
- **Streaming**: Icecast/Shoutcast broadcast from the master bus
- **Controller feedback**: MIDI out for LEDs, screens and jog displays; HID for Pioneer/Denon
- **Skins/themes** defined in TOML, resizable layouts
- **Timecode vinyl / DVS** input
- Loudness: switch auto gain to full EBU R128 integrated loudness
- Pad modes: roll, slicer, pitch play
- Plugin FX: LV2/VST3/CLAP hosting

## ArtCraft suite integration

DjCraft follows the suite's layout, licence, rules and shared CI. Still to do, in this order:

- **Never-crash lints**: deny `clippy::unwrap_used`, `expect_used`, `panic`, `todo`, `unreachable`
  in every production crate root and fix what they report
- **Command registry**: every user-visible action becomes a registered command (id, label,
  shortcut, params, `enabled`, `run`) that the UI, keyboard, MIDI and CLI all dispatch
- **Automation interface**: JSON control channel and `djcraft-cli mcp` with confined file access
  (`--automation-read-root` / `--automation-write-root`), on the suite's control protocol
- **Shared libraries**: move audio decoding and waveform peaks onto `craft-audio`, and reuse
  craft-libs UI components where they exist, instead of app-local copies
- **Translations** through craft-i18n with English keys
- **Theme tokens**: colours, sizes and fonts from tokens, so every suite theme applies
- **Accessibility**: keyboard reach, roles and names for every control, contrast
- **Web build** (`apps/djcraft-web`) once the engine has a Web Audio backend

## Non-goals

- Proprietary content delivery or subscriptions. Streaming-service catalogues depend on the services'
  terms and are not planned unless an open API exists.
