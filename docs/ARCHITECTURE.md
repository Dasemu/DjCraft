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
| Loader | `djcraft` | Decode ([Decoding](#decoding)) + (if needed) analyse a file, resample to engine rate, build `Arc<Track>` |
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
* **Beat grids** are `Arc<TempoMap>` (see below), immutable like tracks. A grid edit builds a new map on
  the UI side and sends it with `Command::SetGrid`; the replaced map goes back through a grid garbage
  queue, so the audio thread never frees one.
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

## Beat grids (tempo maps)

`djcraft_analysis::TempoMap` (in the analysis crate, so analysis builds it and the engine, library and
session use it without a new layer edge) is an ordered list of anchors `(secs, beat, bpm)`; between two
anchors the tempo is constant, before the first and after the last the nearest tempo extends. A steady
track is the one-anchor case, so there is one code path. Every anchor but the last derives its tempo from
its neighbour's beat and time; `TempoMap::new` checks the invariants (finite, strictly increasing time
and beat, ≥ 50 ms apart, 20–400 BPM, ≤ 4096 anchors) and deserialisation goes through it.

Lookups (`beat_at`, `secs_of_beat`, `bpm_at`, nearest/next/previous beat) take a segment hint: the deck
keeps the index of the segment under the playhead in a `Cell<usize>` and a lookup checks that segment and
its neighbours before falling back to a binary search. Measured (release build): about 1.3 ns per lookup on
a steady grid and 1.8 ns following a playhead on a 4000-anchor grid; 18 ns for a random lookup on the
4000-anchor grid (binary search). Nothing allocates, locks or logs; a deck makes a handful of lookups per
block.

What reads the map: `Deck::effective_bpm` (local tempo × tempo slider × bend, which also feeds the
tempo-synced effects and hosted plugins), beat and bar phase, quantised cues, auto loops and loop rolls
(`beats` real beats from the snapped start), loop halve/double, beat jump, the slicer window, automix
transitions measured in beats, and the waveform. **Sync**: a synced deck plays at master effective BPM /
its own local BPM, recomputed every rendered block (at most 4096 frames), so it follows tempo changes on
either side; a phase lock adds at most ±4 % rate (closing a beat-phase error in about 0.25 s, not shown in
the BPM) because a change inside a block is followed a block late. A pitch bend on the synced deck
suspends the lock and the offset it leaves is held, so nudging still works.

The session (`crates/session/src/grid.rs`) holds the one copy of each deck's map that the GUI draws and
automation reads (`deck.grid.get`, `session.state`), applies the edits and re-analysis
(`deck.grid.*`), and persists the map: the `tracks` row keeps the dominant tempo and first beat, and a
variable map is stored as JSON in `track_tempo_maps` (created if missing, so older libraries open
unchanged and read as one anchor).

**Bars.** The map also carries a `BarInfo` (`crates/analysis/src/bars.rs`): beats per bar, which beat
number is beat 1 (`offset`), where it came from (`guessed`, `detected`, `imported`, `manual`), the
detector's confidence and the phrase length and phase. It is one value per map, so the bar phase holds
across anchors; maps and library rows from before bars read as the default (first beat, 4, guessed).
The engine reads it through the same hinted lookups (`beat_in_bar`, `is_downbeat`,
`bar_start_at_or_before`) with no allocation; the deck publishes `beats_per_bar` next to `bar_phase`. Bar
snapping of auto loops, whole-bar jumps and the slicer applies only when the bars are not guessed.
`analysis::downbeat` estimates the bars after the tempo (see `docs/PERFORMANCE.md`); the session's
`deck.grid.downbeat`, `deck.grid.bar_shift` and `deck.grid.beats_per_bar` edit them and the library keeps
them in `track_bars`.

## Background jobs of the session

Work that would freeze the window runs on its own thread and is collected by `Session::tick`: library
imports (`import.rs`), stem separation (`stems.rs`), grid re-analysis (`grid.rs`) and writing the DjCraft
timecode file (`timecode_job.rs`; `dvs.timecode.generate`, `.state`, `.cancel`). Each keeps its state on the
`Session` for the panels and `session.state`, and an offline session runs the job inside the command so scripts
are deterministic. The timecode job reports progress through an atomic, can be cancelled, writes to a
temporary name next to the target and renames at the end, and runs one at a time.

## Mixer

Channel faders and the crossfader are smoothed (`Smoother`, one-pole). Crossfader curves: equal-power,
linear, sharp cut. The cue bus receives pre-fader deck signals flagged PFL and is mixed with the master
according to the headphone mix. Output layout: channels 0/1 master, 2/3 headphones when the device has them.
A feed-forward limiter (instant attack, 80 ms release, −0.3 dBFS ceiling) protects the master.

## Decoding

`djcraft_analysis::decode::decode_file` turns a file into interleaved stereo `f32` at the file's own
rate (mono doubled, surround folded down); the loader then resamples it to the engine rate
(`djcraft_dsp::resample`, a windowed-sinc resampler). Two decoders are tried in order:

1. **Symphonia** for what it reads: WAV, AIFF, CAF, FLAC, MP3, MP1/MP2, AAC-LC and ALAC (MP4,
   Matroska), Vorbis (Ogg, Matroska). It streams from the file and is the faster decoder for every
   one of these formats.
2. **craft-audio** (storytold/craft-libs, feature `decode-native`) for the rest: Opus (Ogg `.opus`,
   WebM/Matroska, MP4), AC-3 and E-AC-3 (raw streams, MP4, Matroska), and any file Symphonia
   fails on that craft-audio reads. It streams packet by packet from the file and removes the
   codec's priming (Opus pre-skip, `CodecDelay`, MP4 edit lists).

HE-AAC still goes to Symphonia, which plays its AAC-LC core at half the rate, without the high
band craft-audio would restore: telling HE-AAC apart before decoding is not done yet.

Symphonia 0.5 panics on some damaged files; that panic is caught and the file goes to craft-audio.
A truncated or corrupt file gives an error or the audio before the damage, never a panic; a file
that decodes to more than 2³¹ samples (about six hours at 48 kHz) is refused, and no more is
reserved up front than 16 samples per byte of the file, whatever its headers claim.

Why not craft-audio for every format: on a 5-minute 44.1 kHz stereo track (seconds of audio
decoded per second, best of 5, release build, decoding to interleaved stereo):

| Format | Symphonia 0.5 | craft-audio, streaming | craft-audio vs Symphonia |
|---|---|---|---|
| WAV 16-bit | 3000× | 2000× | −34 % |
| FLAC 16-bit | 1300× | 1100× | −20 %, and the whole file is held in memory (craft-audio reads FLAC through its own Symphonia 0.6 fallback) |
| MP3 256 kbit/s | 1050× | 460× | −55 % |
| AAC-LC in M4A 256 kbit/s | 950× | 500× | −49 % |
| Vorbis q6 | 1150× | 890× | −21 % |
| Opus 160 kbit/s (48 kHz) | — | 375× | only craft-audio decodes it |

The rule is to keep the faster path where the shared one is more than about 15 % slower, so each
format goes to the faster decoder that reads it. When craft-audio's decoders catch up, the order can
be reversed and the direct Symphonia dependency dropped.

## Analysis

* **Onset envelope** – log-compressed spectral flux, STFT 1024 / hop 512, local-mean subtraction.
* **Tempo** – autocorrelation over 60–200 BPM with 2× harmonic support and a log-normal prior centred on
  128 BPM (resolves the 87/174 ambiguity the DJ-conventional way), parabolic peak refinement, then a fine
  grid search (±3 %, 0.1 % steps) maximising onset energy on a rigid grid; the winning phase is the beat anchor.
* **Tempo over time** (`tempo_track.rs`) – local tempo from 8 s autocorrelation windows (0.7–1.4× the global
  period, median-filtered; after Grosche & Müller 2011), dynamic-programming beat tracking against that local
  period (after Ellis 2007), sub-frame beat timing, and a weighted least-squares linear spline of beat time
  against beat number with knots added where the error exceeds the tracker's own noise and pruned again. The
  result replaces the rigid grid only when the beats clearly leave it and the variable grid lands on clearly
  more onset energy in some 8 s window and less in none; weak beats are not fitted.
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
