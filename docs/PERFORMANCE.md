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

### Downbeats and bars

The tempo map also says **which beat is beat 1 of a bar**, how many beats a bar has (4 unless
changed) and, when the analysis is confident, where phrases start. One value covers the whole map:
the bar phase holds across every anchor, so a tempo change does not move the downbeat. A track
analysed before bars existed, or one where nothing was found, reads as "the first beat is beat 1,
four beats to the bar" and is marked **guessed**; the grid editor's BARS row then says *bar position
guessed* instead of presenting it as detected.

**Analysis** (`crates/analysis/src/downbeat.rs`) scores each hypothesis "beat *i* of the bar is beat
1" with three kinds of evidence, each an accent relative to the track's average beat: low-frequency
onsets (kick), harmonic change at the beat (cosine distance between the spectrum of the beat that
ended and the one that starts: bass lines and chords change on bar lines; Davies & Plumbley 2006,
Goto 2001), and the backbeat (snare/clap energy on beats 2 and 4). The metre is 4 beats unless a
3-beat bar explains the accents 1.8 times better (Klapuri, Eronen & Astola 2006 fold accent
evidence over candidate bar lengths); 3/4 is therefore detected when the accents are clear, and
every other metre (6/8, 5/4...) is a manual setting. The **confidence** is the margin over the
runner-up, saturated, times the fraction of 32-beat stretches of the track whose own best hypothesis
agrees with the overall one; below 0.5 the result stays a guess. Phrases: with the bars known, the
change between the 4 bars before and the 4 bars after each bar line (spectrum, energy, kick density;
Foote 2000) is folded over 8 and 16 bars; a phrase length is reported only when the same phase
carries a clear change in most cycles (and the shorter length wins unless 16 is clearly better).

On synthesised drum patterns (`crates/analysis/tests/it/downbeat.rs`; 44.1 kHz, five tempos from 92
to 150 BPM each, all with a bass note change every bar unless stated; this is a synthetic check
only, no real recordings were available):

| Pattern | Downbeat found (confident and right) |
|---|---|
| kick on 1 and 3, snare 2 and 4, hats, bass | 5 / 5 |
| kick on 1 only, snare 2 and 4 | 5 / 5 |
| four on the floor, clap 2 and 4, hats | 5 / 5 |
| four on the floor, no hats | 5 / 5 |
| pick-up of 1, 2, 3 beats before the first bar | 5 / 5 each |
| 8-bar breakdown without kick | 5 / 5 |
| 3/4 (kick 1, snare 2 and 3), and with a 1-beat pick-up | 5 / 5 each |
| tempo change 124 → 112 BPM with a pick-up | right on both sides |
| kick on 1 and 3 equal, snare 2 and 4, no bass movement (beats 1 and 3 indistinguishable) | 15 / 16 right, 1 left as a guess, none confidently wrong |
| metronome click, no accents | confidence 0.00 to 0.22: stays "guessed" |
| 8-bar sections (pad enters every other section) | phrase length 8 at the right phase, 4 / 4 |

**Who uses the bars.** The waveform draws a stronger line on beat 1; the deck's bar-phase dots show one
dot per beat of the bar; auto loops of a whole number of bars (4 beats in 4/4) start on a bar line when
quantise is on, and a beat jump of whole bars while stopped with quantise on lands on a bar line (playing,
it keeps the position in the bar, as before); the slicer's 8-beat window starts on a bar line (three bars
in 3/4); an automix transition that starts "automatically" or "N seconds before the end" starts on the
bar line at or before that moment, or on the boundary of a phrase the analysis is confident about when
one lies within 8 bars (an OUT marker is left where the DJ put it). All of it applies only when the bar
position is known (detected, imported or set by hand); with a guessed bar position loops, jumps and
automix behave as they did, snapping to beats. Automix checks once per tick, so a start can be up to one
tick (a frame) after the bar line; the sync phase lock follows.

**Editing** (BARS row of the grid editor; `deck.grid.downbeat`, `deck.grid.bar_shift`,
`deck.grid.beats_per_bar`): **BEAT 1** makes the beat nearest the playhead beat 1, **B◀ / B▶** move the bar
lines one beat earlier or later, and the number is the beats per bar (2 to 12). Each is Tab-reachable and
Space/Enter presses it. An edit marks the bars "set by hand". Doubling or halving the grid tempo makes the
bar position a guess again (the beats were renumbered). The bar structure is stored with the grid
(`track_bars` in the library, created if missing, so older libraries read as "guessed"; a variable map
also carries it in its JSON), and a Rekordbox import's first-marker beat number (`Battito`) and metre
(`Metro`) set it as "imported".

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
