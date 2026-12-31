import { useEffect, useRef, useState } from "react";
import { useTranslations } from "use-intl";
import {
  getAuthState,
  onAuthStateChanged,
  onScreenshotShortcut,
  getDistribution,
  reportWebviewError,
  setGuestMode,
  showScreenshotPanel,
  type AuthStateDto,
  signOut,
} from "./lib/bridge";
import Login from "./routes/Login";
import Home from "./routes/Home";
import Countdown from "./routes/Countdown";
import ShareLink from "./routes/ShareLink";
import Webcam from "./routes/Webcam";
import WebcamControls from "./routes/WebcamControls";
import StopControls from "./routes/StopControls";
import RecordingHint from "./routes/RecordingHint";
import SourceHighlight from "./routes/SourceHighlight";
import WindowSelect from "./routes/WindowSelect";
import AreaSelect from "./routes/AreaSelect";
import NativeStudio from "./routes/NativeStudio";
import Onboarding from "./routes/Onboarding";
import WhatsNew from "./routes/WhatsNew";
import SettingsWindow from "./routes/SettingsWindow";
import Notes from "./routes/Notes";
import ClipboardHistory from "./routes/ClipboardHistory";
import PasteFallback from "./routes/PasteFallback";
import LearnedToast from "./routes/LearnedToast";
import TipCard from "./routes/TipCard";
import PermissionGuide from "./routes/PermissionGuide";
import ScreenshotEditor from "./routes/ScreenshotEditor";
import Viewer from "./routes/Viewer";
import Library from "./routes/Library";
import CursorTarget from "./routes/CursorTarget";
import CursorTrail from "./routes/CursorTrail";
import DictationPill from "./routes/DictationPill";
import DebugOverlay from "./routes/DebugOverlay";
import ActCompanion from "./routes/ActCompanion";
import ActMarks from "./routes/ActMarks";
import ActCard from "./routes/ActCard";
import ActBox from "./routes/ActBox";
import ActTask from "./routes/ActTask";
import { LOCAL_EDITION } from "./lib/edition";
import {
  cachedDesktopConfig,
  cachedGithubInstall,
  fetchDesktopConfig,
  guestModeAvailable,
  saveGithubInstall,
} from "./lib/desktopConfig";
import LocalEditionGate from "./edition-local/LocalEditionGate";
import FirstLaunchUpdate from "./components/FirstLaunchUpdate";

// The first-launch update screen covers the two windows a fresh install
// shows: the setup window (a first launch opens it instead of the popover)
// and the main popover (loading, sign-in or Home). Other windows never do.
const GUEST_KEY = "clipy:use-without-account";

function readGuestChoice(): boolean {
  try {
    return localStorage.getItem(GUEST_KEY) === "1";
  } catch {
    return false;
  }
}

function saveGuestChoice(guest: boolean): void {
  try {
    if (guest) localStorage.setItem(GUEST_KEY, "1");
    else localStorage.removeItem(GUEST_KEY);
  } catch {
    // Storage blocked: the choice lasts until the app closes.
  }
}

export default function App() {
  const hash = window.location.hash;
  const mainWindow = !LOCAL_EDITION && (hash === "" || hash === "#" || hash === "#onboarding");
  return (
    <>
      <AppRoutes />
      {mainWindow ? <FirstLaunchUpdate /> : null}
    </>
  );
}

function AppRoutes() {
  const t = useTranslations("desktop.app");
  const [hash, setHash] = useState(window.location.hash);
  const [state, setState] = useState<AuthStateDto | null>(null);
  // Remote switch: whether "Use without an account" is offered. Last known
  // answer at first, then the server's.
  const [remoteConfig, setRemoteConfig] = useState(() => cachedDesktopConfig());
  const [githubInstall, setGithubInstall] = useState(() => cachedGithubInstall());
  const guestMode = guestModeAvailable(remoteConfig, githubInstall);
  // Chose "Use without an account": remembered while guest mode is on, so the
  // app opens straight into Home next time until they sign in. With it off,
  // Home without an account is only the way back to saved recordings, for
  // this session.
  const [localGuest, setLocalGuestState] = useState(
    () => guestModeAvailable(cachedDesktopConfig(), cachedGithubInstall()) && readGuestChoice(),
  );
  const setLocalGuest = (guest: boolean) => {
    setLocalGuestState(guest);
    saveGuestChoice(guest && guestMode);
  };
  // Signing in, from any path (Login, the tray, a deep link), spends the
  // guest choice, so signing out later shows Login again. Home reads
  // `initialLocal` when it mounts, so the first signed-in Home still opens in
  // Local mode.
  const signedIn = Boolean(state?.signed_in);
  useEffect(() => {
    if (LOCAL_EDITION) return;
    const controller = new AbortController();
    void fetchDesktopConfig(controller.signal).then((config) => {
      if (!controller.signal.aborted) setRemoteConfig(config);
    });
    void getDistribution()
      .then((source) => {
        const github = source === "github";
        saveGithubInstall(github);
        if (!controller.signal.aborted) setGithubInstall(github);
      })
      .catch(() => {});
    return () => controller.abort();
  }, []);
  // The end-of-trial card on a GitHub install: sign out, and once that lands
  // carry on as a guest instead of showing Login.
  const guestAfterSignOut = useRef(false);
  const useWithoutAccount = async () => {
    guestAfterSignOut.current = true;
    try {
      await signOut();
    } catch (err) {
      guestAfterSignOut.current = false;
      throw err;
    }
  };
  useEffect(() => {
    if (signedIn || !guestAfterSignOut.current) return;
    guestAfterSignOut.current = false;
    setLocalGuest(true);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [signedIn]);
  useEffect(() => {
    if (signedIn && localGuest) setLocalGuest(false);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [signedIn, localGuest]);
  useEffect(() => {
    if (LOCAL_EDITION) return;
    void setGuestMode(guestMode && localGuest && !signedIn).catch(() => {});
  }, [guestMode, localGuest, signedIn]);

  useEffect(() => {
    const onHash = () => setHash(window.location.hash);
    window.addEventListener("hashchange", onHash);
    return () => window.removeEventListener("hashchange", onHash);
  }, []);

  useEffect(() => {
    if (import.meta.env.VITE_SENTRY_SMOKE_TEST === "1") {
      reportWebviewError("Clipy Sentry smoke test", null, "desktop-webview");
    }
  }, []);

  const isAuxWindow =
    hash === "#countdown" ||
    hash === "#share" ||
    hash === "#webcam" ||
    hash === "#webcam-controls" ||
    hash === "#stop-controls" ||
    hash === "#recording-hint" ||
    hash === "#source-highlight" ||
    hash === "#area-select" ||
    hash === "#window-select" ||
    hash === "#cursor-target" ||
    hash === "#cursor-trail" ||
    hash === "#dictation-pill" ||
    hash === "#debug-overlay" ||
    hash.startsWith("#act-") ||
    hash === "#onboarding" ||
    hash.startsWith("#whats-new") ||
    hash.startsWith("#settings") ||
    hash === "#notes" ||
    hash === "#clipboard" ||
    hash === "#paste-fallback" ||
    hash === "#dictionary-toast" ||
    hash === "#tip" ||
    hash === "#permission-guide" ||
    hash === "#screenshot-editor" ||
    hash.startsWith("#viewer") ||
    hash.startsWith("#library") ||
    hash.startsWith("#studio");

  useEffect(() => {
    if (LOCAL_EDITION) return;
    if (isAuxWindow) return;
    let active = true;
    let receivedAuthEvent = false;
    let unlisten: (() => void) | undefined;
    // Windows declared in tauri.conf.json start their webview BEFORE `setup()`
    // has finished calling `.manage()`, so an early command can reject with
    // "state not managed for field `AuthState`". Observed on Windows: the
    // webview called a command 734 ms before `restored desktop auth session`
    // was logged.
    //
    // Treating that rejection as "signed out" showed the Login screen to an
    // already-signed-in user, who then had to sign in on every launch. The
    // failure is transient — the same call succeeds once setup completes —
    // so retry briefly before concluding anything about the session.
    const MAX_ATTEMPTS = 20;
    const RETRY_DELAY_MS = 150;
    let retryTimer: number | undefined;

    const loadAuthState = (attempt: number) => {
      getAuthState()
        .then((next) => {
          if (active && !receivedAuthEvent) setState(next);
        })
        .catch(() => {
          if (!active || receivedAuthEvent) return;
          if (attempt < MAX_ATTEMPTS) {
            retryTimer = window.setTimeout(
              () => loadAuthState(attempt + 1),
              RETRY_DELAY_MS,
            );
            return;
          }
          // Genuinely could not read the session after ~3 s. Signed-out is the
          // safe answer: signing in again works, whereas a stuck spinner does
          // not.
          setState({ signed_in: false, user: null });
        });
    };

    onAuthStateChanged((next) => {
      receivedAuthEvent = true;
      if (!active) return;
      setState(next);
      // Also sent when another window chooses "Use without an account"
      // (`set_guest_mode`): the setup window does, and this one then opens
      // Home. Nothing else saves that choice while signed out.
      if (!next.signed_in && readGuestChoice()) setLocalGuestState(true);
    })
      .then((fn) => {
        unlisten = fn;
        loadAuthState(0);
      })
      .catch(() => {
        // The listener itself could not be attached; still try to read state.
        loadAuthState(0);
      });
    return () => {
      active = false;
      if (retryTimer !== undefined) window.clearTimeout(retryTimer);
      unlisten?.();
    };
  }, [isAuxWindow]);

  // Home handles ⌘⇧2 itself. While the popover is still loading or showing
  // Login, nothing else listens, so bring it up rather than swallow the key.
  const homeShown = LOCAL_EDITION || Boolean(state && ((state.signed_in && state.user) || localGuest));
  useEffect(() => {
    if (isAuxWindow || homeShown) return;
    let unlisten: (() => void) | undefined;
    let active = true;
    void onScreenshotShortcut(() => {
      showScreenshotPanel().catch(() => {});
    }).then((fn) => {
      if (active) unlisten = fn;
      else fn();
    });
    return () => {
      active = false;
      unlisten?.();
    };
  }, [homeShown, isAuxWindow]);

  if (hash === "#countdown") return <Countdown />;
  if (hash === "#share") return <ShareLink />;
  if (hash === "#webcam") return <Webcam />;
  if (hash === "#webcam-controls") return <WebcamControls />;
  if (hash === "#stop-controls") return <StopControls />;
  if (hash === "#recording-hint") return <RecordingHint />;
  if (hash === "#source-highlight") return <SourceHighlight />;
  if (hash === "#window-select") return <WindowSelect />;
  if (hash === "#area-select") return <AreaSelect />;
  if (hash === "#cursor-target") return <CursorTarget />;
  if (hash === "#cursor-trail") return <CursorTrail />;
  if (hash === "#dictation-pill") return <DictationPill />;
  if (hash === "#debug-overlay") return <DebugOverlay />;
  if (hash === "#act-companion") return <ActCompanion />;
  if (hash === "#act-marks") return <ActMarks />;
  if (hash === "#act-card") return <ActCard />;
  if (hash === "#act-box") return <ActBox />;
  if (hash === "#act-task") return <ActTask />;
  if (hash === "#onboarding") {
    return <Onboarding guest={guestMode && localGuest} onUseWithoutAccount={guestMode ? () => setLocalGuest(true) : undefined} />;
  }
  if (hash.startsWith("#whats-new")) return <WhatsNew />;
  if (hash.startsWith("#settings")) return <SettingsWindow />;
  if (hash === "#notes") return <Notes />;
  if (hash === "#clipboard") return <ClipboardHistory />;
  if (hash === "#paste-fallback") return <PasteFallback />;
  if (hash === "#dictionary-toast") return <LearnedToast />;
  if (hash === "#tip") return <TipCard />;
  if (hash === "#permission-guide") return <PermissionGuide />;
  if (hash === "#screenshot-editor") return <ScreenshotEditor />;
  if (hash.startsWith("#viewer")) return <Viewer />;
  if (hash.startsWith("#library")) return <Library />;
  if (hash.startsWith("#studio")) return <NativeStudio />;

  // The local edition has no account: Home opens straight away, once the
  // binary has confirmed it is the local edition too.
  if (LOCAL_EDITION) return <LocalEditionGate />;

  if (!state) {
    return (
      <main className="popover-shell flex h-full flex-col items-center justify-center gap-3 popover-radius">
        <span className="clipy-boot-spinner" aria-hidden="true" />
        <span className="text-xs font-medium tracking-wide text-ink-secondary">
          {t("loading")}
        </span>
      </main>
    );
  }

  if (state.signed_in && state.user) return <Home key={state.user.id} user={state.user} initialLocal={localGuest} onUseWithoutAccount={guestMode ? useWithoutAccount : undefined} />;
  // Signed out, Login offers sign-in and "Use without an account". A guest
  // records Local takes, processed on this computer (the Rust preflight and
  // moment selection fall back to on-device when there is no token), and
  // sees the sign-up pitch; signing in from there returns to Login.
  return localGuest ? <Home user={null} onCloud={() => setLocalGuest(false)} /> : <Login guestMode={guestMode} onLocal={() => setLocalGuest(true)} />;
}
