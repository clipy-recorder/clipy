/**
 * Standard subtitle files from transcript segments, for video players and
 * editors next to the AREC. Pure string formatting: nothing is read, written
 * or sent anywhere.
 */
import type { TranscriptSegment } from "./types.js";

/** Whole, non-negative ms; anything else is 0. */
function wholeMs(v: number): number {
  return Number.isFinite(v) ? Math.max(0, Math.round(v)) : 0;
}

/** `HH:MM:SS<sep>mmm`. Hours grow past two digits on very long recordings. */
export function subtitleTime(ms: number, sep: "," | "."): string {
  const total = wholeMs(ms);
  const h = Math.floor(total / 3_600_000);
  const m = Math.floor(total / 60_000) % 60;
  const s = Math.floor(total / 1000) % 60;
  const pad = (n: number, width: number) => String(n).padStart(width, "0");
  return `${pad(h, 2)}:${pad(m, 2)}:${pad(s, 2)}${sep}${pad(total % 1000, 3)}`;
}

interface Cue {
  startMs: number;
  endMs: number;
  text: string;
}

/**
 * Segments with text, in time order, each ending no earlier than it starts.
 * A segment whose start is not a finite number (NaN, Infinity) has no place
 * on the timeline and is skipped; an end that is not finite reads as the
 * start. Line breaks (\r\n, \r, \n) become \n, and a blank line ends a cue
 * in both formats, so blank lines inside the text are dropped.
 */
function cues(segments: TranscriptSegment[]): Cue[] {
  return segments
    .filter((s) => Number.isFinite(s.startMs))
    .map((s) => ({
      startMs: wholeMs(s.startMs),
      endMs: wholeMs(s.endMs),
      text: s.text
        .split(/\r\n|\r|\n/)
        .map((line) => line.trim())
        .filter(Boolean)
        .join("\n"),
    }))
    .filter((c) => c.text)
    .sort((a, b) => a.startMs - b.startMs)
    .map((c) => ({ ...c, endMs: Math.max(c.endMs, c.startMs) }));
}

/** SubRip (`.srt`): 1-based cue numbers, `HH:MM:SS,mmm` times. Empty input gives "". */
export function toSrt(segments: TranscriptSegment[]): string {
  return cues(segments)
    .map((c, i) => `${i + 1}\n${subtitleTime(c.startMs, ",")} --> ${subtitleTime(c.endMs, ",")}\n${c.text}\n`)
    .join("\n");
}

/** Cue text is markup in WebVTT; escape it so speech stays plain text and cannot end the cue. */
function vttText(text: string): string {
  return text.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
}

/** WebVTT (`.vtt`): the `WEBVTT` header, then cues with `HH:MM:SS.mmm` times. */
export function toVtt(segments: TranscriptSegment[]): string {
  const body = cues(segments)
    .map((c) => `${subtitleTime(c.startMs, ".")} --> ${subtitleTime(c.endMs, ".")}\n${vttText(c.text)}\n`)
    .join("\n");
  return body ? `WEBVTT\n\n${body}` : "WEBVTT\n";
}

const TIME_RE = /^(?:(\d+):)?(\d{2}):(\d{2})[,.](\d{1,3})$/;

/** Parse `HH:MM:SS,mmm` / `HH:MM:SS.mmm` / `MM:SS.mmm` into whole ms, or null. */
function parseSubtitleTime(raw: string): number | null {
  const m = TIME_RE.exec(raw.trim());
  if (!m) return null;
  const h = m[1] ? Number(m[1]) : 0;
  const min = Number(m[2]);
  const sec = Number(m[3]);
  const ms = Number(m[4].padEnd(3, "0"));
  if (min >= 60 || sec >= 60) return null;
  return h * 3_600_000 + min * 60_000 + sec * 1000 + ms;
}

function parseTimingLine(line: string): { startMs: number; endMs: number } | null {
  const arrow = line.indexOf("-->");
  if (arrow === -1) return null;
  const startRaw = line.slice(0, arrow).trim();
  const endRaw = line.slice(arrow + 3).trim().split(/\s+/)[0] ?? "";
  const startMs = parseSubtitleTime(startRaw);
  const endMs = parseSubtitleTime(endRaw);
  if (startMs === null || endMs === null) return null;
  return { startMs, endMs: Math.max(endMs, startMs) };
}

function parseCueBlocks(raw: string, format: "srt" | "vtt"): TranscriptSegment[] {
  const normalized = raw.replace(/^\uFEFF/, "").replace(/\r\n|\r/g, "\n").trim();
  if (!normalized) return [];
  const blocks = normalized.split(/\n{2,}/);
  const out: TranscriptSegment[] = [];
  for (let idx = 0; idx < blocks.length; idx++) {
    const lines = blocks[idx].split("\n");
    if (format === "vtt") {
      const head = lines[0]?.trim() ?? "";
      if ((idx === 0 && head.startsWith("WEBVTT")) || /^(?:NOTE|STYLE|REGION)(?:\s|$)/.test(head)) continue;
    }
    const timingIdx = lines.findIndex((l) => l.includes("-->"));
    if (timingIdx === -1) continue;
    const timing = parseTimingLine(lines[timingIdx]);
    if (!timing) continue;
    const textLines = lines
      .slice(timingIdx + 1)
      .map((l) => l.trim())
      .filter(Boolean);
    let text = textLines.join("\n");
    if (format === "vtt") {
      text = text.replace(/&gt;/g, ">").replace(/&lt;/g, "<").replace(/&amp;/g, "&");
    }
    if (text) out.push({ startMs: timing.startMs, endMs: timing.endMs, text });
  }
  return out;
}

/** Parse SubRip (`.srt`) text into `TranscriptSegment`s. */
export function fromSrt(srt: string): TranscriptSegment[] {
  return parseCueBlocks(srt, "srt");
}

/** Parse WebVTT (`.vtt`) text into `TranscriptSegment`s, skipping headers and `NOTE`/`STYLE`/`REGION` blocks. */
export function fromVtt(vtt: string): TranscriptSegment[] {
  return parseCueBlocks(vtt, "vtt");
}
