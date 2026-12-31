/**
 * Save video… and Export as ZIP… for a local recording: the name they
 * suggest and when each one is offered. Shared by the recorder's Local
 * panel, the Local library and the viewer so all three agree.
 */

/**
 * The name Save video and Export suggest: the recording's title when there
 * is one, then a sortable date, so three recordings sent together are three
 * different files. Rust makes it safe as a file name.
 */
export function suggestedName(row: { title: string | null; recordedAtMs: number }): string {
  const d = new Date(row.recordedAtMs);
  const pad = (n: number) => String(n).padStart(2, "0");
  const stamp = `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}.${pad(d.getMinutes())}`;
  return `${row.title?.trim() || "Clipy recording"} ${stamp}`;
}

export type LocalExportKind = "video" | "zip";

/**
 * Whether `kind` can be saved now. The video needs Stop to have sealed the
 * MP4; the ZIP also waits until processing has finished (ready or failed),
 * because its AREC and screenshots are written until then. `sealed` is
 * unknown on surfaces that do not report it; a final stage implies it.
 * Rust (`library::export_refusal`) checks the same again.
 */
export function canExportLocal(kind: LocalExportKind, take: { stage: string; sealed?: boolean; hasVideo?: boolean }): boolean {
  const final = take.stage === "ready" || take.stage === "failed";
  const sealed = take.sealed ?? final;
  if (!sealed) return false;
  if (kind === "video") return take.hasVideo !== false;
  return final;
}

/** The last part of a saved file's path, for "Saved as …". */
export function savedFileName(path: string): string {
  return path.split(/[\\/]/).filter(Boolean).pop() ?? path;
}
