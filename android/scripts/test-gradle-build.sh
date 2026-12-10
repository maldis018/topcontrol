#!/usr/bin/env bash
# Tests for app/build.gradle.kts's own rules, on a copy of android/ and the
# workspace Cargo.toml, with fake cargo scripts that record how they were
# run (no Rust is built):
#   - the versionCode check: the build fails, naming the number to set,
#     unless versionCode is X*10000 + Y*100 + Z of Cargo.toml's version;
# Needs what the app build needs (ANDROID_HOME with NDK 30.0.16248370, a
# JDK, Gradle's dependencies). Exits 1 if any case fails.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
android=$(cd "$here/.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
bad=0
ran=0

# The project copy: android/ without build output, and Cargo.toml beside it.
root=$work/repo
mkdir -p "$root"
tar -C "$android/.." -cf - --exclude=.gradle --exclude=.kotlin --exclude=build \
    --exclude=local.properties android Cargo.toml | tar -C "$root" -xf -
gradle_file=$root/android/app/build.gradle.kts
cargo_toml=$root/Cargo.toml
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$cargo_toml" | head -n 1)
code=$(sed -n 's/^ *versionCode = \([0-9][0-9]*\)$/\1/p' "$gradle_file")
[[ $version =~ ^([0-9]+)\.([0-9]+)\.([0-9]+)$ && -n $code ]] \
    || { echo "${0##*/}: no version in Cargo.toml or no versionCode line in build.gradle.kts" >&2; exit 2; }
x=${BASH_REMATCH[1]} y=${BASH_REMATCH[2]} z=${BASH_REMATCH[3]}

# fake_cargo <dir> <name>: a cargo that records its name, arguments and
# CARGO_ENCODED_RUSTFLAGS (with the 0x1f separators as "|").
fake_cargo() {
    mkdir -p "$1"
    cat >"$1/cargo" <<EOF
#!/usr/bin/env bash
{ echo "ran: $2"; echo "args: \$*"; printf 'flags: %s\n' "\${CARGO_ENCODED_RUSTFLAGS-unset}" | tr '\037' '|'; } >"$work/cargo.log"
EOF
    chmod +x "$1/cargo"
}
home_with_cargo="$work/cargo home"   # a space, to check the encoding
home_without_cargo=$work/empty-home
mkdir -p "$home_without_cargo"
fake_cargo "$home_with_cargo/bin" home
fake_cargo "$work/path-bin" path

# gradle <log> <env assignments...> -- <gradle args...>
gradle() {
    local log=$1
    shift
    local -a envs=()
    while [[ $1 != -- ]]; do envs+=("$1"); shift; done
    shift
    (cd "$root/android" && env -u CARGO -u RUSTFLAGS -u CARGO_ENCODED_RUSTFLAGS \
        TOPCTL_REPO_ROOT="$root" PATH="$work/path-bin:$PATH" "${envs[@]}" \
        ./gradlew --no-daemon -q "$@") >"$log" 2>&1
}

ok() { echo "ok: $1"; ran=$((ran + 1)); }
not_ok() {
    echo "not ok: $1"
    [[ -f ${2:-} ]] && sed 's/^/    /' "$2" | tail -n 20
    ran=$((ran + 1))
    bad=1
}

# --- versionCode ---------------------------------------------------------
next=$x.$y.$((z + 1))
next_code=$((x * 10000 + y * 100 + z + 1))
sed -i "s/^version = \"$version\"$/version = \"$next\"/" "$cargo_toml"
name="a version raised without versionCode fails, naming the number"
want="Version $next in Cargo.toml needs versionCode = $next_code in android/app/build.gradle.kts (it is $code)"
if gradle "$work/v1.log" -- help; then
    not_ok "$name (the build passed)" "$work/v1.log"
elif grep -qF -- "$want" "$work/v1.log"; then
    ok "$name"
else
    not_ok "$name (no line '$want')" "$work/v1.log"
fi

sed -i "s/^\( *versionCode = \)$code$/\1$next_code/" "$gradle_file"
name="the raised version with its versionCode builds"
if gradle "$work/v2.log" -- help; then ok "$name"; else not_ok "$name" "$work/v2.log"; fi
cp "$android/app/build.gradle.kts" "$gradle_file"
cp "$android/../Cargo.toml" "$cargo_toml"

echo "$ran cases"
exit $bad
