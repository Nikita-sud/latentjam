#!/bin/sh
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
#
# HE-AAC, HE-AAC v2 and LC files from Apple's encoder (afconvert, macOS only), for the corpus of
# make-fixtures.sh. DIR must hold the masters make-fixtures.sh wrote (m_*.wav, s_*.wav); the
# files are written next to them, each with NAME.master. Then copy DIR's apple* files into
# $LJ_AAC_FIXTURES and run make-fixtures.sh again: it makes their ffmpeg references.
#   sh tests/make-apple-fixtures.sh DIR
# afconvert only encodes; nothing is played.
set -eu
DIR=${1:?usage: make-apple-fixtures.sh DIR}
cd "$DIR"

enc() { # NAME MASTER ARGS...
    n=$1; src=$2; shift 2
    case $n in
        *.aac) afconvert -f adts "$@" "$src" "$n" ;;
        *) afconvert -f m4af "$@" "$src" "$n" ;;
    esac
    echo "$src" > "$n.master"
}

m=m_44100_2_4.wav
m1=m_44100_1_4.wav
# LC: CBR, VBR, mono, ADTS.
enc applelc_cbr128.m4a $m -d aac -b 128000
enc applelc_vbr.m4a $m -d aac -s 3 -q 127 -u vbrq 90
enc applelc_mono.m4a $m1 -d aac -b 64000
enc applelc_adts.aac $m -d aac -b 128000
enc applelc_48k.m4a m_48000_2_4.wav -d aac -b 160000
# HE-AAC: rates, mono, bitrates, ADTS.
for r in 32000 44100 48000; do
    enc applehe_$r.m4a m_${r}_2_4.wav -d aach -b 48000
    enc applehev2_$r.m4a m_${r}_2_4.wav -d aacp -b 32000
done
enc applehe_mono.m4a $m1 -d aach -b 32000
enc applehe_64k.m4a $m -d aach -b 64000
enc applehe_24k.m4a $m -d aach -b 24000
enc applehe_vbr.m4a $m -d aach -s 3 -u vbrq 64
enc applehe_adts.aac $m -d aach -b 48000
enc applehev2_24k.m4a $m -d aacp -b 24000
enc applehev2_adts.aac $m -d aacp -b 32000
# The signal set.
for k in sine lowsine sweep noise transients speech music silence loud; do
    enc applehe_sig_$k.m4a s_$k.wav -d aach -b 48000
    enc applehev2_sig_$k.m4a s_$k.wav -d aacp -b 32000
done
# Short.
enc applehe_short.m4a m_short_0.1.wav -d aach -b 32000
# Five minutes for the speed test.
[ -f m_44100_2_300.wav ] && enc applehev2_long.m4a m_44100_2_300.wav -d aacp -b 32000
ls apple* | grep -cv master
