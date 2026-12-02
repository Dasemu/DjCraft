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
     DjCraft remembers where the window was, so it reopens on the same screen. See
     [Choosing the output screen](#choosing-the-output-screen) for what DjCraft can and cannot do.
   - **Transition**: Cut, Fade, Wipe left, Wipe right, Add, Cut on the beat, Pattern (see
     [Transitions](#transitions)).
   - **Follow the audio crossfader** (on by default). Off: the **Video fader** sets the mix.
   - **Show artist and title on the output**: a caption for the deck that fills most of the screen.
   - **Picture delay**: shift the pictures against the sound (−500 to +500 ms) to match a
     projector's or TV's latency.
   - **Decode size**: 720p or 1080p. Larger videos are scaled down to it when decoded.
   - **Text on the output**, **Karaoke lyrics**, **Key one picture over the other** and **Output
     screen**: see below.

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
| `video_overlay` | button | Show / hide the text overlay |

They run the commands `video.fader.set`, `video.transition.next`, `video.output.show`,
`video.link` and `video.overlay.show`. These are also in **MIDI → learn**.

### Transitions

| Transition (`video.transition.set`) | What happens as the fader moves from A to B |
|---|---|
| `cut` | A hard switch at the middle. |
| `fade` | B fades in over A. |
| `wipe_left`, `wipe_right` | B slides in from the right or the left edge. |
| `add` | Additive dissolve: A fades out while B is added, so the middle is brighter than either picture. |
| `beat_cut` | A cut, but the switch waits for the next beat of the deck that comes in (see below). |
| `pattern` | B appears where a greyscale pattern is below a threshold the fader sweeps, with a soft edge. The pattern is set with `video.pattern.set`: `linear` (diagonal), `radial` (circle), `blinds`, `clock` (a sweep), `diamond` or `noise` (blocks in a fixed order). |

The patterns are generated in code (nothing is loaded from files), so they look the same on every
machine. At a pattern's start and end one picture is shown alone. Pattern and additive
transitions, and keyed pictures, are blended on the CPU into one picture that the output uploads
like a deck's picture; the plain transitions stay two texture layers on the GPU.

**Cut on the beat.** The fader chooses a side as for a cut, but the picture changes only when the
deck of that side reaches its next beat, using the deck's beat grid and the audio position (so
tempo changes, loops and scratches count). If that deck is not playing or has no beat grid, no
beat is coming, so it cuts at once. Moving the fader back before the beat cancels the switch.
`video.state` shows `beat_cut.showing` and `beat_cut.waiting_for_beat`.

**Keys.** `video.key.set` makes part of one side's picture transparent so that the other side
shows through: side `a` or `b`, mode `luma` (pixels as bright as the key colour, within the
tolerance: key out black or white) or `chroma` (pixels of the key colour's hue, whatever their
brightness: a green or blue screen), a colour (`#rrggbb`) and a tolerance from 0 to 1, with a
soft edge. Each side has its own key. The keyed side is still governed by the fader: with a key
on B and the fader fully on B, B shows over A; with the fader on A, B is not visible. With a key
on a side, both pictures are composed even at the ends of the fader.

Cost of the CPU compositor, measured with `cargo run --release -p djcraft-video --example
composite_bench` on the shared 4-core development container (milliseconds per composed picture,
one core; the output composes only when a new picture arrives or the fader moves):

| | 1280 × 720 | 1920 × 1080 |
|---|---|---|
| Plain blend (fade) | 2.8 | 6.3 |
| Additive dissolve | 3.2 | 7.2 |
| Pattern (diagonal, circle, noise, ...) | 3.0 | 6.9 |
| Brightness key | 4.6 | 10.4 |
| Colour key | 6.3 | 14.6 |

A pattern is generated once per pattern and size (up to 31 ms for the clock sweep at 1080p, the
slowest). A picture at 30 per second leaves 33 ms, so a keyed 1080p mix uses under half of one
core's frame time on this machine; on a slower CPU choose 720p decode size.

### Text on the output

Under **Text on the output**: type the words and **Show the text** (or press the controller
button). Position (top, middle, bottom), size (small, medium, large) and colour come from fixed
sets; the colours are theme colours (`video.caption`, `accent.solid`, `status.good`,
`status.warn`), so every theme applies. **Scroll like a ticker** moves the text across the output
right to left. Commands: `video.overlay.text`, `video.overlay.show`, `video.overlay.style`. The
text is kept in the settings (at most 200 characters).

### Karaoke lyrics

When the track on a deck has a lyrics file beside it with the same name and the extension
`.lrc` (`song.mp3` and `song.lrc`), the output shows the current line and, smaller, the next
one, in time with the deck's audio position less the picture delay. Because it follows the audio
position, tempo changes, loops, hot cues and scratching move the lyrics with the music. The
lines are those of the deck on screen, or else of the audible playing deck that has lyrics. With
no lyrics there is no line: the output never shows placeholder text.

The file is in the LRC text format: lines such as `[01:23.45] words` (minutes, seconds, then
tenths, hundredths or thousandths; the fraction may be left out), several timestamps before one
line, the `[ti:]`, `[ar:]` and `[offset:±ms]` tags. Enhanced word timing (`<01:23.45>` inside a
line) is read but not used: the tags are removed and the line is timed as a whole. The file is
read as UTF-8 (other bytes are replaced), at most 1 MiB, 10 000 lines and 200 characters a line;
lines with a bad timestamp are skipped, and a file without a single timed line is refused.
`video.lyrics.load` names another file for a deck (through the session's file access, so
`djcraft-cli mcp` and the control channel only read inside their read roots; the `.lrc` beside a
track is looked up the same way) and `video.lyrics.clear` forgets it; `video.karaoke` switches
the line on the output on and off.

### Choosing the output screen

**DjCraft cannot list your monitors.** The windowing layer it uses (eframe/egui 0.31 on winit
0.30) tells a window only the *size* of the screen it is on, not where the screens are, how many
there are or their names; the list is reachable only from the event loop that eframe keeps to
itself, or through `unsafe` platform code, which DjCraft does not use. So there is no monitor
picker; what there is, under **Output screen**:

- **Move to the next screen** (`video.output.next_screen`): goes to the next placement you saved.
  With none saved it moves the window right by the width of the screen it is on. That is a
  guess that suits screens side by side; DjCraft does not know a screen is there, and says
  *guess* in the command's result.
- **Save this placement** (`video.output.remember`, up to eight) records where the window is now
  (drag it to the projector first), **Go** returns to it (`video.output.place`), **Forget**
  removes it (`video.output.forget`). Placements are kept in the settings.
- `video.output.place` with `x` and `y` moves the window's top left corner to any position in the
  desktop's coordinates.
- A full screen window leaves full screen, moves, and goes full screen again on the screen it
  lands on. The window system may refuse to place a window (Wayland does); the mixer shows the window's reported position and screen size, so you can see
  whether it moved. The position and screen size are in `video.state`.

Moving and full screen were tried here only on a bare X server without a window manager, where
the move works and full screen cannot be requested; they are unchecked on real multi-monitor
setups.

### Without the window

Everything except drawing works headless through the `video.*` commands
([automation.md](automation.md)): `video.state` reports each deck's movie (codec, size, whether it
decodes and why not), what is on screen and the mixer settings, also as `video` in
`session.state`; the transition, pattern, keys, link, video fader, caption, overlay, karaoke
lyrics, picture delay and decode size have their own commands. The lyrics line and the cut on
the beat run in a headless session too (`video.state` shows `beat_cut` and `karaoke`); the
compositor runs only while the output window is open, and `video.state` says in `composite`
whether the current mix needs it. Opening the output window (`video.output.show`,
`video.output.fullscreen`) and moving it need the desktop app; a headless session refuses them. Settings (transition,
pattern, keys, link, caption, overlay text and style, karaoke, delay, decode size, output position,
placements and full screen) are stored in `config.toml` under `[video]`.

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
- `mix` decides the routing and the transition layers (opacity and visible span per deck), and
  when the CPU compositor is needed; `composite` is that compositor (patterns, additive blend,
  keys); `lyrics` reads LRC files; `BeatCut` is the cut-on-the-beat state machine.

`crates/session/src/video_fx.rs` holds the rest of the output's state and its commands: the
compositor's output, the beat cut, per-deck lyrics (found beside a track when it loads), the
overlay and the output window placement requests. `crates/session/src/video.rs` owns one `VideoPlayer` per deck holding a movie, feeds it on every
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
- Choosing the output monitor from a list (see [Choosing the output screen](#choosing-the-output-screen)):
  eframe 0.31 has no monitor list.
- Word-by-word karaoke timing (the enhanced LRC format is read as whole lines).
- Edit lists and audio priming: the picture's time is the container's presentation time. Sound
  decoded by craft-audio (Opus, AC-3) has its priming removed (Opus pre-skip, Matroska
  `CodecDelay`, the MP4 edit list); sound decoded by Symphonia (AAC, MP3, ...) starts at the first
  decoded sample, so files with a long audio pre-roll can be a few tens of milliseconds off (the
  picture delay setting corrects it).
