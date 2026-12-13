#!/usr/bin/env bash
# Tests for check-apk-version.sh: aapt2 on a real APK, and synthetic
# badging lines for each guard. Every guard has a case here that fails if
# the guard is removed.
#
# Usage: test-apk-version.sh APK
#   APK is built from this checkout, so its version is the workspace
#   version in ../Cargo.toml. Needs aapt2 from build-tools 37
#   (ANDROID_BUILD_TOOLS, default $ANDROID_HOME/build-tools/37.0.0).
set -euo pipefail

[[ $# -eq 1 && -f $1 ]] || { echo "usage: ${0##*/} APK" >&2; exit 2; }
apk=$1
here=$(cd "$(dirname "$0")" && pwd)
check=$here/check-apk-version.sh
# The same rule as release.yml's desktop "version matches the tag" step.
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$here/../../Cargo.toml" | head -n 1)

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
bad=0
ran=0

# expect <name> <want: pass|2|"FAIL text"...> -- <check args...>
# A failing case must exit 1 with exactly the FAIL lines given.
expect() {
    local name=$1 out status=0
    shift
    local -a want=()
    while [[ $1 != -- ]]; do want+=("$1"); shift; done
    shift
    ran=$((ran + 1))
    out=$("$check" "$@" 2>&1) || status=$?
    local fails n w
    fails=$(grep '^FAIL: ' <<<"$out" || true)
    n=$(grep -c '^FAIL: ' <<<"$out" || true)
    case ${want[0]} in
        pass) [[ $status -eq 0 && $n -eq 0 ]] || { echo "not ok: $name should pass, exited $status"; sed 's/^/    /' <<<"$out"; bad=1; return; } ;;
        2) [[ $status -eq 2 ]] || { echo "not ok: $name should be a usage error, exited $status"; sed 's/^/    /' <<<"$out"; bad=1; return; } ;;
        *)
            if [[ $status -ne 1 || $n -ne ${#want[@]} ]]; then
                echo "not ok: $name should exit 1 with ${#want[@]} FAIL lines, exited $status with $n"
                sed 's/^/    /' <<<"$fails"
                bad=1
                return
            fi
            for w in "${want[@]}"; do
                grep -qF -- "$w" <<<"$fails" || { echo "not ok: $name: no FAIL line with '$w'"; bad=1; return; }
            done
            ;;
    esac
    echo "ok: $name"
}

# badging <file> <versionCode> <versionName>: a line shaped like aapt2's.
badging() {
    printf "package: name='dev.aldis.topcontrol' versionCode='%s' versionName='%s' platformBuildVersionName='17' compileSdkVersion='37'\n" \
        "$2" "$3" >"$1"
}

expect "the APK matches v$version" pass -- "v$version" "$apk"
expect "the APK doesn't match another tag" "versionName is $version" "versionCode is" -- v0.0.1 "$apk"

badging "$work/ok" 50607 5.6.7
expect "versionName and versionCode as the tag says" pass -- v5.6.7 --badging "$work/ok"
badging "$work/code" 1 5.6.7
expect "a versionCode off the scheme fails" "versionCode is 1, want 50607" -- v5.6.7 --badging "$work/code"
badging "$work/name" 50607 5.6.6
expect "a versionName other than the tag fails" "versionName is 5.6.6, the tag says 5.6.7" -- v5.6.7 --badging "$work/name"
badging "$work/minor" 10000 0.100.0
expect "a minor version of 100 fails" "minor and patch must stay below 100" -- v0.100.0 --badging "$work/minor"
badging "$work/patch" 100 0.0.100
expect "a patch version of 100 fails" "minor and patch must stay below 100" -- v0.0.100 --badging "$work/patch"

expect "a tag that isn't vX.Y.Z is a usage error" 2 -- v5.6 --badging "$work/ok"
expect "a missing APK is a usage error" 2 -- v5.6.7 "$work/no-such.apk"
ANDROID_BUILD_TOOLS=$work/no-build-tools expect "missing aapt2 is a usage error" 2 -- v5.6.7 "$apk"

echo "$ran cases"
exit $bad
