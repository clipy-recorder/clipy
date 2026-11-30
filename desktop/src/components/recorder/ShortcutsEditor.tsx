import { useCallback, useEffect, useState } from "react";
import { useTranslations } from "use-intl";
import {
  cancelTalkKeyCapture,
  captureTalkKey,
  getRecorderShortcuts,
  getTalkSettings,
  setRecorderShortcut,
  setTalkSettings,
  type RecorderShortcutAction,
  type RecorderShortcutDto,
  type TalkKey,
  type TalkKind,
  type TalkSettingsDto,
} from "../../lib/bridge";
import { formatHotkey, hotkeyKeycaps as keycaps } from "../../lib/hotkey";
import { Icon, Switch } from "./ui";

/** Rows in order; label and hint are `desktop.shortcuts.rows.<action>`. */
const ROWS: RecorderShortcutAction[] = [
  "screenshot_area",
  "screenshot_display",
  "annotation",
  "pause",
  "mic",
  "camera",
  "clipboard_history",
];

const NAMED_TALK_KEYS = ["option", "right_option", "control", "right_control", "fn", "right_shift"] as const;
type NamedTalkKey = (typeof NAMED_TALK_KEYS)[number];
/** The keys Windows names in words (`talk.keysWindows`); the Mac uses symbols. */
const WINDOWS_TALK_KEYS = ["control", "right_control", "right_shift"] as const;
type WindowsTalkKey = (typeof WINDOWS_TALK_KEYS)[number];

/** Keycaps for a talk key: one key, held or pressed twice. Names from `talk.keys`. */
function talkKeycaps(key: TalkKey, name: (key: NamedTalkKey) => string): string[] {
  if (key === "off") return [];
  return [(NAMED_TALK_KEYS as readonly string[]).includes(key) ? name(key as NamedTalkKey) : key.toUpperCase()];
}

function hotkeyFromEvent(e: KeyboardEvent): string | null {
  if (["Meta", "Control", "Alt", "Shift"].includes(e.key)) return null;
  const parts: string[] = [];
  if (e.metaKey) parts.push("Meta");
  if (e.ctrlKey) parts.push("Ctrl");
  if (e.altKey) parts.push("Alt");
  if (e.shiftKey) parts.push("Shift");
  if (parts.length === 0) return null;
  parts.push(e.code);
  return parts.join("+");
}

/**
 * Shortcut rows: label, keycaps, a clear ×. Click the field and press
 * the keys. The start/stop hotkey lives in the same list and reuses the
 * existing update path; the screenshot keys and recording actions go through
 * `set_recorder_shortcut`.
 */
export function ShortcutsEditor({
  stopHotkey,
  onStopHotkeyChange,
  onChange,
}: {
  stopHotkey: string;
  onStopHotkeyChange: (hotkey: string) => Promise<void>;
  /** Called with the fresh rows after any change. */
  onChange?: (rows: RecorderShortcutDto[]) => void;
}) {
  const t = useTranslations("desktop.shortcuts");
  const tTalk = useTranslations("desktop.settings.talk");
  const [rows, setRows] = useState<RecorderShortcutDto[]>([]);
  const [listening, setListening] = useState<RecorderShortcutAction | "stop" | TalkKind | null>(null);
  const listeningTalk = listening === "show" || listening === "dictate";
  const [talk, setTalk] = useState<TalkSettingsDto | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const refresh = useCallback(() => {
    getRecorderShortcuts()
      .then((next) => {
        setRows(next);
        onChange?.(next);
      })
      .catch((err) => setError(String(err)));
  }, [onChange]);
  useEffect(refresh, [refresh]);

  const refreshTalk = useCallback(() => {
    getTalkSettings()
      .then(setTalk)
      .catch(() => setTalk(null));
  }, []);
  useEffect(refreshTalk, [refreshTalk]);
  // The Fn setting can change in System Settings while this is open.
  useEffect(() => {
    window.addEventListener("focus", refreshTalk);
    return () => window.removeEventListener("focus", refreshTalk);
  }, [refreshTalk]);

  const talkChanged = refreshTalk;

  // The talk keys are read by the app itself, so Fn and left or right
  // modifiers can be told apart; the page only shows that it is listening.
  const recordTalkKey = useCallback(
    async (kind: TalkKind) => {
      setError(null);
      setListening(kind);
      try {
        await captureTalkKey(kind);
      } catch (err) {
        setError(String(err));
      } finally {
        // A newer field may have taken over; leave it listening.
        setListening((current) => (current === kind ? null : current));
        talkChanged();
      }
    },
    [talkChanged],
  );

  // Leaving a talk field (another field, another tab, closing Settings)
  // stops the native capture, so a later key press elsewhere is not saved.
  useEffect(() => {
    if (!listeningTalk) return;
    return () => {
      void cancelTalkKeyCapture();
    };
  }, [listeningTalk]);

  const clearTalkKey = useCallback(
    async (kind: TalkKind) => {
      setError(null);
      try {
        await setTalkSettings(kind === "show" ? { key: "off" } : { dictateKey: "off" });
      } catch (err) {
        setError(String(err));
      } finally {
        talkChanged();
      }
    },
    [talkChanged],
  );

  // Pause Music, Spotify or TV while a talk take runs. Off by default.
  const savePauseMedia = useCallback(
    async (pauseMedia: boolean) => {
      setError(null);
      try {
        await setTalkSettings({ pauseMedia });
      } catch (err) {
        setError(String(err));
      } finally {
        talkChanged();
      }
    },
    [talkChanged],
  );

  const commit = useCallback(
    async (target: RecorderShortcutAction | "stop", hotkey: string) => {
      setBusy(true);
      setError(null);
      try {
        if (target === "stop") {
          if (!hotkey) throw new Error(t("stopNeedsKey"));
          await onStopHotkeyChange(hotkey);
        } else {
          await setRecorderShortcut(target, hotkey);
        }
        refresh();
      } catch (err) {
        setError(String(err));
      } finally {
        setBusy(false);
        setListening(null);
      }
    },
    [onStopHotkeyChange, refresh, t],
  );

  useEffect(() => {
    if (!listening || listening === "show" || listening === "dictate") return;
    const onKey = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopPropagation();
      if (e.key === "Escape") {
        setListening(null);
        return;
      }
      if ((e.key === "Backspace" || e.key === "Delete") && listening !== "stop") {
        void commit(listening, "");
        return;
      }
      const hotkey = hotkeyFromEvent(e);
      if (hotkey) void commit(listening, hotkey);
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [listening, commit]);

  const keyField = ({
    active,
    caps,
    label,
    onClick,
    onClear,
    pressText,
  }: {
    active: boolean;
    caps: string[];
    label: string;
    onClick: () => void;
    onClear?: () => void;
    pressText: string;
  }) => (
    <div
      className={`flex h-11 w-full items-center gap-2 rounded-xl border bg-surface px-2.5 transition-colors ${
        active ? "border-flash-500 ring-2 ring-flash-500/25" : "border-subtle"
      }`}
    >
      <button
        type="button"
        disabled={busy}
        onClick={onClick}
        aria-label={label}
        className="flex h-full min-w-0 flex-1 items-center text-left"
      >
        {active ? (
          <span className="text-[12px] text-ink-secondary">{pressText}</span>
        ) : caps.length === 0 ? (
          <span className="text-[12px] text-ink-secondary">{t("clickToSet")}</span>
        ) : (
          <span className="flex items-center gap-1">
            {caps.map((cap, i) => (
              <kbd
                key={`${cap}-${i}`}
                className="inline-flex h-7 min-w-[26px] items-center justify-center whitespace-nowrap rounded-md border border-strong bg-row px-1.5 font-sans text-[12px] font-semibold text-ink-text"
              >
                {cap}
              </kbd>
            ))}
          </span>
        )}
      </button>
      {onClear && caps.length > 0 && !active && (
        <button
          type="button"
          disabled={busy}
          onClick={onClear}
          aria-label={t("clearLabel")}
          title={t("clear")}
          className="flex h-6 w-6 shrink-0 items-center justify-center rounded-full bg-ink-text text-canvas hover:bg-ink-text/80"
        >
          <Icon name="close" size={12} />
        </button>
      )}
    </div>
  );

  const field = (target: RecorderShortcutAction | "stop", hotkey: string, clearable: boolean) => {
    const active = listening === target;
    const caps = keycaps(hotkey);
    return (
      <div
        className={`flex h-11 w-full items-center gap-2 rounded-xl border bg-surface px-2.5 transition-colors ${
          active ? "border-flash-500 ring-2 ring-flash-500/25" : "border-subtle"
        }`}
      >
        <button
          type="button"
          disabled={busy}
          onClick={() => setListening(active ? null : target)}
          aria-label={(() => {
            const name = target === "stop" ? t("stopName") : t(`rows.${target}.label`);
            return hotkey ? t("fieldLabelSet", { name, hotkey: formatHotkey(hotkey) }) : t("fieldLabel", { name });
          })()}
          className="flex h-full min-w-0 flex-1 items-center text-left"
        >
          {active ? (
            <span className="text-[12px] text-ink-secondary">{t("pressKeys")}</span>
          ) : caps.length === 0 ? (
            <span className="text-[12px] text-ink-secondary">{t("clickToSet")}</span>
          ) : (
            <span className="flex items-center gap-1">
              {caps.map((cap, i) => (
                <kbd
                  key={`${cap}-${i}`}
                  className="inline-flex h-7 min-w-[26px] items-center justify-center whitespace-nowrap rounded-md border border-strong bg-row px-1.5 font-sans text-[12px] font-semibold text-ink-text"
                >
                  {cap}
                </kbd>
              ))}
            </span>
          )}
        </button>
        {clearable && hotkey && !active && (
          <button
            type="button"
            disabled={busy}
            onClick={() => void commit(target as RecorderShortcutAction, "")}
            aria-label={t("clearLabel")}
            title={t("clear")}
            className="flex h-6 w-6 shrink-0 items-center justify-center rounded-full bg-ink-text text-canvas hover:bg-ink-text/80"
          >
            <Icon name="close" size={12} />
          </button>
        )}
      </div>
    );
  };

  return (
    <div>
      <Row label={t("startStop")} hint={t("worksAnywhere")}>
        {field("stop", stopHotkey, false)}
      </Row>
      {talk?.supported &&
        (talk.showSupported ? (["show", "dictate"] as const) : (["dictate"] as const)).map((kind) => {
          const key = kind === "show" ? talk.key : talk.dictateKey;
          const name = kind === "show" ? t("talk.label") : t("talk.dictateLabel");
          const caps = talkKeycaps(key, (k) =>
            talk.platform === "windows" && (WINDOWS_TALK_KEYS as readonly string[]).includes(k)
              ? t(`talk.keysWindows.${k as WindowsTalkKey}`)
              : t(`talk.keys.${k}`),
          );
          return (
            <Row key={kind} label={name} hint={kind === "show" ? t("talk.hint") : t("talk.dictateHint")}>
              {keyField({
                active: listening === kind,
                caps,
                label: key === "off" ? t("fieldLabel", { name }) : t("fieldLabelSet", { name, hotkey: caps.join(" ") }),
                // Only one native capture runs at a time: a click while the
                // other talk field listens just stops that one.
                onClick: () => (listeningTalk ? void cancelTalkKeyCapture() : void recordTalkKey(kind)),
                onClear: () => void clearTalkKey(kind),
                pressText: t("talk.press"),
              })}
            </Row>
          );
        })}
      {talk?.supported && (
        <p className="px-5 pb-2 text-[12px] leading-snug text-ink-secondary">
          {talk.platform === "windows" ? t("talk.howToWindows") : t("talk.howTo")}
        </p>
      )}
      {/* Only when they apply: macOS's own use of Fn, and its dictation
          shortcut on a double Control press. */}
      {talk?.supported &&
        [talk.key, talk.dictateKey].includes("fn") &&
        talk.fnUsage !== "nothing" && (
          <p className="px-5 pb-2 text-[12px] leading-snug text-flash-600">{tTalk("fnClash")}</p>
        )}
      {talk?.supported && talk.platform === "mac" && [talk.key, talk.dictateKey].includes("control") && (
        <p className="px-5 pb-2 text-[12px] leading-snug text-ink-secondary">{tTalk("controlHint")}</p>
      )}
      {talk?.supported && talk.pauseMediaSupported && (
        <div className={`flex items-center gap-3 px-5 py-2 ${talk.key === "off" && talk.dictateKey === "off" ? "opacity-50" : ""}`}>
          <div className="min-w-0 flex-1">
            <div className="text-[14px] font-semibold leading-tight text-ink-text">{tTalk("pauseMedia.title")}</div>
            <div className="text-[11px] leading-snug text-ink-secondary">{tTalk("pauseMedia.subtitle")}</div>
          </div>
          <Switch
            checked={talk.pauseMedia}
            disabled={talk.key === "off" && talk.dictateKey === "off"}
            onChange={(on) => void savePauseMedia(on)}
            label={tTalk("pauseMedia.title")}
          />
        </div>
      )}
      {ROWS.map((action) => {
        const current = rows.find((r) => r.action === action);
        return (
          <Row key={action} label={t(`rows.${action}.label`)} hint={t(`rows.${action}.hint`)}>
            {field(action, current?.hotkey ?? "", true)}
          </Row>
        );
      })}
      {error && <p className="px-5 pb-2 text-[12px] text-flash-600">{error}</p>}
    </div>
  );
}

function Row({ label, hint, children }: { label: string; hint: string; children: React.ReactNode }) {
  return (
    <div className="flex items-center gap-3 px-5 py-2">
      <div className="w-[96px] shrink-0">
        <div className="text-[14px] font-semibold leading-tight text-ink-text">{label}</div>
        <div className="text-[11px] leading-snug text-ink-secondary">{hint}</div>
      </div>
      <div className="min-w-0 flex-1">{children}</div>
    </div>
  );
}
