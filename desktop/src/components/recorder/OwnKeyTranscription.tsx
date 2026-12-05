import { useCallback, useEffect, useState } from "react";
import { useTranslations } from "use-intl";

import {
  getLocalSettings,
  saveLocalSettings,
  type KeyUpdate,
  type LocalSettingsDto,
  type TranscriptionKind,
} from "../../edition-local/settings-api";
import { TRANSCRIPTION_PROVIDERS, transcriptionProvider } from "../../edition-local/transcriptionProviders";
import { hasAppleSpeech } from "../../lib/platform";
import { InlineSelect, SettingRow } from "./ui";

type Choice = TranscriptionKind | "off";

const FIELD = "w-full rounded-xl bg-row px-3 py-2 text-[14px] text-ink-text placeholder:text-ink-muted";
const BUTTON =
  "rounded-lg bg-row px-2.5 py-1 text-[12px] font-medium text-ink-text hover:bg-row-hover disabled:opacity-50";

/** The stored choice: a provider, or off when the built-in engine runs. */
function choiceOf(settings: LocalSettingsDto["transcription"]): Choice {
  return transcriptionProvider(settings.kind) ? settings.kind : "off";
}

/**
 * Settings, Transcription, "Your own key": recordings saved on this computer
 * are transcribed by a provider with the user's key (OpenRouter, OpenAI, ...)
 * instead of the speech model above. Dictation keeps the speech model. The
 * choice and the key live in the local settings (`get_local_settings`,
 * `save_local_settings`; the key in an owner-only file, never shown again).
 */
export function OwnKeyTranscription() {
  const t = useTranslations("desktop.settings.ownKey");
  const [stored, setStored] = useState<LocalSettingsDto["transcription"] | null>(null);
  const [choice, setChoice] = useState<Choice>("off");
  const [keyDraft, setKeyDraft] = useState("");
  const [replacing, setReplacing] = useState(false);
  const [model, setModel] = useState("");
  const [saving, setSaving] = useState(false);
  const [message, setMessage] = useState<{ tone: "ok" | "error"; text: string } | null>(null);

  const load = useCallback(() => {
    getLocalSettings()
      .then((settings) => {
        setStored(settings.transcription);
        setChoice(choiceOf(settings.transcription));
        setModel(settings.transcription.model ?? "");
      })
      .catch((err) => setMessage({ tone: "error", text: String(err) }));
  }, []);
  useEffect(() => {
    load();
  }, [load]);

  if (!stored) return null;

  const provider = choice === "off" ? null : transcriptionProvider(choice);
  const hasKey = stored.hasApiKey && choiceOf(stored) === choice;
  const dirty =
    choice !== choiceOf(stored) ||
    (provider !== null && (keyDraft.trim() !== "" || replacing || model.trim() !== (stored.model ?? "")));

  const save = async () => {
    setSaving(true);
    setMessage(null);
    const apiKey: KeyUpdate = keyDraft.trim()
      ? { action: "set", value: keyDraft.trim() }
      : replacing
        ? { action: "clear" }
        : { action: "keep" };
    try {
      const next = await saveLocalSettings({
        transcription: provider
          ? { kind: provider.kind, localModel: null, model: model.trim() || null, apiKey }
          : // Off: the built-in engine. These are only the local settings'
            // own defaults; the speech model above is what runs.
            !hasAppleSpeech
            ? { kind: "local", localModel: "english-fast", model: null, apiKey: { action: "keep" } }
            : { kind: "apple", localModel: null, model: null, apiKey: { action: "keep" } },
      });
      setStored(next.transcription);
      setChoice(choiceOf(next.transcription));
      setModel(next.transcription.model ?? "");
      setKeyDraft("");
      setReplacing(false);
      setMessage({ tone: "ok", text: t("saved") });
    } catch (err) {
      setMessage({ tone: "error", text: String(err) });
    } finally {
      setSaving(false);
    }
  };

  return (
    <SettingRow
      title={t("title")}
      subtitle={provider ? t("onSubtitle", { provider: provider.name, host: provider.host }) : t("offSubtitle")}
      trailing={
        <InlineSelect<Choice>
          ariaLabel={t("title")}
          value={choice}
          onChange={(next) => {
            setChoice(next);
            setKeyDraft("");
            setReplacing(false);
            setMessage(null);
            if (next !== choiceOf(stored)) setModel("");
            else setModel(stored.model ?? "");
          }}
          items={[
            { value: "off" as Choice, label: t("off") },
            ...TRANSCRIPTION_PROVIDERS.map((p) => ({ value: p.kind as Choice, label: p.name })),
          ]}
        />
      }
    >
      {(provider || dirty || message) && (
        <div className="space-y-2">
          {provider && (hasKey && !replacing ? (
            <div className="flex items-center gap-2 text-[13px] text-ink-secondary">
              <span>{t("keySaved", { provider: provider.name })}</span>
              <button type="button" className={BUTTON} onClick={() => setReplacing(true)}>
                {t("replaceKey")}
              </button>
            </div>
          ) : (
            <input
              type="password"
              autoComplete="off"
              spellCheck={false}
              aria-label={t("keyLabel", { provider: provider.name })}
              placeholder={t("keyLabel", { provider: provider.name })}
              value={keyDraft}
              onChange={(event) => setKeyDraft(event.target.value)}
              className={FIELD}
            />
          ))}
          {provider && (
            <input
              type="text"
              spellCheck={false}
              aria-label={t("modelLabel")}
              placeholder={provider.kind === "openrouter" ? t("openRouterModelPlaceholder") : t("modelPlaceholder")}
              value={model}
              onChange={(event) => setModel(event.target.value)}
              className={FIELD}
            />
          )}
          <div className="flex items-center gap-3">
            <button type="button" className={BUTTON} disabled={!dirty || saving} onClick={() => void save()}>
              {saving ? t("saving") : t("save")}
            </button>
            {message && (
              <span role={message.tone === "error" ? "alert" : "status"} className={`text-[12px] ${message.tone === "error" ? "text-status-error" : "text-ink-secondary"}`}>
                {message.text}
              </span>
            )}
          </div>
        </div>
      )}
    </SettingRow>
  );
}
