
import { convertFileSrc } from "@tauri-apps/api/core";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useLocale, useTranslations } from "use-intl";
import { ClipyWordmark } from "../components/ClipyWordmark";
import { groupTranscriptLines } from "../lib/transcriptLines";
import { analyzeRecording } from "../lib/recordingInsights";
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
  return h > 0
    ? `${h}:${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}`
    : `${m}:${String(s).padStart(2, "0")}`;
}

function recordedOn(ms: number, locale: string): string {
  if (!ms) return "";
  return new Date(ms).toLocaleString(locale, {
    dateStyle: "medium",
    timeStyle: "short",
  });
}

export default function Viewer() {
  const t = useTranslations("desktop.viewer");
  const locale = useLocale();
  const params = useMemo(
    () => new URLSearchParams(window.location.hash.split("?")[1] ?? ""),
    [],
  );
  const id = useMemo(() => params.get("id") ?? "", [params]);
  const openedAutomatically = useMemo(
    () => params.get("auto") === "1",
    [params],
  );

  const [recording, setRecording] = useState<LocalRecordingDto | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [position, setPosition] = useState(0);
  const [copied, setCopied] = useState(false);
  const [transcriptCopied, setTranscriptCopied] = useState(false);
  const [autoOpen, setAutoOpen] = useState<
    "on" | "turningOff" | "off" | "dismissed"
  >("on");

  const videoRef = useRef<HTMLVideoElement | null>(null);
  const transcriptContainerRef = useRef<HTMLDivElement | null>(null);
  const activeLineRef = useRef<HTMLButtonElement | null>(null);
  const pauseAutoScrollUntilRef = useRef<number>(0);

  const PAUSE_DURATION_MS = 3500;

  const handleUserScrollIntent = useCallback(() => {
    pauseAutoScrollUntilRef.current = Date.now() + PAUSE_DURATION_MS;
  }, []);

  const lines = useMemo(
    () => groupTranscriptLines(recording?.segments ?? []),
    [recording?.segments],
  );

  const insights = useMemo(
    () => analyzeRecording(recording?.segments ?? []),
    [recording?.segments],
  );

  const activeLine = useMemo(
    () =>
      lines.findIndex(
        (line) => position >= line.startMs && position < line.endMs,
      ),
    [lines, position],
  );

  useEffect(() => {
    let disposed = false;

    const load = () => {
      readLocalRecording(id)
        .then((value) => {
          if (disposed) return;
          setRecording(value);
          setError(null);
          if (value.stage !== "ready" && value.stage !== "failed") {
            window.setTimeout(load, 3000);
          }
        })
        .catch((err) => {
          if (!disposed) setError(String(err));
        });
    };

    load();

    return () => {
      disposed = true;
    };
  }, [id]);

  useEffect(() => {
    pauseAutoScrollUntilRef.current = 0;
  }, [id]);

  useEffect(() => {
    if (activeLine < 0) return;
    if (Date.now() < pauseAutoScrollUntilRef.current) return;

    const container = transcriptContainerRef.current;
    const activeEl = activeLineRef.current;
    if (!container || !activeEl) return;

    const containerRect = container.getBoundingClientRect();
    const lineRect = activeEl.getBoundingClientRect();

    const isOutOfView =
      lineRect.top < containerRect.top ||
      lineRect.bottom > containerRect.bottom;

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

  const copyTranscript = async () => {
    if (lines.length === 0) return;
    await writeText(
      lines.map((line) => `[${clock(line.startMs)}] ${line.text}`).join("\n"),
    );
    setTranscriptCopied(true);
    window.setTimeout(() => setTranscriptCopied(false), 1500);
  };

  const stopOpening = async () => {
    setAutoOpen("turningOff");
    try {
      await updateOpenLocalArec(false);
      setAutoOpen("off");
    } catch {
      setAutoOpen("on");
    }
  };

  if (error) {
    return (
      <main className="flex h-screen items-center justify-center bg-surface px-8 text-center text-ink-text">
        <div>
          <p className="text-[18px] font-semibold">{t("notOnMac")}</p>
          <p className="mt-2 text-[14px] text-ink-secondary">{error}</p>
        </div>
      </main>
    );
  }

  if (!recording) {
    return <main className="h-screen bg-surface" />;
  }

  return (
    <main className="flex h-screen flex-col overflow-hidden bg-surface text-ink-text">
      <header className="flex items-center gap-4 border-b border-subtle px-6 py-3">
        <ClipyWordmark size={22} />

        <div className="min-w-0 flex-1">
          <p className="truncate text-[15px] font-semibold">
            {t("recordedFrom", {
              date: recordedOn(recording.recordedAtMs, locale),
            })}
          </p>

          <p className="text-[12px] text-ink-secondary">
            {clock(recording.durationMs)}
            {recording.clickCount > 0
              ? ` · ${t("clicks", { count: recording.clickCount })}`
              : ""}
            {` · ${t("onThisMac")}`}
          </p>
        </div>

        {recording.stage !== "ready" && (
          <span className="rounded-full bg-note px-3 py-1 text-[12px] font-medium text-[#6a5300]">
            {recording.stage === "failed"
              ? t("processingFailed")
              : t("preparing")}
          </span>
        )}

        <button
          type="button"
          onClick={() => void copyPath()}
          className="rounded-full bg-row px-4 py-2 text-[13px] font-semibold hover:bg-row-hover"
        >
          {copied ? t("copied") : t("copyArecPath")}
        </button>

        <button
          type="button"
          onClick={() =>
            void revealLocalRecordingFile(recording.arecPath).catch(() => {})
          }
          className="rounded-full bg-row px-4 py-2 text-[13px] font-semibold hover:bg-row-hover"
        >
          {t("showInFinder")}
        </button>
      </header>

      {openedAutomatically && autoOpen !== "dismissed" && (
        <div className="flex items-center gap-3 border-b border-subtle bg-note px-6 py-2 text-[12px] text-[#6a5300]">
          <p className="min-w-0 flex-1">
            {autoOpen === "off" ? t("autoOff") : t("autoOpened")}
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

      <div className="flex min-h-0 flex-1">
        <section className="flex min-w-0 flex-1 flex-col bg-[#0a0d16] p-6">
          <video
            ref={videoRef}
            src={convertFileSrc(recording.videoPath)}
            controls
            playsInline
            onTimeUpdate={(e) =>
              setPosition(e.currentTarget.currentTime * 1000)
            }
            className="h-full w-full rounded-xl bg-black object-contain"
          />
        </section>

        <aside
          ref={transcriptContainerRef}
          onWheel={handleUserScrollIntent}
          onTouchMove={handleUserScrollIntent}
          onPointerDown={handleUserScrollIntent}
          onKeyDown={(e) => {
            if (
              [
                "ArrowUp",
                "ArrowDown",
                "PageUp",
                "PageDown",
                "Home",
                "End",
                " ",
              ].includes(e.key)
            ) {
              handleUserScrollIntent();
            }
          }}
          className="flex w-[380px] shrink-0 flex-col overflow-y-auto border-l border-subtle"
        >
          {/* Recording Insights */}
          <section className="border-b border-subtle px-5 py-4">
            <h2 className="pb-3 text-[13px] font-bold uppercase tracking-wide text-ink-secondary">
              Recording Insights
            </h2>

            <div className="grid grid-cols-2 gap-3">
              <div className="rounded-xl bg-row p-3">
                <p className="text-[11px] text-ink-secondary">Duration</p>
                <p className="mt-1 text-xl font-bold">
                  {clock(recording.durationMs)}
                </p>
              </div>

              <div className="rounded-xl bg-row p-3">
                <p className="text-[11px] text-ink-secondary">Topics</p>
                <p className="mt-1 text-xl font-bold">
                  {insights.topics.length}
                </p>
              </div>

              <div className="rounded-xl bg-row p-3">
                <p className="text-[11px] text-ink-secondary">Action items</p>
                <p className="mt-1 text-xl font-bold">
                  {insights.actionItems.length}
                </p>
              </div>

              <div className="rounded-xl bg-row p-3">
                <p className="text-[11px] text-ink-secondary">Issues</p>
                <p className="mt-1 text-xl font-bold">
                  {insights.issues.length}
                </p>
              </div>
            </div>

            {/* Topic distribution */}
            <div className="mt-5">
              <h3 className="mb-3 text-[12px] font-semibold text-ink-secondary">
                Topic distribution
              </h3>

              {insights.topics.length === 0 ? (
                <p className="text-[12px] text-ink-secondary">
                  No recurring topics detected.
                </p>
              ) : (
                <div className="space-y-3">
                  {insights.topics.slice(0, 5).map((topic) => {
                    const max = insights.topics[0]?.mentions ?? 1;
                    const width = (topic.mentions / max) * 100;

                    return (
                      <div key={topic.name}>
                        <div className="mb-1 flex justify-between text-[12px]">
                          <span className="capitalize">{topic.name}</span>
                          <span className="text-ink-secondary">
                            {topic.mentions}
                          </span>
                        </div>

                        <div className="h-2 overflow-hidden rounded-full bg-row">
                          <div
                            className="h-full rounded-full bg-[#2f5fd0]"
                            style={{ width: `${width}%` }}
                          />
                        </div>
                      </div>
                    );
                  })}
                </div>
              )}
            </div>

            {/* Top topics */}
            <div className="mt-5">
              <h3 className="mb-2 text-[12px] font-semibold text-ink-secondary">
                Top topics
              </h3>

              {insights.topics.length === 0 ? (
                <p className="text-[12px] text-ink-secondary">
                  No topics found yet.
                </p>
              ) : (
                <div className="flex flex-wrap gap-2">
                  {insights.topics.map((topic) => (
                    <span
                      key={topic.name}
                      className="rounded-full bg-row px-3 py-1 text-[12px]"
                    >
                      {topic.name} · {topic.mentions}
                    </span>
                  ))}
                </div>
              )}
            </div>

            {/* Issues */}
            <div className="mt-5">
              <h3 className="mb-2 text-[12px] font-semibold text-ink-secondary">
                Issues
              </h3>

              {insights.issues.length === 0 ? (
                <p className="text-[12px] text-ink-secondary">
                  No issues detected.
                </p>
              ) : (
                <ul className="space-y-2">
                  {insights.issues.map((issue, index) => (
                    <li
                      key={`${issue}-${index}`}
                      className="rounded-lg bg-row px-3 py-2 text-[12px] leading-relaxed"
                    >
                      {issue}
                    </li>
                  ))}
                </ul>
              )}
            </div>

            {/* Action items */}
            <div className="mt-5">
              <h3 className="mb-2 text-[12px] font-semibold text-ink-secondary">
                Action items
              </h3>

              {insights.actionItems.length === 0 ? (
                <p className="text-[12px] text-ink-secondary">
                  No action items detected.
                </p>
              ) : (
                <ul className="space-y-2">
                  {insights.actionItems.map((action, index) => (
                    <li
                      key={`${action}-${index}`}
                      className="rounded-lg bg-row px-3 py-2 text-[12px] leading-relaxed"
                    >
                      {action}
                    </li>
                  ))}
                </ul>
              )}
            </div>
          </section>

          {/* Key Moments */}
          {recording.frames.length > 0 && (
            <div className="border-b border-subtle px-5 py-4">
              <h2 className="pb-3 text-[13px] font-bold uppercase tracking-wide text-ink-secondary">
                {t("keyMoments")}
              </h2>

              <div className="space-y-3">
                {recording.frames.map((frame) => (
                  <button
                    key={`${frame.timestampMs}-${frame.path}`}
                    type="button"
                    onClick={() => seek(frame.timestampMs)}
                    className="flex w-full gap-3 rounded-xl p-1.5 text-left transition-colors hover:bg-row"
                  >
                    <img
                      src={convertFileSrc(frame.path)}
                      alt=""
                      className="h-14 w-24 shrink-0 rounded-lg bg-row object-cover"
                    />

                    <span className="min-w-0">
                      <span className="block text-[12px] font-semibold text-[#2f5fd0]">
                        {clock(frame.timestampMs)}
                      </span>
                      <span className="line-clamp-2 text-[13px] leading-snug text-ink-text">
                        {frame.reason}
                      </span>
                    </span>
                  </button>
                ))}
              </div>
            </div>
          )}

          {/* Transcript */}
          <div className="px-5 py-4">
            <div className="flex items-center justify-between pb-3">
              <h2 className="text-[13px] font-bold uppercase tracking-wide text-ink-secondary">
                {t("transcript")}
              </h2>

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
              <p className="text-[13px] text-ink-secondary">
                {recording.stage === "ready"
                  ? t("noSpeech")
                  : t("transcribing")}
              </p>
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
                    <span className="w-11 shrink-0 pt-px text-[12px] font-semibold tabular-nums text-[#2f5fd0]">
                      {clock(line.startMs)}
                    </span>

                    <span className="text-[13px] leading-snug text-ink-text">
                      {line.text}
                    </span>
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
