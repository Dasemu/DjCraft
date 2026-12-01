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
| `hot_cue`, `delete_hot_cue` | `deck`, `index` 1–8 | |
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

Encoders: `relative` expects two's complement (1…63 up, 65…127 down), `relativesigned` expects sign-bit
encoding (0x01 up, 0x41 down). `jog` is `relative` scaled for platters.

## Tips

* Map **shift** first; then any control can have a second binding with `shift = true`.
* Jog wheels: bind `jog_touch` to the touch note and `jog` to the rotation CC. Adjust `sensitivity` if
  scratching feels too fast/slow.
* 4-channel controller sound cards appear as one output device: enable *Headphones* in Settings → Audio so
  the cue bus goes to channels 3/4.
