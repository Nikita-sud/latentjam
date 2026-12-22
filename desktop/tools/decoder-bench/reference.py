# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
"""The app's decoders next to libavcodec's: whole songs, one thread, taking turns.

python3 -I reference.py <folder of songs> <decode_speed> <reference> [rounds]

The ratio is ours to theirs, the median over the rounds (below 1: ours is faster).
"""

import os
import statistics
import subprocess
import sys

songs, ours, theirs = sys.argv[1:4]
rounds = int(sys.argv[4]) if len(sys.argv) > 4 else 5
files = sorted(os.path.join(songs, f) for f in os.listdir(songs))
commands = {"ours": [ours, songs, "3"], "libavcodec": [theirs, "3", "-", *files]}
if any(f.endswith(".opus") for f in files):
    opus = [f for f in files if f.endswith(".opus")]
    commands["libopus"] = [theirs, "3", "libopus", *opus]
if any(f.endswith(".ogg") for f in files):
    commands["libvorbis"] = [theirs, "3", "libvorbis", *[f for f in files if f.endswith(".ogg")]]
times, frames = {}, {}
for _ in range(rounds):
    for who, command in commands.items():
        out = subprocess.run(command, check=True, capture_output=True, text=True).stdout
        for line in out.splitlines():
            song, n, ms = line.rsplit(" ", 2)
            if ms != "-":
                times.setdefault((song, who), []).append(float(ms))
                frames[song, who] = n
print("| song | ours, ms | libavcodec, ms | ours / libavcodec | the format's own library, ms |")
print("|---|---|---|---|---|")
for song in sorted({k[0] for k in times}):
    a, b = times.get((song, "ours")), times.get((song, "libavcodec"))
    if not a or not b:
        print(f"| {song} | not decoded by both |||")
        continue
    ratios = [x / y for x, y in zip(a, b)]
    own = [
        f"{w} {statistics.median(times[song, w]):.1f}"
        for w in ("libopus", "libvorbis")
        if (song, w) in times
    ]
    print(
        f"| {song} | {statistics.median(a):.1f} | {statistics.median(b):.1f} "
        f"| **{statistics.median(ratios):.2f}** ({min(ratios):.2f}–{max(ratios):.2f}) "
        f"| {', '.join(own)} |"
    )
