import { useCallback, useEffect, useState } from "react";
import { useTranslations } from "use-intl";
import {
  cancelTranscriptionModelDownload,
  downloadTranscriptionModel,
  getTranscriptionSettings,
  onTranscriptionModelProgress,
  setTranscriptionEngine,
  type TranscriptionSettingsDto,
} from "../../lib/bridge";
import { InlineSelect, SectionTitle, SettingRow } from "./ui";

const APPLE = "apple";

function megabytes(bytes: number): string {
  return `${Math.round(bytes / 1_000_000)} MB`;
}

/**
 * Settings → Preferences → Transcription: Apple's built-in speech recognition
 * or an open-source model downloaded to this Mac. Rendered on macOS only.
 */
export function TranscriptionSettings() {
  const t = useTranslations("desktop.settings.transcription");
  const [settings, setSettings] = useState<TranscriptionSettingsDto | null>(null);
  const [progress, setProgress] = useState<Record<string, number>>({});
  const [error, setError] = useState<string | null>(null);

  const refresh = useCallback(() => {
    getTranscriptionSettings()
      .then(setSettings)
      .catch((err) => setError(String(err)));
  }, []);
  useEffect(refresh, [refresh]);

  useEffect(() => {
    const unlisten = onTranscriptionModelProgress((event) => {
      if (event.state === "downloading") {
        setProgress((current) => ({ ...current, [event.model]: event.fraction }));
        return;
      }
      setProgress(({ [event.model]: _done, ...rest }) => rest);
      refresh();
    });
    return () => {
      void unlisten.then((stop) => stop());
    };
  }, [refresh]);

  const choose = useCallback(async (engine: string) => {
    setError(null);
    try {
      setSettings(await setTranscriptionEngine(engine));
    } catch (err) {
      setError(String(err));
    }
  }, []);

  const download = useCallback(
    async (model: string) => {
      setError(null);
      setProgress((current) => ({ ...current, [model]: 0 }));
      refresh();
      try {
        await downloadTranscriptionModel(model);
        await choose(model);
      } catch (err) {
        const message = String(err);
        if (!message.includes("cancelled")) setError(message);
      } finally {
        setProgress(({ [model]: _done, ...rest }) => rest);
        refresh();
      }
    },
    [choose, refresh],
  );

  if (!settings?.supported) return null;
  const installed = settings.models.filter((model) => model.installed);
  const engines = [
    { value: APPLE, label: t("engine.apple") },
    ...installed.map((model) => ({ value: model.id, label: model.label })),
  ];

  return (
    <>
      <SectionTitle>{t("title")}</SectionTitle>
      <p className="px-5 pb-1 text-[12px] leading-snug text-ink-secondary">{t("intro")}</p>
      <SettingRow
        title={t("engine.title")}
        subtitle={settings.engine === APPLE ? t("engine.appleHint") : t("engine.modelHint")}
        trailing={
          <InlineSelect<string>
            value={settings.engine}
            ariaLabel={t("engine.title")}
            items={engines}
            onChange={(engine) => void choose(engine)}
          />
        }
      />
      {settings.models.map((model) => {
        const fraction = progress[model.id];
        const downloading = model.downloading || fraction !== undefined;
        return (
          <SettingRow
            key={model.id}
            title={model.label}
            subtitle={
              downloading
                ? t("model.downloading", { percent: Math.round((fraction ?? 0) * 100) })
                : model.installed
                  ? t("model.installed", { size: megabytes(model.sizeBytes) })
                  : t("model.size", { size: megabytes(model.sizeBytes) })
            }
            trailing={
              downloading ? (
                <button
                  type="button"
                  onClick={() => void cancelTranscriptionModelDownload(model.id)}
                  className="text-[13px] font-medium text-sheet-link hover:underline"
                >
                  {t("model.cancel")}
                </button>
              ) : model.installed ? null : (
                <button
                  type="button"
                  onClick={() => void download(model.id)}
                  className="text-[13px] font-medium text-sheet-link hover:underline"
                >
                  {t("model.download")}
                </button>
              )
            }
          />
        );
      })}
      {error && <p className="px-5 pt-2 text-[12px] text-flash-600">{error}</p>}
    </>
  );
}
