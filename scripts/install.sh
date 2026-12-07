#!/usr/bin/env bash
#
# install.sh: build topctl in release mode and install it for the current
# user: binary to ~/.local/bin, bash completion and man page under
# ~/.local/share. Re-run to upgrade. No root needed.
#
# Disclaimer: provided as-is, without warranty of any kind.
#
# Last modified: 2026-12-06 [2026-12-05]
# Written for: Linux, bash. Tested on Fedora.

set -o errexit  # abort on nonzero exitstatus
set -o nounset  # abort on unbound variable
set -o pipefail # don't hide errors within pipes

readonly REPO_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
readonly BIN_DIR="${HOME}/.local/bin"
readonly COMPLETION_DIR="${HOME}/.local/share/bash-completion/completions"
readonly MAN_DIR="${HOME}/.local/share/man/man1"

# ---------------------------------------------------------------------------
# remove_old_name
#   a) Removes the files an earlier version installed under the CLI's old
#      name, e50ctl, so the old binary doesn't linger on PATH.
#   b) Input: none.
#   c) Output: one line per removed file.
#   d) Called by: main.
# ---------------------------------------------------------------------------
function remove_old_name() {
  local old
  for old in "${BIN_DIR}/e50ctl" "${COMPLETION_DIR}/e50ctl" "${MAN_DIR}/e50ctl.1"; do
    if [[ -e "${old}" ]]; then
      rm -f -- "${old}"
      printf 'removed old %s\n' "${old}"
    fi
  done
}

# ---------------------------------------------------------------------------
# main
#   a) Builds the release binary and installs binary, completion, man page.
#   b) Input: none.
#   c) Output: progress on stdout; files under ~/.local.
#   d) Called by: script body.
# ---------------------------------------------------------------------------
function main() {
  cargo build --release --manifest-path "${REPO_DIR}/Cargo.toml" --bin topctl
  local binary="${REPO_DIR}/target/release/topctl"
  mkdir -p -- "${BIN_DIR}" "${COMPLETION_DIR}" "${MAN_DIR}"
  install -m 0755 -- "${binary}" "${BIN_DIR}/topctl"
  "${binary}" completions bash >"${COMPLETION_DIR}/topctl"
  "${binary}" man >"${MAN_DIR}/topctl.1"
  remove_old_name
  printf 'installed %s\n' "${BIN_DIR}/topctl" "${COMPLETION_DIR}/topctl" \
    "${MAN_DIR}/topctl.1"
}

main "$@"
