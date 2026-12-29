import { describe, expect, it } from "vitest";
import { canExportLocal, savedFileName, suggestedName } from "../src/lib/localExport";

describe("canExportLocal", () => {
  it("offers nothing while the take is still recording", () => {
    expect(canExportLocal("video", { stage: "recording", sealed: false })).toBe(false);
    expect(canExportLocal("zip", { stage: "recording", sealed: false })).toBe(false);
  });

  it("saves the video once Stop sealed it, while the ZIP waits for processing", () => {
    const take = { stage: "transcribing", sealed: true };
    expect(canExportLocal("video", take)).toBe(true);
    expect(canExportLocal("zip", take)).toBe(false);
  });

  it("offers both once processing has finished, failed included", () => {
    for (const stage of ["ready", "failed"]) {
      expect(canExportLocal("video", { stage, sealed: true })).toBe(true);
      expect(canExportLocal("zip", { stage, sealed: true })).toBe(true);
    }
  });

  it("reads a final stage as sealed where the surface does not say", () => {
    expect(canExportLocal("zip", { stage: "ready" })).toBe(true);
    expect(canExportLocal("video", { stage: "selecting" })).toBe(false);
  });

  it("does not offer a video that is no longer on disk", () => {
    expect(canExportLocal("video", { stage: "ready", sealed: true, hasVideo: false })).toBe(false);
    expect(canExportLocal("zip", { stage: "ready", sealed: true, hasVideo: false })).toBe(true);
  });
});

describe("suggestedName", () => {
  const at = new Date(2026, 11, 1, 9, 5).getTime();

  it("leads with the title and ends with a sortable date", () => {
    expect(suggestedName({ title: "  Checkout bug ", recordedAtMs: at })).toBe("Checkout bug 2026-12-01 09.05");
  });

  it("falls back to a readable name without a title", () => {
    expect(suggestedName({ title: null, recordedAtMs: at })).toBe("Clipy recording 2026-12-01 09.05");
    expect(suggestedName({ title: "   ", recordedAtMs: at })).toBe("Clipy recording 2026-12-01 09.05");
  });
});

describe("savedFileName", () => {
  it("keeps only the file name on every platform", () => {
    expect(savedFileName("/Users/a/Downloads/Demo.mp4")).toBe("Demo.mp4");
    expect(savedFileName("C:\\Users\\a\\Downloads\\Demo.zip")).toBe("Demo.zip");
  });
});
