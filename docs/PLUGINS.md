# Effect plugins (CLAP)

DjCraft can load third-party **CLAP effect plugins** into a deck's three effect slots and into the
three master effect slots, next to the built-in effects.

## Supported

| Format | Status |
|---|---|
| CLAP effects (`audio-effect`), mono or stereo main ports | Supported |
| CLAP instruments, note effects, plugins with more than 2 channels on their main ports | Rejected with a message |
| VST3, LV2, AU | Not supported yet |
| Plugin windows (`clap.gui`) | Not shown: parameters are edited generically in the slot |

Extra input ports (side-chains) are fed silence and extra output ports are ignored. At most 8
ports of 8 channels each per direction are accepted.

## Using a plugin

1. Install the plugin in a standard CLAP folder (below) or add its folder in
   **Settings → Plugins (CLAP) → Add folder…**.
2. Open a deck's effect slot selector: below the built-in effects it lists the CLAP effects found.
   Pick one. Choosing a built-in effect again removes the plugin.
3. Turn the slot **ON**. **Mix** is the dry/wet balance, as for the built-in effects. The first two
   parameters are knobs; **More** lists every parameter (read-only ones show their value) and the
   plugin's latency.
4. The master chain is in **Settings → Plugins (CLAP) → Master effects**.

Without the window, the `fx.plugin.*` commands (`docs/automation.md`) do the same: scan, list, load,
unload, set a parameter, retry and inspect a slot, from `djcraft-cli run`, the MCP server or the
control channel. A confined automation session loads plugins only from inside its read roots and
does not scan the standard folders outside them; headless sessions keep no scan cache.

Slot assignments and each plugin's state (`clap.state`, or its parameter values when it has no
state) are saved in the app config when DjCraft exits and restored at the next start, and after an
audio device change (plugins are re-created at the new sample rate).

## Search paths

The standard CLAP locations, then every folder in the `CLAP_PATH` environment variable, then the
folders you add in Settings:

| OS | Folders |
|---|---|
| Linux | `~/.clap`, `/usr/lib/clap`, `/usr/local/lib/clap` |
| macOS | `~/Library/Audio/Plug-Ins/CLAP`, `/Library/Audio/Plug-Ins/CLAP` (`.clap` bundles: `Contents/MacOS/<name>`) |
| Windows | `%COMMONPROGRAMFILES%\CLAP`, `%LOCALAPPDATA%\Programs\Common\CLAP` |

Folders are searched recursively (8 levels).

## Scanning and the scan cache

Scanning loads each plugin library to read its descriptors. The result is cached in
`clap-scan-cache.json` in DjCraft's data folder, keyed by each binary's size and modification time,
so unchanged plugins are not loaded again at startup. Before a library is loaded the cache records
it; if DjCraft dies while scanning it, the next start lists that plugin as failed instead of loading
it again. **Rescan** loads every plugin again, including those that failed. Settings lists the
plugins found and, with the reason, those that could not be used.

## How plugins run

* Plugins are created, given their state and activated on the UI (main) thread, at the engine's
  sample rate and a maximum block of 4096 frames, then moved into the audio engine. They leave it
  through a queue and are deactivated and destroyed on the UI thread, never on the audio thread.
* Parameter changes travel to the audio thread through the engine's lock-free command queue and
  reach the plugin as events at the start of the next block. Processing does not allocate or lock
  on DjCraft's side; plugin log messages sent from the audio thread are dropped.
* The host offers `clap.log`, `clap.thread-check`, `clap.params`, `clap.state` and `clap.latency`.
* Tempo-synced plugins get the deck's transport: tempo (BPM), the beat position on the deck's beat
  grid (4/4) and whether the deck is playing. Master-chain plugins follow the sync master deck (or
  the first playing deck with a grid). Without a beat grid no tempo is sent.
* A plugin asking to be restarted (`request_restart`) is re-created with its state.

## Safety net and limitations

* A plugin that reports a processing error is **bypassed** (the slot passes the dry signal) and the
  slot shows **Plugin failed: bypassed**; **Retry** runs it again.
* A block with NaN or infinite samples is replaced by silence and the slot shows **Bad output
  silenced**. Other output is clamped to ±8 (+18 dBFS) and denormals are flushed to zero.
* A plugin that cannot be loaded (missing, wrong layout, refused activation) leaves its slot
  disabled and shows **Plugin failed** with the reason on hover.
* **Plugins run inside DjCraft's process.** A plugin that crashes (segfault, abort) or hangs takes
  DjCraft with it; no in-process host can prevent that. Hosting plugins in a separate process is
  future work.
* **Latency** is reported (in **More**) but not compensated: a plugin with latency delays its deck
  against the others. Keep latency-free plugins on decks you beat-match.
* No plugin windows, presets browser or MIDI to plugins.

## Troubleshooting

* *The plugin is not listed*: check that the `.clap` is in one of the folders above, then press
  **Rescan**. Instruments are listed in Settings as "not an effect".
* *It is listed under "could not be used"*: the reason is shown next to it (not a CLAP binary,
  missing system library, wrong architecture, crashed a previous scan…).
* *The slot shows "Plugin failed"*: hover it for the reason. Plugins with surround or instrument
  layouts are rejected.
* *DjCraft crashes when a plugin is used*: remove the slot assignment from `config.toml`
  (`[[plugins.slots]]`) or move the plugin out of the plugin folders.
