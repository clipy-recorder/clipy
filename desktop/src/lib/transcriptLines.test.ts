import { expect, it } from "vitest";
import { groupTranscriptLines } from "./transcriptLines";

const first = { startMs: 0, endMs: 200, text: "hello" };

it("keeps words on the same line after 699 ms of silence", () => {
  const second = { startMs: 899, endMs: 1100, text: "again" };
  expect(groupTranscriptLines([first, second])).toEqual([
    { startMs: 0, endMs: 1100, text: "hello again" },
  ]);
});

it("starts a new line at exactly 700 ms of silence", () => {
  const second = { startMs: 900, endMs: 1100, text: "again" };
  expect(groupTranscriptLines([first, second])).toEqual([first, second]);
});
