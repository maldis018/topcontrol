#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# dependencies = ["resvg-py==0.5.0", "pillow==13.0.0"]
# ///
"""Build the app icons from assets/icon.svg.

Writes packaging/macos/AppIcon.icns and packaging/linux/icons/<size>.png.
Rerun it whenever assets/icon.svg changes and commit the results. Renders
with resvg (the renderer the tray icon uses), so it runs on Linux or macOS
with only uv installed.

Linux PNGs are the SVG as drawn, edge to edge.

macOS app icons sit on a 1024 px canvas with the artwork's body at about
824 px, centered, so they line up with other Dock icons; the SVG's artwork
fills its canvas, so the macOS sizes draw it on a larger canvas. Chunk
types follow what Apple's iconutil writes: the 16 and 32 px sizes as raw
ARGB (ic04, ic05), everything else as PNG. Finder draws PNG data in the
older icp4/icp5 chunks as garbage at small sizes, so those are not used.

Usage: uv run packaging/make-icons.py
"""

import io
import re
import struct
import sys
from pathlib import Path

import resvg_py
from PIL import Image

ROOT = Path(__file__).resolve().parents[1]
SVG = ROOT / "assets" / "icon.svg"
ICNS = ROOT / "packaging" / "macos" / "AppIcon.icns"
LINUX_DIR = ROOT / "packaging" / "linux" / "icons"
# scripts/install-gui.sh installs these sizes.
LINUX_SIZES = [16, 22, 24, 32, 48, 64, 128, 256]

# The SVG is 64 units wide; its rounded square spans 60 of them (2 to 62).
SVG_UNITS = 64
BODY_UNITS = 60
BODY_FRACTION = 824 / 1024

# (icns chunk type, pixel size, format). See Apple's iconutil formats.
ICNS_CHUNKS = [
    (b"ic04", 16, "argb"),
    (b"ic05", 32, "argb"),
    (b"ic11", 32, "png"),  # 16@2x
    (b"ic12", 64, "png"),  # 32@2x
    (b"ic07", 128, "png"),
    (b"ic13", 256, "png"),  # 128@2x
    (b"ic08", 256, "png"),
    (b"ic14", 512, "png"),  # 256@2x
    (b"ic09", 512, "png"),
    (b"ic10", 1024, "png"),  # 512@2x
]


def mac_svg(src: str) -> str:
    """The icon on a canvas padded to Apple's grid."""
    canvas = BODY_UNITS / BODY_FRACTION
    pad = (canvas - SVG_UNITS) / 2
    viewbox = f'viewBox="{-pad:.4f} {-pad:.4f} {canvas:.4f} {canvas:.4f}"'
    svg, n = re.subn(r'viewBox="0 0 64 64"', viewbox, src, count=1)
    if n != 1:
        raise SystemExit(f"{SVG.relative_to(ROOT)}: viewBox is not 0 0 64 64")
    return svg


def render(svg: str, size: int) -> Image.Image:
    png = resvg_py.svg_to_bytes(svg_string=svg, width=size, height=size)
    img = Image.open(io.BytesIO(bytes(png))).convert("RGBA")
    if img.size != (size, size):
        raise SystemExit(f"rendered {img.size}, wanted {size}x{size}")
    return img


def png_bytes(img: Image.Image) -> bytes:
    buf = io.BytesIO()
    img.save(buf, "PNG", optimize=True)
    return buf.getvalue()


def packbits(data: bytes) -> bytes:
    """icns RLE: 0x00..0x7f copy n+1 bytes, 0x80..0xff repeat one byte n-125 times."""
    out = bytearray()
    i, n = 0, len(data)
    while i < n:
        j = i
        while j < n and j - i < 130 and data[j] == data[i]:
            j += 1
        if j - i >= 3:
            out += bytes([0x80 + j - i - 3, data[i]])
            i = j
            continue
        start = i
        while i < n and i - start < 128:
            if i + 2 < n and data[i] == data[i + 1] == data[i + 2]:
                break
            i += 1
        out.append(i - start - 1)
        out += data[start:i]
    return bytes(out)


def argb_bytes(img: Image.Image) -> bytes:
    # "ARGB", then the A, R, G and B planes, each run-length encoded.
    # Straight (not premultiplied) color, as iconutil writes it.
    r, g, b, a = img.split()
    return b"ARGB" + b"".join(packbits(p.tobytes()) for p in (a, r, g, b))


def write_icns(src: str) -> None:
    svg = mac_svg(src)
    images: dict[int, Image.Image] = {}
    body = b""
    for kind, size, fmt in ICNS_CHUNKS:
        if size not in images:
            images[size] = render(svg, size)
        data = png_bytes(images[size]) if fmt == "png" else argb_bytes(images[size])
        body += kind + struct.pack(">I", 8 + len(data)) + data
    ICNS.write_bytes(b"icns" + struct.pack(">I", 8 + len(body)) + body)
    print(f"wrote {ICNS.relative_to(ROOT)} ({ICNS.stat().st_size} bytes)")


def write_linux(src: str) -> None:
    LINUX_DIR.mkdir(parents=True, exist_ok=True)
    for size in LINUX_SIZES:
        out = LINUX_DIR / f"{size}.png"
        out.write_bytes(png_bytes(render(src, size)))
        print(f"wrote {out.relative_to(ROOT)}")


def main() -> int:
    src = SVG.read_text()
    write_icns(src)
    write_linux(src)
    return 0


if __name__ == "__main__":
    sys.exit(main())
