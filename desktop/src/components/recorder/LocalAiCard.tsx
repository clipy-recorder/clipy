import { useEffect, useId, useRef } from "react";
import { useTranslations } from "use-intl";
import { LOCAL_EDITION } from "../../lib/edition";
import { deviceName } from "../../lib/platform";
import { Icon, type IconName } from "./ui";

/**
 * What Local AI does, in a few lines over the recorder, with the full guide
 * one press away. The info button used to open the website at once, which
 * took people out of the recorder to answer a small question.
 */
export function LocalAiCard({ open, onClose, onKnowMore }: { open: boolean; onClose: () => void; onKnowMore: () => void }) {
  const t = useTranslations("desktop.home.localInfo");
  const ref = useRef<HTMLDivElement | null>(null);
  const id = useId();
  // Read by the listeners, so a new handler from the recorder (it renders on
  // every mic reading) does not re-attach them.
  const close = useRef(onClose);
  close.current = onClose;

  useEffect(() => {
    if (!open) return;
    const opener = document.activeElement;
    ref.current?.focus();
    const onDoc = (event: MouseEvent) => {
      if (!ref.current?.contains(event.target as Node)) close.current();
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") close.current();
    };
    // Deferred so the click that opened the card does not close it.
    const timer = window.setTimeout(() => {
      document.addEventListener("mousedown", onDoc);
      document.addEventListener("keydown", onKey);
    }, 0);
    return () => {
      window.clearTimeout(timer);
      document.removeEventListener("mousedown", onDoc);
      document.removeEventListener("keydown", onKey);
      // Back to the info button, unless a press moved focus somewhere else.
      if (opener instanceof HTMLElement && (document.activeElement === document.body || document.activeElement === null)) opener.focus();
    };
  }, [open]);

  if (!open) return null;

  const points: Array<{ icon: IconName; text: string }> = [
    { icon: "laptop", text: t("stays", { device: deviceName }) },
    { icon: "waveform", text: LOCAL_EDITION ? t("nothingSent") : t("sent") },
    { icon: "copy", text: t("agent") },
    ...(LOCAL_EDITION ? [] : [{ icon: "link" as const, text: t("share") }]),
  ];
  return (
    <div
      ref={ref}
      role="dialog"
      aria-labelledby={`${id}-title`}
      tabIndex={-1}
      className="absolute left-4 right-4 top-full z-50 rounded-2xl border border-subtle bg-surface p-4 shadow-pop outline-none animate-pop-in"
    >
      <div className="flex items-center gap-2">
        <h2 id={`${id}-title`} className="min-w-0 flex-1 text-[16px] font-bold text-ink-text">{t("title")}</h2>
        <button
          type="button"
          onClick={onClose}
          aria-label={t("close")}
          className="-mr-1.5 -mt-1.5 flex h-8 w-8 shrink-0 items-center justify-center rounded-full text-ink-secondary hover:bg-row hover:text-ink-text"
        >
          <Icon name="close" size={16} />
        </button>
      </div>
      <ul className="mt-1.5 flex flex-col gap-2">
        {points.map((point) => (
          <li key={point.icon} className="flex items-start gap-2.5 text-[13px] leading-snug text-ink-text">
            <Icon name={point.icon} size={16} className="mt-px shrink-0 text-flash-500" />
            <span>{point.text}</span>
          </li>
        ))}
      </ul>
      <button
        type="button"
        onClick={() => {
          onClose();
          onKnowMore();
        }}
        className="mt-3 inline-flex items-center gap-1.5 text-[13px] font-semibold text-sheet-link hover:underline"
      >
        {t("knowMore")}
        <Icon name="external" size={14} />
      </button>
    </div>
  );
}
