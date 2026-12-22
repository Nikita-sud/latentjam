#!/bin/bash
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
#
# Makes the outputs of the phone's Kotlin code that the desktop's cross-check tests compare with:
# unpacks a tag of this repository into a temporary folder, copies the exporters into its test
# sources, runs them on the JVM with Gradle, and deletes the folder. Touches no checkout, downloads
# nothing (Gradle runs --offline) and plays nothing.
#
#   desktop/tools/phone-outputs/run.sh OUT [text] [foryou] [regions] [layout]     (default: all)
#
# writes into OUT:
#   text/in, text/out   TEXT_ORACLE_DIR    lj-smart text_oracle      (about 60 MB)
#   foryou              LJ_FORYOU_GOLDEN   lj-foryou kotlin_crosscheck
#   regions             LJ_REGIONS_GOLDEN  lj-smart regions_golden
#   layout              LJ_LAYOUT_GOLDEN   lj-map layout_golden      (about 190 MB)
#
#   LJ_SMART_GOLDEN=DIR   the stand libraries, only read; without it the same folder as the Rust
#                         tests use (Documents/LJ/smart-golden-2026-12-15 in the home folder)
#   LJ_PHONE_TAG=v0.9.9   the phone's code to run
#   JAVA_HOME             a JDK 21 (macOS finds one itself)
#   ANDROID_HOME          the Android SDK (macOS: ~/Library/Android/sdk)
# Needs git, python3, bash, and a Gradle cache in which that tag has been built before.
set -eu

OUT=${1:?the output folder}
shift
[ $# -gt 0 ] || set -- text foryou regions layout
HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/../../.." && pwd)
TAG=${LJ_PHONE_TAG:-v0.9.9}
STAND=${LJ_SMART_GOLDEN:-$HOME/Documents/LJ/smart-golden-2026-12-15}
[ -d "$STAND/inputs" ] || { echo "no stand libraries at $STAND (LJ_SMART_GOLDEN)" >&2; exit 1; }
if [ -z "${JAVA_HOME:-}" ] && [ -x /usr/libexec/java_home ]; then JAVA_HOME=$(/usr/libexec/java_home -v 21); fi
if [ -z "${ANDROID_HOME:-}" ] && [ -d "$HOME/Library/Android/sdk" ]; then ANDROID_HOME=$HOME/Library/Android/sdk; fi
export JAVA_HOME=${JAVA_HOME:?a JDK 21} ANDROID_HOME=${ANDROID_HOME:?the Android SDK}
mkdir -p "$OUT"
OUT=$(cd "$OUT" && pwd)

TREE=$(mktemp -d "${TMPDIR:-/tmp}/lj-phone.XXXXXX")
trap 'rm -rf "$TREE"' EXIT
git -C "$REPO" archive "$TAG" . ':(exclude)desktop' ':(exclude)website' | tar -x -C "$TREE"

SMART=core/smart/src/androidHostTest/kotlin/io/github/nikitasud/latentjam/smart
APP=composeApp/src/androidHostTest/kotlin/io/github/nikitasud/latentjam/app
smart="" app=""
export LJ_PHONE_STAND="$STAND"
for part in "$@"; do
    # An exporter writes only what it writes: what an earlier run left would pass for its output.
    rm -rf "${OUT:?}/$part"
    mkdir "$OUT/$part"
    case "$part" in
        text)
            oracle=$REPO/desktop/crates/lj-smart/tests/data/text/oracle
            mkdir "$OUT/text/in"
            python3 -I "$oracle/gen_inputs.py" "$OUT/text/in" "$STAND"
            cp "$oracle/TextPortOracle.kt" "$TREE/$SMART/"
            export TEXT_ORACLE_DIR="$OUT/text"
            smart="$smart --tests *.TextPortOracle"
            ;;
        layout)
            cp "$HERE/LayoutGoldenExport.kt" "$TREE/$SMART/cluster/"
            export LJ_LAYOUT_GOLDEN_OUT="$OUT/layout"
            smart="$smart --tests *.LayoutGoldenExport"
            ;;
        regions)
            cp "$HERE/RegionsGoldenExport.kt" "$TREE/$APP/"
            export LJ_REGIONS_GOLDEN_OUT="$OUT/regions"
            app="$app --tests *.RegionsGoldenExport"
            ;;
        foryou)
            cp "$HERE/ForYouGoldenExport.kt" "$TREE/$APP/"
            export LJ_FORYOU_GOLDEN_OUT="$OUT/foryou"
            app="$app --tests *.ForYouGoldenExport"
            ;;
        *) echo "unknown part $part" >&2; exit 1 ;;
    esac
done

cd "$TREE"
gradle() {
    bash ./gradlew --offline --no-daemon --quiet --console=plain \
        -Pkotlin.compiler.execution.strategy=in-process "$@"
}
set -f # the stars are Gradle's
# shellcheck disable=SC2086
if [ -n "$smart" ]; then gradle :core:smart:testAndroidHostTest $smart --rerun; fi
# shellcheck disable=SC2086
if [ -n "$app" ]; then gradle :composeApp:testAndroidHostTest $app --rerun; fi
set +f
for part in "$@"; do
    [ "$part" = text ] && made=$OUT/text/out || made=$OUT/$part
    [ -n "$(ls "$made" 2> /dev/null)" ] || { echo "$part: the exporter wrote nothing" >&2; exit 1; }
done
echo "the outputs of $TAG are in $OUT"
