import { useCallback, useEffect, useState } from "react";
import { useLocale, useTranslations } from "use-intl";

import {
  DICTATION_LANGUAGE_IDS,
  getDictationLanguage,
  setDictationLanguage,
  type DictationLanguageDto,
  type DictationLanguageId,
} from "../../lib/bridge";
import { InlineSelect, SettingRow } from "./ui";

/** A language tag's name in the reader's language ("English (India)"), or the tag itself. */
function languageName(tag: string, uiLocale: string): string {
  try {
    return new Intl.DisplayNames([uiLocale], { type: "language" }).of(tag) ?? tag;
  } catch {
    return tag;
  }
}

/**
 * Settings, Transcription, Dictation language, shown while "Transcribe with"
 * is Clipy cloud. Automatic follows this computer's language, so an English
 * computer dictates in English; English, Hindi + English (mixed) or one other
 * language are one click away (`dictation_language.rs`).
 */
export function DictationLanguage() {
  const t = useTranslations("desktop.settings.transcription.language");
  const uiLocale = useLocale();
  const [settings, setSettings] = useState<DictationLanguageDto | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    getDictationLanguage()
      .then(setSettings)
      .catch((err) => setError(String(err)));
  }, []);

  const choose = useCallback(async (language: DictationLanguageId) => {
    setSaving(true);
    setError(null);
    try {
      setSettings(await setDictationLanguage(language));
    } catch (err) {
      setError(String(err));
    } finally {
      setSaving(false);
    }
  }, []);

  if (!settings?.supported) return null;
  const device = settings.device ? languageName(settings.device, uiLocale) : null;
  const label = (id: DictationLanguageId) => {
    if (id === "auto") return device ? t("auto", { language: device }) : t("autoUnknown");
    if (id === "en") return t("english");
    if (id === "hi+en") return t("hindiEnglish");
    return languageName(id, uiLocale);
  };
  const subtitle =
    settings.language === "auto"
      ? device
        ? t("subtitleAuto", { language: device })
        : t("subtitleAutoUnknown")
      : settings.language === "en"
        ? t("subtitleEnglish")
        : settings.language === "hi+en"
          ? t("subtitleMixed")
          : t("subtitleOne", { language: label(settings.language) });

  return (
    <>
      <SettingRow
        title={t("title")}
        subtitle={subtitle}
        trailing={
          <InlineSelect<DictationLanguageId>
            value={settings.language}
            ariaLabel={t("title")}
            items={DICTATION_LANGUAGE_IDS.map((id) => ({ value: id, label: label(id), disabled: saving }))}
            onChange={(language) => void choose(language)}
          />
        }
      />
      {error && <p className="px-5 pt-2 text-[12px] text-flash-600">{error}</p>}
    </>
  );
}
