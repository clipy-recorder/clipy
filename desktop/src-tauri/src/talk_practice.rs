//! Setup's hands-on lesson for Clipy Show and Clipy Talk. While the lesson is
//! on screen, a real take started with its key ends in the setup window
//! instead of being pasted: same key, microphone and transcription, but
//! nothing touches the clipboard or the dictation history, and a Show take is
//! discarded once its words are read.

use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{AppHandle, Emitter, Manager};

use crate::talk::TalkKind;

const SETUP_LABEL: &str = "onboarding";
const EVENT: &str = "talk-practice";

/// The kind of take the step on screen teaches.
static LESSON: parking_lot::Mutex<Option<TalkKind>> = parking_lot::Mutex::new(None);
/// The lesson the take running now belongs to. It outlives its step: skipped
/// while the words are still coming, the take is still consumed here, and is
/// never pasted or taken for an attempt at the next lesson.
static RUNNING: parking_lot::Mutex<Option<TalkKind>> = parking_lot::Mutex::new(None);
/// Its result has been sent.
static ANSWERED: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct PracticeDto {
    /// Whose take it is, "show" or "dictate"; filled in by `send`.
    lesson: &'static str,
    /// "listening", "working", "done", "failed", or "idle" for a take that
    /// ended with nothing (let go at once, or Esc).
    state: &'static str,
    /// What was heard; none when nothing was.
    words: Option<String>,
    /// Control was held to point during the take.
    pointed: bool,
    /// Why a take failed, in the user's language.
    reason: Option<String>,
}

fn parse(kind: Option<&str>) -> Option<TalkKind> {
    match kind {
        Some("show") => Some(TalkKind::Show),
        Some("dictate") => Some(TalkKind::Dictate),
        _ => None,
    }
}

fn name(kind: TalkKind) -> &'static str {
    if kind == TalkKind::Show { "show" } else { "dictate" }
}

/// The lesson on screen: "show", "dictate", or null when the step goes.
#[tauri::command]
pub fn set_talk_practice(kind: Option<String>) {
    *LESSON.lock() = parse(kind.as_deref());
}

pub(crate) fn setup_closed() {
    *LESSON.lock() = None;
}

/// Asked only when the key is the one being taught: the answer comes from the
/// main thread, and this runs on the key watcher.
fn belongs(lesson: Option<TalkKind>, kind: TalkKind, in_setup: impl FnOnce() -> bool) -> bool {
    lesson == Some(kind) && in_setup()
}

/// A take begins. Practice only when its key is the one being taught and the
/// person is in the setup window itself: a take in another app, or in another
/// of Clipy's windows, is a real one.
pub(crate) fn starting(app: &AppHandle, kind: TalkKind) {
    let ours = {
        let lesson = *LESSON.lock();
        belongs(lesson, kind, || {
            app.get_webview_window(SETUP_LABEL)
                .is_some_and(|window| window.is_focused().unwrap_or(false))
        })
    };
    ANSWERED.store(false, Ordering::SeqCst);
    *RUNNING.lock() = ours.then_some(kind);
    if ours {
        send(app, kind, PracticeDto { state: "listening", ..Default::default() });
    }
}

/// The key was let go and the words are on their way.
pub(crate) fn working(app: &AppHandle) {
    let running = *RUNNING.lock();
    if let Some(kind) = running {
        send(app, kind, PracticeDto { state: "working", ..Default::default() });
    }
}

/// Takes a finished take's words for the lesson. False when the take is not
/// practice, and is pasted as usual.
pub(crate) fn take(app: &AppHandle, words: Option<&str>) -> bool {
    let running = *RUNNING.lock();
    let Some(kind) = running else { return false };
    let words = words.map(str::trim).filter(|w| !w.is_empty()).map(str::to_string);
    answer(
        app,
        kind,
        PracticeDto {
            state: "done",
            words,
            pointed: crate::talk::tip_triggers::pointed(),
            ..Default::default()
        },
    );
    true
}

/// The take could not start or be transcribed. False when it is not practice,
/// and the usual notification says so.
pub(crate) fn failed(app: &AppHandle, reason: String) -> bool {
    let running = *RUNNING.lock();
    let Some(kind) = running else { return false };
    answer(app, kind, PracticeDto { state: "failed", reason: Some(reason), ..Default::default() });
    true
}

/// The take's session is gone, whichever way it ended.
pub(crate) fn over(app: &AppHandle) {
    let ended = RUNNING.lock().take();
    if let Some(kind) = ended.filter(|_| !ANSWERED.load(Ordering::SeqCst)) {
        send(app, kind, PracticeDto { state: "idle", ..Default::default() });
    }
}

fn answer(app: &AppHandle, kind: TalkKind, dto: PracticeDto) {
    ANSWERED.store(true, Ordering::SeqCst);
    send(app, kind, dto);
}

fn send(app: &AppHandle, kind: TalkKind, dto: PracticeDto) {
    let _ = app.emit_to(SETUP_LABEL, EVENT, PracticeDto { lesson: name(kind), ..dto });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_taught_key_pressed_in_setup_is_practice() {
        assert!(belongs(Some(TalkKind::Show), TalkKind::Show, || true));
        assert!(!belongs(Some(TalkKind::Show), TalkKind::Dictate, || unreachable!()));
        assert!(!belongs(Some(TalkKind::Dictate), TalkKind::Dictate, || false));
        assert!(!belongs(None, TalkKind::Show, || true));
    }

    #[test]
    fn a_take_is_named_as_the_step_that_teaches_it() {
        for kind in [TalkKind::Show, TalkKind::Dictate] {
            assert_eq!(parse(Some(name(kind))), Some(kind));
        }
    }

    #[test]
    fn unknown_lessons_teach_nothing() {
        assert_eq!(parse(Some("show")), Some(TalkKind::Show));
        assert_eq!(parse(Some("dictate")), Some(TalkKind::Dictate));
        assert_eq!(parse(Some("do")), None);
        assert_eq!(parse(None), None);
    }
}
