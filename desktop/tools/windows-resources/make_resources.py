#!/usr/bin/env python3
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
"""Builds what Windows shows for latentjam.exe: its icon and its manifest.

Writes, under desktop/app/windows:
  latentjam.ico  the icon as a file (for an installer and shortcuts)
  latentjam.res  the same icon and latentjam.exe.manifest as a compiled resource file

The linker takes a .res file as it is, so a build needs no resource compiler and no extra crate;
app/build.rs hands it over. Both outputs are committed. Run this again after a change of
branding/logo.svg or of the manifest:

  python3 desktop/tools/windows-resources/make_resources.py

Needs rsvg-convert (librsvg) and Pillow, on the developer's machine only.
"""

import io
import struct
import subprocess
import sys
from pathlib import Path

from PIL import Image

DESKTOP = Path(__file__).resolve().parents[2]
LOGO = DESKTOP.parent / "branding" / "logo.svg"
OUT = DESKTOP / "app" / "windows"
MANIFEST = OUT / "latentjam.exe.manifest"

# What Explorer, the taskbar and the title bar ask for at 100 % to 250 % scaling.
SIZES = [16, 20, 24, 32, 40, 48, 64, 256]

RT_ICON, RT_GROUP_ICON, RT_MANIFEST = 3, 14, 24
ICON_GROUP_ID = 1  # the lowest id is the icon Explorer shows for the file
MANIFEST_ID = 1  # 1 is the id Windows reads for a program
LANG_EN_US = 0x0409


def render(size: int) -> Image.Image:
    png = subprocess.run(
        ["rsvg-convert", "-w", str(size), "-h", str(size), str(LOGO)],
        check=True,
        capture_output=True,
    ).stdout
    image = Image.open(io.BytesIO(png)).convert("RGBA")
    assert image.size == (size, size), image.size
    return image


def icon_image(image: Image.Image) -> bytes:
    """One picture of an icon: PNG at 256, an uncompressed bitmap below (what old code expects)."""
    size = image.width
    if size >= 256:
        out = io.BytesIO()
        image.save(out, "PNG", optimize=True)
        return out.getvalue()
    header = struct.pack("<IiiHHIIiiII", 40, size, size * 2, 1, 32, 0, 0, 0, 0, 0, 0)
    rows = [image.crop((0, y, size, y + 1)) for y in reversed(range(size))]  # bottom row first
    colour = b"".join(row.tobytes("raw", "BGRA") for row in rows)
    mask_row = (size + 31) // 32 * 4
    mask = b""
    for row in rows:
        bits = bytearray(mask_row)
        for x, alpha in enumerate(row.getchannel("A").tobytes()):
            if alpha == 0:
                bits[x // 8] |= 0x80 >> (x % 8)
        mask += bytes(bits)
    return header + colour + mask


def directory_entry(size: int, data_len: int) -> bytes:
    side = 0 if size >= 256 else size
    return struct.pack("<BBBBHHI", side, side, 0, 0, 1, 32, data_len)


def ico(images: list[tuple[int, bytes]]) -> bytes:
    out = struct.pack("<HHH", 0, 1, len(images))
    offset = 6 + 16 * len(images)
    for size, data in images:
        out += directory_entry(size, len(data)) + struct.pack("<I", offset)
        offset += len(data)
    return out + b"".join(data for _, data in images)


def resource(kind: int, ident: int, data: bytes, flags: int = 0x1030, lang: int = LANG_EN_US) -> bytes:
    """One entry of a .res file, type and name both numbers."""
    header = struct.pack("<IIHHHHIHHII", len(data), 32, 0xFFFF, kind, 0xFFFF, ident, 0, flags, lang, 0, 0)
    return header + data + b"\0" * (-len(data) % 4)


def res(images: list[tuple[int, bytes]], manifest: bytes) -> bytes:
    out = resource(0, 0, b"", flags=0, lang=0)  # every .res file starts with this empty entry
    group = struct.pack("<HHH", 0, 1, len(images))
    for ident, (size, data) in enumerate(images, start=1):
        out += resource(RT_ICON, ident, data)
        group += directory_entry(size, len(data)) + struct.pack("<H", ident)
    out += resource(RT_GROUP_ICON, ICON_GROUP_ID, group)
    out += resource(RT_MANIFEST, MANIFEST_ID, manifest)
    return out


def main() -> int:
    images = [(size, icon_image(render(size))) for size in SIZES]
    (OUT / "latentjam.ico").write_bytes(ico(images))
    (OUT / "latentjam.res").write_bytes(res(images, MANIFEST.read_bytes()))
    for name in ("latentjam.ico", "latentjam.res"):
        print(f"{name}: {(OUT / name).stat().st_size} bytes")
    return 0


if __name__ == "__main__":
    sys.exit(main())
