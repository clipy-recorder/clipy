import assert from "node:assert/strict";
import { test } from "node:test";
import { groupTranscriptLines } from "../src/lib/transcriptLines.ts";

const marks = ["\u0964", "\u0965", "\u061F", "\u06D4", "\u0589", "\u1362", "\u1367", "\u104B", "\u17D4"];

test("viewer lines break after non-Latin sentence marks", () => {
  for (const mark of marks) {
    for (const suffix of ["", "”"]) {
      const first = { startMs: 0, endMs: 3000, text: `sentence${mark}${suffix}` };
      const next = { startMs: 3100, endMs: 3500, text: "Next" };
      assert.deepEqual(groupTranscriptLines([first, next]), [first, next], `mark U+${mark.codePointAt(0).toString(16)}`);
    }
  }
});
