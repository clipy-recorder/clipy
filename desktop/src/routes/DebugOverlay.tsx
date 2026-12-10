import { useEffect, useState } from "react";
import { onDebugOverlayStats, type DebugOverlayStats, type DebugOverlayWarning } from "../lib/bridge";

/**
 * Settings → Advanced → debug overlay (`debug_overlay.rs`): live recorder
 * numbers in the top-right corner of the recorded area, recorded with the
 * take so support can read what the recorder saw. The window ignores the
 * mouse and never takes focus; it only receives one update a second.
 *
 * English on purpose, like the app log: support reads it, and its labels
 * stay the same in every recording whatever the app's language.
 */

const WARNING_TEXT: Record<DebugOverlayWarning, string> = {
  noFrames: "No screen frames yet",
  rejectedFrames: "Some frames could not be encoded",
  micNotOpen: "Microphone did not open",
  micStalled: "Microphone stopped sending audio",
  uploadBackedUp: "Upload is falling behind",
  uploadFailed: "Upload failed, still recording to disk",
};

/** Problems that lose part of the take are red; the rest amber. */
const SEVERE: ReadonlySet<DebugOverlayWarning> = new Set(["noFrames", "micNotOpen", "uploadFailed"]);

export function clock(ms: number): string {
  const total = Math.floor(ms / 1000);
  const minutes = Math.floor(total / 60);
  const seconds = total % 60;
  const hours = Math.floor(minutes / 60);
  const mm = String(minutes % 60).padStart(2, "0");
  const ss = String(seconds).padStart(2, "0");
  return hours > 0 ? `${hours}:${mm}:${ss}` : `${mm}:${ss}`;
}

export function megabytes(bytes: number | null): string {
  return bytes === null ? "?" : (bytes / (1024 * 1024)).toFixed(1);
}

function rate(value: number | null): string {
  return value === null ? "…" : value.toFixed(1);
}

function seconds(ms: number | null): string {
  return ms === null ? "never" : `${(ms / 1000).toFixed(1)} s ago`;
}

/**
 * One row value: the parts joined by " · ", with the spaces inside each part
 * made non-breaking, so a narrow overlay wraps between parts and never
 * between a number and its unit.
 */
export function line(...parts: string[]): string {
  return parts.map((part) => part.replace(/ /g, "\u00a0")).join(" · ");
}

export function audioLine(
  on: boolean,
  perSec: number | null,
  { open = true, muted = false }: { open?: boolean; muted?: boolean } = {},
): string {
  if (!on) return "off";
  if (!open) return "not open";
  return muted ? line(`${rate(perSec)} chunks/s`, "muted") : line(`${rate(perSec)} chunks/s`);
}

export function uploadLine(stats: DebugOverlayStats): string {
  if (stats.upload === "none") return line("local", `${megabytes(stats.recordedBytes)} MB on disk`);
  const state = stats.upload === "ok" ? "ok" : stats.upload === "backpressure" ? "behind" : "failed";
  return line(
    `${megabytes(stats.uploadedBytes)} of ${megabytes(stats.recordedBytes)} MB`,
    `backlog ${megabytes(stats.backlogBytes)} MB`,
    state,
  );
}

export function DebugOverlayPanel({ stats }: { stats: DebugOverlayStats }) {
  const rows: Array<[string, string]> = [
    ["id", stats.recordingId],
    ["take", line(`${stats.source} ${stats.width}×${stats.height}`, stats.mode, `${stats.targetFps} fps target`)],
    [
      "video",
      line(
        `${rate(stats.framesPerSec)} new frames/s`,
        `${stats.sourceFrames} total`,
        `last ${seconds(stats.lastFrameAgoMs)}`,
        ...(stats.rejectedFrames > 0 ? [`${stats.rejectedFrames} rejected`] : []),
      ),
    ],
    ["mic", audioLine(stats.mic, stats.micChunksPerSec, { open: stats.micOpen, muted: stats.micMuted })],
    ["system", audioLine(stats.systemAudio, stats.systemAudioChunksPerSec)],
    ["upload", uploadLine(stats)],
    [
      "app",
      line(
        `${stats.memoryMb === null ? "?" : stats.memoryMb.toFixed(0)} MB`,
        `CPU ${stats.cpuPercent === null ? "…" : `${stats.cpuPercent.toFixed(0)}%`}`,
      ),
    ],
  ];
  return (
    <div className="debug-overlay" role="status" aria-label="Clipy debug overlay">
      <div className="debug-overlay-head">
        <span className="debug-overlay-dot" data-paused={stats.paused || undefined} aria-hidden />
        <span>{stats.paused ? "PAUSED" : "REC"}</span>
        <span>{clock(stats.elapsedMs)}</span>
        <span className="debug-overlay-muted">
          Clipy {stats.version} · {stats.os}
        </span>
      </div>
      <dl>
        {rows.map(([label, value]) => (
          <div key={label} className="debug-overlay-row">
            <dt>{label}</dt>
            <dd>{value}</dd>
          </div>
        ))}
      </dl>
      {stats.warnings.length > 0 && (
        <ul className="debug-overlay-warnings">
          {stats.warnings.map((warning) => (
            <li key={warning} data-severe={SEVERE.has(warning) || undefined}>
              {WARNING_TEXT[warning]}
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

export default function DebugOverlay() {
  const [stats, setStats] = useState<DebugOverlayStats | null>(null);

  useEffect(() => {
    let disposed = false;
    let stop: (() => void) | undefined;
    void onDebugOverlayStats((next) => {
      if (!disposed) setStats(next);
    }).then((off) => {
      if (disposed) off();
      else stop = off;
    });
    return () => {
      disposed = true;
      stop?.();
    };
  }, []);

  return (
    <main className="pointer-events-none flex h-full w-full items-start justify-end bg-transparent">
      {stats && <DebugOverlayPanel stats={stats} />}
    </main>
  );
}
