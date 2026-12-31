//! Which engine writes a local transcript: on the Mac Apple Speech (built
//! in) or an open-source model run on this Mac, on Windows Clipy's server or
//! an open-source model run on the PC.
//! Settings → Transcription.
//!
//! Default model by hardware (`transcription_choice`):
//! Parakeet English (TDT 0.6B v2) on the Neural Engine on Apple silicon
//! (`parakeet_ane`, through FluidAudio), Parakeet Ultra there instead on a
//! Mac in one of v3's other 24 languages, the Parakeet 110M transducer
//! `english-words` anywhere else. Settings lists it first, marked
//! Recommended, then the other models this Mac can run (Parakeet English,
//! Parakeet in 25 languages and Parakeet Ultra on the Neural Engine, Whisper
//! small, `english-words`), each with Download, Use and Remove. Parakeet 110M CTC and Whisper base keep their code and registry
//! but are listed only while someone uses one.
//!
//! The default model downloads by itself in the background: from the
//! Transcription step of setup, or once for an existing
//! user a while after launch, with a notice that shows progress and Cancel.
//! It waits while a recording or Talk take runs (a running one stops and
//! starts again afterwards), on an expensive or constrained network, and
//! when less than three times its size is free (`model_auto_download`). A
//! Cancel, "Use Apple's built-in instead" or Remove is remembered and it
//! never starts by itself again. A finished download, automatic or from
//! Settings, becomes the engine unless an engine was chosen meanwhile.
//!
//! Windows: the same Settings section and the same sherpa-onnx models on
//! the CPU, minus the Neural Engine (`no_ane` stands in for `parakeet_ane`,
//! an enum with no values, so every Neural Engine branch below is
//! unreachable there). The built-in choice, stored as `apple` for both,
//! means Clipy's server transcript after a Local take on Windows; Dictate
//! needs a downloaded model there, since Windows has no on-device engine of
//! its own worth using. Since 2026-11-30 the default downloads by itself on
//! Windows too: Parakeet English (TDT 0.6B v2, `parakeet-en`) on an English
//! PC, Whisper base otherwise (`transcription_choice`). Settings lists it
//! first, then Parakeet English, the Parakeet 110M `english-words` (the
//! light option) and Whisper base, each with Download and Delete; Delete of
//! the default is remembered like the Mac's Remove model. There is no setup
//! step for it on Windows: the download starts about 90 s after launch.
//!
//! Linux: the same section and the same sherpa-onnx CPU models as Windows,
//! listed and recommended the same way (by the user's locale), with no
//! Neural Engine and no whisper.cpp. There is no built-in engine, so the
//! built-in choice (`apple`) means no on-device model: Dictate needs a
//! downloaded one. Models download only when the user asks: the automatic
//! download is the official app's (`model_auto_download::supported_on`).
//!
//! Apple Speech still runs live during every take. When a model is chosen,
//! the sealed recording's audio is transcribed again with it after Stop and
//! its text replaces Apple's; if the model fails, Apple's transcript stays.
//! Models live in the folder the Clipy CLI uses, so one download serves both.
//!
//! Parakeet on the Neural Engine needs Apple silicon, macOS 14+ and a build
//! that includes `libClipyParakeet.dylib`. Its files live in FluidAudio's
//! own folder. The English model gets the dictionary as vocabulary boosting
//! terms and `english-words` as sherpa-onnx hotwords; a word either engine
//! then repeats three or more times in a row is collapsed to one
//! (`transcription_dictionary::term_runs`). Whisper small no longer gets the
//! dictionary as its prompt (`clipy_local_stt`'s prompt flag is off). Every
//! transcript gets the spelling pass afterwards.

use serde::Serialize;
use tauri::AppHandle;

/// The progress event a download sends while it runs.
pub(crate) const EVENT_PROGRESS: &str = "transcription-model-progress";
/// The automatic download's state ([`AutoDownloadDto`]), on every change.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) const EVENT_AUTO: &str = "transcription-model-auto";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptionSettingsDto {
    /// False where only the built-in engine exists (everything but macOS,
    /// Windows and Linux).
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
    /// The whole download (for Parakeet English, the model plus its keyword
    /// spotter for the dictionary).
    size_bytes: u64,
    installed: bool,
    downloading: bool,
    /// The default model for this Mac (by hardware, and language on Apple
    /// silicon), marked Recommended.
    recommended: bool,
    /// The model to pick for speech in several languages
    /// (`transcription_choice::multilingual_pick`), marked "Recommended for
    /// multiple languages".
    multilingual: bool,
    /// The model hears the dictionary while it transcribes (vocabulary
    /// boosting or a prompt), not only through the spelling pass afterwards.
    hears_dictionary: bool,
    /// Installed, but an optional part is missing (Parakeet English's keyword
    /// spotter for the dictionary): its size, offered as a second download.
    #[serde(skip_serializing_if = "Option::is_none")]
    extra_bytes: Option<u64>,
    /// What it transcribes: `english`, `languages25`, `languages40` or
    /// `languages99`.
    scope: &'static str,
    /// Space its files take on this Mac, when installed.
    #[serde(skip_serializing_if = "Option::is_none")]
    disk_bytes: Option<u64>,
    /// Installed and this build can delete it (Remove model).
    removable: bool,
}

/// The default model's automatic download, for the setup step and the
/// recorder's notice.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoDownloadDto {
    /// False on Windows and in Clipy Local, where nothing downloads by itself.
    supported: bool,
    /// The default model, `None` when only Apple Speech runs here.
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<AutoModelDto>,
    /// `idle`, `waiting` (see `reason`), `downloading` (the automatic
    /// download is running) or `finished` (it finished and became the
    /// engine; the one-time notice has not been dismissed).
    state: &'static str,
    /// Why it waits: `busy` (a recording or Talk take), `network`, `disk`,
    /// or `retry` (the last attempt failed; it tries again shortly).
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'static str>,
    /// An automatic download started during this launch, so a wait is a
    /// pause the recorder's notice explains.
    started: bool,
    /// It failed too often and no longer starts by itself.
    gave_up: bool,
    /// Any download of the default model is running, automatic or not.
    downloading: bool,
    fraction: f64,
    installed: bool,
    /// Cancelled, turned down or removed: it never starts by itself again.
    declined: bool,
    /// The user picked an engine themselves before (Apple included), so it
    /// does not start by itself.
    engine_chosen: bool,
    /// `apple` or the model transcripts are written with now.
    engine: String,
    /// The progress notice was hidden for this launch.
    hidden: bool,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub struct AutoModelDto {
    id: &'static str,
    label: &'static str,
    size_bytes: u64,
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

/// Remove model: deletes its files, goes back to Apple when it was the
/// engine, and never downloads it by itself again when it is the default.
#[tauri::command]
pub async fn remove_transcription_model(
    app: AppHandle,
    model: String,
) -> Result<TranscriptionSettingsDto, String> {
    let thread_app = app.clone();
    tauri::async_runtime::spawn_blocking(move || imp::remove(&thread_app, &model))
        .await
        .map_err(|e| e.to_string())??;
    Ok(imp::settings(&app))
}

#[tauri::command]
pub fn get_model_auto_download(app: AppHandle) -> AutoDownloadDto {
    imp::auto_status(&app)
}

/// The Transcription step of setup: start the default model's download now
/// (under the same guards) instead of waiting for the launch delay.
#[tauri::command]
pub fn start_model_auto_download(app: AppHandle) -> AutoDownloadDto {
    imp::start_auto(&app);
    imp::auto_status(&app)
}

/// Cancel in the notice or setup: stops the automatic download and never
/// starts it by itself again. `use_apple` also makes Apple the engine
/// ("Use Apple's built-in instead").
#[tauri::command]
pub fn decline_model_auto_download(
    app: AppHandle,
    use_apple: bool,
) -> Result<AutoDownloadDto, String> {
    imp::decline_auto(&app, use_apple)?;
    Ok(imp::auto_status(&app))
}

/// ✕ on the notice: hides the progress notice for this launch, or retires
/// the one-time "now uses" notice for good.
#[tauri::command]
pub fn dismiss_model_auto_download_notice(app: AppHandle) -> AutoDownloadDto {
    imp::dismiss_notice(&app);
    imp::auto_status(&app)
}

/// Starts the background scheduler for the default model's automatic
/// download (official app on macOS and Windows; a no-op elsewhere).
pub(crate) fn spawn_auto_download(app: AppHandle) {
    imp::spawn_auto(app);
}

/// Delete in Windows Settings: Remove model in one click. Deleting the
/// default model is remembered, so it never downloads by itself again.
#[tauri::command]
pub fn delete_transcription_model(
    app: AppHandle,
    model: String,
) -> Result<TranscriptionSettingsDto, String> {
    imp::remove(&app, &model)?;
    Ok(imp::settings(&app))
}

/// Whether a model is downloading (from Settings, setup or the automatic
/// download). The updater waits for it rather than restart under it.
#[allow(dead_code)]
pub(crate) fn download_in_progress() -> bool {
    imp::download_in_progress()
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
pub(crate) use imp::{chosen_model, prewarm, set_idle_unload, transcribe, unload_idle, ChosenModel};
#[cfg(target_os = "macos")]
pub(crate) use imp::{more_languages, release_for_exit, use_more_languages};

/// The model for several languages, for somebody who probably speaks one that
/// the model in use turns into nonsense.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MoreLanguages {
    /// Its primary subtag: "hi".
    pub language: String,
    pub size_mb: u64,
}

/// Only a Mac runs such a model.
#[cfg(not(target_os = "macos"))]
pub(crate) fn more_languages(_app: &AppHandle) -> Option<MoreLanguages> {
    None
}

#[cfg(not(target_os = "macos"))]
pub(crate) async fn use_more_languages(_app: AppHandle) -> Result<(), String> {
    Ok(())
}
/// Read by the official app's Clipy transcription default only.
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
#[allow(unused_imports)]
pub(crate) use imp::model_chosen_by_user;

/// Windows and Linux have no Neural Engine, so no FluidAudio model exists
/// there. An enum with no values keeps the shared code below free of `cfg`s:
/// every match on it is empty and every `parse` is `None`.
/// This PC's hardware, for the low-end rule (`transcription_choice::
/// low_end`): read once per launch.
#[cfg(any(target_os = "windows", target_os = "linux"))]
pub(crate) mod pc {
    use crate::transcription_choice::{self as choice, Hardware};

    pub(crate) fn hardware() -> Hardware {
        static HARDWARE: std::sync::OnceLock<Hardware> = std::sync::OnceLock::new();
        *HARDWARE.get_or_init(|| {
            let hardware = Hardware {
                memory_mb: crate::recording_health::total_memory_bytes().map(|bytes| bytes / (1024 * 1024)),
                logical_cpus: std::thread::available_parallelism()
                    .ok()
                    .map(|cpus| u32::try_from(cpus.get()).unwrap_or(u32::MAX)),
            };
            tracing::info!(
                memory_mb = hardware.memory_mb,
                logical_cpus = hardware.logical_cpus,
                low_end = choice::low_end(hardware),
                "speech hardware"
            );
            hardware
        })
    }

    /// Too slow to run speech-to-text on the CPU without slowing the user
    /// down: Clipy cloud is the default and the 482 MB model is never the
    /// recommended one.
    pub(crate) fn low_end() -> bool {
        choice::low_end(hardware())
    }
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
mod no_ane {
    use std::sync::atomic::AtomicBool;

    use clipy_local_stt::{CancelToken, Transcript};

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum AneModel {}

    pub(crate) const BOOST_BYTES: u64 = 0;

    impl AneModel {
        pub(crate) fn parse(_: &str) -> Option<Self> {
            None
        }
        pub(crate) fn as_str(self) -> &'static str {
            match self {}
        }
        pub(crate) fn label(self) -> &'static str {
            match self {}
        }
        pub(crate) fn size_bytes(self) -> u64 {
            match self {}
        }
        pub(crate) fn boosts_dictionary(self) -> bool {
            match self {}
        }
    }

    pub(crate) fn available() -> bool {
        false
    }
    pub(crate) fn installed(model: AneModel) -> bool {
        match model {}
    }
    pub(crate) fn supports(model: AneModel) -> bool {
        match model {}
    }
    pub(crate) fn boost_installed() -> bool {
        false
    }
    pub(crate) fn can_remove() -> bool {
        false
    }
    pub(crate) fn remove(model: AneModel) -> Result<(), String> {
        match model {}
    }
    pub(crate) fn transcribe<T>(
        model: AneModel,
        _: &[f32],
        _: &AtomicBool,
        _: &[T],
    ) -> Result<Transcript, String> {
        match model {}
    }
    pub(crate) fn prewarm<T>(model: AneModel, _: &[T]) {
        match model {}
    }
    pub(crate) fn set_idle_unload(_: Option<std::time::Duration>) {}
    pub(crate) fn download(
        model: AneModel,
        _: &mut (dyn FnMut(f64) + Send),
        _: &CancelToken,
    ) -> Result<(), String> {
        match model {}
    }
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
mod imp {
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use clipy_local_stt::{self as stt, CancelToken, LocalModelId, SttError};
    use tauri::{AppHandle, Emitter, Runtime};
    use tauri_plugin_store::StoreExt;
    use tokio::sync::watch;

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    use super::no_ane::{self as ane, AneModel};
    use super::{
        AutoDownloadDto, AutoModelDto, ModelDto, ProgressDto, TranscriptionSettingsDto, EVENT_AUTO,
        EVENT_PROGRESS,
    };
    use crate::commands::SETTINGS_STORE;
    use crate::model_auto_download as auto;
    #[cfg(target_os = "macos")]
    use crate::parakeet_ane::{self as ane, AneModel};
    use crate::transcription_choice as choice;

    const ENGINE_STORE: &str = "transcription_engine";
    const APPLE: &str = "apple";
    /// At most this often while bytes arrive; state changes always go out.
    const PROGRESS_EVERY: Duration = Duration::from_millis(250);
    /// Bumped by every engine choice, so a download can tell whether the
    /// user picked an engine while it ran.
    static ENGINE_CHOICES: AtomicU64 = AtomicU64::new(0);

    /// A downloadable engine: a `clipy_local_stt` model (`Sherpa`: the
    /// sherpa-onnx models on the CPU, and Whisper small through whisper.cpp
    /// on Metal), or Parakeet on the Neural Engine through FluidAudio.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum ChosenModel {
        Sherpa(LocalModelId),
        Ane(AneModel),
    }

    impl ChosenModel {
        fn parse(value: &str) -> Option<Self> {
            LocalModelId::parse(value)
                .map(ChosenModel::Sherpa)
                .or_else(|| AneModel::parse(value).map(ChosenModel::Ane))
        }

        pub(crate) fn as_str(self) -> &'static str {
            match self {
                ChosenModel::Sherpa(model) => model.as_str(),
                ChosenModel::Ane(model) => model.as_str(),
            }
        }

        pub(crate) fn label(self) -> &'static str {
            match self {
                ChosenModel::Sherpa(model) => model.spec().label,
                ChosenModel::Ane(model) => model.label(),
            }
        }

        fn installed(self) -> bool {
            match self {
                ChosenModel::Sherpa(model) => stt::model_status(model, None).installed,
                ChosenModel::Ane(model) => ane::installed(model),
            }
        }

        /// Whether this build, on this Mac, can run the model.
        fn runnable(self) -> bool {
            match self {
                ChosenModel::Sherpa(model) => model.engine_available(),
                ChosenModel::Ane(model) => ane::supports(model),
            }
        }

        /// Whether the model hears the dictionary while it transcribes.
        fn hears_dictionary(self) -> bool {
            match self {
                ChosenModel::Sherpa(model) => model.takes_words(),
                ChosenModel::Ane(model) => model.boosts_dictionary() && ane::boost_installed(),
            }
        }

        /// Installed with every part the automatic download fetches: for
        /// Parakeet English the keyword spotter too
        /// (`model_auto_download::complete_install`).
        fn complete(self) -> bool {
            let needs_helper = matches!(self, ChosenModel::Ane(model) if model.boosts_dictionary());
            auto::complete_install(
                self.installed(),
                needs_helper,
                needs_helper && ane::boost_installed(),
            )
        }

        /// The whole download, in bytes (Parakeet English with its spotter).
        fn download_bytes(self) -> u64 {
            match self {
                ChosenModel::Sherpa(model) => model.spec().size_bytes,
                ChosenModel::Ane(model) if model.boosts_dictionary() => {
                    model.size_bytes() + ane::BOOST_BYTES
                }
                ChosenModel::Ane(model) => model.size_bytes(),
            }
        }

        fn dto(self, recommended: bool, multilingual: bool) -> ModelDto {
            let downloading = JOBS.lock().contains_key(self.as_str());
            let scope = choice::scope(self.as_str());
            match self {
                ChosenModel::Sherpa(model) => {
                    let status = stt::model_status(model, None);
                    ModelDto {
                        id: model.as_str(),
                        label: status.label,
                        size_bytes: status.size_bytes,
                        installed: status.installed,
                        downloading,
                        recommended,
                        multilingual,
                        hears_dictionary: model.takes_words(),
                        extra_bytes: None,
                        scope,
                        disk_bytes: status.installed.then(|| dir_size(&status.dir)),
                        removable: status.installed,
                    }
                }
                ChosenModel::Ane(model) => {
                    let installed = ane::installed(model);
                    let spotter = if model.boosts_dictionary() {
                        ane::BOOST_BYTES
                    } else {
                        0
                    };
                    // An install from before the spotter existed (or whose
                    // spotter download failed) is offered just the spotter.
                    let spotter_missing = model.boosts_dictionary() && !ane::boost_installed();
                    // FluidAudio's folder is not ours to measure; the
                    // listed sizes of the parts on disk.
                    let on_disk = model.size_bytes()
                        + if model.boosts_dictionary() && !spotter_missing {
                            ane::BOOST_BYTES
                        } else {
                            0
                        };
                    ModelDto {
                        id: model.as_str(),
                        label: model.label(),
                        size_bytes: model.size_bytes() + spotter,
                        installed,
                        downloading,
                        recommended,
                        multilingual,
                        hears_dictionary: self.hears_dictionary(),
                        extra_bytes: (installed && spotter_missing).then_some(ane::BOOST_BYTES),
                        scope,
                        disk_bytes: installed.then_some(on_disk),
                        removable: installed && ane::can_remove(),
                    }
                }
            }
        }
    }

    /// Total size of the files under `dir`.
    fn dir_size(dir: &std::path::Path) -> u64 {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return 0;
        };
        entries
            .flatten()
            .map(|entry| match entry.file_type() {
                Ok(kind) if kind.is_dir() => dir_size(&entry.path()),
                Ok(_) => entry.metadata().map_or(0, |meta| meta.len()),
                Err(_) => 0,
            })
            .sum()
    }

    /// What this build, on this Mac, can run.
    #[cfg(target_os = "macos")]
    fn engines() -> choice::Engines {
        choice::Engines {
            neural_engine: ane::available(),
            ultra: ane::supports(AneModel::Ultra),
            sherpa: LocalModelId::EnglishWords.engine_available(),
            whisper_small: LocalModelId::WhisperSmall.engine_available(),
            nemotron: ane::supports(AneModel::Nemotron),
            whisper_turbo: LocalModelId::WhisperTurbo.engine_available(),
        }
    }

    /// The model Settings marks "Recommended for multiple languages".
    #[cfg(target_os = "macos")]
    fn multilingual_model() -> Option<ChosenModel> {
        choice::multilingual_pick(engines()).and_then(ChosenModel::parse)
    }

    /// The model for several languages, when somebody probably speaks one that
    /// the model in use does not know (`transcription_choice::missing_language`).
    #[cfg(target_os = "macos")]
    pub(crate) fn more_languages<R: Runtime>(app: &AppHandle<R>) -> Option<super::MoreLanguages> {
        let in_use = chosen_model(app)?;
        let model = multilingual_model()
            .filter(|model| *model != in_use && !crate::model_catalog::hidden(model.as_str()))?;
        let (preferred, region) = crate::local::system_languages();
        let dictation = crate::dictation_language::current();
        let language =
            choice::missing_language(in_use.as_str(), &dictation, &preferred, region.as_deref())?;
        Some(super::MoreLanguages { language, size_mb: model.download_bytes() / 1_000_000 })
    }

    /// Uses it, and downloads it first when it is not here.
    #[cfg(target_os = "macos")]
    pub(crate) async fn use_more_languages(app: AppHandle) -> Result<(), String> {
        let Some(model) = multilingual_model() else {
            return Ok(());
        };
        if model.installed() {
            return set_engine(&app, model.as_str());
        }
        download(app, model.as_str().to_string()).await
    }

    /// Windows and Linux run neither Nemotron nor Whisper turbo.
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    fn multilingual_model() -> Option<ChosenModel> {
        None
    }

    /// The Mac's first preferred language, read once per launch: the
    /// default model depends on it (`transcription_choice::recommended`),
    /// and it is asked for on every Settings and status read.
    #[cfg(target_os = "macos")]
    fn mac_language() -> Option<&'static str> {
        static LANGUAGE: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
        LANGUAGE
            .get_or_init(crate::local::system_language)
            .as_deref()
    }

    /// The default model here: on the Mac by hardware and, on Apple
    /// silicon, the Mac's language (Parakeet Ultra for v3's languages other
    /// than English). The one that downloads by itself and that Settings
    /// marks Recommended.
    #[cfg(target_os = "macos")]
    fn recommended_model() -> Option<ChosenModel> {
        choice::recommended(engines(), mac_language()).and_then(ChosenModel::parse)
    }

    /// The model Windows Settings recommends, by the PC's language and
    /// whether it is low-end (`transcription_choice::recommended_windows`),
    /// the one that downloads by itself there. Linux runs the same CPU
    /// models, so it recommends the same way, by the user's locale (`LANG`
    /// and friends).
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    fn recommended_model() -> Option<ChosenModel> {
        let language = crate::local::system_language();
        ChosenModel::parse(choice::recommended_windows(language.as_deref(), super::pc::low_end()))
    }

    /// The model ids Settings lists, in order (`transcription_choice`).
    /// `in_use` is the model transcripts are written with now, when this
    /// build can run it.
    #[cfg(target_os = "macos")]
    fn listed(in_use: Option<&str>) -> Vec<String> {
        choice::listed(engines(), mac_language(), in_use)
    }

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    fn listed(in_use: Option<&str>) -> Vec<String> {
        let language = crate::local::system_language();
        choice::listed_windows(language.as_deref(), super::pc::low_end(), in_use)
    }

    pub(super) fn parse_engine(value: &str) -> Option<Option<ChosenModel>> {
        if value == APPLE {
            Some(None)
        } else {
            ChosenModel::parse(value).map(Some)
        }
    }

    fn stored_engine<R: Runtime>(app: &AppHandle<R>) -> Option<ChosenModel> {
        app.store(SETTINGS_STORE)
            .ok()
            .and_then(|store| store.get(ENGINE_STORE))
            .and_then(|value| value.as_str().and_then(parse_engine))
            .flatten()
    }

    /// The downloaded model to transcribe with, or `None` for Apple Speech.
    /// A chosen model that is no longer installed reads as Apple Speech.
    pub(crate) fn chosen_model<R: Runtime>(app: &AppHandle<R>) -> Option<ChosenModel> {
        stored_engine(app).filter(|model| model.installed())
    }

    /// Whether the model in use is one the user picked, rather than one the
    /// automatic download selected by itself.
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    pub(crate) fn model_chosen_by_user<R: Runtime>(app: &AppHandle<R>) -> bool {
        chosen_model(app).is_some() && !load_record(app).auto_selected
    }

    /// Whether the user picked an engine on this computer themselves, Apple
    /// Speech included (a stored engine the automatic download did not
    /// select). A picked model whose files are gone (removed, never
    /// finished, or left behind by an update) is no engine any more and
    /// does not count, so Clipy cloud takes over until a model is back.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(crate) fn engine_picked_by_user<R: Runtime>(app: &AppHandle<R>) -> bool {
        let stored = app
            .store(SETTINGS_STORE)
            .ok()
            .and_then(|store| store.get(ENGINE_STORE));
        let Some(stored) = stored else {
            return false;
        };
        let usable = match stored.as_str().and_then(parse_engine) {
            // Apple Speech is always there.
            Some(None) => true,
            Some(Some(model)) => model.installed(),
            // A value this version does not know.
            None => false,
        };
        usable && !load_record(app).auto_selected
    }

    pub(super) fn settings(app: &AppHandle) -> TranscriptionSettingsDto {
        // The engine transcripts are written with right now: a chosen model
        // that is no longer installed reads as Apple Speech, as in
        // `chosen_model`.
        let in_use = chosen_model(app);
        let recommended = recommended_model();
        let multilingual = multilingual_model();
        // The default model, the other models this Mac can run, then the
        // model in use when it is none of those (an earlier choice, now
        // hidden) and this build can still run it. Nobody is offered a
        // model this Mac cannot run.
        let models = listed(
            in_use
                .filter(|model| model.runnable())
                .map(ChosenModel::as_str),
        )
        .iter()
        .filter_map(|id| ChosenModel::parse(id))
        // Clipy's model catalog can take a model off the list; the one in
        // use stays.
        .filter(|model| Some(*model) == in_use || !crate::model_catalog::hidden(model.as_str()))
        .map(|model| model.dto(Some(model) == recommended, Some(model) == multilingual))
        .collect();
        TranscriptionSettingsDto {
            supported: true,
            engine: in_use.map_or(APPLE, ChosenModel::as_str).to_string(),
            models,
        }
    }

    fn store_engine<R: Runtime>(app: &AppHandle<R>, engine: &str) -> Result<(), String> {
        let store = app.store(SETTINGS_STORE).map_err(|e| e.to_string())?;
        store.set(ENGINE_STORE, serde_json::json!(engine));
        store.save().map_err(|e| e.to_string())
    }

    pub(super) fn set_engine(app: &AppHandle, engine: &str) -> Result<(), String> {
        let model = parse_engine(engine).ok_or_else(|| format!("Unknown engine: {engine}"))?;
        if let Some(model) = model {
            if !model.installed() {
                return Err("Download the model before choosing it.".into());
            }
        }
        ENGINE_CHOICES.fetch_add(1, Ordering::SeqCst);
        store_engine(app, engine)?;
        // The user's own choice from now on, even when it is the model the
        // automatic download selected (`engine_chosen`).
        if load_record(app).auto_selected {
            update_record(app, |record| record.auto_selected = false);
        }
        // The "now uses" notice and setup's step read the engine.
        emit_auto(app);
        Ok(())
    }

    /// Starts loading `model` so the transcription that follows (a take
    /// being spoken now) skips the load. Returns at once. A Neural Engine
    /// model unloads after a few idle minutes, so this also loads it, its
    /// keyword spotter and the boosting session for the saved dictionary.
    pub(crate) fn prewarm(model: ChosenModel, words: &[String]) {
        match model {
            ChosenModel::Sherpa(model) => stt::prewarm_local(model, None, words),
            #[allow(unreachable_patterns)]
            ChosenModel::Ane(model) => ane::prewarm(model, &ane_boost_terms()),
        }
    }

    /// How long a loaded model stays after its last use, for both engines
    /// (sherpa-onnx and whisper.cpp here, FluidAudio on the Neural Engine);
    /// `None` keeps it until the app quits. `model_keep_warm` decides.
    pub(crate) fn set_idle_unload(after: Option<Duration>) {
        stt::set_idle_unload(after);
        ane::set_idle_unload(after);
    }

    /// Frees the loaded CPU model (sherpa-onnx or whisper.cpp) now if no
    /// transcription is using it. A Neural Engine model is left to its own
    /// idle unload and the Mac's memory-pressure handling.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub(crate) fn unload_idle() -> bool {
        stt::unload_idle()
    }

    /// Frees the loaded CPU or Metal model for good, before the app quits,
    /// waiting up to `timeout`. Returns whether none is left.
    #[cfg(target_os = "macos")]
    pub(crate) fn release_for_exit(timeout: Duration) -> bool {
        stt::shutdown(timeout)
    }

    /// Boosting terms for Parakeet on the Neural Engine: the saved
    /// dictionary only. The boosting session is rebuilt whenever its terms
    /// change, so a take's names from the screen would rebuild it on almost
    /// every take, and that rebuild held some pastes for over ten seconds.
    /// Screen names still reach every transcript through the spelling pass.
    fn ane_boost_terms() -> Vec<crate::transcription_dictionary::rules::BoostTerm> {
        crate::transcription_dictionary::boost_terms(
            &crate::transcription_dictionary::saved_prompt_words(),
        )
    }

    /// Transcribes 16 kHz mono samples with `model`. Blocking; call it from
    /// the processing thread. `words` are the take's dictionary words
    /// (`transcription_dictionary::prompt_words`): `english-words` gets them
    /// as hotwords, the others ignore them (Parakeet English on the Neural
    /// Engine boosts the saved dictionary instead, `ane_boost_terms`), and
    /// every model's transcript still gets the spelling pass afterwards.
    /// When the engine was given the words, a word it repeats three or more
    /// times in a row is collapsed to one first (boosting can write a listed
    /// word over and over where nothing was said).
    pub(crate) fn transcribe(
        model: ChosenModel,
        pcm: &[f32],
        cancel: &AtomicBool,
        words: &[String],
    ) -> Result<stt::Transcript, String> {
        // The words the engine was pushed towards, if any.
        let (mut transcript, boosted): (stt::Transcript, Vec<String>) = match model {
            ChosenModel::Sherpa(model) => {
                let boosted = if model.takes_words() {
                    words.to_vec()
                } else {
                    Vec::new()
                };
                let started = Instant::now();
                let transcript = transcribe_sherpa(model, pcm, cancel, words)?;
                // Mostly the load when the model was not kept loaded.
                tracing::info!(
                    model = model.as_str(),
                    audio_ms = (pcm.len() as u64 * 1000) / stt::SAMPLE_RATE as u64,
                    total_ms = started.elapsed().as_millis() as u64,
                    "local model transcribed a take"
                );
                (transcript, boosted)
            }
            // The Swift side polls `cancel` itself.
            ChosenModel::Ane(model) => {
                let terms = ane_boost_terms();
                let boosted = if model.boosts_dictionary() && ane::boost_installed() {
                    terms.iter().map(|term| term.text.clone()).collect()
                } else {
                    Vec::new()
                };
                (ane::transcribe(model, pcm, cancel, &terms)?, boosted)
            }
        };
        if !boosted.is_empty() {
            collapse_repeated_words(&mut transcript, &boosted);
        }
        Ok(transcript)
    }

    /// Collapses a dictionary word repeated three or more times in a row
    /// (`term_runs`) and drops segments left with no text. The words are the
    /// spellings the engine writes: FluidAudio writes each term's text, and
    /// sherpa boosts each word as listed.
    fn collapse_repeated_words(transcript: &mut stt::Transcript, words: &[String]) {
        let mut texts: Vec<String> = transcript
            .segments
            .iter()
            .map(|segment| segment.text.clone())
            .collect();
        let removed =
            crate::transcription_dictionary::term_runs::collapse_term_runs(&mut texts, words);
        if removed == 0 {
            return;
        }
        for (segment, text) in transcript.segments.iter_mut().zip(texts) {
            segment.text = text;
        }
        transcript
            .segments
            .retain(|segment| !segment.text.trim().is_empty());
        tracing::info!(removed, "collapsed repeated dictionary words");
    }

    fn transcribe_sherpa(
        model: LocalModelId,
        pcm: &[f32],
        cancel: &AtomicBool,
        words: &[String],
    ) -> Result<stt::Transcript, String> {
        let words = if model.takes_words() { words } else { &[] };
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
            let result =
                stt::transcribe_local_with_words(pcm, model, None, words, &mut |_| {}, &token);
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
        /// Started by the automatic download, not a Download click.
        auto: bool,
        /// The last progress, as `f64` bits.
        fraction: AtomicU64,
    }

    static JOBS: parking_lot::Mutex<BTreeMap<&'static str, Arc<Job>>> =
        parking_lot::const_mutex(BTreeMap::new());

    pub(super) fn download_in_progress() -> bool {
        !JOBS.lock().is_empty()
    }

    pub(super) fn cancel(model: &str) {
        let Some(model) = ChosenModel::parse(model) else {
            return;
        };
        if let Some(job) = JOBS.lock().get(model.as_str()) {
            job.cancel.cancel();
        }
    }

    /// Start the download, or join the one already running for `model`.
    pub(super) async fn download(app: AppHandle, model: String) -> Result<(), String> {
        let model = ChosenModel::parse(&model).ok_or_else(|| format!("Unknown model: {model}"))?;
        let job = start_job(&app, model, false)?;
        wait_job(model, job.done.clone()).await
    }

    /// What an automatic download reports when the model came down without
    /// its dictionary helper; the run counts as failed and is retried.
    const HELPER_MISSING: &str =
        "The model downloaded, but its dictionary helper did not. Clipy tries again shortly.";

    /// What `start_job` answers an automatic start while a download the
    /// user asked for runs.
    const USER_DOWNLOAD_RUNNING: &str = "A download you started is running.";

    /// The running job for `model`, or a new one. A new download the user
    /// asked for counts as choosing an engine, so an automatic download
    /// still running never takes over from it; and an automatic one never
    /// starts while one the user asked for runs (checked under the same
    /// lock, so it cannot slip in between the decision and the start).
    fn start_job(app: &AppHandle, model: ChosenModel, automatic: bool) -> Result<Arc<Job>, String> {
        if matches!(model, ChosenModel::Ane(_)) && !model.runnable() {
            return Err(
                "Parakeet on the Neural Engine needs a Mac with Apple silicon on macOS 14 or later."
                    .into(),
            );
        }
        let mut jobs = JOBS.lock();
        if let Some(job) = jobs.get(model.as_str()) {
            return Ok(job.clone());
        }
        if automatic && jobs.values().any(|job| !job.auto) {
            return Err(USER_DOWNLOAD_RUNNING.into());
        }
        let (tx, rx) = watch::channel(None);
        let cancel = CancelToken::new();
        let job = Arc::new(Job {
            cancel: cancel.clone(),
            done: rx,
            auto: automatic,
            fraction: AtomicU64::new(0f64.to_bits()),
        });
        jobs.insert(model.as_str(), job.clone());
        if !automatic {
            ENGINE_CHOICES.fetch_add(1, Ordering::SeqCst);
        }
        let thread_app = app.clone();
        let thread_job = job.clone();
        let start = Start {
            // An automatic run that resumes after stopping between the
            // model and its spotter still selects the model at the end; a
            // Settings download that only adds the spotter never switches.
            was_installed: auto::installed_before_download(
                automatic,
                model.installed(),
                model.complete(),
            ),
            engine_choices: ENGINE_CHOICES.load(Ordering::SeqCst),
        };
        let spawned = std::thread::Builder::new()
            .name("clipy-model-download".into())
            .spawn(move || {
                if automatic {
                    lower_thread_priority();
                }
                run(thread_app, model, start, thread_job, tx)
            });
        if spawned.is_err() {
            jobs.remove(model.as_str());
            return Err("Could not start the download.".into());
        }
        Ok(job)
    }

    /// The automatic download runs below anything the user is doing: at
    /// utility QoS on macOS (the network transfer, sherpa-onnx's unpacking
    /// and Core ML's compile; the Swift side runs its task at the caller's
    /// QoS), in background mode on Windows (CPU and I/O priority both drop,
    /// as for Local processing in `local::native_windows`).
    fn lower_thread_priority() {
        #[cfg(target_os = "macos")]
        // SAFETY: Category 8 — FFI contract. Changes only the calling
        // thread's QoS class; the result is ignored (the download still
        // works at the default QoS).
        unsafe {
            libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_UTILITY, 0);
        }
        #[cfg(target_os = "windows")]
        // SAFETY: Category 8 — FFI contract. The pseudo-handle names this
        // thread and needs no release; background mode may only be set on
        // the calling thread, which is this download's own thread. The
        // result is ignored (the download still works at normal priority).
        unsafe {
            use windows::Win32::System::Threading::{
                GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN,
            };
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN);
        }
        #[cfg(target_os = "linux")]
        // SAFETY: Category 8 — FFI contract. On Linux the nice value is per
        // thread, and this tid is the calling thread, this download's own,
        // which never needs its priority back; the result is ignored (the
        // download still works at normal priority).
        unsafe {
            let _ = libc::setpriority(libc::PRIO_PROCESS, libc::gettid() as libc::id_t, 10);
        }
    }

    async fn wait_job(
        model: ChosenModel,
        mut done: watch::Receiver<Outcome>,
    ) -> Result<(), String> {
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

    fn progress(
        model: ChosenModel,
        state: &'static str,
        fraction: f64,
        error: Option<String>,
    ) -> ProgressDto {
        ProgressDto {
            model: model.as_str().to_string(),
            state,
            fraction,
            error,
        }
    }

    /// Downloads either kind of model. Errors are user-facing messages; a
    /// cancel reads "The download was cancelled." (the UI keys on it).
    fn fetch(
        model: ChosenModel,
        on_progress: &mut (dyn FnMut(f64) + Send),
        cancel: &CancelToken,
    ) -> Result<(), String> {
        const CANCELLED: &str = "The download was cancelled.";
        match model {
            ChosenModel::Sherpa(model) => stt::download_model(model, None, on_progress, cancel)
                .map(|_| ())
                .map_err(|error| match error {
                    SttError::Cancelled => CANCELLED.to_string(),
                    other => other.to_string(),
                }),
            ChosenModel::Ane(model) => ane::download(model, on_progress, cancel).map_err(|error| {
                if cancel.is_cancelled() {
                    CANCELLED.to_string()
                } else {
                    error
                }
            }),
        }
    }

    /// What a download needs to remember from when it started.
    struct Start {
        was_installed: bool,
        engine_choices: u64,
    }

    /// After a finished download: the model becomes the engine, unless it
    /// was installed already or an engine was chosen while it downloaded
    /// (`transcription_choice::select_after_download`). Selecting counts as
    /// a choice, so another download finishing later does not take over.
    /// True when it was selected.
    fn select_if_new<R: Runtime>(app: &AppHandle<R>, model: ChosenModel, start: &Start) -> bool {
        let chosen_meanwhile = ENGINE_CHOICES.load(Ordering::SeqCst) != start.engine_choices;
        if !choice::select_after_download(start.was_installed, chosen_meanwhile) {
            return false;
        }
        match store_engine(app, model.as_str()) {
            Ok(()) => {
                ENGINE_CHOICES.fetch_add(1, Ordering::SeqCst);
                tracing::info!(model = model.as_str(), "downloaded model selected");
                true
            }
            Err(error) => {
                tracing::warn!(
                    model = model.as_str(),
                    "downloaded model not selected: {error}"
                );
                false
            }
        }
    }

    fn run(
        app: AppHandle,
        model: ChosenModel,
        start: Start,
        job: Arc<Job>,
        tx: watch::Sender<Outcome>,
    ) {
        let cancel = job.cancel.clone();
        let mut last_sent: Option<Instant> = None;
        let result = fetch(
            model,
            &mut |fraction| {
                job.fraction.store(fraction.to_bits(), Ordering::Relaxed);
                if last_sent.is_none_or(|at| at.elapsed() >= PROGRESS_EVERY) {
                    last_sent = Some(Instant::now());
                    let _ = app.emit(
                        EVENT_PROGRESS,
                        progress(model, "downloading", fraction, None),
                    );
                }
            },
            &cancel,
        );
        let outcome = match result {
            Ok(()) => {
                // The native download can report success without the
                // optional helper (Parakeet English's keyword spotter). For
                // the automatic download that is not finished: the model is
                // usable and may still be selected, but the run fails so the
                // back-off fetches the helper again. A download from
                // Settings keeps the helper optional.
                let finish = auto::finish(job.auto, model.installed(), model.complete());
                // Before "installed" goes out, so Settings reads the new
                // engine when it refreshes. A retry that only adds the
                // helper finds the model selected already and changes
                // nothing (no second "now uses" notice).
                let selected =
                    stored_engine(&app) != Some(model) && select_if_new(&app, model, &start);
                if selected && auto_supported() {
                    update_record(&app, |record| {
                        // Who selected it: the automatic flow, or a download
                        // the user asked for.
                        record.auto_selected = job.auto;
                        if job.auto {
                            // The one-time "now uses" notice.
                            record.notice = Some(model.as_str().into());
                        }
                    });
                }
                let _ = app.emit(EVENT_PROGRESS, progress(model, "installed", 1.0, None));
                match finish {
                    auto::Finish::Complete => Ok(()),
                    auto::Finish::Incomplete => {
                        tracing::warn!(
                            model = model.as_str(),
                            "automatic model download finished without its helper; retrying later"
                        );
                        Err(HELPER_MISSING.to_string())
                    }
                }
            }
            Err(message) => {
                tracing::warn!(model = model.as_str(), "model download failed: {message}");
                let _ = app.emit(
                    EVENT_PROGRESS,
                    progress(model, "failed", 0.0, Some(message.clone())),
                );
                Err(message)
            }
        };
        JOBS.lock().remove(model.as_str());
        let _ = tx.send(Some(outcome));
        // Setup and the recorder's notice read the engine and the install
        // from this status; a download from Settings or setup's Download now
        // changes both without the scheduler.
        emit_auto(&app);
    }

    // ─── Remove model ───────────────────────────────────────────────────

    pub(super) fn remove(app: &AppHandle, model: &str) -> Result<(), String> {
        let model = ChosenModel::parse(model).ok_or_else(|| format!("Unknown model: {model}"))?;
        if JOBS.lock().contains_key(model.as_str()) {
            return Err("Cancel the download before removing the model.".into());
        }
        let in_use = chosen_model(app);
        let default_model = recommended_model();
        match model {
            ChosenModel::Sherpa(sherpa) => {
                let dir = stt::model_status(sherpa, None).dir;
                if dir.exists() {
                    std::fs::remove_dir_all(&dir)
                        .map_err(|e| format!("Could not remove the model: {e}"))?;
                }
            }
            ChosenModel::Ane(ane_model) => ane::remove(ane_model)?,
        }
        tracing::info!(model = model.as_str(), "transcription model removed");
        let removal = auto::after_remove(
            model.as_str(),
            in_use.map(ChosenModel::as_str),
            default_model.map(ChosenModel::as_str),
        );
        if removal.use_apple {
            ENGINE_CHOICES.fetch_add(1, Ordering::SeqCst);
            store_engine(app, APPLE)?;
        }
        // Only where it could ever start by itself (not Clipy Local).
        if removal.decline && auto_supported() {
            update_record(app, |record| {
                record.declined = true;
                record.notice = None;
            });
        }
        emit_auto(app);
        Ok(())
    }

    // ─── Automatic download of the default model ────────────────────────

    /// Whether the default model downloads by itself here: the official app
    /// on a platform in `model_auto_download::PLATFORMS` (macOS, Windows).
    /// Elsewhere the code below compiles but never starts, and the status
    /// reads unsupported, so setup and the recorder show nothing.
    fn auto_supported() -> bool {
        auto::supported_on(std::env::consts::OS, crate::edition::CLOUD)
    }

    /// Remembered in settings.json: whether it was declined, how many
    /// automatic attempts failed, and a "now uses" notice still to show.
    const AUTO_STORE: &str = "transcription_model_auto";

    #[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
    #[serde(rename_all = "camelCase", default)]
    struct Record {
        declined: bool,
        failures: u32,
        notice: Option<String>,
        /// The stored engine was selected by the automatic download itself,
        /// not by the user (`model_auto_download::engine_chosen_by_user`).
        auto_selected: bool,
    }

    fn load_record<R: Runtime>(app: &AppHandle<R>) -> Record {
        app.store(SETTINGS_STORE)
            .ok()
            .and_then(|store| store.get(AUTO_STORE))
            .and_then(|value| serde_json::from_value(value).ok())
            .unwrap_or_default()
    }

    fn update_record<R: Runtime>(app: &AppHandle<R>, change: impl FnOnce(&mut Record)) {
        let mut record = load_record(app);
        change(&mut record);
        let saved = app
            .store(SETTINGS_STORE)
            .map_err(|e| e.to_string())
            .and_then(|store| {
                store.set(
                    AUTO_STORE,
                    serde_json::to_value(&record).unwrap_or_default(),
                );
                store.save().map_err(|e| e.to_string())
            });
        if let Err(error) = saved {
            tracing::warn!("could not save the model download state: {error}");
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Phase {
        Idle,
        Waiting(auto::Wait),
        /// The last attempt failed; the next one is scheduled.
        Retrying,
        Downloading,
    }

    static PHASE: parking_lot::Mutex<Phase> = parking_lot::const_mutex(Phase::Idle);
    /// Why the running automatic download was stopped, when the app stopped
    /// it (a take began, the network turned costly) rather than the user.
    static PAUSED: parking_lot::Mutex<Option<auto::Wait>> = parking_lot::const_mutex(None);
    /// Setup's Transcription step asked for it: no launch delay, and it may
    /// run before setup is finished.
    static SETUP_ASKED: AtomicBool = AtomicBool::new(false);
    static NOTICE_HIDDEN: AtomicBool = AtomicBool::new(false);
    static STARTED: AtomicBool = AtomicBool::new(false);
    static WAKE: std::sync::OnceLock<tokio::sync::Notify> = std::sync::OnceLock::new();
    /// How often a running automatic download checks for a take or a costly
    /// network.
    const PAUSE_CHECK: Duration = Duration::from_secs(2);

    fn wake() -> &'static tokio::sync::Notify {
        WAKE.get_or_init(tokio::sync::Notify::new)
    }

    fn set_phase<R: Runtime>(app: &AppHandle<R>, phase: Phase) {
        let changed = {
            let mut current = PHASE.lock();
            let changed = *current != phase;
            *current = phase;
            changed
        };
        if changed {
            emit_auto(app);
        }
    }

    fn emit_auto<R: Runtime>(app: &AppHandle<R>) {
        let _ = app.emit(EVENT_AUTO, auto_status(app));
    }

    /// A recording or a Talk take is running.
    fn busy<R: Runtime>(app: &AppHandle<R>) -> bool {
        use tauri::Manager;
        app.state::<crate::recording::RecordingController>()
            .dto()
            .phase
            != crate::types::RecordingPhase::Idle
            || crate::talk::take_in_progress()
    }

    fn network() -> auto::Network {
        let cost = 0u8;
        match cost {
            1 => auto::Network::Normal,
            2 => auto::Network::Expensive,
            3 => auto::Network::Constrained,
            4 => auto::Network::Offline,
            _ => auto::Network::Unknown,
        }
    }

    /// Free space on the volume the models go to: the user's Library on
    /// macOS (both model folders), `%LOCALAPPDATA%` on Windows (where
    /// `clipy_local_stt::default_model_dir` puts them), the home folder on
    /// Linux.
    fn free_bytes() -> Option<u64> {
        #[cfg(target_os = "windows")]
        let base = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty())?;
        #[cfg(not(target_os = "windows"))]
        let base = std::env::var_os("HOME")?;
        fs2::available_space(std::path::Path::new(&base)).ok()
    }

    /// An engine stored by the user's own choice (Apple included). The
    /// default model stored by the automatic download itself does not
    /// count, so an install it left without its helper is retried
    /// (`model_auto_download::engine_chosen_by_user`).
    fn engine_chosen<R: Runtime>(app: &AppHandle<R>) -> bool {
        let Some(stored) = app
            .store(SETTINGS_STORE)
            .ok()
            .and_then(|store| store.get(ENGINE_STORE))
        else {
            return false;
        };
        // Any stored value counts; one that is not a model id never matches
        // the default.
        let stored = stored.as_str().unwrap_or(APPLE).to_string();
        auto::engine_chosen_by_user(
            Some(stored.as_str()),
            recommended_model().map(ChosenModel::as_str),
            load_record(app).auto_selected,
        )
    }

    pub(super) fn auto_status<R: Runtime>(app: &AppHandle<R>) -> AutoDownloadDto {
        let default_model = recommended_model();
        let record = load_record(app);
        let phase = *PHASE.lock();
        let engine = chosen_model(app)
            .map_or(APPLE, ChosenModel::as_str)
            .to_string();
        let job = default_model.and_then(|model| JOBS.lock().get(model.as_str()).cloned());
        let installed = default_model.is_some_and(ChosenModel::complete);
        let (state, reason) = match phase {
            Phase::Downloading => ("downloading", None),
            Phase::Waiting(wait) => (
                "waiting",
                Some(match wait {
                    auto::Wait::Busy => "busy",
                    auto::Wait::Network => "network",
                    auto::Wait::Disk => "disk",
                }),
            ),
            Phase::Retrying => ("waiting", Some("retry")),
            // "Now uses …" only once the model really transcribes: while
            // Clipy cloud still does (the model not yet warmed up and
            // checked, or too slow here) it is only the fallback.
            Phase::Idle
                if record.notice.is_some()
                    && record.notice.as_deref() == Some(engine.as_str())
                    && model_transcribes(app) =>
            {
                ("finished", None)
            }
            Phase::Idle => ("idle", None),
        };
        AutoDownloadDto {
            supported: auto_supported(),
            model: default_model.map(|model| AutoModelDto {
                id: model.as_str(),
                label: model.label(),
                size_bytes: model.download_bytes(),
            }),
            state,
            reason,
            started: STARTED.load(Ordering::SeqCst),
            gave_up: record.failures >= auto::MAX_FAILURES,
            downloading: job.is_some(),
            fraction: job.map_or(0.0, |job| {
                f64::from_bits(job.fraction.load(Ordering::Relaxed))
            }),
            installed,
            declined: record.declined,
            engine_chosen: engine_chosen(app),
            engine,
            hidden: NOTICE_HIDDEN.load(Ordering::SeqCst),
        }
    }

    /// Whether the model on the computer, not Clipy cloud, transcribes
    /// Dictate and Show now.

    fn model_transcribes<R: Runtime>(_app: &AppHandle<R>) -> bool {
        true
    }

    pub(super) fn start_auto(_app: &AppHandle) {
        if !auto_supported() {
            return;
        }
        SETUP_ASKED.store(true, Ordering::SeqCst);
        wake().notify_one();
    }

    pub(super) fn decline_auto(app: &AppHandle, use_apple: bool) -> Result<(), String> {
        update_record(app, |record| record.declined = true);
        if let Some(model) = recommended_model() {
            if let Some(job) = JOBS.lock().get(model.as_str()) {
                if job.auto {
                    job.cancel.cancel();
                }
            }
        }
        if use_apple {
            set_engine(app, APPLE)?;
        }
        emit_auto(app);
        Ok(())
    }

    pub(super) fn dismiss_notice(app: &AppHandle) {
        if load_record(app).notice.is_some() && *PHASE.lock() == Phase::Idle {
            update_record(app, |record| record.notice = None);
        } else {
            NOTICE_HIDDEN.store(true, Ordering::SeqCst);
        }
        emit_auto(app);
    }

    pub(super) fn spawn_auto(app: AppHandle) {
        if !auto_supported() {
            return;
        }
        // Start the network path monitor now, so the first decision has
        // macOS's answer.
        let _ = network();
        // Each launch gets fresh attempts: a run of failures (a flaky
        // network, a hotspot) must not stop it for good.
        if load_record(&app).failures > 0 {
            update_record(&app, |record| record.failures = 0);
        }
        tauri::async_runtime::spawn(auto_loop(app));
    }

    /// Looks every [`auto::RECHECK`] (or when setup asks) whether the
    /// default model should download now, and runs it.
    async fn auto_loop(app: AppHandle) {
        let mut delay = auto::LAUNCH_IDLE;
        loop {
            tokio::select! {
                _ = tokio::time::sleep(delay) => {}
                _ = wake().notified() => {}
            }
            delay = auto::RECHECK;
            // A new user gets it from setup's Transcription step; everyone
            // else once setup is behind them.
            if !SETUP_ASKED.load(Ordering::SeqCst) && !crate::onboarding::is_completed(&app) {
                continue;
            }
            let Some(model) = recommended_model() else {
                set_phase(&app, Phase::Idle);
                continue;
            };
            let record = load_record(&app);
            // Both job facts under one lock taken in its own statement: a
            // guard created inside the struct literal would live until the
            // end of the `let`, and `JOBS` is not reentrant.
            let (downloading, user_download) = {
                let jobs = JOBS.lock();
                (
                    jobs.contains_key(model.as_str()),
                    jobs.values().any(|job| !job.auto),
                )
            };
            let facts = auto::Facts {
                model: Some(model.as_str()),
                download_bytes: model.download_bytes(),
                // The complete install: a run stopped between the model and
                // its spotter is picked up again.
                installed: model.complete(),
                downloading,
                user_download,
                engine_chosen: engine_chosen(&app),
                declined: record.declined,
                failures: record.failures,
                busy: busy(&app),
                free_bytes: free_bytes(),
                network: network(),
            };
            match auto::decide(&facts) {
                auto::Decision::Skip(skip) => {
                    tracing::debug!(?skip, "automatic model download not needed");
                    set_phase(&app, Phase::Idle);
                }
                auto::Decision::Wait(wait) => set_phase(&app, Phase::Waiting(wait)),
                auto::Decision::Start => {
                    tracing::info!(model = model.as_str(), "automatic model download started");
                    NOTICE_HIDDEN.store(false, Ordering::SeqCst);
                    STARTED.store(true, Ordering::SeqCst);
                    set_phase(&app, Phase::Downloading);
                    let ended = run_auto(&app, model).await;
                    tracing::info!(
                        model = model.as_str(),
                        ?ended,
                        "automatic model download ended"
                    );
                    let after = auto::after(ended, record.failures);
                    if after.decline || after.count_failure {
                        update_record(&app, |record| {
                            record.declined |= after.decline;
                            if after.count_failure {
                                record.failures += 1;
                            }
                        });
                    }
                    set_phase(
                        &app,
                        match ended {
                            auto::Ended::Paused(wait) => Phase::Waiting(wait),
                            auto::Ended::Failed if after.retry_in.is_some() => Phase::Retrying,
                            _ => Phase::Idle,
                        },
                    );
                    if let Some(retry_in) = after.retry_in {
                        delay = retry_in;
                    }
                }
            }
        }
    }

    /// Runs one automatic download to its end, stopping it when a take
    /// begins or the network turns costly.
    async fn run_auto(app: &AppHandle, model: ChosenModel) -> auto::Ended {
        *PAUSED.lock() = None;
        let job = match start_job(app, model, true) {
            Ok(job) => job,
            Err(error) if error == USER_DOWNLOAD_RUNNING => return auto::Ended::Superseded,
            Err(error) => {
                tracing::warn!("automatic model download could not start: {error}");
                return auto::Ended::Failed;
            }
        };
        let mut done = job.done.clone();
        let result = loop {
            let current: Outcome = done.borrow().clone();
            if let Some(outcome) = current {
                break outcome;
            }
            tokio::select! {
                changed = done.changed() => {
                    if changed.is_err() {
                        let last: Outcome = done.borrow().clone();
                        break last
                            .unwrap_or_else(|| Err("The download stopped unexpectedly.".into()));
                    }
                }
                _ = tokio::time::sleep(PAUSE_CHECK) => {
                    if !job.cancel.is_cancelled() {
                        if let Some(wait) = auto::pause_running(busy(app), network()) {
                            *PAUSED.lock() = Some(wait);
                            job.cancel.cancel();
                        }
                    }
                }
            }
        };
        match result {
            Ok(()) => auto::Ended::Finished,
            Err(_) => match PAUSED.lock().take() {
                Some(wait) => auto::Ended::Paused(wait),
                None if job.cancel.is_cancelled() => auto::Ended::Cancelled,
                None => auto::Ended::Failed,
            },
        }
    }

    // ─── Ready: loaded, warmed up and fast enough ───────────────────────
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
mod imp {
    use tauri::AppHandle;

    use super::{AutoDownloadDto, TranscriptionSettingsDto};

    pub(super) fn settings(_app: &AppHandle) -> TranscriptionSettingsDto {
        TranscriptionSettingsDto {
            supported: false,
            engine: "apple".to_string(),
            models: Vec::new(),
        }
    }

    pub(super) fn set_engine(_app: &AppHandle, _engine: &str) -> Result<(), String> {
        Err(
            "Downloadable transcription models are available on macOS, Windows and Linux only."
                .into(),
        )
    }

    pub(super) async fn download(_app: AppHandle, _model: String) -> Result<(), String> {
        Err(
            "Downloadable transcription models are available on macOS, Windows and Linux only."
                .into(),
        )
    }

    pub(super) fn cancel(_model: &str) {}

    pub(super) fn download_in_progress() -> bool {
        false
    }

    pub(super) fn remove(_app: &AppHandle, _model: &str) -> Result<(), String> {
        Err(
            "Downloadable transcription models are available on macOS, Windows and Linux only."
                .into(),
        )
    }

    pub(super) fn auto_status(_app: &AppHandle) -> AutoDownloadDto {
        AutoDownloadDto {
            supported: false,
            model: None,
            state: "idle",
            reason: None,
            started: false,
            gave_up: false,
            downloading: false,
            fraction: 0.0,
            installed: false,
            declined: false,
            engine_chosen: false,
            engine: "apple".to_string(),
            hidden: false,
        }
    }

    pub(super) fn start_auto(_app: &AppHandle) {}

    pub(super) fn decline_auto(_app: &AppHandle, _use_apple: bool) -> Result<(), String> {
        Ok(())
    }

    pub(super) fn dismiss_notice(_app: &AppHandle) {}

    pub(super) fn spawn_auto(_app: AppHandle) {}
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use clipy_local_stt::LocalModelId;

    #[test]
    fn engines_parse() {
        use super::ChosenModel;
        use crate::parakeet_ane::AneModel;
        assert_eq!(super::imp::parse_engine("apple"), Some(None));
        assert_eq!(
            super::imp::parse_engine("english-fast"),
            Some(Some(ChosenModel::Sherpa(LocalModelId::EnglishFast)))
        );
        assert_eq!(
            super::imp::parse_engine("english-words"),
            Some(Some(ChosenModel::Sherpa(LocalModelId::EnglishWords)))
        );
        assert_eq!(
            super::imp::parse_engine("multilingual"),
            Some(Some(ChosenModel::Sherpa(LocalModelId::Multilingual)))
        );
        assert_eq!(
            super::imp::parse_engine("parakeet-ane-en"),
            Some(Some(ChosenModel::Ane(AneModel::English)))
        );
        assert_eq!(
            super::imp::parse_engine("parakeet-ane-multilingual"),
            Some(Some(ChosenModel::Ane(AneModel::Multilingual)))
        );
        assert_eq!(
            super::imp::parse_engine("parakeet-ane-ultra"),
            Some(Some(ChosenModel::Ane(AneModel::Ultra)))
        );
        assert_eq!(
            super::imp::parse_engine("whisper-small"),
            Some(Some(ChosenModel::Sherpa(LocalModelId::WhisperSmall)))
        );
        assert!(
            LocalModelId::WhisperSmall.engine_available(),
            "the Mac build carries whisper.cpp"
        );
        assert_eq!(super::imp::parse_engine("whisper-large"), None);
    }
}
