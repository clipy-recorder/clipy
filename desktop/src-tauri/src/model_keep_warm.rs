//! Keeps the on-device transcription model ready for someone who dictates,
//! the way dictation apps such as VoiceInk do: the model stays loaded
//! instead of being dropped after a few idle minutes, and it is loaded again
//! in the background a few seconds after launch and after the computer
//! wakes, so the first dictation after a break does not wait for it.
//!
//! Before this, the model went after five idle minutes on the Mac (three on
//! Windows and Linux) and was loaded again only when the Dictate key went
//! down. A short dictation ended before that load did, so it waited for the
//! rest of it: about 1.5 to 3 s on a laptop CPU, and longer for Parakeet on
//! the Neural Engine when Core ML had to rebuild its compiled cache.
//!
//! Only for someone who dictated in the last [`RECENT_MS`] (the dictation
//! history, `dictation_history`): someone who only records keeps the old
//! five-minute unload, so ~0.5 GB is not held for transcripts that are not
//! waited on. On the Mac critical memory pressure still drops the model
//! while nothing is transcribing (`ClipyParakeet.swift`); the next
//! dictation loads it again.
//!
//! On Windows and Linux the model is kept only where dictation runs on it
//! (since 1.1.103, after a 16 GB Windows PC held Parakeet English,
//! about 660 MB, through a cloud recording at about 1 GB of process
//! memory). When dictation goes to Clipy cloud or the user's own key the
//! model is only the fallback: it gets the five-minute unload, and it is
//! unloaded as soon as a recording starts ([`recording_started`]), since
//! that take is transcribed elsewhere. Someone who dictates on the PC keeps
//! it loaded through recordings too, so their dictation is never slower.
//!
//! Sleep is noticed without any platform API: a thread ticks every
//! [`TICK`], and when the wall clock moved much more than that between two
//! ticks the computer was asleep (a clock change does the same, and only
//! costs a load that was not needed).

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use tauri::{AppHandle, Manager};

use crate::dictation_history::{now_ms, DictationHistory};

/// A dictation this recent keeps the model loaded.
const RECENT_MS: i64 = 14 * 24 * 60 * 60 * 1000;
/// The idle unload for everyone else: what the Mac always had.
const IDLE_WHEN_NOT_DICTATING: Duration = Duration::from_secs(5 * 60);
/// Waited before loading after launch or wake, as VoiceInk does, so the
/// load does not compete with the app starting or the system resuming.
const SETTLE: Duration = Duration::from_secs(3);
/// How often the wake check runs.
const TICK: Duration = Duration::from_secs(30);
/// More wall-clock time than this beyond a tick means the computer slept.
const SLEPT: Duration = Duration::from_secs(60);

/// Whether the model is being kept loaded now, so a dictation does not
/// tell the engines again.
static KEEPING: AtomicBool = AtomicBool::new(false);

/// Starts the launch load and the wake check. Call once, from setup.
pub(crate) fn spawn(app: AppHandle) {
    let spawned = std::thread::Builder::new()
        .name("clipy-model-keep-warm".into())
        .spawn(move || {
            std::thread::sleep(SETTLE);
            refresh(&app, "launch");
            let mut last = SystemTime::now();
            loop {
                std::thread::sleep(TICK);
                let now = SystemTime::now();
                let passed = now.duration_since(last).unwrap_or_default();
                last = now;
                if slept(passed) {
                    std::thread::sleep(SETTLE);
                    refresh(&app, "wake");
                    last = SystemTime::now();
                }
            }
        });
    if let Err(error) = spawned {
        tracing::warn!("the transcription model keep-warm thread did not start: {error}");
    }
}

/// A take was just dictated: keep the model it used loaded from now on,
/// where this computer keeps one at all ([`worth_keeping`]).
pub(crate) fn dictated(app: &AppHandle) {
    if !worth_keeping(app) {
        if KEEPING.swap(false, Ordering::SeqCst) {
            crate::transcription_models::set_idle_unload(Some(IDLE_WHEN_NOT_DICTATING));
        }
        return;
    }
    if !KEEPING.swap(true, Ordering::SeqCst) {
        crate::transcription_models::set_idle_unload(None);
    }
}

/// Windows and Linux: a recording just started. A model kept only as the
/// fallback for Clipy cloud is unloaded now instead of after five idle
/// minutes; a model someone dictates with is left loaded. A dictation
/// during the take loads it again if it needs it.
#[cfg(any(target_os = "windows", target_os = "linux"))]
pub(crate) fn recording_started() {
    if !KEEPING.load(Ordering::SeqCst) && crate::transcription_models::unload_idle() {
        tracing::info!("unloaded the fallback transcription model for the recording");
    }
}

/// Applies the unload rule for this user, and for someone who dictates
/// loads the model in the background.
fn refresh(app: &AppHandle, after: &'static str) {
    let latest = app
        .try_state::<DictationHistory>()
        .and_then(|history| history.latest_at());
    let keep = dictated_recently(latest, now_ms()) && worth_keeping(app);
    KEEPING.store(keep, Ordering::SeqCst);
    crate::transcription_models::set_idle_unload((!keep).then_some(IDLE_WHEN_NOT_DICTATING));
    if keep {
        tracing::info!(
            after,
            "loading the transcription model ahead of the next dictation"
        );
        crate::talk::prewarm_model(app);
    }
}

/// Whether this computer keeps a model loaded for someone who dictates.
/// Windows and Linux: only when dictation runs on it, not when it goes to
/// Clipy cloud or the user's own key. The Mac keeps its rule (Apple Speech
/// and the Neural Engine, with FluidAudio dropping the model under memory
/// pressure).
#[cfg(any(target_os = "windows", target_os = "linux"))]
fn worth_keeping(app: &AppHandle) -> bool {
    keeps_model(crate::local::cloud_dictation_ready(app))
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
fn worth_keeping(_app: &AppHandle) -> bool {
    true
}

#[cfg_attr(not(any(target_os = "windows", target_os = "linux")), allow(dead_code))]
fn keeps_model(dictation_in_cloud: bool) -> bool {
    !dictation_in_cloud
}

fn dictated_recently(latest_at: Option<i64>, now_ms: i64) -> bool {
    latest_at.is_some_and(|at| now_ms.saturating_sub(at) <= RECENT_MS)
}

fn slept(passed: Duration) -> bool {
    passed > TICK + SLEPT
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dictation_in_the_last_two_weeks_keeps_the_model() {
        let now = 1_800_000_000_000;
        let day = 24 * 60 * 60 * 1000;
        assert!(dictated_recently(Some(now - day), now));
        assert!(dictated_recently(Some(now - 14 * day), now));
        assert!(!dictated_recently(Some(now - 15 * day), now));
        assert!(!dictated_recently(None, now));
    }

    #[test]
    fn the_model_is_kept_only_when_dictation_runs_on_it() {
        assert!(keeps_model(false));
        // Clipy cloud or the user's own key transcribes: the model is only the fallback.
        assert!(!keeps_model(true));
    }

    #[test]
    fn only_a_long_gap_between_ticks_reads_as_sleep() {
        assert!(!slept(TICK));
        assert!(!slept(TICK + Duration::from_secs(20)));
        assert!(slept(TICK + Duration::from_secs(61)));
        assert!(slept(Duration::from_secs(2 * 60 * 60)));
    }
}
