#!/usr/bin/env bash
# Android safety grep. Gradle runs it before every build (preBuild) and again
# on each variant's merged manifest before packaging; test-safety-grep.sh runs
# it against fixtures, one per rule. Ported from the Android spike.
#
# Usage:
#   safety-grep.sh [ROOT]             source rules over ROOT/app/src, plus
#                                     rule 5 on the source manifest
#                                     (ROOT defaults to this script's ../)
#   safety-grep.sh --manifest FILE    rule 5 only, on FILE (the merged
#                                     manifest, which also holds what
#                                     libraries add)
#
# Rules:
#   1. No USB control requests, alternate settings or configuration changes
#      anywhere in app/src.
#   2. The OUT endpoint (0x02, USB_DIR_OUT) only in usb/DacPipe.kt.
#   3. bulkTransfer only in usb/HidReader.kt and usb/DacPipe.kt.
#   4. UsbRequest only in usb/HidReader.kt and usb/DacPipe.kt.
#   5. No exported component except MainActivity, which carries the launcher
#      and USB attach filters. A component with an intent filter and no
#      android:exported counts as exported (the pre-Android 12 default).
#   6. MainActivity.kt never reads intent extras: it is the one exported
#      component, so any app can send it an intent.
#
# Prints one OK line on success. On failure prints the offending lines and
# "FAIL <rule>: ..." for each broken rule, and exits 1.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
fail=0

# Rule 5. Parses the manifest as XML so line breaks and attribute order
# can't hide a component.
check_manifest() {
    local manifest=$1
    # A missing or unparsable manifest fails here too (python exits 1).
    if ! python3 -I - "$manifest" <<'PY'
import sys
import xml.etree.ElementTree as ET

A = "{http://schemas.android.com/apk/res/android}"
ALLOWED = {".MainActivity", "dev.aldis.topcontrol.MainActivity"}
KINDS = ("activity", "activity-alias", "service", "receiver", "provider")

app = ET.parse(sys.argv[1]).getroot().find("application")
bad = []
for el in [] if app is None else list(app):
    if el.tag not in KINDS:
        continue
    exported = el.get(A + "exported")
    if exported == "true" or (exported is None and el.find("intent-filter") is not None):
        name = el.get(A + "name")
        if not (el.tag == "activity" and name in ALLOWED):
            bad.append(f"{el.tag} {name}")
for b in bad:
    print(f"{sys.argv[1]}: exported {b}")
sys.exit(1 if bad else 0)
PY
    then
        echo "FAIL 5: $manifest exports a component other than MainActivity, or could not be read" >&2
        fail=1
    fi
}

if [[ "${1:-}" == "--manifest" ]]; then
    [[ $# -eq 2 ]] || { echo "usage: $0 --manifest FILE" >&2; exit 2; }
    check_manifest "$2"
    [[ $fail -eq 0 ]] || exit 1
    echo "safety grep OK: $2 exports only MainActivity"
    exit 0
fi

root=${1:-$here/..}
cd "$root"
src=app/src
kt=$src/main/kotlin/dev/aldis/topcontrol
pipe=$kt/usb/DacPipe.kt
reader=$kt/usb/HidReader.kt
activity=$kt/MainActivity.kt

if grep -rnE 'controlTransfer|setInterface|setConfiguration' "$src"; then
    echo "FAIL 1: control request, setInterface or setConfiguration in $src" >&2
    fail=1
fi
if grep -rnE 'USB_DIR_OUT|0x02' "$src" | grep -v "^$pipe:"; then
    echo "FAIL 2: OUT endpoint named outside $pipe" >&2
    fail=1
fi
if grep -rn 'bulkTransfer' "$src" | grep -vE "^($pipe|$reader):"; then
    echo "FAIL 3: bulkTransfer outside $reader and $pipe" >&2
    fail=1
fi
if grep -rn 'UsbRequest' "$src" | grep -vE "^($pipe|$reader):"; then
    echo "FAIL 4: UsbRequest outside $reader and $pipe" >&2
    fail=1
fi
check_manifest "$src/main/AndroidManifest.xml"
if [[ -f $activity ]] && grep -niE 'extra' "$activity"; then
    echo "FAIL 6: $activity reads (or names) intent extras" >&2
    fail=1
fi

[[ $fail -eq 0 ]] || exit 1
echo "safety grep OK: no control requests; OUT endpoint only in DacPipe.kt; bulkTransfer and UsbRequest only in HidReader.kt and DacPipe.kt; only MainActivity exported, and it reads no intent extras"
