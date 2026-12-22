#!/bin/sh
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
#
# Generates the test corpus for lj-codec-alac and lj-mp4 into $LJ_ALAC_FIXTURES with ffmpeg
# and ffprobe, used only as external programs (ffmpeg's own ALAC encoder is the independent
# encoder; no other ALAC encoder is packaged for Ubuntu).
# Run inside the latentjam-desktop-check container from the workspace (desktop/):
#   LJ_ALAC_FIXTURES=/tmp/ljalac sh crates/lj-codec-alac/tests/make-fixtures.sh
#
# For every ALAC file NAME (.m4a / .mov / .mp4 / .caf) there is:
#   NAME.info   key=value lines: codec=alac, depth, channels, rate, frames (samples per channel
#               the decoder must give after gapless trimming), skip (samples of the master
#               before the first decoded one), ffcount (samples ffmpeg's ALAC decoder gives, or
#               "skip" when ffmpeg does not apply the file's gapless tag)
#   NAME.ref    the ORIGINAL integer PCM the file was encoded from (the master WAV's samples),
#               interleaved little-endian: s16 for 16-bit, s32 with the 24-bit value in the top
#               24 bits for 24-bit; channels in the WAV order
# For other files (AAC, MP2, video): NAME.info with codec=..., packets (ffprobe's count of audio
# packets), and asc (hex of the AudioSpecificConfig, from ffprobe -show_data) for AAC.
# speed_* files have info but no reference (the speed test only times them).
set -eu

OUT=${LJ_ALAC_FIXTURES:?set LJ_ALAC_FIXTURES to the output directory}
mkdir -p "$OUT"
cd "$OUT"
FF="ffmpeg -hide_banner -loglevel error -y"

# sig KIND SECONDS CHANNELS: a lavfi source with CHANNELS distinct channels.
# music: chords with vibrato, a sweep, clicks and a noise floor; noise: loud white noise;
# sparse: mostly digital silence with clicks (long zero runs); square: full-scale square wave;
# half: square wave at half scale, whose jumps make ffmpeg's encoder leave the format.
sig() {
    kind=$1 d=$2 ch=$3
    exprs="" i=0
    while [ "$i" -lt "$ch" ]; do
        f=$(awk "BEGIN{print 1 + $i * 0.13}")
        case "$kind" in
            music) e="0.3*sin(2*PI*220*$f*t)+0.2*sin(2*PI*277.2*$f*t)*sin(2*PI*0.7*t)+0.1*sin(2*PI*(80+900*t)*t)+0.3*exp(-60*mod(t+$i*0.05\,0.37))*sin(2*PI*2500*t)+0.01*(random($i)-0.5)" ;;
            noise) e="0.95*(random($i)*2-1)" ;;
            sparse) e="if(lt(mod(t*7+$i*0.3\,1)\,0.004)\,0.8*sin(2*PI*1000*t)\,0)" ;;
            square) e="if(lt(mod(t*441*$f\,1)\,0.5)\,0.999\,-0.999)" ;;
            half) e="if(lt(mod(t*147*$f\,1)\,0.5)\,0.5\,-0.5)" ;;
        esac
        exprs="${exprs}${exprs:+|}$e"
        i=$((i + 1))
    done
    echo "aevalsrc=$exprs:d=$d"
}

layout() {
    case $1 in
        1) echo mono ;; 2) echo stereo ;; 3) echo 3.0 ;; 4) echo 4.0 ;; 5) echo 5.0 ;;
        6) echo 5.1 ;; 7) echo "6.1(back)" ;; 8) echo "7.1(wide)" ;;
    esac
}

# master NAME KIND SECONDS RATE CHANNELS DEPTH: an integer WAV master.
master() {
    name=$1 kind=$2 d=$3 rate=$4 ch=$5 depth=$6
    if [ "$depth" = 16 ]; then c=pcm_s16le; else c=pcm_s24le; fi
    $FF -f lavfi -i "$(sig "$kind" "$d" "$ch")" \
        -af "aresample=$rate,aformat=channel_layouts=$(layout "$ch")" -ar "$rate" \
        -c:a $c -map_metadata -1 "$name"
}

# cut MASTER SAMPLES OUT: the first SAMPLES samples of MASTER, same sample format.
cut() {
    c=$(ffprobe -v error -select_streams a:0 -show_entries stream=codec_name -of default=nw=1:nk=1 "$1")
    $FF -i "$1" -af "atrim=end_sample=$2" -c:a "$c" -map_metadata -1 "$3"
}

# wav_info WAV: sets depth, ch, rate, total (samples per channel) from ffprobe.
wav_info() {
    eval "$(ffprobe -v error -select_streams a:0 \
        -show_entries stream=bits_per_sample,channels,sample_rate,duration_ts \
        -of default=nw=1 "$1" | sed 's/^bits_per_sample=/depth=/; s/^channels=/ch=/; s/^sample_rate=/rate=/; s/^duration_ts=/total=/')"
}

# enc OUT MASTER [ffmpeg output options]: ALAC-encode MASTER and write OUT.info / OUT.ref.
enc() {
    out=$1 m=$2
    shift 2
    wav_info "$m"
    if [ "$depth" = 16 ]; then sf=s16p; rf=s16le; else sf=s32p; rf=s32le; fi
    $FF -i "$m" -c:a alac -sample_fmt $sf "$@" "$out"
    case "$out" in speed_*) ;; *) $FF -i "$m" -f $rf "$out.ref" ;; esac
    frames=$(($(cat "$out.ref" 2>/dev/null | wc -c) / (ch * (depth / 8 + (depth / 24)))))
    case "$out" in speed_*) frames=$total ;; esac
    ff=$($FF -i "$out" -f $rf - | wc -c)
    ffcount=$((ff / (ch * (depth / 8 + (depth / 24)))))
    printf 'codec=alac\ndepth=%s\nchannels=%s\nrate=%s\nframes=%s\nskip=0\nffcount=%s\n' \
        "$depth" "$ch" "$rate" "$frames" "$ffcount" > "$out.info"
}

echo "== masters"
master m_music_44_2_16.wav music 4 44100 2 16
master m_music_44_2_24.wav music 4 44100 2 24
master m_noise_48_2_16.wav noise 3 48000 2 16
master m_noise_96_2_24.wav noise 3 96000 2 24
master m_sparse_44_2_16.wav sparse 5 44100 2 16
master m_square_44_1_16.wav square 2 44100 1 16
master m_square_48_2_24.wav square 2 48000 2 24
master m_half_44_2_16.wav half 2 44100 2 16
master m_half_44_2_24.wav half 2 44100 2 24

echo "== sample rates"
for sr in 8000 11025 12345 16000 22050 32000 44100 48000 64000 88200 96000 176400 192000 384000; do
    master m_rate_$sr.wav music 1 $sr 2 16
    enc rate_${sr}_16.m4a m_rate_$sr.wav
done
for sr in 8000 44100 96000 192000; do
    master m_rate24_$sr.wav music 1 $sr 2 24
    enc rate_${sr}_24.m4a m_rate24_$sr.wav
done

echo "== channels"
for nc in 1 2 3 4 5 6 7 8; do
    master m_ch${nc}_16.wav music 2 48000 $nc 16
    enc ch${nc}_16.m4a m_ch${nc}_16.wav
    master m_ch${nc}_24.wav noise 1 44100 $nc 24
    enc ch${nc}_24.m4a m_ch${nc}_24.wav
done

echo "== signals and encoder settings"
# (Shell functions share variables: loop variables here must not be ones enc() sets.)
for mm in m_music_44_2_16 m_music_44_2_24 m_noise_48_2_16 m_noise_96_2_24 m_sparse_44_2_16 m_square_44_1_16 m_square_48_2_24 m_half_44_2_16 m_half_44_2_24; do
    for lvl in 0 1 2; do
        enc "${mm#m_}_cl$lvl.m4a" $mm.wav -compression_level $lvl
    done
    enc "${mm#m_}_order1.m4a" $mm.wav -min_prediction_order 1 -max_prediction_order 1
    enc "${mm#m_}_order30.m4a" $mm.wav -min_prediction_order 30 -max_prediction_order 30
    enc "${mm#m_}_order4_16.m4a" $mm.wav -min_prediction_order 4 -max_prediction_order 16
done

echo "== frame sizes"
for fs in 16 160 1152 4095 8192 16384 65536; do
    enc "music_fs$fs.m4a" m_music_44_2_16.wav -frame_size $fs
done

echo "== short files"
for n in 1 2 100 4095 4096 4097 8192 12289; do
    cut m_music_44_2_16.wav $n m_short_$n.wav
    enc short_${n}_16.m4a m_short_$n.wav
    cut m_music_44_2_24.wav $n m_short24_$n.wav
    enc short_${n}_24.m4a m_short24_$n.wav
done

echo "== containers"
enc cont_faststart.m4a m_music_44_2_16.wav -movflags +faststart
enc cont_moov_end.m4a m_music_44_2_16.wav
enc cont_ipod.m4a m_music_44_2_24.wav -f ipod
enc cont_mov.mov m_music_44_2_16.wav -f mov
enc cont_mov24.mov m_ch6_24.wav -f mov
enc cont_frag.mp4 m_music_44_2_16.wav -movflags frag_keyframe+empty_moov+default_base_moof -frag_duration 300000
enc cont_frag_moof.mp4 m_noise_96_2_24.wav -movflags frag_keyframe+empty_moov -frag_size 20000
enc cont_frag_ch6.mp4 m_ch6_16.wav -movflags frag_keyframe+empty_moov+default_base_moof -frag_duration 100000
enc cont_caf.caf m_music_44_2_16.wav -f caf
enc cont_caf24.caf m_ch8_24.wav -f caf
enc cont_caf_short.caf m_short_100.wav -f caf
# Video and audio in one movie: the decoder must pick the audio track.
$FF -f lavfi -i "testsrc=size=64x48:rate=10:duration=4" -i m_music_44_2_16.wav -map 0:v -map 1:a \
    -c:v mpeg4 -c:a alac -sample_fmt s16p -shortest cont_video.mov
$FF -i m_music_44_2_16.wav -f s16le cont_video.mov.ref
# -shortest may end the audio with the video; ffmpeg's decode gives the count.
fc=$(($($FF -i cont_video.mov -map 0:a -f s16le - | wc -c) / 4))
printf 'codec=alac\ndepth=16\nchannels=2\nrate=44100\nframes=%s\nskip=0\nffcount=%s\n' "$fc" "$fc" > cont_video.mov.info

echo "== gapless tag (iTunSMPB written by ffmpeg's muxer)"
wav_info m_music_44_2_16.wav
delay=1000 padding=3000
count=$((total - delay - padding))
smpb=$(printf ' 00000000 %08X %08X %016X 00000000 00000000' $delay $padding $count)
$FF -i m_music_44_2_16.wav -c:a alac -sample_fmt s16p -movflags +use_metadata_tags \
    -metadata "iTunSMPB=$smpb" gapless_smpb.m4a
$FF -i m_music_44_2_16.wav -f s16le gapless_smpb.m4a.ref
printf 'codec=alac\ndepth=16\nchannels=2\nrate=44100\nframes=%s\nskip=%s\nffcount=skip\n' \
    "$count" "$delay" > gapless_smpb.m4a.info

echo "== speed"
master m_speed_44.wav music 300 44100 2 16
enc speed_44_2_16.m4a m_speed_44.wav
master m_speed_96.wav music 300 96000 2 24
enc speed_96_2_24.m4a m_speed_96.wav
rm -f m_speed_44.wav m_speed_96.wav

echo "== other codecs in MP4 (for lj-mp4)"
other() { # OUT CODEC [ffmpeg args before OUT]
    out=$1 codec=$2
    shift 2
    $FF "$@" "$out"
    n=$(ffprobe -v error -select_streams a:0 -count_packets -show_entries stream=nb_read_packets \
        -of default=nw=1:nk=1 "$out")
    asc=$(ffprobe -v error -select_streams a:0 -show_entries stream=extradata -show_data \
        -of default "$out" | sed -n 's/^[0-9a-f]\{8\}: \(\([0-9a-f]\{2,4\} \)*\).*/\1/p' | tr -d ' \n')
    rate=$(ffprobe -v error -select_streams a:0 -show_entries stream=sample_rate -of default=nw=1:nk=1 "$out")
    printf 'codec=%s\npackets=%s\nasc=%s\nrate=%s\n' "$codec" "$n" "$asc" "$rate" > "$out.info"
}
other aac_44_2.m4a aac -i m_music_44_2_16.wav -c:a aac -b:a 128k
other aac_48_1.mp4 aac -i m_ch1_16.wav -c:a aac -b:a 64k -ar 48000
other aac_faststart.m4a aac -i m_music_44_2_16.wav -c:a aac -movflags +faststart
other aac_frag.mp4 aac -i m_music_44_2_16.wav -c:a aac -movflags frag_keyframe+empty_moov+default_base_moof -frag_duration 200000
other aac_6ch.m4a aac -i m_ch6_16.wav -c:a aac
other aac_mov.mov aac -i m_music_44_2_16.wav -c:a aac -f mov
other aac_8k.m4a aac -i m_rate_8000.wav -c:a aac
other mp2_44.mp4 mp2 -i m_music_44_2_16.wav -c:a mp2
other aac_video.mp4 aac -f lavfi -i "testsrc=size=64x48:rate=10:duration=3" -i m_music_44_2_16.wav \
    -map 0:v -map 1:a -c:v mpeg4 -c:a aac -shortest

ls | wc -l
du -sh .
