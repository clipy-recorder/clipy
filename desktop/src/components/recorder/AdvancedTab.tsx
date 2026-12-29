import { useEffect, useState } from "react";
import { useTranslations } from "use-intl";
import {
  getAdvancedSettings,
  getFreshResetInfo,
  getTipsSettings,
  onAdvancedSettingsChanged,
  onTipsSettingsChanged,
  previewTip,
  resetTips,
  resetToFreshInstall,
  setAdvancedSettings,
  setTipsEnabled,
  type AdvancedSettingsDto,
  type FreshResetInfoDto,
  type TipsSettingsDto,
} from "../../lib/bridge";
import { LOCAL_EDITION } from "../../lib/edition";
import { deviceName, isLinux, isMacOS } from "../../lib/platform";
import { SectionTitle, SettingRow, Switch } from "./ui";

/** An action's error, without the "Error: " a rejection carries. */
function errorText(err: unknown): string {
  const text = err instanceof Error ? err.message : String(err);
  return text.replace(/^(Error:\s*)+/, "");
}

/** Same look as the other small buttons in Settings (Sign out). */
const PILL =
  "shrink-0 rounded-full border border-strong px-3.5 py-1.5 text-[13px] font-semibold text-ink-text transition-colors hover:border-flash-500/50 hover:bg-flash-500/10 hover:text-flash-600 disabled:opacity-50";

/**
 * localStorage keys a reset keeps: what the app learned about this install
 * (which package it is, the server's switches), not about the person. Both
 * are read again at launch.
 */
export const KEPT_STORAGE_KEYS: readonly string[] = ["clipy:github-install", "clipy:desktop-config"];

/** The webview's own keys a reset removes (the guest choice, the language,
 *  dismissed cards), in the order given. */
export function storageKeysToClear(keys: readonly string[]): string[] {
  return keys.filter((key) => !KEPT_STORAGE_KEYS.includes(key));
}

/** "talkHandsFree" → "Talk hands free", for a tip whose copy is missing. */
/**
 * The settings after the Advanced mode switch changes. Turning it on turns
 * on all three options under it (Clipy's controls, the clipboard picker and
 * the debug overlay); each can then be turned off on its own.
 * Turning it off leaves them as they are; they do nothing while it is
 * off, and the next time it is turned on they all come back on.
 */
export function withAdvancedMode(settings: AdvancedSettingsDto, enabled: boolean): AdvancedSettingsDto {
  return enabled
    ? { ...settings, enabled: true, recordControls: true, recordClipboard: true, debugOverlay: true }
    : { ...settings, enabled: false };
}

export function tipFallbackTitle(id: string): string {
  const words = id.replace(/([a-z])([A-Z])/g, "$1 $2").toLowerCase();
  return words.charAt(0).toUpperCase() + words.slice(1);
}

/** Every webview of the app shares one origin, so this clears them all. */
function clearWebviewStorage(): Array<[string, string]> {
  const removed: Array<[string, string]> = [];
  try {
    const keys = Array.from({ length: localStorage.length }, (_, i) => localStorage.key(i)).filter(
      (key): key is string => key !== null,
    );
    for (const key of storageKeysToClear(keys)) {
      const value = localStorage.getItem(key);
      if (value !== null) removed.push([key, value]);
      localStorage.removeItem(key);
    }
  } catch {
    // Storage blocked: nothing kept there to clear.
  }
  return removed;
}

function restoreWebviewStorage(removed: Array<[string, string]>): void {
  try {
    for (const [key, value] of removed) localStorage.setItem(key, value);
  } catch {
    // Storage blocked.
  }
}

const sleep = (ms: number) => new Promise<void>((resolve) => window.setTimeout(resolve, ms));

/**
 * Settings → Advanced: puts Clipy's own windows and a debug overlay into
 * recordings, for when someone shows a problem with Clipy itself. Rust owns the values
 * (`capture_visibility.rs`) and refuses a change during a recording, so the
 * error from a refused change is shown here. Below them, and not tied to the
 * Advanced mode switch: tips (`tips.rs`) and "Start over as a new user"
 * (`fresh_reset.rs`).
 */
export function AdvancedTab() {
  const t = useTranslations("desktop.settings.advanced");
  const [settings, setSettings] = useState<AdvancedSettingsDto | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let active = true;
    const refresh = () => {
      getAdvancedSettings()
        .then((next) => {
          if (active) setSettings(next);
        })
        .catch((err: unknown) => {
          if (active) setError(errorText(err));
        });
    };
    refresh();
    const unlisten = onAdvancedSettingsChanged((next) => {
      if (active) setSettings(next);
    });
    window.addEventListener("focus", refresh);
    return () => {
      active = false;
      window.removeEventListener("focus", refresh);
      void unlisten.then((stop) => stop());
    };
  }, []);

  const save = async (next: AdvancedSettingsDto) => {
    setSaving(true);
    setError(null);
    try {
      setSettings(await setAdvancedSettings(next));
    } catch (err) {
      setError(errorText(err));
    } finally {
      setSaving(false);
    }
  };

  const enabled = settings?.enabled ?? false;
  const recordControls = settings?.recordControls ?? false;
  const recordClipboard = settings?.recordClipboard ?? false;
  const debugOverlay = settings?.debugOverlay ?? false;
  const loaded = settings !== null;

  return (
    <div>
      <p className="px-5 pb-1 pt-4 text-[12px] leading-snug text-ink-secondary">{t("intro")}</p>
      {error && <ErrorLine text={error} />}
      <SettingRow
        icon="bug"
        title={t("mode.title")}
        subtitle={t("mode.subtitle")}
        trailing={
          <Switch
            checked={enabled}
            busy={saving}
            disabled={!loaded}
            onChange={(v) => settings && void save(withAdvancedMode(settings, v))}
            label={t("mode.title")}
          />
        }
      />
      <SettingRow
        title={t("controls.title")}
        subtitle={isLinux ? t("controls.linux") : t("controls.subtitle")}
        disabled={!enabled || isLinux}
        trailing={
          <Switch
            checked={enabled && (isLinux || recordControls)}
            busy={saving}
            disabled={!loaded || !enabled || isLinux}
            onChange={(v) => settings && void save({ ...settings, recordControls: v })}
            label={t("controls.title")}
          />
        }
      />
      <SettingRow
        title={t("clipboard.title")}
        subtitle={isLinux ? t("clipboard.linux") : t("clipboard.subtitle")}
        disabled={!enabled}
        trailing={
          <Switch
            checked={enabled && recordClipboard}
            busy={saving}
            disabled={!loaded || !enabled}
            onChange={(v) => settings && void save({ ...settings, recordClipboard: v })}
            label={t("clipboard.title")}
          />
        }
      />
      <SettingRow
        title={t("overlay.title")}
        subtitle={t("overlay.subtitle")}
        more={t("overlay.more")}
        disabled={!enabled}
        trailing={
          <Switch
            checked={enabled && debugOverlay}
            busy={saving}
            disabled={!loaded || !enabled}
            onChange={(v) => settings && void save({ ...settings, debugOverlay: v })}
            label={t("overlay.title")}
          />
        }
      />
      <p className="px-5 pt-3 text-[12px] leading-snug text-ink-secondary">
        {isMacOS ? t("footer.mac") : t("footer.other")}
      </p>
      <TipsSection />
      <StartOverSection />
    </div>
  );
}

function ErrorLine({ text }: { text: string }) {
  return (
    <div role="alert" className="mx-5 mt-2 rounded-xl bg-flash-50 px-3 py-2 text-[12px] leading-snug text-flash-600">
      {text}
    </div>
  );
}

/** Reads `desktop.tips.<id>.title`, written by the tip card's copy. */
type LooseTranslator = ((key: string) => string) & { has: (key: string) => boolean };

function TipsSection() {
  const t = useTranslations("desktop.settings.advanced.tips");
  const tDesktop = useTranslations("desktop") as unknown as LooseTranslator;
  const [tips, setTips] = useState<TipsSettingsDto | null>(null);
  const [busy, setBusy] = useState(false);
  const [resetDone, setResetDone] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let active = true;
    const refresh = () => {
      getTipsSettings()
        .then((next) => {
          if (active) setTips(next);
        })
        .catch((err: unknown) => {
          if (active) setError(errorText(err));
        });
    };
    refresh();
    const unlisten = onTipsSettingsChanged((next) => {
      if (active) setTips(next);
    });
    window.addEventListener("focus", refresh);
    return () => {
      active = false;
      window.removeEventListener("focus", refresh);
      void unlisten.then((stop) => stop());
    };
  }, []);

  const run = async (action: () => Promise<TipsSettingsDto | void>, after?: () => void) => {
    setBusy(true);
    setError(null);
    try {
      const next = await action();
      if (next) setTips(next);
      after?.();
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(false);
    }
  };

  const title = (id: string) => {
    const key = `tips.${id}.title`;
    try {
      if (tDesktop.has(key)) return tDesktop(key);
    } catch {
      // Copy not in this build yet.
    }
    return tipFallbackTitle(id);
  };

  const loaded = tips !== null;
  const seen = new Set(tips?.seen ?? []);

  return (
    <section aria-labelledby="advanced-tips">
      <div id="advanced-tips">
        <SectionTitle>{t("title")}</SectionTitle>
      </div>
      {error && <ErrorLine text={error} />}
      <SettingRow
        icon="bulb"
        title={t("show.title")}
        subtitle={t("show.subtitle")}
        trailing={
          <Switch
            checked={tips?.enabled ?? true}
            busy={busy}
            disabled={!loaded}
            onChange={(v) => void run(() => setTipsEnabled(v))}
            label={t("show.title")}
          />
        }
      />
      <SettingRow
        title={t("reset.title")}
        subtitle={resetDone ? t("reset.done") : t("reset.subtitle")}
        trailing={
          <button
            type="button"
            className={PILL}
            disabled={!loaded || busy}
            onClick={() => void run(resetTips, () => setResetDone(true))}
          >
            {t("reset.button")}
          </button>
        }
      />
      <SettingRow title={t("preview.title")} subtitle={t("preview.subtitle")}>
        <ul className="divide-y divide-subtle overflow-hidden rounded-2xl bg-row">
          {(tips?.all ?? []).map((id) => (
            <li key={id} className="flex items-center gap-3 px-4 py-2.5">
              <span className="min-w-0 flex-1 truncate text-[14px] text-ink-text">{title(id)}</span>
              {seen.has(id) && (
                <span className="flex shrink-0 items-center gap-1 text-[12px] text-ink-muted">
                  <svg aria-hidden width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.4" strokeLinecap="round" strokeLinejoin="round">
                    <path d="M5 12.5l4.5 4.5L19 7.5" />
                  </svg>
                  {t("preview.seen")}
                </span>
              )}
              <button
                type="button"
                className={PILL}
                disabled={busy}
                aria-label={`${t("preview.button")}: ${title(id)}`}
                onClick={() => void run(() => previewTip(id))}
              >
                {t("preview.button")}
              </button>
            </li>
          ))}
        </ul>
      </SettingRow>
    </section>
  );
}

function StartOverSection() {
  const t = useTranslations("desktop.settings.advanced.startOver");
  const [info, setInfo] = useState<FreshResetInfoDto | null>(null);
  const [confirming, setConfirming] = useState(false);
  const [working, setWorking] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let active = true;
    const refresh = () => {
      getFreshResetInfo()
        .then((next) => {
          if (active) setInfo(next);
        })
        .catch(() => {
          // The confirmation still works without the folder's name.
        });
    };
    refresh();
    window.addEventListener("focus", refresh);
    // A recording or upload can start or finish while this is open.
    const timer = window.setInterval(refresh, 3000);
    return () => {
      active = false;
      window.removeEventListener("focus", refresh);
      window.clearInterval(timer);
    };
  }, []);

  const blocked = info?.blocked ?? false;

  const startOver = async () => {
    setWorking(true);
    setError(null);
    let removed: Array<[string, string]> = [];
    try {
      const now = await getFreshResetInfo();
      setInfo(now);
      if (now.blocked) {
        setError(t("blocked"));
        setWorking(false);
        return;
      }
      // The webview keeps a little state of its own ("Use without an
      // account", the language, dismissed cards). Cleared here, then a short
      // wait so it is written to disk before the app restarts.
      removed = clearWebviewStorage();
      await sleep(800);
      await resetToFreshInstall();
      // Clipy restarts now; keep "Resetting…" until it does.
    } catch (err) {
      restoreWebviewStorage(removed);
      const now = await getFreshResetInfo().catch(() => null);
      if (now) setInfo(now);
      setError(now?.blocked ? t("blocked") : errorText(err));
      setWorking(false);
    }
  };

  const resetItems = [
    ...(LOCAL_EDITION ? [] : [t("confirm.reset.signOut")]),
    t("confirm.reset.settings"),
    t("confirm.reset.setup"),
    t("confirm.reset.tips"),
    t("confirm.reset.history"),
    t("confirm.reset.dictionary", { device: deviceName }),
    t("confirm.reset.keys"),
  ];
  const keepItems = [
    info?.recordingsFolder
      ? t("confirm.keep.recordings", { folder: info.recordingsFolder })
      : t("confirm.keep.recordingsUnknown"),
    t("confirm.keep.retention"),
    t("confirm.keep.models"),
  ];

  return (
    <section aria-labelledby="advanced-start-over">
      <div id="advanced-start-over">
        <SectionTitle>{t("title")}</SectionTitle>
      </div>
      <SettingRow
        icon="trash"
        title={t("row.title")}
        subtitle={blocked ? t("blocked") : t("row.subtitle")}
        disabled={blocked && !confirming}
        trailing={
          confirming ? undefined : (
            <button
              type="button"
              className={PILL}
              disabled={blocked || info === null}
              aria-expanded={confirming}
              onClick={() => {
                setError(null);
                setConfirming(true);
              }}
            >
              {t("row.button")}
            </button>
          )
        }
      >
        {confirming && (
          <div className="rounded-2xl border border-subtle bg-row px-4 py-3.5">
            <div className="text-[15px] font-semibold text-ink-text">{t("confirm.title")}</div>
            <div className="mt-3 text-[12px] font-semibold uppercase tracking-[0.08em] text-ink-muted">
              {t("confirm.resetHeading")}
            </div>
            <ul className="mt-1.5 space-y-1 text-[13px] leading-snug text-ink-text">
              {resetItems.map((item) => (
                <li key={item} className="flex gap-2">
                  <span aria-hidden className="text-flash-600">•</span>
                  <span>{item}</span>
                </li>
              ))}
            </ul>
            <div className="mt-3 text-[12px] font-semibold uppercase tracking-[0.08em] text-ink-muted">
              {t("confirm.keepHeading")}
            </div>
            <ul className="mt-1.5 space-y-1 text-[13px] leading-snug text-ink-text">
              {keepItems.map((item) => (
                <li key={item} className="flex gap-2">
                  <span aria-hidden className="text-status-ok">•</span>
                  <span className="min-w-0 break-words">{item}</span>
                </li>
              ))}
            </ul>
            {error && (
              <div role="alert" className="mt-3 rounded-xl bg-flash-50 px-3 py-2 text-[12px] leading-snug text-flash-600">
                {error}
              </div>
            )}
            <div className="mt-4 flex justify-end gap-2">
              <button
                type="button"
                className={PILL}
                disabled={working}
                onClick={() => {
                  setConfirming(false);
                  setError(null);
                }}
              >
                {t("confirm.cancel")}
              </button>
              <button
                type="button"
                disabled={working || blocked}
                onClick={() => void startOver()}
                className="shrink-0 rounded-full bg-status-error px-3.5 py-1.5 text-[13px] font-semibold text-white transition-colors hover:opacity-90 disabled:opacity-50"
              >
                {working ? t("confirm.working") : t("confirm.confirm")}
              </button>
            </div>
          </div>
        )}
      </SettingRow>
      {error && !confirming && <ErrorLine text={error} />}
    </section>
  );
}
