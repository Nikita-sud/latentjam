#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
"""Pack the localized mix title directions for the S384-C QAT preview.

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
OUT = ROOT / "composeApp/src/commonMain/composeResources/files/sound_titles.bin"
MODEL = "s384-c62500-qat-b32-v2"
# Title key, training mean, standard deviation, cues from the shared sound-search model.
TITLES = [
    ("orchestral", 0.00622354, 0.16882840, ('orchestral', 'orchestra', 'string section', 'soundtrack')),
    ("dance_pop", -0.00749574, 0.16181880, ('dance pop', 'pop', 'danceable')),
    ("acoustic", 0.00177218, 0.15553628, ('acoustic guitar', 'acoustic instrumentation', 'fingerpicked guitar', 'folk')),
    ("ballads", 0.01393270, 0.18931593, ('ballad', 'tender', 'melancholic')),
    ("edm", -0.00974388, 0.18160889, ('edm', 'trance', 'techno', 'explosive')),
    ("downtempo", 0.00230302, 0.15530050, ('downtempo', 'lounge', 'chillout', 'slow tempo')),
    ("jazz", -0.01325622, 0.13062953, ('jazz', 'saxophone', 'swing', 'soul')),
    ("folk", -0.00524283, 0.12471797, ('accordion', 'world music', 'folk', 'harmonica')),
    ("dark", 0.01050861, 0.16540410, ('dark', 'eerie', 'experimental', 'ominous')),
    ("beats", -0.01677539, 0.18052693, ('turntable scratching', 'drum machine', 'hi-hat', 'broken rhythm')),
    ("groove", -0.00070631, 0.15154916, ('soul', 'bossa nova', 'smooth and flowing', 'laid back')),
    ("dream", 0.01875437, 0.13782363, ('sensual', 'smooth and flowing', 'dreamy', 'introspective')),
    ("soaring", 0.02343261, 0.15716144, ('uplifting', 'romantic', 'euphoric', 'melodic')),
    ("piano", 0.01680764, 0.19383191, ('piano', 'solo piano', 'serene')),
    ("ambient", 0.02265850, 0.18682636, ('ambient', 'meditative', 'beatless')),
    ("synth", 0.00604774, 0.18475874, ('synthesizer', 'synth arpeggio', 'synth bass', 'synthwave')),
    ("funk", -0.00444832, 0.17652064, ('funk', 'bass guitar', 'syncopated')),
    ("disco", -0.00547257, 0.16145544, ('disco', 'eighties pop', 'danceable')),
    ("rock", -0.01007611, 0.16289095, ('rock', 'electric guitar', 'guitar solo', 'classic rock')),
    ("heavy", -0.00698216, 0.16556443, ('metal', 'distorted guitar', 'hard rock', 'aggressive')),
    ("rap", -0.01393781, 0.14100583, ('rap', 'hip hop', 'rapping')),
    ("trap", 0.00148525, 0.15852692, ('trap', 'bass heavy', 'rumbling sub bass')),
    ("club", -0.00593401, 0.18114381, ('house', 'dance', 'eurodance', 'steady beat')),
    ("latin", -0.00703750, 0.13387909, ('latin music', 'salsa', 'hand drums')),
    ("indie", -0.00445350, 0.16564789, ('indie rock', 'indie', 'clean electric guitar', 'shoegaze')),
    ("soul", -0.00881266, 0.15354834, ('soul', 'r&b', 'singing')),
    ("bass", -0.00011682, 0.17030291, ('big drop', 'dubstep', 'bass heavy', 'sub bass')),
    ("breaks", -0.01063435, 0.19028318, ('broken rhythm', 'breakbeat', 'drum and bass')),
    ("fast", -0.00382009, 0.17428323, ('fast tempo', 'loud and intense', 'high energy')),
    ("calm", 0.02386365, 0.17177813, ('serene', 'soothing', 'melodic', 'low energy')),
    ("classical", 0.00578493, 0.15574671, ('chamber music', 'violin', 'cello', 'classical')),
    ("cinematic", 0.01057871, 0.13519617, ('suspenseful', 'dramatic', 'soundtrack', 'anxious')),
]


def load_directions():
    words = ML / "words.ljq"
    assert hashlib.sha256(words.read_bytes()).hexdigest() == "5acd60bb06c6d7a56cf20f9c5e1ffde33213d3dba6ceec34b27a3f2e1469c374"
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
