import { convertFileSrc } from "@tauri-apps/api/core";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useLocale, useTranslations } from "use-intl";
import { ClipyWordmark } from "../components/ClipyWordmark";
import { groupTranscriptLines } from "../lib/transcriptLines";
import {
  readLocalRecording,
  revealLocalRecordingFile,
  updateOpenLocalArec,
  type LocalRecordingDto,
} from "../lib/bridge";

function clock(ms: number): string {
  const total = Math.max(0, Math.round(ms / 1000));
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}` : `${m}:${String(s).padStart(2, "0")}`;
}

function recordedOn(ms: number, locale: string): string {
  if (!ms) return "";
  return new Date(ms).toLocaleString(locale, { dateStyle: "medium", timeStyle: "short" });
}

/**
 * The AREC viewer: a local recording read straight from its folder. Video
 * on top, the moments and transcript beside it, every timestamp seeks.
 * Read-only on purpose; editing stays on the web app.
 */
export default function Viewer() {
  const t = useTranslations("desktop.viewer");
  const locale = useLocale();
  const params = useMemo(() => new URLSearchParams(window.location.hash.split("?")[1] ?? ""), []);
  const id = useMemo(() => params.get("id") ?? "", [params]);
  // Set only when Clipy opened this window itself, so the offer to stop
  // doing that appears exactly where the behaviour was just experienced.
  const openedAutomatically = useMemo(() => params.get("auto") === "1", [params]);
  const [recording, setRecording] = useState<LocalRecordingDto | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [retryCount, setRetryCount] = useState(0);
  const [position, setPosition] = useState(0);
  const [copied, setCopied] = useState(false);
  const [transcriptCopied, setTranscriptCopied] = useState(false);
  const [autoOpen, setAutoOpen] = useState<"on" | "turningOff" | "off" | "dismissed">("on");
  const videoRef = useRef<HTMLVideoElement | null>(null);
  const transcriptContainerRef = useRef<HTMLDivElement | null>(null);
  const activeLineRef = useRef<HTMLButtonElement | null>(null);
  const pauseAutoScrollUntilRef = useRef<number>(0);
  const loadedIdRef = useRef(id);

  const PAUSE_DURATION_MS = 3500;

  const handleUserScrollIntent = useCallback(() => {
    pauseAutoScrollUntilRef.current = Date.now() + PAUSE_DURATION_MS;
  }, []);

  // Apple's on-device recognizer hands back one segment per word, so the raw
  // list reads as a column of single words. Fold them into lines for display;
  // the AREC on disk keeps every word.
  const lines = useMemo(() => groupTranscriptLines(recording?.segments ?? []), [recording?.segments]);
  const activeLine = useMemo(() => lines.findIndex((line) => position >= line.startMs && position < line.endMs), [lines, position]);

  useEffect(() => {
    let disposed = false;
    let timeout: number | undefined;
    const load = () => {
      readLocalRecording(id)
        .then((value) => {
          if (disposed) return;
          setRecording(value);
          setError(null);
          setLoading(false);
          if (value.stage !== "ready" && value.stage !== "failed") timeout = window.setTimeout(load, 3000);
        })
        .catch((err) => {
          if (!disposed) {
            setError(String(err));
            setLoading(false);
          }
        });
    };
    if (loadedIdRef.current !== id) {
      loadedIdRef.current = id;
      setRecording(null);
      setLoading(true);
      setError(null);
    }
    load();
    return () => {
      disposed = true;
      if (timeout !== undefined) window.clearTimeout(timeout);
    };
  }, [id, retryCount]);

  const retryLoad = () => {
    setError(null);
    if (!recording) setLoading(true);
    setRetryCount((count) => count + 1);
  };

  // Reset auto-scroll cooldown when switching recordings.
  useEffect(() => {
    pauseAutoScrollUntilRef.current = 0;
  }, [id]);

  // Auto-scroll the active transcript line into view during playback.
  useEffect(() => {
    if (activeLine < 0) return;
    if (Date.now() < pauseAutoScrollUntilRef.current) return;

    const container = transcriptContainerRef.current;
    const activeEl = activeLineRef.current;
    if (!container || !activeEl) return;

    const containerRect = container.getBoundingClientRect();
    const lineRect = activeEl.getBoundingClientRect();
    const isOutOfView =
      lineRect.top < containerRect.top || lineRect.bottom > containerRect.bottom;

    if (!isOutOfView) return;

    const prefersReducedMotion =
      typeof window !== "undefined" &&
      window.matchMedia("(prefers-reduced-motion: reduce)").matches;

    activeEl.scrollIntoView({
      behavior: prefersReducedMotion ? "auto" : "smooth",
      block: "nearest",
    });
  }, [activeLine]);

  const seek = (ms: number) => {
    const video = videoRef.current;
    if (!video) return;
    video.currentTime = ms / 1000;
    void video.play().catch(() => {});
  };

  const copyPath = async () => {
    if (!recording) return;
    await writeText(recording.arecPath);
    setCopied(true);
    window.setTimeout(() => setCopied(false), 1500);
  };

  // One line per transcript line, with its timestamp, as shown in the list.
  const copyTranscript = async () => {
    if (lines.length === 0) return;
    await writeText(lines.map((line) => `[${clock(line.startMs)}] ${line.text}`).join("\n"));
    setTranscriptCopied(true);
    window.setTimeout(() => setTranscriptCopied(false), 1500);
  };

  const stopOpening = async () => {
    setAutoOpen("turningOff");
    try {
      await updateOpenLocalArec(false);
      setAutoOpen("off");
    } catch {
      // A preference that did not save must not claim it did.
      setAutoOpen("on");
    }
  };

  if (loading && !recording) {
    return (
      <main className="flex h-screen items-center justify-center bg-surface text-ink-secondary">
        <p role="status" className="text-[14px]">{t("loading")}</p>
      </main>
    );
  }
  if (error && !recording) {
    return (
      <main className="flex h-screen items-center justify-center bg-surface px-8 text-center text-ink-text">
        <div>
          <p className="text-[18px] font-semibold">{t("loadError")}</p>
          <p className="mt-2 text-[14px] text-ink-secondary">{error}</p>
          <button type="button" onClick={retryLoad} className="mt-4 rounded-full bg-row px-4 py-2 text-[13px] font-semibold hover:bg-row-hover">
            {t("retry")}
          </button>
        </div>
      </main>
    );
  }
  if (!recording) {
    return null;
  }

  return (
    <main className="flex h-screen flex-col overflow-hidden bg-surface text-ink-text">
      <header className="flex items-center gap-4 border-b border-subtle px-6 py-3">
        <ClipyWordmark size={22} />
        <div className="min-w-0 flex-1">
          <p className="truncate text-[15px] font-semibold">{t("recordedFrom", { date: recordedOn(recording.recordedAtMs, locale) })}</p>
          <p className="text-[12px] text-ink-secondary">
            {clock(recording.durationMs)}
            {recording.clickCount > 0 ? ` · ${t("clicks", { count: recording.clickCount })}` : ""}
            {` · ${t("onThisMac")}`}
          </p>
        </div>
        {recording.stage !== "ready" && (
          <span className="rounded-full bg-note px-3 py-1 text-[12px] font-medium text-[#6a5300]">
            {recording.stage === "failed" ? t("processingFailed") : t("preparing")}
          </span>
        )}
        <button type="button" onClick={() => void copyPath()} className="rounded-full bg-row px-4 py-2 text-[13px] font-semibold hover:bg-row-hover">
          {copied ? t("copied") : t("copyArecPath")}
        </button>
        <button
          type="button"
          onClick={() => void revealLocalRecordingFile(recording.arecPath).catch(() => {})}
          className="rounded-full bg-row px-4 py-2 text-[13px] font-semibold hover:bg-row-hover"
        >
          {t("showInFinder")}
        </button>
      </header>

      {openedAutomatically && autoOpen !== "dismissed" && (
        <div className="flex items-center gap-3 border-b border-subtle bg-note px-6 py-2 text-[12px] text-[#6a5300]">
          <p className="min-w-0 flex-1">
            {autoOpen === "off"
              ? t("autoOff")
              : t("autoOpened")}
          </p>
          {autoOpen === "off" ? (
            <button
              type="button"
              onClick={() => setAutoOpen("dismissed")}
              className="shrink-0 rounded-full px-3 py-1 font-semibold hover:bg-[#f2e3b0]"
            >
              {t("gotIt")}
            </button>
          ) : (
            <button
              type="button"
              onClick={() => void stopOpening()}
              disabled={autoOpen === "turningOff"}
              className="shrink-0 rounded-full px-3 py-1 font-semibold hover:bg-[#f2e3b0] disabled:opacity-50"
            >
              {t("dontOpen")}
            </button>
          )}
        </div>
      )}

      {error && (
        <div role="alert" className="flex items-center gap-3 border-b border-subtle bg-note px-6 py-2 text-[12px] text-[#6a5300]">
          <p className="min-w-0 flex-1">{t("refreshError")}</p>
          <button type="button" onClick={retryLoad} className="shrink-0 rounded-full px-3 py-1 font-semibold hover:bg-[#f2e3b0]">
            {t("retry")}
          </button>
        </div>
      )}

      <div className="flex min-h-0 flex-1">
        <section className="flex min-w-0 flex-1 flex-col bg-[#0a0d16] p-6">
          <video
            ref={videoRef}
            src={convertFileSrc(recording.videoPath)}
            controls
            playsInline
            onTimeUpdate={(e) => setPosition(e.currentTarget.currentTime * 1000)}
            className="h-full w-full rounded-xl bg-black object-contain"
          />
        </section>

        <aside
          ref={transcriptContainerRef}
          onWheel={handleUserScrollIntent}
          onTouchMove={handleUserScrollIntent}
          onPointerDown={handleUserScrollIntent}
          onKeyDown={(e) => {
            if (["ArrowUp", "ArrowDown", "PageUp", "PageDown", "Home", "End", " "].includes(e.key)) {
              handleUserScrollIntent();
            }
          }}
          className="flex w-[380px] shrink-0 flex-col overflow-y-auto border-l border-subtle"
        >
          {recording.frames.length > 0 && (
            <div className="border-b border-subtle px-5 py-4">
              <h2 className="pb-3 text-[13px] font-bold uppercase tracking-wide text-ink-secondary">{t("keyMoments")}</h2>
              <div className="space-y-3">
                {recording.frames.map((frame) => (
                  <button
                    key={`${frame.timestampMs}-${frame.path}`}
                    type="button"
                    onClick={() => seek(frame.timestampMs)}
                    className="flex w-full gap-3 rounded-xl p-1.5 text-left transition-colors hover:bg-row"
                  >
                    <img src={convertFileSrc(frame.path)} alt="" className="h-14 w-24 shrink-0 rounded-lg bg-row object-cover" />
                    <span className="min-w-0">
                      <span className="block text-[12px] font-semibold text-[#2f5fd0]">{clock(frame.timestampMs)}</span>
                      <span className="line-clamp-2 text-[13px] leading-snug text-ink-text">{frame.reason}</span>
                    </span>
                  </button>
                ))}
              </div>
            </div>
          )}

          <div className="px-5 py-4">
            <div className="flex items-center justify-between pb-3">
              <h2 className="text-[13px] font-bold uppercase tracking-wide text-ink-secondary">{t("transcript")}</h2>
              {lines.length > 0 && (
                <button
                  type="button"
                  onClick={() => void copyTranscript().catch(() => {})}
                  className="rounded-full bg-row px-3 py-1 text-[12px] font-semibold hover:bg-row-hover"
                >
                  {transcriptCopied ? t("copied") : t("copyTranscript")}
                </button>
              )}
            </div>
            {lines.length === 0 ? (
              <p className="text-[13px] text-ink-secondary">{recording.stage === "ready" ? t("noSpeech") : t("transcribing")}</p>
            ) : (
              <div className="space-y-1">
                {lines.map((line, index) => (
                  <button
                    key={`${line.startMs}-${index}`}
                    ref={index === activeLine ? activeLineRef : undefined}
                    type="button"
                    onClick={() => seek(line.startMs)}
                    className={`flex w-full gap-3 rounded-lg px-2 py-1.5 text-left transition-colors ${
                      index === activeLine ? "bg-[#e9effc]" : "hover:bg-row"
                    }`}
                  >
                    <span className="w-11 shrink-0 pt-px text-[12px] font-semibold tabular-nums text-[#2f5fd0]">{clock(line.startMs)}</span>
                    <span className="text-[13px] leading-snug text-ink-text">{line.text}</span>
                  </button>
                ))}
              </div>
            )}
          </div>
        </aside>
      </div>
    </main>
  );
}
