# Contributing to DjCraft

Thanks for helping build an open DJ platform. DjCraft follows the shared rules of the ArtCraft
Crafting Apps: read [`AGENTS.md`](../AGENTS.md) first. Its top block is the same in every Craft
repository; the `## This repository` section describes DjCraft.

## Workflow

1. Fork and branch from `development` as `feat/<topic>` or `fix/<topic>`, and open the pull request
   against `development`. `main` holds releases (hotfixes branch from it as `hotfix/<topic>`); both
   branches change only through pull requests.
2. `cargo xtask ci` must pass. It runs what the pull-request gate runs on Linux, Windows and macOS:
   `cargo fmt --check`, `cargo clippy -D warnings`, the tests, and the `assets`, `layers` and
   `licences` checks.
3. Open a pull request with a short description of what the user gains, what changed and what you
   ran. Small, focused pull requests merge faster. CI changes go in their own pull request.

## Real-time rules (`djcraft-dsp` and `djcraft-engine`)

The audio callback must never block, allocate or panic. Inside anything reachable from
`Engine::process`:

- no `Vec::push`, `Box::new`, `String` formatting or `Arc::new`
- no `Mutex`, channels that can block, file or network I/O, logging
- no `Arc` drops of large buffers (hand them back through the garbage queue)
- parameter changes go through `Command`s; the UI reads state through atomics in `SharedState`

Add a unit test for every DSP block (they run headless; see the existing tests for synthetic
signals).

## Never crash

Non-test code does not panic: no `unwrap()`, `expect()`, `panic!`, `unreachable!` or `todo!`. The compiler enforces it: `clippy::unwrap_used`, `expect_used`, `panic`, `unimplemented`,
`todo` and `unreachable` are `deny` through a `#![deny(...)]` line at the top of every crate root
(copy it into a new crate); `clippy.toml` exempts test code. Fix the code, do not `allow` the lint.
Files, tags, playlists, mappings and MIDI data are hostile input: check bounds, use checked
arithmetic for sizes read from a file, and cap allocations sized by input. Return an error the user
can act on.

## Licences and clean room

- DjCraft is `MIT OR Apache-2.0`. A dependency's licence must be on the suite allowlist
  (`cargo xtask licences` checks it): no GPL, LGPL or AGPL code, including C libraries a `-sys`
  crate bundles.
- Do not copy code, assets or wording from other DJ products, and do not read GPL, LGPL or AGPL
  source to learn how something is done. Work from public specifications and observed behaviour.
- Every committed asset gets a row in [`ATTRIBUTION.md`](../ATTRIBUTION.md) in the same change.
  No audio files are committed: synthesise test signals.

## Code style

- `unsafe` is forbidden for the whole workspace.
- Document public items.
- A new crate is registered in `LAYERS` in `xtask/src/main.rs`; only the desktop app may depend on
  egui, eframe, winit or rfd.

## Adding a controller mapping

Create a TOML file following `assets/mappings/generic-2deck.toml` (see `docs/MIDI.md`) and put it in
`assets/mappings/<vendor>-<model>.toml`, with a row in `ATTRIBUTION.md`. Mappings made with MIDI
learn can be exported from the MIDI window.
