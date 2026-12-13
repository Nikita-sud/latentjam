#!/bin/sh
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
#
# Builds the reference programs from the phone app's C++ AAC decoder (Apache-2.0, LatentJam's own):
#   lj_aac_ref     tests/ref/lj_aac_ref.cpp: decodes the packet files the Rust tests write
#   lj_aac_tool    the phone repo's own ADTS tool (tests/lj_aac_tool.cpp), unchanged
#   lj_aac_test    the phone repo's own unit tests (tests/lj_aac_test.cpp), unchanged
# with each of clang++ and g++, using the flags of the phone build (core/audio-dsp CMakeLists.txt:
# -O3 -ffp-contract=off -fno-fast-math). The sources are copied into OUT; nothing is linked into the
# crate.
#   AAC_SRC=/path/to/phone/repo/core/audio-dsp/src/main/cpp OUT=/tmp/ljaacref sh tests/ref/build.sh
# Prints the paths of the binaries. Needs clang and g++ (apt-get install -y clang).
set -eu
SRC=${AAC_SRC:?set AAC_SRC to the phone repo core/audio-dsp/src/main/cpp}
OUT=${OUT:?set OUT to a build directory}
HERE=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$OUT/src/aac" "$OUT/src/tests"
cp "$SRC"/aac/lj_aac.h "$SRC"/aac/lj_aac_ps.h "$SRC"/aac/lj_aac_tables.h "$SRC"/aac/lj_aac.cpp \
    "$SRC"/aac/lj_aac_sbr.cpp "$SRC"/aac/lj_aac_ps.cpp "$OUT/src/aac/"
cp "$SRC"/tests/lj_aac_tool.cpp "$SRC"/tests/lj_aac_test.cpp "$OUT/src/tests/"
cp "$HERE/lj_aac_ref.cpp" "$OUT/src/aac/"
FLAGS="-std=c++17 -O3 -ffp-contract=off -fno-fast-math"
DEC="$OUT/src/aac/lj_aac.cpp $OUT/src/aac/lj_aac_sbr.cpp $OUT/src/aac/lj_aac_ps.cpp"
for cxx in clang++ g++; do
    tag=$(echo "$cxx" | tr -d '+')
    $cxx $FLAGS -o "$OUT/lj_aac_ref_$tag" "$OUT/src/aac/lj_aac_ref.cpp" $DEC -lm
    $cxx $FLAGS -o "$OUT/lj_aac_tool_$tag" "$OUT/src/tests/lj_aac_tool.cpp" $DEC -lm
    $cxx $FLAGS -o "$OUT/lj_aac_test_$tag" "$OUT/src/tests/lj_aac_test.cpp" $DEC -lm
    echo "$OUT/lj_aac_ref_$tag $OUT/lj_aac_tool_$tag $OUT/lj_aac_test_$tag"
done
