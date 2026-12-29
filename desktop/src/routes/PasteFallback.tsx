import { useEffect, useState } from "react";
import { useTranslations } from "use-intl";
import {
  closePasteFallback,
  copyPasteFallback,
  getPasteFallback,
  onPasteFallbackShow,
  type PasteFallbackDto,
} from "../lib/bridge";
import { Icon } from "../components/recorder/ui";
import { useDesktopT } from "../lib/messages";
import { isLinux, usesCtrlShortcuts } from "../lib/platform";

/**
 * The corner pop-up shown when a Talk take's paste may not have landed
 * (`paste_fallback.rs`): the words, a Copy button and a close button. It
 * never takes focus, and Rust hides it 8 s after it appears unless the
 * pointer is moving over it. Rust sizes the window to the words (`height`).
 */
export default function PasteFallback() {
  const t = useDesktopT();
  const rich = useTranslations("desktop.pasteFallback");
  const [fallback, setFallback] = useState<PasteFallbackDto | null>(null);
  const [copied, setCopied] = useState(false);
  // Bumped on each showing, so the card animates in again when reused.
  const [shown, setShown] = useState(0);

  useEffect(() => {
    let active = true;
    let receivedLiveFallback = false;
    let unlisten: (() => void) | undefined;
    // A window reused for the next take gets the event; a new one reads the
    // current text once its page has loaded.
    void onPasteFallbackShow((next) => {
      if (!active) return;
      receivedLiveFallback = true;
      setFallback(next);
      setCopied(false);
      setShown((n) => n + 1);
    }).then((fn) => {
      if (active) unlisten = fn;
      else fn();
    });
    getPasteFallback()
      .then((current) => {
        // A reply to the initial read can arrive after a newer live event.
        if (active && !receivedLiveFallback && current) setFallback(current);
      })
      .catch(() => {});
    return () => {
      active = false;
      unlisten?.();
    };
  }, []);

  if (!fallback) return <main className="h-full w-full bg-transparent" />;

  const copy = () => {
    setCopied(true);
    // Rust closes the pop-up; the tick shows for the moment before it does.
    window.setTimeout(() => {
      copyPasteFallback().catch(() => setCopied(false));
    }, 350);
  };

  const pasteKey = usesCtrlShortcuts ? "Ctrl+V" : "⌘V";

  return (
    <main className="flex h-full w-full bg-transparent p-2">
      <div
        key={shown}
        role="dialog"
        aria-label={t(`pasteFallback.title.${fallback.kind}`)}
        className="relative flex min-h-0 w-full animate-fade-up flex-col overflow-hidden rounded-[18px] bg-surface text-ink-text"
        style={{
          boxShadow:
            "0 0 0 1px rgba(10,13,22,0.08), 0 18px 40px -14px rgba(10,13,22,0.45), 0 4px 12px -4px rgba(10,13,22,0.18)",
        }}
      >
        <div aria-hidden className="h-1 w-full flex-shrink-0 bg-gradient-flash" />
        <div className="flex flex-shrink-0 items-start gap-3 px-4 pt-3.5">
          <span className="flex h-9 w-9 shrink-0 items-center justify-center rounded-full bg-flash-50 text-flash-500">
            <Icon name="mic" size={19} />
          </span>
          <div className="min-w-0 flex-1 pt-px">
            <p className="text-[15.5px] font-bold leading-tight">{t(`pasteFallback.title.${fallback.kind}`)}</p>
            <p className="mt-1 text-[13px] leading-snug text-ink-secondary">
              {t(
                // Linux has no Accessibility switch; it cannot paste on Wayland.
                isLinux && fallback.reason === "noAccessibility"
                  ? "pasteFallback.reasons.noAccessibilityLinux"
                  : `pasteFallback.reasons.${fallback.reason}`,
              )}
            </p>
          </div>
          <button
            type="button"
            onClick={() => void closePasteFallback().catch(() => {})}
            aria-label={t("pasteFallback.close")}
            title={t("pasteFallback.close")}
            className="-mr-1.5 -mt-1 flex h-8 w-8 shrink-0 items-center justify-center rounded-full text-ink-secondary transition-colors hover:bg-row hover:text-ink-text"
          >
            <Icon name="close" size={17} />
          </button>
        </div>
        <div className="clipy-scroll mx-4 mt-3 min-h-0 flex-1 overflow-y-auto rounded-xl border border-ink-text/[0.07] bg-canvas px-3.5 py-2.5">
          <p className="select-text whitespace-pre-wrap text-[15px] leading-[22px] text-ink-text [overflow-wrap:anywhere]">
            {fallback.text}
          </p>
        </div>
        <div className="flex flex-shrink-0 items-center gap-3 px-4 py-3">
          <p className="min-w-0 flex-1 text-[12.5px] leading-snug text-ink-muted">
            {rich.rich("hint", {
              key: () => (
                <kbd className="mx-0.5 rounded-md border border-ink-text/10 bg-canvas px-1.5 py-px font-sans text-[12px] font-semibold text-ink-secondary">
                  {pasteKey}
                </kbd>
              ),
            })}
          </p>
          <button
            type="button"
            onClick={copy}
            className={`flex h-9 shrink-0 items-center gap-1.5 rounded-xl px-4 text-[14px] font-semibold text-white transition-colors ${
              copied ? "bg-status-ok" : "bg-flash-500 hover:bg-flash-600"
            }`}
          >
            <Icon name={copied ? "check" : "copy"} size={16} />
            {copied ? t("pasteFallback.copied") : t("pasteFallback.copy")}
          </button>
        </div>
      </div>
    </main>
  );
}
