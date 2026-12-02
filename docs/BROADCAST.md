# Live streaming (Icecast)

DjCraft can stream the master output live to an Icecast internet radio server. The stream
is exactly what you hear on the master (after master FX and the limiter), and runs
independently of recording: you can record and broadcast at the same time.

## Quick start with Icecast

1. Install Icecast 2.4 or newer (Linux: `apt install icecast2`; Windows/macOS:
   installers from icecast.org) and set a source password in `icecast.xml`:

   ```xml
   <authentication>
       <source-password>change-me</source-password>
       ...
   </authentication>
   ```

2. Start Icecast (it listens on port 8000 by default).
3. In DjCraft open **Settings**, expand **Broadcast** and fill in:
   * Host / port: `localhost` / `8000` (or your server's address)
   * Mount point: `/live` (listeners will use `http://host:8000/live`)
   * User: `source`, Password: the source password
4. Click **((•)) LIVE** in the top bar (next to REC). Open
   `http://localhost:8000/live` in a player (VLC, a browser, …) to listen.

Without the window (`djcraft-cli run` / `mcp`, or the app's control channel):

```text
broadcast.configure {"host": "radio.example.org", "port": 8000, "mount": "/live", "password": "…", "format": "opus", "bitrate": 128}
broadcast.toggle    {"on": true}
broadcast.status    {}
broadcast.now_playing {"text": "Artist - Title"}
broadcast.toggle    {"on": false}
```

`broadcast.status` (and `engine.broadcast` in `session.state`) reports the state, uptime, bytes
sent, buffered data, dropped audio, reconnects, the request method the server took, the last error
and the settings; the password only as whether one is set. See [automation.md](automation.md).

## Settings

| Setting | Meaning |
|---------|---------|
| Host / port | Server address: the host name only (no `http://`, no path). |
| TLS (https) | Connect with TLS, for servers whose mount is reachable as `https://`. The server's certificate must chain to a public root certificate (the Mozilla root store built into DjCraft); self-signed certificates are refused. |
| Mount point | Icecast mount, e.g. `/live`: letters, digits and `- . _ ~ /`. |
| User / Password | Icecast source credentials (user is normally `source`). |
| Stream name, description, genre, web site | Shown by players and directory listings (`ice-name`, `ice-description`, `ice-genre`, `ice-url`). |
| List in public directories | Sets `ice-public` so the server may announce the stream to directories. |
| Format | **Ogg Vorbis** 128 / 192 / 256 / 320 kbit/s (average; Vorbis is variable), **Ogg Opus** 64 – 256 kbit/s, or **MP3** 128 – 320 kbit/s (constant). Stereo. |
| Send "now playing" | Sends the artist and title of the deck that is on air (see below). |

Settings are stored in DjCraft's `config.toml` (see Settings → About for its path), **including the
password in plain text**; protect that file accordingly. The password is never written to the log
or returned by automation. Settings are locked while you are live; disconnect to change them.
Settings that would break a request (line breaks in a field, a URL in the host field, spaces in the
mount point, a missing password) are reported under the settings and refused when going live.

## The LIVE button

| Colour | State |
|--------|-------|
| grey | off |
| yellow | connecting / reconnecting |
| green (with uptime) | live |
| red | stopped with an error (e.g. wrong password); hover for the message, click to reset |

Hover the button for details: uptime, configured and actual bitrate, bytes sent, buffered
data, dropped audio, reconnect count, the last "now playing" text and the last error.

The MIDI action `broadcast` (alias `live`) toggles the same button; see [MIDI.md](MIDI.md).

## Reliability

* **Reconnects automatically** when the connection drops or the server is unreachable,
  waiting 1, 2, 4, … seconds between attempts (at most 30 s). A wrong password stops retrying
  and shows an error; "mount point in use" (HTTP 403) keeps retrying (the previous source may still
  be timing out on the server).
* **Short network stalls** are absorbed by a buffer of about 10 seconds of encoded audio.
  If the network stays slower than the stream, audio is dropped *before* encoding, so the
  stream stays valid for listeners; the tooltip shows how much was dropped. A server that takes no
  data for 15 seconds counts as gone and is reconnected.
* The audio thread never waits for the network: the master is copied into a lock-free ring
  and samples are dropped (and counted) only if the streaming thread falls ~10 s behind.
* Each (re)connection starts a fresh, self-contained stream. Audio that arrived while
  disconnected is not sent later; the stream stays close to real time.
* Every network call has a timeout (4 s to connect, 6 s for the server's answer), replies are read
  up to 16 KiB, and a reply that is not HTTP counts as a failed attempt.

## "Now playing" metadata

The on-air deck is the one that is playing, has its channel fader up and is not cut by the
crossfader (thru decks always count). During a blend the title stays with the current deck until
the incoming one is clearly louder (twice as loud) or the current deck stops, so the title does
not flicker. The title is taken from the track's tags ("Artist - Title"), falling back to the file
name. `broadcast.now_playing` sets a title by hand instead, until it is cleared.

* **Ogg Vorbis and Ogg Opus:** metadata travels inside the stream. On a title change DjCraft ends
  the current Ogg logical stream and starts a new one whose comment header carries the title
  (`TITLE=`), which Icecast and players display.
* **MP3:** sent with Icecast's admin request
  `GET /admin/metadata?mount=…&mode=updinfo&song=…` using the source credentials. A failure is
  shown in the tooltip ("Metadata error") and does not interrupt the stream.

The text is percent-encoded and sent only when it changes.

## How it connects

DjCraft opens the stream the way Icecast 2.4 documents for source clients: an HTTP `PUT` to the
mount point with Basic credentials, the stream's `Content-Type` (`application/ogg` or
`audio/mpeg`), the `ice-*` headers and `Expect: 100-continue`. A server that does not know `PUT`
(older than 2.4) gets the legacy `SOURCE` request instead, and DjCraft keeps using it for that
server; the tooltip and `broadcast.status` show which one was accepted.

Encoders: Ogg Vorbis, Ogg Opus and MP3 come from the ArtCraft suite's shared audio library
(`craft-audio`, pure Rust). Measured on one core of a shared build machine with 20 s of synthetic
music, they run at about 200× (Vorbis), 200× (Opus) and 9× (MP3) real time
(`cargo run --release -p djcraft-broadcast --example encoder_speed`).

## Limitations

* **No Shoutcast (ICY) protocol.** DjCraft speaks the Icecast source protocol only. To feed a
  Shoutcast server, stream to an Icecast server and relay from there.
* **No AAC.** The suite's applications do not ship an AAC encoder; use Opus for a modern
  low-bit-rate codec or MP3 for the widest player support.
* **TLS certificates** must chain to a public root; there is no option to trust a self-signed
  server certificate. Use a public certificate (for example from Let's Encrypt) on the server.
* Engine rates of 88.2 / 96 kHz are converted to 44.1 / 48 kHz for Vorbis and MP3; Opus always
  runs at 48 kHz.
* Changing the audio device while live briefly disconnects and reconnects the stream.
