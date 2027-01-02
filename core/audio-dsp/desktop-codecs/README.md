# Desktop audio analysis on Android

This archive accelerates full ten-second mono analysis windows at 32 kHz on Android ARM64. The caller keeps its normal decoder for unsupported sources, errors and short windows. Playback has its own path.

## Source

The Rust code in `vendor/` comes from LatentJam Desktop commit `cc465cecb1d5308adb4fddd7d1be786194c0b498`, under the project's [Apache-2.0 license](../../../LICENSE). The Opus port also carries the [libopus BSD 3-Clause notice](vendor/lj-codec-opus/COPYING.libopus), shipped under Android assets as LICENSE-libopus.txt. The ALAC port derives from Apple Inc. 2011 sources under Apache-2.0. This is a source snapshot of the native FLAC, WAVE and Ogg readers from `lj-codecs`, `lj-codec-vorbis`, `lj-codec-opus`, `lj-codec-alac`, `lj-codec-mp3`, `lj-codec-aac`, `lj-mp4` and the decoder traits, channel layout and errors of `lj-core`. No registry crates, remote code or external desktop tree are needed to compile it. The AAC decoder is the project's Rust port of its own C++ implementation. The MP3 and MP4 readers are the project's own code.

`sync.py /path/to/latentjam-desktop` reads the pinned commit with Git when refreshing sources. The script omits desktop-only tests, writers, playback dependencies and unrelated core types. The Android MP4 reader limits sample tables to 65,536 packets and movie metadata to 2 MiB, declines fragmented or multi-track containers, and checks for duplicate file type boxes. `src/pcm.rs` preserves the desktop rounding and interpolation. The adapter uses the same channel averaging, frozen seek warm-up and 100 ms of extra source material as the desktop analysis path.

## Scope

This crate handles decoding only. [Model execution](../../inference/README.md) lives in a separate archive that is mandatory on all supported architectures.

Changing the decoder revision retries remembered failures while preserving successful audio vectors. Newly decoded windows can differ slightly from MediaCodec because of seeking, codec delay and resampling. This is independent of inference parity for identical PCM.

All codec dependencies are local. Rust builds use a locked Cargo graph with networking disabled. ARM64 distribution builds in CI set `LJ_DESKTOP_CODECS=ON` so they fail if the pinned toolchain is absent.

## Contract

`lj_analyze_windows_fd(fd, offset, length, starts, count, kind, cancelled, emit, context)` runs synchronously. The caller provides one to three strictly increasing millisecond offsets and keeps the descriptor, offsets, callbacks and context valid throughout the call. Each complete window calls `emit(context, samples)` once, in order. It copies 320,000 mono floats directly from Rust into a fresh Java array. Returning zero stops decoding. The callback cannot retain the samples pointer.

During prefetch, the Android source and extractor are opened once for the requested windows. All formats except AAC also reuse the Rust decoder. AAC uses a fresh reader on the same descriptor per window because its playback decoder keeps the perceptual noise generator and some SBR header state across seeks. A partial or rejected window stops the batch. The caller checks cancellation and retains only complete windows. A rejection of the first window uses the existing extractor for fallback. Remaining windows are attempted independently. Seed inference and memory-limited inline decoding request one window at a time. A panic that can unwind is caught at the Rust boundary.

- Kind 1 accepts ordinary Layer III, kind 2 accepts a single clear AAC sound track in an MP4 container. Kinds 3 through 7 select native FLAC, WAVE, Ogg Vorbis, Ogg Opus and ALAC in clear single-track MP4. Unsupported Android audio/unknown streams can only select ALAC and require a verified alac sample entry and cookie. The fast path accepts mono and stereo at rates from 8 to 48 kHz. Other formats, encrypted streams, partial windows and damage reported by the readers fall back.
- The adapter duplicates the descriptor and reads regular files with positioned I/O within the supplied range. Length −1 is accepted only at offset zero. The shared file position stays unchanged.
- Per window the path limits the asset to 512 MiB (MP3 to 36 MiB, Ogg to 64 MiB), reads to 64 MiB (MP3 to 96 MiB) in 8,192 calls, and decoding to 2,048 blocks. These fixed limits choose the decoder, so a file's analysis does not depend on storage or CPU speed. An 8 s limit per window only stops a stalled source. It is cooperative. Cancellation is polled during reads and decoding. Neither check can interrupt a blocked read. The Android worker's existing deadline is still required.
- Native FLAC and ALAC use at most 8,192 frames per block. MP4 packets are capped at 256 KiB. Ogg rejects chained streams, multiplexing, files of 64 MiB or more, packets exceeding 1 MiB and synchronisation groups over 512 packets or 2 MiB. The Vorbis codebook budget is 4 MiB excluding overhead. Opus requires mapping family 0. ALAC rejects missing channels and invalid packets instead of inserting silence. Decoder-reported gaps or concealment cause fallback.
- Builds use an optimized Rust archive even in a debug APK. The final shared library's linker controls page alignment.

## Verification

Use the same Rust 1.98.0 toolchain and `aarch64-linux-android` target as the Android CMake integration. From this directory run the following commands with that toolchain on PATH.

```sh
cargo build --frozen --release --target aarch64-linux-android
cargo fmt --all --check
cargo clippy --frozen --lib --tests --no-deps -- -D warnings
cargo test --offline --locked
bash test-signals.sh
```

The last command uses a local FFmpeg with MP3 and AAC encoders to generate temporary pink noise. It calls the same ABI from a 512 KiB host thread and checks bitwise agreement for whole files versus subranges and independent versus batched seeks, cursor preservation, cancellation between windows and rejection of incomplete, mismatched and unsupported input. An additional gated-noise AAC fixture confirms that the input actually triggers perceptual noise substitution, demonstrates the difference after playback seeks and checks every analysis sample against independent decodes. No test recordings are committed.
