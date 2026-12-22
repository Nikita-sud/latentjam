#!/bin/sh
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
#
# Generates the test corpus for lj-codec-vorbis into $LJ_VORBIS_FIXTURES with oggenc/oggdec
# (vorbis-tools) and ffmpeg, used only as external programs. Each NAME.ogg gets references:
#   NAME.ogg.f32  interleaved f32le from ffmpeg's native float Vorbis decoder (its channel
#                 order for 3..8 channels is the conventional one this crate also produces)
#   NAME.ogg.s16  raw s16le from oggdec (libvorbis/libvorbisfile, stream channel order); its
#                 length is the authority on the exact sample count
# Special names: chain_same_* (two links, references concatenated), chain_rate_* (second link
# changes rate; references are the first link's), cut_* (cut mid-page; NAME.ogg.full.f32 is the
# uncut file's reference), mux_* (multiplexed; references are the first Vorbis stream's),
# shift_* (re-paged with a negative or positive start; references from ffmpeg/oggdec as usual),
# nonconf_* (granules moved against the spec's rules; only a hand-made .f32 reference).
# Without vorbis-tools, tests/vorbisref.c does their part over the system's libvorbisenc and
# libvorbisfile (needs a C compiler, pkg-config and the libvorbis headers).
#   LJ_VORBIS_FIXTURES=/tmp/ljvorbis sh make-fixtures.sh
set -eu

OUT=${LJ_VORBIS_FIXTURES:?set LJ_VORBIS_FIXTURES to the output directory}
HERE=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$OUT"
cd "$OUT"
FF="ffmpeg -hide_banner -loglevel error -y"
D=4   # seconds per clip

if ! command -v oggenc >/dev/null || ! command -v oggdec >/dev/null; then
    echo "== no vorbis-tools: vorbisref over libvorbis $(pkg-config --modversion vorbis)"
    # shellcheck disable=SC2046
    cc -O2 -o .vorbisref "$HERE/vorbisref.c" $(pkg-config --cflags --libs vorbisenc vorbisfile vorbis ogg) -lm
    # The options this script uses: -Q -q -b -m -M --managed --resample --downmix -o.
    oggenc() {
        q=3 min=-1 nom=-1 max=-1 conv="" oe_out="" oe_in=""
        while [ $# -gt 0 ]; do
            case "$1" in
                -Q | --managed) ;;
                -q) q=$2; shift ;;
                -b) nom=$(($2 * 1000)); shift ;;
                -m) min=$(($2 * 1000)); shift ;;
                -M) max=$(($2 * 1000)); shift ;;
                --resample) conv="$conv -ar $2"; shift ;;
                --downmix) conv="$conv -ac 1" ;;
                -o) oe_out=$2; shift ;;
                -*) echo "oggenc stand-in: unknown option $1" >&2; return 1 ;;
                *) oe_in=$1 ;;
            esac
            shift
        done
        if [ -n "$conv" ]; then
            # shellcheck disable=SC2086
            $FF -i "$oe_in" $conv -c:a pcm_s16le m_conv.wav
            oe_in=m_conv.wav
        fi
        if [ "$min$nom$max" = "-1-1-1" ]; then
            ./.vorbisref enc "$oe_in" "$oe_out" quality "$q"
        else
            ./.vorbisref enc "$oe_in" "$oe_out" managed "$min" "$nom" "$max"
        fi
    }
    oggdec() { ./.vorbisref dec "$5" "$4"; } # oggdec -Q -R -o OUT IN
fi

# Test signals (lavfi). "music": chords, a tremolo, a sweep, castanet-like clicks (they force
# short blocks), a quiet noise floor and a silent gap.
sig() {
    case "$1" in
        music) echo "aevalsrc=0.25*sin(2*PI*220*t)+0.18*sin(2*PI*277.2*t)*sin(2*PI*0.7*t)+0.12*sin(2*PI*329.6*t)+0.1*sin(2*PI*(80+1500*t)*t)+0.5*exp(-60*mod(t\,0.37))*sin(2*PI*2500*t)*lt(mod(t\,0.37)\,0.08)+0.02*(random(1)-0.5)*if(between(t\,2.5\,2.9)\,0\,1)|0.22*sin(2*PI*196*t)+0.15*sin(2*PI*440*t)*sin(2*PI*0.3*t)+0.4*exp(-80*mod(t+0.1\,0.29))*sin(2*PI*4100*t)+0.03*(random(2)-0.5):d=$D" ;;
        clicks) echo "aevalsrc=0.9*exp(-400*mod(t\,0.11))*lt(mod(t\,0.11)\,0.02)*sin(2*PI*6000*t):d=$D" ;;
        noise)  echo "anoisesrc=color=white:amplitude=0.6:seed=7:duration=$D" ;;
        pink)   echo "anoisesrc=color=pink:amplitude=0.5:seed=11:duration=$D" ;;
        sweep)  echo "aevalsrc=0.8*sin(2*PI*(20+2500*t)*t):d=$D" ;;
        square) echo "aevalsrc=if(lt(mod(t*441\,1)\,0.5)\,1\,-1):d=$D" ;;
        silence) echo "aevalsrc=0:d=$D" ;;
    esac
}

# master NAME SIGNAL RATE CHANNELS: a 16-bit WAV master; extra channels get their own mixes.
master() {
    name=$1 s=$2 rate=$3 ch=$4
    i=0 pan=""
    while [ "$i" -lt "$ch" ]; do
        src=$((i % 2))
        g=$(awk "BEGIN{printf \"%.3f\", 1 - $i * 0.09}")
        pan="${pan}${pan:+|}c$i=$g*c$src"
        i=$((i + 1))
    done
    $FF -f lavfi -i "$(sig "$s")" -af "aformat=channel_layouts=stereo,aresample=$rate,pan=${ch}c|$pan" \
        -ar "$rate" -c:a pcm_s16le -map_metadata -1 "$name"
}

refs() {
    $FF -c:a vorbis -i "$1" -f f32le "$1.f32"
    oggdec -Q -R -o "$1.s16" "$1"
}

# oe NAME MASTER [oggenc args]: encode with oggenc (libvorbis) and make the references.
oe() {
    n=$1 m=$2
    shift 2
    oggenc -Q "$@" -o "$n" "$m"
    refs "$n"
}

echo "== masters"
master m_music.wav music 44100 2
master m_clicks.wav clicks 44100 2
master m_noise.wav noise 44100 2
master m_pink.wav pink 48000 2
master m_sweep.wav sweep 44100 2
master m_square.wav square 44100 2
master m_silence.wav silence 44100 2
master m_music_mono8k.wav music 8000 1

echo "== oggenc quality ladder"
for q in -1 0 2 5 8 10; do
    oe oe_music_q$q.ogg m_music.wav -q $q
done
oe oe_clicks_q5.ogg m_clicks.wav -q 5
oe oe_clicks_q-1.ogg m_clicks.wav -q -1
oe oe_noise_q4.ogg m_noise.wav -q 4
oe oe_pink_q6.ogg m_pink.wav -q 6
oe oe_sweep_q3.ogg m_sweep.wav -q 3
oe oe_square_q5.ogg m_square.wav -q 5
oe oe_square_q10.ogg m_square.wav -q 10
oe oe_silence_q5.ogg m_silence.wav -q 5

echo "== bitrate management, resampling, downmix"
oe oe_music_b128_managed.ogg m_music.wav -b 128 --managed
oe oe_music_m64_M96.ogg m_music.wav -m 64 -M 96
oe oe_music_b48_managed.ogg m_music.wav -b 48 --managed
oe oe_music_resample22k.ogg m_music.wav -q 4 --resample 22050
oe oe_music_downmix.ogg m_music.wav -q 4 --downmix
oe oe_music_mono8k.ogg m_music_mono8k.wav -q 2

echo "== sample rates"
for r in 11025 16000 22050 32000 48000 88200 96000 192000; do
    master m_r$r.wav music $r 2
    oe oe_music_${r}.ogg m_r$r.wav -q 4
done

echo "== channel counts (oggenc keeps the stream's Vorbis order)"
for c in 1 3 4 5 6 7 8; do
    master m_c$c.wav music 48000 $c
    oe oe_music_${c}ch.ogg m_c$c.wav -q 4
done
master m_c12.wav pink 32000 12
oe oe_pink_12ch.ogg m_c12.wav -q 3

echo "== ffmpeg's encoders (its native one takes stereo only)"
$FF -i m_music.wav -c:a vorbis -strict experimental ff_native_music.ogg && refs ff_native_music.ogg
$FF -i m_r11025.wav -c:a vorbis -strict experimental ff_native_11k.ogg && refs ff_native_11k.ogg
$FF -i m_clicks.wav -c:a vorbis -strict experimental -q:a 8 ff_native_clicks_q8.ogg && refs ff_native_clicks_q8.ogg
$FF -i m_r96000.wav -c:a vorbis -strict experimental ff_native_96k.ogg && refs ff_native_96k.ogg
$FF -i m_music.wav -c:a libvorbis -q:a 3 ff_libvorbis_q3.ogg && refs ff_libvorbis_q3.ogg
$FF -i m_music.wav -c:a libvorbis -b:a 64k ff_libvorbis_64k.ogg && refs ff_libvorbis_64k.ogg

echo "== very short files"
cat > mkshort.py <<'PY'
import struct, sys, math
out, n, ch = sys.argv[1], int(sys.argv[2]), int(sys.argv[3])
data = b''.join(struct.pack('<h', int(12000 * math.sin(0.3 * i + c))) for i in range(n) for c in range(ch))
fmt = struct.pack('<HHIIHH', 1, ch, 44100, 44100 * 2 * ch, 2 * ch, 16)
body = b'WAVEfmt ' + struct.pack('<I', 16) + fmt + b'data' + struct.pack('<I', len(data)) + data
open(out, 'wb').write(b'RIFF' + struct.pack('<I', len(body)) + body)
PY
for n in 1 7 100 300 1000 2047; do
    python3 mkshort.py m_short$n.wav $n 2
    oe oe_short_${n}.ogg m_short$n.wav -q 5
done
python3 mkshort.py m_short_mono.wav 50 1
oe oe_short_mono50.ogg m_short_mono.wav -q 0
rm -f mkshort.py

echo "== long file for seeking"
$FF -f lavfi -i "$(sig music | sed "s/d=$D/d=40/")" -ar 44100 -c:a pcm_s16le m_long.wav
oe oe_long40_q5.ogg m_long.wav -q 5

echo "== chained, cut and multiplexed files"
oggenc -Q -q 2 -o link_a.ogg m_music.wav
oggenc -Q -q 7 -o link_b.ogg m_clicks.wav
refs link_a.ogg
refs link_b.ogg
cat link_a.ogg link_b.ogg link_a.ogg > chain_same_three.ogg
cat link_a.ogg.f32 link_b.ogg.f32 link_a.ogg.f32 > chain_same_three.ogg.f32
cat link_a.ogg.s16 link_b.ogg.s16 link_a.ogg.s16 > chain_same_three.ogg.s16
cat link_a.ogg oe_pink_q6.ogg > chain_rate_change.ogg
cp link_a.ogg.f32 chain_rate_change.ogg.f32
cp link_a.ogg.s16 chain_rate_change.ogg.s16
for f in oe_music_q5 oe_long40_q5; do
    size=$(($(wc -c < $f.ogg)))
    head -c $((size * 61 / 100)) $f.ogg > cut_$f.ogg
    cp $f.ogg.f32 cut_$f.ogg.full.f32
done
# Vorbis + Vorbis in one Ogg: the first is played.
$FF -i m_music.wav -i m_noise.wav -map 0 -map 1 -c:a libvorbis -q:a 4 mux_two_vorbis.ogg
$FF -i m_music.wav -c:a libvorbis -q:a 4 mux_ref.ogg
refs mux_ref.ogg
mv mux_ref.ogg.f32 mux_two_vorbis.ogg.f32
mv mux_ref.ogg.s16 mux_two_vorbis.ogg.s16
rm -f mux_ref.ogg
# Opus first, then Vorbis: the Vorbis stream is found behind it.
$FF -i m_noise.wav -i m_music.wav -map 0 -map 1 -c:a:0 libopus -c:a:1 libvorbis -q:a:1 4 mux_opus_vorbis.ogg || true
if [ -f mux_opus_vorbis.ogg ]; then
    cp mux_two_vorbis.ogg.f32 mux_opus_vorbis.ogg.f32
    cp mux_two_vorbis.ogg.s16 mux_opus_vorbis.ogg.s16
fi

echo "== granule positions moved (negative and positive start)"
# repage.py IN OUT DELTA: rewrites the pages of a one-stream oggenc file so the first audio page
# holds exactly the first two audio packets (spec A.2: needed for a non-zero start) and every
# audio granule position moves by DELTA. Block sizes come from the mode bit of each packet:
# oggenc writes two modes, short then long (checked from the end of the setup header).
cat > repage.py <<'PY'
import struct, sys
src, dst, delta = sys.argv[1], sys.argv[2], int(sys.argv[3])
def crc(b):
    c = 0
    for x in b:
        c ^= x << 24
        for _ in range(8):
            c = ((c << 1) ^ 0x04C11DB7) & 0xFFFFFFFF if c & 0x80000000 else (c << 1) & 0xFFFFFFFF
    return c
d = open(src, 'rb').read()
packets, cur, serial, i = [], b'', None, 0
while i < len(d):
    nseg = d[i + 26]
    lac = d[i + 27:i + 27 + nseg]
    serial = struct.unpack_from('<I', d, i + 14)[0]
    p = i + 27 + nseg
    for l in lac:
        cur += d[p:p + l]
        p += l
        if l < 255:
            packets.append(cur)
            cur = b''
    last_granule = struct.unpack_from('<q', d, i + 6)[0]
    i = p
ident, setup = packets[0], packets[2]
bs = [1 << (ident[28] & 15), 1 << (ident[28] >> 4)]
# Bits from the end of the setup header: framing, then per mode (last first) mapping 8,
# transform 16, window 16, blockflag 1, then the 6-bit mode count.
bits = ''.join(format(b, '08b')[::-1] for b in setup)
end = len(bits.rstrip('0')) - 1
modes = []
for m in range(2):
    e = end - m * 41
    modes.append(bits[e - 41:e])
assert all(x[1:].count('1') == 0 or True for x in modes)
flags = [int(modes[1][0]), int(modes[0][0])]
assert flags == [0, 1], flags
audio = packets[3:]
sizes = [bs[(a[0] >> 1) & 1] for a in audio]
ends, pos = [], 0
for k, n in enumerate(sizes):
    if k:
        pos += sizes[k - 1] // 4 + n // 4
    ends.append(pos)
total = last_granule
def page(flags, granule, seq, pkts):
    lac, body = b'', b''
    for q in pkts:
        n = len(q)
        while n >= 255:
            lac += bytes([255]); n -= 255
        lac += bytes([n]); body += q
    h = b'OggS' + bytes([0, flags]) + struct.pack('<qII', granule, serial, seq) + b'\0\0\0\0'
    h += bytes([len(lac)]) + lac + body
    return h[:22] + struct.pack('<I', crc(h)) + h[26:]
out = page(2, 0, 0, [packets[0]]) + page(0, 0, 1, packets[1:3])
groups = [(0, 2)] + [(k, min(k + 20, len(audio))) for k in range(2, len(audio), 20)]
for s, (a, b) in enumerate(groups):
    last = b == len(audio)
    g = (total if last else ends[b - 1]) + delta
    out += page(4 if last else 0, g, s + 2, audio[a:b])
open(dst, 'wb').write(out)
print(dst, 'first two packets span', ends[1], 'samples')
PY
python3 repage.py oe_music_q5.ogg shift_neg100_music.ogg -100
refs shift_neg100_music.ogg
# ffmpeg does not trim a negative start (oggdec does): drop its first 100 frames.
python3 - <<'PY'
d = open('shift_neg100_music.ogg.f32', 'rb').read()
open('shift_neg100_music.ogg.f32', 'wb').write(d[100 * 2 * 4:])
PY
python3 repage.py oe_music_q5.ogg shift_pos5000_music.ogg 5000
refs shift_pos5000_music.ogg
# Not allowed by the spec (300 is more than the first two packets span, and the first page
# holds many packets): ogg_page granules simply moved. oggdec then keeps the start and cuts
# the end; this crate trims the start by the granule as for a valid file. Reference = the
# unshifted decode without its first 300 frames; no .s16.
cat > shift.py <<'PY'
import struct, sys
src, dst, delta = sys.argv[1], sys.argv[2], int(sys.argv[3])
def crc(b):
    c = 0
    for x in b:
        c ^= x << 24
        for _ in range(8):
            c = ((c << 1) ^ 0x04C11DB7) & 0xFFFFFFFF if c & 0x80000000 else (c << 1) & 0xFFFFFFFF
    return c
d = bytearray(open(src, 'rb').read())
i = 0
while i + 27 <= len(d):
    nseg = d[i + 26]
    size = 27 + nseg + sum(d[i + 27:i + 27 + nseg])
    g = struct.unpack_from('<q', d, i + 6)[0]
    if g > 0:
        struct.pack_into('<q', d, i + 6, g + delta)
    struct.pack_into('<I', d, i + 22, 0)
    struct.pack_into('<I', d, i + 22, crc(bytes(d[i:i + size])))
    i += size
open(dst, 'wb').write(bytes(d))
PY
python3 shift.py oe_music_q5.ogg nonconf_neg300_music.ogg -300
python3 - <<'PY'
d = open('oe_music_q5.ogg.f32', 'rb').read()
open('nonconf_neg300_music.ogg.f32', 'wb').write(d[300 * 2 * 4:])
PY
rm -f shift.py repage.py

echo "== 5-minute file for the speed measurement (no reference)"
$FF -f lavfi -i "$(sig music | sed "s/d=$D/d=300/")" -ar 44100 -c:a pcm_s16le speed_master.wav
oggenc -Q -q 5 -o speed_5min_q5.ogg speed_master.wav
rm -f speed_master.wav link_a.ogg link_b.ogg link_*.f32 link_*.s16

rm -f m_*.wav .vorbisref
echo "done: $(ls *.ogg | wc -l) Ogg files in $OUT"
