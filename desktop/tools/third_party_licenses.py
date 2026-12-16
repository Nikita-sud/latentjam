#!/usr/bin/env python3
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
#
# Writes THIRD-PARTY-LICENSES.md: every crate linked into the `latentjam` binary (normal
# dependencies only; build scripts and proc macros are listed apart because they run at build time
# and do not end up in the binary), per target, with the licence each crate declares and, for a
# choice of licences, the permissive one the app takes; then the code ported from other projects,
# the bundled assets, and the full notice texts those require.
# Run from desktop/:  python3 tools/third_party_licenses.py > THIRD-PARTY-LICENSES.md
# It exits with status 1, after writing the file, when a crate offers no permissive licence: no
# exception is made for any crate.
import json
import re
import subprocess
import sys
from pathlib import Path

DESKTOP = Path(__file__).resolve().parents[1]

# Every target the app is built for; a crate is listed under a platform if any of its targets links it.
TARGETS = [
    ("Linux", "aarch64-unknown-linux-gnu"),
    ("Linux", "x86_64-unknown-linux-gnu"),
    ("Windows", "x86_64-pc-windows-msvc"),
    ("Windows", "aarch64-pc-windows-msvc"),
    ("macOS", "aarch64-apple-darwin"),
]
PLATFORMS = ["Linux", "Windows", "macOS"]
# Licences that need nothing beyond keeping the notice.
PERMISSIVE = {
    "MIT", "MIT-0", "Apache-2.0", "BSD-2-Clause", "BSD-3-Clause", "ISC", "Zlib", "Unicode-3.0",
    "Unicode-DFS-2016", "BSL-1.0", "0BSD", "CC0-1.0", "Unlicense", "Apache-2.0 WITH LLVM-exception",
}

PORTED = """## Ported code

Some crates of this workspace are ports of other projects' code; `PORTED-CODE.md` lists them with their
authors. Their notices travel with the binary; the full texts are under "Notice texts" below.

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

`lj-analysis` (`unicode/tables.rs`), `lj-smart` (`text/unicode/tables.rs`), `lj-playback`
(`search_fold/tables.rs`), `lj-history` (`kotlin.rs`) and `lj-library` (`kt_chars_table.rs`,
`kt_sigma_table.rs`) embed tables generated from the Unicode Character Database 15.0 (through Python's
`unicodedata`, a JDK 21's `java.lang.Character`, or, for `kt_sigma_table.rs`, the answers of a JDK 21's
`String.toLowerCase`), (c) Unicode, Inc.: Unicode License V3 (text below).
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


def chosen(expr):
    """The licence the app takes a crate under: the first way to satisfy the expression that is
    made only of permissive licences, as an SPDX expression; empty when there is none."""
    for alt in choices(expr):
        if all(lic in PERMISSIVE for lic in alt):
            return " AND ".join(dict.fromkeys(alt))
    return ""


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


def read(rel):
    return (DESKTOP / rel).read_text(encoding="utf-8").strip("\n")


def fenced_blocks(rel, after):
    """The fenced code blocks of a Markdown file that follow the heading `after`."""
    text = read(rel)
    text = text[text.index(after):]
    return [b.strip("\n") for b in re.findall(r"```[a-z]*\n(.*?)```", text, re.S)]


def notice_texts():
    """(title, text) for every notice the ported code and the bundled assets require in full."""
    dsp = fenced_blocks("crates/lj-dsp/README.md", "## Licences")
    bsd4 = fenced_blocks("crates/lj-map/README.md", "**BSD-4-Clause acknowledgement**")[0]
    return [
        ("ONNX Runtime and MLAS (`lj-infer`)", "MIT License\n\nCopyright (c) Microsoft Corporation\n\n" + MIT_TEXT),
        ("sse_mathfun.h (`lj-infer`, `log`)", ZLIB_POMMIER),
        ("Signalsmith DSP (`lj-dsp`, `biquad.rs`)", dsp[0]),
        ("libebur128 (`lj-dsp`, `ebur128.rs`)", dsp[1]),
        ("qdtsne `SPTree.hpp`, `Status.hpp` (`lj-map`)", bsd4),
        ("qdtsne and subpar (`lj-map`)", "MIT License\n\nCopyright (c) 2021 Aaron Lun\n\n" + MIT_TEXT),
        ("knncolle (`lj-map`)", "MIT License\n\nCopyright (c) 2023 Aaron Lun\n\n" + MIT_TEXT),
        ("libopus 1.3.1 (`lj-codec-opus`)", read("crates/lj-codec-opus/COPYING.libopus")),
        ("fdlibm `e_pow.c`, `e_exp.c` (`lj-smart`, `lj-map`)", FDLIBM_2004),
        ("fdlibm `s_expm1.c`, `s_tanh.c` (`lj-smart`)", FDLIBM_1993),
        ("fdlibm `e_log.c` (`lj-map`)", FDLIBM_1993_SUNSOFT),
        ("Unicode Character Database", UNICODE_V3),
        ("Roboto (SIL Open Font License 1.1)", read("crates/lj-ui/assets/fonts/OFL.txt")),
        ("Apache License 2.0 (Material Symbols; Apple ALAC; Arm KleidiAI; Kotlin; libc++, whose LLVM exception"
         " lifts sections 4(a), 4(b) and 4(d) for code compiled into an object form)",
         read("crates/lj-ui/assets/icons/LICENSE")),
    ]


def main():
    rows, build_rows = {}, {}
    for label, triple in TARGETS:
        meta = json.loads(subprocess.check_output(
            ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", triple]))
        pkgs, linked, build_only = closure(meta, "latentjam")
        for ids, out in ((linked, rows), (build_only, build_rows)):
            for pid in ids:
                p = pkgs[pid]
                if p["source"] is None:
                    continue  # our own crates
                key = (p["name"], p["version"])
                out.setdefault(key, [p.get("license") or "(none declared)", set()])[1].add(label)

    print("# Third-party crates in the LatentJam desktop app\n")
    print("Generated by `tools/third_party_licenses.py` from `cargo metadata` and `Cargo.lock`. Licences are")
    print("what each crate declares in its manifest; where a crate offers a choice that includes a licence that")
    print("is not permissive, **Used under** names the permissive one the app takes. A crate that offers no")
    print("permissive licence is listed under \"Flagged\" and fails the script. Targets:")
    print(", ".join(f"`{t}`" for _, t in TARGETS) + ".\n")
    print("Not crates, but loaded by the Linux binary at run time from the system: `libasound.so.2`")
    print("(alsa-lib, LGPL-2.1+, linked dynamically through the `alsa-sys` crate), and, opened with dlopen when")
    print("present: libdbus-1 (folder dialog portal), libxkbcommon, libX11/libxcb, libwayland-client, libvulkan,")
    print("libEGL/libGL. None of them is shipped with the app.\n")
    flagged = []
    for title, table in (("Linked into the binary", rows), ("Build time only (build scripts, proc macros)", build_rows)):
        print(f"## {title}\n")
        print("| Crate | Version | Licence | Used under | Targets |")
        print("|---|---|---|---|---|")
        for (name, ver), (lic, targets) in sorted(table.items()):
            used = chosen(lic)
            if not used:
                flagged.append((title, name, ver, lic))
                used = "**none**"
            elif all(name in PERMISSIVE for alt in choices(lic) for name in alt):
                used = ""  # nothing to choose away from
            tl = ", ".join(t for t in PLATFORMS if t in targets)
            print(f"| {name} | {ver} | {lic} | {used} | {tl} |")
        print()
    print(PORTED)
    print(BUNDLED)
    print("## Flagged\n")
    for title, name, ver, lic in flagged:
        print(f"- {name} {ver}: {lic} ({title.lower()}): not allowed")
    if not flagged:
        print("- none")
    print("\n## Notice texts\n")
    for title, text in notice_texts():
        print(f"### {title}\n")
        print("```text")
        print(text)
        print("```\n")
    print(f"Totals: {len(rows)} linked crates, {len(build_rows)} build-time-only crates.", file=sys.stderr)
    if flagged:
        print(f"{len(flagged)} crate(s) offer no permissive licence; see Flagged.", file=sys.stderr)
        sys.exit(1)


main()
