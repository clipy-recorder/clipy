import { describe, expect, it } from "vitest";
import { cutText, fuseMoments } from "../src/generated/keyMomentsFusion.js";

describe("cutText", () => {
  it("returns short text unchanged", () => {
    expect(cutText("hello", 10)).toBe("hello");
    expect(cutText("hello", 5)).toBe("hello");
  });

  it("backs up instead of splitting surrogate pairs", () => {
    expect(cutText("ab😀cd", 3)).toBe("ab");
    expect(cutText("ab😀cd", 4)).toBe("ab😀");
  });

  it("keeps combining marks and Indic vowel signs attached", () => {
    expect(cutText("x की", 3)).toBe("x ");
    expect(cutText("cafe\u0301!", 4)).toBe("caf");
  });

  it("backs up before a dangling Hindi virama", () => {
    const narration =
      "अअअअअअ अब मैं इस बटन पर क्लिक करके सेटिंग्स खोलता हूँ और फिर हम नोटिफिकेशन वाले हिस्से में जाकर स्क्रीन रिकॉर्डिंग की अनुमति देंगे ताकि वीडियो ठीक से बने";
    expect(narration.slice(0, 110).endsWith("\u094D")).toBe(true);
    expect(cutText(narration, 110).endsWith("\u094D")).toBe(false);
    expect(cutText("रिकॉर्ड", 6)).toBe("रिकॉ");
  });

  it("keeps ZWJ and ZWNJ sequences from leaving trailing joiners", () => {
    expect(cutText("x a\u200Db", 4)).toBe("x ");
    expect(cutText("x a\u200Cb", 4)).toBe("x ");
    expect(cutText("a\u200Db", 2)).toBe("");
  });

  it("prevents fuseMoments captions from ending narration on a dangling virama", () => {
    const narration =
      "अअअअअअ अब मैं इस बटन पर क्लिक करके सेटिंग्स खोलता हूँ और फिर हम नोटिफिकेशन वाले हिस्से में जाकर स्क्रीन रिकॉर्डिंग की अनुमति देंगे ताकि वीडियो ठीक से बने";
    const moments = fuseMoments({
      clicks: [{ tMs: 1000, x: 10, y: 10, count: 1, label: "Save", selector: null }],
      deixis: [],
      moves: [],
      hovers: [],
      segments: [{ start: 0, end: 5, text: narration }],
      durationMs: 6000,
      maxMoments: 5,
      normalizeAt: (x, y) => ({ x, y }),
    });
    expect(moments).toHaveLength(1);
    expect(moments[0].caption).not.toContain("\u094D…");
  });
});
