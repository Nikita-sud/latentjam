# SMART path measurements

Tools to measure where time, CPU and memory go in the SMART path of the desktop app around the
model interpreter (the interpreter itself, `lj-infer`, is measured on its own). Measurement only:
nothing here changes what the app computes. Every input is synthetic; no listener's library or
data folder is read.

## Inputs

- `gen-audio.sh <folder> [scale]`: 243 synthetic tracks (9 formats × 27: 4 of 30 s, 16 of
  210 s, 6 of 360 s, 1 of 900 s), written with the system's ffmpeg: WAV 16-bit 44.1 kHz, FLAC
  16-bit 44.1 kHz, FLAC 24-bit 48 kHz, MP3 CBR 320k and VBR V2 (libmp3lame), AAC-LC 256k in
  MP4, Vorbis q6, Opus 160k (48 kHz), ALAC 16-bit in MP4; all stereo. About 3.7 GB.
- SMART libraries: `smart_scale write <tracks> <dir>` (lj-smart-service example) tiles the golden
  L08 stand (`LJ_SMART_GOLDEN`, 3,030 analysed tracks) to the size asked.
- Map: `map_measure prepare <tracks> <dir>` (lj-smart-service example), the stand libraries tiled.

## Programs

All built with the shipped `release` profile (fat LTO, one codegen unit, opt-level "s" with the
opt-level 3 overrides), from `desktop/`:

```sh
cargo build --release -p lj-analysis --example path_bench --example analysis_bench
cargo build --release -p lj-smart-service --example smart_scale --example query_bench --example map_measure
cargo build --release -p lj-foryou --example build_bench
```

| program | what it measures |
|---|---|
| `path_bench stages <folder> [reps]` | one thread, per track: open, seek, read (decode), mono, resample, coverage, model run (opaque), pooling, install; wall, thread CPU, allocations; checks the vector bit for bit against `AudioSession::embed` |
| `path_bench opens <folder>` | each decoder of the open chain tried alone on each file |
| `path_bench vectors <folder>` | a hash of every sound vector's bits, to compare two builds |
| `path_bench text <n>` | text string, tokenizer, text encoder call, `index_text`, the text save |
| `path_bench store <dir>` | loading the stored tables, saving after one more sound or text row, energies, an fsync |
| `analysis_bench <folder> <workers> [playback]` | a whole pass (models, text, energies, saves) |
| `smart_scale plan <n> <dir>` | SMART presses through the service (`LJ_SMART_STAGES=1` for stage times, `WARM=<s>`, `LJ_SMART_THREADS=<n>`) |
| `query_bench <n> <dir>` | search by meaning (encode, nearest) and a 50-track planned queue |
| `map_measure run <dir>` | the map service's layout and regions, cold and relaunched |
| `build_bench <n>` | one For You page build on a synthetic history |

`stages_summary.py` pools `path_bench stages` CSV files into per-format tables;
`smart_stages.py` reads the `[smart stage]` lines of `smart_scale plan`.

Run whole passes under `/usr/bin/time -l` for peak memory and CPU, and with
`nice -n 10 taskpolicy -c utility` for the priority the app's analysis process gives itself.
Record `sysctl -n vm.loadavg` with every set.
