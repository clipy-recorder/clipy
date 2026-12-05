import { describe, expect, it } from "vitest";
import { formatHotkey, hotkeyKeycaps } from "../src/lib/hotkey";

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
