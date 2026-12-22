#!/bin/sh
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
#
# Generates the test corpus for lj-codec-mp3 into $LJ_MP3_FIXTURES. Encoders and reference
# decoders are used only as external programs: lame, twolame, ffmpeg (libmp3lame, mp2) and
# mpg123. Install the missing ones in the linux-check container as root:
#   apt-get install -y lame twolame mpg123
# Without twolame (a Mac has none) its Layer II files are left out and named; those of ffmpeg stay.
# Run as the normal user from the workspace (desktop/):
#   LJ_MP3_FIXTURES=/tmp/ljmp3 sh crates/lj-codec-mp3/tests/make-fixtures.sh
#
# For every stream NAME (.mp3 / .mp2 / .mp1, or .wav for MPEG in RIFF) the references are:
#   NAME.mpg123.f32    `mpg123 --no-gapless -e f32 -s`: every decoded sample of every audio
#                      frame (the Xing/Info frame is not audio), interleaved float, little-endian
#   NAME.ffmpeg.f32    `ffmpeg -flags2 +skip_manual -c:a mp3float|mp2float|mp1float`: the same
#                      raw timeline (skip_manual stops ffmpeg from trimming the LAME delay);
#                      missing for free-format streams and the junk-prefixed one (see refs())
#   NAME.mpg123gl.f32  `mpg123 -e f32 -s` with its default gapless trimming, for streams with a
#                      LAME tag
#   NAME.master        the name of the WAV the encoder was given (gapless tests compare length
#                      and content with it)
# Layer I has no encoder among these tools; Layer I streams (and Layer III streams that
# exercise what no encoder writes: intensity stereo, mixed blocks, every Huffman table) are
# written by the crate's own test generator (src/testgen.rs) and decoded by the same two
# references.
set -eu

OUT=${LJ_MP3_FIXTURES:?set LJ_MP3_FIXTURES to the output directory}
HERE=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$OUT"
cd "$OUT"
FF="ffmpeg -hide_banner -loglevel error -y"
D=6   # seconds per master

# The test signal, 6 s: silence, a music-like chord with vibrato, a sweep and noise, castanet
# clicks (short blocks), a full-scale square plus sine, loud white noise, a 20 Hz - 20 kHz
# sweep, silence. Channel 1 differs from channel 0 so stereo coding has work to do.
sig() { # CHANNEL(0|1)
    f=$(awk "BEGIN{print 1 + $1 * 0.26}")
    r=$1
    echo "if(lt(t,0.25),0,if(lt(t,2.75),0.25*sin(2*PI*220*$f*t+3*sin(2*PI*5*t))+0.15*sin(2*PI*277.2*t)+0.12*sin(2*PI*329.6*$f*t)+0.06*sin(2*PI*(200+800*t)*t)+0.05*(random($r)-0.5),if(lt(t,3.75),0.9*exp(-400*mod(t,0.125))*sin(2*PI*3000*$f*t)+0.5*exp(-900*mod(t+0.06,0.125))*sin(2*PI*7000*t),if(lt(t,4.25),0.5*if(lt(mod(t*441,1),0.5),1,-1)+0.5*sin(2*PI*100*$f*t),if(lt(t,5.0),0.8*(2*random($r)-1),if(lt(t,5.75),0.7*sin(2*PI*(20*(t-5)+13320*(t-5)*(t-5))),0))))))"
}

master() { # RATE CHANNELS -> m_RATE_CH.wav
    m=m_$1_$2.wav
    if [ ! -f "$m" ]; then
        if [ "$2" = 1 ]; then e="$(sig 0)"; else e="$(sig 0)|$(sig 1)"; fi
        $FF -f lavfi -i "aevalsrc='$e':s=$1:d=$D" -c:a pcm_s16le -map_metadata -1 \
            -fflags +bitexact -flags:a +bitexact "$m"
    fi
    echo "$m"
}

refs() { # NAME DECODER(mp3float|mp2float|mp1float)
    case $1 in
        # Generated streams named *_ff: mpg123 1.32 decodes them differently from ffmpeg and
        # this crate (see the notes after the generator step); ffmpeg alone is the reference.
        gen_*_ff.*) ;;
        *) mpg123 -q --no-gapless -e f32 -s "$1" > "$1.mpg123.f32" ;;
    esac
    case $1 in
        # ffmpeg 6.1 fails on free-format streams (or, for MPEG-2, stops after 384 samples).
        *free*) return ;;
        # With junk before the first frame ffmpeg does not see the Info frame and plays it as
        # one frame of silence (checked: its output equals mpg123's delayed by 1152 samples).
        *junk*) return ;;
    esac
    $FF -flags2 +skip_manual -c:a "$2" -i "$1" -f f32le "$1.ffmpeg.f32"
}

gapless_ref() { # NAME MASTER
    mpg123 -q -e f32 -s "$1" > "$1.mpg123gl.f32"
    echo "$2" > "$1.master"
}

l3() { # NAME RATE CHANNELS LAME-ARGS...
    n=$1 rate=$2 ch=$3
    shift 3
    m=$(master "$rate" "$ch")
    # --resample keeps the master's rate (lame would otherwise resample at low bitrates, and the
    # gapless test compares with the master sample for sample).
    lame --quiet --resample "$(awk "BEGIN{print $rate / 1000}")" "$@" "$m" "$n"
    refs "$n" mp3float
    gapless_ref "$n" "$m"
}

echo "== Layer III, MPEG-1, lame"
for b in 32 40 48 56 64 80 96 112 128 160 192 224 256 320; do
    l3 l3_44k_js_cbr$b.mp3 44100 2 -b $b
done
for v in 0 1 2 3 4 5 6 7 8 9; do
    l3 l3_44k_js_v$v.mp3 44100 2 -V $v
done
l3 l3_44k_abr160.mp3 44100 2 --abr 160
l3 l3_44k_stereo_cbr128.mp3 44100 2 -m s -b 128
l3 l3_44k_forcedms_cbr128.mp3 44100 2 -m f -b 128
l3 l3_44k_dual_cbr192.mp3 44100 2 -m d -b 192
l3 l3_44k_mono_cbr64.mp3 44100 1 -m m -b 64
l3 l3_44k_mono_v4.mp3 44100 1 -m m -V 4
l3 l3_44k_crc_cbr192.mp3 44100 2 -p -b 192
l3 l3_44k_crc_mono_v2.mp3 44100 1 -p -m m -V 2
l3 l3_44k_nores_cbr128.mp3 44100 2 --nores -b 128
l3 l3_44k_free400.mp3 44100 2 --freeformat -b 400
l3 l3_44k_free96_mono.mp3 44100 1 --freeformat -m m -b 96
# This lame build ignores --noshort/--allshort (developer-only); the castanet section of the
# signal gives short blocks instead, and -q 9 changes lame's block decisions.
l3 l3_44k_q9_cbr160.mp3 44100 2 -q 9 -b 160
l3 l3_44k_q0_v0.mp3 44100 2 -q 0 -V 0
# No Xing/Info frame (-t): nothing is trimmed, and the VBR length must come from a scan.
l3 l3_44k_notag_v2.mp3 44100 2 -t -V 2
l3 l3_44k_notag_cbr128.mp3 44100 2 -t -b 128
for b in 32 64 128 192 320; do
    l3 l3_48k_js_cbr$b.mp3 48000 2 -b $b
    l3 l3_32k_js_cbr$b.mp3 32000 2 -b $b
done
l3 l3_48k_v2.mp3 48000 2 -V 2
l3 l3_32k_v6.mp3 32000 2 -V 6
l3 l3_48k_mono_cbr32.mp3 48000 1 -m m -b 32
l3 l3_32k_free320.mp3 32000 2 --freeformat -b 320

echo "== Layer III, MPEG-2 and MPEG-2.5 (lower sampling frequencies), lame"
for r in 24000 22050 16000; do
    for b in 8 32 64 128 160; do
        l3 l3_lsf${r}_js_cbr$b.mp3 $r 2 -b $b
    done
    l3 l3_lsf${r}_v2.mp3 $r 2 -V 2
    l3 l3_lsf${r}_v7.mp3 $r 2 -V 7
    l3 l3_lsf${r}_mono_cbr24.mp3 $r 1 -m m -b 24
done
l3 l3_lsf22050_stereo_cbr96.mp3 22050 2 -m s -b 96
l3 l3_lsf22050_crc_cbr64.mp3 22050 2 -p -b 64
l3 l3_lsf22050_nores_cbr64.mp3 22050 2 --nores -b 64
l3 l3_lsf24000_free128.mp3 24000 2 --freeformat -b 128
l3 l3_lsf16000_q9_cbr64.mp3 16000 2 -q 9 -b 64
for r in 12000 11025 8000; do
    for b in 8 16 32 64; do
        l3 l3_mpeg25_${r}_js_cbr$b.mp3 $r 2 -b $b
    done
    l3 l3_mpeg25_${r}_v5.mp3 $r 2 -V 5
    l3 l3_mpeg25_${r}_mono_cbr8.mp3 $r 1 -m m -b 8
done
l3 l3_mpeg25_8000_crc_cbr16.mp3 8000 1 -p -m m -b 16

echo "== Layer III, ffmpeg's libmp3lame (Lavc LAME tag)"
for spec in "44100 2 -b:a 192k" "44100 2 -q:a 2" "22050 1 -b:a 48k" "48000 2 -b:a 256k"; do
    set -- $spec
    rate=$1 ch=$2
    shift 2
    m=$(master "$rate" "$ch")
    n=l3_ffenc_${rate}_${ch}ch_$(echo "$*" | tr -d ' :-').mp3
    $FF -i "$m" -c:a libmp3lame "$@" "$n"
    refs "$n" mp3float
    gapless_ref "$n" "$m"
done

echo "== Layer II, twolame and ffmpeg"
l2() { # NAME RATE CHANNELS TWOLAME-ARGS...
    n=$1 rate=$2 ch=$3
    shift 3
    if ! command -v twolame > /dev/null; then echo "no twolame: $n is left out"; return; fi
    m=$(master "$rate" "$ch")
    twolame --quiet "$@" "$m" "$n"
    refs "$n" mp2float
    echo "$m" > "$n.master"
}
l2 l2_48k_js_384.mp2 48000 2 -b 384 -m j
l2 l2_48k_st_192.mp2 48000 2 -b 192 -m s
l2 l2_48k_mono_32.mp2 48000 1 -b 32 -m m
l2 l2_48k_mono_56.mp2 48000 1 -b 56 -m m
l2 l2_44k_js_256.mp2 44100 2 -b 256 -m j
l2 l2_44k_js_128.mp2 44100 2 -b 128 -m j
l2 l2_44k_dual_192.mp2 44100 2 -b 192 -m d
l2 l2_44k_mono_32.mp2 44100 1 -b 32 -m m
l2 l2_44k_mono_80.mp2 44100 1 -b 80 -m m
l2 l2_44k_crc_224.mp2 44100 2 -b 224 -p
l2 l2_32k_st_256.mp2 32000 2 -b 256 -m s
l2 l2_32k_mono_48.mp2 32000 1 -b 48 -m m
l2 l2_32k_js_112.mp2 32000 2 -b 112 -m j
l2 l2_lsf24000_js_160.mp2 24000 2 -b 160 -m j
l2 l2_lsf22050_st_64.mp2 22050 2 -b 64 -m s
l2 l2_lsf16000_mono_32.mp2 16000 1 -b 32 -m m
l2 l2_lsf16000_crc_96.mp2 16000 2 -b 96 -p
for spec in "48000 2 384k" "44100 1 128k" "32000 2 192k" "22050 2 64k"; do
    set -- $spec
    m=$(master "$1" "$2")
    n=l2_ffenc_$1_$2ch_$3.mp2
    $FF -i "$m" -c:a mp2 -b:a "$3" "$n"
    refs "$n" mp2float
    echo "$m" > "$n.master"
done

echo "== containers and tags around one stream"
base=l3_44k_js_cbr128.mp3
id3v2() { # VERSION FLAGS BODY-BYTES -> an ID3v2 tag of zero padding
    printf "ID3\\$(printf '%03o' "$1")\\000\\$(printf '%03o' "$2")"
    s=$3
    printf "\\$(printf '%03o' $(( (s >> 21) & 127 )))\\$(printf '%03o' $(( (s >> 14) & 127 )))"
    printf "\\$(printf '%03o' $(( (s >> 7) & 127 )))\\$(printf '%03o' $(( s & 127 )))"
    head -c "$s" /dev/zero
}
tagged() { # NAME  (stdin: the file)
    cat > "$1"
    refs "$1" mp3float
    gapless_ref "$1" "$(cat $base.master)"
}
{ id3v2 3 0 700; cat $base; } | tagged tag_id3v2.mp3
# Two tags, the second v2.4 with a footer ("3DI" copy of the header).
{ id3v2 3 0 100; id3v2 4 16 300; printf '3DI\004\000\020\000\000\002\054'; cat $base; } | tagged tag_id3v2_twice_footer.mp3
# Junk (no 0xFF bytes, so the references cannot be fooled either) between the tag and the audio.
{ id3v2 3 0 50; head -c 3000 /dev/urandom | LC_ALL=C tr '\377' '\000'; cat $base; } | tagged tag_junk_prefix.mp3
# APEv2 (header + one item + footer), Lyrics3 v2 and ID3v1 at the end.
ape_tag() {
    item='Title\000hello'
    # 4-byte value length, 4-byte flags, key, NUL, value
    body_len=$((8 + 6 + 5))
    size=$((body_len + 32))
    le32() { printf "\\$(printf '%03o' $(( $1 & 255 )))\\$(printf '%03o' $(( ($1 >> 8) & 255 )))\\$(printf '%03o' $(( ($1 >> 16) & 255 )))\\$(printf '%03o' $(( ($1 >> 24) & 255 )))"; }
    printf 'APETAGEX'; le32 2000; le32 $size; le32 1; printf '\000\000\000\240'; head -c 8 /dev/zero
    le32 5; le32 0; printf "$item"
    printf 'APETAGEX'; le32 2000; le32 $size; le32 1; printf '\000\000\000\200'; head -c 8 /dev/zero
}
{
    cat $base
    ape_tag
    printf 'LYRICSBEGININD0000210'
    printf '%06dLYRICS200' 21
    printf 'TAG'; head -c 125 /dev/zero | tr '\000' ' '
} | tagged tag_ape_lyrics_id3v1.mp3
# MPEG audio in RIFF/WAVE (format tag 0x55).
$FF -i $base -c:a copy -f wav riff_l3_44k.wav
refs riff_l3_44k.wav mp3float
cp $base.master riff_l3_44k.wav.master

echo "== streams written by the crate's own generator (Layer I, intensity stereo, mixed blocks)"
( cd "${LJ_MP3_WORKSPACE:-$HERE/../../..}" && LJ_MP3_GEN_OUT="$OUT" cargo test -q -p lj-codec-mp3 --lib -- --ignored --exact testgen::write_generated_streams >/dev/null )
for f in gen_*.mp1; do refs "$f" mp1float; done
for f in gen_*.mp3; do refs "$f" mp3float; done
# What the generated streams found about the references (each checked by bisecting the
# generator's features):
#  - mpg123 differs from ffmpeg and this crate when the two channels of a joint-stereo frame
#    use different block types (it seems to apply MS/intensity after reordering short blocks),
#    on mixed blocks in MPEG-2.5 and with MPEG-2 intensity stereo, in one MPEG-2 intensity
#    frame of gen_l3_lsf24000_is_crc_ff, and on stuffing bits (it keeps a last count1
#    quadruple that runs past the granule's end). Those streams are named *_ff.
# Left out entirely, because ffmpeg and mpg123 disagree with each other there:
#  - switching between mixed and plain short blocks inside one run of short blocks
#    (ffmpeg differs from mpg123 and this crate);
#  - mixed blocks at 8 kHz (all three decoders differ);
#  - MPEG-2 intensity positions 7 and 16..=31 (mpg123 treats 7 as illegal, ffmpeg clamps
#    values above 15; this crate uses the formula for every position).
# Every other generated stream must match both references.

echo "== 5-minute 320 kbit/s file for the speed measurement (no reference)"
e="$(sig 0)|$(sig 1)"
$FF -f lavfi -i "aevalsrc='$e':s=44100:d=$D" -af "aloop=loop=49:size=$((44100 * D))" \
    -t 300 -c:a pcm_s16le speed_master.wav
lame --quiet -b 320 speed_master.wav speed_5min_320.mp3
rm -f speed_master.wav

echo "done: $(ls | wc -l) files in $OUT"
