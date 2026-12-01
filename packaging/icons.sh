#!/usr/bin/env bash
# Regenerate every packaged app icon from assets/icon.svg (the original artwork, also shown in the
# README) into assets/app-icon/:
#
#   hicolor/<N>x<N>/apps/ai.storyteller.djcraft.png   Linux icon theme, 16 to 512 px
#   hicolor/scalable/apps/ai.storyteller.djcraft.svg  Linux icon theme, scalable (a copy of the SVG)
#   djcraft.ico                                       Windows (installer, shortcuts, Add/Remove)
#   djcraft.icns                                      macOS app bundle, on Apple's icon grid
#
# Needs rsvg-convert (librsvg2-bin) or resvg to render, and cargo for `cargo xtask ico|icns`, which
# packs the PNGs on any OS. The outputs are committed, so builds and packaging never need these
# tools. Adapted from storytold/soundcraft packaging/icons.sh (MIT OR Apache-2.0).
#
#   packaging/icons.sh
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SVG="$ROOT/assets/icon.svg"
DIR="$ROOT/assets/app-icon"
ID="ai.storyteller.djcraft"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

if command -v resvg >/dev/null; then
  render() { resvg -w "$2" -h "$2" "$1" "$3" </dev/null; }
elif command -v rsvg-convert >/dev/null; then
  render() { rsvg-convert -w "$2" -h "$2" -o "$3" "$1"; }
else
  echo "error: neither resvg nor rsvg-convert found (cargo install resvg, or apt install librsvg2-bin)" >&2
  exit 1
fi

# The artwork is a full-bleed 256 tile (rx=48). Windows and Linux use it as is. macOS icons sit on
# Apple's grid: an 824/1024 body with a transparent margin, so widen the viewBox to 256*1024/824.
MAC="$TMP/mac.svg"
sed 's/viewBox="0 0 256 256"/viewBox="-31.068 -31.068 318.136 318.136"/' "$SVG" >"$MAC"
grep -q 'viewBox="-31.068' "$MAC" || { echo "error: expected viewBox=\"0 0 256 256\" in $SVG" >&2; exit 1; }

xtask() { (cd "$ROOT" && cargo run -q -p xtask -- "$@"); }

# Linux hicolor theme.
for s in 16 24 32 48 64 128 256 512; do
  mkdir -p "$DIR/hicolor/${s}x${s}/apps"
  render "$SVG" "$s" "$DIR/hicolor/${s}x${s}/apps/$ID.png"
done
mkdir -p "$DIR/hicolor/scalable/apps"
cp "$SVG" "$DIR/hicolor/scalable/apps/$ID.svg"

# Windows .ico.
ICO_PNGS=()
for s in 16 20 24 32 40 48 64 128 256; do
  render "$SVG" "$s" "$TMP/ico-$s.png"
  ICO_PNGS+=("$TMP/ico-$s.png")
done
xtask ico "$DIR/djcraft.ico" "${ICO_PNGS[@]}"

# macOS .icns.
ICNS_PNGS=()
for s in 16 32 64 128 256 512 1024; do
  render "$MAC" "$s" "$TMP/icns-$s.png"
  ICNS_PNGS+=("$TMP/icns-$s.png")
done
xtask icns "$DIR/djcraft.icns" "${ICNS_PNGS[@]}"

echo "icons written to $DIR"
