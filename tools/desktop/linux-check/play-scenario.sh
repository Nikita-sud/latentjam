#!/usr/bin/env bash
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
#
# Records the null sink while clicking through the app: an aplay reference tone first (to measure
# this setup's own output delay), then play / pause / resume / next / skip a failing file / natural
# track end / previous. Expects the app window at the default place with the 7 test tones listed.
# Writes <out>.wav, <out>.log (action times in seconds from the start of the recording) and
# screenshots <out>-*.png.
# Usage: play-scenario.sh /shots/run1
set -euo pipefail
. "$HOME/session.env"
out=$1
row() { echo $((129 + 48 * $1)); } # screen y of list row N with the window at its default place
PLAY_X=507; NEXT_X=579; PREV_X=436; BAR_Y=932

ffmpeg -loglevel error -y -f lavfi -i "sine=frequency=1000:duration=1:sample_rate=44100" /tmp/ref1k.wav
parecord -d auto_null.monitor --file-format=wav "$out.wav" &
rec=$!
t0=$(date +%s.%N)
: >"$out.log"
now() { awk -v a="$(date +%s.%N)" -v b="$t0" 'BEGIN { printf "%.2f", a - b }'; }
mark() { echo "$(now) $*" | tee -a "$out.log"; }
at() { while awk -v n="$(now)" -v t="$1" 'BEGIN { exit !(n < t) }'; do sleep 0.02; done; }
click() { xdotool mousemove "$1" "$2" click 1; }

# The first second of a parecord file can be cut, so the reference tone comes at 3 s.
at 3;  mark "aplay 1000 Hz reference (1 s)"; aplay -q /tmp/ref1k.wav &
at 6;  mark "click row 2 (AAC 330)"; click 500 "$(row 2)"
at 9;  import -window root "$out-playing.png"
at 11; mark "click Pause"; click $PLAY_X $BAR_Y
at 12; import -window root "$out-paused.png"
at 14; mark "click Play (resume)"; click $PLAY_X $BAR_Y
at 17; mark "click Next (Vorbis 550)"; click $NEXT_X $BAR_Y
at 21; mark "click Next (Opus 880 fails -> WAV 770)"; click $NEXT_X $BAR_Y
at 23; import -window root "$out-skipped.png"
at 47; mark "(WAV should have ended at about 41 s and ALAC 990 started)"; import -window root "$out-alac.png"
at 48; mark "click Previous (ALAC past 3 s -> restart)"; click $PREV_X $BAR_Y
at 50; mark "click Previous (ALAC under 3 s -> back to WAV 770)"; click $PREV_X $BAR_Y
at 53; mark "click Pause"; click $PLAY_X $BAR_Y
at 55; import -window root "$out-end.png"
at 56; mark "stop recording"
kill -INT $rec; wait $rec || true
