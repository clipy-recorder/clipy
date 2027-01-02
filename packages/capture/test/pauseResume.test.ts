import { chmodSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterAll, beforeEach, describe, expect, it } from "vitest";
import { startCapture } from "../src/capture.js";

/**
 * Regression tests for maxSeconds across pause()/resume(). Fake ffmpeg and
 * ffprobe scripts stand in for the real tools. The fake ffprobe reports a
 * video length (FAKE_PROBE_DURATION, default 5 s) that is longer than the
 * segment's wall-clock span, as real ffmpeg writes more video than that. The
 * fake ffmpeg answers the `-version` and one-frame screen-size probes that
 * start-up makes, logs the arguments each recording was started with and, when
 * FAKE_SELF_EXIT_AT=N is set, its Nth launch ends by itself like a take that
 * reached maxSeconds.
 */
const dir = mkdtempSync(join(tmpdir(), "clipy-pause-resume-"));
const logPath = join(dir, "ffmpeg-calls.log");

function script(name: string, body: string): string {
  const path = join(dir, name);
  writeFileSync(path, `#!/bin/sh\n${body}\n`);
  chmodSync(path, 0o755);
  return path;
}

const FFMPEG = script(
  "ffmpeg",
  [
    'case "$*" in',
    '  *-encoders*) echo " V....D libx264              libx264 H.264 / AVC / MPEG-4 AVC / MPEG-4 part 10 (codec h264)"; exit 0;;',
    '  *-devices*|*"-h filter"*|*-list_devices*) exit 0;;',
    '  -version) echo "ffmpeg version 6.1.1 Copyright (c) 2000-2023 the FFmpeg developers"; exit 0;;',
    // linuxScreens() falls back to a one-frame x11grab probe for the screen size.
    '  *"-frames:v 1"*) echo "  Stream #0:0: Video: rawvideo (BGR[0] / 0x524742), bgr0, 1280x720, 30 fps" >&2; exit 0;;',
    '  *"-f concat"*) for a; do case "$a" in *.mp4) out=$a;; esac; done; echo video > "$out"; exit 0;;',
    "esac",
    `echo "$*" >> "${logPath}"`,
    `n=$(wc -l < "${logPath}" | tr -d ' ')`,
    'for a; do case "$a" in *.mp4) out=$a;; esac; done',
    'echo "Press [q] to stop, [?] for help" >&2',
    'if [ -n "$FAKE_SELF_EXIT_AT" ] && [ "$n" -ge "$FAKE_SELF_EXIT_AT" ]; then',
    "  sleep 1",
    '  [ -n "$out" ] && echo video > "$out"',
    "  exit 0",
    "fi",
    'if [ -n "$FAKE_FAIL_AT" ] && [ "$n" -eq "$FAKE_FAIL_AT" ]; then',
    '  if [ -n "$FAKE_STOP_LOG" ]; then cat > "$FAKE_STOP_LOG"; else cat > /dev/null; fi',
    '  if [ -n "$out" ]; then',
    '    if [ -n "$FAKE_EMPTY_AT" ] && [ "$n" -eq "$FAKE_EMPTY_AT" ]; then : > "$out"; else echo video > "$out"; fi',
    "  fi",
    '  exit "${FAKE_EXIT_CODE:-1}"',
    "fi",
    "cat > /dev/null",
    '[ -n "$out" ] && echo video > "$out"',
    "exit 0",
  ].join("\n"),
);

const FFPROBE = script(
  "ffprobe",
  [
    'D="${FAKE_PROBE_DURATION:-5.000}"',
    `echo '{"format":{"duration":"'"$D"'"},"streams":[{"codec_type":"video","codec_name":"h264","width":1280,"height":720}]}'`,
  ].join("\n"),
);

const baseEnv = { PATH: process.env.PATH, HOME: process.env.HOME, CLIPY_FFMPEG: FFMPEG, CLIPY_FFPROBE: FFPROBE, DISPLAY: ":99" };

beforeEach(() => writeFileSync(logPath, ""));
afterAll(() => rmSync(dir, { recursive: true, force: true }));

describe.skipIf(process.platform === "win32")("maxSeconds across pause() and resume()", () => {
  it("counts a finished segment by its real video length, not its wall-clock span", async () => {
    const session = await startCapture({ source: "display:0", outPath: join(dir, "out.mp4"), maxSeconds: 10, xDisplay: ":99" }, { env: baseEnv });
    try {
      await session.pause();
      await session.resume();
      const calls = readFileSync(logPath, "utf8").trim().split("\n");
      expect(calls).toHaveLength(2);
      const limits = calls.map((line) => {
        const args = line.split(/\s+/);
        return Number(args[args.indexOf("-t") + 1]);
      });
      expect(limits[0]).toBe(10);
      // 10 s limit minus the 5 s of video in the first segment. Counting the
      // wall-clock span instead would leave about 9.3 s.
      expect(limits[1]).toBeCloseTo(5, 1);
    } finally {
      await session.abort();
    }
  }, 30_000);

  it("does not report a take that reached its limit after pauses as stopped early", async () => {
    const env = { ...baseEnv, FAKE_PROBE_DURATION: "3.500", FAKE_SELF_EXIT_AT: "3" };
    const session = await startCapture({ source: "display:0", outPath: join(dir, "limit.mp4"), maxSeconds: 10, xDisplay: ":99" }, { env });
    await session.pause();
    await session.resume();
    await session.pause();
    await session.resume();
    // The third segment ends by itself, as if it reached maxSeconds.
    await session.ended;
    const result = await session.stop();
    // Three 3.5 s segments are 10.5 s of video, over the 10 s limit. Counting
    // wall-clock spans instead makes the take look cut short.
    expect(result.warnings.filter((w) => /stopped early/.test(w))).toEqual([]);
  }, 30_000);

  it("warns when the resumed recorder exits with an error and leaves an empty segment", async () => {
    const stopLog = join(dir, "stop.log");
    const env = { ...baseEnv, FAKE_FAIL_AT: "2", FAKE_EMPTY_AT: "2", FAKE_STOP_LOG: stopLog };
    const session = await startCapture({ source: "display:0", outPath: join(dir, "empty-resumed.mp4"), xDisplay: ":99" }, { env });
    await session.pause();
    await session.resume();
    const result = await session.stop();
    expect(readFileSync(result.path, "utf8").trim()).toBe("video");
    expect(readFileSync(stopLog, "utf8").trim()).toBe("q");
    expect(result.warnings.filter((w) => /ffmpeg exited with 1\b/i.test(w))).toHaveLength(1);
  }, 30_000);
});
