#!/bin/sh
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
#
# Makes small tagged files with ffmpeg for tests/ffmpeg_fixtures_test.rs. ffmpeg only writes the
# containers here; the audio is two seconds of silence. Run it inside the build container, never
# play the files:
#   LJ_TAG_FIXTURES=/tmp/lj-fixtures sh crates/lj-tags/tests/make-fixtures.sh
#   LJ_TAG_FIXTURES=/tmp/lj-fixtures cargo test -p lj-tags --test ffmpeg_fixtures_test -- --ignored
set -eu

out="${LJ_TAG_FIXTURES:?set LJ_TAG_FIXTURES to the output folder}"
mkdir -p "$out"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

ff() { ffmpeg -hide_banner -loglevel error -y "$@"; }

ff -f lavfi -i anullsrc=r=44100:cl=stereo -t 2 "$work/silence.wav"
ff -f lavfi -i color=c=red:s=16x16 -frames:v 1 "$work/cover.png"

# Shared tags: Cyrillic title, Latin artist, CJK album, a multi-valued ARTISTS field.
set -- \
  -metadata title="Группа крови" \
  -metadata artist="Kino" \
  -metadata album="血液型" \
  -metadata album_artist="Кино" \
  -metadata ARTISTS="Kino;Виктор Цой" \
  -metadata genre="Rock;Post-punk" \
  -metadata date="1988-01-05" \
  -metadata originaldate="1987" \
  -metadata track="3/12" \
  -metadata disc="1/2" \
  -metadata language="rus" \
  -metadata lyrics="[00:01.00]Тёплое место
[00:02.00]Но улицы ждут"

cover_in="-i $work/cover.png"

# MP3 with ID3v2.3 and ID3v2.4, front cover attached. ffmpeg writes the lyrics as a TXXX
# frame here (it cannot write USLT), so MP3 lyrics are not covered by these files.
for version in 3 4; do
  ff -i "$work/silence.wav" $cover_in -map 0:a -map 1:v -c:a libmp3lame -b:a 64k -c:v copy \
    -id3v2_version "$version" -metadata:s:v title="Album cover" -metadata:s:v comment="Cover (front)" \
    "$@" "$out/id3v2$version.mp3"
done

# FLAC with a picture block.
ff -i "$work/silence.wav" $cover_in -map 0:a -map 1:v -c:a flac -c:v copy -disposition:v attached_pic \
  "$@" "$out/tagged.flac"

# Ogg Vorbis and Opus (no cover: ffmpeg's Ogg muxer does not store pictures).
ff -i "$work/silence.wav" -c:a libvorbis -q:a 0 "$@" "$out/tagged.ogg"
ff -i "$work/silence.wav" -c:a libopus -b:a 32k "$@" "$out/tagged.opus"

# MP4 with AAC and with ALAC, cover attached.
ff -i "$work/silence.wav" $cover_in -map 0:a -map 1:v -c:a aac -b:a 64k -c:v copy -disposition:v attached_pic \
  "$@" "$out/aac.m4a"
ff -i "$work/silence.wav" $cover_in -map 0:a -map 1:v -c:a alac -c:v copy -disposition:v attached_pic \
  "$@" "$out/alac.m4a"

ls -l "$out"
