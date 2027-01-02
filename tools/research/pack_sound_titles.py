#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Pack the localized mix title directions for the fp_window encoder.

The lead cue has double weight. Reference means and standard deviations
are for the quantized directions on 5,121 normalized music windows from
the same training corpus as words.ljq. Run from the repository root.
The phone library is never an input to this packer.
"""
import hashlib
from pathlib import Path
import struct

import numpy as np

ROOT = Path(__file__).resolve().parents[2]
ML = ROOT / "androidApp/src/main/assets/ml"
OUT = ROOT / "composeApp/src/commonMain/composeResources/files/sound_titles.ljt"
MODEL = "fp-window48000-bn-qat-b32-51495f03-v1"
# Title key, training mean, standard deviation, cues from the shared sound-search model.
TITLES = [
    ('orchestral', 0.019652990624308586, 0.17361031472682953, ('orchestral', 'orchestra', 'string section', 'soundtrack')),
    ('dance_pop', -0.014571630395948887, 0.16818255186080933, ('dance pop', 'pop', 'danceable')),
    ('acoustic', 0.011429269798099995, 0.15873612463474274, ('acoustic guitar', 'acoustic instrumentation', 'fingerpicked guitar', 'folk')),
    ('ballads', 0.015754390507936478, 0.19622203707695007, ('ballad', 'tender', 'melancholic')),
    ('edm', -0.017768090590834618, 0.19195130467414856, ('edm', 'trance', 'techno', 'explosive')),
    ('downtempo', 0.0033930300269275904, 0.15877559781074524, ('downtempo', 'lounge', 'chillout', 'slow tempo')),
    ('jazz', -0.0045213098637759686, 0.1265784651041031, ('jazz', 'saxophone', 'swing', 'soul')),
    ('folk', 0.003951809834688902, 0.1241777315735817, ('accordion', 'world music', 'folk', 'harmonica')),
    ('dark', 0.005027499981224537, 0.1661582738161087, ('dark', 'eerie', 'experimental', 'ominous')),
    ('beats', -0.023981619626283646, 0.1843528151512146, ('turntable scratching', 'drum machine', 'hi-hat', 'broken rhythm')),
    ('groove', 0.0025453900452703238, 0.15350091457366943, ('soul', 'bossa nova', 'smooth and flowing', 'laid back')),
    ('dream', 0.018398549407720566, 0.13654926419258118, ('sensual', 'smooth and flowing', 'dreamy', 'introspective')),
    ('soaring', 0.020700039342045784, 0.16294452548027039, ('uplifting', 'romantic', 'euphoric', 'melodic')),
    ('piano', 0.017112109810113907, 0.2005167305469513, ('piano', 'solo piano', 'serene')),
    ('ambient', 0.01922505907714367, 0.1933547854423523, ('ambient', 'meditative', 'beatless')),
    ('synth', 0.0027672001160681248, 0.18838700652122498, ('synthesizer', 'synth arpeggio', 'synth bass', 'synthwave')),
    ('funk', -0.00023345999943558127, 0.18134427070617676, ('funk', 'bass guitar', 'syncopated')),
    ('disco', -0.008181409910321236, 0.16929897665977478, ('disco', 'eighties pop', 'danceable')),
    ('rock', -0.00399274006485939, 0.1692008376121521, ('rock', 'electric guitar', 'guitar solo', 'classic rock')),
    ('heavy', -0.011005399748682976, 0.1715381145477295, ('metal', 'distorted guitar', 'hard rock', 'aggressive')),
    ('rap', -0.021472590044140816, 0.14448751509189606, ('rap', 'hip hop', 'rapping')),
    ('trap', -0.011468189768493176, 0.1666235625743866, ('trap', 'bass heavy', 'rumbling sub bass')),
    ('club', -0.012699799612164497, 0.1912943571805954, ('house', 'dance', 'eurodance', 'steady beat')),
    ('latin', -0.00313748000189662, 0.13124708831310272, ('latin music', 'salsa', 'hand drums')),
    ('indie', 6.879000284243375e-05, 0.17442378401756287, ('indie rock', 'indie', 'clean electric guitar', 'shoegaze')),
    ('soul', -0.009141550399363041, 0.15964215993881226, ('soul', 'r&b', 'singing')),
    ('bass', -0.012433210387825966, 0.1780509054660797, ('big drop', 'dubstep', 'bass heavy', 'sub bass')),
    ('breaks', -0.02109948918223381, 0.19802266359329224, ('broken rhythm', 'breakbeat', 'drum and bass')),
    ('fast', -0.009923379868268967, 0.17984317243099213, ('fast tempo', 'loud and intense', 'high energy')),
    ('calm', 0.027820250019431114, 0.17663562297821045, ('serene', 'soothing', 'melodic', 'low energy')),
    ('classical', 0.01756083033978939, 0.1633758246898651, ('chamber music', 'violin', 'cello', 'classical')),
    ('cinematic', 0.01797422021627426, 0.13770848512649536, ('suspenseful', 'dramatic', 'soundtrack', 'anxious')),
]


def load_directions():
    words = ML / "words.ljq"
    assert hashlib.sha256(words.read_bytes()).hexdigest() == "cf13f3c79bd6a3ed4f9aff10dd77580edf477411b2ccf5429992b9e996fa8ef5"
    assert (ML / "embedding_version.txt").read_text().strip() == MODEL
    result = {}
    with words.open("rb") as f:
        magic, count = struct.unpack("<4s12xI", f.read(20))
        assert magic == b"LJQ1" and count == 235
        for _ in range(count):
            f.read(4)  # Positive per-row scale cancels under normalization.
            v = np.frombuffer(f.read(384), dtype=np.int8).astype(float)
            n, = struct.unpack("<I", f.read(4))
            key = f.read(n).decode().split("|")[0]
            result[key] = v / np.linalg.norm(v)
        assert not f.read(1)
    return result


def main():
    vectors = load_directions()
    with OUT.open("wb") as out:
        out.write(b"LJT1" + struct.pack("<I", len(TITLES)))
        for key, mean, sd, cues in TITLES:
            v = vectors[cues[0]] + sum(vectors[cue] for cue in cues)
            q = np.rint(v * (127 / np.max(np.abs(v)))).astype(np.int8)
            out.write(struct.pack("<B", len(key)) + key.encode("ascii"))
            out.write(struct.pack("<ff", mean, sd) + q.tobytes())


if __name__ == "__main__":
    main()
