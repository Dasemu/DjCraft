# shellcheck shell=bash
# Shared setup for the packaging scripts. Source it: `. "$(dirname "$0")/../env.sh"`.
# Adapted from storytold/soundcraft packaging/env.sh (MIT OR Apache-2.0).
#
# Exports:
#   ROOT                 workspace root
#   VERSION              [workspace.package] version from Cargo.toml (override: DJCRAFT_VERSION)
#   DIST                 output directory for release artifacts (default: $ROOT/dist/release)
#   DJCRAFT_VERSION      the same as VERSION; compiled into the binaries (djcraft_library::build_info)
#   DJCRAFT_BUILD_SHA    git commit, compiled in and recorded in the macOS Info.plist
#   DJCRAFT_BUILD_DATE   UTC build date, YYYY-MM-DD, compiled in and used as the AppStream release date
#   CARGO_TARGET_DIR     cargo's target dir (default: $ROOT/target)
#
# The release workflow (storytold/craft-common-actions release.yml) sets DJCRAFT_VERSION,
# DJCRAFT_BUILD_DATE and DJCRAFT_BUILD_SHA itself: its export-app-build-env action finds the
# DJCRAFT_ prefix in the VERSION line below.

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
export ROOT

# The version lives in exactly one place: `[workspace.package] version` in the root Cargo.toml.
# (`cargo xtask version` prints the same thing; awk avoids compiling xtask here.)
workspace_version() {
  awk '
    /^\[/ { in_pkg = ($0 == "[workspace.package]") ; next }
    in_pkg && $1 == "version" { gsub(/[" ]/, "", $3); print $3; exit }
  ' "$ROOT/Cargo.toml"
  return
}

VERSION="${DJCRAFT_VERSION:-$(workspace_version)}"
if [[ -z "$VERSION" ]]; then
  echo "error: could not read [workspace.package] version from $ROOT/Cargo.toml" >&2
  exit 1
fi
export VERSION
export DJCRAFT_VERSION="$VERSION"

DIST="${DIST:-$ROOT/dist/release}"
mkdir -p "$DIST"
export DIST

if [[ -z "${DJCRAFT_BUILD_SHA:-}" ]]; then
  DJCRAFT_BUILD_SHA="$(git -C "$ROOT" rev-parse HEAD 2>/dev/null || true)"
fi
export DJCRAFT_BUILD_SHA
export DJCRAFT_BUILD_DATE="${DJCRAFT_BUILD_DATE:-$(date -u +%Y-%m-%d)}"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"

# Emit a GitHub Actions warning (plain stderr outside Actions).
warn() {
  if [[ -n "${GITHUB_ACTIONS:-}" ]]; then echo "::warning::$*"; else echo "warning: $*" >&2; fi
  return
}

# Copy the licence and readme files that exist into a package directory.
copy_docs() {
  local dest="$1" f
  for f in README.md LICENSE-MIT LICENSE-APACHE NOTICE ATTRIBUTION.md; do
    if [[ -f "$ROOT/$f" ]]; then cp "$ROOT/$f" "$dest/"; fi
  done
  return
}
