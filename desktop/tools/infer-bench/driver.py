# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
"""Interleaved A/B speed measurement: lj-infer (examples/bench.rs) against ONNX Runtime (bench_ort.py).

    python driver.py --lj PATH/TO/bench --models DIR [--lib libljq4.so] --out OUTDIR
        [--phases warm,threads,cold,profile] [--sets 5] [--cold-samples 10] [--profile-sets 3] [--threads-list 1,2,4]
        [--hostload FILE] [--summary FILE] [--quick]

Every measurement is a fresh process of one engine for one model, shape and thread count. The two
engines alternate (ORT, lj, ORT, lj...; the order flips every set) so that a change of machine load
hits both alike; each set runs every configuration once, and the tables pool several sets. Reported:
median, p25/p75 and min of the warm runs, the range of the per-set medians, and the median of the
per-set ratios lj/ORT (paired within a set, which cancels slow drifts of the machine).

Without `--lib` the audio model is skipped (ORT cannot load its custom operator).
Writes OUTDIR/results.jsonl (raw lines) and OUTDIR/tables.md; prints the tables; appends them to
`--summary` (e.g. $GITHUB_STEP_SUMMARY). Standard library only.
"""
import argparse
import json
import os
import platform
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
ORT_SCRIPT = os.path.join(HERE, "bench_ort.py")

# label, model file stem, batch, seq, warm iterations
WARM = [
    ("audio 10 s", "mnv4_audio", 1, 0, 30),
    ("text b1x16", "text_encoder", 1, 16, 300),
    ("text b1x48", "text_encoder", 1, 48, 150),
    ("text b1x64", "text_encoder", 1, 64, 120),
    ("text b16x48", "text_encoder", 16, 48, 30),
    ("head b1", "universal_semantic_head", 1, 0, 2000),
    ("head b16", "universal_semantic_head", 16, 0, 1000),
]
THREADS = ["audio 10 s", "text b1x48", "text b16x48"]
COLD = ["audio 10 s", "text b1x48", "head b1"]
PROFILE = [("audio 10 s", 30), ("text b1x48", 200), ("text b16x48", 30)]

# Operator types of the two engines grouped into comparable work (ORT fuses differently).
GROUPS = {
    "Q4Conv1x1": "Q4Conv1x1 (4-bit 1x1 conv)",
    "QLinearConv": "QLinearConv (int8 conv)",
    "QLinearAdd": "QLinearAdd",
    "MatMul": "float MatMul",
    "FusedMatMul": "float MatMul",
    "MatMulIntegerToFloat": "int8 MatMul (+dynamic quant)",
    "MatMulIntegerToFloat(fused)": "int8 MatMul (+dynamic quant)",
    "DynamicQuantizeMatMul": "int8 MatMul (+dynamic quant)",
    "DynamicQuantizeLinear": "int8 MatMul (+dynamic quant)",
    "Gelu": "Gelu",
    "Gelu(fused)": "Gelu",
    "BiasGelu": "Gelu",
    "LayerNormalization": "LayerNorm (+residual Add)",
    "SkipLayerNormalization": "LayerNorm (+residual Add)",
    "Softmax": "Softmax",
    "GatherBlockQuantized": "embedding gather",
    "Gather": "embedding gather",
}
AUDIO_FRONT = {"Split", "Split+Elementwise(fused)", "Concat", "Mul", "Add", "Sub", "Log", "Pad", "Slice",
               "Clip", "Div", "Pow", "Sqrt", "ReduceL2", "Transpose", "Reshape", "Unsqueeze", "Squeeze"}


def group(model, op):
    if op in GROUPS:
        return GROUPS[op]
    if model == "mnv4_audio" and op in AUDIO_FRONT:
        return "other float ops (front end, layout)"
    return "other"


def loadavg():
    try:
        return round(os.getloadavg()[0], 2)
    except (OSError, AttributeError):
        return None


def hostload(path):
    if not path:
        return None
    try:
        with open(path) as f:
            lines = [ln for ln in f.read().splitlines() if ln.strip()]
        return lines[-1].strip() if lines else None
    except OSError:
        return None


def q(v, p):
    s = sorted(v)
    if not s:
        return float("nan")
    k = (len(s) - 1) * p
    lo, hi = int(k), min(int(k) + 1, len(s) - 1)
    return s[lo] + (s[hi] - s[lo]) * (k - lo)


def med(v):
    return q(v, 0.5)


def fmt_ms(x):
    if x != x:
        return "-"
    if x < 0.1:
        return f"{x * 1e3:.1f} µs"
    if x < 10:
        return f"{x:.3f} ms"
    return f"{x:.2f} ms"


class Runner:
    def __init__(self, a):
        self.a = a
        self.cfg = {c[0]: c for c in WARM}
        self.out = open(os.path.join(a.out, "results.jsonl"), "a", encoding="utf-8")

    def model_path(self, stem):
        return os.path.join(self.a.models, stem + ".onnx")

    def cmd(self, engine, label, threads, extra):
        _, stem, batch, seq, _ = self.cfg[label]
        args = [self.model_path(stem), "--batch", str(batch), "--seq", str(seq or 48), "--threads", str(threads)]
        if engine == "lj":
            return [self.a.lj] + args + extra
        c = [self.a.python, "-I", ORT_SCRIPT] + args + extra
        if stem == "mnv4_audio":
            c += ["--lib", self.a.lib]
        if engine == "ort-nospin":
            c += ["--no-spin"]
        return c

    def run(self, engine, label, threads, extra, phase, set_no):
        c = self.cmd(engine, label, threads, extra)
        env = dict(os.environ)
        env["OMP_NUM_THREADS"] = "1"
        spawn = time.time()
        p = subprocess.run(c, capture_output=True, text=True, env=env)
        end = time.time()
        if p.returncode != 0:
            raise SystemExit(f"{' '.join(c)} failed ({p.returncode}):\n{p.stderr[-3000:]}")
        line = [ln for ln in p.stdout.splitlines() if ln.startswith("{")][-1]
        d = json.loads(line)
        d.update(label=label, phase=phase, set=set_no, engine=engine, spawn_unix=spawn, exit_unix=end,
                 load1=loadavg(), hostload=hostload(self.a.hostload))
        self.out.write(json.dumps(d) + "\n")
        self.out.flush()
        return d

    def engines(self, set_no, threads=1):
        e = ["ort", "lj"] if set_no % 2 == 0 else ["lj", "ort"]
        if threads > 1 and self.a.nospin:
            e.append("ort-nospin")
        return e


def available(r, labels):
    return [lb for lb in labels if r.a.lib or r.cfg[lb][1] != "mnv4_audio"]


def phase_warm(r, labels, threads_list, phase, sets):
    res = []
    for s in range(sets):
        print(f"[{phase}] set {s + 1}/{sets}  load1={loadavg()} host={hostload(r.a.hostload)}", flush=True)
        for lb in labels:
            iters = r.cfg[lb][4]
            if r.a.quick:
                iters = max(30, iters // 4)
            warm = "3" if r.cfg[lb][1] == "mnv4_audio" else "10"
            for t in threads_list:
                for e in r.engines(s, t):
                    res.append(r.run(e, lb, t, ["--iters", str(iters), "--warmup", warm], phase, s))
    return res


def warm_table(res, title, show_threads=False):
    rows = []
    keys = []
    for d in res:
        k = (d["label"], d["threads"])
        if k not in keys:
            keys.append(k)
    hdr = "| config | threads | engine | median | p25–p75 | min | set medians | CPU/inference | lj/ORT (paired) | peak RSS | load1 |"
    if not show_threads:
        hdr = hdr.replace(" threads |", "")
    sep = "|" + "---|" * (hdr.count("|") - 1)
    rows += [f"### {title}", "", hdr, sep]
    for (lb, t) in keys:
        per = {}
        for d in res:
            if d["label"] == lb and d["threads"] == t:
                per.setdefault(d["engine"], []).append(d)
        ratios = []
        for s in sorted({d["set"] for d in per.get("lj", [])}):
            a = [d for d in per.get("lj", []) if d["set"] == s]
            b = [d for d in per.get("ort", []) if d["set"] == s]
            if a and b:
                ratios.append(med(a[0]["wall_ms"]) / med(b[0]["wall_ms"]))
        for e in ("ort", "ort-nospin", "lj"):
            if e not in per:
                continue
            ds = per[e]
            allw = [x for d in ds for x in d["wall_ms"]]
            sm = [med(d["wall_ms"]) for d in ds]
            cpu = med([d["loop_cpu_ms"] / d["iters"] for d in ds])
            rss = med([d["peak_rss_kib"] for d in ds]) / 1024
            loads = [d["load1"] for d in ds if d["load1"] is not None]
            hl = [d["hostload"] for d in ds if d.get("hostload")]
            ld = f"{min(loads):.1f}–{max(loads):.1f}" if loads else "-"
            if hl:
                hv = [float(h.strip("{} ").split()[0]) for h in hl]
                ld += f" (host {min(hv):.1f}–{max(hv):.1f})"
            ratio = ""
            if e == "lj" and ratios:
                ratio = f"**{med(ratios):.2f}** ({min(ratios):.2f}–{max(ratios):.2f})"
            name = {"ort": "ORT", "lj": "lj-infer", "ort-nospin": "ORT no-spin"}[e]
            cells = [lb] + ([str(t)] if show_threads else []) + [
                name, fmt_ms(med(allw)), f"{fmt_ms(q(allw, .25))}–{fmt_ms(q(allw, .75))}", fmt_ms(min(allw)),
                f"{fmt_ms(min(sm))}–{fmt_ms(max(sm))} ({len(ds)}×{ds[0]['iters']})", fmt_ms(cpu), ratio,
                f"{rss:.1f} MiB", ld]
            rows.append("| " + " | ".join(cells) + " |")
    rows.append("")
    return rows


def phase_cold(r, labels, samples):
    res = []
    for k in range(samples):
        print(f"[cold] sample {k + 1}/{samples}  load1={loadavg()} host={hostload(r.a.hostload)}", flush=True)
        for lb in labels:
            for e in r.engines(k):
                res.append(r.run(e, lb, 1, ["--cold"], "cold", k))
    return res


def cold_table(res):
    rows = ["### Cold start (fresh process per sample; 1 thread)", "",
            "| config | engine | measure | median | p25–p75 | min | n |", "|---|---|---|---|---|---|---|"]
    labels = []
    for d in res:
        if d["label"] not in labels:
            labels.append(d["label"])
    for lb in labels:
        for e, measures in (
            ("ort", [("process spawn → first output", lambda d: (d["first_unix"] - d["spawn_unix"]) * 1e3),
                     ("script start → first output (no interpreter start)", lambda d: d["script_to_first_ms"]),
                     ("  of which import onnxruntime+numpy", lambda d: d["import_ms"]),
                     ("InferenceSession() → first output", lambda d: d["session_to_first_ms"]),
                     ("  of which session creation", lambda d: d["session_ms"]),
                     ("  of which first run", lambda d: d["first_ms"]),
                     ("process CPU time to first output", lambda d: d["cpu_ms"]),
                     ("peak RSS (MiB)", lambda d: d["peak_rss_kib"] / 1024),
                     ("RSS before session (MiB)", lambda d: d["rss_before_session_kib"] / 1024)]),
            ("lj", [("process spawn → first output", lambda d: (d["first_unix"] - d["spawn_unix"]) * 1e3),
                    ("main() → first output", lambda d: d["main_to_first_ms"]),
                    ("  of which model load", lambda d: d["load_ms"]),
                    ("  of which first run", lambda d: d["first_ms"]),
                    ("process CPU time to first output", lambda d: d["cpu_ms"]),
                    ("peak RSS (MiB)", lambda d: d["peak_rss_kib"] / 1024)]),
        ):
            ds = [d for d in res if d["label"] == lb and d["engine"] == e]
            if not ds:
                continue
            for name, f in measures:
                v = [f(d) for d in ds]
                v = [x for x in v if x == x]
                if not v:
                    continue
                if "MiB" in name:
                    cells = [f"{med(v):.1f}", f"{q(v, .25):.1f}–{q(v, .75):.1f}", f"{min(v):.1f}"]
                else:
                    cells = [fmt_ms(med(v)), f"{fmt_ms(q(v, .25))}–{fmt_ms(q(v, .75))}", fmt_ms(min(v))]
                rows.append(f"| {lb} | {'ORT' if e == 'ort' else 'lj-infer'} | {name} | " + " | ".join(cells) + f" | {len(v)} |")
    loads = [d["load1"] for d in res if d["load1"] is not None]
    if loads:
        rows.append(f"\nload1 during cold samples: {min(loads):.1f}–{max(loads):.1f}")
    rows.append("")
    return rows


def phase_profile(r, plist, sets):
    res = []
    for s in range(sets):
        for k, (lb, runs) in enumerate(plist):
            if lb not in r.cfg or (r.cfg[lb][1] == "mnv4_audio" and not r.a.lib):
                continue
            if r.a.quick:
                runs = max(20, runs // 4)
            print(f"[profile] set {s + 1}/{sets} {lb}  load1={loadavg()} host={hostload(r.a.hostload)}", flush=True)
            for e in r.engines(s + k):
                res.append(r.run(e, lb, 1, ["--profile", str(runs), "--warmup", "5"], "profile", s))
    return res


def merge_profiles(ds):
    """One profile from several sets of one engine: the median per operator type and per node."""
    if len(ds) == 1:
        return ds[0]
    m = dict(ds[0])
    for key in ("plain_median_ms", "traced_median_ms", "node_sum_median_ms", "model_run_median_ms"):
        if key in m:
            m[key] = med([d[key] for d in ds])
    ops = {}
    for d in ds:
        for op, ms, calls in d["ops"]:
            ops.setdefault(op, ([], calls))[0].append(ms)
    m["ops"] = [[op, med(v), calls] for op, (v, calls) in ops.items()]
    nodes = {}
    for d in ds:
        for name, op, shape, ms in d["nodes"]:
            nodes.setdefault((name, op, shape), []).append(ms)
    m["nodes"] = [[n, op, sh, med(v)] for (n, op, sh), v in nodes.items()]
    m["runs"] = f"{len(ds)} sets × {ds[0]['runs']}"
    loads = [d["load1"] for d in ds if d["load1"] is not None]
    m["load1"] = f"{min(loads):.1f}–{max(loads):.1f}" if loads else None
    return m


def profile_tables(res, top=20):
    rows = []
    for lb in dict.fromkeys(d["label"] for d in res):
        ds = {}
        for e in dict.fromkeys(d["engine"] for d in res if d["label"] == lb):
            ds[e] = merge_profiles([d for d in res if d["label"] == lb and d["engine"] == e])
        model = next(iter(ds.values()))["model"]
        rows += [f"### Where the time goes: {lb} (1 thread)", ""]
        for e, d in ds.items():
            extra = f", ORT model_run {fmt_ms(d['model_run_median_ms'])}" if "model_run_median_ms" in d else ""
            rows.append(f"- {'ORT' if e == 'ort' else 'lj-infer'}: {d['runs']} runs (medians over sets); untraced median {fmt_ms(d['plain_median_ms'])}, "
                        f"traced median {fmt_ms(d['traced_median_ms'])}{extra}, sum of node times {fmt_ms(d['node_sum_median_ms'])} "
                        f"(load1 {d['load1']})")
        rows.append("")
        # grouped side by side
        g = {}
        for e, d in ds.items():
            for op, ms, calls in d["ops"]:
                x = g.setdefault(group(model, op), {}).setdefault(e, [0.0, 0, set()])
                x[0] += ms
                x[1] += calls
                x[2].add(op)
        rows += ["| work | ORT ms/run | ORT ops | lj ms/run | lj ops | lj − ORT | lj/ORT |", "|---|---|---|---|---|---|---|"]
        for name, v in sorted(g.items(), key=lambda kv: -max(x[0] for x in kv[1].values())):
            o = v.get("ort", [0.0, 0, set()])
            m = v.get("lj", [0.0, 0, set()])
            ratio = f"{m[0] / o[0]:.2f}" if o[0] > 0 else "-"
            rows.append(f"| {name} | {o[0]:.3f} | {', '.join(sorted(o[2]))} ({o[1]}) | {m[0]:.3f} | "
                        f"{', '.join(sorted(m[2]))} ({m[1]}) | {m[0] - o[0]:+.3f} | {ratio} |")
        rows.append("")
        if "ort" in ds and "lj" in ds:
            on = {n[0]: n for n in ds["ort"]["nodes"]}
            pairs = [(n, on[n[0]]) for n in ds["lj"]["nodes"] if n[0] in on]
            matched = sum(p[0][3] for p in pairs), sum(p[1][3] for p in pairs)
            rows += [f"Nodes matched by name: {len(pairs)} (lj {matched[0]:.3f} ms, ORT {matched[1]:.3f} ms of the totals). "
                     "Largest gaps, lj slower first:", "",
                     "| lj − ORT ms | lj ms | ORT ms | lj op | ORT op | output shape | node |", "|---|---|---|---|---|---|---|"]
            pairs.sort(key=lambda p: p[1][3] - p[0][3])
            for m, o in pairs[:top] + [p for p in pairs[-8:] if p not in pairs[:top]][::-1]:
                rows.append(f"| {m[3] - o[3]:+.4f} | {m[3]:.4f} | {o[3]:.4f} | {m[1]} | {o[1]} | {m[2]} | `{m[0]}` |")
            rows.append("")
        for e, d in ds.items():
            rows += [f"Per operator type, {'ORT' if e == 'ort' else 'lj-infer'} (ms per run, calls per run):", "",
                     "| op | ms/run | calls | share |", "|---|---|---|---|"]
            tot = sum(o[1] for o in d["ops"]) or 1
            for op, ms, calls in sorted(d["ops"], key=lambda o: -o[1]):
                if ms < 0.0005:
                    continue
                rows.append(f"| {op} | {ms:.4f} | {calls} | {100 * ms / tot:.1f} % |")
            rows += ["", f"Top {top} nodes, {'ORT' if e == 'ort' else 'lj-infer'} (ms per run):", "",
                     "| ms/run | op | output shape | node |", "|---|---|---|---|"]
            for name, op, shape, ms in sorted(d["nodes"], key=lambda n: -n[3])[:top]:
                rows.append(f"| {ms:.4f} | {op} | {shape} | `{name}` |")
            rows.append("")
    return rows


def environment(r):
    lines = ["### Environment", ""]
    lines.append(f"- platform: {platform.platform()}, machine {platform.machine()}, python {platform.python_version()}, "
                 f"os.cpu_count {os.cpu_count()}")
    cpu = None
    for c in (["lscpu"], ["sysctl", "-n", "machdep.cpu.brand_string"]):
        try:
            cpu = subprocess.run(c, capture_output=True, text=True, timeout=10).stdout.strip()
            if cpu:
                break
        except (OSError, subprocess.SubprocessError):
            pass
    if not cpu and sys.platform == "win32":
        cpu = platform.processor()
    if cpu:
        keep = [ln for ln in cpu.splitlines() if any(k in ln for k in ("Model name", "Architecture", "CPU(s)", "Flags", "Thread", "Core", "Socket", "MHz", "cache"))] or cpu.splitlines()[:5]
        lines.append("- cpu:")
        lines += ["  " + ln.strip()[:400] for ln in keep]
    try:
        v = subprocess.run([r.a.python, "-c", "import onnxruntime,numpy;print(onnxruntime.__version__, numpy.__version__)"],
                           capture_output=True, text=True).stdout.strip()
        lines.append(f"- onnxruntime, numpy: {v}")
    except OSError:
        pass
    lines.append(f"- load1 at start: {loadavg()}, host: {hostload(r.a.hostload)}")
    lines.append("")
    return lines


def main():
    # Windows gives a console code page that has no arrows or dashes; the tables do.
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    ap = argparse.ArgumentParser()
    ap.add_argument("--lj", required=True)
    ap.add_argument("--models", required=True)
    ap.add_argument("--lib")
    ap.add_argument("--python", default=sys.executable)
    ap.add_argument("--out", required=True)
    ap.add_argument("--phases", default="warm,threads,cold,profile")
    ap.add_argument("--sets", type=int, default=5)
    ap.add_argument("--thread-sets", type=int, default=3)
    ap.add_argument("--cold-samples", type=int, default=10)
    ap.add_argument("--profile-sets", type=int, default=3, help="profile processes per engine and model (medians are shown)")
    ap.add_argument("--threads-list", default="1,2,4")
    ap.add_argument("--configs", help="comma-separated labels for the warm phase (default: all)")
    ap.add_argument("--nospin", action="store_true", help="also run ORT with intra-op spinning off when threads > 1")
    ap.add_argument("--hostload", help="file whose last line is the host's load average (for a container)")
    ap.add_argument("--summary", help="append the tables here (e.g. $GITHUB_STEP_SUMMARY)")
    ap.add_argument("--quick", action="store_true", help="fewer iterations (a smoke run)")
    a = ap.parse_args()
    a.lj = os.path.abspath(a.lj)
    a.models = os.path.abspath(a.models)
    if a.lib:
        a.lib = os.path.abspath(a.lib)
    os.makedirs(a.out, exist_ok=True)
    r = Runner(a)
    phases = a.phases.split(",")
    md = ["## lj-infer vs ONNX Runtime", ""] + environment(r)
    print("\n".join(md), flush=True)
    labels = [c[0] for c in WARM]
    if a.configs:
        labels = [lb for lb in labels if lb in a.configs.split(",")]
    if "warm" in phases:
        res = phase_warm(r, available(r, labels), [1], "warm", a.sets)
        md += warm_table(res, "Warm, 1 thread (interleaved sets)")
    if "threads" in phases:
        tl = [int(x) for x in a.threads_list.split(",")]
        res = phase_warm(r, available(r, THREADS), tl, "threads", a.thread_sets)
        md += warm_table(res, "Warm, by thread count (interleaved sets)", show_threads=True)
    if "cold" in phases:
        res = phase_cold(r, available(r, COLD), a.cold_samples)
        md += cold_table(res)
    if "profile" in phases:
        res = phase_profile(r, PROFILE, a.profile_sets)
        md += profile_tables(res)
    text = "\n".join(md) + "\n"
    with open(os.path.join(a.out, "tables.md"), "a", encoding="utf-8") as f:
        f.write(text)
    print(text)
    if a.summary:
        with open(a.summary, "a", encoding="utf-8") as f:
            f.write(text)


if __name__ == "__main__":
    main()
