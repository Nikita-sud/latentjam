#!/usr/bin/env python3
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
#
# Checks the gapless pairs of make-gapless-music.sh in a recording: for each pitch given, finds
# where it sounds and fits a sine of that pitch to every 5 ms window of it. A gap, a click or a
# jump of phase at the cut between the two files shows as a window the sine does not fit; a
# continuous join fits like the rest. Prints, per pitch: how long it sounded, the worst window
# (its residual as a share of the signal, and where it is from the pitch's start: the cut is at
# 2.504 s), and the median.
# Usage: joins.py recording.wav 600 700 800 900 1100 1200   (needs numpy)
import sys, wave, numpy as np

w = wave.open(sys.argv[1])
rate = w.getframerate()
ch = w.getnchannels()
x = np.frombuffer(w.readframes(w.getnframes()), dtype=np.int16).astype(np.float64).reshape(-1, ch)[:, 0]
step = rate // 20


def pitch(seg):
    spec = np.abs(np.fft.rfft(seg * np.hanning(len(seg)), n=len(seg) * 8))
    f = np.fft.rfftfreq(len(seg) * 8, 1 / rate)
    return f[spec.argmax()]


labels = []
for i in range(0, len(x) - step, step):
    seg = x[i:i + step]
    labels.append(0 if np.sqrt((seg ** 2).mean()) < 20 else int(round(pitch(seg) / 10) * 10))

win = rate // 200
for freq in map(int, sys.argv[2:]):
    runs, start = [], None
    for i, l in enumerate(labels + [0]):
        if l == freq and start is None:
            start = i
        elif l != freq and start is not None:
            runs.append((start, i))
            start = None
    if not runs:
        print(f"{freq} Hz: not heard")
        continue
    a, b = max(runs, key=lambda r: r[1] - r[0])
    s0, s1 = a * step + step, b * step - step  # leave the ramps at either end out
    t = np.arange(win) / rate
    basis = np.stack([np.sin(2 * np.pi * freq * t), np.cos(2 * np.pi * freq * t), np.ones(win)], 1)
    worst, where, ratios = 0.0, 0, []
    for i in range(s0, s1 - win, win // 2):
        seg = x[i:i + win]
        coef, *_ = np.linalg.lstsq(basis, seg, rcond=None)
        res = seg - basis @ coef
        r = np.sqrt((res ** 2).mean()) / max(np.sqrt((seg ** 2).mean()), 1e-9)
        ratios.append(r)
        if r > worst:
            worst, where = r, i
    print(f"{freq} Hz: {(b - a) * 0.05:.2f} s at {a * 0.05:.2f} s; worst fit {worst:.4f} "
          f"at {(where - a * step) / rate:.3f} s into it; median {np.median(ratios):.4f}")
