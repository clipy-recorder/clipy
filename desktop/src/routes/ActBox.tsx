import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslations } from "use-intl";
import {
  actCloseBox,
  actGuideOffer,
  actRunTyped,
  actStartGuide,
  onActBoxOpened,
  type ActGuideOffer,
} from "../lib/bridge";
import { isImeComposing } from "../lib/hotkey";

/** Only a link to a tutorial is worth asking Rust about, not every letter. */
export function mayBeTutorial(text: string): boolean {
  return /youtu|clipy|localhost/i.test(text) && /[./]/.test(text);
}

/**
 * Type a task for Do instead of saying it (`act.rs`, opened from the menu), or
 * paste a link to a tutorial to be guided through it (`act/guide.rs`). The
 * library opens it for one of its recordings.
 */
export default function ActBox() {
  const t = useTranslations("desktop.act.box");
  const input = useRef<HTMLInputElement | null>(null);
  const [task, setTask] = useState("");
  const [offer, setOffer] = useState<ActGuideOffer | null>(null);
  const [starting, setStarting] = useState(false);
  // The words that `offer` is the answer for.
  const [asked, setAsked] = useState("");
  const recording = offer?.kind === "recording";

  const opened = useCallback(() => {
    setTask("");
    setOffer(null);
    setStarting(false);
    input.current?.focus();
    void actGuideOffer(null)
      .then((asked) => {
        if (!asked) return;
        setTask(asked.link ?? "");
        setAsked(asked.link ?? "");
        setOffer(asked);
      })
      .catch(() => {});
  }, []);

  useEffect(() => {
    // The first time, the page can load after it was told.
    opened();
    let off: (() => void) | undefined;
    let disposed = false;
    void onActBoxOpened(opened).then((stop) => {
      if (disposed) stop();
      else off = stop;
    });
    const focus = () => input.current?.focus();
    window.addEventListener("focus", focus);
    return () => {
      disposed = true;
      off?.();
      window.removeEventListener("focus", focus);
    };
  }, [opened]);

  useEffect(() => {
    if (recording) return;
    if (!mayBeTutorial(task)) {
      setOffer(null);
      return;
    }
    let old = false;
    actGuideOffer(task)
      .catch(() => null)
      .then((found) => {
        if (old) return;
        setOffer(found);
        setAsked(task);
      });
    return () => {
      old = true;
    };
  }, [task, recording]);

  const run = () => {
    if (starting || (!offer && !task.trim())) return;
    // A link can be a tutorial, which is only shown and never done: that has
    // to be known, and said, before anything starts.
    if (!recording && mayBeTutorial(task) && asked !== task) return;
    setStarting(true);
    // Rust puts the window away and shows why when it cannot start.
    const started = offer ? actStartGuide(recording ? null : task) : actRunTyped(task);
    void started.catch(() => {}).finally(() => setStarting(false));
  };

  return (
    <main
      className="h-full w-full bg-transparent p-2"
      onKeyDown={(event) => {
        if (!isImeComposing(event.nativeEvent) && event.key === "Escape") void actCloseBox();
      }}
    >
      <div className="act-panel flex h-full flex-col justify-center gap-2 px-5">
        {recording ? (
          <h1 className="act-input truncate">{offer.title}</h1>
        ) : (
          <input
            ref={input}
            autoFocus
            type="text"
            value={task}
            maxLength={2000}
            aria-label={t("label")}
            placeholder={t("placeholder")}
            onChange={(event) => setTask(event.target.value)}
            onKeyDown={(event) => {
              if (!isImeComposing(event.nativeEvent) && event.key === "Enter") run();
            }}
            className="act-input"
          />
        )}
        {offer ? (
          <div className="flex items-center gap-3">
            <p className="min-w-0 flex-1 text-[11px] leading-[14px] text-white/70">
              {t(offer.destination?.kind === "thisComputer" ? "guide.whatLocal" : "guide.what", {
                name: offer.destination?.name ?? "",
              })}
              {offer.backup && offer.backup.kind !== "thisComputer" && ` ${t("guide.backup", { name: offer.backup.name })}`}
              {offer.download && ` ${t("guide.download")}`}
            </p>
            <button
              type="button"
              // The field of a pasted link keeps the keyboard, where Enter does the same.
              autoFocus={recording}
              onClick={run}
              disabled={starting}
              className="act-button"
              data-strong
            >
              {starting ? t("starting") : t("guide.start")}
            </button>
          </div>
        ) : (
          <span className="flex items-center gap-2 text-[11px] text-white/60">
            <span className="rounded-full bg-white/15 px-2 py-0.5 font-bold text-white">{t("beta")}</span>
            {starting ? t("starting") : t("hint")}
          </span>
        )}
      </div>
    </main>
  );
}
