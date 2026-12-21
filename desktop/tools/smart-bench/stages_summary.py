#!/usr/bin/env python3
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
"""Summarises `path_bench stages` CSV files: per format and length, the median over the
repetitions of each stage's wall and CPU ms per track, its share of the track's wall time, and
the allocations per track. Several CSV files (sets run at different times) are pooled per
(format, length) and the spread over sets is shown as min..max of the per-set medians.

    python3 tools/smart-bench/stages_summary.py stages1.csv [stages2.csv ...]
"""
import csv
import statistics as st
import sys
from collections import defaultdict

STAGES = ["open", "seek", "read", "mono", "resample", "cover", "model", "pool", "install"]


def load(path):
    with open(path) as f:
        return list(csv.DictReader(f))


def main(paths):
    sets = [load(p) for p in paths]
    # (format, length) -> set index -> list of rows
    groups = defaultdict(lambda: defaultdict(list))
    for i, rows in enumerate(sets):
        for r in rows:
            groups[(r["format"], float(r["duration_s"]))][i].append(r)
    bad = sum(1 for rows in sets for r in rows if r["bit_equal"] != "true")
    print(f"{sum(len(s) for s in sets)} track runs in {len(sets)} sets; not bit-equal: {bad}")
    head = "format  len_s win " + " ".join(f"{s:>9}" for s in STAGES) + "    total  cpu_tot  outside%  allocs  alloc_MB"
    print("\nwall ms per track (median of runs; all sets pooled)")
    print(head)
    for (fmt, d), by_set in sorted(groups.items()):
        rows = [r for rs in by_set.values() for r in rs]
        med = lambda k: st.median(float(r[k]) for r in rows)
        tot = med("total_wall_ms")
        model = med("model_wall_ms")
        allocs = st.median(sum(int(r[f"{s}_allocs"]) for s in STAGES) for r in rows)
        mb = st.median(sum(float(r[f"{s}_alloc_mb"]) for s in STAGES) for r in rows)
        line = f"{fmt:<7} {d:5.0f} {rows[0]['windows']:>3} " + " ".join(
            f"{med(s + '_wall_ms'):9.2f}" for s in STAGES
        )
        line += f" {tot:8.1f} {med('total_cpu_ms'):8.1f} {100 * (tot - model) / tot:8.1f}% {allocs:7.0f} {mb:9.1f}"
        print(line)
    print("\nthread CPU ms per track, stages outside the model (median)")
    print("format  len_s " + " ".join(f"{s:>9}" for s in STAGES if s != "model"))
    for (fmt, d), by_set in sorted(groups.items()):
        rows = [r for rs in by_set.values() for r in rs]
        med = lambda k: st.median(float(r[k]) for r in rows)
        print(
            f"{fmt:<7} {d:5.0f} "
            + " ".join(f"{med(s + '_cpu_ms'):9.2f}" for s in STAGES if s != "model")
        )
    if len(sets) > 1:
        print("\nspread over sets: per-set median of total wall ms (min..max)")
        for (fmt, d), by_set in sorted(groups.items()):
            meds = [st.median(float(r["total_wall_ms"]) for r in rs) for rs in by_set.values()]
            print(f"{fmt:<7} {d:5.0f}  {min(meds):8.1f} .. {max(meds):8.1f}")
    # Per format, a 210-s track: shares of the wall time.
    print("\nshare of wall time, 210-s tracks (all formats pooled per format)")
    for (fmt, d), by_set in sorted(groups.items()):
        if d != 210:
            continue
        rows = [r for rs in by_set.values() for r in rs]
        tot = st.median(float(r["total_wall_ms"]) for r in rows)
        parts = {s: st.median(float(r[s + "_wall_ms"]) for r in rows) for s in STAGES}
        print(f"{fmt:<7} " + " ".join(f"{s} {100 * v / tot:5.1f}%" for s, v in parts.items()))


if __name__ == "__main__":
    main(sys.argv[1:])
