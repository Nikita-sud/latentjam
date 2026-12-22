# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
"""Two builds of the decoders over the same songs: are the samples equal to the bit, and how long
does the analysis of a song take with each?

python3 -I compare.py <folder of songs> <old examples folder> <new examples folder> [rounds]

An examples folder holds lj-analysis' `decode_digest` and `path_bench`. The builds take turns, one
thread; the table has medians in ms per song (its three windows). Exits 1 when a digest differs.
"""

import csv
import io
import statistics
import subprocess
import sys

songs, old, new = sys.argv[1:4]
rounds = int(sys.argv[4]) if len(sys.argv) > 4 else 3
builds = {"old": old, "new": new}


def run(folder, tool, *args):
    done = subprocess.run([f"{folder}/{tool}", *args], check=True, capture_output=True, text=True)
    return done.stdout


same = True
for mode in ("raw", "windows"):
    digests = {b: run(folder, "decode_digest", mode, songs) for b, folder in builds.items()}
    equal = digests["old"] == digests["new"] and digests["new"].strip() != ""
    same &= equal
    lines = len(digests["new"].splitlines())
    print(f"Digests, {mode}: {lines} lines, {'equal' if equal else 'DIFFERENT'}\n")

COLUMNS = {"decode": "read_wall_ms", "seeks": "seek_wall_ms", "whole song": "total_wall_ms"}
times = {}
for _ in range(rounds):
    for build, folder in builds.items():
        text = run(folder, "path_bench", "stages", songs, "3")
        for row in csv.DictReader(io.StringIO(text)):
            for column, field in COLUMNS.items():
                times.setdefault((row["file"], column, build), []).append(float(row[field]))
print("| song | " + " | ".join(f"{c}, old → new" for c in COLUMNS) + " |")
print("|---" * (len(COLUMNS) + 1) + "|")
for song in sorted({key[0] for key in times}):
    cells = []
    for column in COLUMNS:
        a, b = (statistics.median(times[song, column, build]) for build in builds)
        cells.append(f"{a:.1f} → {b:.1f}")
    print(f"| {song} | " + " | ".join(cells) + " |")
sys.exit(0 if same else 1)
