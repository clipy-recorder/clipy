#!/usr/bin/env bash
# Everything the packages, the capture tests and the desktop app need on Ubuntu 24.04.
# Keep the desktop list in step with desktop/README.md, "Linux".
set -euo pipefail

sudo apt-get update
sudo apt-get install -y ffmpeg xvfb xauth libxtst6 python3
sudo apt-get install -y build-essential pkg-config clang libclang-dev file \
  libwebkit2gtk-4.1-dev libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev \
  libasound2-dev libpipewire-0.3-dev libspa-0.2-dev \
  libx11-dev libxcb1-dev libxi-dev libxtst-dev libxrandr-dev libxfixes-dev \
  libavcodec-dev libavdevice-dev libavfilter-dev libavformat-dev \
  libavutil-dev libswresample-dev libswscale-dev \
  gstreamer1.0-plugins-base gstreamer1.0-plugins-good gstreamer1.0-libav patchelf

corepack enable
pnpm install --frozen-lockfile

cd desktop
pnpm install --frozen-lockfile
pnpm setup:native-deps
