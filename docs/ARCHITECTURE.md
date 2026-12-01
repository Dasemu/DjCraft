# Architecture

DjCraft is a Cargo workspace of six crates. Dependencies flow strictly downwards; nothing below the app
knows about the UI.

```
djcraft (app, egui) ──▶ djcraft-engine ──▶ djcraft-dsp
        │                      │
        ├──▶ djcraft-library ──┴──▶ djcraft-analysis ──▶ djcraft-dsp
        └──▶ djcraft-midi
```

## Threads

| Thread | Owner | Responsibilities |
|--------|-------|------------------|
| UI (main) | `eframe` | Drawing at vsync, keyboard, MIDI dispatch, library queries, sending `Command`s |
| Audio callback | `cpal` | `Engine::process`: decks → mixer → FX → limiter → device. **Never blocks or allocates.** |
| Loader | `djcraft` | Decode + (if needed) analyse a file, resample to engine rate, build `Arc<Track>` |
| Scanner | `djcraft-library` | Walk folders, read tags, upsert rows, then analyse with a `rayon` pool |
| Recorder | `djcraft-engine` | Drain the recording ring into a WAV file |
| MIDI input | `midir` | Push raw bytes into a bounded channel |
| Null audio | `djcraft-engine` | Fallback clock when no device can be opened (headless/CI) |
| Video (one per deck with a movie) | `djcraft-video` | Decode the picture at the deck's audio position, decode ahead; never waited on ([VIDEO.md](VIDEO.md)) |

## UI ⇄ engine contract

* **Commands** (`djcraft_engine::Command`) travel UI → audio through an `rtrb` SPSC ring buffer wrapped in a
  `parking_lot::Mutex` on the producer side so MIDI and UI can both send. The audio thread drains the queue
  at the start of every callback.
* **State** travels audio → UI through `SharedState`: plain atomics (`AtomicF64`, `AtomicBool`, …) written once
  per callback and read at frame rate. No snapshots, no locks.
* **Tracks** are `Arc<Track>` holding interleaved `f32` at the engine sample rate. Loading a deck is a pointer
  move; the previous `Arc` is pushed to a garbage ring and dropped by the UI thread, so the audio thread never
  frees megabytes of memory.
* **Effects** pre-allocate every algorithm in each `FxSlot`; switching effects is a field assignment.
* **Hosted plugins** (CLAP, `djcraft-clap-host`) are created and activated on the UI thread, move into an
  `FxSlot` inside `Command::FxLoadPlugin`, and leave through a plugin garbage queue to be destroyed on the UI
  thread. See `docs/PLUGINS.md`.

## Deck signal path

```
Track (Arc) ──▶ read ──▶ gain (trim + auto) ──▶ 3-band EQ ──▶ DJ filter ──▶ FX1 ──▶ FX2 ──▶ FX3 ──▶ meter ──▶ mixer
                 │
                 ├─ direct: Hermite interpolation at `rate` (vinyl behaviour, pitch follows speed)
                 └─ key lock: WSOLA stretcher reading through the same `SampleSource` trait
```

`rate` is smoothed per sample for click-free bends and scratch inertia. Loops wrap the read position (and the
WSOLA grain source through `LoopedSource`), slip keeps a hidden playhead advancing at the nominal rate.

### WSOLA key lock

`djcraft_dsp::stretch::Wsola` cuts the source into Hann-windowed grains (≈46 ms, 50 % overlap). For each new
grain it searches ±9 ms around the nominal position for the offset that best correlates with the natural
continuation of the previous grain, then overlap-adds. Output pitch is set by the fractional read step
(`pitch`), speed by how far the playhead advances per grain (`tempo`); a key shift is therefore
`pitch = 2^(semitones/12)` with no extra processing. Latency is one hop.

## Mixer

Channel faders and the crossfader are smoothed (`Smoother`, one-pole). Crossfader curves: equal-power,
linear, sharp cut. The cue bus receives pre-fader deck signals flagged PFL and is mixed with the master
according to the headphone mix. Output layout: channels 0/1 master, 2/3 headphones when the device has them.
A feed-forward limiter (instant attack, 80 ms release, −0.3 dBFS ceiling) protects the master.

## Analysis

* **Onset envelope** – log-compressed spectral flux, STFT 1024 / hop 512, local-mean subtraction.
* **Tempo** – autocorrelation over 60–200 BPM with 2× harmonic support and a log-normal prior centred on
  128 BPM (resolves the 87/174 ambiguity the DJ-conventional way), parabolic peak refinement, then a fine
  grid search (±3 %, 0.1 % steps) maximising onset energy on a rigid grid; the winning phase is the beat anchor.
* **Key** – 16k-point STFT, 100 Hz–5 kHz pitch-class accumulation with mild log compression, Pearson
  correlation against Krumhansl–Kessler major/minor profiles; output in standard and Camelot notation.
* **Waveform** – 100 bins/s, low (<250 Hz) / mid / high (>4 kHz) RMS + peak, stored as a compact blob.
* **Auto gain** – EBU R128 / BS.1770-4 integrated loudness (K-weighting derived per sample rate, 400 ms blocks, −70 LUFS absolute and −10 LU relative gates), plus loudness range (Tech 3342) and 4x oversampled true peak. Gain = −14 LUFS − loudness, clamped ±12 dB and limited so true peak after gain stays ≤ −1 dBTP.

## Library

SQLite via `rusqlite` (bundled). Tables: `tracks`, `playlists`, `playlist_tracks`, `cues` (JSON per track),
`history`, `roots`, `settings`. Scanning upserts by path and skips unchanged files (mtime + size), then
analyses only rows with `analyzed = 0`. The waveform blob lets a deck load with full visuals before the first
decode finishes.

## MIDI

`Mapping` (TOML) → `Dispatcher` (hash map keyed by message type/channel/number) → `ControlEvent`
(`Action` + normalised value). The app turns events into engine commands in one place
(`DjCraftApp::handle_control`), which the keyboard layer reuses. MIDI learn binds the next message to the
chosen action and rebuilds the dispatcher.

## Testing

All DSP and engine code is exercised headlessly: construct an `Engine`, push `Command`s, call `process`
on a buffer and assert on the samples or the shared state. Analysis tests synthesise click tracks and
chords at known tempos/keys. Run `cargo test --workspace`.
