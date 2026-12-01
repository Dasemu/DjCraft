# HID controllers

Many DJ controllers and CDJ-style players do not speak MIDI. They send raw USB HID reports (buttons
as bits, faders and jog wheels as bytes or 16-bit fields) and take LED state as output reports.
DjCraft supports them with the same actions and the same feedback states as MIDI controllers
([MIDI.md](MIDI.md)); only the way a control is located differs.

DjCraft ships **no mapping for any real controller**. It cannot verify one here, and report layouts
are not copied from other software. You create your mapping with HID learn (below) and can share
the resulting `.hid.toml` file. `assets/mappings/example-hid-2deck.hid.toml` is a complete example
for a *fictional* controller (it documents the format and is used by the tests).

## Concepts

* A **report** is a byte array. Input reports come from the device, output and feature reports go
  to it. A device either uses **numbered reports** (byte 0 is the report id) or not.
* **Offsets always index the report exactly as received** (for numbered reports byte 0 is the id).
  For output reports the buffer DjCraft builds has the same layout; the id byte is filled in for you.
* A **field** is a run of bits: `byte`, `bit` (0 = least significant bit), `bits` (width, 1 to 32),
  `signed`, `endian`. Fields of up to 8 bits sit inside one byte (`bit + bits <= 8`). Wider fields
  start at bit 0 of their first byte and use `endian` (`little` default or `big`); a 14-bit field
  uses two bytes and ignores the top two bits.
* Everything the device sends is treated as untrusted: a short, foreign or garbage report is
  ignored, never an error.

## Mapping file

A mapping is TOML, saved as `<config dir>/mappings/<name>.hid.toml`. Unknown keys are ignored;
invalid values (bit out of range, unknown action, ...) are rejected with the entry number.

```toml
name = "My controller"

[device]                 # every present key must match; at least one is required
vendor_id = 0x1234       # USB ids (hex or decimal)
product_id = 0x5678
usage_page = 0xFF00      # optional: pick one interface of a composite device
usage = 1                # optional
interface = 0            # optional USB interface number
name = "substring"       # optional, case-insensitive, matched against the product string
```

### `[[input]]`: controls

| Key | Meaning |
|---|---|
| `action`, `deck`, `index`, `value` | exactly as in MIDI mappings (`play`, `hot_cue` + `index`, `auto_loop` + `value`, ...); `deck` and `index` are 1-based |
| `kind` | `button` (default), `absolute`, `relative`, `jog` |
| `report` | report id; the field is read only from reports whose first byte equals it (omit for unnumbered devices) |
| `byte`, `bit`, `bits`, `signed`, `endian` | the field (`bits` defaults to 1 for buttons, 8 otherwise) |
| `shift` | `true`/`false`: only active while shift is held / not held. An input with `action = "shift"` is the shift key |
| `sensitivity` | multiplier for `relative` and `jog` |

Per kind:

* **button**: pressed while the field is non-zero (`invert = true` for active-low). Fires once on
  press and once on release; a held button or an unrelated bit changing fires nothing. Before the
  first report a button counts as released, so devices that report only on change deliver their
  first press.
* **absolute** (faders, knobs, 14/16-bit pitch faders): raw `min`..`max` (default: the full range of
  the field) becomes 0..1. `invert` flips the direction. `dead_zone` (0..1, fraction of the range)
  snaps the centre to exactly 0.5. Fires on change only. The first report only sets the baseline, so
  plugging a device in never makes a fader jump.
* **relative** (encoders): `encoding = "counter"` (default) is a free-running counter of any width
  (8 or 16 bits typically); the step is the shortest signed difference between two reports, so
  254 -> 2 on 8 bits is +4 and the wrap works in both directions. `encoding = "delta"` means the
  field itself is a signed step that is non-zero only while moving.
* **jog**: a position counter (or `delta` steps) turned into velocity. `ticks_per_rev` (default 360)
  says how many counter steps make one turn. DjCraft low-pass filters the velocity (time constant
  12 ms) and reports it the same way MIDI jogs do (steps per 20 ms), so scratching and nudging
  behave identically; when the wheel stops a final zero is sent. Bind the touch sensor as a
  `jog_touch` button.

### Outputs: LEDs and meters

```toml
[[output_report]]        # shape of an output report (optional, but needed for fixed lengths)
id = 2                   # 0 = unnumbered
length = 8               # total bytes, including the id byte of a numbered report
feature = false          # true: send as a feature report
initial = [2, 0, 0, 0x40]  # constant bytes the mapping does not bind (zero padded)
min_interval_ms = 10     # at most one send per interval (default 10)

[[output]]
state = "playing"        # the states MIDI feedback uses: playing, cue, sync, master, keylock,
deck = 1                 # slip, quantize, pfl, loop_active, hot_cue, fx_enabled, loaded,
report = 2               # end_warning, beat, vu, vu_master, recording, sampler_pad, shift
byte = 1                 # `index` selects the hot cue / FX slot / pad
bit = 0
on = 1                   # raw values; defaults: on = all ones of the field, off = 0
off = 0
```

`vu` and `vu_master` write a level into a field of `bits` width (typically `bits = 8`):
`off` (or `min`) at silence, `max` at full scale. Several outputs may share a report; DjCraft
assembles the whole report, sends it only when its bytes changed (VU outputs refresh at about
30 Hz) and re-sends everything after a reconnect. A field that does not fit the declared
`length` is ignored.

`[[init]]` and `[[shutdown]]` send raw reports (`report`, `feature`, `data = [...]`; `data` is sent
as written, for numbered reports starting with the id). Shutdown reports follow the all-outputs-off
reports. They are the place for switching a device into host-controlled mode.

What the decision "lit" means (cue blinking while previewing, end-of-track warning, beat flash) is
shared with MIDI feedback, so both behave the same.

### Not supported (extension point)

Displays and device-specific protocols (track titles, waveforms or text on jog displays, handshakes
that need replies) are out of scope. Use `[[init]]` for a fixed handshake. A device that needs more
would be a new module implementing a feed from the same `FeedbackSnapshot` that
`djcraft-hid`'s `HidFeedback` uses; it is not part of the mapping format.

## HID learn

Open the controller window (click **MIDI** in the top bar) and choose the **HID** tab.

1. **Device**: pick your controller (⟳ refreshes the list). DjCraft connects and the **Input
   reports** view shows the bytes of every report. Bits that just changed are outlined in yellow:
   this is how you map an unknown controller by hand. If several report shapes appear, choose the
   one that changes (or tick *Follow latest report*).
2. If the first byte of every report is a report id, tick *Reports start with a report id*.
3. **Learn**: wiggle every other control once (so the idle state is known), pick the deck, click
   an action, then move the control as the hint says (press a button; sweep a fader through its
   whole travel; turn an encoder or jog several turns). DjCraft finds the field: the single bit for
   a button (including active-low), the byte or 8/10/12/14/16-bit field for a fader (with byte order
   and calibrated min/max), the counter for an encoder or jog and whether it reports deltas. The
   new input appears under *Current bindings*, where you can invert a button, set a jog's
   steps per turn or delete a binding.
4. **LEDs**: pick a state, the output report id and its length (look at the controller's
   documentation or try 8..64), and *Start finder*. DjCraft lights one bit at a time; use Next /
   Next byte until the right LED is on and press *Yes, bind it*. *LED test* lights every bound output.
   Only devices that accept output reports can do this; if writes fail the error is shown.
5. **Save**: stored in the mappings folder and loaded automatically whenever a device it matches is
   found (the last used mapping is reconnected at start-up, and a controller that is unplugged and
   plugged back in reconnects by itself and gets its LEDs re-sent). *Export* writes a copy anywhere;
   *Load* opens one.

Limits of learn: a 16-bit field is recognised when both bytes change while you move the control;
the guess for the width of a wide field comes from the largest high-byte value seen, so sweep the
full range. A control that changes several unrelated bits at once is not a button. Always
check the result in *Current bindings*, or edit the TOML.

Controls are not dispatched while learning, and the mapping's outputs pause while the LED finder
runs.

## Platform notes

* **Linux**: devices are opened through `/dev/hidraw*`, which regular users cannot access by
  default. Add a udev rule for your controller; a template is in
  `packaging/linux/70-djcraft-hid.rules.example` (replace the vendor and product id from `lsusb`,
  copy to `/etc/udev/rules.d/`, `sudo udevadm control --reload && sudo udevadm trigger`, replug).
  The rule cannot be shipped statically because it depends on your device's ids. A sandboxed
  (Flatpak) build needs access to host devices for raw HID; this is untested. A failure to open is shown in the HID tab.
* **macOS**: opening a HID device may make macOS ask for *Input Monitoring* permission (System
  Settings, Privacy and Security). DjCraft does not touch HID until a HID mapping exists or you open
  the HID tab. Devices that macOS claims for itself (keyboards, mice) cannot be mapped.
* **Windows**: no driver or permission step. A device that uses a vendor driver instead of the
  Windows HID class driver, or exposes only a custom USB protocol (some controllers ship with
  ASIO/WinUSB drivers), does not appear.
* Controllers that expose a *MIDI* interface as well as HID can be used with either.

## Limits

* One HID controller at a time (the one of the active mapping).
* Report sizes are capped at 1024 bytes, fields at 32 bits and mappings at 4096 inputs/outputs.
* Input reports are queued (1024); if the application falls behind, the excess is dropped and
  counted (shown as "dropped" next to the connected device).
* The HID backend is `hidapi`: its Linux (hidraw) and Windows backends are Rust code, macOS uses the
  small bundled C implementation. Hot-plug is by polling (every second), not by OS events.
