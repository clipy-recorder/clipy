    expect(r.planner).toBe("rules");
    expect(r.modelFallback).toBe("provider_error");
    expect(r.plan).toEqual(rulesOnly.plan);
    expect(v2(r.plan).find((m) => m.source === "flare")).toBeDefined();
  });

  it("does not fall back when the call was cancelled", async () => {
    const { provider } = await brokenProvider();
    const ac = new AbortController();
    ac.abort();
    await expect(planMoments(payload(), { provider, signal: ac.signal, onModelFailure: "rules" })).rejects.toBeDefined();
  });
});

describe("long captures", () => {
  // A 10-minute take: the pointer sampled at 20 Hz, plus clicks and a held key.
  function tenMinutes(): LocalMomentInput["interactions"] {
    const events: LocalMomentInput["interactions"] = [];
    for (let i = 0; i < 12_000; i++) {
      const t = i * 50;
      events.push({ kind: "move", time_ms: t, x: 100 + (i % 500), y: 200 });
      if (i % 600 === 300) events.push({ kind: "down", time_ms: t, x: 100 + (i % 500), y: 200, button: 0 }, { kind: "up", time_ms: t + 20, x: 100 + (i % 500), y: 200, button: 0 });
      if (i % 2000 === 1000) events.push({ kind: "key_down", time_ms: t, key_code: 59 }, { kind: "key_up", time_ms: t + 900, key_code: 59 });
    }
    return events;
  }

  it("thins pointer moves to the planner's limit and keeps every click and key", () => {
    const events = tenMinutes();
    const bounded = boundInteractions(events);
    expect(bounded).toHaveLength(MAX_PLANNER_INTERACTIONS);
    const edges = (list: typeof events) => list.filter((e) => e.kind !== "move");
    expect(edges(bounded)).toEqual(edges(events));
    // Original order, as a subsequence of the input.
    const at = bounded.map((e) => events.indexOf(e));
    expect(at.every((i, k) => i >= 0 && (k === 0 || i > at[k - 1]))).toBe(true);
    // Within the limit nothing changes.
    const short = events.slice(0, 500);
    expect(boundInteractions(short)).toBe(short);
  });

  it("plans a 10-minute take instead of rejecting it", async () => {
    const interactions = tenMinutes();
    expect(interactions.length).toBeGreaterThan(MAX_PLANNER_INTERACTIONS);
    const { plan } = await planMoments({
      schemaVersion: 2,
      durationMs: 600_000,
      transcript: [],
      interactions,
      clickElements: [],
      interactionSelection: "bounded sample; full stream retained locally",
    });
    expect(v2(plan).some((m) => m.source === "click")).toBe(true);
  });
});

describe("long typing sessions", () => {
  // 20 minutes of typing (8 keys a second) with Control holds, Ctrl+C chords
  // and pen sessions: the key events alone are far past the planner's limit.
  function typing(): LocalMomentInput["interactions"] {
    const events: LocalMomentInput["interactions"] = [];
    const letters = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 11, 12, 13, 14, 15, 16, 17, 31, 32, 34, 35, 37, 38, 40, 45, 46, 49];
    let n = 0;
    for (let t = 0; t < 1_200_000; t += 125) {
      const s = t % 60_000;
      if (s === 10_000) {
        events.push({ kind: "key_down", time_ms: t, key_code: 59 }, { kind: "key_up", time_ms: t + 1_500, key_code: 59 }); // a flare
        continue;
      }
      if (s === 30_000) {
        // Ctrl+C: a chord, never a flare.
        events.push(
          { kind: "key_down", time_ms: t, key_code: 59 },
          { kind: "key_down", time_ms: t + 300, key_code: 8 },
          { kind: "key_up", time_ms: t + 350, key_code: 8 },
          { kind: "key_up", time_ms: t + 700, key_code: 59 },
        );
        continue;
      }
      if (s === 45_000) events.push({ kind: "annotation", time_ms: t, active: true }, { kind: "annotation", time_ms: t + 4_000, active: false });
      if (s > 10_000 && s < 12_000) continue; // hands off the keys during the flare
      const code = letters[n++ % letters.length];
      events.push({ kind: "key_down", time_ms: t, key_code: code }, { kind: "key_up", time_ms: t + 60, key_code: code });
      events.push({ kind: "move", time_ms: t, x: 100 + (n % 300), y: 200 });
    }
    return events;
  }
  const asCursor = (list: LocalMomentInput["interactions"]) =>
    list.map((e) => ({ ...e, key_code: e.key_code ?? null, active: e.active ?? null })) as unknown as Parameters<typeof detectFlareSpans>[0];

  it("keeps every flare, chord and pen session when the key events alone pass the limit", () => {
    const events = typing();
    const keys = events.filter((e) => e.kind === "key_down" || e.kind === "key_up");
    expect(keys.length).toBeGreaterThan(MAX_PLANNER_INTERACTIONS);
    const bounded = boundInteractions(events);
    expect(bounded.length).toBeLessThanOrEqual(MAX_PLANNER_INTERACTIONS);
    const flares = detectFlareSpans(asCursor(events));
    expect(flares).toHaveLength(20);
    expect(detectFlareSpans(asCursor(bounded))).toEqual(flares);
    expect(detectAnnotationSpans(asCursor(bounded), 1_200_000)).toEqual(detectAnnotationSpans(asCursor(events), 1_200_000));
    // Key presses outside a Control hold survive only as whole pairs.
    const holds: Array<[number, number]> = [];
    for (const e of events) {
      if (e.key_code !== 59) continue;
      if (e.kind === "key_down") holds.push([e.time_ms, Infinity]);
      else holds[holds.length - 1][1] = e.time_ms;
    }
    const inHold = (t: number) => holds.some(([a, b]) => t >= a && t <= b);
    const kept = new Set(bounded);
    const pairs = events.filter((e) => e.kind === "key_down" && e.key_code !== 59 && !inHold(e.time_ms));
    for (const down of pairs) {
      const up = events.find((e) => e.kind === "key_up" && e.key_code === down.key_code && e.time_ms === down.time_ms + 60)!;
      expect(kept.has(down)).toBe(kept.has(up));
    }
    expect(pairs.some((d) => kept.has(d))).toBe(true);
  });
});
