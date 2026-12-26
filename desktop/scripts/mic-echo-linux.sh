#!/usr/bin/env bash
# Hears a voice over a video through a real PulseAudio server, the way Do and
# Dictate do on Linux, and writes both the microphone's sound and the one
# without the video.
#
#   scripts/mic-echo-linux.sh video.wav voice.wav out-folder [seconds]
#
# The server is one of its own, with two pretend devices: `speakers`, which the
# video plays on, and `room`, whose monitor is the microphone. The room hears
# the speakers 60 ms late, and the voice.
set -euo pipefail
video=$(realpath "$1") voice=$(realpath "$2") out=$(realpath -m "$3") seconds=${4:-20}
cd "$(dirname "$0")/../src-tauri"
mkdir -p "$out"
cargo test --locked --lib --no-run

XDG_RUNTIME_DIR=$(mktemp -d)
export XDG_RUNTIME_DIR
pulseaudio -D --exit-idle-time=-1 -n -L module-native-protocol-unix \
  -L "module-null-sink sink_name=speakers rate=48000" \
  -L "module-null-sink sink_name=room rate=48000"
trap 'kill $(jobs -p) 2>/dev/null || true; pactl exit 2>/dev/null || true' EXIT
sleep 1
pactl set-default-sink speakers
pactl set-default-source room.monitor
pactl load-module module-loopback source=speakers.monitor sink=room latency_msec=60 adjust_time=0 >/dev/null
sleep 1

CLIPY_ECHO_OUT=$out CLIPY_ECHO_SECONDS=$seconds cargo test --locked --lib -- \
  --ignored --nocapture records_without_what_the_computer_plays &
take=$!
paplay --device=speakers "$video" &
paplay --device=room "$voice" &
wait "$take"
echo "heard.f32 and clean.f32 (16 kHz mono) are in $out"
