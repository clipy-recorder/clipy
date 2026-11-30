import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useTranslations } from "use-intl";
import {
  searchLocalRecordings,
  showLocalViewer,
  type LocalSearchMatchType,
  type LocalSearchResultDto,
} from "../lib/bridge";
import { Icon } from "./recorder/ui";

const DEBOUNCE_MS = 250;
const PUNCTUATION = /\p{Punctuation}/u;

type HighlightRange = { start: number; end: number };
type GroupedResults = {
  recordingId: string;
  recordingTitle: string;
  results: LocalSearchResultDto[];
};
type NormalizedText = {
  characters: string[];
  sourceOffsets: Array<{ start: number; end: number }>;
};

function normalizeText(text: string): NormalizedText {
  const characters: string[] = [];
  const sourceOffsets: NormalizedText["sourceOffsets"] = [];
  let offset = 0;

  for (const sourceChar of text) {
    const sourceStart = offset;
    offset += sourceChar.length;
    const normalizedChar = PUNCTUATION.test(sourceChar) ? " " : sourceChar.toLowerCase();

    for (const char of normalizedChar) {
      if (/\s/u.test(char)) {
        if (characters[characters.length - 1] !== " ") {
          characters.push(" ");
          sourceOffsets.push({ start: sourceStart, end: offset });
        }
      } else {
        characters.push(char);
        sourceOffsets.push({ start: sourceStart, end: offset });
      }
    }
  }

  return { characters, sourceOffsets };
}

function highlightRanges(text: string, query: string): HighlightRange[] {
  const normalizedText = normalizeText(text);
  const terms = normalizeText(query).characters.join("").trim().split(/\s+/u).filter(Boolean);

  const ranges: HighlightRange[] = [];
  for (const term of terms) {
    const termChars = Array.from(term);
    if (termChars.length === 0) continue;

    for (
      let index = 0;
      index <= normalizedText.characters.length - termChars.length;
      index += 1
    ) {
      if (
        !termChars.every(
          (char, termIndex) => normalizedText.characters[index + termIndex] === char,
        )
      ) {
        continue;
      }
      const start = normalizedText.sourceOffsets[index]?.start;
      const end = normalizedText.sourceOffsets[index + termChars.length - 1]?.end;
      if (start !== undefined && end !== undefined) ranges.push({ start, end });
    }
  }

  ranges.sort((left, right) => left.start - right.start || left.end - right.end);
  return ranges.reduce<HighlightRange[]>((merged, range) => {
    const previous = merged.at(-1);
    if (previous && range.start <= previous.end) previous.end = Math.max(previous.end, range.end);
    else merged.push({ ...range });
    return merged;
  }, []);
}

function highlight(text: string, query: string): ReactNode {
  const ranges = highlightRanges(text, query);
  if (ranges.length === 0) return text;

  const parts: ReactNode[] = [];
  let cursor = 0;
  for (const [index, range] of ranges.entries()) {
    if (range.start > cursor) {
      parts.push(<span key={`text-${index}`}>{text.slice(cursor, range.start)}</span>);
    }
    parts.push(
      <mark
        key={`${range.start}-${range.end}-${index}`}
        className="rounded-sm bg-flash-500/20 text-inherit"
      >
        {text.slice(range.start, range.end)}
      </mark>,
    );
    cursor = range.end;
  }
  if (cursor < text.length) {
    parts.push(<span key="text-end">{text.slice(cursor)}</span>);
  }
  return parts;
}

const MATCH_LABELS = {
  title: "title",
  description: "description",
  metadata: "metadata",
  key_moment: "keyMoment",
  transcript: "transcript",
} as const satisfies Record<
  LocalSearchMatchType,
  "title" | "description" | "metadata" | "keyMoment" | "transcript"
>;

function clock(timestampMs: number): string {
  const totalSeconds = Math.floor(timestampMs / 1000);
  const hours = Math.floor(totalSeconds / 3600);
  const minutes = Math.floor((totalSeconds % 3600) / 60);
  const seconds = totalSeconds % 60;
  return hours > 0
    ? `${hours}:${String(minutes).padStart(2, "0")}:${String(seconds).padStart(2, "0")}`
    : `${minutes}:${String(seconds).padStart(2, "0")}`;
}

function groupResults(results: LocalSearchResultDto[]): GroupedResults[] {
  const groups = new Map<string, GroupedResults>();
  for (const result of results) {
    let group = groups.get(result.recordingId);
    if (!group) {
      group = {
        recordingId: result.recordingId,
        recordingTitle: result.recordingTitle,
        results: [],
      };
      groups.set(result.recordingId, group);
    }
    group.results.push(result);
  }
  return Array.from(groups.values());
}

export default function LocalRecordingSearch({
  onActiveChange,
}: {
  onActiveChange: (active: boolean) => void;
}) {
  const t = useTranslations("desktop.local.search");
  const inputRef = useRef<HTMLInputElement>(null);
  const [query, setQuery] = useState("");
  const [results, setResults] = useState<LocalSearchResultDto[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [openingId, setOpeningId] = useState<string | null>(null);
  const groups = useMemo(() => groupResults(results), [results]);
  const trimmedQuery = query.trim();

  useEffect(() => {
    if (!trimmedQuery) {
      setResults([]);
      setError(null);
      setLoading(false);
      return;
    }

    let active = true;
    setLoading(true);
    setError(null);
    const timer = window.setTimeout(() => {
      void searchLocalRecordings(trimmedQuery)
        .then((nextResults) => {
          if (active) setResults(nextResults);
        })
        .catch((reason: unknown) => {
          if (active) {
            setResults([]);
            setError(String(reason));
          }
        })
        .finally(() => {
          if (active) setLoading(false);
        });
    }, DEBOUNCE_MS);

    return () => {
      active = false;
      window.clearTimeout(timer);
    };
  }, [trimmedQuery]);

  const clear = () => {
    setQuery("");
    onActiveChange(false);
    setResults([]);
    setError(null);
    setLoading(false);
    inputRef.current?.focus();
  };

  const changeQuery = (value: string) => {
    setQuery(value);
    onActiveChange(Boolean(value.trim()));
  };

  const openRecording = async (recordingId: string, timestampMs?: number) => {
    setOpeningId(recordingId);
    setError(null);
    try {
      await showLocalViewer(recordingId, timestampMs);
    } catch (reason) {
      setError(String(reason));
    } finally {
      setOpeningId(null);
    }
  };

  const openMatch = (result: LocalSearchResultDto) => {
    const timestampMs =
      (result.matchType === "transcript" || result.matchType === "key_moment") &&
      typeof result.timestampMs === "number" &&
      Number.isSafeInteger(result.timestampMs) &&
      result.timestampMs >= 0
        ? result.timestampMs
        : undefined;
    return openRecording(result.recordingId, timestampMs);
  };

  return (
    <section aria-label={t("label")} className="mb-3">
      <label className="flex items-center gap-2 rounded-xl border border-subtle bg-row px-3 py-2 text-ink-secondary focus-within:border-flash-500/60">
        <Icon name="search" size={17} className="shrink-0" />
        <input
          ref={inputRef}
          type="search"
          value={query}
          onChange={(event) => changeQuery(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === "Escape" && query) {
              event.preventDefault();
              clear();
            }
          }}
          placeholder={t("placeholder")}
          aria-label={t("label")}
          aria-controls="local-search-results"
          className="min-w-0 flex-1 bg-transparent text-[13px] text-ink-text outline-none placeholder:text-ink-secondary/70"
        />
        {query && (
          <button
            type="button"
            onClick={clear}
            aria-label={t("clear")}
            className="rounded-md p-1 text-ink-secondary hover:bg-row-hover hover:text-ink-text"
          >
            <Icon name="close" size={15} />
          </button>
        )}
      </label>

      <div id="local-search-results" aria-live="polite">
        {error && (
          <p role="alert" className="mt-2 text-[12px] text-flash-600">
            {error}
          </p>
        )}
        {!trimmedQuery && (
          <p className="px-1 pt-2 text-[11px] text-ink-secondary">{t("hint")}</p>
        )}
        {trimmedQuery && loading && (
          <p role="status" className="px-1 pt-2 text-[12px] text-ink-secondary">
            {t("searching")}
          </p>
        )}
        {trimmedQuery && !loading && !error && groups.length === 0 && (
          <p role="status" className="px-1 pt-2 text-[12px] text-ink-secondary">
            {t("noResults")}
          </p>
        )}
        {trimmedQuery && !loading && groups.length > 0 && (
          <div className="mt-2 space-y-2">
            <p className="px-1 text-[11px] text-ink-secondary">
              {t("matchCount", { count: results.length })}
            </p>
            {groups.map((group) => (
              <section
                key={group.recordingId}
                className="overflow-hidden rounded-xl border border-subtle bg-row"
              >
                <button
                  type="button"
                  disabled={openingId === group.recordingId}
                  onClick={() => void openRecording(group.recordingId)}
                  className="flex w-full items-center justify-between gap-2 px-3 py-2 text-left text-[13px] font-semibold text-ink-text hover:bg-row-hover disabled:opacity-60"
                >
                  <span className="min-w-0 truncate">{group.recordingTitle}</span>
                  <span className="shrink-0 text-[10px] font-medium text-ink-secondary">
                    {t("recordingMatchCount", { count: group.results.length })}
                  </span>
                </button>
                <div className="border-t border-subtle">
                  {group.results.map((result, index) => (
                    <button
                      key={`${result.matchType}-${result.timestampMs ?? "metadata"}-${index}`}
                      type="button"
                      disabled={openingId === group.recordingId}
                      onClick={() => void openMatch(result)}
                      aria-label={t("openMatch", {
                        recording: group.recordingTitle,
                        match: t(MATCH_LABELS[result.matchType]),
                      })}
                      className="block w-full border-t border-subtle px-3 py-2 text-left first:border-t-0 hover:bg-row-hover disabled:opacity-60"
                    >
                      <span className="mb-1 flex items-center justify-between gap-2">
                        <span className="text-[10px] font-semibold uppercase tracking-wide text-ink-secondary">
                          {t(MATCH_LABELS[result.matchType])}
                        </span>
                        {result.timestampMs !== null && (
                          <span className="shrink-0 font-mono text-[10px] text-flash-600">
                            {clock(result.timestampMs)}
                          </span>
                        )}
                      </span>
                      <span className="block text-[12px] leading-snug text-ink-text">
                        {highlight(result.snippet, query)}
                      </span>
                    </button>
                  ))}
                </div>
              </section>
            ))}
          </div>
        )}
      </div>
    </section>
  );
}
