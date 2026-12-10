import { describe, expect, it } from "vitest";
import { audioLine, clock, line, megabytes, uploadLine } from "../src/routes/DebugOverlay";
import type { DebugOverlayStats } from "../src/lib/bridge";

const NBSP = " ";

function stats(over: Partial<DebugOverlayStats> = {}): DebugOverlayStats {
  return {
    version: "1.1.103",
    os: "macos",
    recordingId: "rec_1",
    elapsedMs: 0,
    paused: false,
    mode: "instant",
    source: "display",
    width: 1920,
    height: 1080,
    targetFps: 30,
    framesPerSec: null,
    sourceFrames: 0,
    rejectedFrames: 0,
    lastFrameAgoMs: null,
    mic: true,
    micOpen: true,
    micMuted: false,
    micChunksPerSec: null,
    systemAudio: false,
    systemAudioChunksPerSec: null,
    recordedBytes: null,
    uploadedBytes: null,
    backlogBytes: null,
    upload: "none",
    memoryMb: null,
    cpuPercent: null,
    warnings: [],
    ...over,
  };
}

describe("debug overlay text", () => {
  it("shows minutes and seconds, and hours once a take passes an hour", () => {
    expect(clock(0)).toBe("00:00");
    expect(clock(83_999)).toBe("01:23");
    expect(clock(3_723_000)).toBe("1:02:03");
  });

  it("shows megabytes to one place, and ? when the size is unknown", () => {
    expect(megabytes(null)).toBe("?");
    expect(megabytes(1.5 * 1024 * 1024)).toBe("1.5");
  });

  it("wraps only between parts, never inside one", () => {
    expect(line("9.4 s ago", "ok")).toBe(`9.4${NBSP}s${NBSP}ago · ok`);
  });

  it("says why there is no audio rate", () => {
    expect(audioLine(false, 50)).toBe("off");
    expect(audioLine(true, 0, { open: false })).toBe("not open");
    expect(audioLine(true, null)).toBe(`…${NBSP}chunks/s`);
    expect(audioLine(true, 93.75, { muted: true })).toBe(`93.8${NBSP}chunks/s · muted`);
  });

  it("describes local and uploading takes", () => {
    expect(uploadLine(stats({ recordedBytes: 2 * 1024 * 1024 }))).toBe(`local · 2.0${NBSP}MB${NBSP}on${NBSP}disk`);
    expect(
      uploadLine(
        stats({
          upload: "backpressure",
          recordedBytes: 10 * 1024 * 1024,
          uploadedBytes: 4 * 1024 * 1024,
          backlogBytes: 6 * 1024 * 1024,
        }),
      ),
    ).toBe(`4.0${NBSP}of${NBSP}10.0${NBSP}MB · backlog${NBSP}6.0${NBSP}MB · behind`);
    expect(uploadLine(stats({ upload: "failed" }))).toMatch(/ · failed$/);
  });
});
