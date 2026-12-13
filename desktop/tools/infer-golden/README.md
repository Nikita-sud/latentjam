<!--
Copyright (c) 2026 LatentJam Project
SPDX-License-Identifier: Apache-2.0
-->
# infer-golden: reference tensors from the real ONNX Runtime

Runs the app's three models (`androidApp/src/main/assets/ml/{mnv4_audio,text_encoder,universal_semantic_head}.onnx`)
through Python onnxruntime **1.26.0** (the version the phone ships) with `libljq4.so` (the `latentjam:Q4Conv1x1`
operator, built from `core/ort-ops/src/main/cpp`) and writes golden inputs, outputs and every intermediate tensor
for the desktop's own inference engine (`desktop/crates/lj-infer`) to test against. Everything runs in Docker; the
output is not committed.

## Regenerate

From the repository root (Docker running; on Apple silicon the container is linux/arm64):

```sh
desktop/tools/infer-golden/run.sh /path/to/infer-golden
```

`run.sh` builds the image `ljgold-rig:1` from this directory's `Dockerfile` (python:3.12-slim + onnxruntime 1.26.0,
onnx 1.19.1, numpy 2.3.5, cmake, clang, ffmpeg), mounts the repository read-only, builds `libljq4.so` inside the
container with

```sh
CC=clang CXX=clang++ cmake -S /repo/core/ort-ops/src/main/cpp -B /tmp/ljq4 -DCMAKE_BUILD_TYPE=Release
cmake --build /tmp/ljq4
```

and runs `make_golden.py`. It deletes and rewrites `<out>/{mnv4_audio,text_encoder,universal_semantic_head,_optimized}`.
About 20 s on an M-series Mac (after the image is built); about 560 MB of output, 3,122 `.npy` files.

## Output (fixed contract)

- `<out>/<model>/<case>/NNNN.npy`: one tensor per file, NumPy format 1.0, little-endian, C order; dtypes `<f4`,
  `<i8`, `|u1`, `|i1`, `<i4`, `|b1` (bool) only.
- `<out>/<model>/<case>/index.tsv`: `kind<TAB>tensor_name<TAB>file<TAB>dtype<TAB>shape`, kind = `input`, `output`
  (the model's outputs) or `node` (every node output of the original graph, in graph order; only for cases with
  intermediates). Shape is comma-separated, empty for a scalar.
- `<out>/<model>/cases.tsv`: `case<TAB>description<TAB>has_intermediates`.
- `<out>/MANIFEST.txt`: ORT version, platform, CPU features, Q4 path, sha256 of the models and of `libljq4.so`, date.

Two session set-ups:

- `output` lines: the phone's settings: ORT's default optimisation level (`ORT_ENABLE_ALL`; the app sets none),
  intra-op 1, inter-op 1, sequential, CPU arena off; `libljq4.so` registered for the audio model only (Android).
- `node` lines: `ORT_DISABLE_ALL`, otherwise the same, with every node output added as a graph output. The
  no-optimisation final output is the matching `node` line (e.g. `node last_hidden_state`).

Outside the contract: `<out>/FINDINGS.txt` (bitwise checks, timings, RSS) and `<out>/_optimized/`:
`<model>.optimized.onnx` is the graph ORT runs after `ORT_ENABLE_ALL` on this CPU, and `_optimized/<model>/` (same
layout) traces that optimised graph node by node for the intermediate cases, written only for models whose optimised
output differs from the unoptimised one (text encoder, semantic head). Its final tensor equals the `output` line.

## Cases

- `mnv4_audio` (30, intermediates for `silence`, `sine_440`, `music_00`, `noise_0dbfs_uniform`): 320,000 samples
  = **10 s at 32 kHz** (not 20 s at 16 kHz): silence, DC, full-scale square, impulses, white noise at -60/-20/0 dBFS,
  sines 440/60/7000 Hz, linear chirp, clipped sine, a 1e-6 sine, 12 numpy-synthesised music excerpts (chords with
  harmonics, bass, kick/snare/hi-hat, tempi 70-175 bpm, fixed seeds), one excerpt times 4 (beyond +-1, unclipped), and
  two ffmpeg `lavfi` mixes. The graph has a fixed input shape [1, 320000]: batch 1 only.
- `text_encoder` (49, intermediates for `b1_s8_cls_sep`, `b1_s64_cls_sep`, `b3_s48_pad`, `fixture_000`): batch 1
  and batches up to 16, seq 1-64, random ids over the 11,588-line `text_vocab.txt`, padding with `attention_mask` 0,
  a fully masked row, mask holes, `token_type_ids` 1, and 19 rows of
  `core/smart/src/androidHostTest/resources/tokenizer_fixtures.tsv` (ids truncated as the app does: 47 pieces then
  `[SEP]`) plus two padded batches of 16 fixture rows. The position table has 64 rows: seq 65/128/256/512 fail in
  ORT (`/bert/embeddings/Add_1` broadcast error) and are only logged in `FINDINGS.txt`.
- `universal_semantic_head` (13 files, 64+ rows; intermediates for 3): random unit vectors (b1, b16), zero rows,
  norms 1e-30..1e30, norm 1000, one-hot rows, the audio golden embeddings (also rounded through float16, as the
  app's index stores them).

## How the app feeds the models (for the Rust port; not ported here)

Paths are relative to `core/smart/src/`; `E` = `androidMain/kotlin/io/github/nikitasud/latentjam/smart`.

ONNX Runtime sessions:
- Android, all three models: `E/OrtSessions.kt:26-34`: sequential, intra-op 1, inter-op 1, CPU arena off, no
  optimisation level set (= `ORT_ENABLE_ALL`); custom ops only for the audio model
  (`E/EmbeddingBackend.android.kt:132` with `operators = true`; semantic head `:153` and text encoder
  `E/text/TextEncoder.android.kt:47` without).
- iOS: `iosApp/iosApp/IosOnnxInferenceProvider.swift:487-514`: intra 1, inter 1, arena off, `LjRegisterOrtOps`
  for every model, no optimisation level set.
- Release Android builds ship a reduced ARM64 runtime (operator subset, `tools/runtime/README.md`), still 1.26.0
  with the full optimiser; debug builds use Maven's full runtime.

Audio (`mnv4_audio`):
- 10 s windows of 32 kHz mono float in [-1, 1]: `E/EmbeddingBackend.android.kt:543-545` (`SAMPLE_RATE = 32_000`,
  `WINDOW_SAMPLES = 320_000`). The mel front end is inside the graph (`:39-41`).
- Decoding: MediaExtractor + MediaCodec (`E/AndroidAudioDecoder.kt`). PCM16 → `/ 32768f`, channels averaged
  (`:745-754`); float PCM averaged and clamped to [-1, 1] (`:775-783`).
- Resampling: plain linear interpolation, no anti-alias filter (`E/AndroidAudioDecoder.kt:793-816`); the buffer is
  zero past the decoded audio. iOS uses AVAudioConverter (`iosApp/iosApp/IosAudioWindowDecoder.swift:221-257`).
- Windows: up to three, starting at 0.2, 0.5, 0.8 of `(duration - 10 s)`; one window at 0 for tracks of at most
  10 s or unknown duration (`E/EmbeddingBackend.android.kt:487-491`, `WINDOW_POSITIONS` `:552`).
- Short windows (`commonMain/kotlin/io/github/nikitasud/latentjam/smart/WindowCoverage.kt:18-54`): full if at most
  3,200 samples are missing; otherwise repeated from its start (`samples[i] = samples[i % valid]`), or dropped when
  the track is longer than one window and less than half arrived.
- No loudness normalisation. A non-finite or zero-norm window embedding is retried at gains 1, 0.5, 0.25
  (`INFERENCE_GAINS`, `:553`).
- Window embeddings are summed (`:367`) and the sum L2-normalised (`:401-403`, `l2NormalizeInPlace` `:493-503`).
  The graph already L2-normalises each window (`ReduceL2` + `Div` at its end). Stored as float16.

Text (`text_encoder`):
- BERT-uncased WordPiece (`commonMain/kotlin/io/github/nikitasud/latentjam/smart/text/BertWordPieceTokenizer.kt`):
  `[CLS]` (2) ... `[SEP]` (3), truncated to `maxLen` with `[SEP]` kept (`:32-44`); the app passes
  `maxLen = TextEncoder.MAX_TOKENS = 48` (`commonMain/.../smart/text/TextEncoder.kt:44-45`). `[PAD]` is id 0.
- Batch 1, no padding, `attention_mask` all 1, `token_type_ids` all 0 (`E/text/TextEncoder.android.kt:73-85`).
- Pooling: mean of `last_hidden_state` over all tokens (= masked mean, the mask being all ones), then L2-normalised
  if the norm exceeds 1e-12 (`E/text/TextEncoder.android.kt:97-114`). No CLS pooling.

Semantic head: input is the stored, L2-normalised pooled audio embedding (float16 in the index, widened to float32);
sigmoid is inside the graph; the app only checks the 27 scores are finite and in [0, 1]
(`commonMain/kotlin/io/github/nikitasud/latentjam/smart/TrackSemantics.kt:56-67`).
