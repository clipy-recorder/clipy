import { useCallback, useEffect, useState } from "react";
import {
  getClipboardHistoryEnabled,
  getClipboardKeyClash,
  getRecorderShortcuts,
  setClipboardHistoryEnabled,
  type RecorderShortcutDto,
} from "../../lib/bridge";

export interface ClipboardHistorySetting {
  /** Null until Rust answers. */
  enabled: boolean | null;
  busy: boolean;
  error: string | null;
  /** The key that opens the picker right now. */
  shortcut: RecorderShortcutDto | null;
  /** Another running clipboard app that opens on the same key. */
  clash: string | null;
  setEnabled: (enabled: boolean) => Promise<void>;
  onShortcutsChange: (rows: RecorderShortcutDto[]) => void;
}

/** Whether clipboard history is on, and the key that opens it. */
export function useClipboardHistorySetting(): ClipboardHistorySetting {
  const [enabled, setEnabledState] = useState<boolean | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [shortcut, setShortcut] = useState<RecorderShortcutDto | null>(null);
  const [clash, setClash] = useState<string | null>(null);

  const onShortcutsChange = useCallback((rows: RecorderShortcutDto[]) => {
    setShortcut(rows.find((row) => row.action === "clipboard_history") ?? null);
    getClipboardKeyClash().then(setClash).catch(() => setClash(null));
  }, []);
  const refreshShortcut = useCallback(() => {
    getRecorderShortcuts().then(onShortcutsChange).catch(() => {});
  }, [onShortcutsChange]);

  useEffect(() => {
    const refresh = () => {
      getClipboardHistoryEnabled().then(setEnabledState).catch((err) => setError(String(err)));
      refreshShortcut();
    };
    refresh();
    // Setup and What's new can change it too: read again on focus.
    window.addEventListener("focus", refresh);
    return () => window.removeEventListener("focus", refresh);
  }, [refreshShortcut]);

  const setEnabled = async (next: boolean) => {
    setBusy(true);
    setError(null);
    try {
      await setClipboardHistoryEnabled(next);
      setEnabledState(next);
    } catch (err) {
      setError(String(err));
      // A partial failure (off, but the file could not be deleted) still
      // changed the state, so show what it is now.
      getClipboardHistoryEnabled().then(setEnabledState).catch(() => {});
    } finally {
      setBusy(false);
      refreshShortcut();
    }
  };

  return { enabled, busy, error, shortcut, clash, setEnabled, onShortcutsChange };
}
