import { describe, expect, it } from "vitest";
import { isWindowOnlyCapture, windowSourceHint } from "../src/lib/windowCapture";

describe("isWindowOnlyCapture", () => {
  const windowSource = { cameraOnly: false, sourceTab: "window", windowCapture: "window" as const };

  it("records a picked window by itself in Window mode", () => {
    expect(isWindowOnlyCapture(windowSource)).toBe(true);
  });

  it("records the screen area in Window and screen area mode", () => {
    expect(isWindowOnlyCapture({ ...windowSource, windowCapture: "area" })).toBe(false);
  });

  it("only applies to a window source", () => {
    expect(isWindowOnlyCapture({ ...windowSource, sourceTab: "display" })).toBe(false);
    expect(isWindowOnlyCapture({ ...windowSource, cameraOnly: true })).toBe(false);
  });
});

describe("windowSourceHint", () => {
  it("follows the window recording mode", () => {
    expect(windowSourceHint("window")).toContain("Just the window");
    expect(windowSourceHint("area")).toContain("A fixed area");
  });
});
