#!/usr/bin/env bash
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
#
# Records the null sink while the player plays the test list (make-test-music.sh with DURATION=4,
# then make-gapless-music.sh): an aplay reference tone first, then a double-click on the first row
# plays the whole list in order (7 tones of 4 s, the 6 gapless pairs of 5 s, the 20 s seek file);
# 6 s into the seek file the seek bar is clicked at 10 s, then Pause and Play.
# Expected: tones 660 440 330 550 880 770 990, pairs 600 700 800 900 1100 1200 each 5 s without a
# break, the seek file 300 Hz.., after the seek 800 850 900 950, pause (silence), 1000.. to 1250.
# Writes <out>.wav, <out>.log (action times in seconds from the start of the recording) and
# screenshots <out>-*.png. Positions are for the window at its default place on the 1280x1000
# screen; override them with the variables below.
# Usage: player-scenario.sh /shots/run1
set -euo pipefail
. "$HOME/session.env"
out=$1
ROW0_Y=${ROW0_Y:-129}
PLAY_X=${PLAY_X:-507}
BAR_Y=${BAR_Y:-932}
SEEK_X0=${SEEK_X0:-410}  # the seek bar's left end
SEEK_X1=${SEEK_X1:-780}  # its right end
SEEK_Y=${SEEK_Y:-900}

ffmpeg -loglevel error -y -f lavfi -i "sine=frequency=1000:duration=1:sample_rate=44100" /tmp/ref1k.wav
parecord -d auto_null.monitor --file-format=wav "$out.wav" &
rec=$!
t0=$(date +%s.%N)
: >"$out.log"
now() { awk -v a="$(date +%s.%N)" -v b="$t0" 'BEGIN { printf "%.2f", a - b }'; }
mark() { echo "$(now) $*" | tee -a "$out.log"; }
at() { while awk -v n="$(now)" -v t="$1" 'BEGIN { exit !(n < t) }'; do sleep 0.02; done; }
click() { xdotool mousemove "$1" "$2" click 1; }

at 3;  mark "aplay 1000 Hz reference (1 s)"; aplay -q /tmp/ref1k.wav &
at 6;  mark "double-click row 0: the list from MP3 660"; xdotool mousemove 500 "$((ROW0_Y + 24))" click --repeat 2 --delay 80 1
at 9;  import -window root "$out-playing.png"
at 70; mark "click the seek bar at 10 s of 20"; click "$(( (SEEK_X0 + SEEK_X1) / 2 ))" "$SEEK_Y"
at 72; import -window root "$out-seeked.png"
at 74; mark "click Pause"; click "$PLAY_X" "$BAR_Y"
at 75; import -window root "$out-paused.png"
at 77; mark "click Play (resume)"; click "$PLAY_X" "$BAR_Y"
at 86; mark "stop recording"; import -window root "$out-end.png"
kill -INT $rec; wait $rec || true
