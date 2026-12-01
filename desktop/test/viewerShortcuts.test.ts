import { describe, expect, it } from "vitest";
import { resolveViewerShortcut } from "../src/lib/viewerShortcuts";

describe("viewerShortcuts", () => {
  it("steps moments and opens help when typed with AltGr or Option", () => {
    expect(resolveViewerShortcut({ key: "[", ctrlKey: true, altKey: true }, { helpOpen: false }))
      .toEqual({ type: "seekMoment", direction: -1 });
    expect(resolveViewerShortcut({ key: "]", ctrlKey: true, altKey: true }, { helpOpen: false }))
      .toEqual({ type: "seekMoment", direction: 1 });
    expect(resolveViewerShortcut({ key: "?", ctrlKey: true, altKey: true }, { helpOpen: false }))
      .toEqual({ type: "toggleHelp" });

    expect(resolveViewerShortcut({ key: "[", altKey: true }, { helpOpen: false }))
      .toEqual({ type: "seekMoment", direction: -1 });
    expect(resolveViewerShortcut({ key: "]", altKey: true }, { helpOpen: false }))
      .toEqual({ type: "seekMoment", direction: 1 });
    expect(resolveViewerShortcut({ key: "?", altKey: true }, { helpOpen: false }))
      .toEqual({ type: "toggleHelp" });

    expect(
      resolveViewerShortcut(
        { key: "]", getModifierState: (mod) => mod === "AltGraph" },
        { helpOpen: false },
      ),
    ).toEqual({ type: "seekMoment", direction: 1 });
  });

  it("still ignores Ctrl, Cmd, and Alt+Arrow/Space/Escape shortcuts", () => {
    expect(resolveViewerShortcut({ key: "[", ctrlKey: true }, { helpOpen: false })).toBeNull();
    expect(resolveViewerShortcut({ key: "]", ctrlKey: true }, { helpOpen: false })).toBeNull();
    expect(resolveViewerShortcut({ key: "?", ctrlKey: true }, { helpOpen: false })).toBeNull();
    expect(resolveViewerShortcut({ key: "[", metaKey: true }, { helpOpen: false })).toBeNull();
    expect(resolveViewerShortcut({ key: "]", metaKey: true, altKey: true }, { helpOpen: false })).toBeNull();
    expect(resolveViewerShortcut({ key: "[", ctrlKey: true, altKey: true, metaKey: true }, { helpOpen: false })).toBeNull();

    expect(resolveViewerShortcut({ key: "ArrowLeft", altKey: true }, { helpOpen: false })).toBeNull();
    expect(resolveViewerShortcut({ key: "ArrowRight", altKey: true }, { helpOpen: false })).toBeNull();
    expect(resolveViewerShortcut({ key: " ", altKey: true }, { helpOpen: false })).toBeNull();
    expect(resolveViewerShortcut({ key: "Escape", altKey: true }, { helpOpen: true })).toBeNull();
  });
});
