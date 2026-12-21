#!/usr/bin/env bash
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
#
# lj-infer against ONNX Runtime 1.26.0 on 64-bit Arm Linux, both in one container, on a Mac with
# Docker (linux/arm64). Uses two images that must already exist (nothing is pulled or installed):
#   ljgold-rig:1                  desktop/tools/infer-golden's image (Python, onnxruntime 1.26.0, clang, cmake)
#   latentjam-desktop-check:latest   any linux/arm64 image with a Rust toolchain (override with RUST_IMAGE)
# lj-infer is built in a stand-alone workspace holding only that crate (it has no dependencies, so
# the build is offline), with the release profile of desktop/Cargo.toml copied over.
#
# Usage: desktop/tools/infer-bench/run_docker.sh <work-dir> [driver.py options...]
set -euo pipefail

if [ $# -lt 1 ]; then
  echo "usage: $0 <work-dir> [driver options]" >&2
  exit 2
fi
HERE="$(cd "$(dirname "$0")" && pwd)"
REPO="$(cd "$HERE/../../.." && pwd)"
WORK="$1"
shift
mkdir -p "$WORK/ws" "$WORK/target" "$WORK/out"
WORK="$(cd "$WORK" && pwd)"
RUST_IMAGE="${RUST_IMAGE:-latentjam-desktop-check:latest}"

cat > "$WORK/ws/Cargo.toml" <<'EOF'
[workspace]
resolver = "2"
members = ["lj-infer"]

[workspace.package]
version = "0.1.0-alpha.1"
edition = "2021"
license = "Apache-2.0"
publish = false

[profile.release]
opt-level = "s"
lto = "fat"
codegen-units = 1
panic = "abort"
strip = true

[profile.release.package.lj-infer]
opt-level = 3
EOF

docker run --rm -u root -v "$WORK/ws/Cargo.toml:/ws/Cargo.toml:ro" \
  -v "$REPO/desktop/crates/lj-infer:/ws/lj-infer:ro" -v "$WORK/target:/work/target" -w /ws "$RUST_IMAGE" \
  bash -c 'export CARGO_TARGET_DIR=/work/target; rustc -V; cargo build --offline --release -p lj-infer --example bench'

# The host's load average, sampled every 5 s into a file the driver reads (the container sees only
# its VM's load).
( while true; do sysctl -n vm.loadavg >> "$WORK/out/hostload.txt" 2>/dev/null || uptime >> "$WORK/out/hostload.txt"; sleep 5; done ) &
SAMPLER=$!
trap 'kill $SAMPLER 2>/dev/null || true' EXIT

docker run --rm -v "$REPO:/repo:ro" -v "$WORK/target/release/examples:/lj:ro" -v "$WORK/out:/bench" ljgold-rig:1 \
  bash -euo pipefail -c '
    CC=clang CXX=clang++ cmake -S /repo/core/ort-ops/src/main/cpp -B /tmp/ljq4 -DCMAKE_BUILD_TYPE=Release >/dev/null
    cmake --build /tmp/ljq4 -j"$(nproc)" >/dev/null
    python -I /repo/desktop/tools/infer-bench/driver.py --lj /lj/bench \
      --models /repo/androidApp/src/main/assets/ml --lib /tmp/ljq4/libljq4.so \
      --out /bench --hostload /bench/hostload.txt "$@"
  ' driver "$@"
echo "tables in $WORK/out/tables.md, raw lines in $WORK/out/results.jsonl"
