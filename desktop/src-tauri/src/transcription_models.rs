//! Which engine writes a local Mac transcript: Apple Speech (built in, the
//! default) or an open-source model the user downloaded, run on this Mac
//! through sherpa-onnx (`clipy_local_stt`). Settings → Preferences →
//! Transcription.
//!
//! Apple Speech still runs live during every take. When a model is chosen,
//! the sealed recording's audio is transcribed again with it after Stop and
//! its text replaces Apple's; if the model fails, Apple's transcript stays.
//! Models live in the folder the Clipy CLI uses, so one download serves both.

use serde::Serialize;
use tauri::AppHandle;

/// The progress event a download sends while it runs.
pub(crate) const EVENT_PROGRESS: &str = "transcription-model-progress";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptionSettingsDto {
    /// False where only the built-in engine exists (everything but macOS).
    supported: bool,
    /// `apple` or a model id.
    engine: String,
    models: Vec<ModelDto>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelDto {
    id: &'static str,
    label: &'static str,
    size_bytes: u64,
    installed: bool,
    downloading: bool,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProgressDto {
    model: String,
    /// `downloading`, `installed` or `failed`.
    state: &'static str,
    fraction: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

#[tauri::command]
pub fn get_transcription_settings(app: AppHandle) -> TranscriptionSettingsDto {
    imp::settings(&app)
}

#[tauri::command]
pub fn set_transcription_engine(
    app: AppHandle,
    engine: String,
) -> Result<TranscriptionSettingsDto, String> {
    imp::set_engine(&app, &engine)?;
    Ok(imp::settings(&app))
}

#[tauri::command]
pub async fn download_transcription_model(app: AppHandle, model: String) -> Result<(), String> {
    imp::download(app, model).await
}

#[tauri::command]
pub fn cancel_transcription_model_download(model: String) {
    imp::cancel(&model);
}

#[cfg(target_os = "macos")]
pub(crate) use imp::{chosen_model, transcribe};

#[cfg(target_os = "macos")]
mod imp {
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use clipy_local_stt::{self as stt, CancelToken, LocalModelId, SttError};
    use tauri::{AppHandle, Emitter, Runtime};
    use tauri_plugin_store::StoreExt;
    use tokio::sync::watch;

    use super::{ModelDto, ProgressDto, TranscriptionSettingsDto, EVENT_PROGRESS};
    use crate::commands::SETTINGS_STORE;

    const ENGINE_STORE: &str = "transcription_engine";
    const APPLE: &str = "apple";
    /// At most this often while bytes arrive; state changes always go out.
    const PROGRESS_EVERY: Duration = Duration::from_millis(250);

    pub(super) fn parse_engine(value: &str) -> Option<Option<LocalModelId>> {
        if value == APPLE {
            Some(None)
        } else {
            LocalModelId::parse(value).map(Some)
        }
    }

    fn stored_engine<R: Runtime>(app: &AppHandle<R>) -> Option<LocalModelId> {
        app.store(SETTINGS_STORE)
            .ok()
            .and_then(|store| store.get(ENGINE_STORE))
            .and_then(|value| value.as_str().and_then(parse_engine))
            .flatten()
    }

    /// The downloaded model to transcribe with, or `None` for Apple Speech.
    /// A chosen model that is no longer installed reads as Apple Speech.
    pub(crate) fn chosen_model<R: Runtime>(app: &AppHandle<R>) -> Option<LocalModelId> {
        stored_engine(app).filter(|model| stt::model_status(*model, None).installed)
    }

    pub(super) fn settings(app: &AppHandle) -> TranscriptionSettingsDto {
        // Whisper's speech detector, for installs from before it existed.
        stt::fetch_vad_model_in_background();
        let engine = stored_engine(app).map_or(APPLE, LocalModelId::as_str);
        TranscriptionSettingsDto {
            supported: true,
            engine: engine.to_string(),
            models: LocalModelId::ALL
                .iter()
                .map(|&model| {
                    let status = stt::model_status(model, None);
                    ModelDto {
                        id: model.as_str(),
                        label: status.label,
                        size_bytes: status.size_bytes,
                        installed: status.installed,
                        downloading: JOBS.lock().contains_key(model.as_str()),
                    }
                })
                .collect(),
        }
    }

    pub(super) fn set_engine(app: &AppHandle, engine: &str) -> Result<(), String> {
        let model = parse_engine(engine).ok_or_else(|| format!("Unknown engine: {engine}"))?;
        if let Some(model) = model {
            if !stt::model_status(model, None).installed {
                return Err("Download the model before choosing it.".into());
            }
        }
        let store = app.store(SETTINGS_STORE).map_err(|e| e.to_string())?;
        store.set(ENGINE_STORE, serde_json::json!(engine));
        store.save().map_err(|e| e.to_string())
    }

    /// Transcribes 16 kHz mono samples with `model`. Blocking; call it from
    /// the processing thread.
    pub(crate) fn transcribe(
        model: LocalModelId,
        pcm: &[f32],
        cancel: &AtomicBool,
    ) -> Result<stt::Transcript, String> {
        let token = CancelToken::new();
        let done = AtomicBool::new(false);
        // Processing cancels through `cancel`; the engine polls its own token.
        let result = std::thread::scope(|scope| {
            scope.spawn(|| {
                while !done.load(Ordering::SeqCst) {
                    if cancel.load(Ordering::SeqCst) {
                        token.cancel();
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(200));
                }
            });
            let result = stt::transcribe_local(pcm, model, None, &mut |_| {}, &token);
            done.store(true, Ordering::SeqCst);
            result
        });
        result.map_err(|error| match error {
            SttError::Cancelled => "cancelled".to_string(),
            other => other.to_string(),
        })
    }

    type Outcome = Option<Result<(), String>>;

    struct Job {
        cancel: CancelToken,
        done: watch::Receiver<Outcome>,
    }

    static JOBS: parking_lot::Mutex<BTreeMap<&'static str, Arc<Job>>> =
        parking_lot::const_mutex(BTreeMap::new());

    pub(super) fn cancel(model: &str) {
        let Some(model) = LocalModelId::parse(model) else {
            return;
        };
        if let Some(job) = JOBS.lock().get(model.as_str()) {
            job.cancel.cancel();
        }
    }

    /// Start the download, or join the one already running for `model`.
    pub(super) async fn download(app: AppHandle, model: String) -> Result<(), String> {
        let model = LocalModelId::parse(&model).ok_or_else(|| format!("Unknown model: {model}"))?;
        let mut done = {
            let mut jobs = JOBS.lock();
            match jobs.get(model.as_str()) {
                Some(job) => job.done.clone(),
                None => {
                    let (tx, rx) = watch::channel(None);
                    let cancel = CancelToken::new();
                    jobs.insert(
                        model.as_str(),
                        Arc::new(Job {
                            cancel: cancel.clone(),
                            done: rx.clone(),
                        }),
                    );
                    let thread_app = app.clone();
                    let spawned = std::thread::Builder::new()
                        .name("clipy-model-download".into())
                        .spawn(move || run(thread_app, model, cancel, tx));
                    if spawned.is_err() {
                        jobs.remove(model.as_str());
                        return Err("Could not start the download.".into());
                    }
                    rx
                }
            }
        };
        loop {
            let current: Outcome = done.borrow().clone();
            if let Some(outcome) = current {
                return outcome;
            }
            if done.changed().await.is_err() {
                JOBS.lock().remove(model.as_str());
                let last: Outcome = done.borrow().clone();
                return last.unwrap_or_else(|| Err("The download stopped unexpectedly.".into()));
            }
        }
    }

    fn progress(model: LocalModelId, state: &'static str, fraction: f64, error: Option<String>) -> ProgressDto {
        ProgressDto {
            model: model.as_str().to_string(),
            state,
            fraction,
            error,
        }
    }

    fn run(app: AppHandle, model: LocalModelId, cancel: CancelToken, tx: watch::Sender<Outcome>) {
        let mut last_sent: Option<Instant> = None;
        let result = stt::download_model(
            model,
            None,
            &mut |fraction| {
                if last_sent.is_none_or(|at| at.elapsed() >= PROGRESS_EVERY) {
                    last_sent = Some(Instant::now());
                    let _ = app.emit(EVENT_PROGRESS, progress(model, "downloading", fraction, None));
                }
            },
            &cancel,
        );
        let outcome = match result {
            Ok(_) => {
                // Whisper's speech detector (under 1 MB); optional, so not part of this result.
                stt::fetch_vad_model_in_background();
                let _ = app.emit(EVENT_PROGRESS, progress(model, "installed", 1.0, None));
                Ok(())
            }
            Err(error) => {
                let message = match error {
                    SttError::Cancelled => "The download was cancelled.".to_string(),
                    other => other.to_string(),
                };
                tracing::warn!(model = model.as_str(), "model download failed: {message}");
                let _ = app.emit(EVENT_PROGRESS, progress(model, "failed", 0.0, Some(message.clone())));
                Err(message)
            }
        };
        JOBS.lock().remove(model.as_str());
        let _ = tx.send(Some(outcome));
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use tauri::AppHandle;

    use super::TranscriptionSettingsDto;

    pub(super) fn settings(_app: &AppHandle) -> TranscriptionSettingsDto {
        TranscriptionSettingsDto {
            supported: false,
            engine: "apple".to_string(),
            models: Vec::new(),
        }
    }

    pub(super) fn set_engine(_app: &AppHandle, _engine: &str) -> Result<(), String> {
        Err("Downloadable transcription models are available on Mac only for now.".into())
    }

    pub(super) async fn download(_app: AppHandle, _model: String) -> Result<(), String> {
        Err("Downloadable transcription models are available on Mac only for now.".into())
    }

    pub(super) fn cancel(_model: &str) {}
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use clipy_local_stt::LocalModelId;

    #[test]
    fn engines_parse() {
        assert_eq!(super::imp::parse_engine("apple"), Some(None));
        assert_eq!(
            super::imp::parse_engine("english-fast"),
            Some(Some(LocalModelId::EnglishFast))
        );
        assert_eq!(
            super::imp::parse_engine("multilingual"),
            Some(Some(LocalModelId::Multilingual))
        );
        assert_eq!(super::imp::parse_engine("whisper-large"), None);
    }
}
