import { useCallback, useEffect, useState, type FormEvent } from "react";
import { useTranslations } from "use-intl";
import {
  getTranscriptionDictionary,
  setTranscriptionDictionary,
  type DictionaryEntryDto,
  type TranscriptionDictionaryDto,
} from "../../lib/bridge";
import { SettingRow } from "./ui";

const FIELD =
  "w-full rounded-xl bg-row px-3 py-2 text-[14px] text-ink-text placeholder:text-ink-muted focus:outline-none focus:ring-2 focus:ring-flash-500/50";
const LINK = "text-[13px] font-medium text-sheet-link hover:underline disabled:opacity-50";

/** "clippy, klippy" → ["clippy", "klippy"]. */
function splitSpellings(value: string): string[] {
  return value
    .split(",")
    .map((part) => part.trim())
    .filter(Boolean);
}

/**
 * Settings → Preferences → Transcription → Dictionary: words local
 * transcripts should spell right. Apple Speech listens for them, and every
 * local transcript gets them spelled as typed. Collapsed until opened, since
 * most people never need it. Rendered where a local engine reads it (macOS).
 */
export function TranscriptionDictionary() {
  const t = useTranslations("desktop.settings.transcription.dictionary");
  const [dictionary, setDictionary] = useState<TranscriptionDictionaryDto | null>(null);
  const [open, setOpen] = useState(false);
  const [word, setWord] = useState("");
  const [soundsLike, setSoundsLike] = useState("");
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    getTranscriptionDictionary()
      .then(setDictionary)
      .catch((err) => setError(String(err)));
  }, []);

  const save = useCallback(async (entries: DictionaryEntryDto[]) => {
    setSaving(true);
    setError(null);
    try {
      setDictionary(await setTranscriptionDictionary(entries));
      return true;
    } catch (err) {
      setError(String(err));
      return false;
    } finally {
      setSaving(false);
    }
  }, []);

  const add = useCallback(
    async (event: FormEvent) => {
      event.preventDefault();
      if (!dictionary || !word.trim()) return;
      const entry = { word: word.trim(), soundsLike: splitSpellings(soundsLike) };
      // A word already listed gets the new spellings added to it (the Rust
      // side merges words that differ only in case).
      if (await save([...dictionary.entries, entry])) {
        setWord("");
        setSoundsLike("");
      }
    },
    [dictionary, save, soundsLike, word],
  );

  const remove = useCallback(
    (index: number) => {
      if (!dictionary) return;
      void save(dictionary.entries.filter((_, i) => i !== index));
    },
    [dictionary, save],
  );

  if (!dictionary?.supported) return null;
  const { entries, appleLimit, maxEntries } = dictionary;
  const full = entries.length >= maxEntries;

  return (
    <SettingRow
      title={t("title")}
      subtitle={entries.length === 0 ? t("empty") : t("count", { count: entries.length })}
      trailing={
        <button type="button" onClick={() => setOpen((value) => !value)} className={LINK} aria-expanded={open}>
          {open ? t("hide") : t("edit")}
        </button>
      }
    >
      {open && (
        <div className="space-y-3">
          <p className="text-[12px] leading-snug text-ink-secondary">{t("intro")}</p>
          <form onSubmit={(event) => void add(event)} className="space-y-2">
            <input
              type="text"
              value={word}
              onChange={(event) => setWord(event.target.value)}
              placeholder={t("wordPlaceholder")}
              aria-label={t("wordLabel")}
              maxLength={64}
              spellCheck={false}
              autoCorrect="off"
              autoCapitalize="off"
              className={FIELD}
            />
            <input
              type="text"
              value={soundsLike}
              onChange={(event) => setSoundsLike(event.target.value)}
              placeholder={t("soundsLikePlaceholder")}
              aria-label={t("soundsLikeLabel")}
              spellCheck={false}
              autoCorrect="off"
              autoCapitalize="off"
              className={FIELD}
            />
            <div className="flex items-center justify-between gap-3">
              <span className="text-[12px] leading-snug text-ink-muted">{t("soundsLikeHint")}</span>
              <button type="submit" disabled={saving || full || !word.trim()} className={LINK}>
                {t("add")}
              </button>
            </div>
          </form>
          {entries.length > 0 && (
            <ul className="divide-y divide-subtle rounded-xl bg-row">
              {entries.map((entry, index) => (
                <li key={entry.word} className="flex items-center gap-3 px-3 py-2">
                  <div className="min-w-0 flex-1">
                    <div className="truncate text-[14px] font-medium text-ink-text">{entry.word}</div>
                    {entry.soundsLike.length > 0 && (
                      <div className="truncate text-[12px] text-ink-secondary">
                        {t("soundsLikeList", { spellings: entry.soundsLike.join(", ") })}
                      </div>
                    )}
                  </div>
                  <button
                    type="button"
                    onClick={() => remove(index)}
                    disabled={saving}
                    className={LINK}
                    aria-label={t("removeLabel", { word: entry.word })}
                  >
                    {t("remove")}
                  </button>
                </li>
              ))}
            </ul>
          )}
          {entries.length > appleLimit && (
            <p className="text-[12px] leading-snug text-ink-secondary">{t("overAppleLimit", { limit: appleLimit })}</p>
          )}
          {full && <p className="text-[12px] leading-snug text-ink-secondary">{t("full", { max: maxEntries })}</p>}
        </div>
      )}
      {error && <p className="mt-2 text-[12px] text-flash-600">{error}</p>}
    </SettingRow>
  );
}
