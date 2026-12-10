# Automation

Every user-visible action in DjCraft is a **registered command** with a stable id (`deck.play`), a
label, a parameter description (names, types, ranges), an `enabled` check and a JSON result.
Keyboard shortcuts, MIDI controllers, the desktop app's control channel, `djcraft-cli run` and the
MCP server all run the same commands, so each action has one implementation and every feature
works without the window.

The commands live in `crates/session` (`djcraft-session`): `src/commands.rs` and
`src/panel_commands.rs` hold the tables (one registry, `commands::all()`), `src/registry.rs` the
parameter checking, `src/settings.rs` the settings commands, `src/midi_bridge.rs` the mapping from
controller actions. The desktop app adds the window commands in `apps/djcraft/src/ui_commands.rs`
(`ui.*`, `app.quit`) and `apps/djcraft/src/window_commands.rs` (`midi.*`, theme files, the video
mixer window).

## Panels run commands

Every control in every panel does its work by running a registered command (AGENTS.md rule 14), the
same one a controller, a shortcut, `djcraft-cli` or the control channel runs: a fader drag is
`mixer.channel.volume.set`, a click on a hot cue pad is `deck.pad`, a settings checkbox is
`settings.set`. A panel reads state from the session and changes it only with `app.run(id, params)`,
so nothing a panel can do is out of reach of automation, and the two cannot drift apart:

- `DjCraftApp` dereferences to the session for reading but not for writing (it has no `DerefMut`),
  so the compiler refuses a panel that calls a setter or assigns a field.
- `ui::dispatch`'s tests fail when panel code sends an engine command, writes an engine atomic,
  changes the library or saves settings itself (the ways around the registry that the compiler
  cannot see).
- `command_coverage` fails when a registered command has no panel control, shortcut or controller
  action and is not listed there as automation-only with the reason, and when this document does
  not list the registry.

A dispatch costs about a microsecond (building the parameters, finding the command, checking them,
running it), so continuous controls (faders, knobs, the jog wheel, a waveform drag) run a command
per frame. View-only state (held pads, text being typed, the deck a settings page shows) lives in
`ui::view_state::ViewState` and is changed directly.

A new panel follows the pattern: draw from `&DjCraftApp`, collect what the user did, run
`app.run("group.name", json!({...}))` (errors reach the status line), and when there is no command
for the action, add one to `panel_commands.rs` (session state) or `window_commands.rs` (the window's
own state) with a test and regenerate the tables below (`DJCRAFT_UPDATE_DOCS=1 cargo test`).
A section of settings edits a copy of its struct with ordinary widgets and calls
`ui::dispatch::set_changed(app, "prefix", &before, &after)`, which runs `settings.set` for each
field that changed.

## Settings

`settings.get` reads the settings file as one JSON document (or one value by dotted key) and
`settings.set {key, value}` changes one value, checks it, applies it (the audio device restarts, the
tempo range reaches the decks) and saves it. Keys are the names in
the settings file: `audio.sample_rate`, `tempo_range`, `limiter`, `ui_scale`, `decks`,
`broadcast.host`, `automix.length`, `stems.cache_limit_gib`, … A value of the
wrong type, out of range or for an unknown key is refused and nothing changes. Settings that
belong to another command are refused with a pointer to it (`theme` to `ui.theme.set`, the MIDI
device and mapping to `midi.*`, plugin folders to `fx.plugin.scan`, timecode settings to
`deck.dvs.configure` and `deck.dvs_mode.set`). The broadcast password can be
set but is never returned. Broadcast settings cannot change while streaming.
The desktop app's automatic library folder checks are `library.check_on_start`,
`library.periodic_check` and `library.check_interval_mins` (1 to 1440).

## Library folders

`library.scan {path}` adds a folder and scans it; without `path` it scans every library folder
again. Scans are incremental: a file with the same size and modification time is skipped, files
that are gone are **marked missing, never deleted**, files that come back are unmarked, and a
moved file takes over its missing track (id, cues, playlists, history). A folder that cannot be
read, or is reachable but empty while the library has tracks there, is reported offline and
nothing under it changes; `library.scan` on such a folder is an error that says so.
`library.folders` lists the folders with their track and missing counts and status (`tree: true`
adds the subfolders, from the paths in the library); `library.filter` takes a folder or subfolder
(`folder`) and `missing: true` for the missing tracks only. Loading a missing track is refused
with the reason. Deleting is always explicit: `library.missing.remove` (all, or under `folder`)
deletes the missing tracks and returns how many; `library.root.remove {path, tracks}` removes a
folder and keeps its tracks (`keep`, the default) or deletes them (`remove`). `library.state`
reports `matching` (rows matching the browser's query in all), `missing`, `folders` and the last
scan's counts (`last_scan`: seen, new, updated, unchanged, missing, restored, relinked, offline,
tags read). [LIBRARY.md](LIBRARY.md) describes the rules.

## Conventions

- Decks are `1`–`4` or the letters `"A"`–`"D"`. Hot cues, pads, FX slots, sampler pads and queue
  entries are counted from 1.
- FX commands take a `target`: a deck or `"master"`.
- Toggle commands (`deck.keylock`, `fx.slot.enable`, `mixer.channel.pfl`, `automix.toggle`, …) take
  an optional `on`; leave it out to toggle.
- Button-like commands (`deck.cue`, `deck.hot_cue`, `deck.pad`) take `pressed` (default `true`):
  send `false` to release, exactly as a controller does (a held cue previews while stopped).
- A parameter of the wrong type, out of its range, unknown or missing is refused with an error
  before the command runs; nothing panics on bad input (`crates/session/tests/it/hostile.rs` sweeps
  every command with hostile values).
- Results are JSON. A command that cannot do what was asked returns an error, never a fake success
  (a failed load reports `load failed: …`; `deck.load.selected` without a selection is an error).

## Offline sessions

`djcraft-cli run` and `djcraft-cli mcp` run an **offline** session: there is no audio device and no
clock. Time moves only when `session.advance {"seconds": x}` renders it, so a scripted mix is
deterministic. Loads finish before `deck.load` returns, and `library.scan` waits for the scan
(unless `wait` is false). `render.start {"path": …}` / `render.stop` write what `session.advance`
renders to a 32-bit float WAV. Recording (`record.toggle`) is for live sessions; an offline
session refuses it and points to `render.start`. Headless sessions start from default settings,
use a fresh in-memory library unless `--library FILE` is given, and never write the settings file.

## Automix

`automix.toggle` switches automix on; with nothing playing it starts at once (a track loaded on a
deck, or the front of the queue). `automix.start_list` fills the queue from a playlist
(`playlist`), a smart playlist (`smart`) or the tracks the browser shows, optionally shuffled, and
switches automix on; `automix.skip` mixes into the next track now. `automix.state` says what
automix is doing and why: the status line, the reasons (tempo sync or not and why, whether mix
points were found, where the queue is refilled from), the planned transition and the mix points of
the tracks on decks A and B; `library.state` carries the status line and reasons too. Its settings
are `automix.*` keys of `settings.set` (`automix.sync_range`, `automix.refill` = `smart`,
`automix.source` = `view` or `library`, `automix.in_cue`, …). In an offline session automix runs on
the rendered time, so `session.advance` drives an unattended mix from start to end. How it chooses
mix points, sync and the next track: [AUTOMIX.md](AUTOMIX.md).

## Command line

```sh
djcraft-cli commands            # ids, labels, parameters
djcraft-cli commands --json     # the same as JSON (enabled flags included)

djcraft-cli run --render mix.wav \
  --cmd 'deck.load {"deck":1,"path":"techno.wav"}' \
  --cmd 'deck.load {"deck":2,"path":"house.wav"}' \
  --cmd 'deck.play {"deck":1}' --cmd 'session.advance {"seconds":8}' \
  --cmd 'deck.sync {"deck":2}' --cmd 'deck.play {"deck":2}' \
  --cmd 'mixer.crossfader.set {"value":1}' --cmd 'session.advance {"seconds":8}'
```

`run` prints one JSON line per command (`{"command", "ok", "result" | "error"}`) and a final
`{"render": {path, frames, seconds, peak}}` line; it stops at the first failure unless
`--keep-going`, and exits non-zero when a command failed. `--automation-read-root` and
`--automation-write-root` confine it as below; without them it is unconfined (the operator's own
paths).

## MCP server

```sh
djcraft-cli mcp --automation-read-root ~/Music --automation-write-root ~/Mixes
claude mcp add djcraft -- djcraft-cli mcp --automation-read-root ~/Music --automation-write-root ~/Mixes
```

MCP (2025-06-18, newline-delimited JSON-RPC over stdio) through the suite's `craft-mcp-server`.
Tools: `list_commands`, `execute` (`{command, params}`), `batch` (`{calls: [{command, params}],
keep_going}`, at most 1000), and one tool per command named after its id with `_` for `.`
(`deck_play`, `mixer_crossfader_set`, …) whose input schema is the command's parameters. Failures
are tool results with `isError: true`.

## File confinement

`djcraft-cli mcp` **refuses to start** unless it gets at least one `--automation-read-root` and one
`--automation-write-root` (each repeatable; the folders must exist). The session then reads only
inside a read root and writes only inside a write root, checked by the suite's
`craft_mcp::roots::Roots` in one place (`djcraft_session::FileAccess`) that every file path goes
through:

- reads: `deck.load` (a `path`, and the file of a library `track_id`), `deck.load.selected`,
  `queue.load` and automix loads, `sampler.pad.load`, `library.scan` (the folder, and on a rescan
  each library folder; folders outside are skipped), `library.import`, `fx.plugin.scan`
  (plugin folders), `midi.mapping.load` (desktop app);
- writes: `render.start`, `record.toggle` (live sessions), `library.export`,
  `dvs.timecode.generate`, `midi.mapping.export` and `ui.theme.export` (desktop app).

The desktop app's control channel confines its clients the same way with `--automation-read-root`
and `--automation-write-root`, and refuses every file command when it has no roots
([control-protocol.md](control-protocol.md)); the operator's own clicks stay unconfined.

A path is made absolute, `..` is resolved and links are followed before it is compared with the
roots folder by folder, so traversal (`in/../elsewhere`) and symlink escapes (a link inside a
root pointing outside) are refused, as is a path that only exists outside. A refusal is an
ordinary error (`automation path rejected: … is outside the read roots (…)`). Not covered: the
library database given with `--library` (the operator's choice), and broadcasting, which sends
the master to the server in the broadcast settings (which `broadcast.configure` can change), not
to a path. A path is checked and
then opened: another program racing to swap a link in between is out of scope.

## Commands

<!-- commands:session:begin -->

199 session commands (`djcraft-cli commands` prints the current list). This table is
generated from the registry; `DJCRAFT_UPDATE_DOCS=1 cargo test -p djcraft-session docs` rewrites it.

| Id | What it does | Parameters | Effect |
|---|---|---|---|
| `deck.play` | Start or stop a deck (toggles unless `state` says play or pause). | `deck` deck 1–4 or A–D; [`state` one of toggle, play, pause] | changes |
| `deck.cue` | The cue button: stopped, sets or previews the cue point while held; playing, returns to it. | `deck` deck 1–4 or A–D; [`pressed` boolean] | changes |
| `deck.cue_play` | Jump to the cue point and play. | `deck` deck 1–4 or A–D | changes |
| `deck.sync` | Match the deck's tempo and phase to the sync master. | `deck` deck 1–4 or A–D | changes |
| `deck.master` | Make the deck the tempo master other decks sync to. | `deck` deck 1–4 or A–D | changes |
| `deck.focus` | Make the deck the one shortcuts without a deck act on. | `deck` deck 1–4 or A–D | changes |
| `deck.seek` | Move the playhead to `seconds` from the start, or to `fraction` (0–1) of the track. | `deck` deck 1–4 or A–D; [`seconds` number 0–86400]; [`fraction` number 0–1] | changes |
| `deck.hot_cue` | A hot cue pad: sets the cue if empty, otherwise jumps to it (previews while held when stopped). | `deck` deck 1–4 or A–D; `index` integer 1–8; [`pressed` boolean] | changes |
| `deck.hot_cue.delete` | Delete a hot cue with its label and colour. | `deck` deck 1–4 or A–D; `index` integer 1–8 | changes |
| `deck.pad` | A performance pad, doing what the deck's pad mode says (hot cue, roll, slice, keys, saved loop). | `deck` deck 1–4 or A–D; `index` integer 1–8; [`pressed` boolean] | changes |
| `deck.pad_mode.set` | Choose what the performance pads do. | `deck` deck 1–4 or A–D; `mode` one of hot_cue, roll, slice, keys, saved_loop | changes |
| `deck.pad_mode.next` | Step to the next pad mode. | `deck` deck 1–4 or A–D | changes |
| `deck.loop.auto` | Loop `beats` beats from the playhead (the deck's selected loop size when left out). | `deck` deck 1–4 or A–D; [`beats` number 0.03125–64] | changes |
| `deck.loop.in` | Set the loop start at the playhead. | `deck` deck 1–4 or A–D | changes |
| `deck.loop.out` | Set the loop end at the playhead and start looping. | `deck` deck 1–4 or A–D | changes |
| `deck.loop.reloop` | Exit the active loop, or jump back into the last one. | `deck` deck 1–4 or A–D | changes |
| `deck.loop.exit` | Leave the active loop. | `deck` deck 1–4 or A–D | changes |
| `deck.loop.halve` | Halve the loop (and the selected loop size). | `deck` deck 1–4 or A–D | changes |
| `deck.loop.double` | Double the loop (and the selected loop size). | `deck` deck 1–4 or A–D | changes |
| `deck.beat_jump` | Jump `beats` beats forward (negative: back). | `deck` deck 1–4 or A–D; `beats` integer -256–256 | changes |
| `deck.grid.get` | The deck's beat grid: its anchors (time, beat, tempo), the tempo at the playhead and the dominant tempo. | `deck` deck 1–4 or A–D | query |
| `deck.grid.bpm.set` | Set the tempo of the grid segment at the playhead (the whole grid when it has one anchor). A segment between two anchors keeps a whole number of beats, so it gets the nearest possible tempo. | `deck` deck 1–4 or A–D; `bpm` number 20–400 | changes |
| `deck.grid.bpm.adjust` | Raise or lower the tempo of the grid segment at the playhead by `delta` BPM (fine adjust). | `deck` deck 1–4 or A–D; `delta` number -50–50 | changes |
| `deck.grid.scale` | Double or halve every tempo of the grid (fixes a grid at half or double speed). | `deck` deck 1–4 or A–D; `factor` one of double, halve | changes |
| `deck.grid.shift` | Move the whole grid earlier (negative) or later by `ms` milliseconds. | `deck` deck 1–4 or A–D; `ms` number -2000–2000 | changes |
| `deck.grid.first_beat_here` | Put a beat at the playhead: a steady grid moves its anchor (first beat) here; a variable grid moves as a whole. | `deck` deck 1–4 or A–D | changes |
| `deck.grid.tap` | Tap along with the beat: from the second tap the tempo of the grid segment at the playhead follows the taps (average of up to 8 intervals; 2 s without a tap starts over). | `deck` deck 1–4 or A–D | changes |
| `deck.grid.anchor.add` | Pin the grid's nearest beat to the playhead (or `seconds`): the tempo on either side follows, so the grid bends to where the music really is. | `deck` deck 1–4 or A–D; [`seconds` number 0–86400] | changes |
| `deck.grid.anchor.move` | Move an anchor to `seconds`, or by `ms` milliseconds; its beat stays, the tempo on either side follows. | `deck` deck 1–4 or A–D; [`index` integer 1–4096]; [`seconds` number 0–86400]; [`ms` number -10000–10000] | changes |
| `deck.grid.anchor.delete` | Delete an anchor (the one nearest the playhead unless `index` says); the tempo between its neighbours follows. A grid keeps at least one anchor. | `deck` deck 1–4 or A–D; [`index` integer 1–4096] | changes |
| `deck.grid.reanalyze` | Detect the beat grid again: `steady` gives one tempo, `variable` follows a tempo that moves (one anchor if it does not), `auto` decides. Live sessions analyse in the background. | `deck` deck 1–4 or A–D; `mode` one of auto, steady, variable | changes |
| `deck.grid.downbeat` | Make the grid's beat nearest the playhead (or `seconds`) beat 1 of a bar. Loops, jumps of whole bars, the slicer, automix and the waveform's bar lines follow. | `deck` deck 1–4 or A–D; [`seconds` number 0–86400] | changes |
| `deck.grid.bar_shift` | Move the bar lines `beats` beats later (negative: earlier); the beats stay where they are. Use it when the detected downbeat is one beat off. | `deck` deck 1–4 or A–D; `beats` integer -11–11 | changes |
| `deck.grid.beats_per_bar` | Set the number of beats in a bar (2 to 12; 4 unless the track is in 3/4 or another metre). The first bar line stays where it is. | `deck` deck 1–4 or A–D; `beats` integer 2–12 | changes |
| `deck.keylock` | Keep the key when the tempo changes. | `deck` deck 1–4 or A–D; [`on` boolean] | changes |
| `deck.slip` | Keep a hidden playhead running under loops, scratches and reverse. | `deck` deck 1–4 or A–D; [`on` boolean] | changes |
| `deck.quantize` | Snap cues, loops and jumps to the beat grid. | `deck` deck 1–4 or A–D; [`on` boolean] | changes |
| `deck.reverse` | Play backwards while on. | `deck` deck 1–4 or A–D; `on` boolean | changes |
| `deck.dvs_mode.cycle` | Step the deck's timecode control mode: internal, absolute (DjCraft timecode only), relative, through. | `deck` deck 1–4 or A–D | changes |
| `deck.dvs_mode.set` | Choose how the deck uses its timecode input: internal (own transport), absolute (speed and needle position; needs the DjCraft timecode signal), relative (speed and direction) or through (the input audio replaces the track). | `deck` deck 1–4 or A–D; `mode` one of internal, absolute, relative, through | changes |
| `deck.dvs.configure` | Change a deck's timecode settings; parameters left out stay as they are. | `deck` deck 1–4 or A–D; [`timecode` one of djcraft_v1, serato_cv02, traktor_mk1, traktor_mk2, mixvibes, custom]; [`custom_hz` number 100–10000]; [`rpm` one of 33, 45]; [`swap` boolean]; [`invert` boolean]; [`software_pitch` boolean]; [`input` one of none, 1/2, 3/4]; [`threshold_db` number -80–-20] | changes |
| `deck.dvs.state` | Mode, signal, speed and (absolute mode) needle position with its confidence and the detected wiring of a deck, plus the audio input's rate, latency and xruns. | `deck` deck 1–4 or A–D | query |
| `dvs.timecode.generate` | Write the DjCraft timecode signal (relative and absolute control) as a 16-bit stereo WAV file to burn to CD, play from a media player or cut to vinyl. The file is written in the background under a temporary name and renamed when complete, one at a time: the window shows progress, and `dvs.timecode.state` and `dvs.timecode.cancel` do the same for automation. An offline session (djcraft-cli run or mcp) waits and answers with the finished file's summary. | `path` path; `minutes` number 0.01–120; [`sample_rate` integer 32000–192000] | files |
| `dvs.timecode.state` | The timecode file job: `state` (idle, running, done, failed or cancelled), `progress` 0..1, the file, its estimated size and, when it ended, the result or the error. | — | query |
| `dvs.timecode.cancel` | Stop writing the timecode file; the partial file is removed. | — | changes |
| `deck.tempo.set` | Set the tempo slider: −1 to 1 across the tempo range (0 = original tempo). | `deck` deck 1–4 or A–D; `slider` number -1–1 | changes |
| `deck.tempo.nudge` | Move the tempo slider by `delta` (clamped to −1..1). | `deck` deck 1–4 or A–D; `delta` number -2–2 | changes |
| `deck.tempo.reset` | Back to the original tempo. | `deck` deck 1–4 or A–D | changes |
| `deck.pitch.set` | Shift the key by semitones (with key lock). | `deck` deck 1–4 or A–D; `semitones` number -12–12 | changes |
| `deck.bend` | Temporarily speed up (1), slow down (−1) or release (0). | `deck` deck 1–4 or A–D; `direction` integer -1–1 | changes |
| `deck.jog` | Turn the jog wheel by `ticks`: scratches while touched, otherwise nudges the tempo. | `deck` deck 1–4 or A–D; `ticks` number -10000–10000 | changes |
| `deck.jog.touch` | Touch (scratch) or release the platter. | `deck` deck 1–4 or A–D; `on` boolean | changes |
| `deck.gain.set` | Set the channel trim in dB. | `deck` deck 1–4 or A–D; `db` number -24–12 | changes |
| `deck.load` | Load a library track (`track_id`) or an audio file (`path`) into a deck. | `deck` deck 1–4 or A–D; [`track_id` integer 1–9223372036854775807]; [`path` path] | files |
| `deck.load.selected` | Load the track selected in the library browser. | `deck` deck 1–4 or A–D | files |
| `deck.eject` | Unload the deck's track. | `deck` deck 1–4 or A–D | changes |
| `deck.state` | The deck's track, transport, loop, cues and channel settings. | `deck` deck 1–4 or A–D | query |
| `mixer.channel.volume.set` | Set a channel fader (0–1). | `deck` deck 1–4 or A–D; `value` number 0–1 | changes |
| `mixer.channel.eq.set` | Set one EQ band in dB (−60 kills the band). | `deck` deck 1–4 or A–D; `band` one of low, mid, high; `db` number -60–9 | changes |
| `mixer.channel.filter.set` | Set the DJ filter: −1 low-pass … 0 off … 1 high-pass. | `deck` deck 1–4 or A–D; `value` number -1–1 | changes |
| `mixer.channel.pfl` | Send the channel to the headphones. | `deck` deck 1–4 or A–D; [`on` boolean] | changes |
| `mixer.channel.crossfader_assign` | Put the channel on the left or right of the crossfader, or through it. | `deck` deck 1–4 or A–D; `side` one of left, thru, right | changes |
| `mixer.crossfader.set` | Set the crossfader: 0 left … 1 right. | `value` number 0–1 | changes |
| `mixer.master_volume.set` | Set the master volume (0–1). | `value` number 0–1 | changes |
| `mixer.headphone_volume.set` | Set the headphone volume (0–1). | `value` number 0–1 | changes |
| `mixer.headphone_mix.set` | Blend the headphones from cue (0) to master (1). | `value` number 0–1 | changes |
| `mixer.state` | Crossfader, master, headphones, master FX and sampler. | — | query |
| `fx.slot.enable` | Switch an effect slot on or off. | `target` deck 1–4, A–D, or "master"; `slot` integer 1–3; [`on` boolean] | changes |
| `fx.slot.select` | Choose the effect of a slot. | `target` deck 1–4, A–D, or "master"; `slot` integer 1–3; `effect` one of Echo, Flanger, Phaser, Reverb, BitCrusher, Gate, LowPass, HighPass, Distortion | changes |
| `fx.slot.next` | Step a slot to the next effect. | `target` deck 1–4, A–D, or "master"; `slot` integer 1–3 | changes |
| `fx.slot.param.set` | Set effect parameter 1 or 2 (0–1). | `target` deck 1–4, A–D, or "master"; `slot` integer 1–3; `index` integer 1–2; `value` number 0–1 | changes |
| `fx.slot.mix.set` | Set a slot's dry/wet mix (0–1). | `target` deck 1–4, A–D, or "master"; `slot` integer 1–3; `value` number 0–1 | changes |
| `fx.plugin.scan` | Find CLAP effect plugins in the standard CLAP folders, CLAP_PATH and the plugin folders (a confined session only scans inside its read roots). `path` adds a folder first; `force` loads every plugin again instead of using the scan cache. | [`path` path]; [`force` boolean] | files |
| `fx.plugin.list` | The CLAP plugins found by the last scan, the ones that could not be used (with the reason), and the plugin folders. | — | query |
| `fx.plugin.load` | Put a CLAP effect plugin (by its plugin id, see fx.plugin.list) in an effect slot, replacing its built-in effect. If it fails to load, the slot keeps the assignment, is switched off and the error says why. | `target` deck 1–4, A–D, or "master"; `slot` integer 1–3; `plugin` text | changes |
| `fx.plugin.unload` | Remove the plugin from an effect slot; the slot returns to its built-in effect. | `target` deck 1–4, A–D, or "master"; `slot` integer 1–3 | changes |
| `fx.plugin.param.set` | Set a plugin parameter by its id (see fx.plugin.state), in the plugin's own range; the value is clamped to it. | `target` deck 1–4, A–D, or "master"; `slot` integer 1–3; `param` integer 0–4294967295; `value` number -1000000000000–1000000000000 | changes |
| `fx.plugin.retry` | Clear a plugin's failure (it is bypassed after a processing error) and run it again. | `target` deck 1–4, A–D, or "master"; `slot` integer 1–3 | changes |
| `fx.plugin.state` | The plugin in an effect slot: id, name, whether it loaded, its fault, latency and parameters (null without a plugin). | `target` deck 1–4, A–D, or "master"; `slot` integer 1–3 | query |
| `sampler.pad.trigger` | Play a sampler pad from the start. | `pad` integer 1–12 | changes |
| `sampler.pad.stop` | Stop a sampler pad. | `pad` integer 1–12 | changes |
| `sampler.pad.load` | Load an audio file into a sampler pad. | `pad` integer 1–12; `path` path | files |
| `sampler.volume.set` | Set the sampler's volume (0–1). | `value` number 0–1 | changes |
| `library.search` | Search the library (title, artist, album, genre, comment); the browser shows the result. | [`text` text]; [`limit` integer 1–100000] | changes |
| `library.browse` | Move the browser selection by `delta` rows. | `delta` integer -100000–100000 | changes |
| `library.track` | One library track by id. | `track_id` integer 1–9223372036854775807 | query |
| `library.state` | Track count, folders, scan progress, browser rows, playlists, queue and automix. | — | query |
| `library.scan` | Add a folder to the library and scan it (all library folders when `path` is left out). Offline sessions wait for the scan unless `wait` is false. | [`path` path]; [`wait` boolean]; [`timeout_secs` number 0–3600] | files |
| `library.import` | Import tracks, playlists and cues from a Rekordbox XML, iTunes XML, M3U playlist or Serato folder (a live session imports in the background and reports in the status line). | `kind` one of rekordbox, itunes, m3u, serato; `path` path | files |
| `queue.add` | Add a library track to the end of the queue (`next`: to the front). | `track_id` integer 1–9223372036854775807; [`next` boolean] | changes |
| `queue.add.selected` | Add the track selected in the browser to the queue. | — | changes |
| `queue.remove` | Remove queue entry `index` (1 = first). | `index` integer 1–1000000 | changes |
| `queue.clear` | Empty the queue. | — | changes |
| `queue.load` | Load queue entry `index` into a deck and take it off the queue. | `index` integer 1–1000000; `deck` deck 1–4 or A–D | files |
| `queue.list` | The queued tracks in order. | — | query |
| `automix.toggle` | Let DjCraft mix the queue on decks A and B. | [`on` boolean] | changes |
| `automix.skip` | Mix into the next queued track now. | — | changes |
| `record.toggle` | Start or stop recording the master to a WAV file (`path`, or a new file in the recordings folder). | [`path` path] | files |
| `broadcast.toggle` | Start or stop streaming the master to the server in the broadcast settings. | [`on` boolean] | changes |
| `broadcast.status` | Live stream state (idle, connecting, reconnecting, live, error), counters, the last error and the settings (without the password). | — | query |
| `broadcast.configure` | Change the live stream settings given (others stay) and save them. Refused while live. Returns the settings and whether they are ready to connect. | [`host` text]; [`port` integer 1–65535]; [`tls` boolean]; [`mount` text]; [`user` text]; [`password` text]; [`name` text]; [`description` text]; [`genre` text]; [`url` text]; [`format` one of vorbis, opus, mp3]; [`bitrate` integer 32–512]; [`public` boolean]; [`send_metadata` boolean] | changes |
| `broadcast.now_playing` | Set the "now playing" title sent to listeners instead of the on-air deck's; leave `text` out or empty to follow the decks again. | [`text` text] | changes |
| `video.state` | The video mixer settings, what is on screen (layers per deck) and every deck's movie: codec, size, whether its pictures decode and why not. | — | query |
| `video.transition.set` | How the picture changes from side A to side B: cut, fade, wipe_left, wipe_right, add (additive dissolve), beat_cut (cut on the next beat of the incoming deck) or pattern (a greyscale pattern sweeps, see video.pattern.set). | `transition` one of cut, fade, wipe_left, wipe_right, add, beat_cut, pattern | changes |
| `video.transition.next` | Select the next video transition (cut, fade, wipe left, wipe right, add, cut on the beat, pattern, then cut again). | — | changes |
| `video.link` | Whether the video mix follows the audio crossfader (on) or the video fader (off). | [`on` boolean] | changes |
| `video.fader.set` | The video fader, 0 (side A) to 1 (side B); it sets the mix when video.link is off. | `value` number 0–1 | changes |
| `video.caption` | Show the artist and title of the deck on screen as a caption on the output. | [`on` boolean] | changes |
| `video.delay.set` | Delay the pictures against the sound, in milliseconds (negative shows them earlier), to match a projector's latency. | `ms` number -500–500 | changes |
| `video.decode_size.set` | Decode pictures at most 720 or 1080 lines high (larger videos are scaled down); open movies reopen at the new size. | `height` one of 720, 1080 | changes |
| `video.output.show` | Open or close the video output window (desktop app only). | [`show` boolean] | changes |
| `video.output.fullscreen` | Show the video output window full screen on the screen it is on (desktop app only; opens the window). | [`on` boolean] | changes |
| `session.state` | Every deck, the mixer, the engine and the library at once (no screenshot). | — | query |
| `engine.stats` | Sample rate, audio device, load, xruns, recording and streaming. | — | query |
| `session.advance` | Render `seconds` of the mix (offline sessions), into the render file when one is open. | `seconds` number 0–3600 | changes |
| `render.start` | Write what session.advance renders to a WAV file (offline sessions). | `path` path | files |
| `render.stop` | Close the render file; returns its length and peak. | — | files |
| `deck.stem.gain` | Set a stem's fader level (`value` 0–1) or move it by `delta`. Stems are a signal-processing approximation (docs/STEMS.md). | `deck` deck 1–4 or A–D; `stem` one of vocals, drums, bass, other; [`value` number 0–1]; [`delta` number -1–1] | changes |
| `deck.stem.mute` | Mute or unmute a stem (toggles unless `on` is given). | `deck` deck 1–4 or A–D; `stem` one of vocals, drums, bass, other; [`on` boolean] | changes |
| `deck.stem.solo` | Solo a stem (toggles unless `on` is given); any solo silences the others. | `deck` deck 1–4 or A–D; `stem` one of vocals, drums, bass, other; [`on` boolean] | changes |
| `deck.stem.acapella` | Vocals only; again for the full mix. | `deck` deck 1–4 or A–D | changes |
| `deck.stem.instrumental` | Everything but the vocals; again for the full mix. | `deck` deck 1–4 or A–D | changes |
| `deck.stem.reset` | Clear every stem mute and solo (fader levels stay). | `deck` deck 1–4 or A–D | changes |
| `deck.stem.state` | Separation status and the stem controls of a deck. | `deck` deck 1–4 or A–D | query |
| `stems.enable` | Separate loaded tracks into stems (toggles unless `on` is given); applies to the next load. | [`on` boolean] | changes |
| `hid.state` | HID controller support: whether this operating system has it, the connection, the active mapping with its bindings, and any learn or LED search in progress. | — | query |
| `hid.devices` | List the HID interfaces that are attached (path, ids, product, usage page and usage). Fails with the reason where HID controllers are not supported (Windows and macOS: not yet) or the list cannot be read; an empty list means nothing is attached. | — | query |
| `hid.open` | Connect to a HID device by its `path` from hid.devices: a saved mapping for it is loaded, otherwise an empty mapping is started to learn. The connection is made in the background; hid.state shows when it is up. | `device` text | changes |
| `hid.close` | Disconnect the HID controller (its LEDs are switched off) and do not reconnect until a device or mapping is chosen again. | — | changes |
| `hid.enable` | Switch HID controller support on or off (toggles unless `on` is given); off disconnects the controller. | [`on` boolean] | changes |
| `hid.mapping.list` | The HID mappings (*.hid.toml) in the mappings folder. | — | query |
| `hid.mapping.load` | Read a HID mapping file, make it the active one and connect to the device it is for. A mapping that asks for feature reports is refused. | `path` path | files |
| `hid.mapping.save` | Write the active mapping to `path`; without it, to its own file in the mappings folder, where it is found again when its device is plugged in. | [`path` path] | files |
| `hid.learn.start` | Learn which control of the connected device runs an action: call it, then move the control (press a button; sweep a fader; turn an encoder or jog). The result is bound in the active mapping; hid.state shows progress and the outcome in `message`. `action`, `deck`, `index` and `value` are as in mapping files. | `action` text; [`deck` deck 1–4 or A–D]; [`index` integer 1–64]; [`value` number -1000–1000]; [`numbered` boolean] | changes |
| `hid.learn.cancel` | Stop learning a control. | — | changes |
| `hid.led.start` | Start the LED finder: light one bit of an output report at a time (hid.led.step) until the right LED shows, then bind it with hid.led.accept. Only for devices that accept output reports. | `state` one of playing, cue, sync, master, keylock, slip, quantize, pfl, loop_active, hot_cue, fx_enabled, loaded, end_warning, beat, vu, vu_master, recording, sampler_pad, shift; [`deck` deck 1–4 or A–D]; [`index` integer 1–64]; [`report` integer 0–255]; [`length` integer 1–1024] | changes |
| `hid.led.step` | Move the LED finder to another bit and light it (next, previous, or the first bit of the next byte). | [`move` one of next, previous, next_byte] | changes |
| `hid.led.accept` | The LED that is lit belongs to the state: bind it in the active mapping. | — | changes |
| `hid.led.stop` | Stop the LED search and switch its LED off. | — | changes |
| `hid.led.test` | Light every bound output of the active mapping for one second. | — | changes |
| `hid.binding.set` | Change a control of the active mapping by its number in hid.state: `invert` for a button that is active-low, `steps_per_turn` for the counter steps of one jog turn. | `number` integer 1–4096; [`invert` boolean]; [`steps_per_turn` integer 1–65535] | changes |
| `hid.binding.remove` | Remove a control (`input`) or an LED (`output`) from the active mapping by its number in hid.state (counting from 1). | `list` one of input, output; `number` integer 1–4096 | changes |
| `deck.scratch` | While the platter or waveform is held (`deck.jog.touch`), play at `velocity` times normal speed (negative: backwards). | `deck` deck 1–4 or A–D; `velocity` number -20–20 | changes |
| `deck.nudge` | Play at `rate` times the tempo for a moment (0.5–2), as a turn of the jog rim does; 1 releases. | `deck` deck 1–4 or A–D; `rate` number 0.5–2 | changes |
| `deck.seek.relative` | Move the playhead by `seconds` (negative: back). | `deck` deck 1–4 or A–D; `seconds` number -3600–3600 | changes |
| `deck.view` | Show or hide the effects row and the beat grid editor row of a deck panel, and set how many seconds of waveform it shows. | `deck` deck 1–4 or A–D; [`fx` boolean]; [`grid` boolean]; [`zoom_secs` number 1–60] | changes |
| `deck.hot_cue.style` | Name a hot cue and/or give it a colour (0xRRGGBB as a number); `default_color` goes back to the pad's own colour. | `deck` deck 1–4 or A–D; `index` integer 1–8; [`label` text]; [`color` integer 0–16777215]; [`default_color` boolean] | changes |
| `deck.saved_loop.save` | Save the active loop into a saved loop slot (keeping the slot's label). | `deck` deck 1–4 or A–D; `index` integer 1–8 | changes |
| `deck.saved_loop.delete` | Empty a saved loop slot. | `deck` deck 1–4 or A–D; `index` integer 1–8 | changes |
| `deck.saved_loop.label` | Name a saved loop (at most 32 characters). | `deck` deck 1–4 or A–D; `index` integer 1–8; `label` text | changes |
| `mixer.crossfader_curve.set` | Choose how the crossfader blends: equal_power (smooth), linear or sharp (cut). | `curve` one of equal_power, linear, sharp | changes |
| `mixer.clip.reset` | Clear the master clip indicator. | — | changes |
| `sampler.pad.loop` | Make a sampler pad loop (toggles unless `on` is given). | `pad` integer 1–12; [`on` boolean] | changes |
| `sampler.pad.volume` | Set one sampler pad's volume (0–1). | `pad` integer 1–12; `value` number 0–1 | changes |
| `fx.plugin.folder.remove` | Remove a folder you added from the plugin search (1 = the first), then scan again. | `index` integer 1–1000 | files |
| `library.sort` | Sort the track table by a column. | `by` one of title, artist, album, genre, bpm, key, duration, added, rating, play_count; [`descending` boolean] | changes |
| `library.filter` | Choose what the track table lists: a playlist (0 = all tracks), a smart playlist (0 = none), a library folder or one of its subfolders (empty = all), only missing tracks, and the key and tempo matches against the focused deck. | [`playlist` integer 0–9223372036854775807]; [`smart` integer 0–9223372036854775807]; [`folder` text]; [`key_match` boolean]; [`bpm_match` boolean]; [`missing` boolean] | changes |
| `library.select` | Select browser row `index` (1 = the first). | `index` integer 1–1000000 | changes |
| `library.tab` | Show a tab of the library sidebar: playlists, folders, history, sampler or queue. | `tab` one of playlists, folders, history, sampler, queue | changes |
| `library.playlist.create` | Create a playlist and show it. | `name` text | changes |
| `library.playlist.rename` | Give a playlist another name. | `playlist` integer 1–9223372036854775807; `name` text | changes |
| `library.playlist.delete` | Delete a playlist (its tracks stay in the library). | `playlist` integer 1–9223372036854775807 | changes |
| `library.playlist.add` | Add a library track to a playlist. | `playlist` integer 1–9223372036854775807; `track_id` integer 1–9223372036854775807 | changes |
| `library.playlist.remove` | Take a track out of a playlist. | `playlist` integer 1–9223372036854775807; `track_id` integer 1–9223372036854775807 | changes |
| `library.rating.set` | Set a track's star rating (0 clears it). | `track_id` integer 1–9223372036854775807; `rating` integer 0–5 | changes |
| `library.scan.cancel` | Stop the running library scan or analysis. | — | changes |
| `library.export` | Write a playlist (`playlist`) or smart playlist (`smart`) to an M3U8 file. | [`playlist` integer 1–9223372036854775807]; [`smart` integer 1–9223372036854775807]; `path` path | files |
| `library.smart.save` | Create a smart playlist (leave `id` out) or change one. `definition` is {match_all, rules: [{field, op, value, value2}], sort, descending, limit}. | [`id` integer 1–9223372036854775807]; `name` text; `definition` JSON value | changes |
| `library.smart.delete` | Delete a smart playlist. | `id` integer 1–9223372036854775807 | changes |
| `queue.move` | Move queue entry `from` to position `to` (1 = first; a number past the end puts it last). | `from` integer 1–1000000; `to` integer 1–1000000 | changes |
| `queue.insert` | Insert a library track at queue position `index` (1 = first; a number past the end appends). | `index` integer 1–1000000; `track_id` integer 1–9223372036854775807 | changes |
| `audio.restart` | Open the audio device again with the current audio settings; the decks' tracks are loaded again. | — | changes |
| `dvs.devices.refresh` | Look for audio input devices (for timecode control) again. | — | query |
| `dvs.input.reopen` | Close and open the timecode audio input again. | — | changes |
| `stems.cache.clear` | Delete the separated tracks kept on disk (they are separated again when needed). | — | files |
| `settings.get` | One setting by its dotted name in the settings file (`audio.sample_rate`), or all of them; the broadcast password is hidden. | [`key` text] | query |
| `settings.set` | Change one setting by its dotted name and save it (`audio.sample_rate`, `tempo_range`, `broadcast.host`, `automix.length`, …). Theme, MIDI, plugin folders, broadcast and timecode (deck.dvs.configure) have their own commands. | `key` text; `value` JSON value | changes |
| `video.pattern.set` | The greyscale pattern the pattern transition sweeps: linear (diagonal), radial (circle), blinds, clock, diamond or noise (fixed-seed blocks). | `pattern` one of linear, radial, blinds, clock, diamond, noise | changes |
| `video.key.set` | Make the colour or brightness of side a or b's picture transparent, so the other side shows through: mode off, luma (as bright as the colour, e.g. black) or chroma (the colour's hue, e.g. a green screen); colour as #rrggbb; tolerance 0 to 1. Leave out what should stay as it is. | `side` one of a, b; [`mode` one of off, luma, chroma]; [`color` text]; [`tolerance` number 0–1] | changes |
| `video.overlay.text` | Set the text shown on the video output (at most 200 characters; line breaks become spaces). It shows once the overlay is shown (video.overlay.show). | `text` text | changes |
| `video.overlay.show` | Show or hide the overlay text on the video output. Showing an empty text shows nothing and says so. | [`on` boolean] | changes |
| `video.overlay.style` | Where the overlay text sits (top, middle, bottom), how large (small, medium, large), its colour (caption, accent, good, warn: theme colours) and whether it scrolls like a ticker. Leave out what should stay as it is. | [`position` one of top, middle, bottom]; [`size` one of small, medium, large]; [`color` one of caption, accent, good, warn]; [`ticker` boolean] | changes |
| `video.karaoke` | Show the current and next line of the playing track's timed lyrics (an .lrc file beside the track, or one loaded with video.lyrics.load) on the video output. | [`on` boolean] | changes |
| `video.lyrics.load` | Use a timed lyrics file (LRC: lines such as [01:23.45] words) for the track on a deck, instead of the .lrc beside the track. Read through the session's file access; it lasts until another track loads on the deck. | `deck` deck 1–4 or A–D; `path` path | changes |
| `video.lyrics.clear` | Forget a deck's lyrics (they are looked for again beside the next track that loads). | `deck` deck 1–4 or A–D | changes |
| `video.output.place` | Move the video output window so that its top left corner is at x, y (points, in the desktop's coordinates; the second screen is usually at the first one's width). Opens the window and keeps it full screen if it was. The window system may refuse (Wayland does): video.state shows where the window actually is. | `x` number -100000–100000; `y` number -100000–100000 | changes |
| `video.output.remember` | Save where the video output window is now (position and size) as a placement that video.output.next_screen can return to. At most eight are kept; the oldest is dropped. | — | changes |
| `video.output.forget` | Remove remembered output window placement number `index` (1 is the oldest). | `index` integer 1–8 | changes |
| `video.output.next_screen` | Move the video output window to the next remembered placement (video.output.remember). Without any, move it right by the width of the screen it reports, a guess that suits screens side by side: DjCraft cannot list the monitors, so it does not know whether a screen is there. A full screen window leaves and re-enters full screen around the move. | — | changes |
| `language.set` | Show the interface in another language, or follow the system language (auto). Takes effect at once. | `language` text | changes |
| `language.list` | The languages the interface can be shown in, the setting and the language in use. | — | query |
| `deck.stem.fx.route` | Choose which stems an FX slot of a deck processes: `stems` is `all` or a list such as `vocals,drums`; or give one `stem` to add it to (`on` true) or take it out of (`on` false) the slot's stems; without `on` it toggles, and from `all` it selects just that stem. The other stems pass the slot dry and tails ring out. Without stems (separation off, not ready or failed) the slot processes the whole deck signal. Routing resets when a track loads. | `deck` deck 1–4 or A–D; `slot` integer 1–3; [`stems` text]; [`stem` one of vocals, drums, bass, other]; [`on` boolean] | changes |
| `deck.stem.filter` | Filter knob on one stem of a deck (`value` -1 low-pass … 0 off … 1 high-pass, or move it by `delta`). It acts on that stem only and fades in and out without clicks. Needs the stems; resets when a track loads. | `deck` deck 1–4 or A–D; `stem` one of vocals, drums, bass, other; [`value` number -1–1]; [`delta` number -2–2] | changes |
| `deck.stem.fx.reset` | Send every FX slot of a deck back to the whole signal and switch the stem filters off (mutes, solos and levels stay). | `deck` deck 1–4 or A–D | changes |
| `automix.state` | What automix is doing and why: the status line, its reasons (sync decision, mix points, refill), the planned transition and the mix points of the tracks on decks A and B. | — | query |
| `automix.start_list` | Fill the queue with a list and switch automix on: the playlist `playlist`, the smart playlist `smart`, or (neither) the tracks the browser shows. `shuffle` shuffles them; `append` adds them after what is queued instead of replacing it. | [`playlist` integer 1–9223372036854775807]; [`smart` integer 1–9223372036854775807]; [`shuffle` boolean]; [`append` boolean] | changes |
| `library.folders` | The library folders with their track and missing counts and status (online, offline, scanning, unknown); `tree` adds each folder's subfolders. | [`tree` boolean] | query |
| `library.missing.remove` | Delete the tracks whose file is missing (all, or under `folder`) from the library, with their cues, playlist entries and history. Scans never do this on their own. | [`folder` text] | files |
| `library.root.remove` | Remove a folder from the library (its files stay on disk). `tracks`: keep (default) leaves its tracks in the library; remove deletes them with their cues, playlist entries and history. | `path` text; [`tracks` one of keep, remove] | files |
<!-- commands:session:end -->

The desktop app adds the window's own commands (dialogs, themes, MIDI devices and mapping, the
video mixer window); the control channel and the keyboard run them like the rest, a headless
session has none of them:

<!-- commands:window:begin -->

31 window commands (`djcraft --control` and the keyboard run them; `djcraft-cli` has no window).
Generated like the table above: `DJCRAFT_UPDATE_DOCS=1 cargo test -p djcraft command_coverage`.

| Id | What it does | Parameters | Effect |
|---|---|---|---|
| `ui.settings.toggle` | Show or hide the settings window. | [`show` boolean] | changes |
| `ui.midi.toggle` | Show or hide the MIDI window. | [`show` boolean] | changes |
| `ui.shortcuts.toggle` | Show or hide the shortcut list. | [`show` boolean] | changes |
| `ui.about.toggle` | Show or hide the About window. | [`show` boolean] | changes |
| `ui.fullscreen.toggle` | Enter or leave full screen. | [`on` boolean] | changes |
| `ui.theme.list` | The available colour themes (built-in and user files) and the selected one. | — | query |
| `ui.theme.set` | Select a colour theme by id (`dark`, `club`, `light`, `colour-blind`, or `user:<file name>`) and save the choice. | `id` text | changes |
| `app.quit` | Close DjCraft (cues and settings are saved). | — | changes |
| `midi.device.set` | Connect the MIDI input whose name contains `name` (leave out to disconnect) and remember it. | [`name` text] | changes |
| `midi.devices.refresh` | Look for MIDI input devices again. | — | query |
| `midi.output_device.set` | Where controller feedback (LEDs) goes: `auto` (the output matching the input), `off`, or the output whose name contains `name`. | `mode` one of auto, off, device; [`name` text] | changes |
| `midi.output_devices.refresh` | Look for MIDI output devices again. | — | query |
| `midi.mapping.save` | Save the controller mapping in the mappings folder and use it from now on. | — | changes |
| `midi.mapping.load` | Use the controller mapping in a TOML file (see docs/MIDI.md) and remember it. | `path` path | files |
| `midi.mapping.export` | Write the controller mapping in use to a TOML file. | `path` path | files |
| `midi.mapping.reset` | Go back to the built-in controller mapping (not saved until midi.mapping.save). | — | changes |
| `midi.binding.remove` | Remove control binding `index` (1 = the first) from the mapping. | `index` integer 1–100000 | changes |
| `midi.learn.deck` | Choose the deck that MIDI learn and output learn bind next. | `deck` deck 1–4 or A–D | changes |
| `midi.learn` | Wait for a control on the MIDI device and bind it to an action (`action` is an id from the MIDI window: play, cue, hot_cue, …; hot_cue and sampler_pad take `index`). | `action` text; [`deck` deck 1–4 or A–D]; [`index` integer 1–8] | changes |
| `midi.learn.cancel` | Stop waiting for a control (input or output learn). | — | changes |
| `midi.output.learn` | Wait for a control on the MIDI device and bind a feedback state (LED) to it. `state` is a name from the mapping file format (playing, cue, hot_cue, …). | `state` text; [`index` integer 1–8] | changes |
| `midi.output.test` | Light every mapped controller output for one second. | — | changes |
| `midi.outputs.clear` | Remove every feedback output from the mapping. | — | changes |
| `ui.theme.export` | Write the selected theme, in full, as a TOML file to edit (see docs/THEMES.md). | `path` path | files |
| `ui.theme.open_folder` | Open the folder of theme files in the system's file manager. | — | changes |
| `ui.video_output.geometry` | Remember where the video output window is and how big (a window event, saved when the window closes or settings are next saved). | `x` number -100000–100000; `y` number -100000–100000; `width` number 1–100000; `height` number 1–100000; [`monitor_width` number 1–100000]; [`monitor_height` number 1–100000] | changes |
| `ui.accessibility_tree` | The window's accessibility tree, as screen readers get it: each node's role, name, value, states (pressed, checked, disabled, expanded, selected, live), whether it is editable, adjustable and focusable, and its bounds in points. `flat` lists the nodes without nesting; `focusable` keeps only the nodes that take keyboard focus (and implies `flat`). | [`flat` boolean]; [`focusable` boolean] | query |
| `ui.video_mixer.toggle` | Show or hide the video mixer window. | [`show` boolean] | changes |
| `ui.scale.step` | Make the whole interface larger (`steps` above 0) or smaller (below 0) in steps of 10 %, or back to 100 % with `reset`; the scale is saved (`ui_scale`, 80 % to 200 %, on top of the system's own scale). | [`steps` integer -12–12]; [`reset` boolean] | changes |
| `ui.deck.section` | On a deck too short for all its rows, show this one first (`pads`, `loops`, `grid`, `fx`, `stems`); the deck's section tabs do the same. FX and grid also need their row turned on (`deck.view`). | `deck` deck 1–4 or A–D; `section` one of pads, loops, grid, fx, stems | changes |
| `ui.window.size` | Resize the window to `width` × `height` screen points, as the system counts them (before DjCraft's interface scale; at least the supported minimum, 1024 × 640). | `width` number 1024–7680; `height` number 640–4320 | changes |
<!-- commands:window:end -->
