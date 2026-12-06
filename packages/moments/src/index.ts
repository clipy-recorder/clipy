/**
 * @clipy/moments: picks the moments of a screen recording worth a screenshot.
 *
 * The same detectors and planner Clipy's hosted service runs, packaged to run
 * on the user's machine:
 * - Rules (always, offline): hold-to-highlight flares, pen drawings, click
 *   clusters and pointer rests from the interaction sidecar.
 * - Spoken cues (optional): a model reads the transcript for "this button",
 *   "it breaks here" and similar, using the provider the user configured.
 */
import { runWithModelProvider, type ModelProvider } from "./llm.js";
import { FLARE_TRAIL_LEAD_MS } from "./generated/keyMomentsFusion.js";
import {
  describePlannerError,
  localMomentInput,
  planLocalMoments,
  type LocalMomentInput,
  type LocalMomentPlan,
} from "./generated/localMomentPlan.js";

export {
  DEFAULT_OPENROUTER_MODEL,
  PROVIDER_BASE_URLS,
  LLMError,
  MODEL_ERROR,
  type ModelProvider,
} from "./llm.js";
export {
  localMomentInput,
  describePlannerError,
  isTransientPlannerError,
  type LocalMoment,
  type LocalMomentInput,
  type LocalMomentPlan,
  type LocalMomentSource,
} from "./generated/localMomentPlan.js";

export interface PlanOptions {
  /** null or omitted: rules only, nothing leaves the machine. */
  provider?: ModelProvider | null;
  signal?: AbortSignal;
  /**
   * When the model provider still fails after the planner's retries:
   * "throw" (default) rejects; "rules" plans again on rules alone and says so
   * in `modelFallback`, so a provider outage never costs the gesture moments.
   */
  onModelFailure?: "throw" | "rules";
}

/** Which planner produced a plan, for the AREC to state. */
export type PlannerUsed = "rules" | "rules+model";

export interface PlanResult {
  plan: LocalMomentPlan;
  planner: PlannerUsed;
  /** Set only with `onModelFailure: "rules"` after the provider failed: the failure's kind (see describePlannerError). */
  modelFallback?: string;
}

/** The planner's limit on interaction events. */
export const MAX_PLANNER_INTERACTIONS = 8000;

/** Button, key and annotation edges: the evidence every gesture rule reads. */
const EDGE_KINDS = new Set(["down", "up", "key_down", "key_up", "annotation"]);

function evenly(indices: number[], budget: number): number[] {
  if (budget <= 0) return [];
  if (indices.length <= budget) return indices;
  const out: number[] = [];
  for (let k = 0; k < budget; k++) out.push(indices[Math.floor((k * indices.length) / budget)]);
  return out;
}

/** macOS Control key codes, the hold-to-highlight key (the local planner reads Mac key codes). */
const CONTROL_KEYCODES = new Set([59, 62]);
/** macOS modifier key codes: pressing one during a Control hold does not make it a chord. */
const isModifierKeycode = (code: number) => code >= 54 && code <= 63;

interface EdgeEvent {
  kind?: unknown;
  time_ms?: unknown;
  key_code?: unknown;
  button?: unknown;
  x?: unknown;
  y?: unknown;
}

/** Keep the last pointer at each Control release's flare frame, including a parked pointer. */
function controlReleaseMoves<T>(events: readonly T[], rest: number[], releases: number[]): number[] {
  if (releases.length === 0) return [];
  const moves = rest.flatMap((index) => {
    const event = events[index] as EdgeEvent;
    return event?.kind === "move" &&
      typeof event.time_ms === "number" && Number.isFinite(event.time_ms) &&
      typeof event.x === "number" && Number.isFinite(event.x) &&
      typeof event.y === "number" && Number.isFinite(event.y)
      ? [{ index, time: event.time_ms }]
      : [];
  }).sort((a, b) => a.time - b.time || a.index - b.index);
  const upperBound = (time: number) => {
    let lo = 0;
    let hi = moves.length;
    while (lo < hi) {
      const mid = (lo + hi) >>> 1;
      if (moves[mid].time <= time) lo = mid + 1;
      else hi = mid;
    }
    return lo;
  };
  const anchors: number[] = [];
  const seen = new Set<number>();
  for (const release of [...releases].sort((a, b) => a - b)) {
    const frameAt = release - FLARE_TRAIL_LEAD_MS;
    const prior = moves[upperBound(frameAt) - 1];
    if (prior && !seen.has(prior.index)) {
      anchors.push(prior.index);
      seen.add(prior.index);
    }
  }
  return anchors;
}

/** Whole units (a press and its release), spread evenly, holding at most `room` events. */
function sampleUnits(units: number[][], room: number): number[] {
  const size = (list: number[][]) => list.reduce((n, u) => n + u.length, 0);
  if (size(units) <= room) return units.flat();
  let count = Math.min(units.length, room);
  let chosen = evenly(units.map((_u, k) => k), count).map((k) => units[k]);
  while (size(chosen) > room && count > 0) {
    count = Math.max(0, count - Math.ceil((size(chosen) - room) / 2));
    chosen = evenly(units.map((_u, k) => k), count).map((k) => units[k]);
  }
  return chosen.flat();
}

/**
 * Button, key and annotation events thinned to `budget` without changing
 * what the gesture rules see: every Control and annotation event, and every
 * non-modifier key press during a Control hold (it makes a chord) with its
 * release, are kept. Then clicks, which make click and pen-stroke moments,
 * are kept before other key presses, which only feed the typing summary; both
 * are dropped only as whole down/up pairs. This is the order the desktop
 * app's provider thinning uses.
 */
function thinEdges<T>(events: readonly T[], edges: number[], budget: number, reserve = 0): number[] {
  if (edges.length <= budget - reserve) return edges;
  const at = (i: number) => events[i] as EdgeEvent;
  const time = (i: number) => (typeof at(i).time_ms === "number" ? (at(i).time_ms as number) : 0);
  const ordered = [...edges].sort((a, b) => time(a) - time(b) || a - b);
  const kept: number[] = [];
  // Clicks and keys are sampled separately, clicks first, so a long typing
  // burst cannot crowd out the clicks that pick frames.
  const clickUnits: number[][] = [];
  const keyUnits: number[][] = [];
  // Presses waiting for their release, oldest first, per key code or button:
  // the index of the press's unit, or CHORD for a chord press, which is kept
  // and whose release is kept with it.
  const CHORD = -1;
  const openKeys = new Map<unknown, number[]>();
  const openButtons = new Map<unknown, number[]>();
  const heldControls = new Set<number>();
  for (const i of ordered) {
    const e = at(i);
    const code = e.key_code;
    if (e.kind === "annotation") {
      kept.push(i);
    } else if (
      (e.kind === "key_down" || e.kind === "key_up") &&
      typeof code === "number" &&
      CONTROL_KEYCODES.has(code)
    ) {
      kept.push(i);

      if (e.kind === "key_down") {
        heldControls.add(code);
      } else {
        heldControls.delete(code);
      }
    } else if (
      e.kind === "key_down" &&
      heldControls.size > 0 &&
      typeof code === "number" &&
      !isModifierKeycode(code)
    ) {
      kept.push(i);
      if (!openKeys.has(code)) openKeys.set(code, []);
      // A key has one outstanding press at a time: auto-repeat presses it
      // again without a release, and only one release follows. A second
      // entry would outlive that release and be shifted by a later press's
      // release instead, keeping that release while its press can be dropped.
      const pending = openKeys.get(code)!;
      if (pending.length === 0) pending.push(CHORD);
    } else if (e.kind === "key_down" || e.kind === "down") {
      const isKey = e.kind === "key_down";
      const open = isKey ? openKeys : openButtons;
      const units = isKey ? keyUnits : clickUnits;
      const id = isKey ? code : e.button;
      // Auto-repeat has one release. Add repeated key-downs to the existing
      // press so each hold is sampled as one unit.
      if (e.kind === "key_down" && typeof code === "number") {
        const pending = openKeys.get(code)?.[0];
        if (pending === CHORD) {
          kept.push(i);
          continue;
        }
        if (pending !== undefined) {
          units[pending].push(i);
          continue;
        }
      }
      const unit = [i];
      units.push(unit);
      if (!open.has(id)) open.set(id, []);
      open.get(id)!.push(units.length - 1);
    } else {
      const isKey = e.kind === "key_up";
      const open = isKey ? openKeys : openButtons;
      const units = isKey ? keyUnits : clickUnits;
      const id = isKey ? code : e.button;
      const pending = open.get(id);
      const unitIndex = pending?.shift();
      if (unitIndex === CHORD) kept.push(i);
      else if (unitIndex !== undefined) units[unitIndex].push(i);
      else units.push([i]);
    }
  }
  if (kept.length >= budget) return evenly(kept, budget);
  const room = budget - kept.length - Math.min(reserve, budget - kept.length);
  const clicks = sampleUnits(clickUnits, room);
  const keys = sampleUnits(keyUnits, room - clicks.length);
  return [...kept, ...clicks, ...keys];
}

/**
 * Interactions thinned to `limit`, in their original order: button, key and
 * annotation events first (thinned only when they alone pass the limit, see
 * thinEdges), then a small reserve for pointer positions at Control releases,
 * then scrolls and an even sample of other moves. Within the limit the array
 * comes back unchanged. (A 20 Hz pointer track passes 8000 events in under
 * seven minutes.)
 */
export function boundInteractions<T>(events: readonly T[], limit = MAX_PLANNER_INTERACTIONS): T[] {
  if (events.length <= limit) return events as T[];
  const kindOf = (e: T) => (e && typeof e === "object" ? (e as { kind?: unknown }).kind : undefined);
  const edges: number[] = [];
  const scrolls: number[] = [];
  const rest: number[] = [];
  const releases: number[] = [];
  events.forEach((e, i) => {
    const kind = kindOf(e);
    if (typeof kind === "string" && EDGE_KINDS.has(kind)) edges.push(i);
    else if (kind === "scroll") scrolls.push(i);
    else rest.push(i);
    const event = e as EdgeEvent;
    if (kind === "key_up" && typeof event?.key_code === "number" && CONTROL_KEYCODES.has(event.key_code) &&
      typeof event.time_ms === "number" && Number.isFinite(event.time_ms)) releases.push(event.time_ms);
  });
  const anchors = controlReleaseMoves(events, rest, releases);
  const reserve = Math.min(anchors.length, Math.ceil(limit / 20));
  const keptEdges = thinEdges(events, edges, limit, reserve);
  const keptAnchors = evenly(anchors, Math.min(reserve, limit - keptEdges.length));
  const keptScrolls = evenly(scrolls, limit - keptEdges.length - keptAnchors.length);
  const keep = new Set([...keptEdges, ...keptAnchors, ...keptScrolls]);
  const remaining = anchors.length ? rest.filter((i) => !keep.has(i)) : rest;
  for (const i of evenly(remaining, limit - keep.size)) keep.add(i);
  return events.filter((_e, i) => keep.has(i));
}

/** The planner's limit on one transcript segment's text, in UTF-16 code units. */
const MAX_PLANNER_SEGMENT_TEXT = 10_000;

/**
 * A segment whose text is over the limit, cut to fit without splitting a
 * surrogate pair, as the desktop app does. (A provider that returns no
 * timestamps gives one segment for a whole piece of audio.) Anything else
 * comes back unchanged, for validation to judge.
 */
function clipSegment<T>(segment: T): T {
  const text = (segment as { text?: unknown } | null | undefined)?.text;
  if (typeof text !== "string" || text.length <= MAX_PLANNER_SEGMENT_TEXT) return segment;
  const last = text.charCodeAt(MAX_PLANNER_SEGMENT_TEXT - 1);
  const splitsPair = last >= 0xd800 && last <= 0xdbff;
  const end = splitsPair ? MAX_PLANNER_SEGMENT_TEXT - 1 : MAX_PLANNER_SEGMENT_TEXT;
  return { ...(segment as object), text: text.slice(0, end) } as T;
}

export async function planMoments(input: LocalMomentInput, options: PlanOptions = {}): Promise<PlanResult> {
  const signal = options.signal ?? new AbortController().signal;
  signal.throwIfAborted();
  const raw = input as { interactions?: unknown; transcript?: unknown };
  let bounded = input;
  if (Array.isArray(raw.interactions) && raw.interactions.length > MAX_PLANNER_INTERACTIONS) {
    bounded = { ...bounded, interactions: boundInteractions(input.interactions) };
  }
  if (Array.isArray(raw.transcript)) {
    bounded = { ...bounded, transcript: input.transcript.map(clipSegment) };
  }
  const parsed = localMomentInput.parse(bounded);
  const provider = options.provider ?? null;
  try {
    // Scoped to this call, so concurrent calls with different providers are safe.
    const { result: plan, modelAnswers } = await runWithModelProvider(provider, () => planLocalMoments(parsed, signal));
    signal.throwIfAborted();
    // "rules+model" only when a model's answer went into the plan: with an
    // empty transcript the model is never asked, whatever is configured.
    return { plan, planner: modelAnswers > 0 ? "rules+model" : "rules" };
  } catch (error) {
    if (!provider || options.onModelFailure !== "rules" || signal.aborted) throw error;
    const { result: plan } = await runWithModelProvider(null, () => planLocalMoments(parsed, signal));
    signal.throwIfAborted();
    return { plan, planner: "rules", modelFallback: String(describePlannerError(error).kind ?? "error") };
  }
}
