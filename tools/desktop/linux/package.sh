#!/usr/bin/env bash
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
#
# Builds the Linux archive from an already built program (see README.md):
#
#   tools/desktop/linux/package.sh [--binary FILE] [--out DIR] [--no-ml]
#
# Writes <out>/LatentJam-<version>-linux-<arch>.tar.gz (out: desktop/target/linux; arch from the
# program file: x86_64 or aarch64), one folder laid out as an install prefix, with install.sh and
# uninstall.sh at its top. Prints the archive's path as its last line. Builds nothing and
# downloads nothing; the Rust toolchain is asked only where its standard library's notices are.
#
# The models and the data packs (androidApp/src/main/assets/ml, the same files the phone apps ship)
# go into share/latentjam/ml, where the program looks for them under its prefix
# (lj_platform::bundled_ml_dir); --no-ml leaves them out.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../../.." && pwd)"
workspace="$repo/desktop"

binary="$workspace/target/release/latentjam"; out="$workspace/target/linux"; ml=1
while [ $# -gt 0 ]; do
    case "$1" in
        --binary) binary="$2"; shift ;;
        --out) out="$2"; shift ;;
        --no-ml) ml=0 ;;
        *) echo "unknown argument: $1" >&2; exit 2 ;;
    esac
    shift
done

[ -f "$binary" ] || { echo "no program at $binary (cargo build --locked --release in desktop/)" >&2; exit 1; }
# A Linux program (ELF, 64-bit, little-endian), and which processor it is for (e_machine).
header="$(od -A n -t x1 -N 20 "$binary" | tr -d ' \n')"
[ "${header:0:12}" = 7f454c460201 ] || { echo "$binary is not a 64-bit Linux program" >&2; exit 1; }
case "${header:36:4}" in
    3e00) arch=x86_64 ;;
    b700) arch=aarch64 ;;
    *) echo "$binary is for a processor this script does not know (e_machine ${header:36:4})" >&2; exit 1 ;;
esac

version="$(sed -n '/^\[workspace\.package\]/,/^\[/s/^version *= *"\(.*\)"/\1/p' "$workspace/Cargo.toml")"
[ -n "$version" ] || { echo "cannot read the version from desktop/Cargo.toml" >&2; exit 1; }

name="LatentJam-$version-linux-$arch"
mkdir -p "$out"
out="$(cd "$out" && pwd)"
stage="$out/$name"
archive="$out/$name.tar.gz"
rm -rf "$stage" "$archive"
mkdir -p "$stage/bin" "$stage/share/applications" "$stage/share/licenses/latentjam"

# The program; the release profile already strips it (desktop/Cargo.toml).
cp "$binary" "$stage/bin/latentjam"
chmod 755 "$stage/bin/latentjam"

# The launcher, and the icons: the PNGs rendered from branding/logo.svg (make-icons.sh) and the
# logo itself as the scalable one.
cp "$here/latentjam.desktop" "$stage/share/applications/latentjam.desktop"
for png in "$here"/icons/hicolor/*/apps/latentjam.png; do
    rel="${png#"$here/icons/"}"
    mkdir -p "$stage/share/icons/$(dirname "$rel")"
    cp "$png" "$stage/share/icons/$rel"
done
mkdir -p "$stage/share/icons/hicolor/scalable/apps"
cp "$repo/branding/logo.svg" "$stage/share/icons/hicolor/scalable/apps/latentjam.svg"

# The licences: the app's own, the list of third-party crates and their texts
# (desktop/tools/third_party_licenses.py writes both), and the Rust standard library's notices from
# the toolchain that builds the workspace.
cp "$repo/LICENSE" "$repo/NOTICE" "$workspace/THIRD-PARTY-LICENSES.md" "$workspace/THIRD-PARTY-NOTICES.txt" \
    "$stage/share/licenses/latentjam/"
rust_copyright="$(cd "$workspace" && rustc --print sysroot)/share/doc/rust/COPYRIGHT-library.html"
[ -f "$rust_copyright" ] || { echo "no $rust_copyright in the Rust toolchain" >&2; exit 1; }
cp "$rust_copyright" "$stage/share/licenses/latentjam/RUST-STD-COPYRIGHT.html"

# The models and data packs, byte for byte the phone apps' files, with their licence texts.
if [ "$ml" = 1 ]; then
    assets="$repo/androidApp/src/main/assets/ml"
    [ -f "$assets/mnv4_audio.onnx" ] || { echo "no models in $assets" >&2; exit 1; }
    mkdir -p "$stage/share/latentjam/ml"
    cp "$assets"/* "$stage/share/latentjam/ml/"
fi

cp "$here/install.sh" "$here/uninstall.sh" "$stage/"
chmod 755 "$stage/install.sh" "$stage/uninstall.sh"
find "$stage" -type d -exec chmod 755 {} +
find "$stage" -type f ! -perm -u+x -exec chmod 644 {} +

# Owner root and sorted names (GNU tar), so the archive does not carry the builder's user.
tar_flags=()
if tar --version 2>/dev/null | grep -q 'GNU tar'; then
    tar_flags=(--owner=0 --group=0 --numeric-owner --sort=name)
fi
tar ${tar_flags[@]+"${tar_flags[@]}"} -C "$out" -czf "$archive" "$name"
rm -rf "$stage"

echo "archive: $(du -h "$archive" | cut -f1), version $version, $arch$([ "$ml" = 1 ] || echo ', without models')"
echo "$archive"
