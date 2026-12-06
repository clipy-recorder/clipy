import { describe, expect, it } from "vitest";
import { hostPlatform, osName } from "../src/lib/platform";

describe("test setup", () => {
  it("starts every test file as an unknown webview, whatever OS runs it", () => {
    expect(navigator.platform).toBe("");
    expect(hostPlatform).toBe("other");
    expect(osName).toBe("your system");
  });
});
