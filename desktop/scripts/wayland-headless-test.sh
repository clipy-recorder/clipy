#!/usr/bin/env bash
# Live test of Wayland screen capture (src/capture/linux_wayland.rs) with no
# display: a private D-Bus session, PipeWire + WirePlumber, headless sway
# painting a known colour, xdg-desktop-portal with the wlr backend set to
# pick the output without a dialog. Then the ignored Rust tests capture
# through the real portal, encode an MP4 with the app's encoder, and this
# script checks the file with ffprobe.
#
# Needs: sway, foot, xdg-desktop-portal, xdg-desktop-portal-wlr, pipewire,
# wireplumber, dbus (dbus-run-session), ffmpeg/ffprobe. Run it with the
# environment you build the app with (FFmpeg location etc.), from anywhere:
#   desktop/scripts/wayland-headless-test.sh
# Everything it starts lives in a private 0700 runtime directory and is
# stopped on exit. Set KEEP=1 to keep the logs and MP4.
set -euo pipefail

DESKTOP_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TAURI_DIR="$DESKTOP_DIR/src-tauri"
WIDTH=1280
HEIGHT=720
COLOUR=ff0000

if [ -z "${CLIPY_WAYLAND_INNER:-}" ]; then
  for tool in sway foot dbus-run-session pipewire wireplumber ffprobe ffmpeg cc python3; do
    command -v "$tool" >/dev/null || { echo "missing: $tool" >&2; exit 2; }
  done
  for exe in /usr/libexec/xdg-desktop-portal /usr/libexec/xdg-desktop-portal-wlr; do
    [ -x "$exe" ] || { echo "missing: $exe" >&2; exit 2; }
  done
  WORK="$(mktemp -d "${TMPDIR:-/tmp}/clipy-wayland.XXXXXX")"
  chmod 700 "$WORK"
  mkdir -m 700 "$WORK/runtime" "$WORK/config"
  export CLIPY_WAYLAND_INNER=1 CLIPY_WAYLAND_WORK="$WORK"
  status=0
  # A private session bus: the portal, its backend and the test talk only
  # to each other, never to a desktop the machine may be running.
  XDG_RUNTIME_DIR="$WORK/runtime" XDG_CONFIG_HOME="$WORK/config" \
    dbus-run-session -- "$0" "$@" || status=$?
  if [ "${KEEP:-}" = 1 ] || [ "$status" != 0 ]; then
    echo "logs kept in $WORK"
  else
    rm -rf "$WORK"
  fi
  exit "$status"
fi

WORK="$CLIPY_WAYLAND_WORK"
LOGS="$WORK/logs"
mkdir -p "$LOGS"
export XDG_RUNTIME_DIR XDG_CONFIG_HOME
unset DISPLAY WAYLAND_DISPLAY SWAYSOCK
PIDS=()
cleanup() {
  for pid in "${PIDS[@]}"; do kill "$pid" 2>/dev/null || true; done
  wait 2>/dev/null || true
}
trap cleanup EXIT

wait_for() { # description, timeout seconds, command...
  local what="$1" timeout="$2"
  shift 2
  for _ in $(seq $((timeout * 10))); do
    if "$@" >/dev/null 2>&1; then return 0; fi
    sleep 0.1
  done
  echo "timed out waiting for $what" >&2
  return 1
}

bus_has() {
  dbus-send --session --print-reply --dest=org.freedesktop.DBus /org/freedesktop/DBus \
    org.freedesktop.DBus.NameHasOwner "string:$1" | grep -q "boolean true"
}

echo "== PipeWire"
pipewire >"$LOGS/pipewire.log" 2>&1 &
PIDS+=($!)
wait_for "pipewire socket" 10 test -S "$XDG_RUNTIME_DIR/pipewire-0"
# The session manager links the capture stream to the portal's node. Its
# Bluetooth monitors need logind, which a bare session lacks (WirePlumber
# exits on that), so this run's config turns them off.
mkdir -p "$XDG_CONFIG_HOME/wireplumber/bluetooth.lua.d"
echo "-- Bluetooth off for the headless test" \
  >"$XDG_CONFIG_HOME/wireplumber/bluetooth.lua.d/90-enable-all.lua"
wireplumber >"$LOGS/wireplumber.log" 2>&1 &
PIDS+=($!)

echo "== sway (headless, ${WIDTH}x${HEIGHT}, #$COLOUR)"
cat >"$WORK/sway.conf" <<EOF
output HEADLESS-1 resolution ${WIDTH}x${HEIGHT} bg #$COLOUR solid_color
default_border none
default_floating_border none
# A small ticking window in the top-left corner: wlroots only sends frames
# when something changes, so this keeps the stream running at full rate.
for_window [app_id="clipy-ticker"] floating enable, resize set 240 40, move position 0 0
exec foot --app-id clipy-ticker sh -c 'while :; do printf "\r%s" "\$(date +%T.%N)"; sleep 0.01; done'
EOF
# pixman: no GPU here (and none needed); headless: no seat or screen.
WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman \
  sway -d -c "$WORK/sway.conf" >"$LOGS/sway.log" 2>&1 &
PIDS+=($!)
wait_for "sway's Wayland socket" 15 sh -c 'ls "$XDG_RUNTIME_DIR"/wayland-* | grep -v lock'
WAYLAND_DISPLAY="$(basename "$(ls "$XDG_RUNTIME_DIR"/wayland-* | grep -v lock | head -1)")"
wait_for "sway IPC" 10 sh -c 'ls "$XDG_RUNTIME_DIR"/sway-ipc.*.sock'
SWAYSOCK="$(ls "$XDG_RUNTIME_DIR"/sway-ipc.*.sock | head -1)"
export WAYLAND_DISPLAY SWAYSOCK XDG_SESSION_TYPE=wayland XDG_CURRENT_DESKTOP=sway
wait_for "the ticker window" 15 sh -c 'swaymsg -t get_tree | grep -q clipy-ticker'

# Test-only workaround. xdg-desktop-portal-wlr 0.7.1 refuses to cast unless
# the compositor's screencopy also offers a DMA-BUF format (it checks its own
# D-Bus interface version where it meant the screencopy version), and a
# GPU-less compositor (pixman renderer, no /dev/dri here) never offers one.
# The shared-memory path the portal also has is all Clipy negotiates, so this
# preload tells the portal "XRGB8888 would work as DMA-BUF too" to get past
# that check. With no GPU the portal still offers PipeWire only memfd/SHM
# buffers. Desktops with a GPU don't need it, and Clipy never sees it.
SHIM="$WORK/xdpw-shm-only.so"
cat >"$WORK/xdpw-shm-only.c" <<'EOF'
#define _GNU_SOURCE
#include <dlfcn.h>
#include <stdint.h>
#include <string.h>
struct wl_proxy;
const char *wl_proxy_get_class(struct wl_proxy *proxy);
/* zwlr_screencopy_frame_v1 events, in protocol order (v3). */
struct frame_listener {
  void (*buffer)(void *, void *, uint32_t, uint32_t, uint32_t, uint32_t);
  void (*flags)(void *, void *, uint32_t);
  void (*ready)(void *, void *, uint32_t, uint32_t, uint32_t);
  void (*failed)(void *, void *);
  void (*damage)(void *, void *, uint32_t, uint32_t, uint32_t, uint32_t);
  void (*linux_dmabuf)(void *, void *, uint32_t, uint32_t, uint32_t);
  void (*buffer_done)(void *, void *);
};
static const struct frame_listener *orig;
static struct frame_listener ours;
static void on_buffer(void *data, void *frame, uint32_t format, uint32_t w, uint32_t h,
                      uint32_t stride) {
  orig->buffer(data, frame, format, w, h, stride);
  if (orig->linux_dmabuf) orig->linux_dmabuf(data, frame, 0x34325258 /* XR24 */, w, h);
}
int wl_proxy_add_listener(struct wl_proxy *proxy, void (**impl)(void), void *data) {
  static int (*real)(struct wl_proxy *, void (**)(void), void *);
  if (!real) real = (int (*)(struct wl_proxy *, void (**)(void), void *))dlsym(RTLD_NEXT, "wl_proxy_add_listener");
  if (strcmp(wl_proxy_get_class(proxy), "zwlr_screencopy_frame_v1") == 0) {
    if (!orig) {
      orig = (const struct frame_listener *)impl;
      ours = *orig;
      ours.buffer = on_buffer;
    }
    if ((const struct frame_listener *)impl == orig)
      return real(proxy, (void (**)(void))&ours, data);
  }
  return real(proxy, impl, data);
}
EOF
cc -shared -fPIC -O2 -o "$SHIM" "$WORK/xdpw-shm-only.c" -ldl

start_portal() { # chooser_type [chooser_cmd]
  mkdir -p "$XDG_CONFIG_HOME/xdg-desktop-portal-wlr"
  {
    echo "[screencast]"
    echo "chooser_type=$1"
    [ -n "${2:-}" ] && echo "chooser_cmd=$2"
    echo "output_name=HEADLESS-1"
  } >"$XDG_CONFIG_HOME/xdg-desktop-portal-wlr/config"
  WAYLAND_DEBUG="${XDPW_WAYLAND_DEBUG:-}" LD_PRELOAD="$SHIM" /usr/libexec/xdg-desktop-portal-wlr -r -l DEBUG >>"$LOGS/xdpw.log" 2>&1 &
  XDPW_PID=$!
  PIDS+=($XDPW_PID)
  wait_for "xdg-desktop-portal-wlr" 10 bus_has org.freedesktop.impl.portal.desktop.wlr
}

echo "== xdg-desktop-portal (wlr backend, no chooser)"
# Only the wlr backend: the GTK one would be started for other portals and
# fail without an X display, filling the log with noise.
mkdir -p "$XDG_CONFIG_HOME/xdg-desktop-portal" "$WORK/portals"
printf '[preferred]\ndefault=wlr\n' >"$XDG_CONFIG_HOME/xdg-desktop-portal/sway-portals.conf"
cp /usr/share/xdg-desktop-portal/portals/wlr.portal "$WORK/portals/"
export XDG_DESKTOP_PORTAL_DIR="$WORK/portals"
start_portal none
/usr/libexec/xdg-desktop-portal -r -v >"$LOGS/portal.log" 2>&1 &
PIDS+=($!)
wait_for "xdg-desktop-portal" 10 bus_has org.freedesktop.portal.Desktop

MP4="$WORK/capture.mp4"
cd "$TAURI_DIR"

echo "== a take through the app's Linux recording pipeline (capture/linux.rs)"
TAKE="$WORK/take.mp4"
CLIPY_CAPTURE_TEST_WAYLAND=1 CLIPY_CAPTURE_TEST_OUT="$TAKE" CLIPY_CAPTURE_TEST_SECONDS=4 \
  cargo test --lib records_a_take_through_the_linux_pipeline -- --nocapture --test-threads=1
ffprobe -v error -select_streams v:0 -count_frames \
  -show_entries stream=codec_name,width,height,nb_read_frames:format=duration \
  -of default=noprint_wrappers=1 "$TAKE" | tee "$LOGS/ffprobe-take.txt"
grep -q "^codec_name=h264$" "$LOGS/ffprobe-take.txt"
grep -q "^width=$WIDTH$" "$LOGS/ffprobe-take.txt"
grep -q "^height=$HEIGHT$" "$LOGS/ffprobe-take.txt"
take_frames="$(sed -n 's/^nb_read_frames=//p' "$LOGS/ffprobe-take.txt")"
[ "$take_frames" -ge 90 ] || { echo "too few frames in the take: $take_frames" >&2; exit 1; }
take_pixel="$(ffmpeg -v error -i "$TAKE" -vf "crop=2:2:$((WIDTH * 3 / 4)):$((HEIGHT * 3 / 4))" \
  -frames:v 1 -f rawvideo -pix_fmt rgb24 - | od -An -tx1 -N3 | tr -d ' \n')"
echo "take pixel: #$take_pixel (want ~#$COLOUR)"
python3 - "$take_pixel" "$COLOUR" <<'EOF'
import sys
got, want = (bytes.fromhex(v) for v in sys.argv[1:3])
assert all(abs(a - b) <= 12 for a, b in zip(got, want)), (got.hex(), want.hex())
EOF

echo "== capture test"
CLIPY_WAYLAND_LIVE=1 CLIPY_WAYLAND_EXPECT_SIZE="${WIDTH}x${HEIGHT}" \
  CLIPY_WAYLAND_EXPECT_RGB="$COLOUR" CLIPY_WAYLAND_MP4="$MP4" RUST_LOG=info \
  cargo test --lib capture::linux_wayland::live_tests::live_portal_capture \
  -- --ignored --nocapture --test-threads=1

echo "== MP4 check"
ffprobe -v error -select_streams v:0 -count_frames \
  -show_entries stream=codec_name,width,height,nb_read_frames:format=duration \
  -of default=noprint_wrappers=1 "$MP4" | tee "$LOGS/ffprobe.txt"
grep -q "^codec_name=h264$" "$LOGS/ffprobe.txt"
grep -q "^width=$WIDTH$" "$LOGS/ffprobe.txt"
grep -q "^height=$HEIGHT$" "$LOGS/ffprobe.txt"
frames="$(sed -n 's/^nb_read_frames=//p' "$LOGS/ffprobe.txt")"
[ "$frames" -ge 30 ] || { echo "too few frames in the MP4: $frames" >&2; exit 1; }
# A pixel away from the ticker, decoded back: still the colour sway painted.
# (A 2x2 crop: 4:2:0 video can't be cut to a single pixel.)
pixel="$(ffmpeg -v error -i "$MP4" -vf "crop=2:2:$((WIDTH * 3 / 4)):$((HEIGHT * 3 / 4))" \
  -frames:v 1 -f rawvideo -pix_fmt rgb24 - | od -An -tx1 -N3 | tr -d ' \n')"
echo "decoded pixel: #$pixel (want ~#$COLOUR)"
python3 - "$pixel" "$COLOUR" <<'EOF'
import sys
got, want = (bytes.fromhex(v) for v in sys.argv[1:3])
assert all(abs(a - b) <= 12 for a, b in zip(got, want)), (got.hex(), want.hex())
EOF

echo "== global shortcuts (the wlr portal has none: reported cleanly)"
CLIPY_WAYLAND_LIVE=1 \
  cargo test --lib capture::linux_global_shortcuts::live_tests \
  -- --ignored --nocapture --test-threads=1

echo "== cancel test (a chooser that picks nothing)"
# The capture test unplugged HEADLESS-1; give the portal an output again.
swaymsg output HEADLESS-2 resolution "${WIDTH}x${HEIGHT}" >/dev/null || true
kill "$XDPW_PID" 2>/dev/null || true
wait "$XDPW_PID" 2>/dev/null || true
start_portal dmenu "true"
CLIPY_WAYLAND_LIVE_CANCEL=1 \
  cargo test --lib capture::linux_wayland::live_tests::live_portal_cancel \
  -- --ignored --nocapture --test-threads=1

echo "== all Wayland live checks passed"
