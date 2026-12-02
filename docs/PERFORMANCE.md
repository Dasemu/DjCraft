# Deck performance features

## Beat grids

A track's beat grid is a **tempo map**: a list of anchors, each saying "at this time the music is
at beat N, and from here the tempo is X BPM". A steady track has one anchor (one BPM and its first
beat), which is what almost every studio track gets. Live recordings, tracks with a tempo change
and music played by a drummer get several anchors, and the beats between them follow the music.
Sync, quantise, loops, beat jump, the slicer, loop rolls, tempo-synced effects, automix and the
waveform all read the same map, so a 4-beat loop always spans the real 4 beats and a synced deck
stays on the beat through a tempo change (its own or the master's).

**Analysis** keeps one anchor unless the tempo clearly moves. It tracks the beats against the
local tempo (dynamic-programming beat tracking on an onset envelope, with the tempo measured in
8 s windows), fits beat time against beat number with as few anchors as the tracked beats need,
and only then compares that grid with the steady one: the variable grid is used only when it lands
on clearly more of the music somewhere and on less of it nowhere. Where the beats are weak (a
quiet passage, noise) the tracker's guesses are not fitted, so the grid there stays simple. On
synthetic drum tracks (`crates/analysis/src/tempo_track/tests.rs`):

| Track | Anchors | Beats within 25 ms | Median / 95th percentile error |
|---|---|---|---|
| steady 124 BPM | 1 | 100 % | 1.1 / 3.0 ms |
| drift 120 → 126 BPM over 90 s | 7 | 100 % (steady grid: 28 %) | 3.8 / 8.2 ms |
| step 120 → 100 BPM at 40 s | 2 (one at the change) | 100 % | 4.2 / 9.8 ms |
| ±6 % rubato for 20 s of 80 s | 6 (in the rubato) | 99 % (steady grid: 81 %) | 2.8 / 19.5 ms |

The deck shows the tempo **at the playhead** and a **VAR** marker when the grid has more than one
anchor; the library, the browser and BPM exchange with other software use one number, the
**dominant tempo** (the tempo that covers most of the track).

### Grid editor

Press **GRID** in a deck's transport row (or run `deck.view {"deck": …, "grid": true}`) to show the grid editor; the
grid's anchors are then marked on the scrolling waveform. Every control is a registered command
(`deck.grid.*`, see [automation.md](automation.md)), reachable with Tab and Space/Enter.

| Control | Effect |
|---|---|
| TAP | tap tempo for the segment at the playhead: average of the last (up to) 8 intervals; the sequence restarts after 2 s without taps |
| ×2 / ÷2 | double / halve every tempo of the grid |
| 1ST | put a beat at the playhead (a steady grid moves its first beat here; a variable grid moves as a whole) |
| ◀ / ▶ | move the whole grid 5 ms earlier / later (1 ms with shift) |
| −.1 −.01 / +.01 +.1 | fine tempo of the segment at the playhead |
| ADD | add an anchor: the grid's nearest beat is pinned to the playhead and the tempo on either side follows (put the playhead on a beat you hear first) |
| A◀ / A▶ | move the anchor nearest the playhead 5 ms earlier / later (1 ms with shift); its beat number stays |
| DEL | delete the anchor nearest the playhead |
| tempo field + SET | give the segment at the playhead a typed tempo |
| STEADY / VARIABLE | re-analyse the track as one steady tempo, or following a tempo that moves |

The last segment (and a steady grid) takes a typed or adjusted tempo exactly. A segment between
two anchors must hold a whole number of beats, so it takes the nearest whole beat count and the
anchors after it keep their place in the music; when a fine step cannot change that count the
edit is refused with a message. Anchors cannot pass each other or come within 50 ms of one
another, and every tempo stays within 20–400 BPM.

Edits to a library track are written to the library shortly after the last edit and when the
track is unloaded (the dominant tempo and first beat in the track row, a variable map in full);
the next load uses the edited grid. Importing a BPM or grid from other software replaces a
variable grid with that steady one and protects it from re-analysis, as before.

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
