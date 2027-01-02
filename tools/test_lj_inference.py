# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
"""Offline host smoke tests. Run python3 -m unittest tools.test_lj_inference."""
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import unittest

import numpy as np

if __package__:
    from .lj_inference import audio_embedding, semantic_scores
    from .diagnostics import smart_stand as stand
else:
    from lj_inference import audio_embedding, semantic_scores
    from diagnostics import smart_stand as stand


TOOLS = Path(__file__).resolve().parent
ASSETS = TOOLS.parent / "androidApp/src/main/assets/ml"
AUDIO = ASSETS / "mnv4_audio.onnx"
HEAD = ASSETS / "universal_semantic_head.onnx"


class InferenceTest(unittest.TestCase):
    def test_audio_fixture(self):
        with tempfile.TemporaryDirectory() as directory:
            out = Path(directory) / "s384.bin"
            subprocess.run([sys.executable, str(TOOLS / "make_embedding_fixture.py"), str(AUDIO), str(out)],
                           check=True, cwd=directory)
            data = out.read_bytes()
        self.assertEqual(struct.unpack_from("<i", data), (384,))
        v = np.frombuffer(data, dtype="<f4", offset=4)
        self.assertEqual(v.shape, (384,))
        self.assertAlmostEqual(float(np.linalg.norm(v)), 1.0, places=5)

    def test_head_across_abi_batch_boundary(self):
        x = np.zeros((4097, 768), dtype=np.float32)[:, ::2]
        x[:, 0] = 1
        x[-1, :2] = [0, 1]
        y = semantic_scores(HEAD, x)
        self.assertEqual(y.shape, (4097, 27))
        self.assertTrue(np.isfinite(y).all())
        np.testing.assert_array_equal(y[[0, -1]], semantic_scores(HEAD, x[[0, -1]]))
        self.assertFalse(np.array_equal(y[0], y[-1]))

    def test_rejects_wrong_inputs(self):
        with self.assertRaises(ValueError):
            audio_embedding(AUDIO, np.zeros(319999))
        with self.assertRaises(ValueError):
            semantic_scores(HEAD, np.zeros((1, 960)))
        with self.assertRaises(ValueError):
            semantic_scores(AUDIO, np.zeros((1, 384)))
        with self.assertRaises(RuntimeError):
            semantic_scores(HEAD, np.full((1, 384), np.nan))

    def test_smart_stand_semantics(self):
        def string(value):
            return struct.pack(">i", len(value)) + value.encode("ascii")

        version = (ASSETS / "embedding_version.txt").read_text().strip()
        index = struct.pack(">ii", 0x4C4A4958, 4) + string(version) + struct.pack(">ii", 384, 2)
        vectors = np.eye(2, 384, dtype=">f2")
        for tid, row in zip(("1", "2"), vectors):
            index += string(tid) + row.tobytes() + string("revision")
        with tempfile.TemporaryDirectory() as directory:
            state = Path(directory)
            (state / "files").mkdir()
            (state / "files/smart_index.bin").write_bytes(index + struct.pack(">i", 0))
            stand.semantics(state, state)
            rows = [line.split("\t") for line in (state / "semantics.tsv").read_text().splitlines()]
            self.assertEqual(list(stand.chain_facts(state, state)), ["1", "2"])
        self.assertEqual([r[0] for r in rows], ["1", "2"])
        np.testing.assert_array_equal(np.array([r[1:] for r in rows], dtype=np.float32), semantic_scores(HEAD, vectors))


if __name__ == "__main__":
    unittest.main()
