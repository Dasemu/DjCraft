# DVS: controlling decks with timecode vinyl or CDs

DjCraft can follow a **timecode record** (or timecode CD) played on a turntable or CD player. The
audio of the control record enters through a sound-card input, DjCraft measures how fast and in which
direction the record turns, and the deck plays the loaded track at exactly that speed: nudging,
backspins and scratches work like with real vinyl.

There are two ways to follow a record:

* **Relative mode** (any quadrature timecode, including commercial control records): speed and
  direction are followed, the needle position is not. You drop the needle anywhere; jumping in the
  track is done with hot cues, loops, beat jump or the waveform.
* **Absolute mode** (only with the **DjCraft timecode signal**, an open signal described
  [below](#the-djcraft-timecode-signal) that you can generate, burn to CD or have cut to vinyl): the
  needle position on the record *is* the position in the track. Drop the needle a third of the way
  in and the deck jumps a third of the way into the track.

**Commercial timecode records and CDs work in relative mode only.** Their position codes are not
publicly specified, so DjCraft does not read them.

## Wiring

```
turntable A ──phono──▶ sound card IN 1/2 ─┐                ┌─▶ OUT 1/2 ─▶ mixer / speakers
turntable B ──phono──▶ sound card IN 3/4 ─┴─▶ DjCraft ─────┴─▶ OUT 3/4 ─▶ headphones (optional)
```

* Use an audio interface with at least **2 inputs per deck** (4 inputs for two decks). DJ interfaces
  sold for DVS have switchable **phono/line** inputs: use *phono* for turntables (the interface adds
  the preamp), *line* for CD players.
* Without a phono preamp a turntable gives only a few millivolts. DjCraft normalises the level
  automatically and accepts signals down to the detection threshold (default −54 dBFS RMS), so most
  setups work, but a preamp gives a cleaner signal.
* Ground the turntable to the interface or mixer to keep hum low. Hum and DC are filtered, but a strong
  hum close to the carrier level makes slow scratches less precise.
* The input may be a different device from the output and may run at a different sample rate:
  DjCraft converts it and follows the drift between the two clocks (see
  [Input conversion](#input-conversion-and-latency)).

## Settings

**Settings → Audio → Inputs / DVS**

| Setting | Meaning |
|---------|---------|
| Input device | The capture device. *None* disables audio input (everything else keeps working). The input is opened at the output's sample rate when the device supports it, otherwise at the nearest common rate (48, 44.1, 96, 88.2, 192 or 32 kHz) and converted. |
| Input channels | 2 (inputs 1/2) or 4 (inputs 1/2 and 3/4). |
| Deck → Mode | **INT** internal transport, **ABS** absolute timecode (DjCraft timecode only), **REL** relative timecode, **THRU** pass the input audio through the deck. The mode is remembered. |
| Deck → Input | Which stereo pair feeds the deck (default: deck A ← 1/2, deck B ← 3/4). |
| Timecode | Signal / carrier preset: **DjCraft timecode, 2 kHz (relative and absolute)**, 1 kHz (Serato CV02 compatible), 2 kHz (Traktor Scratch MK1 compatible), 2.5 kHz (Traktor Scratch MK2 compatible), 1.3 kHz (MixVibes DVS compatible), or a custom frequency. Only the DjCraft signal offers absolute mode. |
| Record speed | 33⅓ or 45 rpm: the turntable speed that counts as 1.0×. Set it to match your turntable's speed button. |
| Swap L/R | Swap the two channels (reverses the direction). |
| Invert phase | Invert the right channel's polarity (also reverses the direction; fixes a cartridge or cable wired out of phase). |
| Tempo slider multiplies record speed | Off (default): the record has full control and the tempo slider is ignored. On: the tempo slider and pitch bend are applied on top of the record speed ("software pitch"), in relative mode only. |
| Threshold | Minimum input level accepted as timecode. Lower it for very quiet inputs, raise it if surface noise is mistaken for signal. |

Each deck header also has a small mode button with a signal LED (filled = timecode detected, hollow =
no signal); clicking it cycles **INT → ABS → REL → THRU** (ABS is skipped when the deck's timecode
has no position code). In absolute mode the button reads **ABS** while the deck follows the needle
and **ABS›REL** (relative colour, absolute outline) while the position is not known yet and the deck
follows speed and direction only. The MIDI actions `dvs_mode` (cycle) and `dvs_internal`,
`dvs_absolute`, `dvs_relative`, `dvs_through` do the same (see [MIDI.md](MIDI.md)); automation uses
`deck.dvs_mode.set`, `deck.dvs_mode.cycle`, `deck.dvs.configure` and `deck.dvs.state` (see
[automation.md](automation.md)).

### Modes

* **REL (relative)**: the deck's playback rate follows the record. Play/pause buttons have no effect
  (the record is the transport): lift the needle or stop the platter to stop. When the signal
  disappears (needle lifted, input unplugged) the deck spins down over 150 ms instead of clicking to a
  halt. Hot cues, loops, beat jumps and seeks move the playhead while the record keeps spinning. Key
  lock is honoured near normal speed (0.8–1.25×, forwards); further away, and when scratching or
  playing backwards, the deck switches to the vinyl-style direct path so scratches sound natural.
* **ABS (absolute)**: speed and direction as in REL, and the track position follows the needle:
  * **Needle drop**: once the position is read (about 50 ms at normal speed, see
    [Measurements](#measurements)) the deck jumps there if it is more than 30 ms off; smaller
    differences are corrected smoothly (at most 2 % faster or slower) so nothing clicks.
  * **Lead-in**: the first 2 seconds of the signal come before the track. With the needle there the
    deck waits at the start of the track, silent; the track starts when the needle reaches the end of
    the lead-in.
  * **End**: when the needle is past the end of the loaded track the deck waits at the track's end,
    silent, until the needle comes back. When the signal itself ends (end of the record or CD) there
    is no signal: the deck spins down and stops as in REL.
  * **Not known yet**: after a needle drop, after a dropout and right after the record turns around
    (scratches), the position is confirmed again from the code before it is used; meanwhile the deck
    follows speed and direction only (shown as ABS›REL). A guessed position is never used.
  * **Jumping on the deck** (hot cue, loop, beat jump, seek) cannot be matched by the record, so the
    deck switches to **REL** and plays on from where you jumped. Switch back to ABS to follow the
    needle again.
  * The tempo slider never applies in ABS (the record defines time).
  * Wiring: the position code also tells which way the record really turns. With left and right
    swapped or one channel inverted, ABS plays in the right direction anyway and Settings says what
    is wrong, so you can fix *Swap L/R* / *Invert phase* for REL too.
* **THRU**: the input audio replaces the track and goes through the deck's trim, EQ, filter, effects,
  meters and channel fader like any other source. Use it to mix real records or an external player.
* **INT**: the deck plays on its own; the input is still metered so you can check the signal.

## Making a DjCraft timecode record or CD

Write the signal to a WAV file, from the window or from the command line.

**In the app**: Settings → Audio → Inputs / DVS → **Timecode file**. Choose the length (up to 120
minutes) and the sample rate (44.1 kHz is a CD's); the panel shows the size the file will have (a WAV
file cannot hold more than 4 GiB, so 120 minutes works up to 96 kHz); press **Save as…**, pick the
file, and watch the progress bar. The window stays usable while the file is written, and **Cancel**
stops it and deletes the partial file. The result (saved, failed with the reason, or cancelled) stays
in the panel. A full disk, a folder you may not write to and a folder that does not exist are
reported in those words. The generator writes one format, 16-bit stereo WAV, so there is no bit-depth
choice.

**From the command line**:

```
djcraft-cli timecode generate --minutes 20 --rate 44100 djcraft-timecode.wav
```

(or the automation command `dvs.timecode.generate {"path": …, "minutes": 20, "sample_rate": 44100}`
in `djcraft-cli run` / `mcp` or the app's control channel). The file is 16-bit stereo, peaks at −6 dBFS, and starts with the
2-second lead-in. Up to 120 minutes.

**How the write works.** A file of that size takes a while, so in the app it is a background job of the
session, one at a time: `dvs.timecode.generate` returns at once (`{"started": true, …}`),
`dvs.timecode.state` reports `state` (`idle`, `running`, `done`, `failed`, `cancelled`) and `progress`
from 0 to 1, and `dvs.timecode.cancel` stops it. The file is written next to its final place under the
name `<file>.djcraft-partial` and renamed when it is complete, so a cancelled or failed job leaves
nothing behind and an existing file of the same name is replaced only by a complete one. The path goes
through the session's file access like every other path (the control channel only writes inside its
write roots). An **offline session** (`djcraft-cli run`, `mcp`, tests) waits for the job and answers
with the finished file's summary, so scripts stay deterministic, as stem separation and library imports
do there; `djcraft-cli timecode generate` also waits.

* **CD**: burn it as an audio CD (44.1 kHz). Turn off normalisation, crossfades, "sound check" and any
  EQ in the burning program. One track per side is enough; a 74-minute CD covers a 72-minute track.
* **Media player / file player**: play the file from any player that leaves the audio untouched
  (no EQ, no volume levelling, no time-stretching) into the DVS input.
* **Vinyl**: give the file to a cutting engineer as a flat master (the cutting system applies the RIAA
  pre-emphasis as for any record). Ask for no compression, limiting or stereo-width processing, and
  for the channels to stay as they are (no swap, no polarity change). 15–20 minutes fit a 12" side at
  33⅓ rpm. If you cut at 45 rpm with the file played at its normal speed, set *Record speed* to 45.

Set the deck's **Timecode** to *DjCraft timecode*. Relative mode works with the DjCraft signal too.

## The DjCraft timecode signal

An open specification: anyone may implement a generator or decoder for it.

**Version 1**

| Parameter | Value |
|-----------|-------|
| Carrier | stereo quadrature sine: `L = A(φ)·cos φ`, `R = A(φ)·sin φ` |
| Carrier frequency | 2000 Hz at nominal speed (33⅓ rpm reference); φ increases when playing forwards (left leads right by 90°) |
| Bits | one per carrier cycle: cycle `k` (`2πk ≤ φ < 2π(k+1)`) carries bit `a_k` |
| Sequence | binary maximal-length sequence of degree 24: `a_{k+24} = a_k ⊕ a_{k+17} ⊕ a_{k+22} ⊕ a_{k+23}` (characteristic polynomial x²⁴ + x²³ + x²² + x¹⁷ + 1), `a_0 … a_23 = 1`; period 2²⁴ − 1 = 16 777 215 bits ≈ 139.8 min |
| Modulation | amplitude of both channels: `1` → 1.0, `0` → 0.75; from cycle `k−1`'s level to cycle `k`'s along a raised-cosine ramp over φ ∈ [2πk − π/4, 2πk + π/4]: `A = a + (b − a)·(1 − cos(π w))/2`, `w = (φ − 2πk + π/4)/(π/2)` |
| Position | record time = φ / (2π · 2000 Hz) at nominal speed; any 24 consecutive bits name their position |
| Lead-in | record time 0–2 s: before the track (track time = record time − 2 s) |
| Level | a `1` bit peaks at −6 dBFS in generated files |
| Length | generated files: up to 120 minutes |

**Why these values**

* *Quadrature carrier*: speed and direction decode exactly as with any timecode (the phase of
  `(L, R)` turns at the carrier frequency), so relative mode needs nothing new.
* *2 kHz*: high enough that a bit arrives every 0.5 ms at normal speed (fast lock, fine low-speed
  resolution), low enough that at 3× (6 kHz) it stays well inside a worn record's, a cheap
  cartridge's and a 44.1 kHz input's bandwidth, and far above 50/60 Hz hum and rumble.
* *One bit per cycle, a window of 24*: an m-sequence has every non-zero 24-bit pattern exactly once
  per period, so 24 bits (12 ms at normal speed) identify the position anywhere on a 140-minute
  signal. Degree 24 is the smallest that covers a long CD side at 2000 bits/s.
* *Amplitude keying at 0.75*: the phase, which carries speed and direction, is untouched. 0.75
  keeps a clear decision margin (±12.5 % around the threshold; noise is averaged over a quarter cycle)
  while the radius of the ring varies by only ±14 %, so the signal still looks like a clean ring and
  the noise gate stays strict. Both channels change together, so channel imbalance and swaps do not
  affect the bits.
* *Changes on the cycle boundary with a quarter-cycle raised-cosine ramp*: no steps in the waveform
  (cutters, CD players' filters and phono stages do not ring), and three quarters of every cycle
  hold a steady level to measure. Because the envelope is a function of the phase, playing at any
  speed or backwards only scales the signal in time.
* *Lead-in of 2 s*: dropping the needle at the edge of the record starts the track at a
  predictable moment.

**Decoding (how DjCraft does it; other decoders may differ)**

1. The relative decoder band-limits each channel, normalises the levels and tracks the unwrapped
   phase Φ of `(L, R)` and the radius of the normalised point.
2. The phase axis is shifted by the band-limiting filters' group-minus-phase delay at the current
   carrier frequency (computed from their coefficients), in the direction of travel, so the
   amplitude ramps line up with the phase they were written at.
3. Each quarter cycle's mean radius (relative to its running mean) is measured; the eighth of a cycle
   with the least contrast between high and low levels is where the level changes, and the quarter
   opposite it decides the bit (decision-directed thresholds midway between the tracked `1` and `0`
   levels). Quarters that saw a click, a dropout or a wandering radius give no bit.
4. 24 consecutive bits are looked up in both reading directions (playing forwards, or the channels
   reversed): a table of every 256th register state plus at most 255 register steps (baby-step
   giant-step) finds the position in a few microseconds. A candidate must then predict the next 24
   bits exactly before it becomes a lock (a false lock needs 24 random bits to match: about one in
   16 million).
5. While locked, every bit is checked. After a turnaround, a click or a dropout (the AC-coupled input
   loses the phase while the record stands still, so the cycle count can slip) the lock is not used
   until 16 fresh bits confirm it or move it by up to ±8 cycles; with no fitting offset the needle
   has moved and the search starts again. Eight errors among the last 32 bits also end a lock.
6. The reported position interpolates within the cycle from the phase. Confidence rises from about
   0.4 at lock to 1.0 after 64 confirmed bits and drops with recent bit errors. Which reading
   direction and which quarter the level change sits in tell the wiring (swapped channels, one or
   both channels inverted).

## Input conversion and latency

The input callback pushes the capture samples, as 4-channel frames at the **device's** rate, into a
lock-free ring buffer; the audio output callback converts one block per callback to the engine rate
with a variable-ratio cubic interpolator (preceded by a low-pass at 0.45 × the output rate when
converting down). Neither callback blocks, locks or allocates.

* **Clock drift**: a proportional-integral loop (natural frequency 0.2 Hz) trims the conversion ratio
  so that the buffered input stays at its target: one input block + one output block + 5 ms. The
  buffered amount includes what the device has captured since its last callback (from the callback's
  timestamp), so block-wise delivery does not wobble the ratio. Up to ±2 % mismatch is followed; the
  decoded speed is measured against the output clock, so 1.000× stays 1.000×.
* **Underrun** (the input runs dry): the input fades out over 2 ms from its last value, the deck sees
  "no signal", one underrun is counted, and the input fades back in once the target is buffered again.
* **Overrun** (more than 50 ms above the target): fade out, drop the excess, fade in; one overrun is
  counted. When the ring itself is full the input callback drops its block (counted as a dropped
  block).
* Only the input fades: the master output never sees a step from an input problem.

Settings → Inputs / DVS shows the input's rate (and whether it is converted), the buffered latency
and its target, the measured clock drift in ppm, and the underrun / overrun / dropped-block counters;
`deck.dvs.state` reports the same.

## Calibration and signal check

The panel on the right of the deck settings is an **X/Y scope** (Lissajous plot) of the deck's input
pair, the standard way to check a timecode signal:

* A **round ring** turning counter-clockwise when playing forwards: everything is fine. The DjCraft
  signal shows two rings close together (the `1` and `0` levels).
* An **ellipse or tilted oval**: one channel is louder than the other or the two channels are not 90°
  apart (worn stylus, dirty record, cartridge alignment). DjCraft corrects level imbalance
  automatically, but a clean circle gives the best low-speed precision.
* A **diagonal line**: both channels carry the same signal (mono cable, mono switch on the
  interface, a single channel wired to both inputs). Timecode cannot be read from a mono signal.
* The ring turns **clockwise** while the record plays forwards and the speed reads negative: enable
  *Swap L/R* (or *Invert phase*). With the DjCraft signal the panel names the fault.
* **A fuzzy cloud**: too much noise or hum; check grounding and cables, and the phono/line switch.

Below the scope: decoded speed (e.g. `+1.000×` at normal speed), input level in dBFS and a rotation
quality figure; with the DjCraft signal also the needle position (`needle 3:25.120`, or the time left
in the lead-in), the position confidence and any wiring problem. With the record at 33⅓ rpm and
*Record speed* set to 33⅓, the speed should read close to 1.000×; if it reads ≈1.350× the turntable
is at 45 rpm (or the other way around).

`djcraft_dsp::timecode::TimecodeGenerator` produces a plain quadrature carrier and
`djcraft_dsp::timecode_position::CodeGenerator` the DjCraft signal, for any speed curve; the tests
use both.

## How relative decoding works

1. Per deck, the decoder (`djcraft_dsp::timecode::TimecodeDecoder`, real-time safe, no allocation)
   removes DC, band-limits the signal (4th-order low-pass above the 4× carrier, plus a high-pass that
   follows the decoded carrier at ¼ of its frequency and so removes 50/60 Hz hum at normal speed while
   still letting slow scratches through), normalises each channel's level (fast attack after a needle
   drop, slow otherwise), then tracks the phase angle `atan2(right, left)` of the rotating signal. The
   unwrapped phase difference between samples is the instantaneous carrier frequency; its sign is the
   direction.
2. The frequency is smoothed by a two-pole filter whose time constant is about one carrier cycle (≈1 ms
   at normal speed, at most 4 ms when slow), with lag compensation so that accelerations and scratches
   are followed without delay. The latency at normal speed is a couple of milliseconds plus the
   audio buffer.
3. A gate with hysteresis decides whether a carrier is present: the input level must exceed the
   threshold **and** the rotation must be clean (a quadrature carrier has a constant radius, noise and
   hum do not; for the DjCraft signal the limit allows for its two levels). Silence, noise, hum and a
   lifted needle give "no signal" and speed 0, never random speeds. When the carrier collapses
   suddenly the last good value is held until the gate closes.
4. In REL and ABS mode the deck's rate is set from the decoded speed once per audio block and smoothed
   per sample (≈1 ms) for click-free changes.

## Measurements

Synthetic signals in the unit tests (no turntable, CD player or pressed record was available):

* Relative: constant speeds from 0.02× to 4× in both directions decode within 1 % (mean); every
  preset is checked at 0.1×, ±1× and 3.5× at 44.1, 48 and 96 kHz; 20 dB SNR noise plus hum, DC offset
  and a 2.5:1 channel imbalance still decode within 1 % mean / 5 % instantaneous; direction reversals
  during a scratch are detected within 8 ms; a lifted needle reads as "no signal" within 20 ms.
* Absolute, needle drop to the first reported position: ≈ 49 ms at 1×, ≈ 77 ms at 0.5×, ≈ 31–34 ms
  at 2.5–3× (44.1, 48, 88.2 and 96 kHz alike; about half of it is the signal gate opening, the rest
  48 bits). Every reported position is within 0.3 ms of the truth (typically 0.06 ms at 1×) across
  −3× to +3×, speed sweeps through a stop, scratches (±1.5× at 3 Hz: position available ≈ 80 % of the
  time, re-confirmed after each turnaround), 20 dB SNR noise with hum, ±6 dB level swell, clicks every
  250 ms and 4 ms dropouts every 700 ms (≈ 80 % coverage, never a wrong position), a RIAA playback
  curve applied to the flat signal, and all channel swaps and inversions (each identified).
  Decoded as a plain carrier (no code) or noise, no position is ever reported.
* Input conversion: 44.1, 48, 88.2 and 96 kHz inputs into a 48 kHz engine with ±0.5 % clock drift
  read 1.000× within 0.3 % after 4 s, the drift loop's correction matches the drift within 10 %, the
  buffered latency stays within ±10 ms of its target, and no underrun or overrun occurs. A 60 ms input
  stall and a 150 ms burst each cause one underrun / overrun, faded, with no step larger than the
  signal's own.
* CPU (release build, one core of the development machine): relative decoding ≈ 77 ns per input
  sample (0.37 % of a core per deck at 48 kHz); with the position code ≈ 101 ns (0.49 %). The
  position index (768 KiB, shared by all decks) is built once in ≈ 34 ms when the engine starts; a
  window lookup takes ≤ 4 µs and happens only while searching.

## Limitations

* Absolute mode needs the DjCraft timecode signal. Commercial control records and CDs work in
  relative mode only (their position codes are not publicly specified).
* Nothing here has been tried with real hardware yet: no turntable, CD player, audio interface or
  cut record. Real cartridges, worn grooves and preamps may need the thresholds tuned.
* Below ≈0.02× (very slow hand movement) the carrier is too low to be separated from hum and rumble;
  speeds there read as stopped or are less precise (a few percent). The position is re-confirmed
  after the record turns around, so during fast back-and-forth scratching ABS falls back to relative
  for ≈ 10–25 ms after each turn.
* One input device at a time; with 4 inputs, decks A and B can be controlled. Decks C and D can be
  routed to either pair, but there is no second device.
* The timecode generator has no button in the desktop app; it runs from `djcraft-cli` and from
  automation (also the app's control channel, where the window waits while the file is written).

## Sources

The relative decoder was written from first principles: a quadrature (sine/cosine) carrier is a
rotating phasor, so its instantaneous frequency is the derivative of `atan2(Q, I)`. The carrier
frequencies of the presets are taken from public product descriptions of the respective control
records. No code from other DVS software was consulted.

The DjCraft signal and its decoder use textbook techniques: maximal-length shift-register sequences
and their window property (S. W. Golomb, *Shift Register Sequences*, 1967 / rev. 1982, ch. III; the
tap set 24, 23, 22, 17 appears in Xilinx application note XAPP052, P. Alfke, 1996, and the tests
check the period), amplitude-shift keying with decision-directed thresholds (J. G. Proakis and
M. Salehi, *Digital Communications*, 5th ed., §4.3, §6.2), baby-step giant-step lookup (D. Shanks,
1971; A. Menezes et al., *Handbook of Applied Cryptography*, §3.6.2), the RIAA playback curve used in
the tests (IEC 60098 time constants 3180 µs, 318 µs, 75 µs), and the drift loop of F. Adriaensen,
"Controlling adaptive resampling" (Linux Audio Conference 2012) with a textbook second-order
proportional-integral design.
