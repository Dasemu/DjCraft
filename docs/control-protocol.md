# Control protocol

The desktop app can be driven by other programs (scripts, test harnesses, AI agents) through a
control channel that runs the same registered commands as the keyboard, MIDI and the CLI
([automation.md](automation.md)). It is **off by default**.

```sh
djcraft --control 0          # 0 = any free port; or a fixed port such as 7801
```

On start the app prints, on stdout:

```
DJCRAFT_CONTROL_PORT=35897
DJCRAFT_CONTROL_TOKEN_FILE=/home/me/.config/djcraft/control-token
```

The channel listens on `127.0.0.1` only. Every launch writes a fresh 64-hex-digit token to the
token file (readable only by your user on Linux and macOS); every request must carry it.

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
| `engine.execute` (alias `command`) | `{command, params}` | Run a registered command (session commands and the window's `ui.*` / `app.quit`). Never opens a file dialog. |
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
- The control channel is not confined by `--automation-*-root`: commands that take a path read and
  write wherever the app's user can. Do not expose it to an untrusted agent; use
  `djcraft-cli mcp` with roots for that.
