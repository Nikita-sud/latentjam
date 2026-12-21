#!/usr/bin/env python3
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
"""Reads the `[smart stage]` lines (LJ_SMART_STAGES=1) of `smart_scale plan` runs: the first
press's stages as they came, then per stage the median over the later presses.

    python3 tools/smart-bench/smart_stages.py run.err [run2.err ...]
"""
import re
import statistics as st
import sys
from collections import defaultdict

LINE = re.compile(r"\[smart stage\] (.+?)\s+([0-9.]+) ms")


def presses(path):
    """The stage lines split per press (a `press` line closes one)."""
    out, cur = [], []
    for line in open(path):
        m = LINE.search(line)
        if not m:
            continue
        cur.append((m.group(1).rstrip(), float(m.group(2))))
        if m.group(1).strip() == "press":
            out.append(cur)
            cur = []
    if cur:
        out.append(cur)
    return out


for path in sys.argv[1:]:
    p = presses(path)
    print(f"== {path}: {len(p)} presses")
    print("first press (and what came before it):")
    for name, ms in p[0]:
        print(f"  {name:<32} {ms:9.2f} ms")
    later = defaultdict(list)
    for press in p[1:]:
        for name, ms in press:
            later[name].append(ms)
    print("later presses, median (min..max):")
    for name, v in later.items():
        print(f"  {name:<32} {st.median(v):9.2f} ms  ({min(v):.2f}..{max(v):.2f}, n={len(v)})")
