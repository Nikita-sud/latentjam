#!/usr/bin/env bash
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
#
# Starts the fake desktop inside the container: X display :99, a window manager, a D-Bus session
# (for the folder-dialog portal) and PulseAudio with only a null sink. Writes the D-Bus address to
# ~/session.env so later `docker exec` shells can source it.
set -euo pipefail
Xvfb :99 -screen 0 1280x1000x24 -nolisten tcp >/tmp/xvfb.log 2>&1 &
for _ in $(seq 50); do xdpyinfo -display :99 >/dev/null 2>&1 && break; sleep 0.1; done
openbox >/tmp/openbox.log 2>&1 &
eval "$(dbus-launch --sh-syntax)"
cat >"$HOME/session.env" <<EOF
export DISPLAY=:99
export DBUS_SESSION_BUS_ADDRESS='$DBUS_SESSION_BUS_ADDRESS'
export XDG_CURRENT_DESKTOP=GNOME
export XDG_RUNTIME_DIR=/tmp/xdg-runtime
EOF
mkdir -p /tmp/xdg-runtime && chmod 700 /tmp/xdg-runtime
# shellcheck disable=SC1091
. "$HOME/session.env"
# No real sound card exists here: load only a null sink, whose monitor can be recorded.
pulseaudio --start -n --exit-idle-time=-1 \
    -L "module-null-sink sink_name=auto_null" -L "module-native-protocol-unix" \
    -L "module-always-sink" >/tmp/pulse.log 2>&1
pactl set-default-sink auto_null
echo "session up: $(pactl info | grep 'Default Sink')"
