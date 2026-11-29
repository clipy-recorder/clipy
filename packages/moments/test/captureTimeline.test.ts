import { expect, it } from "vitest";
import { localMomentInput, planMoments, type LocalMomentInput } from "../src/index.js";

const capture = { x: 0, y: 0, width: 200, height: 200 };
const moved = { ...capture, x: 20, time_ms: 2000 };
const input: LocalMomentInput = {
  schemaVersion: 2, durationMs: 5000, capture, captureTimeline: [moved],
  interactions: [], transcript: [], clickElements: [], interactionSelection: "bounded sample; full stream retained locally",
};

it.each([
  [1999, 1999, 0.3], // the initial rectangle still applies
  [1999.6, 2000, 0.2], // the emitted frame rounds up across the change
  [2000, 2000, 0.2],
  [5000, 4999, 0.2], // a change at the end cannot apply to the last frame
])("normalizes a click at %s against its emitted frame", async (time_ms, frame_at_ms, x) => {
  const { plan } = await planMoments({
    ...input, captureTimeline: [moved, { ...moved, x: 400, time_ms: 5000 }],
    interactions: [{ kind: "down", time_ms, x: 60, y: 40, button: 1 }],
  });
  expect(plan.moments).toEqual([expect.objectContaining({ frame_at_ms, source: "click", x, y: 0.2 })]);
});

it("rejects ambiguous or invalid viewport changes", () => {
  for (const captureTimeline of [
    [moved, moved],
    [moved, { ...moved, time_ms: 1999 }],
    [{ ...moved, width: 0 }],
    [{ ...moved, time_ms: 5001 }],
    [{ ...moved, time_ms: -1 }],
  ]) {
    expect(localMomentInput.safeParse({ ...input, captureTimeline }).success).toBe(false);
  }
  expect(localMomentInput.safeParse({ ...input, capture: undefined }).success).toBe(false);
});
