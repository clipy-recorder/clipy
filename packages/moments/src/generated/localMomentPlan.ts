// SPDX-License-Identifier: Apache-2.0
// GENERATED from lib/server/localMomentPlan.ts Do not edit here. Edit the monorepo source and re-run oss/scripts/sync-from-monorepo.mjs.
import { randomUUID } from 'node:crypto';
import { z } from 'zod';
import { chatJSON, LLMError } from '../llm.js';
import { buildCursorEvidenceFromTrack, captureRectAt, normalizeClick, } from './keyMomentsCursorContext.js';
import { cutText, fuseMoments, type FusedMoment } from './keyMomentsFusion.js';
import { MomentIndexAnswerError, readIndexAnswer, runMomentIndex, type IndexAnswer, type IndexMessage, } from './momentIndex.js';
export const LOCAL_SPOKEN_MOMENTS_MAX = 52;
export const LOCAL_FUSED_MOMENTS_MAX = 66;
export const LOCAL_RULES_CLICKS_MAX = 40;
export const LOCAL_GESTURE_MOMENTS_MAX = 30;
export const LOCAL_V1_MOMENTS_MAX = 12;
export const LOCAL_V2_MOMENTS_MAX = 96;
const time = z.number().finite().nonnegative().max(43200000);
const segment = z.object({ startMs: time, endMs: time, text: z.string().max(10000) }).strict();
const interaction = z.object({
    kind: z.enum(['move', 'down', 'up', 'scroll', 'key_down', 'key_up', 'annotation']), time_ms: time,
    x: z.number().finite().optional(), y: z.number().finite().optional(),
    button: z.number().int().min(0).max(255).optional(), key_code: z.number().int().min(0).max(65535).optional(),
    delta_x: z.number().finite().optional(), delta_y: z.number().finite().optional(),
    active: z.boolean().optional(),
}).strict();
const capture = z.object({
    x: z.number().finite(), y: z.number().finite(),
    width: z.number().finite().positive(), height: z.number().finite().positive(),
    output_width: z.number().int().positive().optional(), output_height: z.number().int().positive().optional(),
}).strict();
export const localMomentInput = z.object({
    schemaVersion: z.literal(2).optional(),
    durationMs: time.int().positive(),
    transcript: z.array(segment).max(100000),
    interactions: z.array(interaction).max(8000),
    clickElements: z.array(z.object({
        time_ms: time, role: z.string().max(256).nullable(), label: z.string().max(4000).nullable(),
    }).strict()).max(2000),
    interactionSelection: z.literal('bounded sample; full stream retained locally'),
    capture: capture.optional(),
}).strict().refine(input => input.transcript.every(s => s.startMs <= s.endMs && s.endMs <= input.durationMs), 'Transcript timestamps must be within the recording');
export type LocalMomentInput = z.infer<typeof localMomentInput>;
export type LocalMomentSource = 'spoken' | 'fused' | 'flare' | 'draw' | 'click' | 'hover';
export interface LocalMoment {
    timestamp_ms: number;
    frame_at_ms: number;
    reason: string;
    source: LocalMomentSource;
    x?: number;
    y?: number;
}
export type LocalMomentPlan = {
    moments: Array<{
        timestamp_ms: number;
        reason: string;
    }>;
} | {
    schemaVersion: 2;
    moments: LocalMoment[];
};
export const LOCAL_PLANNER_ATTEMPTS = 3;
const LOCAL_PLANNER_ATTEMPT_TIMEOUT_MS = 45000;
export const localPlannerRetry = { delaysMs: [1000, 3000] };
export function describePlannerError(error: unknown): Record<string, unknown> {
    if (error instanceof LLMError) {
        const kind = error.message.startsWith('Model provider JSON parse failed') ? 'unparseable_json'
            : error.message.startsWith('Model provider returned no completion') ? 'empty_completion'
                : 'provider_error';
        return { kind, upstreamStatus: error.upstreamStatus, transient: error.transient };
    }
    if (error instanceof MomentIndexAnswerError)
        return { kind: 'invalid_output', reason: error.message };
    if (error instanceof Error && (error.name === 'TimeoutError' || error.name === 'AbortError')) {
        return { kind: error.name === 'TimeoutError' ? 'timeout' : 'aborted' };
    }
    if (isNetworkError(error)) {
        const code = (error.cause as {
            code?: unknown;
        } | undefined)?.code;
        return { kind: 'network', code: typeof code === 'string' ? code : null };
    }
    return { kind: 'other', name: error instanceof Error ? error.name : typeof error };
}
function isNetworkError(error: unknown): error is TypeError {
    return error instanceof TypeError && error.message === 'fetch failed';
}
export function isTransientPlannerError(error: unknown): boolean {
    if (error instanceof LLMError)
        return error.transient && error.upstreamStatus !== 402;
    if (error instanceof Error && (error.name === 'TimeoutError' || error.name === 'AbortError'))
        return true;
    return isNetworkError(error);
}
function retryable(error: unknown, signal: AbortSignal): boolean {
    if (signal.aborted)
        return false;
    return isTransientPlannerError(error) || error instanceof MomentIndexAnswerError;
}
function wait(ms: number, signal: AbortSignal): Promise<void> {
    return new Promise((resolve, reject) => {
        if (signal.aborted)
            return reject(signal.reason);
        const onAbort = () => { clearTimeout(timer); reject(signal.reason); };
        const timer = setTimeout(() => { signal.removeEventListener('abort', onAbort); resolve(); }, ms);
        signal.addEventListener('abort', onAbort, { once: true });
    });
}
async function askForCues(messages: IndexMessage[], traceId: string, signal: AbortSignal): Promise<IndexAnswer> {
    for (let attempt = 1;; attempt++) {
        try {
            const { parsed } = await chatJSON<unknown>({
                model: 'google/gemini-3.1-flash-lite', temperature: 0, maxTokens: 4096,
                trace: { feature: 'local_moments', traceId, country: 'request', properties: { attempt } },
                signal: AbortSignal.any([signal, AbortSignal.timeout(LOCAL_PLANNER_ATTEMPT_TIMEOUT_MS)]),
                messages,
            });
            return readIndexAnswer(parsed);
        }
        catch (error) {
            if (attempt >= LOCAL_PLANNER_ATTEMPTS || !retryable(error, signal))
                throw error;
            console.warn('[local-moments] planner attempt failed, retrying', { attempt, ...describePlannerError(error) });
            await wait(localPlannerRetry.delaysMs[attempt - 1] ?? 0, signal);
        }
    }
}
function toLocalMomentWithOrigin(m: FusedMoment, durationMs: number, coordsTrusted: boolean): {
    moment: LocalMoment;
    spoken: boolean;
} {
    const moment: LocalMoment = {
        timestamp_ms: Math.min(Math.round(m.tMs), durationMs - 1),
        frame_at_ms: Math.min(Math.round(m.frameAtMs), durationMs - 1),
        reason: cutText(m.caption, 1000),
        source: m.source === 'deixis' ? 'spoken' : m.source,
    };
    if (coordsTrusted && m.x != null && m.y != null) {
        moment.x = m.x;
        moment.y = m.y;
    }
    return { moment, spoken: !m.interaction };
}
const V1_GESTURE_PRIORITY: Record<LocalMomentSource, number> = { spoken: 1, fused: 1, flare: 1, draw: 1, click: 2, hover: 3 };
function projectV1(moments: readonly {
    moment: LocalMoment;
    spoken: boolean;
}[]) {
    const priority = (m: {
        moment: LocalMoment;
        spoken: boolean;
    }) => (m.spoken ? 0 : V1_GESTURE_PRIORITY[m.moment.source]);
    const ranked = [...moments].sort((a, b) => priority(a) - priority(b) || a.moment.frame_at_ms - b.moment.frame_at_ms);
    const seen = new Set<number>();
    const kept: Array<{
        timestamp_ms: number;
        reason: string;
    }> = [];
    for (const { moment } of ranked) {
        if (seen.has(moment.frame_at_ms))
            continue;
        seen.add(moment.frame_at_ms);
        kept.push({ timestamp_ms: moment.frame_at_ms, reason: moment.reason });
        if (kept.length === LOCAL_V1_MOMENTS_MAX)
            break;
    }
    return { moments: kept.sort((a, b) => a.timestamp_ms - b.timestamp_ms) };
}
export interface LocalMomentPlanOptions {
    sourcePlatform?: 'mac' | 'extension';
    concurrency?: number;
}
export async function planLocalMoments(input: LocalMomentInput, signal: AbortSignal, options: LocalMomentPlanOptions = {}): Promise<LocalMomentPlan> {
    const frameWidth = input.capture?.output_width ?? null;
    const frameHeight = input.capture?.output_height ?? null;
    const evidence = buildCursorEvidenceFromTrack({ events: input.interactions, click_elements: input.clickElements, capture: input.capture ?? null }, { durationMs: input.durationMs, frameWidth, frameHeight, sourcePlatform: options.sourcePlatform ?? 'mac' });
    const traceId = randomUUID();
    const { moments: deixis } = await runMomentIndex({
        segments: input.transcript,
        evidence: {
            clicks: evidence.clicks,
            flares: evidence.flares,
            scrolls: evidence.scrolls,
            strokes: evidence.penStrokes,
        },
        durationMs: input.durationMs,
        limit: () => LOCAL_SPOKEN_MOMENTS_MAX,
        concurrency: options.concurrency,
        ask: messages => askForCues(messages, traceId, signal),
        isCutOff: error => describePlannerError(error).kind === 'unparseable_json',
    });
    const coordsTrusted = evidence.captureRect !== null;
    const fused = fuseMoments({
        deixis,
        clicks: evidence.clicks,
        moves: evidence.moves,
        hovers: evidence.hovers,
        flares: evidence.flares,
        strokes: evidence.penStrokes,
        segments: input.transcript.map(s => ({ start: s.startMs / 1000, end: s.endMs / 1000, text: s.text })),
        durationMs: input.durationMs,
        maxMoments: LOCAL_FUSED_MOMENTS_MAX,
        maxAnnotationMoments: LOCAL_GESTURE_MOMENTS_MAX,
        maxStandaloneClicks: input.schemaVersion === 2 && deixis.length === 0 ? LOCAL_RULES_CLICKS_MAX : undefined,
        normalizeAt: coordsTrusted
            ? (x, y, tMs) => normalizeClick(x, y, frameWidth, frameHeight, captureRectAt(evidence.captureRect, evidence.captureTimeline, tMs))
            : (x, y) => ({ x, y }),
    });
    const moments = fused
        .map(m => toLocalMomentWithOrigin(m, input.durationMs, coordsTrusted))
        .filter((m, i, all) => i === 0 || m.moment.timestamp_ms !== all[i - 1].moment.timestamp_ms)
        .slice(0, LOCAL_V2_MOMENTS_MAX);
    return input.schemaVersion === 2 ? { schemaVersion: 2, moments: moments.map(m => m.moment) } : projectV1(moments);
}
