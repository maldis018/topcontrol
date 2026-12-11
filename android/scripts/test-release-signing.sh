#!/usr/bin/env bash
# Tests for sign-release-apk.sh and check-apk-signature.sh, with throwaway
# keys only: a keystore with the release aliases (and two extra keys) is
# generated in a temp dir and deleted on exit. Every guard in the two
# scripts has a case here that fails if the guard is removed.
#
# Usage: test-release-signing.sh APK
#   APK is any built APK (CI uses the unsigned release APK; it gets
#   re-signed).
# Needs build-tools 37 (ANDROID_BUILD_TOOLS, default
# $ANDROID_HOME/build-tools/37.0.0), and JDK 24 or later on PATH for
# keytool (ML-DSA) and apksigner. Exits 1 if any case misbehaves.
set -euo pipefail

[[ $# -eq 1 && -f $1 ]] || { echo "usage: ${0##*/} APK" >&2; exit 2; }
here=$(cd "$(dirname "$0")" && pwd)
sign=$here/sign-release-apk.sh
check=$here/check-apk-signature.sh
tools=${ANDROID_BUILD_TOOLS:-${ANDROID_HOME:-}/build-tools/37.0.0}
apksigner=$tools/apksigner
export ANDROID_BUILD_TOOLS=$tools

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cp "$1" "$work/input.apk"
input=$work/input.apk

# Throwaway keystore: the three release aliases with the release
# algorithms, plus "other" (a foreign lineage root) and "hybrid-ec" (a
# classical hybrid key that isn't the pinned one).
ks=$work/throwaway.p12
password=$(head -c 24 /dev/urandom | base64 | tr -d '/+=')
export KEYSTORE_TEST_PASSWORD=$password
genkey() {
    keytool -genkeypair -keystore "$ks" -storetype PKCS12 -storepass:env KEYSTORE_TEST_PASSWORD \
        -alias "$1" -validity 2 -dname "CN=Top Control throwaway $1" "${@:2}" >/dev/null 2>&1 \
        || { echo "keytool can't make $1 (needs JDK 24 or later)" >&2; exit 1; }
}
genkey topcontrol -keyalg RSA -keysize 4096
genkey topcontrol-hybrid-rsa -keyalg RSA -keysize 4096
genkey topcontrol-hybrid-mldsa -keyalg ML-DSA-87
genkey other -keyalg RSA -keysize 2048
genkey hybrid-ec -keyalg EC -groupname secp384r1
fp() {
    keytool -list -v -keystore "$ks" -storepass:env KEYSTORE_TEST_PASSWORD -alias "$1" \
        | sed -n 's/^[[:space:]]*SHA256: //p'
}
fp_base=$(fp topcontrol)
fp_rsa=$(fp topcontrol-hybrid-rsa)
fp_mldsa=$(fp topcontrol-hybrid-mldsa)
fp_ec=$(fp hybrid-ec)
keystore_b64=$(base64 -w0 "$ks")
pins=(--baseline "$fp_base" --hybrid-classical "$fp_rsa" --hybrid-pqc "$fp_mldsa")

bad=0
ran=0
not_ok() {
    echo "not ok: $1"
    [[ -z ${2:-} ]] || sed 's/^/    /' <<<"$2"
    bad=1
}
ok() { echo "ok: $1"; }

# expect_check <name> <want: pass|"FAIL text"...> -- <check args...>
# A failing case must exit 1 with exactly the FAIL lines given, each
# matched as a substring, so one guard can't stand in for another.
expect_check() {
    local name=$1 out status=0
    shift
    local -a want=()
    while [[ $1 != -- ]]; do want+=("$1"); shift; done
    shift
    ran=$((ran + 1))
    out=$("$check" "$@" 2>&1) || status=$?
    local fails
    fails=$(grep '^FAIL: ' <<<"$out" || true)
    if [[ ${want[0]} == pass ]]; then
        [[ $status -eq 0 && -z $fails ]] && { ok "$name"; return; }
        not_ok "$name should pass, exited $status" "$fails"
        return
    fi
    local n
    n=$(grep -c '^FAIL: ' <<<"$out" || true)
    if [[ $status -ne 1 || $n -ne ${#want[@]} ]]; then
        not_ok "$name should exit 1 with ${#want[@]} FAIL lines, exited $status with $n" "$fails"
        return
    fi
    local w
    for w in "${want[@]}"; do
        grep -qF -- "$w" <<<"$fails" || { not_ok "$name: no FAIL line with '$w'" "$fails"; return; }
    done
    ok "$name"
}

# run_sign <out var prefix> <args...>: runs sign-release-apk.sh with the
# throwaway secrets (unless the caller overrides them in the environment),
# RUNNER_TEMP and GITHUB_OUTPUT in fresh dirs. Sets sign_status, sign_out,
# sign_gh_output and sign_leftovers (entries left in RUNNER_TEMP).
run_sign() {
    local rt=$work/runner-temp
    rm -rf "$rt"
    mkdir -p "$rt"
    : >"$work/github-output"
    sign_status=0
    sign_out=$(RUNNER_TEMP=$rt GITHUB_OUTPUT=$work/github-output \
        ANDROID_KEYSTORE_BASE64=${KEYSTORE_B64-$keystore_b64} \
        ANDROID_KEYSTORE_PASSWORD=${KEYSTORE_PASSWORD-$password} \
        "$sign" "$@" 2>&1) || sign_status=$?
    sign_gh_output=$(cat "$work/github-output")
    sign_leftovers=$(ls -A "$rt")
    ran=$((ran + 1))
}

# No secret may appear in anything the script prints.
no_secrets_in() {
    if grep -qF -- "$password" <<<"$1" || grep -qF -- "${keystore_b64:0:40}" <<<"$1"; then
        not_ok "$2 printed a secret"
        return 1
    fi
}

# --- sign-release-apk.sh -----------------------------------------------

hybrid_apk=$work/hybrid.apk
run_sign --require-signing "$input" "$hybrid_apk"
if [[ $sign_status -eq 0 && -f $hybrid_apk && $sign_gh_output == "signed=true" && -z $sign_leftovers ]]; then
    no_secrets_in "$sign_out" "hybrid signing" && ok "hybrid signing writes the APK, signed=true, and removes its temp dir"
else
    not_ok "hybrid signing: exit $sign_status, output '$sign_gh_output', leftovers '$sign_leftovers'" "$sign_out"
fi

baseline_apk=$work/baseline.apk
run_sign --baseline-only "$input" "$baseline_apk"
[[ $sign_status -eq 0 && -f $baseline_apk ]] && ok "baseline-only signing" \
    || not_ok "baseline-only signing exited $sign_status" "$sign_out"

# F-Droid publishes our signed APK only if copying its signing block onto
# its own build of the tag verifies, so signing may change nothing but add
# the signing block: every byte before it must be the input's (Gradle's
# output, which F-Droid rebuilds), then at most the zeros apksigner pads
# with to start the block on a 4 KB boundary. Comparing with the input
# itself, not a zipaligned copy, also fails if the script's zipalign step
# ever rewrites an entry (apksigner re-pads entries unless
# --alignment-preserved is given).
for signed_apk in "$hybrid_apk" "$baseline_apk"; do
    ran=$((ran + 1))
    if out=$(python3 -I - "$input" "$signed_apk" 2>&1 <<'EOF'
import struct, sys
def entries(path):
    """The bytes before the APK Signing Block (or the central directory)."""
    data = open(path, "rb").read()
    eocd = data.rfind(b"PK\x05\x06")
    cd_offset = struct.unpack_from("<I", data, eocd + 16)[0]
    if data[cd_offset - 16:cd_offset] == b"APK Sig Block 42":
        cd_offset -= struct.unpack_from("<Q", data, cd_offset - 24)[0] + 8
    return data[:cd_offset]
unsigned, signed = (entries(p) for p in sys.argv[1:])
padding = signed[len(unsigned):]
if len(padding) >= 4096 or padding.strip(b"\0"):
    sys.exit(f"{len(padding)} bytes after the entries are not padding")
signed = signed[:len(unsigned)]
if unsigned != signed:
    first = next((i for i, (a, b) in enumerate(zip(unsigned, signed)) if a != b),
                 min(len(unsigned), len(signed)))
    sys.exit(f"first difference at byte {first}")
EOF
    ); then
        ok "signing keeps every byte before the signing block ($(basename "$signed_apk"))"
    else
        not_ok "signing changed the APK's entries ($(basename "$signed_apk"))" "$out"
    fi
done

for secret in KEYSTORE_B64 KEYSTORE_PASSWORD; do
    out_apk=$work/missing-$secret.apk
    name=ANDROID_${secret/B64/BASE64}
    KEYSTORE_B64=$([[ $secret == KEYSTORE_B64 ]] || echo "$keystore_b64") \
        KEYSTORE_PASSWORD=$([[ $secret == KEYSTORE_PASSWORD ]] || echo "$password") \
        run_sign "$input" "$out_apk"
    if [[ $sign_status -eq 0 && ! -e $out_apk && $sign_gh_output == "signed=false" \
        && $sign_out == *"::warning::$name not set"* ]]; then
        ok "manual run without $name warns, stages nothing, signed=false"
    else
        not_ok "manual run without $name: exit $sign_status, output '$sign_gh_output'" "$sign_out"
    fi
    KEYSTORE_B64=$([[ $secret == KEYSTORE_B64 ]] || echo "$keystore_b64") \
        KEYSTORE_PASSWORD=$([[ $secret == KEYSTORE_PASSWORD ]] || echo "$password") \
        run_sign --require-signing "$input" "$out_apk"
    if [[ $sign_status -eq 1 && ! -e $out_apk && $sign_out == *"::error::$name not set"* ]]; then
        ok "tag run without $name fails"
    else
        not_ok "tag run without $name: exit $sign_status" "$sign_out"
    fi
done

# A failed signing leaves no APK behind (not even an old one) and no
# keystore in RUNNER_TEMP.
stale=$work/stale.apk
cp "$hybrid_apk" "$stale"
KEYSTORE_PASSWORD=wrong-password run_sign --require-signing "$input" "$stale"
if [[ $sign_status -ne 0 && ! -e $stale && -z $sign_leftovers ]]; then
    no_secrets_in "$sign_out" "wrong password" && ok "wrong password fails, removes the output and the temp dir"
else
    not_ok "wrong password: exit $sign_status, output exists: $([[ -e $stale ]] && echo yes || echo no), leftovers '$sign_leftovers'" "$sign_out"
fi

KEYSTORE_B64='not base64!' run_sign "$input" "$work/b64.apk"
[[ $sign_status -eq 1 && $sign_out == *"::error::ANDROID_KEYSTORE_BASE64 is not valid base64"* && -z $sign_leftovers ]] \
    && ok "an invalid keystore secret fails" || not_ok "invalid base64: exit $sign_status" "$sign_out"

run_sign "$work/no-such.apk" "$work/x.apk"
[[ $sign_status -eq 1 && $sign_out == *"::error::no APK at"* ]] \
    && ok "a missing input APK fails" || not_ok "missing input: exit $sign_status" "$sign_out"

ANDROID_BUILD_TOOLS=$work/no-build-tools run_sign "$input" "$work/x.apk"
[[ $sign_status -eq 1 && $sign_out == *"::error::no apksigner and zipalign in"* ]] \
    && ok "missing build-tools fail" || not_ok "missing build-tools: exit $sign_status" "$sign_out"

# A JDK older than 24 (apksigner 37 breaks on 21) is refused up front.
fake_jdk=$work/jdk21/bin
mkdir -p "$fake_jdk"
printf '#!/bin/sh\necho %s >&2\n' "'openjdk version \"21.0.5\" 2024-10-15'" >"$fake_jdk/java"
chmod +x "$fake_jdk/java"
PATH=$fake_jdk:$PATH run_sign "$input" "$work/x.apk"
[[ $sign_status -eq 1 && $sign_out == *"::error::apksigner needs JDK 24 or later on PATH, found 21"* ]] \
    && ok "JDK 21 is refused" || not_ok "JDK 21: exit $sign_status" "$sign_out"

# --- check-apk-signature.sh --------------------------------------------

# Builds an APK with apksigner directly: sign_direct <out> <apksigner args...>
sign_direct() {
    local out=$1
    shift
    "$apksigner" sign "$@" --out "$out" "$input" 2>/dev/null \
        || { echo "apksigner sign failed for $out" >&2; exit 1; }
}
key() {
    echo --ks "$ks" --ks-key-alias "$1" --ks-pass env:KEYSTORE_TEST_PASSWORD
}
# lineage <out> <old alias> <new alias> <rollback>
lineage() {
    # shellcheck disable=SC2046
    "$apksigner" rotate --out "$1" --old-signer $(key "$2") --set-rollback "$4" \
        --new-signer $(key "$3") 2>/dev/null || { echo "apksigner rotate failed for $1" >&2; exit 1; }
}
# hybrid_direct <out> <classical alias> <classical lineage> <pqc lineage> [extra args]
hybrid_direct() {
    # shellcheck disable=SC2046
    sign_direct "$1" "${@:5}" $(key topcontrol) \
        --next-signer $(key "$2") --signer-lineage "$3" --hybrid-signer-role classical \
        --next-signer $(key topcontrol-hybrid-mldsa) --signer-lineage "$4" --hybrid-signer-role pqc
}

expect_check "the hybrid APK passes" pass -- "${pins[@]}" "$hybrid_apk"
expect_check "the baseline-only APK passes --baseline-only" pass -- --baseline-only --baseline "$fp_base" "$baseline_apk"
expect_check "a baseline-only APK fails the hybrid check" \
    "v3.2 classical signer" "v3.2 PQC signer" -- "${pins[@]}" "$baseline_apk"
expect_check "another baseline key fails" \
    "v2 isn't signed by the baseline key" "v3.0 isn't signed by the baseline key" \
    "v3.2 classical signer" "v3.2 PQC signer" -- \
    --baseline "$fp_rsa" --hybrid-classical "$fp_rsa" --hybrid-pqc "$fp_mldsa" "$hybrid_apk"
expect_check "another classical hybrid key fails" "v3.2 classical signer" -- \
    --baseline "$fp_base" --hybrid-classical "$fp_ec" --hybrid-pqc "$fp_mldsa" "$hybrid_apk"
expect_check "another PQC hybrid key fails" "v3.2 PQC signer" -- \
    --baseline "$fp_base" --hybrid-classical "$fp_rsa" --hybrid-pqc "$fp_rsa" "$hybrid_apk"

# Hybrid lineages from a foreign root: apksigner verify accepts this one.
lineage "$work/other-rsa" other topcontrol-hybrid-rsa true
lineage "$work/other-mldsa" other topcontrol-hybrid-mldsa true
hybrid_direct "$work/foreign.apk" topcontrol-hybrid-rsa "$work/other-rsa" "$work/other-mldsa"
expect_check "hybrid lineages from another root fail" "v3.2 classical signer" "v3.2 PQC signer" -- \
    "${pins[@]}" "$work/foreign.apk"

# Lineages without the baseline's rollback capability.
lineage "$work/norb-rsa" topcontrol topcontrol-hybrid-rsa false
lineage "$work/norb-mldsa" topcontrol topcontrol-hybrid-mldsa false
hybrid_direct "$work/norollback.apk" topcontrol-hybrid-rsa "$work/norb-rsa" "$work/norb-mldsa"
expect_check "lineages without rollback fail" "v3.2 classical signer" "v3.2 PQC signer" -- \
    "${pins[@]}" "$work/norollback.apk"

# shellcheck disable=SC2046
sign_direct "$work/no-v2.apk" --v2-signing-enabled false $(key topcontrol)
expect_check "no v2 signature fails" "v2 isn't signed by the baseline key" -- \
    --baseline-only --baseline "$fp_base" "$work/no-v2.apk"
# shellcheck disable=SC2046
sign_direct "$work/no-v3.apk" --v3-signing-enabled false $(key topcontrol)
expect_check "no v3 signature fails" "v3.0 isn't signed by the baseline key" -- \
    --baseline-only --baseline "$fp_base" "$work/no-v3.apk"

# One stored byte up front shifts every later entry off alignment, and
# --alignment-preserved stops apksigner from realigning.
python3 -I - "$input" "$work/misaligned-unsigned.apk" <<'EOF'
import sys, zipfile
src, dst = sys.argv[1:]
with zipfile.ZipFile(src) as zin, zipfile.ZipFile(dst, "w") as zout:
    zout.writestr(zipfile.ZipInfo("a"), b"x", compress_type=zipfile.ZIP_STORED)
    for info in zin.infolist():
        zout.writestr(info, zin.read(info), compress_type=info.compress_type)
EOF
# shellcheck disable=SC2046
"$apksigner" sign --alignment-preserved $(key topcontrol) --out "$work/misaligned.apk" \
    "$work/misaligned-unsigned.apk" 2>/dev/null
expect_check "a misaligned APK fails" "not zipaligned" -- \
    --baseline-only --baseline "$fp_base" "$work/misaligned.apk"

# A signed APK changed afterwards: still parses, no longer verifies (and
# apksig drops the v2 signer whose digest no longer matches).
cp "$baseline_apk" "$work/tampered.apk"
printf 'tampered' | dd of="$work/tampered.apk" bs=1 seek=4096 conv=notrunc status=none
expect_check "a changed APK fails" "apksig doesn't verify it" "v2 isn't signed by the baseline key" -- \
    --baseline-only --baseline "$fp_base" "$work/tampered.apk"

status=0
"$check" --baseline-only --baseline "${fp_base}0" "$baseline_apk" >/dev/null 2>&1 || status=$?
ran=$((ran + 1))
[[ $status -eq 2 ]] && ok "a malformed fingerprint is a usage error" || not_ok "malformed fingerprint exited $status"
status=0
"$check" --baseline "$fp_base" "$hybrid_apk" >/dev/null 2>&1 || status=$?
ran=$((ran + 1))
[[ $status -eq 2 ]] && ok "the hybrid check needs both hybrid fingerprints" || not_ok "missing hybrid pins exited $status"

status=0
out=$("$check" --baseline-only --baseline "$fp_base" "$work/no-such.apk" 2>&1) || status=$?
ran=$((ran + 1))
[[ $status -eq 2 && $out == *"no APK at"* ]] && ok "checking a missing APK is a usage error" \
    || not_ok "check of a missing APK exited $status" "$out"
status=0
out=$(ANDROID_BUILD_TOOLS=$work/no-build-tools "$check" --baseline-only --baseline "$fp_base" "$baseline_apk" 2>&1) \
    || status=$?
ran=$((ran + 1))
[[ $status -eq 2 && $out == *"no build-tools 37 in"* ]] && ok "the check refuses to run without build-tools 37" \
    || not_ok "check without build-tools exited $status" "$out"

echo "$ran cases"
exit $bad
