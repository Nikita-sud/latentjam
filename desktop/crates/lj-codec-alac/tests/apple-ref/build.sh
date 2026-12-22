#!/bin/sh
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
#
# Builds the test-only Apple reference decoder (alac_ref.cpp over the repository's vendored
# Apple ALAC sources, Apache-2.0). The vendored sources live outside desktop/; copy them into the
# container first, e.g. from the host:
#   docker cp core/audio-dsp/src/main/cpp/vendor/alac CONTAINER:/tmp/apple-alac
# then, in the container:
#   APPLE_ALAC_SRC=/tmp/apple-alac OUT=/tmp/alac_ref sh crates/lj-codec-alac/tests/apple-ref/build.sh
#   LJ_ALAC_APPLE_REF=/tmp/alac_ref cargo test -p lj-codec-alac --release apple_reference -- --ignored
set -eu
SRC=${APPLE_ALAC_SRC:?set APPLE_ALAC_SRC to the vendored Apple ALAC directory}
OUT=${OUT:-/tmp/alac_ref}
HERE=$(cd "$(dirname "$0")" && pwd)
B=$(mktemp -d)
# The sources count on 32-bit sums that wrap; clang makes something else of them at 32 bits a sample.
for f in ALACBitUtilities ag_dec dp_dec matrix_dec EndianPortable; do
    gcc -O2 -fwrapv -w -c -I"$SRC" "$SRC/$f.c" -o "$B/$f.o"
done
g++ -O2 -fwrapv -w -c -I"$SRC" "$SRC/ALACDecoder.cpp" -o "$B/ALACDecoder.o"
g++ -O2 -fwrapv -w -c -I"$SRC" "$HERE/alac_ref.cpp" -o "$B/alac_ref.o"
g++ -o "$OUT" "$B"/*.o
rm -rf "$B"
echo "built $OUT"
