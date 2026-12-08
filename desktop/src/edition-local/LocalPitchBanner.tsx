import { useEffect, useState } from "react";
import { open } from "@tauri-apps/plugin-shell";
import { useLocale, useTranslations } from "use-intl";
import { Icon } from "../components/recorder/ui";
import { dismissLocalPitch, fetchLocalPitch, pickLocalPitch, type LocalPitchCard } from "./localPitch";

/**
 * Clipy Local's pitch for the hosted Clipy (share links, the trial, offers),
 * one compact row above the bottom strip so Start recording stays in view.
 * What it says comes from clipy.online, so the offer can change without an
 * app release; nothing shows offline.
 */
export function LocalPitchBanner() {
  const t = useTranslations("desktop.home.localPitch");
  const locale = useLocale();
  const [card, setCard] = useState<LocalPitchCard | null>(null);

  useEffect(() => {
    const controller = new AbortController();
    void fetchLocalPitch(locale, controller.signal).then((cards) => {
      if (!controller.signal.aborted) setCard(pickLocalPitch(cards));
    });
    return () => controller.abort();
  }, [locale]);

  if (!card) return null;

  return (
    <div
      className="relative z-10 mx-4 mb-2 flex flex-shrink-0 items-center gap-3 rounded-2xl bg-flash-500/10 py-2.5 pl-3.5 pr-2"
      title={card.body}
    >
      <span className="min-w-0 flex-1">
        <span className="block truncate text-[14px] font-semibold leading-tight text-ink-text">{card.title}</span>
        {card.note && <span className="block truncate text-[11.5px] leading-tight text-ink-secondary">{card.note}</span>}
      </span>
      <button
        type="button"
        onClick={() => void open(card.url).catch(() => {})}
        className="shrink-0 rounded-full bg-gradient-flash px-3 py-1.5 text-[12px] font-semibold text-white"
      >
        {card.cta}
      </button>
      <button
        type="button"
        aria-label={t("notNow")}
        title={t("notNow")}
        onClick={() => {
          dismissLocalPitch(card.id);
          setCard(null);
        }}
        className="flex h-7 w-7 shrink-0 items-center justify-center rounded-full text-ink-secondary hover:bg-row-hover"
      >
        <Icon name="close" size={14} />
      </button>
    </div>
  );
}
