#!/usr/bin/env bash
# Tests for safety-grep.sh. Each fixture under safety-grep-fixtures/:
#   clean/             a tree that must pass
#   fail-<N>-<what>/   an overlay copied onto clean/; the grep must fail with
#                      "FAIL <N>:" and with no other rule failing
#   merged/clean.xml   a merged manifest that must pass --manifest
#   merged/fail-5-*.xml  merged manifests that must fail --manifest with rule 5
# Exits 1 if any fixture doesn't behave.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
grep_sh=$here/safety-grep.sh
fixtures=$here/safety-grep-fixtures
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
bad=0
ran=0

# expect <name> <want: pass|N> <args...>
expect() {
    local name=$1 want=$2
    shift 2
    local out status=0
    out=$("$grep_sh" "$@" 2>&1) || status=$?
    ran=$((ran + 1))
    local failed
    failed=$(grep -oE '^FAIL [0-9]+:' <<<"$out" | sort -u | tr '\n' ' ' || true)
    if [[ $want == pass ]]; then
        if [[ $status -ne 0 ]]; then
            echo "not ok: $name should pass, exited $status: $failed"
            echo "$out" | sed 's/^/    /'
            bad=1
            return
        fi
    elif [[ $status -ne 1 || "$failed" != "FAIL $want: " ]]; then
        echo "not ok: $name should fail rule $want only, exited $status with: ${failed:-no FAIL line}"
        echo "$out" | sed 's/^/    /'
        bad=1
        return
    fi
    echo "ok: $name"
}

expect clean pass "$fixtures/clean"

for overlay in "$fixtures"/fail-*/; do
    name=$(basename "$overlay")
    rule=${name#fail-}
    rule=${rule%%-*}
    tree=$work/$name
    cp -r "$fixtures/clean" "$tree"
    cp -r "$overlay". "$tree"/
    expect "$name" "$rule" "$tree"
done

expect merged/clean.xml pass --manifest "$fixtures/merged/clean.xml"
for m in "$fixtures"/merged/fail-*.xml; do
    name=$(basename "$m" .xml)
    rule=${name#fail-}
    rule=${rule%%-*}
    expect "merged/$name.xml" "$rule" --manifest "$m"
done
expect merged/missing.xml 5 --manifest "$work/missing.xml"

# The real tree must pass too.
expect "android/ (the app)" pass "$here/.."

if [[ $bad -ne 0 ]]; then
    echo "safety grep tests FAILED"
    exit 1
fi
echo "safety grep tests OK ($ran cases)"
