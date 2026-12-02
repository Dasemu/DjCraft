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

Colours are opaque `"#rrggbb"` (or `"#rgb"`). Integers are 0-64. Lengths are numbers within the range shown;
a value outside it, or a pair that contradicts itself (`size.jog_min` above `size.jog_max`,
`size.wave_min` above `size.wave_max`, `size.library_min` above `size.library_h`, a compact pad or
transport size above the full one, `size.knob_sm` above `size.knob_lg`), refuses the whole file with a
message, so no theme can make the window unusable. Families are `"proportional"` or `"monospace"`.
Unknown token names are ignored with a warning. Token names follow the suite's theme groups (`surface.*`,
`text.*`, `line.*`, `state.*`, `accent.*`, `status.*`), so a later move onto the shared theme crate is a rename.
Settings shows how many colour pairs of the selected theme fall below 4.5:1 (text) or 3:1 (controls, graphics).
Every built-in theme, the default included, meets both minimums; a test fails when a built-in token change
breaks one. (The default theme's red status text, panel and control borders and pad 7 were lightened
to get there: `status.bad` `#e53935` to `#f63d39`, `line.border` and `line.control_edge` `#333742` to
`#60687c`, `pad.7` `#8e24aa` to `#a62ac6`.)

## Sizes, type and the interface scale

Every recurring size of the window is a token too: the type scale (`type.*`: egui's small, body,
button, monospace and heading text, and `type.family_ui` / `type.family_mono`; `font.*`: the sizes of
the drawn labels and readouts), spacing steps (`space.xs` to `space.xl`, `space.tight`), strokes
(`stroke.thin`, `stroke.medium`, `stroke.thick`), corner radii (`radius.*`), control sizes (transport
buttons, pads, knobs, the jog wheel, faders, meters), the waveform and overview heights and the panel
widths (`size.*`). They are in points at 100 %:

```toml
[type]
body = 14.0
family_mono = "monospace"

[size]
pad_w = 52.0
jog_max = 260.0
mixer_2 = 260.0
```

The suite's names for the same things (`craft-design-sizes` in storytold/craft-libs, without its
`base.` prefix) are accepted too and land on the DjCraft token: `typography.caption.size` (`type.small`),
`typography.body.size` (`type.body`), `typography.label.size` (`type.button`), `typography.heading.size`
(`type.heading`), `typography.mono.size` (`type.mono`), `typography.title.size` (`font.title`),
`typography.display.size` (`font.display`), `space.gap.inline` (`space.item_x`), `space.gap.row`
(`space.item_y`), `space.pad.control` (`space.button_x`), `size.control.sm` (`control.height`),
`radius.control` (`radius.md`), `radius.window` (`radius.lg`); `stroke.thin`, `stroke.medium` and
`stroke.thick` have the suite's names already.

**Interface scale.** Settings, General, UI scale (80 % to 200 %), or `Ctrl`+`+` / `Ctrl`+`-` /
`Ctrl`+`0` (the `ui.scale.step` command; the setting is `ui_scale`) scales every token at once, on top
of the scale the operating system gives the window (Settings shows both). A hand-edited setting outside
the range is brought into it.

**Layout.** The window adapts to its size (`apps/djcraft/src/ui/layout.rs`): decks and mixer share the
width (each deck keeps `size.deck_min_w`, the mixer gives way first down to `size.mixer_strip_min` per
channel), the library takes the height you give it with the handle at its top (drag it, or Tab to it
and use the arrow keys; it is remembered as `library_height`), and in a deck the rows under the
transport collapse when it is short, in this order: stems, effects, grid editor (its tempo, anchor
and bars rows go together), loops, pads. A deck
with collapsed rows shows tabs (Pads, Loops, Grid, Effects, Stems) that bring one back; turning FX or
GRID on brings that row first. The waveform takes the height the rows leave. The supported window is
1024 × 640 points with two decks and 1280 × 800 with four, up to 4K; in a smaller window (or at a
scale that makes it smaller in points) the decks area scrolls instead of clipping.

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
| `type.small` | length | `9.0` | 6.0-32.0 | Small text (`.small()`): captions, chips, small menus. |
| `type.body` | length | `12.5` | 8.0-32.0 | Body text of labels, lists and windows. |
| `type.button` | length | `12.5` | 8.0-32.0 | Text of plain buttons. |
| `type.mono` | length | `12.0` | 8.0-32.0 | Monospace text (`.monospace()`): numbers and readouts. |
| `type.heading` | length | `18.0` | 10.0-48.0 | Window and section headings. |
| `space.xs` | length | `2.0` | 0.0-16.0 | Spacing step: hairline gaps inside dense strips. |
| `space.tight` | length | `3.0` | 0.0-16.0 | Spacing step: between the buttons of dense rows (stems, grid editor). |
| `space.sm` | length | `4.0` | 0.0-24.0 | Spacing step: between the rows of a deck. |
| `space.md` | length | `6.0` | 0.0-32.0 | Spacing step: between groups in a row, between decks. |
| `space.lg` | length | `10.0` | 0.0-48.0 | Spacing step: between sections of the top bar. |
| `space.xl` | length | `12.0` | 0.0-64.0 | Spacing step: around the logo. |
| `stroke.thin` | length | `1.0` | 0.5-4.0 | Hairline: borders, the tempo centre line. |
| `stroke.medium` | length | `2.0` | 0.5-6.0 | Standard line: the focused deck's border, markers, the knob pointer. |
| `stroke.thick` | length | `3.0` | 0.5-8.0 | Heavy line: knob arcs, the platter marker. |
| `size.interact_w` | length | `40.0` | 16.0-96.0 | Smallest width of egui's sliders and similar controls. |
| `size.interact_h` | length | `18.0` | 12.0-48.0 | Smallest height of a row of plain controls. |
| `size.transport_w` | length | `64.0` | 32.0-160.0 | CUE and play button width. |
| `size.transport_h` | length | `34.0` | 20.0-80.0 | Transport button height. |
| `size.transport_compact_w` | length | `50.0` | 28.0-160.0 | Transport button width on compact decks (4-deck view, short windows). |
| `size.transport_compact_h` | length | `30.0` | 18.0-80.0 | Transport button height on compact decks. |
| `size.sync_w` | length | `56.0` | 28.0-160.0 | SYNC button width. |
| `size.pad_w` | length | `46.0` | 20.0-120.0 | Performance pad width. |
| `size.pad_h` | length | `30.0` | 18.0-80.0 | Performance pad height. |
| `size.pad_compact_w` | length | `36.0` | 18.0-120.0 | Pad width on compact decks. |
| `size.pad_compact_h` | length | `24.0` | 16.0-80.0 | Pad height on compact decks. |
| `size.pad_mode_w` | length | `64.0` | 32.0-200.0 | Pad mode selector width. |
| `size.pad_mode_compact_w` | length | `52.0` | 32.0-200.0 | Pad mode selector width on compact decks. |
| `size.loop_w` | length | `78.0` | 40.0-200.0 | Auto loop button width. |
| `size.knob_xs` | length | `24.0` | 16.0-64.0 | Smallest knob (effect parameters). |
| `size.knob_sm` | length | `26.0` | 16.0-64.0 | Small knob (key shift, short mixer). |
| `size.knob_md` | length | `28.0` | 16.0-64.0 | Medium knob (top bar, effects). |
| `size.knob_lg` | length | `34.0` | 16.0-80.0 | Large knob (mixer channel). |
| `size.knob_cell` | length | `34.0` | 16.0-96.0 | Smallest width a knob with its label takes. |
| `size.jog_min` | length | `96.0` | 48.0-400.0 | Smallest jog wheel. |
| `size.jog_max` | length | `220.0` | 48.0-600.0 | Largest jog wheel. |
| `size.jog_compact` | length | `110.0` | 48.0-400.0 | Jog wheel on compact decks. |
| `size.tempo_w` | length | `40.0` | 32.0-120.0 | Tempo column width (readout, fader, range, key). |
| `size.tempo_fader_w` | length | `40.0` | 16.0-120.0 | Tempo fader width. |
| `size.fader_w` | length | `26.0` | 12.0-64.0 | Channel fader width. |
| `size.fader_handle` | length | `14.0` | 6.0-40.0 | Fader handle height (the tempo fader's is two points less). |
| `size.fader_min` | length | `80.0` | 40.0-400.0 | Shortest channel fader. |
| `size.meter_w` | length | `12.0` | 4.0-40.0 | Channel meter width. |
| `size.meter_h` | length | `14.0` | 6.0-40.0 | Master meter height. |
| `size.master_meter_w` | length | `160.0` | 40.0-400.0 | Master meter width (it narrows in a narrow window). |
| `size.crossfader_h` | length | `30.0` | 16.0-80.0 | Crossfader height. |
| `size.wave_min` | length | `96.0` | 32.0-400.0 | Shortest scrolling waveform on a full-size deck. |
| `size.wave_max` | length | `170.0` | 48.0-1200.0 | Tallest scrolling waveform before the controls stop growing (see `size.controls_max`). |
| `size.wave_share` | length | `0.24` | 0.1-0.6 | Share of the deck height the scrolling waveform takes (between `size.wave_min` and `size.wave_max`). |
| `size.wave_compact` | length | `64.0` | 24.0-400.0 | Scrolling waveform on a compact deck. |
| `size.overview_h` | length | `26.0` | 10.0-80.0 | Track overview height. |
| `size.overview_compact_h` | length | `18.0` | 10.0-80.0 | Track overview height on a compact deck. |
| `size.deck_compact_h` | length | `420.0` | 200.0-1000.0 | Decks shorter than this use the compact sizes. |
| `size.deck_rows_w` | length | `580.0` | 200.0-1200.0 | Width kept beside the jog wheel for the button rows and the tempo column. |
| `size.controls_max` | length | `400.0` | 120.0-2000.0 | Tallest deck control area; height beyond it goes to the waveform. |
| `size.deck_min_w` | length | `300.0` | 200.0-800.0 | Narrowest deck (the mixer gives up width first). |
| `size.deck_min_h` | length | `240.0` | 120.0-800.0 | Shortest deck; below it the decks area scrolls. |
| `size.mixer_2` | length | `236.0` | 140.0-600.0 | Mixer width with two decks. |
| `size.mixer_4` | length | `360.0` | 200.0-800.0 | Mixer width with four decks. |
| `size.mixer_strip_min` | length | `76.0` | 48.0-200.0 | Narrowest mixer channel strip. |
| `size.sidebar_w` | length | `230.0` | 120.0-480.0 | Library sidebar width. |
| `size.library_h` | length | `300.0` | 100.0-1200.0 | Library height until you resize it. |
| `size.library_min` | length | `140.0` | 80.0-600.0 | Shortest library. |
| `size.slider_sm` | length | `34.0` | 16.0-200.0 | Short slider (stem volumes on a narrow deck). |
| `size.slider_md` | length | `54.0` | 16.0-300.0 | Slider (stem volumes). |
| `size.slider_lg` | length | `110.0` | 32.0-400.0 | Long slider (stem filters). |
| `size.fx_select_w` | length | `80.0` | 40.0-300.0 | Effect type selector width. |
| `size.list_row` | length | `24.0` | 16.0-80.0 | Height of a library row (24 points: the smallest target the accessibility standard asks for). |
| `size.search_w` | length | `260.0` | 80.0-800.0 | Library search field width. |
| `size.col_xs` | length | `26.0` | 12.0-120.0 | Library column: the deck tag. |
| `size.col_sm` | length | `50.0` | 20.0-200.0 | Library columns: key, time. |
| `size.col_md` | length | `60.0` | 20.0-240.0 | Library columns: BPM, rating. |
| `size.field_sm` | length | `120.0` | 40.0-600.0 | Short text fields and combo boxes. |
| `size.field_md` | length | `220.0` | 80.0-800.0 | Text fields and device lists. |
| `size.field_lg` | length | `300.0` | 100.0-1000.0 | Long text fields (names, descriptions, URLs). |
| `size.combo_w` | length | `90.0` | 40.0-400.0 | Small combo boxes (sort order, effect type). |
| `size.dialog_w` | length | `520.0` | 240.0-1600.0 | Default width of settings windows. |
| `size.list_h` | length | `200.0` | 60.0-1200.0 | Tallest list inside a window before it scrolls. |
| `type.family_ui` | family | `proportional` |  | Font family of all interface text: `proportional` or `monospace`. |
| `type.family_mono` | family | `monospace` |  | Font family of readouts and `.monospace()` text. |

## For developers

Read a colour or size with `theme::tokens().<field>` (for example `theme::tokens().accent`); never write a colour
literal under `apps/djcraft/src` (a test fails on them). Use `theme::with_alpha(token, alpha)` for translucent
overlays, `theme::readable_on(fill)` for text on a lit fill, and `theme::deck_colors()` / `theme::hot_cue_colors()`
for the deck and pad colours. A new token is one line in the `define_tokens!` table; this page is checked against
that table by a test. Sizes work the same way: `theme::tokens().pad_w`, `theme::font(size)` for drawn text and
`.monospace()` (the `type.family_mono` family) for readouts; a second test fails on a number written straight into a
layout call (`add_space(6.0)`, `Vec2::new(64.0, 34.0)`, `.desired_width(220.0)`, …) under
`apps/djcraft/src/ui/`, apart from 0, 1-point hairlines and ratios. Layout decisions that depend on the
window's size go in `ui/layout.rs` as functions of the space and the tokens, with tests there.
