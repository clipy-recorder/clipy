import { describe, expect, it } from "vitest";
import { KEPT_STORAGE_KEYS, storageKeysToClear, tipFallbackTitle, withAdvancedMode } from "../src/components/recorder/AdvancedTab";

describe("the Advanced mode switch", () => {
  const off = { enabled: false, recordControls: false, recordClipboard: false, debugOverlay: false };

  it("turns on all three options with it", () => {
    expect(withAdvancedMode(off, true)).toEqual({
      enabled: true,
      recordControls: true,
      recordClipboard: true,
      debugOverlay: true,
    });
  });

  it("leaves the options alone when it is turned off", () => {
    const on = { enabled: true, recordControls: true, recordClipboard: false, debugOverlay: true };
    expect(withAdvancedMode(on, false)).toEqual({ ...on, enabled: false });
  });
});

describe("Start over clears the webview's own state", () => {
  it("removes the guest choice, the language and dismissed cards", () => {
    expect(
      storageKeysToClear([
        "clipy:use-without-account",
        "clipy:language",
        "clipy-local:pitch-dismissed",
        "clipy:github-install",
        "clipy:desktop-config",
      ]),
    ).toEqual(["clipy:use-without-account", "clipy:language", "clipy-local:pitch-dismissed"]);
  });

  it("keeps what describes the install, not the person", () => {
    expect(storageKeysToClear([...KEPT_STORAGE_KEYS])).toEqual([]);
  });
});

describe("tip titles without copy", () => {
  it("reads the id as words", () => {
    expect(tipFallbackTitle("talkHandsFreeStop")).toBe("Talk hands free stop");
    expect(tipFallbackTitle("recordDone")).toBe("Record done");
  });
});
