//! A second small model that can pick a control for Do, beside Apple's
//! (`on_device.rs`): "Gemma 4 E2B Skyfall", which was trained for just that
//! (`clipy_local_act::skyfall`). Everything it reads stays on the Mac.
//!
//! The person's choice: the app does not contain the model, and nothing is
//! downloaded or used until they press Download in Settings, Do. It runs only
//! on Apple silicon with macOS 27 and 16 GB of memory ([`runs_here`]); on
//! another Mac Settings says so in place of the button. The app is signed with
//! the hardened runtime, which refuses a library that was downloaded, so the
//! two small libraries that run it are bundled (`scripts/stage-do-model.mjs`,
//! `do-model.tauri.conf.json`), and a build without them never mentions this.
//!
//! While it is not loaded Apple's model is asked as before, and when it is
//! not sure or too slow the planner decides. It never decides what is safe.

use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use clipy_local_act::skyfall::{Answer, Files, News, Skyfall};
use clipy_local_act::{Controls, Picker, Picks, PICK_TIMEOUT};
use clipy_local_stt::{CancelToken, LocalModel, ModelFile, SttError};
use parking_lot::Mutex;
use serde::Serialize;
use tauri::{AppHandle, Emitter};

use super::ActSettingsDto;
use crate::i18n::{t, t_with};

const EVENT_PROGRESS: &str = "act-control-model-progress";
const LIBRARY: &str = "liblitert-lm.dylib";
const DISPATCH: &str = "libLiteRtDispatch_AppleCoreAI.dylib";
const APPLE_SILICON: bool = cfg!(all(target_os = "macos", target_arch = "aarch64"));
/// The dispatch library is built for it, and uses its Core AI.
const MACOS: u32 = 27;
/// The loaded model holds about 3 GB. On 8 GB that would push out the apps
/// that Do is working in.
const MEMORY: u64 = 16 << 30;
/// What the first start writes beside the model (about 1 GB), and some room.
const ROOM: u64 = 2_000_000_000;
/// The first start takes about half a minute.
const LET_GO: Duration = Duration::from_secs(40);

/// Pinned to one version of the file, as in Skyfall's `config/models.lock`.
static SPEC: LocalModel = LocalModel {
    id: "gemma-4-e2b-skyfall",
    label: "Gemma 4 E2B Skyfall",
    license: "Apache-2.0",
    attribution: "Kamil Pyć, https://huggingface.co/KamilPyc/gemma-4-E2B-skyfall-coreai, a fine-tune of Google's Gemma 4",
    version: "1.1",
    size_bytes: 3_193_123_456,
    resume: true,
    files: &[ModelFile {
        url: "https://huggingface.co/KamilPyc/gemma-4-E2B-skyfall-coreai/resolve/8d9ce5cb45c29009c2b47b0e5e83878f56d0c901/gemma-4-E2B-skyfall_coreai_4k.litertlm",
        sha256: "e843e31a6697bad728db5e8125efcf5c9b0e9a34a44e49db49f82829293d9232",
        path: "gemma-4-E2B-skyfall_coreai_4k.litertlm",
        bytes: 3_193_123_456,
        archive: None,
    }],
};

/// The folder with both libraries: in the app, or in a debug build where the
/// script put them.
fn libraries() -> Option<PathBuf> {
    let in_app = std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.join("../Frameworks")));
    let staged = cfg!(debug_assertions)
        .then(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/native-deps/do-model"));
    in_app
        .into_iter()
        .chain(staged)
        .find(|dir| dir.join(LIBRARY).is_file() && dir.join(DISPATCH).is_file())
}

fn can_run(apple_silicon: bool, macos: Option<&str>, memory: Option<u64>) -> bool {
    let major = macos.and_then(|v| v.trim().split('.').next()?.parse::<u32>().ok());
    apple_silicon && major.is_some_and(|v| v >= MACOS) && memory.is_some_and(|m| m >= MEMORY)
}

/// Whether this build has what runs it. Without that Settings is silent.
fn in_this_build() -> bool {
    static BUILT_IN: OnceLock<bool> = OnceLock::new();
    *BUILT_IN.get_or_init(|| APPLE_SILICON && libraries().is_some())
}

/// Whether this Mac and this build can run it. Looked up once.
fn runs_here() -> bool {
    static RUNS: OnceLock<bool> = OnceLock::new();
    *RUNS.get_or_init(|| {
        in_this_build()
            && can_run(
                APPLE_SILICON,
                crate::capture_health::operating_system_version().as_deref(),
                crate::recording_health::total_memory_bytes(),
            )
    })
}

/// The model file, when all of it is there. Its hash was checked before it
/// got its place.
fn installed() -> Option<PathBuf> {
    let status = clipy_local_stt::spec_status(&SPEC, None);
    let file = &SPEC.files[0];
    let path = status.dir.join(file.path);
    let whole = status.installed && std::fs::metadata(&path).is_ok_and(|m| m.len() == file.bytes);
    whole.then_some(path)
}

static MODEL: OnceLock<Skyfall> = OnceLock::new();

/// The model on its own thread. Nothing is loaded yet.
fn model() -> Option<&'static Skyfall> {
    let (file, libraries) = (installed()?, libraries()?);
    Some(MODEL.get_or_init(|| {
        let files = Files {
            library: libraries.join(LIBRARY),
            dispatch: libraries,
            // Goes with the model when that is removed.
            cache: file.with_file_name("litert-cache"),
            model: file,
        };
        Skyfall::new(files, |news| match news {
            News::Loaded(took) => tracing::info!(ms = took.as_millis() as u64, "Do: the control model is loaded"),
            News::LetGo => tracing::info!("Do: the control model is out of memory again"),
            News::Failed(why) => {
                // The comparison below has no log.
                #[cfg(test)]
                eprintln!("{why}");
                tracing::warn!("Do: the control model does not work, so it is left out: {why}");
            }
        })
    }))
}

/// This model first, and Apple's as long as this one is not loaded.
struct Both {
    own: &'static Skyfall,
    apple: Option<Picker>,
}

impl Picks for Both {
    fn ready(&self, controls: &Controls) {
        self.own.ready(controls);
        if let Some(apple) = self.apple.as_ref().filter(|_| !self.own.loaded()) {
            apple.0.ready(controls);
        }
    }

    fn pick(&self, controls: &Controls, said: &str) -> Option<u32> {
        match self.own.pick(controls, said, PICK_TIMEOUT) {
            Answer::Control(number) => Some(number),
            Answer::Unsure => None,
            Answer::NotReady => self.apple.as_ref()?.0.pick(controls, said),
        }
    }
}

/// Who picks a control: `apple`, unless the person turned this one on.
pub(super) fn picker(on: bool, apple: Option<Picker>) -> Option<Picker> {
    match model().filter(|_| on && runs_here()) {
        Some(own) => Some(Picker(std::sync::Arc::new(Both { own, apple }))),
        None => apple,
    }
}

/// Before the app quits, as with the speech models: the library still runs
/// threads of its own. False when it is still loading.
#[cfg(target_os = "macos")]
pub(crate) fn release_for_exit(wait: Duration) -> bool {
    MODEL.get().is_none_or(|model| model.let_go(wait))
}

/// Turned off: its memory is wanted back, but nobody waits for that.
pub(super) fn turned_off() {
    if let Some(model) = MODEL.get() {
        std::thread::spawn(|| model.let_go(LET_GO));
    }
}

// ---------- Settings ----------

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlModelDto {
    /// This Mac can run it. If not, the page says what it needs.
    runs: bool,
    on: bool,
    installed: bool,
    downloading: bool,
    /// What a stopped download left.
    kept_bytes: u64,
    size_bytes: u64,
}

/// None in a build without its libraries: then Settings does not mention it.
pub(super) fn dto(on: bool) -> Option<ControlModelDto> {
    if !in_this_build() {
        return None;
    }
    let runs = runs_here();
    let installed = installed().is_some();
    Some(ControlModelDto {
        runs,
        on: on && installed && runs,
        installed,
        downloading: downloading(),
        kept_bytes: clipy_local_stt::partial_bytes(&SPEC, None),
        size_bytes: SPEC.size_bytes,
    })
}

static DOWNLOAD: Mutex<Option<CancelToken>> = parking_lot::const_mutex(None);

pub(crate) fn downloading() -> bool {
    DOWNLOAD.lock().is_some()
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Progress {
    received: u64,
    total: u64,
}

/// Takes the one place for a download. The lock is free again after this:
/// the settings that the caller sends back read it too.
fn begins(cancel: &CancelToken) -> bool {
    let mut download = DOWNLOAD.lock();
    let free = download.is_none();
    if free {
        *download = Some(cancel.clone());
    }
    free
}

/// How much more has to be free for the download, if anything.
fn missing_room(free: Option<u64>, kept: u64) -> Option<u64> {
    let needed = (SPEC.size_bytes + ROOM).saturating_sub(kept);
    free.filter(|free| *free < needed).map(|free| needed - free)
}

/// Downloads the model and turns it on. The page calls it only from the
/// button under the words that say how large it is and what it does.
#[tauri::command]
pub async fn download_act_control_model(app: AppHandle) -> Result<ActSettingsDto, String> {
    if !runs_here() {
        return Err(t("errors.doControlModelUnsupported"));
    }
    let cancel = CancelToken::new();
    if !begins(&cancel) {
        return Ok(super::dto(&app));
    }
    let progress_app = app.clone();
    let result = tauri::async_runtime::spawn_blocking(move || fetch(&progress_app, &cancel)).await;
    *DOWNLOAD.lock() = None;
    let result = result.unwrap_or_else(|error| Err(SttError::Download(error.to_string()).to_string()));
    let _ = app.emit(super::EVENT_SETTINGS, ());
    if !result? {
        return Ok(super::dto(&app));
    }
    // The first start takes about half a minute. Better now than at a task.
    if let Some(model) = model() {
        model.ready(&Controls::default());
    }
    super::change_settings(&app, |stored| {
        stored.control_model = true;
        Ok(())
    })
}

/// Whether it is there now: false when the person stopped it.
fn fetch(app: &AppHandle, cancel: &CancelToken) -> Result<bool, String> {
    let failed = |reason: String| t_with("errors.doControlModelFailed", &[("reason", reason.as_str())]);
    let dir = clipy_local_stt::default_model_dir();
    std::fs::create_dir_all(&dir).map_err(|error| failed(error.to_string()))?;
    let kept = clipy_local_stt::partial_bytes(&SPEC, None);
    if let Some(more) = missing_room(fs2::available_space(&dir).ok(), kept) {
        let gigabytes = format!("{:.1}", more as f64 / 1e9 + 0.05);
        return Err(t_with("errors.doControlModelRoom", &[("gigabytes", gigabytes.as_str())]));
    }
    let mut last: Option<Instant> = None;
    let mut progress = |part: f64| {
        // It is told of every piece; the page needs a few a second.
        if part < 1.0 && last.is_some_and(|at| at.elapsed() < Duration::from_millis(200)) {
            return;
        }
        last = Some(Instant::now());
        let total = SPEC.size_bytes;
        let received = (part * total as f64) as u64;
        let _ = app.emit(EVENT_PROGRESS, Progress { received, total });
    };
    match clipy_local_stt::download_spec(&SPEC, None, &mut progress, cancel) {
        Ok(_) => Ok(true),
        Err(SttError::Cancelled) => Ok(false),
        Err(error) => Err(failed(error.to_string())),
    }
}

/// What is there by then stays, and the next download goes on from it.
#[tauri::command]
pub fn cancel_act_control_model_download() {
    if let Some(cancel) = DOWNLOAD.lock().as_ref() {
        cancel.cancel();
    }
}

/// Deletes the model, what its first start made, and a stopped download.
#[tauri::command]
pub async fn remove_act_control_model(app: AppHandle) -> Result<ActSettingsDto, String> {
    if super::running() {
        return Err(t("errors.doRunning"));
    }
    let settings = super::change_settings(&app, |stored| {
        stored.control_model = false;
        Ok(())
    });
    let removed = tauri::async_runtime::spawn_blocking(|| {
        if let Some(model) = MODEL.get() {
            model.let_go(LET_GO);
        }
        clipy_local_stt::remove_spec(&SPEC, None)
    });
    match removed.await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => return Err(error.to_string()),
        Err(error) => return Err(error.to_string()),
    }
    settings?;
    let _ = app.emit(super::EVENT_SETTINGS, ());
    Ok(super::dto(&app))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_download_does_not_wait_for_the_first() {
        assert!(begins(&CancelToken::new()));
        assert!(!begins(&CancelToken::new()));
        // Would wait forever if the place were still locked.
        assert!(downloading());
        *DOWNLOAD.lock() = None;
        assert!(!downloading());
    }

    #[test]
    fn it_needs_apple_silicon_macos_27_and_16_gb() {
        let gb = |n: u64| Some(n << 30);
        assert!(can_run(true, Some("27.0"), gb(16)));
        assert!(can_run(true, Some("28.1.2\n"), gb(64)));
        assert!(!can_run(false, Some("27.0"), gb(32)));
        assert!(!can_run(true, Some("26.5"), gb(32)));
        assert!(!can_run(true, Some("27.0"), gb(8)));
        assert!(!can_run(true, None, gb(32)));
        assert!(!can_run(true, Some("27.0"), None));
    }

    #[test]
    fn the_file_is_pinned() {
        let [file] = SPEC.files else { panic!("one file") };
        assert_eq!(file.bytes, SPEC.size_bytes);
        assert_eq!(file.sha256.len(), 64);
        // One version of the repository, not whatever is there now.
        let version = file.url.split("/resolve/").nth(1).unwrap();
        assert!(version.split('/').next().is_some_and(|v| v.len() == 40));
        assert!(file.url.ends_with(file.path));
    }

    #[test]
    fn a_download_needs_room_for_the_rest_of_it() {
        assert_eq!(missing_room(Some(6_000_000_000), 0), None);
        assert_eq!(missing_room(Some(5_000_000_000), 0), Some(193_123_456));
        assert_eq!(missing_room(Some(5_000_000_000), 1_000_000_000), None);
        // Not known: the download itself says when the disk is full.
        assert_eq!(missing_room(None, 0), None);
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn elsewhere_it_is_not_there_and_not_mentioned() {
        assert_eq!(dto(true), None);
        assert!(picker(true, None).is_none());
    }

    /// Both small models on the same 27 questions: right answers, wrong ones
    /// and times. `pnpm bench:do-model` runs it (`scripts/bench-do-model.sh`).
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "needs the model, and a Mac that can run it"]
    fn both_small_models_side_by_side() {
        if installed().is_none() && std::env::var_os("CLIPY_DO_MODEL_DOWNLOAD").is_some() {
            println!("Downloading {} (3.2 GB)", SPEC.label);
            let mut shown = 0;
            let mut progress = |part: f64| {
                let percent = (part * 100.0) as u32;
                if percent >= shown + 5 {
                    shown = percent;
                    println!("{percent} %");
                }
            };
            clipy_local_stt::download_spec(&SPEC, None, &mut progress, &CancelToken::new()).unwrap();
        }
        assert!(
            runs_here(),
            "needs Apple silicon, macOS {MACOS}, 16 GB of memory and the libraries (scripts/stage-do-model.mjs)"
        );
        let own = model().expect("the model is not downloaded: pnpm bench:do-model --download");
        let start = Instant::now();
        own.ready(&Controls::default());
        while !own.loaded() {
            assert!(start.elapsed() < Duration::from_secs(180), "it did not load, see above");
            std::thread::sleep(Duration::from_millis(20));
        }
        println!("{} loaded in {:.1?}", SPEC.label, start.elapsed());

        let file = include_str!("../../crates/clipy-local-act/tests/fixtures/pick-cases.json");
        let file: serde_json::Value = serde_json::from_str(file).unwrap();
        let apple = crate::act::on_device::picker();
        if apple.is_none() {
            println!("Apple's model is not here (Apple Intelligence is off)");
        }
        // Long enough to see how long it takes. Do itself waits PICK_TIMEOUT.
        let wait = Duration::from_secs(10);
        for (name, asks) in [("Apple's model", 0), (SPEC.label, 1)] {
            if asks == 0 && apple.is_none() {
                continue;
            }
            println!("\n{name}");
            let (mut right, mut wrong, mut nothing, mut late) = (0, 0, 0, 0);
            let mut times = Vec::new();
            for case in file["cases"].as_array().unwrap() {
                let rows = file["screens"][case["screen"].as_str().unwrap()].as_array().unwrap();
                let controls = Controls(
                    rows.iter()
                        .zip(1..)
                        .map(|(row, number)| clipy_local_act::Control {
                            number,
                            role: row[0].as_str().unwrap().into(),
                            name: row[1].as_str().unwrap().into(),
                        })
                        .collect(),
                );
                let said = case["said"].as_str().unwrap();
                // As when the Do key goes down and the person still speaks.
                match &apple {
                    Some(apple) if asks == 0 => apple.0.ready(&controls),
                    _ => own.ready(&controls),
                }
                std::thread::sleep(Duration::from_millis(1500));
                let start = Instant::now();
                let picked = match &apple {
                    Some(apple) if asks == 0 => apple.0.pick(&controls, said),
                    _ => match own.pick(&controls, said, wait) {
                        Answer::Control(number) => Some(number),
                        _ => None,
                    },
                };
                let took = start.elapsed();
                times.push(took);
                late += usize::from(took > PICK_TIMEOUT);
                let name = |n: u32| controls.0.iter().find(|c| c.number == n).map(|c| c.name.as_str());
                let (picked, means) = (picked.and_then(name), case["means"].as_str());
                let verdict = if picked == means {
                    right += 1;
                    "right"
                } else if picked.is_none() {
                    nothing += 1;
                    "none "
                } else {
                    wrong += 1;
                    "WRONG"
                };
                println!("{verdict} {:>5} ms  {said:?}: {picked:?}, meant {means:?}", took.as_millis());
            }
            times.sort();
            println!(
                "{name}: {right} right, {wrong} wrong, {nothing} left to the planner; median {:?}, slowest {:?}, {late} later than the {PICK_TIMEOUT:?} that Do waits",
                times[times.len() / 2],
                times[times.len() - 1],
            );
        }
        assert!(own.let_go(LET_GO), "it did not let go of its memory");
    }
}
