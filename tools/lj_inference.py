# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
"""Host bindings to the app's Rust engine. Needs NumPy and rustup toolchain 1.98.0."""
from contextlib import contextmanager
import ctypes as ct
from functools import lru_cache
import hashlib
import json
import os
from pathlib import Path
import subprocess

import numpy as np

TOOLS = Path(__file__).resolve().parent
SAMPLES = 320_000
EMBEDDING_DIM = 384
SCORES = 27
MAX_ROWS = 4096


@lru_cache(maxsize=1)
def _library():
    # Pin both tools. A system rustc can precede rustup on PATH, including under Homebrew.
    def tool(name):
        return subprocess.check_output(["rustup", "which", "--toolchain", "1.98.0", name], text=True).strip()

    # Ask Cargo where the host cdylib went, including with a custom CARGO_TARGET_DIR.
    build = subprocess.check_output([
        tool("cargo"), "rustc", "--lib", "--crate-type", "cdylib",
        "--release", "--frozen", "--target", "host-tuple", "--message-format=json-render-diagnostics",
        "--config", 'profile.release.strip="none"',  # No platform strip tool needed for this host-only build.
    ], cwd=TOOLS.parent / "core/inference/rust", env=dict(os.environ, RUSTC=tool("rustc")), text=True)
    for line in build.splitlines():
        record = json.loads(line)
        if record.get("reason") == "compiler-artifact" and record["target"]["name"] == "lj_infer_mobile":
            path = next(f for f in record["filenames"] if f.endswith((".so", ".dylib", ".dll")))
            break
    else:
        raise RuntimeError("Cargo reported no lj_infer_mobile library")
    lib = ct.CDLL(path)
    floats = np.ctypeslib.ndpointer(dtype=np.float32, flags=("C_CONTIGUOUS", "ALIGNED"))
    lib.lj_infer_open.argtypes = [ct.c_void_p, ct.c_size_t, ct.c_int32]
    lib.lj_infer_open.restype = ct.c_void_p
    lib.lj_infer_close.argtypes = [ct.c_void_p]
    lib.lj_infer_close.restype = None
    lib.lj_infer_audio.argtypes = [ct.c_void_p, floats, floats]
    lib.lj_infer_audio.restype = ct.c_bool
    lib.lj_infer_semantic.argtypes = [ct.c_void_p, floats, ct.c_size_t, floats]
    lib.lj_infer_semantic.restype = ct.c_bool
    return lib


@contextmanager
def _model(path, name, kind):
    # The mobile loader accepts trusted assets only. Never pass arbitrary ONNX bytes.
    data = Path(path).read_bytes()
    hashes = json.loads((TOOLS / "runtime/models.json").read_text())
    if hashlib.sha256(data).hexdigest() != hashes[name]:
        raise ValueError(f"{path} does not match this checkout's {name}")
    lib = _library()
    handle = lib.lj_infer_open(data, len(data), kind)
    if not handle:
        raise RuntimeError(f"lj-infer could not open {path}")
    try:
        yield lib, handle
    finally:
        lib.lj_infer_close(handle)


def audio_embedding(model, samples):
    """One 10-second mono window at 32 kHz, yielding the raw 384-dimensional embedding."""
    wave = np.require(samples, dtype=np.float32, requirements=["C", "A"])
    if wave.shape != (SAMPLES,):
        raise ValueError(f"Expected ({SAMPLES},) samples, got {wave.shape}")
    out = np.empty(EMBEDDING_DIM, dtype=np.float32)
    with _model(model, "mnv4_audio.onnx", 1) as (lib, handle):
        if not lib.lj_infer_audio(handle, wave, out):
            raise RuntimeError("lj-infer audio evaluation failed")
    return out


def semantic_scores(model, embeddings):
    """Return 27 scores per embedding, batching large libraries within the C ABI limit."""
    x = np.require(embeddings, dtype=np.float32, requirements=["C", "A"])
    if x.ndim != 2 or x.shape[1] != EMBEDDING_DIM:
        raise ValueError(f"Expected (rows, {EMBEDDING_DIM}) embeddings, got {x.shape}")
    out = np.empty((len(x), SCORES), dtype=np.float32)
    with _model(model, "universal_semantic_head.onnx", 3) as (lib, handle):
        for start in range(0, len(x), MAX_ROWS):
            block = slice(start, start + MAX_ROWS)
            if not lib.lj_infer_semantic(handle, x[block], len(x[block]), out[block]):
                raise RuntimeError(f"lj-infer semantic evaluation failed at row {start}")
    return out
