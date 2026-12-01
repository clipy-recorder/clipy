import { useEffect, useState } from "react";
import { useTranslations } from "use-intl";
import { onSettingsWindowTab } from "../lib/bridge";
import { showRecorderFromWhatsNew } from "../lib/whatsNew";
import { isMacOS } from "../lib/platform";
import { SettingsSheet, settingsTabOrDefault, type SettingsTab } from "../components/recorder/SettingsSheet";
import { useSettingsHostConnection } from "../components/recorder/settingsRemote";

/** `#settings` or `#settings/<tab>`: the tab Rust opened the window on. */
function tabFromHash(hash: string): SettingsTab {
  const [, tab] = hash.replace(/^#/, "").split("/");
  return settingsTabOrDefault(tab);
}

/**
 * The Settings window: every Settings entry point in the app opens it. It
 * renders `SettingsSheet`; the settings themselves stay with the popover's
 * Home (see `settingsRemote.ts`).
 */
export default function SettingsWindow() {
  const t = useTranslations("desktop.settings");
  const [tab, setTab] = useState<SettingsTab>(() => tabFromHash(window.location.hash));
  const { data, handlers, waited } = useSettingsHostConnection();

  useEffect(() => {
    let active = true;
    let off: (() => void) | undefined;
    void onSettingsWindowTab((next) => setTab(settingsTabOrDefault(next))).then((fn) => {
      if (active) off = fn;
      else fn();
    });
    return () => {
      active = false;
      off?.();
    };
  }, []);

  if (!data) {
    return (
      <main
        data-tauri-drag-region
        className={`flex h-screen w-screen flex-col items-center justify-center gap-3 bg-surface px-10 text-center text-ink-text ${isMacOS ? "pt-8" : ""}`}
      >
        {waited ? (
          <>
            <p className="max-w-[360px] text-[14px] leading-snug text-ink-secondary">{t("window.unavailable")}</p>
            <button
              type="button"
              onClick={() => void showRecorderFromWhatsNew().catch(() => {})}
              className="rounded-full bg-flash-500 px-4 py-2 text-[13px] font-semibold text-white hover:bg-flash-600"
            >
              {t("window.openClipy")}
            </button>
          </>
        ) : (
          <>
            <span className="clipy-boot-spinner" aria-hidden="true" />
            <span className="text-xs font-medium tracking-wide text-ink-secondary">{t("window.loading")}</span>
          </>
        )}
      </main>
    );
  }

  return (
    <SettingsSheet
      {...data}
      {...handlers}
      tab={tab}
      onTabChange={setTab}
    />
  );
}
