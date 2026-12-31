import { useState } from "react";
import { useTranslations } from "use-intl";
import { setTalkSettings, type TalkKey } from "../../lib/bridge";
import { useDesktopT } from "../../lib/messages";
import { byPlatform } from "../../lib/platform";
import { TipArt, useReducedMotion } from "../tips/TipArt";
import { POINTER_KEY, defaultHotkeys, hasKey, inlineKeyLabel } from "../tips/tipKeys";
import "../tips/tips.css";
import { BackButton, KeyName, PrimaryButton, SecondaryButton, StepLayout } from "./chrome";
import { LessonLine, LessonNext, LessonStage, ShowScene } from "./Lesson";
import { useTalk, useTalkPractice } from "./talk";

/** Clipy Show, learned by doing it once: hold the key, talk and point, let go,
 *  and see what the AI agent gets. Linux has no key set until the user turns
 *  it on here. */
export function ShowStep({ onBack, onNext }: { onBack: () => void; onNext: () => void }) {
  const t = useDesktopT();
  const rich = useTranslations("desktop.onboarding.show");
  const reducedMotion = useReducedMotion();
  const [talk, readTalk] = useTalk();
  const practice = useTalkPractice("show");
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const platform = talk?.platform ?? byPlatform({ mac: "mac" as const, windows: "windows" as const, linux: "linux" as const });
  const defaultKey: TalkKey = platform === "mac" ? "right_option" : "right_shift";
  const on = talk !== null && hasKey(talk.key);
  const talkKey = on && talk ? talk.key : defaultKey;
  const unsupported = talk !== null && !(talk.supported && talk.showSupported);
  const canTry = on && !unsupported;
  const turnOn = () => {
    setSaving(true);
    setError(null);
    setTalkSettings({ key: defaultKey })
      .then(readTalk)
      .catch((err) => setError(String(err)))
      .finally(() => setSaving(false));
  };
  // The tip card's own drawing, filling the panel at 1.3 times its size.
  const picture = (
    <div className="absolute inset-0">
      <div className="h-[calc(100%/1.3)] w-[calc(100%/1.3)] origin-top-left scale-[1.3] [&>.tip-art]:!h-full [&>.tip-art]:!rounded-none [&>.tip-art]:!shadow-none">
        <TipArt
          tip={{ id: "talkIntro", platform, showKey: talkKey, dictateKey: "off", spaceHandsFree: false }}
          hotkeys={defaultHotkeys(platform)}
          t={t}
          reducedMotion={reducedMotion}
        />
      </div>
    </div>
  );
  const key = () => <KeyName>{inlineKeyLabel(talkKey, platform, t)}</KeyName>;
  const point = () => <KeyName>{inlineKeyLabel(POINTER_KEY, platform, t)}</KeyName>;
  const strong = (chunks: React.ReactNode) => <span className="font-semibold text-ink-text">{chunks}</span>;
  return (
    <StepLayout
      visual={
        canTry ? (
          <LessonStage
            talkKey={talkKey}
            platform={platform}
            practice={practice}
            scene={<ShowScene practice={practice} />}
            fallback={picture}
          />
        ) : (
          picture
        )
      }
      title={t("onboarding.show.title")}
      footer={
        <>
          <BackButton onClick={onBack} />
          {canTry ? (
            <LessonNext practice={practice} onNext={onNext} />
          ) : (
            <PrimaryButton onClick={onNext} autoFocus>
              {t("onboarding.continue")}
            </PrimaryButton>
          )}
        </>
      }
    >
      {unsupported ? (
        <p>{t("onboarding.show.unsupported")}</p>
      ) : talk !== null && !on ? (
        <>
          <p>{rich.rich("body", { key })}</p>
          <div className="mt-3">
            <SecondaryButton onClick={turnOn} disabled={saving}>
              {t("onboarding.show.turnOn")}
            </SecondaryButton>
          </div>
        </>
      ) : (
        <LessonLine
          practice={practice}
          talkKey={talkKey}
          platform={platform}
          hold={
            <>
              <p>{rich.rich("body", { key })}</p>
              <p className="mt-2">{rich.rich("try", { key, b: strong })}</p>
            </>
          }
          say={
            <>
              <p className="text-[15px] text-ink-text">{rich.rich("say", { b: strong })}</p>
              {talk?.key !== "control" && <p className="mt-2">{rich.rich("point", { point })}</p>}
            </>
          }
          done={
            <>
              <p>{t(practice?.pointed ? "onboarding.show.donePointed" : "onboarding.show.done")}</p>
              <p className="mt-2 text-[12px]">{t("onboarding.show.notKept")}</p>
            </>
          }
        />
      )}
      {error && <p className="mt-2 text-[12px] text-flash-600">{error}</p>}
    </StepLayout>
  );
}
