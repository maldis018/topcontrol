#!/usr/bin/env python3
"""Build packaging/macos/AppIcon.icns from assets/icon.svg.

macOS app icons sit on a 1024 px canvas with the artwork's body at about
824 px, centered, so they line up with other Dock icons; the SVG's own
artwork fills the canvas edge to edge, so it is rendered smaller and padded.
Each size is rasterized from the SVG at about twice its pixel size, then
resized down (never upscaled from a smaller PNG), and stored as PNG inside
the .icns. Needs ImageMagick (`magick`) with SVG support; runs on
Linux or macOS. Rerun it whenever assets/icon.svg changes and commit the
result.

Usage: python3 packaging/macos/make-icns.py
"""

import struct
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SVG = ROOT / "assets" / "icon.svg"
OUT = ROOT / "packaging" / "macos" / "AppIcon.icns"

# The SVG is 64 units wide. Its rounded square is 57 units (3.5 to 60.5)
# with a 3-unit stroke, so the visible body spans 60 of them (2 to 62).
SVG_UNITS = 64
BODY_UNITS = 60
BODY_FRACTION = 824 / 1024

# (icns chunk type, pixel size), PNG payloads. See Apple's iconutil formats.
CHUNKS = [
    (b"icp4", 16),
    (b"icp5", 32),
    (b"ic11", 32),  # 16@2x
    (b"ic12", 64),  # 32@2x
    (b"ic07", 128),
    (b"ic13", 256),  # 128@2x
    (b"ic08", 256),
    (b"ic14", 512),  # 256@2x
    (b"ic09", 512),
    (b"ic10", 1024),  # 512@2x
]


def render(size: int, tmp: Path) -> bytes:
    art = round(size * BODY_FRACTION * SVG_UNITS / BODY_UNITS)
    out = tmp / f"{size}.png"
    subprocess.run(
        [
            "magick",
            "-background", "none",
            "-density", str(max(72, 72 * art // SVG_UNITS * 2)),
            str(SVG),
            "-resize", f"{art}x{art}",
            "-gravity", "center",
            "-extent", f"{size}x{size}",
            "-strip",
            f"PNG32:{out}",
        ],
        check=True,
    )
    return out.read_bytes()


def main() -> int:
    with tempfile.TemporaryDirectory() as d:
        tmp = Path(d)
        cache: dict[int, bytes] = {}
        body = b""
        for kind, size in CHUNKS:
            if size not in cache:
                cache[size] = render(size, tmp)
            png = cache[size]
            body += kind + struct.pack(">I", 8 + len(png)) + png
    OUT.write_bytes(b"icns" + struct.pack(">I", 8 + len(body)) + body)
    print(f"wrote {OUT.relative_to(ROOT)} ({OUT.stat().st_size} bytes)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
