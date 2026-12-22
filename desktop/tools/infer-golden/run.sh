#!/usr/bin/env bash
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
#
# One command: build the rig image, build libljq4.so from the repo's sources (mounted read-only) and write
# the golden tensors.  Usage: desktop/tools/infer-golden/run.sh <output-dir>
set -euo pipefail

if [ $# -ne 1 ]; then
  echo "usage: $0 <output-dir>" >&2
  exit 2
fi
HERE="$(cd "$(dirname "$0")" && pwd)"
REPO="$(cd "$HERE/../../.." && pwd)"
OUT="$1"
mkdir -p "$OUT"
OUT="$(cd "$OUT" && pwd)"
IMAGE=ljgold-rig:1
REV="$(git -C "$REPO" rev-parse HEAD 2>/dev/null || echo unknown)"
if [ -n "$(git -C "$REPO" status --porcelain -- core/ort-ops androidApp/src/main/assets/ml 2>/dev/null)" ]; then
  REV="$REV+dirty"
fi

# REUSE_IMAGE=1 takes the image as it is, so nothing is fetched.
[ -n "${REUSE_IMAGE:-}" ] || docker build -t "$IMAGE" "$HERE"
docker rm -f ljgold-run >/dev/null 2>&1 || true
docker run --rm ${REUSE_IMAGE:+--pull never} --name ljgold-run \
  -v "$REPO:/repo:ro" -v "$OUT:/out" \
  "$IMAGE" bash -euo pipefail -c "
    CC=clang CXX=clang++ cmake -S /repo/core/ort-ops/src/main/cpp -B /tmp/ljq4 -DCMAKE_BUILD_TYPE=Release >/dev/null
    cmake --build /tmp/ljq4 -j\$(nproc) >/dev/null
    rm -rf /out/mnv4_audio /out/text_encoder /out/universal_semantic_head /out/_optimized
    python -I /repo/desktop/tools/infer-golden/make_golden.py \
      --models /repo/androidApp/src/main/assets/ml --lib /tmp/ljq4/libljq4.so \
      --fixtures /repo/core/smart/src/androidHostTest/resources/tokenizer_fixtures.tsv \
      --out /out --repo-rev '$REV'
  "
echo "golden tensors in $OUT"
