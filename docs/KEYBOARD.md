# Keyboard shortcuts

Deck A uses the left side of the keyboard, deck B the right. In 4-deck mode, hold **Shift** to address
decks C (left keys) and D (right keys).

| Action | Deck A | Deck B |
|--------|--------|--------|
| Play / pause | `Q` | `P` |
| Cue (hold to preview) | `W` | `O` |
| Sync (tempo + phase) | `E` | `I` |
| Key lock | `R` | `K` |
| Loop in / loop out | `T` / `Y` | `H` / `J` |
| Re-loop / exit | `U` | `L` |
| Hot cues 1–4 | `1` `2` `3` `4` | `7` `8` `9` `0` |
| Beat jump −4 / +4 | `Z` / `X` | `N` / `M` |
| Loop ½ / ×2 | `C` / `V` | `,` / `.` |
| Pitch bend − / + (hold) | `A` / `S` | `[` / `]` |
| Headphone cue (PFL) | `F` | `;` |
| Slip mode | `G` | `/` |
| Load selected track | `Ctrl+L` | `Ctrl+R` |

| Global | Key |
|--------|-----|
| Play / pause focused deck | `Space` |
| Next / previous control | `Tab` / `Shift+Tab` |
| Next / previous region (top bar, decks, mixer, library); the deck there becomes the focused deck | `F6` / `Shift+F6` |
| Menu of the focused control (the right-click menu) | `Shift+F10` |
| Load selected track to focused deck | `Enter` |
| Add selected track to the queue | `Ctrl+Enter` |
| Browse library | `↑` `↓` `PgUp` `PgDn` |
| Close the window focus is in; leave the focused control; with neither, clear the search | `Esc` |
| Crossfader | `←` `→` |
| Record | `F5` |
| Shortcut list | `F1` |
| Fullscreen | `F11` |
| Settings / MIDI window | `Ctrl+,` / `Ctrl+M` |
| Interface scale larger / smaller / back to 100 % (saved; Settings shows it) | `Ctrl` `+` (or `Ctrl+=`) / `Ctrl+-` / `Ctrl+0` |
| Quit | `Ctrl+Q` |

## Mouse

* **Waveform**: drag to scratch, wheel to nudge, `Ctrl`+wheel to zoom. Click the overview to seek.
* **Jog wheel**: inner platter scratches, outer rim nudges (pitch bend).
* **Library**: drag the handle along its top edge to make it taller or shorter (it is remembered).
* **Knobs**: drag up/down, mouse wheel, double-click to reset, hold `Shift` for fine control.
* **Hot cue pads**: click to set/jump, right-click or `Shift`+click to delete.
* **Sync**: right-click to make the deck the master.
* **Library rows**: double-click to load on the focused deck, drag onto any deck or sampler pad,
  right-click for load-to-deck / queue / playlist / rating.

## Focus and shortcuts

`Tab` and `Shift+Tab` move keyboard focus through every control in the order they appear (top
bar, deck A, deck C, mixer, deck B, deck D, library); `F6` jumps between those regions. The focused
control has a ring in the theme's focus colour.

* While a **text field** is being edited (search, playlist names, settings fields), no shortcut
  fires: every key goes to the field. `F6` still moves to the next region.
* While another **control** has focus, the keys it uses itself go to it: `Space` and `Enter`
  (press it), the arrows, `PgUp`/`PgDn` and `Home`/`End` (change its value, or move focus between
  buttons). The global shortcuts on those keys (play the focused deck, load, browse, crossfader)
  apply when no control has focus: press `Esc` once to leave the control. Letter, number and
  function-key shortcuts work whatever has focus.
* A window (Settings, MIDI, shortcuts, About, video mixer, smart playlist editor) takes focus when
  it opens; `Esc` closes it and puts focus back on what opened it.

## Focused controls

| Control | Keys |
|---------|------|
| Knob, fader, crossfader, tempo slider | `↑`/`→` up, `↓`/`←` down (`Shift`: fine), `PgUp`/`PgDn` big step, `Home`/`End` ends, `Delete` reset (as a double-click) |
| Button, toggle | `Space` or `Enter` |
| CUE, hot cue and performance pads, reverse | `Space` or `Enter`, held as long as the key is held; `Delete` clears a pad |
| SYNC | `Shift+F10`: make this deck the master (right-click) |
| Waveform | `←`/`→` move 1 s (`Shift`: 0.1 s), `PgUp`/`PgDn` jump 4 beats, `Home`/`End` start/end, `+`/`−` zoom |
| Track overview | `←`/`→` 1 % of the track (`Shift`: 0.1 %), `PgUp`/`PgDn` 10 %, `Home`/`End` |
| Jog wheel | `←`/`→` held: bend the tempo (the rim); `Shift+←`/`→`: move the playhead a little (the platter) |
| Library handle (top edge of the library) | `↑`/`↓` taller / shorter by 10 points (`Shift`: 1), `PgUp`/`PgDn` 100, `Home`/`End` shortest / tallest |
| Library row, queue row | `↑`/`↓` select and move, `Enter` load to the focused deck, `Ctrl+Enter` queue, `Shift+F10` menu |

See `docs/ACCESSIBILITY.md` for what screen readers get.
