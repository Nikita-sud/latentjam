#!/usr/bin/env bash
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
#
# Small measuring helpers for the Linux check. Source this file, then call:
#   mem <pid>            RSS and PSS from /proc/<pid>/smaps_rollup
#   cpu <pid> [secs]     average CPU % over secs (default 10), from /proc/<pid>/stat ticks
#   cold_start [args]    seconds from exec to the LatentJam window being mapped (app left running)
mem() {
    awk '/^Rss:/ {r=$2} /^Pss:/ {p=$2} END {printf "RSS %.1f MiB, PSS %.1f MiB\n", r/1024, p/1024}' \
        "/proc/$1/smaps_rollup"
}
cpu() {
    local pid=$1 secs=${2:-10} hz a b
    hz=$(getconf CLK_TCK)
    a=$(awk '{print $14 + $15}' "/proc/$pid/stat")
    sleep "$secs"
    b=$(awk '{print $14 + $15}' "/proc/$pid/stat")
    awk -v a="$a" -v b="$b" -v hz="$hz" -v s="$secs" \
        'BEGIN {printf "CPU %.1f %% of one core over %d s (%d ticks)\n", (b - a) * 100 / hz / s, s, b - a}'
}
cold_start() {
    local t0 t1
    t0=$(date +%s.%N)
    "${LJ_BIN:-/work/target/release/latentjam}" "$@" >/tmp/app.log 2>&1 &
    # Poll every 10 ms ourselves: xdotool's own --sync only looks every half second.
    until xdotool search --onlyvisible --name '^LatentJam$' >/dev/null 2>&1; do sleep 0.01; done
    t1=$(date +%s.%N)
    awk -v a="$t0" -v b="$t1" 'BEGIN {printf "window mapped after %.3f s\n", b - a}'
}
