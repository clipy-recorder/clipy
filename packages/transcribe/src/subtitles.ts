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

// FFmpeg interprets paired tags as markup and displays HTML entities literally.
// Break the tag opener with a zero-width space only for display-oriented exports.
function literalSrtText(text: string): string {
  return text.replace(/<(?=\/?[a-z][a-z0-9:-]*(?:\s[^<>\n]*)?\/?>)/gi, "<\u200B");
}

/** SubRip (`.srt`): 1-based cue numbers, `HH:MM:SS,mmm` times. Empty input gives "".
 * Set `literalTags` for code examples in players that interpret HTML-like tags.
 * This inserts U+200B after tag-opening angle brackets, so leave it off for copyable text.
 */
export function toSrt(segments: TranscriptSegment[], options: { literalTags?: boolean } = {}): string {
  return cues(segments)
    .map((c, i) => `${i + 1}\n${subtitleTime(c.startMs, ",")} --> ${subtitleTime(c.endMs, ",")}\n${options.literalTags ? literalSrtText(c.text) : c.text}\n`)
    .join("\n");
}

/** Cue text is markup in WebVTT; escape it so speech stays plain text and cannot end the cue. */
function vttText(text: string): string {
  return text.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
}

/** WebVTT (`.vtt`): the `WEBVTT` header, then cues with `HH:MM:SS.mmm` times. */

export function toVtt(segments: TranscriptSegment[]): string {
  const body = cues(segments)
    .map((c) => {
      // WebVTT requires a strictly positive cue duration.
      const endMs = Math.max(c.endMs, c.startMs + 1);
      return `${subtitleTime(c.startMs, ".")} --> ${subtitleTime(endMs, ".")}\n${vttText(c.text)}\n`;
    })
    .join("\n");
  return body ? `WEBVTT\n\n${body}` : "WEBVTT\n";
}