import { useCallback, useEffect, useState } from "react";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { useTranslations } from "use-intl";
import {
  getRecordingsLocation,
  openRecordingsLocation,
  setRecordingsLocation,
  type RecordingsLocationDto,
  type RecordingsVolumeDto,
} from "../lib/bridge";
import { fileManager, isWindows } from "../lib/platform";
import { InlineSelect, SettingRow } from "./recorder/ui";

/**
 * Where recordings are saved (`recordings_location.rs`): a drive from a
 * short list, or any folder. Used in three places: Settings, Video & audio
 * (`RecordingsLocationRow`), the setup window's Recordings step
 * (`RecordingsDriveChooser`) and the recorder after a take was refused for
 * lack of space (`DiskSpaceNotice`). Moving never moves old recordings; the
 * library keeps finding them where they are.
 */

// ─── Pure helpers (tested) ───────────────────────────────────────────────────

const MB = 1024 ** 2;
const GB = 1024 ** 3;
const TB = 1024 ** 4;

/** "412 GB", "3.7 GB", "1.6 TB". */
export function formatSpace(bytes: number): string {
  const mb = Math.round(bytes / MB);
  if (mb < 1024) return `${mb} MB`;
  const gbTenths = Math.round((bytes / GB) * 10);
  if (gbTenths < 1000) return `${(gbTenths / 10).toFixed(1)} GB`;
  const gb = Math.round(bytes / GB);
  if (gb < 1024) return `${gb} GB`;
  return `${(bytes / TB).toFixed(1)} TB`;
}

/** The folder picking `volume` saves to; `null` is Clipy's own folder. */
export function targetOf(volume: RecordingsVolumeDto): string | null {
  return volume.holdsDefault ? null : volume.folder;
}

function samePath(a: string, b: string): boolean {
  const clean = (path: string) => path.replace(/[\\/]+$/, "");
  return isWindows ? clean(a).toLowerCase() === clean(b).toLowerCase() : clean(a) === clean(b);
}

/** Picking `volume` would change nothing: new recordings already go there. */
export function isChosen(location: RecordingsLocationDto, volume: RecordingsVolumeDto): boolean {
  const target = targetOf(volume);
  return target === null ? location.isDefault : samePath(target, location.path);
}

/** Has room for a recording to start. */
export function hasRoom(location: RecordingsLocationDto, volume: RecordingsVolumeDto): boolean {
  return volume.freeBytes >= location.needsBytes;
}

/** The drive with the most free space that has room, or null. */
export function recommendedVolume(location: RecordingsLocationDto): RecordingsVolumeDto | null {
  const roomy = location.volumes.filter((volume) => hasRoom(location, volume));
  if (roomy.length === 0) return null;
  return roomy.reduce((best, volume) => (volume.freeBytes > best.freeBytes ? volume : best));
}

/** Another drive to offer when the current one is full, or null. */
export function betterVolume(location: RecordingsLocationDto): RecordingsVolumeDto | null {
  const others = location.volumes.filter((volume) => !isChosen(location, volume) && hasRoom(location, volume));
  if (others.length === 0) return null;
  return others.reduce((best, volume) => (volume.freeBytes > best.freeBytes ? volume : best));
}

/** The drive new recordings go to now, if it is in the list. */
export function currentVolume(location: RecordingsLocationDto): RecordingsVolumeDto | null {
  return location.volumes.find((volume) => volume.current) ?? null;
}

// ─── State ───────────────────────────────────────────────────────────────────

/** A reply with the fields this page reads; anything else (an older app
 *  without the command) leaves the row in its loading state. */
function asLocation(value: unknown): RecordingsLocationDto | null {
  const candidate = value as RecordingsLocationDto | null;
  return candidate && typeof candidate.path === "string" && Array.isArray(candidate.volumes) ? candidate : null;
}

function message(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

export function useRecordingsLocation() {
  const [location, setLocation] = useState<RecordingsLocationDto | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);

  const reload = useCallback(async () => {
    try {
      setLocation(asLocation(await getRecordingsLocation()));
    } catch (err) {
      setError(message(err));
    }
  }, []);

  useEffect(() => {
    void reload();
  }, [reload]);

  /** Saves `path` (`null`: Clipy's own folder). True when it was saved. */
  const choose = useCallback(async (path: string | null): Promise<boolean> => {
    setSaving(true);
    setError(null);
    try {
      const next = asLocation(await setRecordingsLocation(path));
      if (next) setLocation(next);
      return true;
    } catch (err) {
      setError(message(err));
      return false;
    } finally {
      setSaving(false);
    }
  }, []);

  /** The system folder picker, then `choose`. False when cancelled. */
  const chooseFolder = useCallback(async (): Promise<boolean> => {
    let picked: string | string[] | null;
    try {
      picked = await openDialog({ directory: true, multiple: false, defaultPath: location?.path });
    } catch (err) {
      setError(message(err));
      return false;
    }
    if (typeof picked !== "string") return false;
    return choose(picked);
  }, [choose, location?.path]);

  const reveal = useCallback(() => {
    openRecordingsLocation().catch((err) => setError(message(err)));
  }, []);

  return { location, error, saving, reload, choose, chooseFolder, reveal };
}

// ─── Pieces ──────────────────────────────────────────────────────────────────

function DriveIcon({ size = 28 }: { size?: number }) {
  return (
    <svg width={size} height={Math.round(size * 0.78)} viewBox="0 0 32 25" fill="none" aria-hidden="true" className="shrink-0 text-ink-secondary">
      <rect x="1" y="3" width="30" height="19" rx="3.5" stroke="currentColor" strokeWidth="1.8" />
      <path d="M1 15.5h30" stroke="currentColor" strokeWidth="1.8" />
      <circle cx="25.5" cy="18.8" r="1.3" fill="currentColor" />
    </svg>
  );
}

/** Used space, red when a recording would not have room. */
function SpaceBar({ volume, low }: { volume: RecordingsVolumeDto; low: boolean }) {
  const used = volume.totalBytes > 0 ? 1 - volume.freeBytes / volume.totalBytes : 0;
  return (
    <div className="mt-1.5 h-1.5 w-full overflow-hidden rounded-full bg-row" aria-hidden="true">
      <div
        className={`h-full rounded-full ${low ? "bg-status-error" : "bg-flash-500"}`}
        style={{ width: `${Math.min(100, Math.max(2, Math.round(used * 100)))}%` }}
      />
    </div>
  );
}

// ─── Settings, Video & audio ─────────────────────────────────────────────────

/** "Save recordings to": the folder, its drive's space, and Change. */
export function RecordingsLocationRow() {
  const t = useTranslations("desktop.recordingsLocation");
  const { location, error, saving, choose, chooseFolder, reveal } = useRecordingsLocation();
  const current = location ? currentVolume(location) : null;
  const low = location !== null && location.freeBytes !== null && location.freeBytes < location.needsBytes;

  const items: Array<{ value: string; label: string; disabled?: boolean }> = [{ value: "", label: t("change") }];
  if (location) {
    location.volumes.forEach((volume, index) => {
      const chosen = isChosen(location, volume);
      items.push({
        value: `volume:${index}`,
        label: t(chosen ? "driveChosen" : hasRoom(location, volume) ? "driveFree" : "driveLow", {
          name: volume.name,
          free: formatSpace(volume.freeBytes),
        }),
        disabled: chosen,
      });
    });
    items.push({ value: "folder", label: t("chooseFolder") });
    if (!location.isDefault && !location.volumes.some((volume) => volume.holdsDefault)) {
      items.push({ value: "default", label: t("useDefault") });
    }
    items.push({ value: "open", label: t("reveal", { app: fileManager }) });
  }

  const pick = (value: string) => {
    if (!location || saving) return;
    if (value === "folder") void chooseFolder();
    else if (value === "open") reveal();
    else if (value === "default") void choose(null);
    else if (value.startsWith("volume:")) {
      const volume = location.volumes[Number(value.slice("volume:".length))];
      if (volume && !isChosen(location, volume)) void choose(targetOf(volume));
    }
  };

  return (
    <SettingRow title={t("title")} subtitle={t("subtitle")} more={t("more")}>
      <div className="rounded-xl border border-subtle bg-canvas px-3 py-2.5">
        <div className="flex items-center gap-3">
          <DriveIcon />
          <div className="min-w-0 flex-1">
            <p className="truncate text-[13px] font-medium text-ink-text">
              {current?.name ?? (location ? t("folder") : t("loading"))}
              {location?.isDefault && <span className="ml-1.5 text-[11px] font-normal text-ink-secondary">{t("defaultTag")}</span>}
            </p>
            {location && (
              <p className="truncate font-mono text-[11px] text-ink-secondary" title={location.path}>
                {location.path}
              </p>
            )}
          </div>
          <InlineSelect<string> ariaLabel={t("changeLabel")} value="" onChange={pick} items={items} />
        </div>
        {current && <SpaceBar volume={current} low={low} />}
        {location && location.freeBytes !== null && (
          <p className={`mt-1 text-[11px] ${low ? "text-status-error" : "text-ink-secondary"}`}>
            {current
              ? t("freeOf", { free: formatSpace(location.freeBytes), total: formatSpace(current.totalBytes) })
              : t("free", { free: formatSpace(location.freeBytes) })}
            {low && ` ${t("lowHint", { needs: formatSpace(location.needsBytes) })}`}
          </p>
        )}
      </div>
      {error && <p role="alert" className="pt-2 text-[12px] text-flash-600">{error}</p>}
    </SettingRow>
  );
}

// ─── Setup window ────────────────────────────────────────────────────────────

/** The drives as a list to pick from, the choice applied at once. */
export function RecordingsDriveChooser({ state }: { state: ReturnType<typeof useRecordingsLocation> }) {
  const t = useTranslations("desktop.recordingsLocation");
  const { location, error, saving, choose, chooseFolder } = state;
  if (!location) return error ? <p role="alert" className="mt-3 text-[12px] text-flash-600">{error}</p> : null;
  const recommended = recommendedVolume(location);
  const showsChosenFolder = !location.volumes.some((volume) => isChosen(location, volume));
  return (
    <div className="mt-4">
      <div role="radiogroup" aria-label={t("title")} className="flex flex-col gap-2">
        {location.volumes.map((volume) => {
          const chosen = isChosen(location, volume);
          const roomy = hasRoom(location, volume);
          return (
            <button
              key={volume.mount}
              type="button"
              role="radio"
              aria-checked={chosen}
              disabled={saving}
              onClick={() => {
                if (!chosen) void choose(targetOf(volume));
              }}
              className={`flex items-center gap-3 rounded-xl border px-3 py-2.5 text-left transition-colors disabled:opacity-60 ${
                chosen ? "border-flash-500 bg-flash-500/5" : "border-subtle hover:bg-row"
              }`}
            >
              <span
                aria-hidden="true"
                className={`flex h-4 w-4 shrink-0 items-center justify-center rounded-full border ${chosen ? "border-flash-500" : "border-ink-secondary/50"}`}
              >
                {chosen && <span className="h-2 w-2 rounded-full bg-flash-500" />}
              </span>
              <DriveIcon size={26} />
              <span className="min-w-0 flex-1">
                <span className="flex items-center gap-2 text-[13px] font-medium text-ink-text">
                  <span className="truncate">{volume.name}</span>
                  {recommended === volume && location.volumes.length > 1 && (
                    <span className="rounded-full bg-flash-500/10 px-2 py-0.5 text-[10px] font-semibold text-flash-600">{t("recommended")}</span>
                  )}
                  {!roomy && (
                    <span className="rounded-full bg-status-error-soft px-2 py-0.5 text-[10px] font-semibold text-status-error">{t("lowTag")}</span>
                  )}
                </span>
                <SpaceBar volume={volume} low={!roomy} />
                <span className="mt-1 block text-[11px] text-ink-secondary">
                  {t("freeOf", { free: formatSpace(volume.freeBytes), total: formatSpace(volume.totalBytes) })}
                </span>
              </span>
            </button>
          );
        })}
      </div>
      <p className="mt-3 text-[12px] text-ink-secondary">
        {t(showsChosenFolder ? "folderChosen" : "folderLine")}{" "}
        <code className="font-mono text-[11px] text-ink-text">{location.path}</code>{" "}
        <button type="button" disabled={saving} onClick={() => void chooseFolder()} className="font-medium text-sheet-link hover:underline disabled:opacity-50">
          {t("chooseAnother")}
        </button>
      </p>
      {error && <p role="alert" className="mt-2 text-[12px] text-flash-600">{error}</p>}
    </div>
  );
}

// ─── Recorder, after a take was refused for space ───────────────────────────

/**
 * Shown in place of the plain error when a take could not start for lack of
 * space: offers the drive with the most room, or any folder.
 */
export function DiskSpaceNotice({
  onDismiss,
  onLayoutChange,
}: {
  onDismiss: () => void;
  onLayoutChange?: () => void;
}) {
  const t = useTranslations("desktop.recordingsLocation");
  const state = useRecordingsLocation();
  const { location, error, saving, choose, chooseFolder } = state;
  const [moved, setMoved] = useState(false);
  const better = location ? betterVolume(location) : null;
  const here = location ? currentVolume(location) : null;

  useEffect(() => {
    onLayoutChange?.();
  }, [location, moved, error, onLayoutChange]);

  return (
    <div role="alert" className="mx-4 mb-2.5 rounded-[14px] border border-status-error-line bg-status-error-soft px-3.5 py-3 text-[12px] leading-snug text-ink-text">
      {moved && location ? (
        <>
          <p className="font-semibold">{t("movedTitle")}</p>
          <p className="mt-0.5 text-ink-secondary [overflow-wrap:anywhere]">{t("movedBody", { path: location.path })}</p>
          <div className="mt-2 flex justify-end">
            <button type="button" onClick={onDismiss} className="rounded-lg bg-row px-2.5 py-1 font-medium hover:bg-row-hover">
              {t("ok")}
            </button>
          </div>
        </>
      ) : (
        <>
          <p className="font-semibold">{here ? t("fullTitleOn", { name: here.name }) : t("fullTitle")}</p>
          <p className="mt-0.5 text-ink-secondary">
            {location?.freeBytes != null && t("fullBody", { free: formatSpace(location.freeBytes), needs: formatSpace(location?.needsBytes ?? 0) })}
            {better && ` ${t("betterHas", { name: better.name, free: formatSpace(better.freeBytes) })}`}
          </p>
          <div className="mt-2 flex flex-wrap items-center gap-2">
            {better && (
              <button
                type="button"
                disabled={saving}
                onClick={() => {
                  void choose(targetOf(better)).then((ok) => ok && setMoved(true));
                }}
                className="rounded-lg bg-flash-500 px-2.5 py-1 font-semibold text-white hover:bg-flash-600 disabled:opacity-60"
              >
                {t("saveTo", { name: better.name })}
              </button>
            )}
            <button
              type="button"
              disabled={saving}
              onClick={() => {
                void chooseFolder().then((ok) => ok && setMoved(true));
              }}
              className="rounded-lg bg-row px-2.5 py-1 font-medium hover:bg-row-hover disabled:opacity-60"
            >
              {t("chooseFolder")}
            </button>
            <button type="button" onClick={onDismiss} className="ml-auto text-ink-secondary underline underline-offset-2 hover:text-ink-text">
              {t("dismiss")}
            </button>
          </div>
          {error && <p className="mt-2 text-flash-600 [overflow-wrap:anywhere]">{error}</p>}
        </>
      )}
    </div>
  );
}
