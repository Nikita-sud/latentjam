#!/usr/bin/env python3
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
#
# Writes two files into desktop/, both shipped with the app's packages:
#
# - THIRD-PARTY-LICENSES.md: every crate linked into the `latentjam` binary (normal dependencies
#   only; build scripts and proc macros are listed apart because they run at build time), per
#   target, with the licence each crate declares and, where it offers a choice, the one the app
#   takes; then the code ported from other projects and the bundled assets.
# - THIRD-PARTY-NOTICES.txt: the texts those require. For every crate whose code is in the program
#   (and every proc macro or code generator whose output is), the licence, copyright, notice and
#   authors files the crate itself publishes, word for word, each distinct text once with the
#   crates that ship it; the Apache License 2.0 once. A crate that publishes no licence file gets the
#   one of a crate of the same repository and version family if one is in the build, else the
#   standard text of its declared licence, marked as such and with the authors its manifest names:
#   no copyright line is made up. Then the notices of the ported code and the bundled assets.
#
# Everything comes from `cargo metadata --locked` and the crates' published sources (cargo's
# registry), so any machine writes the same bytes. Run from anywhere:
#
#   python3 desktop/tools/third_party_licenses.py           # writes both files
#   python3 desktop/tools/third_party_licenses.py --check   # writes nothing; status 1 if stale
#
# It exits with status 1 when a crate offers no permissive licence (no exception is made for any
# crate), when a crate has a licence file in a subfolder nobody has looked at yet (see DEEP and
# SKIP), when a licence cannot be given any text, or when the copyleft check finds anything it has
# no stated exception for (see COPYLEFT_EXCEPTIONS): a crate of the program that declares a
# copyleft licence, ships the text of one, compiles a Wayland protocol description that names one
# or embeds a text file that names one, or a copyleft text among those the notices print.
#
# LatentJam's stand-ins for two crates.io crates (patches/, see STANDINS) are ours, not third-party
# crates: they are described apart, with the notice of the third-party file one of them compiles.
import hashlib
import json
import re
import subprocess
import sys
import textwrap
from pathlib import Path

DESKTOP = Path(__file__).resolve().parents[1]
LIST_FILE = "THIRD-PARTY-LICENSES.md"
NOTICES_FILE = "THIRD-PARTY-NOTICES.txt"

# Every target the app is built for; a crate is listed under a platform if any of its targets links it.
TARGETS = [
    ("Linux", "aarch64-unknown-linux-gnu"),
    ("Linux", "x86_64-unknown-linux-gnu"),
    ("Windows", "x86_64-pc-windows-gnullvm"),
    ("Windows", "aarch64-pc-windows-gnullvm"),
    ("macOS", "aarch64-apple-darwin"),
]
PLATFORMS = ["Linux", "Windows", "macOS"]
# Licences that need nothing beyond keeping the notice.
PERMISSIVE = {
    "MIT", "MIT-0", "Apache-2.0", "BSD-2-Clause", "BSD-3-Clause", "ISC", "Zlib", "Unicode-3.0",
    "Unicode-DFS-2016", "BSL-1.0", "0BSD", "CC0-1.0", "Unlicense", "Apache-2.0 WITH LLVM-exception",
}
# Where a crate offers a choice, the app takes Apache-2.0, then MIT, then the first other permissive
# one the expression names; among those, one whose text the crate publishes wins over one it does not.
PREFERENCE = {"Apache-2.0": 0, "MIT": 1}

# Build-time crates whose output is compiled into the program besides the proc macros (whose
# expansions always are): their texts ship too.
GENERATORS = {
    "gl_generator": "writes glutin_wgl_sys's OpenGL bindings at build time",
    "khronos_api": "the Khronos XML registry gl_generator writes those bindings from",
}

# Licence files below a crate's top folder. Each one found must be in DEEP (it ships with the
# crate's texts) or under a SKIP prefix (it does not, for the reason given).
DEEP = {
    ("iced_core", "src/layout/DRUID_LICENSE"):
        "the licence of the layout code in src/layout/, which its files say follows druid's",
    ("rfd", "src/backend/xdg_desktop_portal/window_identifier/LICENSE"):
        "the licence of the code in src/backend/xdg_desktop_portal/window_identifier/",
    ("tracing-core", "src/spin/LICENSE"):
        "the licence of src/spin/, a copy of spin 0.5.2 the crate compiles only without its std feature",
    ("wayland-protocols", "protocols/COPYING"):
        "the licence file of the protocol descriptions in protocols/, which the crate compiles",
}
SKIP = {
    ("cosmic-text", "fonts/"): "fonts of the crate's examples; the crate does not embed them",
    ("fontdb", "tests/"): "test data",
    ("harfrust", "scripts/"): "a script that generates tables; not compiled",
    ("ttf-parser", "tests/"): "test data",
}

# Our own crates that stand in for crates.io crates of the same name, through the
# [patch.crates-io] table of Cargo.toml (patches/README.md says what is in them and why). They are
# not third-party crates, so they are not in the tables; what they compile that is not ours, and
# what of theirs comes from elsewhere, is said here.
PATCHES = "patches"
STANDINS = {
    "wayland-protocols-plasma": (
        "winit's Wayland code uses one protocol of the crates.io crate, KWin's blur; this one generates"
        " only that, from protocols/blur.xml, LatentJam's own description of the wire format of KWin's"
        " blur protocol: the names, versions, argument types and order of the requests follow KWin's"
        " protocol so that a compositor that speaks it and the program understand each other, and the text is"
        " LatentJam's. All of it is LatentJam's code under Apache-2.0; no third-party text."),
    "wayland-protocols-misc": (
        "smithay-client-toolkit uses one protocol of the crates.io crate, input-method-unstable-v2;"
        " this one generates only that, from protocols/input-method-unstable-v2.xml, an unchanged copy"
        " of the file in wayland-protocols-misc 0.3.12, under the MIT licence of its copyright block"
        "; THIRD-PARTY-NOTICES.txt prints that block. The crate's own code is LatentJam's, under Apache-2.0."),
}

# The copyleft check. The program must not contain code under a copyleft licence: no crate whose
# code is in it may declare one, ship the text of one or compile a protocol description that names
# one, unless it is named here with the reason it is not a problem. Anything else fails the script.
COPYLEFT_IDS = re.compile(r"^(A?GPL|LGPL|MPL|EPL|CDDL|EUPL|OSL|CECILL|SSPL|CPAL|CPL|RPL|QPL|Sleepycat"
                          r"|CC-BY-SA|CC-BY-NC-SA|ODbL)", re.I)
COPYLEFT_TEXT = re.compile(
    r"(?i:GNU (LESSER |LIBRARY |AFFERO )?GENERAL PUBLIC LICENSE)|Mozilla Public License,? [Vv]ersion"
    r"|MOZILLA PUBLIC LICENSE|Eclipse Public License|ECLIPSE PUBLIC LICENSE"
    r"|COMMON DEVELOPMENT AND DISTRIBUTION LICENSE|EUROPEAN UNION PUBLIC LICEN[CS]E"
    r"|Open Software License|CeCILL|Server Side Public License"
    r"|SPDX-License-Identifier:\s*(A?GPL|LGPL|MPL|EPL|CDDL|EUPL|OSL|CECILL|SSPL)")
COPYLEFT_EXCEPTIONS = {
    "self_cell": "declares Apache-2.0 OR GPL-2.0-only; the app takes Apache-2.0, and its"
                 " LICENSE-GPLv2 file is not shipped",
}

PORTED = """## Ported code

Some crates of this workspace are ports of other projects' code; `PORTED-CODE.md` lists them with their
authors. Their notices travel with the binary; the full texts are in `THIRD-PARTY-NOTICES.txt`.

- `lj-map` (`tsne/sptree.rs`, `tsne/status.rs`), ported from qdtsne `SPTree.hpp` and `Status.hpp`,
  (c) 2014 Laurens van der Maaten, Delft University of Technology: BSD-4-Clause. "This product includes
  software developed by the Delft University of Technology." The phone apps ship the same code under the
  same notice (`MAP-NATIVE-NOTICES.txt`).
- `lj-map` (`knn/`, `tsne/gaussian.rs`, `tsne/symmetrize.rs`, `tsne/mod.rs`, `parallel.rs`), ported from
  knncolle, qdtsne and subpar, (c) 2021, 2023 Aaron Lun: MIT.
- `lj-map` (`nth_element.rs`), ported from libc++ (LLVM 18): Apache-2.0 WITH LLVM-exception.
- `lj-codec-opus`, ported from libopus 1.3.1: BSD-3-Clause (`crates/lj-codec-opus/COPYING.libopus`).
- `lj-codec-alac` (`rice.rs`, `predictor.rs`, `frame.rs`, `bits.rs`, `config.rs`), derived from Apple's
  Lossless Audio Codec sources, (c) 2011 Apple Inc.: Apache-2.0.
- `lj-dsp` (`biquad.rs`), derived from Signalsmith DSP 1.7.0, (c) 2021 Geraint Luff / Signalsmith Audio
  Ltd.: MIT; `lj-dsp` (`ebur128.rs`), derived from libebur128 1.2.6, (c) 2011 Jan Kokemüller: MIT.
- `lj-smart` (`kt/fdlibm.rs`: `pow`, `expm1`, `tanh`) and `lj-map` (`kt/fdlibm.rs`: `exp`, `log`), ported
  from fdlibm's C sources as in FreeBSD's msun (`e_pow.c`, `e_exp.c`: (c) 2004; `s_expm1.c`, `s_tanh.c`,
  `e_log.c`: (c) 1993 Sun Microsystems, Inc.): "Permission to use, copy, modify, and distribute this
  software is freely granted, provided that this notice is preserved." The notices are kept in the two
  files' headers.
- `lj-infer`: `ops/mathfn.rs` (`erf`, `logistic`, the softmax exponential) follows ONNX Runtime's MLAS
  kernels, and the order of the float steps elsewhere (`matmul.rs`, `nn.rs`, `quant.rs`, `qconv.rs`,
  `requant.rs`) is ONNX Runtime's and MLAS's, (c) Microsoft Corporation: MIT. `ops/q4.rs` and
  `ops/requant.rs` repeat the float steps of Arm KleidiAI's kernels, (c) Arm Limited and/or its
  affiliates: Apache-2.0. `log` takes its range reduction from Julien Pommier's `sse_mathfun.h`, (c) 2007
  Julien Pommier: zlib; the notice is kept in the module header.
- `lj-playback` (`random.rs`) reproduces Kotlin's `XorWowRandom` to the bit, and several crates (`kt.rs`,
  `kt/`, `kotlin.rs` modules) reproduce Kotlin standard library behaviours; the Kotlin standard library is
  (c) JetBrains s.r.o. and Kotlin Programming Language contributors: Apache-2.0.

## Unicode data

`lj-analysis` (`unicode/tables.rs`), `lj-library` (`text_unicode/tables.rs`), `lj-playback`
(`search_fold/tables.rs`), `lj-history` (`kotlin.rs`) and `lj-library` (`kt_chars_table.rs`,
`kt_sigma_table.rs`) embed tables generated from the Unicode Character Database 15.0 (through Python's
`unicodedata`, a JDK 21's `java.lang.Character`, or, for `kt_sigma_table.rs`, the answers of a JDK 21's
`String.toLowerCase`), (c) Unicode, Inc.: Unicode License V3 (text in `THIRD-PARTY-NOTICES.txt`).

`lj-ui` (`i18n/mod.rs`) writes the window's numbers and picks its plural forms by rules of the Unicode
Common Locale Data Repository (CLDR: `supplemental/plurals.xml`, and each language's grouping separator,
minimum grouping digits and percent pattern), (c) Unicode, Inc.: Unicode License V3 (same text).
"""

BUNDLED = """## Bundled assets

Files embedded in the `lj-ui` crate (and so in the binary), not crates:

- Roboto 3.015, variable font `Roboto[wdth,wght].ttf` from google/fonts (commit 1c627bfa, `ofl/roboto/`),
  (c) 2011 The Roboto Project Authors: SIL Open Font License 1.1
  (`crates/lj-ui/assets/fonts/OFL.txt`).
- Material Symbols Rounded, 57 SVG icons from google/material-design-icons (commit 10ecc147,
  `symbols/web/`), (c) Google: Apache-2.0 (`crates/lj-ui/assets/icons/LICENSE`); and
  `chevron_left.svg`, made here from `chevron_right.svg` by mirroring its path (same licence).
"""

SYSTEM_LIBRARIES = """Not crates, but loaded by the Linux binary at run time from the system: `libasound.so.2`
(alsa-lib, LGPL-2.1+, linked dynamically through the `alsa-sys` crate), and, opened with dlopen when
present: libdbus-1 (folder dialog portal), libxkbcommon, libX11/libxcb, libwayland-client, libvulkan,
libEGL/libGL. None of them is shipped with the app."""


WINDOWS_OBJECTS = "tools/windows-gnullvm/objects.txt"


def windows_objects():
    """{licence: [source files]} of the C libraries' objects in the Windows program (objects.txt)."""
    found = {}
    for line in read(WINDOWS_OBJECTS).split("\n"):
        if line.strip() and not line.startswith("#"):
            _, source, licence = line.split()
            files = found.setdefault(licence, [])
            if source not in files:
                files.append(source)
    if set(found) != {"public-domain", "ZPL-2.1", "Apache-2.0-WITH-LLVM-exception"}:
        sys.exit(f"{WINDOWS_OBJECTS} names other licences than the notices explain: {', '.join(found)}")
    return found


def windows_section():
    files = windows_objects()
    names = lambda licence: ", ".join(f"`{f}`" for f in files[licence])
    return "\n".join([
        "## Start-up code and unwinder of the Windows program\n",
        wrap("Not crates: small parts of two C libraries that the Rust toolchain for Windows"
             " (`*-pc-windows-gnullvm`) brings and its linker puts into the program."
             f" `{WINDOWS_OBJECTS}` lists every object, and the build fails if the program holds another.",
             "") + "\n",
        wrap("- mingw-w64 runtime (commit 287a0d4d), the program's start-up code. Public domain:"
             f" {names('public-domain')}. Zope Public License 2.1, the package's own:"
             f" {names('ZPL-2.1')}.", "  "),
        wrap("- LLVM libunwind (LLVM 21.1.5): Apache-2.0 WITH LLVM-exception:"
             f" {names('Apache-2.0-WITH-LLVM-exception')}.", "  "),
    ]) + "\n"


def choices(expr):
    """The ways an SPDX expression can be satisfied, each a list of licences that must all be
    kept: `(A OR B) AND C` gives [[A, C], [B, C]]. A `/` (old manifests) counts as OR."""
    tokens = re.findall(r"\(|\)|[^\s()]+", expr.replace("/", " OR "))
    pos = 0

    def parse_or():
        nonlocal pos
        alts = parse_and()
        while pos < len(tokens) and tokens[pos] == "OR":
            pos += 1
            alts = alts + parse_and()
        return alts

    def parse_and():
        nonlocal pos
        alts = parse_atom()
        while pos < len(tokens) and tokens[pos] == "AND":
            pos += 1
            right = parse_atom()
            alts = [a + b for a in alts for b in right]
        return alts

    def parse_atom():
        nonlocal pos
        if tokens[pos] == "(":
            pos += 1
            alts = parse_or()
            pos += 1  # ")"
            return alts
        name = tokens[pos]
        pos += 1
        if pos + 1 < len(tokens) and tokens[pos] == "WITH":
            name = f"{name} WITH {tokens[pos + 1]}"
            pos += 2
        return [[name]]

    return parse_or()


def permissive_choices(expr):
    return [list(dict.fromkeys(alt)) for alt in choices(expr) if all(lic in PERMISSIVE for lic in alt)]


def choose(expr, have):
    """The licences the app takes a crate under, given the licences `have` whose texts the crate
    publishes; empty when the expression offers no permissive way."""
    alts = permissive_choices(expr)
    if not alts:
        return []

    def key(item):
        i, alt = item
        missing = sum(1 for lic in alt if lic not in have)
        return (missing, min(PREFERENCE.get(lic, len(PREFERENCE)) for lic in alt), i)

    return min(enumerate(alts), key=key)[1]


def closure(meta, root_name):
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    pkgs = {p["id"]: p for p in meta["packages"]}
    root = next(i for i, p in pkgs.items() if p["name"] == root_name)
    linked, build_only = set(), set()
    stack = [(root, True)]
    seen = set()
    while stack:
        pid, normal = stack.pop()
        if (pid, normal) in seen:
            continue
        seen.add((pid, normal))
        (linked if normal else build_only).add(pid)
        for d in nodes[pid]["deps"]:
            kinds = {k["kind"] for k in d["dep_kinds"]}
            if None in kinds and pkgs[d["pkg"]]["targets"][0]["kind"] != ["proc-macro"]:
                stack.append((d["pkg"], normal))
            if "build" in kinds or (None in kinds and pkgs[d["pkg"]]["targets"][0]["kind"] == ["proc-macro"]):
                stack.append((d["pkg"], False))
    return pkgs, linked, build_only - linked


MIT_TEXT = """Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE."""

ZLIB_POMMIER = """Copyright (C) 2007  Julien Pommier

This software is provided 'as-is', without any express or implied
warranty.  In no event will the authors be held liable for any damages
arising from the use of this software.

Permission is granted to anyone to use this software for any purpose,
including commercial applications, and to alter it and redistribute it
freely, subject to the following restrictions:

1. The origin of this software must not be misrepresented; you must not
   claim that you wrote the original software. If you use this software
   in a product, an acknowledgment in the product documentation would be
   appreciated but is not required.
2. Altered source versions must be plainly marked as such, and must not be
   misrepresented as being the original software.
3. This notice may not be removed or altered from any source distribution.

(this is the zlib license)"""

FDLIBM_2004 = """Copyright (C) 2004 by Sun Microsystems, Inc. All rights reserved.

Permission to use, copy, modify, and distribute this
software is freely granted, provided that this notice
is preserved."""

FDLIBM_1993 = """Copyright (C) 1993 by Sun Microsystems, Inc. All rights reserved.

Developed at SunPro, a Sun Microsystems, Inc. business.
Permission to use, copy, modify, and distribute this
software is freely granted, provided that this notice
is preserved."""

FDLIBM_1993_SUNSOFT = FDLIBM_1993.replace("SunPro", "SunSoft")

UNICODE_V3 = """UNICODE LICENSE V3

COPYRIGHT AND PERMISSION NOTICE

Copyright © 1991-2026 Unicode, Inc.

NOTICE TO USER: Carefully read the following legal agreement. BY
DOWNLOADING, INSTALLING, COPYING OR OTHERWISE USING DATA FILES, AND/OR
SOFTWARE, YOU UNEQUIVOCALLY ACCEPT, AND AGREE TO BE BOUND BY, ALL OF THE
TERMS AND CONDITIONS OF THIS AGREEMENT. IF YOU DO NOT AGREE, DO NOT
DOWNLOAD, INSTALL, COPY, DISTRIBUTE OR USE THE DATA FILES OR SOFTWARE.

Permission is hereby granted, free of charge, to any person obtaining a
copy of data files and any associated documentation (the "Data Files") or
software and any associated documentation (the "Software") to deal in the
Data Files or Software without restriction, including without limitation
the rights to use, copy, modify, merge, publish, distribute, and/or sell
copies of the Data Files or Software, and to permit persons to whom the
Data Files or Software are furnished to do so, provided that either (a)
this copyright and permission notice appear with all copies of the Data
Files or Software, or (b) this copyright and permission notice appear in
associated Documentation.

THE DATA FILES AND SOFTWARE ARE PROVIDED "AS IS", WITHOUT WARRANTY OF ANY
KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT OF
THIRD PARTY RIGHTS.

IN NO EVENT SHALL THE COPYRIGHT HOLDER OR HOLDERS INCLUDED IN THIS NOTICE
BE LIABLE FOR ANY CLAIM, OR ANY SPECIAL INDIRECT OR CONSEQUENTIAL DAMAGES,
OR ANY DAMAGES WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS,
WHETHER IN AN ACTION OF CONTRACT, NEGLIGENCE OR OTHER TORTIOUS ACTION,
ARISING OUT OF OR IN CONNECTION WITH THE USE OR PERFORMANCE OF THE DATA
FILES OR SOFTWARE.

Except as contained in this notice, the name of a copyright holder shall
not be used in advertising or otherwise to promote the sale, use or other
dealings in these Data Files or Software without prior written
authorization of the copyright holder."""


def clean(text):
    """A text as it is printed: LF line ends, no trailing spaces, no blank lines around it."""
    text = text.lstrip("\ufeff").replace("\r\n", "\n").replace("\r", "\n")
    return "\n".join(line.rstrip() for line in text.split("\n")).strip("\n")


def read(rel):
    return clean((DESKTOP / rel).read_text(encoding="utf-8"))


def read_path(path):
    try:
        return clean(path.read_bytes().decode("utf-8"))
    except UnicodeDecodeError:
        sys.exit(f"{path} is not UTF-8; decide how to print it")


def fenced_blocks(rel, after):
    """The fenced code blocks of a Markdown file that follow the heading `after`."""
    text = read(rel)
    text = text[text.index(after):]
    return [b.strip("\n") for b in re.findall(r"```[a-z]*\n(.*?)```", text, re.S)]


def fnv1a64(data):
    h = 0xCBF29CE484222325
    for b in data:
        h = ((h ^ b) * 0x100000001B3) & 0xFFFFFFFFFFFFFFFF
    return h


def lock_digest():
    """FNV-1a 64 of Cargo.lock with LF line ends; app/tests/third_party_notices.rs computes the same."""
    data = (DESKTOP / "Cargo.lock").read_bytes().replace(b"\r\n", b"\n")
    return f"{fnv1a64(data):016x}"


# --- The Apache License 2.0, printed once -------------------------------------------------------

APACHE = read("crates/lj-ui/assets/icons/LICENSE")
END_OF_TERMS = "END OF TERMS AND CONDITIONS"


def apache_words(text):
    """The words of an Apache License text, with the two things copies of it differ in besides
    spacing set aside: http or https in its links, and whether section 4's conditions are marked."""
    words = [re.sub(r"^<?https?://www\.apache\.org/licenses/(LICENSE-2\.0)?>?$", "<link>", w)
             for w in text.split()]
    return [w for w in words if w not in ("(a)", "(b)", "(c)", "(d)")]


_canon = apache_words(APACHE)
_end = next(i for i in range(len(_canon)) if _canon[i:i + 5] == END_OF_TERMS.split()) + 5
APACHE_TERMS, APACHE_APPENDIX = _canon[:_end], _canon[_end:]


def apache_own_lines(text):
    """None when `text` is not the Apache License 2.0 word for word up to its END OF TERMS AND
    CONDITIONS; else what the file has after that line ("" when that is nothing, or the licence's
    own appendix with its template unfilled)."""
    if apache_words(text)[:len(APACHE_TERMS)] != APACHE_TERMS or END_OF_TERMS not in text:
        return None
    tail = textwrap.dedent(text[text.index(END_OF_TERMS) + len(END_OF_TERMS):]).strip("\n")
    words = apache_words(tail.replace("{", "[").replace("}", "]"))
    return "" if not words or words == APACHE_APPENDIX else tail


# --- What a licence file is ---------------------------------------------------------------------

# A line that names a copyright holder; not the licence templates' "[yyyy] [name of copyright owner]".
COPYRIGHT_LINE = re.compile(r"^\s*(Copyright\s.*(\d|\([cC]\)|©)|(\([cC]\)|©)\s*\d)(?!.*(\[yyyy\]|<year>|\{yyyy\}))")

TOP_FILE = re.compile(r"(LICEN[CS]E|COPYING|NOTICE|UNLICENSE|COPYRIGHT|AUTHORS)", re.I)


def kinds(name, text):
    """The licences a file carries the text of; {"notice"} for copyright, notice and authors files
    and {"statement"} for a file that only says which licences apply. Both kinds always ship."""
    if re.match(r"(NOTICE|COPYRIGHT|AUTHORS)", name, re.I):
        return {"notice"}
    flat = " ".join(text.split())
    found = set()
    if "LLVM Exceptions" in flat:
        found.add("Apache-2.0 WITH LLVM-exception")
    elif "Apache License" in flat and "Version 2.0" in flat and "TERMS AND CONDITIONS" in flat:
        found.add("Apache-2.0")
    if "Unicode, Inc." in flat and "Permission is hereby granted" in flat:
        found.add("Unicode-3.0" if "UNICODE LICENSE V3" in flat else "Unicode-DFS-2016")
    elif "Permission is hereby granted, free of charge, to any person obtaining a copy" in flat:
        found.add("MIT")
    if "as-is" in flat and "must not be misrepresented" in flat:
        found.add("Zlib")
    if "Redistribution and use in source and binary forms" in flat:
        found.add("BSD-3-Clause" if "endorse or promote" in flat else "BSD-2-Clause")
    if "Permission to use, copy, modify, and/or distribute this software for any purpose" in flat:
        found.add("ISC" if "provided that the above copyright notice" in flat else "0BSD")
    if "free and unencumbered software released into the public domain" in flat:
        found.add("Unlicense")
    if "Boost Software License" in flat:
        found.add("BSL-1.0")
    if "CC0 1.0 Universal" in flat:
        found.add("CC0-1.0")
    if "GNU GENERAL PUBLIC LICENSE" in flat or "GNU LESSER GENERAL PUBLIC LICENSE" in flat:
        found.add("GPL")
    return found or {"statement"}


def crate_dir(p):
    return Path(p["manifest_path"]).parent


def top_files(p):
    d = crate_dir(p)
    return [(f.name, read_path(f)) for f in sorted(d.iterdir(), key=lambda f: f.name)
            if f.is_file() and TOP_FILE.match(f.name)]


def deep_files(p):
    """(relative path, note) of the licence files in a crate's subfolders that ship with it."""
    d = crate_dir(p)
    found = []
    for f in sorted(d.rglob("*"), key=lambda f: f.relative_to(d).as_posix()):
        rel = f.relative_to(d).as_posix()
        if not f.is_file() or "/" not in rel or f.suffix == ".rs":
            continue
        if not (TOP_FILE.match(f.name) or "/LICENSES/" in f"/{rel}"):
            continue
        if any(p["name"] == name and rel.startswith(prefix) for name, prefix in SKIP):
            continue
        note = DEEP.get((p["name"], rel))
        if note is None:
            sys.exit(f"{p['name']} {p['version']} has a licence file {rel} nobody has looked at:"
                     " add it to DEEP (it ships) or SKIP (with the reason it does not)")
        found.append((rel, note))
    return found


def protocol_files(p):
    """For the wayland crates: (relative path, path) of every protocol description the crate's
    sources name, which wayland-scanner turns into code when the crate is compiled."""
    if not p["name"].startswith("wayland-"):
        return []
    d = crate_dir(p)
    sources = "".join(f.read_text(encoding="utf-8")
                      for f in sorted((d / "src").rglob("*.rs"), key=lambda f: f.as_posix()))
    found = []
    for rel in sorted(set(re.findall(r'"\.?/?([^"]+\.xml)"', sources))):
        if rel.startswith("tests/"):
            continue  # the crate's own tests
        path = d / rel
        if not path.is_file():
            continue  # named in code the crate does not build (a test, an unused module)
        found.append((rel, path))
    return found


def protocol_licence(path):
    """What licence a protocol description gives itself: the SPDX identifiers it names, else the
    kind of permission notice its <copyright> block carries."""
    text = path.read_text(encoding="utf-8")
    m = re.search(r"<copyright>(.*?)</copyright>", text, re.S)
    block = " ".join((m.group(1) if m else "").split())
    spdx = re.findall(r"SPDX-License-Identifier:\s*([^\s>]+)", m.group(1) if m else text)
    if spdx:
        return " AND ".join(dict.fromkeys(spdx))
    if "Permission is hereby granted, free of charge, to any person obtaining a" in block:
        return "MIT"
    if "Permission to use, copy, modify, distribute, and sell this software" in block:
        return "the older X11-style notice (\"Permission to use, copy, modify, distribute, and sell\")"
    return "no licence given" if not m else "other: " + block[:80]


def protocol_copyrights(p):
    """For the wayland crates: (protocol file, its <copyright> block) for every protocol
    description the crate's sources name, and the SPDX licences those blocks name."""
    blocks, spdx = [], set()
    for rel, path in protocol_files(p):
        m = re.search(r"<copyright>(.*?)</copyright>", path.read_text(encoding="utf-8"), re.S)
        if not m:
            blocks.append((rel, None))
            continue
        block = m.group(1).strip()
        block = re.sub(r"^<!\[CDATA\[|\]\]>$", "", block).strip("\n")
        first, _, rest = block.partition("\n")  # the first line may sit right after the tag
        block = clean(first.strip() + "\n" + textwrap.dedent(rest)) if first[:1] not in (" ", "\t") \
            else clean(textwrap.dedent(block))
        blocks.append((rel, block))
        spdx.update(re.findall(r"SPDX-License-Identifier:\s*(\S+)", block))
    return blocks, spdx


# --- The texts ----------------------------------------------------------------------------------

class Texts:
    """Every distinct text once, numbered in the order first referred to, with where it comes from."""

    def __init__(self):
        self.ids, self.bodies, self.origins = {}, {}, {}
        self.apache_origins = []

    def ref(self, text, origin):
        """The reference ([A] or [Tn]) for a file's text, printing an Apache License 2.0 copy once."""
        own = apache_own_lines(text)
        if own is None:
            return self._ref(text, origin)
        self.apache_origins.append(origin)
        if not own:
            return "[A]"
        return "[A], and the lines after its terms, " + self._ref(own, origin + ", after the terms")

    def standard(self, licence, origin):
        if licence == "Apache-2.0":
            self.apache_origins.append(origin)
            return "[A]"
        if licence == "MIT":
            return self._ref(MIT_TEXT, origin + " (the standard MIT text, which names no copyright holder)")
        files = {"BSL-1.0": "tools/licence-texts/BSL-1.0.txt", "CC0-1.0": "tools/licence-texts/CC0-1.0.txt"}
        if licence not in files:
            sys.exit(f"no standard text of {licence} for {origin}; add one to tools/licence-texts/")
        return self._ref(read(files[licence]), f"{origin} (the standard {licence} text)")

    def _ref(self, text, origin):
        key = hashlib.sha256(text.encode("utf-8")).hexdigest()
        if key not in self.ids:
            self.ids[key] = f"[T{len(self.ids) + 1}]"
            self.bodies[key] = text
            self.origins[key] = []
        self.origins[key].append(origin)
        return self.ids[key]


def norm_repo(url):
    url = (url or "").strip().lower()
    url = re.sub(r"^https?://", "", url)
    url = re.sub(r"(\.git)?/*$", "", url)
    return url


def family(version):
    parts = version.split("+")[0].split(".")
    return parts[0] if parts[0] != "0" else ".".join(parts[:2])


def sibling_file(p, licence, registry):
    """(crate, file name, text) of a crate of the same repository and version family that publishes
    the text of `licence`, or None."""
    repo = norm_repo(p.get("repository"))
    if not repo:
        return None
    candidates = sorted(
        (q for q in registry.values()
         if q["name"] != p["name"] and norm_repo(q.get("repository")) == repo
         and family(q["version"]) == family(p["version"])),
        key=lambda q: (q["version"] != p["version"], q["name"], q["version"]))
    for q in candidates:
        for name, text in top_files(q):
            if licence in kinds(name, text):
                return q, name, text
    return None


def crate_entry(p, texts, registry, report):
    """The lines of one crate in THIRD-PARTY-NOTICES.txt, and the licences it is used under."""
    who = f"{p['name']} {p['version']}"
    files = top_files(p)
    have = set()
    for name, text in files:
        have |= kinds(name, text) - {"notice", "statement"}
    used = choose(p.get("license") or "", have)
    lines, other_files, held = [], [], {}
    for name, text in files:
        k = kinds(name, text)
        if k & {"notice", "statement"} or k & set(used):
            lines.append(f"{name}: {texts.ref(text, f'{who} ({name})')}")
        elif "GPL" not in k:
            # A licence the app does not use the crate under; its copyright lines name the authors
            # all the same, so they are kept, word for word.
            own = apache_own_lines(text)
            body = text if own is None else own  # an Apache licence's own words name no holder
            found = [line.strip() for line in body.split("\n") if COPYRIGHT_LINE.match(line)]
            if found:
                other_files.append(name)
                held.update(dict.fromkeys(found))
    if held:
        lines.append(f"the copyright lines of {', '.join(other_files)}, licence files the app does not use"
                     " it under: " + " / ".join(held))
    for licence in used:
        if licence in have:
            continue
        sibling = sibling_file(p, licence, registry)
        if sibling:
            q, name, text = sibling
            ref = texts.ref(text, f"{who} (the {name} of {q['name']} {q['version']})")
            lines.append(f"this crate ships no {licence} licence file; the {name} of {q['name']} {q['version']},"
                         f" a crate of the same repository ({p['repository']}): {ref}")
            report["sibling"].append(f"{who} -> {q['name']} {q['version']} {name}")
        else:
            ref = texts.standard(licence, who)
            authors = "; ".join(p.get("authors") or []) or "none named"
            lines.append(f"this crate ships no licence file; standard text of its declared licence"
                         f" ({licence}): {ref}. Authors named in its Cargo.toml: {authors}")
            report["standard"].append(f"{who} ({licence}; authors: {authors})")
    for rel, note in deep_files(p):
        lines.append(f"{rel} ({note}): {texts.ref(read_path(crate_dir(p) / rel), f'{who} ({rel})')}")
    blocks, spdx = protocol_copyrights(p)
    if blocks:
        refs = []
        for rel, block in blocks:
            refs.append(f"{rel} {texts.ref(block, f'{who} ({rel})') if block else '(no copyright block)'}")
        lines.append(f"the copyright blocks of the {len(blocks)} protocol descriptions it compiles: "
                     + ", ".join(refs))
        for lic in sorted(spdx - {"MIT"}):  # the MIT blocks carry the licence's text themselves
            sys.exit(f"{who}: a protocol file it compiles names {lic} without its text; decide where"
                     " the text comes from")
    return lines, used


def wrap(text, indent="    "):
    return textwrap.fill(text, width=100, subsequent_indent=indent, break_long_words=False,
                         break_on_hyphens=False)


def notice_texts():
    """(title, text) for every notice the ported code and the bundled assets require in full."""
    dsp = fenced_blocks("crates/lj-dsp/README.md", "## Licences")
    bsd4 = fenced_blocks("crates/lj-map/README.md", "**BSD-4-Clause acknowledgement**")[0]
    return [
        ("ONNX Runtime and MLAS (lj-infer)", "MIT License\n\nCopyright (c) Microsoft Corporation\n\n" + MIT_TEXT),
        ("sse_mathfun.h (lj-infer, log)", ZLIB_POMMIER),
        ("Signalsmith DSP (lj-dsp, biquad.rs)", dsp[0]),
        ("libebur128 (lj-dsp, ebur128.rs)", dsp[1]),
        ("qdtsne SPTree.hpp, Status.hpp (lj-map)", bsd4),
        ("qdtsne and subpar (lj-map)", "MIT License\n\nCopyright (c) 2021 Aaron Lun\n\n" + MIT_TEXT),
        ("knncolle (lj-map)", "MIT License\n\nCopyright (c) 2023 Aaron Lun\n\n" + MIT_TEXT),
        ("libopus 1.3.1 (lj-codec-opus)", read("crates/lj-codec-opus/COPYING.libopus")),
        ("fdlibm e_pow.c, e_exp.c (lj-smart, lj-map)", FDLIBM_2004),
        ("fdlibm s_expm1.c, s_tanh.c (lj-smart)", FDLIBM_1993),
        ("fdlibm e_log.c (lj-map)", FDLIBM_1993_SUNSOFT),
        ("Unicode Character Database (tables in lj-analysis, lj-smart, lj-playback, lj-history, lj-library)"
         " and Unicode CLDR (plural rules and number formats in lj-ui)",
         UNICODE_V3),
        ("Roboto (SIL Open Font License 1.1, lj-ui)", read("crates/lj-ui/assets/fonts/OFL.txt")),
        ("Material Symbols (lj-ui); Apple ALAC (lj-codec-alac); Arm KleidiAI (lj-infer); the Kotlin"
         " standard library; libc++ (lj-map), with the LLVM exception below", APACHE),
        ("libc++ (lj-map, nth_element.rs): the LLVM exception to the Apache License 2.0, which lifts"
         " sections 4(a), 4(b) and 4(d) for code compiled into an object form",
         read("tools/licence-texts/LLVM-exception.txt")),
    ]


# --- The two files ------------------------------------------------------------------------------

def gather():
    rows, build_rows, registry, standins = {}, {}, {}, {}
    for label, triple in TARGETS:
        meta = json.loads(subprocess.check_output(
            ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", triple],
            cwd=DESKTOP))
        pkgs, linked, build_only = closure(meta, "latentjam")
        for p in meta["packages"]:
            if p["source"] is not None:
                registry[(p["name"], p["version"])] = p
        for ids, out in ((linked, rows), (build_only, build_rows)):
            for pid in ids:
                p = pkgs[pid]
                if p["source"] is None:
                    if crate_dir(p).parent == DESKTOP / PATCHES:
                        if ids is not linked or p["name"] not in STANDINS:
                            sys.exit(f"{p['name']} in {PATCHES}/ is not a stand-in this script knows:"
                                     " say in STANDINS what it is")
                        standins.setdefault((p["name"], p["version"]), [p, set()])[1].add(label)
                    continue  # our own crates
                out.setdefault((p["name"], p["version"]), [p, set()])[1].add(label)
    return rows, build_rows, registry, standins


def targets_of(labels):
    return ", ".join(t for t in PLATFORMS if t in labels)


def is_proc_macro(p):
    return any("proc-macro" in t["kind"] for t in p["targets"])


def notices(rows, build_rows, registry, report, standins):
    texts = Texts()
    digest = lock_digest()
    out = []
    w = out.append

    def crate_block(p, labels, extra=None):
        lines, used = crate_entry(p, texts, registry, report)
        w(f"== {p['name']} {p['version']}")
        lic = p.get("license") or "(none declared)"
        head = f"Declared: {lic}. Used under: {' AND '.join(used)}. Targets: {targets_of(labels)}."
        if extra:
            head += f" {extra}"
        w(wrap("   " + head, "   "))
        for line in lines:
            w(wrap("   - " + line, "     "))
        w("")

    w("LatentJam desktop app: third-party licences and notices")
    w("=======================================================")
    w("")
    w(f"Generated by desktop/tools/third_party_licenses.py from Cargo.lock (FNV-1a 64 {digest}) and")
    w("the published sources of the crates it names; do not edit by hand. THIRD-PARTY-LICENSES.md, beside")
    w("this file, lists the same crates in tables. Line ends are LF and trailing spaces are dropped;")
    w("otherwise every text below is printed as the file it comes from has it.")
    w("")
    w("How to read it")
    w("")
    for para in [
        "Parts 1 and 2 name, for each crate whose code is in the program, the licence it declares, the"
        " one the app uses it under (where it offers a choice: Apache-2.0, then MIT, then the first other"
        " permissive licence the crate names, preferring one whose text the crate publishes), and its"
        " licence, copyright, notice and authors files, each pointing to a text in part 6. A text that"
        " several crates ship is printed once, with all of them. Where the app uses a crate under one"
        " of several licences, the copyright lines of the crate's other licence files are quoted in its"
        " entry as well.",
        "[A] is the Apache License 2.0, printed once. A crate's Apache licence file that has its words"
        " (spacing and line breaks aside, the form of its links to apache.org, and with or without the"
        " (a) to (d) marks of section 4's conditions) points to [A]; whatever the file has after the terms' END OF"
        " TERMS AND CONDITIONS line, a filled-in copyright line for example, is printed as its own text,"
        " unless that is only the licence's own unfilled appendix.",
        "Where a crate publishes no licence file, the entry says so and uses the licence file of a crate"
        " from the same repository and version family that is in the build, or, when there is none, the"
        " standard text of the licence the crate declares, without any copyright line, with the authors"
        " its Cargo.toml names.",
    ]:
        w(wrap(para, ""))
        w("")
    w("Contents: 1. Crates linked into the program. 2. Build-time crates whose output is compiled into")
    w("the program. 3. Not shipped. 4. The Rust standard library, and what the Windows toolchain adds.")
    w("5. Code ported into LatentJam's own crates, bundled assets, and LatentJam's stand-ins for two")
    w("crates. 6. Texts.")
    w("")
    w("")
    w("1. CRATES LINKED INTO THE PROGRAM")
    w("")
    for (name, ver), (p, labels) in sorted(rows.items()):
        crate_block(p, labels)
    w("")
    w("2. BUILD-TIME CRATES WHOSE OUTPUT IS COMPILED INTO THE PROGRAM")
    w("")
    w(wrap("Proc macros run while the program is compiled, and the code they write is compiled into it;"
           " code generators likewise. Their texts ship too.", ""))
    w("")
    shipped_build = {}
    for (name, ver), (p, labels) in sorted(build_rows.items()):
        if (name, ver) in rows:
            continue
        if is_proc_macro(p):
            shipped_build[(name, ver)] = "Proc macro."
        elif name in GENERATORS:
            shipped_build[(name, ver)] = f"Code generator: {GENERATORS[name]}."
    for key, why in shipped_build.items():
        p, labels = build_rows[key]
        crate_block(p, labels, why)
    w("")
    w("3. NOT SHIPPED")
    w("")
    rest = [f"{n} {v}" for (n, v) in sorted(build_rows) if (n, v) not in rows and (n, v) not in shipped_build]
    w(wrap("Build tools that run while the program is compiled and leave nothing of their own in it (build"
           " scripts and what they use, and the parsers the proc macros use): " + ", ".join(rest) + "."
           " THIRD-PARTY-LICENSES.md lists them with their licences.", ""))
    w("")
    w(SYSTEM_LIBRARIES.replace("`", ""))
    w(wrap("On Windows the program uses the system's C runtime (the Universal C Runtime);"
           " on macOS the system's libraries and frameworks. None of them is shipped with the app.", ""))
    w("")
    w("")
    w("4. THE RUST STANDARD LIBRARY, AND WHAT THE WINDOWS TOOLCHAIN ADDS")
    w("")
    w(wrap("Every Rust program contains parts of the Rust standard library (core, alloc, std and the crates"
           " they are built from), which the Rust toolchain compiles into it. It is licensed under"
           " Apache-2.0 OR MIT; the app uses it under Apache-2.0 [A]. Its copyright notices, with the"
           " licence texts of the crates it is built from, are in RUST-STD-COPYRIGHT.html beside this"
           " file: the packages copy it from the toolchain that built the program"
           " (share/doc/rust/COPYRIGHT-library.html under `rustc --print sysroot`).", ""))
    texts.apache_origins.append("the Rust standard library")
    w("")
    w(wrap("The Windows program also contains small parts of two C libraries that the Rust toolchain for"
           " Windows brings (THIRD-PARTY-LICENSES.md names the source files). The program for Linux and the"
           " one for macOS do not.", ""))
    w("")
    copying, disclaimer, unwind = (read(f"tools/licence-texts/{name}") for name in (
        "mingw-w64-COPYING.txt", "mingw-w64-DISCLAIMER.PD.txt", "libunwind-LICENSE.txt"))
    w(wrap("- the mingw-w64 runtime, the program's start-up code: under the package's own licence, the Zope"
           f" Public License 2.1 {texts._ref(copying, 'mingw-w64 runtime (Windows)')}; most of the files are"
           " in the public domain, with the disclaimer"
           f" {texts._ref(disclaimer, 'mingw-w64 runtime (Windows), the files in the public domain')}. None of"
           " the package's parts under other licences, which its licence file mentions, is in the program.",
           "  "))
    w(wrap("- LLVM's libunwind: under the Apache License 2.0 with the LLVM exceptions"
           f" {texts._ref(unwind, 'LLVM libunwind (Windows)')}.", "  "))
    w("")
    w("")
    w("5. CODE PORTED INTO LATENTJAM'S OWN CRATES, BUNDLED ASSETS, AND STAND-INS")
    w("")
    w(wrap("PORTED-CODE.md and THIRD-PARTY-LICENSES.md say which files these notices cover.", ""))
    w("")
    for title, text in notice_texts():
        if text == APACHE:
            texts.apache_origins.append(title)
            ref = "[A]"
        else:
            ref = texts._ref(text, title)
        w(wrap(f"- {title}: {ref}", "  "))
    w("")
    w(wrap("LatentJam's stand-ins for two crates.io crates (patches/ in the source; Cargo.toml's"
           " [patch.crates-io] puts them in the place of the crates of the same name):", ""))
    for (name, ver), (p, labels) in sorted(standins.items()):
        refs = []
        for rel, block in protocol_copyrights(p)[0]:
            if block:
                refs.append(f"the copyright block of {rel}: " + texts.ref(block, f"{name} {ver} ({rel})"))
        texts.apache_origins.append(f"{name} {ver} (LatentJam's stand-in)")
        w(wrap(f"- {name} {ver} ({p.get('license')}; {targets_of(labels)}): {STANDINS[name]} Its code: [A]"
               + "".join(f"; {r}" for r in refs) + ".", "  "))
    ml = DESKTOP.parent / "androidApp/src/main/assets/ml"
    model_texts = ["LICENSE-MODEL.txt", "MAP-NATIVE-NOTICES.txt"]
    for name in model_texts:
        if not (ml / name).is_file():
            sys.exit(f"{ml / name} is gone; say where the models' licence texts are now")
    w("")
    w(wrap("The models and data packs, which the packages put in the ml folder beside this file, carry"
           " their own licence texts in that folder: " + " and ".join(model_texts) + ".", ""))
    w("")
    w("")
    w("6. TEXTS")
    w("")
    rule = "-" * 100
    w(rule)
    w("[A] The Apache License 2.0. Used by:")
    w(wrap("    " + "; ".join(texts.apache_origins), "    "))
    w(rule)
    w(APACHE)
    w("")
    for key, tid in texts.ids.items():
        w(rule)
        w(f"{tid} Used by:")
        w(wrap("    " + "; ".join(texts.origins[key]), "    "))
        w(rule)
        w(texts.bodies[key])
        w("")
    return "\n".join(out).rstrip("\n") + "\n", texts


def licence_list(rows, build_rows, registry, flagged, report):
    out = []
    w = out.append
    w("# Third-party crates in the LatentJam desktop app\n")
    w("Generated by `tools/third_party_licenses.py` from `cargo metadata` and `Cargo.lock`. Licences are")
    w("what each crate declares in its manifest; where a crate offers a choice, **Used under** names the one")
    w("the app takes. A crate that offers no permissive licence is listed under \"Flagged\" and fails the")
    w("script, and so does anything the copyleft check below finds without a stated exception. The licence")
    w("texts, copyright lines and notices themselves are in `THIRD-PARTY-NOTICES.txt`, which ships beside")
    w("this file. Two crates of the Linux build are LatentJam's own stand-ins for crates.io crates; they are")
    w("not in the tables but described after them. Targets:")
    w(", ".join(f"`{t}`" for _, t in TARGETS) + ".\n")
    w(SYSTEM_LIBRARIES + "\n")
    for title, table in (("Linked into the binary", rows), ("Build time only (build scripts, proc macros)", build_rows)):
        w(f"## {title}\n")
        w("| Crate | Version | Licence | Used under | Targets |")
        w("|---|---|---|---|---|")
        for (name, ver), (p, labels) in sorted(table.items()):
            lic = p.get("license") or "(none declared)"
            have = set()
            for fname, text in top_files(p):
                have |= kinds(fname, text)
            used = " AND ".join(choose(lic, have))
            if not used:
                flagged.append((title, name, ver, lic))
                used = "**none**"
            elif len(permissive_choices(lic)) == 1 and all(x in PERMISSIVE for alt in choices(lic) for x in alt):
                used = ""  # nothing to choose from
            w(f"| {name} | {ver} | {lic} | {used} | {targets_of(labels)} |")
        w("")
    w(PORTED)
    w(BUNDLED)
    w(windows_section())
    w(report["protocols"])
    w(report["copyleft"])
    w("## Flagged\n")
    for title, name, ver, lic in flagged:
        w(f"- {name} {ver}: {lic} ({title.lower()}): not allowed")
    if not flagged:
        w("- none")
    return "\n".join(out).rstrip("\n") + "\n"


def protocol_scan(crates):
    """(crate, version, [(file name, licence)]) for every crate that compiles protocol descriptions."""
    found = []
    for (name, ver), (p, _) in sorted(crates.items()):
        files = [(rel.rsplit("/", 1)[-1], protocol_licence(path)) for rel, path in protocol_files(p)]
        if files:
            found.append((name, ver, files))
    return found


def protocol_section(scan, standins):
    out = ["## Protocol descriptions\n",
           wrap("Wayland protocol descriptions (XML) that crates of the build name in their sources for"
                " `wayland-scanner` to turn into Rust code, all of them whether or not a feature of the build"
                " turns their module on, by the licence each file gives itself:", "") + "\n"]
    for name, ver, files in scan:
        by = {}
        for _, lic in files:
            by[lic] = by.get(lic, 0) + 1
        own = " (LatentJam's stand-in, see below)" if (name, ver) in standins else ""
        out.append(wrap(f"- `{name}` {ver}{own}: {len(files)}; "
                        + ", ".join(f"{lic}: {n}" for lic, n in sorted(by.items())) + ".", "  "))
    out.append("")
    out.append("## LatentJam's stand-ins for two crates.io crates\n")
    out.append(wrap("Our own crates in `patches/`, which `Cargo.toml`'s `[patch.crates-io]` puts in the place of"
                    " the crates.io crates of the same name (Linux only; `patches/README.md`). The crates.io"
                    " crates (0.3.12) compile, besides the one protocol each is used for, protocol descriptions"
                    " under LGPL-2.1-or-later; ours compile only that one protocol.", "") + "\n")
    for (name, ver), (p, labels) in sorted(standins.items()):
        out.append(wrap(f"- `{name}` {ver} ({p.get('license')}; {targets_of(labels)}): {STANDINS[name]}", "  "))
    return "\n".join(out) + "\n"


def text_files_included(p):
    """The files a crate's sources embed with include_str! or include_bytes! by a literal path, as
    (relative path, path): what of them is text can carry a licence of its own."""
    d = crate_dir(p)
    found = {}
    if not (d / "src").is_dir():
        return []
    for f in sorted((d / "src").rglob("*.rs"), key=lambda f: f.as_posix()):
        for inc in re.findall(r'include_(?:bytes|str)!\s*\(\s*"([^"]+)"', f.read_text(encoding="utf-8", errors="replace")):
            path = (f.parent / inc).resolve()
            if path.is_file():
                found[path.as_posix()] = path
    return sorted(found.items())


def copyleft_check(crates, scan, standins):
    """What the copyleft check finds, as lines that fail the script, and what it looked at."""
    problems, looked = [], {"crates": 0, "licence files": 0, "protocol files": 0, "embedded files": 0}
    for (name, ver), (p, _) in sorted({**crates, **standins}.items()):
        who = f"{name} {ver}"
        looked["crates"] += 1
        lic = p.get("license") or ""
        ids = [x for alt in choices(lic) for x in alt] if lic else []
        named = sorted({x for x in ids if COPYLEFT_IDS.match(x)})
        excused = name in COPYLEFT_EXCEPTIONS
        if named and not (excused and permissive_choices(lic)):
            problems.append(f"{who} declares {lic}")
        d = crate_dir(p)
        for f in sorted(d.rglob("*"), key=lambda f: f.as_posix()):
            rel = f.relative_to(d).as_posix()
            if not f.is_file() or not (TOP_FILE.match(f.name) or "/LICENSES/" in f"/{rel}"):
                continue
            if any(rel.startswith(x) for x in ("tests/", "test/", "examples/", "benches/", "fonts/")):
                continue
            looked["licence files"] += 1
            if COPYLEFT_TEXT.search(f.read_text(encoding="utf-8", errors="replace")) and not excused:
                problems.append(f"{who} ships {rel}, a copyleft licence text")
        for rel, path in protocol_files(p):
            looked["protocol files"] += 1
            if COPYLEFT_TEXT.search(path.read_text(encoding="utf-8")):
                problems.append(f"{who} compiles {rel}, which names a copyleft licence")
        for rel, path in text_files_included(p):
            try:
                text = path.read_bytes().decode("utf-8")
            except UnicodeDecodeError:
                continue  # fonts and other binary data
            looked["embedded files"] += 1
            if COPYLEFT_TEXT.search(text):
                problems.append(f"{who} embeds {rel}, which names a copyleft licence")
    return problems, looked


def copyleft_section(looked):
    out = ["## Copyleft check\n",
           wrap("The script fails if a crate whose code is in the program (linked, or a proc macro or code"
                " generator whose output is compiled in, or one of LatentJam's stand-ins) declares a"
                " copyleft licence (GPL, LGPL, AGPL, MPL, EPL, CDDL, EUPL, OSL, CeCILL, SSPL and the like),"
                " ships the text of one, compiles a protocol description that names one, or embeds a text"
                " file (`include_str!`, `include_bytes!`) that names one; and if a text it prints in"
                " `THIRD-PARTY-NOTICES.txt` is one. This run looked at"
                f" {looked['crates']} crates, {looked['licence files']} licence files,"
                f" {looked['protocol files']} protocol descriptions and {looked['embedded files']} embedded"
                " text files. Exceptions, each with its reason:", "") + "\n"]
    for name, why in sorted(COPYLEFT_EXCEPTIONS.items()):
        out.append(wrap(f"- `{name}`: {why}.", "  "))
    out.append(wrap("- alsa-lib (LGPL-2.1+) is not a crate: the Linux binary loads the system's"
                    " `libasound.so.2` at run time (dynamic linking through `alsa-sys`), and the app does"
                    " not ship it.", "  "))
    return "\n".join(out) + "\n"


def copyleft_failed(problems):
    print("Copyleft check failed (COPYLEFT_EXCEPTIONS has the only exceptions):", file=sys.stderr)
    for line in problems:
        print(f"- {line}", file=sys.stderr)
    sys.exit(1)


def main():
    check = sys.argv[1:] == ["--check"]
    if sys.argv[1:] not in ([], ["--check"]):
        sys.exit("usage: third_party_licenses.py [--check]")
    rows, build_rows, registry, standins = gather()
    shipped = {k: v for k, v in build_rows.items()
               if k not in rows and (is_proc_macro(v[0]) or k[0] in GENERATORS)}
    scan = protocol_scan({**rows, **standins})
    problems, looked = copyleft_check({**rows, **shipped}, scan, standins)
    if problems:  # before the notices, which have no text for a copyleft licence to print
        copyleft_failed(problems)
    report = {"sibling": [], "standard": [], "protocols": protocol_section(scan, standins),
              "copyleft": copyleft_section(looked)}
    flagged = []
    md = licence_list(rows, build_rows, registry, flagged, report)
    txt, texts = notices(rows, build_rows, registry, report, standins)
    for key, body in texts.bodies.items():
        if COPYLEFT_TEXT.search(body):
            problems.append(f"{NOTICES_FILE} prints a copyleft licence text as {texts.ids[key]}, for "
                            + "; ".join(texts.origins[key]))
    stale = []
    for name, content in ((LIST_FILE, md), (NOTICES_FILE, txt)):
        path = DESKTOP / name
        if check:
            if not path.exists() or path.read_bytes().replace(b"\r\n", b"\n") != content.encode("utf-8"):
                stale.append(name)
        else:
            path.write_bytes(content.encode("utf-8"))
    print(f"Totals: {len(rows)} linked crates, {len(build_rows)} build-time-only crates;"
          f" {len(texts.ids) + 1} distinct texts; {NOTICES_FILE} {len(txt.encode('utf-8'))} bytes.",
          file=sys.stderr)
    print(f"No licence file, a sibling's used: {len(report['sibling'])}; standard text: "
          f"{len(report['standard'])}.", file=sys.stderr)
    if flagged:
        print(f"{len(flagged)} crate(s) offer no permissive licence; see Flagged.", file=sys.stderr)
        sys.exit(1)
    if problems:
        copyleft_failed(problems)
    if stale:
        print(f"Out of date: {', '.join(stale)}. Run python3 desktop/tools/third_party_licenses.py",
              file=sys.stderr)
        sys.exit(1)


main()
