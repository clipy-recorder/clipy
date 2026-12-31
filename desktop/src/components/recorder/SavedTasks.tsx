import { useCallback, useEffect, useState } from "react";
import { useTranslations } from "use-intl";
import { FIELD } from "../../edition-local/LocalPreferences";
import {
  actTaskName,
  deleteSavedTask,
  getSavedTasks,
  onActSettingsChanged,
  renameSavedTask,
  runSavedTask,
  type SavedTasksDto,
} from "../../lib/bridge";
import { Notice, SectionTitle, SettingRow } from "./ui";

const LINK = "text-[13px] font-semibold text-ink-secondary hover:text-ink-text disabled:opacity-50";
const RUN =
  "shrink-0 rounded-full border border-strong px-3.5 py-1.5 text-[13px] font-semibold text-ink-text transition-colors hover:border-flash-500/50 hover:bg-flash-500/10 hover:text-flash-600 disabled:opacity-50";

function errorText(err: unknown): string {
  const text = err instanceof Error ? err.message : String(err);
  return text.replace(/^(Error:\s*)+/, "");
}

/**
 * Settings → Do → Saved tasks: run, rename and delete them, and save the one
 * that was done last. They are files on this computer (`act/saved.rs`).
 * Nothing shows before there is a task to save.
 */
export function SavedTasks() {
  const t = useTranslations("desktop.settings.do.saved");
  const [saved, setSaved] = useState<SavedTasksDto | null>(null);
  const [renaming, setRenaming] = useState<{ id: string; name: string } | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const refresh = useCallback(() => {
    getSavedTasks().then(setSaved).catch(() => {});
  }, []);
  useEffect(() => {
    refresh();
    const unlisten = onActSettingsChanged(refresh);
    return () => {
      void unlisten.then((stop) => stop());
    };
  }, [refresh]);

  const act = async (action: () => Promise<SavedTasksDto | void>) => {
    setBusy(true);
    setError(null);
    try {
      const next = await action();
      if (next) {
        setSaved(next);
        setRenaming(null);
      }
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(false);
    }
  };

  if (!saved || (saved.tasks.length === 0 && !saved.last)) return null;
  return (
    <section aria-label={t("title")}>
      <SectionTitle>{t("title")}</SectionTitle>
      <p className="-mt-1 px-5 pb-2 text-[12px] leading-snug text-ink-secondary">{t("hint")}</p>
      {error && <div className="px-5 pb-2"><Notice tone="error">{error}</Notice></div>}
      {saved.last && (
        <SettingRow
          title={t("last")}
          subtitle={saved.last}
          trailing={<button type="button" className={RUN} disabled={busy} onClick={() => void act(actTaskName)}>{t("saveLast")}</button>}
        />
      )}
      {saved.tasks.map((task) => {
        const steps = t("steps", { count: task.steps });
        const about = task.asks.length > 0 ? `${steps} ${t("asks", { fields: task.asks.join(", ") })}` : steps;
        return (
          <SettingRow
            key={task.id}
            title={task.name}
            subtitle={about}
            trailing={
              <button type="button" className={RUN} aria-label={t("runNamed", { name: task.name })} disabled={busy} onClick={() => void act(() => runSavedTask(task.id))}>
                {t("run")}
              </button>
            }
          >
            {renaming?.id === task.id ? (
              <form
                className="flex items-center gap-3"
                onSubmit={(event) => {
                  event.preventDefault();
                  void act(() => renameSavedTask(task.id, renaming.name));
                }}
              >
                <input
                  autoFocus
                  type="text"
                  maxLength={80}
                  aria-label={t("name")}
                  value={renaming.name}
                  onChange={(event) => setRenaming({ id: task.id, name: event.target.value })}
                  className={FIELD}
                />
                <button type="submit" className={RUN} disabled={busy || !renaming.name.trim()}>{t("save")}</button>
                <button type="button" className={LINK} onClick={() => setRenaming(null)}>{t("cancel")}</button>
              </form>
            ) : (
              <div className="flex gap-4">
                <button type="button" className={LINK} disabled={busy} onClick={() => setRenaming({ id: task.id, name: task.name })}>{t("rename")}</button>
                <button type="button" className={LINK} disabled={busy} onClick={() => void act(() => deleteSavedTask(task.id))}>{t("delete")}</button>
              </div>
            )}
          </SettingRow>
        );
      })}
    </section>
  );
}
