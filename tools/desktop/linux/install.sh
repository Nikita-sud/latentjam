#!/bin/sh
# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
#
# Installs LatentJam from this unpacked archive for the current user, without administrator
# rights: into ~/.local, or into the prefix given.
#
#   ./install.sh [--prefix DIR]
#
# Copies bin/latentjam, the launcher (share/applications/latentjam.desktop), the icons, the
# licence files and, when the archive has them, the models (share/latentjam/ml), then refreshes
# the desktop's file-type and icon lists when their tools are installed. The launcher starts the
# program by its full path, so the prefix's bin folder need not be in PATH. A desktop finds the
# launcher only under one of its data folders: ~/.local/share (the default prefix) or a folder in
# XDG_DATA_DIRS. Installing again replaces the program and the models; the library and settings
# (~/.local/share/latentjam, ~/.cache/latentjam) are not touched. uninstall.sh removes it again.
set -eu

here="$(cd "$(dirname "$0")" && pwd)"
prefix="$HOME/.local"
while [ $# -gt 0 ]; do
    case "$1" in
        --prefix)
            [ $# -ge 2 ] || { echo "--prefix needs a folder" >&2; exit 2; }
            prefix="$2"; shift ;;
        -h|--help) sed -n '4,16p' "$0"; exit 0 ;;
        *) echo "unknown argument: $1" >&2; exit 2 ;;
    esac
    shift
done
case "$prefix" in
    /*) ;;
    *) prefix="$(pwd)/$prefix" ;;
esac
# PATH and the launcher name the folder without a slash at its end ("/" itself becomes empty).
while [ "${prefix%/}" != "$prefix" ]; do prefix="${prefix%/}"; done
[ -x "$here/bin/latentjam" ] || { echo "no bin/latentjam beside $0" >&2; exit 1; }

share="$prefix/share"
mkdir -p "$prefix/bin" "$share/applications" "$share/licenses/latentjam"

# The program: a copy written beside the old one, then moved over it, so a running copy keeps
# its file.
cp "$here/bin/latentjam" "$prefix/bin/.latentjam.new"
chmod 755 "$prefix/bin/.latentjam.new"
mv -f "$prefix/bin/.latentjam.new" "$prefix/bin/latentjam"

# The launcher, starting the program by its full path. A path the launcher's Exec key would need
# quoting for keeps the bare name, which then has to be found in PATH.
exe="$prefix/bin/latentjam"
launcher_by_path=yes
case "$exe" in
    *[!A-Za-z0-9/._+-]*)
        launcher_by_path=no
        echo "note: $exe has characters a launcher must quote; the launcher runs 'latentjam' from PATH" >&2
        cp "$here/share/applications/latentjam.desktop" "$share/applications/latentjam.desktop" ;;
    *)
        sed "s|^Exec=latentjam |Exec=$exe |" "$here/share/applications/latentjam.desktop" \
            > "$share/applications/latentjam.desktop" ;;
esac
chmod 644 "$share/applications/latentjam.desktop"

# The icons, every size the archive has.
for icon in "$here"/share/icons/hicolor/*/apps/latentjam.*; do
    [ -f "$icon" ] || continue
    rel="${icon#"$here/"}"
    mkdir -p "$prefix/$(dirname "$rel")"
    cp "$icon" "$prefix/$rel"
    chmod 644 "$prefix/$rel"
done

for f in "$here"/share/licenses/latentjam/*; do
    cp "$f" "$share/licenses/latentjam/"
done
chmod 644 "$share/licenses/latentjam"/*

# The models and data packs, replacing older ones. They sit in share/latentjam/ml, which under
# ~/.local is inside the program's data folder; only ml is replaced there.
rm -rf "$share/latentjam/ml"
if [ -d "$here/share/latentjam/ml" ]; then
    mkdir -p "$share/latentjam/ml"
    cp "$here"/share/latentjam/ml/* "$share/latentjam/ml/"
    chmod 644 "$share/latentjam/ml"/*
fi

# The desktop's lists. update-desktop-database writes the prefix's mimeinfo.cache, which file
# managers read for "Open With". An icon cache is written only where the icon theme has its
# index (a system-like prefix): a cache in ~/.local/share/icons would hide icons other programs
# install there later without writing it again. The folder's new time tells the desktop to look.
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database -q "$share/applications" || true
fi
touch "$share/icons/hicolor"
if [ -f "$share/icons/hicolor/index.theme" ] && command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -q -t "$share/icons/hicolor" || true
fi

echo "installed into ${prefix:-/}"
# A terminal finds `latentjam` only when the prefix's bin folder is in PATH (on Ubuntu ~/.profile
# adds ~/.local/bin only if it existed at login). Said, not changed: no shell profile is edited.
case ":$PATH:" in
    *":$prefix/bin:"*|*":$prefix/bin/:"*) ;;
    *)
        if [ "$launcher_by_path" = yes ]; then
            echo "note: $prefix/bin is not in PATH: start LatentJam from the applications menu, or as $exe"
        else
            echo "note: $prefix/bin is not in PATH, which the applications menu needs here: add it, or start LatentJam as $exe"
        fi ;;
esac
