import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { TipMascot } from "../components/TipMascot";
import { open } from "@tauri-apps/plugin-shell";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useFormatter, useTranslations } from "use-intl";
import { ClipyMark } from "../components/ClipyWordmark";
import { LocalGenerate } from "../components/LocalGenerate";
import { UploadToClipy } from "../components/UploadToClipy";
import { RecordingTitle } from "../components/library/RecordingTitle";
import { RetentionControl } from "../components/library/RetentionControl";
import { Icon, type IconName } from "../components/recorder/ui";
import {
  actGuideRecording,
  exportLocalRecordingZip,
  listLocalLibrary,
  onLocalLibrarySelect,
  onLocalRecordingRenamed,
  readLocalRecording,
  revealLocalRecordingFile,
  saveLocalRecordingVideo,
  searchLocalLibrary,
  type LocalLibraryRowDto,
  type LocalRecordingDto,
} from "../lib/bridge";
import { formatLocalRecordingBytes } from "../lib/byteSize";
import { LOCAL_EDITION } from "../lib/edition";
import { byPlatform, deviceName, isMacOS, isWindows } from "../lib/platform";
import { canExportLocal, suggestedName } from "../lib/localExport";
import { isImeComposing } from "../lib/hotkey";
import { followSystemLook } from "../lib/recorderLook";
import { groupTranscriptLines } from "../lib/transcriptLines";
import { useRecordingVideoSrc } from "../lib/recordingVideo";

/**
 * The Local library window (`#library`): every local recording on this Mac
 * or PC, the desktop counterpart of the Chrome extension's Local library.
 * The list on the left, the selected recording on the right: player, key
 * moments, transcript, and the ways to get it out (Copy AREC path for an
 * agent, Save video… and Export as ZIP… for a person), and to rename, keep
 * or delete it. Nothing here uploads anything.
 */

const POLL_MS = 2500;
/** Uploaded recordings live on the website, as the recorder's Library button opens. */
export const CLOUD_LIBRARY_URL = "https://clipy.online/videos";
const DAY_MS = 24 * 60 * 60 * 1000;

type Status = "ready" | "processing" | "failed" | "recording";

function statusOf(row: { stage: string }): Status {
  if (row.stage === "ready") return "ready";
  if (row.stage === "failed") return "failed";
  if (row.stage === "recording") return "recording";
  return "processing";
}

export function clock(ms: number): string {
  const total = Math.max(0, Math.round(ms / 1000));
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}` : `${m}:${String(s).padStart(2, "0")}`;
}

export { suggestedName } from "../lib/localExport";

/**
 * Lower case, curly quotes made straight, white space collapsed. Rust's
 * `normalize_search` (`local/library.rs`) does the same; keep them in step.
 */
export function normalizeSearch(text: string): string {
  return text
    .replace(/[‘’ʼ]/g, "'")
    .replace(/[“”]/g, '"')
    .toLowerCase()
    .split(/\s+/)
    .filter(Boolean)
    .join(" ");
}

/** The words of a search, as both sides number them. */
function searchWords(query: string): string[] {
  return normalizeSearch(query).split(" ").filter(Boolean);
}

/**
 * Does the row match every word of the search. Each word may be in what the
 * row shows (its title, the first words of the transcript, and `shown`: the
 * time and day the list names it by) or in `found`, the positions of the
 * words Rust found in the whole transcript and key moments
 * (`searchLocalLibrary`), since the polled list does not carry them. A query
 * can mix the two: "today safari".
 */
export function matchesQuery(
  row: LocalLibraryRowDto,
  query: string,
  shown = "",
  found: ReadonlySet<number> = new Set(),
): boolean {
  const words = searchWords(query);
  if (words.length === 0) return true;
  const haystack = normalizeSearch(`${row.title ?? ""} ${row.preview ?? ""} ${shown}`);
  return words.every((word, at) => found.has(at) || haystack.includes(word));
}

/** How long typing has to pause before the whole-library search runs. */
const SEARCH_DEBOUNCE_MS = 150;

/**
 * What the whole-library search can match changes when a recording is
 * added, removed, or gets its transcript or moments (its stage, moment count
 * or update time moves), so the search runs again on any of those.
 */
export function searchRevision(rows: LocalLibraryRowDto[] | null): string {
  return (rows ?? [])
    .map((row) => `${row.id}:${row.stage}:${row.momentCount}:${row.updatedAtMs}:${row.preview?.length ?? 0}`)
    .join("|");
}

/**
 * For each recording the whole-library search found words in, the positions
 * of those words; null while it has not answered for this exact query (or
 * there is none). Runs again when `revision` changes, so a take that finishes
 * transcribing during a search is found too, and keeps the last answer for
 * the query meanwhile. A failed search leaves only what the rows themselves
 * match.
 */
export function useLibrarySearch(
  query: string,
  revision: string,
): { hits: Map<string, Set<number>> | null; pending: boolean } {
  const [result, setResult] = useState<{ query: string; hits: Map<string, Set<number>> } | null>(null);
  const [failed, setFailed] = useState<string | null>(null);
  const trimmed = normalizeSearch(query);
  useEffect(() => {
    if (!trimmed) return;
    let live = true;
    const timer = window.setTimeout(() => {
      searchLocalLibrary(trimmed)
        .then((found) => {
          if (live) setResult({ query: trimmed, hits: new Map(found.map((hit) => [hit.id, new Set(hit.words)])) });
        })
        .catch(() => {
          if (live) setFailed(trimmed);
        });
    }, SEARCH_DEBOUNCE_MS);
    return () => {
      live = false;
      window.clearTimeout(timer);
    };
  }, [trimmed, revision]);
  if (!trimmed) return { hits: null, pending: false };
  if (result?.query === trimmed) return { hits: result.hits, pending: false };
  return { hits: null, pending: failed !== trimmed };
}

function fileName(path: string): string {
  return path.split(/[\\/]/).pop() ?? path;
}

/**
 * The selected recording: from the URL Rust opened the window with, then
 * from `local-library:select` when another surface asks for one.
 * `onExternal` runs for those requests, so the page can clear a search
 * that would hide the recording asked for.
 */
function useSelectedId(onExternal: () => void): [string | null, (id: string) => void] {
  const [id, setId] = useState<string | null>(() => {
    const params = new URLSearchParams(window.location.hash.split("?")[1] ?? "");
    return params.get("id");
  });
  const external = useRef(onExternal);
  external.current = onExternal;
  useEffect(() => {
    let active = true;
    let off: (() => void) | undefined;
    void onLocalLibrarySelect((next) => {
      external.current();
      setId(next);
    }).then((fn) => {
      if (active) off = fn;
      else fn();
    });
    return () => {
      active = false;
      off?.();
    };
  }, []);
  return [id, setId];
}

type RowPatch = Partial<Pick<LocalLibraryRowDto, "title" | "kept">>;

export function useRows(): {
  rows: LocalLibraryRowDto[] | null;
  error: string | null;
  refresh: () => void;
  /** Shows a change at once; the next listing confirms it. */
  patch: (id: string, change: RowPatch) => void;
} {
  const [rows, setRows] = useState<LocalLibraryRowDto[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const seq = useRef(0);
  const scanning = useRef(false);
  const refresh = useCallback(() => {
    const mine = ++seq.current;
    scanning.current = true;
    listLocalLibrary()
      .then((next) => {
        if (mine !== seq.current) return;
        setRows(next);
        setError(null);
      })
      .catch((err) => {
        if (mine === seq.current) setError(String(err));
      })
      .finally(() => {
        if (mine === seq.current) scanning.current = false;
      });
  }, []);
  useEffect(() => {
    refresh();
    const timer = window.setInterval(() => {
      // A slow scan still needs to finish to populate the library. Another poll
      // would supersede it before its response can be applied.
      if (!scanning.current) refresh();
    }, POLL_MS);
    window.addEventListener("focus", refresh);
    return () => {
      window.clearInterval(timer);
      window.removeEventListener("focus", refresh);
    };
  }, [refresh]);
  const patch = useCallback((id: string, change: RowPatch) => {
    // Drop a listing still in flight: it may have been read before the change.
    seq.current += 1;
    scanning.current = false;
    setRows((prev) => prev?.map((row) => (row.id === id ? { ...row, ...change } : row)) ?? prev);
  }, []);
  // A title Clipy wrote after processing, or a rename in another window.
  useEffect(() => {
    let active = true;
    let off: (() => void) | undefined;
    void onLocalRecordingRenamed(({ id, title }) => patch(id, { title })).then((fn) => {
      if (active) off = fn;
      else fn();
    });
    return () => {
      active = false;
      off?.();
    };
  }, [patch]);
  return { rows, error, refresh, patch };
}

export default function Library() {
  const t = useTranslations("desktop.library");
  const format = useFormatter();
  const { rows, error, refresh, patch } = useRows();
  const [query, setQuery] = useState("");
  const [selectedId, setSelectedId] = useSelectedId(() => setQuery(""));
  const searchRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => followSystemLook(), []);
  useEffect(() => {
    document.title = t("title");
  }, [t]);

  const revision = useMemo(() => searchRevision(rows), [rows]);
  const search = useLibrarySearch(query, revision);
  const visible = useMemo(
    () =>
      (rows ?? []).filter((row) => {
        const shown = `${shownTime(format, row.recordedAtMs)} ${dayLabel(t, format, row.recordedAtMs)}`;
        return matchesQuery(row, query, shown, search.hits?.get(row.id));
      }),
    [rows, query, search.hits, format, t],
  );
  const selected = visible.find((row) => row.id === selectedId) ?? visible[0] ?? null;
  // Stay on the recording that is open: without this, a take that finishes
  // while the window is up becomes the first row and replaces it.
  const firstId = query ? null : (visible[0]?.id ?? null);
  const gone = rows !== null && selectedId !== null && !rows.some((row) => row.id === selectedId);
  const seen = useRef<string | null>(null);
  useEffect(() => {
    if (selectedId && !gone) seen.current = selectedId;
    // One asked for before the list has it is waited for; one that was here
    // and went (deleted, expired) gives way to the first.
    const left = gone && seen.current === selectedId;
    if ((selectedId === null || left) && firstId) {
      // It is in the list now, even if the next listing lands first.
      seen.current = firstId;
      setSelectedId(firstId);
    }
  }, [selectedId, gone, firstId, setSelectedId]);
  const total = (rows ?? []).reduce((sum, row) => sum + row.bytes, 0);

  // ↑ ↓ walk the list, ⌘F / Ctrl+F searches, Esc clears the search.
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      const typing = event.target instanceof HTMLInputElement || event.target instanceof HTMLTextAreaElement;
      if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "f") {
        event.preventDefault();
        searchRef.current?.focus();
        searchRef.current?.select();
        return;
      }
      if (event.key === "Escape" && event.target === searchRef.current && query && !isImeComposing(event)) {
        setQuery("");
        return;
      }
      if (typing || event.metaKey || event.ctrlKey || event.altKey) return;
      if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
      // Only from the list, or with nothing focused: the arrows belong to
      // the player (volume) and anything else that has focus.
      const target = event.target instanceof Element ? event.target : null;
      if (target && target !== document.body && !target.closest("[data-library-list]")) return;
      if (visible.length === 0) return;
      event.preventDefault();
      const at = selected ? visible.findIndex((row) => row.id === selected.id) : -1;
      const next = event.key === "ArrowDown" ? Math.min(visible.length - 1, at + 1) : Math.max(0, at - 1);
      setSelectedId(visible[next].id);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [visible, selected, query, setSelectedId]);

  return (
    <main className="flex h-screen flex-col overflow-hidden bg-canvas text-ink-text">
      <header
        data-tauri-drag-region
        className={`flex h-[60px] shrink-0 items-center gap-4 border-b border-subtle bg-surface/80 pr-5 backdrop-blur ${isMacOS ? "pl-[88px]" : "pl-5"}`}
      >
        <div data-tauri-drag-region className="flex min-w-0 items-center gap-3">
          <ClipyMark size={26} />
          <div data-tauri-drag-region className="min-w-0">
            <h1 data-tauri-drag-region className="text-[15px] font-semibold leading-tight">{t("title")}</h1>
            {rows && (
              <p data-tauri-drag-region className="truncate text-[12px] text-ink-secondary">
                {t("subtitle", { count: rows.length, size: formatLocalRecordingBytes(total), device: deviceName })}
              </p>
            )}
          </div>
        </div>
        <div data-tauri-drag-region className="flex-1" />
        <label className="relative flex w-[300px] items-center">
          <Icon name="search" size={16} className="pointer-events-none absolute left-3 text-ink-muted" />
          <input
            ref={searchRef}
            type="search"
            autoCorrect="off"
            autoCapitalize="off"
            spellCheck={false}
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            placeholder={t("search")}
            aria-label={t("search")}
            className="h-9 w-full rounded-full border border-subtle bg-row pl-9 pr-12 text-[13px] text-ink-text outline-none transition-colors placeholder:text-ink-muted focus:border-flash-500/60 focus:bg-surface"
          />
          <kbd className="pointer-events-none absolute right-3 rounded border border-subtle px-1.5 text-[10.5px] font-medium text-ink-muted">
            {isMacOS ? "⌘F" : "Ctrl F"}
          </kbd>
        </label>
      </header>

      {error && !rows && (
        <div className="m-6 rounded-xl border border-status-error-line bg-status-error-soft px-4 py-3 text-[13px] text-status-error">{error}</div>
      )}
      {rows && rows.length === 0 && <EmptyState />}
      {rows && rows.length > 0 && (
        <div className="grid min-h-0 flex-1 grid-cols-[340px_minmax(0,1fr)]">
          <RecordingList
            rows={visible}
            all={rows}
            onChanged={refresh}
            query={query}
            searching={search.pending}
            selectedId={selected?.id ?? null}
            onSelect={setSelectedId}
            format={format}
          />
          <section className="min-w-0 overflow-y-auto">
            {selected ? (
              <RecordingDetail key={selected.id} row={selected} onChanged={refresh} onPatch={(change) => patch(selected.id, change)} />
            ) : search.pending ? null : (
              <p className="mt-24 text-center text-[14px] text-ink-secondary">{t("noMatch", { query })}</p>
            )}
          </section>
        </div>
      )}
    </main>
  );
}

type Formatter = ReturnType<typeof useFormatter>;

/** The time a row is named by when it has no title (see `RecordingRow`). */
function shownTime(format: Formatter, ms: number): string {
  return format.dateTime(new Date(ms), { hour: "numeric", minute: "2-digit" });
}

export function dayLabel(t: ReturnType<typeof useTranslations<"desktop.library">>, format: Formatter, ms: number): string {
  const start = new Date();
  start.setHours(0, 0, 0, 0);
  if (ms >= start.getTime()) return t("today");
  const yesterday = new Date(start.getFullYear(), start.getMonth(), start.getDate() - 1);
  if (ms >= yesterday.getTime()) return t("yesterday");
  const date = new Date(ms);
  return format.dateTime(
    date,
    date.getFullYear() === start.getFullYear()
      ? { weekday: "long", month: "long", day: "numeric" }
      : { weekday: "long", month: "long", day: "numeric", year: "numeric" },
  );
}

function RecordingList({
  rows,
  all,
  onChanged,
  query,
  searching,
  selectedId,
  onSelect,
  format,
}: {
  rows: LocalLibraryRowDto[];
  /** Every recording, whatever the search shows. */
  all: LocalLibraryRowDto[];
  onChanged: () => void;
  query: string;
  /** The whole-library search has not answered yet: no "no match" until it has. */
  searching: boolean;
  selectedId: string | null;
  onSelect: (id: string) => void;
  format: Formatter;
}) {
  const t = useTranslations("desktop.library");
  const selectedRef = useRef<HTMLButtonElement | null>(null);
  useEffect(() => {
    selectedRef.current?.scrollIntoView?.({ block: "nearest" });
  }, [selectedId]);

  const groups: { label: string; rows: LocalLibraryRowDto[] }[] = [];
  for (const row of rows) {
    const label = dayLabel(t, format, row.recordedAtMs);
    const last = groups[groups.length - 1];
    if (last && last.label === label) last.rows.push(row);
    else groups.push({ label, rows: [row] });
  }

  return (
    <aside data-library-list aria-label={t("title")} className="flex min-h-0 flex-col border-r border-subtle bg-surface">
      <div className="min-h-0 flex-1 overflow-y-auto px-3 pb-4">
        {rows.length === 0 && !searching && <p className="px-2 py-8 text-center text-[13px] text-ink-secondary">{t("noMatch", { query })}</p>}
        {groups.map((group) => (
          <div key={group.label}>
            <h2 className="sticky top-0 z-[1] bg-surface/95 px-2 pb-1.5 pt-4 text-[11px] font-semibold uppercase tracking-[0.08em] text-ink-muted backdrop-blur">
              {group.label}
            </h2>
            <div className="space-y-1">
              {group.rows.map((row) => (
                <RecordingRow
                  key={row.id}
                  row={row}
                  selected={row.id === selectedId}
                  buttonRef={row.id === selectedId ? selectedRef : undefined}
                  onSelect={() => onSelect(row.id)}
                  format={format}
                />
              ))}
            </div>
          </div>
        ))}
      </div>
      <RetentionControl rows={all} onChanged={onChanged} />
      {!LOCAL_EDITION && <CloudLibraryLink />}
    </aside>
  );
}

const STATUS_DOT: Record<Status, string> = {
  ready: "bg-emerald-500",
  processing: "bg-flash-500 animate-pulse",
  recording: "bg-flash-500 animate-pulse",
  failed: "bg-amber-500",
};

function Thumbnail({ path, durationMs, className = "" }: { path: string | null; durationMs: number; className?: string }) {
  const [broken, setBroken] = useState(false);
  return (
    <div className={`relative overflow-hidden rounded-lg bg-[#0a0d16] ${className}`}>
      {path && !broken ? (
        <img src={convertFileSrc(path)} alt="" onError={() => setBroken(true)} className="h-full w-full object-cover" draggable={false} />
      ) : (
        <div className="flex h-full w-full items-center justify-center text-white/30">
          <Icon name="video" size={22} />
        </div>
      )}
      {durationMs > 0 && (
        <span className="absolute bottom-1 right-1 rounded bg-black/75 px-1 py-px font-mono text-[10px] font-medium leading-tight text-white">
          {clock(durationMs)}
        </span>
      )}
    </div>
  );
}

function RecordingRow({
  row,
  selected,
  buttonRef,
  onSelect,
  format,
}: {
  row: LocalLibraryRowDto;
  selected: boolean;
  buttonRef?: React.Ref<HTMLButtonElement>;
  onSelect: () => void;
  format: Formatter;
}) {
  const t = useTranslations("desktop.library");
  const status = statusOf(row);
  const time = shownTime(format, row.recordedAtMs);
  return (
    <button
      ref={buttonRef}
      type="button"
      onClick={onSelect}
      aria-current={selected ? "true" : undefined}
      className={`group relative flex w-full gap-3 rounded-xl p-2 text-left transition-colors ${
        selected ? "bg-row shadow-[inset_0_0_0_1px_rgb(var(--rc-strong))]" : "hover:bg-row/70"
      }`}
    >
      {selected && <span className="absolute inset-y-3 left-0 w-[3px] rounded-full bg-flash-500" aria-hidden />}
      <Thumbnail path={row.thumbnailPath} durationMs={row.durationMs} className="h-[63px] w-[112px] shrink-0" />
      <div className="min-w-0 flex-1 py-0.5">
        <div className="flex items-center gap-1.5">
          <span className={`h-1.5 w-1.5 shrink-0 rounded-full ${STATUS_DOT[status]}`} aria-hidden />
          <span className="truncate text-[13px] font-semibold">{row.title ?? time}</span>
          {row.kept && <Icon name="starFilled" size={12} className="shrink-0 text-spark-500" />}
          {row.cloud && <Icon name="cloudUpload" size={12} className="shrink-0 text-flash-600" />}
        </div>
        <p className="mt-0.5 line-clamp-2 text-[12px] leading-snug text-ink-secondary">
          {row.preview ?? (status === "ready" ? t("transcript.empty") : t(`status.${status}`))}
        </p>
        <p className="mt-1 truncate text-[11px] text-ink-muted">
          {row.title ? `${time} · ` : ""}
          {formatLocalRecordingBytes(row.bytes)}
          {row.momentCount > 0 ? ` · ${t("moments", { count: row.momentCount })}` : ""}
        </p>
      </div>
    </button>
  );
}

function EmptyState() {
  const t = useTranslations("desktop.library");
  return (
    <div className="flex flex-1 items-center justify-center p-10">
      <div className="max-w-[420px] text-center">
        <TipMascot pose="sleep" size={168} className="mx-auto" />
        <h2 className="mt-5 text-[19px] font-semibold">{t("empty.title")}</h2>
        <p className="mt-2 text-[14px] leading-relaxed text-ink-secondary">{t("empty.body", { device: deviceName })}</p>
        {!LOCAL_EDITION && (
          <button
            type="button"
            onClick={() => void open(CLOUD_LIBRARY_URL).catch(() => {})}
            className="mt-5 inline-flex items-center gap-1.5 rounded-full border border-subtle bg-surface px-4 py-2 text-[13px] font-semibold text-ink-text hover:bg-row"
          >
            <Icon name="cloudUpload" size={16} />
            {t("cloud.open")}
            <Icon name="external" size={14} className="text-ink-muted" />
          </button>
        )}
      </div>
    </div>
  );
}

/**
 * The other half of the user's recordings: everything they uploaded lives in
 * the web library, so the local list ends with a way there. Not in Clipy
 * Local, which has no cloud.
 */
function CloudLibraryLink() {
  const t = useTranslations("desktop.library");
  const [failed, setFailed] = useState(false);
  return (
    <div className="shrink-0 border-t border-subtle p-3">
      <h2 className="px-2 pb-1.5 text-[11px] font-semibold uppercase tracking-[0.08em] text-ink-muted">{t("cloud.title")}</h2>
      <button
        type="button"
        onClick={() => {
          setFailed(false);
          void open(CLOUD_LIBRARY_URL).catch(() => setFailed(true));
        }}
        className="group flex w-full items-center gap-3 rounded-xl p-2 text-left transition-colors hover:bg-row"
      >
        <span className="flex h-10 w-10 shrink-0 items-center justify-center rounded-lg bg-sheet-link-soft text-sheet-link">
          <Icon name="cloudUpload" size={20} />
        </span>
        <span className="min-w-0 flex-1">
          <span className="block text-[13px] font-semibold">{t("cloud.open")}</span>
          <span className="block truncate text-[12px] text-ink-secondary">{failed ? t("cloud.failed") : t("cloud.body")}</span>
        </span>
        <Icon name="external" size={16} className="shrink-0 text-ink-muted transition-colors group-hover:text-ink-text" />
      </button>
    </div>
  );
}

/** The selected recording's files (transcript, moments), re-read as it progresses. */
function useRecording(row: LocalLibraryRowDto): { recording: LocalRecordingDto | null; missing: boolean } {
  const [recording, setRecording] = useState<LocalRecordingDto | null>(null);
  const [missing, setMissing] = useState(false);
  useEffect(() => {
    let active = true;
    readLocalRecording(row.id)
      .then((value) => {
        if (!active) return;
        setRecording(value);
        setMissing(false);
      })
      .catch(() => {
        if (active) setMissing(true);
      });
    return () => {
      active = false;
    };
  }, [row.id, row.stage, row.updatedAtMs, row.momentCount]);
  return { recording, missing };
}

type Busy = null | "video" | "zip";
type Toast = { name: string; path: string } | { error: string };

function RecordingDetail({
  row,
  onChanged,
  onPatch,
}: {
  row: LocalLibraryRowDto;
  onChanged: () => void;
  onPatch: (change: RowPatch) => void;
}) {
  const t = useTranslations("desktop.library");
  const tLocal = useTranslations("desktop.local");
  const tc = useTranslations("desktop.cloudUpload");
  const format = useFormatter();
  const { recording, missing } = useRecording(row);
  // The take's folder can be selected before its MP4 exists (while it is
  // recording): ask again once the library sees the file, or it changes.
  const videoSrc = useRecordingVideoSrc(row.videoPath ? recording?.videoPath : null, row.updatedAtMs);
  const status = statusOf(row);
  const videoRef = useRef<HTMLVideoElement | null>(null);
  const [position, setPosition] = useState(0);
  const [aspect, setAspect] = useState<number | null>(null);
  const [copied, setCopied] = useState<"path" | "transcript" | null>(null);
  const [busy, setBusy] = useState<Busy>(null);
  const [toast, setToast] = useState<Toast | null>(null);
  const [confirmDelete, setConfirmDelete] = useState(false);

  useEffect(() => {
    if (!toast) return;
    const timer = window.setTimeout(() => setToast(null), "error" in toast ? 7000 : 9000);
    return () => window.clearTimeout(timer);
  }, [toast]);

  const lines = useMemo(() => groupTranscriptLines(recording?.segments ?? []), [recording?.segments]);
  const frames = recording?.frames ?? [];
  const activeLine = lines.findIndex((line) => position >= line.startMs && position < line.endMs);
  // The moment playback last passed: highlighted in the strip.
  let activeMoment = -1;
  frames.forEach((frame, index) => {
    if (position >= frame.timestampMs) activeMoment = index;
  });

  const untitled = t("untitled", { date: format.dateTime(new Date(row.recordedAtMs), { dateStyle: "medium", timeStyle: "short" }) });
  const done = status === "ready" || status === "failed";
  const revealLabel = byPlatform({ mac: t("actions.showInFinder"), windows: t("actions.showInExplorer"), linux: t("actions.showInFolder") });

  const seek = (ms: number) => {
    const video = videoRef.current;
    if (!video) return;
    video.currentTime = ms / 1000;
    void video.play().catch(() => {});
  };

  const flash = (what: "path" | "transcript") => {
    setCopied(what);
    window.setTimeout(() => setCopied((current) => (current === what ? null : current)), 1600);
  };

  const copyPath = async () => {
    if (!row.arecPath) return;
    try {
      await writeText(row.arecPath);
      flash("path");
    } catch (err) {
      setToast({ error: String(err) });
    }
  };

  const copyTranscript = async () => {
    try {
      await writeText(lines.map((line) => `[${clock(line.startMs)}] ${line.text}`).join("\n"));
      flash("transcript");
    } catch (err) {
      setToast({ error: String(err) });
    }
  };

  const save = async (kind: "video" | "zip") => {
    setBusy(kind);
    try {
      const saved = kind === "video"
        ? await saveLocalRecordingVideo(row.id, suggestedName(row))
        : await exportLocalRecordingZip(row.id, suggestedName(row));
      if (saved) setToast({ name: fileName(saved.path), path: saved.path });
    } catch (err) {
      setToast({ error: String(err) });
    } finally {
      setBusy(null);
    }
  };

  const act = async (command: string, args: Record<string, unknown>) => {
    try {
      await invoke(command, args);
    } catch (err) {
      setToast({ error: String(err) });
    }
    onChanged();
  };

  const expiry = row.kept
    ? t("kept")
    : row.expiresAtMs
      ? (() => {
          const days = Math.ceil((row.expiresAtMs - Date.now()) / DAY_MS);
          return days <= 0 ? tLocal("expiry.soon") : tLocal("expiry.days", { days });
        })()
      : null;

  return (
    <div className="mx-auto max-w-[1180px] px-7 pb-10 pt-6">
      {/* Title and facts */}
      <div className="flex items-start justify-between gap-4">
        <div className="min-w-0 flex-1">
          <RecordingTitle
            id={row.id}
            title={row.title}
            fallback={untitled}
            canRename={done}
            onRenamed={(title) => onPatch({ title })}
          />
          <div className="mt-2 flex flex-wrap items-center gap-1.5 text-[12px] text-ink-secondary">
            <StatusPill status={status} />
            {row.durationMs > 0 && <Fact icon="video">{clock(row.durationMs)}</Fact>}
            <Fact icon="library">{formatLocalRecordingBytes(row.bytes)}</Fact>
            {frames.length > 0 && <Fact icon="photo">{t("moments", { count: frames.length })}</Fact>}
            {row.origin !== "user" && <Fact icon={row.origin === "agent" ? "sparkle" : "mic"}>{t(`origin.${row.origin}`)}</Fact>}
            {expiry && <Fact icon={row.kept ? "starFilled" : "info"}>{expiry}</Fact>}
          </div>
        </div>
      </div>

      {/* Actions */}
      <div className="mt-4 flex flex-wrap items-center gap-2">
        {row.arecPath && (
          <ActionButton primary icon={copied === "path" ? "check" : "sparkle"} onClick={() => void copyPath()}>
            {copied === "path" ? t("actions.copied") : t("actions.copyArecPath")}
          </ActionButton>
        )}
        {done && (lines.length > 0 || (recording?.clickCount ?? 0) > 0) && (
          <ActionButton
            icon="cursor"
            title={t("actions.guideMeHint")}
            onClick={() => void actGuideRecording(row.id).catch((err) => setToast({ error: String(err) }))}
          >
            {t("actions.guideMe")}
          </ActionButton>
        )}
        <ActionButton icon="video" onClick={() => void save("video")} disabled={busy !== null || !canExportLocal("video", { stage: status, sealed: row.sealed, hasVideo: Boolean(row.videoPath) })}>
          {busy === "video" ? t("actions.saving") : t("actions.saveVideo")}
        </ActionButton>
        <ActionButton icon="paste" onClick={() => void save("zip")} disabled={busy !== null || !canExportLocal("zip", { stage: status, sealed: row.sealed })}>
          {busy === "zip" ? t("actions.exporting") : t("actions.exportZip")}
        </ActionButton>
        <ActionButton
          icon="external"
          onClick={() => void revealLocalRecordingFile(row.videoPath ?? row.arecPath ?? "").catch((err) => setToast({ error: String(err) }))}
          disabled={!row.videoPath && !row.arecPath}
        >
          {revealLabel}
        </ActionButton>
        <div className="ml-auto flex items-center gap-1">
          {(status === "failed" || row.transcriptRetry) && (
            <ActionButton icon="bulb" onClick={() => void act("retry_local_recording", { id: row.id })}>{t("actions.retry")}</ActionButton>
          )}
          <IconButton
            icon={row.kept ? "starFilled" : "star"}
            label={`${row.kept ? t("actions.stopKeeping") : t("actions.keep")}. ${t("actions.keepHint")}`}
            active={row.kept}
            onClick={() => {
              onPatch({ kept: !row.kept });
              void act("set_local_recording_kept", { id: row.id, kept: !row.kept });
            }}
          />
          {done && (
            <IconButton icon="trash" label={t("actions.delete")} onClick={() => setConfirmDelete(true)} />
          )}
        </div>
      </div>

      {confirmDelete && (
        <div className="mt-3 flex items-center gap-3 rounded-xl border border-status-error-line bg-status-error-soft px-4 py-2.5 text-[13px] text-status-error animate-pop-in">
          <Icon name="trash" size={16} />
          <span className="flex-1">{isWindows ? t("actions.confirmDeleteWindows") : t("actions.confirmDelete")}</span>
          <button type="button" onClick={() => setConfirmDelete(false)} className="rounded-full px-3 py-1 font-medium hover:bg-black/5">
            {t("actions.cancel")}
          </button>
          <button
            type="button"
            onClick={() => {
              setConfirmDelete(false);
              void act("delete_local_recording", { id: row.id });
            }}
            className="rounded-full bg-status-error px-3 py-1 font-semibold text-white hover:opacity-90"
          >
            {isWindows ? t("actions.moveToRecycleBin") : t("actions.moveToTrash")}
          </button>
        </div>
      )}

      {status === "processing" || status === "recording" ? (
        <div className="mt-3 flex items-center gap-2.5 rounded-2xl border border-subtle bg-surface px-4 py-2 text-[13px] text-ink-secondary shadow-raise">
          {/* A take still recording can show this window: Tip waits for processing. */}
          {status === "processing" && <TipMascot pose="watch" size={48} />}
          <span className="h-3.5 w-3.5 shrink-0 animate-spin rounded-full border-2 border-subtle border-t-flash-500" aria-hidden />
          {t("processing", { device: deviceName })}
        </div>
      ) : status === "failed" && row.message ? (
        <div className="mt-3 rounded-xl border border-status-warn-line bg-status-warn-soft px-4 py-2.5 text-[13px] leading-relaxed text-status-warn">{row.message}</div>
      ) : null}

      {/* Player with the key moments fused underneath, like the watch page */}
      <div className="mt-5 overflow-hidden rounded-2xl bg-[#0a0d16] shadow-pop">
        {missing || !row.videoPath ? (
          <div className="flex aspect-video items-center justify-center px-10 text-center text-[14px] text-white/70">
            {t("player.missing", { device: deviceName })}
          </div>
        ) : recording ? (
          <video
            // A take selected while it records loaded the growing file's
            // length; start the player over once the file is sealed.
            key={row.sealed ? "sealed" : "live"}
            ref={videoRef}
            src={videoSrc}
            controls
            playsInline
            preload="metadata"
            onLoadedMetadata={(event) => {
              const { videoWidth, videoHeight } = event.currentTarget;
              if (videoWidth > 0 && videoHeight > 0) setAspect(videoWidth / videoHeight);
            }}
            onTimeUpdate={(event) => setPosition(event.currentTarget.currentTime * 1000)}
            style={{ aspectRatio: aspect ?? 16 / 9 }}
            className="block max-h-[calc(100vh-400px)] min-h-[240px] w-full bg-black"
          />
        ) : (
          <div className="flex aspect-video items-center justify-center text-[13px] text-white/60">{t("player.loading")}</div>
        )}
        <div className="border-t border-white/10">
          {frames.length > 0 ? (
            <div className="flex gap-2.5 overflow-x-auto px-3 py-3">
              {frames.map((frame, index) => (
                <button
                  key={`${frame.timestampMs}-${frame.path}`}
                  type="button"
                  onClick={() => seek(frame.timestampMs)}
                  title={frame.reason}
                  className={`group w-[156px] shrink-0 rounded-lg p-1 text-left transition-colors ${index === activeMoment ? "bg-white/10" : "hover:bg-white/5"}`}
                >
                  <div className={`relative overflow-hidden rounded-md ring-2 ${index === activeMoment ? "ring-flash-500" : "ring-transparent"}`}>
                    <img src={convertFileSrc(frame.path)} alt="" className="aspect-video w-full bg-white/5 object-cover" draggable={false} />
                    <span className="absolute left-1 top-1 rounded bg-black/70 px-1 font-mono text-[10px] text-white">{clock(frame.timestampMs)}</span>
                  </div>
                  <p className="mt-1.5 line-clamp-2 text-[11.5px] leading-snug text-white/75">{frame.reason}</p>
                </button>
              ))}
            </div>
          ) : (
            <p className="flex items-center gap-2 px-4 py-3 text-[12.5px] text-white/55">
              {!done && <span className="h-3 w-3 shrink-0 animate-spin rounded-full border-2 border-white/20 border-t-flash-500" aria-hidden />}
              {done ? t("keyMoments.empty") : t("keyMoments.pending")}
            </p>
          )}
        </div>
      </div>

      {/* Transcript beside the ways to share it */}
      <div className="mt-5 grid gap-5 min-[1260px]:grid-cols-[minmax(0,1fr)_300px]">
        <section className="flex min-h-0 flex-col overflow-hidden rounded-2xl border border-subtle bg-surface">
          <div className="flex items-center justify-between border-b border-subtle px-4 py-2.5">
            <h3 className="text-[12px] font-semibold uppercase tracking-[0.08em] text-ink-muted">{t("transcript.title")}</h3>
            {lines.length > 0 && (
              <button type="button" onClick={() => void copyTranscript()} className="flex items-center gap-1.5 rounded-full px-2.5 py-1 text-[12px] font-semibold text-ink-secondary hover:bg-row hover:text-ink-text">
                <Icon name={copied === "transcript" ? "check" : "copy"} size={14} />
                {copied === "transcript" ? t("actions.copied") : t("transcript.copy")}
              </button>
            )}
          </div>
          <TranscriptLines lines={lines} active={activeLine} onSeek={seek} empty={done ? t("transcript.empty") : t("transcript.pending")} />
        </section>
        <aside className="space-y-4">
          {!LOCAL_EDITION && (
            <InfoCard icon="cloudUpload" title={tc("title")}>
              <p>{tc("body", { device: deviceName })}</p>
              <div className="mt-3">
                <UploadToClipy
                  id={row.id}
                  cloud={row.cloud}
                  uploading={row.uploading}
                  sealed={row.sealed}
                  videoBytes={row.videoBytes}
                  onUploaded={onChanged}
                />
              </div>
            </InfoCard>
          )}
          <InfoCard icon="sparkle" title={t("agent.title")}>
            <p>{t("agent.body", { device: deviceName })}</p>
            {row.arecPath && (
              <button
                type="button"
                onClick={() => void copyPath()}
                title={t("actions.copyArecPath")}
                className="mt-2.5 block w-full truncate rounded-lg bg-row px-2.5 py-2 text-left font-mono text-[11px] text-ink-secondary hover:bg-row-hover hover:text-ink-text"
              >
                {row.arecPath}
              </button>
            )}
          </InfoCard>
          <InfoCard icon="external" title={t("sendTo.title")}>
            <p>{t("sendTo.body")}</p>
            <p className="mt-2">{t("sendTo.zip")}</p>
          </InfoCard>
        </aside>
      </div>

      {/* Generate needs Clipy's servers, so the local edition leaves it out. */}
      {!LOCAL_EDITION && done && recording && (
        <LocalGenerate
          key={row.id}
          id={row.id}
          directory={recording.directory}
          baseName={suggestedName(row)}
          onSaved={(file) => setToast({ name: fileName(file.path), path: file.path })}
          onError={(error) => setToast({ error })}
        />
      )}

      {toast && (
        <div className="fixed bottom-6 left-1/2 z-20 flex -translate-x-1/2 items-center gap-3 rounded-full bg-[#0a0d16] py-2 pl-4 pr-2 text-[13px] text-white shadow-modal animate-fade-up">
          {"error" in toast ? (
            <>
              <span className="max-w-[520px] truncate">{toast.error}</span>
              <button type="button" onClick={() => setToast(null)} className="rounded-full p-1.5 text-white/60 hover:bg-white/10 hover:text-white" aria-label={t("actions.cancel")}>
                <Icon name="close" size={14} />
              </button>
            </>
          ) : (
            <>
              <span className="flex h-5 w-5 items-center justify-center rounded-full bg-emerald-500">
                <Icon name="check" size={13} />
              </span>
              <span className="max-w-[420px] truncate">{t("saved", { name: toast.name })}</span>
              <button
                type="button"
                onClick={() => void revealLocalRecordingFile(toast.path).catch(() => {})}
                className="rounded-full bg-white/10 px-3 py-1 font-semibold hover:bg-white/20"
              >
                {revealLabel}
              </button>
            </>
          )}
        </div>
      )}
    </div>
  );
}

function TranscriptLines({
  lines,
  active,
  onSeek,
  empty,
}: {
  lines: { startMs: number; endMs: number; text: string }[];
  active: number;
  onSeek: (ms: number) => void;
  empty: string;
}) {
  const listRef = useRef<HTMLDivElement | null>(null);
  const activeRef = useRef<HTMLButtonElement | null>(null);
  const pausedUntil = useRef(0);
  // Follow playback inside the card, never the page, and not while the
  // user is scrolling it.
  useEffect(() => {
    const list = listRef.current;
    const line = activeRef.current;
    if (active < 0 || !list || !line || Date.now() < pausedUntil.current) return;
    list.scrollTo?.({ top: Math.max(0, line.offsetTop - list.clientHeight / 3), behavior: "smooth" });
  }, [active]);
  if (lines.length === 0) return <p className="px-4 py-4 text-[13px] text-ink-secondary">{empty}</p>;
  return (
    <div
      ref={listRef}
      onWheel={() => {
        pausedUntil.current = Date.now() + 3500;
      }}
      className="relative max-h-[420px] space-y-0.5 overflow-y-auto p-2"
    >
      {lines.map((line, index) => (
        <button
          key={`${line.startMs}-${index}`}
          ref={index === active ? activeRef : undefined}
          type="button"
          onClick={() => onSeek(line.startMs)}
          className={`flex w-full gap-3 rounded-lg px-2.5 py-1.5 text-left transition-colors ${index === active ? "bg-flash-500/10" : "hover:bg-row"}`}
        >
          <span className={`w-11 shrink-0 pt-px font-mono text-[11.5px] tabular-nums ${index === active ? "text-flash-600" : "text-sheet-link"}`}>
            {clock(line.startMs)}
          </span>
          <span className="text-[13.5px] leading-relaxed text-ink-text">{line.text}</span>
        </button>
      ))}
    </div>
  );
}

function StatusPill({ status }: { status: Status }) {
  const t = useTranslations("desktop.library");
  const tone =
    status === "ready"
      ? "border-status-ok-line bg-status-ok-soft text-status-ok"
      : status === "failed"
        ? "border-status-warn-line bg-status-warn-soft text-status-warn"
        : "border-flash-500/30 bg-flash-500/10 text-flash-600";
  return (
    <span className={`inline-flex items-center gap-1.5 rounded-full border px-2 py-0.5 text-[11.5px] font-semibold ${tone}`}>
      <span className={`h-1.5 w-1.5 rounded-full ${STATUS_DOT[status]}`} aria-hidden />
      {t(`status.${status}`)}
    </span>
  );
}

function Fact({ icon, children }: { icon: IconName; children: ReactNode }) {
  return (
    <span className="inline-flex items-center gap-1.5 rounded-full bg-row px-2 py-0.5">
      <Icon name={icon} size={13} className="text-ink-muted" />
      {children}
    </span>
  );
}

function ActionButton({
  children,
  icon,
  onClick,
  primary,
  disabled,
  title,
}: {
  children: ReactNode;
  icon: IconName;
  onClick: () => void;
  primary?: boolean;
  disabled?: boolean;
  title?: string;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      title={title}
      disabled={disabled}
      className={`inline-flex h-9 items-center gap-2 rounded-full px-4 text-[13px] font-semibold clipy-press disabled:cursor-default disabled:opacity-45 ${
        primary
          ? "bg-flash-500 text-white shadow-[0_6px_16px_-6px_rgba(255,77,41,0.6)] hover:bg-flash-600"
          : "border border-subtle bg-surface text-ink-text hover:bg-row"
      }`}
    >
      <Icon name={icon} size={16} />
      {children}
    </button>
  );
}

function IconButton({ icon, label, onClick, active }: { icon: IconName; label: string; onClick: () => void; active?: boolean }) {
  return (
    <button
      type="button"
      onClick={onClick}
      aria-label={label}
      title={label}
      className={`flex h-9 w-9 items-center justify-center rounded-full transition-colors hover:bg-row ${active ? "text-spark-500" : "text-ink-secondary hover:text-ink-text"}`}
    >
      <Icon name={icon} size={18} />
    </button>
  );
}

function InfoCard({ icon, title, children }: { icon: IconName; title: string; children: ReactNode }) {
  return (
    <section className="rounded-2xl border border-subtle bg-surface p-4">
      <h3 className="flex items-center gap-2 text-[13.5px] font-semibold">
        <span className="flex h-7 w-7 items-center justify-center rounded-lg bg-flash-500/10 text-flash-600">
          <Icon name={icon} size={15} />
        </span>
        {title}
      </h3>
      <div className="mt-2 text-[12.5px] leading-relaxed text-ink-secondary">{children}</div>
    </section>
  );
}
