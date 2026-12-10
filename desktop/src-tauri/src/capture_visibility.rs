//! Advanced mode: which of Clipy's own windows a recording may show.
//!
//! Clipy keeps its user-only windows out of every capture: the recording
//! dock and its hint, the camera toolbar and the clipboard picker are
//! `NSWindowSharingNone` on macOS and `WDA_EXCLUDEFROMCAPTURE` on Windows.
//! That is right for an ordinary recording, but when support asks someone
//! to show a problem with Clipy itself, the dock or the picker is exactly
//! what needs to be on screen. Settings → Advanced lets the user put them
//! back into recordings:
//!
//! - **Recording controls**: the dock (`stop-controls`), its hint
//!   (`recording-hint`) and the camera bubble's toolbar
//!   (`webcam-controls`).
//! - **Clipboard picker** (`clipboard`). Separate, because it lists past
//!   copies and those can be private.
//! - **Debug overlay** (`debug-overlay`, `debug_overlay.rs`): a panel of
//!   live capture, audio, upload and resource numbers that exists only to
//!   be recorded, so support can read what the recorder saw.
//!
//! All three need the master switch, so turning Advanced mode off puts every
//! window back the way it was without forgetting the choices under it.
//!
//! Windows that stay out of recordings whatever this says: the area-select
//! dimmer and the source highlight (they would dim or frame the recording
//! itself), the window picker, speaker notes, the dictation pill and the
//! paste and dictionary pop-ups (they show the user's own words).
//!
//! A change applies from the next recording: `set_advanced_settings` refuses
//! while a take is counting down, recording or paused. On macOS changing a
//! window's sharing type while ScreenCaptureKit composites it can drop it
//! from the rest of the take (see `show_webcam_window`), so the setting never
//! moves under a running capture.
//!
//! Takes recorded with any of these on say so in the sidecar
//! (`captureSource.clipyUiRecorded`), so whoever reads the recording knows
//! Clipy's own windows are in frame and not part of the user's screen.

use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};

/// The master switch.
pub const ENABLED_KEY: &str = "advanced_mode";
/// Show the recording controls in recordings.
pub const RECORD_CONTROLS_KEY: &str = "advanced_record_controls";
/// Show the clipboard picker in recordings.
pub const RECORD_CLIPBOARD_KEY: &str = "advanced_record_clipboard";
/// Show the debug overlay during, and in, recordings.
pub const DEBUG_OVERLAY_KEY: &str = "advanced_debug_overlay";
/// Sent to every window after a change, with the new `AdvancedSettings`.
pub const EVENT_CHANGED: &str = "advanced-settings-changed";

/// What Settings → Advanced holds. Everything is off until the user turns it
/// on: a recording must never show Clipy's windows because of an update.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdvancedSettings {
    pub enabled: bool,
    pub record_controls: bool,
    pub record_clipboard: bool,
    /// Missing from a page built before the overlay existed: reads as off.
    #[serde(default)]
    pub debug_overlay: bool,
}

/// One of the windows Advanced mode can put into a recording.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    /// The dock, its hint and the camera toolbar.
    Controls,
    /// The clipboard picker.
    Clipboard,
    /// The debug overlay.
    DebugOverlay,
}

impl Surface {
    /// The name the sidecar records.
    pub fn name(self) -> &'static str {
        match self {
            Surface::Controls => "recordingControls",
            Surface::Clipboard => "clipboardPicker",
            Surface::DebugOverlay => "debugOverlay",
        }
    }
}

impl AdvancedSettings {
    /// Whether a recording shows `surface`.
    pub fn records(self, surface: Surface) -> bool {
        self.enabled
            && match surface {
                Surface::Controls => self.record_controls,
                Surface::Clipboard => self.record_clipboard,
                Surface::DebugOverlay => self.debug_overlay,
            }
    }

    /// The windows a take recorded with these settings can show, for the
    /// sidecar. Empty for an ordinary take.
    pub fn recorded_surfaces(self) -> Vec<String> {
        [Surface::Controls, Surface::Clipboard, Surface::DebugOverlay]
            .into_iter()
            .filter(|surface| self.records(*surface))
            .map(|surface| surface.name().to_string())
            .collect()
    }
}

// Read from window code that runs on the main thread and from the capture
// path, so the saved values live in atomics rather than behind the store.
static ENABLED: AtomicBool = AtomicBool::new(false);
static RECORD_CONTROLS: AtomicBool = AtomicBool::new(false);
static RECORD_CLIPBOARD: AtomicBool = AtomicBool::new(false);
static DEBUG_OVERLAY: AtomicBool = AtomicBool::new(false);

/// The saved settings.
pub fn current() -> AdvancedSettings {
    AdvancedSettings {
        enabled: ENABLED.load(Ordering::Relaxed),
        record_controls: RECORD_CONTROLS.load(Ordering::Relaxed),
        record_clipboard: RECORD_CLIPBOARD.load(Ordering::Relaxed),
        debug_overlay: DEBUG_OVERLAY.load(Ordering::Relaxed),
    }
}

/// Whether recordings show `surface` right now.
pub fn records(surface: Surface) -> bool {
    current().records(surface)
}

fn remember(settings: AdvancedSettings) {
    ENABLED.store(settings.enabled, Ordering::Relaxed);
    RECORD_CONTROLS.store(settings.record_controls, Ordering::Relaxed);
    RECORD_CLIPBOARD.store(settings.record_clipboard, Ordering::Relaxed);
    DEBUG_OVERLAY.store(settings.debug_overlay, Ordering::Relaxed);
}

/// Reads the saved settings at launch, before any window is shown.
pub fn load<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
    use tauri_plugin_store::StoreExt;
    let Ok(store) = app.store(crate::commands::SETTINGS_STORE) else {
        return;
    };
    let flag = |key: &str| store.get(key).and_then(|v| v.as_bool()).unwrap_or(false);
    remember(AdvancedSettings {
        enabled: flag(ENABLED_KEY),
        record_controls: flag(RECORD_CONTROLS_KEY),
        record_clipboard: flag(RECORD_CLIPBOARD_KEY),
        debug_overlay: flag(DEBUG_OVERLAY_KEY),
    });
}

/// Whether a take is counting down, recording or paused.
fn take_under_way<R: tauri::Runtime>(app: &tauri::AppHandle<R>) -> bool {
    use crate::types::RecordingPhase;
    use tauri::Manager;
    app.try_state::<crate::recording::RecordingController>()
        .is_some_and(|rec| {
            matches!(
                rec.dto().phase,
                RecordingPhase::Countdown | RecordingPhase::Recording | RecordingPhase::Paused
            )
        })
}

#[tauri::command]
pub fn get_advanced_settings() -> AdvancedSettings {
    current()
}

/// Saves Settings → Advanced. Refused during a take, so a window never
/// changes whether it is recorded in the middle of one.
#[tauri::command]
pub fn set_advanced_settings(
    app: tauri::AppHandle,
    settings: AdvancedSettings,
) -> Result<AdvancedSettings, String> {
    use tauri::Emitter;
    use tauri_plugin_store::StoreExt;
    if settings == current() {
        return Ok(settings);
    }
    if take_under_way(&app) {
        return Err(crate::i18n::t("native.errors.advancedDuringRecording"));
    }
    let store = app
        .store(crate::commands::SETTINGS_STORE)
        .map_err(|e| e.to_string())?;
    store.set(ENABLED_KEY, serde_json::json!(settings.enabled));
    store.set(RECORD_CONTROLS_KEY, serde_json::json!(settings.record_controls));
    store.set(RECORD_CLIPBOARD_KEY, serde_json::json!(settings.record_clipboard));
    store.set(DEBUG_OVERLAY_KEY, serde_json::json!(settings.debug_overlay));
    store.save().map_err(|e| e.to_string())?;
    remember(settings);
    tracing::info!(
        enabled = settings.enabled,
        record_controls = settings.record_controls,
        record_clipboard = settings.record_clipboard,
        debug_overlay = settings.debug_overlay,
        "advanced mode settings changed"
    );
    reapply(&app);
    let _ = app.emit(EVENT_CHANGED, settings);
    Ok(settings)
}

/// The windows each surface covers, by label.
const WINDOWS: &[(&str, Surface)] = &[
    ("stop-controls", Surface::Controls),
    ("recording-hint", Surface::Controls),
    ("webcam-controls", Surface::Controls),
    ("clipboard", Surface::Clipboard),
    ("debug-overlay", Surface::DebugOverlay),
];

/// Applies the saved settings to the windows that already exist. Each of
/// them also applies it whenever it is shown, but a window made at launch
/// (the dock's hint on macOS) is otherwise set only once. Never during a
/// take: `set_advanced_settings`, the only caller, refuses one.
fn reapply<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
    use tauri::Manager;
    for (label, surface) in WINDOWS.iter().copied() {
        let Some(window) = app.get_webview_window(label) else {
            continue;
        };
        #[cfg(target_os = "macos")]
        {
            let _ = app.run_on_main_thread(move || {
                if let Ok(ns_window) = window.ns_window() {
                    // SAFETY: the live Tauri window owns this NSWindow, and
                    // this closure runs on the main thread.
                    unsafe { apply_sharing(ns_window, surface) };
                }
            });
        }
        #[cfg(target_os = "windows")]
        apply_affinity(&window, surface);
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        let _ = (window, surface);
    }
}

/// Sets a window's sharing type for `surface`: readable by
/// ScreenCaptureKit when recordings show it, `NSWindowSharingNone`
/// otherwise. Main thread only, like every `setSharingType:` call.
///
/// # Safety
/// `ns_window` must be a live NSWindow, and this must run on the main
/// thread.
#[cfg(target_os = "macos")]
pub(crate) unsafe fn apply_sharing(ns_window: *mut std::ffi::c_void, surface: Surface) {
    if records(surface) {
        crate::commands::set_window_sharing_readonly(ns_window);
    } else {
        crate::commands::set_window_sharing_none(ns_window);
    }
}

/// Windows counterpart of `apply_sharing`: `WDA_NONE` when recordings show
/// `surface`, otherwise the usual exclusion (which itself falls back to
/// `WDA_NONE` where exclusion would draw a black box).
#[cfg(target_os = "windows")]
pub(crate) fn apply_affinity<R: tauri::Runtime>(
    window: &tauri::WebviewWindow<R>,
    surface: Surface,
) {
    if records(surface) {
        crate::commands::include_window_in_capture(window);
    } else {
        crate::commands::exclude_window_from_capture(window);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_recorded_by_default() {
        let settings = AdvancedSettings::default();
        assert!(!settings.records(Surface::Controls));
        assert!(!settings.records(Surface::Clipboard));
        assert!(!settings.records(Surface::DebugOverlay));
        assert!(settings.recorded_surfaces().is_empty());
    }

    #[test]
    fn the_master_switch_gates_every_surface() {
        let off = AdvancedSettings {
            enabled: false,
            record_controls: true,
            record_clipboard: true,
            debug_overlay: true,
        };
        assert!(!off.records(Surface::Controls));
        assert!(!off.records(Surface::Clipboard));
        assert!(!off.records(Surface::DebugOverlay));
        assert!(off.recorded_surfaces().is_empty());
    }

    #[test]
    fn each_surface_follows_its_own_switch() {
        let controls_only = AdvancedSettings {
            enabled: true,
            record_controls: true,
            record_clipboard: false,
            debug_overlay: false,
        };
        assert!(controls_only.records(Surface::Controls));
        assert!(!controls_only.records(Surface::Clipboard));
        assert!(!controls_only.records(Surface::DebugOverlay));
        assert_eq!(controls_only.recorded_surfaces(), vec!["recordingControls"]);

        let both = AdvancedSettings {
            record_clipboard: true,
            ..controls_only
        };
        assert_eq!(
            both.recorded_surfaces(),
            vec!["recordingControls", "clipboardPicker"]
        );

        let all = AdvancedSettings {
            debug_overlay: true,
            ..both
        };
        assert_eq!(
            all.recorded_surfaces(),
            vec!["recordingControls", "clipboardPicker", "debugOverlay"]
        );
    }

    #[test]
    fn settings_round_trip_in_camel_case() {
        let settings = AdvancedSettings {
            enabled: true,
            record_controls: false,
            record_clipboard: true,
            debug_overlay: true,
        };
        let json = serde_json::to_value(settings).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "enabled": true,
                "recordControls": false,
                "recordClipboard": true,
                "debugOverlay": true
            })
        );
        assert_eq!(serde_json::from_value::<AdvancedSettings>(json).unwrap(), settings);
    }

    #[test]
    fn a_page_without_the_overlay_switch_leaves_it_off() {
        let older = serde_json::json!({
            "enabled": true,
            "recordControls": true,
            "recordClipboard": false
        });
        let settings = serde_json::from_value::<AdvancedSettings>(older).unwrap();
        assert!(!settings.debug_overlay);
    }
}
