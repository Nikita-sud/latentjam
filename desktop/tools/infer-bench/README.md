<!--
Copyright (c) 2026 LatentJam Project
SPDX-License-Identifier: Apache-2.0
-->
# infer-bench: lj-infer's speed next to ONNX Runtime

Measures `desktop/crates/lj-infer` (the desktop app's own ONNX interpreter) on the app's three models against
ONNX Runtime **1.26.0** with the phone's session settings (`ORT_ENABLE_ALL`, intra-op 1, inter-op 1, sequential,
CPU arena off, `libljq4` registered for the audio model; see `desktop/tools/infer-golden/make_golden.py`). Measures
only; it does not check results (the golden tests in `desktop/crates/lj-infer/tests/golden.rs` do).

- `desktop/crates/lj-infer/examples/bench.rs`: lj-infer, one model, shape and thread count per process; one JSON
  line (warm runs, `--cold`, or `--profile N` per operator and per node).
- `desktop/crates/lj-infer/examples/kernels.rs` (feature `kernel-bench`): the int8 matrix kernels for AVX2 without
  VNNI against each other on the text encoder's weights, taking turns in one process; a table with the processor's
  name. `auto` is what the app uses there, `vpmaddwd` the kernel before it and still the one for matrices that do
  not suit `auto`.
- `bench_ort.py`: the same for ONNX Runtime (Python), same inputs, same fields; `--profile N` uses ORT's own
  profiler (`SessionOptions.enable_profiling`).
- `driver.py`: runs both, interleaved, and writes the tables (standard library only).
- `run_docker.sh`: the 64-bit Arm Linux run on a Mac, both engines in one container (images that already exist;
  nothing is pulled).
- `.github/workflows/desktop-bench.yml`: the x86-64 run on GitHub's hosted Linux and Windows runners (manual or on
  a push that changes this folder).

## Run

```sh
# Mac with Docker (linux/arm64): ljgold-rig:1 and a Rust image must exist locally
desktop/tools/infer-bench/run_docker.sh /tmp/ljbench --sets 6 --thread-sets 4 --cold-samples 12 --nospin

# any machine with Python + onnxruntime==1.26.0 + numpy, and the bench built with the shipped profile:
(cd desktop && cargo build --release -p lj-infer --example bench)
python desktop/tools/infer-bench/driver.py --lj desktop/target/release/examples/bench \
  --models androidApp/src/main/assets/ml --lib /path/to/libljq4.so --out /tmp/ljbench
```

`--phases warm,threads,cold,profile` picks the parts, `--configs "text b1x48,head b1"` the warm configurations,
`--quick` makes a smoke run. Without `--lib` the audio model is left out (ORT cannot load its custom operator).

## What is measured

- **warm**: audio 10 s window (the only shape the app uses), text batch 1 at 16/48/64 tokens and 16 × 48, head
  batch 1 and 16; one thread. Per process: warm-up runs, then N timed runs (≥ 30). Wall time per run; CPU time
  (user + system, every thread of the process) over the timed runs divided by N; peak resident memory of the
  process (ORT's includes the Python interpreter and numpy, about 43 MiB before the session; the driver also
  prints the RSS before the session).
- **threads**: audio, text 1 × 48 and 16 × 48 at 1, 2 and 4 threads; `--nospin` adds ORT with
  `session.intra_op.allow_spinning=0` (by default ORT's pool threads spin between jobs, which costs CPU time).
- **cold**: a fresh process per sample: process start → first output (both), `main()` → first output (lj-infer),
  script start → first output and `InferenceSession()` → first output (ORT, i.e. without the interpreter's start).
- **profile**: time per operator type and per node, averaged over many runs, next to the untraced median of the
  same process (the tracing overhead); `--profile-sets` processes per engine (3), the tables show the medians.
  lj-infer's traced runs go node by node; its plain runs take neighbouring nodes together
  (`desktop/crates/lj-infer/src/ops/chain.rs`), so for the text encoder the sum of the node times is above the
  untraced median, most of all with several threads.
  Nodes are also matched by name across the engines (ORT keeps the graph's node names for most nodes), which gives
  the per-node gaps. ORT's profiler costs about 2 µs per node, so its per-node times of the small batch-1 runs
  are inflated (compare its sum of node times with its untraced median). Operator types are grouped into comparable work, since ORT fuses
  differently (e.g. `DynamicQuantizeMatMul` = our `DynamicQuantizeLinear` + `MatMulIntegerToFloat(fused)`).

ORT is timed around `InferenceSession.run` from Python, so its numbers include the binding's per-call cost (a few
microseconds: it matters only for the semantic head); the profile table shows ORT's own `model_run` duration.

## Noise

Shared machines (a Mac running other builds, GitHub's hosted runners) are noisy: other jobs on the same host,
frequency changes, and hosted runners of the same label land on different CPU models from run to run. The driver
copes by (1) alternating the engines process by process, flipping the order every set, so a change of load hits
both alike; (2) running several sets and reporting the spread (p25/p75, min, the range of per-set medians) and the
**median of per-set paired ratios** lj/ORT, which cancels drifts slower than a set; (3) recording the 1-minute load
average with every process (`load1`; in a container also the host's, via `--hostload`). Treat ratios as the result,
absolute times as specific to that machine; compare runs only with the CPU model printed at the top.
