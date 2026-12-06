import type { ClipEntryDto } from "./bridge";
import { englishT, type DesktopT } from "./messages";
import { countGraphemes } from "./graphemeCount.ts";

/**
 * What a clipboard history item looks like it is, for its icon and colour in
 * the picker. A best guess from the text alone: it never changes what gets
 * pasted, so a wrong guess only costs a different icon.
 */
export type ClipKind = "image" | "color" | "link" | "email" | "code" | "text";

/** The kind's label on a row, e.g. "Link" (`clipboard.kinds`). */
export function clipKindLabel(kind: ClipKind, t: DesktopT = englishT): string {
  return t(`clipboard.kinds.${kind}`);
}

const HEX_COLOR = /^#(?:[0-9a-f]{3}|[0-9a-f]{4}|[0-9a-f]{6}|[0-9a-f]{8})$/i;
const CSS_COLOR_FN = /^([a-z-]+)\(([\s\S]*)\)$/i;
const NUM_RE = /^[+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:e[+-]?\d+)?$/i;
const PCT_RE = /^[+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:e[+-]?\d+)?%$/i;
const ANGLE_RE = /^[+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:e[+-]?\d+)?(?:deg|rad|grad|turn)$/i;
const COLOR_SPACES = new Set([
  "srgb",
  "srgb-linear",
  "display-p3",
  "display-p3-linear",
  "a98-rgb",
  "prophoto-rgb",
  "rec2020",
  "xyz",
  "xyz-d50",
  "xyz-d65",
]);

const isNumber = (s: string) => NUM_RE.test(s);
const isPercent = (s: string) => PCT_RE.test(s);
const isNumOrPct = (s: string) => isNumber(s) || isPercent(s);
const isHue = (s: string) => isNumber(s) || ANGLE_RE.test(s);
const isNone = (s: string) => s.toLowerCase() === "none";
const isComponent = (s: string, hue = false) => isNone(s) || (hue ? isHue(s) : isNumOrPct(s));
const isAlpha = (s: string, allowNone: boolean) => (allowNone && isNone(s)) || isNumOrPct(s);

/** Validates legacy (CSS Color 3) and modern (CSS Color 4) color functions. */
function isCssColor(text: string): boolean {
  const match = CSS_COLOR_FN.exec(text);
  if (!match) return false;

  const fn = match[1].toLowerCase();
  const body = match[2].trim();
  if (!body) return false;

  if (body.includes(",")) {
    if (body.includes("/")) return false;
    const parts = body.split(",").map((p) => p.trim());
    if (parts.length !== 3 && parts.length !== 4) return false;
    if (parts.length === 4 && !isAlpha(parts[3], false)) return false;
    if (fn === "rgb" || fn === "rgba") {
      return parts.slice(0, 3).every(isNumber) || parts.slice(0, 3).every(isPercent);
    }
    if (fn === "hsl" || fn === "hsla") {
      return isHue(parts[0]) && isPercent(parts[1]) && isPercent(parts[2]);
    }
    return false;
  }

  const slashParts = body.split("/");
  if (slashParts.length > 2) return false;
  if (slashParts.length === 2) {
    const alpha = slashParts[1].trim();
    if (!alpha || !isAlpha(alpha, true)) return false;
  }

  const tokens = slashParts[0].trim().split(/\s+/);
  switch (fn) {
    case "rgb":
    case "rgba":
    case "lab":
    case "oklab":
      return tokens.length === 3 && tokens.every((t) => isComponent(t));
    case "hsl":
    case "hsla":
    case "hwb":
      return tokens.length === 3 && isComponent(tokens[0], true) && isComponent(tokens[1]) && isComponent(tokens[2]);
    case "lch":
    case "oklch":
      return tokens.length === 3 && isComponent(tokens[0]) && isComponent(tokens[1]) && isComponent(tokens[2], true);
    case "color":
      return tokens.length === 4 && COLOR_SPACES.has(tokens[0].toLowerCase()) && tokens.slice(1).every((t) => isComponent(t));
    default:
      return false;
  }
}
const LINK = /^https?:\/\/[^\s]+$/i;
const EMAIL = /^[^\s@]+@[^\s@]+\.[a-z]{2,}$/i;
// A shell command, or text with the punctuation code is made of. Prose has
// commas and full stops, rarely braces, semicolons at line ends or `=>`.
const SHELL = /^(?:\$\s*)?(?:pnpm|npm|npx|yarn|git|cd|ls|cat|curl|brew|cargo|docker|kubectl|ssh|sudo|python3?|node)\s/;
const CODE_MARKS = /[{}]|;\s*$|=>|\(\)|^\s*(?:const|let|var|function|import|export|return|def|class|fn|pub|SELECT|select)\b|<\/?[a-z][\w-]*[\s>]/m;

export function clipKind(entry: Pick<ClipEntryDto, "text" | "image">): ClipKind {
  if (entry.image) return "image";
  const text = entry.text.trim();
  if (!text) return "text";
  if (!/\s/.test(text)) {
    if (HEX_COLOR.test(text)) return "color";
    if (LINK.test(text)) return "link";
    if (EMAIL.test(text)) return "email";
  }
  if (isCssColor(text)) return "color";
  if (SHELL.test(text) || CODE_MARKS.test(text)) return "code";
  return "text";
}

/** The CSS colour a "color" item names, or null when it is something else. */
export function clipSwatch(entry: Pick<ClipEntryDto, "text" | "image">): string | null {
  return clipKind(entry) === "color" ? entry.text.trim() : null;
}

/** The second line of a row: the host for a link, else its size. */
export function clipDetail(entry: Pick<ClipEntryDto, "text" | "image">, t: DesktopT = englishT): string {
  if (entry.image) return `${entry.image.width}×${entry.image.height}`;
  // A copied line often brings its line break, which does not start another line.
  const text = entry.text.replace(/\r?\n$/, "");
  if (clipKind(entry) === "link") {
    try {
      return new URL(text.trim()).hostname;
    } catch {
      // Fall through to the size.
    }
  }
  // Counts as strings, so a long item reads "1234 characters", not "1,234".
  const lines = text.split("\n").length;
  if (lines > 1) return t("clipboard.lines", { lines: String(lines) });
  const chars = countGraphemes(text);
  return t("clipboard.characters", { count: chars, chars: String(chars) });
}

/** The first non-empty line, which is what a row shows. */
export function clipFirstLine(text: string): string {
  return text.split("\n").find((line) => line.trim()) ?? "";
}
