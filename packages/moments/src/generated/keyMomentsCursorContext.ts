// SPDX-License-Identifier: Apache-2.0
// GENERATED from lib/queue/keyMomentsCursorContext.ts Do not edit here. Edit the monorepo source and re-run oss/scripts/sync-from-monorepo.mjs.
import type { DrawStroke } from './drawStrokes.js';
import { normalizeElementSelector } from './browserDiagnostics.js';
const CLICK_CLUSTER_GAP_MS = 1500;
const CLICK_CLUSTER_RADIUS_PX = 28;
const SCROLL_CLUSTER_GAP_MS = 900;
const HOVER_RADIUS_PX = 28;
const HOVER_MIN_MS = 900;
export interface CursorEvent {
    readonly kind: string;
    readonly time_ms: number;
    readonly x: number | null;
    readonly y: number | null;
    readonly delta_x: number | null;
    readonly delta_y: number | null;
    readonly key_code: number | null;
    readonly button: number | null;
    readonly cursor_type: string | null;
    readonly active: boolean | null;
}
export interface CursorMove {
    readonly tMs: number;
    readonly x: number;
    readonly y: number;
}
export interface HoverDwell {
    readonly startMs: number;
    readonly endMs: number;
    readonly x: number;
    readonly y: number;
}
export interface FlareSpan {
    readonly startMs: number;
    readonly endMs: number;
}
const FLARE_GRACE_MS = 120;
export type KeycodeDialect = 'mac' | 'dom';
const MAC_CONTROL_KEYCODES = new Set([59, 62]);
const DOM_CONTROL_KEYCODES = new Set([17]);
function isMacModifierKeycode(code: number): boolean {
    return code >= 54 && code <= 63;
}
function isDomModifierKeycode(code: number): boolean {
    return code === 16 || code === 17 || code === 18 || code === 20 || (code >= 91 && code <= 93);
}
export function keycodeDialectFor(sourcePlatform: string | null | undefined): KeycodeDialect {
    return sourcePlatform === 'extension' || sourcePlatform === 'web' || sourcePlatform === 'windows' ||
        sourcePlatform === 'cli' || sourcePlatform === 'mcp'
        ? 'dom'
        : 'mac';
}
export function detectFlareSpans(events: readonly CursorEvent[], dialect: KeycodeDialect = 'mac', durationMs?: number): FlareSpan[] {
    const controlKeycodes = dialect === 'dom' ? DOM_CONTROL_KEYCODES : MAC_CONTROL_KEYCODES;
    const isModifierKeycode = dialect === 'dom' ? isDomModifierKeycode : isMacModifierKeycode;
    const keys = events
        .filter((e) => e.kind === 'key_down' || e.kind === 'key_up')
        .sort((a, b) => a.time_ms - b.time_ms);
    const spans: FlareSpan[] = [];
    let downAt: number | null = null;
    let chorded = false;
    for (const event of keys) {
        const code = event.key_code;
        if (code === null)
            continue;
        if (controlKeycodes.has(code)) {
            if (event.kind === 'key_down') {
                if (downAt === null) {
                    downAt = event.time_ms;
                    chorded = false;
                }
                continue;
            }
            if (downAt !== null) {
                const start = downAt + FLARE_GRACE_MS;
                if (!chorded && event.time_ms > start) {
                    spans.push({ startMs: start, endMs: event.time_ms });
                }
                downAt = null;
                chorded = false;
            }
            continue;
        }
        if (downAt !== null && event.kind === 'key_down' && !isModifierKeycode(code)) {
            chorded = true;
        }
    }
    if (downAt !== null && !chorded && durationMs !== undefined) {
        const start = downAt + FLARE_GRACE_MS;
        if (durationMs > start) {
            spans.push({ startMs: start, endMs: durationMs });
        }
    }
    return spans;
}
export interface AnnotationSpan {
    readonly startMs: number;
    readonly endMs: number;
}
export function detectAnnotationSpans(events: readonly CursorEvent[], durationMs: number): AnnotationSpan[] {
    const flips = events
        .filter((e) => e.kind === 'annotation' && e.active !== null)
        .sort((a, b) => a.time_ms - b.time_ms);
    const spans: AnnotationSpan[] = [];
    let openAt: number | null = null;
    for (const flip of flips) {
        if (flip.active) {
            if (openAt === null)
                openAt = flip.time_ms;
            continue;
        }
        if (openAt !== null && flip.time_ms > openAt) {
            spans.push({ startMs: openAt, endMs: flip.time_ms });
        }
        openAt = null;
    }
    if (openAt !== null && durationMs > openAt) {
        spans.push({ startMs: openAt, endMs: durationMs });
    }
    return spans;
}
function overlaps(a: {
    startMs: number;
    endMs: number;
}, b: {
    startMs: number;
    endMs: number;
}): boolean {
    return a.startMs <= b.endMs && b.startMs <= a.endMs;
}
export function detectPenStrokes(events: readonly CursorEvent[], annotationSpans: readonly AnnotationSpan[], flares: readonly FlareSpan[], normalize: (x: number, y: number, tMs: number) => {
    readonly x: number;
    readonly y: number;
} | null): DrawStroke[] {
    const sessions = annotationSpans.filter((span) => !flares.some((flare) => overlaps(span, flare)));
    if (sessions.length === 0)
        return [];
    const pointer = events
        .filter((e) => (e.kind === 'move' || e.kind === 'down' || e.kind === 'up') && e.x !== null && e.y !== null)
        .sort((a, b) => a.time_ms - b.time_ms);
    const strokes: DrawStroke[] = [];
    for (const session of sessions) {
        let downAt: number | null = null;
        let points: Array<{
            time_ms: number;
            x: number;
            y: number;
        }> = [];
        for (const event of pointer) {
            if (event.time_ms < session.startMs)
                continue;
            if (event.time_ms > session.endMs)
                break;
            const raw = { time_ms: event.time_ms, x: event.x ?? 0, y: event.y ?? 0 };
            if (event.kind === 'down') {
                if (event.button !== null && event.button !== 1)
                    continue;
                downAt = event.time_ms;
                points = [raw];
                continue;
            }
            if (downAt === null)
                continue;
            points.push(raw);
            if (event.kind === 'up') {
                const normalized = points.flatMap((p) => {
                    const n = normalize(p.x, p.y, p.time_ms);
                    return n ? [{ time_ms: p.time_ms, x: n.x, y: n.y }] : [];
                });
                if (normalized.length > 0) {
                    strokes.push({
                        id: `pen-${Math.round(downAt)}`,
                        kind: 'pen',
                        color: '',
                        start_ms: downAt,
                        end_ms: event.time_ms,
                        points: normalized,
                    });
                }
                downAt = null;
                points = [];
            }
        }
    }
    return strokes;
}
export interface ClickCluster {
    readonly tMs: number;
    readonly x: number;
    readonly y: number;
    count: number;
    label: string | null;
    selector?: string | null;
}
export interface CaptureRect {
    readonly x: number;
    readonly y: number;
    readonly width: number;
    readonly height: number;
}
export interface CaptureSample extends CaptureRect {
    readonly time_ms: number;
}
interface ClickElementEntry {
    readonly time_ms: number;
    readonly label: string | null;
    readonly selector: string | null;
}
export interface ScrollBurst {
    readonly startMs: number;
    readonly endMs: number;
    readonly direction: 'up' | 'down' | 'left' | 'right' | 'mixed';
}
export interface CursorEvidence {
    readonly clicks: readonly ClickCluster[];
    readonly moves: readonly CursorMove[];
    readonly hovers: readonly HoverDwell[];
    readonly flares: readonly FlareSpan[];
    readonly penStrokes: readonly DrawStroke[];
    readonly captureRect: CaptureRect | null;
    readonly scrolls: readonly ScrollBurst[];
    readonly captureTimeline: readonly CaptureSample[];
}
export interface CursorEvidenceOptions {
    readonly durationMs: number;
    readonly frameWidth: number | null;
    readonly frameHeight: number | null;
    readonly sourcePlatform?: string | null;
    readonly timelineOnly?: boolean;
}
export function buildCursorEvidence(raw: string, opts: CursorEvidenceOptions): CursorEvidence {
    return buildCursorEvidenceFromTrack(JSON.parse(raw), opts);
}
export function buildCursorEvidenceFromTrack(parsed: unknown, opts: CursorEvidenceOptions): CursorEvidence {
    if (!isRecord(parsed))
        return emptyEvidence();
    const events = parseEvents(parsed.events).filter((event) => event.time_ms >= 0 && event.time_ms <= opts.durationMs);
    const captureRect = parseCaptureRect(parsed.capture);
    const captureTimeline = parseCaptureTimeline(parsed.capture_timeline);
    const inPicture = (x: number | null, y: number | null, tMs: number): boolean => {
        const capture = captureRectAt(captureRect, captureTimeline, tMs);
        if (!capture || x === null || y === null)
            return true;
        return normalizeClick(x, y, opts.frameWidth, opts.frameHeight, capture) !== null;
    };
    const clicks = opts.timelineOnly
        ? []
        : clusterClicks(events, parseClickElements(parsed.click_elements)).map((click) => inPicture(click.x, click.y, click.tMs) ? click : { ...click, label: null, selector: null });
    const moves = events
        .filter((event) => event.kind === 'move' && event.x !== null && event.y !== null)
        .map((event) => ({ tMs: event.time_ms, x: event.x ?? 0, y: event.y ?? 0 }))
        .sort((a, b) => a.tMs - b.tMs);
    const hovers = detectHoverDwells(moves).filter((hover) => inPicture(hover.x, hover.y, hover.endMs));
    const flares = detectFlareSpans(events, keycodeDialectFor(opts.sourcePlatform), opts.durationMs);
    const penStrokes = detectPenStrokes(events, detectAnnotationSpans(events, opts.durationMs), flares, (x, y, tMs) => normalizeClick(x, y, opts.frameWidth, opts.frameHeight, captureRectAt(captureRect, captureTimeline, tMs)));
    const scrolls = opts.timelineOnly
        ? []
        : buildScrollBursts(events.filter((event) => event.kind === 'scroll' && inPicture(event.x, event.y, event.time_ms)));
    return {
        clicks,
        moves,
        hovers,
        flares,
        penStrokes,
        scrolls,
        captureRect,
        captureTimeline,
    };
}
export function emptyEvidence(): CursorEvidence {
    return {
        clicks: [],
        moves: [],
        hovers: [],
        flares: [],
        penStrokes: [],
        scrolls: [],
        captureRect: null,
        captureTimeline: [],
    };
}
export function cursorPositionAt(moves: readonly CursorMove[], tMs: number, maxGapMs: number): {
    readonly x: number;
    readonly y: number;
} | null {
    if (moves.length === 0)
        return null;
    let lo = 0;
    let hi = moves.length - 1;
    while (lo < hi) {
        const mid = (lo + hi) >> 1;
        const midMove = moves[mid];
        if (!midMove || midMove.tMs < tMs)
            lo = mid + 1;
        else
            hi = mid;
    }
    const atLo = moves[lo];
    if (!atLo)
        return null;
    let best = atLo;
    const previous = lo > 0 ? moves[lo - 1] : undefined;
    if (previous && Math.abs(previous.tMs - tMs) < Math.abs(best.tMs - tMs)) {
        best = previous;
    }
    return Math.abs(best.tMs - tMs) <= maxGapMs ? { x: best.x, y: best.y } : null;
}
export function cursorPositionBefore(moves: readonly CursorMove[], tMs: number): {
    readonly x: number;
    readonly y: number;
} | null {
    let lo = 0;
    let hi = moves.length;
    while (lo < hi) {
        const mid = (lo + hi) >> 1;
        if (moves[mid].tMs <= tMs)
            lo = mid + 1;
        else
            hi = mid;
    }
    const last = lo > 0 ? moves[lo - 1] : undefined;
    return last ? { x: last.x, y: last.y } : null;
}
export function captureRectAt(staticRect: CaptureRect | null, timeline: readonly CaptureSample[], tMs: number): CaptureRect | null {
    let low = 0;
    let high = timeline.length;
    while (low < high) {
        const middle = (low + high) >>> 1;
        if (timeline[middle].time_ms <= tMs)
            low = middle + 1;
        else
            high = middle;
    }
    return low > 0 ? timeline[low - 1] : staticRect;
}
export function normalizeClick(x: number, y: number, frameW: number | null, frameH: number | null, capture?: CaptureRect | null): {
    readonly x: number;
    readonly y: number;
} | null {
    if (capture && capture.width > 0 && capture.height > 0) {
        const nx = (x - capture.x) / capture.width;
        const ny = (y - capture.y) / capture.height;
        if (nx >= 0 && nx <= 1 && ny >= 0 && ny <= 1) {
            return { x: Number(nx.toFixed(4)), y: Number(ny.toFixed(4)) };
        }
        return null;
    }
    if (!frameW || !frameH || frameW <= 0 || frameH <= 0)
        return null;
    for (const scale of [1, 2]) {
        const nx = x / (frameW * scale);
        const ny = y / (frameH * scale);
        if (nx >= 0 && nx <= 1 && ny >= 0 && ny <= 1) {
            return { x: Number(nx.toFixed(4)), y: Number(ny.toFixed(4)) };
        }
    }
    return null;
}
function clusterClicks(events: readonly CursorEvent[], clickElements: readonly ClickElementEntry[]): ClickCluster[] {
    const downs = events
        .filter((event) => event.kind === 'down' && event.x !== null && event.y !== null)
        .sort((a, b) => a.time_ms - b.time_ms);
    const clusters: ClickCluster[] = [];
    for (const event of downs) {
        const last = clusters[clusters.length - 1];
        const element = clickElementAt(clickElements, event.time_ms);
        const label = element?.label ?? null;
        const selector = element?.selector ?? null;
        if (last && event.time_ms - last.tMs <= CLICK_CLUSTER_GAP_MS &&
            Math.hypot((event.x ?? 0) - last.x, (event.y ?? 0) - last.y) <= CLICK_CLUSTER_RADIUS_PX &&
            (!label || !last.label || label === last.label) &&
            (!selector || !last.selector || selector === last.selector)) {
            last.count += 1;
            if (!last.label && label)
                last.label = label;
            if (!last.selector && selector)
                last.selector = selector;
            continue;
        }
        clusters.push({
            tMs: event.time_ms,
            x: event.x ?? 0,
            y: event.y ?? 0,
            count: 1,
            label,
            ...(selector ? { selector } : {}),
        });
    }
    return clusters;
}
function clickElementAt(elements: readonly ClickElementEntry[], tMs: number): ClickElementEntry | null {
    let fallback: ClickElementEntry | null = null;
    for (const entry of elements) {
        if (!entry.label && !entry.selector)
            continue;
        if (entry.time_ms === tMs)
            return entry;
        if (!fallback && Math.abs(entry.time_ms - tMs) <= 50)
            fallback = entry;
    }
    return fallback;
}
function buildScrollBursts(events: readonly CursorEvent[]): ScrollBurst[] {
    const bursts: Array<{
        readonly startMs: number;
        endMs: number;
        totalX: number;
        totalY: number;
    }> = [];
    for (const event of [...events].sort((a, b) => a.time_ms - b.time_ms)) {
        const last = bursts[bursts.length - 1];
        if (last && event.time_ms - last.endMs <= SCROLL_CLUSTER_GAP_MS) {
            last.endMs = event.time_ms;
            last.totalX += event.delta_x ?? 0;
            last.totalY += event.delta_y ?? 0;
            continue;
        }
        bursts.push({
            startMs: event.time_ms,
            endMs: event.time_ms,
            totalX: event.delta_x ?? 0,
            totalY: event.delta_y ?? 0,
        });
    }
    return bursts.map(({ startMs, endMs, totalX, totalY }) => ({
        startMs,
        endMs,
        direction: scrollDirection(totalX, totalY),
    }));
}
export function detectHoverDwells(moves: readonly CursorMove[]): HoverDwell[] {
    if (moves.length < 2)
        return [];
    const dwells: HoverDwell[] = [];
    let anchor = moves[0];
    let last = moves[0];
    if (!anchor || !last)
        return [];
    const push = (start: CursorMove, end: CursorMove): void => {
        if (end.tMs - start.tMs < HOVER_MIN_MS)
            return;
        dwells.push({ startMs: start.tMs, endMs: end.tMs, x: end.x, y: end.y });
    };
    for (const move of moves.slice(1)) {
        if (distancePx(anchor, move) <= HOVER_RADIUS_PX) {
            last = move;
            continue;
        }
        push(anchor, last);
        anchor = move;
        last = move;
    }
    push(anchor, last);
    return dwells;
}
export function cursorSpeedAt(moves: readonly CursorMove[], tMs: number, windowMs = 250): number | null {
    const window = moves.filter((m) => Math.abs(m.tMs - tMs) <= windowMs);
    if (window.length < 2)
        return null;
    let distance = 0;
    for (let i = 1; i < window.length; i++) {
        const prev = window[i - 1];
        const cur = window[i];
        if (!prev || !cur)
            continue;
        distance += distancePx(prev, cur);
    }
    const first = window[0];
    const lastSample = window[window.length - 1];
    if (!first || !lastSample)
        return null;
    const seconds = (lastSample.tMs - first.tMs) / 1000;
    return seconds > 0 ? distance / seconds : 0;
}
function parseEvents(value: unknown): CursorEvent[] {
    if (!Array.isArray(value))
        return [];
    return value.flatMap((entry) => {
        if (!isRecord(entry))
            return [];
        const kind = readString(entry, 'kind');
        const timeMs = readNumber(entry, 'time_ms');
        if (!kind || timeMs === null)
            return [];
        return [
            {
                kind,
                time_ms: timeMs,
                x: readNumber(entry, 'x'),
                y: readNumber(entry, 'y'),
                delta_x: readNumber(entry, 'delta_x'),
                delta_y: readNumber(entry, 'delta_y'),
                key_code: readNumber(entry, 'key_code'),
                button: readNumber(entry, 'button'),
                cursor_type: readString(entry, 'cursor_type'),
                active: typeof entry.active === 'boolean' ? entry.active : null,
            },
        ];
    });
}
function parseClickElements(value: unknown): ClickElementEntry[] {
    if (!Array.isArray(value))
        return [];
    return value.flatMap((entry) => {
        if (!isRecord(entry))
            return [];
        const timeMs = readNumber(entry, 'time_ms');
        if (timeMs === null)
            return [];
        const label = readString(entry, 'label')?.replace(/\s+/g, ' ').trim().slice(0, 80) ?? null;
        return [{
                time_ms: timeMs,
                label: label && label.length > 0 ? label : null,
                selector: normalizeElementSelector(entry.selector),
            }];
    });
}
function parseCaptureRect(value: unknown): CaptureRect | null {
    if (!isRecord(value))
        return null;
    const x = readNumber(value, 'x');
    const y = readNumber(value, 'y');
    const width = readNumber(value, 'width');
    const height = readNumber(value, 'height');
    if (x === null || y === null || width === null || height === null)
        return null;
    if (width <= 0 || height <= 0)
        return null;
    return { x, y, width, height };
}
function parseCaptureTimeline(value: unknown): CaptureSample[] {
    if (!Array.isArray(value))
        return [];
    return value
        .flatMap((entry) => {
        const rect = parseCaptureRect(entry);
        if (!rect || !isRecord(entry))
            return [];
        const timeMs = readNumber(entry, 'time_ms');
        if (timeMs === null)
            return [];
        return [{ ...rect, time_ms: timeMs }];
    })
        .sort((a, b) => a.time_ms - b.time_ms);
}
function scrollDirection(totalX: number, totalY: number): 'up' | 'down' | 'left' | 'right' | 'mixed' {
    if (Math.abs(totalX) < 1 && Math.abs(totalY) < 1)
        return 'mixed';
    if (Math.abs(totalY) >= Math.abs(totalX))
        return totalY >= 0 ? 'down' : 'up';
    return totalX >= 0 ? 'right' : 'left';
}
function distancePx(a: CursorMove, b: CursorMove): number {
    return Math.hypot(a.x - b.x, a.y - b.y);
}
function readNumber(record: Record<string, unknown>, key: string): number | null {
    const value = record[key];
    return typeof value === 'number' && Number.isFinite(value) ? value : null;
}
function readString(record: Record<string, unknown>, key: string): string | null {
    const value = record[key];
    return typeof value === 'string' ? value : null;
}
function isRecord(value: unknown): value is Record<string, unknown> {
    return typeof value === 'object' && value !== null && !Array.isArray(value);
}
