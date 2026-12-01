# Contributing to DjCraft

Thanks for helping build an open DJ platform. A few ground rules keep the project fast and stable.

## Workflow

1. Fork and branch from `main`.
2. `cargo fmt --all`, `cargo clippy --workspace --all-targets` and `cargo test --workspace` must pass
   (CI runs them on Linux, Windows and macOS with `-D warnings`).
3. Open a pull request with a short description of *what* and *why*. Small, focused PRs merge faster.

## Real-time rules (crates `djcraft-dsp` and `djcraft-engine`)

The audio callback must never block or allocate. Inside anything reachable from `Engine::process`:

- no `Vec::push` / `Box::new` / `String` formatting / `Arc::new`
- no `Mutex`, channels that can block, file or network I/O, logging
- no `Arc` drops of large buffers (hand them back through the garbage queue)
- parameter changes go through `Command`s; UI reads state through atomics in `SharedState`

Add a unit test for every DSP block (they run headless, see existing tests for synthetic signals).

## Code style

- `#![forbid(unsafe_code)]` in every crate; keep it that way.
- Document public items (`#![warn(missing_docs)]`).
- Prefer plain `f32` interleaved stereo buffers over abstractions in the hot path.

## Adding a controller mapping

Create a TOML file following `assets/mappings/generic-2deck.toml` (see `docs/MIDI.md`) and put it in
`assets/mappings/<vendor>-<model>.toml`. Mappings made with MIDI learn can be exported from the MIDI window.
