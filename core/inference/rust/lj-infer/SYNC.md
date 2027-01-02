# Mobile source of lj-infer

The upstream source is LatentJam Desktop commit `cc465cecb1d5308adb4fddd7d1be786194c0b498`, directory `desktop/crates/lj-infer`. Only `Cargo.toml` and `src/` are vendored. The Apache-2.0 engine uses Rust's standard library without third-party dependencies.

To reproduce and compare every vendored byte, run the following at the repository root in a checkout with the Desktop commit available.

```sh
set -eu
ref=cc465cecb1d5308adb4fddd7d1be786194c0b498
src="$PWD/core/inference/rust/lj-infer"
work="$(mktemp -d)"
git archive "$ref:desktop/crates/lj-infer" Cargo.toml src | tar xf - -C "$work"
(cd "$work" && patch -p1 <"$src/i8mm.patch" && patch -p1 <"$src/ownership.patch" &&
    patch -p1 <"$src/armv7.patch" && patch -p1 <"$src/b32.patch" &&
    patch -p1 <"$src/outputs.patch")
cmp "$src/Cargo.toml" "$work/Cargo.toml"
diff -r "$src/src" "$work/src"
```

- `i8mm.patch` adds AArch64 kernels for grouped Q4Conv1x1. They process four rows and eight channels from B32 weight panels while retaining group scaling order and ties-to-even rounding. Runtime dispatch checks I8MM, then SDOT, then baseline NEON. The portable path remains available. Kernel tests compare the results with the scalar implementation.
- `ownership.patch` provides the package metadata and tests for the mobile tree. It adds `OwnedSession` to own the model, buffers and workers between calls. Each run borrows the graph only for that call, with no self-referential pointers. The single-thread default uses the caller alone. The optional parallel audio session uses one persistent helper which parks between operations and joins at close. `run_with_pacing` can park the helper for any individual window. This caps both the thread budget passed to operators and the number of threads available from the worker pool.
- `armv7.patch` adds NEON kernels for 32-bit Arm in `src/ops/neon32.rs`: B32 Q4Conv1x1, the int8 and float matrix products, depthwise convolution, requantization and QLinearAdd. Stable Rust has no NEON intrinsics there, so they are `asm!` blocks and need no compiler flag. `AT_HWCAP` decides at run time; without NEON the portable path runs. Every fused step now goes through `simd::fma`, which is `f32::mul_add` on all other targets and `vfma.f32` on 32-bit Arm, where `mul_add` is a software routine. With VFPv4 the results equal the portable path (only the float product flushes subnormal numbers). Without VFPv4 (Cortex-A8 and A9) the float product and one step of Q4Conv1x1 round twice; `LJ_INFER_NO_VFPV4=1` selects that variant for tests. The kernel tests compare each kernel with its portable twin and only run on 32-bit Arm.
- `b32.patch` speeds up the I8MM kernels for B32 Q4Conv1x1. The packed weights are expanded once when the model loads (320 bytes per group in place of 144, about 2.2 times the size of the packed blob, which is not kept), rows are processed six at a time where they divide evenly, and the layer widths of the shipped encoder have specialisations without partial groups. The bytes of the results are unchanged; processors without I8MM keep the earlier paths.
- `outputs.patch` gives a short model output an allocation of its own size. It used to leave with the smallest idle buffer that held it, which for the audio model was one of 8 MiB in every other run; the next run had to allocate that buffer again. A test runs the three shipped models repeatedly and checks that the idle set stays the same.

The engine's own code is Apache-2.0. `src/ops/mathfn.rs` reproduces the `erf`, `logistic` and softmax exponential of ONNX Runtime MLAS (MIT, Microsoft Corporation), and its `log` uses the range reduction of sse_mathfun (zlib, Julien Pommier); their notices ship in `LICENSE-MODEL.txt`, and `tools/ci/native_verify.py` checks that they do.

The adjacent mobile wrapper is built separately from these upstream files. It accepts only the trusted, versioned application assets via `core/inference/include/lj_infer.h`. Revalidate all three graphs and all output components when updating model weights, especially partial tiles and variable token and batch counts. Keep unwinding enabled at the FFI boundary.
