#!/bin/sh
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
#
# Builds the test-only C++ reference driver from the app's real sources with the flags of
# core/audio-dsp/src/main/cpp/CMakeLists.txt (-O3 -ffp-contract=off -fno-fast-math, C++17).
#   build.sh OUT_DIR [clang|gcc]      -> OUT_DIR/lj_dsp_ref
set -eu
out=${1:?usage: build.sh OUT_DIR [clang|gcc]}
kind=${2:-clang}
here=$(cd "$(dirname "$0")" && pwd)
src=$(cd "$here/../../../../../core/audio-dsp/src/main/cpp" && pwd)
case "$kind" in
  clang) cc=clang; cxx=clang++ ;;
  gcc) cc=gcc; cxx=g++ ;;
  *) echo "unknown compiler $kind" >&2; exit 1 ;;
esac
flags="-O3 -ffp-contract=off -fno-fast-math"
mkdir -p "$out"
$cc $flags -w -I"$src/vendor/libebur128/queue" -c "$src/vendor/libebur128/ebur128.c" -o "$out/ebur128.o"
$cxx -std=c++17 $flags -I"$src" -I"$src/vendor/libebur128/queue" \
  "$here/lj_dsp_ref.cpp" "$src/lj_equalizer.cpp" "$src/lj_loudness.cpp" "$out/ebur128.o" \
  -lm -lpthread -o "$out/lj_dsp_ref"
echo "$out/lj_dsp_ref"
