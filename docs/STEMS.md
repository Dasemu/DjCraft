# Stems

DjCraft can split a playing track into four parts (**vocals**, **drums**, **bass** and **other**) and
let you fade, mute or solo each one independently, for example to play an acapella over another track or
to drop the vocals out for an instrumental transition.

> **What it is.** The separator that ships with DjCraft is a *signal-processing approximation*. It uses
> no trained model. It works well on clearly produced electronic music (a punchy kick, a bass line, pads
> panned wide, a lead vocal in the centre) and less well on dense mixes. Expect some of each instrument
> to land in another stem. The interface below is designed so that a model-based separator can replace it
> later without changing the decks.

## Using it

* Load a track as usual. It plays straight away; the stem strip under the deck controls shows
  *separating NN %* while the stems are computed in the background, then four small faders with **M**
  (mute) and **S** (solo) buttons, and **Acapella** / **Instrumental** toggles. Hover over **≈** for a
  reminder of what the separator is.
* **Acapella** mutes drums, bass and other; **Instrumental** mutes the vocals. Press the same toggle again
  for the full mix, or the other one to switch straight across. Any solo overrides the mutes.
* Double-click a stem fader to put it back to full level. Mutes and solos reset when a new track is loaded;
  fader levels stay.
* Everything works with every transport feature: tempo, key lock, loops, loop roll, slicer, scratch,
  reverse, slip and timecode vinyl.
* In the 4-deck layout the strip appears only when the deck panel has room for it (as the FX row does),
  and abbreviates its labels when narrow.
* MIDI: `stem_gain`, `stem_mute`, `stem_solo`, `stem_acapella`, `stem_instrumental`
  (see [MIDI.md](MIDI.md)).
* Automation (registered commands, also from `djcraft-cli run` and `djcraft-cli mcp`):
  `deck.stem.gain`, `deck.stem.mute`, `deck.stem.solo`, `deck.stem.acapella`,
  `deck.stem.instrumental`, `deck.stem.reset`, `deck.stem.state` and `stems.enable`
  (see [automation.md](automation.md)); `deck.state` includes a `stems` object. Offline sessions
  separate a track as soon as it loads, so scripted mixes are deterministic; headless sessions do
  not use the disk cache, and a session confined to automation roots uses it only when the roots
  include the cache folder.
* Command line: `djcraft-cli stems FILE --out DIR` writes `NAME.vocals.wav`, `NAME.drums.wav`,
  `NAME.bass.wav` and `NAME.other.wav` (32-bit float, the file's sample rate) so you can listen to what
  the separator does. The four files sum back to the input.

Settings → **Stems**: switch separation off (applies to the next load), set the disk cache limit, see how
much the cache uses, and clear it.

## How it works

The separator works on a short-time Fourier transform (85 ms Hann window, 75 % overlap) of the left and
right channels and builds four soft masks per time–frequency bin that always add up to one:

1. **Harmonic / percussive split by median filtering** (FitzGerald, DAFx 2010). A median across time
   (17 frames, ≈ 0.4 s) of the magnitude spectrogram keeps sustained partials; a median across frequency
   (17 bins) keeps broadband transients. Below ~300 Hz partials are too sparse for the frequency median to
   see a kick drum's body, so there energy well above the harmonic median also counts as a transient.
2. **Bass** is the harmonic energy below 150 Hz, fading out by 300 Hz.
3. **Vocals** combine two cues on the harmonic energy between ~150 Hz and 12 kHz:
   * *stability over two time scales* (after Tachibana, Ono and Sagayama, IEEE/ACM TASLP 2014): sung
     melody changes over a second or two, unlike held chords and pads, so harmonic energy that a short
     median keeps but a long (≈ 2 s) median removes counts as voice-like;
   * *centre panning* (after Avendano and Jot, AES 2002): the per-bin similarity of left and right; lead
     vocals are usually in the centre.
4. **Other** is the remaining harmonic energy.
5. **Wiener-style soft masks**: each stem's estimated power divided by the total (Liutkus and Badeau,
   ICASSP 2015), so the stems sum back to the mix.

Long tracks are processed in blocks of 128 frames (≈ 3 s) with enough context on each side for the
medians, several blocks at once on the shared `rayon` pool; finished audio is streamed out in order, so
working memory stays at a few tens of MB however long the track is. The result does not depend on the
block size (tested).

### What to expect

Measured on a synthetic 8 s mix whose parts are known (kick and hi-hat pattern, plucked bass line,
stereo-wide sustained chord, centre-panned vocal-like melody with vibrato; `cargo test -p djcraft-analysis
each_stem_holds_its_source -- --nocapture`):

| Stem | SDR | Share of its own source in it | Main leak |
|------|-----|-------------------------------|-----------|
| Vocals | 7.8 dB | 74 % | 16 % of the voice ends up in *other*, 10 % in *drums* (note onsets) |
| Drums | 6.0 dB | 74 % | 29 % of the kick's low body ends up in *bass* |
| Bass | 5.0 dB | 73 % | 29 % of the bass ends up in *drums* (note attacks) |
| Other | 6.0 dB | 92 % | — |

SDR is the energy of the true part over the energy of the error. Trained neural separators reach roughly
6–9 dB on *real* music benchmarks; this separator's numbers on real music are lower than on the synthetic
mix above, and the hardest cases are vocals that are not centred, centred keys or guitars (they leak into
vocals), sustained 808-style kicks (they leak into bass) and sibilants (they leak into drums). Muting a
stem is therefore a strong cut rather than a clean removal.

Speed (release build): about 16 s of CPU time for a 6:40 track at 44.1 kHz, roughly 25× faster than real
time on one core, spread over all cores by `rayon`. The track plays normally meanwhile, and a track that
was separated before loads its stems from the cache in about a second.

## Engine design

* A `Track` may carry stems (`Track::stems()`), attached once by the background job through a `OnceLock`;
  the audio thread reads it with a single atomic load per block. Stems are freed with their track, on the UI
  thread, through the engine's existing garbage queue: nothing is freed on the audio thread.
* The deck mixes the stems with per-stem gains into the *source* it reads from, before rate conversion,
  so the stems stay locked to the original under every transport feature. Only vocals, drums and bass are
  stored; other is the mix minus those three, so the deck reads
  `g_other·mix + Σ (g_s − g_other)·stem_s`. With every gain at unity the deck reads the original track
  directly, bit for bit (tested under tempo, key lock, loops, reverse and scratch).
* Gains are smoothed per sample (≈ 15 ms); until stems arrive they are held at unity, so stems that arrive
  mid-play, or a mute pressed before they were ready, fade in without a click.
* Commands: `SetStemGain`, `SetStemMute`, `SetStemSolo`, `StemShortcut(Acapella | Instrumental | Reset)`.
  State: `SharedState.decks[d].stems` (available, gain, mute, solo).

## Memory and disk

* **Memory:** three stems in 16-bit block floating point (one scale per 2048 frames), 12 bytes per stereo
  frame, i.e. 1.5× the decoded track: about **33 MB per minute at 44.1 kHz, 35 MB at 48 kHz**, per loaded
  deck (a 6-minute track: ≈ 200 MB on top of its 138 MB). Separation needs a few tens of MB extra while it
  runs. Switch stems off in Settings if memory is tight.
* **Disk cache:** `<data folder>/stems/`, one file per track and engine sample rate, the same size as in
  memory. Keyed by a 128-bit FNV-1a hash of the file's bytes, the separator id and version, and the sample
  rate, so a file is separated once even if it moves, and is separated again when the separator changes.
  The cache is trimmed to its limit (default 4 GiB, about 20 six-minute tracks) by deleting the least
  recently used files. Files that do not match the expected layout exactly are ignored and deleted.

## Plugging in a model-based separator

Implement `djcraft_analysis::stems::StemSeparator`:

```rust
pub trait StemSeparator: Send + Sync {
    fn id(&self) -> &'static str;          // cache key, e.g. "model-x"
    fn version(&self) -> u32;              // bump when the output changes
    fn description(&self) -> &'static str; // shown to the user: say what it is
    fn separate(&self, audio: &[f32], sample_rate: u32,
                control: &SeparationControl, sink: &mut dyn StemSink) -> Result<(), StemError>;
}
```

* Stream the four stems (interleaved stereo, indexed by `Stem::index`) into the sink in order, in chunks;
  a model that works on fixed windows can process overlapping windows and cross-fade them, as the DSP
  backend does with its blocks.
* Keep `vocals + drums + bass + other == input` (a model whose outputs do not sum exactly can put the
  residual into *other*).
* Check `control.is_cancelled()` between windows and report progress with `control.set_progress`.
* Choose it in `crates/session/src/stems.rs` (`separator()`) and in `apps/djcraft-cli/src/stems.rs`. The
  cache key changes with the id, so old DSP stems are not reused. Model weights must meet the suite's
  clean-room and licence rules (`AGENTS.md`), and inference must stay in pure Rust (for example the
  `candle` stack craft-libs' `craft-ai` already uses for local text models).
