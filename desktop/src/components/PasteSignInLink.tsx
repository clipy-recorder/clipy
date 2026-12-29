import { useEffect, useState } from "react";
import { useTranslations } from "use-intl";
import { readText } from "@tauri-apps/plugin-clipboard-manager";
import { signInWithPastedLink } from "../lib/bridge";

/** How long a sign-in may wait on the browser before the paste option shows. */
export const TROUBLE_AFTER_MS = 10_000;

type ErrorKey = "notASignInLink" | "staleLink" | "emptyClipboard" | "failed";

function errorKeyFor(err: unknown): ErrorKey {
  const message = String(err);
  if (message.includes("not_a_sign_in_link")) return "notASignInLink";
  if (message.includes("stale_link")) return "staleLink";
  return "failed";
}

/**
 * The way back in when the browser cannot hand the `clipy://` sign-in link to
 * the app (another copy of Clipy owns the link, the browser's prompt was
 * dismissed, a managed Mac blocks it). Nothing shows until a sign-in has been
 * waiting `TROUBLE_AFTER_MS`, or the user has opened the browser a second
 * time, so a sign-in that works never sees it. Then a quiet "Trouble signing
 * in?" opens a field for the link the browser's "You're signed in" page
 * copies.
 */
export function PasteSignInLink({
  waiting,
  attempts,
  compact = false,
}: {
  /** A sign-in was started and has not finished. */
  waiting: boolean;
  /** How many times the browser was opened for this sign-in. */
  attempts: number;
  /** The 300px popover: smaller type and spacing. */
  compact?: boolean;
}) {
  const t = useTranslations("desktop.signInHelp");
  const [timedOut, setTimedOut] = useState(false);
  const [open, setOpen] = useState(false);
  const [link, setLink] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<ErrorKey | null>(null);

  useEffect(() => {
    if (!waiting) {
      setTimedOut(false);
      return;
    }
    const timer = setTimeout(() => setTimedOut(true), TROUBLE_AFTER_MS);
    return () => clearTimeout(timer);
  }, [waiting]);

  if (!waiting || !(timedOut || attempts >= 2)) return null;

  const submit = async (value: string) => {
    if (!value.trim()) return;
    setBusy(true);
    setError(null);
    try {
      await signInWithPastedLink(value);
    } catch (err) {
      console.warn("pasted sign-in link refused", err);
      setError(errorKeyFor(err));
    } finally {
      setBusy(false);
    }
  };

  const pasteFromClipboard = async () => {
    setError(null);
    let text = "";
    try {
      text = ((await readText()) ?? "").trim();
    } catch {
      text = "";
    }
    if (!text) {
      setError("emptyClipboard");
      return;
    }
    setLink(text);
    await submit(text);
  };

  const size = compact ? "text-[11px]" : "text-[12.5px]";

  if (!open) {
    return (
      <button
        type="button"
        onClick={() => setOpen(true)}
        className={`mt-3 ${size} font-medium text-ink-secondary underline underline-offset-2 transition hover:text-ink-text`}
      >
        {t("trouble")}
      </button>
    );
  }

  return (
    <div className={`mt-3 w-full rounded-lg border border-subtle bg-row text-left ${compact ? "p-2.5" : "p-3"}`}>
      <p className={`${size} leading-snug text-ink-secondary`}>{t("body")}</p>
      <form
        className={`mt-2 flex gap-2 ${compact ? "flex-wrap" : ""}`}
        onSubmit={(event) => {
          event.preventDefault();
          void submit(link);
        }}
      >
        <input
          type="text"
          value={link}
          onChange={(event) => setLink(event.target.value)}
          placeholder={t("placeholder")}
          aria-label={t("label")}
          spellCheck={false}
          autoCapitalize="off"
          autoCorrect="off"
          autoFocus
          className={`min-w-0 flex-1 ${compact ? "basis-full" : ""} rounded-md border border-subtle bg-canvas px-2 py-1.5 ${size} text-ink-text outline-none focus:border-flash-400`}
        />
        <button
          type="button"
          onClick={() => void pasteFromClipboard()}
          disabled={busy}
          className={`shrink-0 rounded-md border border-subtle bg-canvas px-3 py-1.5 ${size} font-medium text-ink-text transition hover:bg-row-hover disabled:opacity-50`}
        >
          {t("paste")}
        </button>
        <button
          type="submit"
          disabled={busy || !link.trim()}
          className={`shrink-0 rounded-md bg-flash-500 px-3 py-1.5 ${size} font-semibold text-white transition hover:bg-flash-600 disabled:opacity-50`}
        >
          {busy ? t("signingIn") : t("submit")}
        </button>
      </form>
      {error && (
        <p role="alert" className={`mt-1.5 ${size} leading-snug text-flash-600`}>
          {t(`errors.${error}`)}
        </p>
      )}
    </div>
  );
}
