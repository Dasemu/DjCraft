<p align="center">
  <img src="assets/icon.svg" width="96" alt="DjCraft logo">
</p>

<h1 align="center">DjCraft</h1>

<p align="center">
  Open-source, high-performance DJ software for Windows, macOS and Linux — written in Rust.<br>
  <a href="README.es.md">Versión en español</a> · <a href="docs/ARCHITECTURE.md">Architecture</a> · <a href="docs/KEYBOARD.md">Shortcuts</a> · <a href="docs/MIDI.md">MIDI</a> · <a href="ROADMAP.md">Roadmap</a>
</p>

DjCraft is a professional-grade DJ application built from scratch with one goal: do what the big
commercial packages do, with a lock-free real-time engine, no telemetry, no subscriptions and a
codebase you can read in an afternoon.

DjCraft follows the conventions of the [ArtCraft](https://getartcraft.com/) family of Crafting Apps
(PhotoCraft, SoundCraft and their siblings): pure Rust, the same repository layout, the shared
rules in [`AGENTS.md`](AGENTS.md), the shared CI in
[craft-common-actions](https://github.com/storytold/craft-common-actions), and the MIT / Apache-2.0
dual licence.

![DjCraft screenshot](docs/images/djcraft.png)

## Features

**Decks (2 or 4)**
- Variable-speed playback with 4-point Hermite interpolation; ±6/8/10/16/50 % tempo range, pitch bend, reverse
- **Key lock** (master tempo) via a real-time WSOLA time-stretcher, plus independent key shift in semitones
- Scratch with jog wheel or waveform drag, **slip mode**, quantise
- CDJ-style cue, **8 hot cues**, manual + auto loops (1/8 → 32 beats), loop halve/double, re-loop, beat jump
- **Sync**: tempo + phase lock to the master deck; synced decks follow master tempo changes live
- Colour waveform (low/mid/high), zoomable scrolling view with beat grid, overview strip, track end warning

**Mixer**
- Per-channel trim, 3-band isolator EQ with full kill, bipolar resonant **DJ filter**, fader, PFL
- Crossfader with smooth / linear / cut curves and per-deck A/thru/B assignment
- Headphone cue bus on output channels 3/4 (any 4-channel interface or DJ controller sound card), cue/master mix
- Master limiter, clip indicator, DSP load and xrun counter

**Effects** — 3 slots per deck + 3 on the master, switchable without allocation:
Echo (tempo-synced), Flanger, Phaser, Reverb, BitCrusher, Gate (tempo-synced), LowPass, HighPass, Distortion

**Sampler** — 12 pads, one-shot or looped, per-pad volume, drag tracks from the library onto pads

**Analysis** — automatic BPM + beat grid, musical key with **Camelot** notation, loudness-based auto gain,
colour waveform; runs multi-threaded in the background while you play

**Library** — SQLite database, folder scanning with tag reading (MP3/AAC/FLAC/OGG/WAV/AIFF/Opus/AC-3),
playlists, history, ratings, instant search, **key-compatible** and **±BPM** filters, drag & drop to decks,
cue points persist per track. Library folders are checked again at start-up and every 15 minutes, only
changed files are read, files that disappear are kept and marked missing (an unplugged drive loses nothing),
and moved files keep their cues and playlists. See [docs/LIBRARY.md](docs/LIBRARY.md)

**Control** — comprehensive keyboard shortcuts, **MIDI learn**, human-readable TOML mappings,
generic 2-deck mapping included

**Recording** — master bus to 32-bit float WAV, lock-free tap, never glitches the output

**Performance** — beat grid editor with tap tempo, **variable-tempo grids** for live recordings and tracks
that drift (sync, loops and quantise follow the real beats), **bar detection** (loops, jumps and automix
snap to bar lines when the downbeat is known), memory cues and saved loops with labels and colours,
pad modes (hot cue, roll, slice, keys, saved loops). See [docs/PERFORMANCE.md](docs/PERFORMANCE.md)

**Queue and automix** — a prepare list, and automix with smooth, cut, fade and bass-swap transitions.
Automix finds each track's mix points (skips silent heads and tails, finds fade-outs, starts on a bar),
syncs tempo only within a set range (half and double tempo included), picks matching tracks by key, tempo
and loudness when the queue runs dry, and plays a whole playlist with one click.
See [docs/AUTOMIX.md](docs/AUTOMIX.md)

**Library tools** — smart playlists, import from Rekordbox XML, iTunes XML, Serato crates and M3U, M3U8
export. See [docs/LIBRARY.md](docs/LIBRARY.md)

**Live streaming** — the master bus to an Icecast server as Ogg Vorbis, Ogg Opus or MP3, over TLS if the
server offers it, with reconnect and now-playing metadata. See [docs/BROADCAST.md](docs/BROADCAST.md)

**Timecode control (DVS)** — drive a deck from a timecode record (relative mode), or pass a turntable
through the mixer. Absolute mode (needle position) works with DjCraft's own openly specified timecode
signal, which the app (Settings) or `djcraft-cli timecode generate` writes for burning or cutting; the input may run at another
sample rate and on another device's clock. See [docs/DVS.md](docs/DVS.md)

**Controller feedback** — LEDs and meters follow the software over MIDI output

**HID controllers** — controllers that speak HID instead of MIDI, with TOML mappings, learn and LED
output. Linux only for now; Windows and macOS say so instead of showing an empty list. See
[docs/HID.md](docs/HID.md)

**Stems** — vocals, drums, bass and other separated on load, with per-stem gain, mute and solo and
one-press acapella / instrumental, and **per-stem effects**: route any FX slot to chosen stems only and
filter each stem. The separation is signal processing, not a neural model, so expect
bleed between stems. See [docs/STEMS.md](docs/STEMS.md)

**Plugin effects** — CLAP effect plugins in any FX slot; a plugin that fails is bypassed, not fatal.
See [docs/PLUGINS.md](docs/PLUGINS.md)

**Video decks** — load music videos (MP4, MOV, MKV, WebM with H.264, VP8, VP9, AV1 or Motion JPEG) on
any deck; the picture follows the deck's audio through tempo changes, loops and scratching. A video
mixer with cut, fade, wipe, pattern and on-the-beat transitions, keys, overlay text and synced lyrics
(`.lrc`) drives a second output window. See [docs/VIDEO.md](docs/VIDEO.md)

**Themes and layout** — dark, club, light and colour-blind themes built in, and your own as TOML files with
live reload: colours, sizes and fonts are all tokens. The interface scales from 80 % to 200 % and the layout
adapts to the window, from 1024×640 to 4K, folding deck rows behind tabs when space runs out. See [docs/THEMES.md](docs/THEMES.md)

**Accessibility** — every control has a name, role and value for screen readers, works from the keyboard
and shows a focus ring; changes are announced. Not yet tested with a real screen reader. See
[docs/ACCESSIBILITY.md](docs/ACCESSIBILITY.md)

**Automation** — every action is a registered command: run scripted mixes headless with
`djcraft-cli run`, drive the app over a local control channel, or connect an agent through
`djcraft-cli mcp` with file access confined to the folders you name. See
[docs/automation.md](docs/automation.md)

## Install

Pre-built binaries for Windows, macOS (Intel + Apple Silicon) and Linux are published on the
[Releases](https://github.com/Dasemu/DjCraft/releases) page.

### Build from source

```bash
git clone https://github.com/Dasemu/DjCraft.git
cd DjCraft
cargo build --release
./target/release/djcraft          # the desktop app
./target/release/djcraft-cli      # analyse tracks and manage the library without the GUI
```

Requirements: Rust 1.95+. On Linux also `libasound2-dev libudev-dev libxkbcommon-dev libwayland-dev libgtk-3-dev`
(Debian/Ubuntu names). Windows and macOS need nothing beyond the Rust toolchain. See [docs/development.md](docs/development.md).

```bash
djcraft --add-folder ~/Music            # add a folder to the library and analyse it
djcraft track_a.mp3 track_b.flac        # load files straight into decks A and B
```

## Quick start

1. **Settings → Audio**: pick your interface. A 4-channel device gives you headphone cueing on channels 3/4.
2. **Folders → Add music folder**. Tracks appear immediately; BPM/key/waveforms fill in as analysis finishes.
3. Double-click a track (or press `Enter`) to load it on the focused deck; drag rows onto decks or sampler pads.
4. `Q` / `P` play, `W` / `O` cue, `E` / `I` sync. Press `F1` for the full shortcut list.
5. Plug in a controller: **MIDI → device**, then use *MIDI learn* to bind anything in a few seconds.

## Architecture in one picture

```
 UI thread (egui)                 audio thread (cpal callback)
 ───────────────                  ────────────────────────────
 EngineHandle ──Command──▶ rtrb ──▶ Engine::process()
       ▲                               decks → EQ/filter/FX → faders → crossfader
       │                               → master FX → limiter → device
       └── SharedState (atomics) ◀─────┘  cue bus, sampler, recorder tap
       ◀── garbage queue (Arc<Track>) ◀┘  no allocation / locks / syscalls in the callback
```

| Crate | What it does |
|-------|--------------|
| `djcraft-dsp` | Biquads, isolator EQ, DJ filter, effects, limiter, WSOLA stretcher, resampler — all RT-safe |
| `djcraft-analysis` | Symphonia decoding, BPM/beat grid, key (Krumhansl), waveform, loudness |
| `djcraft-engine` | Decks, mixer, sampler, recorder, command/state plumbing, cpal I/O |
| `djcraft-library` | SQLite library, scanner, tags, playlists, cues |
| `djcraft-midi` | midir input, TOML mappings, dispatcher, MIDI learn |
| `djcraft-cli` (`apps/djcraft-cli`) | Headless tool: `analyze`, `scan`, `list`, `paths` |
| `djcraft` (`apps/djcraft`) | The desktop application (eframe/egui) |
| `xtask` | `cargo xtask ci` (fmt, clippy, tests, assets, layers, licences) |

Library crates live in `crates/<name>` as `djcraft-<name>`; `cargo xtask layers` keeps the UI toolkit
out of everything below the app. More in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md). The workspace forbids `unsafe` and is unit-tested
with synthetic signals (BPM detection, key detection, key-lock pitch preservation, loops, sync, recording…).

## Status

The core DJ workflow is complete and tested. None of it has been run on real audio or MIDI hardware
yet: CI and development machines have neither. Video mixing, stem separation, a skin engine and the
remaining ArtCraft suite integration are on the [roadmap](ROADMAP.md). Contributions welcome:
see [CONTRIBUTING.md](docs/contributing.md).

## License

MIT OR Apache-2.0, at your option ([LICENSE-MIT](LICENSE-MIT), [LICENSE-APACHE](LICENSE-APACHE)). © The DjCraft contributors.
