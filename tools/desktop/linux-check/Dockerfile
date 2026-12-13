# Copyright (c) 2026 LatentJam Project
# SPDX-License-Identifier: Apache-2.0
#
# A Linux desktop without a screen or a sound card, for building and checking the Rust desktop app from any
# machine: a Rust toolchain, a virtual X display, PulseAudio with a null sink that ALSA's default device points
# at (cpal plays through ALSA), a desktop portal for the folder dialog, and the tools that click, take
# screenshots and record what was played. See README.md beside this file.
FROM ubuntu:24.04
ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update && apt-get install -y --no-install-recommends \
        ca-certificates curl build-essential pkg-config git \
        libasound2-dev libxkbcommon-dev libxkbcommon-x11-0 libwayland-dev libx11-dev libx11-xcb1 \
        libxcursor1 libxrandr2 libxi6 libvulkan1 mesa-vulkan-drivers libgl1 libegl1 libgl1-mesa-dri \
        xvfb xdotool imagemagick x11-utils openbox \
        pulseaudio pulseaudio-utils libasound2-plugins alsa-utils \
        fonts-dejavu-core fonts-noto-core fonts-noto-cjk \
        dbus dbus-x11 xdg-desktop-portal xdg-desktop-portal-gtk zenity \
        ffmpeg procps sysstat time python3 \
    && rm -rf /var/lib/apt/lists/*
RUN printf 'pcm.!default { type pulse }\nctl.!default { type pulse }\n' > /etc/asound.conf \
    && useradd -m listener \
    && mkdir -p /opt/rustup /opt/cargo /work/target && chown -R listener:listener /opt/rustup /opt/cargo /work
USER listener
ENV RUSTUP_HOME=/opt/rustup CARGO_HOME=/opt/cargo PATH=/opt/cargo/bin:$PATH CARGO_TARGET_DIR=/work/target
RUN curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain stable -c clippy,rustfmt \
    && rustup target add x86_64-pc-windows-msvc aarch64-apple-darwin \
    && mkdir -p /opt/cargo/registry /opt/cargo/git
WORKDIR /home/listener
ENV DISPLAY=:99 LANG=C.UTF-8
CMD ["sleep", "infinity"]
