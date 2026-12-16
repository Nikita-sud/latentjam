#!/usr/bin/env python3
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
#
# Writes THIRD-PARTY-LICENSES.md: every crate linked into the `latentjam` binary (normal
# dependencies only; build scripts and proc macros are listed apart because they run at build time
# and do not end up in the binary), per target, with the licence each crate declares.
# Run from desktop/:  python3 tools/third_party_licenses.py > THIRD-PARTY-LICENSES.md
import json
import re
import subprocess
import sys

TARGETS = {
    "Linux": "aarch64-unknown-linux-gnu",
    "Windows": "x86_64-pc-windows-msvc",
    "macOS": "aarch64-apple-darwin",
}
# Licences that need nothing beyond keeping the notice.
PERMISSIVE = {
    "MIT", "MIT-0", "Apache-2.0", "BSD-2-Clause", "BSD-3-Clause", "ISC", "Zlib", "Unicode-3.0",
    "Unicode-DFS-2016", "BSL-1.0", "0BSD", "CC0-1.0", "Unlicense", "Apache-2.0 WITH LLVM-exception",
}

PORTED = """## Ported code

Some crates of this workspace are ports of other projects' code; `PORTED-CODE.md` lists them with their
authors. These carry notices that travel with the binary (one with an advertising clause):

- `lj-map` (`tsne/sptree.rs`, `tsne/status.rs`), ported from qdtsne `SPTree.hpp` and `Status.hpp`,
  (c) 2014 Laurens van der Maaten, Delft University of Technology: BSD-4-Clause. "This product includes
  software developed by the Delft University of Technology." The phone apps ship the same code under the
  same notice (`MAP-NATIVE-NOTICES.txt`).
- `lj-codec-opus`, ported from libopus 1.3.1: BSD-3-Clause (`crates/lj-codec-opus/COPYING.libopus`).
- `lj-smart` (`kt/fdlibm.rs`: `pow`, `expm1`, `tanh`) and `lj-map` (`kt/fdlibm.rs`: `exp`, `log`), ported
  from fdlibm's C sources as in FreeBSD's msun (`e_pow.c`, `e_exp.c`: (c) 2004; `s_expm1.c`, `s_tanh.c`,
  `e_log.c`: (c) 1993 Sun Microsystems, Inc.): "Permission to use, copy, modify, and distribute this
  software is freely granted, provided that this notice is preserved." The notices are kept in the two
  files' headers.
- `lj-infer` (`ops/mathfn.rs`): `erf`, `logistic` and the softmax exponential follow ONNX Runtime's MLAS
  kernels, (c) Microsoft Corporation: MIT. `log` follows Eigen's `plog_impl_float`
  (`GenericPacketMathFunctions.h`, (c) 2007 Julien Pommier, 2014 Pedro Gonnet, 2009-2019 Gael
  Guennebaud): MPL-2.0, flagged in `PORTED-CODE.md`.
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


def permissive(expr):
    """True if some choice the SPDX expression offers is made only of permissive licences."""
    alts = [a.strip(" ()") for a in re.split(r"\s+OR\s+", expr.replace("/", " OR "))]
    return any(all(p.strip(" ()") in PERMISSIVE for p in re.split(r"\s+AND\s+", alt)) for alt in alts)


def allowed_anyway(expr, name):
    """MPL-2.0 is accepted for the symphonia family only (owner's decision)."""
    return name.startswith("symphonia") and expr.strip() == "MPL-2.0"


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


def main():
    rows, build_rows = {}, {}
    for label, triple in TARGETS.items():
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
    print("what each crate declares in its manifest. **Flag** marks a licence that is not plainly permissive.\n")
    print("Not crates, but loaded by the Linux binary at run time from the system: `libasound.so.2`")
    print("(alsa-lib, LGPL-2.1+, linked dynamically through the `alsa-sys` crate), and, opened with dlopen when")
    print("present: libdbus-1 (folder dialog portal), libxkbcommon, libX11/libxcb, libwayland-client, libvulkan,")
    print("libEGL/libGL. None of them is shipped with the app.\n")
    flagged = []
    for title, table in (("Linked into the binary", rows), ("Build time only (build scripts, proc macros)", build_rows)):
        print(f"## {title}\n")
        print("| Crate | Version | Licence | Targets | Flag |")
        print("|---|---|---|---|---|")
        for (name, ver), (lic, targets) in sorted(table.items()):
            flag = "" if permissive(lic) else "**yes**"
            if flag:
                flagged.append((title, name, ver, lic))
            tl = ", ".join(t for t in TARGETS if t in targets)
            print(f"| {name} | {ver} | {lic} | {tl} | {flag} |")
        print()
    print(PORTED)
    print(BUNDLED)
    print("## Flagged\n")
    for title, name, ver, lic in flagged:
        allowed = "allowed (symphonia family)" if allowed_anyway(lic, name) else "NOT ALLOWED"
        print(f"- {name} {ver}: {lic} ({title.lower()}) - {allowed}")
    if not flagged:
        print("- none")
    print(f"\nTotals: {len(rows)} linked crates, {len(build_rows)} build-time-only crates.", file=sys.stderr)


main()
