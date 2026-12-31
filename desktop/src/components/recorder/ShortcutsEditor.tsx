import { useCallback, useEffect, useId, useRef, useState } from "react";
import { useTranslations } from "use-intl";
import {
  cancelTalkKeyCapture,
  captureTalkKey,
  getRecorderShortcuts,
  getTalkSettings,
  openPrivacySettings,
  setRecorderShortcut,
  setTalkSettings,
  type RecorderShortcutAction,
  type RecorderShortcutDto,
  type TalkKey,
  type TalkKind,
  type TalkSettingsDto,
} from "../../lib/bridge";
import {
  formatHotkey,
  hotkeyFromEvent,
  hotkeyKeycaps as keycaps,
  isCombination,
  isImeComposing,
  shortcutCaptureAction,
} from "../../lib/hotkey";
import { useDesktopT } from "../../lib/messages";
import { isMacOS } from "../../lib/platform";
import { inlineKeyLabel } from "../tips/tipKeys";
import { Icon, InfoTip, Switch } from "./ui";

const PILL =
  "shrink-0 rounded-full border border-strong px-3.5 py-1.5 text-[13px] font-semibold text-ink-text transition-colors hover:border-flash-500/50 hover:bg-flash-500/10 hover:text-flash-600 disabled:opacity-50";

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

const NAMED_TALK_KEYS = ["option", "right_option", "control", "right_control", "fn", "right_shift", "right_command"] as const;
type NamedTalkKey = (typeof NAMED_TALK_KEYS)[number];
/** The keys Windows names in words (`talk.keysWindows`); the Mac uses symbols. */
export const WINDOWS_TALK_KEYS = ["control", "right_control", "right_shift"] as const;
export type WindowsTalkKey = (typeof WINDOWS_TALK_KEYS)[number];

/** The keys offered to click while a talk field listens. */
const TALK_KEY_CHOICES: Record<TalkSettingsDto["platform"], TalkKey[]> = {
  mac: ["fn", "option", "right_option", "control", "right_shift"],
  windows: ["right_control", "right_shift", "control", "f9"],
  linux: ["right_control", "right_shift", "control", "f9"],
};

/** For Do on a Mac: its default in the beta (`beta_do_key`), and the right Command key, which only Do takes (`key_allowed_here`). */
const MAC_DO_KEY_CHOICES: TalkKey[] = ["Ctrl+Shift+KeyD", "right_command"];

/** Option covers Right Option too (`TalkKey::overlaps` in talk.rs). */
function sameTalkKey(a: TalkKey, b: TalkKey): boolean {
  const family = (key: TalkKey) => (key === "right_option" ? "option" : key === "right_control" ? "control" : key);
  return family(a) === family(b);
}

type Field = RecorderShortcutAction | "stop" | TalkKind;

/** Keycaps for a talk key: one key or a combination, held or pressed twice. Names from `talk.keys`. */
export function talkKeycaps(key: TalkKey, name: (key: NamedTalkKey) => string): string[] {
  if (key === "off") return [];
  if (isCombination(key)) return keycaps(key);
  return [(NAMED_TALK_KEYS as readonly string[]).includes(key) ? name(key as NamedTalkKey) : key.toUpperCase()];
}

/**
 * A configured key the backend reports as not live. An empty hotkey is off,
 * not broken. Clipboard history is left alone while its switch is off or
 * still loading: `registered: false` there means the shortcut is dormant.
 */
function unavailableShortcut(
  action: RecorderShortcutAction,
  row: RecorderShortcutDto | undefined,
  clipboardHistoryEnabled: boolean | null,
): boolean {
  if (!row?.hotkey || row.registered) return false;
  if (action === "clipboard_history" && clipboardHistoryEnabled !== true) return false;
  return true;
}

/**
 * Shortcut rows: label, keycaps, a clear ×. Click the field and press
 * the keys. The start/stop hotkey lives in the same list and reuses the
 * existing update path; the screenshot keys and recording actions go through
 * `set_recorder_shortcut`. A configured key that is not actually live shows
 * a warning under its field.
 */
export function ShortcutsEditor({
  stopHotkey,
  onStopHotkeyChange,
  onReset,
  onChange,
  clipboardHistoryEnabled,
}: {
  stopHotkey: string;
  onStopHotkeyChange: (hotkey: string) => Promise<void>;
  /** Puts every shortcut back to its default, start/stop included. */
  onReset: () => Promise<void>;
  /** Called with the fresh rows after any change. */
  onChange?: (rows: RecorderShortcutDto[]) => void;
  /**
   * Clipboard history's own switch. `null` while that preference is still
   * loading.
   */
  clipboardHistoryEnabled: boolean | null;
}) {
  const t = useTranslations("desktop.shortcuts");
  const tTalk = useTranslations("desktop.settings.talk");
  const desktopT = useDesktopT();
  const id = useId();
  const fields = useRef<Partial<Record<Field, HTMLButtonElement | null>>>({});
  const [rows, setRows] = useState<RecorderShortcutDto[]>([]);
  const [listening, setListening] = useState<Field | null>(null);
  const listeningTalk = listening === "show" || listening === "dictate" || listening === "do";
  const [talk, setTalk] = useState<TalkSettingsDto | null>(null);
  /** What went wrong, shown under the field it is about (`null`: the list). */
  const [error, setErrorAt] = useState<{ at: Field | null; text: string } | null>(null);
  const setError = useCallback(
    (text: string | null, at: Field | null = null) => setErrorAt(text === null ? null : { at, text }),
    [],
  );
  const errorLine = useRef<HTMLParagraphElement>(null);
  // The list is longer than the window.
  useEffect(() => {
    if (error) errorLine.current?.scrollIntoView?.({ block: "nearest" });
  }, [error]);
  const [confirmReset, setConfirmReset] = useState(false);
  const [busy, setBusy] = useState(false);

  // Drops a slower response once a newer read has started, so a focus
  // recheck cannot paint status from before the latest edit.
  const requestSeq = useRef(0);

  const refresh = useCallback((reportError = true) => {
    const seq = ++requestSeq.current;
    getRecorderShortcuts()
      .then((next) => {
        if (seq !== requestSeq.current) return;
        setRows(next);
        onChange?.(next);
      })
      .catch((err) => {
        if (seq !== requestSeq.current || !reportError) return;
        setError(String(err));
      });
  }, [onChange]);
  useEffect(() => {
    refresh();
  }, [refresh]);
  // Another app can take a key while this window is in the background.
  // Recheck when it comes back. A failed recheck leaves the list and any
  // edit error as they are.
  useEffect(() => {
    const onFocus = () => refresh(false);
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [refresh]);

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
        setError(String(err), kind);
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

  const saveTalkKey = useCallback(
    async (kind: TalkKind, key: TalkKey) => {
      setError(null);
      try {
        await setTalkSettings(kind === "show" ? { key } : kind === "dictate" ? { dictateKey: key } : { doKey: key });
      } catch (err) {
        setError(String(err), kind);
      } finally {
        talkChanged();
      }
    },
    [setError, talkChanged],
  );

  /** A key chosen here, not by the native capture, which stops. */
  const chooseTalkKey = useCallback(
    async (kind: TalkKind, key: TalkKey) => {
      setListening(null);
      await cancelTalkKeyCapture().catch(() => {});
      await saveTalkKey(kind, key);
    },
    [saveTalkKey],
  );

  // One key on its own is read by the app; a combination is read here, as
  // for every other shortcut.
  useEffect(() => {
    if (!listeningTalk) return;
    const onKey = (e: KeyboardEvent) => {
      const combination = hotkeyFromEvent(e);
      if (!combination || !isCombination(combination)) return;
      e.preventDefault();
      e.stopPropagation();
      void chooseTalkKey(listening as TalkKind, combination);
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [listening, listeningTalk, chooseTalkKey]);

  const reset = useCallback(async () => {
    setConfirmReset(false);
    setBusy(true);
    setError(null);
    try {
      await onReset();
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
      refresh();
      talkChanged();
    }
  }, [onReset, refresh, setError, talkChanged]);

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

  const saveSounds = useCallback(
    async (sounds: boolean) => {
      setError(null);
      try {
        await setTalkSettings({ sounds });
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
        setError(err instanceof Error ? err.message : String(err), target);
      } finally {
        setBusy(false);
        setListening(null);
      }
    },
    [onStopHotkeyChange, refresh, t],
  );

  useEffect(() => {
    if (!listening || listeningTalk || busy) return;
    const target = listening as RecorderShortcutAction | "stop";
    const onKey = (e: KeyboardEvent) => {
      const action = shortcutCaptureAction(e, { canClear: listening !== "stop" });
      // Composing text never cancels or clears the capture; the IME keeps the key.
      if (action.kind === "compose") return;
      if (action.kind === "leave") {
        setListening(null);
        return;
      }
      e.preventDefault();
      e.stopPropagation();
      if (action.kind === "alone") setError(t(isMacOS ? "needsModifier" : "needsModifierPc"), target);
      else if (action.kind === "cancel") setListening(null);
      else if (action.kind === "clear") void commit(target, "");
      else if (action.kind === "set") void commit(target, action.hotkey);
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [listening, listeningTalk, busy, commit, setError, t]);

  const keyField = ({
    target,
    caps,
    name,
    hotkey,
    onCapture,
    onCancel,
    onClear,
    pressText,
    describedBy,
  }: {
    target: Field;
    caps: string[];
    name: string;
    hotkey: string;
    onCapture: () => void;
    onCancel: () => void;
    onClear?: () => void;
    pressText: string;
    /** Extra description, such as a warning under the row. */
    describedBy?: string;
  }) => {
    const active = listening === target;
    const hintId = `${id}-${target}-hint`;
    const listeningId = `${id}-listening`;
    return (
      <div
        className={`flex h-11 w-full items-center gap-2 rounded-xl border bg-surface px-2.5 transition-colors ${
          active ? "border-flash-500 ring-2 ring-flash-500/25" : "border-subtle"
        }`}
      >
        <button
          type="button"
          ref={(node) => { fields.current[target] = node; }}
          aria-disabled={busy || undefined}
          aria-describedby={[hintId, active ? listeningId : null, describedBy].filter(Boolean).join(" ")}
          onBlur={() => { if (active) onCancel(); }}
          onKeyDown={(event) => {
            if (!active || event.key !== "Escape" || isImeComposing(event.nativeEvent)) return;
            event.preventDefault();
            event.stopPropagation();
            onCancel();
          }}
          onClick={() => { if (!busy) onCapture(); }}
          aria-label={hotkey ? t("fieldLabelSet", { name, hotkey }) : t("fieldLabel", { name })}
          className="flex h-full min-w-0 flex-1 items-center rounded-lg text-left"
        >
          {active ? (
            <span id={listeningId} role="status" className="text-[12px] text-ink-secondary">{pressText}</span>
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
            onClick={() => {
              fields.current[target]?.focus();
              onClear();
            }}
            aria-label={`${t("clearLabel")}: ${name}`}
            title={t("clear")}
            className="flex h-6 w-6 shrink-0 items-center justify-center rounded-full bg-ink-text text-canvas hover:bg-ink-text/80"
          >
            <Icon name="close" size={12} />
          </button>
        )}
      </div>
    );
  };

  const field = (target: RecorderShortcutAction | "stop", name: string, hotkey: string, describedBy?: string) =>
    keyField({
      target,
      caps: keycaps(hotkey),
      name,
      hotkey: hotkey ? formatHotkey(hotkey) : "",
      onCapture: () => setListening(listening === target ? null : target),
      onCancel: () => setListening((current) => current === target ? null : current),
      onClear: target === "stop" || !hotkey ? undefined : () => void commit(target, ""),
      pressText: t("pressKeys"),
      describedBy,
    });

  const problem = (target: Field) =>
    error?.at === target ? (
      <p ref={errorLine} role="alert" className="text-[12px] leading-snug text-flash-600">{error.text}</p>
    ) : null;

  const talkKeyName = (key: TalkKey) =>
    talkKeycaps(key, (k) =>
      // Linux offers Windows' keys (Ctrl, Right Ctrl, Right Shift, F-keys).
      talk?.platform !== "mac" && (WINDOWS_TALK_KEYS as readonly string[]).includes(k)
        ? t(`talk.keysWindows.${k as WindowsTalkKey}`)
        : t(`talk.keys.${k}`),
    );

  /** What else answers to this key. Hidden while the field asks for a new one. */
  const clashLine = (kind: TalkKind, key: TalkKey) => {
    const clash = listening === kind ? undefined : talk?.clashes.find((one) => one.kind === kind);
    if (!talk || !clash) return null;
    const label = inlineKeyLabel(key, talk.platform, desktopT);
    return (
      <p id={`${id}-${kind}-clash`} role="status" className="text-[12px] leading-snug text-flash-600">
        {clash.reason === "app"
          ? t("talk.clash.app", { app: clash.app ?? "", key: label })
          : clash.reason === "taken"
            ? t("talk.clash.taken", { key: label })
            : t("talk.clash.filterKeys", { key: label })}
      </p>
    );
  };

  /** Keys to click while a talk field listens, for a hand that is not sure what works. */
  const choices = (kind: TalkKind) => {
    if (listening !== kind || !talk) return null;
    const taken = { show: [talk.dictateKey, talk.doKey], dictate: [talk.key, talk.doKey], do: [talk.key, talk.dictateKey] }[kind];
    return (
      <div className="flex flex-wrap items-center gap-1.5">
        <span className="text-[12px] text-ink-secondary">{t("talk.orPick")}</span>
        {[...(kind === "do" && talk.platform === "mac" ? MAC_DO_KEY_CHOICES : []), ...TALK_KEY_CHOICES[talk.platform]]
          .filter((key) => !taken.some((other) => sameTalkKey(key, other)))
          .map((key) => (
            <button
              key={key}
              type="button"
              tabIndex={-1}
              // Keeps the field listening until the click lands.
              onMouseDown={(event) => event.preventDefault()}
              onClick={() => void chooseTalkKey(kind, key)}
              className="h-7 rounded-md border border-strong bg-surface px-2 text-[12px] font-semibold text-ink-text transition-colors hover:border-flash-500/50 hover:text-flash-600"
            >
              {inlineKeyLabel(key, talk.platform, desktopT)}
            </button>
          ))}
      </div>
    );
  };

  return (
    <div>
      <Row id={`${id}-stop`} label={t("startStop")} hint={t("worksAnywhere")} warning={problem("stop")}>
        {field("stop", t("stopName"), stopHotkey)}
      </Row>
      {talk?.supported &&
        ([
          ...(talk.showSupported ? (["show"] as const) : []),
          "dictate" as const,
          // Only once Do is turned on in Settings, Do.
          ...(talk.doOn ? (["do"] as const) : []),
        ]).map((kind) => {
          const key = { show: talk.key, dictate: talk.dictateKey, do: talk.doKey }[kind];
          const name = { show: t("talk.label"), dictate: t("talk.dictateLabel"), do: t("talk.doLabel") }[kind];
          const hint = { show: t("talk.hint"), dictate: t("talk.dictateHint"), do: t("talk.doHint") }[kind];
          const caps = talkKeyName(key);
          const clash = clashLine(kind, key);
          return (
            <Row key={kind} id={`${id}-${kind}`} label={name} hint={hint} warning={problem(kind) ?? choices(kind) ?? clash}>
              {keyField({
                target: kind,
                caps,
                name,
                hotkey: caps.join(" "),
                // Only one native capture runs at a time: a click while the
                // other talk field listens just stops that one.
                onCapture: () => (listeningTalk ? void cancelTalkKeyCapture() : void recordTalkKey(kind)),
                onCancel: () => void cancelTalkKeyCapture(),
                onClear: () => void saveTalkKey(kind, "off"),
                pressText: t("talk.press"),
                describedBy: clash ? `${id}-${kind}-clash` : undefined,
              })}
            </Row>
          );
        })}
      {talk?.supported && (
        <div className="flex items-center gap-1 px-5 pb-2">
          <p id={`${id}-how-to`} className="text-[12px] leading-snug text-ink-secondary">
            {talk.platform !== "mac" ? t("talk.howToWindows") : t("talk.howTo")}
          </p>
          <InfoTip text={talk.platform !== "mac" ? t("talk.howToWindowsMore") : t("talk.howToMore")} labelledBy={`${id}-how-to`} />
        </div>
      )}
      {/* Only when they apply: macOS's own use of Fn, and its dictation
          shortcut on a double Control press. */}
      {talk?.supported &&
        [talk.key, talk.dictateKey, talk.doKey].includes("fn") &&
        talk.fnUsage !== "nothing" && (
          <div className="px-5 pb-2">
            <p className="text-[12px] leading-snug text-flash-600">{tTalk("fnClash")}</p>
            <button
              type="button"
              onClick={() => void openPrivacySettings("keyboard").catch((err) => setError(String(err)))}
              className="mt-1 text-[12px] font-semibold text-sheet-link hover:underline"
            >
              {tTalk("openKeyboard")}
            </button>
          </div>
        )}
      {talk?.supported && talk.platform === "mac" && [talk.key, talk.dictateKey, talk.doKey].includes("control") && (
        <p className="px-5 pb-2 text-[12px] leading-snug text-ink-secondary">{tTalk("controlHint")}</p>
      )}
      {talk?.supported && talk.pauseMediaSupported && (
        <div className={`flex items-center gap-3 px-5 py-2 ${talk.key === "off" && talk.dictateKey === "off" ? "opacity-50" : ""}`}>
          <div className="min-w-0 flex-1">
            <div className="flex items-center gap-1">
              <div id={`${id}-pause-media`} className="text-[14px] font-semibold leading-tight text-ink-text">{tTalk("pauseMedia.title")}</div>
              <InfoTip text={tTalk("pauseMedia.more")} labelledBy={`${id}-pause-media`} />
            </div>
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
      {talk?.supported && (
        <div className={`flex items-center gap-3 px-5 py-2 ${talk.key === "off" && talk.dictateKey === "off" ? "opacity-50" : ""}`}>
          <div className="min-w-0 flex-1">
            <div className="flex items-center gap-1">
              <div id={`${id}-sounds`} className="text-[14px] font-semibold leading-tight text-ink-text">{tTalk("sounds.title")}</div>
              <InfoTip text={tTalk("sounds.more")} labelledBy={`${id}-sounds`} />
            </div>
            <div className="text-[11px] leading-snug text-ink-secondary">{tTalk("sounds.subtitle")}</div>
          </div>
          <Switch
            checked={talk.sounds}
            disabled={talk.key === "off" && talk.dictateKey === "off"}
            onChange={(on) => void saveSounds(on)}
            label={tTalk("sounds.title")}
          />
        </div>
      )}
      {ROWS.map((action) => {
        const current = rows.find((r) => r.action === action);
        // Hidden while that field is listening: the warning describes the
        // key that is saved, and the field is asking for a new one.
        const unavailable =
          listening !== action && unavailableShortcut(action, current, clipboardHistoryEnabled);
        const warningId = `${id}-${action}-unavailable`;
        return (
          <Row
            key={action}
            id={`${id}-${action}`}
            label={t(`rows.${action}.label`)}
            hint={t(`rows.${action}.hint`)}
            warning={
              problem(action) ?? (unavailable ? (
                <p id={warningId} role="status" className="text-[11px] leading-snug text-flash-600">
                  {t("unavailable")}
                </p>
              ) : null)
            }
          >
            {field(action, t(`rows.${action}.label`), current?.hotkey ?? "", unavailable ? warningId : undefined)}
          </Row>
        );
      })}
      <div className="mt-2 flex items-center gap-3 border-t border-subtle px-5 pt-4">
        <p className="min-w-0 flex-1 text-[12px] leading-snug text-ink-secondary">
          {confirmReset ? t("reset.ask") : t("reset.hint")}
        </p>
        {confirmReset && (
          <button type="button" onClick={() => setConfirmReset(false)} className={PILL}>{t("reset.cancel")}</button>
        )}
        <button
          type="button"
          disabled={busy}
          onClick={() => (confirmReset ? void reset() : setConfirmReset(true))}
          className={PILL}
        >
          {confirmReset ? t("reset.confirm") : t("reset.action")}
        </button>
      </div>
      {error && error.at === null && (
        <p ref={errorLine} role="alert" className="px-5 pb-2 pt-2 text-[12px] text-flash-600">{error.text}</p>
      )}
    </div>
  );
}

function Row({
  id,
  label,
  hint,
  children,
  warning,
}: {
  id: string;
  label: string;
  hint: string;
  children: React.ReactNode;
  warning?: React.ReactNode;
}) {
  return (
    <div className="grid grid-cols-[96px_minmax(0,1fr)] items-center gap-x-3 px-5 py-2">
      <div>
        <div className="text-[14px] font-semibold leading-tight text-ink-text">{label}</div>
        <div id={`${id}-hint`} className="text-[11px] leading-snug text-ink-secondary">{hint}</div>
      </div>
      <div className="min-w-0">{children}</div>
      {warning && <div className="col-start-2 min-w-0 pt-1">{warning}</div>}
    </div>
  );
}
