import { useState, type ReactNode } from "react";
import { useTranslations } from "use-intl";
import { openClipboardHistory } from "../../lib/bridge";
import { formatHotkey, hotkeyKeycaps } from "../../lib/hotkey";
import { useDesktopT } from "../../lib/messages";
import { deviceName } from "../../lib/platform";
import type { ClipboardHistorySetting } from "./useClipboardHistorySetting";
import { Icon, SectionTitle, SettingRow, Switch, type IconName } from "./ui";

const PILL =
  "shrink-0 rounded-full border border-strong px-3.5 py-1.5 text-[13px] font-semibold text-ink-text transition-colors hover:border-flash-500/50 hover:bg-flash-500/10 hover:text-flash-600 disabled:opacity-50";

/** Settings → Clipboard: what the history is, what it looks like, its key and its switch. */
export function ClipboardTab({ setting, onShortcuts }: { setting: ClipboardHistorySetting; onShortcuts: () => void }) {
  const t = useTranslations("desktop.settings.clipboardTab");
  const tSettings = useTranslations("desktop.settings");
  const [openError, setOpenError] = useState<string | null>(null);
  const { enabled, shortcut, clash } = setting;
  const hotkey = shortcut?.hotkey ?? "";

  const subtitle = !enabled
    ? tSettings("clipboardSubtitle.off", { device: deviceName })
    : shortcut?.registered
      ? tSettings("clipboardSubtitle.registered", { hotkey: formatHotkey(hotkey), device: deviceName })
      : hotkey
        ? tSettings("clipboardSubtitle.unavailable", { hotkey: formatHotkey(hotkey) })
        : tSettings("clipboardSubtitle.noKey");

  const open = () => {
    setOpenError(null);
    void openClipboardHistory().catch((err) => setOpenError(String(err)));
  };

  return (
    <>
      <div className="px-5 pt-5">
        <div className="settings-stage overflow-hidden rounded-3xl px-6 pb-6 pt-6">
          <h2 className="text-center text-[21px] font-bold leading-tight tracking-[-0.01em] text-[#0a0d16]">{t("title")}</h2>
          <p className="mx-auto mt-1.5 max-w-[440px] text-center text-[13.5px] leading-snug text-[#4b5162]">{t("body")}</p>
          <div className={`transition-opacity ${enabled === false ? "opacity-50" : ""}`}>
            <PickerPreview />
          </div>
          <div className="mt-5 flex flex-wrap items-center justify-center gap-3">
            {hotkey && <Keycaps keys={hotkeyKeycaps(hotkey)} />}
            <button
              type="button"
              disabled={enabled !== true}
              onClick={open}
              className="rounded-full bg-flash-500 px-4 py-2 text-[13.5px] font-semibold text-white transition-colors hover:bg-flash-600 disabled:opacity-50"
            >
              {t("open")}
            </button>
          </div>
          {openError && <p role="alert" className="mt-2 text-center text-[12px] text-flash-600">{openError}</p>}
        </div>
      </div>

      <SettingRow
        title={tSettings("clipboardHistory")}
        subtitle={subtitle}
        trailing={
          <Switch
            checked={enabled ?? false}
            disabled={enabled === null}
            busy={setting.busy}
            onChange={(next) => void setting.setEnabled(next)}
            label={tSettings("clipboardHistory")}
          />
        }
      />
      {enabled && hotkey && clash && (
        <p className="px-5 pt-2 text-[12px] leading-snug text-flash-600">
          {tSettings("clipboardClash", { app: clash, hotkey: formatHotkey(hotkey) })}
        </p>
      )}
      {setting.error && <p role="alert" className="px-5 pt-2 text-[12px] text-flash-600">{setting.error}</p>}
      <SettingRow
        title={t("shortcut")}
        subtitle={t("shortcutHint")}
        trailing={
          <span className="flex items-center gap-2.5">
            {hotkey && <Keycaps keys={hotkeyKeycaps(hotkey)} />}
            <button type="button" onClick={onShortcuts} className={PILL}>{hotkey ? t("change") : t("set")}</button>
          </span>
        }
      />

      <SectionTitle>{t("tricks.title")}</SectionTitle>
      <ul className="grid grid-cols-1 gap-2.5 px-5 sm:grid-cols-2">
        <Trick icon="search" title={t("tricks.search.title")}>{t("tricks.search.body")}</Trick>
        <Trick icon="star" title={t("tricks.star.title")}>{t("tricks.star.body")}</Trick>
        <Trick icon="photo" title={t("tricks.images.title")}>{t("tricks.images.body")}</Trick>
        <Trick icon="lock" title={t("tricks.private.title")}>{t("tricks.private.body", { device: deviceName })}</Trick>
      </ul>
    </>
  );
}

function Trick({ icon, title, children }: { icon: IconName; title: string; children: ReactNode }) {
  return (
    <li className="flex gap-3 rounded-2xl bg-row px-4 py-3.5">
      <span className="flex h-8 w-8 shrink-0 items-center justify-center rounded-xl bg-flash-500/10 text-flash-600">
        <Icon name={icon} size={17} />
      </span>
      <span className="min-w-0">
        <span className="block text-[13.5px] font-semibold leading-tight text-ink-text">{title}</span>
        <span className="mt-1 block text-[12.5px] leading-snug text-ink-secondary">{children}</span>
      </span>
    </li>
  );
}

export function Keycaps({ keys }: { keys: string[] }) {
  return (
    <span className="inline-flex items-center gap-1">
      {keys.map((key, i) => (
        <kbd
          key={`${key}-${i}`}
          className="inline-flex h-7 min-w-7 items-center justify-center rounded-lg border border-strong bg-surface px-2 font-sans text-[13px] font-semibold text-ink-text shadow-[0_1.5px_0_rgb(var(--rc-strong))]"
        >
          {key}
        </kbd>
      ))}
    </span>
  );
}

/** A still of the picker (`routes/ClipboardHistory.tsx`), in its own colours, with sample items. */
function PickerPreview() {
  const t = useDesktopT();
  const s = useTranslations("desktop.settings.clipboardTab.sample");
  const rows = [
    { kind: "text", icon: "lines", text: s("text"), selected: true },
    { kind: "link", icon: "external", text: "northwind.example/launch-plan", selected: false },
    { kind: "color", icon: null, text: "#FF4D29", selected: false },
    { kind: "email", icon: "mail", text: "hello@northwind.example", selected: false },
  ] as const;
  return (
    <div
      aria-hidden
      className="clip-picker mx-auto mt-5 w-full max-w-[430px] select-none overflow-hidden rounded-2xl bg-surface text-ink-text shadow-[0_0_0_1px_rgba(10,13,22,0.08),0_22px_44px_-20px_rgba(10,13,22,0.5)]"
    >
      <div className="clip-strip" />
      <div className="grid gap-2 px-3 pb-2 pt-2.5">
        <div className="clip-search flex h-8 items-center gap-2 rounded-[9px] px-2.5">
          <Icon name="search" size={14} className="clip-search-icon shrink-0" />
          <span className="text-[12.5px] text-ink-muted">{t("clipboard.search")}</span>
        </div>
        <div className="flex gap-1.5">
          {(["all", "text", "images", "favorites"] as const).map((filter) => (
            <span key={filter} data-active={filter === "all"} className="clip-tab clip-tab-still rounded-full px-2.5 py-0.5 text-[11.5px] font-semibold">
              {t(`clipboard.filters.${filter}`)}
            </span>
          ))}
        </div>
      </div>
      <div className="space-y-0.5 px-2 pb-2.5">
        {rows.map((row, i) => (
          <div
            key={row.kind}
            data-kind={row.kind}
            data-selected={row.selected}
            className="clip-row clip-kind clip-still-row flex items-center gap-2.5 rounded-[10px] px-2 py-1.5"
            style={{ animationDelay: `${i * 90}ms` }}
          >
            <span className="clip-tile flex h-7 w-7 shrink-0 items-center justify-center rounded-lg">
              {row.icon ? <Icon name={row.icon} size={14} /> : <span className="clip-swatch h-4 w-4 rounded-[5px] bg-[#ff4d29]" />}
            </span>
            <span className="min-w-0 flex-1 truncate text-[12.5px] font-medium">{row.text}</span>
            <span className="clip-kind-label shrink-0 text-[10.5px] font-semibold">{t(`clipboard.kinds.${row.kind}`)}</span>
          </div>
        ))}
      </div>
    </div>
  );
}
