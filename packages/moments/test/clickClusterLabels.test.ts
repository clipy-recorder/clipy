import { describe, expect, it } from "vitest";
import { buildCursorEvidenceFromTrack } from "../src/generated/keyMomentsCursorContext.js";
import { planMoments, type LocalMomentInput } from "../src/index.js";

const down = (time_ms: number, x: number, y = 100) => ({ kind: "down" as const, time_ms, x, y, button: 1 });
const label = (time_ms: number, text: string) => ({ time_ms, role: "button", label: text });

function plannerInput(interactions: ReturnType<typeof down>[], clickElements: ReturnType<typeof label>[]): LocalMomentInput {
  return {
    schemaVersion: 2,
    durationMs: 20_000,
    transcript: [],
    interactions,
    clickElements,
    interactionSelection: "bounded sample; full stream retained locally",
    capture: { x: 0, y: 0, width: 1920, height: 1080, output_width: 1920, output_height: 1080 },
  } as LocalMomentInput;
}

describe("click cluster labels (issue #450)", () => {
  it("adopts the label of a click that merges into an unlabeled cluster", async () => {
    // The first click has no click_elements entry within the ±50 ms lookup
    // window (a common miss for the first click of a double-click); the
    // second does. Its label is evidence for the same gesture, so the moment
    // must be captioned with it.
    const { plan } = await planMoments(plannerInput([down(1000, 100), down(1500, 105)], [label(1500, "Save")]));
    if (!("schemaVersion" in plan)) throw new Error("expected a v2 plan");
    expect(plan.moments.map((m) => [m.timestamp_ms, m.reason])).toEqual([
      [1000, "Clicks 'Save' 2 times (no narration at this moment)"],
    ]);
  });

  it("splits rapid clicks on different controls even with an unlabeled click in between", async () => {
    // A cluster with no label is a wildcard in the merge condition; leaving it
    // unlabeled lets it chain: clicks on "Open" and "Cancel" would otherwise
    // collapse into one "Clicks here 3 times" moment.
    const { plan } = await planMoments(
      plannerInput([down(1000, 100), down(1500, 105), down(2000, 102)], [label(1500, "Open"), label(2000, "Cancel")]),
    );
    if (!("schemaVersion" in plan)) throw new Error("expected a v2 plan");
    expect(plan.moments.map((m) => [m.timestamp_ms, m.reason])).toEqual([
      [1000, "Clicks 'Open' 2 times (no narration at this moment)"],
      [2000, "Clicks 'Cancel' (no narration at this moment)"],
    ]);
  });

  it("adopts a selector the same way it adopts a label", () => {
    const evidence = buildCursorEvidenceFromTrack(
      {
        events: [down(1000, 100), down(1500, 105)],
        click_elements: [{ time_ms: 1500, label: null, selector: "#save" }],
        capture: { x: 0, y: 0, width: 1920, height: 1080 },
      },
      { durationMs: 20_000, frameWidth: 1920, frameHeight: 1080 },
    );
    expect(evidence.clicks).toHaveLength(1);
    expect(evidence.clicks[0]).toMatchObject({ count: 2, label: null, selector: "#save" });
  });
});
