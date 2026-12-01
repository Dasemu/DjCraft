# Building DjCraft

Requirements: Rust **1.85 or newer** (`rustup update stable`).

## Linux

```bash
sudo apt-get install -y libasound2-dev libudev-dev libxkbcommon-dev libwayland-dev libgtk-3-dev   # Debian/Ubuntu
# Fedora: sudo dnf install alsa-lib-devel systemd-devel libxkbcommon-devel wayland-devel gtk3-devel
cargo build --release
```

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
./target/release/djcraft "a.mp3" "b.flac"     # straight into decks A/B
RUST_LOG=debug ./target/release/djcraft        # verbose logging
```

## Development

```bash
cargo test --workspace                          # 60+ headless tests (DSP, analysis, engine, library, MIDI)
cargo clippy --workspace --all-targets
cargo fmt --all
cargo run -p djcraft-midi --example export_default_mapping > my-mapping.toml
```

The `dev` profile compiles dependencies with `opt-level = 3` so debug builds run the DSP in real time.
Release builds use fat LTO and a single codegen unit.

## Headless / CI

When no audio device can be opened, DjCraft starts a silent fallback driver so the whole application
(library, analysis, MIDI, UI) keeps working. CI runs the test suite on Linux, Windows and macOS.
