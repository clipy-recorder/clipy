import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { useFormatter, useTranslations } from "use-intl";
import {
  actAnswer,
  actBack,
  actCardHeight,
  actContinue,
  actDismiss,
  actFinishWithAi,
  actOpenRun,
  actStop,
  actTaskName,
  type ActCard as Card,
} from "../lib/bridge";
import { LOCAL_EDITION } from "../lib/edition";
import { useActUi } from "../lib/useActUi";

const RISKS = ["send", "delete", "pay", "credentials", "install", "system", "close", "run", "unknown_target"] as const;
type Risk = (typeof RISKS)[number];

/** A finished card goes away by itself, unless the pointer is on it. */
const ENDED_STAYS_MS = 14_000;

function errorText(err: unknown): string {
  const text = err instanceof Error ? err.message : String(err);
  return text.replace(/^(Error:\s*)+/, "");
}

/** "Allow" counts only once the question has been up this long, so the second
 *  half of a double click never answers it (`CARD_SETTLES` in `act.rs`). */
const SETTLES_MS = 800;

/** Whole seconds left until `at`, never below zero. */
export function secondsLeft(at: number, now: number): number {
  return Math.max(0, Math.ceil((at - now) / 1000));
}

/**
 * The one window of a run a person can press (`act/overlay.rs`): Allow or
 * Don't allow, Continue or Stop, Guide's Next, and how the run ended.
 *
 * It never decides anything: Rust checks that "Allow" came from the person's
 * own mouse, and answers no by itself when the time is up. What it quotes can
 * come from the screen, so it is drawn as plain text and never as markup.
 */
export default function ActCard() {
  const ui = useActUi();
  const card = ui?.card ?? null;
  const panel = useRef<HTMLDivElement | null>(null);

  // The window is exactly as tall as the card, so no empty part of it takes
  // clicks meant for the app behind.
  useLayoutEffect(() => {
    const element = panel.current;
    if (!element) return;
    const report = () => void actCardHeight(element.getBoundingClientRect().height + 8).catch(() => {});
    report();
    const observer = new ResizeObserver(report);
    observer.observe(element);
    return () => observer.disconnect();
  }, [card === null]);

  if (!ui || !card) return null;
  return (
    <main className="w-full bg-transparent p-1">
      <div ref={panel} className="act-panel act-card" role="dialog" aria-label={ui.task || undefined}>
        {card.kind === "confirm" && <Confirm key={card.id} card={card} />}
        {card.kind === "paused" && <Paused byPerson={card.byPerson} />}
        {card.kind === "step" && <GuideStep key={card.n} card={card} />}
        {card.kind === "ended" && <Ended key={ui.task} card={card} />}
      </div>
    </main>
  );
}

function Action({
  children,
  onClick,
  strong,
  disabled,
}: {
  children: ReactNode;
  onClick: () => void;
  strong?: boolean;
  disabled?: boolean;
}) {
  return (
    <button type="button" onClick={onClick} disabled={disabled} className="act-button" data-strong={strong || undefined}>
      {children}
    </button>
  );
}

function Confirm({ card }: { card: Extract<Card, { kind: "confirm" }> }) {
  const t = useTranslations("desktop.act.confirm");
  const [now, setNow] = useState(() => Date.now());
  const [error, setError] = useState<string | null>(null);
  const [settled, setSettled] = useState(false);
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 250);
    const settle = window.setTimeout(() => setSettled(true), SETTLES_MS);
    return () => {
      window.clearInterval(timer);
      window.clearTimeout(settle);
    };
  }, []);
  const seconds = secondsLeft(card.expiresAtMs, now);
  const share = card.totalMs > 0 ? Math.min(1, Math.max(0, (card.expiresAtMs - now) / card.totalMs)) : 0;
  const risk: Risk | "other" = (RISKS as readonly string[]).includes(card.risk) ? (card.risk as Risk) : "other";
  const answer = (allow: boolean) => {
    setError(null);
    actAnswer(card.id, allow).catch((err) => setError(errorText(err)));
  };
  return (
    <>
      <div className="flex items-baseline justify-between gap-3">
        <h1 className="text-[15px] font-bold leading-5">{t(`title.${risk}`)}</h1>
        {card.place && <span className="max-w-[45%] truncate text-[11px] text-white/60">{t("place", { place: card.place })}</span>}
      </div>
      <p className="act-what">{card.what}</p>
      {card.why && <p className="text-[12px] leading-4 text-white/70">{card.why}</p>}
      {error && <p role="alert" className="text-[12px] leading-4 text-[#ffb199]">{error}</p>}
      <div className="mt-1 flex items-center gap-2">
        <span className="min-w-0 flex-1 text-[11px] leading-4 text-white/60">{t("countdown", { seconds })}</span>
        <Action onClick={() => answer(false)}>{t("deny")}</Action>
        <Action strong disabled={!settled} onClick={() => answer(true)}>{t("allow")}</Action>
      </div>
      <span className="act-countdown" aria-hidden>
        <span style={{ transform: `scaleX(${share})` }} />
      </span>
    </>
  );
}

function Paused({ byPerson }: { byPerson: boolean }) {
  const t = useTranslations("desktop.act.paused");
  return (
    <>
      <h1 className="text-[15px] font-bold leading-5">{t("title")}</h1>
      <p className="text-[12px] leading-4 text-white/70">{byPerson ? t("byYou") : t("asked")}</p>
      <div className="mt-1 flex justify-end gap-2">
        <Action onClick={() => void actStop()}>{t("stop")}</Action>
        <Action strong onClick={() => void actContinue()}>{t("continue")}</Action>
      </div>
    </>
  );
}

function GuideStep({ card: { text, at, of } }: { card: Extract<Card, { kind: "step" }> }) {
  const t = useTranslations("desktop.act.guide");
  return (
    <>
      <span className="text-[11px] font-semibold uppercase tracking-[0.06em] text-white/60">
        {at && of ? t("step", { at, of }) : t("title")}
      </span>
      <p className="text-[15px] font-semibold leading-5">{text}</p>
      <div className="mt-1 flex justify-end gap-2">
        {at && at > 1 && <Action onClick={() => void actBack()}>{t("back")}</Action>}
        <Action onClick={() => void actStop()}>{t("stop")}</Action>
        <Action strong onClick={() => void actContinue()}>{t("next")}</Action>
      </div>
    </>
  );
}

function Ended({ card }: { card: Extract<Card, { kind: "ended" }> }) {
  const t = useTranslations("desktop.act.ended");
  const format = useFormatter();
  const [opening, setOpening] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const over = useRef(false);
  useEffect(() => {
    let timer = 0;
    const wait = () => {
      timer = window.setTimeout(() => {
        if (over.current) wait();
        else void actDismiss();
      }, ENDED_STAYS_MS);
    };
    wait();
    return () => window.clearTimeout(timer);
  }, []);
  const see = (asGuide: boolean) => {
    setOpening(true);
    setError(null);
    actOpenRun(asGuide)
      .catch((err) => setError(errorText(err)))
      .finally(() => setOpening(false));
  };
  const start = (action: () => Promise<void>) => {
    setOpening(true);
    setError(null);
    action()
      .catch((err) => setError(errorText(err)))
      .finally(() => setOpening(false));
  };
  // "Stopped" needs no second line that says so again.
  const summary = card.how === "stopped" ? "" : card.summary || (card.how === "failed" ? t("failedFallback") : "");
  const again = card.againAtMs === null ? null : new Date(card.againAtMs);
  const today = again?.toDateString() === new Date().toDateString();
  // Clipy Local has no Generate tab to make a guide with.
  const guide = card.guide && card.recording && !LOCAL_EDITION;
  return (
    <div className="contents" onMouseEnter={() => (over.current = true)} onMouseLeave={() => (over.current = false)}>
      <h1 className="text-[15px] font-bold leading-5">{card.guide ? t("title.guide") : t(`title.${card.how}`)}</h1>
      {summary && <p className="act-summary">{summary}</p>}
      {again && (
        <p className="text-[12px] leading-4 text-white/70">
          {t("again", { time: format.dateTime(again, today ? { timeStyle: "short" } : { dateStyle: "medium", timeStyle: "short" }) })}
        </p>
      )}
      {card.note && <p className="text-[12px] leading-4 text-white/70">{card.note}</p>}
      {!card.recording && card.steps.length > 0 && (
        <ol className="act-steps">
          {card.steps.map((step) => (
            <li key={step.n}>
              <span className="min-w-0 flex-1 truncate">{step.label}</span>
              <span className="shrink-0 text-white/55">{t(`status.${step.status}`)}</span>
            </li>
          ))}
        </ol>
      )}
      {typeof card.saving === "object" && (
        <p className="text-[11px] leading-4 text-white/60">{t(`cannotSave.${card.saving.cannot}`)}</p>
      )}
      {error && <p role="alert" className="text-[12px] leading-4 text-[#ffb199]">{error}</p>}
      <div className="mt-1 flex flex-wrap items-center justify-end gap-2">
        <span className="min-w-0 flex-1 text-[11px] text-white/60">
          {card.how !== "taught" && card.how !== "notTaught" && t("steps", { count: card.steps.length })}
        </span>
        <Action onClick={() => void actDismiss()}>{t("close")}</Action>
        {guide && (
          <Action onClick={() => see(true)} disabled={opening}>
            {t("saveGuide")}
          </Action>
        )}
        {card.saving === "offer" && (
          <Action onClick={() => start(actTaskName)} disabled={opening}>
            {t("saveToRepeat")}
          </Action>
        )}
        {card.finish && (
          <Action strong onClick={() => start(actFinishWithAi)} disabled={opening}>
            {t("finishWithAi")}
          </Action>
        )}
        {card.recording && (
          <Action strong={!card.finish} onClick={() => see(false)} disabled={opening}>
            {opening ? t("opening") : t("see")}
          </Action>
        )}
      </div>
    </div>
  );
}
