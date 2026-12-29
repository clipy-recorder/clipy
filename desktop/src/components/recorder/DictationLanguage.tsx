import { useCallback, useEffect, useState } from "react";
import { useLocale, useTranslations } from "use-intl";

import {
  DICTATION_LANGUAGE_IDS,
  getDictationLanguages,
  setDictationLanguages,
  type DictationLanguageDto,
  type DictationLanguageId,
} from "../../lib/bridge";
import { Icon, Menu, SettingRow } from "./ui";

/** A language tag's name in the reader's language ("English (India)"), or the tag itself. */
function languageName(tag: string, uiLocale: string): string {
  try {
    return new Intl.DisplayNames([uiLocale], { type: "language" }).of(tag) ?? tag;
  } catch {
    return tag;
  }
}

/**
 * Settings, Transcription, Dictation languages, shown while "Transcribe with"
 * is Clipy cloud. Automatic follows this computer's language, so an English
 * computer dictates in English; one language or several can be picked instead
 * (`dictation_language.rs`).
 */
export function DictationLanguage() {
  const t = useTranslations("desktop.settings.transcription.language");
  const uiLocale = useLocale();
  const [settings, setSettings] = useState<DictationLanguageDto | null>(null);
  const [open, setOpen] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    getDictationLanguages()
      .then(setSettings)
      .catch((err) => setError(String(err)));
  }, []);

  const close = useCallback(() => setOpen(false), []);

  if (!settings?.supported) return null;
  const { languages } = settings;
  const save = (picked: DictationLanguageId[]) => {
    setError(null);
    // Shown at once, so a second pick adds to the first.
    setSettings({ ...settings, languages: picked });
    setDictationLanguages(picked).catch((err) => {
      setError(String(err));
      setSettings(settings);
    });
  };
  const pick = (id: DictationLanguageId | "auto") => {
    if (id === "auto") {
      save([]);
      close();
      return;
    }
    save(DICTATION_LANGUAGE_IDS.filter((one) => (one === id) !== languages.includes(one)));
  };

  const device = settings.device ? languageName(settings.device, uiLocale) : null;
  const automatic = device ? t("auto", { language: device }) : t("autoUnknown");
  const names = languages.map((id) => languageName(id, uiLocale));
  const subtitle =
    names.length === 0
      ? device
        ? t("subtitleAuto", { language: device })
        : t("subtitleAutoUnknown")
      : languages.length === 1 && languages[0] === "en"
        ? t("subtitleEnglish")
        : t("subtitlePicked", { languages: new Intl.ListFormat(uiLocale).format(names) });

  return (
    <>
      <SettingRow
        title={t("title")}
        subtitle={subtitle}
        more={names.length > 1 ? t("moreSeveral") : undefined}
        trailing={
          <button
            type="button"
            aria-label={names.join(", ") || automatic}
            aria-haspopup="menu"
            aria-expanded={open}
            // The list closes on a press outside it; this press closes it by itself.
            onMouseDown={(event) => event.stopPropagation()}
            onClick={() => setOpen(!open)}
            className="flex max-w-[150px] items-center gap-1 rounded-lg px-2 py-1 text-[16px] font-semibold text-ink-text hover:bg-row"
          >
            <span className="truncate">{names[0] ?? automatic}</span>
            {names.length > 1 && <span>+{names.length - 1}</span>}
            <Icon name="chevronDown" size={18} />
          </button>
        }
      />
      <div className="relative mx-5">
        <Menu<DictationLanguageId | "auto">
          open={open}
          onClose={close}
          items={[
            { value: "auto", label: automatic },
            ...DICTATION_LANGUAGE_IDS.map((id) => ({ value: id, label: languageName(id, uiLocale) })),
          ]}
          value={languages.length > 0 ? languages : ["auto"]}
          onSelect={pick}
          ariaLabel={t("title")}
        />
      </div>
      {error && <p className="px-5 pt-2 text-[12px] text-flash-600">{error}</p>}
    </>
  );
}
