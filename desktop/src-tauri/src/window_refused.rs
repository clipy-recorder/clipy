//! A window that Windows would not open.
//!
//! WebView2 sometimes refuses to start: "the requested resource is in use"
//! (0x800700AA) or "server execution failed" (0x80080005).
//! Tauri creates a window by message and only logs that error, so `build()`
//! still answers `Ok`, the click does nothing, and the dead window keeps its
//! label until Clipy restarts: every later click finds "the window" and shows
//! nothing again.
//!
//! So each new webview is asked once whether its window exists. When it does
//! not, the report says which window it was, and for a window the person
//! asked for, Clipy says so and offers the restart that clears it.

#[cfg(target_os = "windows")]
use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(target_os = "windows")]
use tauri::Manager;

/// One message a run: the restart it offers fixes every window at once.
#[cfg(target_os = "windows")]
static TOLD: AtomicBool = AtomicBool::new(false);

/// Windows somebody opens and waits for. The rest (tips, the learned word
/// toast, overlays) appear by themselves, so a message about one that did not
/// would only confuse.
#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
fn asked_for(label: &str) -> bool {
    matches!(
        label,
        "onboarding"
            | "settings"
            | "notes"
            | "clipboard"
            | "local-library"
            | "editor"
            | "screenshot-editor"
            | "whats-new"
    )
}

pub fn init<R: tauri::Runtime>() -> tauri::plugin::TauriPlugin<R> {
    // Tauri keeps one `on_webview_ready` for each plugin, so both uses share
    // it. It runs on the main thread after the creation message was handled,
    // so a window that exists answers here.
    tauri::plugin::Builder::new("window-refused")
        .on_webview_ready(|webview| {
            #[cfg(target_os = "windows")]
            check(&webview);
            #[cfg(not(target_os = "windows"))]
            let _ = webview;
        })
        .build()
}

#[cfg(target_os = "windows")]
fn check<R: tauri::Runtime>(webview: &tauri::Webview<R>) {
    if webview.window().hwnd().is_ok() {
        return;
    }
    let label = webview.label().to_owned();
    tracing::error!(window = %label, "Windows did not open a Clipy window");
    if asked_for(&label) && !TOLD.swap(true, Ordering::SeqCst) {
        offer_restart(webview.app_handle());
    }
}

#[cfg(target_os = "windows")]
fn offer_restart<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
    use crate::i18n::t;
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

    let restarting = app.clone();
    app.dialog()
        .message(t("windowRefused.body"))
        .title(t("windowRefused.title"))
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(
            t("appMenu.restartNow"),
            t("appMenu.later"),
        ))
        .show(move |restart| {
            if !restart {
                return;
            }
            tauri::async_runtime::spawn(async move {
                if let Err(err) = crate::commands::restart_when_idle(&restarting, || {}).await {
                    tracing::warn!("restart after a refused window: {err}");
                    // Offer it again the next time a window is refused.
                    TOLD.store(false, Ordering::SeqCst);
                    restarting
                        .dialog()
                        .message(err)
                        .title(t("windowRefused.title"))
                        .kind(MessageDialogKind::Info)
                        .show(|_| {});
                }
            });
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_windows_somebody_opened_get_a_message() {
        for label in ["onboarding", "settings", "local-library"] {
            assert!(asked_for(label), "{label}");
        }
        for label in [
            "main",
            "tip",
            "dictionary-toast",
            "cursor-trail",
            "window-select-1",
        ] {
            assert!(!asked_for(label), "{label}");
        }
    }

    /// The names are kept in each window's own module; a renamed one must not
    /// go quiet here.
    #[test]
    fn the_names_match_the_windows() {
        assert!(asked_for(crate::settings_window::LABEL));
        assert!(asked_for(crate::local::library::LABEL));
    }

    #[test]
    fn the_message_exists_in_every_language() {
        for locale in crate::i18n::LOCALES {
            for key in ["windowRefused.title", "windowRefused.body"] {
                let text = crate::i18n::text_in(locale, key);
                assert!(
                    !text.is_empty() && !text.contains("windowRefused."),
                    "{locale} {key}"
                );
            }
        }
    }
}
