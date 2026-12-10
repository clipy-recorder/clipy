import { useState } from "react";
import { useTranslations } from "use-intl";

import { deviceName } from "../../lib/platform";
import { DictationLanguage } from "./DictationLanguage";
import { DictationStyle } from "./DictationStyle";
import { TranscribeWith, type Where } from "./TranscribeWith";
import { TranscriptCleanup } from "./TranscriptCleanup";
import { TranscriptionDictionary } from "./TranscriptionDictionary";
import { TranscriptionSettings } from "./TranscriptionSettings";
import { SectionTitle } from "./ui";

/**
 * Settings, Transcription: one "Transcribe with" choice for Dictate, Show
 * and recordings, then the words (filler removal, dictation style,
 * dictionary), then the
 * speech models on this computer, which run everything when it is chosen
 * and are the fallback when the cloud is.
 */
export function TranscriptionTab() {
  const t = useTranslations("desktop.settings.transcriptionTab");
  const [where, setWhere] = useState<Where>("device");
  return (
    <>
      <TranscribeWith onChange={setWhere} />
      {where === "clipy" && <DictationLanguage />}
      <SectionTitle>{t("wordsTitle")}</SectionTitle>
      <TranscriptCleanup />
      <DictationStyle />
      <TranscriptionDictionary />
      <TranscriptionSettings heading={t("modelTitle", { device: deviceName })} cloud={where !== "device"} />
    </>
  );
}
