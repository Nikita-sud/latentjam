<!--
Copyright (c) 2026 LatentJam Project
SPDX-License-Identifier: Apache-2.0
-->

# lj-mp4

Audio demuxer for MP4 / M4A / MOV (ISO base media and QuickTime) files, in safe Rust with no
dependency beyond `lj-core`. Written from the published box layouts; no other demuxer's source
was used.

- Finds the first audio (`soun`) track; reads `moov` wherever it is (before or after `mdat`),
  64-bit and size-0 boxes, and skips `free` / `skip` / unknown boxes.
- Sample tables: `stsd`, `stts`, `stsc`, `stsz` / `stz2`, `stco` / `co64`, `mdhd` v0 / v1.
- Fragmented files: `mvex` / `trex`, `moof` / `traf` / `tfhd` / `trun` (`tfdt` is not needed
  and not read). Several sample descriptions in one track are refused as Unsupported.
- Sample entries: `alac` (also inside a QuickTime `wave` atom, sound description v0 / v1 / v2)
  and `mp4a` with its `esds` (object type, stream type, AudioSpecificConfig bytes); `chan`
  layouts; `enca` through `frma`.
- Gapless: `iTunSMPB` (iTunes `----` items and QuickTime `keys` metadata) and edit lists.
- API: packet count, per-packet offset / size / time / duration, time → packet lookup,
  `read_packet`, gapless trims.
- Robust against damaged files: every size is checked against its parent and the file,
  table sizes are capped, and nothing panics (tests run thousands of cut and mutated files).

Tests: `cargo test -p lj-mp4`; with `LJ_ALAC_FIXTURES` set to the corpus from
`lj-codec-alac/tests/make-fixtures.sh` and `-- --include-ignored`, `tests/fixtures.rs` also checks real ffmpeg files
(ALAC, AAC, MP2 in MP4 / M4A / MOV, fragmented) against ffprobe's packet counts and
AudioSpecificConfig.
