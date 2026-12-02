# MIDI controllers

DjCraft talks to any class-compliant MIDI controller. Open **MIDI** in the top bar, pick the device, and
either load a mapping or build one with **MIDI learn** (select an action, touch the control, done — then
*Save*).

Mappings are plain TOML files stored in the config directory
(`~/.config/djcraft/mappings/` on Linux, `%APPDATA%\djcraft\DjCraft\config\mappings\` on Windows,
`~/Library/Application Support/org.djcraft.DjCraft/mappings/` on macOS). A starting point ships in
`assets/mappings/generic-2deck.toml`.

## File format

```toml
name = "My controller"
device = "DDJ"            # optional substring of the MIDI port name

[[controls]]
type = "note"             # note | cc | pitchbend
channel = 0               # 0-based MIDI channel (0 = channel 1)
number = 11               # note or CC number
action = "play"
deck = 1                  # 1-based
mode = "button"           # button | absolute | relative | relativesigned | jog
# shift = true            # only when the shift button is held
# sensitivity = 0.5       # multiplier for relative/jog controls

[[controls]]
type = "cc"
channel = 0
number = 19
action = "volume"
deck = 1
mode = "absolute"

[[controls]]
type = "note"
channel = 0
number = 0x70
action = "auto_loop"
deck = 1
value = 8                 # loop length in beats
```

## Actions

| Action | Fields | Notes |
|--------|--------|-------|
| `play`, `cue`, `cue_play`, `sync`, `master` | `deck` | |
| `hot_cue`, `delete_hot_cue` | `deck`, `index` 1–8 | always hot cues, whatever the pad mode |
| `pad` | `deck`, `index` 1–8 | performance pad; follows the deck's pad mode (see below) |
| `pad_mode` | `deck`, `value` 1–5 | 1 hot cue, 2 roll, 3 slice, 4 keys, 5 saved loop |
| `pad_mode_hot_cue`, `pad_mode_roll`, `pad_mode_slice`, `pad_mode_keys`, `pad_mode_saved_loop` | `deck` | select one mode directly |
| `pad_mode_next` | `deck` | cycle through the modes |
| `auto_loop` | `deck`, `value` = beats | |
| `loop_in`, `loop_out`, `reloop`, `loop_halve`, `loop_double` | `deck` | |
| `beat_jump` | `deck`, `value` = beats (negative = back) | |
| `keylock`, `slip`, `quantize`, `reverse` | `deck` | `reverse` is momentary |
| `tempo` | `deck` | absolute fader; up = slower like hardware. `relative` mode nudges |
| `tempo_reset`, `bend_up`, `bend_down` | `deck` | |
| `jog` | `deck` | relative ticks; scratches while `jog_touch` is held, nudges otherwise |
| `jog_touch` | `deck` | platter touch sensor |
| `volume`, `gain`, `eq_low`, `eq_mid`, `eq_high`, `filter` | `deck` | absolute |
| `pfl` | `deck` | toggle |
| `crossfader`, `master_volume`, `headphone_volume`, `headphone_mix`, `sampler_volume` | — | absolute |
| `fx_enable`, `fx_next`, `fx_mix` | `deck`, `index` = slot 1–3 | |
| `fx_param` | `deck`, `index` = slot, `value` = 1 or 2 | parameter knob |
| `sampler_pad`, `sampler_stop` | `index` 1–12 | |
| `load` | `deck` | loads the highlighted library row |
| `browse` (relative), `browse_up`, `browse_down` | — | |
| `record`, `shift` | — | |
| `broadcast` (alias `live`) | — | toggles live streaming (connect / disconnect), see [BROADCAST.md](BROADCAST.md) |
| `automix` | — | toggle automix on/off |
| `automix_skip` | — | start the next automix transition now |
| `dvs_mode` | `deck` | cycles the deck's timecode mode: internal → absolute (DjCraft timecode only) → relative → through (see [DVS.md](DVS.md)) |
| `dvs_internal`, `dvs_absolute`, `dvs_relative`, `dvs_through` | `deck` | sets the deck's timecode mode directly |
| `stem_gain` | `deck`, `index` 1–4 (vocals, drums, bass, other) | absolute fader or `relative` encoder; see [STEMS.md](STEMS.md) |
| `stem_mute`, `stem_solo` | `deck`, `index` 1–4 | toggles; also `stem_mute_vocals`, `stem_solo_drums`, … with the stem in the name |
| `stem_acapella` (alias `acapella`), `stem_instrumental` (alias `instrumental`) | `deck` | toggle vocals only / everything but vocals; press again for the full mix |
| `stem_filter` | `deck`, `index` 1–4 (stem) | knob or `relative` encoder: filter on one stem (left low-pass, centre off, right high-pass); also `stem_filter_bass`, … |
| `stem_fx_vocals`, `stem_fx_drums`, `stem_fx_bass`, `stem_fx_other` | `deck`, `index` 1–3 (effect slot) | button: add or remove that stem from the stems the slot processes (from *all*, selects just that stem; none left means all) |
| `stem_fx_reset` | `deck` | every slot back to all stems, stem filters off |

Encoders: `relative` expects two's complement (1…63 up, 65…127 down), `relativesigned` expects sign-bit
encoding (0x01 up, 0x41 down). `jog` is `relative` scaled for platters.

## Controller feedback (LEDs and meters)

DjCraft can drive controller LEDs, LED rings and level meters over MIDI **output**. Pick the output port in
the MIDI window (default: the port whose name matches the input device; choose *Off* to disable). Messages
are only sent when a value changes, with a full refresh on connect or when the mapping changes; meters are
limited to about 30 updates per second. Sending happens on a worker thread, so a slow device never stalls
the interface.

Scope: MIDI note/CC devices only. HID-only controllers (custom USB protocols) are out of scope.

Each `[[outputs]]` entry binds a state to a message. Files without `[[outputs]]` keep working unchanged.

| Field | Meaning |
|-------|---------|
| `state` | what to mirror, see below |
| `type`, `channel`, `number` | message to send (`note` or `cc`, 0-based channel) |
| `on` / `off` | value sent when true / false (defaults 127 / 0) |
| `deck` | 1-based deck for per-deck states (default 1) |
| `index` | hot cue 1-8, FX slot 1-3 or sampler pad 1-12 |
| `min` / `max` | `vu` and `vu_master` only: value at silence (default 0) and at full scale (default 127). Use `max = 8` for an 8-LED ring |

States: `playing`, `cue` (lit when parked at the cue point, blinking while the cue button previews),
`sync`, `master`, `keylock`, `slip`, `quantize`, `pfl`, `loop_active`, `hot_cue` (lit when set, needs
`index`), `fx_enabled` (needs `index`), `loaded`, `end_warning` (blinks during the last 30 s of a playing
track, faster in the last 10 s), `beat` (flashes on every beat of a playing deck), `vu` (channel level),
`vu_master`, `recording`, `sampler_pad` (needs `index`; lit while playing) and `shift`.
Levels use a dB scale from -48 dB (silence) to 0 dB (full scale).

Optional raw messages: `[[init]]` entries are sent when the output connects (for controllers that need a
mode switch), and every mapped output is set to `off` (meters to `min`) followed by the `[[shutdown]]`
entries on disconnect and exit. Both use `type`, `channel`, `number`, `value`.

Most controllers light a button's LED when they receive the same note the button sends, so an output usually
shares `type`/`channel`/`number` with the matching control. **Learn output** in the MIDI window does exactly
that: choose a state (and the deck / index), press the button, done. **LED test** lights every mapped output
for a second.

```toml
[[init]]
type = "cc"
channel = 0
number = 0x7F
value = 1

[[outputs]]
state = "playing"
type = "note"
channel = 0
number = 0x0B
deck = 1

[[outputs]]
state = "cue"
type = "note"
channel = 0
number = 0x0C
deck = 1

[[outputs]]
state = "hot_cue"
type = "note"
channel = 0
number = 0x60
deck = 1
index = 1

[[outputs]]
state = "end_warning"
type = "note"
channel = 0
number = 0x0D     # a separate warning LED
deck = 1

[[outputs]]
state = "vu"
type = "cc"
channel = 0
number = 0x02
deck = 1
max = 8           # 8-segment ring

[[outputs]]
state = "vu_master"
type = "cc"
channel = 6
number = 0x02
```

The built-in generic mapping (`assets/mappings/generic-2deck.toml`) mirrors play, cue, sync, key lock, slip,
headphone cue, loop and the eight hot cues for both decks.

Two outputs sharing one note fight each other (the last change wins), so give each LED a single state.
## Pad modes
The `pad` action does what the deck's current pad mode says (the mode selector sits left of the pads):
| Mode | Pad *n* (1–8) |
|------|---------------|
| hot cue | set / jump to hot cue *n* (held while paused = preview) |
| roll | while held, loops 1/16, 1/8, 1/4, 1/2, 1, 2, 4 or 8 beats from the (quantised) press point; on release playback continues where it would have been |
| slice | the grid-aligned 8-beat window under the playhead is cut into 8 one-beat slices; jumps to slice *n* keeping the phase inside the slice. The pad of the playing slice is lit |
| keys | re-triggers the last used hot cue shifted by −4, −3, −2, −1, 0, +1, +2, +3 semitones with key lock on; leaving the mode restores the deck's own key shift |
| saved loop | recalls saved loop slot *n* (recall again to exit it); on an empty slot, saves the active loop |
Map the pads with `pad` and a few buttons with `pad_mode_*` to get the usual "performance pad" layout; keep
`hot_cue` bindings if you prefer fixed hot cue buttons.

## Tips

* Map **shift** first; then any control can have a second binding with `shift = true`.
* Jog wheels: bind `jog_touch` to the touch note and `jog` to the rotation CC. Adjust `sensitivity` if
  scratching feels too fast/slow.
* 4-channel controller sound cards appear as one output device: enable *Headphones* in Settings → Audio so
  the cue bus goes to channels 3/4.
