#!/bin/sh
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
#
# Renders the Linux icons from branding/logo.svg (the mark the phone, Windows and macOS icons are
# made of) into icons/hicolor/<size>x<size>/apps/latentjam.png beside this script. The PNGs are
# committed, so packaging needs no SVG renderer; run this again after a change of the logo.
# package.sh installs the logo itself as the scalable icon.
#
#   tools/desktop/linux/make-icons.sh
#
# Needs rsvg-convert (librsvg), the renderer desktop/tools/windows-resources/make_resources.py
# uses for the Windows icon, on the developer's machine only.
set -eu

here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../../.." && pwd)"
logo="$repo/branding/logo.svg"

# The sizes desktops ask for in menus, panels, task switchers and the media controls.
for size in 16 22 24 32 48 64 128 256 512; do
    dir="$here/icons/hicolor/${size}x${size}/apps"
    mkdir -p "$dir"
    rsvg-convert -w "$size" -h "$size" -o "$dir/latentjam.png" "$logo"
    echo "$dir/latentjam.png"
done
