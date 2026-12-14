#!/usr/bin/env bash
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
#
# Test tones for the Linux check: one 20-second sine (DURATION seconds when set) per format, each at its own pitch so a
# recording of the null sink shows which file played. ffmpeg is used here only as an outside tool.
# Usage: make-test-music.sh [folder]   (default ~/Music)
set -euo pipefail
out="${1:-$HOME/Music}"
mkdir -p "$out"
tone() { # file freq title artist album [codec args...]
    local file=$1 freq=$2 title=$3 artist=$4 album=$5; shift 5
    ffmpeg -loglevel error -y -f lavfi -i "sine=frequency=$freq:duration=${DURATION:-20}:sample_rate=44100" \
        -metadata title="$title" -metadata artist="$artist" -metadata album="$album" "$@" "$out/$file"
}
tone "01 mp3 660.mp3"   660 "Группа крови (660 Hz)" "Кино"       "Тесты"      -c:a libmp3lame -b:a 192k
tone "02 flac 440.flac" 440 "テスト曲 440 Hz"         "坂本 テスト" "CJK album" -c:a flac
tone "03 aac 330.m4a"   330 "AAC-LC 330 Hz"          "Test Artist" "Formats"  -c:a aac -b:a 160k
tone "04 vorbis 550.ogg" 550 "Vorbis 550 Hz"         "Test Artist" "Formats"  -c:a libvorbis -q:a 4
tone "05 opus 880.opus" 880 "Opus 880 Hz"            "Test Artist" "Formats"  -c:a libopus -b:a 96k
tone "06 wav 770.wav"   770 "WAV 770 Hz"             "Test Artist" "Formats"  -c:a pcm_s16le
tone "07 alac 990.m4a"  990 "ALAC 990 Hz"            "Test Artist" "Formats"  -c:a alac
ls -l "$out"
