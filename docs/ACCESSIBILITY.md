# Accessibility

DjCraft draws its own interface with egui. Screen readers, braille displays, magnifiers and voice
control reach it only through the AccessKit tree the window publishes (UI Automation on Windows,
NSAccessibility on macOS, AT-SPI on Linux), its keyboard focus and its colours. This page says what
the window provides, which keys work on which control, what is known not to work, and how to read
the tree. The rules are AGENTS.md rule 21 and the suite's `standards/accessibility.md`.

## Status

What has been checked, and how:

* **Through the accessibility tree** (tests in `apps/djcraft/src/a11y_tests.rs`, and the running
  app through `ui.accessibility_tree`): every focusable control in the 2-deck and 4-deck main
  window has a role and a non-empty name, no two focusable controls share a name, each deck's
  controls say which deck they are on; sliders, knobs and meters publish their value as text and
  numbers with a range; Tab visits every control once in visual order and comes back; F6 visits
  the regions and the focused deck follows; each window takes focus when it opens and Escape
  closes it and gives focus back; focused sliders move by keyboard through their commands; track
  rows are table rows with named cells; a command's failure is announced in the live region.
* **Not checked with real assistive technology.** No screen reader (NVDA, JAWS, Narrator,
  VoiceOver, Orca) has been run against these changes, and no platform inspector (Accessibility
  Insights, Accessibility Inspector, Accerciser). A correct tree can still reach a screen reader
  wrong; that needs a person (`needs screen reader test`).

Core tasks with only a keyboard: load a track (library row + `Enter`), play, cue, sync, loop, hot
cues, EQ, faders, crossfader, effects, record, settings: yes. Seeking and nudging without a mouse:
yes (waveform, overview and jog keys). Drag and drop has keyboard equivalents (load: `Enter` /
`Ctrl+L` / `Ctrl+R`; queue: `Ctrl+Enter`); a few right-click menus open with `Shift+F10`.
At 200 % (`ui_scale` from 80 % to 200 % in Settings, or `Ctrl`+`+` / `Ctrl`+`-` / `Ctrl`+`0`, on
top of the system's scale): the layout tests (`apps/djcraft/src/layout_tests.rs`) draw the window at
1024 × 640 up to 3840 × 2160 screen pixels at 100 %, 150 % and 200 %, with 2 and 4 decks, and check
from the tree that no control lies outside the window or its region, that no two controls overlap,
that every target is 24 points or has 24 points of room (WCAG 2.5.8) and that every control of the
roomy layout is still there or one section tab away. Below the supported window (1024 × 640 points
with two decks, 1280 × 800 with four) the decks area scrolls, and the status line says so. In high
contrast: the built-in themes meet the contrast minimums (below); not checked with a screen reader.

## What each control says

| Control | Role | Name (example) | Value / state |
|---------|------|----------------|---------------|
| Knobs (gain, EQ, filter, FX, master) | slider | "Hi: high EQ, deck A" | "+3.0 dB", "kill", "low-pass 40 %", "52 %" |
| Channel fader, crossfader, tempo | slider | "Volume, deck B", "Crossfader", "Tempo, deck A" | "80 %", "centre", "+2.50 %" |
| Waveform | slider | "Deck A waveform" | "01:12.4 of 04:56.0"; the description says the beat grid (BPM, or variable) and the keys |
| Track overview | slider | "Deck A track overview" | "24 % played"; its children are the cue, hot cue and loop markers ("Hot cue 2 at 01:04.0: drop") |
| Library handle | splitter | "Library height" | "300 points"; `↑`/`↓` (`Shift`: finer), `PgUp`/`PgDn`, `Home`/`End` resize the library, as dragging does |
| Deck section tabs (short decks) | toggle button | "Loops: show the loop row, deck A" | pressed while the row is shown |
| Jog wheel | slider | "Deck A jog wheel" | "00:31.2, playing" |
| Play, SYNC, KEY, SLIP, Q, FX, GRID, PFL, loop, pads | button | "Play, deck A", "KEY: key lock, deck A", "+1: HOT CUE pad 1, deck A" | pressed / not pressed |
| CUE, IN, OUT, beat jump | button | "CUE, deck A" | — |
| VU meters | meter | "Level, deck A", "Master level" | "−12 dB", "silent" (read, never announced) |
| Combo boxes | combo box | "Pad mode, deck A", "Output device" | the chosen value |
| Library table | table → rows → cells | row: "Title, Artist, on deck A, key compatible"; cell: "BPM: 128.0"; a track whose file is missing: "Title, Artist, file missing" (cell "Deck: file missing") | row selected; column headers with sort direction |
| Library folders (Folders tab) | toggle button | "Music: 1200 tracks, 3 missing, not available"; ▶ "Subfolders of Music" | selected / expanded |
| Scrolling lists (track table, sidebar) | scroll view, scroll bar | "Tracks", "Library sidebar scroll bar" | — |
| Stem effects (Stem FX button, "Stems: …" under each FX slot) | button opening a menu; inside, toggle buttons and sliders | "Stem FX: stem effects, deck A", "Vocals: effect 2 processes it, deck A", "Drums filter, deck B" | pressed; "low-pass 40 %" / "off" |
| Deck video picture | image | "Deck A picture" | — |
| Regions | region / toolbar | "Deck A", "Mixer", "Library", "Master and tools" | — |
| Live region | status, polite | "Announcements" | the last announcement |

A name starts with the control's visible label ("Hi", "KEY", "+1") and then says what it is and
which deck or channel it belongs to. Symbol-only buttons (▶, ◀◀, ½, ×2, ⚙, ?) are named in words.

## Keys

`docs/KEYBOARD.md` lists the shortcuts, the rule for shortcuts while a control or a text field has
focus, and the keys of each focused control (sliders and knobs: arrows, `Shift` for fine steps,
`PgUp`/`PgDn`, `Home`/`End`, `Delete` to reset; buttons and pads: `Space`/`Enter`, held for
momentary ones; waveform, overview and jog: seek and nudge; library rows: arrows and `Enter`).
Every key runs the same registered command as the mouse.

## Focus

* `Tab` / `Shift+Tab` follow the visual order: top bar, deck A, deck C, mixer, deck B, deck D,
  library, then open windows. Nothing traps focus: windows are not modal, and Tab leaves them.
* `F6` / `Shift+F6` move to a region's main control (a deck's waveform, the mixer's first gain,
  the library's search field), and the deck there becomes the focused deck. Moving focus into a
  deck by Tab also makes it the focused deck.
* Windows take focus on their first control when they open and give it back to what had it before
  when they close (by Escape, the close button or their command).
* The focused control has a 2-point ring in the theme's `focus.ring` colour, drawn above every
  panel. A test checks it against every surface it can be drawn on at 3:1 in every built-in theme.

## Announcements

A polite live region (role status, named "Announcements") says what changed away from focus:
the status line (load results, command errors, scans, imports), a track loaded or analysed on a
deck, a deck that starts or stops other than by its own focused play or CUE button (a controller,
automix, a shortcut), MIDI and HID controllers connecting and disconnecting, the audio device,
recording, and the broadcast state. Changes in the same 300 ms are joined into one announcement;
the same message is not repeated in one announcement; meters and the playhead are values and are
never announced.

## Colour is not the only signal

Lit toggles and pads (play, SYNC, KEY, SLIP, Q, PFL, mute, solo, loop, active pads) have a bar
under the label as well as the fill. A connected controller puts a dot on the MIDI button. A
compatible key in the library has a ✓; a track whose file is missing has a ⚠ and "file missing"
in its name, and a library folder says "not available" in words. Record and LIVE change their text; VAR, MASTER, CLIP and
the timecode mode (INT/ABS/REL/THRU) are text; a lost timecode signal is a hollow dot. The tree
says the same as pressed states and names.

## Reading the tree

From automation (the app's `--control` channel or any client of the command registry):

```text
ui.accessibility_tree                      # the whole tree, nested
ui.accessibility_tree {"flat": true}       # every node as a list
ui.accessibility_tree {"focusable": true}  # only the nodes that take focus
```

Each node has `role`, `name`, `value`, `numeric` (`value`, `min`, `max`), `description`,
`states` (`pressed`, `checked`, `disabled`, `expanded`, `selected`, `live`, `sort`), `editable`
(text that can be typed), `adjustable`, `focusable`, `focused`, `bounds` (points) and, for table
cells, `cell` (`row`, `column`). eframe hands each frame's tree to the platform adapter and not to
the app, so the command draws the window once more off screen with the same state, size, focus and
open windows and returns that frame's tree; nothing is announced and no command runs during that
pass. Take the tree together with every screenshot, as the suite standard asks.

In tests, `a11y_tests::rig` builds the window on a silent in-memory session with AccessKit on,
`Rig::frame` runs one frame with input events, and `Rig::nodes` / `Rig::focused` read the tree.

## Adding a control

Give it a role, a name and a value or state with `ui::a11y` (`slider`, `toggle`, `button`,
`combo`, `meter`, `surface`, or `.named(..)` / `.labelled(..)` on a stock widget), keys with
`slider_keys`, `key_hold` or `context_menu`, and run the same command as the mouse path. The tree
tests fail on a focusable node without a role or name and on repeated names.

## Known gaps

* No screen reader has been run (see Status). AccessKit's own platform adapters are trusted as-is.
* The tree command renders its own off-screen frame (see above): hover state and the exact pixel
  layout of a window being dragged can differ from the window on screen.
* Live regions are polite only; nothing interrupts.
* The stem effects menus (Stem FX and each slot's "Stems: …" button) open with `Space`/`Enter`;
  `Tab` moves into them, `Escape` closes them and puts focus back on their button. Their filters are
  egui sliders (arrows move them, `Delete` switches one off). The Stem FX panel only shows once a
  deck's stems are separated, so only the slot routing menu is driven by the tests.
* A deck too short for all its rows shows section tabs (Pads, Loops, Grid, Effects, Stems; toggle
  buttons named "Effects: show the effect row, deck A" and so on). The rows they bring back are
  reachable by `Tab` once shown; a collapsed row's controls are not in the tree until its tab is
  chosen.
* Other egui menu buttons (Import…, a plugin's More) keep egui's own focus behaviour: focus does
  not come back to the button when they close.
* Context menus open with `Shift+F10` but do not move focus into themselves: press `Tab` after
  opening. The track rating, "add to playlist" and similar menu items are reachable this way only.
* The overview's markers are read-only nodes; there is no keyboard way to move a cue marker other
  than setting it again at the playhead (pads, `CUE`).
* The beat grid lines in the waveform are summarised in its description (BPM or variable), not
  published as one node per beat.
* Single-key shortcuts cannot yet be turned off or remapped (WCAG 2.1.4); a controller mapping can
  be remapped, the keyboard cannot.
* Stock egui windows have a title-bar close button whose name comes from egui.
* The system's high-contrast, text-size and reduced-motion settings are not followed
  automatically; the colour-blind and light themes and `ui_scale` are manual.
* Windows' own platform report (UI Automation through Axe.Windows), which the suite's standard
  asks CI to check, is not set up for DjCraft.
