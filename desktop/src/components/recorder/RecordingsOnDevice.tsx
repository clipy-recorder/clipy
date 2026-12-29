import { useEffect, useState } from "react";
import { useTranslations } from "use-intl";
import { getRecordingsOnDevice, setRecordingsOnDevice } from "../../lib/bridge";
import { deviceName } from "../../lib/platform";
import { SettingRow, Switch } from "./ui";

/**
 * Settings, Transcription: keep the recordings made on this computer on it,
 * although someone is signed in. Off by default, so Clipy transcribes them
 * online. `--on-device` does the same for one recording an agent starts
 * (`mark_on_device_take` in `local`). Official app only: Clipy Local sends
 * nothing to Clipy.
 */
export function RecordingsOnDevice() {
  const t = useTranslations("desktop.settings.transcribeWith.onDevice");
  const [on, setOn] = useState<boolean | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    // Also shown in the Settings window: read again on focus.
    const refresh = () => {
      getRecordingsOnDevice()
        .then(setOn)
        .catch((err) => setError(String(err)));
    };
    refresh();
    window.addEventListener("focus", refresh);
    return () => window.removeEventListener("focus", refresh);
  }, []);

  const toggle = async (next: boolean) => {
    setSaving(true);
    setError(null);
    try {
      setOn(await setRecordingsOnDevice(next));
    } catch (err) {
      setError(String(err));
    } finally {
      setSaving(false);
    }
  };

  const title = t("title", { device: deviceName });
  return (
    <>
      <SettingRow
        title={title}
        subtitle={t("subtitle")}
        more={t("more", { device: deviceName })}
        trailing={<Switch checked={on === true} disabled={on === null || saving} onChange={(next) => void toggle(next)} label={title} />}
      />
      {error && <p className="px-5 pt-2 text-[12px] text-flash-600">{error}</p>}
    </>
  );
}
