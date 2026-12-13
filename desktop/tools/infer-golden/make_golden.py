# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
"""Golden tensors for the app's three ONNX models, from the real ONNX Runtime.

Run inside the rig image (see run.sh / README.md):
    python make_golden.py --models /repo/androidApp/src/main/assets/ml --lib /build/libljq4.so \
        --fixtures /repo/core/smart/src/androidHostTest/resources/tokenizer_fixtures.tsv --out /out

Output layout (a fixed contract with the Rust engine's tests):
    <out>/<model>/<case>/NNNN.npy + index.tsv, <out>/<model>/cases.tsv, <out>/MANIFEST.txt
plus <out>/FINDINGS.txt (bitwise checks, timings) which the contract does not cover.

The `output` lines hold what the phone's session settings give: ORT's default optimisation level
(ORT_ENABLE_ALL; the app sets none), 1 intra-op and 1 inter-op thread, sequential, no CPU arena.
The `node` lines come from a second session with optimisations disabled and every node output added
as a graph output.
"""
import argparse
import datetime
import hashlib
import io
import os
import platform
import resource
import subprocess
import sys
import time

import numpy as np
import onnx
import onnxruntime as ort

AUDIO = "mnv4_audio"
TEXT = "text_encoder"
HEAD = "universal_semantic_head"
MODELS = (AUDIO, TEXT, HEAD)

SAMPLE_RATE = 32_000      # EmbeddingBackend.android.kt: 10 s windows at 32 kHz, not 20 s at 16 kHz
WINDOW = 320_000
TEXT_MAX_POSITIONS = 64   # the encoder's position table is [64, 256]
APP_MAX_TOKENS = 48       # TextEncoder.MAX_TOKENS
CLS, SEP, PAD = 2, 3, 0

DTYPES = {  # numpy dtype -> descr written in the .npy header (contract: f4 i8 u1 i1 i4 b1 only)
    np.dtype(np.float32): "<f4",
    np.dtype(np.int64): "<i8",
    np.dtype(np.uint8): "|u1",
    np.dtype(np.int8): "|i1",
    np.dtype(np.int32): "<i4",
    np.dtype(np.bool_): "|b1",
}

LOG = []


def log(line=""):
    print(line, flush=True)
    LOG.append(line)


# ---------------------------------------------------------------- sessions

def session(model_bytes, lib, opt=ort.GraphOptimizationLevel.ORT_ENABLE_ALL, intra=1, quiet=False):
    """The app's settings (OrtSessions.kt:26-34, IosOnnxInferenceProvider.swift:487-514); intra=0 is ORT's default."""
    so = ort.SessionOptions()
    so.graph_optimization_level = opt
    so.intra_op_num_threads = intra
    so.inter_op_num_threads = 1
    so.execution_mode = ort.ExecutionMode.ORT_SEQUENTIAL
    so.enable_cpu_mem_arena = False
    so.log_severity_level = 4 if quiet else 3
    if lib:
        so.register_custom_ops_library(lib)
    return ort.InferenceSession(model_bytes, sess_options=so, providers=["CPUExecutionProvider"])


def with_all_outputs(model_bytes):
    """The model with every node output appended as a graph output; returns (bytes, node output names in graph order)."""
    m = onnx.load_from_string(model_bytes)
    existing = {o.name for o in m.graph.output}
    names = []
    for node in m.graph.node:
        for name in node.output:
            if not name:
                continue
            names.append(name)
            if name not in existing:
                m.graph.output.append(onnx.ValueInfoProto(name=name))
                existing.add(name)
    return m.SerializeToString(), names


def set_q4_path(path):
    """Q4Conv1x1 reads LJ_Q4_PATH when each kernel is created: 'auto' = what the CPU offers."""
    if path == "auto":
        os.environ.pop("LJ_Q4_PATH", None)
    else:
        os.environ["LJ_Q4_PATH"] = path


def cpu_q4_paths():
    flags = ""
    try:
        with open("/proc/cpuinfo") as f:
            for line in f:
                if line.startswith("Features") or line.startswith("flags"):
                    flags = line.split(":", 1)[1].split()
                    break
    except OSError:
        pass
    auto = "i8mm" if "i8mm" in flags else ("dotprod" if "asimddp" in flags else "portable")
    paths = ["auto"]
    if platform.machine() in ("aarch64", "arm64") and auto == "i8mm":
        paths.append("dotprod")
    if auto != "portable":
        paths.append("portable")
    return auto, paths, " ".join(flags)


# ---------------------------------------------------------------- comparisons

def compare(a, b):
    """(identical, differing elements, max abs diff) bit for bit."""
    a = np.asarray(a)
    b = np.asarray(b)
    if a.shape != b.shape or a.dtype != b.dtype:
        return False, -1, float("inf")
    if a.size == 0:
        return True, 0, 0.0
    ab = np.ascontiguousarray(a).view(np.uint8).reshape(a.size, -1)
    bb = np.ascontiguousarray(b).view(np.uint8).reshape(b.size, -1)
    diff = int(np.any(ab != bb, axis=1).sum())
    if a.dtype.kind == "f":
        with np.errstate(invalid="ignore"):
            d = np.abs(a.astype(np.float64) - b.astype(np.float64))
        mad = float(np.nanmax(d)) if np.any(np.isfinite(d)) else float("nan")
    elif a.dtype == np.bool_:
        mad = float(diff > 0)
    else:
        mad = float(np.max(np.abs(a.astype(np.int64) - b.astype(np.int64))))
    return diff == 0, diff, mad


# ---------------------------------------------------------------- writing

def write_npy(path, arr):
    arr = np.ascontiguousarray(arr)
    descr = DTYPES.get(arr.dtype)
    if descr is None:
        raise ValueError(f"dtype {arr.dtype} is outside the contract")
    if arr.dtype.byteorder == ">":
        arr = arr.astype(arr.dtype.newbyteorder("<"))
    with open(path, "wb") as f:
        np.lib.format.write_array_header_1_0(f, {"descr": descr, "fortran_order": False, "shape": arr.shape})
        f.write(arr.tobytes(order="C"))


def write_case(model_dir, case, inputs, outputs, nodes):
    d = os.path.join(model_dir, case)
    os.makedirs(d, exist_ok=True)
    lines = []
    n = 0
    for kind, items in (("input", inputs), ("output", outputs), ("node", nodes)):
        for name, arr in items:
            arr = np.asarray(arr)
            fname = f"{n:04d}.npy"
            write_npy(os.path.join(d, fname), arr)
            lines.append(f"{kind}\t{name}\t{fname}\t{DTYPES[arr.dtype]}\t{','.join(str(s) for s in arr.shape)}")
            n += 1
    with open(os.path.join(d, "index.tsv"), "w") as f:
        f.write("\n".join(lines) + "\n")


# ---------------------------------------------------------------- audio cases

def music(seed):
    """Deterministic music-like 10 s: chords with harmonics, bass, kick, snare and hi-hat at a tempo of its own."""
    rng = np.random.default_rng(1000 + seed)
    t = np.arange(WINDOW) / SAMPLE_RATE
    bpm = float(rng.uniform(70, 175))
    beat = 60.0 / bpm
    root = 110.0 * 2 ** (rng.integers(0, 12) / 12)
    minor = bool(rng.integers(0, 2))
    third = 3 if minor else 4
    degrees = [[0, third, 7], [5, 5 + third, 12], [7, 7 + third, 14], [-3, 0, 4]]
    order = rng.permutation(4)
    harmonics = int(rng.integers(2, 9))
    bright = float(rng.uniform(0.5, 1.5))
    y = np.zeros(WINDOW)
    bar = 4 * beat
    for i in range(int(10 / bar) + 1):
        chord = degrees[order[i % 4]]
        start = i * bar
        seg = (t >= start) & (t < start + bar)
        tt = t[seg] - start
        env = np.minimum(tt / 0.02, 1.0) * np.exp(-tt * float(rng.uniform(0.3, 1.5)))
        for semis in chord:
            f0 = root * 2 * 2 ** (semis / 12)
            for k in range(1, harmonics + 1):
                if f0 * k < SAMPLE_RATE / 2:
                    y[seg] += 0.12 / k ** bright * np.sin(2 * np.pi * f0 * k * tt + rng.uniform(0, 2 * np.pi)) * env
        fb = root / 2 * 2 ** (chord[0] / 12)
        y[seg] += 0.25 * np.sin(2 * np.pi * fb * tt) * np.exp(-tt * 0.8)
    n_beats = int(10 / beat) + 1
    swing = float(rng.uniform(0, 0.08))
    for b in range(n_beats):
        s = int(b * beat * SAMPLE_RATE)
        if s >= WINDOW:
            break
        L = min(int(0.25 * SAMPLE_RATE), WINDOW - s)
        tt = np.arange(L) / SAMPLE_RATE
        y[s:s + L] += 0.6 * np.sin(2 * np.pi * (45 + 80 * np.exp(-tt * 30)) * tt) * np.exp(-tt * 12)  # kick
        if b % 2 == 1:
            Ls = min(int(0.18 * SAMPLE_RATE), WINDOW - s)
            noise = rng.standard_normal(Ls)
            noise = noise - np.concatenate([[0.0], noise[:-1]]) * 0.6
            y[s:s + Ls] += 0.3 * noise * np.exp(-np.arange(Ls) / SAMPLE_RATE * 25)  # snare
        for half in (0.0, 0.5 + swing):
            h = int((b + half) * beat * SAMPLE_RATE)
            Lh = min(int(0.04 * SAMPLE_RATE), WINDOW - h) if h < WINDOW else 0
            if Lh > 0:
                noise = rng.standard_normal(Lh)
                noise = np.diff(np.concatenate([[0.0], noise]))
                y[h:h + Lh] += 0.08 * noise * np.exp(-np.arange(Lh) / SAMPLE_RATE * 120)  # hi-hat
    peak = float(rng.uniform(0.3, 0.95))
    y *= peak / np.max(np.abs(y))
    desc = f"numpy music seed {seed}: {bpm:.1f} bpm, root {root:.1f} Hz, {'minor' if minor else 'major'}, {harmonics} harmonics, peak {peak:.2f}"
    return y.astype(np.float32), desc


def ffmpeg_audio(graph):
    raw = subprocess.run(["ffmpeg", "-v", "error", "-f", "lavfi", "-i", graph, "-t", "10", "-ac", "1",
                          "-ar", str(SAMPLE_RATE), "-f", "f32le", "-"], check=True, capture_output=True).stdout
    y = np.frombuffer(raw, dtype="<f4").astype(np.float32)
    out = np.zeros(WINDOW, np.float32)
    out[:min(WINDOW, y.size)] = y[:WINDOW]
    return out


def audio_cases():
    t = np.arange(WINDOW, dtype=np.float64) / SAMPLE_RATE
    cases = []

    def add(name, y, desc):
        y = np.asarray(y, dtype=np.float32)
        assert y.shape == (WINDOW,) and np.all(np.isfinite(y)), name
        cases.append((name, y.reshape(1, WINDOW), desc))

    add("silence", np.zeros(WINDOW), "all zeros")
    add("dc_pos_0p5", np.full(WINDOW, 0.5), "DC +0.5")
    add("dc_neg_1", np.full(WINDOW, -1.0), "DC -1.0")
    add("square_100hz_fullscale", np.where(np.sin(2 * np.pi * 100 * t) >= 0, 1.0, -1.0), "full-scale +-1 square, 100 Hz")
    imp = np.zeros(WINDOW); imp[WINDOW // 2] = 1.0
    add("impulse_mid", imp, "single sample 1.0 at index 160000")
    imp0 = np.zeros(WINDOW); imp0[0] = 1.0
    add("impulse_first", imp0, "single sample 1.0 at index 0")
    rng = np.random.default_rng(60)
    add("noise_m60dbfs", np.clip(rng.standard_normal(WINDOW) * 10 ** (-60 / 20), -1, 1), "gaussian white noise, std -60 dBFS, seed 60")
    rng = np.random.default_rng(20)
    add("noise_m20dbfs", np.clip(rng.standard_normal(WINDOW) * 10 ** (-20 / 20), -1, 1), "gaussian white noise, std -20 dBFS, seed 20")
    rng = np.random.default_rng(0)
    add("noise_0dbfs_uniform", rng.uniform(-1, 1, WINDOW), "uniform white noise in [-1,1], seed 0")
    add("sine_440", 0.5 * np.sin(2 * np.pi * 440 * t), "sine 440 Hz, amplitude 0.5")
    add("sine_60", 0.5 * np.sin(2 * np.pi * 60 * t), "sine 60 Hz, amplitude 0.5")
    add("sine_7000", 0.5 * np.sin(2 * np.pi * 7000 * t), "sine 7000 Hz, amplitude 0.5")
    add("chirp_20_16000", 0.5 * np.sin(2 * np.pi * (20 * t + (16000 - 20) / (2 * 10) * t ** 2)), "linear chirp 20 Hz -> 16 kHz over 10 s, amplitude 0.5")
    add("clipped_sine_220", np.clip(3.0 * np.sin(2 * np.pi * 220 * t), -1, 1), "sine 220 Hz amplitude 3 clipped to +-1")
    add("sine_440_1e-6", 1e-6 * np.sin(2 * np.pi * 440 * t), "very quiet sine 440 Hz, amplitude 1e-6")
    for seed in range(12):
        y, desc = music(seed)
        add(f"music_{seed:02d}", y, desc)
    y, _ = music(3)
    add("music_03_x4", 4.0 * y, "music_03 times 4, NOT clipped (values beyond +-1)")
    add("ffmpeg_chord_pink", ffmpeg_audio(
        "aevalsrc=exprs='0.18*sin(2*PI*261.63*t)+0.15*sin(2*PI*329.63*t)+0.15*sin(2*PI*392*t)+0.06*sin(2*PI*523.25*t)"
        "+0.08*sin(2*PI*65.4*t)*(0.5+0.5*sin(2*PI*2*t))':s=32000:d=10[a];anoisesrc=c=pink:r=32000:a=0.05:seed=7:d=10[b];"
        "[a][b]amix=inputs=2:normalize=0"), "ffmpeg lavfi: C-major chord + pulsing bass + pink noise (seed 7)")
    add("ffmpeg_tremolo_brown", ffmpeg_audio(
        "aevalsrc=exprs='0.3*sin(2*PI*196*t)*(0.5+0.5*sin(2*PI*3*t))+0.2*sin(2*PI*293.66*t)*(gt(mod(t\\,0.5)\\,0.25))':s=32000:d=10[a];"
        "anoisesrc=c=brown:r=32000:a=0.1:seed=11:d=10[b];[a][b]amix=inputs=2:normalize=0"),
        "ffmpeg lavfi: tremolo G + gated D (120 bpm eighths) + brown noise (seed 11)")
    return cases


AUDIO_INTERMEDIATES = {"silence", "sine_440", "music_00", "noise_0dbfs_uniform"}


# ---------------------------------------------------------------- text cases

def text_cases(vocab_size, fixtures_path):
    cases = []
    rng = np.random.default_rng(48)

    def add(name, ids, mask=None, types=None, desc=""):
        ids = np.asarray(ids, dtype=np.int64)
        if ids.ndim == 1:
            ids = ids[None, :]
        mask = np.ones_like(ids) if mask is None else np.asarray(mask, dtype=np.int64).reshape(ids.shape)
        types = np.zeros_like(ids) if types is None else np.asarray(types, dtype=np.int64).reshape(ids.shape)
        cases.append((name, {"input_ids": ids, "attention_mask": mask, "token_type_ids": types}, desc))

    def structured(n):
        if n == 1:
            return [CLS]
        return [CLS] + list(rng.integers(5, vocab_size, n - 2)) + [SEP]

    for n in (1, 2, 3, 8, 16, 32, 48, 64):
        add(f"b1_s{n}_cls_sep", structured(n), desc=f"batch 1, seq {n}: [CLS] random ids in 5..{vocab_size - 1} [SEP]")
    for n in (1, 2, 3, 8, 16, 32, 48, 64):
        add(f"b1_s{n}_anyid", rng.integers(0, vocab_size, n), desc=f"batch 1, seq {n}: uniform random ids in 0..{vocab_size - 1} (specials included)")
    add("b1_s16_type1", structured(16), types=np.ones(16), desc="batch 1, seq 16, token_type_ids all 1 (type table has 2 rows)")
    add("b1_s16_typemixed", structured(16), types=[0] * 8 + [1] * 8, desc="batch 1, seq 16, token_type_ids 0x8 then 1x8")

    def padded_batch(lengths, seq):
        ids = np.full((len(lengths), seq), PAD, np.int64)
        mask = np.zeros((len(lengths), seq), np.int64)
        for r, L in enumerate(lengths):
            if L > 0:
                ids[r, :L] = structured(L)
                mask[r, :L] = 1
        return ids, mask

    ids = np.stack([structured(16) for _ in range(4)])
    add("b4_s16_nopad", ids, desc="batch 4, seq 16, no padding")
    ids = np.stack([structured(48) for _ in range(16)])
    add("b16_s48_nopad", ids, desc="batch 16, seq 48, no padding")
    for name, lengths, seq in (("b3_s48_pad", [48, 20, 5], 48), ("b8_s64_pad", [64, 1, 2, 3, 17, 33, 48, 63], 64),
                               ("b16_s32_pad", list(rng.integers(1, 33, 16)), 32), ("b2_s8_pad", [8, 3], 8),
                               ("b5_s64_pad", [2, 64, 10, 40, 7], 64)):
        ids, mask = padded_batch(lengths, seq)
        add(name, ids, mask, desc=f"batch {len(lengths)}, seq {seq}, [PAD]=0 with attention_mask 0 past lengths {list(map(int, lengths))}")
    ids, mask = padded_batch([8, 0], 8)
    add("b2_s8_row_fully_masked", ids, mask, desc="batch 2, seq 8, second row all [PAD] with attention_mask all 0")
    ids, mask = padded_batch([16], 16)
    mask[0, 4:8] = 0
    add("b1_s16_mask_holes", ids, mask, desc="batch 1, seq 16, attention_mask 0 at positions 4..7 (not a suffix)")
    add("b2_s1", [[CLS], [SEP]], desc="batch 2, seq 1")

    rows = []
    with open(fixtures_path, encoding="utf-8") as f:
        for line in f:
            line = line.rstrip("\n")
            if not line:
                continue
            text, ids = line.split("\t")
            ids = [int(x) for x in ids.split(",")]
            if len(ids) > APP_MAX_TOKENS:  # BertWordPieceTokenizer.encode with maxLen 48: 47 pieces then [SEP]
                ids = ids[:APP_MAX_TOKENS - 1] + [SEP]
            rows.append((text, ids))
    longest = sorted(range(len(rows)), key=lambda i: -len(rows[i][1]))[:3]
    picks = sorted(set(list(range(0, len(rows), max(1, len(rows) // 16)))[:16] + longest))
    for i in picks:
        text, ids = rows[i]
        safe = text.replace("\t", " ").replace("\n", " ")
        add(f"fixture_{i:03d}", ids, desc=f"tokenizer_fixtures.tsv row {i} (app truncation to 48): {safe}")
    for k, start in enumerate((100, 500)):
        chunk = rows[start:start + 16]
        seq = max(len(r[1]) for r in chunk)
        ids = np.full((16, seq), PAD, np.int64)
        mask = np.zeros((16, seq), np.int64)
        for r, (_, row) in enumerate(chunk):
            ids[r, :len(row)] = row
            mask[r, :len(row)] = 1
        add(f"fixture_b16_pad_{k}", ids, mask, desc=f"tokenizer_fixtures.tsv rows {start}..{start + 15} padded to seq {seq}")
    return cases


TEXT_INTERMEDIATES = {"b1_s8_cls_sep", "b1_s64_cls_sep", "b3_s48_pad", "fixture_000"}


# ---------------------------------------------------------------- head cases

def head_cases(audio_embeddings):
    rng = np.random.default_rng(960)
    cases = []

    def unit(n):
        v = rng.standard_normal((n, 960))
        return (v / np.linalg.norm(v, axis=1, keepdims=True)).astype(np.float32)

    cases.append(("unit_b1", unit(1), "1 random unit vector (gaussian, seed 960)"))
    cases.append(("unit_b16", unit(16), "16 random unit vectors"))
    cases.append(("zeros_b1", np.zeros((1, 960), np.float32), "one all-zero row"))
    z = unit(16)
    z[::3] = 0
    cases.append(("zeros_mixed_b16", z, "16 rows, rows 0,3,6,9,12,15 all zero, others unit"))
    norms = (10.0 ** np.linspace(-30, 30, 16))[:, None]
    cases.append(("norm_sweep_b16", (unit(16) * norms).astype(np.float32), "16 random directions with norms 1e-30 .. 1e30 (log-spaced)"))
    big = unit(16) * 1e3
    cases.append(("large_norm_b16", big.astype(np.float32), "16 random directions, norm 1000"))
    oh = np.zeros((16, 960), np.float32)
    oh[np.arange(16), np.arange(16) * 60] = 1.0
    cases.append(("onehot_b16", oh, "16 one-hot rows at dims 0,60,...,900"))
    emb = audio_embeddings[:16]
    cases.append(("audio_b16", emb, f"the first {emb.shape[0]} mnv4_audio golden outputs (float32)"))
    cases.append(("audio_b16_fp16", emb.astype(np.float16).astype(np.float32), "the same rounded through float16 as the app's index stores them"))
    for i in range(min(4, audio_embeddings.shape[0])):
        cases.append((f"audio_b1_{i:02d}", audio_embeddings[i:i + 1], f"mnv4_audio golden output {i}, batch 1"))
    return cases


HEAD_INTERMEDIATES = {"unit_b16", "zeros_mixed_b16", "norm_sweep_b16"}


# ---------------------------------------------------------------- per-model runner

def run_model(name, model_bytes, lib, cases, inter_cases, out, q4_paths, findings):
    model_dir = os.path.join(out, name)
    os.makedirs(model_dir, exist_ok=True)
    out_names = [o.name for o in onnx.load_from_string(model_bytes).graph.output]
    inter_bytes, node_names = with_all_outputs(model_bytes)
    set_q4_path("auto")
    phone = session(model_bytes, lib)
    plain_noopt = session(model_bytes, lib, ort.GraphOptimizationLevel.ORT_DISABLE_ALL)
    phone_mt = session(model_bytes, lib, intra=0)
    noopt_mt = session(model_bytes, lib, ort.GraphOptimizationLevel.ORT_DISABLE_ALL, intra=0)
    inter = session(inter_bytes, lib, ort.GraphOptimizationLevel.ORT_DISABLE_ALL)
    inter_out_names = [o.name for o in inter.get_outputs()]

    stats = {k: [0, 0, 0.0] for k in ("opt_vs_noopt", "opt_vs_inter", "noopt_vs_inter", "opt_1t_vs_default_t", "noopt_1t_vs_default_t")}

    def tally(key, a, b):
        same, diff, mad = compare(a, b)
        s = stats[key]
        s[0] += 1
        s[1] += 0 if same else 1
        s[2] = max(s[2], mad)
        return same, diff, mad

    cases_lines = []
    phone_outputs = {}
    for case, feeds, desc in cases:
        outs = phone.run(out_names, feeds)
        phone_outputs[case] = outs
        ref = plain_noopt.run(out_names, feeds)
        mt = phone_mt.run(out_names, feeds)
        nmt = noopt_mt.run(out_names, feeds)
        for a, b, c, d in zip(outs, ref, mt, nmt):
            same, diff, mad = tally("opt_vs_noopt", a, b)
            if not same:
                findings.append(f"{name}/{case}: default-opt vs no-opt output differs in {diff} elements, max |d| {mad:.3g}")
            tally("opt_1t_vs_default_t", a, c)
            tally("noopt_1t_vs_default_t", b, d)
        nodes = []
        has = case in inter_cases
        if has:
            res = dict(zip(inter_out_names, inter.run(inter_out_names, feeds)))
            for o_name, a in zip(out_names, outs):
                tally("opt_vs_inter", a, res[o_name])
                tally("noopt_vs_inter", ref[out_names.index(o_name)], res[o_name])
            nodes = [(n, res[n]) for n in node_names]
        write_case(model_dir, case, list(feeds.items()), list(zip(out_names, outs)), nodes)
        cases_lines.append(f"{case}\t{desc}\t{1 if has else 0}")
    with open(os.path.join(model_dir, "cases.tsv"), "w") as f:
        f.write("\n".join(cases_lines) + "\n")

    # The phone's graph after ORT_ENABLE_ALL, saved and re-run with optimisations off, with every node output
    # exposed: a trace whose final output is the `output` above (checked), outside the fixed contract.
    opt_path = os.path.join(out, "_optimized", name + ".optimized.onnx")
    os.makedirs(os.path.dirname(opt_path), exist_ok=True)
    so = ort.SessionOptions()
    so.graph_optimization_level = ort.GraphOptimizationLevel.ORT_ENABLE_ALL
    so.intra_op_num_threads = 1
    so.inter_op_num_threads = 1
    so.enable_cpu_mem_arena = False
    so.log_severity_level = 3
    so.optimized_model_filepath = opt_path
    if lib:
        so.register_custom_ops_library(lib)
    ort.InferenceSession(model_bytes, sess_options=so, providers=["CPUExecutionProvider"])
    with open(opt_path, "rb") as f:
        opt_bytes = f.read()
    if stats["opt_vs_noopt"][1] == 0:
        log(f"[{name}] optimised graph saved as _optimized/{name}.optimized.onnx; no trace written: its outputs equal the "
            f"no-optimisation run bit for bit in every case, so the `node` lines already trace it")
    else:
        opt_inter_bytes, opt_node_names = with_all_outputs(opt_bytes)
        opt_inter = session(opt_inter_bytes, lib, ort.GraphOptimizationLevel.ORT_DISABLE_ALL)
        opt_inter_names = [o.name for o in opt_inter.get_outputs()]
        opt_dir = os.path.join(out, "_optimized", name)
        opt_lines = []
        same_all = 0
        n_opt = 0
        for case, feeds, desc in cases:
            if case not in inter_cases:
                continue
            res = dict(zip(opt_inter_names, opt_inter.run(opt_inter_names, feeds)))
            for o_name, a in zip(out_names, phone_outputs[case]):
                n_opt += 1
                same_all += 1 if compare(a, res[o_name])[0] else 0
            write_case(opt_dir, case, list(feeds.items()), list(zip(out_names, phone_outputs[case])),
                       [(n, res[n]) for n in opt_node_names])
            opt_lines.append(f"{case}\t{desc}\t1")
        with open(os.path.join(opt_dir, "cases.tsv"), "w") as f:
            f.write("\n".join(opt_lines) + "\n")
        log(f"[{name}] optimised-graph trace (_optimized/{name}, {len(opt_node_names)} node outputs): final output "
            f"bit-identical to the phone session in {same_all}/{n_opt} tensors")

    log(f"[{name}] {len(cases)} cases, {sum(1 for c in cases if c[0] in inter_cases)} with intermediates ({len(node_names)} node outputs)")
    for key, (n, bad, mad) in stats.items():
        log(f"[{name}] {key}: {n - bad}/{n} tensors bit-identical, max |diff| {mad:.6g}")

    if name == AUDIO and len(q4_paths) > 1:
        for path in q4_paths[1:]:
            set_q4_path(path)
            s_phone = session(model_bytes, lib)
            s_inter = session(inter_bytes, lib, ort.GraphOptimizationLevel.ORT_DISABLE_ALL)
            set_q4_path("auto")
            bad_out = 0
            mad_out = 0.0
            for case, feeds, _ in cases:
                for a, b in zip(phone_outputs[case], s_phone.run(out_names, feeds)):
                    same, diff, mad = compare(a, b)
                    bad_out += 0 if same else 1
                    mad_out = max(mad_out, mad)
            bad_nodes = 0
            first_bad = None
            total = 0
            ref_inter = session(inter_bytes, lib, ort.GraphOptimizationLevel.ORT_DISABLE_ALL)
            for case, feeds, _ in cases:
                if case not in inter_cases:
                    continue
                r0 = ref_inter.run(inter_out_names, feeds)
                r1 = s_inter.run(inter_out_names, feeds)
                for n_, a, b in zip(inter_out_names, r0, r1):
                    total += 1
                    same, diff, mad = compare(a, b)
                    if not same:
                        bad_nodes += 1
                        if first_bad is None:
                            first_bad = f"{case}:{n_} ({diff} elements, max |d| {mad:.3g})"
            log(f"[{name}] Q4 path {path} vs auto: outputs {len(cases) - bad_out}/{len(cases)} bit-identical (max |diff| {mad_out:.6g}); "
                f"intermediates {total - bad_nodes}/{total} bit-identical" + (f"; first difference {first_bad}" if first_bad else ""))
    return phone_outputs


# ---------------------------------------------------------------- timing / memory

def bench(name, model_bytes, lib, feeds_list, repeats):
    for intra in (1, 0):
        s = session(model_bytes, lib, intra=intra)
        names = [o.name for o in s.get_outputs()]
        for label, feeds in feeds_list:
            for _ in range(2):
                s.run(names, feeds)
            times = []
            for _ in range(repeats):
                t0 = time.perf_counter()
                s.run(names, feeds)
                times.append(time.perf_counter() - t0)
            times.sort()
            log(f"[time] {name} {label} intra_op={'1' if intra else 'default(0)'}: median {1e3 * times[len(times) // 2]:.2f} ms, "
                f"min {1e3 * times[0]:.2f} ms over {repeats}")


def rss_child(args, model):
    """Peak RSS of a fresh process that only loads `model` with the phone settings and runs it 5 times."""
    out = subprocess.run([sys.executable, "-I", os.path.abspath(__file__), "--rss-only", model, "--models", args.models,
                          "--lib", args.lib], capture_output=True, text=True, check=True).stdout.strip()
    return out


def vm_hwm_kib():
    """Peak RSS of this process image (VmHWM restarts at exec, unlike ru_maxrss which keeps the parent's)."""
    with open("/proc/self/status") as f:
        for line in f:
            if line.startswith("VmHWM:"):
                return int(line.split()[1])
    return resource.getrusage(resource.RUSAGE_SELF).ru_maxrss


def rss_only(args):
    base = vm_hwm_kib()
    name = args.rss_only
    with open(os.path.join(args.models, name + ".onnx"), "rb") as f:
        mb = f.read()
    s = session(mb, args.lib if name == AUDIO else None)
    names = [o.name for o in s.get_outputs()]
    if name == AUDIO:
        feeds = {"waveform": np.random.default_rng(0).uniform(-1, 1, (1, WINDOW)).astype(np.float32)}
    elif name == TEXT:
        ids = np.full((1, APP_MAX_TOKENS), 100, np.int64)
        feeds = {"input_ids": ids, "attention_mask": np.ones_like(ids), "token_type_ids": np.zeros_like(ids)}
    else:
        feeds = {"embedding": np.ones((16, 960), np.float32)}
    for _ in range(5):
        s.run(names, feeds)
    peak = vm_hwm_kib()
    print(f"peak RSS {peak / 1024:.1f} MiB (after imports, before the session: {base / 1024:.1f} MiB)")


# ---------------------------------------------------------------- main

def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--models", required=True)
    ap.add_argument("--lib", required=True)
    ap.add_argument("--fixtures")
    ap.add_argument("--out")
    ap.add_argument("--repo-rev", default="unknown")
    ap.add_argument("--repeats", type=int, default=10)
    ap.add_argument("--rss-only")
    args = ap.parse_args()
    if args.rss_only:
        return rss_only(args)

    out = args.out
    os.makedirs(out, exist_ok=True)
    auto, q4_paths, flags = cpu_q4_paths()
    findings = []
    model_bytes = {}
    for m in MODELS:
        with open(os.path.join(args.models, m + ".onnx"), "rb") as f:
            model_bytes[m] = f.read()
    with open(os.path.join(args.models, "text_vocab.txt"), encoding="utf-8") as f:
        vocab_size = sum(1 for _ in f)

    log(f"onnxruntime {ort.__version__}, onnx {onnx.__version__}, numpy {np.__version__}")
    log(f"Q4Conv1x1 path the CPU picks: {auto}; paths checked: {', '.join(q4_paths)}")

    a_cases = [(c, {"waveform": y}, d) for c, y, d in audio_cases()]
    a_out = run_model(AUDIO, model_bytes[AUDIO], args.lib, a_cases, AUDIO_INTERMEDIATES, out, q4_paths, findings)

    t_cases = text_cases(vocab_size, args.fixtures)
    run_model(TEXT, model_bytes[TEXT], None, t_cases, TEXT_INTERMEDIATES, out, q4_paths, findings)
    phone_text = session(model_bytes[TEXT], None, quiet=True)
    for n in (65, 128, 256, 512):
        ids = np.full((1, n), 100, np.int64)
        ids[0, 0], ids[0, -1] = CLS, SEP
        try:
            r = phone_text.run(None, {"input_ids": ids, "attention_mask": np.ones_like(ids), "token_type_ids": np.zeros_like(ids)})[0]
            log(f"[{TEXT}] seq {n} (beyond the 64-row position table) RAN: shape {r.shape}, finite {bool(np.all(np.isfinite(r)))} -- not stored")
        except Exception as e:  # noqa: BLE001
            log(f"[{TEXT}] seq {n} (beyond the 64-row position table) fails: {str(e).splitlines()[0][:300]}")

    emb = np.concatenate([a_out[c][0] for c, _, _ in a_cases], axis=0)
    h_cases = [(c, {"embedding": e}, d) for c, e, d in head_cases(emb)]
    run_model(HEAD, model_bytes[HEAD], None, h_cases, HEAD_INTERMEDIATES, out, q4_paths, findings)

    log("")
    log(f"[time] container CPUs visible: {os.cpu_count()}")
    music0 = next(f for c, f, _ in a_cases if c == "music_00")
    bench(AUDIO, model_bytes[AUDIO], args.lib, [("1 window", music0)], args.repeats)
    tfeeds = {c: f for c, f, _ in t_cases}
    bench(TEXT, model_bytes[TEXT], None, [("b1 s16", tfeeds["b1_s16_cls_sep"]), ("b1 s48", tfeeds["b1_s48_cls_sep"]),
                                         ("b1 s64", tfeeds["b1_s64_cls_sep"]), ("b16 s48", tfeeds["b16_s48_nopad"])], args.repeats * 10)
    hfeeds = {c: f for c, f, _ in h_cases}
    bench(HEAD, model_bytes[HEAD], None, [("b1", hfeeds["unit_b1"]), ("b16", hfeeds["unit_b16"])], args.repeats * 10)
    for m in MODELS:
        log(f"[rss] {m}: {rss_child(args, m)}")

    log("")
    log("per-case differences (empty = none):")
    for line in findings:
        log("  " + line)

    with open(os.path.join(out, "MANIFEST.txt"), "w") as f:
        f.write(f"date_utc\t{datetime.datetime.now(datetime.timezone.utc).isoformat(timespec='seconds')}\n")
        f.write(f"onnxruntime\t{ort.__version__}\n")
        f.write(f"onnx\t{onnx.__version__}\nnumpy\t{np.__version__}\npython\t{platform.python_version()}\n")
        f.write(f"platform\t{platform.platform()}\nmachine\t{platform.machine()}\ncpu_count\t{os.cpu_count()}\n")
        f.write(f"cpu_features\t{flags}\n")
        f.write(f"q4_path\t{auto} (LJ_Q4_PATH unset; Q4Conv1x1 picks it from the CPU)\n")
        f.write(f"q4_paths_checked\t{','.join(q4_paths)}\n")
        f.write("session_output\tORT_ENABLE_ALL (ORT default; the app sets no level), intra_op 1, inter_op 1, sequential, cpu arena off\n")
        f.write("session_node\tORT_DISABLE_ALL, intra_op 1, inter_op 1, sequential, cpu arena off, every node output added as graph output\n")
        f.write("custom_ops\tlibljq4.so registered for mnv4_audio only (as Android does)\n")
        f.write(f"audio_input\t{WINDOW} samples = 10 s mono float32 at {SAMPLE_RATE} Hz\n")
        f.write(f"repo_rev\t{args.repo_rev}\n")
        with open(args.lib, "rb") as lf:
            f.write(f"libljq4_sha256\t{hashlib.sha256(lf.read()).hexdigest()}\n")
        for m in MODELS:
            f.write(f"sha256\t{m}.onnx\t{hashlib.sha256(model_bytes[m]).hexdigest()}\n")
    with open(os.path.join(out, "FINDINGS.txt"), "w") as f:
        f.write("\n".join(LOG) + "\n")


if __name__ == "__main__":
    main()
