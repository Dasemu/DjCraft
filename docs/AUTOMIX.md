# Queue and Automix

## The queue ("prepare list")

The **Queue** tab (library sidebar) holds an ordered list of library tracks. It is stored in the library
database, so it survives restarts.

* Right-click a track: **Add to queue** (end) or **Play next** (front).
* `Ctrl+Enter` queues the selected track.
* Drag a track from the table onto the **Queue** tab, onto a queue row (insert before it) or onto the
  drop zone below the list (append).
* In the Queue tab: drag rows to reorder, or use the up/down buttons; `A` / `B` load the row to a deck
  and remove it; `✕` removes it; **Clear** empties the list. The header shows the track count and total
  duration. The first row is highlighted: it is what plays next.

## Automix

Turn on **Automix** at the top of the Queue tab (or map the `automix` MIDI action). With decks A and B:

1. Nothing playing: one press starts the music. A track you loaded on a deck (still in its first half)
   plays; otherwise the queue front loads on a free deck and plays (the crossfader moves to its side).
   Leading silence is skipped.
2. While a deck plays, the next queue track is pre-loaded on the other deck right away so analysis and
   BPM detection have time. A track you loaded there yourself is used as-is, never replaced.
3. When the transition point is reached the other deck starts at its mix-in point, the crossfader moves
   smoothly to the other side, then the outgoing deck is ejected and the cycle continues.
4. Empty queue: the current track plays to its end and automix stops, unless the queue is refilled
   (below).
5. A track that cannot be loaded is skipped. A queued track whose file is missing (marked missing by
   the library, or gone since the last scan) is dropped from the queue and the next one is prepared;
   the status says `Automix skipped <title>: its file is missing`.

**Automix this list**: the Queue tab's **▶ Automix the list in view** (and **🔀 Shuffle and automix**)
replace the queue with the tracks the library browser shows (a playlist, smart playlist, folder or
search) and switch automix on. A playlist's or smart playlist's context menu has **Automix this
playlist**. Automation: `automix.start_list` (`playlist`, `smart`, `shuffle`, `append`).

### Mix points

A file seldom starts and ends with the music: there is silence at the head and tail, and radio edits
fade out for many seconds. The analysis (`crates/analysis/src/mix_points.rs`) measures for every
track:

* **Audible start and end**: the first and last moment the level comes within 42 dB of the track's
  own loud parts (the 80th percentile of its 50 ms window levels, never below −80 dBFS). Because the
  threshold follows the track, a quiet acoustic track and a loud club track are judged alike. An
  isolated click or noise burst does not count: two of five consecutive windows must be audible.
* **Fade-out start**: where the level leaves the body of the track (within 2 dB of its typical
  one-second level) for the last time and keeps falling to the audible end: at least 4 s long, at
  least 12 dB down by its last second, and falling in at least 80 % of its one-second steps. A quiet
  breakdown followed by loud music, or a steady level to an abrupt end, is not a fade.

With the track's beat grid (bars and phrases included) it suggests:

* **Mix in**: the first bar line at or after the audible start, or the start of a phrase when the bar
  analysis is confident about phrases and one begins within two bars of it.
* **Mix out**: the last bar line at or before the point where a transition must be over: the audible
  end, or a third of the way into a fade-out (early in the fade, while the track is still clearly
  audible).

The signal points are stored in the library (`track_mix_points` table); the bar alignment is worked
out again from the deck's current grid every time, so editing a grid moves the suggestions with it.

**Tracks analysed before mix points existed** have no stored points. They get them lazily: when such
a track loads on a deck, the loader measures the points from the audio it has just decoded (one pass
over the samples) and the session stores them. No separate re-analysis is needed. Until a track has
been loaded once, automix plans with the ends of its file, as before, and says so.

**How automix uses them.** The transition is planned to be over by the outgoing track's mix-out point:
it starts the configured length before it, moved earlier to a bar line (a confident phrase boundary
within 8 bars). The incoming track is moved to its mix-in point before it starts; when the tempos are
matched and both tracks have a grid, it starts as far into its bar as the outgoing track is into its
own, so the downbeats fall together even when the transition starts mid-bar (a skip). The length is
shortened when the outgoing track has less time left before its audible end (it never runs into the
silent tail, so there is no dead air), and to half of what the incoming track has to play from its
mix-in point. Without mix points: the end of the file and the start of the file, as before.

**Which cues override**: hot cues have no names in DjCraft, so two pads are markers.

* **Hot cue 8 = OUT marker**: with **Start: at OUT cue (hot cue 8)** the transition starts there (not
  moved to a bar line). If it is not set, the mix points are used.
* **Hot cue 7 = IN marker**: with **IN cue (hot cue 7)** switched on, the incoming track starts at its
  hot cue 7 instead of its mix-in point. Off by default, so pads 7 used for something else are not
  taken for markers.
* A playhead you moved on the waiting deck (more than a quarter second in) is left where you put it.

### Tempo sync

With **Sync** on, the incoming track is tempo-matched only when that takes a change of at most the
**sync range** (default ±8 %). Double and half tempo count: a 72 BPM track against 140 BPM plays at
97 % of its own tempo, beat-matched every other beat, instead of being pitched up an octave. The same
tempo uses the engine's sync (it follows the master and locks the phase); a double or half match
sets the tempo directly and relies on the bar-aligned start for the phase. Key lock is switched on
for a matched track. **Restore tempo** eases it back to its own tempo after the transition.

Outside the range (say 92 → 128 BPM) the tracks are **not synced**: smooth and EQ bass swap
transitions become a short crossfade of at most 4 beats of the outgoing track, still started on a bar
line and ended by the mix-out point; a cut stays a cut; fade out / fade in never overlaps anyway. The
status line says so ("Not syncing: 92 BPM to 128 BPM is outside ±8 %; a short crossfade is used
instead").

### Refilling an empty queue

**When empty** chooses what happens when the queue runs dry, and **From** where tracks come from: the
**list in view** (whatever the library browser shows: a playlist, smart playlist, folder filter or
search) or the **whole library**.

* **Stop** after the last track.
* **Repeat** or **shuffle** the list.
* **Pick matching tracks**: one track at a time, the best match for the track that plays before it
  (the one prepared on the other deck, else the one playing). The score weighs the key (40 %: same
  Camelot key, then a neighbour, the relative major/minor, a diagonal step, two steps), the tempo
  (40 %: the smallest change at the track's own, double or half tempo; high within the sync range,
  nothing at three times it) and the energy (20 %: how close the two tracks' loudness is, from their
  auto-gain values). Tracks in the last 30 entries of the play history score lower (most for the
  latest); tracks played in this session, on a deck or already queued are not chosen while anything
  else is left. Tracks that were never analysed (or whose analysis failed) are never chosen, nor
  files that are no longer there. A small seeded variation lets equally good tracks take turns.

### Level

With **Auto gain** on (Settings, on by default) every deck plays its track with the track's stored
auto-gain, which brings it to a common loudness (EBU R128 integrated loudness), so the incoming track
already matches the outgoing one; automix does not touch the trim.

### Settings (saved in the settings file, section `automix`)

| Setting | Key | Options |
|---------|-----|---------|
| Style | `style` | Smooth crossfade, Cut on the beat, Fade out / fade in (no overlap), EQ bass swap |
| Length | `unit`, `length` | 4 / 8 / 16 / 32 beats, or 5 / 10 / 20 s. Beats are used when both tracks have a BPM, otherwise 1 beat is taken as 0.5 s |
| Sync | `sync` | tempo-sync the incoming track to the outgoing one (key lock on) |
| Sync range | `sync_range` | ±4 / 6 / 8 / 10 / 16 % (0 to 50 through `settings.set`) |
| Restore tempo | `restore_tempo` | after a synced transition, ease the new track back to its own tempo |
| Start | `start`, `start_secs` | the length before the mix-out point (default), at the OUT marker, or N seconds before the mix-out point |
| IN cue | `in_cue` | start the incoming track at hot cue 7 |
| When empty | `refill` | `off`, `repeat`, `shuffle`, `smart` |
| From | `source` | `view` (the list in view), `library` |

Styles:

* **Smooth crossfade**: crossfader moves with an ease-in/ease-out curve (decks assigned to opposite
  sides). If both decks are on the same crossfader side, channel faders are blended instead.
* **Cut on the beat**: waits for the next beat of the outgoing deck, then switches instantly.
* **Fade out / fade in**: the outgoing deck fades out in the first half, the new track starts and fades in
  during the second half. No sync, no overlap.
* **EQ bass swap**: crossfade with the incoming low EQ killed for the first half; at the midpoint the
  incoming bass returns and the outgoing bass is killed.

### Not fighting the DJ

If you move the crossfader (or a channel fader during a fader-based transition), stop a deck, reload a
deck, or turn automix off during a transition, it is cancelled (EQ changes are undone) and not retried
for that track. If both decks are playing with no transition running, automix keeps its hands off. If you
pause the only playing deck, the prepared track is not started behind your back.

### Controls and status

* **Skip now** (or MIDI `automix_skip`): starts the transition immediately; if no next track is ready
  yet it loads one first. With nothing playing it starts the queue.
* The status line says what is next and how: `Next: Artist - Title in 0:42, 0:58 before the end,
  tempo synced` or `Mixing A → B (45%)`. Lines under it say why: `Not syncing: 92 BPM to 128 BPM is
  outside ±8 %; a short crossfade is used instead`, `No mix points for the playing track, using the
  end of the file`, `No mix points for the next track, it starts at the beginning`, `Mixing out at the
  OUT cue (hot cue 8)`, `Queue empty, picking from the whole library`, `Nothing left to pick from the
  list in view`.
* When a transition starts, the status line says `Automix: mixing into <title> on deck B`, which the
  accessibility live region announces.
* Automation reads the same text and more with `automix.state` (see [automation.md](automation.md)).

## Design

The decision logic is a pure state machine in `crates/session/src/automix.rs`: every frame the session
passes a snapshot (both decks with their mix points and cue markers, crossfader, queue front, the
time) and gets back a list of actions (load, seek, play, sync, tempo, key lock, crossfader, volume, EQ,
eject, advance queue) which `crates/session/src/queue.rs` applies with the normal engine commands. An
offline session runs it on the rendered audio time, so `session.advance` drives a whole unattended mix.
The machine is unit-tested with simulated time (`crates/session/src/automix/tests.rs`), the smart pick
in `crates/session/src/automix/smart.rs`, the mix point measurement on synthetic signals in
`crates/analysis/src/mix_points.rs`, and a whole mix of two tracks with silent heads and tails is
rendered offline and checked for silence in `crates/session/tests/it/automix.rs`.
