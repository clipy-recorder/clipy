import type { ChildProcess } from "node:child_process";
import { EventEmitter } from "node:events";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { PassThrough } from "node:stream";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const spawnMock = vi.hoisted(() => vi.fn());

vi.mock("node:child_process", async (importOriginal) => {
  const actual = await importOriginal<typeof import("node:child_process")>();
  return { ...actual, spawn: spawnMock };
});

import { startCapture } from "../src/capture.js";
import * as proc from "../src/proc.js";
import * as sidecar from "../src/sidecar.js";

interface FakeFfmpeg extends EventEmitter {
  stdin: PassThrough;
  stderr: PassThrough;
  exitCode: number | null;
  signalCode: NodeJS.Signals | null;
  kill: ReturnType<typeof vi.fn>;
  finish(code: number | null, signal?: NodeJS.Signals | null, errText?: string): void;
}

function makeFakeFfmpeg(outPath: string): FakeFfmpeg {
  const stdin = new PassThrough();
  const stderr = new PassThrough();
  const child = Object.assign(new EventEmitter(), {
    stdin,
    stderr,
    exitCode: null as number | null,
    signalCode: null as NodeJS.Signals | null,
    kill: vi.fn((sig?: NodeJS.Signals) => {
      child.finish(null, sig ?? "SIGKILL");
      return true;
    }),
    finish(code: number | null, signal: NodeJS.Signals | null = null, errText?: string) {
      if (child.exitCode !== null || child.signalCode !== null) return;
      if (errText) stderr.write(errText);
      child.exitCode = code;
      child.signalCode = signal;
      stderr.end();
      child.emit("exit", code, signal);
    },
  });
  stdin.on("data", (chunk: Buffer) => {
    if (chunk.toString("utf8").includes("q")) child.finish(0, null);
  });
  // Emit the startup banner and write a non-empty output file right away.
  queueMicrotask(() => {
    writeFileSync(outPath, "fake-mp4-data");
    stderr.write("Press [q] to stop, [?] for help\n");
  });
  return child;
}

describe("CaptureSession early-stop and pause/resume lifecycle", () => {
  let dir: string;
  let spawned: FakeFfmpeg[];

  beforeEach(() => {
    dir = mkdtempSync(join(tmpdir(), "clipy-capture-lifecycle-"));
    spawned = [];
    spawnMock.mockReset();
    spawnMock.mockImplementation((_cmd: string, args: string[]) => {
      const outPath = args[args.length - 1];
      const child = makeFakeFfmpeg(outPath);
      spawned.push(child);
      return child as unknown as ChildProcess;
    });

    vi.spyOn(proc, "currentPlatform").mockReturnValue("linux");
    vi.spyOn(proc, "ffmpegPath").mockReturnValue("/fake/ffmpeg");
    vi.spyOn(proc, "ffprobePath").mockReturnValue("/fake/ffprobe");
    vi.spyOn(proc, "realRunner").mockImplementation(async (_cmd, args) => {
      if (args.includes("-encoders")) return { status: 0, stdout: " V..... libx264\n", stderr: "" };
      if (args.includes("-devices")) return { status: 0, stdout: " D  x11grab\n", stderr: "" };
      if (args.includes("-version")) return { status: 0, stdout: "ffmpeg version 7.1\n", stderr: "" };
      if (args.includes("-show_entries")) {
        return {
          status: 0,
          stdout: JSON.stringify({ format: { duration: "2.0" }, streams: [{ codec_type: "video", codec_name: "h264", width: 1280, height: 720 }] }),
          stderr: "",
        };
      }
      return { status: 0, stdout: "", stderr: "" };
    });
    vi.spyOn(sidecar, "startPointerSampler").mockReturnValue({
      ready: Promise.resolve(),
      screens: () => [{ x: 0, y: 0, width: 1280, height: 720, main: true }],
      stop: async () => ({ samples: [], warnings: [] }),
    });
  });

  afterEach(() => {
    rmSync(dir, { recursive: true, force: true });
    vi.restoreAllMocks();
  });

  it("warns when ffmpeg stops early and stop() runs in the same millisecond as exit", async () => {
    const outPath = join(dir, "same-ms.mp4");
    const session = await startCapture({ outPath, xDisplay: ":99" });

    // Pin Date.now() so exit.at and stopRequestedAt share the exact same millisecond.
    const sameMs = session.startedAt + 1200;
    vi.spyOn(Date, "now").mockReturnValue(sameMs);

    spawned[0].finish(1, null, "x11grab: X server connection lost\n");
    await session.ended;
    const result = await session.stop();

    expect(result.warnings.join("\n")).toMatch(/ffmpeg stopped early \(exit 1\)/);
  });

  it("keeps the early-stop warning and rejects resume() when pause() runs after a crash", async () => {
    const outPath = join(dir, "crash-pause.mp4");
    const session = await startCapture({ outPath, xDisplay: ":99" });

    spawned[0].finish(null, "SIGKILL", "killed unexpectedly\n");
    await session.ended;
    await session.pause();

    await expect(session.resume()).rejects.toThrow(/already stopped by itself/i);
    expect(spawned).toHaveLength(1);

    const result = await session.stop();
    expect(result.warnings.join("\n")).toMatch(/ffmpeg stopped early \(exit SIGKILL\)/);
  });

  it("rejects resume() after maxSeconds ends the capture, with no spurious early-stop warning", async () => {
    const outPath = join(dir, "max-seconds.mp4");
    const session = await startCapture({ outPath, xDisplay: ":99", maxSeconds: 2 });

    vi.spyOn(Date, "now").mockReturnValue(session.startedAt + 2000);
    spawned[0].finish(0, null);
    await session.ended;
    await session.pause();

    await expect(session.resume()).rejects.toThrow(/already stopped by itself/i);
    expect(spawned).toHaveLength(1);

    const result = await session.stop();
    expect(result.warnings.join("\n")).not.toMatch(/stopped early/);
  });

  it("treats resume() as a no-op when not paused, even after ffmpeg exited on its own", async () => {
    const outPath = join(dir, "unpaused-resume.mp4");
    const session = await startCapture({ outPath, xDisplay: ":99" });

    spawned[0].finish(1, null, "x11grab: X server connection lost\n");
    await session.ended;

    await expect(session.resume()).resolves.toBeUndefined();
    expect(spawned).toHaveLength(1);

    const result = await session.stop();
    expect(result.warnings.join("\n")).toMatch(/ffmpeg stopped early \(exit 1\)/);
  });

  it("does not emit an early-stop warning for an intentional pause followed by stop", async () => {
    const outPath = join(dir, "normal-pause.mp4");
    const session = await startCapture({ outPath, xDisplay: ":99" });

    await session.pause();
    const result = await session.stop();

    expect(result.warnings.join("\n")).not.toMatch(/stopped early/);
  });
});
