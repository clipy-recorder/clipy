import { describe, expect, it } from "vitest";
import { formatHotkey, hotkeyFromEvent, hotkeyKeycaps, isImeComposing, shortcutCaptureAction } from "../src/lib/hotkey";

describe("hotkey labels", () => {
  it("shows the character on a punctuation key, not its code name", () => {
    // KeyboardEvent.code -> the character printed on the key.
    const cases: [string, string][] = [
      ["Minus", "-"],
      ["Equal", "="],
      ["BracketLeft", "["],
      ["BracketRight", "]"],
      ["Backslash", "\\"],
      ["Semicolon", ";"],
      ["Quote", "'"],
      ["Backquote", "`"],
      ["Comma", ","],
      ["Period", "."],
      ["Slash", "/"],
    ];
    for (const [code, char] of cases) {
      // The last keycap is the key itself, on both platforms.
      expect(hotkeyKeycaps(`Meta+Shift+${code}`, "mac").at(-1)).toBe(char);
      expect(hotkeyKeycaps(`Ctrl+Shift+${code}`, "windows").at(-1)).toBe(char);
    }
    // The whole label, matching the issue's examples.
    expect(formatHotkey("Meta+Shift+BracketLeft", "mac")).toBe("⌘⇧[");
    expect(formatHotkey("Ctrl+Shift+BracketLeft", "windows")).toBe("Ctrl+Shift+[");
    expect(formatHotkey("Meta+Shift+Slash", "mac")).toBe("⌘⇧/");
  });

  it("still labels letters, digits, numpad and editing keys", () => {
    expect(formatHotkey("Meta+KeyR", "mac")).toBe("⌘R");
    expect(formatHotkey("Ctrl+Digit2", "windows")).toBe("Ctrl+2");
    expect(hotkeyKeycaps("Meta+Shift+Numpad1", "mac")).toEqual(["⌘", "⇧", "Num 1"]);
    expect(formatHotkey("Meta+ArrowUp", "mac")).toBe("⌘↑");
  });
});

describe("shortcut capture", () => {
  const event = (overrides: Record<string, unknown> = {}) => ({
    key: "r",
    code: "KeyR",
    metaKey: false,
    ctrlKey: false,
    altKey: false,
    shiftKey: false,
    ...overrides,
  }) as Parameters<typeof hotkeyFromEvent>[0];

  it("captures Ctrl and Shift combinations", () => {
    expect(hotkeyFromEvent(event({ ctrlKey: true, shiftKey: true }))).toBe("Ctrl+Shift+KeyR");
  });

  it("ignores modifier-only and unmodified keys", () => {
    expect(hotkeyFromEvent(event({ key: "Control", ctrlKey: true }))).toBeNull();
    expect(hotkeyFromEvent(event())).toBeNull();
  });

  it("ignores IME composition and WebKit composition-confirming Enter", () => {
    expect(hotkeyFromEvent(event({ key: "Enter", code: "Enter", ctrlKey: true, isComposing: true }))).toBeNull();
    expect(hotkeyFromEvent(event({ key: "Enter", code: "Enter", ctrlKey: true, keyCode: 229 }))).toBeNull();
  });
  it("treats isComposing and keyCode 229 as IME input", () => {
    expect(isImeComposing({ isComposing: true })).toBe(true);
    expect(isImeComposing({ keyCode: 229 })).toBe(true);
    expect(isImeComposing({ isComposing: false, keyCode: 27 })).toBe(false);
    expect(isImeComposing({})).toBe(false);
  });

  it("lets the IME keep Escape, Backspace, Delete and Tab while composing", () => {
    for (const key of ["Escape", "Backspace", "Delete", "Tab", "Enter"]) {
      expect(shortcutCaptureAction(event({ key, code: key, isComposing: true }), { canClear: true })).toEqual({ kind: "compose" });
      expect(shortcutCaptureAction(event({ key, code: key, keyCode: 229 }), { canClear: true })).toEqual({ kind: "compose" });
    }
    expect(shortcutCaptureAction(event({ key: "Process", code: "KeyR", ctrlKey: true, keyCode: 229 }), { canClear: true })).toEqual({ kind: "compose" });
  });

  it("cancels on Escape and clears on Backspace or Delete outside composition", () => {
    expect(shortcutCaptureAction(event({ key: "Escape", code: "Escape", keyCode: 27 }), { canClear: true })).toEqual({ kind: "cancel" });
    expect(shortcutCaptureAction(event({ key: "Backspace", code: "Backspace", keyCode: 8 }), { canClear: true })).toEqual({ kind: "clear" });
    expect(shortcutCaptureAction(event({ key: "Delete", code: "Delete" }), { canClear: true })).toEqual({ kind: "clear" });
  });

  it("does not clear a shortcut that cannot be turned off", () => {
    expect(shortcutCaptureAction(event({ key: "Backspace", code: "Backspace" }), { canClear: false })).toEqual({ kind: "ignore" });
    expect(shortcutCaptureAction(event({ key: "Backspace", code: "Backspace", ctrlKey: true }), { canClear: false }))
      .toEqual({ kind: "set", hotkey: "Ctrl+Backspace" });
  });

  it("captures modified Backspace and Delete without clearing the shortcut", () => {
    expect(shortcutCaptureAction(
      event({ key: "Backspace", code: "Backspace", ctrlKey: true }),
      { canClear: true }
    )).toEqual({ kind: "set", hotkey: "Ctrl+Backspace" });

    expect(shortcutCaptureAction(
      event({ key: "Delete", code: "Delete", metaKey: true }),
      { canClear: true }
    )).toEqual({ kind: "set", hotkey: "Meta+Delete" });
  });
    it("leaves on a plain Tab and captures modified keys", () => {
    expect(shortcutCaptureAction(event({ key: "Tab", code: "Tab" }), { canClear: true })).toEqual({ kind: "leave" });
    expect(shortcutCaptureAction(event({ key: "Tab", code: "Tab", ctrlKey: true }), { canClear: true }))
      .toEqual({ kind: "set", hotkey: "Ctrl+Tab" });
    expect(shortcutCaptureAction(event({ ctrlKey: true, shiftKey: true }), { canClear: true }))
      .toEqual({ kind: "set", hotkey: "Ctrl+Shift+KeyR" });
    // A letter alone would fire while typing: the field says what to add.
    expect(shortcutCaptureAction(event(), { canClear: true })).toEqual({ kind: "alone" });
    expect(shortcutCaptureAction(event({ key: "Control", code: "ControlLeft", ctrlKey: true }), { canClear: true })).toEqual({ kind: "ignore" });
  });
});
