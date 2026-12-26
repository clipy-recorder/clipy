//! Settings → Advanced → "Start over as a new user": puts Clipy back to how
//! a fresh install finds it (signed out, default settings, setup not done,
//! tips unseen, dictation history, clipboard history and dictionary empty),
//! then relaunches into setup. Recordings on disk are never touched, and
//! neither are downloaded speech models.
//!
//! What stays is a short, explicit list ([`KEEP_KEYS`]): where recordings
//! are saved (so the library still finds them), this install's id and the
//! day of its last install ping (so one install is not counted twice), and
//! the video encoders a crash retired on this computer (a safety fact about
//! the hardware, not a setting). Every other key in settings.json goes.
//! Files in the app data folder that a fresh install would not have are
//! deleted by name ([`APP_DATA_FILES`]); recordings, screenshots, agent mark
//! journals and `distribution.json` (which package this is) are not in it.
//!
//! The reset takes the same gate as restart-to-update and
//! `onboarding::relaunch_into_setup`, refuses while anything a restart would
//! cut short is running, and holds the gate until the process exits. With
//! `onboarding_completed` gone, the next release launch opens setup, and a
//! signed-out account starts it at its first step (Welcome).
//!
//! Logs carry counts only, never key values or personal data.

use serde::Serialize;
use tauri::{AppHandle, Manager};
use tauri_plugin_store::StoreExt;

/// settings.json keys a reset keeps. Everything else is removed.
pub(crate) const KEEP_KEYS: &[&str] = &[
    // recordings_location.rs: where recordings are saved, and the earlier
    // folders the library still searches.
    "recordings_location",
    // install_ping.rs: this install's random id, and the day of the last
    // ping. Without the day the next launch would send `first_launch` again
    // and count this install twice.
    "install_id",
    "install_ping_day",
    // encoder_guard.rs: hardware encoders that crashed this computer stay
    // retired until the next app version, reset or not.
    "video_encoders_retired",
];

/// Files directly in the app data folder that a fresh install does not
/// have. Removed if present.
///
/// `local-retention-days` is deliberately not here: the default (14 days)
/// would let the startup sweep trash older unpinned Local recordings right
/// after the restart, and a reset never removes recordings.
pub(crate) const APP_DATA_FILES: &[&str] = &[
    // dictation_history.rs (also cleared in memory first).
    "dictation-history.json",
    "dictation-history.json.tmp",
    // i18n.rs: the language Rust restores at launch.
    "ui-locale",
    // local/settings.rs: keys for "Transcribe with your own key".
    "local-keys.json",
    // camera_effects.rs: camera look and a custom background.
    "camera-effects.json",
    "camera-background.png",
    "camera-background.tmp",
    // agent_bridge.rs: the user's answer to an agent asking to record.
    "agent-consent.json",
];

/// Files in the app config folder. `auth.rs` keeps a sign-in that was
/// started but not finished there.
pub(crate) const APP_CONFIG_FILES: &[&str] = &["pending-auth.json"];

/// The settings.json keys to remove, in the order given.
pub(crate) fn keys_to_clear<I, S>(keys: I) -> Vec<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    keys.into_iter()
        .map(|key| key.as_ref().to_string())
        .filter(|key| !KEEP_KEYS.contains(&key.as_str()))
        .collect()
}

/// What would make a restart cut something short. Same signals as the
/// updater's `work_in_flight`, which exists only in the official app.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Work {
    recording: bool,
    upload: bool,
    talk_take: bool,
    local_processing: bool,
    meeting_processing: bool,
    model_download: bool,
    /// A recording is starting: the start gate is held.
    starting: bool,
}

impl Work {
    /// The catalog key (under `native`) of why a reset is refused now.
    fn busy(&self) -> Option<&'static str> {
        if self.recording || self.starting {
            Some("freshReset.busy.recording")
        } else if self.upload {
            Some("freshReset.busy.upload")
        } else if self.talk_take {
            Some("freshReset.busy.talkTake")
        } else if self.local_processing || self.meeting_processing {
            Some("freshReset.busy.processing")
        } else if self.model_download {
            Some("freshReset.busy.modelDownload")
        } else {
            None
        }
    }
}

fn work(app: &AppHandle, starting: bool) -> Work {
    let rec = app.state::<crate::recording::RecordingController>();
    Work {
        recording: !matches!(rec.dto().phase, crate::types::RecordingPhase::Idle),
        upload: rec.upload_in_flight(),
        talk_take: crate::talk::take_in_progress(),
        local_processing: crate::local::processing(app),
        meeting_processing: crate::meetings::any_running(),
        model_download: crate::transcription_models::download_in_progress()
            || crate::act::control_model::downloading(),
        starting,
    }
}

/// What the confirmation names before anything is reset.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FreshResetInfoDto {
    /// Where recordings are kept; they stay there.
    pub recordings_folder: Option<String>,
    /// Whether a reset would be refused right now (a recording or upload in
    /// flight).
    pub blocked: bool,
}

#[tauri::command]
pub fn get_fresh_reset_info(app: AppHandle) -> FreshResetInfoDto {
    let rec = app.state::<crate::recording::RecordingController>();
    // Held while a recording starts (and by an install or restart).
    let starting = rec.start_restart_gate().try_lock().is_err();
    FreshResetInfoDto {
        recordings_folder: crate::recordings_location::base(&app)
            .ok()
            .map(|path| path.display().to_string()),
        blocked: work(&app, starting).busy().is_some(),
    }
}

/// Resets and relaunches into setup. Refused during a recording or upload.
#[tauri::command]
pub async fn reset_to_fresh_install(app: AppHandle) -> Result<(), String> {
    // Same gate as restart-to-update and setup's restart: recording start
    // takes it around Idle → Countdown, so nothing can start while this runs.
    let rec = app.state::<crate::recording::RecordingController>();
    let gate = rec.start_restart_gate().lock().await;
    if let Some(reason) = work(&app, false).busy() {
        return Err(crate::i18n::t(reason));
    }

    let mut failed: Vec<&'static str> = Vec::new();

    // Clipboard history off and emptied, favorites included; that also stops
    // the watcher from keeping new copies before the restart. The setting it
    // writes is removed with the rest of settings.json below. On the main
    // thread, as a sync command would run: it unregisters a shortcut and
    // closes the picker.
    if let Err(err) = on_main_thread(&app, |app| {
        crate::clipboard_history::set_clipboard_history_enabled(app, false)
    })
    .await
    {
        tracing::warn!("fresh reset: clipboard history not cleared: {err}");
        failed.push("freshReset.parts.clipboardHistory");
    }

    // Dictation history: memory first, so nothing writes it back.
    if let Some(history) = app.try_state::<crate::dictation_history::DictationHistory>() {
        history.clear();
    }
    let handle = app.clone();
    let saved = tauri::async_runtime::spawn_blocking(move || {
        match handle.try_state::<crate::dictation_history::DictationHistory>() {
            Some(history) => history.save(),
            None => Ok(()),
        }
    })
    .await;
    if !matches!(saved, Ok(Ok(()))) {
        tracing::warn!("fresh reset: dictation history not cleared");
        failed.push("freshReset.parts.dictationHistory");
    }

    // Tips: whatever the tips module keeps in memory, back to unseen. Its
    // store keys go with the rest below.
    if let Err(err) = crate::tips::reset_tips(app.clone()) {
        tracing::warn!("fresh reset: tips not reset: {err}");
        failed.push("freshReset.parts.tips");
    }

    if !crate::act::saved::forget(&app) {
        tracing::warn!("fresh reset: saved tasks not removed");
        failed.push("freshReset.parts.savedFiles");
    }

    let mut removed_files = 0usize;
    let folders = [
        (app.path().app_data_dir().ok(), APP_DATA_FILES),
        (app.path().app_config_dir().ok(), APP_CONFIG_FILES),
    ];
    for (folder, names) in folders {
        let Some(folder) = folder else { continue };
        for name in names {
            match remove_file(&folder.join(name)) {
                Ok(true) => removed_files += 1,
                Ok(false) => {}
                Err(err) => {
                    tracing::warn!("fresh reset: a file was not removed: {}", err.kind());
                    failed.push("freshReset.parts.savedFiles");
                }
            }
        }
    }

    // Settings last: everything above may have written a key of its own.
    let removed_keys = match clear_settings(&app) {
        Ok(count) => count,
        Err(err) => {
            tracing::warn!("fresh reset: settings not cleared: {err}");
            failed.push("freshReset.parts.settings");
            0
        }
    };

    failed.dedup();
    tracing::info!(
        removed_keys,
        kept_keys = KEEP_KEYS.len(),
        removed_files,
        failures = failed.len(),
        "fresh reset done"
    );
    if !failed.is_empty() {
        // Every step can run again, so trying again finishes the job.
        let parts: Vec<String> = failed.iter().map(|key| crate::i18n::t(key)).collect();
        return Err(crate::i18n::t_with(
            "freshReset.failed",
            &[("parts", parts.join(", "))],
        ));
    }

    crate::commands::relaunch_app(app.clone());
    // `request_restart` only queues the exit. Keep the gate held until the
    // process is gone, as restart-to-update does, so a recording cannot
    // start in between and be cut off by the restart.
    std::mem::forget(gate);
    Ok(())
}

/// Removes every settings.json key not in [`KEEP_KEYS`] and saves. Returns
/// how many went.
fn clear_settings(app: &AppHandle) -> Result<usize, String> {
    let store = app
        .store(crate::commands::SETTINGS_STORE)
        .map_err(|e| e.to_string())?;
    let remove = keys_to_clear(store.keys());
    for key in &remove {
        store.delete(key);
    }
    store.save().map_err(|e| e.to_string())?;
    Ok(remove.len())
}

/// Ok(true) when the file was there and is gone, Ok(false) when it was not
/// there.
fn remove_file(path: &std::path::Path) -> std::io::Result<bool> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err),
    }
}

async fn on_main_thread<T: Send + 'static>(
    app: &AppHandle,
    f: impl FnOnce(AppHandle) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let handle = app.clone();
    app.run_on_main_thread(move || {
        let _ = tx.send(f(handle));
    })
    .map_err(|e| e.to_string())?;
    rx.await
        .map_err(|_| "the main thread did not answer".to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_only_the_keep_list() {
        let stored = [
            "onboarding_completed",
            "recordings_location",
            "install_id",
            "talk_key",
            "install_ping_day",
            "tips_seen",
            "video_encoders_retired",
            "transcription_dictionary",
        ];
        assert_eq!(
            keys_to_clear(stored),
            vec![
                "onboarding_completed",
                "talk_key",
                "tips_seen",
                "transcription_dictionary"
            ]
        );
    }

    #[test]
    fn an_empty_store_clears_nothing() {
        assert!(keys_to_clear(Vec::<String>::new()).is_empty());
    }

    #[test]
    fn only_kept_keys_means_nothing_to_clear() {
        assert!(keys_to_clear(KEEP_KEYS.iter().copied()).is_empty());
    }

    #[test]
    fn what_a_fresh_install_lacks_is_cleared() {
        let fresh_lacks = [
            // Setup, tips, What's new.
            "onboarding_completed",
            "onboarding_dismissed",
            "onboarding_resume",
            crate::tips::ENABLED_STORE,
            crate::tips::SEEN_STORE,
            crate::tips::LAST_SHOWN_STORE,
            "whats_new_seen_version",
            "features_tried",
            // Talk, dictionary, transcription.
            "talk_key",
            "dictate_key",
            "transcription_dictionary",
            "transcription_dictionary_suggestions",
            "transcription_dictionary_dismissed",
            "transcription_dictionary_synced",
            "transcription_dictionary_dirty",
            "transcription_engine",
            "transcription_model_auto",
            // Recording and other settings.
            "recording_settings",
            "clipboard_history_enabled",
            "advanced_mode",
            "settings_migrations_applied",
            "login_item_initialized",
            "update_quiet_relaunch",
        ];
        assert_eq!(keys_to_clear(fresh_lacks).len(), fresh_lacks.len());
    }

    /// The kept keys are the modules' own constants: a rename there must be
    /// made here too, or the reset would drop what it promises to keep.
    #[test]
    fn kept_keys_match_their_modules() {
        let sources = [
            (
                include_str!("recordings_location.rs"),
                "const STORE_KEY: &str = \"recordings_location\";",
            ),
            (
                include_str!("encoder_guard.rs"),
                "const RETIRED_KEY: &str = \"video_encoders_retired\";",
            ),
        ];
        for (source, line) in sources {
            assert!(source.contains(line), "missing: {line}");
        }
        // The other two are the install id and the install ping's day.
        assert!(KEEP_KEYS.contains(&"install_id") && KEEP_KEYS.contains(&"install_ping_day"));
        assert_eq!(KEEP_KEYS.len(), sources.len() + 2);
    }

    /// The Local retention choice survives a reset, so the sweep after the
    /// restart cannot trash recordings the user chose to keep longer.
    #[test]
    fn local_retention_choice_is_kept() {
        assert!(!APP_DATA_FILES.contains(&"local-retention-days"));
        assert!(include_str!("local/mod.rs").contains("\"local-retention-days\""));
    }

    /// The deleted files are the names their modules use.
    #[test]
    fn deleted_files_match_their_modules() {
        let sources = [
            (
                include_str!("dictation_history.rs"),
                "\"dictation-history.json\"",
            ),
            (include_str!("i18n.rs"), "\"ui-locale\""),
            (include_str!("local/settings.rs"), "\"local-keys.json\""),
            (include_str!("camera_effects.rs"), "\"camera-effects.json\""),
            (
                include_str!("camera_effects.rs"),
                "\"camera-background.png\"",
            ),
            (include_str!("agent_bridge.rs"), "\"agent-consent.json\""),
            (include_str!("lib.rs"), "\"pending-auth.json\""),
        ];
        for (source, name) in sources {
            assert!(source.contains(name), "missing: {name}");
        }
    }

    /// Never a recording, a screenshot, a model or which package this is.
    #[test]
    fn never_deletes_recordings_models_or_the_install_kind() {
        for name in APP_DATA_FILES.iter().chain(APP_CONFIG_FILES) {
            assert!(!name.contains('/') && !name.contains('\\'), "{name}");
            for kept in [
                "recordings",
                "local-recordings",
                "distribution.json",
                "session.json",
                "video-encoder-live.json",
            ] {
                assert_ne!(*name, kept);
            }
            assert!(!name.starts_with("agent-marks-"));
        }
    }

    #[test]
    fn busy_work_refuses() {
        assert_eq!(Work::default().busy(), None);
        for work in [
            Work {
                recording: true,
                ..Work::default()
            },
            Work {
                starting: true,
                ..Work::default()
            },
            Work {
                upload: true,
                ..Work::default()
            },
            Work {
                talk_take: true,
                ..Work::default()
            },
            Work {
                local_processing: true,
                ..Work::default()
            },
            Work {
                meeting_processing: true,
                ..Work::default()
            },
            Work {
                model_download: true,
                ..Work::default()
            },
        ] {
            let key = work.busy().expect("busy");
            assert_ne!(crate::i18n::t(key), key, "{key} is not in the catalog");
        }
    }
}
