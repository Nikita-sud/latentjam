#!/bin/sh
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
#
# Generates the test corpus for lj-codecs into $LJ_CODEC_FIXTURES with ffmpeg and the `flac`
# tool, used only as external programs. Each audio file gets a reference next to it:
#   NAME.flac / NAME.oga -> NAME.flac.raw / NAME.oga.raw: signed little-endian samples in
#                           ceil(bits/8) bytes, decoded by `flac -d` (or NAME.flac.s32, the
#                           encoder's input as left-justified s32le, where `flac -d` cannot)
#   NAME.wav / NAME.aif* -> NAME.wav.s32 (ffmpeg s32le, left-justified) for integer and G.711
#                           data, NAME.wav.f32 / NAME.wav.f64 for float data
# Run inside the linux-check container:  LJ_CODEC_FIXTURES=/tmp/ljfix sh make-fixtures.sh
set -eu

OUT=${LJ_CODEC_FIXTURES:?set LJ_CODEC_FIXTURES to the output directory}
mkdir -p "$OUT"
cd "$OUT"
FF="ffmpeg -hide_banner -loglevel error -y"
D=3   # seconds per clip

# Test signal sources (lavfi). Square is full scale (+1/-1).
src() {
    case "$1" in
        noise)   echo "anoisesrc=color=white:amplitude=0.7:seed=7:duration=$D" ;;
        pink)    echo "anoisesrc=color=pink:amplitude=0.5:seed=11:duration=$D" ;;
        sweep)   echo "aevalsrc=0.8*sin(2*PI*(30+3000*t)*t):d=$D" ;;
        silence) echo "aevalsrc=0:d=$D" ;;
        square)  echo "aevalsrc=if(lt(mod(t*441\,1)\,0.5)\,1\,-1):d=$D" ;;
    esac
}

# master NAME SIGNAL RATE CHANNELS CODEC [extra ffmpeg output args]: a WAV master.
master() {
    name=$1 sig=$2 rate=$3 ch=$4 codec=$5
    shift 5
    $FF -f lavfi -i "$(src "$sig")" -af "aresample=$rate,pan=${ch}c|$(pan "$ch")" \
        -ar "$rate" -c:a "$codec" -map_metadata -1 -fflags +bitexact -flags:a +bitexact "$@" "$name"
}

# A pan expression that gives each channel a different mix, so channels are not identical.
pan() {
    n=$1 i=0 expr=""
    while [ "$i" -lt "$n" ]; do
        g=$(awk "BEGIN{printf \"%.3f\", 1 - $i * 0.11}")
        expr="${expr}${expr:+|}c$i=$g*c0"
        i=$((i + 1))
    done
    echo "$expr"
}

flac_ref() {
    flac -s -d -f --force-raw-format --endian=little --sign=signed $2 -o "$1.raw" "$1"
}

# flac_from MASTER NAME [flac args]: encode a master with the flac tool, then its reference.
flac_from() {
    m=$1 n=$2
    shift 2
    flac -s -f "$@" -o "$n" "$m"
    flac_ref "$n" ""
}

echo "== FLAC from the flac tool"
for sig in noise sweep silence square; do
    master m_s16_$sig.wav "$sig" 44100 2 pcm_s16le
    for lvl in 0 5 8; do
        flac_from m_s16_$sig.wav flac_s16_44k_st_${sig}_l$lvl.flac -$lvl
    done
done
master m_u8_8k_mono.wav sweep 8000 1 pcm_u8
flac_from m_u8_8k_mono.wav flac_8bit_8k_mono_sweep.flac -5
master m_s24_192k_mono.wav noise 192000 1 pcm_s24le
flac_from m_s24_192k_mono.wav flac_24bit_192k_mono_noise.flac -8
master m_s24_48k_51.wav sweep 48000 6 pcm_s24le
flac_from m_s24_48k_51.wav flac_24bit_48k_5.1_sweep.flac -5
master m_s16_48k_8ch.wav pink 48000 8 pcm_s16le
flac_from m_s16_48k_8ch.wav flac_16bit_48k_8ch_pink.flac -5
master m_s32_96k_st.wav sweep 96000 2 pcm_s32le
flac_from m_s32_96k_st.wav flac_32bit_96k_st_sweep.flac -8
master m_s32_96k_noise.wav noise 96000 2 pcm_s32le
flac_from m_s32_96k_noise.wav flac_32bit_96k_st_noise.flac -5
master m_s32_44k_square.wav square 44100 2 pcm_s32le
flac_from m_s32_44k_square.wav flac_32bit_44k_st_square.flac -8 -m
master m_s16_22k_pink.wav pink 22050 2 pcm_s16le

echo "== exotic encoder settings (--lax)"
flac_from m_s16_noise.wav flac_lax_lpc32.flac --lax -l 32 -b 4096 -e
flac_from m_s16_sweep.wav flac_lax_lpc32_sweep.flac --lax -l 32 -q 15 -b 8192 -r 15
flac_from m_s16_sweep.wav flac_lax_block16.flac --lax -b 16 -l 4
flac_from m_s16_sweep.wav flac_lax_block17.flac --lax -b 17 -l 8
flac_from m_s16_noise.wav flac_lax_block65535.flac --lax -b 65535 -l 12 -r 15
flac_from m_s16_sweep.wav flac_block192.flac -b 192 -l 8
flac_from m_s16_sweep.wav flac_block576_adaptive_ms.flac -b 576 -M
flac_from m_s16_sweep.wav flac_exhaustive.flac -8 -e -p
flac_from m_s24_48k_51.wav flac_lax_51_lpc32.flac --lax -l 32 -b 2048 -e
flac_from m_s16_22k_pink.wav flac_lpc_only.flac -8 --disable-constant-subframes --disable-fixed-subframes
flac_from m_s16_22k_pink.wav flac_fixed_only.flac -l 0 --disable-constant-subframes
flac_from m_s16_22k_pink.wav flac_verbatim_heavy.flac -0 --disable-fixed-subframes --disable-constant-subframes
flac_from m_s32_96k_noise.wav flac_lax_32bit_lpc32.flac --lax -l 32 -e -b 4096

echo "== 12-bit and 20-bit (WAVE_FORMAT_EXTENSIBLE with fewer valid bits than the container)"
cat > mkvalid.py <<'PY'
import struct, sys, math, random
# mkvalid.py OUT VALID CONTAINER RATE CH SECONDS: WAVE_FORMAT_EXTENSIBLE with valid bits < container.
out, valid, cont, rate, ch, secs = sys.argv[1], int(sys.argv[2]), int(sys.argv[3]), int(sys.argv[4]), int(sys.argv[5]), float(sys.argv[6])
n = int(rate * secs); bps = cont // 8; random.seed(5)
amp = (1 << (valid - 1)) - 1
data = bytearray()
for i in range(n):
    t = i / rate
    for c in range(ch):
        v = int(amp * (0.7 * math.sin(2 * math.pi * (200 + 900 * c) * t) + 0.25 * (random.random() * 2 - 1)))
        v <<= (cont - valid)
        data += (v & ((1 << cont) - 1)).to_bytes(bps, 'little')
guid = struct.pack('<H', 1) + bytes([0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xAA, 0, 0x38, 0x9B, 0x71])
mask = 3 if ch == 2 else 4
fmt = struct.pack('<HHIIHHHHI', 0xFFFE, ch, rate, rate * ch * bps, ch * bps, cont, 22, valid, mask) + guid
body = b'WAVE' + b'fmt ' + struct.pack('<I', len(fmt)) + fmt + b'data' + struct.pack('<I', len(data)) + bytes(data)
open(out, 'wb').write(b'RIFF' + struct.pack('<I', len(body)) + body)
PY
python3 mkvalid.py m_v12.wav 12 16 22050 2 $D
python3 mkvalid.py m_v20.wav 20 24 48000 2 $D
# `flac -d` cannot write 12- or 20-bit raw output, so these references are the masters' own
# samples (left-justified s32le, read by ffmpeg's WAV demuxer).
flac -s -f -5 -o flac_12bit_22k_st.flac m_v12.wav
$FF -i m_v12.wav -f s32le flac_12bit_22k_st.flac.s32
flac -s -f -8 -o flac_20bit_48k_st.flac m_v20.wav
$FF -i m_v20.wav -f s32le flac_20bit_48k_st.flac.s32
cp m_v20.wav wav_ext_20in24_48k_st.wav
$FF -i wav_ext_20in24_48k_st.wav -f s32le wav_ext_20in24_48k_st.wav.s32
rm -f mkvalid.py

echo "== metadata layouts"
$FF -f lavfi -i "color=red:s=600x600,noise=alls=100:allf=t" -frames:v 1 pic.png
flac_from m_s16_sweep.wav flac_big_padding.flac -5 --padding=2000000
flac_from m_s16_sweep.wav flac_picture.flac -5 --picture=pic.png
flac_from m_s16_sweep.wav flac_no_seektable.flac -5 --no-seektable
flac_from m_s16_noise.wav flac_dense_seektable.flac -5 -S 1000x
# ID3v2 (v2.4, 1000-byte body of zeros) in front of a FLAC stream.
{ printf 'ID3\004\000\000\000\000\007\150'; head -c 1000 /dev/zero; cat flac_s16_44k_st_sweep_l5.flac; } > flac_id3v2_prefix.flac
flac_ref flac_id3v2_prefix.flac ""
# Streamed through a pipe: STREAMINFO has no total length and no MD5.
$FF -i m_s16_noise.wav -f s16le - | flac -s -5 --no-seektable --force-raw-format --endian=little \
    --sign=signed --channels=2 --bps=16 --sample-rate=44100 - -c > flac_streamed_unknown_length.flac
flac_ref flac_streamed_unknown_length.flac ""

echo "== FLAC from ffmpeg's encoder"
for mode in indep left_side right_side mid_side; do
    $FF -i m_s16_sweep.wav -c:a flac -compression_level 8 -ch_mode $mode ffenc_s16_$mode.flac
    flac_ref ffenc_s16_$mode.flac ""
done
$FF -i m_s16_noise.wav -c:a flac -compression_level 12 -lpc_type cholesky -max_prediction_order 32 \
    -exact_rice_parameters 1 -multi_dim_quant 1 ffenc_s16_cholesky32.flac
flac_ref ffenc_s16_cholesky32.flac ""
$FF -i m_s16_square.wav -c:a flac -lpc_type fixed -frame_size 1000 ffenc_s16_fixed_frame1000.flac
flac_ref ffenc_s16_fixed_frame1000.flac ""
$FF -i m_s24_48k_51.wav -c:a flac -sample_fmt s32 -compression_level 8 ffenc_s24_51.flac
flac_ref ffenc_s24_51.flac ""

echo "== Ogg FLAC"
flac -s -f --ogg -5 -o ogg_s16_sweep.oga m_s16_sweep.wav
flac_ref ogg_s16_sweep.oga --ogg
flac -s -f --ogg -8 -o ogg_s24_51.oga m_s24_48k_51.wav
flac_ref ogg_s24_51.oga --ogg
flac -s -f --ogg --lax -b 16384 -l 32 -o ogg_s16_noise_bigblocks.oga m_s16_noise.wav
flac_ref ogg_s16_noise_bigblocks.oga --ogg
$FF -i m_s16_22k_pink.wav -c:a flac -f ogg ffenc_ogg_pink.oga
flac_ref ffenc_ogg_pink.oga --ogg

echo "== WAV"
wav_ref() { # FILE KIND(s32|f32|f64)
    $FF -i "$1" -f "${2}le" "$1.$2"
}
master wav_u8_8k_mono.wav sweep 8000 1 pcm_u8;            wav_ref wav_u8_8k_mono.wav s32
master wav_s16_44k_st.wav noise 44100 2 pcm_s16le;        wav_ref wav_s16_44k_st.wav s32
master wav_s24_48k_51.wav sweep 48000 6 pcm_s24le;        wav_ref wav_s24_48k_51.wav s32
master wav_s32_96k_st.wav square 96000 2 pcm_s32le;       wav_ref wav_s32_96k_st.wav s32
master wav_f32_44k_st.wav sweep 44100 2 pcm_f32le;        wav_ref wav_f32_44k_st.wav f32
master wav_f64_22k_mono.wav noise 22050 1 pcm_f64le;      wav_ref wav_f64_22k_mono.wav f64
master wav_alaw_8k_mono.wav sweep 8000 1 pcm_alaw;        wav_ref wav_alaw_8k_mono.wav s32
master wav_mulaw_8k_mono.wav noise 8000 1 pcm_mulaw;      wav_ref wav_mulaw_8k_mono.wav s32
master wav_s16_192k_8ch.wav pink 192000 8 pcm_s16le;      wav_ref wav_s16_192k_8ch.wav s32
master wav_s16_rf64.wav sweep 44100 2 pcm_s16le -rf64 always; wav_ref wav_s16_rf64.wav s32
master wav_s16_list.wav sweep 44100 1 pcm_s16le -metadata title=odd -metadata artist=x
wav_ref wav_s16_list.wav s32
$FF -i wav_s16_44k_st.wav -c:a pcm_s16le -f wav - | cat > wav_s16_streamed.wav
wav_ref wav_s16_streamed.wav s32

echo "== AIFF"
master aiff_s16_44k_st.aiff sweep 44100 2 pcm_s16be;      wav_ref aiff_s16_44k_st.aiff s32
master aiff_s24_96k_mono.aiff noise 96000 1 pcm_s24be;    wav_ref aiff_s24_96k_mono.aiff s32
master aiff_s32_48k_st.aiff square 48000 2 pcm_s32be;     wav_ref aiff_s32_48k_st.aiff s32
master aiff_s8_8k_mono.aiff sweep 8000 1 pcm_s8;          wav_ref aiff_s8_8k_mono.aiff s32
master aifc_sowt_44k_st.aiff noise 44100 2 pcm_s16le;     wav_ref aifc_sowt_44k_st.aiff s32
master aifc_fl32_48k_st.aiff sweep 48000 2 pcm_f32be;     wav_ref aifc_fl32_48k_st.aiff f32
master aifc_fl64_22k_mono.aiff noise 22050 1 pcm_f64be;   wav_ref aifc_fl64_22k_mono.aiff f64
master aifc_alaw_8k.aiff sweep 8000 1 pcm_alaw;           wav_ref aifc_alaw_8k.aiff s32
master aifc_ulaw_8k.aiff sweep 8000 1 pcm_mulaw;          wav_ref aifc_ulaw_8k.aiff s32
master aiff_s16_51.aiff sweep 48000 6 pcm_s16be;          wav_ref aiff_s16_51.aiff s32

echo "== 5-minute file for the speed measurement (no reference)"
$FF -f lavfi -i "anoisesrc=color=pink:amplitude=0.3:seed=3:duration=300" \
    -f lavfi -i "aevalsrc=0.4*sin(2*PI*220*t)*sin(2*PI*0.5*t)|0.4*sin(2*PI*330*t):d=300" \
    -filter_complex "[0][1]amix=inputs=2:normalize=0,pan=stereo|c0=c0|c1=c1" -ar 44100 -c:a pcm_s16le speed_master.wav
flac -s -f -5 -o speed_5min.flac speed_master.wav
rm -f speed_master.wav

rm -f m_*.wav pic.png
echo "done: $(ls | wc -l) files in $OUT"
