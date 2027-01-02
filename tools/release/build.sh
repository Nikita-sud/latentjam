#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
#
# The one entry point for LatentJam release files, on the Mac, on GitHub Actions and on F-Droid's build server
# (docs/release-build-094-plan.md, section A).
#
#   tools/release/build.sh android                 unsigned per-ABI release APKs  -> build/release/<version>/
#   tools/release/build.sh bundle                  unsigned Play bundle (AAB)     -> build/release/<version>/
#   tools/release/build.sh ios                     unsigned IPA (macOS only)      -> build/release/<version>/
#   tools/release/build.sh fdroid-prebuild ABI
#                                                  what F-Droid's recipe runs before its own Gradle build
#   tools/release/build.sh sign DIR [--resign]     sign DIR's APKs with the release key (Mac, interactive password)
#   tools/release/build.sh verify-signed APK...    the checks CI's sign job runs after signing
#
# FROZEN: the fdroid-prebuild command line (this path, the subcommand name, its argument order and the ABI names) is
# copied into every future F-Droid build block by F-Droid's bot; tools/release/test_build_sh.py runs the four frozen
# lines. What the script does inside is free to change.
#
# Environment:
#   LATENTJAM_DRY_RUN=1        print the commands instead of running them
#   ANDROID_HOME               Android SDK (default ~/Library/Android/sdk on macOS)
set -euo pipefail

HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)
BUILD_TOOLS=36.0.0
RUST_TOOLCHAIN=1.98.0
# SHA-256 of the certificate GitHub release APKs carry from 1.0.0 on (alias release-2 in latentjam-release-rotated.p12).
# Up to 0.9.10 they carried dd7001b3…, the old debug key; Android does not install one over the other.
RELEASE_CERT_SHA256=face824b2f37fd2a3c4b52d4af0f120d35e17a69cf0ab9639ac8819930d87b02

run() {
  if [ "${LATENTJAM_DRY_RUN:-0}" = 1 ]; then printf '+ %s\n' "$*" >&2; else "$@"; fi
}
die() { echo "build.sh: $*" >&2; exit 2; }

app_version() { sed -n 's/^ *versionName = "\(.*\)"/\1/p' "$ROOT/androidApp/build.gradle.kts"; }
sdk_root() {
  local sdk=${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}
  [ -n "$sdk" ] || { [ "$(uname)" = Darwin ] && sdk=$HOME/Library/Android/sdk; }
  [ -d "$sdk" ] || die "no Android SDK (set ANDROID_HOME)"
  echo "$sdk"
}
out_dir() {
  local d
  d="$ROOT/build/release/$(app_version)"
  [ "${LATENTJAM_DRY_RUN:-0}" = 1 ] || mkdir -p "$d"
  echo "$d"
}

gradle_release() {
  (cd "$ROOT" && ANDROID_HOME=$(sdk_root) run ./gradlew "$@" -Platentjam.unsigned=true)
}

cmd_android() {
  local out version
  version=$(app_version); out=$(out_dir)
  # The plain command, configuration cache as gradle.properties sets it: the command that is tested is the one shipped.
  gradle_release :androidApp:clean :androidApp:assembleRelease -Platentjam.desktopCodecs=ON
  [ "${LATENTJAM_DRY_RUN:-0}" = 1 ] && return
  rm -f "$out"/*.apk "$out/apks.json" "$out/SHA256SUMS.unsigned"
  local apk abi short
  for apk in "$ROOT"/androidApp/build/outputs/apk/release/*-release-unsigned.apk; do
    abi=$(basename "$apk" | sed -nE 's/.*-(arm64-v8a|armeabi-v7a|x86_64|x86)-release-unsigned\.apk$/\1/p')
    case "$abi" in arm64-v8a) short=arm64;; armeabi-v7a) short=armv7;; x86_64) short=x86_64;; *) die "unexpected $apk";; esac
    cp "$apk" "$out/LatentJam-v$version-$short-unsigned.apk"
  done
  python3 "$ROOT/tools/ci/apk_inventory.py" "$out" --output "$out/apks.json" --abis arm64-v8a armeabi-v7a x86_64
  (cd "$out" && shasum -a 256 ./*-unsigned.apk > SHA256SUMS.unsigned)
  echo "$out"
}

cmd_bundle() {
  local out version
  version=$(app_version); out=$(out_dir)
  gradle_release :androidApp:bundleRelease -Platentjam.bundle=true -Platentjam.desktopCodecs=ON
  [ "${LATENTJAM_DRY_RUN:-0}" = 1 ] && return
  local bundle="$ROOT/androidApp/build/outputs/bundle/release/androidApp-release.aab"
  python3 "$ROOT/tools/ci/apk_inventory.py" "$bundle" --output "$out/bundle.json" --abis arm64-v8a armeabi-v7a x86 x86_64
  cp "$bundle" "$out/LatentJam-v$version-unsigned.aab"
  echo "$out"
}

cmd_ios() {
  [ "$(uname)" = Darwin ] || die "ios builds need macOS"
  local out version work
  version=$(app_version); out=$(out_dir); work=${TMPDIR:-/tmp}/latentjam-ios-$version
  # A release IPA comes from a commit: never from uncommitted work (LATENTJAM_IOS_DIRTY=1 for a test build).
  if [ "${LATENTJAM_IOS_DIRTY:-0}" != 1 ] && [ -n "$(git -C "$ROOT" status --porcelain --untracked-files=no)" ]; then
    die "uncommitted changes: commit them, or LATENTJAM_IOS_DIRTY=1 for a test build"
  fi
  (cd "$ROOT/iosApp" && LANG=en_US.UTF-8 run pod install --deployment)
  run xcodebuild -workspace "$ROOT/iosApp/iosApp.xcworkspace" -scheme iosApp -configuration Release \
    -destination 'generic/platform=iOS' -derivedDataPath "$work/dd" CODE_SIGNING_ALLOWED=NO build
  [ "${LATENTJAM_DRY_RUN:-0}" = 1 ] && return
  python3 "$ROOT/tools/ci/ios_verify.py" --binary "$work/dd/Build/Products/Release-iphoneos/LatentJam.app"
  rm -rf "$work/ipa"; mkdir -p "$work/ipa/Payload"
  cp -R "$work/dd/Build/Products/Release-iphoneos/LatentJam.app" "$work/ipa/Payload/"
  rm -f "$out/LatentJam-v$version-unsigned.ipa"
  (cd "$work/ipa" && zip -qry "$out/LatentJam-v$version-unsigned.ipa" Payload)
  rm -rf "$work"
  echo "$out"
}

# The compiler and its target live in the build user's rustup home. Gradle later builds
# the checked-in crates with the locked, offline dependency graph for this ABI.
cmd_fdroid_prebuild() {
  local abi=${1:-} target
  [ $# -eq 1 ] || die "fdroid-prebuild ABI"
  case "$abi" in
    armeabi-v7a) target=armv7-linux-androideabi;;
    arm64-v8a) target=aarch64-linux-android;;
    x86) target=i686-linux-android;;
    x86_64) target=x86_64-linux-android;;
    *) die "fdroid-prebuild: unknown ABI '$abi'";;
  esac
  run sdkmanager 'cmake;3.22.1'
  run rustup toolchain install "$RUST_TOOLCHAIN" --profile minimal --target "$target"
}

apksigner_bin() { echo "$(sdk_root)/build-tools/$BUILD_TOOLS/apksigner"; }

# Exactly one signer, APK Signature Scheme v2, the release certificate, 16 KiB-aligned native libraries.
cmd_verify_signed() {
  local apk out digest tools
  tools="$(sdk_root)/build-tools/$BUILD_TOOLS"
  for apk in "$@"; do
    out=$("$tools/apksigner" verify --verbose --print-certs "$apk")
    grep -qx 'Number of signers: 1' <<<"$out" || die "$apk: not exactly one signer"
    grep -qx 'Verified using v2 scheme (APK Signature Scheme v2): true' <<<"$out" || die "$apk: no v2 signature"
    digest=$(sed -n 's/^Signer #1 certificate SHA-256 digest: //p' <<<"$out" | tr -d ': ' | tr 'A-F' 'a-f')
    [ "$digest" = "$(tr -d ': ' <<<"$RELEASE_CERT_SHA256" | tr 'A-F' 'a-f')" ] || die "$apk: signed with $digest, not the release key"
    "$tools/zipalign" -c -P 16 -v 4 "$apk" > /dev/null || die "$apk: not 16 KiB aligned"
    echo "$apk: release key, v2, aligned"
  done
}

# Mac only: apksigner prompts for the password itself; it never passes through an argument, a variable or a file.
cmd_sign() {
  local dir=${1:-} resign=0 apk signed count=0 key=${LATENTJAM_RELEASE_KEYSTORE:-$HOME/Documents/LJ/keys/latentjam-release-rotated.p12}
  [ -d "$dir" ] || die "sign DIR [--resign]"
  [ "${2:-}" = --resign ] && resign=1
  [ -t 0 ] || die "sign asks for the keystore password: run it in your own terminal"
  [ -f "$key" ] || die "no keystore at $key"
  # The two APKs GitHub releases carry, named as every release so far (LatentJam-v<version>-arm64.apk).
  # --resign also takes a phone test build as Gradle names it (androidApp-arm64-v8a-release.apk).
  local candidates=("$dir"/*-arm64-unsigned.apk "$dir"/*-armv7-unsigned.apk)
  [ $resign = 1 ] && candidates+=("$dir"/*-release.apk)
  for apk in "${candidates[@]}"; do
    [ -f "$apk" ] || continue
    count=$((count + 1))
    if [ $resign = 0 ] && "$(apksigner_bin)" verify "$apk" > /dev/null 2>&1; then
      die "$apk is already signed (--resign replaces a debug signature, for phone test builds only)"
    fi
    signed="${apk%-unsigned.apk}"; signed="${signed%.apk}.apk"
    [ "$signed" != "$apk" ] || signed="${apk%.apk}-signed.apk"
    "$(apksigner_bin)" sign --ks "$key" --ks-type PKCS12 --ks-key-alias release-2 \
      --v1-signing-enabled false --v2-signing-enabled true --v3-signing-enabled false --v4-signing-enabled false \
      --out "$signed" "$apk"
    cmd_verify_signed "$signed"
  done
  [ $count -gt 0 ] || die "nothing to sign in $dir (expected *-arm64-unsigned.apk / *-armv7-unsigned.apk)"
}

command=${1:-}; [ $# -gt 0 ] && shift
case "$command" in
  android) cmd_android "$@";;
  bundle) cmd_bundle "$@";;
  ios) cmd_ios "$@";;
  fdroid-prebuild) cmd_fdroid_prebuild "$@";;
  sign) cmd_sign "$@";;
  verify-signed) cmd_verify_signed "$@";;
  *) sed -n '5,14p' "$0" >&2; exit 2;;
esac
