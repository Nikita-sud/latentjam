#!/bin/sh
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
#
# Builds the C++ reference driver from the app's own sources (core/map-native), with the compile
# options of core/map-native/src/main/cpp/CMakeLists.txt (-O3 -ffp-contract=off -fno-fast-math,
# C++17). Two variants: libc++ (what the Android NDK and Apple use: the reference) and libstdc++
# (to show what the standard library's nth_element changes).
#
#   sh build.sh OUTDIR        (needs clang++, libc++-dev, libc++abi-dev)
#
# Then: LJMAP_REF=OUTDIR/ljmap_ref cargo test -p lj-map --release -- --include-ignored
set -eu
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../../../../.." && pwd)
cpp="$repo/core/map-native/src/main/cpp"
out=${1:?output directory}
mkdir -p "$out"
inc=""
for dep in qdtsne knncolle aarand subpar sanisizer; do inc="$inc -I$cpp/vendor/$dep/include"; done
flags="-std=c++17 -O3 -ffp-contract=off -fno-fast-math -I$cpp $inc"
# shellcheck disable=SC2086
clang++ $flags -stdlib=libc++ "$cpp/ljmap.cc" "$here/ljmap_ref.cc" -o "$out/ljmap_ref" -pthread
# shellcheck disable=SC2086
clang++ $flags -stdlib=libstdc++ "$cpp/ljmap.cc" "$here/ljmap_ref.cc" -o "$out/ljmap_ref_gnu" -pthread
echo "built $out/ljmap_ref (libc++) and $out/ljmap_ref_gnu (libstdc++)"
