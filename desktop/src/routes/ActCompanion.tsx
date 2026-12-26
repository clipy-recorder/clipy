import { useEffect, useRef } from "react";
import { useTranslations } from "use-intl";
import { onActLevel, type ActUi } from "../lib/bridge";
import { useActUi } from "../lib/useActUi";

/** The line under the state: what is happening, in the person's words. */
function detail(ui: ActUi, t: ReturnType<typeof useTranslations<"desktop.act">>): string {
  if (ui.phase === "listening") return t(ui.handsFree ? "handsFreeHint" : "listeningHint");
  if (ui.phase === "hearing") return t("hearingHint");
  if (ui.phase === "stopped") return t("phase.stopped");
  return ui.line || ui.task;
}

/**
 * The small bar a run of Do or Guide shows at the bottom of the screen
 * (`act/overlay.rs`): what Clipy is doing, and how to stop it. The window
 * ignores the mouse and never takes the keyboard. Its text can quote what is
 * on screen, so it is only ever drawn as plain text.
 */
export default function ActCompanion() {
  const t = useTranslations("desktop.act");
  const ui = useActUi();
  const dot = useRef<HTMLSpanElement | null>(null);
  const listening = ui?.phase === "listening";

  // The dot grows with the voice, outside React (about 30 levels a second).
  useEffect(() => {
    if (!listening) return;
    let off: (() => void) | undefined;
    let disposed = false;
    void onActLevel((level) => {
      if (dot.current) dot.current.style.transform = `scale(${1 + Math.sqrt(Math.min(1, Math.max(0, level))) * 1.1})`;
    }).then((stop) => {
      if (disposed) stop();
      else off = stop;
    });
    const element = dot.current;
    return () => {
      disposed = true;
      off?.();
      if (element) element.style.transform = "";
    };
  }, [listening]);

  if (!ui) return null;
  const working = !listening && ui.phase !== "hearing" && ui.phase !== "stopped";
  // While it listens: the last task's result, or the step that is being done.
  const last = listening ? ui.line : null;
  const aside = [
    last,
    ui.recording ? t(`recording.${ui.recording}`) : null,
    ui.mode && ui.mode !== "background" ? t(`mode.${ui.mode}`) : null,
  ].filter(Boolean);
  return (
    <main className="pointer-events-none flex h-full w-full items-end justify-center bg-transparent p-1">
      <div className="act-panel act-companion" data-phase={ui.phase} role="status" aria-live="polite">
        <span ref={dot} className="act-dot" aria-hidden />
        <div className="min-w-0 flex-1">
          <div className="truncate text-[13px] font-semibold leading-[18px]">{detail(ui, t)}</div>
          <div className="truncate text-[11px] leading-[15px] text-white/65">
            {ui.phase === "stopped" ? ui.recording && t("saving") : [t(`phase.${ui.phase}`), ...aside].join(" · ")}
          </div>
        </div>
        {working && <span className="act-key-hint">{t("stopHint")}</span>}
        {listening && ui.handsFree && <span className="act-key-hint">{t("handsFreeStop")}</span>}
      </div>
    </main>
  );
}
