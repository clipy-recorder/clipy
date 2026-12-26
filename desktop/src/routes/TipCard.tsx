import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { useLocale, useTranslations } from "use-intl";
import {
  dismissTip,
  getAppSettings,
  getRecorderShortcuts,
  getTip,
  onTipShow,
  runTipAction,
  setTipHeight,
  setTipsEnabled,
  type TipDto,
} from "../lib/bridge";
import { formatHotkey } from "../lib/hotkey";
import { useDesktopT } from "../lib/messages";
import { Icon } from "../components/recorder/ui";
import { TipArt, useReducedMotion } from "../components/tips/TipArt";
import {
  POINTER_KEY,
  actionLabelKey,
  defaultHotkeys,
  deviceKey,
  escLabel,
  inlineKeyLabel,
  isKnownTip,
  languageName,
  talkKeyFor,
  tipBodyKey,
  tipNoteKey,
  type TipHotkeys,
} from "../components/tips/tipKeys";
import "../components/tips/tips.css";

/**
 * The in-app tip card (`#tip`, `src-tauri/src/tips.rs`): a small card in the
 * bottom-right corner that teaches a feature while it is in use. It never
 * takes focus and is excluded from capture. Rust shows it with a `TipDto`
 * and sizes the window to the height this page reports.
 */
export default function TipCard() {
  const t = useDesktopT();
  const rich = useTranslations("desktop.tips");
  const locale = useLocale();
  const reducedMotion = useReducedMotion();
  const [tip, setTip] = useState<TipDto | null>(null);
  // The user's own stop, pause and clipboard keys; null until read.
  const [hotkeys, setHotkeys] = useState<TipHotkeys | null>(null);
  const [busy, setBusy] = useState(false);
  const boxRef = useRef<HTMLDivElement>(null);
  const reportedRef = useRef<{ seq: number; height: number } | null>(null);

  useEffect(() => {
    let active = true;
    let receivedLiveTip = false;
    let unlisten: (() => void) | undefined;
    // A reused window gets the event; a new one reads the current tip once
    // its page has loaded.
    void onTipShow((next) => {
      if (!active) return;
      receivedLiveTip = true;
      setTip(next);
      setBusy(false);
    }).then((fn) => {
      if (active) unlisten = fn;
      else fn();
    });
    getTip()
      .then((current) => {
        // A reply to the initial read can arrive after a newer live event.
        if (active && !receivedLiveTip && current) setTip(current);
      })
      .catch(() => {});
    return () => {
      active = false;
      unlisten?.();
    };
  }, []);

  // Read the real shortcuts each time a tip that names them shows, so a key
  // changed in Settings since the last tip is right.
  const needsHotkeys = tip?.id === "recordStart" || tip?.id === "clipboardHistory";
  useEffect(() => {
    if (!tip || !needsHotkeys) return;
    let active = true;
    const fallback = defaultHotkeys(tip.platform);
    Promise.allSettled([getAppSettings(), getRecorderShortcuts()]).then(([app, rows]) => {
      if (!active) return;
      const list = rows.status === "fulfilled" ? rows.value : null;
      const row = (action: string) => list?.find((r) => r.action === action);
      setHotkeys({
        stop: app.status === "fulfilled" && app.value.hotkey ? app.value.hotkey : fallback.stop,
        pause: row("pause") ? row("pause")!.hotkey : fallback.pause,
        clipboard: row("clipboard_history") ? row("clipboard_history")!.hotkey : fallback.clipboard,
      });
    });
    return () => {
      active = false;
    };
  }, [tip?.seq, needsHotkeys]);

  // Tell Rust the card's height whenever it changes, so the window fits it.
  useLayoutEffect(() => {
    const el = boxRef.current;
    if (!tip || !el) return;
    const seq = tip.seq;
    const report = () => {
      // offsetHeight ignores the entrance animation's scale.
      const height = Math.ceil(el.offsetHeight);
      if (height <= 0) return;
      const last = reportedRef.current;
      if (last && last.seq === seq && last.height === height) return;
      reportedRef.current = { seq, height };
      void setTipHeight(seq, height).catch(() => {});
    };
    report();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(report);
    observer.observe(el);
    return () => observer.disconnect();
  }, [tip?.seq]);

  // An id this build has no words for: hide the card rather than show a blank one.
  useEffect(() => {
    if (tip && !isKnownTip(tip.id)) void dismissTip(tip.seq).catch(() => {});
  }, [tip]);

  if (!tip || !isKnownTip(tip.id)) return <main className="h-full w-full bg-transparent" />;

  const keys: TipHotkeys = hotkeys ?? defaultHotkeys(tip.platform);
  const bodyKey = tipBodyKey(tip, keys);
  const noteKey = tipNoteKey(tip, bodyKey);
  const actionKey = actionLabelKey(tip.action);
  const kbd = (label: string) => () => <Kbd>{label}</Kbd>;
  const values = {
    key: kbd(inlineKeyLabel(talkKeyFor(tip), tip.platform, t)),
    dictate: kbd(inlineKeyLabel(tip.dictateKey, tip.platform, t)),
    doKey: kbd(inlineKeyLabel(tip.doKey, tip.platform, t)),
    point: kbd(inlineKeyLabel(POINTER_KEY, tip.platform, t)),
    esc: kbd(escLabel(tip.platform, t)),
    space: kbd(t("tips.keyNames.space")),
    shortcut: kbd(formatHotkey(keys.clipboard, tip.platform)),
    stop: kbd(formatHotkey(keys.stop, tip.platform)),
    pause: kbd(formatHotkey(keys.pause, tip.platform)),
    device: t(deviceKey(tip.platform)),
    language: languageName(tip.language, locale),
    size: tip.sizeMb ?? 0,
  };

  const gotIt = () => {
    setBusy(true);
    void dismissTip(tip.seq).catch(() => setBusy(false));
  };
  const runAction = () => {
    setBusy(true);
    void runTipAction(tip.seq).catch(() => setBusy(false));
  };
  const turnOff = () => {
    setBusy(true);
    void setTipsEnabled(false)
      .catch(() => {})
      .finally(() => void dismissTip(tip.seq).catch(() => setBusy(false)));
  };

  // Body keys are picked at run time (`tipBodyKey`), so the typed key list
  // cannot check them; the tests check every variant exists.
  const richText = rich.rich as unknown as (key: string, values: Record<string, unknown>) => ReactNode;
  const title = t(`tips.${tip.id}.title`);

  return (
    <main className="tip-root h-full w-full bg-transparent">
      <div ref={boxRef} className="w-full p-2">
        <section
          key={tip.seq}
          aria-label={title}
          className={`relative flex w-full flex-col overflow-hidden rounded-[18px] bg-surface text-ink-text ${
            reducedMotion ? "" : "tip-card-enter"
          }`}
          style={{
            boxShadow:
              "0 0 0 1px rgba(10,13,22,0.08), 0 18px 40px -14px rgba(10,13,22,0.45), 0 4px 12px -4px rgba(10,13,22,0.18)",
          }}
        >
          <div aria-hidden className="h-1 w-full flex-shrink-0 bg-gradient-flash" />
          <div className="px-3.5 pt-3">
            <div className="mb-2.5 flex items-center gap-2">
              <span className="flex h-5 w-5 items-center justify-center rounded-full bg-flash-50 text-flash-500">
                <Icon name="bulb" size={13} />
              </span>
              <span className="text-[11px] font-bold uppercase tracking-[0.07em] text-flash-600">
                {/* Tips come one at a time, each when it is useful (tips.rs),
                    so the card shows no "Tip 3 of 9" or progress bar: those
                    read as a deck with Next and Previous that does not exist. */}
                {tip.preview ? t("tips.preview") : t("tips.eyebrow")}
              </span>
            </div>
            <TipArt tip={tip} hotkeys={keys} t={t} reducedMotion={reducedMotion} />
            <div className={reducedMotion ? "" : "tip-rise"}>
              <h1 className="mt-3 text-[15.5px] font-bold leading-tight">{title}</h1>
              <p className="mt-1 text-[13px] leading-snug text-ink-text/85">{richText(bodyKey, values)}</p>
              <p className="mt-1 text-[12.5px] leading-snug text-ink-secondary">{richText(noteKey, values)}</p>
            </div>
          </div>
          <div className="mt-1 flex items-center gap-2 px-3.5 pb-3 pt-2.5">
            <button
              type="button"
              onClick={turnOff}
              disabled={busy}
              className="mr-auto rounded-md px-1 py-1 text-[12px] font-medium text-ink-muted underline-offset-2 transition-colors hover:text-ink-text hover:underline disabled:opacity-60"
            >
              {t("tips.turnOff")}
            </button>
            {actionKey && (
              <button
                type="button"
                onClick={gotIt}
                disabled={busy}
                className="flex h-8 shrink-0 items-center rounded-xl border border-strong bg-surface px-3 text-[13px] font-semibold text-ink-text transition-colors hover:border-flash-400/60 hover:text-flash-600 disabled:opacity-60"
              >
                {t("tips.gotIt")}
              </button>
            )}
            <button
              type="button"
              onClick={actionKey ? runAction : gotIt}
              disabled={busy}
              className="flex h-8 shrink-0 items-center gap-1.5 rounded-xl bg-flash-500 px-3.5 text-[13px] font-semibold text-white transition-colors hover:bg-flash-600 disabled:opacity-60"
            >
              {actionKey ? t(actionKey) : t("tips.gotIt")}
            </button>
          </div>
        </section>
      </div>
    </main>
  );
}

function Kbd({ children }: { children: ReactNode }) {
  return (
    <kbd className="mx-0.5 inline-block whitespace-nowrap rounded-md border border-ink-text/10 bg-canvas px-1.5 py-px font-sans text-[12px] font-semibold leading-[18px] text-ink-text shadow-[0_1px_0_rgba(10,13,22,0.08)]">
      {children}
    </kbd>
  );
}

