import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { startCapture } from "../src/capture.js";
import { runningChildren, stopAllChildren } from "../src/children.js";
import * as proc from "../src/proc.js";
import * as sidecar from "../src/sidecar.js";

describe.skipIf(process.platform === "win32")("capture startup with executable fixtures", () => {
  let dir: string;
  let env: NodeJS.ProcessEnv;

  beforeEach(() => {
    dir = mkdtempSync(join(tmpdir(), "clipy-capture-startup-"));
    const ffmpeg = join(dir, "ffmpeg");
    writeFileSync(ffmpeg, `#!/bin/sh
case "$2" in
  -encoders) printf '%s\\n' ' V..... libx264 fixture encoder' ;;
  -loglevel)
    for arg do
      if [ "$arg" = gdigrab ]; then
        printf '%s\\n' 'Press [q] to stop' >&2
        read -r command
        exit 0
      fi
    done
    printf '%s\\n' 'fixture refused to record' >&2
    exit 1 ;;
esac
`, { mode: 0o755 });
    const helper = `#!/bin/sh
printf '%s\\n' 'S {"width":640,"height":480}'
exec "$CLIPY_TEST_NODE" -e 'console.log("P 123 0 0 0"); setInterval(() => {}, 1000)'
`;
    writeFileSync(join(dir, process.platform === "darwin" ? "osascript" : "python3"), helper, { mode: 0o755 });
    writeFileSync(join(dir, "powershell.exe"), helper, { mode: 0o755 });
    env = { PATH: dir, CLIPY_FFMPEG: ffmpeg, CLIPY_TEST_NODE: process.execPath };
  });

  afterEach(() => {
    stopAllChildren();
    rmSync(dir, { recursive: true, force: true });
    vi.restoreAllMocks();
  });

  it("rejects an infinite recording duration before starting capture", async () => {
    await expect(
      startCapture({ outPath: join(dir, "capture.mp4"), xDisplay: ":99", maxSeconds: Infinity }, { env }),
    ).rejects.toThrow("maxSeconds must be a finite positive number");
    expect(runningChildren()).toBe(0);
  });

  it("reaps the pointer helper before propagating an unexpected spawn error", async () => {
    const outPath = join(dir, "recording\0.mp4");
    await expect(startCapture({ outPath, xDisplay: ":99" }, { env })).rejects.toMatchObject({
      code: "ERR_INVALID_ARG_VALUE",
    });
    expect(runningChildren()).toBe(0);
  });

  it("reports the spawn error even if stopping the pointer helper fails", async () => {
    const startPointerSampler = sidecar.startPointerSampler;
    const stop = vi.fn(async (sampler: sidecar.PointerSampler) => {
      await sampler.stop();
      throw new Error("fixture cleanup failed");
    });
    vi.spyOn(sidecar, "startPointerSampler").mockImplementation((...args) => {
      const sampler = startPointerSampler(...args);
      return { ...sampler, stop: () => stop(sampler) };
    });

    const outPath = join(dir, "recording\0.mp4");
    await expect(startCapture({ outPath, xDisplay: ":99" }, { env })).rejects.toMatchObject({
      code: "ERR_INVALID_ARG_VALUE",
    });
    expect(stop).toHaveBeenCalledOnce();
  });

  it("reaps the pointer helper and preserves an untouched output after a normal FFmpeg failure", async () => {
    const outPath = join(dir, "existing.mp4");
    writeFileSync(outPath, "existing recording");

    await expect(startCapture({ outPath, xDisplay: ":99" }, { env })).rejects.toThrow("fixture refused to record");

    expect(runningChildren()).toBe(0);
    expect(readFileSync(outPath, "utf8")).toBe("existing recording");
  });

  it("keeps the pointer helper running when capture falls back to the second Windows backend", async () => {
    vi.spyOn(proc, "currentPlatform").mockReturnValue("win32");

    const session = await startCapture({ outPath: join(dir, "fallback.mp4") }, { env });
    try {
      expect(runningChildren()).toBe(2);
    } finally {
      await session.abort();
    }
    expect(runningChildren()).toBe(0);
  });
});
