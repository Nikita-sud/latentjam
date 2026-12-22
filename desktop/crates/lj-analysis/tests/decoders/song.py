# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
"""Made-up sound for the decoder test (no one's music, no one's voice): a short piece with chords,
hits after quiet and noise, and a hum shaped like vowels for the speech codec.

python3 -I song.py <folder>    writes long.wav (2.5 s), short24.wav (1 s, 24 bits),
                               short16.wav (its upper 16 bits) and voice.wav (2.5 s, mono)
"""

import sys
import wave

import numpy as np

RATE = 44100
OUT = sys.argv[1]


def save(name, x, bits):
    """Rows of channels in -1..1, as whole numbers of that many bits."""
    v = np.round(x * (2 ** (bits - 1) - 1)).astype("<i4")
    raw = v.reshape(-1, 1).view("u1")[:, : bits // 8].tobytes()
    with wave.open(f"{OUT}/{name}", "wb") as w:
        w.setnchannels(x.shape[1])
        w.setsampwidth(bits // 8)
        w.setframerate(RATE)
        w.writeframes(raw)


def piece(seconds, hiss):
    n = int(RATE * seconds)
    t = np.arange(n) / RATE
    rng = np.random.default_rng(5)
    x = np.zeros((n, 2))
    for k, f in enumerate([110, 165, 220, 277.2, 330, 440, 660, 2500]):
        swell = 0.5 + 0.5 * np.sin(2 * np.pi * (0.4 + 0.2 * k) * t + k)
        tone = sum(a * np.sin(2 * np.pi * f * h * t) for h, a in ((1, 1.0), (2, 0.4), (3, 0.2)))
        x[:, 0] += swell * tone * (0.3 + 0.05 * k)
        x[:, 1] += swell * tone * (0.65 - 0.05 * k)
    hit = np.exp(-((t * 2.5) % 1) * 25)
    # Nearly quiet before each hit: long and short windows, and frames of few bits.
    x *= (0.02 + hit**0.3)[:, None]
    x += (hit * rng.standard_normal(n) * 2)[:, None] * [1.0, 0.6]
    x += rng.standard_normal((n, 2)) * hiss
    return x / np.abs(x).max() * 0.9


save("long.wav", piece(2.5, 0.01), 16)
short = piece(1.0, 0.0005)
save("short24.wav", short, 24)
save("short16.wav", short, 16)

n = int(RATE * 2.5)
t = np.arange(n) / RATE
pitch = 120 + 25 * np.sin(2 * np.pi * 1.3 * t)
phase = 2 * np.pi * np.cumsum(pitch) / RATE
voice = np.zeros(n)
first, second = 500 + 250 * np.sin(2 * np.pi * 1.9 * t), 1500 + 600 * np.sin(2 * np.pi * 1.1 * t)
for h in range(1, 45):
    f = h * pitch
    voice += np.sin(h * phase) * (
        np.exp(-(((f - first) / 130) ** 2)) + 0.5 * np.exp(-(((f - second) / 200) ** 2)) + 0.01
    )
syllable = np.clip(np.sin(2 * np.pi * 2.2 * t) * 3, 0, 1)
breath = np.random.default_rng(6).standard_normal(n) * 0.15 * (1 - syllable)
voice = voice * syllable + breath
save("voice.wav", (voice / np.abs(voice).max() * 0.8)[:, None], 16)
