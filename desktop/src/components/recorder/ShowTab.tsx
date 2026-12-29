import { useEffect, useState, type ReactNode } from "react";
import { useTranslations } from "use-intl";
import { getTalkSettings, type TalkSettingsDto } from "../../lib/bridge";
import { isCombination } from "../../lib/hotkey";
import { useDesktopT } from "../../lib/messages";
import { TipArt, useReducedMotion } from "../tips/TipArt";
import {
  POINTER_KEY,
  defaultHotkeys,
  escLabel,
  hasKey,
  inlineKeyLabel,
  tipBodyKey,
  tipNoteKey,
  type TipCopyInput,
} from "../tips/tipKeys";
import "../tips/tips.css";
import { Icon, SectionTitle, SettingRow, type IconName } from "./ui";

const PILL =
  "shrink-0 rounded-full border border-strong px-3.5 py-1.5 text-[13px] font-semibold text-ink-text transition-colors hover:border-flash-500/50 hover:bg-flash-500/10 hover:text-flash-600";

/** The lesson, in the order a take happens. Pictures and words are the tips'. */
const STEPS = ["talkIntro", "talkPoint", "talkPasted", "talkHandsFree", "talkHandsFreeStop"] as const;
/** Long enough for each picture to play through and its words to be read. */
const STEP_MS = 7000;

const SAYINGS: { key: "design" | "bug" | "support" | "report"; icon: IconName }[] = [
  { key: "design", icon: "sparkle" },
  { key: "bug", icon: "bug" },
  { key: "support", icon: "mail" },
  { key: "report", icon: "notes" },
];

/** Settings → Show and Tell: how to talk and point at the screen, one step at a time. */
export function ShowTab({ onShortcuts }: { onShortcuts: () => void }) {
  const t = useTranslations("desktop.settings.showTab");
  const desktopT = useDesktopT();
  const tKeys = useTranslations("desktop.shortcuts.talk");
  const [talk, setTalk] = useState<TalkSettingsDto | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let active = true;
    const read = () =>
      void getTalkSettings()
        .then((next) => active && setTalk(next))
        .catch((err) => active && setError(String(err)));
    read();
    window.addEventListener("focus", read);
    return () => {
      active = false;
      window.removeEventListener("focus", read);
    };
  }, []);

  if (error && !talk) return <p role="alert" className="px-5 pt-5 text-[13px] text-flash-600">{error}</p>;
  if (!talk) return null;
  if (!talk.showSupported) return <p className="px-5 pt-5 text-[14px] leading-relaxed text-ink-secondary">{t("unsupported")}</p>;
  const keyName = (key: string) => (hasKey(key) ? inlineKeyLabel(key, talk.platform, desktopT) : t("noKey"));

  return (
    <>
      <p className="px-5 pt-5 text-[14px] leading-relaxed text-ink-secondary">{t("intro")}</p>
      <Lesson talk={talk} />

      <SectionTitle>{t("sayings.title")}</SectionTitle>
      <ul className="grid grid-cols-1 gap-2.5 px-5 sm:grid-cols-2">
        {SAYINGS.map(({ key, icon }) => (
          <li key={key} className="rounded-2xl rounded-bl-md bg-row px-4 py-3.5">
            <span className="flex items-center gap-1.5 text-[11.5px] font-semibold text-flash-600">
              <Icon name={icon} size={14} />
              {t(`sayings.${key}.who`)}
            </span>
            <span className="mt-1.5 block text-[13.5px] font-medium leading-snug text-ink-text">{t(`sayings.${key}.words`)}</span>
          </li>
        ))}
      </ul>

      <SectionTitle>{t("keys")}</SectionTitle>
      <SettingRow title={tKeys("label")} subtitle={t("showHint")} trailing={<KeyName>{keyName(talk.key)}</KeyName>} />
      <SettingRow title={tKeys("dictateLabel")} subtitle={t("dictateHint")} trailing={<KeyName>{keyName(talk.dictateKey)}</KeyName>} />
      <SettingRow
        title={t("changeKeys")}
        subtitle={t("changeKeysHint")}
        trailing={<button type="button" onClick={onShortcuts} className={PILL}>{t("openShortcuts")}</button>}
      />
    </>
  );
}

function KeyName({ children }: { children: ReactNode }) {
  return <kbd className="rounded-lg border border-strong bg-surface px-2.5 py-1 font-sans text-[13px] font-semibold text-ink-text shadow-[0_1.5px_0_rgb(var(--rc-strong))]">{children}</kbd>;
}

/** The steps play one after another until one is picked. */
function Lesson({ talk }: { talk: TalkSettingsDto }) {
  const t = useTranslations("desktop.settings.showTab");
  const desktopT = useDesktopT();
  const rich = useTranslations("desktop") as unknown as { rich: (key: string, values: Record<string, unknown>) => ReactNode };
  const reducedMotion = useReducedMotion();
  const [step, setStep] = useState(0);
  const [playing, setPlaying] = useState(true);
  const autoplay = playing && !reducedMotion;

  useEffect(() => {
    if (!autoplay) return;
    const timer = window.setTimeout(() => setStep((at) => (at + 1) % STEPS.length), STEP_MS);
    return () => window.clearTimeout(timer);
  }, [autoplay, step]);

  const tip: TipCopyInput = {
    id: STEPS[step],
    platform: talk.platform,
    showKey: talk.key,
    dictateKey: talk.dictateKey,
    talkKey: talk.key,
    // As `space_hands_free` in talk.rs: Control keeps Control+Space, and a
    // combination is already several keys.
    spaceHandsFree: talk.key !== "control" && !isCombination(talk.key),
  };
  const hotkeys = defaultHotkeys(talk.platform);
  const bodyKey = tipBodyKey(tip, hotkeys);
  const kbd = (label: string) => () => (
    <kbd className="mx-0.5 inline-block whitespace-nowrap rounded-md border border-strong bg-surface px-1.5 py-px font-sans text-[12.5px] font-semibold text-ink-text">{label}</kbd>
  );
  const values = {
    key: kbd(hasKey(talk.key) ? inlineKeyLabel(talk.key, talk.platform, desktopT) : "?"),
    point: kbd(inlineKeyLabel(POINTER_KEY, talk.platform, desktopT)),
    esc: kbd(escLabel(talk.platform, desktopT)),
    space: kbd(desktopT("tips.keyNames.space")),
    device: desktopT(`tips.device.${talk.platform}`),
  };
  const pick = (at: number) => {
    setPlaying(false);
    setStep(at);
  };

  return (
    <section aria-label={t("lesson")} className="mx-5 mt-4 overflow-hidden rounded-3xl border border-subtle bg-surface">
      <div className="show-stage">
        <TipArt key={STEPS[step]} tip={tip} hotkeys={hotkeys} t={desktopT} reducedMotion={reducedMotion} />
      </div>
      <div className="px-6 pb-5 pt-4">
        {/* As tall as the longest step, so the page below does not jump. */}
        <div className="min-h-[104px]">
          <h2 className="text-[18px] font-bold leading-tight text-ink-text">{desktopT(`tips.${tip.id}.title`)}</h2>
          <p className="mt-1.5 text-[14px] leading-relaxed text-ink-text/85">{rich.rich(`tips.${bodyKey}`, values)}</p>
          <p className="mt-0.5 text-[13px] leading-snug text-ink-secondary">{rich.rich(`tips.${tipNoteKey(tip, bodyKey)}`, values)}</p>
        </div>
        <div className="mt-3 flex items-center gap-2">
          {STEPS.map((id, at) => (
            <button
              key={id}
              type="button"
              aria-label={t("step", { number: at + 1, title: desktopT(`tips.${id}.title`) })}
              aria-current={at === step ? "step" : undefined}
              title={desktopT(`tips.${id}.title`)}
              onClick={() => pick(at)}
              className="group flex h-6 flex-1 items-center"
            >
              <span className="h-1.5 w-full overflow-hidden rounded-full bg-ink-text/10 transition-colors group-hover:bg-flash-500/30">
                <span
                  key={at === step ? `on-${step}` : "off"}
                  className={`block h-full rounded-full bg-gradient-flash ${at === step ? (autoplay ? "show-step-fill" : "w-full") : at < step ? "w-full opacity-40" : "w-0"}`}
                  style={at === step && autoplay ? { animationDuration: `${STEP_MS}ms` } : undefined}
                />
              </span>
            </button>
          ))}
          {!reducedMotion && (
            <button type="button" onClick={() => setPlaying((on) => !on)} className="ml-1 shrink-0 text-[12.5px] font-semibold text-sheet-link hover:underline">
              {playing ? t("pause") : t("play")}
            </button>
          )}
        </div>
      </div>
    </section>
  );
}
