import { useEffect, useState } from "react";
import { useTranslations } from "use-intl";
import { getLocalRetentionDays, setLocalRetentionDays, type LocalLibraryRowDto } from "../../lib/bridge";
import { RETENTION_CHOICES, clearedByRetention } from "../../lib/localRetention";
import { isWindows } from "../../lib/platform";
import { InlineSelect } from "../recorder/ui";

/** How long recordings stay, at the foot of the library list. Settings, Preferences has the same choice. */
export function RetentionControl({ rows, onChanged }: { rows: LocalLibraryRowDto[]; onChanged: () => void }) {
  const t = useTranslations("desktop.library.retention");
  const tSettings = useTranslations("desktop.settings.retention");
  const [days, setDays] = useState<number | null>(null);
  const [asking, setAsking] = useState<{ days: number; count: number } | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    const read = () => void getLocalRetentionDays().then(setDays).catch(() => {});
    read();
    window.addEventListener("focus", read);
    return () => window.removeEventListener("focus", read);
  }, []);

  if (days === null) return null;

  const save = async (next: number) => {
    setAsking(null);
    setError(null);
    try {
      await setLocalRetentionDays(next);
      setDays(next);
      onChanged();
    } catch (err) {
      setError(String(err));
    }
  };
  const choose = (next: number) => {
    const count = clearedByRetention(rows, days, next, Date.now());
    if (count > 0) setAsking({ days: next, count });
    else void save(next);
  };

  return (
    <div className="shrink-0 border-t border-subtle px-5 py-2.5">
      <div className="flex items-center justify-between gap-2">
        <span className="min-w-0 text-[12.5px] font-medium text-ink-secondary" title={tSettings("subtitle")}>{t("label")}</span>
        <span className="shrink-0 [&_span]:text-[13px]">
          <InlineSelect<string>
            ariaLabel={tSettings("title")}
            value={String(days)}
            onChange={(value) => choose(Number(value))}
            items={RETENTION_CHOICES.map((value) => ({
              value: String(value),
              label: value === 0 ? tSettings("never") : tSettings("days", { days: value }),
            }))}
          />
        </span>
      </div>
      {asking && (
        <div role="alertdialog" aria-label={tSettings("title")} className="mt-2 rounded-xl border border-status-error-line bg-status-error-soft px-3 py-2.5 text-[12.5px] leading-snug text-status-error">
          <p>{t(isWindows ? "confirmWindows" : "confirm", { count: asking.count, days: asking.days })}</p>
          <div className="mt-2 flex justify-end gap-1.5">
            <button type="button" onClick={() => setAsking(null)} className="rounded-full px-3 py-1 font-medium hover:bg-black/5">{t("cancel")}</button>
            <button type="button" onClick={() => void save(asking.days)} className="rounded-full bg-status-error px-3 py-1 font-semibold text-white hover:opacity-90">{t("apply")}</button>
          </div>
        </div>
      )}
      {error && <p role="alert" className="mt-1.5 text-[12px] text-status-error">{error}</p>}
    </div>
  );
}
