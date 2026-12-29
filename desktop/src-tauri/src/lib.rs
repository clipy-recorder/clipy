#![recursion_limit = "256"]
// The local edition (no `cloud` feature) still compiles shared helpers whose
// only callers are official-app code paths.
#![allow(dead_code)]

// The `cloud` feature builds the official Clipy app (account, upload,
// updates). Its sources are not part of this repository.
#[cfg(feature = "cloud")]
compile_error!("The cloud feature is the official Clipy app and is not part of this repository. Build without it (the default).");

// The local edition replaces Clipy's servers with the `local` feature's
// crates (moment planner, settings, Windows transcription).
#[cfg(not(feature = "local"))]
compile_error!(
    "Enable the `local` feature: `cargo build --features local` builds Clipy Local."
);

mod act;
mod api_error;
mod app_menu;
// Local edition: small stand-ins in `edition_local/` that expose only what
// shared code names (no account, no plan, no upload).
#[path = "edition_local/auth.rs"]
mod auth;
mod commands;
mod config;
mod capture_health;
mod edition;
#[path = "edition_local/entitlement.rs"]
mod entitlement;
mod i18n;
mod keychain;
mod login_item;
mod notes_window;
mod clipboard_history;
// Saves the clipboard around a Talk paste and puts it back.
mod clipboard_swap;
// Every Talk take's text, kept locally for the Transcribe tab.
mod dictation_history;
// The Copy pop-up when a Talk take's paste may not have landed.
mod paste_fallback;
// "Added to your dictionary" with Undo, after Learn from my edits adds words.
mod learned_toast;
mod tips;
mod fresh_reset;
mod onboarding;
// The helper over System Settings while setup waits for a grant.
mod permission_guide;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod web_accessibility;
mod whats_new;
// The full Settings window, beside the popover's Settings sheet.
mod settings_window;
#[cfg(target_os = "macos")]
mod repeat_error;
mod screenshot;
#[cfg(target_os = "windows")]
mod screenshot_win;
#[cfg(target_os = "windows")]
mod windows_privacy;
mod native_webcam;
mod webcam_controls;
mod mic_echo;
mod mic_monitor;
mod avcc;
mod mp4_avcc_repair;
mod mp4_boxes;
mod shutdown;
mod startup_folder;
mod telemetry;
mod tray;
mod types;

// Phase 2 — capture, encoding, recording state machine.
// Encoding goes through `encoder` (ffmpeg-next + h264_videotoolbox on macOS,
// libx264 on Windows + AAC on both). The previous AVAssetWriter-based
// `av_writer.rs` was retired after the ffmpeg path proved out; see commits
// `9dc8c9c` and `7811b1b` for history.
//
// On Windows, capture uses the Windows Graphics Capture API (WGC) via
// `windows-capture`; system audio loopback runs through cpal's WASAPI
// backend. Mic capture is already cross-platform via cpal.
mod capture;
// X11 display and window discovery for Clipy Local on Linux (#727).
#[cfg(target_os = "linux")]
mod linux_x11;
// `.arec` files the Linux file manager hands over in argv (#727).
#[cfg(target_os = "linux")]
mod launch_args;
// Loopback HTTP for the library and viewer players: WebKitGTK cannot play
// `asset://` URLs (#727).
#[cfg(target_os = "linux")]
mod local_media;
// Windows only (the tests run everywhere): when hiding an overlay from
// capture would draw it as a black box instead.
#[cfg(any(target_os = "windows", test))]
mod capture_exclusion;
mod capture_visibility;
mod debug_overlay;
mod denoise;
mod encoder;
mod encoder_guard;
mod encoder_health;
mod h264_bitstream;
mod recording;
mod recording_health;
mod recording_intent;
mod recording_controls;
mod annotation;
mod camera_effects;
#[cfg(target_os = "macos")]
mod camera_preview_ws;
mod recorder_actions;
// Start, stop and discard sounds for talk and dictation takes.
mod sound_cue;
mod window_picker;
mod thumbnails;
#[cfg(target_os = "windows")]
mod thumbnails_win;
mod problem_report;
mod webview_ended;
mod webview_scale;
mod webview_visibility;
mod window_refused;

// Phase 3 — streaming upload + share link
#[path = "edition_local/upload.rs"]
mod upload;
mod recording_files;
// Where recordings are saved (Settings, Video & audio, Save recordings to).
mod recordings_location;
mod local;
// Meeting notes: the call's two tracks, who said what, and notes from the
// user's own model provider.
mod meetings;

// Phase 5 polish — cursor + click track sidecar (for click
// auto-zoom). `cursor_track` does the live capture, `zoom_segments`
// turns the captured clicks into JSON the editor/export pipeline can
// render.
mod cursor_track;
mod zoom_segments;
// Flare outside a recording: hold Control+Shift, or "Show Pointer" in the
// tray menu, to point at something on a shared screen.
mod pointer;
// Talk to your agent: hold a key, talk and point, let go, and the words and
// the Local AREC path are pasted where you were typing.
mod talk;
// Setup's hands-on lesson: a real take that ends in the setup window.
mod talk_practice;
// Esc belongs to Clipy while a Talk take or the window picker is listening
// for it, so the app in front never sees it.
mod esc_swallow;
// Dictation for the Dictate key: the microphone only, no recording.
mod dictation;
// Do mode: one tap, then one spoken task after the other.
mod do_mode;
// Dictation streamed to Clipy cloud while the key is held (Mac, Windows,
// Linux).
mod cloud_stream;
mod ogg_opus;

// Settings → Transcription: Apple Speech or a downloaded open-source model.
mod transcription_models;
// Where speech models download from (Clipy's CDN first) and which ones
// Settings lists, read from Clipy at launch.
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
mod model_catalog;
// Keeps that model loaded for someone who dictates, and loads it again
// after launch and wake.
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
mod model_keep_warm;
// Per-version changes to stored settings, applied once at launch.
mod settings_migrations;
// Which model is the default (by hardware on the Mac, by language on
// Windows and Linux) and which others Settings lists; pure, std only.
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
mod transcription_choice;
// When the default model downloads by itself (macOS only; Windows uses its
// install and remove rules); pure, std only.
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
mod model_auto_download;
// When the downloaded model takes over from Clipy cloud: loaded, warmed up
// and fast enough on this computer; pure, std only.
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
#[allow(dead_code)]
mod model_readiness;
// Parakeet on the Neural Engine (FluidAudio), the recommended model: a dylib
// opened at runtime on macOS 14+ when the build includes it.
#[cfg(target_os = "macos")]
mod parakeet_ane;
// The folders Remove model may delete inside FluidAudio's shared models
// folder; pure, std only.
#[cfg(target_os = "macos")]
mod fluidaudio_paths;
// Settings → Transcription → Dictionary: words local transcripts spell right.
mod transcription_dictionary;
// Local transcript cleanup: model noise always, filler words when turned on.
mod transcript_cleanup;
// Dictation styles (Default, Formal, Casual...): the finished words
// rewritten in a tone through Clipy before the paste.
mod dictation_style;
// Settings → Transcription → Dictation language: what Clipy cloud listens for.
mod dictation_language;
// Talk to your agent: pause music while a take runs (opt in, macOS).
mod media_pause;

// Agent bridge — local AI agents (Claude Code via @clipy/cli) trigger real
// recordings through a Unix-socket control surface. See agent_bridge.rs for
// the security model (UDS + token + consent dialog + max-duration rail).
// Both editions: Clipy Local's agent takes are Local takes.
mod agent_bridge;

use tauri::{Emitter, Listener, Manager, WindowEvent};
use tauri_plugin_deep_link::DeepLinkExt;
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};
use tauri_plugin_store::StoreExt;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt, EnvFilter};

/// The record hotkey: start the source picker when idle, stop a running take.
/// Shared by the global-shortcut plugin and, on Wayland, the GlobalShortcuts
/// portal (`spawn_wayland_portal_hotkey`).
fn toggle_recording_from_hotkey(app: tauri::AppHandle) {
    tauri::async_runtime::spawn(async move {
        let rec = app.state::<recording::RecordingController>();
        let phase = rec.dto().phase;
        match phase {
            crate::types::RecordingPhase::Idle => {
                if !edition::can_start_recording(&app) {
                    tray::show_main(&app);
                    return;
                }
                tray::request_source_picker(&app).await;
            }
            crate::types::RecordingPhase::Recording | crate::types::RecordingPhase::Paused => {
                if let Err(err) = rec.stop(&app).await {
                    tracing::warn!("hotkey stop failed: {err:#}");
                }
            }
            // Other phases (countdown / stopping / uploading) — ignore
            // the toggle; user shouldn't be able to interrupt those
            // mid-flight via a global hotkey.
            _ => {}
        }
    });
}

/// On Wayland the global-shortcut plugin (X11 key grabs) sees only XWayland
/// windows, so the record hotkey is bound through the desktop's
/// GlobalShortcuts portal instead, where there is one (GNOME 48+, KDE).
/// Elsewhere the tray menu's record entry is the way in. The portal may ask
/// the user to confirm, and the user may pick another key in the desktop's
/// settings; either way presses arrive here. Runs on its own thread for the
/// app's lifetime, holding the binding, and binds again with the new key when
/// Settings changes the hotkey (`rebind_wayland_portal_hotkey`).
#[cfg(target_os = "linux")]
fn spawn_wayland_portal_hotkey(app: tauri::AppHandle, accelerator: String) {
    use crate::capture::linux_global_shortcuts::{
        global_shortcuts_available, PortalShortcut, ShortcutEvent,
    };
    use std::sync::mpsc::RecvTimeoutError;
    if crate::capture::linux::backend() != crate::capture::linux::Backend::Wayland {
        return;
    }
    let (rebind_tx, rebind_rx) = std::sync::mpsc::channel::<String>();
    *WAYLAND_PORTAL_REBIND
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(rebind_tx);
    let spawned = std::thread::Builder::new()
        .name("clipy-portal-hotkey".into())
        .spawn(move || {
            if !global_shortcuts_available() {
                tracing::info!("no GlobalShortcuts portal: record from the tray menu");
                return;
            }
            let mut accelerator = accelerator;
            loop {
                // What the desktop's shortcut dialog and settings show for it.
                let description = crate::i18n::t("shortcuts.toggleRecordingLinux");
                let bound = PortalShortcut::bind("toggle-recording", &description, &accelerator);
                // Until the binding ends or Settings picks another key.
                let next = match bound {
                    Ok((binding, events)) => loop {
                        match events.recv_timeout(std::time::Duration::from_millis(250)) {
                            Ok(ShortcutEvent::Activated) => {
                                toggle_recording_from_hotkey(app.clone())
                            }
                            Ok(ShortcutEvent::Deactivated) | Err(RecvTimeoutError::Timeout) => {}
                            Err(RecvTimeoutError::Disconnected) => {
                                tracing::warn!("portal hotkey session ended");
                                drop(binding);
                                break rebind_rx.recv().ok();
                            }
                        }
                        let newest = rebind_rx.try_iter().last();
                        if newest.as_ref().is_some_and(|key| *key != accelerator) {
                            // Close this session before opening the next.
                            drop(binding);
                            break newest;
                        }
                    },
                    Err(err) => {
                        tracing::warn!("portal hotkey not bound: {err}");
                        rebind_rx.recv().ok()
                    }
                };
                match next {
                    Some(key) => accelerator = key,
                    None => return,
                }
            }
        });
    if let Err(err) = spawned {
        tracing::warn!("portal hotkey thread: {err}");
    }
}

/// Where Settings sends a new record hotkey for the Wayland portal binding;
/// `None` off Wayland.
#[cfg(target_os = "linux")]
static WAYLAND_PORTAL_REBIND: std::sync::Mutex<Option<std::sync::mpsc::Sender<String>>> =
    std::sync::Mutex::new(None);

/// Binds the Wayland portal hotkey again with `accelerator`, after Settings
/// changed it. The desktop may keep a key the user chose in its own settings;
/// the new key is only its suggestion, as at the first bind.
#[cfg(target_os = "linux")]
pub(crate) fn rebind_wayland_portal_hotkey(accelerator: &str) {
    if let Some(tx) = WAYLAND_PORTAL_REBIND
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
    {
        let _ = tx.send(accelerator.to_owned());
    }
}

/// Describe a missing native operation in the error returned to the webview.
fn unsupported_on_this_platform(operation: &str) -> String {
    let platform = if cfg!(target_os = "linux") {
        "Linux"
    } else {
        std::env::consts::OS
    };
    format!("{operation} is not supported on {platform} yet.")
}

/// The desktop session for the Linux setup step: "x11", "wayland" or
/// "unknown". Wayland changes what setup says (the desktop asks to share the
/// screen on every take), not what it requires.
#[tauri::command]
fn get_desktop_session() -> &'static str {
    #[cfg(target_os = "linux")]
    {
        desktop_session_kind(&linux_x11::session_type())
    }
    #[cfg(not(target_os = "linux"))]
    {
        "unknown"
    }
}

/// `XDG_SESSION_TYPE` as setup names it; "tty", "mir" and unset are unknown.
#[cfg(any(target_os = "linux", test))]
fn desktop_session_kind(session_type: &str) -> &'static str {
    match session_type {
        "x11" => "x11",
        "wayland" => "wayland",
        _ => "unknown",
    }
}

/// Whether this Linux build must register `clipy-local://` itself. A deb or
/// rpm install declares the scheme in its packaged `.desktop` entry, so
/// writing a second handler into `~/.local/share/applications` on every launch
/// would only add a duplicate. An AppImage, or a binary run from a build
/// folder, has no installed entry, and registering at runtime is the only way
/// its links open.
#[cfg(any(target_os = "linux", test))]
fn linux_registers_scheme_at_runtime(appimage: bool, executable: &std::path::Path) -> bool {
    appimage || !(executable.starts_with("/usr/") || executable.starts_with("/opt/"))
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tracing_subscriber::registry()
        .with(EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .with(tracing_subscriber::fmt::layer())
        .with(problem_report::Recent)
        .init();

    let context = tauri::generate_context!();
    // Tauri would panic on this while building the first window.
    #[cfg(target_os = "windows")]
    if startup_folder::stop_if_refused(&context.config().identifier) {
        return;
    }

    // Loaded before the builder so plain, dependency-free state can be
    // managed up front (see the `.manage()` calls below).
    let cfg = config::Config::load();

    let builder = tauri::Builder::default()
        // Managed on the builder, not in `.setup()`: Tauri creates the
        // config windows BEFORE running the setup hook, so on Windows the
        // webview can invoke a command (e.g. `get_last_share_link` on mount)
        // while setup is still running. A command whose state was only
        // managed in setup then rejects with "state not managed for field
        // `rec`". None of these need the app handle.
        .manage(recording::RecordingController::new(cfg.api_base.clone()))
        .manage(local::LocalState::default())
        .manage(entitlement::EntitlementState::default())
        .manage(cfg)
        // Single-instance must come first so a second launch (e.g. via the
        // OS handing us a clipy:// URL) is forwarded to the running process
        // instead of starting a duplicate that holds an empty pending map.
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            tracing::info!("second instance args: {:?}", args);
            // Linux: a file opened from the file manager while Clipy runs
            // arrives here too (`Exec=clipy-local %U`). Open its viewer
            // instead of the popover.
            #[cfg(target_os = "linux")]
            if launch_args::open_recordings(
                app,
                args.get(1..).unwrap_or_default(),
                std::path::Path::new(&_cwd),
            ) {
                return;
            }
            // On Windows/Linux a clipy:// URL arrives as an argv entry. The
            // single-instance "deep-link" feature already hands those args to
            // the deep-link plugin, which fires the `on_open_url` handler
            // registered in setup. Dispatching them here as well ran every
            // callback twice: two concurrent sign-in exchanges racing for one
            // PKCE state and two viewer opens for a
            // clipy://local link. So this callback only surfaces the window.
            tray::show_main(app);
        }))
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_store::Builder::default().build())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_notification::init());
    builder
        .plugin(tauri_plugin_process::init())
        .plugin(webview_ended::init())
        .plugin(webview_scale::init())
        .plugin(webview_visibility::init())
        .plugin(window_refused::init())
        .on_window_event(|window, event| {
            #[cfg(target_os = "windows")]
            if let WindowEvent::ScaleFactorChanged { scale_factor, .. } = event {
                if let Some(webview) = window.app_handle().get_webview_window(window.label()) {
                    let scale = *scale_factor;
                    let _ = webview.with_webview(move |platform| {
                        webview_scale::pin_to_display_scale(platform, scale)
                    });
                }
            }
            if window.label() == "stop-controls" && matches!(event, WindowEvent::Moved(_)) {
                if let Some(hint) = window.app_handle().get_webview_window("recording-hint") {
                    let _ = hint.hide();
                }
            }
            if window.label() == "webcam" {
                if matches!(event, WindowEvent::Moved(_) | WindowEvent::Resized(_)) {
                    commands::remember_webcam_window_frame(window);
                    if let Err(err) =
                        commands::sync_webcam_controls_to_bubble(window.app_handle())
                    {
                        tracing::warn!("webcam controls position sync failed: {err}");
                    }
                }
                return;
            }

            if window.label() != "main" {
                return;
            }
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                // Dismiss, not a bare hide: a bare hide leaves the picker
                // session (source highlight, camera preview) running behind
                // the hidden popover.
                tray::dismiss_main(window.app_handle());
            }
        })
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    let pressed = event.state() == ShortcutState::Pressed;
                    if talk::combo::on_shortcut(shortcut, pressed) || !pressed {
                        return;
                    }
                    if recorder_actions::handle(app, shortcut) { return; }
                    toggle_recording_from_hotkey(app.clone());
                })
                .build(),
        )
        .invoke_handler(tauri::generate_handler![
            commands::ping,
            get_desktop_session,
            #[cfg(target_os = "linux")]
            local_media::local_media_url,
            edition::get_edition,
            edition::set_guest_mode,
            edition::get_distribution,
            annotation::get_annotation_color,
            annotation::set_annotation_color,
            annotation::clear_annotations,
            annotation::get_annotation_width,
            annotation::set_annotation_width,
            camera_effects::get_camera_effects,
            camera_effects::set_camera_effects,
            camera_effects::import_camera_background,
            #[cfg(any(target_os = "windows", target_os = "linux"))]
            camera_effects::read_camera_background,
            recorder_actions::get_recorder_shortcuts,
            recorder_actions::set_recorder_shortcut,
            recorder_actions::reset_shortcuts,
            recorder_actions::show_screenshot_panel,
            notes_window::show_notes_window,
            clipboard_history::get_clipboard_history,
            clipboard_history::paste_clipboard_entry,
            clipboard_history::clipboard_image_thumbnail,
            clipboard_history::clipboard_image,
            clipboard_history::copy_clipboard_entry,
            clipboard_history::set_clipboard_entry_favorite,
            clipboard_history::edit_clipboard_entry,
            clipboard_history::delete_clipboard_entry,
            clipboard_history::clear_clipboard_history,
            clipboard_history::open_clipboard_history,
            clipboard_history::hide_clipboard_history,
            clipboard_history::get_clipboard_history_enabled,
            talk::get_talk_settings,
            talk::set_talk_settings,
            act::get_act_settings,
            act::set_act_settings,
            act::agree_act,
            act::install_act_driver,
            act::control_model::download_act_control_model,
            act::control_model::cancel_act_control_model_download,
            act::control_model::remove_act_control_model,
            act::act_ui_state,
            act::act_marks_state,
            act::act_card_height,
            act::act_answer,
            act::act_continue,
            act::act_stop,
            act::act_dismiss,
            act::act_open_run,
            act::act_close_box,
            act::act_run_typed,
            act::act_open_settings,
            act::guide::act_guide_offer,
            act::guide::act_guide_recording,
            act::guide::act_start_guide,
            act::guide::act_back,
            act::teach::act_teach,
            act::teach::act_forget,
            act::saved::act_task_form,
            act::saved::act_task_close,
            act::saved::act_task_name,
            act::saved::act_task_save,
            act::saved::act_task_fill,
            act::saved::get_saved_tasks,
            act::saved::run_saved_task,
            act::saved::rename_saved_task,
            act::saved::delete_saved_task,
            act::saved::act_finish_with_ai,
            talk::capture_talk_key,
            talk::cancel_talk_key_capture,
            dictation::dictation_pill_state,
            dictation_history::get_dictation_history,
            dictation_history::copy_dictation,
            dictation_history::delete_dictation,
            dictation_history::clear_dictation_history,
            #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
            paste_fallback::get_paste_fallback,
            #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
            paste_fallback::copy_paste_fallback,
            #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
            paste_fallback::close_paste_fallback,
            #[cfg(target_os = "macos")]
            learned_toast::get_learned_toast,
            #[cfg(target_os = "macos")]
            learned_toast::undo_learned_words,
            #[cfg(target_os = "macos")]
            learned_toast::close_learned_toast,
            tips::get_tip,
            tips::dismiss_tip,
            tips::tip_action,
            tips::set_tip_height,
            tips::get_tips_settings,
            tips::set_tips_enabled,
            tips::reset_tips,
            tips::preview_tip,
            fresh_reset::get_fresh_reset_info,
            fresh_reset::reset_to_fresh_install,
            meetings::get_meeting_settings,
            meetings::set_meeting_settings,
            meetings::get_meeting,
            meetings::rename_meeting_speaker,
            meetings::set_meeting_action_done,
            meetings::redo_meeting,
            meetings::meeting_markdown,
            meetings::get_meeting_offer,
            meetings::answer_meeting_offer,
            transcription_models::get_transcription_settings,
            transcription_models::set_transcription_engine,
            transcription_models::download_transcription_model,
            transcription_models::cancel_transcription_model_download,
            transcription_models::remove_transcription_model,
            transcription_models::delete_transcription_model,
            transcription_models::get_model_auto_download,
            transcription_models::start_model_auto_download,
            transcription_models::decline_model_auto_download,
            transcription_models::dismiss_model_auto_download_notice,
            transcription_dictionary::get_transcription_dictionary,
            transcription_dictionary::set_transcription_dictionary,
            transcription_dictionary::set_transcription_screen_names,
            transcription_dictionary::set_transcription_dictionary_learning,
            transcription_dictionary::accept_transcription_suggestion,
            transcription_dictionary::dismiss_transcription_suggestion,
            transcript_cleanup::get_transcript_cleanup,
            transcript_cleanup::set_transcript_cleanup,
            dictation_style::get_dictation_style,
            dictation_style::set_dictation_style,
            dictation_language::get_dictation_languages,
            dictation_language::set_dictation_languages,
            clipboard_history::get_clipboard_key_clash,
            clipboard_history::set_clipboard_history_enabled,
            notes_window::hide_notes_window,
            notes_window::toggle_notes_window,
            notes_window::notes_window_visible,
            onboarding::show_onboarding_window,
            onboarding::finish_onboarding,
            onboarding::offer_onboarding_window,
            onboarding::relaunch_into_setup,
            onboarding::open_tray_settings,
            talk_practice::set_talk_practice,
            permission_guide::open_permission_guide,
            permission_guide::get_permission_guide,
            permission_guide::close_permission_guide,
            permission_guide::drag_app_to_settings,
            whats_new::get_whats_new_state,
            whats_new::acknowledge_whats_new,
            whats_new::snooze_whats_new,
            whats_new::mark_feature_tried,
            whats_new::show_whats_new_window,
            whats_new::show_recorder_from_whats_new,
            settings_window::show_settings_window,
            problem_report::problem_report_facts,
            screenshot::capture_screenshot,
            screenshot::reveal_screenshot,
            screenshot::screenshot_editor_pending,
            screenshot::screenshot_editor_source,
            screenshot::finish_screenshot,
            screenshot::stage_screenshot_scene,
            screenshot::discard_screenshot,
            screenshot::close_screenshot_editor,
            screenshot::update_screenshot_editor,
            window_picker::pick_window_interactively,
            window_picker::get_window_picker_snapshot,
            window_picker::complete_window_picker,
            window_picker::cancel_window_picker,
            i18n::set_ui_locale,
            i18n::get_account_locale,
            i18n::save_account_locale,
            commands::toggle_recording_webcam,
            commands::get_recording_webcam_visible,
            commands::set_cursor_trail_enabled,
            commands::get_cursor_trail_enabled,
            commands::get_cursor_trail_available,
            commands::update_show_recording_controls,
            capture_visibility::get_advanced_settings,
            capture_visibility::set_advanced_settings,
            commands::list_capture_sources,
            commands::get_source_thumbnail,
            commands::list_audio_input_devices,
            commands::check_microphone_input,
            commands::start_mic_monitor,
            commands::stop_mic_monitor,
            commands::start_recording,
            local::local_setup,
            local::list_local_recordings,
            local::retry_local_recording,
            local::open_local_recording,
            local::open_local_recordings_folder,
            recordings_location::get_recordings_location,
            recordings_location::set_recordings_location,
            recordings_location::open_recordings_location,
            local::viewer::read_local_recording,
            local::viewer::show_local_viewer,
            local::viewer::reveal_local_recording_file,
            local::library::list_local_library,
            local::library::search_local_library,
            local::library::show_local_library,
            local::library::save_local_recording_video,
            local::library::export_local_recording_zip,
            local::delete_local_recording,
            local::set_local_recording_kept,
            local::rename_local_recording,
            local::get_local_retention_days,
            local::set_local_retention_days,
            local::settings::get_local_settings,
            local::settings::save_local_settings,
            local::settings::local_model_status,
            local::settings::download_local_model,
            local::settings::cancel_local_model_download,
            local::settings::remove_local_model,
            commands::stop_recording,
            commands::pause_recording,
            commands::resume_recording,
            commands::set_mic_muted,
            commands::cancel_recording,
            commands::get_recording_state,
            commands::save_webcam_sidecar,
            commands::check_desktop_permissions,
            commands::request_desktop_permission,
            commands::open_privacy_settings,
            commands::relaunch_app,
            commands::request_camera_permission,
            commands::list_webcam_devices,
            commands::show_webcam_bubble,
            commands::get_webcam_bubble_state,
            commands::camera_preview_url,
            commands::hide_webcam_bubble,
            commands::set_webcam_layout,
            commands::update_webcam_appearance,
            commands::set_recording_controls_layout,
            recording_controls::set_recording_controls_size,
            recording_controls::set_recording_controls_hint,
            recording_controls::get_recording_controls_hint,
            recording_controls::set_recording_hint_bounds,
            commands::set_popover_height,
            commands::show_source_highlight,
            commands::hide_source_highlight,
            commands::pick_window_at_click,
            commands::show_area_select,
            commands::cursor_position,
            commands::hide_area_select,
            commands::complete_area_select,
            commands::cancel_area_select,
            commands::report_webview_error,
            commands::get_app_settings,
            commands::mac_app_records_screen,
            login_item::get_login_item_status,
            login_item::set_launch_at_login,
            commands::get_recording_settings,
            commands::update_recording_settings,
            commands::update_hotkey,
            commands::update_show_in_dock,
            commands::update_open_local_arec,
            commands::update_camera_look,
            commands::update_persist_webcam_position,
            commands::probe_screen_capture,
            #[cfg(debug_assertions)]
            commands::handle_deep_link_url,
        ])
        .setup(|app| {
            edition::init_deep_link_scheme(&app.config().identifier);
            // Before anything reads the settings.
            settings_migrations::run(app.handle());
            // Before any take can open a video encoder.
            encoder_guard::init(app.handle());
            let cfg = app.state::<config::Config>().inner().clone();
            let pending_path = app
                .path()
                .app_config_dir()
                .ok()
                .map(|d| d.join("pending-auth.json"));
            let session_path = app
                .path()
                .app_data_dir()
                .ok()
                .map(|d| d.join("session.json"));
            app.manage(auth::AuthState::new(
                cfg.api_base.clone(),
                pending_path,
                session_path,
            ));
            // Windows draws an undecorated window's native shadow as a hard
            // 1px frame with its own (aliased) corner clip, around the
            // rounded card the popover and share window already draw in
            // CSS. The card reads as pixelated next to it (feedback on
            // 1.1.85). macOS keeps the native shadow, which follows the
            // window's alpha mask. Same rule as the notes and clipboard
            // windows; the config keeps `shadow: true` for macOS.
            #[cfg(target_os = "windows")]
            for label in ["main", "share"] {
                if let Some(window) = app.get_webview_window(label) {
                    if let Err(error) = window.set_shadow(false) {
                        tracing::warn!("could not turn off the {label} window shadow: {error}");
                    }
                }
            }
            // The camera hover pill is shown and hidden from the native
            // pointer position, not from webview hover events.
            webcam_controls::ensure_running(app.handle());
            // RecordingController and LocalState are managed on the builder.
            // Recover interrupted agent notes before the launch-time Local
            // recording sweep marks interrupted processing as failed.
            // A save location the user chose is outside the bundled asset
            // scope; allow it (and earlier ones) for the webview.
            recordings_location::allow_in_asset_scope(app.handle());
            agent_bridge::recover_local_mark_journals_on_launch(app.handle());
            // Agent bridge (UDS control surface for @clipy/cli). Spawned
            // after RecordingController + AuthState are managed — the
            // bridge resolves both from the app handle per request.
            if let Err(error) = camera_effects::init(app.handle()) { tracing::warn!("Camera settings unavailable: {error}"); }
            commands::sync_camera_look(app.handle());
            // The Windows webcam bubble loads its segmentation runtime from resources.
            #[cfg(target_os = "windows")]
            if let Err(error) = app
                .path()
                .resource_dir()
                .map_err(|e| e.to_string())
                .and_then(|dir| {
                    app.asset_protocol_scope()
                        .allow_directory(dir.join("segmentation"), false)
                        .map_err(|e| e.to_string())
                })
            {
                tracing::warn!("camera segmentation assets unavailable: {error}");
            }
            // Warm the standing share-scope preference from the settings
            // store. A recording started before the panel is ever opened
            // (the agent bridge) would otherwise publish a library whose
            // owner set "only me".
            if let Err(error) = commands::warm_default_sharing(app.handle()) {
                tracing::warn!("could not read the saved share scope: {error}");
            }
            agent_bridge::spawn(app.handle().clone());
            // The default transcription model downloads by itself once,
            // in the background. Official app on macOS and Windows.
            transcription_models::spawn_auto_download(app.handle().clone());
            // Clipy Local on Windows: its own chosen model downloads by
            // itself too, so the first recording gets a transcript.
            local::settings::spawn_model_setup(app.handle().clone());
            // Offers to record when a call starts (meeting notes on).
            meetings::start_detection(app.handle());

            // Before the tray: its first menu is built in the saved language.
            i18n::load_persisted(app.handle());
            tray::init(app.handle())?;
            // After the tray: its menu handler dispatches the app menu's
            // items too. A failure keeps Tauri's default menu.
            #[cfg(target_os = "macos")]
            if let Err(err) = app_menu::install(app.handle()) {
                tracing::warn!("app menu setup failed: {err:#}");
            }
            // Before any window that Settings → Advanced can put into a
            // recording sets its capture sharing.
            capture_visibility::load(app.handle());
            recording_controls::init(app.handle())?;
            window_picker::init(app.handle());
            commands::load_webcam_window_frames(app.handle());
            init_recording_controls_overlay(app.handle().clone());
            init_main_window_recording_visibility(app.handle().clone());
            if let Err(err) =
                commands::set_recording_controls_layout_for_rect(app.handle(), None, None)
            {
                tracing::warn!("recording controls default layout failed: {err:#}");
            }

            // Load persisted settings (non-fatal if the store can't be opened)
            if let Err(err) = login_item::initialize(app.handle()) {
                tracing::warn!("launch at login setup failed: {err}");
            }

            #[cfg(target_os = "macos")]
            shutdown::install_quit_guard(app.handle());

            let (show_in_dock, saved_hotkey) = match app.store(commands::SETTINGS_STORE) {
                Ok(store) => {
                    let sid = store
                        .get("show_in_dock")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(true);
                    let hk = commands::current_hotkey_after_default_migration(app.handle());
                    (sid, hk)
                }
                Err(e) => {
                    tracing::warn!("could not open settings store: {e:#}");
                    (true, commands::DEFAULT_HOTKEY.to_string())
                }
            };

            // Apply Dock visibility: Regular shows the icon (default),
            // Accessory hides it for menu-bar-only users. macOS-only.
            #[cfg(target_os = "macos")]
            app.set_activation_policy(if show_in_dock {
                tauri::ActivationPolicy::Regular
            } else {
                tauri::ActivationPolicy::Accessory
            });
            #[cfg(not(target_os = "macos"))]
            let _ = show_in_dock;

            let toggle_shortcut = commands::parse_hotkey(&saved_hotkey).unwrap_or_else(|| {
                // Platform-default modifier: Cmd on Mac, Ctrl on Windows
                // (matches commands::DEFAULT_HOTKEY).
                #[cfg(target_os = "macos")]
                let mods = Modifiers::META | Modifiers::ALT;
                #[cfg(not(target_os = "macos"))]
                let mods = Modifiers::CONTROL | Modifiers::ALT;
                Shortcut::new(Some(mods), Code::KeyR)
            });
            if let Err(err) = app.global_shortcut().register(toggle_shortcut) {
                tracing::warn!("failed to register global hotkey (may be in use): {err:#}");
            }
            #[cfg(target_os = "linux")]
            spawn_wayland_portal_hotkey(app.handle().clone(), saved_hotkey.clone());

            clipboard_history::init(app.handle());
            dictation_history::init(app.handle());
            // For someone who dictates (read from the history just loaded):
            // keeps the model loaded and loads it a few seconds after launch
            // and after wake (VoiceInk's pattern).
            #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
            model_keep_warm::spawn(app.handle().clone());
            whats_new::init(app.handle());
            pointer::init(app.handle());
            talk::init(app.handle());
            act::init(app.handle());
            transcription_dictionary::init(app.handle());
            transcript_cleanup::init(app.handle());
            dictation_style::init(app.handle());
            dictation_language::init(app.handle());
            recorder_actions::init(app.handle(), &saved_hotkey);

            // Register clipy:// with the OS at runtime.
            // On macOS production: the scheme is also in Info.plist, but
            // calling register() here makes it work in `tauri dev` without
            // a full install (LaunchServices doesn't auto-scan the temp bundle).
            // On Windows / Linux: this is the only registration mechanism.
            // Non-fatal — log and continue if registration fails.
            #[cfg(target_os = "linux")]
            let register_scheme = linux_registers_scheme_at_runtime(
                app.env().appimage.is_some(),
                &std::env::current_exe().unwrap_or_default(),
            );
            // macOS reads the scheme from the app bundle and has no call to
            // register one: trying only logged a warning at every launch.
            #[cfg(not(target_os = "linux"))]
            let register_scheme = cfg!(not(target_os = "macos"));
            if register_scheme {
                if let Err(e) = app.deep_link().register(edition::deep_link_scheme()) {
                    tracing::warn!("deep link registration failed (non-fatal): {e:#}");
                }
            }

            let handle = app.handle().clone();
            app.deep_link().on_open_url(move |event| {
                for url in event.urls() {
                    let handle = handle.clone();
                    tauri::async_runtime::spawn(async move {
                        if let Err(err) = edition::dispatch_deep_link(&handle, &url).await {
                            if auth::is_offline_error(&err) {
                                // The browser half of sign-in succeeded but
                                // this machine could not reach Clipy for the
                                // exchange. The user can retry; not a bug.
                                tracing::warn!("deep link handler failed (network): {:#}", err);
                            } else {
                                tracing::error!("deep link handler failed: {:#}", err);
                            }
                        }
                    });
                }
            });

            // Linux: the deep-link plugin reads a first launch's argv while
            // it initialises, before the handler above exists, so a
            // `clipy-local://` link that started Clipy would be dropped. It
            // keeps the link as the "current" one; dispatch it now. A
            // double-clicked `.arec` that started Clipy is in argv as well.
            #[cfg(target_os = "linux")]
            {
                if let Ok(Some(urls)) = app.deep_link().get_current() {
                    for url in urls {
                        let handle = app.handle().clone();
                        tauri::async_runtime::spawn(async move {
                            if let Err(err) = edition::dispatch_deep_link(&handle, &url).await {
                                tracing::error!("launch deep link failed: {err:#}");
                            }
                        });
                    }
                }
                let args: Vec<String> = std::env::args().skip(1).collect();
                let cwd = std::env::current_dir().unwrap_or_default();
                launch_args::open_recordings(app.handle(), &args, &cwd);
            }

            // Menu-bar app: main window is hidden on first launch. Show it
            // via the tray "Open Clipy" item (or left-click the tray icon).
            // In dev, show it after the event loop starts so E2E tests don't
            // have to find the tray icon first.
            // Dev builds skip the launch-time setup gate;
            // CLIPY_DESKTOP_ONBOARDING=1 opens it.
            #[cfg(debug_assertions)]
            let debug_setup =
                std::env::var("CLIPY_DESKTOP_ONBOARDING").ok().as_deref() == Some("1");
            #[cfg(debug_assertions)]
            if !debug_setup {
                let handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                    if handle.get_webview_window("main").is_some() {
                        tray::show_main(&handle);
                        tracing::info!("debug main window shown");
                    } else {
                        tracing::warn!("debug main window missing");
                    }
                });
            }
            // Like release, setup replaces the popover rather than sitting
            // under it.
            #[cfg(debug_assertions)]
            if debug_setup {
                let handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    if let Err(err) = onboarding::show_onboarding_window(handle).await {
                        tracing::warn!("debug setup window: {err}");
                    }
                });
            }
            #[cfg(not(debug_assertions))]
            {
                let signed_in = edition::can_start_recording(app.handle());
                // Until setup's last step is completed, every launch opens
                // the setup window instead of a bare popover under an icon
                // the user has not found yet.
                let surface = onboarding::on_launch(app.handle());
                let quiet = false;
                let show_popover = match surface {
                    onboarding::LaunchSurface::Setup => false,
                    onboarding::LaunchSurface::Usual => !signed_in && !quiet,
                };
                if !show_popover {
                    // Dismiss, not a bare hide: the webview may already have
                    // opened a picker session (source highlight, camera
                    // preview) behind the hidden window, and only the dismiss
                    // event tells it to tear that session down. A bare hide
                    // used to strand the red source-highlight border on
                    // screen until the app restarted.
                    tray::dismiss_main(app.handle());
                } else {
                    tray::show_main(app.handle());
                }
            }

            // Ask macOS for notification authorization once at startup —
            // without it, UNUserNotificationCenter silently drops every
            // notification we post (share-link ready, mic switched). The
            // prompt may block on user input, so keep it off the setup path.
            {
                let handle = app.handle().clone();
                tauri::async_runtime::spawn_blocking(move || {
                    use tauri_plugin_notification::NotificationExt;
                    match handle.notification().request_permission() {
                        Ok(state) => tracing::info!(?state, "notification permission"),
                        Err(err) => {
                            tracing::warn!("notification permission request failed: {err:#}")
                        }
                    }
                });
            }

            Ok(())
        })
        .build(context)
        .expect("error while building Clipy desktop")
        .run(|app, event| {
            // The tray's Quit item calls `AppHandle::exit`, which raises
            // ExitRequested. On macOS, Cmd-Q, the Dock and a logout do not:
            // `shutdown::install_quit_guard` sends those here while a take
            // is in progress.
            // A clean exit: an encoder still open now did not crash.
            if let tauri::RunEvent::Exit = event {
                encoder_guard::clean_exit();
                clipboard_swap::on_exit(app);
                #[cfg(target_os = "macos")]
                shutdown::release_speech_model();
            }
            if let tauri::RunEvent::ExitRequested { code, api, .. } = &event {
                shutdown::note_exit_code(*code);
                if shutdown::defer_exit_for_work_in_flight(app, *code) {
                    api.prevent_exit();
                } else {
                }
            }
            // macOS sends Reopen when the user clicks the dock icon. We always
            // surface the main window, even when other Clipy windows (the webcam
            // bubble or the stop-controls overlay) are visible — otherwise
            // `has_visible_windows` is true, the dock click is a no-op while the
            // main window stays hidden, and the only way back in is the tray icon.
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen { .. } = event {
                tray::show_main(app);
            }
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Opened { urls } = &event {
                for url in urls {
                    if let Ok(path) = url.to_file_path() {
                        if let Err(err) = local::viewer::show_path(app, &path) {
                            tracing::warn!("open recording from Finder failed: {err:#}");
                        }
                    }
                }
            }
            #[cfg(not(target_os = "macos"))]
            {
                let _ = (app, event);
            }
        });
}

/// The popover must not sit on top of the thing being recorded. It goes
/// away the moment a recording flow starts and comes back afterwards only
/// if the user actually had it open — starting from the hotkey or the tray
/// menu should not pop a window at the end.
fn init_main_window_recording_visibility(app: tauri::AppHandle) {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    let was_visible = Arc::new(AtomicBool::new(false));
    let hidden_by_us = Arc::new(AtomicBool::new(false));
    let app_for_listener = app.clone();

    app.listen_any(types::EVENT_RECORDING_STATE_CHANGED, move |event| {
        let state: types::RecordingStateDto = match serde_json::from_str(event.payload()) {
            Ok(state) => state,
            Err(err) => {
                tracing::warn!("failed to parse recording state for main window: {err:#}");
                return;
            }
        };
        let Some(window) = app_for_listener.get_webview_window("main") else {
            return;
        };
        let capturing = matches!(
            state.phase,
            types::RecordingPhase::Countdown
                | types::RecordingPhase::Recording
                | types::RecordingPhase::Paused
        );

        if capturing {
            // Only the FIRST capturing event records whether the user had
            // the popover open, but every one of them re-hides it. The
            // ticker fires ~4x a second, so this is also the backstop that
            // closes any window that slipped back on screen mid-take.
            if !hidden_by_us.swap(true, Ordering::SeqCst) {
                // A talk take works like dictation: it never brings the
                // popover back, so the paste lands where the user was typing.
                // Nor does an agent's take, which runs behind the user's work.
                let restore = window.is_visible().unwrap_or(false)
                    && !talk::take_in_progress()
                    && !agent_bridge::take_in_progress();
                was_visible.store(restore, Ordering::SeqCst);
            }
            if window.is_visible().unwrap_or(false) {
                tray::dismiss_main(&app_for_listener);
            }
            return;
        }

        if hidden_by_us.swap(false, Ordering::SeqCst) && was_visible.swap(false, Ordering::SeqCst) {
            // Stopping/uploading progress and any failure banner live in the
            // popover, so bring it back for the tail of the flow. Tell the
            // frontend first: this is not the user opening a picker, so the
            // source highlight must not come back with it.
            let _ = app_for_listener.emit(types::EVENT_PANEL_RESTORED, ());
            // Raw: the user had the popover open; setup must not take its place.
            tray::show_main_raw(&app_for_listener);
        }
    });
}

fn init_recording_controls_overlay(app: tauri::AppHandle) {
    let app_for_listener = app.clone();
    app.listen_any(types::EVENT_RECORDING_STATE_CHANGED, move |event| {
        let state: types::RecordingStateDto = match serde_json::from_str(event.payload()) {
            Ok(state) => state,
            Err(err) => {
                tracing::warn!("failed to parse recording state for controls overlay: {err:#}");
                return;
            }
        };
        let visible = state.phase == types::RecordingPhase::Countdown
            || state.phase == types::RecordingPhase::Recording
            || state.phase == types::RecordingPhase::Paused;
        if let Err(err) = set_recording_controls_visible(&app_for_listener, visible) {
            tracing::warn!("recording controls visibility update failed: {err:#}");
        }
    });
}

fn set_recording_controls_visible(app: &tauri::AppHandle, visible: bool) -> anyhow::Result<()> {
    let Some(window) = app.get_webview_window("stop-controls") else {
        return Ok(());
    };

    // Owner setting: record invisibly (e.g. screen-sharing the real screen
    // in a meeting). Stop via hotkey, tray, or the main window.
    if !visible || !commands::show_recording_controls_enabled(app) {
        let _ = window.hide();
        if let Some(hint) = app.get_webview_window("recording-hint") {
            let _ = hint.hide();
        }
        return Ok(());
    }

    #[cfg(target_os = "macos")]
    {
        window.set_visible_on_all_workspaces(true)?;
        if let Ok(ns_window) = window.ns_window() {
            unsafe {
                capture_visibility::apply_sharing(ns_window, capture_visibility::Surface::Controls)
            };
        }
    }
    #[cfg(target_os = "windows")]
    capture_visibility::apply_affinity(&window, capture_visibility::Surface::Controls);
    crate::cursor_track::set_ignore_cursor_events(&window, false)?;
    window.set_always_on_top(true)?;
    // The recording ticker calls this about four times a second, and showing
    // a window on macOS also makes it the key window. Repeating it took focus
    // from whatever Clipy window the user was in, so clicks there were lost.
    if window.is_visible()? {
        #[cfg(target_os = "macos")]
        cursor_track::note_controls_window(&window);
        return Ok(());
    }
    show_without_taking_focus(&window)?;
    Ok(())
}

/// Puts a window on screen and leaves the keyboard where it is. The window
/// can still take focus afterwards, when the user clicks it.
pub(crate) fn show_without_taking_focus(window: &tauri::WebviewWindow) -> tauri::Result<()> {
    #[cfg(target_os = "macos")]
    window.set_focusable(false)?;
    let shown = window.show();
    #[cfg(target_os = "macos")]
    window.set_focusable(true)?;
    shown
}

#[cfg(test)]
mod shell_tests {
    use super::*;

    #[test]
    fn setup_names_x11_and_wayland_and_nothing_else() {
        assert_eq!(desktop_session_kind("x11"), "x11");
        assert_eq!(desktop_session_kind("wayland"), "wayland");
        assert_eq!(desktop_session_kind("tty"), "unknown");
        assert_eq!(desktop_session_kind(""), "unknown");
    }

    #[test]
    fn only_unpackaged_linux_builds_register_the_scheme_themselves() {
        use std::path::Path;
        // deb and rpm installs carry x-scheme-handler in their .desktop entry.
        let packaged = [
            (false, "/usr/bin/clipy-local"),
            (false, "/opt/clipy/clipy-local"),
        ];
        for (appimage, exe) in packaged {
            assert!(!linux_registers_scheme_at_runtime(appimage, Path::new(exe)));
        }
        // An AppImage mounts under /tmp; a dev build runs from target/.
        let unpackaged = [
            (true, "/tmp/.mount_x/usr/bin/clipy-local"),
            (false, "/home/me/clipy/target/debug/clipy-local"),
        ];
        for (appimage, exe) in unpackaged {
            assert!(linux_registers_scheme_at_runtime(appimage, Path::new(exe)));
        }
    }
}
