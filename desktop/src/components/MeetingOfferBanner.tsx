import { useEffect, useState } from "react";
import { useTranslations } from "use-intl";
import { answerMeetingOffer, getMeetingOffer, onMeetingOffer, type MeetingOfferDto } from "../lib/bridge";

/**
 * "A Zoom call started. Record it for meeting notes?" at the top of the
 * popover, when call detection noticed a call (`meetings::detect`). Record
 * turns system audio on for the next recording (the call is the computer's
 * audio) and asks the user to start it; Clipy stops it when the call ends.
 * Not now keeps quiet about that app for half an hour.
 */
export function MeetingOfferBanner({ onRecord }: { onRecord: () => void }) {
  const t = useTranslations("desktop.home.meetingOffer");
  const [offer, setOffer] = useState<MeetingOfferDto | null>(null);
  const [accepted, setAccepted] = useState<string | null>(null);

  useEffect(() => {
    let active = true;
    getMeetingOffer()
      .then((next) => active && setOffer(next))
      .catch(() => {});
    const unlisten = onMeetingOffer((next) => {
      setOffer(next);
      if (next) setAccepted(null);
    });
    return () => {
      active = false;
      void unlisten.then((fn) => fn());
    };
  }, []);

  if (accepted) {
    return (
      <div className="flex-shrink-0 px-3.5 pt-2.5">
        <p role="status" className="rounded-2xl bg-sheet-link-soft px-4 py-2.5 text-[13px] leading-snug text-ink-text">
          {t("accepted", { app: accepted })}
        </p>
      </div>
    );
  }
  if (!offer) return null;

  return (
    <div className="flex-shrink-0 px-3.5 pt-2.5">
      <div role="alert" className="flex flex-col gap-2 rounded-2xl border border-sheet-link/30 bg-sheet-link-soft px-4 py-3">
        <p className="text-[13px] font-semibold leading-snug text-ink-text">
          {offer.browser ? t("browser", { app: offer.appName }) : t("call", { app: offer.appName })}
        </p>
        <p className="text-[12px] leading-snug text-ink-secondary">{t("detail")}</p>
        <div className="flex gap-2">
          <button
            type="button"
            onClick={() => {
              setAccepted(offer.appName);
              onRecord();
              void answerMeetingOffer(true).catch(() => {});
            }}
            className="rounded-full bg-sheet-link px-3.5 py-1.5 text-[12px] font-semibold text-white hover:opacity-90"
          >
            {t("record")}
          </button>
          <button
            type="button"
            onClick={() => {
              setOffer(null);
              void answerMeetingOffer(false).catch(() => {});
            }}
            className="rounded-full bg-row px-3.5 py-1.5 text-[12px] font-semibold text-ink-text hover:bg-row-hover"
          >
            {t("notNow")}
          </button>
        </div>
      </div>
    </div>
  );
}
