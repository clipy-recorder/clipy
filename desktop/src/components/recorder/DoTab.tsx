import { open } from "@tauri-apps/plugin-shell";
import { useCallback, useEffect, useState, type ReactNode } from "react";
import { useTranslations } from "use-intl";
import { FIELD, ModelProviderSection } from "../../edition-local/LocalPreferences";
import { getLocalSettings, type LocalSettingsDto } from "../../edition-local/settings-api";
import {
  actForget,
  actTeach,
  agreeAct,
  cancelActControlModelDownload,
  checkDesktopPermissions,
  downloadActControlModel,
  getActSettings,
  getTalkSettings,
  installActDriver,
  onActControlModelProgress,
  onActInstallProgress,
  onActSettingsChanged,
  openPrivacySettings,
  removeActControlModel,
  requestDesktopPermission,
  setActSettings,
  type ActBrain,
  type ActControlModel,
  type ActDestination,
  type ActInstallProgress,
  type ActLocalApp,
  type ActMode,
  type ActSettingsChange,
  type ActSettingsDto,
  type ActTaught,
  type DesktopPermission,
  type DesktopPermissionsDto,
  type TalkSettingsDto,
} from "../../lib/bridge";
import { useDesktopT } from "../../lib/messages";
import { isMacOS } from "../../lib/platform";
import { WINDOWS_TALK_KEYS, talkKeycaps, type WindowsTalkKey } from "./ShortcutsEditor";
import { SavedTasks } from "./SavedTasks";
import { InlineSelect, Notice, SectionTitle, SettingRow, Switch } from "./ui";

const PILL =
  "shrink-0 rounded-full border border-strong px-3.5 py-1.5 text-[13px] font-semibold text-ink-text transition-colors hover:border-flash-500/50 hover:bg-flash-500/10 hover:text-flash-600 disabled:opacity-50";
const AGREE =
  "shrink-0 rounded-full bg-flash-500 px-4 py-2 text-[13px] font-semibold text-white transition-colors hover:bg-flash-600 disabled:opacity-60";

const CONTROL_MODEL_URL = "https://huggingface.co/KamilPyc/gemma-4-E2B-skyfall-coreai";

const MODES: ActMode[] = ["preview", "background", "guide", "drive"];
const BRAINS: ActBrain[] = ["claude", "codex", "provider", "local"];
const LOCAL_APPS: Array<{ value: ActLocalApp; label: string }> = [
  { value: "ollama", label: "Ollama" },
  { value: "lmStudio", label: "LM Studio" },
];

function errorText(err: unknown): string {
  const text = err instanceof Error ? err.message : String(err);
  return text.replace(/^(Error:\s*)+/, "");
}

/** Which sentence says what a task sends: exactly one per case. */
export function dataSentence(to: ActDestination): "what" | "whatPictures" | "whatLocal" | "whatLocalPictures" {
  if (to.kind === "thisComputer") return to.pictures ? "whatLocalPictures" : "whatLocal";
  return to.pictures ? "whatPictures" : "what";
}

/**
 * Settings → Do: turn it on, how far it may go, whose model picks the next
 * step, and the two agreements a first task needs (where its data goes, and
 * the helper app). Rust owns every value (`act/settings.rs`) and refuses a
 * task until both are given, so this page only shows and asks.
 */
export function DoTab({ onShortcuts }: { onShortcuts: () => void }) {
  const t = useTranslations("desktop.settings.do");
  const tDesktop = useDesktopT();
  const tKeys = useTranslations("desktop.shortcuts.talk");
  const [settings, setSettings] = useState<ActSettingsDto | null>(null);
  const [talk, setTalk] = useState<TalkSettingsDto | null>(null);
  const [provider, setProvider] = useState<LocalSettingsDto | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const refresh = useCallback(() => {
    getActSettings().then(setSettings).catch((err) => setError(errorText(err)));
    getTalkSettings().then(setTalk).catch(() => setTalk(null));
  }, []);
  useEffect(() => {
    refresh();
    getLocalSettings().then(setProvider).catch(() => {});
    const unlisten = onActSettingsChanged(refresh);
    window.addEventListener("focus", refresh);
    return () => {
      window.removeEventListener("focus", refresh);
      void unlisten.then((stop) => stop());
    };
  }, [refresh]);

  const run = async (action: () => Promise<ActSettingsDto>): Promise<boolean> => {
    setSaving(true);
    setError(null);
    try {
      setSettings(await action());
      return true;
    } catch (err) {
      setError(errorText(err));
      return false;
    } finally {
      setSaving(false);
    }
  };
  const save = (change: ActSettingsChange) => void run(() => setActSettings(change));

  if (!settings) return error ? <div className="px-5 pt-4"><Notice tone="error">{error}</Notice></div> : null;
  if (!settings.supported) {
    return <div className="px-5 pt-4"><Notice tone="info">{t("unsupported")}</Notice></div>;
  }

  const caps = talk
    ? talkKeycaps(talk.doKey, (key) =>
        talk.platform !== "mac" && (WINDOWS_TALK_KEYS as readonly string[]).includes(key)
          ? tKeys(`keysWindows.${key as WindowsTalkKey}`)
          : tKeys(`keys.${key}`),
      )
    : [];
  const keyHint = !talk?.supported
    ? t("key.unavailable")
    : caps.length > 0
      ? t("key.set", { key: caps.join(" ") })
      : t("key.none");
  // What is still missing comes first, so a first task is a button away.
  const missing = !settings.agreed || !settings.driver.ready;
  const setup = (
    <>
      <SectionTitle>{t("setupTitle")}</SectionTitle>
      <DataAgreement
        to={settings.destination}
        problem={settings.problem}
        agreed={settings.agreed}
        taught={settings.taught !== null}
        saving={saving}
        onAgree={(to) => void run(() => agreeAct(to))}
      />
      <Helper settings={settings} onChanged={setSettings} />
      {isMacOS && <Permissions />}
    </>
  );
  const uses = (brain: ActBrain) => settings.brain === brain || settings.backup === brain;
  const picturesOffered = uses("provider") || uses("local");

  return (
    <div>
      <p className="px-5 pb-1 pt-4 text-[12px] leading-snug text-ink-secondary">{t("intro")}</p>
      {error && <div className="px-5 pt-2"><Notice tone="error">{error}</Notice></div>}
      <SettingRow
        icon="cursor"
        title={t("enable.title")}
        subtitle={t("enable.subtitle")}
        trailing={
          <Switch checked={settings.enabled} busy={saving} onChange={(enabled) => save({ enabled })} label={t("enable.title")} />
        }
      />
      {settings.enabled && (
        <>
          {missing && setup}
          <SettingRow
            title={t("key.title")}
            subtitle={keyHint}
            trailing={talk?.supported ? <button type="button" className={PILL} onClick={onShortcuts}>{t("key.button")}</button> : undefined}
          />

          <SavedTasks />

          <SectionTitle>{t("mode.title")}</SectionTitle>
          <Choices<ActMode>
            label={t("mode.title")}
            value={settings.mode}
            busy={saving}
            onChange={(mode) => save({ mode })}
            items={MODES.map((mode) => {
              const off = mode === "drive" && !settings.driveAllowed;
              return { value: mode, label: t(`mode.${mode}`), hint: off ? `${t("mode.driveHint")} ${t("mode.driveOff")}` : t(`mode.${mode}Hint`), disabled: off };
            })}
          />
          <p className="px-5 pt-3 text-[12px] leading-snug text-ink-secondary">{t("always")}</p>
          <SettingRow
            title={t("drive.title")}
            subtitle={t("drive.subtitle")}
            trailing={
              <Switch checked={settings.driveAllowed} busy={saving} onChange={(driveAllowed) => save({ driveAllowed })} label={t("drive.title")} />
            }
          />

          <SectionTitle>{t("brain.title")}</SectionTitle>
          <p className="-mt-1 px-5 pb-2 text-[12px] leading-snug text-ink-secondary">{t("brain.subtitle")}</p>
          <Choices<ActBrain>
            label={t("brain.title")}
            value={settings.brain}
            busy={saving}
            onChange={(brain) => save({ brain })}
            items={BRAINS.map((brain) => ({ value: brain, label: t(`brain.${brain}`), hint: t(`brain.${brain}Hint`) }))}
          />
          <SettingRow
            title={t("backup.title")}
            subtitle={t(`backup.${settings.backup ?? "none"}Hint`)}
            trailing={
              <InlineSelect<ActBrain | "none">
                ariaLabel={t("backup.title")}
                value={settings.backup ?? "none"}
                items={[
                  { value: "none", label: t("backup.none") },
                  ...BRAINS.filter((brain) => brain !== settings.brain).map((brain) => ({ value: brain, label: t(`brain.${brain}`) })),
                ]}
                onChange={(backup) => save({ backup: backup === "none" ? null : backup })}
              />
            }
          />
          {uses("provider") && provider && (
            <>
              <ModelProviderSection
                settings={provider}
                onSaved={(next) => {
                  setProvider(next);
                  refresh();
                }}
                t={tDesktop}
              />
              <p className="px-5 pt-2 text-[12px] leading-snug text-ink-secondary">{t("brain.providerShared")}</p>
            </>
          )}
          {uses("local") && <LocalModel key={settings.localApp} settings={settings} saving={saving} onSave={save} />}
          {picturesOffered && (
            <SettingRow
              title={t("pictures.title")}
              subtitle={t("pictures.subtitle")}
              trailing={
                <Switch checked={settings.pictures} busy={saving} onChange={(pictures) => save({ pictures })} label={t("pictures.title")} />
              }
            />
          )}

          {settings.backup && (
            <DataAgreement
              to={settings.backupDestination}
              problem={settings.backupProblem}
              agreed={settings.backupAgreed}
              taught={settings.taught !== null}
              note={t("backup.when")}
              saving={saving}
              onAgree={(to) => void run(() => agreeAct(to))}
            />
          )}
          {settings.taught && (
            <TaughtList
              taught={settings.taught}
              saving={saving}
              onTeach={(taught) => run(() => actTeach(taught))}
              onForget={(taught) => void run(() => actForget(taught))}
            />
          )}
          {settings.controlModel && (
            <ControlModel model={settings.controlModel} saving={saving} onSave={save} onChanged={setSettings} />
          )}

          {!missing && setup}
          <SettingRow
            title={t("record.title")}
            subtitle={t("record.subtitle")}
            trailing={
              <Switch checked={settings.record} busy={saving} onChange={(record) => save({ record })} label={t("record.title")} />
            }
          />
          {settings.record && <p className="px-5 pt-3 text-[12px] leading-snug text-ink-secondary">{t("record.how")}</p>}
        </>
      )}
    </div>
  );
}

function Choices<T extends string>({
  label,
  value,
  items,
  busy,
  onChange,
}: {
  label: string;
  value: T;
  items: Array<{ value: T; label: string; hint: string; disabled?: boolean }>;
  busy: boolean;
  onChange: (value: T) => void;
}) {
  return (
    <div role="radiogroup" aria-label={label} className="mx-5 divide-y divide-subtle overflow-hidden rounded-2xl border border-subtle">
      {items.map((item) => (
        <label
          key={item.value}
          className={`flex items-start gap-3 px-4 py-3 ${item.disabled ? "opacity-50" : "cursor-pointer hover:bg-row"}`}
        >
          <input
            type="radio"
            name={label}
            className="mt-1 h-4 w-4 shrink-0 accent-flash-500"
            checked={item.value === value}
            disabled={item.disabled}
            onChange={() => {
              if (!busy) onChange(item.value);
            }}
          />
          <span className="min-w-0">
            <span className="block text-[14px] font-semibold leading-5 text-ink-text">{item.label}</span>
            <span className="block text-[12px] leading-snug text-ink-secondary">{item.hint}</span>
          </span>
        </label>
      ))}
    </div>
  );
}

/** What the person taught Do, by voice or here. Rust checks and keeps it. */
export function TaughtList({
  taught,
  saving,
  onTeach,
  onForget,
}: {
  taught: ActTaught[];
  saving: boolean;
  onTeach: (taught: ActTaught) => Promise<boolean>;
  onForget: (taught: ActTaught) => void;
}) {
  const t = useTranslations("desktop.settings.do.taught");
  const [said, setSaid] = useState("");
  const [means, setMeans] = useState("");
  return (
    <>
      <SectionTitle>{t("title")}</SectionTitle>
      <p className="-mt-1 px-5 pb-2 text-[12px] leading-snug text-ink-secondary">{t("subtitle")}</p>
      {taught.length > 0 && (
        <ul className="mx-5 divide-y divide-subtle overflow-hidden rounded-2xl border border-subtle">
          {taught.map((item) => (
            <li key={`${item.said}\n${item.means}`} className="flex items-center gap-3 px-4 py-2.5">
              <span className="min-w-0 flex-1 break-words">
                <span className="block text-[14px] font-semibold leading-5 text-ink-text">{item.said || t("always")}</span>
                <span className="block text-[12px] leading-snug text-ink-secondary">{item.means}</span>
              </span>
              <button
                type="button"
                className={PILL}
                disabled={saving}
                aria-label={t("removeItem", { what: item.said || item.means })}
                onClick={() => onForget(item)}
              >
                {t("remove")}
              </button>
            </li>
          ))}
        </ul>
      )}
      <form
        className="flex items-center gap-2 px-5 pt-3"
        onSubmit={(event) => {
          event.preventDefault();
          if (saving || !means.trim()) return;
          void onTeach({ said, means }).then((kept) => {
            if (!kept) return;
            setSaid("");
            setMeans("");
          });
        }}
      >
        <input type="text" aria-label={t("said")} placeholder={t("said")} value={said} onChange={(event) => setSaid(event.target.value)} className={FIELD} />
        <input type="text" aria-label={t("means")} placeholder={t("means")} value={means} onChange={(event) => setMeans(event.target.value)} className={FIELD} />
        <button type="submit" className={PILL} disabled={!means.trim() || saving}>{t("add")}</button>
      </form>
      <p className="px-5 pt-2 text-[12px] leading-snug text-ink-secondary">{t("hint")}</p>
    </>
  );
}

function LocalModel({
  settings,
  saving,
  onSave,
}: {
  settings: ActSettingsDto;
  saving: boolean;
  onSave: (change: ActSettingsChange) => void;
}) {
  const t = useTranslations("desktop.settings.do.brain");
  const [model, setModel] = useState(settings.localModel);
  const dirty = model.trim() !== settings.localModel;
  return (
    <SettingRow
      title={t("localApp")}
      trailing={
        <InlineSelect<ActLocalApp>
          ariaLabel={t("localApp")}
          value={settings.localApp}
          items={LOCAL_APPS}
          onChange={(localApp) => onSave({ localApp })}
        />
      }
    >
      <form
        className="flex items-center gap-2"
        onSubmit={(event) => {
          event.preventDefault();
          if (dirty && !saving) onSave({ localModel: model });
        }}
      >
        <input
          type="text"
          spellCheck={false}
          aria-label={t("localModel")}
          placeholder={t("localModelPlaceholder")}
          value={model}
          onChange={(event) => setModel(event.target.value)}
          className={FIELD}
        />
        <button type="submit" className={PILL} disabled={!dirty || saving}>{t("save")}</button>
      </form>
    </SettingRow>
  );
}

function Card({ title, children, footer }: { title: string; children: ReactNode; footer: ReactNode }) {
  return (
    <section className="mx-5 mt-3 rounded-2xl border border-subtle bg-row px-4 py-3.5" aria-label={title}>
      <h3 className="text-[15px] font-semibold text-ink-text">{title}</h3>
      <div className="mt-1.5 space-y-1.5 text-[13px] leading-snug text-ink-secondary">{children}</div>
      <div className="mt-3 flex min-h-[32px] items-center justify-end gap-3">{footer}</div>
    </section>
  );
}

/** Exactly what a task sends, and to whom, for the model chosen now. */
function DataAgreement({
  to,
  problem,
  agreed,
  taught,
  note,
  saving,
  onAgree,
}: {
  to: ActDestination | null;
  problem: string | null;
  agreed: boolean;
  /** It can be taught, and that is sent too. */
  taught: boolean;
  /** When it is sent, if not with every task. */
  note?: string;
  saving: boolean;
  onAgree: (to: ActDestination) => void;
}) {
  const t = useTranslations("desktop.settings.do.data");
  if (!to) {
    return (
      <Card title={t("title")} footer={null}>
        <p>{t("problem", { reason: problem ?? "" })}</p>
      </Card>
    );
  }
  const here = to.kind === "thisComputer";
  const recipient =
    to.kind === "claudePlan" ? t("toClaude") : to.kind === "codexPlan" ? t("toCodex") : t("toProvider", { name: to.name, host: to.host });
  return (
    <Card
      title={here ? t("titleLocal") : t("title")}
      footer={
        agreed ? (
          <span className="mr-auto text-[13px] font-medium text-status-ok">{t("agreed")}</span>
        ) : (
          <button type="button" className={AGREE} disabled={saving} onClick={() => onAgree(to)}>
            {saving ? t("saving") : t("agreeWith", { name: to.name })}
          </button>
        )
      }
    >
      {note && <p className="font-medium text-ink-text">{note}</p>}
      <p>{t(dataSentence(to), { to: recipient, app: to.name })}</p>
      {taught && !here && <p>{t("taught")}</p>}
      <p>{t("guide")}</p>
      <p>{t("voice")}</p>
      <p>
        {t("clipy")}
        {here ? "" : ` ${t("terms")}`}
      </p>
    </Card>
  );
}

/** What is downloaded, what it can do, and the button that agrees to it. */
function Helper({ settings, onChanged }: { settings: ActSettingsDto; onChanged: (next: ActSettingsDto) => void }) {
  const t = useTranslations("desktop.settings.do.driver");
  const [progress, setProgress] = useState<ActInstallProgress | "starting" | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    const unlisten = onActInstallProgress((next) => setProgress((now) => (now === null ? null : next)));
    return () => {
      void unlisten.then((stop) => stop());
    };
  }, []);
  const install = async () => {
    setProgress("starting");
    setError(null);
    try {
      onChanged(await installActDriver());
    } catch (err) {
      setError(errorText(err));
    } finally {
      setProgress(null);
    }
  };
  const progressText = () => {
    if (progress === null || progress === "starting") return t("installing");
    if (progress.stage === "checking") return t("checking");
    if (progress.stage === "unpacking") return t("unpacking");
    if (progress.stage === "downloading") {
      return progress.total
        ? t("downloading", { percent: Math.min(100, Math.floor((progress.received / progress.total) * 100)) })
        : t("downloadingUnknown");
    }
    return t("installing");
  };
  const { driver } = settings;
  return (
    <Card
      title={t("title")}
      footer={
        driver.ready ? (
          <span className="mr-auto text-[13px] font-medium text-status-ok">{t("installed", { version: driver.version })}</span>
        ) : driver.supported ? (
          <>
            <span role="status" className="sr-only">{progress !== null && progressText()}</span>
            <button type="button" className={AGREE} disabled={progress !== null} onClick={() => void install()}>
              {progress !== null ? progressText() : t("install")}
            </button>
          </>
        ) : (
          <span className="mr-auto text-[13px]">{t("unsupported")}</span>
        )
      }
    >
      <p>{t("what", { version: driver.version })}</p>
      <p>{t("can")}</p>
      {error && <Notice tone="error">{error}</Notice>}
    </Card>
  );
}

/**
 * The model that picks a control on this Mac: what it is for, how large it is
 * and where it comes from, before the button that downloads it. Only on a Mac
 * that can run it, in a build that has its libraries.
 */
export function ControlModel({
  model,
  saving,
  onSave,
  onChanged,
}: {
  model: ActControlModel;
  saving: boolean;
  onSave: (change: ActSettingsChange) => void;
  onChanged: (next: ActSettingsDto) => void;
}) {
  const t = useTranslations("desktop.settings.do.controlModel");
  const [percent, setPercent] = useState<number | null>(null);
  const [busy, setBusy] = useState<"downloading" | "removing" | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    const unlisten = onActControlModelProgress(({ received, total }) =>
      setPercent(Math.min(100, Math.floor((received / total) * 100))),
    );
    return () => {
      void unlisten.then((stop) => stop());
    };
  }, []);
  const run = async (what: "downloading" | "removing", action: () => Promise<ActSettingsDto>) => {
    setBusy(what);
    setPercent(null);
    setError(null);
    try {
      onChanged(await action());
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(null);
    }
  };
  // Also one that was started before this page was opened again.
  const downloading = busy === "downloading" || model.downloading;
  const size = (model.sizeBytes / 1e9).toFixed(1);
  const progress = percent === null ? t("starting") : t("downloading", { percent });
  const remove = (
    <button type="button" className={PILL} disabled={busy !== null || saving} onClick={() => void run("removing", removeActControlModel)}>
      {busy === "removing" ? t("removing") : t("remove")}
    </button>
  );
  return (
    <Card
      title={t("title")}
      footer={
        downloading ? (
          <>
            <span role="status" className="mr-auto text-[13px] font-medium">{progress}</span>
            <button type="button" className={PILL} onClick={() => void cancelActControlModelDownload().catch(() => {})}>{t("stop")}</button>
          </>
        ) : model.installed ? (
          <>
            <span className="mr-auto text-[13px] font-medium text-status-ok">{t("ready")}</span>
            {remove}
            {model.runs && (
              <Switch checked={model.on} busy={saving || busy !== null} onChange={(controlModel) => onSave({ controlModel })} label={t("title")} />
            )}
          </>
        ) : (
          <>
            {model.keptBytes > 0 && remove}
            {model.runs && (
              <button type="button" className={AGREE} disabled={busy !== null || saving} onClick={() => void run("downloading", downloadActControlModel)}>
                {model.keptBytes > 0 ? t("goOn") : t("download", { size })}
              </button>
            )}
          </>
        )
      }
    >
      <p>{t("choice")}</p>
      <p>{t("what")}</p>
      <p>{t("facts", { size })}</p>
      <p>
        {t("licence")}{" "}
        <button type="button" className="font-medium underline underline-offset-2" onClick={() => void open(CONTROL_MODEL_URL).catch(() => {})}>
          {t("about")}
        </button>
      </p>
      {!model.runs && <Notice tone="info">{t("needs")}</Notice>}
      {error && <Notice tone="error">{error}</Notice>}
    </Card>
  );
}

/** The two macOS permissions, asked for the way setup does: the system's own
 *  prompt first, its settings page when that was answered before. */
function Permissions() {
  const t = useTranslations("desktop.settings.do.permissions");
  const [permissions, setPermissions] = useState<DesktopPermissionsDto | null>(null);
  const refresh = useCallback(() => {
    checkDesktopPermissions().then(setPermissions).catch(() => {});
  }, []);
  useEffect(() => {
    refresh();
    window.addEventListener("focus", refresh);
    // Granted in System Settings while this page stays in view.
    const timer = window.setInterval(refresh, 2000);
    return () => {
      window.removeEventListener("focus", refresh);
      window.clearInterval(timer);
    };
  }, [refresh]);
  const allow = async (permission: DesktopPermission, denied: boolean) => {
    try {
      if (denied || !(await requestDesktopPermission(permission))) await openPrivacySettings(permission);
    } catch {
      await openPrivacySettings(permission).catch(() => {});
    }
    refresh();
  };
  const row = (permission: "accessibility" | "screen") => {
    const status = permission === "screen" ? permissions?.screenRecording : permissions?.accessibility;
    const granted = status === "granted" || status === "notNeeded";
    return (
      <SettingRow
        title={t(permission)}
        subtitle={t(`${permission}Hint`)}
        trailing={
          granted ? (
            <span className="text-[13px] font-medium text-status-ok">{t("allowed")}</span>
          ) : (
            <button type="button" className={PILL} onClick={() => void allow(permission, status === "denied")}>{t("allow")}</button>
          )
        }
      />
    );
  };
  return (
    <section aria-label={t("title")}>
      <SectionTitle>{t("title")}</SectionTitle>
      {row("accessibility")}
      {row("screen")}
    </section>
  );
}
