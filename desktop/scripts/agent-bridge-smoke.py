#!/usr/bin/env python3
"""Smoke test of a running Clipy Local through its agent bridge.

Drives one Local take the way an agent does (src-tauri/src/agent_bridge.rs):
status, sources, start, a mark, stop. Then checks the take folder: the MP4
(with ffprobe when it is installed) and the AREC (with the vendored strict
validator when Node is installed). Exits non-zero on the first failure.

    desktop/scripts/agent-bridge-smoke.py                  # primary display
    desktop/scripts/agent-bridge-smoke.py --window 0x400002 --seconds 8
    desktop/scripts/agent-bridge-smoke.py --area 100,100,640,360 --mic

The first agent take shows a consent dialog in the app; allow it there.
The discovery file is read from $XDG_DATA_HOME (or ~/.local/share), or
~/Library/Application Support on macOS.
"""

import argparse
import json
import os
import shutil
import socket
import subprocess
import sys
import time

SCRIPTS = os.path.dirname(os.path.abspath(__file__))


def discovery():
    if sys.platform == "darwin":
        base = os.path.expanduser("~/Library/Application Support")
    else:
        base = os.environ.get("XDG_DATA_HOME") or os.path.expanduser("~/.local/share")
    with open(os.path.join(base, "Clipy Local", "agent-bridge.json"), encoding="utf-8") as f:
        return json.load(f)


def call(cmd, **args):
    """One request line, one response line, as the bridge speaks."""
    bridge = discovery()
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as s:
        s.settimeout(900)  # stop waits for on-device processing
        s.connect(bridge["socketPath"])
        s.sendall((json.dumps({"token": bridge["token"], "cmd": cmd, **args}) + "\n").encode())
        data = b""
        while not data.endswith(b"\n"):
            chunk = s.recv(65536)
            if not chunk:
                break
            data += chunk
    response = json.loads(data)
    if not response.get("ok"):
        sys.exit(f"{cmd} failed: {response.get('error')}")
    return response["data"]


def source_from(args, sources):
    if args.window:
        return {"type": "window", "id": int(args.window, 0)}
    display = sources["displays"][0]
    if args.area:
        x, y, w, h = (float(v) for v in args.area.split(","))
        return {"type": "area", "display_id": display["id"], "x": x, "y": y, "width": w, "height": h}
    return {"type": "display", "id": display["id"]}


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--window", help="record this window (XID from `sources`)")
    parser.add_argument("--area", help="record x,y,width,height on the first display")
    parser.add_argument("--mic", action="store_true", help="also record the microphone")
    parser.add_argument("--seconds", type=float, default=5)
    args = parser.parse_args()

    status = call("status")
    print(f"app {status['appVersion']} ({status['edition']}, {status['platform']}), phase {status['phase']}")
    sources = call("sources")
    print(f"{len(sources['displays'])} display(s), {len(sources['windows'])} window(s)")

    started = call(
        "start",
        source=source_from(args, sources),
        audio={"includeMic": args.mic, "includeSystemAudio": True},
        title="Agent bridge smoke test",
        maxSec=int(args.seconds) + 60,
    )
    print(f"recording {started['recordingId']} into {started.get('directory')}")
    time.sleep(args.seconds / 2)
    call("mark", text="Halfway through the smoke test")
    time.sleep(args.seconds / 2)
    stopped = call("stop")
    print(f"stop: {stopped['status']}: {stopped.get('message', '')}")

    arec = stopped["arecPath"]
    video = os.path.join(stopped["directory"], "recording.mp4")
    for path in (arec, video):
        if not os.path.isfile(path):
            sys.exit(f"missing {path}")
    if shutil.which("ffprobe"):
        subprocess.run(
            ["ffprobe", "-v", "error", "-show_entries",
             "stream=codec_name,width,height,avg_frame_rate:format=duration", "-of", "compact", video],
            check=True,
        )
    validator = os.path.join(SCRIPTS, "vendor", "arec", "bin", "arec-validate.mjs")
    if shutil.which("node"):
        subprocess.run(["node", validator, "--strict", arec], check=True)
    print(f"OK {arec}")


if __name__ == "__main__":
    main()
