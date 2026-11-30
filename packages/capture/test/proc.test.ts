import { describe, expect, it } from "vitest";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { ffmpegPath } from "../src/proc.js";

describe("ffmpegPath", () => {
  it("prefers ffmpeg.exe over ffmpeg.cmd on Windows", () => {
    const root = mkdtempSync(join(tmpdir(), "clipy-proc-test-"));
    const cmdDir = join(root, "cmd");
    const exeDir = join(root, "exe");

    try {
      const cmdPath = join(cmdDir, "ffmpeg.cmd");
      const exePath = join(exeDir, "ffmpeg.exe");

      mkdirSync(cmdDir);
      mkdirSync(exeDir);

      writeFileSync(cmdPath, "@echo off\r\nexit /b 0\r\n");
      writeFileSync(exePath, "");

      const env = {
        PATH: `${cmdDir};${exeDir}`,
        PATHEXT: ".CMD;.EXE",
      };

      const result = ffmpegPath("win32", env);

      expect(result).toBe(exePath);
    } finally {
      rmSync(root, { recursive: true, force: true });
    }
  });

  it("respects an explicitly configured FFmpeg path", () => {
    const dir = mkdtempSync(join(tmpdir(), "clipy-proc-test-"));

    try {
      const cmdPath = join(dir, "ffmpeg.cmd");

      writeFileSync(cmdPath, "@echo off\r\nexit /b 0\r\n");

      const env = {
        PATH: dir,
        PATHEXT: ".CMD;.EXE",
        CLIPY_FFMPEG: cmdPath,
      };

      const result = ffmpegPath("win32", env);

      expect(result).toBe(cmdPath);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
});
