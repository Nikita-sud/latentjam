#!/usr/bin/env bash
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
#
# Builds LatentJam.app for Apple silicon from the Rust workspace in desktop/, and with --dmg a disk
# image next to it. Uses only the Rust toolchain and tools that come with Xcode; downloads nothing
# beyond what cargo's lock file names.
#
#   tools/desktop/macos/package-app.sh [--dmg] [--skip-build] [--out DIR]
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
# The oldest macOS the app may start on: the ONNX Runtime build the app will link needs 14.0.
export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-14.0}"

out="$workspace/target/macos"; dmg=0; build=1
while [ $# -gt 0 ]; do
    case "$1" in
        --dmg) dmg=1 ;;
        --skip-build) build=0 ;;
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

sed -e "s/@VERSION@/$version/g" -e "s/@MIN_MACOS@/$MACOSX_DEPLOYMENT_TARGET/g" \
    "$here/Info.plist.in" > "$app/Contents/Info.plist"
plutil -lint -s "$app/Contents/Info.plist"

# The icon: every size macOS asks for, scaled from the 1024 px master the iOS app already ships.
master="$repo/iosApp/iosApp/Assets.xcassets/AppIcon.appiconset/AppIcon-1024.png"
iconset="$(mktemp -d)/AppIcon.iconset"
mkdir -p "$iconset"
for size in 16 32 128 256 512; do
    sips -z "$size" "$size" "$master" --out "$iconset/icon_${size}x${size}.png" >/dev/null
    sips -z $((size * 2)) $((size * 2)) "$master" --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$iconset" -o "$app/Contents/Resources/AppIcon.icns"
rm -rf "$(dirname "$iconset")"

cp "$repo/LICENSE" "$repo/NOTICE" "$workspace/THIRD-PARTY-LICENSES.md" "$app/Contents/Resources/"

if [ -n "${LATENTJAM_SIGN_IDENTITY:-}" ]; then
    codesign --force --timestamp --options runtime --sign "$LATENTJAM_SIGN_IDENTITY" "$app"
else
    codesign --force --sign - "$app"
fi
codesign --verify --strict "$app"
echo "app: $app ($(du -sh "$app" | cut -f1), version $version, macOS $MACOSX_DEPLOYMENT_TARGET+)"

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
