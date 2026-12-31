import type { ReactNode } from "react";
import { useTranslations } from "use-intl";
import type { TalkPracticeDto } from "../../lib/bridge";
import { useDesktopT } from "../../lib/messages";
import { ClipyMark } from "../ClipyWordmark";
import { inlineKeyLabel, type TipPlatform } from "../tips/tipKeys";
import { KeyboardArt, drawnKeys } from "./KeyboardArt";
import { CheckIcon, KeyName, PrimaryButton, SecondaryButton } from "./chrome";
import { useHeld } from "./talk";
import "./setup.css";

/** Where a practice take stands, with nothing pressed yet as "ready". */
type Phase = "ready" | TalkPracticeDto["state"];

export const phaseOf = (practice: TalkPracticeDto | null): Phase => practice?.state ?? "ready";

/** The lesson worked: words came back. */
export const learned = (practice: TalkPracticeDto | null) => practice?.state === "done" && practice.words !== null;

/**
 * The picture of a hands-on step: the keyboard with the key to hold, and once
 * it is held, the scene to talk about. The take is real; the scene is not.
 */
export function LessonStage({
  talkKey,
  platform,
  practice,
  scene,
  fallback,
}: {
  talkKey: string;
  platform: TipPlatform;
  practice: TalkPracticeDto | null;
  scene: ReactNode;
  /** For a key this keyboard does not have. */
  fallback: ReactNode;
}) {
  const keys = drawnKeys(talkKey, platform);
  const held = useHeld(keys ?? []);
  const phase = phaseOf(practice);
  if (phase === "listening" || phase === "working" || learned(practice)) {
    return <div className="setup-stage setup-scene">{scene}</div>;
  }
  if (!keys) return <>{fallback}</>;
  return (
    <div className="setup-stage">
      <KeyboardArt platform={platform} keys={keys} pressed={held} />
    </div>
  );
}

/** The line under a hands-on step's title: what to do now, or what happened. */
export function LessonLine({
  practice,
  talkKey,
  platform,
  hold,
  say,
  done,
}: {
  practice: TalkPracticeDto | null;
  talkKey: string;
  platform: TipPlatform;
  hold: ReactNode;
  say: ReactNode;
  done: ReactNode;
}) {
  const t = useDesktopT();
  const rich = useTranslations("desktop.onboarding.practice");
  const phase = phaseOf(practice);
  const key = () => <KeyName>{inlineKeyLabel(talkKey, platform, t)}</KeyName>;
  switch (phase) {
    case "listening":
      return <div role="status">{say}</div>;
    case "working":
      return <p role="status">{rich("working")}</p>;
    case "done":
      return <div role="status">{learned(practice) ? done : <p>{rich.rich("noWords", { key })}</p>}</div>;
    case "failed":
      return (
        <>
          <p role="alert" className="text-flash-600">
            {rich("failed", { reason: practice?.reason ?? "" })}
          </p>
          <div className="mt-2">{hold}</div>
        </>
      );
    case "idle":
      return <p role="status">{rich.rich("tooShort", { key })}</p>;
    default:
      return <>{hold}</>;
  }
}

/** Skip until the lesson has worked, then Continue. */
export function LessonNext({ practice, onNext }: { practice: TalkPracticeDto | null; onNext: () => void }) {
  const t = useDesktopT();
  if (learned(practice)) {
    return (
      <PrimaryButton onClick={onNext} autoFocus>
        {t("onboarding.continue")}
      </PrimaryButton>
    );
  }
  return (
    <span className="ml-auto">
      <SecondaryButton onClick={onNext}>{t("onboarding.practice.skip")}</SecondaryButton>
    </span>
  );
}

function Listening({ working }: { working: boolean }) {
  const t = useDesktopT();
  return (
    <span className="tip-pill">
      {working ? <span className="onb-spinner" aria-hidden="true" /> : <span className="tip-dot" />}
      {!working && (
        <span className="tip-wave" aria-hidden="true">
          {[0, 1, 2, 3, 4].map((bar) => (
            <span key={bar} />
          ))}
        </span>
      )}
      <span>{t(working ? "onboarding.practice.workingShort" : "tips.art.listening")}</span>
    </span>
  );
}

/** Clipy Show's scene: a page with a button to talk about, and the agent's
 *  chat, which gets the real words and does what they were meant to ask. */
export function ShowScene({ practice }: { practice: TalkPracticeDto | null }) {
  const t = useDesktopT();
  const words = learned(practice) ? practice?.words : null;
  return (
    <>
      <div className="setup-page">
        <div className="setup-page-bar">
          <span />
          <span />
          <span />
        </div>
        <span className="setup-line w-2/3" />
        <span className="setup-line w-1/2" />
        <span className={`setup-target${words ? " is-blue" : ""}`}>{t("onboarding.show.sceneButton")}</span>
      </div>
      <div className="setup-chat">
        <p className="setup-chat-title">{t("onboarding.show.sceneAgent")}</p>
        {words ? (
          <>
            <div className="setup-bubble">
              <span className="setup-words">{words}</span>
              <span className="tip-file">recording.arec</span>
            </div>
            <p className="setup-reply">
              <CheckIcon size={12} />
              {t("onboarding.show.sceneReply")}
            </p>
          </>
        ) : (
          <Listening working={practice?.state === "working"} />
        )}
      </div>
    </>
  );
}

/** Clipy Talk's scene: a message being written, by voice. */
export function TalkScene({ practice }: { practice: TalkPracticeDto | null }) {
  const t = useDesktopT();
  const words = learned(practice) ? practice?.words : null;
  return (
    <div className="setup-message">
      <p className="setup-chat-title">
        <ClipyMark size={13} />
        {t("onboarding.dictation.sceneMessage")}
      </p>
      {words ? <p className="setup-words">{words}</p> : <Listening working={practice?.state === "working"} />}
    </div>
  );
}
