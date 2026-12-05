//! A global shortcut on Wayland, through the GlobalShortcuts portal.
//!
//! Wayland lets no app grab keys globally, so the X11 route the global
//! shortcut plugin takes (XGrabKey) sees nothing while a native Wayland
//! window has focus. The portal is the supported replacement: the app
//! names an action and suggests a key, the desktop asks the user to confirm
//! (and may let them pick another key), and activations arrive as D-Bus
//! signals.
//!
//! Support today: KDE Plasma (5.27+), GNOME 48+, Hyprland. Not wlroots'
//! portal (sway), and not xdg-desktop-portal before 1.17. Where
//! `global_shortcuts_available()` is false, the start/stop action stays on
//! the tray menu, which works everywhere.
//!
//! Unsandboxed apps are identified to the portal by their systemd scope or
//! .desktop file (GNOME needs `app-<desktop id>-*.scope`, which desktops
//! create when launching from the .desktop entry), so the binding is stored
//! per app by the desktop and the confirmation dialog appears once.

use std::future::Future;
use std::pin::Pin;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::thread::JoinHandle;
use std::time::Duration;

use ashpd::desktop::global_shortcuts::{GlobalShortcuts, NewShortcut};
use futures_lite::StreamExt;

/// A press or release of the bound shortcut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShortcutEvent {
    Activated,
    Deactivated,
}

/// Whether a GlobalShortcuts portal answers on the session bus. Bounded in
/// time and never panics, like `linux_wayland::portal_screencast_available`.
pub fn global_shortcuts_available() -> bool {
    let (tx, rx) = mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("clipy-shortcut-probe".into())
        .spawn(move || {
            let ok = futures_lite::future::block_on(async {
                let Ok(proxy) = GlobalShortcuts::new().await else {
                    return false;
                };
                // Building the proxy succeeds even when no backend provides
                // the interface; its `version` property is what proves it.
                proxy.get_property::<u32>("version").await.is_ok()
            });
            let _ = tx.send(ok);
        });
    spawned.is_ok() && rx.recv_timeout(Duration::from_secs(5)).unwrap_or(false)
}

/// One shortcut bound through the portal. Dropping it unbinds it, like
/// `stop`.
pub struct PortalShortcut {
    trigger_description: Option<String>,
    stop: StopSignal,
    thread: Option<JoinHandle<()>>,
}

impl PortalShortcut {
    /// Binds one shortcut and starts listening. `id` is a stable action
    /// name (e.g. "toggle-recording"), `description` what the desktop shows
    /// the user, and `accelerator` the app's own hotkey string (e.g.
    /// "Control+Alt+KeyR"), passed on as the suggested key.
    ///
    /// Blocks until the desktop has answered (it may show a confirmation
    /// dialog), so call it off the async runtime. Events arrive on the
    /// returned channel until `stop`.
    pub fn bind(
        id: &str,
        description: &str,
        accelerator: &str,
    ) -> Result<(PortalShortcut, Receiver<ShortcutEvent>), String> {
        let id = id.to_owned();
        let description = description.to_owned();
        let trigger = accelerator_to_portal_trigger(accelerator);
        let (event_tx, event_rx) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<Option<String>, String>>();
        let stop = StopSignal::default();
        let thread_stop = stop.clone();
        let thread = std::thread::Builder::new()
            .name("clipy-global-shortcut".into())
            .spawn(move || {
                futures_lite::future::block_on(run(
                    id,
                    description,
                    trigger,
                    event_tx,
                    ready_tx,
                    thread_stop,
                ))
            })
            .map_err(|e| e.to_string())?;
        let mut shortcut = PortalShortcut {
            trigger_description: None,
            stop,
            thread: Some(thread),
        };
        match ready_rx.recv() {
            Ok(Ok(trigger_description)) => {
                shortcut.trigger_description = trigger_description;
                Ok((shortcut, event_rx))
            }
            Ok(Err(err)) => {
                shortcut.shutdown();
                Err(err)
            }
            Err(_) => {
                shortcut.shutdown();
                Err("the global shortcut thread ended while binding".into())
            }
        }
    }

    /// The key the desktop actually bound, in its own words (e.g.
    /// "Ctrl+Alt+R"), for showing in Settings. The user may have chosen a
    /// different key than suggested; `None` when the desktop didn't say.
    pub fn trigger_description(&self) -> Option<&str> {
        self.trigger_description.as_deref()
    }

    /// Unbinds the shortcut (closes the portal session).
    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        self.stop.fire();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for PortalShortcut {
    fn drop(&mut self) {
        self.shutdown();
    }
}

async fn run(
    id: String,
    description: String,
    trigger: Option<String>,
    events: mpsc::Sender<ShortcutEvent>,
    ready: mpsc::Sender<Result<Option<String>, String>>,
    stop: StopSignal,
) {
    let setup = async {
        let proxy = GlobalShortcuts::new().await.map_err(|e| match e {
            ashpd::Error::PortalNotFound(_) => UNSUPPORTED.to_owned(),
            other => format!("Can't reach the global shortcuts portal ({other}). {TRAY_HINT}"),
        })?;
        if proxy.get_property::<u32>("version").await.is_err() {
            return Err(UNSUPPORTED.to_owned());
        }
        let session = proxy
            .create_session(Default::default())
            .await
            .map_err(|e| format!("The global shortcuts portal refused a session: {e}"))?;
        // Subscribe before binding so an early press isn't missed.
        let activated = proxy.receive_activated().await.map_err(|e| e.to_string())?;
        let deactivated = proxy
            .receive_deactivated()
            .await
            .map_err(|e| e.to_string())?;
        let shortcut =
            NewShortcut::new(id.clone(), description).preferred_trigger(trigger.as_deref());
        let bound = proxy
            .bind_shortcuts(&session, &[shortcut], None, Default::default())
            .await
            .and_then(|request| request.response())
            .map_err(|e| match e {
                ashpd::Error::Response(ashpd::desktop::ResponseError::Cancelled) => {
                    "The global shortcut was declined in the system dialog.".to_owned()
                }
                other => format!("The global shortcuts portal failed: {other}"),
            })?;
        let described = bound
            .shortcuts()
            .iter()
            .find(|s| s.id() == id)
            .map(|s| s.trigger_description().to_owned())
            .filter(|d| !d.is_empty());
        Ok((proxy, session, activated, deactivated, described))
    };
    let (_proxy, session, activated, deactivated, described) = match setup.await {
        Ok(parts) => parts,
        Err(err) => {
            let _ = ready.send(Err(err));
            return;
        }
    };
    let _ = ready.send(Ok(described));

    // Signals go only to the connection that owns the session, and the id
    // is ours, so the id alone identifies our shortcut.
    let presses = activated
        .filter(|a| a.shortcut_id() == id)
        .map(|_| ShortcutEvent::Activated);
    let releases = deactivated
        .filter(|d| d.shortcut_id() == id)
        .map(|_| ShortcutEvent::Deactivated);
    let mut events_stream = presses.or(releases);
    loop {
        let next =
            futures_lite::future::or(async { events_stream.next().await.map(Some) }, async {
                stop.clone().await;
                None
            })
            .await;
        match next {
            Some(Some(event)) => {
                if events.send(event).is_err() {
                    break;
                }
            }
            // Stopped, or the portal went away.
            _ => break,
        }
    }
    let _ = session.close().await;
}

const UNSUPPORTED: &str = "This desktop has no global shortcuts portal (it needs \
     xdg-desktop-portal 1.17+ with a KDE, GNOME 48+ or Hyprland backend). Use the tray \
     menu to start and stop recording.";
const TRAY_HINT: &str = "Use the tray menu to start and stop recording.";

/// A one-shot, cloneable "stop" that a std thread can fire and an async
/// task can await, so the listener can end without a further signal.
#[derive(Clone, Default)]
struct StopSignal(Arc<Mutex<(bool, Option<Waker>)>>);

impl StopSignal {
    fn fire(&self) {
        if let Ok(mut state) = self.0.lock() {
            state.0 = true;
            if let Some(waker) = state.1.take() {
                waker.wake();
            }
        }
    }
}

impl Future for StopSignal {
    type Output = ();
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let Ok(mut state) = self.0.lock() else {
            return Poll::Ready(());
        };
        if state.0 {
            Poll::Ready(())
        } else {
            state.1 = Some(cx.waker().clone());
            Poll::Pending
        }
    }
}

/// The app's hotkey string ("Control+Alt+KeyR", modifiers then a W3C
/// `KeyboardEvent.code` name, as `commands::parse_hotkey` takes) in the
/// portal's trigger syntax ("CTRL+ALT+r": the XDG shortcuts spec's modifier
/// names, then an XKB keysym name). `None` when a part has no equivalent;
/// the shortcut is then bound with no suggestion and the user picks a key.
pub fn accelerator_to_portal_trigger(accelerator: &str) -> Option<String> {
    let parts: Vec<&str> = accelerator.split('+').map(str::trim).collect();
    let (key, modifiers) = parts.split_last()?;
    let mut out = Vec::new();
    for modifier in modifiers {
        let name = match modifier.to_ascii_lowercase().as_str() {
            "ctrl" | "control" | "cmdorctrl" | "commandorcontrol" => "CTRL",
            "alt" | "option" => "ALT",
            "shift" => "SHIFT",
            "meta" | "super" | "cmd" | "command" | "logo" => "LOGO",
            _ => return None,
        };
        if !out.contains(&name) {
            out.push(name);
        }
    }
    let key = keysym_for_code(key)?;
    out.push(&key);
    Some(out.join("+"))
}

fn keysym_for_code(code: &str) -> Option<String> {
    if let Some(letter) = code.strip_prefix("Key").filter(|l| l.len() == 1) {
        let c = letter.chars().next()?;
        return c
            .is_ascii_alphabetic()
            .then(|| c.to_ascii_lowercase().to_string());
    }
    if let Some(digit) = code.strip_prefix("Digit").filter(|d| d.len() == 1) {
        return digit
            .chars()
            .all(|c| c.is_ascii_digit())
            .then(|| digit.to_owned());
    }
    if let Some(n) = code.strip_prefix('F') {
        if n.parse::<u8>().is_ok_and(|n| (1..=24).contains(&n)) {
            return Some(code.to_owned());
        }
    }
    if let Some(rest) = code.strip_prefix("Numpad") {
        let name = match rest {
            d if d.len() == 1 && d.chars().all(|c| c.is_ascii_digit()) => format!("KP_{d}"),
            "Add" => "KP_Add".into(),
            "Subtract" => "KP_Subtract".into(),
            "Multiply" => "KP_Multiply".into(),
            "Divide" => "KP_Divide".into(),
            "Decimal" => "KP_Decimal".into(),
            "Enter" => "KP_Enter".into(),
            _ => return None,
        };
        return Some(name);
    }
    // Bare letters and digits, as Tauri-style accelerators write them.
    if code.len() == 1 {
        let c = code.chars().next()?;
        if c.is_ascii_alphanumeric() {
            return Some(c.to_ascii_lowercase().to_string());
        }
    }
    let name = match code {
        "ArrowUp" | "Up" => "Up",
        "ArrowDown" | "Down" => "Down",
        "ArrowLeft" | "Left" => "Left",
        "ArrowRight" | "Right" => "Right",
        "Enter" | "Return" => "Return",
        "Space" => "space",
        "Tab" => "Tab",
        "Escape" => "Escape",
        "Backspace" => "BackSpace",
        "Delete" => "Delete",
        "Insert" => "Insert",
        "Home" => "Home",
        "End" => "End",
        "PageUp" => "Page_Up",
        "PageDown" => "Page_Down",
        "Minus" => "minus",
        "Equal" => "equal",
        "BracketLeft" => "bracketleft",
        "BracketRight" => "bracketright",
        "Semicolon" => "semicolon",
        "Quote" => "apostrophe",
        "Backquote" => "grave",
        "Backslash" => "backslash",
        "Comma" => "comma",
        "Period" => "period",
        "Slash" => "slash",
        "PrintScreen" => "Print",
        "Pause" => "Pause",
        _ => return None,
    };
    Some(name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_hotkeys_become_portal_triggers() {
        for (hotkey, trigger) in [
            ("Control+Alt+KeyR", Some("CTRL+ALT+r")),
            ("Meta+Alt+KeyR", Some("LOGO+ALT+r")),
            ("Ctrl+Shift+Digit2", Some("CTRL+SHIFT+2")),
            ("Alt+Shift+PageDown", Some("ALT+SHIFT+Page_Down")),
            ("Ctrl+Alt+Numpad1", Some("CTRL+ALT+KP_1")),
            ("Meta+Shift+ArrowUp", Some("LOGO+SHIFT+Up")),
            ("Ctrl+F13", Some("CTRL+F13")),
            ("Meta+Alt+Enter", Some("LOGO+ALT+Return")),
            ("CmdOrCtrl+Shift+R", Some("CTRL+SHIFT+r")),
            ("Ctrl+Control+Space", Some("CTRL+space")),
            ("F9", Some("F9")),
            ("Ctrl+F25", None),
            ("Hyper+KeyR", None),
            ("Ctrl+IntlRo", None),
            ("", None),
        ] {
            assert_eq!(
                accelerator_to_portal_trigger(hotkey).as_deref(),
                trigger,
                "{hotkey}"
            );
        }
    }

    #[test]
    fn the_default_hotkey_converts() {
        #[cfg(not(target_os = "macos"))]
        assert_eq!(
            accelerator_to_portal_trigger(crate::commands::DEFAULT_HOTKEY).as_deref(),
            Some("CTRL+ALT+r")
        );
    }

    #[test]
    fn stop_signal_wakes_a_waiting_task() {
        let stop = StopSignal::default();
        let waiter = stop.clone();
        let handle = std::thread::spawn(move || futures_lite::future::block_on(waiter));
        std::thread::sleep(Duration::from_millis(20));
        stop.fire();
        handle.join().unwrap();
        // Already fired: completes at once.
        futures_lite::future::block_on(stop);
    }

    #[test]
    fn availability_probe_never_panics() {
        let _ = global_shortcuts_available();
    }
}

/// Runs only under `scripts/wayland-headless-test.sh`, whose portal (wlr)
/// has no GlobalShortcuts backend: checks the unsupported path is reported
/// cleanly. A desktop that has one (KDE, GNOME 48+) is not available here.
#[cfg(test)]
mod live_tests {
    use super::*;

    #[test]
    #[ignore = "needs scripts/wayland-headless-test.sh"]
    fn live_global_shortcuts_unsupported_on_wlr() {
        if std::env::var_os("CLIPY_WAYLAND_LIVE").is_none() {
            return;
        }
        assert!(!global_shortcuts_available());
        let err = PortalShortcut::bind("toggle-recording", "Start or stop", "Control+Alt+KeyR")
            .err()
            .expect("binding should fail without a backend");
        eprintln!("bind failed as expected: {err}");
        assert!(err.contains("tray menu"), "{err}");
    }
}
