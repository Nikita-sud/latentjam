#!/bin/bash
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
# Exercise real encoded streams without shipping recordings or relying on network access.
set -euo pipefail
cd "$(dirname "$0")"
export LJ_SIGNALS
LJ_SIGNALS=$(mktemp -d)
trap 'rm -f "$LJ_SIGNALS"/{long.mp3,bare.mp3,stereo.mp3,vbr.mp3,mono.mp3,low.mp3,aac.m4a,pns.m4a,short.m4a,stream.aac,track.flac,track.wav,track.ogg,track.opus,alac.m4a}; rmdir "$LJ_SIGNALS"' EXIT
ffmpeg -loglevel error -nostdin -f lavfi -i 'anoisesrc=color=pink:r=48000:d=32:seed=9235' \
    -ac 2 -ar 44100 -b:a 160k "$LJ_SIGNALS/stereo.mp3" \
    -ac 2 -ar 48000 -q:a 3 "$LJ_SIGNALS/vbr.mp3" \
    -ac 1 -ar 32000 -b:a 96k "$LJ_SIGNALS/mono.mp3" \
    -ac 1 -ar 22050 -q:a 5 "$LJ_SIGNALS/low.mp3" \
    -ac 2 -ar 44100 -b:a 160k "$LJ_SIGNALS/aac.m4a" \
    -af 'volume=if(lt(mod(t\,1)\,0.25)\,0\,1):eval=frame' -ac 2 -ar 44100 -b:a 64k -aac_pns 1 "$LJ_SIGNALS/pns.m4a" \
    -ac 2 -ar 44100 -c:a flac "$LJ_SIGNALS/track.flac" \
    -ac 2 -ar 44100 -c:a pcm_s24le "$LJ_SIGNALS/track.wav" \
    -ac 2 -ar 44100 -c:a libvorbis "$LJ_SIGNALS/track.ogg" \
    -ac 2 -ar 48000 -c:a libopus "$LJ_SIGNALS/track.opus" \
    -ac 2 -ar 44100 -c:a alac "$LJ_SIGNALS/alac.m4a" \
    -t 3 -ac 2 -ar 44100 -b:a 160k "$LJ_SIGNALS/short.m4a" \
    -ac 1 -ar 44100 -f adts "$LJ_SIGNALS/stream.aac"
# Just under the size limit for MP3.
ffmpeg -loglevel error -nostdin -f lavfi -i 'anoisesrc=color=pink:r=44100:d=930:seed=11' -ac 2 -b:a 320k "$LJ_SIGNALS/long.mp3"
ffmpeg -loglevel error -nostdin -i "$LJ_SIGNALS/long.mp3" -c copy -write_xing 0 "$LJ_SIGNALS/bare.mp3"
cargo test --locked --offline --release --config profile.release.strip=false -- --include-ignored
