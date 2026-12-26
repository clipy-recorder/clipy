import { describe, expect, it } from "vitest";
import englishDesktop from "../src/vendor/i18n/messages/en/desktop.json";
import { englishT } from "../src/lib/messages";
import {
  TIP_IDS,
  actionLabelKey,
  defaultHotkeys,
  escLabel,
  hotkeyCaps,
  inlineKeyLabel,
  shortcutsKeyLabel,
  talkKeyFor,
  talkKeycap,
  tipBodyKey,
  tipNoteKey,
  type TipCopyInput,
  type TipPlatform,
} from "../src/components/tips/tipKeys";

const t = englishT;

function tip(over: Partial<TipCopyInput> = {}): TipCopyInput {
  return { id: "talkIntro", platform: "mac", showKey: "option", dictateKey: "control", spaceHandsFree: true, ...over };
}

const ON = { stop: "Meta+Alt+KeyR", pause: "Meta+Alt+KeyP", clipboard: "Meta+Shift+KeyV" };

function messageAt(path: string): unknown {
  return path.split(".").reduce<unknown>((node, part) => (node as Record<string, unknown> | undefined)?.[part], englishDesktop);
}

describe("talk key labels", () => {
  it("uses the Shortcuts editor's names", () => {
    expect(shortcutsKeyLabel("option", "mac", t)).toBe("⌥");
    expect(shortcutsKeyLabel("right_shift", "mac", t)).toBe("Right ⇧");
    expect(shortcutsKeyLabel("right_shift", "windows", t)).toBe("Right Shift");
    expect(shortcutsKeyLabel("right_control", "linux", t)).toBe("Right Ctrl");
    expect(shortcutsKeyLabel("control", "windows", t)).toBe("Ctrl");
    expect(shortcutsKeyLabel("f13", "windows", t)).toBe("F13");
    expect(shortcutsKeyLabel("off", "linux", t)).toBe("");
  });

  it("adds the key's name to a Mac symbol in a sentence", () => {
    expect(inlineKeyLabel("option", "mac", t)).toBe("⌥ Option");
    expect(inlineKeyLabel("right_option", "mac", t)).toBe("⌥ Right Option");
    expect(inlineKeyLabel("control", "mac", t)).toBe("⌃ Control");
    expect(inlineKeyLabel("fn", "mac", t)).toBe("fn");
    expect(inlineKeyLabel("Ctrl+Shift+KeyD", "mac", t)).toBe("⌃⇧D");
    expect(inlineKeyLabel("control", "windows", t)).toBe("Ctrl");
    expect(inlineKeyLabel("right_shift", "linux", t)).toBe("Right Shift");
  });

  it("draws a Mac keycap with a symbol and a word, a PC keycap with the name", () => {
    expect(talkKeycap("option", "mac", t)).toEqual({ main: "⌥", sub: "Option", wide: false });
    expect(talkKeycap("right_shift", "mac", t)).toEqual({ main: "⇧", sub: "Right Shift", wide: true });
    expect(talkKeycap("right_shift", "windows", t)).toEqual({ main: "Right Shift", sub: null, wide: true });
    expect(talkKeycap("f13", "linux", t)).toEqual({ main: "F13", sub: null, wide: false });
    expect(talkKeycap("off", "linux", t).main).toBe("?");
  });

  it("names Esc and the hotkeys each platform's way", () => {
    expect(escLabel("mac", t)).toBe("esc");
    expect(escLabel("windows", t)).toBe("Esc");
    expect(hotkeyCaps(defaultHotkeys("mac").clipboard, "mac")).toEqual(["⌘", "⇧", "V"]);
    expect(hotkeyCaps(defaultHotkeys("windows").clipboard, "windows")).toEqual(["Ctrl", "Shift", "V"]);
    expect(hotkeyCaps(defaultHotkeys("linux").stop, "linux")).toEqual(["Ctrl", "Alt", "R"]);
  });
});

describe("copy variants", () => {
  it("asks for a talk key when Show is off", () => {
    expect(tipBodyKey(tip({ showKey: "off", platform: "linux" }), ON)).toBe("talkIntro.bodyOff");
    expect(tipNoteKey(tip(), "talkIntro.bodyOff")).toBe("talkIntro.noteOff");
    expect(tipBodyKey(tip(), ON)).toBe("talkIntro.body");
  });

  it("mentions key + Space only when it works", () => {
    expect(tipBodyKey(tip({ id: "talkHandsFree" }), ON)).toBe("talkHandsFree.bodySpace");
    expect(tipBodyKey(tip({ id: "talkHandsFree", spaceHandsFree: false }), ON)).toBe("talkHandsFree.body");
    // Space belongs to the Show key; a tip about the Dictate key leaves it out.
    expect(tipBodyKey(tip({ id: "talkHandsFree", showKey: "off" }), ON)).toBe("talkHandsFree.body");
    expect(talkKeyFor(tip({ id: "talkHandsFree", showKey: "off" }))).toBe("control");
  });

  it("follows switched-off shortcuts and keys", () => {
    expect(tipBodyKey(tip({ id: "dictateIntro", dictateKey: "off" }), ON)).toBe("dictateIntro.bodyOff");
    expect(tipBodyKey(tip({ id: "doKey", doKey: "Ctrl+Shift+KeyD" }), ON)).toBe("doKey.body");
    expect(tipBodyKey(tip({ id: "doKey", doKey: "off" }), ON)).toBe("doKey.bodyOff");
    expect(tipBodyKey(tip({ id: "clipboardHistory" }), { ...ON, clipboard: "" })).toBe("clipboardHistory.bodyNoShortcut");
    expect(tipBodyKey(tip({ id: "recordStart" }), { ...ON, pause: "" })).toBe("recordStart.bodyNoPause");
    expect(tipBodyKey(tip({ id: "recordDone", action: "openLibrary" }), ON)).toBe("recordDone.body");
    expect(tipBodyKey(tip({ id: "recordDone", action: null }), ON)).toBe("recordDone.bodyCloud");
    expect(tipNoteKey(tip({ id: "recordDone" }), "recordDone.bodyCloud")).toBe("recordDone.noteCloud");
  });

  it("has a title, every body variant and a note in the catalog", () => {
    const platforms: TipPlatform[] = ["mac", "windows", "linux"];
    for (const id of TIP_IDS) {
      expect(typeof messageAt(`tips.${id}.title`)).toBe("string");
      for (const platform of platforms) {
        for (const showKey of ["option", "off"]) {
          for (const dictateKey of ["control", "off"]) {
            for (const spaceHandsFree of [true, false]) {
              for (const hotkeys of [ON, { stop: ON.stop, pause: "", clipboard: "" }]) {
                const input = tip({ id, platform, showKey, dictateKey, spaceHandsFree });
                const body = tipBodyKey(input, hotkeys);
                expect(typeof messageAt(`tips.${body}`), body).toBe("string");
                const note = tipNoteKey(input, body);
                expect(typeof messageAt(`tips.${note}`), note).toBe("string");
              }
            }
          }
        }
      }
    }
  });

  it("never uses an em dash", () => {
    expect(JSON.stringify(messageAt("tips"))).not.toContain("—");
  });

  it("labels each action button", () => {
    expect(actionLabelKey("openShortcuts")).toBe("tips.actions.openShortcuts");
    expect(actionLabelKey("openLibrary")).toBe("tips.actions.openLibrary");
    expect(actionLabelKey(null)).toBeNull();
    expect(actionLabelKey("somethingNew")).toBeNull();
  });
});

describe("hands-free tips raised by a Dictate take", () => {
  it("name the dictate key", () => {
    const input = tip({ id: "talkHandsFree", talkKey: "control", spaceHandsFree: false });
    expect(talkKeyFor(input)).toBe("control");
    expect(tipBodyKey(input, ON)).toBe("talkHandsFree.body");
  });
});
