# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
"""The DLLs a Windows program asks for, read from its import tables.

    python pe_imports.py [--list] [--functions DLL]... FILE...

Prints every DLL of the import table and of the delay-import table with the number of functions
taken from it, and the functions themselves for the C runtime's mathematics (and for each DLL named
with --functions). Status 1 if one of them is a run-time library that Windows does not bring or that
comes from a compiler: Microsoft's vcruntime and msvcp, LLVM's libunwind and libc++, GCC's libgcc
and winpthread. With --list nothing is judged (a Microsoft build has them, of course).

Only the Python standard library; the format is Microsoft's published "PE Format".
"""

import argparse
import struct
import sys

FORBIDDEN = ("vcruntime", "msvcp", "libunwind", "libc++", "libgcc", "libwinpthread")
MATH = "api-ms-win-crt-math"
MACHINES = {0x14C: "x86", 0x8664: "x86-64", 0xAA64: "arm64"}
IMPORT, DELAY_IMPORT = 1, 13


class Pe:
    def __init__(self, data):
        self.data = data
        if data[:2] != b"MZ":
            raise ValueError("not a Windows program")
        header = self.u32(0x3C)
        if data[header : header + 4] != b"PE\0\0":
            raise ValueError("no PE header")
        self.machine, sections = struct.unpack_from("<HH", data, header + 4)
        size = struct.unpack_from("<H", data, header + 20)[0]
        optional = header + 24
        magic = struct.unpack_from("<H", data, optional)[0]
        if magic not in (0x10B, 0x20B):
            raise ValueError(f"unknown kind of PE file {magic:#x}")
        self.wide = magic == 0x20B
        self.base = struct.unpack_from("<Q" if self.wide else "<I", data, optional + (24 if self.wide else 28))[0]
        count = optional + (108 if self.wide else 92)
        self.directories = [
            struct.unpack_from("<II", data, count + 4 + 8 * i) for i in range(self.u32(count))
        ]
        # Of each section: its size and address in memory, its size and place in the file.
        self.sections = [
            struct.unpack_from("<IIII", data, optional + size + 40 * i + 8) for i in range(sections)
        ]

    def u32(self, at):
        return struct.unpack_from("<I", self.data, at)[0]

    def offset(self, rva):
        for size, address, stored, place in self.sections:
            if address <= rva < address + max(size, stored):
                if rva - address >= stored:
                    break
                return place + rva - address
        raise ValueError(f"address {rva:#x} is in no section of the file")

    def text(self, rva):
        at = self.offset(rva)
        return self.data[at : self.data.index(b"\0", at)].decode("ascii")

    def functions(self, rva):
        """The names in a list of imports; `#7` for one taken by its number."""
        at = self.offset(rva)
        step, form, by_number = (8, "<Q", 1 << 63) if self.wide else (4, "<I", 1 << 31)
        names = []
        while entry := struct.unpack_from(form, self.data, at)[0]:
            names.append(f"#{entry & 0xFFFF}" if entry & by_number else self.text(entry + 2))
            at += step
        return names

    def table(self, which, size):
        """The lines of a directory, as numbers, up to the empty one that ends it."""
        rva = self.directories[which][0] if which < len(self.directories) else 0
        if not rva:
            return
        at = self.offset(rva)
        while any(line := struct.unpack_from(f"<{size}I", self.data, at)):
            yield line
            at += 4 * size

    def imports(self):
        return [
            (self.text(name), self.functions(names or addresses))
            for names, _, _, name, addresses in self.table(IMPORT, 5)
        ]

    def delay_imports(self):
        found = []
        for kind, name, _, _, names, _, _, _ in self.table(DELAY_IMPORT, 8):
            # Old files hold addresses here, newer ones distances from the program's start.
            base = 0 if kind & 1 else self.base
            found.append((self.text(name - base), self.functions(names - base)))
        return found


def show(path, named):
    """Prints what `path` imports; returns the names of the DLLs."""
    with open(path, "rb") as f:
        pe = Pe(f.read())
    print(f"{path} ({MACHINES.get(pe.machine, hex(pe.machine))})")
    dlls = []
    for title, found in (("imports", pe.imports()), ("delay imports", pe.delay_imports())):
        print(f"  {title}: {len(found)} DLLs")
        for dll, functions in sorted(found, key=lambda entry: entry[0].lower()):
            dlls.append(dll)
            print(f"    {dll}: {len(functions)}")
            if dll.lower().startswith(MATH) or dll.lower() in named:
                print(f"      {', '.join(sorted(functions))}")
    return dlls


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    parser.add_argument("--list", action="store_true", help="only print, judge nothing")
    parser.add_argument("--functions", metavar="DLL", action="append", default=[])
    parser.add_argument("files", nargs="+", metavar="FILE")
    options = parser.parse_args()
    named = {name.lower() for name in options.functions}
    status = 0
    for path in options.files:
        dlls = show(path, named)
        if options.list:
            continue
        # A program without any import was not read right: Windows programs start through kernel32.
        if not dlls:
            print("  FAILED: no import found")
            status = 1
        bad = [dll for dll in dlls if dll.lower().startswith(FORBIDDEN)]
        if bad:
            print(f"  FAILED: a run-time library Windows does not bring: {', '.join(bad)}")
            status = 1
        else:
            print("  ok: no run-time library of a compiler")
        if any(dll.lower() == "msvcrt.dll" for dll in dlls):
            print("  note: msvcrt.dll, the old C library, not the Universal C Runtime")
    return status


if __name__ == "__main__":
    sys.exit(main())
