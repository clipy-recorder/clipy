import { useEffect, useRef, useState, type PointerEvent, type ReactNode } from "react";
import { useTranslations } from "use-intl";
import {
  closePermissionGuide,
  dragAppToSettings,
  getPermissionGuide,
  onAppDropped,
  onPermissionGuideShow,
  type PermissionGuideDto,
} from "../lib/bridge";
import { useDesktopT } from "../lib/messages";
import { isWindows } from "../lib/platform";
import { ClipyMark } from "../components/ClipyWordmark";
import "../components/setup/setup.css";

const PERMISSION_LABEL = {
  screen: "onboarding.done.rows.screen",
  accessibility: "onboarding.done.rows.clicks",
  camera: "onboarding.done.rows.camera",
  microphone: "onboarding.done.rows.microphone",
} as const;

/** How far the pointer moves with the button down before it is a drag. */
const DRAG_STARTS_AT = 3;

/**
 * The helper docked to the system's settings (`#permission-guide`,
 * `src-tauri/src/permission_guide.rs`): on the Mac the app itself, to drag
 * into the list above it; elsewhere, which switch to flip. It never takes
 * focus, so it has no keyboard path: the settings' own + button is that.
 */
export default function PermissionGuide() {
  const t = useDesktopT();
  const rich = useTranslations("desktop.onboarding.guide");
  const [guide, setGuide] = useState<PermissionGuideDto | null>(null);
  const [dragging, setDragging] = useState(false);
  const from = useRef<{ x: number; y: number } | null>(null);

  useEffect(() => {
    let active = true;
    let live = false;
    const offs: Array<() => void> = [];
    const keep = (off: () => void) => (active ? offs.push(off) : off());
    void onPermissionGuideShow((next) => {
      live = true;
      setGuide(next);
      setDragging(false);
    }).then(keep);
    void onAppDropped(() => setDragging(false)).then(keep);
    getPermissionGuide()
      .then((current) => active && !live && setGuide(current))
      .catch(() => {});
    return () => {
      active = false;
      offs.forEach((off) => off());
    };
  }, []);

  if (!guide) return <main className="h-full w-full bg-transparent" />;

  const press = (event: PointerEvent) => {
    from.current = event.button === 0 ? { x: event.clientX, y: event.clientY } : null;
  };
  const move = (event: PointerEvent) => {
    const start = from.current;
    if (!start || !(event.buttons & 1)) return;
    if (Math.hypot(event.clientX - start.x, event.clientY - start.y) < DRAG_STARTS_AT) return;
    from.current = null;
    setDragging(true);
    dragAppToSettings()
      .then((started) => !started && setDragging(false))
      .catch(() => setDragging(false));
  };

  const b = (chunks: ReactNode) => <strong>{chunks}</strong>;
  const values = { b, app: guide.app, permission: t(PERMISSION_LABEL[guide.permission]) };
  const line = guide.draggable
    ? rich.rich("drag", values)
    : isWindows
      ? rich.rich(guide.permission === "camera" ? "windowsCamera" : "windowsMicrophone", { b })
      : rich.rich("switch", values);

  return (
    <main className="guide">
      <button type="button" className="guide-back" aria-label={t("onboarding.guide.back")} onClick={() => void closePermissionGuide()}>
        <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden>
          <path d="m10 3-5 5 5 5" />
        </svg>
      </button>
      <div className="min-w-0 flex-1">
        <p className="guide-line">
          <svg className="guide-arrow" width="24" height="28" viewBox="0 0 24 28" aria-hidden>
            <path d="M12 2 22 13h-5.5v12h-9V13H2z" fill="#0a84ff" stroke="#fff" strokeWidth="2" strokeLinejoin="round" />
          </svg>
          <span>{line}</span>
        </p>
        {guide.draggable && (
          <div className="guide-tile" data-dragging={dragging || undefined} onPointerDown={press} onPointerMove={move}>
            <span className="guide-app">
              <span className="guide-icon">
                <ClipyMark size={20} />
              </span>
              {guide.app}
            </span>
            <span className="guide-hint">{t("onboarding.guide.listed")}</span>
          </div>
        )}
      </div>
    </main>
  );
}
