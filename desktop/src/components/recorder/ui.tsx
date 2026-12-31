import { createContext, useContext, useEffect, useId, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { useTranslations } from "use-intl";

export type IconName =
  | "monitor"
  | "cursor"
  | "cloudUpload"
  | "laptop"
  | "window"
  | "tab"
  | "region"
  | "camera"
  | "cameraOff"
  | "mic"
  | "micOff"
  | "video"
  | "photo"
  | "chevronDown"
  | "chevronLeft"
  | "close"
  | "check"
  | "effects"
  | "notes"
  | "library"
  | "more"
  | "info"
  | "settings"
  | "bulb"
  | "noise"
  | "bug"
  | "smile"
  | "external"
  | "lock"
  | "unlock"
  | "globe"
  | "sparkle"
  | "crown"
  | "paste"
  | "copy"
  | "star"
  | "starFilled"
  | "edit"
  | "trash"
  | "search"
  | "link"
  | "code"
  | "lines"
  | "mail"
  | "expand"
  | "keyboard"
  | "waveform";

export function Icon({ name, size = 20, className }: { name: IconName; size?: number; className?: string }) {
  const shared = {
    width: size,
    height: size,
    viewBox: "0 0 24 24",
    fill: "none",
    stroke: "currentColor",
    strokeWidth: 1.9,
    strokeLinecap: "round" as const,
    strokeLinejoin: "round" as const,
    className,
    "aria-hidden": true,
  };
  switch (name) {
    case "monitor":
      return <svg {...shared}><rect x="3" y="4" width="18" height="12" rx="2" /><path d="M8 20h8" /><path d="M12 16v4" /></svg>;
    case "cursor":
      return <svg {...shared}><path d="M5 4l5.6 15 2.3-6.1L19 10.6z" /><path d="m13.6 13.6 5 5" /></svg>;
    case "cloudUpload":
      return <svg {...shared}><path d="M7 18h10.5a4 4 0 0 0 .4-8A6 6 0 0 0 6.3 9.2 4.5 4.5 0 0 0 7 18z" /><path d="M12 15.5v-5" /><path d="m9.8 12.6 2.2-2.2 2.2 2.2" /></svg>;
    case "laptop":
      return <svg {...shared}><rect x="4" y="5" width="16" height="11" rx="1.5" /><path d="M2 19h20" /></svg>;
    case "window":
      return <svg {...shared}><rect x="3" y="5" width="18" height="14" rx="2" /><path d="M3 9h18" /></svg>;
    case "tab":
      return <svg {...shared}><rect x="3" y="4" width="18" height="16" rx="2" /><path d="M3 9h18" /><path d="M7 4v5" /><path d="M12 4v5" /></svg>;
    case "region":
      return <svg {...shared}><rect x="7" y="7" width="14" height="12" rx="2" /><path d="M3 15V5a2 2 0 0 1 2-2h10" /></svg>;
    case "camera":
      return <svg {...shared}><path d="M15 10l5-3v10l-5-3z" /><rect x="3" y="7" width="12" height="10" rx="2" /></svg>;
    case "cameraOff":
      return <svg {...shared}><path d="m3 3 18 18" /><path d="M15 10l5-3v8" /><path d="M12 7H5a2 2 0 0 0-2 2v6a2 2 0 0 0 2 2h8" /></svg>;
    case "mic":
      return <svg {...shared}><path d="M12 3a3 3 0 0 0-3 3v5a3 3 0 0 0 6 0V6a3 3 0 0 0-3-3z" /><path d="M5 11a7 7 0 0 0 14 0" /><path d="M12 18v3" /><path d="M9 21h6" /></svg>;
    case "micOff":
      return <svg {...shared}><path d="m4 4 16 16" /><path d="M9 9v2a3 3 0 0 0 5 2.2" /><path d="M15 9V6a3 3 0 0 0-5.2-2" /><path d="M5 11a7 7 0 0 0 11 5.7" /><path d="M12 18v3" /></svg>;
    case "video":
      return <svg {...shared}><rect x="3" y="7" width="13" height="10" rx="2" /><path d="m16 11 5-3v8l-5-3z" /></svg>;
    case "photo":
      return <svg {...shared}><path d="M4 8a2 2 0 0 1 2-2h2l1.5-2h5L16 6h2a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2z" /><circle cx="12" cy="12.5" r="3.2" /></svg>;
    case "chevronDown":
      return <svg {...shared}><path d="m6 9 6 6 6-6" /></svg>;
    case "chevronLeft":
      return <svg {...shared}><path d="m15 5-7 7 7 7" /></svg>;
    case "close":
      return <svg {...shared}><path d="M6 6l12 12" /><path d="M18 6 6 18" /></svg>;
    case "check":
      return <svg {...shared}><path d="m5 12 5 5 9-10" /></svg>;
    case "effects":
      return <svg {...shared}><path d="M12 3a9 9 0 1 0 0 18c1.2 0 2-.9 2-2 0-.6-.2-1-.5-1.4-.3-.4-.5-.8-.5-1.3 0-1 .9-1.8 1.9-1.8H17a4 4 0 0 0 4-4c0-4.2-4-7.5-9-7.5z" /><circle cx="7.5" cy="11" r="1" fill="currentColor" /><circle cx="10" cy="7.5" r="1" fill="currentColor" /><circle cx="14.5" cy="7.5" r="1" fill="currentColor" /></svg>;
    case "notes":
      return <svg {...shared}><path d="M6 3h9l5 5v13H6z" /><path d="M15 3v5h5" /><path d="M9 12h6" /><path d="M9 16h6" /></svg>;
    case "library":
      return <svg {...shared}><rect x="3" y="4" width="18" height="16" rx="2" /><path d="M3 9h18" /><path d="m10 13 4 2.5-4 2.5z" fill="currentColor" stroke="none" /></svg>;
    case "more":
      return <svg {...shared}><circle cx="5" cy="12" r="1.6" fill="currentColor" stroke="none" /><circle cx="12" cy="12" r="1.6" fill="currentColor" stroke="none" /><circle cx="19" cy="12" r="1.6" fill="currentColor" stroke="none" /></svg>;
    case "info":
      return <svg {...shared}><circle cx="12" cy="12" r="9" /><path d="M12 11v5" /><circle cx="12" cy="8" r="0.6" fill="currentColor" /></svg>;
    case "settings":
      return <svg {...shared}><circle cx="12" cy="12" r="3" /><path d="M19.1 14.5a1.7 1.7 0 0 0 .4 1.9l.1.1a2 2 0 1 1-2.9 2.9l-.1-.1a1.7 1.7 0 0 0-1.9-.4 1.7 1.7 0 0 0-1 1.6v.2a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.6 1.7 1.7 0 0 0-1.9.4l-.1.1a2 2 0 1 1-2.9-2.9l.1-.1a1.7 1.7 0 0 0 .4-1.9 1.7 1.7 0 0 0-1.6-1H2.5a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.6-1.1 1.7 1.7 0 0 0-.4-1.9l-.1-.1a2 2 0 1 1 2.9-2.9l.1.1a1.7 1.7 0 0 0 1.9.4h.1a1.7 1.7 0 0 0 1-1.6V2.5a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.6 1.7 1.7 0 0 0 1.9-.4l.1-.1a2 2 0 1 1 2.9 2.9l-.1.1a1.7 1.7 0 0 0-.4 1.9v.1a1.7 1.7 0 0 0 1.6 1h.2a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.6 1z" /></svg>;
    case "bulb":
      return <svg {...shared}><path d="M9 18h6" /><path d="M10 21h4" /><path d="M8.5 14.5A6 6 0 1 1 15.5 14.5c-.7.7-1.5 1.5-1.5 2.5h-4c0-1-.8-1.8-1.5-2.5z" /></svg>;
    case "noise":
      return <svg {...shared}><path d="M4 10v4h3l4 3V7l-4 3z" /><path d="m15 9 5 6" /><path d="m20 9-5 6" /></svg>;
    case "bug":
      return <svg {...shared}><rect x="8" y="8" width="8" height="12" rx="4" /><path d="M9 5l1.5 2" /><path d="M15 5l-1.5 2" /><path d="M4 13h4" /><path d="M16 13h4" /><path d="M5 19l3-2" /><path d="M19 19l-3-2" /><path d="M5 8l3 2" /><path d="M19 8l-3 2" /></svg>;
    case "smile":
      return <svg {...shared}><circle cx="12" cy="12" r="9" /><path d="M8.5 14.5c1 1.2 2.2 1.8 3.5 1.8s2.5-.6 3.5-1.8" /><circle cx="9" cy="10" r="0.7" fill="currentColor" /><circle cx="15" cy="10" r="0.7" fill="currentColor" /></svg>;
    case "external":
      return <svg {...shared}><path d="M14 4h6v6" /><path d="M20 4 10 14" /><path d="M18 14v5a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1h5" /></svg>;
    case "globe":
      return <svg {...shared}><circle cx="12" cy="12" r="9" /><path d="M3 12h18" /><path d="M12 3c2.8 3 2.8 15 0 18" /><path d="M12 3c-2.8 3-2.8 15 0 18" /></svg>;
    case "lock":
      return <svg {...shared}><rect x="5" y="11" width="14" height="10" rx="2" /><path d="M8 11V8a4 4 0 0 1 8 0v3" /></svg>;
    case "unlock":
      return <svg {...shared}><rect x="5" y="11" width="14" height="10" rx="2" /><path d="M8 11V8a4 4 0 0 1 7.5-2" /></svg>;
    case "paste":
      return <svg {...shared}><path d="M9 4h6v3H9z" /><path d="M15 5h2a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2h2" /><path d="M12 11v6" /><path d="m9.5 14.5 2.5 2.5 2.5-2.5" /></svg>;
    case "copy":
      return <svg {...shared}><rect x="8" y="8" width="12" height="12" rx="2" /><path d="M16 8V6a2 2 0 0 0-2-2H6a2 2 0 0 0-2 2v8a2 2 0 0 0 2 2h2" /></svg>;
    case "star":
      return <svg {...shared}><path d="M12 3.5l2.6 5.3 5.9.9-4.2 4.1 1 5.8L12 16.9l-5.3 2.7 1-5.8-4.2-4.1 5.9-.9z" /></svg>;
    case "starFilled":
      return <svg {...shared} fill="currentColor"><path d="M12 3.5l2.6 5.3 5.9.9-4.2 4.1 1 5.8L12 16.9l-5.3 2.7 1-5.8-4.2-4.1 5.9-.9z" /></svg>;
    case "edit":
      return <svg {...shared}><path d="M4 20h4L19 9a2.8 2.8 0 0 0-4-4L4 16z" /><path d="m13.5 6.5 4 4" /></svg>;
    case "trash":
      return <svg {...shared}><path d="M4 7h16" /><path d="M10 11v6" /><path d="M14 11v6" /><path d="M6 7l1 12a2 2 0 0 0 2 2h6a2 2 0 0 0 2-2l1-12" /><path d="M9 7V4h6v3" /></svg>;
    case "search":
      return <svg {...shared}><circle cx="11" cy="11" r="7" /><path d="m20 20-3.5-3.5" /></svg>;
    case "link":
      return <svg {...shared}><path d="M10 14a4 4 0 0 0 5.7 0l3-3a4 4 0 0 0-5.7-5.7l-1 1" /><path d="M14 10a4 4 0 0 0-5.7 0l-3 3a4 4 0 0 0 5.7 5.7l1-1" /></svg>;
    case "code":
      return <svg {...shared}><path d="m8 7-5 5 5 5" /><path d="m16 7 5 5-5 5" /></svg>;
    case "lines":
      return <svg {...shared}><path d="M5 6h14" /><path d="M5 12h14" /><path d="M5 18h9" /></svg>;
    case "mail":
      return <svg {...shared}><rect x="3" y="5" width="18" height="14" rx="2" /><path d="m4 7 8 6 8-6" /></svg>;
    case "crown":
      return <svg {...shared}><path d="M11.6 3.3a.5.5 0 0 1 .8 0l2.9 4.4a1 1 0 0 0 1.5.2l3.6-3.1a.5.5 0 0 1 .8.5l-2.6 9.9a1 1 0 0 1-1 .8H6.4a1 1 0 0 1-1-.8L2.8 5.3a.5.5 0 0 1 .8-.5l3.6 3.1a1 1 0 0 0 1.5-.2z" /><path d="M5 21h14" /></svg>;
    case "expand":
      return <svg {...shared}><path d="M14 4h6v6" /><path d="M20 4l-6 6" /><path d="M10 20H4v-6" /><path d="M4 20l6-6" /></svg>;
    case "keyboard":
      return <svg {...shared}><rect x="2.5" y="6" width="19" height="12" rx="2" /><path d="M6.5 10h1" /><path d="M10.5 10h1" /><path d="M14.5 10h1" /><path d="M7.5 14h9" /></svg>;
    case "waveform":
      return <svg {...shared}><path d="M4 10v4" /><path d="M8 7v10" /><path d="M12 4v16" /><path d="M16 8v8" /><path d="M20 11v2" /></svg>;
    case "sparkle":
      return <svg {...shared}><path d="M11 3l1.9 5.1L18 10l-5.1 1.9L11 17l-1.9-5.1L4 10l5.1-1.9z" /><path d="M18.5 15l.8 2.2 2.2.8-2.2.8-.8 2.2-.8-2.2-2.2-.8 2.2-.8z" /></svg>;
  }
}

/**
 * A camera or microphone row: pressing it anywhere turns the device on or
 * off, and the arrow at its right end opens the list of devices. The icon
 * tile, the label and `on` say which it is, so there is no separate chip.
 */
export function DeviceRow({
  icon,
  label,
  on,
  onToggle,
  toggleLabel,
  toggleDisabled = false,
  onChoose,
  chooseLabel,
  choosing,
  children,
}: {
  icon: IconName;
  label: string;
  on: boolean;
  onToggle: () => void;
  /** What pressing the row does ("Turn camera on"), or why it cannot. */
  toggleLabel: string;
  toggleDisabled?: boolean;
  onChoose: () => void;
  chooseLabel: string;
  choosing: boolean;
  children?: ReactNode;
}) {
  const id = useId();
  // Two buttons side by side in one card: buttons cannot nest, and the row's
  // own button has to stay readable as a switch.
  return (
    <div
      className="relative flex w-full items-stretch overflow-hidden rounded-2xl border border-subtle bg-surface shadow-raise hover:border-strong"
      style={{ minHeight: 52 }}
    >
      {children}
      <button
        type="button"
        role="switch"
        aria-checked={on}
        aria-label={toggleLabel}
        aria-describedby={id}
        title={toggleLabel}
        disabled={toggleDisabled}
        onClick={onToggle}
        className="clipy-press relative z-10 flex min-w-0 flex-1 items-center gap-2.5 rounded-l-2xl pl-2.5 text-left disabled:cursor-default"
      >
        <span
          className={`flex h-9 w-9 shrink-0 items-center justify-center rounded-[11px] transition-colors ${
            on ? "bg-emerald-700 text-white" : "bg-row text-ink-secondary"
          }`}
        >
          <Icon name={icon} size={20} />
        </span>
        <span id={id} className={`min-w-0 flex-1 truncate text-[15.5px] font-semibold ${on ? "text-ink-text" : "text-ink-secondary"}`}>{label}</span>
      </button>
      <button
        type="button"
        aria-haspopup="menu"
        aria-expanded={choosing}
        aria-label={chooseLabel}
        title={chooseLabel}
        onClick={onChoose}
        className="clipy-press relative z-10 my-1.5 mr-1.5 flex w-10 shrink-0 items-center justify-center rounded-xl text-ink-secondary hover:bg-row hover:text-ink-text"
      >
        <Icon name="chevronDown" size={20} />
      </button>
    </div>
  );
}

/** Card row: icon tile, label, trailing control. */
export function Row({
  icon,
  label,
  onClick,
  trailing,
  children,
  title,
  className = "",
}: {
  icon: IconName;
  label: string;
  onClick?: () => void;
  trailing?: ReactNode;
  children?: ReactNode;
  title?: string;
  className?: string;
}) {
  // A div with button semantics rather than a <button>: the trailing slot
  // can hold its own button, and buttons cannot nest.
  return (
    <div
      role={onClick ? "button" : undefined}
      tabIndex={onClick ? 0 : undefined}
      onClick={onClick}
      onKeyDown={(e) => {
        if (!onClick) return;
        if (e.target !== e.currentTarget) return;
        if (e.key === "Enter" || e.key === " ") {
          e.preventDefault();
          onClick();
        }
      }}
      title={title}
      className={`relative flex w-full items-center gap-2.5 overflow-hidden rounded-2xl border border-subtle bg-surface px-2.5 text-left shadow-raise ${
        onClick ? "clipy-press cursor-pointer hover:border-strong" : ""
      } ${className}`}
      style={{ minHeight: 52 }}
    >
      {children}
      <span className="relative z-10 flex h-9 w-9 shrink-0 items-center justify-center rounded-[11px] bg-row text-ink-text">
        <Icon name={icon} size={20} />
      </span>
      <span className="relative z-10 min-w-0 flex-1 truncate text-[15.5px] font-semibold text-ink-text">{label}</span>
      {trailing && <span className="relative z-10 shrink-0">{trailing}</span>}
    </div>
  );
}

const SettingDescription = createContext<string | undefined>(undefined);

export function Switch({
  checked,
  onChange,
  disabled,
  busy,
  label,
}: {
  checked: boolean;
  onChange: (v: boolean) => void;
  disabled?: boolean;
  busy?: boolean;
  label: string;
}) {
  const description = useContext(SettingDescription);
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      aria-describedby={description}
      aria-disabled={busy || undefined}
      disabled={disabled}
      onClick={() => { if (!busy) onChange(!checked); }}
      className={`relative inline-flex h-6 w-11 shrink-0 items-center rounded-full transition-colors ${
        checked ? "bg-flash-500" : "bg-stone-400"
      } disabled:opacity-50 aria-disabled:opacity-50`}
    >
      <span
        className={`absolute top-0.5 h-5 w-5 rounded-full bg-white shadow transition-transform duration-200 ease-[cubic-bezier(0.34,1.56,0.64,1)] motion-reduce:transition-none ${
          checked ? "translate-x-[22px]" : "translate-x-0.5"
        }`}
      />
    </button>
  );
}

/** Keeps the gap between the icon and its text crossable by the pointer. */
const TIP_CLOSE_DELAY_MS = 120;
const TIP_WIDTH = 280;
const TIP_EDGE = 8;

/**
 * The longer explanation of a setting, behind a small info icon beside its
 * name. Opens on hover, on keyboard focus and on a click (which keeps it
 * open), and closes with Escape. Drawn over the whole window in fixed
 * position, so the scrolling pane it sits in cannot cut it off.
 */
export function InfoTip({ text, labelledBy }: { text: string | string[]; labelledBy?: string }) {
  const t = useTranslations("desktop.ui");
  const id = useId();
  const button = useRef<HTMLButtonElement | null>(null);
  const tip = useRef<HTMLDivElement | null>(null);
  const timer = useRef<number | undefined>(undefined);
  const pinned = useRef(false);
  const [open, setOpen] = useState(false);
  const [at, setAt] = useState<{ left: number; top: number } | null>(null);

  const show = () => {
    window.clearTimeout(timer.current);
    setOpen(true);
  };
  const hide = () => {
    window.clearTimeout(timer.current);
    pinned.current = false;
    setOpen(false);
  };
  const hideSoon = () => {
    if (pinned.current) return;
    window.clearTimeout(timer.current);
    timer.current = window.setTimeout(() => {
      if (document.activeElement !== button.current) hide();
    }, TIP_CLOSE_DELAY_MS);
  };
  useEffect(() => () => window.clearTimeout(timer.current), []);

  const place = () => {
    const anchor = button.current?.getBoundingClientRect();
    const box = tip.current?.getBoundingClientRect();
    if (!anchor || !box) return;
    const below = anchor.bottom + 6;
    const fitsBelow = below + box.height <= window.innerHeight - TIP_EDGE;
    setAt({
      left: Math.max(TIP_EDGE, Math.min(anchor.left - 12, window.innerWidth - TIP_WIDTH - TIP_EDGE)),
      top: fitsBelow ? below : Math.max(TIP_EDGE, anchor.top - box.height - 6),
    });
  };
  useLayoutEffect(() => {
    if (open) place();
    else setAt(null);
  }, [open]);

  useEffect(() => {
    if (!open) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      // Escape closes the text, not the window or sheet behind it.
      event.stopPropagation();
      hide();
    };
    const onPress = (event: MouseEvent) => {
      const target = event.target as Node;
      if (!button.current?.contains(target) && !tip.current?.contains(target)) hide();
    };
    // Moving to the icon with Tab can scroll the pane, so the text follows.
    const onScroll = (event: Event) => {
      if (!tip.current?.contains(event.target as Node)) place();
    };
    document.addEventListener("keydown", onKey, true);
    document.addEventListener("mousedown", onPress);
    window.addEventListener("scroll", onScroll, true);
    window.addEventListener("resize", hide);
    return () => {
      document.removeEventListener("keydown", onKey, true);
      document.removeEventListener("mousedown", onPress);
      window.removeEventListener("scroll", onScroll, true);
      window.removeEventListener("resize", hide);
    };
  }, [open]);

  const paragraphs = (Array.isArray(text) ? text : [text]).filter(Boolean);
  if (paragraphs.length === 0) return null;
  return (
    <>
      <button
        ref={button}
        id={`${id}-button`}
        type="button"
        aria-label={t("moreInfo")}
        aria-labelledby={labelledBy ? `${id}-button ${labelledBy}` : undefined}
        aria-describedby={open ? `${id}-tip` : undefined}
        onMouseEnter={show}
        onMouseLeave={hideSoon}
        onFocus={show}
        onBlur={hide}
        onClick={() => {
          pinned.current = true;
          show();
        }}
        className="-my-1 inline-flex h-6 w-6 shrink-0 items-center justify-center rounded-full text-ink-muted hover:bg-row hover:text-ink-text"
      >
        <Icon name="info" size={15} />
      </button>
      {open &&
        createPortal(
          <div
            ref={tip}
            id={`${id}-tip`}
            role="tooltip"
            onMouseEnter={show}
            onMouseLeave={hideSoon}
            style={{ width: TIP_WIDTH, left: at?.left ?? 0, top: at?.top ?? 0, visibility: at ? "visible" : "hidden" }}
            className="fixed z-[100] max-h-[60vh] space-y-1.5 overflow-y-auto rounded-xl border border-subtle bg-surface px-3.5 py-3 text-[12.5px] font-normal leading-snug text-ink-text shadow-pop"
          >
            {paragraphs.map((paragraph) => (
              <p key={paragraph}>{paragraph}</p>
            ))}
          </div>,
          document.body,
        )}
    </>
  );
}

/**
 * Settings row: optional icon tile, title + subtitle, trailing control,
 * optional body. Keep `subtitle` to one short line; what else there is to say
 * goes in `more`, behind the info icon.
 */
export function SettingRow({
  icon,
  title,
  subtitle,
  more,
  trailing,
  children,
  disabled,
}: {
  icon?: IconName;
  title: ReactNode;
  subtitle?: string;
  more?: string | string[];
  trailing?: ReactNode;
  children?: ReactNode;
  disabled?: boolean;
}) {
  const id = useId();
  const description = subtitle ? `${id}-help` : undefined;
  return (
    <div role="group" aria-labelledby={id} className={`border-b border-subtle px-5 py-4 ${disabled ? "opacity-50" : ""}`}>
      <div className="flex items-center gap-3">
        {icon && (
          <span className="flex h-12 w-12 shrink-0 items-center justify-center rounded-2xl bg-row text-ink-text">
            <Icon name={icon} size={22} />
          </span>
        )}
        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-1">
            <div id={id} className="min-w-0 text-[17px] font-semibold leading-tight text-ink-text">{title}</div>
            {more && <InfoTip text={more} labelledBy={id} />}
          </div>
          {subtitle && <div id={description} className="mt-0.5 text-[13px] leading-snug text-ink-secondary">{subtitle}</div>}
        </div>
        {trailing && (
          <SettingDescription.Provider value={description}>
            <div className="shrink-0">{trailing}</div>
          </SettingDescription.Provider>
        )}
      </div>
      {children && <div className="mt-3">{children}</div>}
    </div>
  );
}

/** A small label beside a name: "Beta", "Recommended". */
export function Badge({ children }: { children: ReactNode }) {
  return <span className="shrink-0 rounded-full bg-spark-50 px-2 py-0.5 text-[11px] font-bold text-[#9A6400]">{children}</span>;
}

export function SectionTitle({ children, more }: { children: ReactNode; more?: string | string[] }) {
  const id = useId();
  return (
    <div className="flex items-center gap-1 px-5 pb-2 pt-5">
      <h2 id={id} className="min-w-0 text-[19px] font-bold text-ink-text">{children}</h2>
      {more && <InfoTip text={more} labelledBy={id} />}
    </div>
  );
}

/** Back arrow + title, shared by every sub-screen. */
export function ScreenHeader({ title, onBack, trailing }: { title: string; onBack: () => void; trailing?: ReactNode }) {
  const t = useTranslations("desktop.ui");
  return (
    <div className="flex shrink-0 items-center gap-2 px-4 pb-2 pt-4">
      <button
        type="button"
        onClick={onBack}
        aria-label={t("back")}
        className="clipy-press flex h-9 w-9 items-center justify-center rounded-full text-ink-text hover:bg-row"
      >
        <Icon name="chevronLeft" size={22} />
      </button>
      <h1 className="flex-1 text-[24px] font-bold tracking-tight text-ink-text">{title}</h1>
      {trailing}
    </div>
  );
}

/** The tab a key moves to from tab `i`, or null when it is not a tab key. */
export function tabKeyTarget(key: string, i: number, count: number, orientation: "horizontal" | "vertical"): number | null {
  const [previous, next] = orientation === "vertical" ? ["ArrowUp", "ArrowDown"] : ["ArrowLeft", "ArrowRight"];
  switch (key) {
    case previous: return (i + count - 1) % count;
    case next: return (i + 1) % count;
    case "Home": return 0;
    case "End": return count - 1;
    default: return null;
  }
}

/** The Effects / Settings tabs: a segmented control whose raised half slides. */
export function Tabs<T extends string>({
  tabs,
  panelId,
  label,
  value,
  onChange,
}: {
  tabs: Array<{ value: T; label: string }>;
  value: T;
  panelId: string;
  label: string;
  onChange: (v: T) => void;
}) {
  const index = Math.max(0, tabs.findIndex((t) => t.value === value));
  // Up to three tabs share the width equally. Four (Settings) are too wide
  // for equal shares at 340px, so each takes its label's width plus a gap,
  // and the raised half is placed behind the measured tab.
  const compact = tabs.length > 3;
  const buttons = useRef<Array<HTMLButtonElement | null>>([]);
  const [bar, setBar] = useState<{ left: number; width: number } | null>(null);
  useLayoutEffect(() => {
    if (!compact) return;
    const measure = () => {
      const el = buttons.current[index];
      if (el) setBar({ left: el.offsetLeft, width: el.offsetWidth });
    };
    measure();
    // Fonts load after the first paint and change the label widths.
    void document.fonts?.ready.then(measure);
    window.addEventListener("resize", measure);
    return () => window.removeEventListener("resize", measure);
  }, [compact, index, tabs]);
  // Five tabs (Settings) can be wider than the popover, so the compact row
  // scrolls sideways, keeps the selected tab in view, and fades the edge
  // that has more tabs past it.
  const row = useRef<HTMLDivElement | null>(null);
  const [overflow, setOverflow] = useState({ left: false, right: false });
  const readOverflow = () => {
    const el = row.current;
    if (!el) return;
    const left = el.scrollLeft > 1;
    const right = el.scrollLeft + el.clientWidth < el.scrollWidth - 1;
    setOverflow((prev) => (prev.left === left && prev.right === right ? prev : { left, right }));
  };
  useLayoutEffect(() => {
    if (!compact) return;
    buttons.current[index]?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
    readOverflow();
    void document.fonts?.ready.then(readOverflow);
    window.addEventListener("resize", readOverflow);
    return () => window.removeEventListener("resize", readOverflow);
  }, [compact, index]);
  const fade = `linear-gradient(to right, ${overflow.left ? "transparent, black 28px" : "black"}, ${overflow.right ? "black calc(100% - 28px), transparent" : "black"})`;
  return (
    <div
      ref={row}
      onScroll={compact ? readOverflow : undefined}
      style={compact && (overflow.left || overflow.right) ? { maskImage: fade, WebkitMaskImage: fade } : undefined}
      className={`mx-4 mb-1 shrink-0 rounded-[14px] bg-row p-[3px] ${compact ? "clipy-tab-scroll overflow-x-auto" : ""}`}
    >
      <div
        className={compact ? "relative flex w-max min-w-full" : "relative flex"}
        role="tablist"
        aria-label={label}
      >
        <span
          aria-hidden="true"
          className="clipy-thumb inset-y-0 left-0 rounded-[11px]"
          style={
            compact
              ? { width: bar?.width ?? 0, transform: `translateX(${bar?.left ?? 0}px)` }
              : { width: `${100 / tabs.length}%`, transform: `translateX(${index * 100}%)` }
          }
        />
        {tabs.map((tab, i) => (
          <button
            key={tab.value}
            ref={(el) => {
              buttons.current[i] = el;
            }}
            type="button"
            role="tab"
            id={`${panelId}-${tab.value}`}
            aria-controls={panelId}
            tabIndex={tab.value === value ? 0 : -1}
            onKeyDown={(event) => {
              const next = tabKeyTarget(event.key, i, tabs.length, "horizontal");
              if (next === null) return;
              event.preventDefault();
              buttons.current[next]?.focus();
              onChange(tabs[next].value);
            }}
            aria-selected={tab.value === value}
            onClick={() => onChange(tab.value)}
            className={`relative rounded-[11px] py-2 font-semibold transition-colors ${compact ? "flex-auto px-2.5 text-[13px]" : "min-w-0 flex-1 px-1 text-[14px]"} whitespace-nowrap ${
              tab.value === value ? "text-ink-text" : "text-ink-secondary hover:text-ink-text"
            }`}
          >
            {tab.label}
          </button>
        ))}
      </div>
    </div>
  );
}

export interface MenuItem<T extends string> {
  value: T;
  label: string;
  hint?: string;
  icon?: IconName;
  /** Rendered under a small "More" heading (Camera only sits there). */
  more?: boolean;
  disabled?: boolean;
  /** A link at the row's right edge, shown on hover ("Select"). It
   *  goes to `onAction` instead of `onSelect`, so a row can switch mode on
   *  click and open that mode's chooser from the link. */
  action?: string;
}

/**
 * Floating menu anchored under a row. Owns its own outside-click/Escape
 * dismissal so callers only track `open`. With a list as its `value` it is
 * for picking several, and stays open.
 */
export function Menu<T extends string>({
  open,
  onClose,
  items,
  value,
  onSelect,
  onAction,
  ariaLabel,
}: {
  open: boolean;
  onClose: () => void;
  items: MenuItem<T>[];
  value: T | readonly T[];
  onSelect: (v: T) => void;
  onAction?: (v: T) => void;
  ariaLabel: string;
}) {
  const tUi = useTranslations("desktop.ui");
  const ref = useRef<HTMLDivElement | null>(null);
  useEffect(() => {
    if (!open) return;
    function onDoc(e: MouseEvent): void {
      if (!ref.current?.contains(e.target as Node)) onClose();
    }
    function onKey(e: KeyboardEvent): void {
      if (e.key === "Escape") onClose();
    }
    // Deferred so the click that opened the menu does not immediately close it.
    const t = window.setTimeout(() => {
      document.addEventListener("mousedown", onDoc);
      document.addEventListener("keydown", onKey);
    }, 0);
    return () => {
      window.clearTimeout(t);
      document.removeEventListener("mousedown", onDoc);
      document.removeEventListener("keydown", onKey);
    };
  }, [open, onClose]);
  if (!open) return null;
  const several = Array.isArray(value);
  const primary = items.filter((i) => !i.more);
  const more = items.filter((i) => i.more);
  const renderItem = (item: MenuItem<T>) => {
    const selected = several ? value.includes(item.value) : item.value === value;
    const disabled = item.disabled === true;
    const action = item.action && onAction ? item.action : null;
    const pick = () => {
      if (disabled) return;
      onSelect(item.value);
      if (!several) onClose();
    };
    const act = () => {
      if (disabled) return;
      onAction?.(item.value);
      onClose();
    };
    // A div with menu-item semantics rather than a <button>: the action
    // link is its own button, and buttons cannot nest.
    return (
      <div
        key={item.value}
        role={several ? "menuitemcheckbox" : "menuitemradio"}
        aria-checked={selected}
        aria-disabled={disabled || undefined}
        tabIndex={disabled ? -1 : 0}
        onClick={pick}
        onKeyDown={(e) => {
          if (e.target !== e.currentTarget) return;
          if (e.key === "Enter" || e.key === " ") {
            e.preventDefault();
            pick();
          }
        }}
        className={`group flex w-full items-center gap-3 px-4 py-3 text-left transition-colors ${
          selected ? "bg-sheet-link-soft text-sheet-link" : "text-ink-text hover:bg-row"
        } ${disabled ? "cursor-default opacity-50" : "cursor-pointer"}`}
      >
        {item.icon && <Icon name={item.icon} size={22} />}
        <span className="min-w-0 flex-1">
          <span className="block truncate text-[16px] font-medium">{item.label}</span>
          {item.hint && <span className="block whitespace-pre-line text-[12px] text-ink-secondary">{item.hint}</span>}
        </span>
        {/* The link and the check share one cell and swap by opacity. Hiding
            the check outright gave the hint text room to unwrap, the row got
            shorter, slid out from under the pointer, and the hover flickered
            on and off forever. */}
        {(action || selected) && (
          <span className="grid shrink-0 items-center justify-items-end">
            {action && (
              <button
                type="button"
                onClick={(e) => {
                  e.stopPropagation();
                  act();
                }}
                className="col-start-1 row-start-1 rounded-md px-1.5 py-0.5 text-[14px] font-semibold text-sheet-link underline-offset-2 opacity-0 transition-opacity hover:underline focus-visible:opacity-100 group-hover:opacity-100 group-focus-within:opacity-100"
              >
                {action}
              </button>
            )}
            {selected && (
              <span
                className={`pointer-events-none col-start-1 row-start-1 flex h-6 w-6 items-center justify-center rounded-full bg-[#2f5fd0] text-white transition-opacity ${
                  action ? "group-hover:opacity-0 group-focus-within:opacity-0" : ""
                }`}
              >
                <Icon name="check" size={14} />
              </span>
            )}
          </span>
        )}
      </div>
    );
  };
  return (
    <div
      ref={ref}
      role="menu"
      aria-label={ariaLabel}
      className="absolute left-0 right-0 top-0 z-40 max-h-[420px] border border-subtle overflow-y-auto rounded-2xl bg-surface py-1 shadow-pop animate-pop-in"
    >
      {primary.map(renderItem)}
      {more.length > 0 && (
        <>
          <div className="px-4 pb-1 pt-3 text-[13px] font-semibold text-ink-secondary">{tUi("more")}</div>
          {more.map(renderItem)}
        </>
      )}
    </div>
  );
}

/** Compact select used inside settings rows (for example "720p ⌄"). */
export function InlineSelect<T extends string>({
  value,
  items,
  onChange,
  ariaLabel,
}: {
  value: T;
  items: Array<{ value: T; label: string; disabled?: boolean; hint?: string }>;
  onChange: (v: T) => void;
  ariaLabel: string;
}) {
  const selected = items.find((item) => item.value === value);
  const label = selected?.label ?? items[0]?.label ?? "";
  const description = useContext(SettingDescription);
  return (
    <span className="relative inline-flex max-w-[150px] rounded-lg hover:bg-row">
      <select
        aria-label={ariaLabel}
        aria-describedby={description}
        value={value}
        disabled={items.length === 0}
        onChange={(event) => onChange(event.currentTarget.value as T)}
        className="peer absolute inset-0 h-full w-full cursor-pointer opacity-0"
      >
        {/* A saved device or provider can be missing. Keep the first real
            option selectable even while its label is used as the fallback. */}
        {!selected && <option hidden disabled value={value}>{label}</option>}
        {items.map((item) => (
          <option key={item.value} value={item.value} disabled={item.disabled}>
            {item.label}{item.hint && ` — ${item.hint}`}
          </option>
        ))}
      </select>
      {/* Keep the compact trigger sized to the current label, including on
          WebKit versions that size a native select to its longest option. */}
      <span aria-hidden="true" className="pointer-events-none flex min-w-0 items-center gap-1 rounded-lg px-2 py-1 text-[16px] font-semibold text-ink-text peer-focus-visible:outline peer-focus-visible:outline-2 peer-focus-visible:outline-offset-2 peer-focus-visible:outline-sheet-link">
        <span className="truncate">{label}</span>
        <Icon name="chevronDown" size={18} />
      </span>
    </span>
  );
}

export function PrimaryButton({
  children,
  onClick,
  disabled,
  tone = "brand",
  start = false,
}: {
  children: ReactNode;
  onClick: () => void;
  disabled?: boolean;
  tone?: "brand" | "neutral" | "danger";
  /** The recorder's Start button: a record ring, and Tip hops as it is about to be pressed. */
  start?: boolean;
}) {
  const toneClass =
    tone === "brand"
      ? "bg-flash-500 text-white shadow-action hover:bg-flash-600"
      : tone === "danger"
        ? "bg-status-error-soft text-status-error hover:bg-status-error-line/40"
        : "bg-row text-ink-text hover:bg-row-hover";
  return (
    <button
      type="button"
      onClick={onClick}
      disabled={disabled}
      className={`clipy-press flex w-full items-center justify-center gap-2 rounded-2xl px-3 py-3.5 text-[17px] font-bold disabled:opacity-60 ${start ? "clipy-start" : ""} ${toneClass}`}
    >
      {start && <span className="clipy-rec shrink-0" aria-hidden="true" />}
      {children}
    </button>
  );
}

export function Notice({ tone, children }: { tone: "info" | "warn" | "error" | "ok"; children: ReactNode }) {
  const cls =
    tone === "error"
      ? "border-status-error-line bg-status-error-soft text-status-error"
      : tone === "warn"
        ? "border-status-warn-line bg-status-warn-soft text-status-warn"
        : tone === "ok"
          ? "border-status-ok-line bg-status-ok-soft text-status-ok"
          : "border-subtle bg-row text-ink-secondary";
  return <div role={tone === "error" ? "alert" : "status"} className={`rounded-xl border px-3 py-2 text-[12px] leading-snug ${cls}`}>{children}</div>;
}
