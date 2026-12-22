#!/bin/sh
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
#
# Generates the test corpus for lj-codec-aac into $LJ_AAC_FIXTURES. Encoders and the reference
# decoder are used only as external programs: ffmpeg (its native `aac` encoder and decoder) and
# fdkaac (the Fraunhofer encoder's command-line front end). Install fdkaac in the check container
# as root:  apt-get install -y fdkaac
# Without fdkaac (a Mac has none) its files, *fdk*, are left out and named.
# Run from the workspace (desktop/):
#   LJ_AAC_FIXTURES=/tmp/ljaac sh crates/lj-codec-aac/tests/make-fixtures.sh
# Apple's encoder (afconvert, macOS only) is optional: files made on a Mac by
# tests/make-apple-fixtures.sh and copied into $LJ_AAC_FIXTURES are picked up like the others.
#
# For every stream NAME (.m4a / .mp4 / .mov / .aac) the references are:
#   NAME.ffmpeg.f32      `ffmpeg -ignore_editlist 1 -flags2 +skip_manual`: every decoded sample of
#                        every access unit, nothing trimmed, interleaved float little-endian
#   NAME.ffmpegtrim.f32  ffmpeg's default decode, with the container's gapless trims applied
#   NAME.ffmpeg.src      the stream NAME.ffmpeg.f32 was decoded from, for the tests to compare: a
#                        stream encoded again needs new references
#   NAME.master          the WAV the encoder was given (length and alignment checks)
# The name's first word is its category: lc and sig (ffmpeg's encoder), fdklc (fdkaac), short,
# applelc, applehe, applehev2 (afconvert); long_* are for the speed tests. Damaged variants are
# made by the tests themselves.
set -eu

OUT=${LJ_AAC_FIXTURES:?set LJ_AAC_FIXTURES to the output directory}
mkdir -p "$OUT"
cd "$OUT"
FF="ffmpeg -hide_banner -loglevel error -y"
D=4 # seconds per master

# The test signal: silence, a music-like chord with vibrato, castanet clicks (short windows), a
# sweep, noise, a square plus sine, silence. Channel 1 differs so stereo coding has work to do.
sig() { # CHANNEL(0|1)
    f=$(awk "BEGIN{print 1 + $1 * 0.26}")
    r=$1
    echo "if(lt(t,0.2),0,if(lt(t,1.6),0.25*sin(2*PI*220*$f*t+3*sin(2*PI*5*t))+0.15*sin(2*PI*277.2*t)+0.12*sin(2*PI*329.6*$f*t)+0.05*(random($r)-0.5),if(lt(t,2.3),0.9*exp(-400*mod(t,0.125))*sin(2*PI*3000*$f*t)+0.5*exp(-900*mod(t+0.06,0.125))*sin(2*PI*7000*t),if(lt(t,2.9),0.6*sin(2*PI*(20*(t-2.3)+9000*(t-2.3)*(t-2.3))),if(lt(t,3.3),0.6*(2*random($r)-1),if(lt(t,3.8),0.4*if(lt(mod(t*441,1),0.5),1,-1)+0.4*sin(2*PI*100*$f*t),0))))))"
}

master() { # RATE CHANNELS [SECONDS] -> m_RATE_CH[_S].wav
    s=${3:-$D}
    m=m_$1_$2_$s.wav
    if [ ! -f "$m" ]; then
        if [ "$s" -gt 20 ]; then
            # Long masters (speed tests): the signal repeated.
            if [ "$2" = 1 ]; then e="$(sig 0 | sed 's/(t,/(mod(t,4),/g')"; else e="$(sig 0 | sed 's/(t,/(mod(t,4),/g')|$(sig 1 | sed 's/(t,/(mod(t,4),/g')"; fi
        elif [ "$2" = 1 ]; then e="$(sig 0)"; else e="$(sig 0)|$(sig 1)"; fi
        $FF -f lavfi -i "aevalsrc='$e':s=$1:d=$s" -c:a pcm_s16le -map_metadata -1 \
            -fflags +bitexact -flags:a +bitexact "$m"
    fi
    echo "$m"
}

# Single signals, 44.1 kHz stereo, 3 s.
signal() { # KIND -> s_KIND.wav
    m=s_$1.wav
    case $1 in
        sine) e="0.5*sin(2*PI*1000*t)|0.5*sin(2*PI*1500*t)" ;;
        lowsine) e="0.7*sin(2*PI*55*t)|0.7*sin(2*PI*80*t)" ;;
        sweep) e="0.5*sin(2*PI*(20*t+3330*t*t))|0.5*sin(2*PI*(20*t+3330*t*t)+1)" ;;
        noise) e="0.5*(2*random(0)-1)|0.5*(2*random(1)-1)" ;;
        transients) e="0.9*exp(-300*mod(t,0.2))*(2*random(0)-1)|0.9*exp(-300*mod(t+0.1,0.2))*(2*random(1)-1)" ;;
        speech) e="0.4*pow(max(0,sin(2*PI*3*t)),2)*(sin(2*PI*(120+20*sin(2*PI*0.7*t))*t)+0.6*sin(2*PI*700*t)*sin(2*PI*120*t)+0.4*sin(2*PI*1200*t)*sin(2*PI*240*t))+0.08*gt(sin(2*PI*1.3*t),0.9)*(2*random(0)-1)|0.3*pow(max(0,sin(2*PI*3*t+1)),2)*sin(2*PI*150*t)" ;;
        music) e="0.2*sin(2*PI*261.6*t)+0.2*sin(2*PI*329.6*t)+0.2*sin(2*PI*392*t)+0.15*exp(-8*mod(t,0.5))*sin(2*PI*65.4*t)+0.1*exp(-40*mod(t,0.25))*(2*random(0)-1)|0.2*sin(2*PI*196*t)+0.2*sin(2*PI*293.7*t)+0.2*sin(2*PI*349.2*t)+0.15*exp(-8*mod(t+0.25,0.5))*sin(2*PI*98*t)" ;;
        silence) e="0|0" ;;
        loud) e="0.99*if(lt(mod(t*100,1),0.5),1,-1)|0.99*sin(2*PI*3000*t)" ;;
    esac
    [ -f "$m" ] || $FF -f lavfi -i "aevalsrc='$e':s=44100:d=3" -c:a pcm_s16le -map_metadata -1 \
        -fflags +bitexact -flags:a +bitexact "$m"
    echo "$m"
}

refs() { # NAME MASTER
    case $1 in
        *.aac) raw="-flags2 +skip_manual" ;;
        *) raw="-ignore_editlist 1 -flags2 +skip_manual" ;;
    esac
    rm -f "$1.ffmpeg.src"
    $FF $raw -i "$1" -f f32le -c:a pcm_f32le "$1.ffmpeg.f32"
    $FF -i "$1" -f f32le -c:a pcm_f32le "$1.ffmpegtrim.f32"
    cp "$1" "$1.ffmpeg.src"
    if [ ! -f "$1.master" ] || [ "$(cat "$1.master")" != "$2" ]; then echo "$2" > "$1.master"; fi
}

ffenc() { # NAME MASTER ARGS...
    n=$1; src=$2; shift 2
    case $n in
        *.aac) $FF -i "$src" -c:a aac "$@" -f adts "$n" ;;
        *) $FF -i "$src" -c:a aac "$@" "$n" ;;
    esac
    refs "$n" "$src"
}

fdk() { # NAME MASTER ARGS...
    n=$1; src=$2; shift 2
    if ! command -v fdkaac > /dev/null; then echo "no fdkaac: $n is left out"; return; fi
    fdkaac --silent "$@" -o "$n" "$src"
    refs "$n" "$src"
}

# ---- ffmpeg AAC-LC: every sample rate, mono and stereo.
for r in 8000 11025 12000 16000 22050 24000 32000 44100 48000 64000 88200 96000; do
    for c in 1 2; do
        m=$(master $r $c)
        b=$(( c * (r < 16000 ? 24 : r < 32000 ? 48 : 64) ))
        ffenc lc_${r}_${c}.m4a "$m" -b:a ${b}k
    done
done
m=$(master 44100 2)
m1=$(master 44100 1)
# Bitrates, VBR, the coders and every tool switched on and off; ADTS, MOV, faststart, fragments.
for b in 16 32 96 192 320; do ffenc lc_cbr${b}.m4a "$m" -b:a ${b}k; done
for q in 0.3 1 2; do ffenc lc_vbr${q}.m4a "$m" -q:a $q; done
ffenc lc_fast.m4a "$m" -aac_coder fast -b:a 128k
ffenc lc_twoloop.m4a "$m" -aac_coder twoloop -b:a 128k
ffenc lc_nopns.m4a "$m" -aac_pns 0 -b:a 64k
ffenc lc_pns.m4a "$m" -aac_pns 1 -b:a 48k
ffenc lc_is.m4a "$m" -aac_is 1 -b:a 48k
ffenc lc_nois.m4a "$m" -aac_is 0 -aac_pns 0 -b:a 48k
ffenc lc_ms.m4a "$m" -aac_ms 1 -b:a 96k
ffenc lc_noms.m4a "$m" -aac_ms 0 -aac_pns 0 -b:a 96k
ffenc lc_tns.m4a "$m" -aac_tns 1 -b:a 128k
ffenc lc_notns.m4a "$m" -aac_tns 0 -aac_pns 0 -b:a 128k
ffenc lc_mono_pns.m4a "$m1" -aac_pns 1 -b:a 32k
ffenc lc_adts.aac "$m" -b:a 128k
ffenc lc_adts_mono.aac "$m1" -b:a 64k
ffenc lc_faststart.m4a "$m" -b:a 128k -movflags +faststart
ffenc lc_mov.mov "$m" -b:a 128k
ffenc lc_frag.mp4 "$m" -b:a 128k -movflags +frag_keyframe+empty_moov+default_base_moof -frag_duration 500000
ffenc lc_frag_ff.mp4 "$m" -b:a 96k -movflags +frag_keyframe+empty_moov -frag_duration 300000
# Very short streams: one frame, a few frames, ten milliseconds.
for s in 0.01 0.03 0.1; do
    $FF -f lavfi -i "sine=f=440:r=44100:d=$s" -c:a pcm_s16le -fflags +bitexact -flags:a +bitexact m_short_$s.wav
    ffenc short_$s.m4a m_short_$s.wav -b:a 96k
    fdk short_fdk_$s.m4a m_short_$s.wav -p 2 -b 96000 -G 2
done
ffenc short_0.03.aac m_short_0.03.wav -b:a 96k

# ---- fdkaac: LC CBR/VBR, ADTS with and without CRC, the gapless flavours. (The fdk-aac library
# Debian ships has no SBR or PS: HE-AAC files come from Apple's encoder, below.)
fdk fdklc_cbr128.m4a "$m" -p 2 -b 128000
fdk fdklc_cbr32.m4a "$m" -p 2 -b 32000
for v in 1 3 5; do fdk fdklc_vbr$v.m4a "$m" -p 2 -m $v; done
fdk fdklc_mono.m4a "$m1" -p 2 -b 48000
fdk fdklc_48k.m4a "$(master 48000 2)" -p 2 -b 160000
fdk fdklc_adts.aac "$m" -p 2 -b 128000 -f 2
fdk fdklc_adts_crc.aac "$m" -p 2 -b 128000 -f 2 -C
fdk fdklc_g0.m4a "$m" -p 2 -b 128000 -G 0
fdk fdklc_g1.m4a "$m" -p 2 -b 128000 -G 1
fdk fdklc_moovfirst.m4a "$m" -p 2 -b 128000 -G 2 --moov-before-mdat

# ---- The signal set through ffmpeg's LC encoder.
for k in sine lowsine sweep noise transients speech music silence loud; do
    s=$(signal $k)
    ffenc sig_${k}_lc.m4a "$s" -b:a 128k
done
# Masters the Apple step (tests/make-apple-fixtures.sh, on a Mac) encodes.
(master 32000 2) > /dev/null
(master 48000 2) > /dev/null
(master 24000 2) > /dev/null

# ---- Files from Apple's encoder copied in: references for them, made anew every time (the
# encoder does not always give the same packets for the same sound, so older references may be of
# another encode). Their masters are named in NAME.master by the Apple step.
for n in apple*.m4a apple*.aac; do
    [ -f "$n" ] || continue
    refs "$n" "$(cat "$n.master")"
done

# ---- Not ours, or AAC this decoder refuses (open tests only; no references). Newer ffmpegs no
# longer write the Main and LTP profiles: those files are then left out.
$FF -i "$m" -c:a alac other_alac.m4a
$FF -i "$m" -c:a mp2 -b:a 192k other_mp2.mp4 || true
$FF -f lavfi -i testsrc=d=1:s=64x48:r=10 -c:v mpeg4 other_video.mp4
$FF -i "$m" -c:a aac -profile:a aac_main -b:a 128k refused_main.m4a || rm -f refused_main.m4a
$FF -i "$m" -c:a aac -profile:a aac_ltp -strict -2 -b:a 128k refused_ltp.m4a || rm -f refused_ltp.m4a
$FF -i "$m" -c:a aac -profile:a aac_main -b:a 128k -f adts refused_main.aac || rm -f refused_main.aac

# ---- Five minutes for the speed tests (not compared sample by sample, see the tests).
ml=$(master 44100 2 300)
$FF -i "$ml" -c:a aac -b:a 128k long_lc.m4a
echo "$ml" > long_lc.m4a.master

ls "$OUT" | grep -cE '\.(m4a|mp4|mov|aac)$'
