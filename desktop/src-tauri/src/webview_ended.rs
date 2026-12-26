//! The page process behind a window ended.
//!
//! Every window's page runs in a process of the system's web view (WebKit on
//! macOS and Linux, WebView2 on Windows). When that process crashes or is
//! stopped for memory, Clipy itself keeps running with a blank or frozen
//! window: no panic, no native crash report, and no page left to say
//! anything. The system tells the app, and this passes it on.

use tauri::{
    plugin::{Builder, TauriPlugin},
    Runtime,
};

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("webview-ended")
        .on_webview_ready(|webview| {
            let label = webview.label().to_owned();
            if let Err(err) = webview.with_webview(move |platform| imp::watch(platform, label)) {
                tracing::warn!("webview crash watch failed: {err}");
            }
        })
        .build()
}

/// `how` is a fixed word from the system, never page content.
fn report(window: &str, how: &'static str) {
    let window = window_kind(window).to_owned();
    tracing::warn!(window = %window, how, "webview process ended");
}

/// Which window it is, without what it shows: `viewer-<recording id>` and
/// `#viewer?id=<recording id>` are both `viewer`.
pub(crate) fn window_kind(window: &str) -> &str {
    let name = window.trim_start_matches('#');
    let name = name.split(['?', '/', '&', '=']).next().unwrap_or_default();
    for numbered in ["viewer", "window-select"] {
        if name.starts_with(numbered) {
            return numbered;
        }
    }
    if name.is_empty() {
        "main"
    } else {
        name
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use gtk::glib;
    use gtk::prelude::ObjectExt;

    /// `with_webview` runs this on the GTK main thread.
    pub(super) fn watch(platform: tauri::webview::PlatformWebview, label: String) {
        platform
            .inner()
            .connect_local("web-process-terminated", false, move |values| {
                let reason = values
                    .get(1)
                    .and_then(glib::EnumValue::from_value)
                    .map(|(_, reason)| reason.nick().to_owned());
                let how = match reason.as_deref() {
                    Some("crashed") => "crashed",
                    Some("exceeded-memory-limit") => "exceeded memory limit",
                    // Clipy stopped it itself.
                    Some("terminated-by-api") => return None,
                    _ => "ended",
                };
                super::report(&label, how);
                None
            });
    }
}

#[cfg(target_os = "windows")]
mod imp {
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use webview2_com::ProcessFailedEventHandler;

    pub(super) fn watch(platform: tauri::webview::PlatformWebview, label: String) {
        // SAFETY: COM calls on the live controller Tauri owns; `with_webview`
        // runs this on the thread that created it.
        let watched = unsafe {
            platform.controller().CoreWebView2().and_then(|core| {
                let mut token = 0i64;
                core.add_ProcessFailed(
                    &ProcessFailedEventHandler::create(Box::new(move |_, args| {
                        let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                        if let Some(args) = args {
                            args.ProcessFailedKind(&mut kind)?;
                        }
                        // WebView2 restarts the others (GPU, audio) by itself.
                        let how = match kind {
                            COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED => "browser",
                            COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED => "render",
                            COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE => {
                                "unresponsive"
                            }
                            other => {
                                tracing::warn!("webview helper process ended: kind {}", other.0);
                                return Ok(());
                            }
                        };
                        super::report(&label, how);
                        Ok(())
                    })),
                    &mut token,
                )
            })
        };
        if let Err(err) = watched {
            tracing::warn!("webview crash watch failed: {err}");
        }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use objc2::runtime::{AnyObject, Imp, Sel};
    use objc2::{ffi, msg_send, sel};
    use std::collections::HashMap;
    use std::sync::Mutex;

    /// Which window a WKWebView is, by address.
    static LABELS: Mutex<Option<HashMap<usize, String>>> = Mutex::new(None);

    /// wry's navigation delegate already answers
    /// `webViewWebContentProcessDidTerminate:` and does nothing there unless a
    /// handler was given when the view was made, which Tauri 2.10 has no way
    /// to do. So that one method is replaced on wry's class.
    pub(super) fn watch(platform: tauri::webview::PlatformWebview, label: String) {
        let view = platform.inner().cast::<AnyObject>();
        LABELS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get_or_insert_with(HashMap::new)
            .insert(view as usize, label);
        // SAFETY: `with_webview` runs this on the main thread with a live
        // WKWebView. The new method has the signature of the one it replaces
        // (void, one object), and is only put where that one exists.
        unsafe {
            let delegate: *mut AnyObject = msg_send![view, navigationDelegate];
            let Some(delegate) = delegate.as_ref() else {
                return;
            };
            let class = delegate.class();
            let method = sel!(webViewWebContentProcessDidTerminate:);
            if class.instance_method(method).is_none() {
                return;
            }
            let ended: extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject) = ended;
            ffi::class_replaceMethod(
                (class as *const objc2::runtime::AnyClass).cast_mut(),
                method,
                std::mem::transmute::<extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject), Imp>(
                    ended,
                ),
                c"v@:@".as_ptr(),
            );
        }
    }

    extern "C-unwind" fn ended(_: *mut AnyObject, _: Sel, view: *mut AnyObject) {
        let label = LABELS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            .and_then(|labels| labels.get(&(view as usize)).cloned());
        super::report(label.as_deref().unwrap_or("other"), "ended");
    }
}

#[cfg(test)]
mod tests {
    use super::window_kind;

    #[test]
    fn a_recordings_id_is_not_part_of_the_windows_name() {
        for (window, kind) in [
            ("main", "main"),
            ("", "main"),
            ("recording-hint", "recording-hint"),
            ("#dictation-pill", "dictation-pill"),
            ("#settings/transcription", "settings"),
            ("viewer-abcdefgh", "viewer"),
            ("#viewer?id=abcdefgh&auto=1", "viewer"),
            ("#studio?publicId=abcdefgh", "studio"),
            ("#library?id=abcdefgh", "library"),
            ("window-select-2", "window-select"),
        ] {
            assert_eq!(window_kind(window), kind);
        }
    }
}
