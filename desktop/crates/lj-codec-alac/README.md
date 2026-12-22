<!--
Copyright (c) 2026 LatentJam Project
SPDX-License-Identifier: Apache-2.0
-->

# lj-codec-alac

Apple Lossless (ALAC) decoder for the LatentJam desktop app, in safe Rust (`#![forbid(unsafe_code)]`),
with no dependencies beyond `lj-core` and `lj-mp4` (the MP4 demuxer in this workspace).

The bitstream decoder (`rice.rs`, `predictor.rs`, `frame.rs`, `bits.rs`, `config.rs`) is
derived from Apple Lossless Audio Codec sources, Copyright (c) 2011 Apple Inc., Apache License 2.0
(the copy vendored in this repository at `core/audio-dsp/src/main/cpp/vendor/alac/`). No other
decoder's or demuxer's source was used.

## What it decodes

- Containers: MP4 / M4A / MOV (through `lj-mp4`: `alac` sample entries, also inside a QuickTime
  `wave` atom and in version 1 / 2 sound descriptions; fragmented files) and CAF (`desc`,
  `kuki`, `pakt`, `data`).
- All of ALAC: 16, 20, 24 and 32 bits; 1 to 8 channels (SCE, CPE, LFE elements; DSE and FIL are
  skipped; CCE and PCE are refused as Apple's decoder refuses them); any sample rate; any frame
  length up to 262,144; partial frames; escape (uncompressed) frames; the shift buffer; adaptive
  Rice coding with the cookie's `pb`, `mb`, `kb`; both prediction modes and every order
  including 31; stereo matrixing with any `mixBits` / `mixRes`.
- Gapless: `iTunSMPB` first, otherwise a single edit-list entry; CAF priming and remainder.
  `duration_ms` is the trimmed length; `seek(ms)` is sample-exact.

Output: interleaved `f32`, each value the integer divided by `2^(bits-1)` (so a 20-bit file
gives the same levels as the same audio at 24 bits). `AlacReader::read_i32` gives the exact
integers.

## Channel order

Output follows WAVE_FORMAT_EXTENSIBLE speaker order, with Apple's surrounds taken as back
channels (as ffmpeg takes them):

| ch | bitstream (Apple)     | output                |
|----|-----------------------|-----------------------|
| 1  | C                     | C                     |
| 2  | L R                   | L R                   |
| 3  | C L R                 | L R C                 |
| 4  | C L R Cs              | L R C Cs              |
| 5  | C L R Ls Rs           | L R C Ls Rs           |
| 6  | C L R Ls Rs LFE       | L R C LFE Ls Rs       |
| 7  | C L R Ls Rs Cs LFE    | L R C LFE Ls Rs Cs    |
| 8  | C Lc Rc L R Ls Rs LFE | L R C LFE Ls Rs Lc Rc |

A cookie with a `chan` atom that names a different layout keeps the bitstream order.

## Differences from the Android app (Apple's C decoder through JNI)

- The phone takes 1 and 2 channels only and leaves more to the platform decoder; this crate
  decodes up to 8.
- The phone refuses frame lengths below 32; this crate takes any length from 1.
- The phone outputs 20-bit audio as packed 24-bit PCM; here every depth becomes `f32` at the
  same level.
- Gapless trimming is Media3's job on the phone; here it is done in the decoder.
- Where Apple's code leaves behaviour undefined or reads past the packet, this crate is
  defined: a packet that runs past its end is an error, the shift buffer applies at every
  depth, `denshift` 0 is a shift by 0, a `kb` above 16 is honoured.

## Files of ffmpeg's that leave the format

After a run of zeros a value is written less one. When it is above 0xffff the running mean is set
to 0xffff; the format looks at the number as written, ffmpeg's encoder (seen in the files 8.0
writes) goes on as if it had looked at the value itself. They part at one value, a residual of
+32768 right after a run, which takes a jump of half the full range in a pair at 16 bits (or at 24
with a byte shifted off); from there on the packet reads as noise by the format. `FrameDecoder`
reads such a packet a second time ffmpeg's way, only when the value came and the first reading
did not hold, and takes the second only when it holds and ends with the packet (`frame.rs` says
what holds means). Packets by the format, Apple's encoder's among them, never change.

## Tests

- `cargo test -p lj-codec-alac --release`: unit tests over a test-only encoder (`src/testenc.rs`).
- `tests/make-fixtures.sh` builds a corpus with ffmpeg into `$LJ_ALAC_FIXTURES`;
  `tests/fixtures.rs` checks it (lossless against the original PCM, lengths, seeks, damaged
  files, speed) with `-- --ignored`.
- `tests/apple-ref/` builds Apple's vendored decoder as an external reference program; the unit
  test `apple_reference_agrees` compares outputs, with `LJ_ALAC_APPLE_REF` naming it and `-- --ignored`.
