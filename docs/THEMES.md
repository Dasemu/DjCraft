# Themes

DjCraft reads every colour and recurring size from a set of theme tokens (`apps/djcraft/src/ui/theme.rs`).
Pick a theme in Settings, General, Theme. Built-in themes:

| Id | Name | Notes |
|---|---|---|
| `dark` | Dark | The default look. |
| `club` | Club (high contrast) | Near-black surfaces, white text, bright control edges. |
| `light` | Light | Light surfaces; the waveform stays dark. |
| `colour-blind` | Colour-blind safe | Okabe-Ito colours; no state depends on red against green. |

## Your own themes

Put `*.toml` files in the themes folder (Settings, Theme, "Open themes folder"; it is `themes/` inside the
DjCraft configuration folder, `DJCRAFT_CONFIG_DIR` overrides the location). They appear in the picker as
"name (file)". DjCraft checks the folder about once a second: saving a file applies it at once when it is the
selected theme. A file that does not load (syntax error, wrong value, file over 64 KiB) is reported in the
status bar and in Settings, and the previous version of that theme stays in use.

To make a theme: choose "Export current theme..." in Settings, edit the file, delete the tokens you do not
change, and save it in the themes folder. Files may be partial: unspecified tokens come from `base` (a
built-in id, default `dark`). Tokens that follow another one (for example `meter.low` follows
`status.good`) change with it unless the file sets them too.

```toml
schema = "djcraft-theme"   # optional; checked when present
schema_version = 1
name = "Night shift"
base = "dark"
mode = "dark"              # "dark" or "light": egui base styling for anything not themed

[surface]
background = "#08090c"

[deck]
a = "#56b4e9"
b = "#e69f00"

[radius]
md = 6
```

Colours are opaque `"#rrggbb"` (or `"#rgb"`). Integers are 0-64. Lengths are numbers within the range shown.
Unknown token names are ignored with a warning. Token names follow the suite's theme groups (`surface.*`,
`text.*`, `line.*`, `state.*`, `accent.*`, `status.*`), so a later move onto the shared theme crate is a rename.
Settings shows how many colour pairs of the selected theme fall below 4.5:1 (text) or 3:1 (controls, graphics).
Every built-in theme, the default included, meets both minimums; a test fails when a built-in token change
breaks one. (The default theme's red status text, panel and control borders and pad 7 were lightened
to get there: `status.bad` `#e53935` to `#f63d39`, `line.border` and `line.control_edge` `#333742` to
`#60687c`, `pad.7` `#8e24aa` to `#a62ac6`.)

## Token reference

| Token | Type | Default | Range | Meaning |
|---|---|---|---|---|
| `surface.background` | colour | `#121317` |  | Window background behind the panels. |
| `surface.panel` | colour | `#1b1d23` |  | Panels, windows and the browser. |
| `surface.raised` | colour | `#262931` |  | Raised controls: buttons, knob faces, fader handles. |
| `surface.sunken` | colour | `#0c0d10` |  | Recessed tracks: meters, faders, text inputs. |
| `surface.striped` | colour | `#1f2128` |  | Alternate list rows. |
| `line.border` | colour | `#60687c` |  | Panel and handle borders. |
| `line.control_edge` | colour | `#60687c` |  | Edge of buttons and other controls (drawn when `stroke.control` is above 0). |
| `text.normal` | colour | `#e6e8ee` |  | Body text. |
| `text.muted` | colour | `#8a909e` |  | Secondary text and labels. |
| `text.strong` | colour | `#ffffff` |  | Text on neutral raised fills that must stand out. |
| `text.on_accent` | colour | `#000000` |  | Dark text for lit toggles, pads and bright fills (the UI picks whichever of this and `text.on_danger` contrasts more). |
| `text.on_danger` | colour | `#ffffff` |  | Light text for dark fills such as REC, CLIP and broadcast error (see `text.on_accent`). |
| `accent.solid` | colour | `#2fb7f5` |  | Accent: selection, active toggles, knob arcs, logo. |
| `state.hover` | colour | `#323640` |  | Hovered control fill. |
| `state.selected` | colour | `#1f4e6b` |  | Selected text and row fill. |
| `status.good` | colour | `#4cd964` |  | Good or active: loop, live, signal present. |
| `status.warn` | colour | `#f5c12f` |  | Warning, cue, hint. |
| `status.bad` | colour | `#f63d39` |  | Error, recording, signal lost. |
| `deck.a` | colour | `#2fb7f5` |  | Deck A accent. |
| `deck.b` | colour | `#ff7a2f` |  | Deck B accent. |
| `deck.c` | colour | `#5fd97a` |  | Deck C accent. |
| `deck.d` | colour | `#d95fe0` |  | Deck D accent. |
| `pad.1` | colour | `#e53935` |  | Hot cue pad 1. |
| `pad.2` | colour | `#ff8f00` |  | Hot cue pad 2. |
| `pad.3` | colour | `#fdd835` |  | Hot cue pad 3. |
| `pad.4` | colour | `#43a047` |  | Hot cue pad 4. |
| `pad.5` | colour | `#00acc1` |  | Hot cue pad 5. |
| `pad.6` | colour | `#1e88e5` |  | Hot cue pad 6. |
| `pad.7` | colour | `#a62ac6` |  | Hot cue pad 7. |
| `pad.8` | colour | `#ec407a` |  | Hot cue pad 8. |
| `wave.background` | colour | `#0b0c10` |  | Waveform background. |
| `wave.low` | colour | `#2a5cd6` |  | Waveform low band. |
| `wave.mid` | colour | `#e88a2e` |  | Waveform mid band. |
| `wave.high` | colour | `#f2f4f8` |  | Waveform high band. |
| `wave.beat_line` | colour | `#ffffff` |  | Beat grid lines (drawn translucent). |
| `wave.slip_line` | colour | `#ffffff` |  | Slip position line (drawn translucent). |
| `wave.scrim` | colour | `#000000` |  | Shading beyond the end of the track and behind cue names (drawn translucent). |
| `wave.cue_marker` | colour | `#ffd600` |  | Main cue marker. |
| `wave.loop` | colour | `#4cd964` |  | Loop region and saved loop shading (drawn translucent). |
| `meter.low` | colour | `#4cd964` |  | Level meter, normal range. |
| `meter.mid` | colour | `#f5c12f` |  | Level meter, hot range. |
| `meter.high` | colour | `#e53935` |  | Level meter, clipping range. |
| `knob.body` | colour | `#262931` |  | Knob face. |
| `knob.track` | colour | `#262931` |  | Knob arc behind the value arc. |
| `knob.hover` | colour | `#3a3e48` |  | Hovered knob face. |
| `knob.pointer` | colour | `#ffffff` |  | Knob pointer line. |
| `jog.rim` | colour | `#202229` |  | Jog wheel outer disc. |
| `jog.platter` | colour | `#15161b` |  | Jog wheel inner platter. |
| `mixer.filter` | colour | `#d95fe0` |  | Mixer filter knob arc. |
| `focus.ring` | colour | `#ffffff` |  | Outline of the hovered or selected pad and control. |
| `dvs.relative` | colour | `#2fb7f5` |  | Timecode control in relative mode. |
| `dvs.absolute` | colour | `#3ddc97` |  | Timecode control in absolute mode (following the needle position). |
| `dvs.through` | colour | `#f5c12f` |  | Timecode control passing the input through. |
| `dvs.signal` | colour | `#4cd964` |  | Timecode signal present. |
| `dvs.lost` | colour | `#e53935` |  | Timecode signal lost. |
| `broadcast.idle` | colour | `#262931` |  | Broadcast badge, not streaming. |
| `broadcast.connecting` | colour | `#f5c12f` |  | Broadcast badge, connecting. |
| `broadcast.live` | colour | `#4cd964` |  | Broadcast badge, live. |
| `broadcast.error` | colour | `#e53935` |  | Broadcast badge, error. |
| `record.active` | colour | `#e53935` |  | Record button while recording. |
| `automix.active` | colour | `#4cd964` |  | Automix status while enabled. |
| `video.background` | colour | `#000000` |  | Video output and preview behind and around the picture (letterboxing). |
| `video.caption` | colour | `#ffffff` |  | Artist and title caption on the video output (on a translucent `video.background` band). |
| `radius.xs` | int | `2` | 0-64 | Corner radius of small chips and meter wells. |
| `radius.sm` | int | `3` | 0-64 | Corner radius of faders and overview waveform. |
| `radius.md` | int | `4` | 0-64 | Corner radius of controls, pads and the waveform. |
| `radius.lg` | int | `6` | 0-64 | Corner radius of panels and windows. |
| `margin.panel` | int | `6` | 0-64 | Inner margin of panels. |
| `margin.tight` | int | `4` | 0-64 | Inner margin of small frames. |
| `margin.bar_x` | int | `10` | 0-64 | Horizontal inner margin of the top and status bars. |
| `margin.bar_y` | int | `4` | 0-64 | Vertical inner margin of the top bar. |
| `margin.status_y` | int | `2` | 0-64 | Vertical inner margin of the status bar. |
| `font.tiny` | length | `9.0` | 6.0-48.0 | Marker labels. |
| `font.small` | length | `10.0` | 6.0-48.0 | Knob labels, fader legends, small menus. |
| `font.body` | length | `11.0` | 6.0-48.0 | Pad and toggle labels, list captions. |
| `font.list` | length | `12.0` | 6.0-48.0 | List rows. |
| `font.label` | length | `13.0` | 6.0-48.0 | Deck name, transport button labels. |
| `font.title` | length | `14.0` | 6.0-48.0 | Track title. |
| `font.readout` | length | `16.0` | 6.0-48.0 | Time and tempo readouts. |
| `font.display` | length | `22.0` | 6.0-64.0 | Logo. |
| `font.hero` | length | `24.0` | 6.0-64.0 | About box title. |
| `space.item_x` | length | `6.0` | 0.0-32.0 | Horizontal gap between widgets. |
| `space.item_y` | length | `4.0` | 0.0-32.0 | Vertical gap between widgets. |
| `space.button_x` | length | `8.0` | 0.0-32.0 | Horizontal button padding. |
| `space.button_y` | length | `4.0` | 0.0-32.0 | Vertical button padding. |
| `control.height` | length | `22.0` | 12.0-64.0 | Height of toggles and loop buttons. |
| `stroke.control` | length | `0.0` | 0.0-4.0 | Width of the control edge (0 draws none). |

## For developers

Read a colour or size with `theme::tokens().<field>` (for example `theme::tokens().accent`); never write a colour
literal under `apps/djcraft/src` (a test fails on them). Use `theme::with_alpha(token, alpha)` for translucent
overlays, `theme::readable_on(fill)` for text on a lit fill, and `theme::deck_colors()` / `theme::hot_cue_colors()`
for the deck and pad colours. A new token is one line in the `define_tokens!` table; this page is checked against
that table by a test.
