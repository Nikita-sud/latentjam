#!/usr/bin/env bash
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
#
# Test music for the player check, written next to the tones of make-test-music.sh (run that one
# first, with DURATION=4 for short tones):
#   - gapless pairs: one continuous sine cut in two at a sample that is no codec's frame boundary
#     (110431 of 44.1 kHz, 2.504 s), each half encoded on its own, one pitch per format
#     (FLAC 600, MP3 700, AAC 800, Vorbis 900, Opus 1100, ALAC 1200 Hz): played one after the
#     other, the sine must run on through the cut;
#   - a seek file: 20 s that step up 50 Hz each second (300 Hz in second 0, 1250 Hz in second 19),
#     so the pitch heard says where in the file playback is.
# Usage: make-gapless-music.sh [folder]   (default ~/Music)
set -euo pipefail
out="${1:-$HOME/Music}"
mkdir -p "$out"
cut=110431
pair() { # number freq ext title [codec args...]
    local n=$1 freq=$2 ext=$3 title=$4; shift 4
    local src="sine=frequency=$freq:duration=5:sample_rate=44100"
    ffmpeg -loglevel error -y -f lavfi -i "$src" -af "atrim=end_sample=$cut" \
        -metadata title="$title A" -metadata album="Gapless $title" -metadata track=1 \
        -metadata artist="Gapless" "$@" "$out/$n a $title $freq.$ext"
    ffmpeg -loglevel error -y -f lavfi -i "$src" -af "atrim=start_sample=$cut,asetpts=PTS-STARTPTS" \
        -metadata title="$title B" -metadata album="Gapless $title" -metadata track=2 \
        -metadata artist="Gapless" "$@" "$out/$n b $title $freq.$ext"
}
pair 08 600 flac FLAC -c:a flac
pair 09 700 mp3 MP3 -c:a libmp3lame -b:a 192k
pair 10 800 m4a AAC -c:a aac -b:a 160k
pair 11 900 ogg Vorbis -c:a libvorbis -q:a 4
pair 12 1100 opus Opus -c:a libopus -b:a 96k
pair 13 1200 m4a ALAC -c:a alac
ffmpeg -loglevel error -y -f lavfi \
    -i "aevalsrc=0.125*sin(2*PI*(300+50*floor(t))*t):s=44100:d=20" \
    -metadata title="Seek steps" -metadata artist="Test Artist" -c:a flac "$out/14 seek steps.flac"
ls -l "$out"
