#!/usr/bin/env bash
# Checks a release APK's signatures; exits 1 with a FAIL line per problem.
# The release workflow runs it on every signed APK before staging it, with
# the fingerprints of the owner's keys (docs/android-release.md).
#
# Usage: check-apk-signature.sh [--baseline-only] --baseline SHA256
#            [--hybrid-classical SHA256 --hybrid-pqc SHA256] APK
# Fingerprints are certificate SHA-256 digests, in keytool's form
# (AB:CD:...) or plain hex.
#
# Requires, for every APK:
#   - zipalign'd (4 bytes, uncompressed .so files on 16 KB pages);
#   - apksig (apksigner's verifier) verifies it for API 24 and up, which
#     covers v2 as well as v3;
#   - v2 and v3.0 each signed by the baseline certificate alone.
# And unless --baseline-only, a verified APK Signature Scheme v3.2 block
# whose classical signer has the --hybrid-classical certificate and PQC
# signer the --hybrid-pqc one, each with the lineage [baseline, signer] and
# the baseline holding the rollback capability. The pinned certificates
# fix the key algorithms (RSA and ML-DSA) too.
#
# Needs build-tools 37 (ANDROID_BUILD_TOOLS, default
# $ANDROID_HOME/build-tools/37.0.0) and JDK 24 or later on PATH.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)

usage() {
    echo "usage: ${0##*/} [--baseline-only] --baseline SHA256 [--hybrid-classical SHA256 --hybrid-pqc SHA256] APK" >&2
    exit 2
}

# fingerprint <value>: lowercase hex without colons, or usage on a bad one.
fingerprint() {
    local fp
    fp=$(tr -d ':' <<<"$1" | tr 'A-F' 'a-f')
    [[ $fp =~ ^[0-9a-f]{64}$ ]] || { echo "${0##*/}: not a SHA-256 fingerprint: $1" >&2; exit 2; }
    printf '%s\n' "$fp"
}

hybrid=true
baseline="" classical="" pqc=""
while [[ $# -gt 0 ]]; do
    case $1 in
        --baseline-only) hybrid=false; shift ;;
        --baseline) [[ $# -ge 2 ]] || usage; baseline=$(fingerprint "$2"); shift 2 ;;
        --hybrid-classical) [[ $# -ge 2 ]] || usage; classical=$(fingerprint "$2"); shift 2 ;;
        --hybrid-pqc) [[ $# -ge 2 ]] || usage; pqc=$(fingerprint "$2"); shift 2 ;;
        -*) usage ;;
        *) break ;;
    esac
done
[[ $# -eq 1 && -n $baseline ]] || usage
[[ $hybrid == false || ( -n $classical && -n $pqc ) ]] || usage
apk=$1
[[ -f $apk ]] || { echo "${0##*/}: no APK at $apk" >&2; exit 2; }

tools=${ANDROID_BUILD_TOOLS:-${ANDROID_HOME:-}/build-tools/37.0.0}
[[ -x $tools/apksigner && -x $tools/zipalign && -f $tools/lib/apksigner.jar ]] \
    || { echo "${0##*/}: no build-tools 37 in $tools" >&2; exit 2; }

fail=0
problem() {
    echo "FAIL: $*" >&2
    fail=1
}
# has <text> <line>: whether <text> contains <line> as a whole line.
has() { grep -qxF -- "$2" <<<"$1"; }
# Drops the JDK's native-access warnings for conscrypt.
unwarn() { grep -vE '^WARNING: ' || true; }

"$tools/zipalign" -c -P 16 4 "$apk" >/dev/null 2>&1 \
    || problem "not zipaligned (zipalign -c -P 16 4)"

# For the log: apksigner's own report. The checks below use apksig
# directly (ApkSigners.java), since this output doesn't name the v2 signer
# or show v3.2 lineages.
"$tools/apksigner" verify -v --print-certs "$apk" 2>&1 | unwarn | grep -vE ' (SHA-1|MD5) digest: ' || true

signers=$(java -cp "$tools/lib/apksigner.jar" "$here/ApkSigners.java" "$apk" 2>&1 | unwarn) || true
echo "$signers"
has "$signers" "verified true" || problem "apksig doesn't verify it from API 24 up"
[[ $(grep '^v2 ' <<<"$signers" || true) == "v2 $baseline" ]] \
    || problem "v2 isn't signed by the baseline key $baseline alone"
[[ $(grep '^v3 ' <<<"$signers" || true) == "v3 $baseline" ]] \
    || problem "v3.0 isn't signed by the baseline key $baseline alone"
if [[ $hybrid == true ]]; then
    has "$signers" "classical $classical lineage $baseline $classical rollback true" \
        || problem "the v3.2 classical signer isn't $classical with lineage [baseline, it] and baseline rollback"
    has "$signers" "pqc $pqc lineage $baseline $pqc rollback true" \
        || problem "the v3.2 PQC signer isn't $pqc with lineage [baseline, it] and baseline rollback"
fi

if (( fail == 0 )); then
    echo "ok: $apk is signed as expected ($([[ $hybrid == true ]] && echo 'baseline plus v3.2 hybrid' || echo 'baseline only'))"
fi
exit $fail
