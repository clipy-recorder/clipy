//! When a Talk take's paste may not have landed, a small pop-up in the
//! bottom-right corner shows the words with a Copy button
//! (`src/routes/PasteFallback.tsx`), like Wispr Flow. Every take's text is
//! also in the dictation history, and stays on the clipboard when the paste
//! may not have landed, so this is a visible hint, not the only copy. When it
//! did land, what the user had copied before goes back on the clipboard
//! (`clipboard_swap`).
//!
//! What triggers it (`decide`, pure and tested), checked in this order:
//! 1. The text could not be written to the clipboard.
//! 2. Clipy may not press keys in other apps (no Accessibility), so nothing
//!    was pasted.
//! 3. The paste could not be sent: the app the take started over could not
//!    be brought back to the front, or the keystroke failed. The same when
//!    the app was responding and never read the text (macOS only).
//! 4. Clipy itself was frontmost when the paste was sent, so it went into a
//!    Clipy window or nowhere.
//! 5. The frontmost app changed between the take starting, the key being let
//!    go and the paste (the user moved on while the words were transcribed),
//!    unless Accessibility confirms a text field has focus where it pasted,
//!    or the app read the text and Accessibility cannot tell.
//!    The paste goes back to the app, and on macOS the window, the take
//!    started in (`clipboard_history::bring_to_front`, `remember_talk_window`),
//!    so a Show take where the user clicked elsewhere to point at something
//!    still lands, and the pop-up stays away when it did.
//! 6. Accessibility says the app has no text field focused: no focused
//!    element at all, or a focused element whose role is plainly not text (a
//!    button, a list, a table, an image, a menu, a link).
//!
//! It is not shown when Accessibility cannot tell: an app that does not
//! answer, or a focused element that could hold an editor (a window, a group,
//! a web area: Electron apps and GPU terminals without accessibility look
//! like this). Pasting into those usually works, and showing the pop-up on
//! every paste into Slack or a terminal would teach people to ignore it. The
//! text is still in the Transcribe tab.
//!
//! The pop-up never takes focus (`focused(false)`, `focusable(false)`), is
//! excluded from screen capture like the clipboard picker, and hides itself
//! 8 s after it appears unless the pointer is moving over it. Its height follows
//! the text (`height`), so the words are readable without scrolling. Copy and close hand
//! focus back to the app the user was in if a click brought Clipy forward.
//!
//! Windows: the same pop-up, history and rules for
//! Dictate. There is no Accessibility permission to lack and no field
//! check yet (that would need UI Automation), so the field always reads as
//! unknown: the pop-up shows when the clipboard or the keystroke failed,
//! when Clipy was in front, or when the window in front changed.
//!
//! Linux (X11): the same pop-up and rules as Windows. The paste is Ctrl+V
//! (Ctrl+Shift+V in a terminal) sent with XTest to the focused window, and
//! there is no field check yet (that would need AT-SPI). `lib.rs` registers
//! the three commands below for Linux too, so the pop-up can read its text.
//!
//! Threading: the Accessibility read runs on a blocking worker and only ever
//! queries a foreign pid (checked before and after), never Clipy's own UI:
//! background threads never touch Clipy's own windows through AppKit or AX.

#![cfg_attr(not(any(target_os = "macos", target_os = "windows")), allow(dead_code))]

use crate::clipboard_swap::Taken;
use serde::Serialize;

/// What Accessibility says about the focused element of the app pasted into.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum FieldCheck {
    /// A text field, text area, combo box, or anything with a text selection.
    Editable,
    /// No focused element, or one that is plainly not text.
    NotText,
    /// Accessibility could not tell.
    #[default]
    Unknown,
}

/// Roles that never take pasted text.
const NOT_TEXT_ROLES: &[&str] = &[
    "AXButton",
    "AXCheckBox",
    "AXRadioButton",
    "AXPopUpButton",
    "AXMenuButton",
    "AXDisclosureTriangle",
    "AXImage",
    "AXList",
    "AXOutline",
    "AXTable",
    "AXRow",
    "AXCell",
    "AXColumn",
    "AXBrowser",
    "AXSlider",
    "AXIncrementor",
    "AXTabGroup",
    "AXToolbar",
    "AXMenu",
    "AXMenuBar",
    "AXMenuItem",
    "AXMenuBarItem",
    "AXLink",
    "AXStaticText",
    "AXScrollBar",
    "AXSplitter",
    "AXColorWell",
    "AXLevelIndicator",
    "AXProgressIndicator",
    "AXValueIndicator",
];

/// `kAXErrorNoValue`: the app answered and nothing is focused.
pub(crate) const AX_ERROR_NO_VALUE: i32 = -25212;

/// Classifies the focused element. `focus_error` is the AX error from reading
/// `AXFocusedUIElement` (0 on success); the rest describe the element read.
pub(crate) fn classify_field(
    focus_error: i32,
    role: Option<&str>,
    has_text_selection: bool,
) -> FieldCheck {
    if focus_error == AX_ERROR_NO_VALUE {
        return FieldCheck::NotText;
    }
    if focus_error != 0 {
        return FieldCheck::Unknown;
    }
    match role {
        Some(
            "AXTextField" | "AXTextArea" | "AXComboBox" | "AXSearchField" | "AXSecureTextField",
        ) => FieldCheck::Editable,
        // WebKit and Chromium put a selection range on editable web content
        // whatever its role (a contenteditable group, a web area).
        _ if has_text_selection => FieldCheck::Editable,
        Some(role) if NOT_TEXT_ROLES.contains(&role) => FieldCheck::NotText,
        _ => FieldCheck::Unknown,
    }
}

/// Everything known about one paste.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PasteSignals {
    pub clipboard_written: bool,
    pub can_paste: bool,
    pub keystroke_sent: bool,
    /// Clipy was frontmost when the keystroke was sent.
    pub into_clipy: bool,
    /// The frontmost app at take start, key release and paste were not all
    /// the same.
    pub app_changed: bool,
    pub field: FieldCheck,
    /// Whether the app read the text after the keystroke.
    pub taken: Taken,
}

/// Why the pop-up is shown. The frontend words it (`pasteFallback.reasons`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Reason {
    ClipboardFailed,
    NoAccessibility,
    NotPasted,
    IntoClipy,
    AppChanged,
    NoTextField,
}

/// The reason to show the pop-up, or `None` when the paste most likely
/// landed.
pub(crate) fn decide(s: &PasteSignals) -> Option<Reason> {
    if !s.clipboard_written {
        return Some(Reason::ClipboardFailed);
    }
    if !s.can_paste {
        return Some(Reason::NoAccessibility);
    }
    if !s.keystroke_sent {
        return Some(Reason::NotPasted);
    }
    if s.into_clipy {
        return Some(Reason::IntoClipy);
    }
    if s.taken == Taken::No {
        return Some(Reason::NotPasted);
    }
    // Brought back to the start app and a text field has focus there, or the
    // app took the text: it landed, wherever the user had moved to meanwhile.
    let landed = s.field == FieldCheck::Editable
        || (s.field == FieldCheck::Unknown && s.taken == Taken::Yes);
    if s.app_changed && !landed {
        return Some(Reason::AppChanged);
    }
    if s.field == FieldCheck::NotText {
        return Some(Reason::NoTextField);
    }
    None
}

/// Where a Talk paste goes, from the focus when the take started and when
/// the key was let go (or tapped to stop a hands-free take):
/// - a text field focused at release gets it: the user clicked into the box
///   they want the words in;
/// - a take started with no text field focused goes where the user is at
///   release, unless that is plainly not text either: they started the take
///   first and picked the box after;
/// - otherwise back to the app (and on macOS the window) the take started
///   in, because pointing at something often means clicking away from where
///   they were typing. Terminals and Electron apps read as `Unknown`, so a
///   take started in Claude Code still goes back there.
///
/// Returns the target and whether to go back to the start window.
pub(crate) fn choose_target<T: Copy + PartialEq>(
    started_in: Option<T>,
    start_field: FieldCheck,
    released_in: Option<T>,
    release_field: FieldCheck,
) -> (Option<T>, bool) {
    match released_in {
        Some(release) if release_field == FieldCheck::Editable => (Some(release), false),
        Some(release)
            if start_field == FieldCheck::NotText && release_field != FieldCheck::NotText =>
        {
            (Some(release), false)
        }
        _ => (started_in, true),
    }
}

/// The pop-up hides this long after it appears.
pub(crate) const AUTO_HIDE_MS: u64 = 8_000;
/// After the pointer last moved over it, a pop-up stays this much longer.
pub(crate) const AFTER_HOVER_MS: u64 = 4_000;

/// Whether a corner pop-up shown for `limit_ms` should hide now.
/// `since_hover_ms` is the time since the pointer last moved over it, if it
/// ever did (`HoverWatch`).
pub(crate) fn hide_due(limit_ms: u64, since_shown_ms: u64, since_hover_ms: Option<u64>) -> bool {
    since_shown_ms >= limit_ms && since_hover_ms.is_none_or(|ms| ms >= AFTER_HOVER_MS)
}

/// When the pointer last moved over a corner pop-up. Only movement counts: a
/// pointer left resting in that corner while the user types must not hold the
/// pop-up open for good.
#[derive(Default)]
pub(crate) struct HoverWatch {
    pointer: Option<(f64, f64)>,
    moved_over: Option<std::time::Instant>,
}

impl HoverWatch {
    /// Takes the pointer's position and the window's frame (left, top, width,
    /// height) and returns how long ago the pointer moved over the window.
    pub(crate) fn see(&mut self, pointer: Option<(f64, f64)>, frame: Option<(f64, f64, f64, f64)>) -> Option<u64> {
        if let Some((x, y)) = pointer {
            let moved = self.pointer.is_some_and(|last| last != (x, y));
            let over = frame.is_some_and(|(left, top, width, height)| {
                x >= left && x <= left + width && y >= top && y <= top + height
            });
            if moved && over {
                self.moved_over = Some(std::time::Instant::now());
            }
            self.pointer = Some((x, y));
        }
        self.moved_over.map(|at| at.elapsed().as_millis() as u64)
    }

    /// `see` with the live pointer and `window`.
    pub(crate) fn check(&mut self, app: &tauri::AppHandle, window: &tauri::WebviewWindow) -> Option<u64> {
        let pointer = app.cursor_position().ok().map(|p| (p.x, p.y));
        let frame = window.outer_position().ok().zip(window.outer_size().ok()).map(|(origin, size)| {
            (f64::from(origin.x), f64::from(origin.y), f64::from(size.width), f64::from(size.height))
        });
        self.see(pointer, frame)
    }
}

/// Logical width of the pop-up.
pub(crate) const WIDTH: f64 = 420.0;
/// Height of everything but the words (header, reason, buttons, padding),
/// and of one line of the words, measured from the built page.
const BASE_HEIGHT: f64 = 192.0;
const LINE_HEIGHT: f64 = 22.0;
/// Characters that fit on one line of the words at 15 px in the text box.
const CHARS_PER_LINE: usize = 40;
/// Lines shown before the words scroll.
const MAX_LINES: usize = 6;

/// Window height for `text`: enough lines to show it without scrolling, up
/// to `MAX_LINES`.
pub(crate) fn height(text: &str) -> f64 {
    let lines: usize = text
        .trim()
        .split('\n')
        .map(|line| line.chars().count().div_ceil(CHARS_PER_LINE).max(1))
        .sum();
    BASE_HEIGHT + LINE_HEIGHT * lines.clamp(1, MAX_LINES) as f64
}
/// Gap from the work area's edges.
pub(crate) const MARGIN: f64 = 16.0;

/// Top-left of the pop-up in the bottom-right corner of a work area, all in
/// the same units. Bottom-right, not top-right: macOS draws notification
/// banners in the top-right corner.
pub(crate) fn corner_position(
    work: (f64, f64, f64, f64),
    size: (f64, f64),
    margin: f64,
) -> (f64, f64) {
    let (x, y, w, h) = work;
    let left = (x + w - size.0 - margin).max(x);
    let top = (y + h - size.1 - margin).max(y);
    (left, top)
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
// Talk delivers through it on Linux too.
#[cfg_attr(target_os = "linux", allow(unused_imports))]
pub(crate) use mac::{deliver, record_start_field};

/// What the pop-up shows, read by its window when it opens.
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
#[tauri::command]
pub fn get_paste_fallback() -> Option<mac::PasteFallbackDto> {
    mac::current()
}

/// Copy: the text goes on the clipboard again (it may be gone, or never got
/// there), then the pop-up closes.
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
#[tauri::command]
pub fn copy_paste_fallback(app: tauri::AppHandle) -> Result<(), String> {
    mac::copy(&app)
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
#[tauri::command]
pub fn close_paste_fallback(app: tauri::AppHandle) {
    mac::close(&app)
}

/// The pop-up and the paste. Named for where it started; macOS and
/// Windows share it, and only the Accessibility read is macOS's.
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
mod mac {
    use super::*;
    use crate::clipboard_history::PasteTarget;
    use crate::dictation_history::DictationKind;
    use crate::talk::TalkKind;
    use parking_lot::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant};
    use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};
    use tauri_plugin_clipboard_manager::ClipboardExt;

    const LABEL: &str = "paste-fallback";
    const EVENT_SHOW: &str = "paste-fallback-show";

    impl From<TalkKind> for DictationKind {
        fn from(kind: TalkKind) -> Self {
            match kind {
                TalkKind::Show => DictationKind::Show,
                // A task is never pasted; it starts a run (`act.rs`).
                TalkKind::Dictate | TalkKind::Do => DictationKind::Dictate,
            }
        }
    }

    #[derive(Clone, Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct PasteFallbackDto {
        text: String,
        reason: Reason,
        kind: DictationKind,
    }

    struct Shown {
        dto: PasteFallbackDto,
        /// The app to hand focus back to after Copy or close.
        return_to: Option<PasteTarget>,
    }

    static SHOWN: Mutex<Option<Shown>> = Mutex::new(None);
    /// What had focus in the app a Talk take started in, read on the
    /// take's focus thread (`clipboard_history::remember_talk_window`).
    static START_FIELD: Mutex<Option<(PasteTarget, FieldCheck)>> = Mutex::new(None);

    /// Reads what `target` has focused as a take starts. Blocking AX IPC:
    /// call it off the key watcher and the async runtime.
    pub(crate) fn record_start_field(target: Option<PasteTarget>) {
        #[cfg(target_os = "macos")]
        let field = target.map(|t| {
            let PasteTarget::Pid(pid) = t;
            (t, focused_field(pid))
        });
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        let field = target.map(|t| (t, FieldCheck::Unknown));
        *START_FIELD.lock() = field;
    }

    fn start_field(target: Option<PasteTarget>) -> FieldCheck {
        match (*START_FIELD.lock(), target) {
            (Some((recorded, field)), Some(target)) if recorded == target => field,
            _ => FieldCheck::Unknown,
        }
    }
    /// Each showing gets a new number; a stale auto-hide timer stops.
    static GENERATION: AtomicU64 = AtomicU64::new(0);

    /// Records the take, pastes it, and shows the pop-up when the paste may
    /// not have landed. `released_in` is the frontmost app when the key was
    /// let go. Returns whether ⌘V was sent, and the app it was sent to
    /// (`choose_target`), so "Learn from my edits" watches that field.
    pub(crate) async fn deliver(
        app: &AppHandle,
        kind: TalkKind,
        text: &str,
        target: Option<PasteTarget>,
        released_in: Option<PasteTarget>,
    ) -> (bool, Option<PasteTarget>) {
        // History first: whatever happens to the paste, the words are kept.
        crate::dictation_history::record(app, text, kind.into());
        // A text field focused where the key was let go wins over the app
        // the take started in. Windows and Linux cannot check the field yet.
        #[cfg(target_os = "macos")]
        let release_field = match released_in {
            Some(PasteTarget::Pid(pid)) => tauri::async_runtime::spawn_blocking(move || focused_field(pid))
                .await
                .unwrap_or_default(),
            None => FieldCheck::Unknown,
        };
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        let release_field = FieldCheck::Unknown;
        let start_field = start_field(target);
        let (target, go_back) = choose_target(target, start_field, released_in, release_field);
        if !go_back {
            tracing::info!("talk paste goes to the text field focused when the key was let go");
            crate::clipboard_history::forget_talk_window();
        }
        let before = crate::clipboard_history::frontmost_target();
        let report = crate::clipboard_history::paste_text_reporting(app, text, target).await;
        crate::clipboard_history::forget_talk_window();
        let into_clipy = report.keystroke_sent && crate::clipboard_history::clipy_is_frontmost();
        let pasted_into = crate::clipboard_history::frontmost_target();
        #[cfg(target_os = "macos")]
        let field = match pasted_into {
            Some(PasteTarget::Pid(pid)) if report.keystroke_sent && !into_clipy => {
                tauri::async_runtime::spawn_blocking(move || focused_field(pid))
                    .await
                    .unwrap_or_default()
            }
            _ => FieldCheck::Unknown,
        };
        // No field check on Windows yet (it would need UI Automation), nor
        // on Linux (AT-SPI).
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        let field = FieldCheck::Unknown;
        let taken = match report.paste {
            Some(paste) if report.keystroke_sent && !into_clipy => {
                crate::clipboard_swap::wait_until_taken(paste, pasted_into).await
            }
            _ => Taken::Unknown,
        };
        let signals = PasteSignals {
            clipboard_written: report.clipboard_written,
            can_paste: report.can_paste,
            keystroke_sent: report.keystroke_sent,
            into_clipy,
            app_changed: target != released_in || released_in != before,
            field,
            taken,
        };
        let reason = decide(&signals);
        if let Some(paste) = report.paste {
            crate::clipboard_swap::settle(app, paste, text, reason.is_none(), taken).await;
        }
        if let Some(reason) = reason {
            // Nothing keeps the pop-up out of a Linux recording, so during a
            // take a notification without the words stands in for it.
            #[cfg(target_os = "linux")]
            if crate::clipboard_history::take_under_way(app) {
                tracing::info!(
                    "talk paste may not have landed ({reason:?}); a take is under way, so no copy pop-up"
                );
                notify_while_recording(app, report.clipboard_written);
                return (report.keystroke_sent, target);
            }
            tracing::info!(
                "talk paste may not have landed ({reason:?}); showing the copy pop-up ({} chars)",
                text.chars().count()
            );
            let return_to = pasted_into.or(before);
            if let Err(err) = show(app, text, reason, kind.into(), return_to).await {
                tracing::warn!("paste pop-up could not be shown: {err}");
                if !report.keystroke_sent {
                    notify_copied_only(app);
                }
            }
        }
        (report.keystroke_sent, target)
    }

    #[cfg(target_os = "linux")]
    fn notify_while_recording(app: &AppHandle, copied: bool) {
        use tauri_plugin_notification::NotificationExt;
        let _ = app
            .notification()
            .builder()
            .title(crate::i18n::t("notifications.talkTitle"))
            .body(crate::i18n::t(if copied {
                "notifications.talkCopiedWhileRecording"
            } else {
                "notifications.talkKeptWhileRecording"
            }))
            .show();
    }

    fn notify_copied_only(app: &AppHandle) {
        use tauri_plugin_notification::NotificationExt;
        let _ = app
            .notification()
            .builder()
            .title(crate::i18n::t("notifications.talkTitle"))
            .body(crate::i18n::t(
                if cfg!(any(target_os = "windows", target_os = "linux")) {
                    "notifications.talkCopiedOnlyWindows"
                } else {
                    "notifications.talkCopiedOnly"
                },
            ))
            .show();
    }

    fn window(app: &AppHandle) -> Result<tauri::WebviewWindow, String> {
        if let Some(window) = app.get_webview_window(LABEL) {
            return Ok(window);
        }
        let builder = WebviewWindowBuilder::new(
            app,
            LABEL,
            WebviewUrl::App("index.html#paste-fallback".into()),
        )
        .title(crate::i18n::t("notifications.talkTitle"))
        .inner_size(WIDTH, BASE_HEIGHT + LINE_HEIGHT)
        .decorations(false)
        .transparent(true)
        // Windows draws an undecorated window's shadow as a square
        // 1px frame around the rounded card.
        .shadow(!cfg!(target_os = "windows"))
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false);
        #[cfg(target_os = "macos")]
        let builder = builder.accept_first_mouse(true);
        let window = builder
            // Never takes focus from the app the user is typing in.
            .focused(false)
            .focusable(false)
            .visible(false)
            .build()
            .map_err(|e| format!("open paste pop-up: {e}"))?;
        let _ = window.set_visible_on_all_workspaces(true);
        let sharing_window = window.clone();
        crate::commands::run_on_main_thread_result(app, "paste pop-up sharing", move |_| {
            // Dictated words never belong in a recording or on a shared
            // screen.
            #[cfg(target_os = "macos")]
            if let Ok(ns_window) = sharing_window.ns_window() {
                // SAFETY: the live Tauri window owns this NSWindow, and AppKit
                // is called on the main thread.
                unsafe { crate::commands::set_window_sharing_none(ns_window) };
            }
            #[cfg(target_os = "windows")]
            crate::commands::exclude_window_from_capture(&sharing_window);
            // Linux has no per-window capture exclusion: the pop-up is not
            // shown during a take instead (`clipboard_history::take_under_way`).
            #[cfg(target_os = "linux")]
            let _ = &sharing_window;
            Ok(())
        })?;
        Ok(window)
    }

    /// Bottom-right of the display under the pointer.
    fn place(app: &AppHandle, window: &tauri::WebviewWindow, height: f64) {
        let monitor = app
            .cursor_position()
            .ok()
            .and_then(|p| app.monitor_from_point(p.x, p.y).ok().flatten())
            .or_else(|| app.primary_monitor().ok().flatten());
        let Some(monitor) = monitor else { return };
        let scale = monitor.scale_factor();
        let work = monitor.work_area();
        let (x, y) = corner_position(
            (
                f64::from(work.position.x),
                f64::from(work.position.y),
                f64::from(work.size.width),
                f64::from(work.size.height),
            ),
            (WIDTH * scale, height * scale),
            MARGIN * scale,
        );
        let position = tauri::PhysicalPosition::new(x.round() as i32, y.round() as i32);
        // Move, size, move: see `clipboard_history::place` for why.
        let _ = window.set_position(position);
        let _ = window.set_size(tauri::PhysicalSize::new(
            (WIDTH * scale).round() as u32,
            (height * scale).round() as u32,
        ));
        let _ = window.set_position(position);
    }

    async fn show(
        app: &AppHandle,
        text: &str,
        reason: Reason,
        kind: DictationKind,
        return_to: Option<PasteTarget>,
    ) -> Result<(), String> {
        let dto = PasteFallbackDto {
            text: text.trim().to_string(),
            reason,
            kind,
        };
        *SHOWN.lock() = Some(Shown {
            dto: dto.clone(),
            return_to,
        });
        let generation = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
        let window = window(app)?;
        place(app, &window, height(&dto.text));
        let _ = window.emit_to(LABEL, EVENT_SHOW, &dto);
        window.show().map_err(|e| e.to_string())?;
        let app = app.clone();
        tauri::async_runtime::spawn(async move { auto_hide(app, generation).await });
        Ok(())
    }

    async fn auto_hide(app: AppHandle, generation: u64) {
        let shown = Instant::now();
        let mut hover = HoverWatch::default();
        loop {
            tokio::time::sleep(Duration::from_millis(250)).await;
            if GENERATION.load(Ordering::SeqCst) != generation {
                return;
            }
            let Some(window) = app.get_webview_window(LABEL) else {
                return;
            };
            // A take starting while it is up: gone before capture begins.
            #[cfg(target_os = "linux")]
            if crate::clipboard_history::take_under_way(&app) {
                hide(&app, false);
                return;
            }
            let since_hover = hover.check(&app, &window);
            if hide_due(AUTO_HIDE_MS, shown.elapsed().as_millis() as u64, since_hover) {
                hide(&app, false);
                return;
            }
        }
    }

    /// Hides the pop-up; `give_focus_back` after a click on it, in case the
    /// click brought Clipy forward.
    fn hide(app: &AppHandle, give_focus_back: bool) {
        GENERATION.fetch_add(1, Ordering::SeqCst);
        let shown = SHOWN.lock().take();
        if let Some(window) = app.get_webview_window(LABEL) {
            let _ = window.hide();
        }
        if give_focus_back && crate::clipboard_history::clipy_is_frontmost() {
            if let Some(target) = shown.and_then(|s| s.return_to) {
                crate::clipboard_history::activate_target(target);
            }
        }
    }

    pub(super) fn current() -> Option<PasteFallbackDto> {
        SHOWN.lock().as_ref().map(|s| s.dto.clone())
    }

    pub(super) fn copy(app: &AppHandle) -> Result<(), String> {
        let text = SHOWN
            .lock()
            .as_ref()
            .map(|s| s.dto.text.clone())
            .ok_or_else(|| "Nothing to copy.".to_string())?;
        app.clipboard()
            .write_text(text)
            .map_err(|e| e.to_string())?;
        hide(app, true);
        Ok(())
    }

    pub(super) fn close(app: &AppHandle) {
        hide(app, true);
    }

    // ---------- Accessibility: the focused element (macOS) ----------

    #[cfg(target_os = "macos")]
    use std::ffi::c_void;

    #[cfg(target_os = "macos")]
    const K_CFSTRING_ENCODING_UTF8: u32 = 0x0800_0100;
    #[cfg(target_os = "macos")]
    const AX_TIMEOUT_SECONDS: f32 = 0.5;

    #[cfg(target_os = "macos")]
    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXUIElementCreateApplication(pid: i32) -> *mut c_void;
        fn AXUIElementCopyAttributeValue(
            element: *mut c_void,
            attribute: *const c_void,
            value: *mut *mut c_void,
        ) -> i32;
        fn AXUIElementGetPid(element: *mut c_void, pid: *mut i32) -> i32;
        fn AXUIElementSetMessagingTimeout(element: *mut c_void, timeout_seconds: f32) -> i32;
    }

    #[cfg(target_os = "macos")]
    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFStringCreateWithCString(
            alloc: *const c_void,
            c_str: *const u8,
            encoding: u32,
        ) -> *const c_void;
        fn CFStringGetCString(s: *const c_void, buffer: *mut u8, size: isize, encoding: u32) -> u8;
        fn CFGetTypeID(cf: *const c_void) -> usize;
        fn CFStringGetTypeID() -> usize;
        fn CFRelease(cf: *const c_void);
    }

    /// An owned (+1) CoreFoundation reference, released on drop.
    #[cfg(target_os = "macos")]
    struct Owned(*mut c_void);

    #[cfg(target_os = "macos")]
    impl Owned {
        fn new(ptr: *mut c_void) -> Option<Self> {
            // Not `then_some`: it builds and drops `Self` even when null.
            (!ptr.is_null()).then(|| Self(ptr))
        }
    }

    #[cfg(target_os = "macos")]
    impl Drop for Owned {
        fn drop(&mut self) {
            // SAFETY: a non-null +1 reference this wrapper owns alone.
            unsafe { CFRelease(self.0 as *const c_void) }
        }
    }

    #[cfg(target_os = "macos")]
    fn cf_string(bytes: &'static [u8]) -> Option<Owned> {
        // SAFETY: `bytes` is a NUL-terminated literal; the result is +1.
        Owned::new(unsafe {
            CFStringCreateWithCString(std::ptr::null(), bytes.as_ptr(), K_CFSTRING_ENCODING_UTF8)
                as *mut c_void
        })
    }

    /// The attribute's value and the AX error (0 on success).
    #[cfg(target_os = "macos")]
    fn copy_attribute(element: &Owned, name: &'static [u8]) -> (Option<Owned>, i32) {
        let Some(attribute) = cf_string(name) else {
            return (None, -1);
        };
        let mut value = std::ptr::null_mut();
        // SAFETY: both references are live; a returned value is +1.
        let err = unsafe { AXUIElementCopyAttributeValue(element.0, attribute.0, &mut value) };
        if err == 0 {
            (Owned::new(value), 0)
        } else {
            (None, err)
        }
    }

    /// A short CFString (a role name) as Rust.
    #[cfg(target_os = "macos")]
    fn short_string(value: &Owned) -> Option<String> {
        let mut buffer = [0u8; 128];
        // SAFETY: the type is checked first; the buffer size is passed.
        unsafe {
            if CFGetTypeID(value.0) != CFStringGetTypeID()
                || CFStringGetCString(
                    value.0,
                    buffer.as_mut_ptr(),
                    buffer.len() as isize,
                    K_CFSTRING_ENCODING_UTF8,
                ) == 0
            {
                return None;
            }
        }
        let text = std::ffi::CStr::from_bytes_until_nul(&buffer).ok()?;
        Some(text.to_string_lossy().into_owned())
    }

    /// What app `pid` has focused. Reads the role and whether there is a text
    /// selection, never the field's text. Blocking (AX IPC, at most half a
    /// second per call): run it off the async runtime.
    #[cfg(target_os = "macos")]
    fn focused_field(pid: i32) -> FieldCheck {
        let own = std::process::id() as i32;
        if pid <= 0 || pid == own {
            return FieldCheck::Unknown;
        }
        // SAFETY: a +1 reference for a foreign pid, owned by `Owned`.
        let Some(app) = Owned::new(unsafe { AXUIElementCreateApplication(pid) }) else {
            return FieldCheck::Unknown;
        };
        // SAFETY: `app` is live. A failure keeps the system default.
        unsafe { AXUIElementSetMessagingTimeout(app.0, AX_TIMEOUT_SECONDS) };
        let (element, err) = copy_attribute(&app, b"AXFocusedUIElement\0");
        let Some(element) = element else {
            return classify_field(err, None, false);
        };
        let mut element_pid = 0;
        // SAFETY: `element` is a live AXUIElement.
        let pid_ok = unsafe { AXUIElementGetPid(element.0, &mut element_pid) } == 0;
        if !pid_ok || element_pid != pid || element_pid == own {
            return FieldCheck::Unknown;
        }
        let role = copy_attribute(&element, b"AXRole\0")
            .0
            .and_then(|v| short_string(&v));
        let has_selection = copy_attribute(&element, b"AXSelectedTextRange\0")
            .0
            .is_some();
        classify_field(0, role.as_deref(), has_selection)
    }

    // Releasing a null reference ends the process.
    #[cfg(all(test, target_os = "macos"))]
    #[test]
    fn a_null_reference_is_none() {
        assert!(Owned::new(std::ptr::null_mut()).is_none());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn landed() -> PasteSignals {
        PasteSignals {
            clipboard_written: true,
            can_paste: true,
            keystroke_sent: true,
            into_clipy: false,
            app_changed: false,
            field: FieldCheck::Editable,
            taken: Taken::Unknown,
        }
    }

    #[test]
    fn a_paste_into_a_text_field_shows_nothing() {
        assert_eq!(decide(&landed()), None);
    }

    #[test]
    fn a_field_accessibility_cannot_see_shows_nothing() {
        // Electron without accessibility, GPU terminals.
        assert_eq!(
            decide(&PasteSignals {
                field: FieldCheck::Unknown,
                ..landed()
            }),
            None
        );
    }

    #[test]
    fn each_failure_shows_the_pop_up_with_its_reason() {
        let cases = [
            (
                PasteSignals {
                    clipboard_written: false,
                    ..landed()
                },
                Reason::ClipboardFailed,
            ),
            (
                PasteSignals {
                    can_paste: false,
                    keystroke_sent: false,
                    ..landed()
                },
                Reason::NoAccessibility,
            ),
            (
                PasteSignals {
                    keystroke_sent: false,
                    ..landed()
                },
                Reason::NotPasted,
            ),
            (
                PasteSignals {
                    into_clipy: true,
                    ..landed()
                },
                Reason::IntoClipy,
            ),
            (
                PasteSignals {
                    app_changed: true,
                    field: FieldCheck::Unknown,
                    ..landed()
                },
                Reason::AppChanged,
            ),
            (
                PasteSignals {
                    field: FieldCheck::NotText,
                    ..landed()
                },
                Reason::NoTextField,
            ),
        ];
        for (signals, reason) in cases {
            assert_eq!(decide(&signals), Some(reason), "{signals:?}");
        }
    }

    #[test]
    fn a_paste_back_into_a_text_field_after_switching_apps_shows_nothing() {
        // A Show take: the user clicked into a browser to point at
        // something, and the paste went back to the field they started in.
        assert_eq!(
            decide(&PasteSignals {
                app_changed: true,
                ..landed()
            }),
            None
        );
    }

    #[test]
    fn whether_the_app_read_the_text_settles_what_accessibility_cannot() {
        // Never read: nothing was pasted, whatever has focus.
        assert_eq!(
            decide(&PasteSignals {
                taken: Taken::No,
                ..landed()
            }),
            Some(Reason::NotPasted)
        );
        // Read by a terminal or Electron app the paste went back to.
        let back = PasteSignals {
            app_changed: true,
            field: FieldCheck::Unknown,
            taken: Taken::Yes,
            ..landed()
        };
        assert_eq!(decide(&back), None);
        // A read does not make a button a text field.
        assert_eq!(
            decide(&PasteSignals {
                field: FieldCheck::NotText,
                app_changed: false,
                ..back
            }),
            Some(Reason::NoTextField)
        );
    }

    #[test]
    fn a_text_field_focused_at_release_gets_the_paste() {
        use FieldCheck::*;
        for start in [Editable, NotText, Unknown] {
            // Clicked into a text box in another app, then tapped the key.
            assert_eq!(choose_target(Some(1), start, Some(2), Editable), (Some(2), false));
            // Same app, another window or field: stay where the user is.
            assert_eq!(choose_target(Some(1), start, Some(1), Editable), (Some(1), false));
        }
    }

    #[test]
    fn a_take_started_outside_a_text_field_pastes_where_the_user_ends_up() {
        use FieldCheck::*;
        // Started over Finder or a page, ended in Claude Code in a terminal,
        // which Accessibility cannot read.
        assert_eq!(choose_target(Some(1), NotText, Some(2), Unknown), (Some(2), false));
        // Ended over something plainly not text: back to the start.
        assert_eq!(choose_target(Some(1), NotText, Some(2), NotText), (Some(1), true));
    }

    #[test]
    fn otherwise_the_paste_goes_back_to_where_the_take_started() {
        use FieldCheck::*;
        // Typing in a box (or a terminal), clicked into a browser page to
        // point at something.
        for start in [Editable, Unknown] {
            for release in [NotText, Unknown] {
                assert_eq!(choose_target(Some(1), start, Some(2), release), (Some(1), true));
            }
        }
        // Clipy was in front at release.
        assert_eq!(choose_target(Some(1), NotText, None, Unknown), (Some(1), true));
        assert_eq!(choose_target::<i32>(None, Unknown, None, Unknown), (None, true));
    }

    #[test]
    fn the_earliest_failure_names_the_reason() {
        let all = PasteSignals {
            clipboard_written: false,
            can_paste: false,
            keystroke_sent: false,
            into_clipy: true,
            app_changed: true,
            field: FieldCheck::NotText,
            taken: Taken::No,
        };
        assert_eq!(decide(&all), Some(Reason::ClipboardFailed));
        assert_eq!(
            decide(&PasteSignals {
                app_changed: true,
                field: FieldCheck::NotText,
                ..landed()
            }),
            Some(Reason::AppChanged)
        );
    }

    #[test]
    fn text_roles_and_selections_are_editable() {
        for role in ["AXTextField", "AXTextArea", "AXComboBox", "AXSearchField"] {
            assert_eq!(
                classify_field(0, Some(role), false),
                FieldCheck::Editable,
                "{role}"
            );
        }
        // A contenteditable in a browser: a group with a selection range.
        assert_eq!(
            classify_field(0, Some("AXGroup"), true),
            FieldCheck::Editable
        );
        assert_eq!(
            classify_field(0, Some("AXWebArea"), true),
            FieldCheck::Editable
        );
    }

    #[test]
    fn controls_and_no_focus_are_not_text() {
        for role in [
            "AXButton",
            "AXList",
            "AXOutline",
            "AXTable",
            "AXImage",
            "AXLink",
        ] {
            assert_eq!(
                classify_field(0, Some(role), false),
                FieldCheck::NotText,
                "{role}"
            );
        }
        assert_eq!(
            classify_field(AX_ERROR_NO_VALUE, None, false),
            FieldCheck::NotText
        );
    }

    #[test]
    fn containers_and_errors_are_unknown() {
        for role in [
            "AXWindow",
            "AXGroup",
            "AXWebArea",
            "AXScrollArea",
            "AXUnknown",
        ] {
            assert_eq!(
                classify_field(0, Some(role), false),
                FieldCheck::Unknown,
                "{role}"
            );
        }
        assert_eq!(classify_field(0, None, false), FieldCheck::Unknown);
        // kAXErrorCannotComplete: the app did not answer in time.
        assert_eq!(classify_field(-25204, None, false), FieldCheck::Unknown);
        // kAXErrorAPIDisabled.
        assert_eq!(classify_field(-25211, None, false), FieldCheck::Unknown);
    }

    #[test]
    fn it_hides_after_its_time_unless_the_pointer_is_using_it() {
        assert!(!hide_due(AUTO_HIDE_MS, 7_999, None));
        assert!(hide_due(AUTO_HIDE_MS, 8_000, None));
        // Moved over it a moment ago: a short grace before hiding.
        assert!(!hide_due(AUTO_HIDE_MS, 60_000, Some(1_000)));
        assert!(hide_due(AUTO_HIDE_MS, 60_000, Some(4_000)));
        // Used early and left long ago: its own time still counts.
        assert!(!hide_due(AUTO_HIDE_MS, 5_000, Some(4_500)));
    }

    #[test]
    fn a_resting_pointer_does_not_hold_a_popup_open() {
        let frame = Some((100.0, 100.0, 50.0, 50.0));
        let mut resting = HoverWatch::default();
        assert_eq!(resting.see(Some((120.0, 120.0)), frame), None);
        assert_eq!(resting.see(Some((120.0, 120.0)), frame), None);
        // Moving over it counts, and so does a pointer that arrives on it.
        assert!(resting.see(Some((121.0, 120.0)), frame).is_some());
        let mut arriving = HoverWatch::default();
        assert_eq!(arriving.see(Some((10.0, 10.0)), frame), None);
        assert!(arriving.see(Some((110.0, 110.0)), frame).is_some());
        // Moving elsewhere does not, nor does a pointer that cannot be read.
        let mut elsewhere = HoverWatch::default();
        assert_eq!(elsewhere.see(Some((1.0, 1.0)), frame), None);
        assert_eq!(elsewhere.see(None, frame), None);
        assert_eq!(elsewhere.see(Some((2.0, 2.0)), frame), None);
    }

    #[test]
    fn the_height_follows_the_words_up_to_six_lines() {
        let one = height("Fix the header");
        assert_eq!(one, BASE_HEIGHT + LINE_HEIGHT);
        assert_eq!(height(&"word ".repeat(18)), BASE_HEIGHT + 3.0 * LINE_HEIGHT);
        assert_eq!(height("one\ntwo"), BASE_HEIGHT + 2.0 * LINE_HEIGHT);
        assert_eq!(height(&"word ".repeat(400)), BASE_HEIGHT + 6.0 * LINE_HEIGHT);
        assert_eq!(height("   "), one);
    }

    #[test]
    fn it_sits_in_the_bottom_right_corner_of_the_work_area() {
        // A 1440x875 work area below a 25pt menu bar, at 2x.
        let (x, y) = corner_position((0.0, 50.0, 2880.0, 1750.0), (720.0, 392.0), 32.0);
        assert_eq!(
            (x, y),
            (2880.0 - 720.0 - 32.0, 50.0 + 1750.0 - 392.0 - 32.0)
        );
        // A second display to the left, smaller than the pop-up's margins.
        let (x, y) = corner_position((-300.0, 0.0, 300.0, 200.0), (360.0, 196.0), 16.0);
        assert_eq!((x, y), (-300.0, 0.0));
    }
}
