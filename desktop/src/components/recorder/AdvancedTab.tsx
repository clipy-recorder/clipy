import { useEffect, useState } from "react";
import { useTranslations } from "use-intl";
import {
  getAdvancedSettings,
  onAdvancedSettingsChanged,
  setAdvancedSettings,
  type AdvancedSettingsDto,
} from "../../lib/bridge";
import { isLinux, isMacOS } from "../../lib/platform";
import { SettingRow, Switch } from "./ui";

/** An action's error, without the "Error: " a rejection carries. */
function errorText(err: unknown): string {
  const text = err instanceof Error ? err.message : String(err);
  return text.replace(/^(Error:\s*)+/, "");
}

/**
 * Settings → Advanced: puts Clipy's own windows and a debug overlay into
 * recordings, for when someone shows a problem with Clipy itself. Rust owns the values
 * (`capture_visibility.rs`) and refuses a change during a recording, so the
 * error from a refused change is shown here.
 */
export function AdvancedTab() {
  const t = useTranslations("desktop.settings.advanced");
  const [settings, setSettings] = useState<AdvancedSettingsDto | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let active = true;
    const refresh = () => {
      getAdvancedSettings()
        .then((next) => {
          if (active) setSettings(next);
        })
        .catch((err: unknown) => {
          if (active) setError(errorText(err));
        });
    };
    refresh();
    const unlisten = onAdvancedSettingsChanged((next) => {
      if (active) setSettings(next);
    });
    window.addEventListener("focus", refresh);
    return () => {
      active = false;
      window.removeEventListener("focus", refresh);
      void unlisten.then((stop) => stop());
    };
  }, []);

  const save = async (next: AdvancedSettingsDto) => {
    setSaving(true);
    setError(null);
    try {
      setSettings(await setAdvancedSettings(next));
    } catch (err) {
      setError(errorText(err));
    } finally {
      setSaving(false);
    }
  };

  const enabled = settings?.enabled ?? false;
  const recordControls = settings?.recordControls ?? false;
  const recordClipboard = settings?.recordClipboard ?? false;
  const debugOverlay = settings?.debugOverlay ?? false;
  const loaded = settings !== null;

  return (
    <div>
      <p className="px-5 pb-1 pt-4 text-[12px] leading-snug text-ink-secondary">{t("intro")}</p>
      {error && (
        <div role="alert" className="mx-5 mt-2 rounded-xl bg-flash-50 px-3 py-2 text-[12px] leading-snug text-flash-600">
          {error}
        </div>
      )}
      <SettingRow
        icon="bug"
        title={t("mode.title")}
        subtitle={t("mode.subtitle")}
        trailing={
          <Switch
            checked={enabled}
            busy={saving}
            disabled={!loaded}
            onChange={(v) => settings && void save({ ...settings, enabled: v })}
            label={t("mode.title")}
          />
        }
      />
      <SettingRow
        title={t("controls.title")}
        subtitle={isLinux ? t("controls.linux") : t("controls.subtitle")}
        disabled={!enabled || isLinux}
        trailing={
          <Switch
            checked={enabled && (isLinux || recordControls)}
            busy={saving}
            disabled={!loaded || !enabled || isLinux}
            onChange={(v) => settings && void save({ ...settings, recordControls: v })}
            label={t("controls.title")}
          />
        }
      />
      <SettingRow
        title={t("clipboard.title")}
        subtitle={isLinux ? t("clipboard.linux") : t("clipboard.subtitle")}
        disabled={!enabled}
        trailing={
          <Switch
            checked={enabled && recordClipboard}
            busy={saving}
            disabled={!loaded || !enabled}
            onChange={(v) => settings && void save({ ...settings, recordClipboard: v })}
            label={t("clipboard.title")}
          />
        }
      />
      <SettingRow
        title={t("overlay.title")}
        subtitle={t("overlay.subtitle")}
        disabled={!enabled}
        trailing={
          <Switch
            checked={enabled && debugOverlay}
            busy={saving}
            disabled={!loaded || !enabled}
            onChange={(v) => settings && void save({ ...settings, debugOverlay: v })}
            label={t("overlay.title")}
          />
        }
      />
      <p className="px-5 pt-3 text-[12px] leading-snug text-ink-secondary">
        {isMacOS ? t("footer.mac") : t("footer.other")}
      </p>
    </div>
  );
}
