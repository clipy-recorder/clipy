//! Hidden windows stop rendering on Windows, as they already do on macOS.
//!
//! Clipy keeps about ten overlay windows alive and hidden while it sits in
//! the tray (countdown, camera bubble, recording controls, hint, source
//! highlight, area select, Flare canvas, share card, and the popover itself),
//! plus any window opened since. On Windows, Tauri's `hide()` only hides the
//! top-level HWND: it never tells WebView2 the view is invisible, so every one
//! of those pages kept `document.visibilityState === "visible"`, kept running
//! `requestAnimationFrame` and CSS animations, and kept the WebView2 GPU
//! process compositing frames nobody could see. A Windows 11 trace of an app
//! left idle in the tray for hours had Clipy's WebView2 GPU process at about
//! 15% of the 3D engine, more than DWM, with desktop micro-stutter.
//!
//! Microsoft's guidance is that the host sets `ICoreWebView2Controller::
//! IsVisible` to false whenever the view is hidden or minimised; WebView2 then
//! stops painting, pauses animation frames, throttles timers and reports the
//! page as hidden. A WKWebView in a hidden NSWindow already behaves that way,
//! so this brings Windows in line with the Mac rather than changing behaviour.
//!
//! Rather than route the ~70 show and hide call sites (and the one in the
//! page) through a helper, the top-level window is subclassed and the view's
//! visibility follows the window's own `WM_SHOWWINDOW` and `WM_SIZE`
//! messages. Those arrive synchronously inside `ShowWindow`, before the window
//! reaches the screen, so a view is visible again by the time it is drawn, and
//! no path (Rust, JavaScript, a plugin) can show a window with a sleeping view.

/// What the view's visibility should become after a window message, or
/// `None` when the message says nothing about it. Pure, so it is tested on
/// every platform.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WindowSignal {
    /// `WM_SHOWWINDOW`: `true` when the window is being shown.
    Show(bool),
    /// `WM_SIZE` with `SIZE_MINIMIZED`.
    Minimized,
    /// `WM_SIZE` with any other kind (restored, maximised).
    Resized,
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn view_visible_after(
    signal: WindowSignal,
    window_visible: bool,
    window_minimized: bool,
) -> Option<bool> {
    match signal {
        // A window shown while minimised (restored later) stays asleep until
        // the restore's WM_SIZE.
        WindowSignal::Show(shown) => Some(shown && !window_minimized),
        WindowSignal::Minimized => Some(false),
        // A resize of a hidden window (Tauri sizes overlays before showing
        // them) must not wake its view.
        WindowSignal::Resized => window_visible.then_some(true),
    }
}

pub fn init<R: tauri::Runtime>() -> tauri::plugin::TauriPlugin<R> {
    let builder = tauri::plugin::Builder::new("webview-visibility");
    #[cfg(target_os = "windows")]
    let builder = builder.on_webview_ready(|webview| {
        let Ok(handle) = webview.window().hwnd() else {
            return;
        };
        let raw = handle.0 as isize;
        if let Err(err) = webview.with_webview(move |platform| {
            imp::track(raw, platform.controller());
        }) {
            tracing::warn!("webview visibility setup failed: {err}");
        }
    });
    builder.build()
}

#[cfg(target_os = "windows")]
mod imp {
    use super::{view_visible_after, WindowSignal};
    use std::cell::Cell;
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Controller;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{
        IsIconic, IsWindowVisible, SIZE_MINIMIZED, WM_NCDESTROY, WM_SHOWWINDOW, WM_SIZE,
    };

    /// "CLPV": any constant unique among this window's subclasses (wry uses
    /// its own ids on the same window).
    const SUBCLASS_ID: usize = 0x434C_5056;

    struct Tracked {
        controller: ICoreWebView2Controller,
        visible: Cell<Option<bool>>,
    }

    impl Tracked {
        fn set(&self, visible: bool) {
            if self.visible.get() == Some(visible) {
                return;
            }
            // SAFETY: Category 8 — FFI contract. A COM call on the live
            // controller, made on the UI thread that created it (both the
            // subclass procedure and `with_webview` run there).
            if unsafe { self.controller.SetIsVisible(visible) }.is_ok() {
                self.visible.set(Some(visible));
            }
        }
    }

    /// Runs on the UI thread (`with_webview`), which owns the window.
    pub(super) fn track(raw: isize, controller: ICoreWebView2Controller) {
        let hwnd = HWND(raw as *mut std::ffi::c_void);
        let tracked = Box::new(Tracked {
            controller,
            visible: Cell::new(None),
        });
        // SAFETY: Category 8 — FFI contract. `hwnd` is this webview's live
        // top-level window and we are on its thread.
        let (visible, minimized) =
            unsafe { (IsWindowVisible(hwnd).as_bool(), IsIconic(hwnd).as_bool()) };
        // wry starts the view visible even when the window starts hidden, as
        // every overlay in tauri.conf.json does.
        tracked.set(visible && !minimized);
        let data = Box::into_raw(tracked) as usize;
        // SAFETY: Category 8 — FFI contract. The box is reclaimed exactly
        // once: here if subclassing fails, otherwise on WM_NCDESTROY.
        unsafe {
            if !SetWindowSubclass(hwnd, Some(subclass_proc), SUBCLASS_ID, data).as_bool() {
                drop(Box::from_raw(data as *mut Tracked));
                tracing::warn!("webview visibility: subclassing the window failed");
            }
        }
    }

    unsafe extern "system" fn subclass_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _id: usize,
        data: usize,
    ) -> LRESULT {
        let signal = match msg {
            WM_SHOWWINDOW => Some(WindowSignal::Show(wparam.0 != 0)),
            WM_SIZE if wparam.0 == SIZE_MINIMIZED as usize => Some(WindowSignal::Minimized),
            WM_SIZE => Some(WindowSignal::Resized),
            WM_NCDESTROY => {
                let _ = RemoveWindowSubclass(hwnd, Some(subclass_proc), SUBCLASS_ID);
                let result = DefSubclassProc(hwnd, msg, wparam, lparam);
                drop(Box::from_raw(data as *mut Tracked));
                return result;
            }
            _ => None,
        };
        if let Some(signal) = signal {
            let tracked = &*(data as *const Tracked);
            let visible = IsWindowVisible(hwnd).as_bool();
            let minimized = IsIconic(hwnd).as_bool();
            if let Some(next) = view_visible_after(signal, visible, minimized) {
                tracked.set(next);
            }
        }
        DefSubclassProc(hwnd, msg, wparam, lparam)
    }
}

#[cfg(test)]
mod tests {
    use super::{view_visible_after, WindowSignal};

    #[test]
    fn showing_and_hiding_follow_the_window() {
        assert_eq!(
            view_visible_after(WindowSignal::Show(true), false, false),
            Some(true)
        );
        assert_eq!(
            view_visible_after(WindowSignal::Show(false), true, false),
            Some(false)
        );
    }

    #[test]
    fn a_minimised_window_sleeps_until_restored() {
        assert_eq!(
            view_visible_after(WindowSignal::Minimized, true, true),
            Some(false)
        );
        assert_eq!(
            view_visible_after(WindowSignal::Show(true), false, true),
            Some(false)
        );
        assert_eq!(
            view_visible_after(WindowSignal::Resized, true, false),
            Some(true)
        );
    }

    #[test]
    fn resizing_a_hidden_window_never_wakes_it() {
        assert_eq!(
            view_visible_after(WindowSignal::Resized, false, false),
            None
        );
    }
}
