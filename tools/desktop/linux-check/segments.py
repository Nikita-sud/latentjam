#!/usr/bin/env python3
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
#
# Splits a recording into runs of one dominant frequency (or silence) at 50 ms resolution.
# Usage: segments.py recording.wav   (needs numpy)
import sys, wave, numpy as np
w = wave.open(sys.argv[1]); rate = w.getframerate(); ch = w.getnchannels()
x = np.frombuffer(w.readframes(w.getnframes()), dtype=np.int16).astype(np.float64).reshape(-1, ch)[:, 0]
step = rate // 20
labels = []
for i in range(0, len(x) - step, step):
    seg = x[i:i+step]; rms = np.sqrt((seg**2).mean())
    if rms < 20: labels.append(0); continue
    spec = np.abs(np.fft.rfft(seg * np.hanning(len(seg)), n=step*8)); f = np.fft.rfftfreq(step*8, 1/rate)
    labels.append(int(round(f[spec.argmax()] / 10) * 10))
print(f"{sys.argv[1]}: {len(x)/rate:.2f} s, {rate} Hz {ch} ch")
start = 0
for i in range(1, len(labels) + 1):
    if i == len(labels) or labels[i] != labels[start]:
        name = "silence" if labels[start] == 0 else f"{labels[start]} Hz"
        print(f"  {start*0.05:6.2f} - {i*0.05:6.2f} s  ({(i-start)*0.05:5.2f} s)  {name}")
        start = i
