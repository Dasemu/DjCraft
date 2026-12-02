# Control protocol

The desktop app can be driven by other programs (scripts, test harnesses, AI agents) through a
control channel that runs the same registered commands as the keyboard, MIDI and the CLI
([automation.md](automation.md)). It is **off by default**.

```sh
djcraft --control 0          # 0 = any free port; or a fixed port such as 7801

# let the channel read tracks in ~/Music and write recordings and exports in ~/Mixes
djcraft --control 0 --automation-read-root ~/Music --automation-write-root ~/Mixes
```

On start the app prints, on stdout:

```
DJCRAFT_CONTROL_PORT=35897
DJCRAFT_CONTROL_TOKEN_FILE=/home/me/.config/djcraft/control-token
```

The channel listens on `127.0.0.1` only (it binds the IPv4 loopback address, never a wildcard
address; a test checks the listening address). Every launch writes a fresh 64-hex-digit token to the
token file (readable only by your user on Linux and macOS); every request must carry it.

## Trust model

The channel is for programs you run yourself (scripts, test harnesses, an AI agent you start). A
client that has the token can do what the window can do: every registered command, including
starting a recording, changing settings and quitting. It cannot touch arbitrary files:

- **Without `--automation-read-root` and `--automation-write-root`** every command that names a
  file, folder or plugin location is refused with `automation path rejected: the control channel
  has no file access: …`: `deck.load` with a `path`, `sampler.pad.load`, `library.scan` (and its
  rescan of the library folders), `library.import`, `library.export`, `record.toggle`,
  `render.start`, `fx.plugin.scan`, `fx.plugin.folder.remove`, `midi.mapping.load`,
  `midi.mapping.export` and `ui.theme.export`. Loading a library track (`deck.load` with a
  `track_id`, `deck.load.selected`, `queue.load`, automix) is refused too, because its file is
  read; everything that only moves faders and buttons keeps working.
- **With roots** the same commands work inside them: reads only inside a read root, writes only
  inside a write root. A path is made absolute, `..` is resolved and links are followed before it
  is compared with the roots folder by folder, so `in/../elsewhere`, a symlink inside a root that
  points outside, and an absolute path outside are all refused (`automation path rejected: …
  is outside the read roots (…)`). The roots are the suite's `craft_mcp::roots::Roots`, as for
  `djcraft-cli mcp`; each folder must exist or the app does not start.
- **Your own clicks and keys are never confined.** The confinement is switched on only while the
  app answers a control request, and off again afterwards, on the same thread, so a file dialog
  in the window is as free as before.
- Not covered: the library database and settings file (the operator's), network access
  (`broadcast.toggle` connects to the server in the broadcast settings, whose password
  `settings.get` never returns), and a link swapped between the check and the open by another
  program running as you.

Do not forward the port or the token file to a machine or a user you do not trust: the token is the
only protection against another program on this computer, and a loopback socket is reachable by
every local user's programs.

## Wire format

The suite's control protocol (`craft-control-protocol` in storytold/craft-libs, also used by the
other Craft apps): newline-delimited JSON over TCP, one request per line, one reply per line.

```json
{"id": 1, "token": "…", "method": "engine.execute", "params": {"command": "deck.play", "params": {"deck": 1}}}
{"id": 1, "ok": true, "result": {"ok": true}}
```

Errors: `{"id": 1, "ok": false, "error": "bad parameters for `deck.play`: `deck` must be deck 1–4 or A–D"}`.
A line that is not a JSON object with a string `method`, or that has a missing or wrong token,
gets one error reply and the connection is closed. A new connection has 10 s to send its first
authenticated request. Lines are limited to 1 MiB.

Requests run on the app's UI thread between frames, in order, so a command from the channel and
a click in the window never race; a request waits at most 60 s for its turn.

## Methods

| Method | Params | What it does |
|---|---|---|
| `engine.execute` (alias `command`) | `{command, params}` | Run a registered command (session commands and the window's `ui.*`, `midi.*` and `app.quit`; [automation.md](automation.md) lists them). Never opens a file dialog; paths are confined as described under Trust model. |
| `engine.commands` | `{filter?}` | Every command: id, label, help, effect, params (name, type and range, required, doc), `enabled` and `disabled_reason`. `filter` keeps ids containing it. |
| `session.inspect` | `{}` | State dump without a screenshot: every deck (track, position, tempo, loop, cues, EQ, FX…), mixer, engine statistics, library view, queue and automix, status line. Same as the `session.state` command. |
| `ui.inspect` | `{}` | Which windows are open, full screen, frame count, MIDI input. |
| `app.quit` | `{}` | Close the app (cues and settings are saved). |

## Example

```python
import json, socket, re
port, token_file = 35897, "/home/me/.config/djcraft/control-token"
token = open(token_file).read().strip()
f = socket.create_connection(("127.0.0.1", port)).makefile("rw")
def call(i, method, params):
    f.write(json.dumps({"id": i, "token": token, "method": method, "params": params}) + "\n"); f.flush()
    return json.loads(f.readline())
call(1, "engine.execute", {"command": "deck.play", "params": {"deck": "A"}})
call(2, "engine.execute", {"command": "mixer.crossfader.set", "params": {"value": 0.25}})
print(call(3, "session.inspect", {})["result"]["decks"][0]["position_secs"])
```

## Not yet

- Screenshots, synthetic clicks and key presses (`ui.screenshot`, `ui.click`, …) of the suite's
  protocol are not implemented; DjCraft's state dump covers what a script needs to check.
- `djcraft-cli` has no client for a running app yet (`soundcraft-cli app --port` style), and the
  MCP server does not bridge to the app; both work on their own headless session.
