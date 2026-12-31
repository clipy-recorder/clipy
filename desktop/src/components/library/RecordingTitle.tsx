import { useState } from "react";
import { useTranslations } from "use-intl";
import { renameLocalRecording } from "../../lib/bridge";
import { limitLocalTitle } from "../../lib/localTitle";
import { Icon } from "../recorder/ui";

/**
 * The selected recording's name. Click it, or the pencil, to rename: Enter
 * saves, Esc cancels, and an empty name goes back to the recording's date.
 */
export function RecordingTitle({
  id,
  title,
  fallback,
  canRename,
  onRenamed,
}: {
  id: string;
  title: string | null;
  /** Shown while the recording has no title of its own. */
  fallback: string;
  canRename: boolean;
  onRenamed: (title: string | null) => void;
}) {
  const t = useTranslations("desktop.local");
  const [draft, setDraft] = useState<string | null>(null);
  // Compared with this, not the live title: Clipy can name the recording
  // while the box is open, and an untouched box must not undo that.
  const [initial, setInitial] = useState("");
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const start = () => {
    setError(null);
    setInitial(title ?? "");
    setDraft(title ?? "");
  };
  const cancel = () => {
    setDraft(null);
    setError(null);
  };
  const save = async () => {
    if (draft === null || saving) return;
    if (draft.trim() === initial) {
      cancel();
      return;
    }
    setSaving(true);
    setError(null);
    try {
      onRenamed(await renameLocalRecording(id, draft));
      setDraft(null);
    } catch (err) {
      setError(String(err));
    } finally {
      setSaving(false);
    }
  };

  if (!canRename && draft === null) {
    return <h2 title={title ?? fallback} className="truncate text-[22px] font-semibold leading-tight tracking-[-0.01em]">{title ?? fallback}</h2>;
  }
  if (draft === null) {
    return (
      <h2 className="flex min-w-0 items-center gap-1 text-[22px] font-semibold leading-tight tracking-[-0.01em]">
        <button
          type="button"
          onClick={start}
          title={t("rename")}
          className="-ml-1.5 min-w-0 cursor-text truncate rounded-lg px-1.5 py-0.5 text-left hover:bg-row focus:outline-none focus-visible:ring-2 focus-visible:ring-flash-500/50"
        >
          {title ?? fallback}
        </button>
        <button
          type="button"
          onClick={start}
          aria-label={t("rename")}
          title={t("rename")}
          className="flex h-8 w-8 shrink-0 items-center justify-center rounded-full text-ink-secondary hover:bg-row hover:text-ink-text"
        >
          <Icon name="edit" size={16} />
        </button>
      </h2>
    );
  }
  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        void save();
      }}
      className="flex flex-wrap items-center gap-2"
    >
      <input
        type="text"
        autoFocus
        onFocus={(event) => event.currentTarget.select()}
        value={draft}
        readOnly={saving}
        aria-label={t("renameLabel")}
        placeholder={t("renamePlaceholder")}
        onChange={(event) => setDraft(limitLocalTitle(event.target.value))}
        onKeyDown={(event) => {
          // An input method uses Esc and Enter for its own candidates.
          if (event.nativeEvent.isComposing || event.keyCode === 229) return;
          if (event.key === "Escape") {
            event.preventDefault();
            event.stopPropagation();
            cancel();
          }
        }}
        className="h-9 min-w-[260px] flex-1 rounded-lg border border-strong bg-surface px-3 text-[16px] font-semibold text-ink-text outline-none placeholder:font-normal placeholder:text-ink-muted focus:border-flash-500/60 focus:ring-2 focus:ring-flash-500/30"
      />
      <button type="submit" disabled={saving} className="h-9 rounded-full bg-flash-500 px-4 text-[13px] font-semibold text-white hover:bg-flash-600 disabled:opacity-50">
        {t("save")}
      </button>
      <button type="button" disabled={saving} onClick={cancel} className="h-9 rounded-full px-3 text-[13px] font-medium text-ink-secondary hover:bg-row disabled:opacity-50">
        {t("cancel")}
      </button>
      {error && <p role="alert" className="w-full text-[12px] text-status-error">{error}</p>}
    </form>
  );
}
