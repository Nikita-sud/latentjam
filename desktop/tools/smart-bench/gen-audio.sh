#!/bin/sh
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
#
# Writes a synthetic library for the analysis measurements into $1 (never a listener's files):
# per format 27 tracks (4 of 30 s, 16 of 210 s, 6 of 360 s, 1 of 900 s), 9 formats, 243 files.
# Each track is a music-like signal of its own: a three-note chord with vibrato and a slow
# tremolo, a pulse every half second and pink noise, the notes set by the track's number, so no
# two files are equal. ffmpeg (with libmp3lame, libvorbis, libopus) is used as an encoder only.
#
#   sh tools/smart-bench/gen-audio.sh /tmp/lj-bench-audio [per-format-scale]
#
# The optional scale (default 1) multiplies the track counts (0 keeps one of each length).
set -eu
OUT=${1:?the output folder}
SCALE=${2:-1}
mkdir -p "$OUT"
FF="ffmpeg -hide_banner -loglevel error -y -nostdin"

lengths() {
    if [ "$SCALE" = 0 ]; then
        echo 30 210 360 900
        return
    fi
    i=0
    while [ $i -lt $((4 * SCALE)) ]; do echo 30; i=$((i + 1)); done
    i=0
    while [ $i -lt $((16 * SCALE)) ]; do echo 210; i=$((i + 1)); done
    i=0
    while [ $i -lt $((6 * SCALE)) ]; do echo 360; i=$((i + 1)); done
    echo 900
}

# One master per track: 44.1 kHz stereo float WAV (48 kHz for the 24-bit and Opus sets).
master() { # N SECONDS RATE OUT
    n=$1; d=$2; r=$3; o=$4
    f1=$(awk "BEGIN{print 110 * 2^(($n % 24)/12)}")
    f2=$(awk "BEGIN{print $f1 * 1.2599}")
    f3=$(awk "BEGIN{print $f1 * 1.4983}")
    $FF -f lavfi -i "aevalsrc=exprs='0.18*sin(2*PI*$f1*t+3*sin(2*PI*5*t)/5)*(0.7+0.3*sin(2*PI*0.25*t))+0.12*sin(2*PI*$f2*t)+0.10*sin(2*PI*$f3*t)+0.25*exp(-40*mod(t,0.5))*sin(2*PI*60*t)|0.16*sin(2*PI*$f1*1.003*t)*(0.7+0.3*cos(2*PI*0.25*t))+0.13*sin(2*PI*$f2*t+1)+0.10*sin(2*PI*$f3*t+2)+0.25*exp(-40*mod(t+0.01,0.5))*sin(2*PI*60*t)':s=$r:d=$d" \
        -f lavfi -i "anoisesrc=c=pink:a=0.05:r=$r:d=$d:seed=$n" \
        -filter_complex "[1]aformat=channel_layouts=stereo[n];[0][n]amix=inputs=2:normalize=0" \
        -c:a pcm_f32le "$o"
}

n=0
for d in $(lengths); do
    n=$((n + 1))
    id=$(printf '%03d-%ds' $n $d)
    m44="$OUT/.m44.wav"; m48="$OUT/.m48.wav"
    master $n $d 44100 "$m44"
    master $n $d 48000 "$m48"
    $FF -i "$m44" -c:a pcm_s16le "$OUT/wav16-$id.wav"
    $FF -i "$m44" -c:a flac -sample_fmt s16 "$OUT/flac16-$id.flac"
    $FF -i "$m48" -c:a flac -sample_fmt s32 -bits_per_raw_sample 24 "$OUT/flac24-$id.flac"
    $FF -i "$m44" -c:a libmp3lame -b:a 320k "$OUT/mp3cbr-$id.mp3"
    $FF -i "$m44" -c:a libmp3lame -q:a 2 "$OUT/mp3vbr-$id.mp3"
    $FF -i "$m44" -c:a aac -b:a 256k "$OUT/aac-$id.m4a"
    $FF -i "$m44" -c:a libvorbis -q:a 6 "$OUT/vorbis-$id.ogg"
    $FF -i "$m48" -c:a libopus -b:a 160k "$OUT/opus-$id.opus"
    $FF -i "$m44" -c:a alac -sample_fmt s16p "$OUT/alac-$id.m4a"
    rm -f "$m44" "$m48"
done
ls "$OUT" | wc -l
du -sh "$OUT"
