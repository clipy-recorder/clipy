import "./setup.css";
import { useEffect, useRef, useState, type ReactNode } from "react";
import { open } from "@tauri-apps/plugin-shell";
import {
  openPermissionGuide,
  openPrivacySettings,
  relaunchIntoSetup,
  requestDesktopPermission,
  type DesktopPermission,
  type DesktopPermissionsDto,
  type PermissionStatus,
} from "../../lib/bridge";
import { APP_NAME, LOCAL_EDITION } from "../../lib/edition";
import { useDesktopT, type DesktopT } from "../../lib/messages";
import { useMacAppRecordsScreen } from "../../lib/olderMacos";
import { BackButton, CheckIcon, Notice, PrimaryButton, SecondaryButton, StepLayout, settingsName } from "./chrome";

export const isGranted = (status: PermissionStatus | undefined) => status === "granted" || status === "notNeeded";

/** Where a Mac below macOS 13 gets the Chrome extension (it records there). */
const CHROME_EXTENSION_PAGE_URL = "https://clipy.online/chrome-screen-recorder";

/** Opens the settings page with the helper over it, flying out of `row`. False
 *  where there is no helper. */
function guide(permission: DesktopPermission, row: Element | null): Promise<boolean> {
  return openPermissionGuide(permission, row?.getBoundingClientRect() ?? null).catch(() => false);
}

/**
 * Ask for a permission the way the OS allows: the camera and the microphone
 * prompt when they have not been decided; everything else, and a prompt that
 * was refused, is done in the settings. Throws only when nothing works.
 */
export async function askFor(
  permission: DesktopPermission,
  status: PermissionStatus | undefined,
  row: Element | null,
  t: DesktopT,
) {
  const listed = permission === "screen" || permission === "accessibility";
  if ((listed || status === "denied") && (await guide(permission, row))) return;
  try {
    if (status !== "denied" && (await requestDesktopPermission(permission))) return;
    if (!listed && (await guide(permission, row))) return;
    await openPrivacySettings(permission);
  } catch (err) {
    try {
      await openPrivacySettings(permission);
    } catch {
      throw new Error(t("onboarding.errors.openSettingsFailed", { settings: settingsName(t), error: String(err) }));
    }
  }
}

/** What a row shows while its permission is being granted in the settings. */
export function FinishInSettings({ onAgain }: { onAgain: () => void }) {
  const t = useDesktopT();
  return (
    <div role="status" className="setup-waiting">
      <span>{t("onboarding.permissions.inSettings", { settings: settingsName(t) })}</span>
      <button type="button" onClick={onAgain} className="font-medium text-sheet-link hover:underline">
        {t("onboarding.permissions.showAgain")}
      </button>
    </div>
  );
}

/**
 * The Mac's two grants on one page, each a row with one button. Allow opens
 * System Settings with a helper docked to it that Clipy is dragged out of
 * (`permission_guide.rs`); the row says so until the grant lands. Click
 * tracking comes first: macOS wants a quit and reopen after Screen Recording.
 */
export function PermissionsStep({
  permissions,
  guiding,
  screenStale,
  screenPending,
  screenUnanswered,
  checkError,
  refresh,
  recheckScreen,
  onBack,
  onNext,
}: {
  permissions: DesktopPermissionsDto | null;
  /** The permission the helper is out for. */
  guiding: DesktopPermission | null;
  screenStale: boolean;
  screenPending: boolean;
  screenUnanswered: number;
  checkError: string | null;
  refresh: () => Promise<void>;
  recheckScreen: () => Promise<void>;
  onBack: () => void;
  onNext: () => void;
}) {
  const t = useDesktopT();
  const recordsScreen = useMacAppRecordsScreen();
  const settings = settingsName(t);
  const [busy, setBusy] = useState<DesktopPermission | null>(null);
  const [askedScreen, setAskedScreen] = useState(false);
  // Clicked back to setup with the helper still out: macOS only applies the
  // screen grant after a restart, so "Later" on its alert ends up here.
  const [cameBack, setCameBack] = useState(false);
  useEffect(() => {
    const onFocus = () => setCameBack(true);
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, []);
  const [error, setError] = useState<string | null>(null);
  const pending = screenPending && !screenStale;
  const clicks = isGranted(permissions?.accessibility);
  const screen = isGranted(permissions?.screenRecording) && !screenStale && !pending;
  const granted = clicks && screen;

  // Move on by ourselves only when the last grant arrives while this step is
  // showing. Landing here already granted (Back, or a reopen) waits for a
  // click. `null` until the first successful read: a step entered before the
  // permissions could be read must not treat that answer as a new grant.
  const known = permissions !== null;
  const wasGranted = useRef<boolean | null>(known ? granted : null);
  useEffect(() => {
    if (!known) return;
    if (granted && wasGranted.current === false) {
      const timer = window.setTimeout(onNext, 900);
      wasGranted.current = true;
      return () => window.clearTimeout(timer);
    }
    wasGranted.current = granted;
  }, [known, granted, onNext]);

  const restart = () => {
    setError(null);
    relaunchIntoSetup().catch((err) => setError(t("onboarding.errors.restartFailed", { error: String(err) })));
  };

  const allow = async (permission: "screen" | "accessibility", row: Element | null) => {
    setBusy(permission);
    setCameBack(false);
    setError(null);
    try {
      const status = permission === "screen" ? permissions?.screenRecording : permissions?.accessibility;
      // A stale grant has to be switched off and on again, by hand.
      await askFor(permission, permission === "screen" && screenStale ? "denied" : status, row, t);
      if (permission === "screen") setAskedScreen(true);
      await refresh();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(null);
    }
  };

  const restartButton = <SecondaryButton onClick={restart}>{t("onboarding.permission.restart")}</SecondaryButton>;

  return (
    <StepLayout
      title={t("onboarding.permissions.title")}
      footer={
        <>
          <BackButton onClick={onBack} />
          <PrimaryButton onClick={onNext} disabled={!granted} autoFocus={granted}>
            {t("onboarding.continue")}
          </PrimaryButton>
        </>
      }
    >
      {t("onboarding.permissions.body", { settings })}
      <div className="mt-5 flex flex-col gap-3">
        <PermissionRow
          icon={<PointerGlyph />}
          title={t("onboarding.done.rows.clicks")}
          detail={t("onboarding.permissions.clicksDetail")}
          done={clicks}
          next={!clicks}
          busy={busy === "accessibility"}
          guiding={guiding === "accessibility"}
          onAllow={(row) => void allow("accessibility", row)}
        />
        <PermissionRow
          icon={<ScreenGlyph />}
          title={t("onboarding.done.rows.screen")}
          detail={t("onboarding.permissions.screenDetail")}
          done={screen}
          next={clicks}
          busy={busy === "screen"}
          guiding={guiding === "screen"}
          label={pending ? t("onboarding.permission.checkAgain") : undefined}
          onAllow={(row) => void (pending ? recheckScreen() : allow("screen", row))}
        />
      </div>
      {/* macOS 12: the permission alone does not get frames from
          ScreenCaptureKit there, so say where this Mac records. */}
      {!recordsScreen && (
        <Notice
          action={
            LOCAL_EDITION ? undefined : (
              <SecondaryButton onClick={() => void open(CHROME_EXTENSION_PAGE_URL).catch((err) => setError(String(err)))}>
                {t("home.olderMacos.getExtension")}
              </SecondaryButton>
            )
          }
        >
          {LOCAL_EDITION ? t("home.olderMacos.noteLocal", { app: APP_NAME }) : t("home.olderMacos.note")}
        </Notice>
      )}
      {screenStale && <Notice action={restartButton}>{t("onboarding.permission.stale", { settings })}</Notice>}
      {pending && screenUnanswered < 2 && (
        <p role="status" className="mt-3 inline-flex items-center gap-2 text-[12px] text-ink-secondary">
          <span className="onb-spinner" aria-hidden="true" />
          {t("onboarding.permission.checking")}
        </p>
      )}
      {pending && screenUnanswered >= 2 && <Notice action={restartButton}>{t("onboarding.permission.unanswered")}</Notice>}
      {!screenStale && !pending && !screen && askedScreen && (guiding !== "screen" || cameBack) && (
        <Notice action={<SecondaryButton onClick={restart}>{t("onboarding.permission.quitReopen")}</SecondaryButton>}>
          {t("onboarding.permission.switchedOn")}
        </Notice>
      )}
      {(error || checkError) && (
        <p role="alert" className="mt-2 break-words text-[12px] text-flash-600">
          {error ?? checkError}
        </p>
      )}
    </StepLayout>
  );
}

function PermissionRow({
  icon,
  title,
  detail,
  done,
  next,
  busy,
  guiding,
  label,
  onAllow,
}: {
  icon: ReactNode;
  title: string;
  detail: string;
  done: boolean;
  /** The one to do now: its button is the screen's coral one. */
  next: boolean;
  busy: boolean;
  guiding: boolean;
  /** Instead of "Allow". */
  label?: string;
  onAllow: (row: Element | null) => void;
}) {
  const t = useDesktopT();
  const row = useRef<HTMLDivElement>(null);
  if (guiding && !done) return <FinishInSettings onAgain={() => onAllow(null)} />;
  return (
    <div ref={row} className="flex min-h-[72px] items-center gap-3.5 rounded-xl border border-subtle bg-canvas px-4 py-3">
      <span className="flex h-10 w-10 shrink-0 items-center justify-center rounded-lg bg-surface text-ink-text shadow-[0_1px_2px_rgba(10,13,22,0.08)]">
        {icon}
      </span>
      <div className="min-w-0 flex-1">
        <p className="text-[14px] font-semibold leading-tight text-ink-text">{title}</p>
        <p className="mt-0.5 text-[12px] leading-snug text-ink-secondary">{detail}</p>
      </div>
      {done ? (
        <span className="setup-done inline-flex shrink-0 items-center gap-1.5 text-[13px] font-medium text-emerald-700">
          {t("onboarding.permissions.done")}
          <CheckIcon size={13} />
        </span>
      ) : (
        <button
          type="button"
          onClick={() => onAllow(row.current)}
          disabled={busy}
          aria-label={label ?? t("onboarding.media.allowLabel", { name: title })}
          className={`shrink-0 rounded-full px-4 py-1.5 text-[13px] font-semibold transition-colors focus:outline-none focus-visible:ring-4 focus-visible:ring-flash-500/25 disabled:opacity-60 ${
            next ? "bg-flash-500 text-white hover:bg-flash-600" : "border border-strong bg-surface text-ink-text hover:border-flash-400/60 hover:text-flash-600"
          }`}
        >
          {busy ? t("onboarding.permission.opening") : (label ?? t("onboarding.permissions.allow"))}
        </button>
      )}
    </div>
  );
}

function PointerGlyph() {
  return (
    <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden>
      <path d="m9.5 9.5 3.6 10 2.1-4.3 4.3-2.1z" />
      <path d="M4 9.5H2.5M9.5 4V2.5M5.6 5.6 4.5 4.5M5.6 13.4l-1.1 1.1M13.4 5.6l1.1-1.1" />
    </svg>
  );
}

function ScreenGlyph() {
  return (
    <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden>
      <path d="M4 8.5V6a2 2 0 0 1 2-2h2.5M15.5 4H18a2 2 0 0 1 2 2v2.5M20 15.5V18a2 2 0 0 1-2 2h-2.5M8.5 20H6a2 2 0 0 1-2-2v-2.5" />
      <circle cx="12" cy="12" r="3.2" fill="currentColor" stroke="none" />
    </svg>
  );
}
