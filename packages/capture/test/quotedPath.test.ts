import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterAll, describe, expect, it } from "vitest";
import { ffmpegPath, ffprobePath, findExecutable } from "../src/proc.js";

const root = mkdtempSync(join(tmpdir(), "clipy-path-"));
const dir = join(root, "FFmpeg bin");
mkdirSync(dir);
for (const name of ["ffmpeg.exe", "ffprobe.exe"]) writeFileSync(join(dir, name), "");
afterAll(() => rmSync(root, { recursive: true, force: true }));

describe("Windows PATH lookup", () => {
  it.each([dir, `"${dir}"`])("finds FFmpeg in %s", (path) => {
    expect(ffmpegPath("win32", { PATH: path, PATHEXT: ".exe" })).toBe(join(dir, "ffmpeg.exe"));
  });

  it("preserves search order across quoted and unquoted directories", () => {
    const second = join(root, "second");
    mkdirSync(second);
    writeFileSync(join(second, "ffmpeg.exe"), "");
    expect(ffmpegPath("win32", {
      PATH: `${join(root, "missing")};"${dir}";${second}`, PATHEXT: ".exe",
    })).toBe(join(dir, "ffmpeg.exe"));
  });

  it("supports Path casing and an already suffixed executable name", () => {
    expect(findExecutable("ffmpeg.exe", "win32", { Path: `"${dir}"`, PATHEXT: ".exe" }))
      .toBe(join(dir, "ffmpeg.exe"));
  });

  it("finds FFprobe through a quoted PATH entry", () => {
    expect(ffprobePath("win32", { PATH: `"${dir}"`, PATHEXT: ".exe" }))
      .toBe(join(dir, "ffprobe.exe"));
  });

  it("does not remove unmatched quotes", () => {
    expect(ffmpegPath("win32", { PATH: `"${dir}`, PATHEXT: ".exe" })).toBeNull();
  });
});
