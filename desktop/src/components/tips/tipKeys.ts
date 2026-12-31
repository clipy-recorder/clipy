/**
 * Pure helpers for the tip card (`src/routes/TipCard.tsx`): how a key is
 * named on each platform and which sentence a tip shows. No React, no
 * bridge, so `test/` (or a scratch config) can run them in Node.
 *
 * Key names reuse the Shortcuts editor's catalog (`desktop.shortcuts.talk.keys`
 * and `keysWindows`), so a tip calls a key exactly what Settings calls it.
 */
import { formatHotkey, hotkeyKeycaps, isCombination } from "../../lib/hotkey";
import type { DesktopT } from "../../lib/messages";

export type TipPlatform = "mac" | "windows" | "linux";

/** The keys the Shortcuts editor names (`desktop.shortcuts.talk.keys`). */
const NAMED_TALK_KEYS = ["option", "right_option", "control", "right_control", "fn", "right_shift", "right_command"] as const;
type NamedTalkKey = (typeof NAMED_TALK_KEYS)[number];
/** The keys Windows and Linux name in words (`talk.keysWindows`). */
const PC_WORD_KEYS = ["control", "right_control", "right_shift"] as const;

/** The symbol printed on a Mac key. Symbols are the same in every language. */
const MAC_GLYPHS: Partial<Record<NamedTalkKey, string>> = {
  option: "⌥",
  right_option: "⌥",
  control: "⌃",
  right_control: "⌃",
  right_shift: "⇧",
  right_command: "⌘",
};

function isNamed(key: string): key is NamedTalkKey {
  return (NAMED_TALK_KEYS as readonly string[]).includes(key);
}

/** `"off"`, empty or unknown values mean no key. */
export function hasKey(key: string | null | undefined): key is string {
  return !!key && key !== "off";
}

/**
 * The label Settings → Shortcuts shows for a talk key: "⌥", "Right ⇧", "fn"
 * on the Mac, "Right Shift", "Ctrl" on Windows and Linux, "F13" anywhere.
 */
export function shortcutsKeyLabel(key: string, platform: TipPlatform, t: DesktopT): string {
  if (!hasKey(key)) return "";
  if (isCombination(key)) return formatHotkey(key, platform);
  if (!isNamed(key)) return key.toUpperCase();
  if (platform !== "mac" && (PC_WORD_KEYS as readonly string[]).includes(key)) {
    return t(`shortcuts.talk.keysWindows.${key}`);
  }
  return t(`shortcuts.talk.keys.${key}`);
}

/**
 * How a key reads inside a sentence. The Mac adds the key's name to its
 * symbol ("⌥ Option", "⇧ Right Shift"), because a lone symbol is easy to
 * miss in running text; everywhere else it is the Shortcuts label.
 */
export function inlineKeyLabel(key: string, platform: TipPlatform, t: DesktopT): string {
  if (!hasKey(key)) return "";
  if (platform === "mac" && isNamed(key)) {
    const glyph = MAC_GLYPHS[key];
    if (glyph) return `${glyph} ${t(`tips.keyNames.${key}`)}`;
  }
  return shortcutsKeyLabel(key, platform, t);
}

/** What a drawn keycap carries: the big legend, and on the Mac the small word under it. */
export interface Keycap {
  main: string;
  sub: string | null;
  /** Wide enough for a word ("Right Shift"), not one symbol. */
  wide: boolean;
}

export function talkKeycap(key: string, platform: TipPlatform, t: DesktopT): Keycap {
  if (!hasKey(key)) return { main: "?", sub: null, wide: false };
  if (platform === "mac" && isNamed(key)) {
    const glyph = MAC_GLYPHS[key];
    if (glyph) return { main: glyph, sub: t(`tips.keyNames.${key}`), wide: key.startsWith("right_") };
  }
  const main = shortcutsKeyLabel(key, platform, t);
  return { main, sub: null, wide: main.length > 3 };
}

/** The key that points (Flare) during a take: Control on every platform (`commands.rs`). */
export const POINTER_KEY = "control";

/** Esc and Space as each platform prints them. */
export function escLabel(platform: TipPlatform, t: DesktopT): string {
  return platform === "mac" ? t("tips.keyNames.escMac") : t("tips.keyNames.esc");
}

/**
 * The default hotkeys (`commands.rs` DEFAULT_HOTKEY, `recorder_actions.rs`),
 * used until the real ones load or when they cannot be read.
 */
export function defaultHotkeys(platform: TipPlatform): { stop: string; pause: string; clipboard: string } {
  return platform === "mac"
    ? { stop: "Meta+Alt+KeyR", pause: "Meta+Alt+KeyP", clipboard: "Meta+Shift+KeyV" }
    : { stop: "Control+Alt+KeyR", pause: "Control+Alt+KeyP", clipboard: "Control+Shift+KeyV" };
}

/** Keycaps for a stored hotkey in the tip's platform style ("⇧⌘V" or "Ctrl+Shift+V"). */
export function hotkeyCaps(hotkey: string, platform: TipPlatform): string[] {
  return hotkeyKeycaps(hotkey, platform);
}

/** The shape of a tip this module reads (a `TipDto` without the window fields). */
export interface TipCopyInput {
  id: string;
  platform: TipPlatform;
  showKey: string;
  dictateKey: string;
  /** The Do key, which only doKey names. */
  doKey?: string;
  /** The key of the take that raised a hands-free tip (falls back to the show key). */
  talkKey?: string;
  spaceHandsFree: boolean;
  /** doLanguages: the language's code. */
  language?: string | null;
  /** The card's extra button; recordDone has "openLibrary" only for a Local take. */
  action?: string | null;
}

/** Hotkeys the copy depends on; an empty string means the action is off. */
export interface TipHotkeys {
  stop: string;
  pause: string;
  clipboard: string;
}

/** The talk key a tip is about: the Show key, else the Dictate key. */
export function talkKeyFor(tip: TipCopyInput): string {
  if (tip.id === "dictateIntro" || tip.id === "dictateLearns") return tip.dictateKey;
  if ((tip.id === "talkHandsFree" || tip.id === "talkHandsFreeStop") && tip.talkKey && hasKey(tip.talkKey)) {
    return tip.talkKey;
  }
  return hasKey(tip.showKey) ? tip.showKey : tip.dictateKey;
}

/**
 * Which body sentence a tip shows, as a key under `desktop.tips`. The
 * variants follow the user's setup: no talk key yet, key + Space on or off,
 * a pause or clipboard shortcut switched off.
 */
export function tipBodyKey(tip: TipCopyInput, hotkeys: TipHotkeys): string {
  const key = talkKeyFor(tip);
  switch (tip.id) {
    case "talkIntro":
      return hasKey(tip.showKey) ? "talkIntro.body" : "talkIntro.bodyOff";
    case "talkHandsFree":
      if (!hasKey(key)) return "talkIntro.bodyOff";
      return tip.spaceHandsFree && key === (tip.talkKey ?? tip.showKey) ? "talkHandsFree.bodySpace" : "talkHandsFree.body";
    case "talkHandsFreeStop":
      return hasKey(key) ? "talkHandsFreeStop.body" : "talkIntro.bodyOff";
    case "dictateIntro":
      return hasKey(tip.dictateKey) ? "dictateIntro.body" : "dictateIntro.bodyOff";
    case "doKey":
      return hasKey(tip.doKey) ? "doKey.body" : "doKey.bodyOff";
    case "clipboardHistory":
      return hotkeys.clipboard ? "clipboardHistory.body" : "clipboardHistory.bodyNoShortcut";
    case "recordStart":
      return hotkeys.pause ? "recordStart.body" : "recordStart.bodyNoPause";
    case "recordDone":
      // An Instant take was uploaded to Clipy; only a Local take is in the library.
      return tip.action === "openLibrary" ? "recordDone.body" : "recordDone.bodyCloud";
    default:
      return `${tip.id}.body`;
  }
}

/** The quieter second sentence under the body, as a key under `desktop.tips`. */
export function tipNoteKey(tip: TipCopyInput, bodyKey: string): string {
  if (bodyKey === "talkIntro.bodyOff") return "talkIntro.noteOff";
  if (bodyKey === "recordDone.bodyCloud") return "recordDone.noteCloud";
  return `${tip.id}.note`;
}

/** Every tip id the card knows (`TipId::as_str`), in order. */
export const TIP_IDS = [
  "talkIntro",
  "talkHandsFree",
  "talkHandsFreeStop",
  "talkPoint",
  "talkPasted",
  "dictateIntro",
  "dictateLearns",
  "clipboardHistory",
  "doLanguages",
  "doKey",
  "recordStart",
  "recordDone",
] as const;
export type TipIdName = (typeof TIP_IDS)[number];

export function isKnownTip(id: string): id is TipIdName {
  return (TIP_IDS as readonly string[]).includes(id);
}

/** A language's own name in the app's language: "hi" is "Hindi" in English. */
export function languageName(code: string | null | undefined, locale: string): string {
  const tag = code || "hi";
  try {
    return new Intl.DisplayNames([locale], { type: "language" }).of(tag) ?? tag;
  } catch {
    return tag;
  }
}

/** A greeting in the language, for the picture. */
export const HELLO: Record<string, string> = {
  ar: "مرحبا",
  bg: "Здравей",
  cs: "Ahoj",
  da: "Hej",
  de: "Hallo",
  el: "Γειά",
  es: "Hola",
  et: "Tere",
  fi: "Hei",
  fr: "Salut",
  he: "שלום",
  hi: "नमस्ते",
  hr: "Bok",
  hu: "Szia",
  it: "Ciao",
  ja: "こんにちは",
  ko: "안녕하세요",
  lt: "Labas",
  lv: "Sveiki",
  nb: "Hei",
  nl: "Hallo",
  nn: "Hei",
  no: "Hei",
  pl: "Cześć",
  pt: "Olá",
  ro: "Salut",
  ru: "Привет",
  sk: "Ahoj",
  sl: "Živjo",
  sv: "Hej",
  th: "สวัสดี",
  tr: "Merhaba",
  uk: "Привіт",
  vi: "Xin chào",
  zh: "你好",
};

/** "Mac", "PC" or "computer" for `{device}`. */
export function deviceKey(platform: TipPlatform): string {
  return `tips.device.${platform}`;
}

/** Action button label key; null for an action the card does not know. */
export function actionLabelKey(action: string | null): string | null {
  switch (action) {
    case "openShortcuts":
    case "openDictionary":
    case "openClipboard":
    case "getLanguages":
    case "openLibrary":
      return `tips.actions.${action}`;
    default:
      return null;
  }
}
