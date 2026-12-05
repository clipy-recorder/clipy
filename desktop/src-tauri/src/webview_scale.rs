//! WebView2 renders at display DPI x the Windows "Text size" setting, while
//! Tauri sizes windows in DPI-only logical pixels. Above 100% text size every
//! CSS pixel is larger than a logical pixel, so every window is too small for
//! its content by that factor. Pinning the rasterization scale to the display
//! DPI keeps CSS pixels equal to logical pixels, as they are on macOS.
//!
//! On Linux the same hook keeps WebKitGTK windows at the size Tauri gives
//! them (see `allow_small_fixed_size`).

use tauri::{
    plugin::{Builder, TauriPlugin},
    Runtime,
};

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    let builder = Builder::new("webview-scale");
    #[cfg(target_os = "windows")]
    let builder = builder.on_webview_ready(|webview| {
        let scale = webview.window().scale_factor().unwrap_or(1.0);
        if let Err(err) =
            webview.with_webview(move |platform| pin_to_display_scale(platform, scale))
        {
            tracing::warn!("webview scale setup failed: {err}");
        }
    });
    #[cfg(target_os = "linux")]
    let builder = builder.on_webview_ready(|webview| {
        if let Err(err) = webview.with_webview(allow_small_fixed_size) {
            tracing::warn!("webview size setup failed: {err}");
        }
    });
    builder.build()
}

/// GTK 3 gives a window whose content asks for no size a natural size of
/// 200 x 200 (`NO_CONTENT_CHILD_NAT` in gtkwindow.c), and a window that is
/// not resizable is never smaller than its natural size, whatever it is
/// resized to. A WebKit view asks for no size, so every fixed-size overlay
/// came out at least 200 px wide and tall: the 64 px recording dock, the
/// camera pill and the hint each carried a transparent block that took the
/// clicks meant for the windows under it (opaque black without a compositing
/// manager, and recorded with the screen). A 1 x 1 request on the view makes
/// the natural size 1 x 1, so the size Tauri sets is the size the window
/// gets. Resizable windows are unaffected: a request is only a minimum.
#[cfg(target_os = "linux")]
fn allow_small_fixed_size(platform: tauri::webview::PlatformWebview) {
    use gtk::prelude::WidgetExt;
    // `with_webview` runs this on the GTK main thread.
    platform.inner().set_size_request(1, 1);
}

/// Also called when a window changes monitor DPI, since automatic scale
/// detection is turned off.
#[cfg(target_os = "windows")]
pub fn pin_to_display_scale(platform: tauri::webview::PlatformWebview, scale: f64) {
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Controller3;
    use windows_core::Interface;

    let Ok(controller) = platform.controller().cast::<ICoreWebView2Controller3>() else {
        return;
    };
    // SAFETY: COM calls on the live controller Tauri owns; `with_webview` runs
    // this on the thread that created it.
    unsafe {
        let _ = controller.SetShouldDetectMonitorScaleChanges(false);
        let _ = controller.SetRasterizationScale(scale);
    }
}
