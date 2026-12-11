#!/usr/bin/env bash
# Signs the release APK with the owner's keystore (docs/android-release.md):
# zipalign, then apksigner from build-tools 37 with
#   - topcontrol: v2 and v3.0, the baseline every Android version verifies;
#   - topcontrol-hybrid-rsa + topcontrol-hybrid-mldsa: an APK Signature
#     Scheme v3.2 hybrid block (Android 17+), each with a lineage from
#     topcontrol made here with `apksigner rotate`.
# --baseline-only leaves out the v3.2 block (the fallback if hybrid signing
# breaks). v1 is off (minSdk 29 needs v2 at most) and so is v4.
#
# Usage: sign-release-apk.sh [--require-signing] [--baseline-only] UNSIGNED SIGNED
#
# Environment:
#   ANDROID_KEYSTORE_BASE64    the PKCS12 keystore, base64 (secret)
#   ANDROID_KEYSTORE_PASSWORD  its store password, also every key's (secret)
#   ANDROID_BUILD_TOOLS        build-tools 37 directory (default
#                              $ANDROID_HOME/build-tools/37.0.0)
#   RUNNER_TEMP or TMPDIR      where the keystore is decoded, in a private
#                              directory removed on exit
#   GITHUB_OUTPUT              if set, gets signed=true or signed=false
#
# If either secret is empty, --require-signing (tag builds) fails; without
# it the script warns, writes no APK and exits 0. The password reaches
# apksigner only through its environment, never argv or output.
set -euo pipefail

readonly BASELINE_ALIAS=topcontrol
readonly HYBRID_CLASSICAL_ALIAS=topcontrol-hybrid-rsa
readonly HYBRID_PQC_ALIAS=topcontrol-hybrid-mldsa

usage() {
    echo "usage: ${0##*/} [--require-signing] [--baseline-only] UNSIGNED_APK SIGNED_APK" >&2
    exit 2
}

require=false
hybrid=true
while [[ $# -gt 0 ]]; do
    case $1 in
        --require-signing) require=true; shift ;;
        --baseline-only) hybrid=false; shift ;;
        -*) usage ;;
        *) break ;;
    esac
done
[[ $# -eq 2 ]] || usage
unsigned=$1
signed=$2

output() {
    if [[ -n ${GITHUB_OUTPUT:-} ]]; then
        echo "signed=$1" >>"$GITHUB_OUTPUT"
    fi
}

missing=()
[[ -n ${ANDROID_KEYSTORE_BASE64:-} ]] || missing+=(ANDROID_KEYSTORE_BASE64)
[[ -n ${ANDROID_KEYSTORE_PASSWORD:-} ]] || missing+=(ANDROID_KEYSTORE_PASSWORD)
if (( ${#missing[@]} > 0 )); then
    if [[ $require == true ]]; then
        echo "::error::${missing[*]} not set; a tagged release must carry a signed APK"
        exit 1
    fi
    echo "::warning::${missing[*]} not set; the APK is not signed and not staged"
    output false
    exit 0
fi

[[ -f $unsigned ]] || { echo "::error::no APK at $unsigned"; exit 1; }

tools=${ANDROID_BUILD_TOOLS:-${ANDROID_HOME:-}/build-tools/37.0.0}
apksigner=$tools/apksigner
zipalign=$tools/zipalign
[[ -x $apksigner && -x $zipalign ]] || { echo "::error::no apksigner and zipalign in $tools"; exit 1; }

# apksigner 37 fails on JDK 21, and ML-DSA keys need JDK 24 or later.
java_major=$(java -version 2>&1 | sed -n 's/.* version "\([0-9]*\).*/\1/p' | head -n 1)
if ! [[ $java_major =~ ^[0-9]+$ ]] || (( java_major < 24 )); then
    echo "::error::apksigner needs JDK 24 or later on PATH, found ${java_major:-none}"
    exit 1
fi

# The keystore and lineages live in a private directory removed on exit; a
# failed run also removes any partial output, so nothing half-signed is
# left to stage.
work=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/topcontrol-sign.XXXXXX")
ok=false
cleanup() {
    rm -rf "$work"
    [[ $ok == true ]] || rm -f "$signed"
}
trap cleanup EXIT
keystore=$work/release.p12
(umask 077 && printf '%s' "$ANDROID_KEYSTORE_BASE64" | base64 --decode >"$keystore") \
    || { echo "::error::ANDROID_KEYSTORE_BASE64 is not valid base64"; exit 1; }

# key <alias>: apksigner's options for one key in the keystore.
key() {
    printf '%s\n' --ks "$keystore" --ks-type PKCS12 --ks-key-alias "$1" \
        --ks-pass env:ANDROID_KEYSTORE_PASSWORD --key-pass env:ANDROID_KEYSTORE_PASSWORD
}
# quiet <cmd...>: run, hiding the JDK's native-access warnings for conscrypt.
quiet() {
    "$@" 2> >(grep -vE '^WARNING: (A restricted method|java\.lang\.System::loadLibrary|Use --enable-native-access|Restricted methods)' >&2)
}

aligned=$work/aligned.apk
"$zipalign" -P 16 -f 4 "$unsigned" "$aligned"

mapfile -t baseline < <(key "$BASELINE_ALIAS")
# --alignment-preserved: zipalign above already aligned the APK, and
# apksigner would otherwise re-pad every stored entry (same alignment,
# different padding bytes). F-Droid publishes this APK only if its own
# build of the tag, with this APK's signing block copied on, verifies, so
# signing must leave every byte before the signing block as Gradle wrote it.
args=(sign --alignment-preserved true --v1-signing-enabled false --v2-signing-enabled true
      --v3-signing-enabled true --v4-signing-enabled false "${baseline[@]}")
if [[ $hybrid == true ]]; then
    # topcontrol keeps the rollback capability in both lineages, so a later
    # baseline-only release still installs over a hybrid one on Android 17.
    for role in classical pqc; do
        alias=$HYBRID_CLASSICAL_ALIAS
        [[ $role == pqc ]] && alias=$HYBRID_PQC_ALIAS
        mapfile -t new < <(key "$alias")
        quiet "$apksigner" rotate --out "$work/lineage-$role" \
            --old-signer "${baseline[@]}" --set-rollback true \
            --new-signer "${new[@]}"
        args+=(--next-signer "${new[@]}" --signer-lineage "$work/lineage-$role"
               --hybrid-signer-role "$role")
    done
fi
quiet "$apksigner" "${args[@]}" --out "$signed" "$aligned"
echo "signed $signed ($([[ $hybrid == true ]] && echo 'baseline plus v3.2 hybrid' || echo 'baseline only'))"
ok=true
output true
