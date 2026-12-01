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

Encoders: `relative` expects two's complement (1…63 up, 65…127 down), `relativesigned` expects sign-bit
encoding (0x01 up, 0x41 down). `jog` is `relative` scaled for platters.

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
