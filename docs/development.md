# Building and developing DjCraft

Requirements: Rust **1.95 or newer** (`rustup update stable`).

## Linux

```bash
sudo apt-get install -y libasound2-dev libudev-dev libxkbcommon-dev libwayland-dev libgtk-3-dev   # Debian/Ubuntu
# Fedora: sudo dnf install alsa-lib-devel systemd-devel libxkbcommon-devel wayland-devel gtk3-devel
cargo build --release
```

The binaries are `target/release/djcraft` (desktop app) and `target/release/djcraft-cli`.

Audio uses ALSA directly (PipeWire and PulseAudio expose ALSA devices). For the lowest latency use the
hardware device (`hw:…`) in Settings → Audio and a 128–256 sample buffer.

## Windows

```powershell
cargo build --release
```

Uses WASAPI. Shared mode works out of the box; for the best latency pick your interface's ASIO-less
WASAPI device and a 256 sample buffer. 4-channel DJ controllers expose their headphone output as
channels 3/4 of the same device.

## macOS

```bash
cargo build --release
```

Uses CoreAudio. Create an *Aggregate Device* in Audio MIDI Setup if you want master and headphones on two
separate interfaces.

## Running

```bash
./target/release/djcraft
./target/release/djcraft --add-folder ~/Music
./target/release/djcraft-cli scan ~/Music       # the same library, without the window
./target/release/djcraft "a.mp3" "b.flac"     # straight into decks A/B
RUST_LOG=debug ./target/release/djcraft        # verbose logging
```

## Development

```bash
cargo xtask ci                                  # everything the pull-request gate runs
cargo test --workspace                          # headless tests (DSP, analysis, engine, library, MIDI, CLI)
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
cargo xtask layers                              # crate layering (UI toolkit only in the app)
cargo xtask assets                              # every asset has a row in ATTRIBUTION.md
cargo xtask licences                            # every dependency's licence is on the suite allowlist
cargo run -p djcraft-midi --example export_default_mapping > my-mapping.toml
cargo run -p djcraft-cli -- analyze --json track.flac
```

The `dev` profile compiles dependencies with `opt-level = 3` so debug builds run the DSP in real time.
Release builds use fat LTO and a single codegen unit.

## Headless / CI

When no audio device can be opened, DjCraft starts a silent fallback driver so the whole application
(library, analysis, MIDI, UI) keeps working. CI runs `cargo xtask ci` on Linux, Windows and macOS through the shared gate workflow of
[craft-common-actions](https://github.com/storytold/craft-common-actions).

## Folders

Settings and the library database live in the per-user folders `djcraft-cli paths` prints.
`DJCRAFT_CONFIG_DIR` and `DJCRAFT_DATA_DIR` move them (tests and portable installs use this).
