import { useCallback, useEffect, useState } from "react";
import { useTranslations } from "use-intl";
import { getTalkSettings, previewTip, type TalkSettingsDto } from "../lib/bridge";
import { LOCAL_EDITION } from "../lib/edition";
import { useDesktopT } from "../lib/messages";
import { Icon } from "./recorder/ui";
import { hasKey, inlineKeyLabel } from "./tips/tipKeys";

const DISMISSED_KEY = "clipy:show-intro-dismissed";

function readDismissed(): boolean {
  try {
    return localStorage.getItem(DISMISSED_KEY) === "1";
  } catch {
    return false;
  }
}

/**
 * Whether to introduce Show (hold a key, talk, point: the AI agent gets the
 * words and the screen): until the first Show take is pasted, or the card is
 * dismissed. Read again each time the popover comes forward, so the card is
 * gone after that first take.
 */
export function useShowIntro(): { talk: TalkSettingsDto | null; dismiss: () => void } {
  const [talk, setTalk] = useState<TalkSettingsDto | null>(null);
  const [dismissed, setDismissed] = useState(readDismissed);

  useEffect(() => {
    if (LOCAL_EDITION || dismissed) return;
    let active = true;
    const read = () =>
      void getTalkSettings()
        .then((next) => active && setTalk(next))
        .catch(() => {});
    read();
    window.addEventListener("focus", read);
    return () => {
      active = false;
      window.removeEventListener("focus", read);
    };
  }, [dismissed]);

  const dismiss = useCallback(() => {
    setDismissed(true);
    try {
      localStorage.setItem(DISMISSED_KEY, "1");
    } catch {
      // Storage full or blocked: the card just shows again next time.
    }
  }, []);

  const wanted = !dismissed && talk?.supported === true && talk.showSupported && talk.showUsed === false;
  return { talk: wanted ? talk : null, dismiss };
}

/** One compact row above the bottom strip, where the upgrade banner sits once Show has been tried. */
export function ShowIntroCard({
  talk,
  onDismiss,
  onPickKey,
  onError,
}: {
  talk: TalkSettingsDto;
  onDismiss: () => void;
  /** Opens Settings, Shortcuts, when no Show key is set. */
  onPickKey: () => void;
  onError: (message: string) => void;
}) {
  const t = useTranslations("desktop.home.showIntro");
  const desktopT = useDesktopT();
  const ready = hasKey(talk.key);
  return (
    <div className="relative z-10 mx-4 mb-2 flex flex-shrink-0 items-center gap-3 rounded-2xl bg-flash-500/10 py-2.5 pl-3.5 pr-2">
      <span className="min-w-0 flex-1">
        <span className="block truncate text-[14px] font-semibold leading-tight text-ink-text">{t("title")}</span>
        <span className="mt-0.5 block text-[11.5px] leading-tight text-ink-secondary">
          {ready ? t("hold", { key: inlineKeyLabel(talk.key, talk.platform, desktopT) }) : t("noKey")}
        </span>
      </span>
      <button
        type="button"
        onClick={() => (ready ? void previewTip("talkIntro").catch((err) => onError(String(err))) : onPickKey())}
        className="shrink-0 rounded-full bg-gradient-flash px-3 py-1.5 text-[12px] font-semibold text-white"
      >
        {ready ? t("seeHow") : t("pickKey")}
      </button>
      <button
        type="button"
        aria-label={t("notNow")}
        title={t("notNow")}
        onClick={onDismiss}
        className="flex h-7 w-7 shrink-0 items-center justify-center rounded-full text-ink-secondary hover:bg-row-hover"
      >
        <Icon name="close" size={14} />
      </button>
    </div>
  );
}
