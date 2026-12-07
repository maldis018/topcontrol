#!/usr/bin/env bash
# Notarize a Developer ID signed Top Control.app and staple the ticket, so
# Gatekeeper accepts it on first launch, offline too. macOS only.
#
# Usage: packaging/macos/notarize.sh <path to Top Control.app>
# Needs an App Store Connect API key (Developer role):
#   NOTARY_KEY_P8      path to the AuthKey_<id>.p8 file
#   NOTARY_KEY_ID      its Key ID
#   NOTARY_ISSUER_ID   the team's Issuer ID
# Submits a zip of the bundle with notarytool, waits for Apple's verdict
# (printing the notary log on rejection), staples the ticket to the bundle
# and checks it with stapler and Gatekeeper (spctl).
set -euo pipefail

if [[ "$(uname -s)" != Darwin ]]; then
  echo "notarize.sh: macOS only" >&2
  exit 1
fi
app="${1:?usage: $0 <path to Top Control.app>}"
: "${NOTARY_KEY_P8:?}" "${NOTARY_KEY_ID:?}" "${NOTARY_ISSUER_ID:?}"
auth=(--key "$NOTARY_KEY_P8" --key-id "$NOTARY_KEY_ID" --issuer "$NOTARY_ISSUER_ID")

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
ditto -c -k --keepParent "$app" "$work/submit.zip"

xcrun notarytool submit "$work/submit.zip" "${auth[@]}" --wait --timeout 1h \
  --output-format json >"$work/result.json"
status="$(plutil -extract status raw -o - "$work/result.json")"
id="$(plutil -extract id raw -o - "$work/result.json")"
echo "notarization $id: $status"
if [[ "$status" != Accepted ]]; then
  xcrun notarytool log "$id" "${auth[@]}" || true
  exit 1
fi

xcrun stapler staple "$app"
xcrun stapler validate "$app"
spctl --assess --type execute --verbose=2 "$app" 2>&1 | tee "$work/spctl.txt"
grep -q "source=Notarized Developer ID" "$work/spctl.txt" ||
  { echo "Gatekeeper doesn't see a notarized Developer ID app" >&2; exit 1; }
