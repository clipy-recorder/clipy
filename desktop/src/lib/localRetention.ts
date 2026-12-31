import type { LocalLibraryRowDto } from "./bridge";

const DAY_MS = 24 * 60 * 60 * 1000;

/** The periods Rust accepts (`local/mod.rs`); 0 means recordings never expire. */
export const RETENTION_CHOICES = [7, 14, 30, 0] as const;

/**
 * How many recordings a change from `current` to `next` days would clear
 * right away. The library lists every couple of seconds and a listing moves
 * expired takes to the Trash, so a shorter period is asked about first.
 */
export function clearedByRetention(
  rows: Pick<LocalLibraryRowDto, "kept" | "expiresAtMs" | "updatedAtMs">[],
  current: number,
  next: number,
  now: number,
): number {
  if (next === 0) return 0;
  return rows.filter((row) => {
    if (row.kept) return false;
    const since = row.expiresAtMs && current > 0 ? row.expiresAtMs - current * DAY_MS : row.updatedAtMs;
    return since + next * DAY_MS <= now;
  }).length;
}
