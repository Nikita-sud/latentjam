#!/usr/bin/env bash
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
#
# Builds LatentJam.app for Apple silicon from the Rust workspace in desktop/, and with --dmg a disk
# image next to it. Uses only the Rust toolchain and tools that come with Xcode; downloads nothing
# beyond what cargo's lock file names.
#
#   tools/desktop/macos/package-app.sh [--dmg] [--skip-build] [--no-ml] [--out DIR]
#
# The models and the data packs (androidApp/src/main/assets/ml, the same files the phone apps ship)
# go into Contents/Resources/ml; --no-ml leaves them out.
#
# Signing: without LATENTJAM_SIGN_IDENTITY the app gets an ad-hoc signature, which Apple silicon
# needs to run it at all; a downloaded copy is then still stopped by Gatekeeper until the user
# allows it in System Settings. With LATENTJAM_SIGN_IDENTITY="Developer ID Application: ..." the
# app is signed with the hardened runtime, ready for notarization (not done here).
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../../.." && pwd)"
workspace="$repo/desktop"
target=aarch64-apple-darwin
# The oldest macOS the app may start on. 14.2 is set by the sound library: cpal 0.18 links
# AudioHardwareDestroyProcessTap (macOS 14.2) as a required symbol, so an older system refuses to
# load the program. Everything else in the build would start on 11.0. Read from the binary's
# imports and the SDK headers; the app has not been started on anything older than macOS 27.
export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-14.2}"

out="$workspace/target/macos"; dmg=0; build=1; ml=1
while [ $# -gt 0 ]; do
    case "$1" in
        --dmg) dmg=1 ;;
        --skip-build) build=0 ;;
        --no-ml) ml=0 ;;
        --out) out="$2"; shift ;;
        *) echo "unknown argument: $1" >&2; exit 2 ;;
    esac
    shift
done

[ "$(uname -s)" = Darwin ] || { echo "this script runs on macOS only" >&2; exit 1; }

if [ "$build" = 1 ]; then
    (cd "$workspace" && cargo build --release --locked --target "$target")
fi
binary="$workspace/target/$target/release/latentjam"
[ -x "$binary" ] || { echo "no binary at $binary" >&2; exit 1; }

version="$(sed -n '/^\[workspace\.package\]/,/^\[/s/^version *= *"\(.*\)"/\1/p' "$workspace/Cargo.toml")"
[ -n "$version" ] || { echo "cannot read the version from desktop/Cargo.toml" >&2; exit 1; }

app="$out/LatentJam.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"

cp "$binary" "$app/Contents/MacOS/latentjam"
# Cargo's own `strip = true` relies on a tool some toolchains ship broken; the system one always works.
strip -x "$app/Contents/MacOS/latentjam"

# CFBundleVersion takes numbers only: 0.1.0-alpha.1 goes there as 0.1.0.
sed -e "s/@VERSION@/$version/g" -e "s/@NUMERIC_VERSION@/${version%%-*}/g" -e "s/@MIN_MACOS@/$MACOSX_DEPLOYMENT_TARGET/g" \
    "$here/Info.plist.in" > "$app/Contents/Info.plist"
plutil -lint -s "$app/Contents/Info.plist"
# What the system says for the app, in each language (desktop/app/tests/macos_languages.rs holds
# these to the list in Info.plist.in).
cp -R "$here"/*.lproj "$app/Contents/Resources/"
plutil -lint -s "$app"/Contents/Resources/*.lproj/InfoPlist.strings

# The icon: the iOS app's square 1024 px master put on the rounded plate with the margins a macOS
# icon has (make-icon.swift), then every size macOS asks for.
master="$repo/iosApp/iosApp/Assets.xcassets/AppIcon.appiconset/AppIcon-1024.png"
work="$(mktemp -d)"
iconset="$work/AppIcon.iconset"
mkdir -p "$iconset"
swift "$here/make-icon.swift" "$master" "$work/icon-1024.png"
for size in 16 32 128 256 512; do
    sips -z "$size" "$size" "$work/icon-1024.png" --out "$iconset/icon_${size}x${size}.png" >/dev/null
    sips -z $((size * 2)) $((size * 2)) "$work/icon-1024.png" \
        --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$iconset" -o "$app/Contents/Resources/AppIcon.icns"
rm -rf "$work"

# The licences: the app's own, the list of third-party crates and their texts
# (desktop/tools/third_party_licenses.py writes both), and the Rust standard library's notices from
# the toolchain that built the binary.
cp "$repo/LICENSE" "$repo/NOTICE" "$workspace/THIRD-PARTY-LICENSES.md" "$workspace/THIRD-PARTY-NOTICES.txt" \
    "$app/Contents/Resources/"
rust_copyright="$(cd "$workspace" && rustc --print sysroot)/share/doc/rust/COPYRIGHT-library.html"
[ -f "$rust_copyright" ] || { echo "no $rust_copyright in the Rust toolchain" >&2; exit 1; }
cp "$rust_copyright" "$app/Contents/Resources/RUST-STD-COPYRIGHT.html"

# The models and data packs, byte for byte the phone apps' files, with their licence texts.
if [ "$ml" = 1 ]; then
    assets="$repo/androidApp/src/main/assets/ml"
    [ -f "$assets/mnv4_audio.onnx" ] || { echo "no models in $assets" >&2; exit 1; }
    mkdir -p "$app/Contents/Resources/ml"
    cp "$assets"/* "$app/Contents/Resources/ml/"
fi

if [ -n "${LATENTJAM_SIGN_IDENTITY:-}" ]; then
    codesign --force --timestamp --options runtime --sign "$LATENTJAM_SIGN_IDENTITY" "$app"
else
    codesign --force --sign - "$app"
fi
codesign --verify --strict "$app"
echo "app: $app ($(du -sh "$app" | cut -f1), version $version, macOS $MACOSX_DEPLOYMENT_TARGET+)"
echo "  binary: $(du -sh "$app/Contents/MacOS/latentjam" | cut -f1)"
if [ "$ml" = 1 ]; then
    echo "  models and data packs: $(du -sh "$app/Contents/Resources/ml" | cut -f1)"
fi

if [ "$dmg" = 1 ]; then
    image="$out/LatentJam-$version-macos-arm64.dmg"
    stage="$(mktemp -d)"
    cp -R "$app" "$stage/"
    ln -s /Applications "$stage/Applications"
    rm -f "$image"
    hdiutil create -quiet -volname LatentJam -srcfolder "$stage" -fs HFS+ -format UDZO "$image"
    rm -rf "$stage"
    if [ -n "${LATENTJAM_SIGN_IDENTITY:-}" ]; then
        codesign --force --timestamp --sign "$LATENTJAM_SIGN_IDENTITY" "$image"
    fi
    echo "dmg: $image ($(du -sh "$image" | cut -f1))"
fi
