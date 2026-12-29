//! Quitting with a recording or an upload still in flight.
//!
//! The tray's Quit item goes through `AppHandle::exit`, which raises
//! `RunEvent::ExitRequested`. On macOS, Cmd-Q, the Dock menu and a logout end
//! the app through AppKit instead, which raises only `RunEvent::Exit`, when it
//! is too late to save anything. `install_quit_guard` turns those into the
//! same request while there is work to finish.
//!
//! A take still being captured is stopped first, the way the Stop button does
//! it: the mixer holds the last seconds of sound (and the video beside them)
//! until then, and a Local take has no record of itself to retry from. The
//! upload that would follow is not waited for; the file is on disk under
//! `recordings/<id>.mp4` and the recovery scan finds it. Then the quit is
//! reported. Both steps are bounded: a quit must not wait on the network.

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::Duration;

use tauri::{AppHandle, Manager, Runtime};

use crate::recording::RecordingController;
use crate::telemetry::{self, Event};
use crate::types::RecordingPhase;

/// How long a quit may wait for the report. Long enough for one request on a
/// working connection, short enough that nobody perceives it.
const EXIT_REPORT_BUDGET: Duration = Duration::from_millis(1200);

/// How long a quit may wait for the take to be saved. It normally takes about
/// a second; this only bounds a capture that will not stop.
const SAVE_TAKE_BUDGET: Duration = Duration::from_secs(15);
const CANCEL_COUNTDOWN_BUDGET: Duration = Duration::from_secs(3);

/// Where a deferred quit is: not asked for, finishing the work, or done and
/// free to go.
const NOT_QUITTING: u8 = 0;
const FINISHING: u8 = 1;
const FINISHED: u8 = 2;
static QUIT: AtomicU8 = AtomicU8::new(NOT_QUITTING);

/// Whether the capture has not been sealed yet.
fn capturing(phase: RecordingPhase) -> bool {
    matches!(
        phase,
        RecordingPhase::Recording | RecordingPhase::Paused | RecordingPhase::Stopping
    )
}

/// Whether AppKit has to wait before ending the app. Only for a take: an
/// upload that has to be started again anyway must not cancel a logout.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn terminate_must_wait(quit: u8, phase: RecordingPhase) -> bool {
    quit == FINISHING
        || (quit == NOT_QUITTING && (capturing(phase) || phase == RecordingPhase::Countdown))
}

/// Called when the app is asked to quit. Returns true when the quit has to
/// wait: the caller must hold it back, and this asks again once the take is
/// saved and the report is sent, or their budgets run out.
///
/// A second quit while the first is finishing waits too: letting it through
/// would lose the footage the first one is saving.
pub fn defer_exit_for_work_in_flight<R: Runtime>(app: &AppHandle<R>, code: Option<i32>) -> bool {
    // `prevent_exit` is ignored for a restart, and restart-to-update is
    // already gated on nothing being in flight.
    if code == Some(tauri::RESTART_EXIT_CODE) {
        return false;
    }
    match QUIT.load(Ordering::SeqCst) {
        FINISHING => return true,
        FINISHED => return false,
        _ => {}
    }
    let Some(controller) = app.try_state::<RecordingController>() else {
        return false;
    };

    let state = controller.dto();
    let stage = match state.phase {
        RecordingPhase::Countdown | RecordingPhase::Recording | RecordingPhase::Paused => {
            "recording"
        }
        RecordingPhase::Stopping => "stopping",
        RecordingPhase::Uploading => "upload",
        // A detached Studio upload keeps running after the phase is back to
        // Idle, so the phase alone is not the whole answer.
        RecordingPhase::Idle if controller.upload_in_flight() => "upload",
        RecordingPhase::Idle => return false,
    };

    if QUIT.swap(FINISHING, Ordering::SeqCst) != NOT_QUITTING {
        return true;
    }

    let event = Event::new(telemetry::RECORDING_ABANDONED)
        .maybe_recording(state.recording_id.as_deref())
        .stage(stage)
        .reason("app_quit");
    let elapsed = state.elapsed_ms;

    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if capturing(state.phase) {
            save_take(&app, state.phase).await;
        } else if state.phase == RecordingPhase::Countdown {
            cancel_countdown(&app, state.recording_id.as_deref()).await;
        }
        let event = match elapsed {
            Some(ms) => event.elapsed_ms(ms),
            None => event,
        };
        telemetry::send_bounded(&app, event, EXIT_REPORT_BUDGET).await;
        QUIT.store(FINISHED, Ordering::SeqCst);
        app.exit(code.unwrap_or(0));
    });
    true
}

/// Nothing is recorded yet: end the countdown so no capture starts during the
/// quit, and remove the empty folder a Local take made.
async fn cancel_countdown<R: Runtime>(app: &AppHandle<R>, recording_id: Option<&str>) {
    let cancelled = tokio::time::timeout(CANCEL_COUNTDOWN_BUDGET, async {
        app.state::<RecordingController>().cancel(app).await?;
        match recording_id.map(|id| crate::local::directory(app, id)) {
            Some(Ok(dir)) => crate::local::discard(app, dir).await,
            _ => Ok(()),
        }
    })
    .await;
    if !matches!(cancelled, Ok(Ok(()))) {
        tracing::warn!("the countdown was not cleaned up before quitting");
    }
}

/// Stops the take and waits until its file is complete.
async fn save_take<R: Runtime>(app: &AppHandle<R>, phase: RecordingPhase) {
    if phase != RecordingPhase::Stopping {
        let app = app.clone();
        // On its own task: for a cloud take `stop` goes on to upload, which
        // the quit does not wait for.
        tauri::async_runtime::spawn(async move {
            if let Err(error) = app.state::<RecordingController>().stop(&app).await {
                tracing::warn!("stopping the take before quitting failed: {error:#}");
            }
        });
    }
    let saved = tokio::time::timeout(SAVE_TAKE_BUDGET, async {
        while capturing(app.state::<RecordingController>().dto().phase) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    match saved {
        Ok(()) => tracing::info!("the take was saved before quitting"),
        Err(_) => tracing::warn!("quitting before the take could be saved"),
    }
}

/// Answers `applicationShouldTerminate:`, which tao leaves out of its app
/// delegate, so Cmd-Q, the Dock's Quit and a logout ask before they end a
/// recording. With no take in progress AppKit carries on as before. Otherwise
/// this quit is cancelled and Clipy quits by itself when the work is done; a
/// logout stops there and has to be asked for again.
///
/// Main thread only, once the event loop's delegate exists.
#[cfg(target_os = "macos")]
pub fn install_quit_guard(app: &AppHandle) {
    use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
    use objc2::{class, msg_send, sel};
    use std::sync::OnceLock;

    static APP: OnceLock<AppHandle> = OnceLock::new();
    const TERMINATE_CANCEL: usize = 0;
    const TERMINATE_NOW: usize = 1;

    extern "C-unwind" fn should_terminate(
        _delegate: *mut AnyObject,
        _selector: Sel,
        _sender: *mut AnyObject,
    ) -> usize {
        let Some(app) = APP.get() else {
            return TERMINATE_NOW;
        };
        let phase = app
            .try_state::<RecordingController>()
            .map_or(RecordingPhase::Idle, |controller| controller.dto().phase);
        if terminate_must_wait(QUIT.load(Ordering::SeqCst), phase)
            && defer_exit_for_work_in_flight(app, None)
        {
            TERMINATE_CANCEL
        } else {
            TERMINATE_NOW
        }
    }

    if APP.set(app.clone()).is_err() {
        return;
    }
    // SAFETY: on the main thread. The class is the live delegate's own, and
    // the implementation matches the type encoding given for it:
    // NSUInteger (id, SEL, NSApplication *).
    let added = unsafe {
        let application: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let delegate: *mut AnyObject = msg_send![application, delegate];
        let Some(delegate) = delegate.as_ref() else {
            tracing::warn!("no app delegate; Cmd-Q will not wait for a recording");
            return;
        };
        let class: *const AnyClass = delegate.class();
        let implementation = std::mem::transmute::<
            extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject) -> usize,
            Imp,
        >(should_terminate);
        objc2::ffi::class_addMethod(
            class.cast_mut(),
            sel!(applicationShouldTerminate:),
            implementation,
            c"Q@:@".as_ptr(),
        )
    };
    if !added.as_bool() {
        tracing::warn!("the app delegate already answers applicationShouldTerminate:");
    }
}

/// Whether the exit under way is a restart, from `ExitRequested`'s code.
static RESTARTING: AtomicBool = AtomicBool::new(false);

pub fn note_exit_code(code: Option<i32>) {
    RESTARTING.store(code == Some(tauri::RESTART_EXIT_CODE), Ordering::SeqCst);
}

/// How long a quit waits for the speech model to be freed. A decode under way
/// stops at once; only a model still loading takes longer.
#[cfg(target_os = "macos")]
const MODEL_RELEASE_BUDGET: Duration = Duration::from_secs(3);

/// Frees the loaded speech model, last thing before the process exits.
///
/// whisper.cpp keeps its Metal device in a C++ static whose destructor aborts
/// when a model still holds GPU memory at `exit()`, so with a model kept warm
/// for dictation every quit ended in a crash report. When the model cannot be
/// freed in time (it is still loading), the process ends without running
/// those destructors; a restart keeps the normal exit, which is what starts
/// the new process. Everything that has to be saved was saved before this.
/// The model that picks controls for Do goes the same way.
#[cfg(target_os = "macos")]
pub fn release_speech_model() {
    // Both are asked, also when the first one is busy.
    let controls = crate::act::control_model::release_for_exit(MODEL_RELEASE_BUDGET);
    if crate::transcription_models::release_for_exit(MODEL_RELEASE_BUDGET) && controls {
        return;
    }
    let restarting = RESTARTING.load(Ordering::SeqCst);
    tracing::warn!(restarting, "a model was still busy at quit");
    if !restarting {
        // SAFETY: ends the process at once; nothing runs after it.
        unsafe { libc::_exit(0) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_restart_is_never_deferred() {
        // Guards the one case where `prevent_exit` is ignored: deferring there
        // would drop the exit on the floor instead of delaying it.
        assert_eq!(tauri::RESTART_EXIT_CODE, i32::MAX);
    }

    #[test]
    fn a_quit_waits_until_the_capture_is_sealed() {
        use RecordingPhase::*;
        for phase in [Recording, Paused, Stopping] {
            assert!(capturing(phase), "{phase:?}");
        }
        // The upload after a cloud take is not waited for.
        for phase in [Idle, Countdown, Uploading] {
            assert!(!capturing(phase), "{phase:?}");
        }
    }

    #[test]
    fn only_a_take_holds_back_a_logout() {
        use RecordingPhase::*;
        for phase in [Countdown, Recording, Paused, Stopping] {
            assert!(terminate_must_wait(NOT_QUITTING, phase), "{phase:?}");
            // Saved, or out of time: the next request goes through.
            assert!(!terminate_must_wait(FINISHED, phase), "{phase:?}");
        }
        for phase in [Idle, Uploading] {
            assert!(!terminate_must_wait(NOT_QUITTING, phase), "{phase:?}");
        }
        // A second Cmd-Q while the first is still saving.
        assert!(terminate_must_wait(FINISHING, Uploading));
    }
}
