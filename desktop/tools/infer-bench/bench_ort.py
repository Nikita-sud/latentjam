# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
"""ONNX Runtime twin of lj-infer's `examples/bench.rs`: one model, one input shape, one thread count,
one JSON line on stdout with the same fields.

    python bench_ort.py MODEL.onnx [--batch B] [--seq S] [--threads N] [--iters N] [--warmup N]
        [--cold] [--profile N] [--lib libljq4.so] [--no-spin]

Sessions are made as the phone makes them (desktop/tools/infer-golden/make_golden.py `session()`,
OrtSessions.kt): ORT_ENABLE_ALL, intra-op N (1 on the phone), inter-op 1, sequential, CPU arena off;
`--lib` registers the custom operator library (the audio model needs it). Inputs are the same
synthetic ones bench.rs builds.

Times are taken around `InferenceSession.run` from Python, so they include the Python binding's
per-call cost (a few microseconds); `--profile` also reports ORT's own `model_run` duration.
"""
import time

T_SCRIPT = time.perf_counter()
T_SCRIPT_UNIX = time.time()

import argparse  # noqa: E402
import json  # noqa: E402
import math  # noqa: E402
import os  # noqa: E402
import sys  # noqa: E402
import tempfile  # noqa: E402

import numpy as np  # noqa: E402
import onnxruntime as ort  # noqa: E402

T_IMPORTED = time.perf_counter()


def peak_rss_kib():
    if sys.platform == "win32":
        import ctypes
        from ctypes import wintypes

        class PMC(ctypes.Structure):
            _fields_ = [("cb", wintypes.DWORD), ("PageFaultCount", wintypes.DWORD),
                        ("PeakWorkingSetSize", ctypes.c_size_t), ("WorkingSetSize", ctypes.c_size_t),
                        ("QuotaPeakPagedPoolUsage", ctypes.c_size_t), ("QuotaPagedPoolUsage", ctypes.c_size_t),
                        ("QuotaPeakNonPagedPoolUsage", ctypes.c_size_t), ("QuotaNonPagedPoolUsage", ctypes.c_size_t),
                        ("PagefileUsage", ctypes.c_size_t), ("PeakPagefileUsage", ctypes.c_size_t)]
        c = PMC()
        c.cb = ctypes.sizeof(PMC)
        k32 = ctypes.WinDLL("kernel32")
        k32.GetCurrentProcess.restype = wintypes.HANDLE
        # Without the argument types a 64-bit handle is passed as a C int and does not fit.
        k32.K32GetProcessMemoryInfo.argtypes = [wintypes.HANDLE, ctypes.POINTER(PMC), wintypes.DWORD]
        k32.K32GetProcessMemoryInfo.restype = wintypes.BOOL
        k32.K32GetProcessMemoryInfo(k32.GetCurrentProcess(), ctypes.byref(c), c.cb)
        return c.PeakWorkingSetSize / 1024.0
    try:  # Linux: ru_maxrss keeps the forked parent's high-water mark across exec; VmHWM does not
        with open("/proc/self/status") as f:
            for line in f:
                if line.startswith("VmHWM:"):
                    return float(line.split()[1])
    except OSError:
        pass
    import resource
    r = resource.getrusage(resource.RUSAGE_SELF).ru_maxrss
    return r / 1024.0 if sys.platform == "darwin" else float(r)


def current_rss_kib():
    try:
        with open("/proc/self/status") as f:
            for line in f:
                if line.startswith("VmRSS:"):
                    return float(line.split()[1])
    except OSError:
        pass
    return float("nan")


def make_session(path, threads, lib, profile_prefix=None, spin=True):
    so = ort.SessionOptions()
    so.graph_optimization_level = ort.GraphOptimizationLevel.ORT_ENABLE_ALL
    so.intra_op_num_threads = threads
    so.inter_op_num_threads = 1
    so.execution_mode = ort.ExecutionMode.ORT_SEQUENTIAL
    so.enable_cpu_mem_arena = False
    so.log_severity_level = 3
    if not spin:
        so.add_session_config_entry("session.intra_op.allow_spinning", "0")
    if profile_prefix:
        so.enable_profiling = True
        so.profile_file_prefix = profile_prefix
    if lib:
        so.register_custom_ops_library(lib)
    return ort.InferenceSession(path, sess_options=so, providers=["CPUExecutionProvider"])


def synthetic(sess, batch, seq):
    """bench.rs `synthetic`: dynamic dim 0 = batch, later dynamic dims = seq."""
    feeds = {}
    for i in sess.get_inputs():
        shape = [d if isinstance(d, int) else (batch if k == 0 else seq) for k, d in enumerate(i.shape)]
        n = int(np.prod(shape))
        k = np.arange(n, dtype=np.int64)
        if i.type == "tensor(float)" and n > 100_000:
            p = (k % 32000).astype(np.float64) / 32000.0
            v = (np.sin(p * 440.0 * 2.0 * math.pi) * 0.5).astype(np.float32)
        elif i.type == "tensor(float)":
            v = (((k * 7919) % 1000).astype(np.float32) / np.float32(1000.0)) - np.float32(0.5)
        elif i.type == "tensor(int64)" and i.name == "input_ids":
            s = shape[-1]
            v = 100 + (k * 37) % 11000
            v[k % s == s - 1] = 3
            v[k % s == 0] = 2
        elif i.type == "tensor(int64)" and i.name == "attention_mask":
            v = np.ones(n, dtype=np.int64)
        elif i.type == "tensor(int64)":
            v = np.zeros(n, dtype=np.int64)
        else:
            raise SystemExit(f"no synthetic input for {i.name} {i.type}")
        feeds[i.name] = np.ascontiguousarray(v.reshape(shape))
    return feeds


def parse_profile(path, runs):
    """Per operator type and per node (ms per run) over the last `runs` model_run events."""
    with open(path) as f:
        ev = json.load(f)
    model_runs = sorted((e["ts"], e["ts"] + e["dur"]) for e in ev if e.get("cat") == "Session" and e.get("name") == "model_run")
    model_runs = model_runs[-runs:]
    lo = model_runs[0][0] if model_runs else 0
    ops, nodes = {}, {}
    for e in ev:
        if e.get("cat") != "Node" or not e.get("name", "").endswith("_kernel_time") or e["ts"] < lo:
            continue
        op = e.get("args", {}).get("op_name", "?")
        name = e["name"][: -len("_kernel_time")]
        o = ops.setdefault(op, [0.0, 0])
        o[0] += e["dur"]
        o[1] += 1
        n = nodes.setdefault(name, [op, e.get("args", {}).get("output_type_shape", ""), 0.0])
        n[2] += e["dur"]
    r = max(len(model_runs), 1)
    return (
        [[op, us / 1e3 / r, calls // r] for op, (us, calls) in sorted(ops.items())],
        [[name, op, json.dumps(shape) if not isinstance(shape, str) else shape, us / 1e3 / r] for name, (op, shape, us) in nodes.items()],
        [(b - a) / 1e3 for a, b in model_runs],
    )


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("model")
    ap.add_argument("--batch", type=int, default=1)
    ap.add_argument("--seq", type=int, default=48)
    ap.add_argument("--threads", type=int, default=1)
    ap.add_argument("--iters", type=int, default=30)
    ap.add_argument("--warmup", type=int, default=3)
    ap.add_argument("--profile", type=int, default=0)
    ap.add_argument("--cold", action="store_true")
    ap.add_argument("--lib")
    ap.add_argument("--no-spin", action="store_true")
    a = ap.parse_args()
    head = {"engine": "ort", "model": os.path.splitext(os.path.basename(a.model))[0], "batch": a.batch,
            "seq": a.seq, "threads": a.threads, "ort": ort.__version__, "spin": not a.no_spin}

    rss_before = current_rss_kib()
    t0 = time.perf_counter()
    sess = make_session(a.model, a.threads, a.lib, spin=not a.no_spin)
    session_ms = (time.perf_counter() - t0) * 1e3
    feeds = synthetic(sess, a.batch, a.seq)
    t1 = time.perf_counter()
    out = sess.run(None, feeds)
    t2 = time.perf_counter()
    first_unix = time.time()
    first_ms = (t2 - t1) * 1e3
    out0 = [float(x) for x in np.asarray(out[0]).ravel()[:3]]
    if a.cold:
        print(json.dumps({**head, "mode": "cold", "import_ms": (T_IMPORTED - T_SCRIPT) * 1e3,
                          "session_ms": session_ms, "first_ms": first_ms,
                          "session_to_first_ms": (t2 - t0) * 1e3, "script_to_first_ms": (t2 - T_SCRIPT) * 1e3,
                          "script_start_unix": T_SCRIPT_UNIX, "first_unix": first_unix,
                          "cpu_ms": time.process_time() * 1e3, "peak_rss_kib": peak_rss_kib(),
                          "rss_before_session_kib": rss_before, "out0": out0}))
        return
    for _ in range(a.warmup):
        sess.run(None, feeds)
    if a.profile:
        plain = []
        for _ in range(a.profile):
            t = time.perf_counter()
            sess.run(None, feeds)
            plain.append((time.perf_counter() - t) * 1e3)
        tmp = tempfile.mkdtemp(prefix="ortprof")
        ps = make_session(a.model, a.threads, a.lib, profile_prefix=os.path.join(tmp, "p"), spin=not a.no_spin)
        for _ in range(a.warmup):
            ps.run(None, feeds)
        traced = []
        for _ in range(a.profile):
            t = time.perf_counter()
            ps.run(None, feeds)
            traced.append((time.perf_counter() - t) * 1e3)
        path = ps.end_profiling()
        ops, nodes, model_run = parse_profile(path, a.profile)
        os.remove(path)
        os.rmdir(tmp)
        med = lambda v: sorted(v)[len(v) // 2]  # noqa: E731
        print(json.dumps({**head, "mode": "profile", "runs": a.profile, "plain_median_ms": med(plain),
                          "traced_median_ms": med(traced), "model_run_median_ms": med(model_run),
                          "node_sum_median_ms": sum(o[1] for o in ops), "ops": ops, "nodes": nodes}))
        return
    wall = []
    c0 = time.process_time()
    w0 = time.perf_counter()
    for _ in range(a.iters):
        t = time.perf_counter()
        sess.run(None, feeds)
        wall.append((time.perf_counter() - t) * 1e3)
    loop_ms = (time.perf_counter() - w0) * 1e3
    cpu_ms = (time.process_time() - c0) * 1e3
    print(json.dumps({**head, "mode": "warm", "session_ms": session_ms, "first_ms": first_ms, "iters": a.iters,
                      "wall_ms": wall, "loop_wall_ms": loop_ms, "loop_cpu_ms": cpu_ms,
                      "peak_rss_kib": peak_rss_kib(), "rss_before_session_kib": rss_before, "out0": out0}))


if __name__ == "__main__":
    main()
