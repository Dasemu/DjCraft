# DVS: controlling decks with timecode vinyl or CDs

DjCraft can follow a **timecode record** (or timecode CD) played on a turntable or CD player. The
audio of the control record enters through a sound-card input, DjCraft measures how fast and in which
direction the record turns, and the deck plays the loaded track at exactly that speed: nudging,
backspins and scratches work like with real vinyl.

DjCraft decodes the timecode in **relative mode**: speed and direction are followed, the needle
position on the record is not. You drop the needle anywhere; jumping in the track is done with hot
cues, loops, beat jump or the waveform (see [Limitations](#limitations)).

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

## Settings

**Settings → Audio → Inputs / DVS**

| Setting | Meaning |
|---------|---------|
| Input device | The capture device. *None* disables audio input (everything else keeps working). The input is opened at the **same sample rate as the output**; if the device cannot run at that rate, a message is shown and the input stays off. |
| Input channels | 2 (inputs 1/2) or 4 (inputs 1/2 and 3/4). |
| Deck → Mode | **INT** internal transport, **REL** relative timecode, **THRU** pass the input audio through the deck. |
| Deck → Input | Which stereo pair feeds the deck (default: deck A ← 1/2, deck B ← 3/4). |
| Timecode | Carrier preset: 1 kHz (Serato CV02 compatible), 2 kHz (Traktor Scratch MK1 compatible), 2.5 kHz (Traktor Scratch MK2 compatible), 1.3 kHz (MixVibes DVS compatible), or a custom frequency. |
| Record speed | 33⅓ or 45 rpm: the turntable speed that counts as 1.0×. Set it to match your turntable's speed button. |
| Swap L/R | Swap the two channels (reverses the direction). |
| Invert phase | Invert the right channel's polarity (also reverses the direction; fixes a cartridge or cable wired out of phase). |
| Tempo slider multiplies record speed | Off (default): the record has full control and the tempo slider is ignored. On: the tempo slider and pitch bend are applied on top of the record speed ("software pitch"). |
| Threshold | Minimum input level accepted as timecode. Lower it for very quiet inputs, raise it if surface noise is mistaken for signal. |

Each deck header also has a small **INT / REL / THRU** button with a signal LED (green = timecode
detected, red = no signal); clicking it cycles the modes. The MIDI action `dvs_mode` does the same
(see [MIDI.md](MIDI.md)).

### Modes

* **REL (relative)**: the deck's playback rate follows the record. Play/pause buttons have no effect
  (the record is the transport): lift the needle or stop the platter to stop. When the signal
  disappears (needle lifted, input unplugged) the deck spins down over 150 ms instead of clicking to a
  halt. Hot cues, loops, beat jumps and seeks move the playhead while the record keeps spinning. Key
  lock is honoured near normal speed (0.8–1.25×, forwards); further away, and when scratching or
  playing backwards, the deck switches to the vinyl-style direct path so scratches sound natural.
* **THRU**: the input audio replaces the track and goes through the deck's trim, EQ, filter, effects,
  meters and channel fader like any other source. Use it to mix real records or an external player.
* **INT**: the deck plays on its own; the input is still metered so you can check the signal.

## Calibration and signal check

The panel on the right of the deck settings is an **X/Y scope** (Lissajous plot) of the deck's input
pair, the standard way to check a timecode signal:

* A **round ring** turning counter-clockwise when playing forwards: everything is fine.
* An **ellipse or tilted oval**: one channel is louder than the other or the two channels are not 90°
  apart (worn stylus, dirty record, cartridge alignment). DjCraft corrects level imbalance
  automatically, but a clean circle gives the best low-speed precision.
* A **diagonal line**: both channels carry the same signal (mono cable, mono switch on the
  interface, a single channel wired to both inputs). Timecode cannot be read from a mono signal.
* The ring turns **clockwise** while the record plays forwards and the speed reads negative: enable
  *Swap L/R* (or *Invert phase*).
* **A fuzzy cloud**: too much noise or hum; check grounding and cables, and the phono/line switch.

Below the scope: decoded speed (e.g. `+1.000×` at normal speed), input level in dBFS and a rotation
quality figure. With the record at 33⅓ rpm and *Record speed* set to 33⅓, the speed should read close
to 1.000×; if it reads ≈1.350× the turntable is at 45 rpm (or the other way around).

`djcraft_dsp::timecode::TimecodeGenerator` produces a perfect quadrature carrier for any speed curve. The
test suite uses it, and it can drive a future calibration or test-tone view.

## How it works

1. The input callback pushes the capture samples, as 4-channel frames, into a lock-free ring buffer.
   The audio output callback reads one block per callback. Input and output run on different clocks,
   so the reader keeps the ring around a target fill level (input block + output block) by dropping or
   repeating a single frame now and then. A ring that is far too full is flushed, and on an underflow
   the last frame is held. Both count as input xruns (shown in Settings). A timecode carrier tolerates
   this without audible effect.
2. Per deck, the decoder (`djcraft_dsp::timecode::TimecodeDecoder`, real-time safe, no allocation)
   removes DC, band-limits the signal (4th-order low-pass above the 4× carrier, plus a high-pass that
   follows the decoded carrier at ¼ of its frequency and so removes 50/60 Hz hum at normal speed while
   still letting slow scratches through), normalises each channel's level, then tracks the phase
   angle `atan2(right, left)` of the rotating signal. The unwrapped phase difference between samples is
   the instantaneous carrier frequency; its sign is the direction.
3. The frequency is smoothed by a two-pole filter whose time constant is about one carrier cycle (≈1 ms
   at normal speed, at most 4 ms when slow), with lag compensation so that accelerations and scratches
   are followed without delay. The latency at normal speed is a couple of milliseconds plus the
   audio buffer.
4. A gate with hysteresis decides whether a carrier is present: the input level must exceed the
   threshold **and** the rotation must be clean (a quadrature carrier has a constant radius, noise and
   hum do not). Silence, noise, hum and a lifted needle give "no signal" and speed 0, never random
   speeds. When the carrier collapses suddenly the last good value is held until the gate closes.
5. In REL mode the deck's rate is set from the decoded speed once per audio block and smoothed per
   sample (≈1 ms) for click-free changes.

Measured on synthetic signals (unit tests): constant speeds from 0.02× to 4× in both directions decode
within 1 % (mean); every preset is checked at 0.1×, ±1× and 3.5× at 44.1, 48 and 96 kHz; 20 dB SNR noise plus hum, DC offset and a
2.5:1 channel imbalance still decode within 1 % mean / 5 % instantaneous; direction reversals during a
scratch are detected within 8 ms; a lifted needle reads as "no signal" within 20 ms.

## Limitations

* **No absolute mode.** The position bitstream of the commercial timecode formats is not decoded, so
  needle-dropping to a spot on the record does not jump in the track, and the end of the record does
  not mean the end of the track. Use hot cues, loops, beat jump or the waveform to move around.
* The input must run at the output's sample rate; DjCraft does not resample the input.
* Below ≈0.02× (very slow hand movement) the carrier is too low to be separated from hum and rumble;
  speeds there read as stopped or are less precise (a few percent).
* One input device at a time; with 4 inputs, decks A and B can be controlled. Decks C and D can be
  routed to either pair, but there is no second device.
* Mode selection is not saved between sessions (decks start in INT); the settings are.

## Sources

The decoder was written from first principles: a quadrature (sine/cosine) carrier is a rotating
phasor, so its instantaneous frequency is the derivative of `atan2(Q, I)`. The carrier frequencies are
taken from public product descriptions of the respective control records. No code from other DVS
software was consulted.
