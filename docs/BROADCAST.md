# Live streaming (Icecast / Shoutcast)

DjCraft can stream the master output live to an internet radio server. The stream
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
   * Server type: **Icecast 2**
   * Host / port: `localhost` / `8000` (or your server's address)
   * Mount point: `/live` (listeners will use `http://host:8000/live`)
   * User: `source`, Password: the source password
4. Click **((•)) LIVE** in the top bar (next to REC). Open
   `http://localhost:8000/live` in a player (VLC, a browser, …) to listen.

## Settings

| Setting | Meaning |
|---------|---------|
| Server type | **Icecast 2** (HTTP `PUT`; falls back to the older `SOURCE` method automatically for pre-2.4 servers) or **Shoutcast v1 (ICY)** (see limitations). |
| Host / port | Server address. For Shoutcast enter the *listener* port; the source connection goes to port + 1, as Shoutcast v1 expects. |
| Mount point | Icecast mount, e.g. `/live`. |
| User / Password | Icecast source credentials (user is normally `source`). Shoutcast only uses the password. |
| Stream name, description, genre, web site | Shown by players and directory listings. |
| List in public directories | Sets `Ice-Public` / `icy-pub` so the server may announce the stream to directories (yp). |
| Format | Ogg Vorbis, 128 / 192 / 256 / 320 kbit/s (average bitrate), stereo. |
| Send "now playing" | Sends the artist and title of the deck that is on air (see below). |

Settings are stored in DjCraft's `config.toml` (see Settings → About for its path), **including the
password in plain text**; protect that file accordingly. The password is never written to the log.
Settings are locked while you are live; disconnect to change them.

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
  and shows an error; "mount point in use" keeps retrying (the previous source may still be
  timing out on the server).
* **Short network stalls** are absorbed by a buffer of about 10 seconds of encoded audio.
  If the network stays slower than the stream, audio is dropped *before* encoding, so the
  stream stays valid for listeners; the tooltip shows how much was dropped.
* The audio thread never waits for the network: the master is copied into a lock-free ring
  and samples are dropped (and counted) only if the streaming thread falls ~10 s behind.
* Each (re)connection starts a fresh, self-contained Ogg stream. Audio that arrived while
  disconnected is not sent later; the stream stays close to real time.

## "Now playing" metadata

The on-air deck is the one that is playing, has its channel fader up and is not cut by the
crossfader (thru decks always count). During a blend the title stays with the current deck until
the incoming one is clearly louder (twice as loud) or the current deck stops, so the title does
not flicker. The title is taken from the track's tags ("Artist - Title"), falling back to the file
name.

* **Icecast + Ogg Vorbis:** metadata travels inside the stream. On a track change DjCraft ends the
  current Ogg logical stream and starts a new one whose comment header carries the title, which
  Icecast and players display (Icecast's admin `updinfo` request does not apply to Ogg mounts).
* **Shoutcast (ICY):** additionally sent via `GET /admin.cgi?mode=updinfo&song=…`.

The text is percent-encoded and sent only when it changes.

## Limitations

* **No MP3 / AAC.** All MP3 encoders usable from Rust are GPL/LGPL licensed (or, for AAC,
  patent-encumbered), which DjCraft's licence policy does not allow. Ogg Vorbis
  (BSD-licensed, pure-Rust encoder) is the only format. Icecast and all modern players support it.
* **Shoutcast servers only accept MP3/AAC**, so the Shoutcast v1 (ICY) mode only works with
  servers that accept Ogg over that protocol, such as an Icecast `<shoutcast-mount>`. For a real
  Shoutcast DNAS use an Icecast relay. Settings show a warning when this mode is selected.
* **No TLS (HTTPS) source connections.** The source connection is plain TCP, like most Icecast
  setups. Use a VPN/SSH tunnel or a local relay if the link to the server must be encrypted.
* Engine rates of 88.2 / 96 kHz are resampled to 44.1 / 48 kHz for the stream.
* Changing the audio device while live briefly disconnects and reconnects the stream.
