#!/bin/bash
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
#
# Generates the test corpus for lj-codec-opus into $LJ_OPUS_FIXTURES with ffmpeg (libopus
# encoder) and opusenc (opus-tools), used only as external programs, plus tests/oggtool.py for
# header/page rewrites. References come from the libopus reference decoder built in $LJ_OPUS_REF
# (an unpacked, configured and built libopus 1.3.1 tree; see README.md), through two small
# test-only C programs this script compiles into $LJ_OPUS_FIXTURES/.tools:
#   ofref    libopusfile ($LJ_OPUS_REF's own when tests/ref/build.sh made it, else the system
#            package) over $LJ_OPUS_REF's libopus: Ogg Opus -> f32le, stream
#            channel order, pre-skip, end trimming and output gain applied as RFC 7845 says
#   refdemo  opus_demo's decode loop with deterministic loss options (mirrors
#            examples/opus_demo.rs)
# Per NAME.opus:
#   NAME.opus.f32   reference decode (ofref)              NAME.opus.ref  "total=.. pcm_total=.."
#   NAME.opus.near.f32  decode by the libopus inside ffmpeg (any version and build, so only close
#                   to the reference; in ffmpeg's channel order, which is this crate's too)
#   NAME.opus.bit   packets in opus_demo's .bit format (one-stream files only)
#   NAME.opus.len   frames (48 kHz) of the master the file was encoded from (when exact)
#   NAME.opus.probe ffprobe's duration                    NAME.opus.opusinfo  opusinfo's report
# Special names: chain_* (chained), chainch_* (second link changes channels: reference is the
# first link), cut_* (cut mid-page), drop_* (pages dropped; NAME.opus.full is the intact file),
# shift_* (stream starts mid-way), gain_* (non-zero output gain), speed_* (5 min, timing only).
# Needs: apt-get install ffmpeg opus-tools libopusfile-dev python3 gcc
# Without LJ_OPUS_REF the same files are made with no reference decode (.f32, .ref, .plcref.f32):
# every test of tests/fixtures.rs but the bit-for-bit comparison still runs.
# Without opusenc ffmpeg's libopus encodes its files, with the nearest options (no DTX, and rates
# libopus does not take go through ffmpeg's resampler, so those files have no .len).
# Run inside the container:
#   LJ_OPUS_FIXTURES=/tmp/ljopus LJ_OPUS_REF=/tmp/ref/ref-nofma bash make-fixtures.sh
set -eu

OUT=${LJ_OPUS_FIXTURES:?set LJ_OPUS_FIXTURES to the output directory}
REF=${LJ_OPUS_REF:-}
HERE=$(cd "$(dirname "$0")" && pwd)
TOOL="python3 -I $HERE/oggtool.py"
mkdir -p "$OUT/.tools" "$OUT/.wav"
cd "$OUT"
FF="ffmpeg -hide_banner -loglevel error -y"
D=4

cat > .tools/ofref.c <<'EOF'
#include <stdio.h>
#include <stdlib.h>
#include <opusfile.h>
int main(int argc,char **argv){
  int err; OggOpusFile *of=op_open_file(argv[1],&err); if(!of){fprintf(stderr,"open %d\n",err);return 1;}
  FILE *o=fopen(argv[2],"wb"); static float buf[5760*8*2]; long long tot=0;
  for(;;){ int l; int n=op_read_float(of,buf,5760*8*2,&l); if(n==OP_HOLE) continue; if(n<=0)break;
    fwrite(buf,4,(size_t)n*op_channel_count(of,l),o); tot+=n; }
  printf("total=%lld pcm_total=%lld links=%d ch=%d\n",tot,(long long)op_pcm_total(of,-1),op_link_count(of),op_channel_count(of,-1));
  fclose(o); op_free(of); return 0; }
EOF
cat > .tools/refdemo.c <<'EOF'
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "opus.h"
static unsigned be32(const unsigned char *b){return ((unsigned)b[0]<<24)|((unsigned)b[1]<<16)|((unsigned)b[2]<<8)|b[3];}
int main(int argc, char **argv){
  int rate=atoi(argv[2]), ch=atoi(argv[3]); int f32=0,fec=0,le=0,bn=0,bk=0,gain=0; const char *rp=NULL;
  for(int i=4;i<argc-2;i++){
    if(!strcmp(argv[i],"-f32"))f32=1; else if(!strcmp(argv[i],"-inbandfec"))fec=1;
    else if(!strcmp(argv[i],"-lossevery"))le=atoi(argv[++i]);
    else if(!strcmp(argv[i],"-lossburst")){bn=atoi(argv[i+1]);bk=atoi(argv[i+2]);i+=2;}
    else if(!strcmp(argv[i],"-ranges"))rp=argv[++i];
    else if(!strcmp(argv[i],"-gain"))gain=atoi(argv[++i]);
    else {fprintf(stderr,"bad opt %s\n",argv[i]);return 2;}
  }
  FILE *fin=fopen(argv[argc-2],"rb"),*fout=fopen(argv[argc-1],"wb"),*fr=rp?fopen(rp,"w"):NULL;
  int err; OpusDecoder *dec=opus_decoder_create(rate,ch,&err); opus_decoder_ctl(dec,OPUS_SET_GAIN(gain));
  int max=48000*2; short *o16=malloc(max*ch*2); float *of=malloc(max*ch*4);
  static unsigned char data[2][1600]; int len[2]; unsigned er[2]; int toggle=0,lost_prev=1,count=0,usefec=fec,failed=0;
  for(;;){
    unsigned char h[8]; if(fread(h,1,8,fin)!=8)break; len[toggle]=be32(h); er[toggle]=be32(h+4);
    if(len[toggle]>1500||len[toggle]<0)break; if(fread(data[toggle],1,len[toggle],fin)!=(size_t)len[toggle])break;
    int n=count+1; int lost=len[toggle]==0||(le>0&&n%le==0)||(bn>0&&n%bn<bk);
    int os; if(lost)opus_decoder_ctl(dec,OPUS_GET_LAST_PACKET_DURATION(&os)); else os=max;
    if(count>=usefec){
      const unsigned char *p; int pl, ff;
      if(fec){ if(lost_prev){opus_decoder_ctl(dec,OPUS_GET_LAST_PACKET_DURATION(&os)); p=lost?NULL:data[toggle]; pl=len[toggle]; ff=1;}
               else {os=max; p=data[1-toggle]; pl=len[1-toggle]; ff=0;} }
      else { p=lost?NULL:data[toggle]; pl=len[toggle]; ff=0; }
      int ret = f32? opus_decode_float(dec,p,pl,of,os,ff) : opus_decode(dec,p,pl,o16,os,ff);
      if(ret>0){ if(f32)fwrite(of,4,ret*ch,fout); else fwrite(o16,2,ret*ch,fout);} else fprintf(stderr,"error decoding frame: %d\n",ret);
    }
    unsigned dr; opus_decoder_ctl(dec,OPUS_GET_FINAL_RANGE(&dr)); if(fr)fprintf(fr,"%08x\n",dr);
    if(er[toggle^usefec]!=0&&!lost&&!lost_prev&&dr!=er[toggle^usefec]){fprintf(stderr,"Range mismatch frame %d\n",count);failed=1;break;}
    lost_prev=lost; count++; toggle=(toggle+usefec)&1;
  }
  fclose(fout); if(fr)fclose(fr); return failed;
}
EOF
if [ -n "$REF" ]; then
    if [ -e "$REF/.libs/libopusfile.a" ]; then # tests/ref/build.sh made it
        gcc -O2 -I"$REF/include" -o .tools/ofref .tools/ofref.c "$REF/.libs/libopusfile.a" "$REF/.libs/libopus.a" -lm
    else
        gcc -O2 -I/usr/include/opus -o .tools/ofref .tools/ofref.c -lopusfile -lopus
    fi
    gcc -O2 -I"$REF/include" -o .tools/refdemo .tools/refdemo.c "$REF/.libs/libopus.a" -lm
else
    echo "LJ_OPUS_REF is not set: no reference decodes"
fi

# Test signals (lavfi), D seconds. "speech": a voiced buzz with a gliding pitch and moving
# formants, cut into syllables with pauses; "music": chords, tremolo, a sweep and clicks.
sig() {
    d=${2:-$D}
    case "$1" in
        sine)    echo "aevalsrc=0.5*sin(2*PI*440*t)|0.4*sin(2*PI*660*t):d=$d" ;;
        sweep)   echo "aevalsrc=0.7*sin(2*PI*(20+2400*t)*t)|0.7*sin(2*PI*(20+2000*t)*t):d=$d" ;;
        noise)   echo "anoisesrc=color=white:amplitude=0.5:seed=7:duration=$d" ;;
        pink)    echo "anoisesrc=color=pink:amplitude=0.5:seed=11:duration=$d" ;;
        clicks)  echo "aevalsrc=0.9*exp(-400*mod(t\,0.11))*lt(mod(t\,0.11)\,0.02)*sin(2*PI*6000*t)|0.8*exp(-300*mod(t+0.05\,0.13))*lt(mod(t+0.05\,0.13)\,0.03)*sin(2*PI*3000*t):d=$d" ;;
        speech)  echo "aevalsrc=0.5*lt(mod(t\,0.31)\,0.22)*gt(mod(t\,1.7)\,0.25)*(sin(2*PI*(120+30*sin(2*PI*1.3*t))*t)+0.6*sin(2*PI*(600+300*sin(2*PI*2.1*t))*t)*sin(2*PI*(120+30*sin(2*PI*1.3*t))*t)+0.3*sin(2*PI*(1800+500*sin(2*PI*0.9*t))*t)*sin(2*PI*(120+30*sin(2*PI*1.3*t))*t)+0.05*(random(3)-0.5)):d=$d" ;;
        music)   echo "aevalsrc=0.25*sin(2*PI*220*t)+0.18*sin(2*PI*277.2*t)*sin(2*PI*0.7*t)+0.12*sin(2*PI*329.6*t)+0.1*sin(2*PI*(80+1500*t)*t)+0.5*exp(-60*mod(t\,0.37))*sin(2*PI*2500*t)*lt(mod(t\,0.37)\,0.08)+0.02*(random(1)-0.5)|0.22*sin(2*PI*196*t)+0.15*sin(2*PI*440*t)*sin(2*PI*0.3*t)+0.4*exp(-80*mod(t+0.1\,0.29))*sin(2*PI*4100*t)+0.03*(random(2)-0.5):d=$d" ;;
        silence) echo "aevalsrc=0|0:d=$d" ;;
    esac
}

# master NAME SIGNAL RATE CHANNELS [SECONDS]: 16-bit WAV; extra channels get their own mixes.
master() {
    name=$1 s=$2 rate=$3 ch=$4 secs=${5:-$D}
    [ -e ".wav/$name" ] && return 0
    i=0 pan=""
    while [ "$i" -lt "$ch" ]; do
        src=$((i % 2))
        g=$(awk "BEGIN{printf \"%.3f\", 1 - $i * 0.09}")
        pan="${pan}${pan:+|}c$i=$g*c$src"
        i=$((i + 1))
    done
    case $ch in 1) lay=mono ;; 2) lay=stereo ;; 3) lay=3.0 ;; 4) lay=quad ;; 6) lay=5.1 ;; 8) lay=7.1 ;; *) lay=${ch}c ;; esac
    $FF -f lavfi -i "$(sig "$s" "$secs")" -af "aformat=channel_layouts=stereo,aresample=$rate,pan=$lay|$pan" \
        -ar "$rate" -c:a pcm_s16le -map_metadata -1 ".wav/$name"
}

# frames (48 kHz) of a master, when its rate divides into 48 kHz exactly
frames48() {
    n=$(ffprobe -v error -select_streams a:0 -show_entries stream=duration_ts,sample_rate -of csv=p=0 "$1" | tr ',' ' ')
    awk -v s="$n" 'BEGIN{split(s,a," "); r=a[1]; d=a[2]; if ((48000*d) % r == 0) print (48000*d)/r}'
}

refs() {
    f=$1
    # libopusfile does not implement mapping family 255: such files get no f32 reference.
    if [ -n "$REF" ]; then
        LD_LIBRARY_PATH="$REF/.libs" .tools/ofref "$f" "$f.f32" > "$f.ref" 2>/dev/null || rm -f "$f.f32" "$f.ref"
    fi
    $FF -c:a libopus -request_sample_fmt flt -i "$f" -f f32le "$f.near.f32"
    ffprobe -v error -show_entries format=duration -of csv=p=0 "$f" > "$f.probe" || true
    if command -v opusinfo > /dev/null; then opusinfo "$f" > "$f.opusinfo" 2>&1 || true; fi
    read -r ch _pre _gain fam _g _n <<< "$($TOOL info "$f")"
    if [ "$fam" = 0 ]; then $TOOL bit "$f" "$f.bit"; fi
}

# ff NAME MASTER [ffmpeg encoder args]
ff() {
    name=$1 m=$2; shift 2
    $FF -i ".wav/$m" -c:a libopus "$@" -map_metadata -1 "$name.opus"
    l=$(frames48 ".wav/$m"); [ -n "$l" ] && echo "$l" > "$name.opus.len"
    refs "$name.opus"
}

# oe_ffmpeg NAME MASTER [opusenc args]: oe for a machine without opusenc.
oe_ffmpeg() {
    name=$1 m=$2; shift 2
    args=()
    while [ $# -gt 0 ]; do
        case "$1" in
            --bitrate) args+=(-b:a "${2}k"); shift ;;
            --framesize) args+=(-frame_duration "$2"); shift ;;
            --comp) args+=(-compression_level "$2"); shift ;;
            --expect-loss) args+=(-packet_loss "$2"); shift ;;
            --hard-cbr) args+=(-vbr off) ;;
            --cvbr) args+=(-vbr constrained) ;;
            --set-ctl-int) if [ "$2" = 4012=1 ]; then args+=(-fec 1); fi; shift ;;
            *) echo "oe_ffmpeg: unknown option $1" >&2; return 1 ;;
        esac
        shift
    done
    ff "$name" "$m" "${args[@]}"
    case "$m" in *_22050_* | *_32000_* | *_44100_* | *_96000_*) rm -f "$name.opus.len" ;; esac
}

# oe NAME MASTER [opusenc args]
oe() {
    name=$1 m=$2; shift 2
    if ! command -v opusenc > /dev/null; then oe_ffmpeg "$name" "$m" "$@"; return; fi
    opusenc --quiet "$@" ".wav/$m" "$name.opus"
    l=$(frames48 ".wav/$m"); [ -n "$l" ] && echo "$l" > "$name.opus.len"
    refs "$name.opus"
}

for s in sine sweep noise pink clicks speech music silence; do
    master "${s}_48k_2.wav" $s 48000 2
    master "${s}_48k_1.wav" $s 48000 1
done
master music_48k_6.wav music 48000 6
master music_48k_8.wav music 48000 8
master music_48k_3.wav music 48000 3
master music_48k_4.wav music 48000 4
for r in 8000 12000 16000 24000; do master "speech_${r}_1.wav" speech $r 1; master "music_${r}_2.wav" music $r 2; done
for r in 22050 32000 44100 96000; do master "music_${r}_2.wav" music $r 2; master "speech_${r}_1.wav" speech $r 1; done
master short10ms.wav music 48000 2 0.01
master short1ms.wav music 48000 2 0.001
master short50ms.wav speech 48000 1 0.05
master short300ms.wav music 48000 2 0.3

# Bitrates 6..510 kbps (stereo music, audio application, VBR).
for b in 6 12 24 32 48 64 96 128 192 256 320 510; do ff "br_music_${b}k" music_48k_2.wav -b:a ${b}k; done
# Applications x signals.
for app in voip audio lowdelay; do
    for s in speech music noise clicks sweep sine; do ff "app_${app}_${s}_2" "${s}_48k_2.wav" -application $app -b:a 48k; done
    ff "app_${app}_speech_1_16k" speech_48k_1.wav -application $app -b:a 16k
done
# SILK and hybrid speech at low rates; mono.
for b in 6 8 10 12 16 20 24 32; do ff "silk_speech_${b}k_1" speech_48k_1.wav -application voip -b:a ${b}k; done
for r in 8000 12000 16000 24000; do ff "rate_speech_${r}" "speech_${r}_1.wav" -application voip -b:a 16k; ff "rate_music_${r}" "music_${r}_2.wav" -b:a 32k; done
# Frame durations, including multi-frame packets (80/100/120 ms).
for fd in 2.5 5 10 20 40 60 80 100 120; do
    ff "fd_${fd}_music_2" music_48k_2.wav -b:a 64k -frame_duration $fd
    ff "fd_${fd}_speech_1" speech_48k_1.wav -application voip -b:a 20k -frame_duration $fd
done
ff fd_2.5_lowdelay_clicks clicks_48k_2.wav -application lowdelay -b:a 96k -frame_duration 2.5
# CBR / constrained VBR.
for v in off constrained; do
    ff "vbr_${v}_music_64k" music_48k_2.wav -b:a 64k -vbr $v
    ff "vbr_${v}_speech_12k" speech_48k_1.wav -application voip -b:a 12k -vbr $v
done
# Complexity.
for c in 0 3 6 10; do ff "comp_${c}_music" music_48k_2.wav -b:a 64k -compression_level $c; ff "comp_${c}_speech" speech_48k_1.wav -application voip -b:a 14k -compression_level $c; done
# In-band FEC (SILK LBRR) with expected loss.
for b in 12 16 24 32; do ff "fec_speech_${b}k" speech_48k_1.wav -application voip -b:a ${b}k -fec 1 -packet_loss 20; done
ff fec_speech_stereo_32k speech_48k_2.wav -application voip -b:a 32k -fec 1 -packet_loss 10
ff fec_music_hybrid_24k music_48k_1.wav -application voip -b:a 24k -fec 1 -packet_loss 30
# Silence and phase inversion off.
ff silence_audio silence_48k_2.wav -b:a 64k
ff silence_voip silence_48k_1.wav -application voip -b:a 16k
ff noinv_music music_48k_2.wav -b:a 48k -apply_phase_inv 0
# Multichannel: 3, 4, 5.1, 7.1 (family 1), and family 255.
ff mc_3ch music_48k_3.wav -b:a 128k -mapping_family 1
ff mc_4ch music_48k_4.wav -b:a 160k -mapping_family 1
ff mc_51 music_48k_6.wav -b:a 256k -mapping_family 1
ff mc_71 music_48k_8.wav -b:a 320k -mapping_family 1
ff mc_51_lowrate music_48k_6.wav -b:a 48k -mapping_family 1
ff mc_255_6ch music_48k_6.wav -b:a 192k -mapping_family 255
ff mc_255_2ch music_48k_2.wav -b:a 64k -mapping_family 255
# opusenc: input rates 8..96 kHz, framesizes, CBR, DTX, FEC, complexity, multichannel.
for r in 8000 12000 16000 22050 24000 32000 44100 96000; do
    oe "oe_rate_music_${r}" "music_${r}_2.wav" --bitrate 64
    oe "oe_rate_speech_${r}" "speech_${r}_1.wav" --bitrate 16
done
for fs in 2.5 5 10 20 40 60; do oe "oe_fs_${fs}" music_48k_2.wav --bitrate 96 --framesize $fs; done
oe oe_hardcbr music_48k_2.wav --bitrate 48 --hard-cbr
oe oe_cvbr speech_48k_1.wav --bitrate 12 --cvbr
oe oe_comp0 music_48k_2.wav --bitrate 64 --comp 0
oe oe_dtx_speech speech_48k_1.wav --bitrate 12 --set-ctl-int 4016=1
oe oe_dtx_silence silence_48k_1.wav --bitrate 12 --set-ctl-int 4016=1
oe oe_fec_speech speech_48k_1.wav --bitrate 20 --expect-loss 25 --set-ctl-int 4012=1
oe oe_510 noise_48k_2.wav --bitrate 510
oe oe_6 music_48k_2.wav --bitrate 6
oe oe_51 music_48k_6.wav --bitrate 256
oe oe_71 music_48k_8.wav --bitrate 384
oe oe_pink pink_48k_2.wav --bitrate 128
# Very short files.
oe short_10ms short10ms.wav --bitrate 64
oe short_1ms short1ms.wav --bitrate 64
oe short_50ms short50ms.wav --bitrate 16
ff short_300ms_ff short300ms.wav -b:a 64k
ff short_10ms_ff short10ms.wav -b:a 64k

# Rewritten files.
rw() { # rw NAME SOURCE oggtool-args...  (references from the rewritten file)
    name=$1 src=$2; shift 2
    $TOOL "$1" "$src.opus" "$name.opus" "${@:2}"
    refs "$name.opus"
}
rw gain_plus6db br_music_96k gain 1536
rw gain_minus10db silk_speech_16k_1 gain -2560
rw gain_mc51 mc_51 gain 768
rw shift_1s br_music_64k shift 48000
rw shift_odd silk_speech_12k_1 shift 12345
rw cut_half br_music_128k cut 0.5
rw cut_073 app_voip_speech_2 cut 0.73
rw cut_mc mc_71 cut 0.61
# Chained: same channels (two links), and a link that changes the channel count.
cat br_music_64k.opus app_voip_speech_2.opus > chain_2links.opus; refs chain_2links.opus
cat silk_speech_16k_1.opus fec_speech_16k.opus oe_rate_speech_8000.opus > chain_3links_mono.opus; refs chain_3links_mono.opus
cat br_music_64k.opus br_music_64k.opus > chain_same.opus; refs chain_same.opus
cat br_music_64k.opus silk_speech_16k_1.opus > chainch_stereo_mono.opus
if [ -n "$REF" ]; then
    cp br_music_64k.opus.f32 chainch_stereo_mono.opus.f32; cp br_music_64k.opus.ref chainch_stereo_mono.opus.ref
fi
# Lost pages (the intact file is kept as NAME.opus.full; no reference decode: opusfile does not
# conceal holes).
# Small pages (ffmpeg -page_duration, in microseconds) make holes of one or a few packets.
ff pg_music_40ms music_48k_2.wav -b:a 64k -page_duration 40000
ff pg_speech_fec_20ms speech_48k_1.wav -application voip -b:a 16k -fec 1 -packet_loss 20 -page_duration 20000
ff pg_hybrid_fec_20ms music_48k_1.wav -application voip -b:a 24k -fec 1 -packet_loss 20 -page_duration 20000
for spec in "drop_music_one pg_music_40ms 7" "drop_music_run pg_music_40ms 20,21,22,23" "drop_music_bigpage br_music_96k 2" \
            "drop_speech_fec pg_speech_fec_20ms 10,30,31,77" "drop_hybrid_fec pg_hybrid_fec_20ms 12,50,51,52" \
            "drop_first oe_fs_20 0" "drop_last br_music_32k -1" "drop_mc mc_51 2"; do
    set -- $spec
    $TOOL droppages "$2.opus" "$1.opus" "$3"
    cp "$2.opus" "$1.opus.full"
done
# Reference concealment for the small-page holes: the same packets lost, decoded by the
# reference with in-band FEC the way opus_demo -inbandfec does it (NAME.opus.plcref.f32: no
# pre-skip removed, and the last packet is never decoded, as in opus_demo).
for spec in "drop_music_one pg_music_40ms 7 2" "drop_music_run pg_music_40ms 20,21,22,23 2" \
            "drop_speech_fec pg_speech_fec_20ms 10,30,31,77 1" "drop_hybrid_fec pg_hybrid_fec_20ms 12,50,51,52 1"; do
    [ -n "$REF" ] || break
    set -- $spec
    $TOOL bitdrop "$2.opus" "$1.opus.lost.bit" "$3"
    .tools/refdemo -d 48000 "$4" -f32 -inbandfec "$1.opus.lost.bit" "$1.opus.plcref.f32"
done
# Speed: 5 minutes of stereo music at 128 kbps and of mono SILK speech.
master speed_music.wav music 48000 2 300
master speed_speech.wav speech 48000 1 300
$FF -i .wav/speed_music.wav -c:a libopus -b:a 128k speed_music_128k.opus
$FF -i .wav/speed_speech.wav -c:a libopus -application voip -b:a 16k speed_speech_silk.opus
$TOOL bit speed_music_128k.opus speed_music_128k.opus.bit
$TOOL bit speed_speech_silk.opus speed_speech_silk.opus.bit
rm -rf .wav
echo "corpus: $(ls "$OUT"/*.opus | wc -l) files in $OUT"
