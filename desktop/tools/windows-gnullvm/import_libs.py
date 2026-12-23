# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
"""Writes the import libraries of Windows' own DLLs that the gnullvm toolchain does not bring.

    python import_libs.py x86_64|aarch64 FOLDER

Two crates ask the linker for a system DLL by name (`#[link(name = "gdi32")]`): clipboard-win for
shell32, gdi32 and advapi32, and glutin_wgl_sys for opengl32. With Microsoft's toolchain the
Windows SDK answers. Rust's gnullvm toolchain has the libraries its standard library needs and
these four are not among them; every other crate describes its imports to rustc itself.

An import library holds no code: for each function its name and the DLL it is in, in the "short"
form of Microsoft's published PE format (`Import Library Format`), from which the linker writes the
import table. So the lists below, taken from the two crates' declarations, are all there is to it.
"""

import os
import struct
import sys

MACHINES = {"x86_64": 0x8664, "aarch64": 0xAA64}
LIBRARIES = {
    # clipboard-win 5.5.0, src/sys.rs
    "shell32": ["DragQueryFileW"],
    "gdi32": [
        "CreateDIBitmap",
        "DeleteEnhMetaFile",
        "GetDIBits",
        "GetObjectW",
        "SetEnhMetaFileBits",
    ],
    "advapi32": ["ImpersonateAnonymousToken", "RevertToSelf"],
    # glutin_wgl_sys 0.6.1: the functions of WGL 1.0 it declares that opengl32.dll exports
    "opengl32": [
        "wglCopyContext",
        "wglCreateContext",
        "wglCreateLayerContext",
        "wglDeleteContext",
        "wglDescribeLayerPlane",
        "wglGetCurrentContext",
        "wglGetCurrentDC",
        "wglGetLayerPaletteEntries",
        "wglGetProcAddress",
        "wglMakeCurrent",
        "wglRealizeLayerPalette",
        "wglSetLayerPaletteEntries",
        "wglShareLists",
        "wglSwapLayerBuffers",
        "wglUseFontBitmapsA",
        "wglUseFontBitmapsW",
        "wglUseFontOutlinesA",
        "wglUseFontOutlinesW",
    ],
}


def short_import(machine, dll, function):
    """One member: the function is code (type 0) and is found by its name as written (1 << 2)."""
    names = function.encode() + b"\0" + dll.encode() + b"\0"
    return struct.pack("<HHHHIIHH", 0, 0xFFFF, 0, machine, 0, len(names), 0, 1 << 2) + names


def member(name, data):
    head = f"{name:<16}{0:<12}{0:<6}{0:<6}{644:<8}{len(data):<10}`\n".encode()
    return head + data + b"\n" * (len(data) % 2)


def import_library(machine, dll, functions):
    """An `ar` archive with its index: which member has which symbol."""
    members = [member(f"{dll}/", short_import(machine, dll, name)) for name in functions]
    symbols = [prefix + name for name in functions for prefix in ("", "__imp_")]
    names = b"".join(symbol.encode() + b"\0" for symbol in symbols)
    size = 4 + 4 * len(symbols) + len(names)
    at = len(b"!<arch>\n") + 60 + size + size % 2
    offsets = []
    for data in members:
        offsets += [at, at]
        at += len(data)
    index = struct.pack(f">I{len(offsets)}I", len(offsets), *offsets) + names
    return b"!<arch>\n" + member("/", index) + b"".join(members)


def main(arch, folder):
    os.makedirs(folder, exist_ok=True)
    for name, functions in LIBRARIES.items():
        path = os.path.join(folder, f"lib{name}.a")
        with open(path, "wb") as f:
            f.write(import_library(MACHINES[arch], f"{name}.dll", functions))
        print(f"{path}: {len(functions)} functions of {name}.dll")


if __name__ == "__main__":
    if len(sys.argv) != 3 or sys.argv[1] not in MACHINES:
        sys.exit(__doc__)
    main(*sys.argv[1:])
