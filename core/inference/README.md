# LatentJam mobile inference

Android and iOS run the same three bundled ONNX graphs with the Rust engine from
[LatentJam Desktop](rust/lj-infer/SYNC.md). The model format is plain ONNX;
the embedding revisions are in `SmartModelVersion.kt`. No weights are downloaded. The engine supports only
the operators and shapes of LatentJam's trusted assets. Keep arbitrary files,
including audio metadata, away from the model loader.

| Graph | Input per call | Output |
| --- | --- | --- |
| mnv4_audio | 320,000 mono float samples at 32 kHz | 384 floats |
| text_encoder | 1–48 token IDs without padding | 384 floats per token |
| universal_semantic_head | 1–4,096 rows of 384 floats | 27 scores per row |

The caller handles window selection, pooling, tokenization and track ordering.
The [C interface](include/lj_infer.h) copies the graph into an owned session.
A session reuses its work buffers and serializes evaluation. The host must
exclude runs during close. JNI synchronizes those calls and Swift keeps the
session alive across each call. A failed run leaves the output untouched.

The default session runs one window at a time on the caller. The optional
`lj_infer_open_audio_parallel` uses a second worker within that same window.
It retains one copy of the graph. `lj_infer_audio_serial` parks the helper for
one call. Android considers using the helper for library analysis on ARM64
devices with at least six cores, API 29 or later and no low-RAM designation.
It checks playback, thermal status, power saving and memory pressure before
each track. Missing status information keeps inference on the caller.
SMART seed requests use their own decode lane and caller-only inference.
They take the shared lock at window boundaries. Decoding can still prepare
other tracks while a window runs.

## SMART similarity scans on Android

On ARM64, `rust/src/smart.rs` computes raw and centred dot products directly
from the audio index's native-order mapped binary16 rows. Each lane widens
the input exactly and accumulates in the original coordinate order. The
snapshot retains buffer references and packed row locations, never native
pointers. The JNI bridge validates each tile of up to 256 rows and borrows
the buffers only for that synchronous call. A rejected tile causes the
portable code to recompute the entire selection. Small scans, unsupported
storage and other architectures retain their existing paths.

Run `chain.HalfDotsDeviceTest` with `-e halfBenchmark 1` for interleaved
timings of a 1,204-track synthetic snapshot and its 12-track plans.
`AnalysisGoldenDeviceTest` compares batched PCM with fresh seeks and
checks that seed and background analysis produce identical track vectors.

## Build and verification

Install the pinned Rust 1.98.0 toolchain and the targets for your platform
using the [build instructions](../../tools/runtime/README.md). Android CMake
builds the local Rust archive and packages it with JNI and the vector kernels
in `liblj_infer.so`. On iOS the local LatentJamInference pod links a static
archive into the app. After changing pods run `pod install --deployment` in
`iosApp`. Cargo builds with a locked, offline dependency graph.

Run from the repository root with the pinned toolchain on PATH.

```sh
cargo +1.98.0 test --workspace --release --frozen --manifest-path core/inference/rust/Cargo.toml
./gradlew :core:smart:testAndroidHostTest :core:smart:assembleAndroidDeviceTest
```

Run `InferenceDeviceTest` and `SmartInferenceDeviceTest` against the matching
installed app. The optional timing test reads at least four local 60-second
MP3 or M4A files from the test package's `files/inference-fixture` directory.
It checks track order and exact pooled vectors across eight alternating passes.
The iOS smoke test runs all three graphs in a simulator.

When changing a graph, check its fingerprint, contract, variable input sizes,
cross-platform results and indexing revision. Review the vendored source
[update procedure](rust/lj-infer/SYNC.md) before changing the kernels.

## Tests by processor

CI runs the kernel tests on x86-64 (Android job) and ARM64 (iOS job). Two paths need a run by hand before a
release: I8MM, which the tests skip on a processor without it (an Apple M2 or newer has it), and ARMv7
(`ops/neon32.rs`), for which CI has no machine. For ARMv7, build the `lj-infer` tests for
`armv7-linux-androideabi` as a static binary and run it under `qemu-arm` with `QEMU_CPU=cortex-a7`.
