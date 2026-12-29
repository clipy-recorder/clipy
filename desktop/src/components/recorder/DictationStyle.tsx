import { useCallback, useEffect, useState } from "react";
import { useTranslations } from "use-intl";

import {
  DICTATION_STYLE_IDS,
  getDictationStyle,
  setDictationStyle,
  type DictationStyleDto,
  type DictationStyleId,
} from "../../lib/bridge";
import { InlineSelect, SettingRow } from "./ui";

/**
 * Settings, Transcription, Dictation style: Default pastes the words as
 * heard; Formal, Casual, Very casual and Excited send the finished words
 * (text, not audio) to Clipy, which rewrites the tone with Google Gemini
 * before the paste (`dictation_style.rs`). Needs a Clipy sign-in; Clipy
 * Local has no Clipy cloud and does not show it.
 */
export function DictationStyle() {
  const t = useTranslations("desktop.settings.transcription.style");
  const [settings, setSettings] = useState<DictationStyleDto | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    const refresh = () => {
      getDictationStyle()
        .then(setSettings)
        .catch((err) => setError(String(err)));
    };
    refresh();
    // Also shown in the Settings window: read again on focus (sign-in).
    window.addEventListener("focus", refresh);
    return () => window.removeEventListener("focus", refresh);
  }, []);

  const choose = useCallback(async (style: DictationStyleId) => {
    setSaving(true);
    setError(null);
    try {
      setSettings(await setDictationStyle(style));
    } catch (err) {
      setError(String(err));
    } finally {
      setSaving(false);
    }
  }, []);

  if (!settings?.supported) return null;
  const disabled = saving || !settings.available;
  const subtitle = !settings.available
    ? t("signIn")
    : settings.style === "default"
      ? t("subtitleDefault")
      : t("subtitleStyled", { style: t(`modes.${settings.style}`) });

  const more = !settings.available ? undefined : settings.style === "default" ? t("moreDefault") : t("moreStyled");

  return (
    <>
      <SettingRow
        title={t("title")}
        subtitle={subtitle}
        more={more}
        disabled={!settings.available}
        trailing={
          <InlineSelect<DictationStyleId>
            value={settings.available ? settings.style : "default"}
            ariaLabel={t("title")}
            items={DICTATION_STYLE_IDS.map((id) => ({ value: id, label: t(`modes.${id}`), disabled }))}
            onChange={(style) => void choose(style)}
          />
        }
      />
      {error && <p className="px-5 pt-2 text-[12px] text-flash-600">{error}</p>}
    </>
  );
}
