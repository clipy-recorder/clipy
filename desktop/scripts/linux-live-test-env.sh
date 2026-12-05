#!/usr/bin/env bash
# Starts the live test bed for Clipy Local's Linux tests: a virtual X display
# with RandR and a window manager, a solid green root, a red xterm and an
# xclock, and a PulseAudio server whose default output and default input both
# carry a steady tone. Prints the variables that switch the live tests on, one
# KEY=VALUE per line, so CI can append them to $GITHUB_ENV:
#
#   desktop/scripts/linux-live-test-env.sh >> "$GITHUB_ENV"        # CI
#   set -a; eval "$(desktop/scripts/linux-live-test-env.sh)"; set +a  # local
#
# Needs: Xvfb xauth openbox xterm x11-apps x11-xserver-utils xdotool
# pulseaudio pulseaudio-utils ffmpeg. Uses display :99 unless
# CLIPY_LIVE_DISPLAY says otherwise. Everything it starts keeps running.
set -euo pipefail

D=${CLIPY_LIVE_DISPLAY:-:99}
log=$(mktemp -d)

Xvfb "$D" -screen 0 1920x1080x24 +extension RANDR -nolisten tcp >"$log/xvfb.log" 2>&1 &
for _ in $(seq 1 50); do
  DISPLAY=$D xdpyinfo >/dev/null 2>&1 && break
  sleep 0.1
done
DISPLAY=$D openbox >"$log/openbox.log" 2>&1 &
sleep 1
# After the window manager, which may repaint the root.
DISPLAY=$D xsetroot -solid '#00ff00'

DISPLAY=$D xterm -bg red -geometry 60x20+300+200 >"$log/xterm.log" 2>&1 &
DISPLAY=$D xclock -geometry 200x200+1100+300 >"$log/xclock.log" 2>&1 &
red=""
for _ in $(seq 1 50); do
  red=$(DISPLAY=$D xdotool search --onlyvisible --class xterm 2>/dev/null | head -1 || true)
  [ -n "$red" ] && break
  sleep 0.1
done

# Two null sinks: "out" is the default output (system audio is its
# monitor), "micsrc" stands in for a microphone (its monitor is the default
# input). Steady tones, because a bursty source makes the mic lane resync.
pulseaudio --start --exit-idle-time=-1 >"$log/pulse.log" 2>&1 || true
for _ in $(seq 1 50); do pactl info >/dev/null 2>&1 && break; sleep 0.1; done
pactl load-module module-null-sink sink_name=out >/dev/null
pactl load-module module-null-sink sink_name=micsrc >/dev/null
pactl set-default-sink out
pactl set-default-source micsrc.monitor
ffmpeg -loglevel quiet -re -f lavfi -i "sine=frequency=1000:sample_rate=48000" -f pulse -device out tone-out >/dev/null 2>&1 &
ffmpeg -loglevel quiet -re -f lavfi -i "sine=frequency=440:sample_rate=48000" -f pulse -device micsrc tone-mic >/dev/null 2>&1 &
sleep 1

echo "DISPLAY=$D"
echo "CLIPY_X11_TEST_DISPLAY=$D"
echo "CLIPY_X11_TEST_GREEN_ROOT=1"
[ -n "$red" ] && echo "CLIPY_X11_TEST_RED_WINDOW=$red"
echo "CLIPY_TEST_MIC=1"
