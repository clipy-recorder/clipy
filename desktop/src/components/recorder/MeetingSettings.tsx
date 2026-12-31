import { useCallback, useEffect, useState } from "react";
import { useTranslations } from "use-intl";
import {
  getMeetingSettings,
  onMeetingVoicesProgress,
  setMeetingSettings,
  type MeetingSettingsDto,
} from "../../lib/bridge";
import { SectionTitle, SettingRow, Switch } from "./ui";

/**
 * Settings → Transcription → Meeting notes. On: a recording that captures
 * the computer's audio keeps your microphone and the call as separate
 * tracks, and after it Clipy writes who said what and the notes. Turning it
 * on downloads the voice models (47 MB) once. The notes come from the model
 * chosen in Settings → Model, so the rows below say which one and what is
 * missing.
 */
export function MeetingSettings() {
  const t = useTranslations("desktop.settings.meetings");
  const [settings, setSettings] = useState<MeetingSettingsDto | null>(null);
  const [progress, setProgress] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);

  const refresh = useCallback(() => {
    getMeetingSettings()
      .then(setSettings)
      .catch(() => setSettings(null));
  }, []);

  useEffect(() => {
    refresh();
    const unlisten = onMeetingVoicesProgress((event) => {
      setProgress(event.state === "downloading" ? event.fraction : null);
      if (event.state !== "downloading") refresh();
    });
    return () => {
      void unlisten.then((fn) => fn());
    };
  }, [refresh]);

  if (!settings?.supported) return null;

  const save = async (enabled: boolean, offerOnCall: boolean) => {
    setSaving(true);
    setError(null);
    try {
      setSettings(await setMeetingSettings(enabled, offerOnCall));
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setSaving(false);
    }
  };

  const voices = settings.voices;
  const voicesLine = !voices
    ? null
    : voices.installed
      ? t("voicesReady")
      : voices.downloading || progress !== null
        ? t("voicesDownloading", { percent: Math.round((progress ?? 0) * 100) })
        : voices.error
          ? t("voicesFailed")
          : t("voicesMissing", { size: `${Math.round(voices.sizeBytes / 1_000_000)} MB` });

  return (
    <>
      <SectionTitle>{t("title")}</SectionTitle>
      <SettingRow
        title={t("enable.title")}
        subtitle={t("enable.subtitle")}
        more={t("enable.more")}
        trailing={
          <Switch
            checked={settings.enabled}
            busy={saving}
            onChange={(v) => void save(v, settings.offerOnCall)}
            label={t("enable.title")}
          />
        }
      />
      <SettingRow
        title={t("offer.title")}
        subtitle={t("offer.subtitle")}
        more={t("offer.more")}
        disabled={!settings.enabled}
        trailing={
          <Switch
            checked={settings.enabled && settings.offerOnCall}
            disabled={!settings.enabled}
            busy={saving}
            onChange={(v) => void save(settings.enabled, v)}
            label={t("offer.title")}
          />
        }
      />
      {settings.enabled && (
        <ul className="space-y-1 border-b border-subtle px-5 py-3 text-[12px] leading-snug text-ink-secondary">
          <li>
            {settings.transcriptionModel
              ? t("transcriber", { model: settings.transcriptionModel })
              : t("noTranscriber")}
          </li>
          {voicesLine && <li>{voicesLine}</li>}
          <li>{settings.notesWriter ? t("writer", { writer: settings.notesWriter }) : settings.notesWriterProblem}</li>
          <li>{t("systemAudio")}</li>
        </ul>
      )}
      {error && <p className="px-5 py-2 text-[12px] text-flash-600">{error}</p>}
    </>
  );
}
