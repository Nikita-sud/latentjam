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
# Needs bash, python3 and cargo. ffmpeg, flac, clang++, a libvorbis with its headers (or
# vorbis-tools), and Docker with the image of tools/infer-golden are used when they are there;
# without one its tests are named as skipped.
#
#   LJ_FREE_GB=38        stops at once when less disk space than this is free
#   LJ_OPUS_REF=DIR      a built libopus 1.3.1 (crates/lj-codec-opus/README.md): adds the
#                        bit-for-bit comparison with it
#   LJ_OPUS_VECTORS, TEXT_ORACLE_DIR, LJ_REGIONS_GOLDEN, LJ_LAYOUT_GOLDEN, LJ_FORYOU_GOLDEN,
#   ARTIST_PACK_PARITY, ARTIST_ADAPTER_PARITY
#                        folders this script cannot make (outputs of the phone's code and of
#                        Python tools, official vectors): their tests run when the variable is set
#   CARGO_TARGET_DIR, CARGO_BUILD_JOBS   as for cargo
#
# The last line is "run N / skipped N / failed N"; the exit code is 1 when anything failed.
# The ALAC, AAC and MP3 decoders' own file tests are not here.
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
mkdir "$W/bin" "$W/log" "$W/ok" "$W/tag-out" "$W/songs"
failed=0

have() { command -v "$1" > /dev/null; }

# A stat that knows -c %s, for the scripts written for Linux.
if ! stat -c %s "$0" > /dev/null 2>&1; then
    # shellcheck disable=SC2016
    printf '#!/bin/sh\n[ "$1 $2" = "-c %%s" ] && [ -f "$3" ] && echo $(($(wc -c < "$3")))\n' > "$W/bin/stat"
    chmod +x "$W/bin/stat"
    PATH="$W/bin:$PATH"
fi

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

echo "== making the files in $W"
if have ffmpeg && have ffprobe; then
    make opus env LJ_OPUS_FIXTURES="$W/opus" bash crates/lj-codec-opus/tests/make-fixtures.sh
    make mp4 env LJ_ALAC_FIXTURES="$W/mp4" sh crates/lj-codec-alac/tests/make-fixtures.sh
    make tags env LJ_TAG_FIXTURES="$W/tags" sh crates/lj-tags/tests/make-fixtures.sh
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
if have clang++; then
    make dsp sh crates/lj-dsp/tests/ref/build.sh "$W/dsp" clang
    make map map_program
else
    echo "no clang++: the C++ reference programs are not built"
fi
if have docker && docker image inspect ljgold-rig:1 > /dev/null 2>&1; then
    make infer infer_files
else
    echo "no Docker image ljgold-rig:1 (tools/infer-golden): the tensors of lj-infer are not made"
fi
wait
for name in $wanted; do
    [ -e "$W/ok/$name" ] || failed=$((failed + 1))
done
made() { [ -e "$W/ok/$1" ]; }

# A small music folder of every format for the tests that take one.
if made tags && made opus && made mp4; then
    cp "$W"/tags/* "$W/opus/br_music_128k.opus" "$W/mp4/aac_44_2.m4a" "$W/mp4/music_44_2_16_cl2.m4a" "$W/songs/"
    if made vorbis; then cp "$W/vorbis/oe_music_q5.ogg" "$W/songs/"; fi
    if made codecs; then cp "$W/codecs/flac_picture.flac" "$W/songs/"; fi
    ffmpeg -hide_banner -loglevel error -y -i "$W/mp4/music_44_2_16_cl2.m4a" -c:a libmp3lame \
        -write_id3v1 1 -metadata title=Old "$W/songs/id3v1.mp3" && : > "$W/ok/songs"
fi

CRATES="lj-analysis lj-codec-opus lj-codec-vorbis lj-codecs lj-dsp lj-foryou lj-infer lj-map lj-mp4 lj-smart lj-tags"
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

if made codecs; then LJ_CODEC_FIXTURES="$W/codecs" run lj-codecs fixtures; fi
if made vorbis; then LJ_VORBIS_FIXTURES="$W/vorbis" run lj-codec-vorbis fixtures; fi
if made opus; then
    if [ -n "${LJ_OPUS_REF:-}" ]; then
        LJ_OPUS_FIXTURES="$W/opus" run lj-codec-opus fixtures
    else
        LJ_OPUS_FIXTURES="$W/opus" run lj-codec-opus fixtures --skip matches_reference_decoder_bit_for_bit
    fi
fi
if made mp4; then LJ_ALAC_FIXTURES="$W/mp4" run lj-mp4 fixtures; fi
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
# Folders only the caller can have.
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
