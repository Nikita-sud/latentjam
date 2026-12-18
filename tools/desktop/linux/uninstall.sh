#!/bin/sh
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
#
# Removes what install.sh put into ~/.local, or into the prefix given.
#
#   ./uninstall.sh [--prefix DIR]
#
# Removes the program, the launcher, the icons, the licence files and the models, then refreshes
# the desktop's file-type and icon lists when their tools are installed. The library and
# settings (~/.local/share/latentjam apart from its ml folder, ~/.cache/latentjam) stay, and so
# do the shared folders (bin, share/applications, share/icons) other programs use too.
set -eu

prefix="$HOME/.local"
while [ $# -gt 0 ]; do
    case "$1" in
        --prefix)
            [ $# -ge 2 ] || { echo "--prefix needs a folder" >&2; exit 2; }
            prefix="$2"; shift ;;
        -h|--help) sed -n '4,12p' "$0"; exit 0 ;;
        *) echo "unknown argument: $1" >&2; exit 2 ;;
    esac
    shift
done
case "$prefix" in
    /*) ;;
    *) prefix="$(pwd)/$prefix" ;;
esac
share="$prefix/share"

rm -f "$prefix/bin/latentjam" "$share/applications/latentjam.desktop"
rm -f "$share"/icons/hicolor/*/apps/latentjam.png "$share"/icons/hicolor/*/apps/latentjam.svg
rm -rf "$share/licenses/latentjam" "$share/latentjam/ml"
# Under ~/.local this is the program's data folder: removed only when nothing else is in it.
rmdir "$share/latentjam" 2>/dev/null || true

if command -v update-desktop-database >/dev/null 2>&1 && [ -d "$share/applications" ]; then
    update-desktop-database -q "$share/applications" || true
fi
if [ -d "$share/icons/hicolor" ]; then
    touch "$share/icons/hicolor"
    if [ -f "$share/icons/hicolor/index.theme" ] && command -v gtk-update-icon-cache >/dev/null 2>&1; then
        gtk-update-icon-cache -q -t "$share/icons/hicolor" || true
    fi
fi

echo "removed LatentJam from $prefix"
