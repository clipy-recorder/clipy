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

interface InteractionEvent {
  kind?: unknown;
  time_ms?: unknown;
  key_code?: unknown;
  button?: unknown;
  x?: unknown;
  y?: unknown;
}

interface TimedIndex {
  index: number;
  time: number;
}

// Keep a short pointer trail around Control releases, plus the last position
// before the trail for a parked pointer. The planner picks the screenshot time.
function controlReleaseMoves<T>(events: readonly T[], rest: number[], releases: number[]): number[] {
  if (!releases.length) return [];
  const trailMs = 250;
  const moves: TimedIndex[] = [];
  for (const index of rest) {
    const move = events[index] as InteractionEvent | null | undefined;
    if (move?.kind !== "move" || !Number.isFinite(move.x) || !Number.isFinite(move.y)) continue;
    const time = move.time_ms;
    if (typeof time === "number" && Number.isFinite(time)) moves.push({ index, time });
  }
  moves.sort((a, b) => a.time - b.time || a.index - b.index);
  releases.sort((a, b) => a - b);
  const anchors: number[] = [];
  let first = 0;
  let end = 0;
  let next = 0;
  for (const release of releases) {
    while (end < moves.length && moves[end].time <= release) end++;
    while (first + 1 < end && moves[first + 1].time <= release - trailMs) first++;
    // Overlapping trails can share a move. Visit each selected index once.
    for (next = Math.max(next, first); next < end; next++) anchors.push(moves[next].index);
  }
  return anchors;
}

/** Whole units (a press and its release), spread evenly, holding at most `room` events. */
function sampleUnits(units: number[][], room: number): number[] {
  const eligible = units.filter((u) => u.length > 0 && u.length <= room);
  if (eligible.length === 0) return [];
  const size = (list: number[][]) => list.reduce((n, u) => n + u.length, 0);
  if (size(eligible) <= room) return eligible.flat();
  let count = Math.min(eligible.length, room);
  let chosen = evenly(eligible.map((_u, k) => k), count).map((k) => eligible[k]);
  let total = size(chosen);
  while (total > room && count > 0) {
    const maxLen = chosen.reduce((m, u) => Math.max(m, u.length), 1);
    count = Math.max(0, count - Math.ceil((total - room) / maxLen));
    chosen = evenly(eligible.map((_u, k) => k), count).map((k) => eligible[k]);
    total = size(chosen);
  }
  return chosen.flat();
}

/**
 * Button, key and annotation events thinned to `budget` without changing
 * what the gesture rules see: every Control and annotation event, and every
 * non-modifier key press during a Control hold (it makes a chord) with its
 * release, are kept. Then clicks, a small reserve of pointer moves near
 * Control releases, and ordinary keys get the remaining places in that order.
 * Clicks and ordinary keys are dropped only as whole down/up pairs.
 */
function thinEdges<T>(events: readonly T[], edges: number[], anchors: number[], budget: number): number[] {
  const anchorBudget = Math.ceil(budget / 20); // At most 5% of the default cap.
  if (edges.length + Math.min(anchors.length, anchorBudget) <= budget) {
    return [...edges, ...evenly(anchors, anchorBudget)];
  }
  const at = (i: number) => events[i] as InteractionEvent;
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
      if (!openKeys.has(code)) openKeys.set(code, []);
      // A key has one outstanding press at a time: auto-repeat presses it
      // again without a release, and only one release follows. A second
      // entry would outlive that release and be shifted by a later press's
      // release instead, keeping that release while its press can be dropped.
      // If the hold started before Control, promote its earlier press(es) to
      // kept as well so the repeat is never retained without its press and release.
      const pending = openKeys.get(code)!;
      if (pending.length === 0) pending.push(CHORD);
      else if (pending[0] !== CHORD) {
        const unitIndex = pending[0];
        kept.push(...keyUnits[unitIndex]);
        keyUnits[unitIndex] = [];
        pending[0] = CHORD;
      }
      kept.push(i);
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
  if (kept.length >= budget) {
    kept.sort((a, b) => time(a) - time(b) || a - b);
    return evenly(kept, budget);
  }
  const clicks = sampleUnits(clickUnits, budget - kept.length);
  const room = budget - kept.length - clicks.length;
  const keptAnchors = evenly(anchors, Math.min(room, anchorBudget));
  const keys = sampleUnits(keyUnits, room - keptAnchors.length);
  return [...kept, ...clicks, ...keptAnchors, ...keys];
}

/**
 * Interactions thinned to `limit`, in their original order. Keep gesture edges,
 * clicks, Control-release pointer samples and ordinary keys (see thinEdges),
 * then fill the remaining room with scrolls and an even sample of other events.
 * Within the limit the array comes back unchanged.
 */
export function boundInteractions<T>(events: readonly T[], limit = MAX_PLANNER_INTERACTIONS): T[] {
  if (events.length <= limit) return events as T[];
  const edges: number[] = [];
  const scrolls: number[] = [];
  const rest: number[] = [];
  const releases: number[] = [];
  events.forEach((e, i) => {
    const event = typeof e === "object" ? (e as InteractionEvent | null) : null;
    const kind = event?.kind;
    if (typeof kind === "string" && EDGE_KINDS.has(kind)) edges.push(i);
    else if (kind === "scroll") scrolls.push(i);
    else rest.push(i);

    if (kind === "key_up" && typeof event?.key_code === "number" && CONTROL_KEYCODES.has(event.key_code)) {
      const time = event.time_ms;
      if (typeof time === "number" && Number.isFinite(time)) releases.push(time);
    }
  });
  const anchors = controlReleaseMoves(events, rest, releases);
  const keep = new Set(thinEdges(events, edges, anchors, limit));
  for (const i of evenly(scrolls, limit - keep.size)) keep.add(i);
  if (keep.size < limit) {
    const remaining = anchors.length ? rest.filter((i) => !keep.has(i)) : rest;
    for (const i of evenly(remaining, limit - keep.size)) keep.add(i);
  }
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
