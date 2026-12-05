import { keyStyle as hostKeyStyle, type KeyStyle } from "./platform";

/**
 * The keycap for the last part of a hotkey (a `KeyboardEvent.code` name):
 * `KeyR` → "R", `Digit2` → "2", `ArrowUp` → "↑", `Numpad1` → "Num 1". The
 * Mac uses its menu symbols for the editing keys, Windows and Linux their names.
 */
function keyLabel(code: string, style: KeyStyle): string {
  const shared: Record<string, string> = {
    ArrowUp: "↑",
    ArrowDown: "↓",
    ArrowLeft: "←",
    ArrowRight: "→",
    NumpadAdd: "Num +",
    NumpadSubtract: "Num -",
    NumpadMultiply: "Num *",
    NumpadDivide: "Num /",
    NumpadDecimal: "Num .",
    NumpadEqual: "Num =",
    NumpadEnter: "Num Enter",
    // Punctuation keys show the character on the key, not the code name
    // ("BracketLeft" -> "["). These are the US-layout characters, the same on
    // both platforms, matching how the shortcut editor records them.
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
  const platform: Record<string, string> = style !== "mac"
    ? { Enter: "Enter", Tab: "Tab", Backspace: "Backspace", Delete: "Del", Insert: "Ins", Home: "Home", End: "End", PageUp: "PgUp", PageDown: "PgDn" }
    : { Enter: "↩", Tab: "⇥", Backspace: "⌫", Delete: "⌦", Insert: "Ins", Home: "↖", End: "↘", PageUp: "⇞", PageDown: "⇟" };
  return shared[code] ?? platform[code] ?? code.replace(/^(Key|Digit)/, "").replace(/^Numpad(\d)$/, "Num $1");
}

/**
 * Keycaps for the modifiers as the hotkey string stores them. The labels follow
 * the stored modifier, never the platform's habit: "Control+Alt+KeyR" reads
 * "Ctrl+Alt+R" on Linux and Windows, and "Meta" is the key that is really
 * there (⌘ on the Mac, the Windows key, Super on Linux).
 */
const modifierLabels = (style: KeyStyle): Record<string, string> => {
  switch (style) {
    case "mac":
      return { Meta: "⌘", Super: "⌘", Ctrl: "⌃", Control: "⌃", Alt: "⌥", Option: "⌥", Shift: "⇧" };
    case "windows":
      return { Meta: "Win", Super: "Win", Ctrl: "Ctrl", Control: "Ctrl", Alt: "Alt", Option: "Alt", Shift: "Shift" };
    case "linux":
      return { Meta: "Super", Super: "Super", Ctrl: "Ctrl", Control: "Ctrl", Alt: "Alt", Option: "Alt", Shift: "Shift" };
  }
};

/** `Meta+Shift+Digit2` → ["⌘", "⇧", "2"] (or Win/Super/Ctrl/Alt/Shift words). */
export function hotkeyKeycaps(hotkey: string, style: KeyStyle = hostKeyStyle): string[] {
  if (!hotkey) return [];
  const parts = hotkey.split("+");
  const key = keyLabel(parts.pop() ?? "", style);
  const labels = modifierLabels(style);
  return [...parts.map((part) => labels[part] ?? part), key];
}

/** The whole hotkey as one label: "⌘⇧R" on the Mac, "Ctrl+Shift+R" on Windows and Linux. */
export function formatHotkey(hotkey: string, style: KeyStyle = hostKeyStyle): string {
  return hotkeyKeycaps(hotkey, style).join(style === "mac" ? "" : "+");
}

/**
 * An app shortcut on the primary modifier, drawn the platform's way:
 * `appShortcut("Enter")` is "⌘↩" on the Mac and "Ctrl+Enter" elsewhere.
 * `shift` adds Shift ("⇧⌘Z" / "Ctrl+Shift+Z").
 */
export function appShortcut(code: string, { shift = false, style = hostKeyStyle }: { shift?: boolean; style?: KeyStyle } = {}): string {
  const mod = style === "mac" ? "Meta" : "Ctrl";
  // The Mac's menus list Shift before ⌘ ("⇧⌘Z").
  const parts = style === "mac" ? [...(shift ? ["Shift"] : []), mod] : [mod, ...(shift ? ["Shift"] : [])];
  return formatHotkey([...parts, code].join("+"), style);
}
