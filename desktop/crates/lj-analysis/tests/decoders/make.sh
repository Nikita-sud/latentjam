#!/bin/sh
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
#
# Makes the files of decoders_same_everywhere.rs again: made-up sound (song.py), coded by ffmpeg
# (made with 8.0 on macOS 27.2; aac_at is Apple's encoder, so the AAC files need a Mac).
# Another version of an encoder gives other files, and those need other numbers in the test:
# there is no need to run this unless a file is to be added.
#
#   sh make.sh [folder]     (needs python3 with numpy, and ffmpeg; the default is this folder)
set -eu
here=$(cd "$(dirname "$0")" && pwd)
out=${1:-$here}
tmp=$(mktemp -d)
python3 -I "$here/song.py" "$tmp"

# in.wav out.file options...: no tags, no dates, no random numbers.
make() {
    from=$1
    to=$2
    shift 2
    ffmpeg -nostdin -v error -y -i "$from" -map_metadata -1 -fflags +bitexact \
        -flags:a +bitexact "$@" "$out/$to"
}
long=$tmp/long.wav

make "$long" mp3-128.mp3 -c:a libmp3lame -b:a 128k
make "$long" mp3-v0.mp3 -c:a libmp3lame -q:a 0
make "$long" mp3-mono-48k.mp3 -c:a libmp3lame -b:a 64k -ac 1 -ar 48000
make "$tmp/short16.wav" flac-16.flac -c:a flac
make "$tmp/short24.wav" flac-24.flac -c:a flac -sample_fmt s32 -bits_per_raw_sample 24
make "$tmp/short16.wav" alac-16.m4a -c:a alac -sample_fmt s16p
make "$tmp/short24.wav" alac-24.m4a -c:a alac -sample_fmt s32p -bits_per_raw_sample 24
make "$long" aac-lc.m4a -c:a aac_at -profile:a 1 -b:a 128k
make "$long" aac-he.m4a -c:a aac_at -profile:a 4 -b:a 64k
make "$long" aac-he-v2.m4a -c:a aac_at -profile:a 28 -b:a 32k
make "$long" opus-music.opus -c:a libopus -b:a 96k -application audio
# The speech half of Opus together with the music half, and alone.
make "$tmp/voice.wav" opus-speech.opus -c:a libopus -b:a 16k -application voip
make "$tmp/voice.wav" opus-speech-low.opus -c:a libopus -b:a 10k -application voip
make "$long" vorbis.ogg -c:a libvorbis -q:a 4
# The same packets in another container.
make "$out/aac-he.m4a" aac-he.mkv -c:a copy
