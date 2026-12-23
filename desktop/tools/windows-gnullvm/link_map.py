# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
"""What the linker put into a program besides Rust's own objects, from LLD's map of it.

    python link_map.py MAP FOLDER...

MAP is what LLD writes with `-Map=`. It names the object of every piece of the program, but not the
archive the object came from, so the archives (`*.a`, `*.lib`, `*.rlib`) and loose objects (`*.o`) in the
FOLDERs are read too and each object is looked up in them; FOLDERs are those the linker was given.
Printed for each: the archives that have an object of this name, its pieces and bytes in the
program, and the names the map gives there. Import libraries leave no piece of their own: what is
taken from them is in the import table (pe_imports.py).

It judges nothing: which licence each of these objects is under is for a person to read. Status 1
only when the map holds no object at all, or no Rust one: then it was not read right.
"""

import os
import re
import sys

# " Address  Size     Align Out     In      Symbol", the first three of them numbers.
LINE = re.compile(r"^([0-9a-f]{8,16}) ([0-9a-f]{8,16}) +(\d+) (\s*)(.*)$")
PIECE = re.compile(r"^(.*):\(([^()]*)\)$")
# What rustc names its objects, and the one it writes for the linker's own use.
RUST = re.compile(r"(\.rcgu\.o|[\\/]symbols\.o)$")
# LLD's own name for what it makes of app/windows/latentjam.res.
RESOURCES = "internal .obj file created from .res files"
SHOWN = 12


def base(path):
    return re.split(r"[\\/]", path)[-1]


def read_map(path):
    """{object: [pieces, bytes, {names}]}, in the map's order."""
    objects, now = {}, None
    with open(path, encoding="utf-8", errors="replace") as f:
        for line in f:
            found = LINE.match(line.rstrip("\n"))
            if not found:
                continue
            size, margin, rest = int(found[2], 16), len(found[4]), found[5]
            piece = PIECE.match(rest)
            if margin and piece:
                now = objects.setdefault(piece[1], [0, 0, {}])
                now[0] += 1
                now[1] += size
            elif margin and now is not None:
                now[2][rest] = None
            else:
                now = None
    return objects


def members(path):
    """The names of the objects in an `ar` archive."""
    names, found = b"", []
    with open(path, "rb") as f:
        if f.read(8) != b"!<arch>\n":
            return found
        while len(head := f.read(60)) == 60:
            name, size = head[:16].decode("latin-1").rstrip(), int(head[48:58])
            if name == "//":
                names = f.read(size)
            elif name.startswith("#1/"):
                length = int(name[3:])
                found.append(f.read(length).rstrip(b"\0").decode("utf-8", "replace"))
                f.seek(size - length, 1)
            else:
                if name not in ("/", "/SYM64/"):
                    if name[:1] == "/" and name[1:].isdigit():
                        end = re.compile(rb"/?[\n\0]").search(names, int(name[1:]))
                        name = names[int(name[1:]) : end.start() if end else None].decode("utf-8", "replace")
                    found.append(name[:-1] if name.endswith("/") else name)
                f.seek(size, 1)
            f.seek(size % 2, 1)
    return found


def main(path, folders):
    where = {}
    for folder in folders:
        for name in sorted(os.listdir(folder)) if os.path.isdir(folder) else []:
            full = os.path.join(folder, name)
            if name.endswith((".a", ".lib", ".rlib")):
                for member in members(full):
                    where.setdefault(base(member).lower(), {})[name] = None
            elif name.endswith((".o", ".obj")):
                where.setdefault(name.lower(), {})["(not in an archive)"] = None
    objects = read_map(path)
    rust = [name for name in objects if RUST.search(name)]
    rust_bytes = sum(objects[name][1] for name in rust)
    print(f"{path}: {len(objects)} objects, {len(rust)} of them rustc's ({rust_bytes} bytes)")
    others = {}
    for name in objects:
        if name not in rust:
            source = " or ".join(where.get(base(name).lower(), {})) or "source not found in the folders"
            if name == RESOURCES:
                source = "the program's icon and manifest"
            others.setdefault(source, []).append(name)
    for source in sorted(others):
        print(f"\n{source}: {len(others[source])} objects")
        for name in sorted(others[source]):
            pieces, size, symbols = objects[name]
            names = list(symbols)
            more = f" and {len(names) - SHOWN} more" if len(names) > SHOWN else ""
            print(f"  {name}: {pieces} pieces, {size} bytes: {', '.join(names[:SHOWN])}{more}")
    if not rust:
        print("\nFAILED: no object of rustc in the map")
        return 1
    return 0


if __name__ == "__main__":
    if len(sys.argv) < 3:
        sys.exit(__doc__)
    sys.exit(main(sys.argv[1], sys.argv[2:]))
