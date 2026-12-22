# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
"""A made-up stereo piece of four minutes (chords, a beat and noise; no one's music) as a WAV file.

python3 -I song.py out.wav
"""

import sys
import wave

import numpy as np

RATE = 44100
n = RATE * 240
t = np.arange(n) / RATE
rng = np.random.default_rng(5)
x = np.zeros((n, 2))
for k, f in enumerate([110, 165, 220, 277.2, 330, 440, 660]):
    swell = 0.5 + 0.5 * np.sin(2 * np.pi * (0.05 + 0.03 * k) * t + k)
    tone = sum(a * np.sin(2 * np.pi * f * h * t) for h, a in ((1, 1.0), (2, 0.4), (3, 0.2)))
    x[:, 0] += swell * tone * (0.3 + 0.05 * k)
    x[:, 1] += swell * tone * (0.6 - 0.05 * k)
beat = np.exp(-((t * 2) % 1) * 18)
x += (beat * rng.standard_normal(n) * 1.2)[:, None]
x += rng.standard_normal((n, 2)) * 0.03
x = (x / np.abs(x).max() * 0.8 * 32767).astype("<i2")
with wave.open(sys.argv[1], "wb") as w:
    w.setnchannels(2)
    w.setsampwidth(2)
    w.setframerate(RATE)
    w.writeframes(x.tobytes())
