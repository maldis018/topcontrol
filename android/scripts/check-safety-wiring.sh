#!/usr/bin/env bash
# Checks, from Gradle's dry-run task graph, that the merged-manifest safety
# check (safetyGrepMergedManifest<Variant>) runs before every packaging task:
# the APK (package<Variant>) and the app bundle (package<Variant>Bundle), for
# each build type. CI runs it, so a renamed AGP task or a narrowed hook in
# app/build.gradle.kts can't silently drop the check.
set -euo pipefail
cd "$(dirname "$0")/.."
fail=0
for variant in Debug Release; do
    for goal in assemble bundle; do
        pkg=package$variant
        [[ $goal == bundle ]] && pkg=package${variant}Bundle
        plan=$(./gradlew -q --dry-run ":app:$goal$variant")
        at() { grep -n "^:app:$1 " <<<"$plan" | head -n 1 | cut -d: -f1 || true; }
        pkg_line=$(at "$pkg")
        check_line=$(at "safetyGrepMergedManifest$variant")
        if [[ -z $pkg_line ]]; then
            echo "FAIL: $goal$variant has no $pkg task" >&2
            fail=1
        elif [[ -z $check_line || $check_line -gt $pkg_line ]]; then
            echo "FAIL: $goal$variant packages ($pkg) without safetyGrepMergedManifest$variant first" >&2
            fail=1
        else
            echo "ok: $goal$variant runs safetyGrepMergedManifest$variant before $pkg"
        fi
    done
done
exit $fail
