import type { KeyboardEvent, ReactElement } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import ClipboardHistory from "../src/routes/ClipboardHistory";
import { hideClipboardHistory, pasteClipboardEntry } from "../src/lib/bridge";

// Read the route's real event handler without a Tauri window or clipboard.
vi.mock("react", async (load) => ({
  ...await load<typeof import("react")>(),
  useState: (initial: unknown) => [
    Array.isArray(initial) ? [{ id: 7, copiedAt: 0, text: "saved clipboard entry" }] : initial,
    vi.fn(),
  ],
  useEffect: vi.fn(),
  useRef: (current: unknown) => ({ current }),
  useMemo: (make: () => unknown) => make(),
  useCallback: (fn: unknown) => fn,
}));

vi.mock("../src/lib/messages", () => ({ useDesktopT: () => (key: string) => key }));
vi.mock("../src/lib/bridge", () => ({
  hideClipboardHistory: vi.fn(),
  pasteClipboardEntry: vi.fn().mockResolvedValue(undefined),
}));

beforeEach(() => vi.clearAllMocks());

function sendKey(key: string, nativeEvent: { isComposing?: boolean; keyCode?: number }) {
  const preventDefault = vi.fn();
  const view = ClipboardHistory() as ReactElement<{ onKeyDown: (event: KeyboardEvent) => void }>;
  view.props.onKeyDown({ key, nativeEvent, preventDefault } as unknown as KeyboardEvent);
  return preventDefault;
}

describe("clipboard history keyboard shortcuts", () => {
  it("lets the input method commit a candidate with Enter", () => {
    expect(sendKey("Enter", { isComposing: true })).not.toHaveBeenCalled();
    expect(pasteClipboardEntry).not.toHaveBeenCalled();
  });

  it("lets the input method handle Escape during composition", () => {
    expect(sendKey("Escape", { isComposing: true })).not.toHaveBeenCalled();
    expect(hideClipboardHistory).not.toHaveBeenCalled();
  });

  it("leaves the WebKit composition-confirming Enter alone", () => {
    expect(sendKey("Enter", { isComposing: false, keyCode: 229 })).not.toHaveBeenCalled();
  });

  it("still handles an ordinary Enter outside composition", () => {
    expect(sendKey("Enter", { isComposing: false, keyCode: 13 })).toHaveBeenCalledOnce();
    expect(pasteClipboardEntry).toHaveBeenCalledWith(7);
  });
});
