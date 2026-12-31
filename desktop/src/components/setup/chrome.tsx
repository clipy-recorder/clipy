import { useEffect, useRef, type ReactNode } from "react";
import { useDesktopT, type DesktopT } from "../../lib/messages";
import { byPlatform } from "../../lib/platform";

/** The parts every setup step is built from (`routes/Onboarding.tsx`). */

/** "System Settings" on the Mac, "Windows Settings" on Windows, "your system settings" on Linux. */
export function settingsName(t: DesktopT): string {
  return t(byPlatform({ mac: "onboarding.settingsName.mac", windows: "onboarding.settingsName.windows", linux: "onboarding.settingsName.linux" }));
}

export function StepLayout({
  visual,
  eyebrow,
  title,
  children,
  footer,
  visualClass = "h-[208px]",
}: {
  visual?: ReactNode;
  eyebrow?: string;
  title: string;
  children?: ReactNode;
  footer: ReactNode;
  /** The picture's height. */
  visualClass?: string;
}) {
  return (
    <>
      {visual && (
        <div className={`relative ${visualClass} shrink-0 overflow-hidden rounded-xl border border-subtle bg-canvas`}>
          {visual}
        </div>
      )}
      <div className={`min-h-0 flex-1 overflow-y-auto ${visual ? "mt-6" : ""}`}>
        {eyebrow && (
          <p className="mb-1 text-[11px] font-semibold uppercase tracking-[0.12em] text-flash-600">{eyebrow}</p>
        )}
        <h1 className="text-[22px] font-semibold leading-tight tracking-[-0.01em]">{title}</h1>
        <div className="mt-2 text-[13px] leading-relaxed text-ink-secondary">{children}</div>
      </div>
      <div className="mt-5 flex shrink-0 items-center gap-3">{footer}</div>
    </>
  );
}

export function PrimaryButton({
  children,
  onClick,
  disabled,
  autoFocus,
}: {
  children: ReactNode;
  onClick: () => void;
  disabled?: boolean;
  autoFocus?: boolean;
}) {
  // Not the `autoFocus` attribute: React applies that only at mount, and the
  // Done button is enabled after a re-check, so Enter would land nowhere.
  // Focus when it first becomes wanted and pressable, and again whenever it
  // turns pressable after being disabled (a re-check, a failed finish), since
  // disabling it dropped focus. Nothing else moves focus, so it is never
  // pulled off a control the user is operating.
  const ref = useRef<HTMLButtonElement | null>(null);
  const focused = useRef(false);
  const wasDisabled = useRef(Boolean(disabled));
  useEffect(() => {
    const reEnabled = wasDisabled.current && !disabled;
    wasDisabled.current = Boolean(disabled);
    if (!autoFocus || disabled || (focused.current && !reEnabled)) return;
    focused.current = true;
    ref.current?.focus();
  }, [autoFocus, disabled]);
  return (
    <button
      ref={ref}
      type="button"
      onClick={onClick}
      disabled={disabled}
      className="ml-auto inline-flex min-w-[148px] items-center justify-center gap-2 rounded-xl bg-flash-500 px-5 py-2.5 text-[13px] font-semibold text-white transition-colors hover:bg-flash-600 focus:outline-none focus-visible:ring-4 focus-visible:ring-flash-500/25 disabled:cursor-not-allowed disabled:bg-row-hover disabled:text-ink-secondary"
    >
      {children}
    </button>
  );
}

export function SecondaryButton({ children, onClick, disabled }: { children: ReactNode; onClick: () => void; disabled?: boolean }) {
  return (
    <button
      type="button"
      onClick={onClick}
      disabled={disabled}
      className="inline-flex items-center justify-center rounded-xl border border-strong bg-surface px-4 py-2.5 text-[13px] font-medium text-ink-text transition-colors hover:border-flash-400/60 hover:text-flash-600 focus:outline-none focus-visible:ring-2 focus-visible:ring-flash-500/60 disabled:opacity-50"
    >
      {children}
    </button>
  );
}

export function BackButton({ onClick }: { onClick: () => void }) {
  const t = useDesktopT();
  return (
    <button
      type="button"
      onClick={onClick}
      className="rounded-lg px-2 py-2 text-[13px] font-medium text-ink-secondary transition-colors hover:text-ink-text focus:outline-none focus-visible:ring-2 focus-visible:ring-flash-500/60"
    >
      {t("onboarding.back")}
    </button>
  );
}

export function GrantedBadge({ children }: { children: ReactNode }) {
  return (
    <span className="inline-flex items-center gap-1.5 rounded-full bg-emerald-50 px-2.5 py-1 text-[12px] font-medium text-emerald-700">
      <CheckIcon size={12} />
      {children}
    </span>
  );
}

export function Notice({ children, action }: { children: ReactNode; action?: ReactNode }) {
  return (
    <div role="status" className="mt-3 flex items-center gap-3 rounded-lg border border-spark-400/30 bg-spark-50 px-3 py-2.5">
      <p className="flex-1 text-[12px] leading-snug text-amber-900">{children}</p>
      {action}
    </div>
  );
}

/** The small keycap used in a step's sentences. */
export function KeyName({ children }: { children: ReactNode }) {
  return (
    <kbd className="whitespace-nowrap rounded-md border border-strong bg-surface px-1.5 py-0.5 font-sans text-[12px] font-semibold text-ink-text shadow-[0_1px_0_#d0cabe]">
      {children}
    </kbd>
  );
}

export function CheckIcon({ size = 14 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round" aria-hidden>
      <path d="m3 8.5 3 3 7-7" />
    </svg>
  );
}
