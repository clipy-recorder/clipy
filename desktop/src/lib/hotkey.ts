import { isWindows } from "./platform";

/**
 * Hotkeys are saved as modifier names plus a `KeyboardEvent.code`
 * (`Meta+Shift+Digit2`). The shortcut editor accepts the punctuation keys
 * the Rust side registers, and their codes are names (`BracketLeft`,
 * `Slash`), so show the character printed on the key instead.
 */
const KEY_LABELS: Record<string, string> = {
  Minus: "-",
  Equal: "=",
  BracketLeft: "[",
  BracketRight: "]",
  Backslash: "\\",
  Semicolon: ";",
  Quote: "'",
  Backquote: "`",
  Comma: ",",
  Period: ".",
  Slash: "/",
};

const MODIFIER_LABELS: Record<string, string> = isWindows
  ? { Meta: "Win", Ctrl: "Ctrl", Control: "Ctrl", Alt: "Alt", Option: "Alt", Shift: "Shift" }
  : { Meta: "⌘", Ctrl: "⌃", Control: "⌃", Alt: "⌥", Option: "⌥", Shift: "⇧" };

/** `Meta+Shift+Digit2` → ["⌘", "⇧", "2"] (or Win/Ctrl/Alt/Shift words). */
export function hotkeyKeycaps(hotkey: string): string[] {
  if (!hotkey) return [];
  const parts = hotkey.split("+");
  const code = parts.pop() ?? "";
  const key = KEY_LABELS[code] ?? code.replace(/^(Key|Digit)/, "");
  return [...parts.map((part) => MODIFIER_LABELS[part] ?? part), key];
}

/** `Meta+Shift+Digit2` → "⌘⇧2" on macOS, "Win+Shift+2" on Windows. */
export function formatHotkey(hotkey: string): string {
  return hotkeyKeycaps(hotkey).join(isWindows ? "+" : "");
}
