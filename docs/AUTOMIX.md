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

1. Nothing playing: the queue front loads on deck A and plays (the crossfader moves to A's side).
2. While a deck plays, the next queue track is pre-loaded on the other deck right away so analysis and
   BPM detection have time. A track you loaded there yourself is used as-is, never replaced.
3. When the transition point is reached the other deck starts, the crossfader moves smoothly to the other
   side, then the outgoing deck is ejected and the cycle continues.
4. Empty queue: the current track plays to its end and automix stops. Optionally refill the queue from
   the track list in view (repeat or shuffle).
5. A track that cannot be loaded is skipped.

### Settings (saved in `config.toml`, section `[automix]`)

| Setting | Options |
|---------|---------|
| Style | Smooth crossfade, Cut on the beat, Fade out / fade in (no overlap), EQ bass swap |
| Length | 4 / 8 / 16 / 32 beats, or 5 / 10 / 20 s. Beats are used when both tracks have a BPM, otherwise 1 beat is taken as 0.5 s |
| Sync | tempo-sync the incoming track to the outgoing one (key lock on) |
| Restore tempo | after a synced transition, ease the new track back to its own tempo |
| Start | length before the end (default), at the OUT marker, or N seconds before the end |
| When empty | stop, repeat the list in view, shuffle the list in view |

The length is shortened automatically when the outgoing track has less time left, or when the incoming
track is shorter than twice the transition.

**OUT marker:** hot cues have no names in DjCraft, so *hot cue pad 8* (the last pad) is the OUT marker.
If it is not set, the default start point is used.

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

### Controls

* **Skip now** (or MIDI `automix_skip`): starts the transition immediately; if no next track is ready
  yet it loads one first. With nothing playing it starts the queue.
* Status line, for example `Next: Artist - Title in 0:42` or `Mixing A → B (45%)`.

## Design

The decision logic is a pure state machine in `crates/djcraft-app/src/automix.rs`: every frame the app
passes a snapshot (both decks, crossfader, queue front) and gets back a list of actions (load, play, sync,
crossfader, tempo, volume, EQ, eject, advance queue) which `queue_ctl.rs` applies with the normal engine
commands. It is unit-tested with simulated time.
