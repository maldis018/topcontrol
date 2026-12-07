#!/usr/bin/env bash
#
# install-gui.sh: build the Top Control desktop app (topcontrol) in release
# mode and install it for the current user: binary to ~/.local/bin, the
# desktop entry and icon under ~/.local/share. Wayland compositors take the
# window and taskbar icon from the desktop entry. Re-run to upgrade. No root
# needed.
#
# Disclaimer: provided as-is, without warranty of any kind.
#
# Last modified: 2026-12-06 [2026-12-06]
# Written for: Linux, bash. Tested on Fedora (Bazzite, KDE Plasma).

set -o errexit  # abort on nonzero exitstatus
set -o nounset  # abort on unbound variable
set -o pipefail # don't hide errors within pipes

readonly REPO_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
readonly APP_ID="dev.aldis.topcontrol"
readonly BIN_DIR="${HOME}/.local/bin"
readonly DATA_DIR="${XDG_DATA_HOME:-${HOME}/.local/share}"
readonly DESKTOP_DIR="${DATA_DIR}/applications"
readonly ICON_ROOT="${DATA_DIR}/icons/hicolor"
readonly ICON_DIR="${ICON_ROOT}/scalable/apps"
readonly PNG_SIZES=(16 22 24 32 48 64 128 256)

# ---------------------------------------------------------------------------
# refresh_kde
#   a) Rebuilds KDE's desktop-entry cache and tells running KDE apps to
#      reload icons, so the new entry and icon show without a re-login.
#   b) Input: none.
#   c) Output: a warning on stderr if the cache rebuild fails.
#   d) Called by: main.
# ---------------------------------------------------------------------------
function refresh_kde() {
  if command -v kbuildsycoca6 >/dev/null 2>&1; then
    if ! kbuildsycoca6 --noincremental >/dev/null 2>&1; then
      printf 'warning: kbuildsycoca6 failed; log out and back in to see the icon\n' >&2
    fi
  fi
  if command -v dbus-send >/dev/null 2>&1; then
    dbus-send --session --type=signal /KIconLoader \
      org.kde.KIconLoader.iconChanged int32:0 || true
  fi
}

# ---------------------------------------------------------------------------
# main
#   a) Builds the release binary and installs binary, desktop entry, icon.
#   b) Input: none.
#   c) Output: progress on stdout; files under ~/.local.
#   d) Called by: script body.
# ---------------------------------------------------------------------------
function main() {
  cargo build --release --manifest-path "${REPO_DIR}/Cargo.toml" --bin topcontrol
  mkdir -p -- "${BIN_DIR}" "${DESKTOP_DIR}" "${ICON_DIR}"
  install -m 0755 -- "${REPO_DIR}/target/release/topcontrol" "${BIN_DIR}/topcontrol"
  # Full path in Exec: the desktop's launcher may not have ~/.local/bin on
  # its PATH.
  sed -e "s|^Exec=topcontrol|Exec=${BIN_DIR}/topcontrol|" \
    -- "${REPO_DIR}/packaging/linux/${APP_ID}.desktop" \
    >"${DESKTOP_DIR}/${APP_ID}.desktop"
  chmod 0644 -- "${DESKTOP_DIR}/${APP_ID}.desktop"
  install -m 0644 -- "${REPO_DIR}/assets/icon.svg" \
    "${ICON_DIR}/${APP_ID}.svg"
  # PNGs too: some menus and panels only look for fixed-size icons.
  local size
  for size in "${PNG_SIZES[@]}"; do
    install -D -m 0644 -- "${REPO_DIR}/packaging/linux/icons/${size}.png" \
      "${ICON_ROOT}/${size}x${size}/apps/${APP_ID}.png"
  done
  # The binary was called e50-gui before the rename.
  if [[ -e "${BIN_DIR}/e50-gui" ]]; then
    rm -f -- "${BIN_DIR}/e50-gui"
    printf 'removed old %s\n' "${BIN_DIR}/e50-gui"
  fi
  refresh_kde
  printf 'installed %s\n' "${BIN_DIR}/topcontrol" \
    "${DESKTOP_DIR}/${APP_ID}.desktop" "${ICON_DIR}/${APP_ID}.svg"
}

main "$@"
