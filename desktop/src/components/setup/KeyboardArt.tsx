import { isCombination } from "../../lib/hotkey";
import type { TipPlatform } from "../tips/tipKeys";

/** One drawn key: its `KeyboardEvent.code` ("Fn" for the Mac's own), its legend and its width in key units. */
type Cap = readonly [code: string, legend: string, width?: number];

const LETTERS = (row: string): Cap[] => [...row].map((letter) => [`Key${letter}`, letter] as const);
const DIGITS: Cap[] = [..."1234567890"].map((digit) => [`Digit${digit}`, digit] as const);
const F_KEYS: Cap[] = Array.from({ length: 12 }, (_, i) => [`F${i + 1}`, `F${i + 1}`] as const);

/** Rows add up to the same width, so the edges line up. */
function rows(mac: boolean): Cap[][] {
  return [
    [["Escape", "esc", 1.25], ...F_KEYS, ["Power", "", 1.25]],
    [["Backquote", "`"], ...DIGITS, ["Minus", "-"], ["Equal", "="], ["Backspace", mac ? "⌫" : "←", 1.5]],
    [["Tab", mac ? "⇥" : "Tab", 1.5], ...LETTERS("QWERTYUIOP"), ["BracketLeft", "["], ["BracketRight", "]"], ["Backslash", "\\"]],
    [["CapsLock", mac ? "⇪" : "Caps", 1.75], ...LETTERS("ASDFGHJKL"), ["Semicolon", ";"], ["Quote", "'"], ["Enter", "↵", 1.75]],
    [["ShiftLeft", mac ? "⇧" : "Shift", 2.25], ...LETTERS("ZXCVBNM"), ["Comma", ","], ["Period", "."], ["Slash", "/"], ["ShiftRight", mac ? "⇧" : "Shift", 2.25]],
    mac
      ? [["Fn", "fn"], ["ControlLeft", "⌃"], ["AltLeft", "⌥"], ["MetaLeft", "⌘", 1.25], ["Space", "", 5], ["MetaRight", "⌘", 1.25], ["AltRight", "⌥"], ["ArrowLeft", "←"], ["ArrowUp", "↑"], ["ArrowRight", "→"]]
      : [["ControlLeft", "Ctrl", 1.25], ["MetaLeft", "⊞"], ["AltLeft", "Alt"], ["Space", "", 5.75], ["AltRight", "Alt"], ["ControlRight", "Ctrl", 1.5], ["ArrowLeft", "←"], ["ArrowUp", "↑"], ["ArrowRight", "→"]],
  ];
}

const NAMED: Record<string, string> = {
  option: "AltLeft",
  right_option: "AltRight",
  control: "ControlLeft",
  right_control: "ControlRight",
  fn: "Fn",
  right_shift: "ShiftRight",
  right_command: "MetaRight",
};

const MODIFIERS: Record<string, string> = {
  Meta: "MetaLeft",
  Control: "ControlLeft",
  Alt: "AltLeft",
  Shift: "ShiftLeft",
};

/**
 * The drawn keys a stored talk key stands for, or null when this keyboard has
 * no such key (F13, or Right Control on a Mac): a picture without the key it
 * talks about would only confuse.
 */
export function drawnKeys(key: string, platform: TipPlatform): string[] | null {
  const codes = isCombination(key)
    ? key.split("+").map((part) => MODIFIERS[part] ?? part)
    : [NAMED[key] ?? key.toUpperCase()];
  const drawn = new Set(rows(platform === "mac").flat().map(([code]) => code));
  return codes.every((code) => drawn.has(code)) ? codes : null;
}

/** A keyboard with the keys to press lit, and pushed in while they are held. */
export function KeyboardArt({
  platform,
  keys,
  pressed,
}: {
  platform: TipPlatform;
  /** `KeyboardEvent.code`s to light (`drawnKeys`). */
  keys: string[];
  pressed: boolean;
}) {
  return (
    <div className="setup-keyboard" aria-hidden="true">
      {rows(platform === "mac").map((row, index) => (
        <div key={index} className={`setup-keyboard-row${index === 0 ? " is-short" : ""}`}>
          {row.map(([code, legend, width]) => {
            const lit = keys.includes(code);
            return (
              <span
                key={code}
                data-code={code}
                className={`setup-key${lit ? " is-lit" : ""}${lit && pressed ? " is-pressed" : ""}`}
                style={{ flexGrow: width ?? 1 }}
              >
                {legend}
              </span>
            );
          })}
        </div>
      ))}
    </div>
  );
}
