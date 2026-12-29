//! What a run shows on screen, in three windows made when first needed:
//!
//! - the companion (`act-companion`): a small bar at the bottom of the
//!   display saying what Clipy is doing. Click-through.
//! - the marks (`act-marks`): a clear sheet over the display the run works
//!   on, with the place of the next step and what Guide draws. Click-through.
//! - the card (`act-card`): the one window a person can press, in the
//!   companion's place while there is something to decide: Allow or Don't
//!   allow, Continue or Stop, Guide's Next, and how the run ended.
//!
//! None of them takes the keyboard, so the app in front keeps it. All are
//! kept out of screen capture where the system can (macOS and Windows; X11
//! has no such switch). Every window call runs on the main thread, and
//! windows are built off it (building one inside the event loop deadlocks on
//! Windows).

use std::time::Instant;

use clipy_local_act::{Bounds, Mode, PauseReason, RecordingScope, Shape};
use parking_lot::Mutex;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

pub(crate) const COMPANION: &str = "act-companion";
pub(crate) const MARKS: &str = "act-marks";
pub(crate) const CARD: &str = "act-card";

const EVENT_UI: &str = "act-ui";
const EVENT_MARKS: &str = "act-marks";
const EVENT_LEVEL: &str = "act-level";

const COMPANION_SIZE: (f64, f64) = (380.0, 72.0);
const CARD_WIDTH: f64 = 420.0;
/// Before the page has measured itself.
const CARD_START_HEIGHT: f64 = 176.0;
const CARD_HEIGHTS: std::ops::RangeInclusive<f64> = 72.0..=460.0;
const MARGIN: f64 = 28.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Phase {
    /// The key is held.
    #[default]
    Listening,
    /// Turning the words into text.
    Hearing,
    Thinking,
    Working,
    Paused,
    Done,
    Failed,
    Stopped,
}

/// Something the person can press.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub(crate) enum Card {
    Confirm {
        id: String,
        /// `send`, `delete`, `pay`, …: the page has words for each.
        risk: String,
        what: String,
        why: String,
        /// The app or window it happens in.
        place: Option<String>,
        /// When it answers itself with no, on the page's clock.
        expires_at_ms: u64,
        total_ms: u64,
    },
    Paused {
        by_person: bool,
    },
    /// Guide waits for the person to do the step.
    Step {
        n: u32,
        text: String,
        /// The step of a tutorial it is at, and how many there are.
        at: Option<u32>,
        of: Option<u32>,
    },
    Ended {
        /// `done`, `question`, `limit`, `stopped`, `lost` or `failed`, and for
        /// words that taught something `taught` or `notTaught`.
        how: &'static str,
        summary: String,
        steps: Vec<StepLine>,
        /// Its video is in the Local library, or on its way there.
        recording: bool,
        guide: bool,
        /// That the backup went on, when it did.
        note: Option<String>,
        /// It failed at a usage limit that is over then (Unix milliseconds).
        again_at_ms: Option<i64>,
        /// Whether it can be saved to repeat.
        saving: super::saved::Saving,
        /// A saved task that did not fit any more: an AI can do the rest.
        finish: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StepLine {
    pub n: u32,
    pub label: String,
    pub status: clipy_local_act::StepStatus,
}

/// Everything the companion and the card show.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Ui {
    pub phase: Phase,
    pub mode: Option<Mode>,
    pub task: String,
    /// The step, or what the model wants to say.
    pub line: String,
    /// Do mode: no key is held, and a pause starts the task.
    pub hands_free: bool,
    pub recording: Option<RecordingScope>,
    pub card: Option<Card>,
}

/// What is drawn over the screen, in the marks window's own pixels.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Marks {
    pub target: Option<Bounds>,
    pub shapes: Vec<Shape>,
}

/// `None`: nothing of a run is on screen.
static UI: Mutex<Option<Ui>> = parking_lot::const_mutex(None);
/// Screen coordinates, as the engine gives them.
static SHOWN_MARKS: Mutex<Option<Marks>> = parking_lot::const_mutex(None);
/// What a run would show while the person speaks: shown once they are done.
static BEHIND: Mutex<Option<Ui>> = parking_lot::const_mutex(None);
/// In the marks window's pixels, for a page that loads late.
static PAGE_MARKS: Mutex<Option<Marks>> = parking_lot::const_mutex(None);
/// When the card last changed what it asks, and its height.
static CARD_SHOWN: Mutex<Option<Instant>> = parking_lot::const_mutex(None);
static CARD_HEIGHT: Mutex<f64> = parking_lot::const_mutex(CARD_START_HEIGHT);

pub(crate) fn ui() -> Option<Ui> {
    UI.lock().clone()
}

pub(crate) fn page_marks() -> Marks {
    PAGE_MARKS.lock().clone().unwrap_or_default()
}

/// When the card on screen appeared: an answer counts only after it.
pub(crate) fn card_shown_at() -> Option<Instant> {
    *CARD_SHOWN.lock()
}

/// The Do key is held, or Do mode listens for the next task. Then the last
/// one's result stays in view.
pub(crate) fn listening(app: &AppHandle) {
    let hands_free = crate::do_mode::on();
    let last = ui().filter(|_| hands_free).and_then(|ui| match ui.card {
        Some(Card::Ended { summary, .. }) => Some(summary),
        _ => None,
    });
    // Said to a run that is at work: it waits, and is shown again after.
    let at_work = super::take_begins();
    *BEHIND.lock() = ui().filter(|_| at_work);
    set(
        app,
        Some(Ui {
            hands_free,
            line: last.unwrap_or_default(),
            ..Ui::default()
        }),
    );
    if !at_work {
        super::prepare_to_run(app);
    }
}

fn of_a_take(ui: &Ui) -> bool {
    matches!(ui.phase, Phase::Listening | Phase::Hearing)
}

/// Changes what a run shows. While the person speaks only its newest line is
/// seen, under the microphone's state.
pub(crate) fn update_run(app: &AppHandle, change: impl FnOnce(&mut Ui)) {
    if !ui().is_some_and(|ui| of_a_take(&ui)) {
        return update(app, change);
    }
    let line = {
        let mut behind = BEHIND.lock();
        let next = behind.get_or_insert_default();
        change(next);
        match &next.card {
            Some(Card::Ended { summary, .. }) => summary.clone(),
            _ => next.line.clone(),
        }
    };
    update(app, |ui| ui.line = line);
}

/// The person is done speaking: the run is in view again. False when there
/// is none.
pub(crate) fn show_run(app: &AppHandle) -> bool {
    let behind = BEHIND.lock().take();
    let there = behind.is_some();
    if there {
        set(app, behind);
    }
    there
}

/// The key can be let go now: the take goes on without it.
pub(crate) fn went_hands_free(app: &AppHandle) {
    if ui().is_some_and(|ui| ui.phase == Phase::Listening) {
        update(app, |ui| ui.hands_free = true);
    }
}

/// The key was let go: turning the words into text.
pub(crate) fn heard(app: &AppHandle) {
    set(
        app,
        Some(Ui {
            phase: Phase::Hearing,
            ..Ui::default()
        }),
    );
}

/// The take is over. A run its words started keeps the companion.
pub(crate) fn take_ended(app: &AppHandle) {
    super::take_ended(app);
    let of_the_take = ui().is_some_and(|ui| of_a_take(&ui));
    if of_the_take && !show_run(app) {
        super::drop_prepared();
        set(app, None);
    }
}

/// A microphone level from 0 to 1, while listening.
pub(crate) fn level(app: &AppHandle, level: f32) {
    let listening = UI.lock().as_ref().is_some_and(|ui| ui.phase == Phase::Listening);
    if listening {
        let _ = app.emit_to(COMPANION, EVENT_LEVEL, level);
    }
}

/// Changes what is shown. `change` gets the current state, or a new one.
pub(crate) fn update(app: &AppHandle, change: impl FnOnce(&mut Ui)) {
    let mut next = ui().unwrap_or_default();
    change(&mut next);
    set(app, Some(next));
}

pub(crate) fn set(app: &AppHandle, next: Option<Ui>) {
    {
        let mut current = UI.lock();
        if *current == next {
            return;
        }
        let card = |ui: &Option<Ui>| ui.as_ref().and_then(|ui| ui.card.clone());
        if card(&current) != card(&next) {
            *CARD_SHOWN.lock() = card(&next).map(|_| Instant::now());
        }
        *current = next.clone();
    }
    for label in [COMPANION, CARD] {
        let _ = app.emit_to(label, EVENT_UI, &next);
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        for label in [COMPANION, CARD] {
            if let Err(error) = sync_window(&app, label) {
                tracing::warn!("Do: {label} not shown: {error}");
            }
        }
    });
}

/// Draws `marks` (screen coordinates), or clears the sheet.
pub(crate) fn mark(app: &AppHandle, change: impl FnOnce(&mut Marks)) {
    {
        let mut current = SHOWN_MARKS.lock();
        let mut next = current.clone().unwrap_or_default();
        change(&mut next);
        *current = (next != Marks::default()).then_some(next);
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(error) = sync_marks(&app) {
            tracing::warn!("Do: marks not shown: {error}");
        }
    });
}

pub(crate) fn clear_marks(app: &AppHandle) {
    mark(app, |marks| *marks = Marks::default());
}

/// The card's page measured itself.
pub(crate) fn card_height(app: &AppHandle, height: f64) {
    if !height.is_finite() {
        return;
    }
    *CARD_HEIGHT.lock() = height.ceil().clamp(*CARD_HEIGHTS.start(), *CARD_HEIGHTS.end());
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Some(window) = handle.get_webview_window(CARD) {
            let _ = put(&handle, &window, (CARD_WIDTH, *CARD_HEIGHT.lock()));
        }
    });
}

/// Where the card is, in the coordinates the watch reports presses in.
pub(crate) fn card_rect(app: &AppHandle) -> Option<(f64, f64, f64, f64)> {
    let window = app.get_webview_window(CARD)?;
    if !window.is_visible().unwrap_or(false) {
        return None;
    }
    let position = window.outer_position().ok()?;
    let size = window.outer_size().ok()?;
    let scale = os_scale(&window);
    Some((
        f64::from(position.x) / scale,
        f64::from(position.y) / scale,
        f64::from(size.width) / scale,
        f64::from(size.height) / scale,
    ))
}

/// Physical pixels per unit of the engine's coordinates: points on a Mac,
/// pixels everywhere else.
fn os_scale(window: &WebviewWindow) -> f64 {
    if cfg!(target_os = "macos") {
        window.scale_factor().unwrap_or(1.0).max(f64::MIN_POSITIVE)
    } else {
        1.0
    }
}

fn wants(label: &str) -> bool {
    let ui = UI.lock();
    let card = ui.as_ref().is_some_and(|ui| ui.card.is_some());
    match label {
        COMPANION => ui.is_some() && !card,
        CARD => card,
        _ => false,
    }
}

fn build(app: &AppHandle, label: &'static str, size: (f64, f64)) -> Result<(), String> {
    if app.get_webview_window(label).is_some() {
        return Ok(());
    }
    let built = WebviewWindowBuilder::new(app, label, WebviewUrl::App(format!("index.html#{label}").into()))
        .title(crate::i18n::t("windowTitles.do"))
        .inner_size(size.0, size.1)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .focused(false)
        .focusable(false)
        .accept_first_mouse(true)
        .visible(false)
        .build();
    match built {
        Ok(_) => Ok(()),
        // Two callers raced: the other one built it.
        Err(_) if app.get_webview_window(label).is_some() => Ok(()),
        Err(error) => Err(format!("create {label}: {error}")),
    }
}

/// Shows or hides `label` as [`UI`] asks for now.
fn sync_window(app: &AppHandle, label: &'static str) -> Result<(), String> {
    let size = |label| {
        if label == CARD {
            (CARD_WIDTH, *CARD_HEIGHT.lock())
        } else {
            COMPANION_SIZE
        }
    };
    if wants(label) {
        build(app, label, size(label))?;
    } else if app.get_webview_window(label).is_none() {
        return Ok(());
    }
    crate::commands::run_on_main_thread_result(app, "show Do window", move |app| {
        let Some(window) = app.get_webview_window(label) else {
            return Ok(());
        };
        // Read again: it can have changed while the window was built.
        if !wants(label) {
            return window.hide().map_err(|e| e.to_string());
        }
        if window.is_visible().unwrap_or(false) {
            return Ok(());
        }
        put(&app, &window, size(label))?;
        prepare(&window, label != CARD)?;
        let _ = app.emit_to(label, EVENT_UI, &*UI.lock());
        window.show().map_err(|e| format!("show {label}: {e}"))?;
        // Some X window managers place a window when it is mapped.
        put(&app, &window, size(label))
    })
}

/// Main thread.
fn prepare(window: &WebviewWindow, click_through: bool) -> Result<(), String> {
    window.set_focusable(false).map_err(|e| e.to_string())?;
    crate::cursor_track::set_ignore_cursor_events(window, click_through)
        .map_err(|e| format!("click-through: {e}"))?;
    window.set_always_on_top(true).map_err(|e| format!("always on top: {e}"))?;
    #[cfg(target_os = "macos")]
    if let Ok(ns_window) = window.ns_window() {
        // SAFETY: the live Tauri window owns this NSWindow, and AppKit is
        // called on the main thread.
        unsafe {
            crate::annotation::join_all_spaces_including_fullscreen(ns_window);
            crate::commands::set_window_sharing_none(ns_window);
        }
    }
    #[cfg(target_os = "windows")]
    crate::commands::exclude_window_from_capture(window);
    Ok(())
}

/// Bottom centre of the display the run works on, or the top when that would
/// cover the place of the next step. Main thread.
fn put(app: &AppHandle, window: &WebviewWindow, size: (f64, f64)) -> Result<(), String> {
    let target = SHOWN_MARKS.lock().as_ref().and_then(|marks| marks.target);
    let Some(monitor) = monitor_for(app, target.map(Bounds::center)) else {
        return Ok(());
    };
    let scale = monitor.scale_factor().max(f64::MIN_POSITIVE);
    let work = monitor.work_area();
    let to_physical = if cfg!(target_os = "macos") { scale } else { 1.0 };
    let (x, y) = spot(
        (
            f64::from(work.position.x),
            f64::from(work.position.y),
            f64::from(work.size.width),
            f64::from(work.size.height),
        ),
        (size.0 * scale, size.1 * scale),
        MARGIN * scale,
        target.map(|t| (t.x * to_physical, t.y * to_physical, t.w * to_physical, t.h * to_physical)),
    );
    let position = tauri::PhysicalPosition::new(x.round() as i32, y.round() as i32);
    window.set_position(position).map_err(|e| e.to_string())?;
    window
        .set_size(tauri::PhysicalSize::new(
            (size.0 * scale).round() as u32,
            (size.1 * scale).round() as u32,
        ))
        .map_err(|e| e.to_string())?;
    // Again after the resize: a window crossing to a display of another
    // scale is moved by it.
    window.set_position(position).map_err(|e| e.to_string())
}

type Rect = (f64, f64, f64, f64);

/// Pure: the top-left corner for a window of `size` in `work`.
fn spot(work: Rect, size: (f64, f64), margin: f64, avoid: Option<Rect>) -> (f64, f64) {
    let (wx, wy, ww, wh) = work;
    let x = wx + (ww - size.0) / 2.0;
    let bottom = wy + wh - size.1 - margin;
    let top = wy + margin;
    let covers = |y: f64| {
        avoid.is_some_and(|(ax, ay, aw, ah)| {
            x < ax + aw && ax < x + size.0 && y < ay + ah && ay < y + size.1
        })
    };
    let y = if covers(bottom) && !covers(top) { top } else { bottom };
    (x, y.max(wy))
}

/// The display holding `at` (the engine's coordinates), else the one under
/// the pointer, else the main one.
fn monitor_for(app: &AppHandle, at: Option<(f64, f64)>) -> Option<tauri::Monitor> {
    let holding = at.and_then(|(x, y)| {
        app.available_monitors().ok()?.into_iter().find(|monitor| {
            let scale = if cfg!(target_os = "macos") { monitor.scale_factor() } else { 1.0 };
            let (px, py) = (x * scale, y * scale);
            let (mx, my) = (f64::from(monitor.position().x), f64::from(monitor.position().y));
            px >= mx
                && px < mx + f64::from(monitor.size().width)
                && py >= my
                && py < my + f64::from(monitor.size().height)
        })
    });
    holding
        .or_else(|| {
            let p = app.cursor_position().ok()?;
            app.monitor_from_point(p.x, p.y).ok().flatten()
        })
        .or_else(|| app.primary_monitor().ok().flatten())
}

/// A place in the marks, to find their display by.
fn anchor(marks: &Marks) -> Option<(f64, f64)> {
    marks.target.map(Bounds::center).or_else(|| {
        marks.shapes.iter().find_map(|shape| match shape {
            Shape::Point { x, y, .. } | Shape::Circle { x, y, .. } => Some((*x, *y)),
            Shape::Arrow { x2, y2, .. } => Some((*x2, *y2)),
            Shape::Highlight { x, y, w, h, .. } => Some((x + w / 2.0, y + h / 2.0)),
            Shape::Clear => None,
        })
    })
}

/// Pure: screen coordinates to the page's, for a window whose top-left
/// corner is at `origin` (screen coordinates) with `per_css` screen units to
/// a CSS pixel.
fn to_page(marks: &Marks, origin: (f64, f64), per_css: f64) -> Marks {
    let px = |x: f64| (x - origin.0) / per_css;
    let py = |y: f64| (y - origin.1) / per_css;
    let len = |n: f64| n / per_css;
    let rect = |b: &Bounds| Bounds {
        x: px(b.x),
        y: py(b.y),
        w: len(b.w),
        h: len(b.h),
    };
    Marks {
        target: marks.target.as_ref().map(rect),
        shapes: marks
            .shapes
            .iter()
            .map(|shape| match shape.clone() {
                Shape::Point { x, y, bounds, label } => Shape::Point {
                    x: px(x),
                    y: py(y),
                    bounds: bounds.as_ref().map(rect),
                    label,
                },
                Shape::Circle { x, y, r, label } => Shape::Circle {
                    x: px(x),
                    y: py(y),
                    r: len(r),
                    label,
                },
                Shape::Arrow { x1, y1, x2, y2, label } => Shape::Arrow {
                    x1: px(x1),
                    y1: py(y1),
                    x2: px(x2),
                    y2: py(y2),
                    label,
                },
                Shape::Highlight { x, y, w, h, label } => Shape::Highlight {
                    x: px(x),
                    y: py(y),
                    w: len(w),
                    h: len(h),
                    label,
                },
                Shape::Clear => Shape::Clear,
            })
            .collect(),
    }
}

fn sync_marks(app: &AppHandle) -> Result<(), String> {
    let wanted = SHOWN_MARKS.lock().is_some();
    // Without a compositor an X11 window cannot be see-through: a sheet over
    // the display would hide it. The companion still says what to do.
    #[cfg(target_os = "linux")]
    if wanted && !crate::capture::linux::compositor_running() {
        tracing::info!("Do: no compositor, nothing is drawn over the screen");
        return Ok(());
    }
    if wanted {
        build(app, MARKS, (400.0, 300.0))?;
    } else if app.get_webview_window(MARKS).is_none() {
        return Ok(());
    }
    crate::commands::run_on_main_thread_result(app, "show Do marks", move |app| {
        let Some(window) = app.get_webview_window(MARKS) else {
            return Ok(());
        };
        let marks = SHOWN_MARKS.lock().clone();
        let Some(marks) = marks else {
            *PAGE_MARKS.lock() = None;
            let _ = app.emit_to(MARKS, EVENT_MARKS, Marks::default());
            return window.hide().map_err(|e| e.to_string());
        };
        let Some(monitor) = monitor_for(&app, anchor(&marks)) else {
            return Err("no display".to_string());
        };
        let scale = monitor.scale_factor().max(f64::MIN_POSITIVE);
        let position = *monitor.position();
        window.set_position(position).map_err(|e| e.to_string())?;
        window.set_size(*monitor.size()).map_err(|e| e.to_string())?;
        window.set_position(position).map_err(|e| e.to_string())?;
        let origin = (f64::from(position.x), f64::from(position.y));
        let page = if cfg!(target_os = "macos") {
            to_page(&marks, (origin.0 / scale, origin.1 / scale), 1.0)
        } else {
            to_page(&marks, origin, scale)
        };
        *PAGE_MARKS.lock() = Some(page.clone());
        let _ = app.emit_to(MARKS, EVENT_MARKS, page);
        if !window.is_visible().unwrap_or(false) {
            prepare(&window, true)?;
            window.show().map_err(|e| format!("show marks: {e}"))?;
            let _ = window.set_position(position);
        }
        // The card and the companion stay above the sheet.
        for label in [COMPANION, CARD] {
            if let Some(above) = app.get_webview_window(label) {
                if above.is_visible().unwrap_or(false) {
                    let _ = put(
                        &app,
                        &above,
                        if label == CARD { (CARD_WIDTH, *CARD_HEIGHT.lock()) } else { COMPANION_SIZE },
                    );
                }
            }
        }
        Ok(())
    })
}

/// How a pause reads on the card.
pub(crate) fn paused_card(reason: PauseReason, by_person: bool) -> Card {
    Card::Paused {
        by_person: by_person || reason == PauseReason::UserInput,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: Rect = (0.0, 0.0, 1440.0, 900.0);

    #[test]
    fn the_card_sits_at_the_bottom_and_steps_aside() {
        let size = (420.0, 180.0);
        assert_eq!(spot(WORK, size, 28.0, None), (510.0, 692.0));
        // The button it asks about is under it: go to the top.
        let button = Some((700.0, 760.0, 80.0, 30.0));
        assert_eq!(spot(WORK, size, 28.0, button), (510.0, 28.0));
        // A target that is everywhere leaves it where it was.
        assert_eq!(spot(WORK, size, 28.0, Some(WORK)), (510.0, 692.0));
        // Beside it is fine.
        assert_eq!(spot(WORK, size, 28.0, Some((0.0, 760.0, 80.0, 30.0))), (510.0, 692.0));
    }

    #[test]
    fn marks_land_on_the_page_of_their_display() {
        let marks = Marks {
            target: Some(Bounds { x: 2020.0, y: 140.0, w: 200.0, h: 40.0 }),
            shapes: vec![
                Shape::Point { x: 2120.0, y: 160.0, bounds: None, label: Some("Here".into()) },
                Shape::Arrow { x1: 1920.0, y1: 0.0, x2: 2120.0, y2: 160.0, label: None },
                Shape::Circle { x: 2120.0, y: 160.0, r: 30.0, label: None },
            ],
        };
        // A second display to the right, at twice the scale.
        let page = to_page(&marks, (1920.0, 0.0), 2.0);
        assert_eq!(page.target, Some(Bounds { x: 50.0, y: 70.0, w: 100.0, h: 20.0 }));
        assert_eq!(
            page.shapes[0],
            Shape::Point { x: 100.0, y: 80.0, bounds: None, label: Some("Here".into()) }
        );
        assert_eq!(page.shapes[1], Shape::Arrow { x1: 0.0, y1: 0.0, x2: 100.0, y2: 80.0, label: None });
        assert_eq!(page.shapes[2], Shape::Circle { x: 100.0, y: 80.0, r: 15.0, label: None });
        assert_eq!(anchor(&marks), Some((2120.0, 160.0)));
    }

    #[test]
    fn the_page_gets_plain_camel_case() {
        let ui = Ui {
            phase: Phase::Working,
            card: Some(Card::Confirm {
                id: "1".into(),
                risk: "send".into(),
                what: "Press \"Send\"".into(),
                why: "This sends something to other people.".into(),
                place: Some("Contacts".into()),
                expires_at_ms: 5,
                total_ms: 60_000,
            }),
            ..Ui::default()
        };
        let json = serde_json::to_value(ui).unwrap();
        assert_eq!(json["phase"], "working");
        assert_eq!(json["card"]["kind"], "confirm");
        assert_eq!(json["card"]["expiresAtMs"], 5);
    }
}
