# Deck performance features

## Beat grid editor

Press **GRID** in a deck's transport row to show the grid editor:

| Control | Effect |
|---------|--------|
| TAP | tap tempo: average of the last (up to) 8 intervals; the sequence restarts after 2 s without taps |
| ×2 / ÷2 | double / halve the grid BPM |
| 1ST | put the first beat (grid anchor) at the playhead |
| ◀ / ▶ | move the grid 5 ms earlier / later (1 ms with shift) |
| −.1 −.01 / +.01 +.1 | fine BPM adjust |

Edits to a library track are written to the library (BPM and first beat) shortly after the last edit, and
when the track is unloaded; the next load uses the edited grid. The grid is constant-tempo (one anchor).

## Hot cues and saved loops

Right-click a hot cue pad to give it a label, pick one of the 8 pad colours or delete it (shift-click
also deletes). Labels appear next to the markers on the scrolling waveform.

Each track has 8 saved loop slots (pad mode **LOOPS**): clicking an empty pad saves the active loop,
clicking a saved one recalls it (jumping in if the playhead is outside, keeping the beat phase when
quantise is on); recalling the active loop exits it. Right-click to label or delete. Saved loops are
shaded on the overview and marked along the bottom of the scrolling waveform.

Labels, colours and saved loops are stored with the track's cues in the library.

## Pad modes

The selector left of the pads switches what the 8 pads do: HOT CUE, ROLL, SLICE, KEYS and LOOPS. See
[MIDI.md](MIDI.md#pad-modes) for the details of each mode and the matching MIDI actions.
