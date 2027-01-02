#!/bin/sh
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
set -eu
export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"
case "$PLATFORM_NAME" in
    iphoneos) target=aarch64-apple-ios ;;
    iphonesimulator) target=aarch64-apple-ios-sim ;;
    *) echo "error: Unsupported platform $PLATFORM_NAME" >&2; exit 1 ;;
esac
toolchain=1.98.0
if ! command -v rustup >/dev/null || ! rustup which --toolchain "$toolchain" cargo >/dev/null 2>&1 ||
   ! test -d "$(rustup run "$toolchain" rustc --print sysroot)/lib/rustlib/$target/lib"; then
    echo "error: Install rustup and run rustup toolchain install $toolchain --profile minimal --target $target" >&2
    exit 1
fi
# Xcode's platform and configuration determine the object tree. Let Cargo track source changes.
export CARGO_TARGET_DIR="$TARGET_TEMP_DIR/lj-infer"
export RUSTC="$(rustup which --toolchain "$toolchain" rustc)"
"$(rustup which --toolchain "$toolchain" cargo)" build --frozen --release --target "$target" \
    --manifest-path "$PODS_TARGET_SRCROOT/rust/Cargo.toml"
mkdir -p "$(dirname "$SCRIPT_OUTPUT_FILE_0")"
cp "$CARGO_TARGET_DIR/$target/release/liblj_infer_mobile.a" "$SCRIPT_OUTPUT_FILE_0"
