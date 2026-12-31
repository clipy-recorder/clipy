import { useCallback, useEffect, useId, useRef, useState } from "react";
import { useTranslations } from "use-intl";

import {
  getLocalSettings,
  saveLocalSettings,
  type KeyUpdate,
  type LocalSettingsDto,
  type SaveLocalSettingsRequest,
  type TranscriptionKind,
} from "../../edition-local/settings-api";
import { TRANSCRIPTION_PROVIDERS, transcriptionProvider } from "../../edition-local/transcriptionProviders";
import { getClipyTranscription, setClipyTranscription, type ClipyTranscriptionDto } from "../../lib/bridge";
import { deviceName, hasAppleSpeech } from "../../lib/platform";
import { RecordingsOnDevice } from "./RecordingsOnDevice";
import { Badge, Icon, InfoTip, InlineSelect, SectionTitle, type IconName } from "./ui";

/** Where speech becomes text for Dictate and Show. Signed in, recordings always use Clipy cloud. */
export type Where = "device" | "clipy" | "key";

type Stored = LocalSettingsDto["transcription"];
type ClipyState = ClipyTranscriptionDto;

const FIELD = "w-full rounded-xl bg-surface px-3 py-2 text-[14px] text-ink-text placeholder:text-ink-muted";
const BUTTON =
  "rounded-lg bg-surface px-2.5 py-1 text-[12px] font-semibold text-ink-text shadow-sm hover:bg-row-hover disabled:opacity-50";
const FIRST_PROVIDER = TRANSCRIPTION_PROVIDERS[0].kind;

/** A provider with the user's key wins over Clipy in Rust too. */
export function whereOf(stored: Stored, clipyOn: boolean): Where {
  if (transcriptionProvider(stored.kind)) return "key";
  return clipyOn ? "clipy" : "device";
}

/** The local settings with no provider: the engine on this computer runs. */
function noProvider(): NonNullable<SaveLocalSettingsRequest["transcription"]> {
  return hasAppleSpeech
    ? { kind: "apple", localModel: null, model: null, apiKey: { action: "keep" } }
    : { kind: "local", localModel: "english-fast", model: null, apiKey: { action: "keep" } };
}

/**
 * Settings, Transcription, "Transcribe with": one choice for Dictate and
 * Show. Signed in, recordings always go to Clipy cloud, whatever is chosen
 * here (`own_key::chosen_for_take`). On this Mac runs the speech model listed below; Clipy cloud
 * sends the audio (and the dictionary words) to Clipy, which transcribes it
 * with Deepgram; Your own key sends it to a provider with the user's key.
 * Clipy is its own flag (`set_clipy_transcription`); a provider and its key
 * live in the local settings (the key in an owner-only file, never shown
 * again). Dictation in the cloud falls back to the speech model on this
 * computer when the cloud is slow or unreachable (`CloudDictation` in
 * `talk.rs`), and on the Mac so does a recording (`process` in `local`).
 * On Windows and Linux the Clipy tile says it is recommended for this PC,
 * with the reason (`recommended` from Rust: slow hardware, or streaming).
 */
export function TranscribeWith({ onChange }: { onChange?: (where: Where) => void } = {}) {
  const t = useTranslations("desktop.settings.transcribeWith");
  const [stored, setStored] = useState<Stored | null>(null);
  const [clipy, setClipy] = useState<ClipyState>({ supported: false, on: false });
  const [where, setWhere] = useState<Where>("device");
  const [provider, setProvider] = useState<TranscriptionKind>(FIRST_PROVIDER);
  const [keyDraft, setKeyDraft] = useState("");
  const [replacing, setReplacing] = useState(false);
  const [model, setModel] = useState("");
  const [saving, setSaving] = useState(false);
  const [message, setMessage] = useState<{ tone: "ok" | "error"; text: string } | null>(null);

  // True while the form differs from what is saved (a key being typed, a
  // provider picked but not saved): a refresh on focus then keeps the form.
  const editing = useRef(false);

  /** Shows the saved settings; `keepForm` updates only what is saved. */
  const show = useCallback(
    (settings: Stored, clipyState: ClipyState, keepForm = false) => {
      setStored(settings);
      setClipy(clipyState);
      const next = whereOf(settings, clipyState.on);
      onChange?.(next);
      if (keepForm) return;
      setWhere(next);
      setProvider(transcriptionProvider(settings.kind) ? settings.kind : FIRST_PROVIDER);
      setModel(settings.model ?? "");
      setKeyDraft("");
      setReplacing(false);
    },
    [onChange],
  );

  const load = useCallback(
    (keepForm = false) => {
      const off: ClipyState = { supported: false, on: false };
      Promise.all([getLocalSettings(), getClipyTranscription().then((state) => state ?? off, () => off)])
        .then(([settings, clipyState]) => show(settings.transcription, clipyState, keepForm))
        .catch((err) => setMessage({ tone: "error", text: String(err) }));
    },
    [show],
  );
  useEffect(() => {
    load();
    // The Settings window and the popover can both change this. Coming back
    // from the browser with a key copied must not wipe the key form.
    const refresh = () => load(editing.current);
    window.addEventListener("focus", refresh);
    return () => window.removeEventListener("focus", refresh);
  }, [load]);

  if (!stored) return null;

  const storedWhere = whereOf(stored, clipy.on);
  const providerInfo = transcriptionProvider(provider);
  const keySaved = stored.hasApiKey && stored.kind === provider;

  /**
   * Saves a choice. A provider is saved before Clipy is turned off, and Clipy
   * turned on only after the provider is cleared: a provider wins over Clipy.
   */
  const save = async (next: Where) => {
    setSaving(true);
    setMessage(null);
    const apiKey: KeyUpdate = keyDraft.trim()
      ? { action: "set", value: keyDraft.trim() }
      : replacing
        ? { action: "clear" }
        : { action: "keep" };
    try {
      const settings = await saveLocalSettings({
        transcription:
          next === "key"
            ? { kind: provider, localModel: null, model: model.trim() || null, apiKey }
            : noProvider(),
      });
      const clipyNext =
        clipy.supported && clipy.on !== (next === "clipy") ? await setClipyTranscription(next === "clipy") : clipy;
      show(settings.transcription, clipyNext);
      setMessage({ tone: "ok", text: t("saved") });
    } catch (err) {
      setMessage({ tone: "error", text: String(err) });
      // One of the two saves may have landed: show what is stored now.
      load();
    } finally {
      setSaving(false);
    }
  };

  const choose = (next: Where) => {
    setMessage(null);
    setWhere(next);
    // On this computer and Clipy need nothing more: save at once. A key
    // waits for its Save button.
    if (next !== "key" && next !== storedWhere) void save(next);
  };

  const keyDirty =
    where === "key" &&
    (storedWhere !== "key" ||
      stored.kind !== provider ||
      keyDraft.trim() !== "" ||
      replacing ||
      model.trim() !== (stored.model ?? ""));
  editing.current = keyDirty;

  // Windows and Linux: Clipy cloud is the recommended choice, and why.
  // Where Clipy cloud is offered (the official app), recordings always use it
  // while signed in, so the copy says "Transcribe with" covers Dictate and Show.
  const cloud = clipy.supported;
  const recommended = clipy.supported ? clipy.recommended ?? null : null;
  const reason = !recommended
    ? null
    : !recommended.lowEnd
      ? t("reasonFast")
      : recommended.memoryGb != null && recommended.logicalCpus != null
        ? t("reasonSlow", { device: deviceName, memory: recommended.memoryGb, cpus: recommended.logicalCpus })
        : t("reasonSlowUnknown", { device: deviceName });

  // A low-end PC: a speech model here is not recommended.
  const deviceCaution = recommended?.lowEnd ? [t("notRecommended", { device: deviceName })] : undefined;

  const tiles: {
    value: Where;
    icon: IconName;
    title: string;
    body: string;
    badges?: string[];
    cautions?: string[];
  }[] = [
    {
      value: "device",
      icon: "laptop",
      title: t("device.title", { device: deviceName }),
      body: hasAppleSpeech ? t(cloud ? "device.bodyCloud" : "device.body", { device: deviceName }) : t("device.bodyPc", { device: deviceName }),
      cautions: deviceCaution,
    },
    ...(clipy.supported
      ? [
          {
            value: "clipy" as Where,
            icon: "cloudUpload" as IconName,
            title: t("clipy.title"),
            body: t("clipy.body"),
            badges: recommended ? [t("recommended", { device: deviceName }), t("beta")] : [t("beta")],
          },
        ]
      : []),
    { value: "key", icon: "lock", title: t("key.title"), body: t("key.body") },
  ];

  const fallback = hasAppleSpeech ? t("fallbackMac") : t("fallbackPc", { device: deviceName });

  // Nothing chosen yet: Clipy cloud transcribes until the speech model on
  // this computer is downloaded, warmed up and fast enough here, then the
  // model takes over by itself (`model_readiness.rs`). A low-end PC already
  // says why it stays on the cloud (`reason`).
  const modelNote =
    !clipy.on || recommended?.lowEnd
      ? null
      : clipy.modelState === "none"
        ? t("modelNone", { device: deviceName })
        : clipy.modelState === "checking"
          ? t("modelChecking")
          : clipy.modelState === "slow"
            ? t("modelSlow", { device: deviceName })
            : null;

  return (
    <>
      <SectionTitle>{t("title")}</SectionTitle>
      <p className="px-5 pb-2 text-[12px] leading-snug text-ink-secondary">{t(cloud ? "introCloud" : "intro")}</p>
      <div
        role="radiogroup"
        aria-label={t("title")}
        className={`grid gap-2.5 px-5 ${tiles.length === 3 ? "grid-cols-3" : "grid-cols-2"}`}
      >
        {tiles.map((tile) => {
          const on = where === tile.value;
          return (
            <button
              key={tile.value}
              type="button"
              role="radio"
              aria-checked={on}
              disabled={saving}
              onClick={() => choose(tile.value)}
              className={`relative flex flex-col items-start rounded-2xl border-[1.5px] p-3.5 text-left transition-colors ${
                on ? "border-sheet-link ring-[3px] ring-sheet-link-soft" : "border-subtle hover:bg-row"
              }`}
            >
              {on && (
                <span className="absolute right-3 top-3 flex h-5 w-5 items-center justify-center rounded-full bg-sheet-link text-white">
                  <Icon name="check" size={12} />
                </span>
              )}
              <span className="mb-2 flex h-8 w-8 items-center justify-center rounded-xl bg-row text-ink-text">
                <Icon name={tile.icon} size={17} />
              </span>
              <span className="flex flex-wrap items-center gap-1.5 text-[15px] font-bold text-ink-text">
                {tile.title}
                {tile.badges?.map((badge) => (
                  <Badge key={badge}>{badge}</Badge>
                ))}
                {tile.cautions?.map((caution) => (
                  <span key={caution} className="rounded-full bg-row px-2 py-0.5 text-[10px] font-bold text-ink-secondary">
                    {caution}
                  </span>
                ))}
              </span>
              <span className="mt-1 text-[12px] leading-snug text-ink-secondary">{tile.body}</span>
            </button>
          );
        })}
      </div>

      {/* One line on where the audio goes, always in sight; the rest is behind
          the icon. */}
      <div className="mx-5 mt-3 rounded-2xl bg-row px-4 py-3 text-[12px] leading-snug text-ink-secondary">
        {where === "device" && (
          <Detail
            text={hasAppleSpeech ? t(cloud ? "device.detailCloud" : "device.detail", { device: deviceName }) : t(cloud ? "device.detailPcCloud" : "device.detailPc", { device: deviceName })}
            more={[cloud ? t("device.moreCloud") : null, reason]}
          />
        )}
        {where === "clipy" && (
          <Detail text={t("clipy.detail")} more={[t("clipy.more", { device: deviceName }), fallback, reason]} />
        )}
        {where === "clipy" && modelNote && <p className="mt-1.5">{modelNote}</p>}
        {where === "key" && (
          <div className="space-y-2">
            <div className="flex items-center gap-2">
              <span className="text-[13px] font-semibold text-ink-text">{t("key.provider")}</span>
              <InlineSelect<TranscriptionKind>
                ariaLabel={t("key.provider")}
                value={provider}
                onChange={(next) => {
                  setProvider(next);
                  setKeyDraft("");
                  setReplacing(false);
                  setModel(next === stored.kind ? stored.model ?? "" : "");
                  setMessage(null);
                }}
                items={TRANSCRIPTION_PROVIDERS.map((p) => ({ value: p.kind, label: p.name }))}
              />
            </div>
            {providerInfo && (
              <Detail
                text={t(cloud ? "key.detailCloud" : "key.detail", { provider: providerInfo.name, host: providerInfo.host })}
                more={[t(cloud ? "key.moreCloud" : "key.more", { device: deviceName }), fallback]}
              />
            )}
            {providerInfo &&
              (keySaved && !replacing ? (
                <div className="flex items-center gap-2 text-[13px]">
                  <span>{t("key.saved", { provider: providerInfo.name })}</span>
                  <button type="button" className={BUTTON} onClick={() => setReplacing(true)}>
                    {t("key.replace")}
                  </button>
                </div>
              ) : (
                <input
                  type="password"
                  autoComplete="off"
                  spellCheck={false}
                  aria-label={t("key.label", { provider: providerInfo.name })}
                  placeholder={t("key.label", { provider: providerInfo.name })}
                  value={keyDraft}
                  onChange={(event) => setKeyDraft(event.target.value)}
                  className={FIELD}
                />
              ))}
            <input
              type="text"
              spellCheck={false}
              aria-label={t("key.modelLabel")}
              placeholder={provider === "openrouter" ? t("key.openRouterModelPlaceholder") : t("key.modelPlaceholder")}
              value={model}
              onChange={(event) => setModel(event.target.value)}
              className={FIELD}
            />
            <button type="button" className={BUTTON} disabled={!keyDirty || saving} onClick={() => void save("key")}>
              {saving ? t("saving") : t("save")}
            </button>
          </div>
        )}
        {message && (
          <p
            role={message.tone === "error" ? "alert" : "status"}
            className={`mt-1.5 ${message.tone === "error" ? "text-status-error" : "text-ink-secondary"}`}
          >
            {message.text}
          </p>
        )}
      </div>
      {cloud && <RecordingsOnDevice />}
    </>
  );
}

/** The line under the choice, with what else there is to know behind the icon. */
function Detail({ text, more }: { text: string; more: Array<string | null> }) {
  const id = useId();
  const rest = more.filter((line): line is string => !!line);
  return (
    <div className="flex items-start gap-1">
      <p id={id} className="min-w-0 flex-1">{text}</p>
      {rest.length > 0 && <InfoTip text={rest} labelledBy={id} />}
    </div>
  );
}
