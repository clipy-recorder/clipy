import { useCallback, useEffect, useState, type ReactNode } from "react";
import { useTranslations } from "use-intl";
import {
  downloadTranscriptionModel,
  getTranscriptionDictionary,
  getTranscriptionSettings,
  onTranscriptionModelProgress,
  openPrivacySettings,
  setTranscriptionDictionaryLearning,
  type TranscriptionModelDto,
} from "../../lib/bridge";
import { useDesktopT } from "../../lib/messages";
import { isMacOS } from "../../lib/platform";
import { Switch } from "../recorder/ui";
import { hasKey, inlineKeyLabel } from "../tips/tipKeys";
import "../tips/tips.css";
import { BackButton, KeyName, PrimaryButton, SecondaryButton, StepLayout } from "./chrome";
import { LessonLine, LessonNext, LessonStage, TalkScene } from "./Lesson";
import { useTalk, useTalkPractice } from "./talk";

/** Clipy Talk, learned by doing it once, and that Clipy learns the words you
 *  fix. The switch is "Learn from my edits", on unless turned off here or in
 *  Settings. Optional: never blocks setup. */
export function DictationStep({ onBack, onNext }: { onBack: () => void; onNext: () => void }) {
  const t = useDesktopT();
  const rich = useTranslations("desktop.onboarding.dictation");
  const [talk] = useTalk();
  const practice = useTalkPractice("dictate");
  const [learning, setLearning] = useState<boolean | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    getTranscriptionDictionary()
      .then((dictionary) => setLearning(dictionary.learnFromEdits))
      .catch(() => {});
  }, []);
  const toggle = (enabled: boolean) => {
    setSaving(true);
    setError(null);
    setTranscriptionDictionaryLearning(enabled)
      .then((dictionary) => setLearning(dictionary.learnFromEdits))
      .catch((err) => setError(String(err)))
      .finally(() => setSaving(false));
  };
  const canTry = talk !== null && talk.supported && hasKey(talk.dictateKey);
  // macOS answers Fn too, unless it is told not to.
  const fnClash = talk?.platform === "mac" && talk.dictateKey === "fn" && talk.fnUsage !== "nothing";
  const key = () => <KeyName>{talk ? inlineKeyLabel(talk.dictateKey, talk.platform, t) : ""}</KeyName>;
  const strong = (chunks: ReactNode) => <span className="font-semibold text-ink-text">{chunks}</span>;
  return (
    <StepLayout
      visualClass="h-[176px]"
      visual={
        canTry && (
          <LessonStage
            talkKey={talk.dictateKey}
            platform={talk.platform}
            practice={practice}
            scene={<TalkScene practice={practice} />}
            fallback={<div className="setup-stage setup-scene"><TalkScene practice={null} /></div>}
          />
        )
      }
      eyebrow={canTry ? undefined : t("onboarding.dictation.eyebrow")}
      title={t("onboarding.dictation.title")}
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
      {canTry ? (
        <LessonLine
          practice={practice}
          talkKey={talk.dictateKey}
          platform={talk.platform}
          hold={<p>{rich.rich("hold", { key })}</p>}
          say={<p className="text-[15px] text-ink-text">{rich.rich("say", { b: strong })}</p>}
          done={<p>{t(isMacOS && learning ? "onboarding.dictation.learnBody" : "onboarding.dictation.done")}</p>}
        />
      ) : (
        talk?.dictateKey === "off" && <p>{t("onboarding.dictation.keyOff")}</p>
      )}
      {fnClash && (
        <div className="mt-2 rounded-xl border border-subtle bg-surface px-3 py-2.5">
          <p className="text-[12px] leading-snug text-ink-secondary">{t("onboarding.dictation.fnClash")}</p>
          <div className="mt-2">
            <SecondaryButton onClick={() => void openPrivacySettings("keyboard").catch((err) => setError(String(err)))}>
              {t("settings.talk.openKeyboard")}
            </SecondaryButton>
          </div>
        </div>
      )}
      {/* Windows: Dictate needs the downloaded model, and Learn from my
          edits reads the field through macOS Accessibility only. */}
      {!isMacOS && <WindowsModelDownload />}
      {isMacOS && learning !== null && (
        <div className="mt-3 flex items-start gap-3 rounded-xl border border-subtle bg-surface px-3 py-2.5">
          <div className="min-w-0 flex-1">
            <div className="text-[13px] font-medium text-ink-text">
              {t("settings.transcription.dictionary.learnTitle")}
            </div>
            <div className="text-[12px] leading-snug text-ink-secondary">{t("onboarding.dictation.learnHint")}</div>
          </div>
          <Switch
            checked={learning}
            onChange={toggle}
            disabled={saving}
            label={t("settings.transcription.dictionary.learnTitle")}
          />
        </div>
      )}
      {error && <p className="mt-2 text-[12px] text-flash-600">{error}</p>}
    </StepLayout>
  );
}

/** Windows onboarding: Dictate turns words into text with a model on this
 *  PC, so offer the recommended one right here. It also downloads by itself
 *  about 90 s after setup (`model_auto_download`); this button only starts
 *  it sooner. */
function WindowsModelDownload() {
  const t = useDesktopT();
  const [model, setModel] = useState<TranscriptionModelDto | null>(null);
  const [fraction, setFraction] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);
  const refresh = useCallback(() => {
    getTranscriptionSettings()
      .then((settings) => setModel(settings.models.find((m) => m.recommended) ?? null))
      .catch(() => setModel(null));
  }, []);
  useEffect(refresh, [refresh]);
  useEffect(() => {
    const unlisten = onTranscriptionModelProgress((event) => {
      if (event.state === "downloading") setFraction(event.fraction);
      else {
        setFraction(null);
        refresh();
      }
    });
    return () => {
      void unlisten.then((stop) => stop());
    };
  }, [refresh]);
  if (!model) return null;
  const start = () => {
    setError(null);
    setFraction(0);
    downloadTranscriptionModel(model.id)
      .catch((err) => {
        const message = String(err);
        if (!message.includes("cancelled")) setError(message);
      })
      .finally(() => {
        setFraction(null);
        refresh();
      });
  };
  const size = `${Math.round(model.sizeBytes / 1_000_000)} MB`;
  return (
    <div className="mt-3 rounded-xl border border-subtle bg-surface px-3 py-2.5">
      <p className="text-[13px] text-ink-text">{t("onboarding.dictation.modelWindows")}</p>
      <div className="mt-2 flex items-center gap-3">
        <span className="min-w-0 flex-1 text-[12px] text-ink-secondary">
          {model.installed
            ? t("settings.transcription.model.installed", { size })
            : fraction !== null
              ? t("settings.transcription.model.downloading", { percent: Math.round(fraction * 100) })
              : `${model.label} · ${t("settings.transcription.model.size", { size })}`}
        </span>
        {!model.installed && fraction === null && (
          <button
            type="button"
            onClick={start}
            className="text-[13px] font-medium text-sheet-link hover:underline"
          >
            {t("settings.transcription.model.download")}
          </button>
        )}
      </div>
      {error && <p className="mt-1 text-[12px] text-flash-600">{error}</p>}
    </div>
  );
}
