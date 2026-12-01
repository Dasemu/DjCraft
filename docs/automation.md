# Automation

Every user-visible action in DjCraft is a **registered command** with a stable id (`deck.play`), a
label, a parameter description (names, types, ranges), an `enabled` check and a JSON result.
Keyboard shortcuts, MIDI controllers, the desktop app's control channel, `djcraft-cli run` and the
MCP server all run the same commands, so each action has one implementation and every feature
works without the window.

The commands live in `crates/session` (`djcraft-session`): `src/commands.rs` holds the table,
`src/registry.rs` the parameter checking, `src/midi_bridge.rs` the mapping from controller actions.
The desktop app adds the window commands in `apps/djcraft/src/ui_commands.rs` (`ui.*`, `app.quit`).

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
  each library folder; folders outside are skipped), `library.import`;
- writes: `render.start`, `record.toggle` (live sessions).

A path is made absolute, `..` is resolved and links are followed before it is compared with the
roots folder by folder, so traversal (`in/../elsewhere`) and symlink escapes (a link inside a
root pointing outside) are refused, as is a path that only exists outside. A refusal is an
ordinary error (`automation path rejected: … is outside the read roots (…)`). Not covered: the
library database given with `--library` (the operator's choice), and broadcasting, which sends
the master to the server in the broadcast settings (which `broadcast.configure` can change), not
to a path. A path is checked and
then opened: another program racing to swap a link in between is out of scope.

## Commands

85 session commands (`djcraft-cli commands` prints the current list). The desktop app adds
`ui.settings.toggle`, `ui.midi.toggle`, `ui.shortcuts.toggle`, `ui.about.toggle`,
`ui.fullscreen.toggle` and `app.quit`.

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
| `deck.keylock` | Keep the key when the tempo changes. | `deck` deck 1–4 or A–D; [`on` boolean] | changes |
| `deck.slip` | Keep a hidden playhead running under loops, scratches and reverse. | `deck` deck 1–4 or A–D; [`on` boolean] | changes |
| `deck.quantize` | Snap cues, loops and jumps to the beat grid. | `deck` deck 1–4 or A–D; [`on` boolean] | changes |
| `deck.reverse` | Play backwards while on. | `deck` deck 1–4 or A–D; `on` boolean | changes |
| `deck.dvs_mode.cycle` | Step the deck's timecode control mode (off, absolute, relative). | `deck` deck 1–4 or A–D | changes |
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
| `fx.plugin.scan` | Find CLAP effect plugins in the standard CLAP folders, `CLAP_PATH` and the plugin folders (a confined session scans only inside its read roots). `path` adds a folder first; `force` ignores the scan cache. | [`path` path]; [`force` boolean] | files |
| `fx.plugin.list` | The CLAP plugins found, those that could not be used (with the reason), and the plugin folders. | — | query |
| `fx.plugin.load` | Put a CLAP effect plugin (by plugin id) in an effect slot instead of its built-in effect; a failure switches the slot off and says why. | `target` deck 1–4, A–D, or "master"; `slot` integer 1–3; `plugin` text | changes |
| `fx.plugin.unload` | Remove the plugin from a slot; the slot returns to its built-in effect. | `target` deck 1–4, A–D, or "master"; `slot` integer 1–3 | changes |
| `fx.plugin.param.set` | Set a plugin parameter by id, in the plugin's own range (clamped). | `target` deck 1–4, A–D, or "master"; `slot` integer 1–3; `param` integer 0–4294967295; `value` number | changes |
| `fx.plugin.retry` | Clear a plugin's failure (bypassed after a processing error) and run it again. | `target` deck 1–4, A–D, or "master"; `slot` integer 1–3 | changes |
| `fx.plugin.state` | The plugin in a slot: id, name, loaded, fault, latency and parameters (null without one). | `target` deck 1–4, A–D, or "master"; `slot` integer 1–3 | query |
| `video.state` | The video mixer settings, what is on screen (layers per deck) and every deck's movie: codec, size, whether its pictures decode and why not ([VIDEO.md](VIDEO.md)). | — | query |
| `video.transition.set` | How the picture changes from side A to side B. | `transition` one of cut, fade, wipe_left, wipe_right | changes |
| `video.transition.next` | Select the next video transition. | — | changes |
| `video.link` | Whether the video mix follows the audio crossfader (on) or the video fader (off). | [`on` boolean] | changes |
| `video.fader.set` | The video fader, 0 (side A) to 1 (side B); used when `video.link` is off. | `value` number 0–1 | changes |
| `video.caption` | Show the artist and title of the deck on screen on the output. | [`on` boolean] | changes |
| `video.delay.set` | Delay the pictures against the sound (projector latency). | `ms` number -500–500 | changes |
| `video.decode_size.set` | Decode pictures at most 720 or 1080 lines high; open movies reopen at the new size. | `height` one of 720, 1080 | changes |
| `video.output.show` | Open or close the video output window (desktop app only; a headless session refuses it). | [`show` boolean] | changes |
| `video.output.fullscreen` | Show the video output window full screen (desktop app only). | [`on` boolean] | changes |
| `hid.state` | HID controller support ([HID.md](HID.md)): whether this system has it (Linux only for now), the connection, the active mapping with numbered bindings, learn and LED search state. | — | query |
| `hid.devices` | Attached HID interfaces; an error with the reason where HID controllers are not supported (Windows, macOS) or the list cannot be read. | — | query |
| `hid.open` | Connect to a HID device by its `path`; a saved mapping for it loads, else a new empty mapping starts. | `device` text | changes |
| `hid.close` | Disconnect the HID controller (LEDs off) and stay disconnected. | — | changes |
| `hid.enable` | Switch HID controller support on or off. | [`on` boolean] | changes |
| `hid.mapping.list` | The HID mappings in the mappings folder. | — | query |
| `hid.mapping.load` | Read a HID mapping file, make it active and connect to its device. | `path` path | files |
| `hid.mapping.save` | Write the active mapping to `path`, or to its file in the mappings folder. | [`path` path] | files |
| `hid.learn.start` | Learn the control of the connected device that runs an action: call it, then move the control. | `action` text; [`deck` deck 1–4 or A–D]; [`index` integer 1–64]; [`value` number -1000–1000]; [`numbered` boolean] | changes |
| `hid.learn.cancel` | Stop learning a control. | — | changes |
| `hid.led.start` | Start the LED finder: light one bit of an output report at a time. | `state` one of the output states; [`deck`]; [`index` integer 1–64]; [`report` integer 0–255]; [`length` integer 1–1024] | changes |
| `hid.led.step` | Move the LED finder to another bit and light it. | [`move` one of next, previous, next_byte] | changes |
| `hid.led.accept` | The lit LED belongs to the state: bind it. | — | changes |
| `hid.led.stop` | Stop the LED search and switch its LED off. | — | changes |
| `hid.led.test` | Light every bound output for one second. | — | changes |
| `hid.binding.set` | Invert a button or set a jog's steps per turn, by binding number. | `number` integer 1–4096; [`invert` boolean]; [`steps_per_turn` integer 1–65535] | changes |
| `hid.binding.remove` | Remove a control or an LED from the active mapping. | `list` one of input, output; `number` integer 1–4096 | changes |
| `sampler.pad.trigger` | Play a sampler pad from the start. | `pad` integer 1–12 | changes |
| `sampler.pad.stop` | Stop a sampler pad. | `pad` integer 1–12 | changes |
| `sampler.pad.load` | Load an audio file into a sampler pad. | `pad` integer 1–12; `path` path | files |
| `sampler.volume.set` | Set the sampler's volume (0–1). | `value` number 0–1 | changes |
| `library.search` | Search the library (title, artist, album, genre, comment); the browser shows the result. | [`text` text]; [`limit` integer 1–100000] | changes |
| `library.browse` | Move the browser selection by `delta` rows. | `delta` integer -100000–100000 | changes |
| `library.track` | One library track by id. | `track_id` integer 1–9223372036854775807 | query |
| `library.state` | Track count, folders, scan progress, browser rows, playlists, queue and automix. | — | query |
| `library.scan` | Add a folder to the library and scan it (all library folders when `path` is left out). Offline sessions wait for the scan unless `wait` is false. | [`path` path]; [`wait` boolean]; [`timeout_secs` number 0–3600] | files |
| `library.import` | Import tracks, playlists and cues from a Rekordbox XML, iTunes XML, M3U playlist or Serato folder. | `kind` one of rekordbox, itunes, m3u, serato; `path` path | files |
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
