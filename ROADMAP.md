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
- **Release pipeline**: packages for Linux, Windows and macOS through the suite's shared workflow
  (`docs/releasing.md`), and the `djcraft-cli` headless tool
- **Command registry and automation**: every action is a registered command; `djcraft-cli run` and
  `mcp`, and the app's control channel (`docs/automation.md`, `docs/control-protocol.md`)
- **Stems** (vocals/drums/bass/other) with per-stem gain, mute and solo (`docs/STEMS.md`)
- **Plugin effects**: CLAP effect plugins in the FX slots (`docs/PLUGINS.md`)
- **Video decks**: music videos on any deck, video mixer with cut, fade and wipe transitions, output
  window (`docs/VIDEO.md`)
- **Themes** from tokens, four built in, user themes in TOML (`docs/THEMES.md`)

## Next

- **Variable-tempo beat grids** for live recordings
- **Stems**: a neural separation backend behind the existing `StemSeparator` trait; per-stem FX
- **Video**: Opus audio in WebM files (they do not load today), luma-key transitions, karaoke text,
  choosing the output monitor from a list
- **Streaming**: MP3/AAC needs an encoder under an allowed licence; TLS; real Shoutcast servers
- **Controller feedback** for HID devices (screens, jog displays)
- **Resizable layouts**
- **Timecode**: absolute (needle position) mode; input resampling
- **Serato** track metadata import (only crate membership is imported today)
- **Plugins**: plugin windows (GUIs), instruments, and formats other than CLAP

## ArtCraft suite integration

DjCraft follows the suite's layout, licence, rules and shared CI. Still to do, in this order:

- **Never-crash lints**: deny `clippy::unwrap_used`, `expect_used`, `panic`, `todo`, `unreachable`
  in every production crate root and fix what they report
- **Panels through commands**: panels still call session setters directly; route them through the
  registry, and confine the app's `--control` channel to file roots as `djcraft-cli mcp` is
- **Shared libraries**: move audio decoding and waveform peaks onto `craft-audio`, and reuse
  craft-libs UI components where they exist, instead of app-local copies
- **Translations** through craft-i18n with English keys
- **Theme tokens**: colours come from tokens; sizes and fonts still to move, and the default dark
  theme has four text pairs below the contrast minimum
- **Accessibility**: keyboard reach, roles and names for every control, contrast
- **Web build** (`apps/djcraft-web`) once the engine has a Web Audio backend

## Non-goals

- Proprietary content delivery or subscriptions. Streaming-service catalogues depend on the services'
  terms and are not planned unless an open API exists.
