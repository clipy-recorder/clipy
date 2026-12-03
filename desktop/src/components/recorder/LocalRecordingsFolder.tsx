import { useCallback, useEffect, useState } from "react";
import { useTranslations } from "use-intl";
import {
  getLocalRecordingsFolder,
  onLocalRecordingsFolderChanged,
  pickLocalRecordingsFolder,
  resetLocalRecordingsFolder,
  type LocalRecordingsFolderDto,
} from "../../lib/bridge";
import { useLanguageChoice } from "../../lib/i18n";
import { formatBytes } from "../../vendor/i18n/format";
import { Notice, SettingRow } from "./ui";

const SECONDARY_BUTTON =
  "rounded-lg bg-row px-2.5 py-1.5 text-[12px] font-medium text-ink-text hover:bg-row-hover disabled:opacity-50";

function errorText(err: unknown): string {
  const text = err instanceof Error ? err.message : String(err);
  return text.replace(/^(Error:\s*)+/, "");
}

export function LocalRecordingsFolder() {
  const t = useTranslations("desktop.settings.recordingsFolder");
  const { locale } = useLanguageChoice();
  const [folder, setFolder] = useState<LocalRecordingsFolderDto | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [busy, setBusy] = useState<"pick" | "reset" | null>(null);
  const [statusMessage, setStatusMessage] = useState<{ tone: "ok" | "error"; text: string } | null>(null);

  const refresh = useCallback(() => {
    getLocalRecordingsFolder()
      .then((next) => {
        if (next) {
          setFolder(next);
          setLoadError(null);
        }
      })
      .catch((err) => setLoadError(errorText(err) || t("unavailable")));
  }, [t]);

  useEffect(() => {
    refresh();
    window.addEventListener("focus", refresh);
    let active = true;
    let off: (() => void) | undefined;
    void onLocalRecordingsFolderChanged((next) => {
      if (!active) return;
      setFolder(next);
      setLoadError(null);
    }).then((fn) => {
      if (active) off = fn;
      else fn();
    });
    return () => {
      active = false;
      window.removeEventListener("focus", refresh);
      off?.();
    };
  }, [refresh]);

  const chooseFolder = async () => {
    setBusy("pick");
    setStatusMessage(null);
    try {
      const next = await pickLocalRecordingsFolder();
      if (next) {
        setFolder(next);
        setLoadError(null);
        setStatusMessage({ tone: "ok", text: t("saved") });
      }
    } catch (err) {
      setStatusMessage({ tone: "error", text: errorText(err) });
      refresh();
    } finally {
      setBusy(null);
    }
  };

  const restoreDefault = async () => {
    setBusy("reset");
    setStatusMessage(null);
    try {
      const next = await resetLocalRecordingsFolder();
      setFolder(next);
      setLoadError(null);
      setStatusMessage({ tone: "ok", text: t("restored") });
    } catch (err) {
      setStatusMessage({ tone: "error", text: errorText(err) });
      refresh();
    } finally {
      setBusy(null);
    }
  };

  const showRestore = Boolean(folder && (folder.isCustom || folder.issue?.kind === "config_corrupt"));

  return (
    <SettingRow title={t("title")} subtitle={t("subtitle")}>
      <div className="space-y-2.5">
        {folder ? (
          <div className="rounded-xl border border-subtle bg-row px-3 py-2.5">
            <div className="flex flex-wrap items-center gap-2">
              <span className="rounded-md bg-surface px-2 py-0.5 text-[11px] font-semibold text-ink-secondary">
                {folder.isCustom ? t("customBadge") : t("defaultBadge")}
              </span>
              {folder.availableBytes !== null && (
                <span className="text-[11px] text-ink-secondary">
                  {t("freeSpace", { size: formatBytes(locale, folder.availableBytes) })}
                </span>
              )}
            </div>
            <p
              className="mt-1.5 select-all break-all font-mono text-[12px] leading-snug text-ink-text"
              title={folder.path}
            >
              {folder.path}
            </p>
          </div>
        ) : (
          <p role={loadError ? "alert" : "status"} className="text-[12px] text-ink-secondary">
            {loadError ?? t("loading")}
          </p>
        )}

        {folder?.issue && <Notice tone="error">{folder.issue.message}</Notice>}

        <div className="flex flex-wrap items-center gap-2">
          <button
            type="button"
            disabled={busy !== null}
            onClick={() => void chooseFolder()}
            className="rounded-lg bg-flash-500 px-3 py-1.5 text-[12px] font-semibold text-white transition-colors hover:bg-flash-600 disabled:opacity-50"
          >
            {busy === "pick" ? t("choosing") : t("choose")}
          </button>
          {showRestore && (
            <button
              type="button"
              disabled={busy !== null}
              onClick={() => void restoreDefault()}
              className={SECONDARY_BUTTON}
            >
              {busy === "reset" ? t("restoring") : t("restoreDefault")}
            </button>
          )}
        </div>

        {statusMessage && (
          <p
            role={statusMessage.tone === "error" ? "alert" : "status"}
            className={`text-[12px] leading-snug [overflow-wrap:anywhere] ${
              statusMessage.tone === "error" ? "text-status-error" : "text-status-ok"
            }`}
          >
            {statusMessage.text}
          </p>
        )}
      </div>
    </SettingRow>
  );
}
