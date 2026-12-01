# Video decks

DjCraft plays music videos on its decks. The sound of a video file plays through the deck like any
track (tempo, key lock, EQ, effects, loops, cues, scratching), and the picture follows the deck's
playhead exactly: the audio is the clock, so tempo changes, reverse, loops, hot-cue jumps and
scratches move the picture with it. A **video mixer** combines the decks' pictures, by default
following the audio crossfader, and an **output window** shows the mix, full screen on a projector
or TV.

## Supported files

Pictures are decoded in pure Rust by the suite's clean-room decoders
([craft-libs](https://github.com/storytold/craft-libs) `craft-video`, demuxing by `craft-media`).
No FFmpeg, GStreamer or system codec library is used.

| Container | Extensions | Picture codecs decoded | Sound |
|---|---|---|---|
| MP4 / QuickTime | `.mp4`, `.m4v`, `.mov` | H.264, VP9, AV1, Motion JPEG | AAC, ALAC, FLAC, MP3, PCM (Symphonia); Opus, AC-3, E-AC-3 (craft-audio) |
| Matroska / WebM | `.mkv`, `.webm` | H.264, VP8, VP9, AV1, Motion JPEG | Vorbis, FLAC, AAC, MP3 (Symphonia); Opus, AC-3, E-AC-3 (craft-audio) |

The sound is decoded by `djcraft-analysis` (see [ARCHITECTURE.md](ARCHITECTURE.md#decoding)):
Symphonia first, then craft-audio's native decoders for what Symphonia cannot read, so VP9 + Opus
web videos load with their sound.

Tested end to end with generated files: H.264 Baseline (MOV), H.264 High with B-frames and CABAC
(MP4), Motion JPEG (Matroska, also with Opus sound); Opus sound alone in WebM, MP4 and Ogg. VP8,
VP9 and AV1 go through the same path and craft-video's own conformance-tested decoders, but no
file of those codecs was played in DjCraft yet. Pictures with
more than 8 bits are shown at 8 bits; interlaced pictures are shown as coded (fields not woven).

Not decoded: H.265/HEVC, MPEG-2, MPEG-4 Part 2 (DivX/Xvid), ProRes, Theora, pictures larger than
4096 × 2304. A file whose picture codec is not decoded **still loads**: its sound plays and the deck shows *video codec not supported: …*.

## Using it

1. Scan a folder or drop a video file on a deck. Library rows of files with pictures are marked 🎬.
2. A deck holding a video shows a small picture under its title, the codec and size, and how many
   new pictures per second it receives.
3. **🎬 Video** in the top bar opens the video mixer:
   - **Open output window**: a second window. Move it to the projector's screen, then
     **Full screen output** (or F11 / double-click in the output window; Esc leaves full screen).
     DjCraft remembers where the window was, so it reopens on the same screen.
   - **Transition**: Cut, Fade, Wipe left, Wipe right.
   - **Follow the audio crossfader** (on by default). Off: the **Video fader** sets the mix.
   - **Show artist and title on the output**: a caption for the deck that fills most of the screen.
   - **Picture delay**: shift the pictures against the sound (−500 to +500 ms) to match a
     projector's or TV's latency.
   - **Decode size**: 720p or 1080p. Larger videos are scaled down to it when decoded.

Routing: side A of the mix is the deck assigned to the left of the crossfader, side B the one on the
right. With several decks on a side, the audible playing deck with the highest channel fader wins; a
deck whose channel fader is closed is off screen; decks assigned to "thru" fill a side that has none.
When only one side has a picture it stays on screen in full (an audio-only track on the other side
does not black out the screen).

### Controller mapping

| Action (mapping file name) | Control | Does |
|---|---|---|
| `video_crossfader` | fader/knob | The video fader (used when not following the audio crossfader) |
| `video_transition` | button | Next transition |
| `video_output` | button | Open / close the output window |
| `video_link` | button | Follow the audio crossfader on / off |

They run the commands `video.fader.set`, `video.transition.next`, `video.output.show` and
`video.link`. These are also in **MIDI → learn**.

### Without the window

Everything except drawing works headless through the `video.*` commands
([automation.md](automation.md)): `video.state` reports each deck's movie (codec, size, whether it
decodes and why not), what is on screen and the mixer settings, also as `video` in
`session.state`; the transition, link, video fader, caption, picture delay and decode size have
their own commands. Opening the output window (`video.output.show`, `video.output.fullscreen`)
needs the desktop app; a headless session refuses it. Settings (transition, link, caption, delay, decode size,
output position and full screen) are stored in `config.toml` under `[video]`.

## How it works

`crates/video` (`djcraft-video`, no UI toolkit):

- `Media` opens the container, picks the picture track and builds its index (samples in decode
  order, presentation order and times, keyframes).
- `FrameDecoder` returns the picture at a presentation index: it keeps decoding forward on the same
  codec state while requests move forward, and restarts from the keyframe at or before the target
  on a jump backwards or past the next keyframe. Decoded pictures are converted to RGBA only when
  they are kept; a bounded cache holds pictures ahead (playing forward) or behind (reverse) the
  playhead, so reverse play decodes a group of pictures once instead of once per picture.
- `VideoPlayer` runs one `FrameDecoder` per deck on its own thread. Each UI frame the app sends it
  the deck's position (`SharedState` deck position ÷ sample rate − picture delay). Requests
  overwrite each other, so fast scrubbing drops the pictures in between; a walk that the playhead
  has left is abandoned between two coded samples. Nothing waits on the decoder: the UI copies the
  newest picture pointer under a lock held only for that copy, and the audio thread is not involved.
- `mix` decides the routing and the transition layers (opacity and visible span per deck).

`crates/session/src/video.rs` owns one `VideoPlayer` per deck holding a movie, feeds it on every
session tick, and keeps the mixer state and settings. The app uploads a deck's picture to its own egui texture only when a new picture arrives (one
texture per deck, replaced in place) and draws the mix with the glow backend: a fade is a tinted
second texture, a wipe a clipped one.

Limits: coded pictures over 64 MiB, more than 1 000 000 pictures per track and a request needing
more than 1 GiB of coded data are refused; damaged pictures are skipped (the codec conceals what it
can) and the previous picture stays up. Decoders keep their picture memory under craft-video's
budget. The cache holds about 160 MiB of pictures per deck (≈ 19 pictures at 1080p).

## Performance

Measured on the 4-core development container (no GPU, Mesa software OpenGL, shared with other
builds), release build, a 30 fps H.264 High-profile test video with B-frames:

| | 1280 × 720 | 1920 × 1080 |
|---|---|---|
| Decode + RGBA conversion, one thread (`decode_bench`) | ≈ 148 pictures/s | ≈ 61 pictures/s |
| App: new pictures per second on the deck (source 30/s) | 28–29 | 25–27 |
| App: output window frame rate (software GL) | 32–35 | 26–29 |

Treat these as lower bounds: real hardware has a GPU for the texture uploads and drawing, and the
test picture (gradients) is easier to decode than camera footage. Two 1080p decks at once each need
a core for decoding. Reproduce with
`cargo run --release -p djcraft-video --example decode_bench`, and write test videos with
`--example decode_bench -- --write OUT.mov 1920 1080 600` or `--example test_clip -- OUT.mov 30`
(pictures that show their own frame number).

## Missing

- **H.265/HEVC** (common from phones): craft-video has a decoder (`hevc-decode`), but no suite app
  ships H.265 decoding yet; enabling it is one feature flag once the owners decide on it.
- Choosing the output monitor from a list: eframe 0.31 has no monitor list, so the output window
  reopens where it was last placed instead.
- Luma-key style transitions, karaoke and lyrics are not implemented.
- Edit lists and audio priming: the picture's time is the container's presentation time. Sound
  decoded by craft-audio (Opus, AC-3) has its priming removed (Opus pre-skip, Matroska
  `CodecDelay`, the MP4 edit list); sound decoded by Symphonia (AAC, MP3, ...) starts at the first
  decoded sample, so files with a long audio pre-roll can be a few tens of milliseconds off (the
  picture delay setting corrects it).
