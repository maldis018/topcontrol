#!/usr/bin/env bash
# Build Top Control.app (macOS only): the topcontrol binary plus Info.plist
# and AppIcon.icns, signed. macOS takes the Dock icon, the menu bar
# name and the bundle ID from the bundle, so a bare binary run from a
# terminal shows a generic icon and the name "topcontrol".
#
# Usage: packaging/macos/make-app.sh [--debug] [--no-build]
#   --debug     use target/debug instead of target/release
#   --no-build  bundle the existing binary without running cargo
# The bundle lands in <target dir>/<profile>/Top Control.app. Open it with
# `open "target/release/Top Control.app"`, or copy it to /Applications.
#
# Signing: with TOPCONTROL_SIGN_IDENTITY set to a Developer ID Application
# identity in the keychain (its name or SHA-1, as `security find-identity -v
# -p codesigning` prints it), the bundle is signed with it, the hardened
# runtime and a secure timestamp, as notarization requires (see
# notarize.sh). Without it the bundle is ad-hoc signed, for local builds.
set -euo pipefail

if [[ "$(uname -s)" != Darwin ]]; then
  echo "make-app.sh: macOS only" >&2
  exit 1
fi

profile=release
build=1
for arg in "$@"; do
  case "$arg" in
    --debug) profile=debug ;;
    --no-build) build=0 ;;
    *) echo "usage: $0 [--debug] [--no-build]" >&2; exit 2 ;;
  esac
done

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/../.." && pwd)"
cd "$root"

if [[ $build == 1 ]]; then
  if [[ $profile == release ]]; then
    cargo build --release --locked -p topcontrol
  else
    cargo build --locked -p topcontrol
  fi
fi

# Version and target directory (honors CARGO_TARGET_DIR and build.target-dir).
meta="$(cargo metadata --no-deps --format-version 1 --locked)"
version="$(printf '%s' "$meta" |
  python3 -c 'import json,sys; print(next(p["version"] for p in json.load(sys.stdin)["packages"] if p["name"] == "topcontrol"))')"
target="$(printf '%s' "$meta" | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')"

app="$target/$profile/Top Control.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$target/$profile/topcontrol" "$app/Contents/MacOS/topcontrol"
cp "$here/AppIcon.icns" "$app/Contents/Resources/AppIcon.icns"
sed "s/@VERSION@/$version/g" "$here/Info.plist" >"$app/Contents/Info.plist"
printf 'APPL????' >"$app/Contents/PkgInfo"
plutil -lint "$app/Contents/Info.plist" >/dev/null

if [[ -n "${TOPCONTROL_SIGN_IDENTITY:-}" ]]; then
  # Developer ID: a stable identity (permissions survive updates) that
  # Gatekeeper accepts once the bundle is notarized. The hardened runtime
  # needs no exceptions: the app has no JIT and loads no plug-ins.
  codesign --force --options runtime --timestamp --sign "$TOPCONTROL_SIGN_IDENTITY" "$app"
else
  # Ad-hoc signature: Apple silicon needs every bundle signed. It is not a
  # Developer ID and can't be notarized; its identity is this build's code
  # hash, so macOS may ask again for permissions (such as Input Monitoring)
  # after each rebuild.
  codesign --force --sign - --timestamp=none "$app"
fi
codesign --verify --strict "$app"

echo "built $app ($version)"
