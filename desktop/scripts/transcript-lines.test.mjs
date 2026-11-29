
import { describe, it } from "node:test";
import assert from "node:assert/strict";

import { findTranscriptMatches } from "../src/lib/transcriptLines.ts";

describe("findTranscriptMatches", () => {
  const lines = [
    {
      startMs: 1000,
      endMs: 3000,
      text: "I love café!",
    },
  ];

  it("finds matches regardless of accents", () => {
    const result = findTranscriptMatches(lines, "cafe");

    assert.equal(result.length, 1);
    assert.equal(result[0].startIndex, 7);
    assert.equal(result[0].endIndex, 11);
    assert.equal(result[0].timestampMs, 1000);
  });

  it("finds matches regardless of letter case and punctuation", () => {
    const result = findTranscriptMatches(
      [{ startMs: 0, endMs: 2000, text: "Hello, WORLD!" }],
      "hello world"
    );

    assert.equal(result.length, 1);
  });

  it("returns no matches when the query is not found", () => {
    const result = findTranscriptMatches(lines, "banana");

    assert.deepEqual(result, []);
  });

  it("returns no matches for an empty query", () => {
    const result = findTranscriptMatches(lines, "   ");

    assert.deepEqual(result, []);
  });

  it("handles emoji characters without incorrect highlight positions", () => {
    const result = findTranscriptMatches(
      [{ startMs: 1000, endMs: 3000, text: "Hi 😀 café!" }],
      "😀"
    );

    assert.equal(result.length, 1);
    assert.equal(result[0].startIndex, 3);
    assert.equal(result[0].endIndex, 5);
  });
});
