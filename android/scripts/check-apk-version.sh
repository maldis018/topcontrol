#!/usr/bin/env bash
# Checks that an APK's version matches a release tag; exits 1 with a FAIL
# line per problem. The release workflow runs it on tag builds, like the
# desktop build's "version matches the tag" step.
#
# Usage: check-apk-version.sh TAG APK
#        check-apk-version.sh TAG --badging FILE   (tests: aapt2's output)
#
# TAG is vX.Y.Z. app/build.gradle.kts takes versionName from the workspace
# version in Cargo.toml (the one the desktop build checks against the tag)
# and sets versionCode to X*10000 + Y*100 + Z, which rises with every
# release only while Y and Z stay below 100. Requires:
#   - versionName is X.Y.Z;
#   - Y and Z are below 100;
#   - versionCode is X*10000 + Y*100 + Z.
# Reads the APK with aapt2 from build-tools 37 (ANDROID_BUILD_TOOLS,
# default $ANDROID_HOME/build-tools/37.0.0).
set -euo pipefail

usage() {
    echo "usage: ${0##*/} TAG (APK | --badging FILE)" >&2
    exit 2
}

if [[ $# -eq 3 && $2 == --badging ]]; then
    tag=$1
    badging=$(cat "$3")
elif [[ $# -eq 2 && $2 != -* ]]; then
    tag=$1
    [[ -f $2 ]] || { echo "${0##*/}: no APK at $2" >&2; exit 2; }
    aapt2=${ANDROID_BUILD_TOOLS:-${ANDROID_HOME:-}/build-tools/37.0.0}/aapt2
    [[ -x $aapt2 ]] || { echo "${0##*/}: no aapt2 at $aapt2" >&2; exit 2; }
    badging=$("$aapt2" dump badging "$2")
else
    usage
fi

[[ $tag =~ ^v([0-9]+)\.([0-9]+)\.([0-9]+)$ ]] \
    || { echo "${0##*/}: tag $tag isn't vX.Y.Z" >&2; exit 2; }
want_name=${tag#v}
x=$((10#${BASH_REMATCH[1]}))
y=$((10#${BASH_REMATCH[2]}))
z=$((10#${BASH_REMATCH[3]}))

package=$(grep -m 1 '^package: ' <<<"$badging" || true)
name=$(sed -n "s/.* versionName='\([^']*\)'.*/\1/p" <<<"$package")
code=$(sed -n "s/.* versionCode='\([^']*\)'.*/\1/p" <<<"$package")
echo "tag $tag, APK versionName ${name:-none}, versionCode ${code:-none}"

fail=0
problem() {
    echo "FAIL: $*" >&2
    fail=1
}

[[ $name == "$want_name" ]] || problem "versionName is ${name:-missing}, the tag says $want_name"
(( y < 100 && z < 100 )) \
    || problem "$want_name: minor and patch must stay below 100, or versionCode stops rising"
want_code=$((x * 10000 + y * 100 + z))
[[ $code == "$want_code" ]] || problem "versionCode is ${code:-missing}, want $want_code for $want_name"
exit $fail
