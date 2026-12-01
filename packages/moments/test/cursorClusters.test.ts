import { describe, expect, it } from "vitest";
import { buildCursorEvidenceFromTrack } from "../src/generated/keyMomentsCursorContext.js";

const down = (t: number, x: number, y: number) => ({
  kind: "down",
  time_ms: t,
  x,
  y,
  delta_x: null,
  delta_y: null,
  key_code: null,
  button: 1,
  cursor_type: null,
  active: null,
});

const evidence = (taps: number[]) =>
  buildCursorEvidenceFromTrack(
    { events: taps.flatMap((t) => [down(t, 100, 100), { kind: "up", time_ms: t + 10, x: 100, y: 100, delta_x: null, delta_y: null, key_code: null, button: 1, cursor_type: null, active: null }]), click_elements: [] },
    { durationMs: 2000, frameWidth: null, frameHeight: null },
  ).clicks;

describe("click clusters chain across consecutive gaps", () => {
  it("groups clicks whose total span exceeds the gap while each step stays within it", () => {
    const clicks = evidence([0, 800, 1600]);
    expect(clicks).toEqual([{ tMs: 0, x: 100, y: 100, count: 3, label: null }]);
  });

  it("splits clicks farther apart than the gap", () => {
    const clicks = evidence([0, 2000]);
    expect(clicks).toEqual([
      { tMs: 0, x: 100, y: 100, count: 1, label: null },
      { tMs: 2000, x: 100, y: 100, count: 1, label: null },
    ]);
  });

  it("leaves a single tap as one cluster", () => {
    expect(evidence([500])).toEqual([{ tMs: 500, x: 100, y: 100, count: 1, label: null }]);
  });
});
