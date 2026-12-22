#!/bin/bash
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
#
# Runs the tests that are ignored because they need outside files: makes the files with the
# crates' own scripts in a temporary folder, builds the C++ reference programs from this
# repository, runs every ignored test that can run on this machine, and deletes the folder.
# Downloads nothing and plays nothing.
#
#   desktop/tools/outside-file-tests.sh
#
# Needs bash, python3 and cargo. ffmpeg, flac, lame, mpg123, clang++, a libvorbis with its headers
# (or vorbis-tools), afconvert (macOS: the HE-AAC files), and Docker with the image of
# tools/infer-golden are used when they are there; without one its tests are named as skipped.
# The phone's AAC decoder and its test files come from this repository's tag v0.9.9.
#
#   LJ_FREE_GB=38        stops at once when less disk space than this is free
#   LJ_PHONE_OUTPUTS=1   also makes the outputs of the phone's Kotlin code (tools/phone-outputs/
#                        run.sh: the tag built with Gradle, offline, and the stand libraries; a
#                        few minutes) and runs the tests that compare with them
#   TEXT_ORACLE_DIR, LJ_REGIONS_GOLDEN, LJ_LAYOUT_GOLDEN, LJ_FORYOU_GOLDEN
#                        such outputs made before, used instead
#   LJ_OPUS_REF=DIR      a libopus 1.3.1 built by crates/lj-codec-opus/tests/ref/build.sh: adds
#                        the bit-for-bit comparisons with it (whole files, SILK and CELT layers)
#   LJ_OPUS_VECTORS=DIR[:DIR]   the official test vectors (crates/lj-codec-opus/README.md)
#   ARTIST_PACK_PARITY, ARTIST_ADAPTER_PARITY
#                        folders of the asset builders, used instead of the invented ones that
#                        tools/phone-outputs/artist_parity.py makes (it needs numpy)
#   CARGO_TARGET_DIR, CARGO_BUILD_JOBS   as for cargo
#
# The last line is "run N / skipped N / failed N"; the exit code is 1 when anything failed.
set -u

cd "$(dirname "$0")/.." || exit 1
MIN=${LJ_FREE_GB:-38}
free_gb() { df -Pk "$1" | awk 'NR == 2 { print int($4 / 1048576) }'; }
for place in "${TMPDIR:-/tmp}" .; do
    if [ "$(free_gb "$place")" -lt "$MIN" ]; then
        echo "only $(free_gb "$place") GB free at $place, $MIN GB wanted (LJ_FREE_GB)" >&2
        exit 1
    fi
done

W=$(mktemp -d "${TMPDIR:-/tmp}/lj-outside.XXXXXX") || exit 1
trap 'rm -rf "$W"' EXIT
mkdir "$W/tmp" "$W/log" "$W/ok" "$W/tag-out" "$W/songs"
failed=0
export TMPDIR="$W/tmp" # what a test leaves goes with the folder
export CARGO_NET_OFFLINE=true # also for the cargo the MP3 script runs

have() { command -v "$1" > /dev/null; }

# make NAME COMMAND...: makes one set of files in the background; $W/ok/NAME says it worked.
make() {
    name=$1
    shift
    (
        if "$@" > "$W/log/$name" 2>&1; then
            : > "$W/ok/$name"
        else
            echo "FAILED to make the files of $name:"
            tail -20 "$W/log/$name"
        fi
    ) &
    wanted="$wanted $name"
}
wanted=""

infer_files() {
    REUSE_IMAGE=1 bash tools/infer-golden/run.sh "$W/infer"
}
map_program() {
    # Its second program needs GNU's C++ library, which macOS does not have; the first is enough.
    sh crates/lj-map/tests/ref/build.sh "$W/map"
    [ -x "$W/map/ljmap_ref" ]
}

aac_files() {
    export LJ_AAC_FIXTURES="$W/aac"
    sh crates/lj-codec-aac/tests/make-fixtures.sh || return 1
    if have afconvert; then
        # Apple's encoder takes the masters of the first run; the second makes the references.
        sh crates/lj-codec-aac/tests/make-apple-fixtures.sh "$W/aac" &&
            sh crates/lj-codec-aac/tests/make-fixtures.sh > /dev/null
    else
        echo "no afconvert: the HE-AAC files are left out"
    fi
}
phone_aac() {
    mkdir "$W/phone" &&
        git -C .. archive v0.9.9 core/audio-dsp/src/main/cpp core/playback/src/androidHostTest/resources/aac |
        tar -x -C "$W/phone" && [ -f "$W/phone/core/audio-dsp/src/main/cpp/aac/lj_aac.cpp" ]
}
aac_program() {
    AAC_SRC="$W/phone/core/audio-dsp/src/main/cpp" OUT="$W/aac-ref" sh crates/lj-codec-aac/tests/ref/build.sh
}
apple_alac() {
    APPLE_ALAC_SRC=../core/audio-dsp/src/main/cpp/vendor/alac OUT="$W/alac_ref" \
        sh crates/lj-codec-alac/tests/apple-ref/build.sh
}

echo "== making the files in $W"
if have ffmpeg && have ffprobe; then
    make opus env LJ_OPUS_FIXTURES="$W/opus" bash crates/lj-codec-opus/tests/make-fixtures.sh
    make mp4 env LJ_ALAC_FIXTURES="$W/mp4" sh crates/lj-codec-alac/tests/make-fixtures.sh
    make tags env LJ_TAG_FIXTURES="$W/tags" sh crates/lj-tags/tests/make-fixtures.sh
    make aac aac_files
    if have lame && have mpg123; then
        make mp3 env LJ_MP3_FIXTURES="$W/mp3" sh crates/lj-codec-mp3/tests/make-fixtures.sh
    else
        echo "no lame or no mpg123: the files of lj-codec-mp3 are not made"
    fi
    if have flac; then
        make codecs env LJ_CODEC_FIXTURES="$W/codecs" sh crates/lj-codecs/tests/make-fixtures.sh
    else
        echo "no flac program: the files of lj-codecs are not made"
    fi
    if { have oggenc && have oggdec; } || { have pkg-config && pkg-config --exists vorbisenc vorbisfile; }; then
        make vorbis env LJ_VORBIS_FIXTURES="$W/vorbis" sh crates/lj-codec-vorbis/tests/make-fixtures.sh
    else
        echo "no vorbis-tools and no libvorbis headers: the files of lj-codec-vorbis are not made"
    fi
else
    echo "no ffmpeg: no sound files are made"
fi
if phone_aac 2> "$W/log/phone"; then
    : > "$W/ok/phone"
else
    echo "no tag v0.9.9 in this clone: the phone's AAC decoder and its files are left out"
fi
if have clang++; then
    if [ -e "$W/ok/phone" ]; then make aac-ref aac_program; fi
    make alac-ref apple_alac
    make dsp sh crates/lj-dsp/tests/ref/build.sh "$W/dsp" clang
    make map map_program
else
    echo "no clang++: the C++ reference programs are not built"
fi
# (`docker image inspect` can miss by name an image that runs.)
if have docker && [ -n "$(docker images -q ljgold-rig:1 2> /dev/null)" ]; then
    make infer infer_files
else
    echo "no Docker image ljgold-rig:1 (tools/infer-golden): the tensors of lj-infer are not made"
fi
if [ -n "${LJ_PHONE_OUTPUTS:-}" ]; then
    parts=""
    [ -n "${TEXT_ORACLE_DIR:-}" ] || parts="$parts text"
    [ -n "${LJ_FORYOU_GOLDEN:-}" ] || parts="$parts foryou"
    [ -n "${LJ_REGIONS_GOLDEN:-}" ] || parts="$parts regions"
    [ -n "${LJ_LAYOUT_GOLDEN:-}" ] || parts="$parts layout"
    # shellcheck disable=SC2086
    if [ -n "$parts" ]; then make phone-out bash tools/phone-outputs/run.sh "$W/phone-out" $parts; fi
fi
if python3 -c 'import numpy' 2> /dev/null; then
    make artists env PYTHONDONTWRITEBYTECODE=1 python3 tools/phone-outputs/artist_parity.py "$W/artists"
else
    echo "no numpy: the invented artist pack and adapter are not made"
fi
wait
for name in $wanted; do
    [ -e "$W/ok/$name" ] || failed=$((failed + 1))
done
grep -h ' left out$' "$W"/log/* | sort -u
made() { [ -e "$W/ok/$1" ]; }

# A small music folder of every format for the tests that take one.
if made tags && made opus && made mp4; then
    cp "$W"/tags/* "$W/opus/br_music_128k.opus" "$W/mp4/aac_44_2.m4a" "$W/mp4/music_44_2_16_cl2.m4a" "$W/songs/"
    if made vorbis; then cp "$W/vorbis/oe_music_q5.ogg" "$W/songs/"; fi
    if made codecs; then cp "$W/codecs/flac_picture.flac" "$W/songs/"; fi
    ffmpeg -hide_banner -loglevel error -y -i "$W/mp4/music_44_2_16_cl2.m4a" -c:a libmp3lame \
        -write_id3v1 1 -metadata title=Old "$W/songs/id3v1.mp3" && : > "$W/ok/songs"
fi

CRATES="lj-analysis lj-codec-aac lj-codec-alac lj-codec-mp3 lj-codec-opus lj-codec-vorbis lj-codecs lj-dsp lj-foryou lj-infer lj-map lj-mp4 lj-smart lj-tags"
packages=""
for crate in $CRATES; do packages="$packages -p $crate"; done
echo "== building the tests"
# shellcheck disable=SC2086
if ! cargo test --release --offline --locked --no-run $packages > "$W/log/build" 2>&1; then
    tail -60 "$W/log/build"
    echo "run 0 / skipped 0 / failed 1 (the tests do not build)"
    exit 1
fi

# run CRATE TARGET [test arguments]: the ignored tests of one test program, in release.
: > "$W/results"
run() {
    crate=$1 target=$2
    shift 2
    echo "== $crate $target"
    if [ "$target" = lib ]; then target=--lib; else target="--test=$target"; fi
    cargo test --release --offline --locked -p "$crate" "$target" -- --ignored "$@" > "$W/log/run" 2>&1
    code=$?
    grep -E '^test .* \.\.\. (ok|FAILED)$|^test result' "$W/log/run"
    # "CRATE NAME ok|FAILED", the name without its modules.
    sed -n -E "s/^test ([^ ]*::)?([^ ]+) \.\.\. (ok|FAILED)$/$crate \2 \3/p" "$W/log/run" >> "$W/results"
    if [ "$code" -ne 0 ]; then
        sed -n '/^failures:/,$p' "$W/log/run" | head -200
        # A program that died names no failed test.
        grep -q '\.\.\. FAILED$' "$W/log/run" || { tail -20 "$W/log/run"; failed=$((failed + 1)); }
    fi
}

# The SILK and CELT layers against the reference's: run-traces.sh runs the two tests once for each
# of its ten settings; each counts once, and is ok when it was ok all ten times.
opus_traces() {
    echo "== lj-codec-opus traces"
    set --
    for bits in "$W"/opus/*.opus.bit; do
        case "$bits" in */speed_*) ;; *) set -- "$@" "$bits" ;; esac
    done
    CRATE="$PWD/crates/lj-codec-opus" bash crates/lj-codec-opus/tests/run-traces.sh "$W/traces" "$@" > "$W/log/traces" 2>&1
    for layer in silk celt; do
        times=$(grep -c "^test $layer::tests::matches_reference_traces \.\.\. ok$" "$W/log/traces")
        if [ "$times" -eq 10 ]; then verdict=ok; else verdict=FAILED; fi
        echo "test $layer::tests::matches_reference_traces ... $verdict ($times of 10 settings)"
        echo "lj-codec-opus matches_reference_traces $verdict" >> "$W/results"
    done
    if ! grep -q 'traces: .* 0 runs differ' "$W/log/traces" || grep -q FAILED "$W/log/traces"; then tail -60 "$W/log/traces"; fi
}

if made codecs; then LJ_CODEC_FIXTURES="$W/codecs" run lj-codecs fixtures; fi
if made vorbis; then LJ_VORBIS_FIXTURES="$W/vorbis" run lj-codec-vorbis fixtures; fi
if made opus; then
    if [ -n "${LJ_OPUS_REF:-}" ]; then
        LJ_OPUS_FIXTURES="$W/opus" run lj-codec-opus fixtures
        opus_traces
    else
        LJ_OPUS_FIXTURES="$W/opus" run lj-codec-opus fixtures --skip matches_reference_decoder_bit_for_bit
    fi
fi
if made mp4; then
    LJ_ALAC_FIXTURES="$W/mp4" run lj-mp4 fixtures
    LJ_ALAC_FIXTURES="$W/mp4" run lj-codec-alac fixtures
fi
if made alac-ref; then LJ_ALAC_APPLE_REF="$W/alac_ref" run lj-codec-alac lib apple_reference_agrees; fi
if made mp3; then
    LJ_MP3_FIXTURES="$W/mp3" run lj-codec-mp3 fixtures
    # The one that writes streams for make-fixtures.sh, which has run it already: here it counts.
    mkdir "$W/mp3-streams"
    LJ_MP3_GEN_OUT="$W/mp3-streams" run lj-codec-mp3 lib write_generated_streams
fi
if made aac; then
    LJ_AAC_FIXTURES="$W/aac" run lj-codec-aac fixtures --skip cpp_decoder --skip phone_tests_golden \
        --skip a_stream_that_does_not_name --skip a_damaged_packet_is_a_frame
    LJ_AAC_FIXTURES="$W/aac" run lj-codec-aac lib
    if made aac-ref; then
        LJ_AAC_FIXTURES="$W/aac" LJ_AAC_REF="$W/aac-ref/lj_aac_ref_clang" LJ_AAC_TOOL="$W/aac-ref/lj_aac_tool_clang" \
            run lj-codec-aac fixtures cpp_decoder
    fi
fi
if made phone; then
    LJ_AAC_GOLDEN="$W/phone/core/playback/src/androidHostTest/resources/aac" run lj-codec-aac fixtures \
        phone_tests_golden a_stream_that_does_not_name a_damaged_packet_is_a_frame
fi
if made tags; then LJ_TAG_FIXTURES="$W/tags" run lj-tags ffmpeg_fixtures_test; fi
if made songs; then
    ID3_REAL_FILES="$W/songs" run lj-tags id3_real_file_test
    TAG_REAL_FILES="$W/songs" run lj-tags tag_codec_real_file_test
    TAG_REAL_FILES="$W/songs" TAG_REAL_FILES_OUT="$W/tag-out" run lj-tags durable_write_real_file_test
    LJ_TRACK_WINDOW_FOLDERS="$W/songs" run lj-analysis lib track_windows_over_the_folders
fi
if made dsp; then LJ_DSP_REF="$W/dsp/lj_dsp_ref" run lj-dsp reference; fi
if made map; then LJMAP_REF="$W/map/ljmap_ref" run lj-map reference; fi
if made infer; then LJ_INFER_GOLDEN="$W/infer" run lj-infer golden --test-threads 1; fi
run lj-smart kt_strictmath_log
# The phone's outputs and the artist folders: the caller's, or the ones made above.
if made phone-out; then
    : "${TEXT_ORACLE_DIR:=$W/phone-out/text}" "${LJ_REGIONS_GOLDEN:=$W/phone-out/regions}"
    : "${LJ_LAYOUT_GOLDEN:=$W/phone-out/layout}" "${LJ_FORYOU_GOLDEN:=$W/phone-out/foryou}"
    export TEXT_ORACLE_DIR LJ_REGIONS_GOLDEN LJ_LAYOUT_GOLDEN LJ_FORYOU_GOLDEN
fi
if made artists; then
    : "${ARTIST_PACK_PARITY:=$W/artists/pack}" "${ARTIST_ADAPTER_PARITY:=$W/artists/adapter}"
    export ARTIST_PACK_PARITY ARTIST_ADAPTER_PARITY
fi
if [ -n "${LJ_OPUS_VECTORS:-}" ]; then run lj-codec-opus vectors; fi
if [ -n "${TEXT_ORACLE_DIR:-}" ]; then run lj-smart text_oracle; fi
if [ -n "${LJ_REGIONS_GOLDEN:-}" ]; then run lj-smart regions_golden; fi
if [ -n "${LJ_LAYOUT_GOLDEN:-}" ]; then run lj-map layout_golden; fi
if [ -n "${LJ_FORYOU_GOLDEN:-}" ]; then run lj-foryou kotlin_crosscheck; fi
if [ -n "${ARTIST_PACK_PARITY:-}" ]; then
    run lj-smart text_artist_knowledge_pack_parity reader_decodes_what_the_python_builder_wrote
fi
if [ -n "${ARTIST_ADAPTER_PARITY:-}" ]; then
    run lj-smart text_artist_knowledge_pack_parity adapter_matches_the_exporters_forward_pass
fi

# What stayed out: every ignored test in the sources of these crates that has no result above.
# shellcheck disable=SC2086
python3 -I - "$W/results" $CRATES > "$W/skipped" << 'EOF'
import collections, pathlib, re, sys

done = collections.Counter(tuple(line.split()[:2]) for line in open(sys.argv[1]))
mark = re.compile(
    r'#\[ignore(?:\s*=\s*"([^"]*)")?\](?:\s*(?:#\[[^\]]*\]|//[^\n]*))*\s*fn\s+(\w+)'
)
for crate in sys.argv[2:]:
    for path in sorted(pathlib.Path("crates", crate).rglob("*.rs")):
        for reason, name in mark.findall(path.read_text(encoding="utf-8")):
            if done[crate, name]:
                done[crate, name] -= 1
            else:
                print(f"  {crate} {name}: {reason or 'no reason given'}")
EOF
if [ -s "$W/skipped" ]; then
    echo "== skipped"
    cat "$W/skipped"
fi
ran=$(($(wc -l < "$W/results")))
skipped=$(($(wc -l < "$W/skipped")))
failed=$((failed + $(grep -c ' FAILED$' "$W/results")))
echo "run $ran / skipped $skipped / failed $failed"
[ "$failed" -eq 0 ]
