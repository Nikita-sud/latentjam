#!/bin/bash
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
#
# Builds the reference decoder of this crate's tests (test tooling, not part of the build) from
# source trees that are already on the machine: libopus 1.3.1 without intrinsics and without
# fused multiply-add, and beside it libogg and libopusfile over that very libopus, all static, so
# that no installed libopus can take its place. Downloads nothing; the sources are only read.
#
#   build.sh OPUS_SOURCE OGG_SOURCE OPUSFILE_SOURCE OUT     (the README names the archives)
#   LJ_OPUS_REF=OUT desktop/tools/outside-file-tests.sh
#
# Needs a C compiler and make; a libopus tree from git (no configure in it) also needs autoconf,
# automake and libtool (macOS: glibtoolize).
set -eu

full() { cd "$1" && pwd; }
OPUS=$(full "${1:?the libopus source}")
OGG=$(full "${2:?the libogg source}")
FILE=$(full "${3:?the libopusfile source}")
OUT=${4:?the output folder, not there yet}
[ ! -e "$OUT" ] || { echo "$OUT is there already" >&2; exit 1; }

mkdir -p "$(dirname "$OUT")"
cp -Rp "$OPUS" "$OUT" # with its times: make must not think the configure script is old
OUT=$(full "$OUT")
cp -Rp "$OGG" "$OUT/ref-ogg"
cd "$OUT"
if [ ! -e configure ]; then
    if command -v glibtoolize > /dev/null; then export LIBTOOLIZE=glibtoolize; fi
    [ -e package_version ] || echo 'PACKAGE_VERSION="unknown"' > package_version
    autoreconf -isf
fi
./configure --disable-doc --disable-shared --disable-intrinsics CFLAGS="-O2 -ffp-contract=off"
make
(cd ref-ogg && ./configure --disable-shared) # for its config_types.h
cp -R ref-ogg/include/ogg include/
cp "$FILE/include/opusfile.h" include/
objects=ref-opusfile
mkdir "$objects"
for source in ref-ogg/src/bitwise.c ref-ogg/src/framing.c "$FILE"/src/opusfile.c "$FILE"/src/info.c \
    "$FILE"/src/internal.c "$FILE"/src/stream.c; do
    cc -O2 -ffp-contract=off -Iinclude -c "$source" -o "$objects/$(basename "$source" .c).o"
done
ar rcs .libs/libopusfile.a "$objects"/*.o
echo "the reference is in $OUT"
