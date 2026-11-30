import { describe, expect, it } from "vitest";
import { samplesToEvents, type PointerSample } from "../../capture/src/index.js";
import { samplesToEventsInSegments } from "../../capture/src/sidecar.js";
import { boundInteractions, planMoments } from "../src/index.js";

const sample = (t: number, x = 40): PointerSample => ({ t, x, y: 40, buttons: 0 });
const polls = (x: (i: number) => number) => Array.from({ length: 101 }, (_, i) => sample(i * 50, x(i)));

async function rests(samples: PointerSample[], durationMs = 5000) {
  const interactions = samplesToEvents(samples, 0, durationMs);
  return planRests(interactions, durationMs);
}

async function planRests(interactions: ReturnType<typeof samplesToEvents>, durationMs: number) {
  const { plan } = await planMoments({
    schemaVersion: 2, durationMs, transcript: [], interactions, clickElements: [],
    interactionSelection: "bounded sample; full stream retained locally",
    capture: { x: 0, y: 0, width: 200, height: 200 },
  });
  if (!("schemaVersion" in plan)) throw new Error("expected a v2 plan");
  return { interactions, hovers: plan.moments.filter(m => m.source === "hover") };
}

describe("captured pointer rests", () => {
  it("keeps a stationary rest with two observed endpoints", async () => {
    const { interactions, hovers } = await rests(polls(() => 40));
    expect(interactions.map(e => e.time_ms)).toEqual([0, 5000]);
    expect(hovers).toMatchObject([{ frame_at_ms: 4999, x: 0.2, y: 0.2 }]);
  });

  it("uses the pointer visible on the last frame of a slightly jittery rest", async () => {
    const { hovers } = await rests(polls(i => 40 + i % 2));
    expect(hovers).toMatchObject([{ frame_at_ms: 4999, x: 0.205, y: 0.2 }]);
  });

  it("ends a rest at its last observed poll before departure or capture loss", async () => {
    const parked = [sample(0), sample(1000), sample(2200)];
    for (const tail of [[], [sample(2250, 140)], [sample(5100, 140)]]) {
      expect((await rests([...parked, ...tail])).hovers).toMatchObject([{ frame_at_ms: 2200, x: 0.2 }]);
    }
  });

  it("clips a confirmed hold when the pointer tracker outlasts the video", async () => {
    const track = (x: number) => samplesToEvents([sample(0), sample(5050, x)], 0);
    expect((await planRests(track(40), 5000)).hovers).toMatchObject([{ frame_at_ms: 4999, x: 0.2 }]);
    expect((await planRests(track(41), 5000)).hovers).toEqual([]);
    expect((await planRests(boundInteractions(track(40), 1), 5000)).hovers).toEqual([]);
  });

  it("keeps a pause or failed poll between two short observations from creating a hover", async () => {
    const samples = [sample(0), sample(900), sample(5000), sample(5900)];
    const resumed = samplesToEventsInSegments(samples, [
      { startedAt: 0, endedAt: 1000, videoMs: 1200 },
      { startedAt: 5000, endedAt: 6000 },
    ]);
    expect(resumed.map(e => [e.kind, e.time_ms])).toEqual([
      ["move", 0], ["move", 900], ["pointer_gap", 1200], ["move", 1200], ["move", 2100],
    ]);
    expect((await planRests(resumed, 2200)).hovers).toEqual([]);
    expect((await planRests(boundInteractions(resumed, 3), 2200)).hovers).toEqual([]);
    samples[2].afterGap = true;
    expect((await rests(samples, 6000)).hovers).toEqual([]);
  });

  it("places the pre-pause rest before the first resumed video frame", async () => {
    const segments = [{ startedAt: 0, endedAt: 2400 }, { startedAt: 6000, endedAt: 8000 }];
    for (const tail of [[], [sample(6150, 150)]]) {
      const events = samplesToEventsInSegments([sample(0), sample(2400), ...tail], segments);
      expect((await planRests(events, 4400)).hovers).toMatchObject([{ frame_at_ms: 2399, x: 0.2 }]);
    }
  });

  it("keeps a genuine resumed rest on the pause-excluded measured video clock", async () => {
    const events = samplesToEventsInSegments([sample(0), sample(900), sample(5000, 100), sample(7500, 100)], [
      { startedAt: 0, endedAt: 1000, videoMs: 1200 },
      { startedAt: 5000, endedAt: 8000 },
    ]);
    expect((await planRests(events, 4200)).hovers).toMatchObject([{ frame_at_ms: 3700, x: 0.5 }]);
  });

  it("retains a real click even when interruptions alone exceed the interaction budget", async () => {
    const interrupted: ReturnType<typeof samplesToEvents> = [];
    for (let i = 0; i < 8000; i++) {
      interrupted.push({ kind: "move", time_ms: 2 * i, x: 40, y: 40 });
      interrupted.push({ kind: "pointer_gap", time_ms: 2 * i + 1 });
    }
    const click = { kind: "down", time_ms: 16000, x: 40, y: 40, button: 1 } as const;
    const bounded = boundInteractions([...interrupted, click], 25);
    expect(bounded).toContain(click);
    expect(bounded.some(e => e.kind === "move")).toBe(true);
    expect(bounded.length).toBeLessThanOrEqual(25);
    expect((await planRests(bounded, 17000)).hovers).toEqual([]);
    expect(boundInteractions([...interrupted.filter(e => e.kind === "pointer_gap"), click], 25)).toEqual([click]);
  });

  it("requires evidence of a sustained rest", async () => {
    for (const samples of [[], [sample(0)], [sample(0), sample(1950)], polls(i => i % 2 ? 140 : 40)]) {
      expect((await rests(samples)).hovers).toEqual([]);
    }
  });
});
