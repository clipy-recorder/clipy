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

export type ShortcutEvent = Pick<KeyboardEvent, "key" | "code" | "metaKey" | "ctrlKey" | "altKey" | "shiftKey"> & {
  isComposing?: boolean;
  keyCode?: number;
};

/** True while an input method (IME) owns the key: during composition, and
 *  for the keydown that confirms or dismisses a candidate. WebKit can clear
 *  `isComposing` before that keydown and reports it as keyCode 229. */
export function isImeComposing(event: Pick<ShortcutEvent, "isComposing" | "keyCode">): boolean {
  return Boolean(event.isComposing) || event.keyCode === 229;
}

/** Convert a keyboard event into the stored shortcut format, outside IME composition. */
export function hotkeyFromEvent(event: ShortcutEvent): string | null {
  if (isImeComposing(event)) return null;
  if (["Meta", "Control", "Alt", "Shift"].includes(event.key)) return null;
  const parts: string[] = [];
  if (event.metaKey) parts.push("Meta");
  if (event.ctrlKey) parts.push("Ctrl");
  if (event.altKey) parts.push("Alt");
  if (event.shiftKey) parts.push("Shift");
  if (parts.length === 0 || !event.code) return null;
  parts.push(event.code);
  return parts.join("+");
}

/** Whether a stored key is a combination ("Ctrl+KeyD"), not one key ("fn"). */
export function isCombination(key: string): key is `${string}+${string}` {
  return key.includes("+");
}

/** What a key press does while a shortcut field is listening. */
export type ShortcutCaptureAction =
  /** The input method owns the key; leave it alone. */
  | { kind: "compose" }
  /** A plain Tab moves focus on and stops listening. */
  | { kind: "leave" }
  /** Escape stops listening without a change. */
  | { kind: "cancel" }
  /** Backspace or Delete turns the shortcut off. */
  | { kind: "clear" }
  /** A modified key becomes the new shortcut. */
  | { kind: "set"; hotkey: string }
  /** A key on its own, which would fire while typing: say what to add. */
  | { kind: "alone" }
  /** Anything else is swallowed and ignored. */
  | { kind: "ignore" };

/** Decides what a key press does during shortcut capture. The IME check comes
 *  first, so a key that confirms or dismisses composed text can never cancel
 *  the capture or clear the shortcut. */
export function shortcutCaptureAction(event: ShortcutEvent, { canClear }: { canClear: boolean }): ShortcutCaptureAction {
  if (isImeComposing(event)) return { kind: "compose" };
  if (event.key === "Tab" && !event.ctrlKey && !event.metaKey && !event.altKey) return { kind: "leave" };
  if (event.key === "Escape") return { kind: "cancel" };
  if (
    canClear &&
    !event.ctrlKey &&
    !event.metaKey &&
    !event.altKey &&
    !event.shiftKey &&
    (event.key === "Backspace" || event.key === "Delete")
  ) return { kind: "clear" };
  const hotkey = hotkeyFromEvent(event);
  if (hotkey) return { kind: "set", hotkey };
  return ["Meta", "Control", "Alt", "Shift", "Fn", "CapsLock", "Backspace", "Delete"].includes(event.key) ? { kind: "ignore" } : { kind: "alone" };
}
