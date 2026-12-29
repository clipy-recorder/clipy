//! Do and Guide: Clipy carries out a task in the person's apps, or shows
//! where to click.
//!
//! The person says it with the Do key (`talk.rs`) or types it in the small
//! box from the menu. The engine (`crates/clipy-local-act`) looks at the
//! window, asks the person's own model for the next step and sends it; this
//! module decides whether a run may start, shows it (`act/overlay.rs`),
//! passes on the person's answers, and keeps the run as a Local recording.
//!
//! What holds a run back, all checked here before the engine starts:
//! - Do is off until the person turns it on, and it has no key until they
//!   pick one.
//! - They agreed to where the run's data goes (`act/settings.rs`).
//! - Clipy is not recording, and no other run is on. A recording the person
//!   starts during a run is left alone, and leaves the run alone.
//! - Esc is being watched (`act/watch.rs`): twice within a second stops a
//!   run at any time.
//!
//! "Allow" on the confirm card counts only for a press of the person's own
//! mouse on it. "Don't allow", Stop, silence and any doubt mean no.

pub(crate) mod control_model;
pub(crate) mod guide;
mod on_device;
pub(crate) mod overlay;
pub(crate) mod pointing;
pub(crate) mod saved;
pub(crate) mod settings;
pub(crate) mod teach;
pub(crate) mod watch;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use clipy_local_act::driver::{self, InstallProgress};
use clipy_local_act::{ActConfig, ActEvent, ActHandle, Backup, Before, DriverConfig, Ending, Heard, Mode, Outcome, PauseReason, Pointed, Sentence, Shape, StepStatus, WindowRef};
use parking_lot::Mutex;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder, WindowEvent};

use crate::clipboard_history::PasteTarget;
use crate::i18n::{t, t_with};
use crate::local::NarrationNote;
use overlay::{Card, Phase, StepLine};
use settings::{Brain, Destination, LocalApp, Stored};
use watch::{Signal, Watch};

pub(crate) const BOX: &str = "act-box";
/// Settings changed: Settings, the tray and the Shortcuts tab read them again.
pub(crate) const EVENT_SETTINGS: &str = "act-settings-changed";
const EVENT_INSTALL: &str = "act-driver-progress";
const EVENT_BOX: &str = "act-box-opened";
const BOX_SIZE: (f64, f64) = (600.0, 128.0);
/// A task longer than this is not something anyone said or typed for Do.
const MAX_TASK_CHARS: usize = 2_000;
/// Moving the mouse to answer the card, or away from it afterwards, is not
/// taking over from a Drive run.
const AFTER_CARD: Duration = Duration::from_millis(1_200);
/// The card must have been up this long before "Allow" counts, so a click
/// meant for what was there before never answers it: "Continue" sits where
/// "Allow" comes up, and a double click can take over half a second. The page
/// greys "Allow" out for as long (`ActCard.tsx`).
const CARD_SETTLES: Duration = Duration::from_millis(800);

/// Whether Do can run on this computer. Not on Wayland: apps there cannot
/// see Esc outside their own windows, so nothing could stop a run.
pub(crate) fn supported() -> bool {
    #[cfg(target_os = "linux")]
    {
        crate::linux_x11::session_type() != "wayland" && crate::linux_x11::x11_available()
    }
    #[cfg(not(target_os = "linux"))]
    {
        cfg!(any(target_os = "macos", target_os = "windows"))
    }
}

// ---------- The run in progress ----------

struct Run {
    id: u64,
    handle: ActHandle,
    watch: Watch,
    mode: Mode,
    /// The open question, and its card.
    question: Option<String>,
    /// The person's mouse or keyboard paused it.
    paused_by_person: bool,
    paused: bool,
    /// The card was on screen until then.
    card_until: Option<Instant>,
    /// The person stopped it. The engine may still be cutting the video.
    stopped: bool,
}

/// One run at a time.
static RUN: Mutex<Option<Run>> = parking_lot::const_mutex(None);
/// A run is being prepared: from the check to the engine's start.
static STARTING: AtomicBool = AtomicBool::new(false);
static NEXT_RUN: AtomicU64 = AtomicU64::new(1);

/// The run that ended last, for its card.
#[derive(Clone, Default)]
struct Ended {
    id: u64,
    recording: Option<String>,
    failed: bool,
}
static ENDED: Mutex<Ended> = parking_lot::const_mutex(Ended {
    id: 0,
    recording: None,
    failed: false,
});

pub(crate) fn running() -> bool {
    STARTING.load(Ordering::SeqCst) || RUN.lock().is_some()
}

/// Runs with no driver and no model, for UI work (`act-fake` builds only).
fn made_up() -> bool {
    cfg!(feature = "act-fake") && std::env::var_os("CLIPY_ACT_FAKE").is_some()
}

fn driver_ready() -> bool {
    made_up() || driver::status(&DriverConfig::default()).ready
}

/// Everything a run needs, or why it cannot start, in words for the person.
struct Ready {
    stored: Stored,
    planner: clipy_local_act::PlannerConfig,
    destination: Destination,
    /// Only one the person agreed to as well.
    backup: Option<(clipy_local_act::PlannerConfig, Destination)>,
}

/// Also while a take is being saved or uploaded: its windows and its Local
/// processing are still at work.
fn busy_recording(app: &AppHandle) -> bool {
    app.state::<crate::recording::RecordingController>().dto().phase != crate::types::RecordingPhase::Idle
        || crate::talk::show_take_in_progress()
}

/// What this computer has to have for a run, also for one without an AI.
fn check_here(app: &AppHandle) -> Result<Stored, String> {
    if !supported() {
        return Err(t("errors.doUnsupported"));
    }
    let stored = settings::load(app);
    if !stored.enabled {
        return Err(t("errors.doOff"));
    }
    if running() {
        return Err(t("errors.doRunning"));
    }
    if busy_recording(app) {
        return Err(t("errors.doRecording"));
    }
    #[cfg(target_os = "macos")]
    if !cidre::ax::is_process_trusted() {
        return Err(t("errors.doNeedsAccessibility"));
    }
    if !driver_ready() {
        let coming = INSTALLING.load(Ordering::SeqCst);
        return Err(t(if coming { "errors.doInstalling" } else { "errors.doNoDriver" }));
    }
    Ok(stored)
}

fn check(app: &AppHandle) -> Result<Ready, String> {
    let stored = check_here(app)?;
    let (planner, destination) = settings::chosen_planner(app, &stored)?;
    if !stored.agreed_to(&destination) {
        return Err(t("errors.doNotAgreed"));
    }
    let backup = settings::chosen_backup(app, &stored)
        .and_then(Result::ok)
        .filter(|(_, to)| stored.agreed_to(to));
    #[cfg(feature = "act-fake")]
    let planner = if made_up() { clipy_local_act::PlannerConfig::Fake } else { planner };
    Ok(Ready { stored, planner, destination, backup })
}

/// Is a choice, an agreement, the helper app or a permission missing, rather
/// than something else going on right now?
fn needs_setup(app: &AppHandle) -> bool {
    !running() && !busy_recording(app) && check(app).is_err()
}

/// Before the Do key listens: whether a run could start at all. When
/// something has to be set up first, Settings opens where it is.
pub(crate) fn ready_to_listen(app: &AppHandle) -> Result<(), String> {
    if can_be_told(app) {
        return Ok(());
    }
    let ready = check(app).map(|_| ());
    // A saved task can be said by its name before the rest is set up.
    if ready.is_err() && saved::may_run(app) {
        return Ok(());
    }
    if ready.is_err() && needs_setup(app) {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let _ = act_open_settings(app).await;
        });
    }
    ready
}

/// The Do key listens now. The driver and the model start while the person
/// still talks.
fn prepare_to_run(app: &AppHandle) {
    if let Ok(ready) = check(app) {
        prepare(ready, crate::clipboard_history::frontmost_target());
    }
}

/// Everything up and waiting for the task that is being said or typed.
static PREPARED: Mutex<Option<clipy_local_act::Prepared>> = parking_lot::const_mutex(None);

fn prepare(ready: Ready, target: Option<PasteTarget>) {
    if made_up() {
        return;
    }
    let prepared = clipy_local_act::prepare(run_config(&ready, target));
    *PREPARED.lock() = Some(prepared);
}

/// There was no task after all.
pub(crate) fn drop_prepared() {
    *PREPARED.lock() = None;
}

fn run_config(ready: &Ready, target: Option<PasteTarget>) -> ActConfig {
    let mut config = base_config(&ready.stored, ready.planner.clone(), target);
    config.backup = ready.backup.as_ref().map(|(planner, _)| Backup {
        planner: planner.clone(),
        before: Vec::new(),
    });
    config
}

fn base_config(stored: &Stored, planner: clipy_local_act::PlannerConfig, target: Option<PasteTarget>) -> ActConfig {
    let mut config = ActConfig::new(stored.effective_mode(), planner);
    config.picker = control_model::picker(stored.control_model, on_device::picker());
    config.record = !stored.skip_recording;
    config.may_come_forward = stored.drive_allowed;
    config.auto = true;
    config.system_open = !made_up();
    config.taught = stored.taught.clone();
    // The made-up run brings its own window, with a name for the card.
    config.focus = target
        .filter(|_| !made_up())
        .and_then(crate::clipboard_history::target_ids)
        .map(|(pid, window_id)| WindowRef {
            pid,
            window_id,
            app: None,
            title: None,
        });
    config
}

// ---------- What is said, while it is said ----------

/// Whether a task starts while the rest of it is still being said, a run at
/// work can be told something, and a task can go on from the one before. The
/// beta has it first.
fn talks_with_a_run(app: &AppHandle) -> bool {
    settings::ready_by_default(app) && !made_up()
}

/// The take that is on, and what of its words began already.
#[derive(Default)]
struct Take {
    id: u64,
    sentence: Sentence,
    /// Clear parts that no run has yet.
    clear: Vec<String>,
    /// The run that does them.
    run: Option<u64>,
    /// That run is being started.
    starting: bool,
    /// There was one, and it is over.
    ran: bool,
    /// The run was at work before the key went down, and waits.
    to_a_run: bool,
    /// "Never mind."
    stopped: bool,
    /// Only all the words together are the task.
    whole: bool,
    /// All its words. They came before the run was up.
    words: Option<String>,
    /// It ended without words.
    dropped: bool,
    /// What each pointing word pointed at, and how many of them a run has.
    pointed: Vec<Option<Pointed>>,
    given: usize,
}

static TAKE: Mutex<Option<Take>> = parking_lot::const_mutex(None);
static NEXT_TAKE: AtomicU64 = AtomicU64::new(1);

/// Is a run at work that takes the person's words? Not while it asks: the
/// answer to that is a press on the card.
pub(crate) fn can_be_told(app: &AppHandle) -> bool {
    talks_with_a_run(app)
        && RUN.lock().as_ref().is_some_and(|run| {
            let acts = matches!(run.mode, Mode::Background | Mode::Drive);
            acts && !run.stopped && run.question.is_none()
        })
}

/// The Do key listens. True: to a run that is at work, which waits now.
fn take_begins() -> bool {
    let run = RUN.lock().as_ref().filter(|run| run.handle.listens()).map(|run| run.id);
    pointing::begins();
    *TAKE.lock() = Some(Take {
        id: NEXT_TAKE.fetch_add(1, Ordering::SeqCst),
        run,
        to_a_run: run.is_some(),
        ..Take::default()
    });
    run.is_some()
}

/// Asks run `id` something. None when it is over.
fn tell<T>(id: u64, what: impl FnOnce(&ActHandle) -> T) -> Option<T> {
    RUN.lock().as_ref().filter(|run| run.id == id).map(|run| what(&run.handle))
}

/// Can a part of the task be done while the key may still be down? On a Mac
/// what goes to an app in the background says itself which keys are held.
/// Elsewhere a Ctrl that is held would become a part of every key and click.
/// Nobody has seen yet that a held Command never does, and Command+W closes
/// what a stray W would not, so with that key, or a combination, the task waits
/// for the end.
fn may_start_now(app: &AppHandle) -> bool {
    let mode = settings::load(app).effective_mode();
    match mode {
        Mode::Background => {
            crate::do_mode::on() || (cfg!(target_os = "macos") && !crate::talk::do_key_makes_shortcuts(app))
        }
        Mode::Drive => crate::do_mode::on(),
        _ => false,
    }
}

/// What was said so far, at a pause while the Do key is still held. `settled`:
/// a longer pause, as between two sentences. What is clear starts now.
pub(crate) fn heard_so_far(app: &AppHandle, words: &str, settled: bool) {
    if made_up() {
        return;
    }
    // A saved task can be called "go back to work".
    crate::do_mode::words_end(match clipy_local_act::ending(words) {
        Ending::Whole if saved::may_be_named(app, words) => Ending::Unsure,
        ending => ending,
    });
    let mut guard = TAKE.lock();
    let Some(take) = guard.as_mut() else { return };
    if take.to_a_run {
        if settled && clipy_local_act::says_stop(words) {
            take.stopped = true;
            if let Some(run) = take.run {
                stop_run(app, run);
            }
        }
        return;
    }
    if take.stopped || (teach::on(app) && clipy_local_act::sounds_like_a_lesson(words)) {
        return;
    }
    take.pointed = pointing::places(words);
    // The mouse can still be on its way to it, so a task that begins with
    // "this" waits for all of its words.
    let began = take.run.is_some() || take.starting || take.ran;
    take.whole |= !began && take.pointed.iter().any(Option::is_some);
    if take.whole || !talks_with_a_run(app) || !may_start_now(app) {
        return open_ahead(app, words);
    }
    match take.hear(words, settled) {
        Move::Wait => {}
        // Said whole, these words may name a saved task.
        Move::OpenAhead | Move::Start if saved::may_be_named(app, words) => {}
        Move::OpenAhead => open_ahead(app, words),
        Move::Start => start_now(app, take),
        Move::HandOver => hand_over(take),
        Move::Correct(said) => {
            let before = take.given;
            let at = take.points_at(&said);
            let told = take.run.and_then(|run| {
                tell(run, |run| {
                    run.points_at(at);
                    run.instead(&said)
                })
            });
            if told != Some(true) {
                take.given = before;
                take.lost_its_run();
                take.clear.push(said);
            }
        }
        Move::Stop => {
            take.stopped = true;
            if let Some(run) = take.run {
                stop_run(app, run);
            }
        }
    }
}

/// What the words so far ask for, right now.
#[derive(Debug, PartialEq, Eq)]
enum Move {
    Wait,
    /// Nothing, but an app that they name can open.
    OpenAhead,
    /// A run, for the first of `clear`.
    Start,
    /// The run that is on gets `clear`.
    HandOver,
    Correct(String),
    Stop,
}

impl Take {
    fn hear(&mut self, words: &str, settled: bool) -> Move {
        match self.sentence.so_far(words, settled) {
            Heard::Nothing if self.sentence.began() => Move::Wait,
            Heard::Nothing => Move::OpenAhead,
            Heard::Go(parts) => {
                self.clear.extend(parts);
                if self.run.is_some() {
                    return Move::HandOver;
                }
                if self.starting || self.ran {
                    return Move::Wait;
                }
                // Nothing follows yet, and opening an app needs no run.
                let opens = clipy_local_act::instant(&self.clear[0]);
                let opens = matches!(opens.as_deref(), Some([clipy_local_act::Command::Open { .. }]));
                if opens && self.clear.len() == 1 && self.sentence.is_all(words) {
                    Move::OpenAhead
                } else {
                    Move::Start
                }
            }
            Heard::Instead(said) if self.run.is_some() => Move::Correct(said),
            Heard::Instead(said) => {
                // It comes after what waits for the run. Without one, only
                // all the words together make sense.
                if self.starting || self.ran {
                    self.clear.push(said);
                } else {
                    self.whole = true;
                }
                Move::Wait
            }
            Heard::Stop => Move::Stop,
        }
    }

    /// What the pointing words of the next part pointed at.
    fn points_at(&mut self, part: &str) -> Vec<Pointed> {
        let from = self.given.min(self.pointed.len());
        let to = (from + pointing::count(part)).min(self.pointed.len());
        self.given = to;
        self.pointed[from..to].iter().flatten().cloned().collect()
    }

    /// The run is over before the sentence is.
    fn lost_its_run(&mut self) {
        self.run = None;
        self.ran = true;
    }
}

/// "Open Calculator" needs no key release to be clear: it opens now, and the
/// run that follows finds it in front.
fn open_ahead(app: &AppHandle, words: &str) {
    let Ok(ready) = check(app) else { return };
    let config = run_config(&ready, None);
    let words = words.to_string();
    tauri::async_runtime::spawn(async move {
        if clipy_local_act::open_ahead(&words, &config).await {
            tracing::info!("Do: opened before the key was let go");
        }
    });
}

/// Gives the run the parts that are clear. What it does not take any more is
/// left for the next one.
fn hand_over(take: &mut Take) {
    let Some(run) = take.run else { return };
    while let Some(part) = take.clear.first().cloned() {
        let before = take.given;
        let at = take.points_at(&part);
        let told = tell(run, |run| {
            run.points_at(at);
            run.goes_on(&part)
        });
        if told != Some(true) {
            take.given = before;
            take.lost_its_run();
            return;
        }
        take.clear.remove(0);
    }
}

/// Starts the run for a sentence that is still being said.
fn start_now(app: &AppHandle, take: &mut Take) {
    take.starting = true;
    let (id, first) = (take.id, take.clear.remove(0));
    let at = take.points_at(&first);
    let said_at = crate::do_mode::last_word();
    let target = crate::clipboard_history::frontmost_target();
    let prepared = PREPARED.lock().take();
    tracing::info!("Do: a part of the task starts while the rest is being said");
    crate::do_mode::task_begins();
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let begun = begin(&app, first, at, said_at, target, prepared, true).await;
        let mut guard = TAKE.lock();
        let Some(take) = guard.as_mut().filter(|take| take.id == id) else {
            drop(guard);
            if let Ok(run) = begun {
                stop_run(&app, run);
            }
            return;
        };
        take.starting = false;
        match begun {
            Ok(run) => {
                take.run = Some(run);
                hand_over(take);
                if take.stopped || take.dropped {
                    stop_run(&app, run);
                }
            }
            Err(message) => {
                // Said at the end, by the run that is tried then.
                tracing::warn!("Do: the first part did not start: {message}");
                take.whole = true;
                crate::do_mode::task_over(true);
            }
        }
        let words = take.words.take();
        let over = take.dropped || words.is_some();
        let take = if over { guard.take() } else { None };
        drop(guard);
        if let (Some(take), Some(words)) = (take, words) {
            said(&app, take, words);
        }
    });
}

/// The words of a Do take.
pub(crate) fn run_spoken(app: &AppHandle, words: String) {
    let at = pointing::places(&words);
    pointing::over();
    let take = {
        let mut guard = TAKE.lock();
        if let Some(take) = guard.as_mut() {
            take.pointed = at;
        }
        if let Some(take) = guard.as_mut().filter(|take| take.starting) {
            take.dropped = crate::do_mode::words_dropped();
            take.words = Some(words.clone()).filter(|_| !take.dropped);
            if !take.dropped {
                overlay::set(app, Some(first_ui(app, &words)));
            }
            return;
        }
        guard.take().unwrap_or_default()
    };
    said(app, take, words);
}

/// All of the take's words are here: what did not begin yet begins.
fn said(app: &AppHandle, mut take: Take, words: String) {
    // What was prepared goes when the take ends.
    if crate::do_mode::words_dropped() {
        return without_words(app, take);
    }
    if take.to_a_run {
        let Some(run) = take.run else { return };
        if take.stopped || clipy_local_act::says_stop(&words) {
            stop_run(app, run);
            overlay::show_run(app);
            return;
        }
        teach::heard_by_a_run(app, &words);
        let at = take.points_at(&words);
        let heard = tell(run, |run| {
            run.points_at(at.clone());
            let heard = if clipy_local_act::says_more(&words) {
                run.goes_on(&words)
            } else {
                run.instead(&words)
            };
            run.said_all();
            // Whoever says how to go on wants it to go on.
            run.resume();
            heard
        });
        if heard == Some(true) {
            tracing::info!("Do: a run at work was told something");
            crate::do_mode::task_begins();
            overlay::show_run(app);
            return;
        }
        // It ended meanwhile. The next one knows what it did.
        return start_spoken(app, words, at);
    }
    if take.stopped {
        if !overlay::show_run(app) {
            drop_prepared();
            overlay::set(app, None);
        }
        return;
    }
    let left = match take.run.is_some() || take.ran {
        false => {
            // Also when a part went to a run that did not start.
            take.given = 0;
            let at = take.points_at(&words);
            return start_spoken(app, words, at);
        }
        true => take.sentence.whole(&words),
    };
    let given = take.given;
    if let Some(run) = take.run {
        let heard = match &left {
            Heard::Nothing => Some(true),
            Heard::Go(parts) => {
                let parts: Vec<_> = parts.iter().map(|part| (part, take.points_at(part))).collect();
                tell(run, |run| {
                    parts.into_iter().all(|(part, at)| {
                        run.points_at(at);
                        run.goes_on(part)
                    })
                })
            }
            Heard::Instead(words) => {
                let at = take.points_at(words);
                tell(run, |run| {
                    run.points_at(at);
                    run.instead(words)
                })
            }
            Heard::Stop => {
                stop_run(app, run);
                Some(true)
            }
        };
        let said_at = crate::do_mode::last_word();
        tell(run, |run| {
            if let Some(at) = said_at {
                run.last_word_at(at);
            }
            run.said_all();
        });
        if heard == Some(true) {
            overlay::show_run(app);
            return;
        }
    }
    // The run ended before it had all of it.
    let mut rest = std::mem::take(&mut take.clear);
    match left {
        Heard::Go(parts) => rest.extend(parts),
        Heard::Instead(words) => rest.push(words),
        Heard::Stop => rest.clear(),
        Heard::Nothing => {}
    }
    if rest.is_empty() {
        overlay::show_run(app);
    } else {
        let rest = rest.join(", ");
        take.given = given;
        let at = take.points_at(&rest);
        start_spoken(app, rest, at);
    }
}

/// The take is over, whichever way. One that had words is gone by now.
fn take_ended(app: &AppHandle) {
    pointing::over();
    let mut guard = TAKE.lock();
    if let Some(take) = guard.as_mut().filter(|take| take.starting) {
        take.dropped |= take.words.is_none();
        return;
    }
    let take = guard.take();
    drop(guard);
    if let Some(take) = take {
        without_words(app, take);
    }
}

fn without_words(app: &AppHandle, take: Take) {
    let Some(run) = take.run else { return };
    if take.to_a_run {
        // It goes on as if nothing had been said.
        tell(run, ActHandle::said_all);
    } else {
        // Nobody finished the sentence.
        stop_run(app, run);
    }
}

fn start_spoken(app: &AppHandle, words: String, at: Vec<Pointed>) {
    if teach::heard(app, &words) {
        return;
    }
    let after_done = crate::do_mode::after_a_done_task();
    if clipy_local_act::says_nothing(&words, after_done) && !saved::may_be_named(app, &words) {
        tracing::info!("Do: only a sound was said, or nothing to do");
        drop_prepared();
        match crate::do_mode::on() {
            true => crate::do_mode::heard_no_words(),
            false => notify(app, &t("notifications.doNoWords")),
        }
        return;
    }
    // The companion never takes the keyboard, so the app in front is still
    // the one the person was looking at.
    let target = crate::clipboard_history::frontmost_target();
    // Shown at once: the take's own state ends as this returns, and what was
    // prepared for it with it.
    overlay::set(app, Some(first_ui(app, &words)));
    let prepared = PREPARED.lock().take();
    let said_at = crate::do_mode::last_word();
    let app = app.clone();
    crate::do_mode::task_begins();
    tauri::async_runtime::spawn(async move {
        let started = match saved::named(&app, &words) {
            Some(task) => saved::run(&app, task, said_at, target).await,
            None => begin(&app, words, at, said_at, target, prepared, false).await.map(drop),
        };
        if let Err(message) = started {
            crate::do_mode::task_over(false);
            overlay::set(&app, None);
            notify(&app, &message);
            if needs_setup(&app) {
                let _ = act_open_settings(app).await;
            }
        }
    });
}

// ---------- What came before ----------

/// A run that is over, for a task that goes on from it. In memory only.
struct Past {
    run: Before,
    /// Where its data went. A run whose data goes elsewhere hears nothing of
    /// it: the person agreed to that place, not to the other.
    agreements: Vec<String>,
    at: Instant,
}
static PAST: Mutex<Vec<Past>> = parking_lot::const_mutex(Vec::new());
/// Longer ago than this it is another matter.
const GOES_ON_FOR: Duration = Duration::from_secs(10 * 60);
const MAX_PAST: usize = 3;

fn remember(run: Before, agreements: Vec<String>) {
    let mut past = PAST.lock();
    past.push(Past { run, agreements, at: Instant::now() });
    let from = past.len().saturating_sub(MAX_PAST);
    past.drain(..from);
}

fn before(agreement: &str) -> Vec<Before> {
    let mut past = PAST.lock();
    past.retain(|past| past.at.elapsed() < GOES_ON_FOR);
    let same = past.iter().filter(|past| past.agreements.iter().any(|a| a == agreement));
    same.map(|past| past.run.clone()).collect()
}

fn first_ui(app: &AppHandle, task: &str) -> overlay::Ui {
    overlay::Ui {
        phase: Phase::Thinking,
        mode: Some(settings::load(app).effective_mode()),
        task: task.trim().to_string(),
        ..overlay::Ui::default()
    }
}

/// Resets [`STARTING`] on every way out.
struct Starting;

impl Starting {
    fn take() -> Option<Self> {
        // Not `then_some`: a refused `Self` would be dropped and clear the flag.
        (!STARTING.swap(true, Ordering::SeqCst)).then(|| Self)
    }
}

impl Drop for Starting {
    fn drop(&mut self) {
        STARTING.store(false, Ordering::SeqCst);
    }
}

#[allow(clippy::too_many_arguments)]
async fn begin(
    app: &AppHandle,
    task: String,
    pointed: Vec<Pointed>,
    said_at: Option<Instant>,
    target: Option<PasteTarget>,
    prepared: Option<clipy_local_act::Prepared>,
    talking: bool,
) -> Result<u64, String> {
    let task: String = task.trim().chars().take(MAX_TASK_CHARS).collect();
    if task.is_empty() {
        return Err(t("notifications.doNoWords"));
    }
    begin_as(app, task.clone(), task, pointed, said_at, target, prepared, talking, None).await
}

/// `title` is what the person sees of the task. `before`: what came before
/// it, instead of the runs that were just over.
#[allow(clippy::too_many_arguments)]
async fn begin_as(
    app: &AppHandle,
    title: String,
    task: String,
    pointed: Vec<Pointed>,
    said_at: Option<Instant>,
    target: Option<PasteTarget>,
    prepared: Option<clipy_local_act::Prepared>,
    talking: bool,
    came_before: Option<Vec<Before>>,
) -> Result<u64, String> {
    let ready = check(app)?;
    let mut config = run_config(&ready, target);
    config.talking = talking;
    config.pointed = pointed;
    config.said_at = said_at;
    let talks = talks_with_a_run(app);
    let known = |to: &Destination| match &came_before {
        Some(runs) => runs.clone(),
        None if talks => before(&to.agreement()),
        None => Vec::new(),
    };
    config.before = known(&ready.destination);
    if let (Some(backup), Some((_, to))) = (&mut config.backup, &ready.backup) {
        backup.before = known(to);
    }
    let sent_to = SentTo {
        taught: config.taught.clone(),
        tutorial: false,
        backup_chosen: ready.stored.backup.is_some(),
        first: ready.destination,
        backup: ready.backup.map(|(_, to)| to),
        went_on: None,
    };
    launch(app, title, config.mode, Some(sent_to), None, move || {
        Ok(match prepared {
            Some(prepared) => prepared.start(task, config),
            None => clipy_local_act::start(task, config),
        })
    })
    .await
}

/// A guide through a recording or a tutorial, called `title` on screen.
/// `before`: what has to be done before its words go to these destinations,
/// the second when the first is at its limit.
async fn begin_guide(
    app: &AppHandle,
    title: String,
    task: String,
    material: clipy_local_act::Guide,
    before: impl FnOnce(&Destination, Option<&Destination>) -> Result<(), String>,
) -> Result<u64, String> {
    let ready = check(app)?;
    let mut config = run_config(&ready, crate::clipboard_history::frontmost_target());
    config.mode = Mode::Guide;
    config.limits.max_duration = guide::MAX_DURATION;
    config.guide = Some(material);
    // It goes by the tutorial. So the statement about it stays short and true.
    config.taught.clear();
    let sent_to = SentTo {
        taught: Vec::new(),
        tutorial: true,
        backup_chosen: ready.stored.backup.is_some(),
        first: ready.destination,
        backup: ready.backup.map(|(_, to)| to),
        went_on: None,
    };
    before(&sent_to.first, sent_to.backup.as_ref())?;
    launch(app, title, Mode::Guide, Some(sent_to), None, move || {
        Ok(clipy_local_act::start(task, config))
    })
    .await
}

type Started = (ActHandle, tokio::sync::mpsc::UnboundedReceiver<ActEvent>);

/// Starts a run and shows it to its end. `engine` begins it, once the stop
/// key is watched.
async fn launch(
    app: &AppHandle,
    task: String,
    mode: Mode,
    sent_to: Option<SentTo>,
    repeating: Option<saved::Repeating>,
    engine: impl FnOnce() -> Result<Started, String>,
) -> Result<u64, String> {
    let Some(starting) = Starting::take() else {
        return Err(t("errors.doRunning"));
    };
    let id = NEXT_RUN.fetch_add(1, Ordering::SeqCst);

    let signal_app = app.clone();
    let watch = Watch::start(mode == Mode::Drive, move |signal| match signal {
        Signal::Stop => stop_run(&signal_app, id),
        Signal::PersonInput => person_input(id),
    });
    if !watch.ready().await {
        return Err(t("errors.doNoStopKey"));
    }

    tracing::info!(mode = mode.id(), saved = repeating.is_some(), "Do: a run starts");
    let (handle, mut events) = engine()?;
    *RUN.lock() = Some(Run {
        id,
        handle,
        watch,
        mode,
        question: None,
        paused_by_person: false,
        paused: false,
        card_until: None,
        stopped: false,
    });
    drop(starting);
    *ENDED.lock() = Ended::default();
    let mut first = first_ui(app, &task);
    first.mode = Some(mode);
    overlay::update_run(app, |ui| *ui = first);

    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut shown = Shown {
            app: app.clone(),
            run: id,
            mode,
            task,
            place: None,
            steps: BTreeMap::new(),
            turn: None,
            sent_to,
            note: None,
            at_limit: None,
            repeating,
            saving: saved::Saving::default(),
            at: None,
        };
        let mut check_watch = tokio::time::interval(Duration::from_secs(1));
        let mut ended = false;
        loop {
            tokio::select! {
                event = events.recv() => {
                    let Some(event) = event else { break };
                    ended = event.is_last();
                    shown.event(event);
                    if ended {
                        break;
                    }
                }
                // Without its stop key a run does not go on.
                _ = check_watch.tick() => {
                    let lost = RUN.lock().as_ref().is_some_and(|run| run.id == id && !run.watch.alive());
                    if lost {
                        tracing::warn!("Do: the stop key is no longer watched, stopping the run");
                        stop_run(&app, id);
                    }
                }
            }
        }
        if !ended {
            shown.event(ActEvent::Failed {
                message: String::new(),
                run_dir: None,
            });
        }
    });
    Ok(id)
}

/// Stops run `id`. At once: nothing more is sent after this, and the
/// companion says so while the engine still saves the video.
fn stop_run(app: &AppHandle, id: u64) {
    {
        let mut run = RUN.lock();
        let Some(run) = run.as_mut().filter(|run| run.id == id && !run.stopped) else {
            return;
        };
        run.handle.stop();
        run.stopped = true;
        run.question = None;
    }
    tracing::info!("Do: stopped by the person");
    crate::do_mode::off();
    overlay::clear_marks(app);
    overlay::update_run(app, |ui| {
        ui.phase = Phase::Stopped;
        ui.card = None;
    });
}

/// The person typed, clicked or moved the mouse while run `id` was on.
/// Called on the watching thread.
fn person_input(id: u64) {
    // The hand on the Do key, while the run waits for their words. A run that
    // does the first part of a sentence does not wait: it stops for a hand.
    if TAKE.lock().as_ref().is_some_and(|take| take.to_a_run) {
        return;
    }
    let mut run = RUN.lock();
    let Some(run) = run.as_mut().filter(|run| run.id == id) else {
        return;
    };
    let at_the_card = run.question.is_some()
        || run.card_until.is_some_and(|until| until.elapsed() < AFTER_CARD);
    if run.mode != Mode::Drive || run.paused || run.stopped || at_the_card {
        return;
    }
    run.paused = true;
    run.paused_by_person = true;
    run.handle.pause();
}

/// Where a run's data goes.
struct SentTo {
    first: Destination,
    /// A backup is chosen in Settings, agreed to or not.
    backup_chosen: bool,
    backup: Option<Destination>,
    /// The backup, once the data went there too.
    went_on: Option<Destination>,
    /// What the person had taught it.
    taught: Vec<clipy_local_act::Taught>,
    /// The words of a tutorial went along.
    tutorial: bool,
}

/// Follows one run's events onto the screen.
struct Shown {
    app: AppHandle,
    run: u64,
    mode: Mode,
    task: String,
    /// The app or window the run works in.
    place: Option<String>,
    steps: BTreeMap<u32, StepLine>,
    /// Guide: what to do now, from the sentence or the first label that came
    /// with this turn's shapes.
    turn: Option<String>,
    /// None: a saved task, which goes to no AI.
    sent_to: Option<SentTo>,
    /// The quiet line on the card about the backup.
    note: Option<String>,
    /// The limit was reached with no backup: when it is over, if known.
    at_limit: Option<Option<i64>>,
    /// The saved task it repeats.
    repeating: Option<saved::Repeating>,
    saving: saved::Saving,
    /// The step of a tutorial that it is at, and how many there are.
    at: Option<(u32, u32)>,
}

impl Shown {
    fn with_run(&self, change: impl FnOnce(&mut Run)) {
        if let Some(run) = RUN.lock().as_mut().filter(|run| run.id == self.run) {
            change(run);
        }
    }

    fn show(&self, change: impl FnOnce(&mut overlay::Ui)) {
        overlay::update_run(&self.app, |ui| {
            ui.mode = Some(self.mode);
            ui.task.clone_from(&self.task);
            change(ui);
        });
    }

    fn event(&mut self, event: ActEvent) {
        // What was on its way when the person stopped it is not news.
        let stopped = RUN.lock().as_ref().is_some_and(|run| run.id == self.run && run.stopped);
        if stopped && !event.is_last() {
            return;
        }
        match event {
            ActEvent::Started { target, recording, .. } => {
                self.place = target.and_then(|window| {
                    [window.app, window.title]
                        .into_iter()
                        .flatten()
                        .find(|name| !name.trim().is_empty())
                });
                self.show(|ui| {
                    ui.phase = Phase::Thinking;
                    ui.recording = recording;
                });
            }
            ActEvent::Task { task } => {
                self.task = task;
                self.show(|_| {});
            }
            ActEvent::Thinking => {
                self.turn = None;
                self.with_run(|run| run.watch.run_types(false));
                self.show(|ui| {
                    ui.phase = Phase::Thinking;
                    ui.card = None;
                });
            }
            ActEvent::LimitReached { until_ms, backup, asked } => self.limit(until_ms, backup, asked),
            ActEvent::Step {
                n,
                action,
                label,
                bounds,
                status,
                note,
            } => self.step(n, &action, label, bounds, status, note),
            ActEvent::Confirm {
                id,
                kind,
                why,
                label,
                bounds,
                expires_in_ms,
            } => {
                self.with_run(|run| run.question = Some(id.clone()));
                overlay::mark(&self.app, |marks| marks.target = bounds);
                // The engine's words mostly name the app already, from the
                // target itself.
                let place = self.place.clone().filter(|_| !label.contains(" in "));
                self.show(|ui| {
                    ui.phase = Phase::Working;
                    ui.card = Some(Card::Confirm {
                        id,
                        risk: kind,
                        what: label,
                        why,
                        place,
                        expires_at_ms: now_ms() + expires_in_ms,
                        total_ms: expires_in_ms,
                    });
                });
            }
            ActEvent::ConfirmClosed { .. } => {
                self.with_run(|run| {
                    run.question = None;
                    run.card_until = Some(Instant::now());
                });
                self.show(|ui| ui.card = None);
            }
            ActEvent::Say { text } => {
                self.turn = Some(text.clone());
                self.show(|ui| ui.line = text);
            }
            ActEvent::Pointed { word, label } => {
                let line = t_with("notifications.doPointed", &[("word", word), ("name", label)]);
                self.show(|ui| ui.line = line);
            }
            ActEvent::GuideStep { n, of } => self.at = Some((n, of)),
            ActEvent::Overlay { shape } => overlay::mark(&self.app, |marks| match shape {
                Shape::Clear => marks.shapes.clear(),
                shape => marks.shapes.push(shape),
            }),
            ActEvent::Paused { reason } => {
                let mut by_person = reason == PauseReason::UserInput;
                self.with_run(|run| {
                    run.paused = true;
                    by_person |= run.paused_by_person;
                    run.paused_by_person = by_person;
                });
                self.show(|ui| {
                    ui.phase = Phase::Paused;
                    ui.card = Some(overlay::paused_card(reason, by_person));
                });
            }
            ActEvent::Resumed => {
                self.with_run(|run| {
                    run.paused = false;
                    run.paused_by_person = false;
                    run.card_until = Some(Instant::now());
                });
                self.show(|ui| {
                    ui.phase = Phase::Thinking;
                    ui.card = None;
                });
            }
            ActEvent::Repeatable { draft, why } => {
                self.saving = saved::done(draft, why);
                let _ = self.app.emit(EVENT_SETTINGS, ());
            }
            // Said at once. The video follows with `Finished`.
            ActEvent::Ending { outcome, summary } => {
                let (phase, how) = ended_as(outcome);
                overlay::clear_marks(&self.app);
                self.show(|ui| {
                    ui.phase = phase;
                    ui.card = Some(self.ended_card(how, summary, false));
                });
            }
            ActEvent::Finished {
                outcome,
                summary,
                run_dir,
                video,
                ..
            } => {
                let (phase, how) = ended_as(outcome);
                self.end(phase, how, summary, Some(run_dir), video);
            }
            ActEvent::Failed { message, run_dir } => {
                let message = self.limit_words().unwrap_or(message);
                self.end(Phase::Failed, "failed", message, run_dir, None);
            }
        }
    }

    fn step(
        &mut self,
        n: u32,
        action: &str,
        label: String,
        bounds: Option<clipy_local_act::Bounds>,
        status: StepStatus,
        note: Option<String>,
    ) {
        if action == "open" && status == StepStatus::Done {
            self.place = opened_place(&label);
        }
        self.steps.insert(
            n,
            StepLine {
                n,
                label: label.clone(),
                status,
            },
        );
        self.with_run(|run| run.watch.run_types(status == StepStatus::Running && action != "press"));
        // An arrow or a circle only says "Look here".
        let turn = match status {
            StepStatus::Waiting => self.turn.get_or_insert_with(|| label.clone()).clone(),
            _ => String::new(),
        };
        let on_screen = matches!(status, StepStatus::Running | StepStatus::Planned | StepStatus::Waiting);
        // Guide draws its own shapes.
        if self.mode != Mode::Guide {
            overlay::mark(&self.app, |marks| marks.target = bounds.filter(|_| on_screen));
        }
        let (at, of) = self.at.unzip();
        self.show(|ui| {
            ui.phase = Phase::Working;
            match status {
                StepStatus::Waiting => ui.card = Some(Card::Step { n, text: turn, at, of }),
                StepStatus::Refused | StepStatus::Declined | StepStatus::Failed => {
                    ui.card = None;
                    ui.line = note.unwrap_or(label);
                }
                _ => {
                    ui.card = None;
                    ui.line = label;
                }
            }
        });
    }

    fn limit(&mut self, until_ms: Option<i64>, backup: bool, asked: bool) {
        let Some(to) = &mut self.sent_to else { return };
        let Some(next) = to.backup.take().filter(|_| backup) else {
            self.at_limit = Some(until_ms);
            return;
        };
        let names = [("name", to.first.called()), ("next", next.called())];
        let line = t_with("notifications.doCarriesOn", &names);
        self.note = Some(t_with("notifications.doTookOver", &names));
        // Its limit was known: nothing was sent to the first one.
        if asked {
            to.went_on = Some(next);
        } else {
            to.first = next;
        }
        self.show(|ui| {
            ui.card = None;
            ui.line = line;
        });
    }

    /// Why it failed, when that was a usage limit.
    fn limit_words(&self) -> Option<String> {
        self.at_limit?;
        let to = self.sent_to.as_ref()?;
        let hint = if to.backup_chosen { "errors.doBackupNotReady" } else { "errors.doChooseBackup" };
        let limit = t_with("errors.doLimit", &[("name", to.first.called())]);
        Some(format!("{limit} {}", t(hint)))
    }

    fn ended_card(&self, how: &'static str, summary: String, recording: bool) -> Card {
        Card::Ended {
            how,
            summary,
            steps: self.steps.values().cloned().collect(),
            recording,
            guide: self.mode == Mode::Guide && how == "done",
            // A failure says it in its own words.
            note: self.note.clone().filter(|_| how != "failed"),
            again_at_ms: self.at_limit.flatten(),
            saving: self.saving,
            finish: self.repeating.is_some() && how == "lost",
        }
    }

    fn end(
        &mut self,
        phase: Phase,
        how: &'static str,
        summary: String,
        run_dir: Option<PathBuf>,
        video: Option<PathBuf>,
    ) {
        // The watch and the handle go with it.
        let run = {
            let mut run = RUN.lock();
            if run.as_ref().is_some_and(|run| run.id == self.run) {
                run.take()
            } else {
                None
            }
        };
        drop(run);
        tracing::info!(how, steps = self.steps.len(), "Do: a run ended");
        overlay::clear_marks(&self.app);
        if let Some(repeating) = self.repeating.as_ref().filter(|_| how == "lost") {
            saved::stopped(repeating, &self.steps, &summary);
        }
        let video = video.filter(|video| video.is_file());
        *ENDED.lock() = Ended {
            id: self.run,
            recording: None,
            failed: false,
        };
        let recording = video.is_some();
        if self.mode != Mode::Guide {
            let run = Before {
                task: self.task.clone(),
                outcome: match how {
                    "done" => Some(Outcome::Done),
                    "question" => Some(Outcome::Question),
                    "limit" => Some(Outcome::Limit),
                    "stopped" => Some(Outcome::Stopped),
                    _ => None,
                },
                summary: summary.clone(),
                steps: self.steps.values().map(|step| step.label.clone()).collect(),
            };
            // One that went to no AI is not told to one later either.
            if let Some(to) = &self.sent_to {
                let went_to = std::iter::once(&to.first).chain(&to.went_on);
                remember(run, went_to.map(Destination::agreement).collect());
            }
        }
        self.show(|ui| {
            ui.phase = phase;
            ui.card = Some(self.ended_card(how, summary.clone(), recording));
        });
        crate::do_mode::task_over(how == "done");
        crate::talk::tip_triggers::do_over(&self.app);
        // Never the summary: it can quote the screen, and a notification can
        // show on a locked one. Stopping it by hand needs no news.
        // Nor does Do mode: it listens again, and its bar shows the result.
        if let Some(news) = end_news(how).filter(|_| !crate::do_mode::on()) {
            notify(&self.app, &t(news));
        }
        let (Some(video), Some(run_dir)) = (video, run_dir) else {
            return;
        };
        let statement = self.sent_to.as_ref().map_or(saved::STATEMENT.into(), |to| {
            let taught = clipy_local_act::uses_what_was_taught(&self.task, &to.taught);
            let statement = settings::statement(&to.first, to.went_on.as_ref(), taught);
            if to.tutorial {
                format!("{statement} {}", guide::statement(&to.first, to.went_on.as_ref()))
            } else {
                statement
            }
        });
        let import = crate::local::act_run::Run {
            video,
            title: self.task.clone(),
            summary,
            notes: notes(&run_dir, &self.steps),
            statement,
        };
        let (app, id) = (self.app.clone(), self.run);
        tauri::async_runtime::spawn_blocking(move || {
            let imported = crate::local::act_run::import(&app, &import);
            if let Err(error) = &imported {
                tracing::warn!("Do: the run was not added to the library: {error:#}");
            }
            let mut ended = ENDED.lock();
            if ended.id == id {
                ended.failed = imported.is_err();
                ended.recording = imported.ok();
            }
        });
    }
}

fn ended_as(outcome: Outcome) -> (Phase, &'static str) {
    match outcome {
        Outcome::Done => (Phase::Done, "done"),
        Outcome::Question => (Phase::Paused, "question"),
        Outcome::Limit => (Phase::Stopped, "limit"),
        Outcome::Stopped => (Phase::Stopped, "stopped"),
        Outcome::Lost => (Phase::Paused, "lost"),
    }
}

/// Where the run works after "Open ...": the app. After a web page, or when in
/// doubt, nothing: the question must never name a place the run has left.
fn opened_place(label: &str) -> Option<String> {
    let name = label.strip_prefix("Open ")?.trim();
    (!name.is_empty() && !name.contains(['.', '/', ':'])).then(|| name.to_string())
}

/// The steps with their time on the video, from the run's `steps.jsonl`, and
/// their words from what was shown.
fn notes(run_dir: &Path, steps: &BTreeMap<u32, StepLine>) -> Vec<NarrationNote> {
    let text = std::fs::read_to_string(run_dir.join("steps.jsonl")).unwrap_or_default();
    notes_from(&text, steps)
}

fn notes_from(jsonl: &str, steps: &BTreeMap<u32, StepLine>) -> Vec<NarrationNote> {
    jsonl
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter_map(|line| {
            let at = line["tMs"].as_u64()?;
            let step = u32::try_from(line["n"].as_u64()?).ok().and_then(|n| steps.get(&n))?;
            let how = match step.status {
                StepStatus::Refused => " (not allowed, so not done)",
                StepStatus::Declined => " (you said no, so not done)",
                StepStatus::Failed => " (did not work)",
                StepStatus::Planned => " (only planned)",
                _ => "",
            };
            Some(NarrationNote {
                start_ms: at,
                text: format!("{}{how}", step.label),
            })
        })
        .collect()
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or_default()
}

/// The notification for how a run ended.
fn end_news(how: &str) -> Option<&'static str> {
    match how {
        "stopped" => None,
        "done" => Some("notifications.doDone"),
        "question" => Some("notifications.doQuestion"),
        _ => Some("notifications.doNotFinished"),
    }
}

fn notify(app: &AppHandle, body: &str) {
    use tauri_plugin_notification::NotificationExt;
    let _ = app
        .notification()
        .builder()
        .title(t("windowTitles.do"))
        .body(body)
        .show();
}

// ---------- Settings commands ----------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DriverDto {
    ready: bool,
    version: String,
    /// There is a download for this computer.
    supported: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActSettingsDto {
    supported: bool,
    enabled: bool,
    mode: Mode,
    drive_allowed: bool,
    brain: Brain,
    backup: Option<Brain>,
    pictures: bool,
    record: bool,
    local_app: LocalApp,
    local_model: String,
    driver: DriverDto,
    /// Where a run's data would go, or why that cannot be said yet.
    destination: Option<Destination>,
    problem: Option<String>,
    /// The person agreed to exactly this destination.
    agreed: bool,
    /// What the person taught it, where it can be taught.
    taught: Option<Vec<clipy_local_act::Taught>>,
    /// The model that picks controls on this Mac, where one can run.
    control_model: Option<control_model::ControlModelDto>,
    /// The same three for the backup.
    backup_destination: Option<Destination>,
    backup_problem: Option<String>,
    backup_agreed: bool,
}

fn dto(app: &AppHandle) -> ActSettingsDto {
    let stored = settings::load(app);
    let driver = driver::status(&DriverConfig::default());
    let (destination, problem) = match settings::chosen_planner(app, &stored) {
        Ok((_, destination)) => (Some(destination), None),
        Err(message) => (None, Some(message)),
    };
    let (backup_destination, backup_problem) = match settings::chosen_backup(app, &stored) {
        Some(Ok((_, destination))) => (Some(destination), None),
        Some(Err(message)) => (None, Some(message)),
        None => (None, None),
    };
    let agreed = |to: &Option<Destination>| to.as_ref().is_some_and(|to| stored.agreed_to(to));
    let supported = supported();
    ActSettingsDto {
        supported,
        enabled: supported && stored.enabled,
        mode: stored.effective_mode(),
        drive_allowed: stored.drive_allowed,
        brain: stored.brain,
        backup: stored.backup,
        pictures: stored.pictures,
        record: !stored.skip_recording,
        local_app: stored.local_app,
        agreed: agreed(&destination),
        backup_agreed: agreed(&backup_destination),
        local_model: stored.local_model,
        driver: DriverDto {
            ready: made_up() || driver.ready,
            version: driver.version,
            supported: driver.supported,
        },
        destination,
        problem,
        taught: teach::listed(app, stored.taught),
        control_model: control_model::dto(stored.control_model),
        backup_destination,
        backup_problem,
    }
}

/// Async: it reads files, the driver's included.
#[tauri::command]
pub async fn get_act_settings(app: AppHandle) -> ActSettingsDto {
    dto(&app)
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActSettingsChange {
    enabled: Option<bool>,
    mode: Option<Mode>,
    drive_allowed: Option<bool>,
    brain: Option<Brain>,
    /// Null: no backup.
    #[serde(default, deserialize_with = "or_null")]
    backup: Option<Option<Brain>>,
    pictures: Option<bool>,
    record: Option<bool>,
    local_app: Option<LocalApp>,
    local_model: Option<String>,
    control_model: Option<bool>,
}

/// Null is a choice here, not a field that was left out.
fn or_null<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Option<Option<Brain>>, D::Error> {
    serde::Deserialize::deserialize(from).map(Some)
}

fn apply(stored: &mut Stored, change: ActSettingsChange) {
    if let Some(on) = change.drive_allowed {
        stored.drive_allowed = on;
        if !on && stored.mode == Mode::Drive {
            stored.mode = Mode::Background;
        }
    }
    if let Some(mode) = change.mode {
        stored.mode = mode;
    }
    if let Some(on) = change.enabled {
        stored.enabled = on;
    }
    if let Some(brain) = change.brain {
        stored.brain = brain;
    }
    if let Some(backup) = change.backup {
        stored.backup = backup;
    }
    if stored.backup == Some(stored.brain) {
        stored.backup = None;
    }
    if let Some(on) = change.pictures {
        stored.pictures = on;
    }
    if let Some(on) = change.record {
        stored.skip_recording = !on;
    }
    if let Some(app) = change.local_app {
        stored.local_app = app;
    }
    if let Some(model) = change.local_model {
        stored.local_model = model.trim().to_string();
    }
    if let Some(on) = change.control_model {
        stored.control_model = on;
    }
}

/// One settings change at a time.
static SAVING: Mutex<()> = parking_lot::const_mutex(());

fn change_settings(app: &AppHandle, change: impl FnOnce(&mut Stored) -> Result<(), String>) -> Result<ActSettingsDto, String> {
    {
        let _one = SAVING.lock();
        let mut stored = settings::load(app);
        change(&mut stored)?;
        settings::save(app, &stored)?;
    }
    // Do's key listens only while Do is on.
    if let Err(err) = crate::talk::combo::sync(app) {
        tracing::warn!("the Do key is not available: {err}");
    }
    let _ = app.emit(EVENT_SETTINGS, ());
    Ok(dto(app))
}

#[tauri::command]
pub async fn set_act_settings(app: AppHandle, change: ActSettingsChange) -> Result<ActSettingsDto, String> {
    if running() {
        return Err(t("errors.doRunning"));
    }
    if change.control_model == Some(false) {
        control_model::turned_off();
    }
    change_settings(&app, |stored| {
        apply(stored, change);
        Ok(())
    })
}

/// The person pressed Agree under the disclosure. `agreement` is what the
/// page showed: anything else on disk by now asks again.
#[tauri::command]
pub async fn agree_act(app: AppHandle, destination: AgreedTo) -> Result<ActSettingsDto, String> {
    let handle = app.clone();
    change_settings(&app, move |stored| {
        let shown = |now: &Destination| {
            now.kind == destination.kind && now.host == destination.host && now.pictures == destination.pictures
        };
        let chosen = [Some(settings::chosen_planner(&handle, stored)), settings::chosen_backup(&handle, stored)];
        let mut chosen = chosen.into_iter().flatten().flatten().map(|(_, now)| now);
        let now = chosen.find(shown).ok_or_else(|| t("errors.doNotAgreed"))?;
        let taught = teach::listed(&handle, stored.taught.clone()).is_some();
        stored.agree(&now, taught);
        Ok(())
    })
}

/// The destination the page showed.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgreedTo {
    kind: settings::DestinationKind,
    host: String,
    pictures: bool,
}

static INSTALLING: AtomicBool = AtomicBool::new(false);

/// Downloads the driver. The page calls it only from the button under the
/// words that say what is downloaded and what it can do.
#[tauri::command]
pub async fn install_act_driver(app: AppHandle) -> Result<ActSettingsDto, String> {
    install_driver(&app).await?;
    Ok(dto(&app))
}

/// How long after launch the beta fetches the helper app.
const FETCH_AFTER: Duration = Duration::from_secs(15);

/// The beta has the helper app ready before the first task. It is only
/// downloaded: nothing starts it before a task the person agreed to.
pub(crate) fn init(app: &AppHandle) {
    if !settings::ready_by_default(app) || !supported() {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(FETCH_AFTER).await;
        let wanted = settings::enabled(&app) && !driver_ready();
        if !wanted || !driver::status(&DriverConfig::default()).supported {
            return;
        }
        match install_driver(&app).await {
            Ok(()) => tracing::info!("Do: the helper app is ready"),
            // The button in Settings is still there, and the next launch.
            Err(error) => tracing::warn!("Do: the helper app was not fetched: {error}"),
        }
    });
}

async fn install_driver(app: &AppHandle) -> Result<(), String> {
    if INSTALLING.swap(true, Ordering::SeqCst) {
        return Err(t("errors.doInstalling"));
    }
    let progress_app = app.clone();
    let mut last = Instant::now() - Duration::from_secs(1);
    let result = driver::install(&DriverConfig::default(), move |progress: InstallProgress| {
        // A download reports every chunk; the page needs a few a second.
        let chatty = matches!(progress, InstallProgress::Downloading { .. });
        if chatty && last.elapsed() < Duration::from_millis(120) {
            return;
        }
        last = Instant::now();
        let _ = progress_app.emit(EVENT_INSTALL, progress);
    })
    .await;
    INSTALLING.store(false, Ordering::SeqCst);
    result.map_err(|error| t_with("errors.doInstallFailed", &[("reason", error.to_string().as_str())]))?;
    let _ = app.emit(EVENT_SETTINGS, ());
    Ok(())
}

// ---------- The companion, the marks and the card ----------

#[tauri::command]
pub fn act_ui_state() -> Option<overlay::Ui> {
    overlay::ui()
}

#[tauri::command]
pub fn act_marks_state() -> overlay::Marks {
    overlay::page_marks()
}

#[tauri::command]
pub fn act_card_height(app: AppHandle, height: f64) {
    overlay::card_height(&app, height);
}

/// Answers the confirm card. "No" always counts. "Yes" needs a press of the
/// person's own mouse on the card, after it was up: a click the driver or
/// another program sent, or one made through an accessibility tool, is not
/// an answer.
#[tauri::command]
pub async fn act_answer(app: AppHandle, id: String, allow: bool) -> Result<(), String> {
    let since = overlay::card_shown_at().map(|shown| shown + CARD_SETTLES);
    let card = overlay::card_rect(&app);
    let run = RUN.lock();
    let Some(run) = run.as_ref().filter(|run| run.question.as_deref() == Some(id.as_str())) else {
        return Ok(());
    };
    if allow {
        let by_the_person = match (card, since) {
            (Some(card), Some(since)) => run.watch.person_clicked(card, since),
            _ => false,
        };
        if !by_the_person {
            tracing::warn!("Do: an Allow that no real mouse press made was ignored");
            return Err(t("errors.doNotYourClick"));
        }
    }
    run.handle.answer(&id, allow);
    Ok(())
}

/// Continue after a pause, or "I did it" in Guide.
#[tauri::command]
pub async fn act_continue(app: AppHandle) {
    let _ = app;
    if let Some(run) = RUN.lock().as_mut() {
        run.card_until = Some(Instant::now());
        run.handle.resume();
    }
}

#[tauri::command]
pub async fn act_stop(app: AppHandle) {
    let id = RUN.lock().as_ref().map(|run| run.id);
    if let Some(id) = id {
        stop_run(&app, id);
    }
}

/// Puts the finished run's card away.
#[tauri::command]
pub async fn act_dismiss(app: AppHandle) {
    if !running() {
        overlay::set(&app, None);
    }
}

/// "See what it did": the run as a Local recording. Waits while it is being
/// added to the library. `guide` opens it in the library instead, where
/// Generate writes a how-to guide from its steps (the official app).
#[tauri::command]
pub async fn act_open_run(app: AppHandle, guide: bool) -> Result<(), String> {
    for _ in 0..240 {
        let ended = ENDED.lock().clone();
        if let Some(id) = ended.recording {
            if guide {
                crate::local::library::open_window(&app, Some(id))
            } else {
                crate::local::viewer::show(&app, &id)
            }
            .map_err(|e| format!("{e:#}"))?;
            overlay::set(&app, None);
            return Ok(());
        }
        if ended.failed || ended.id == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    Err(t("errors.doNoRecording"))
}

// ---------- The typed box ----------

/// Where the keyboard was when the box opened.
static BOX_TARGET: Mutex<Option<PasteTarget>> = parking_lot::const_mutex(None);

/// The menu's entry. Spawned: building a window must not run on the main
/// thread (see `whats_new::open_from_menu`).
pub(crate) fn open_box_from_menu<R: tauri::Runtime>(app: &AppHandle<R>) {
    // The menu is generic over the runtime; the app has one.
    let Some(app) = (app as &dyn std::any::Any).downcast_ref::<AppHandle>().cloned() else {
        return;
    };
    guide::not_asked();
    tauri::async_runtime::spawn(async move {
        if let Err(message) = open_box(&app).await {
            notify(&app, &message);
            // Something to set up first: show where. A task or a recording
            // that is already going on needs nothing from Settings.
            if needs_setup(&app) {
                let _ = act_open_settings(app).await;
            }
        }
    });
}

async fn open_box(app: &AppHandle) -> Result<(), String> {
    let ready = match check(app) {
        Ok(ready) => Some(ready),
        // The name of a saved task can be typed.
        Err(_) if saved::may_run(app) => None,
        Err(message) => return Err(message),
    };
    // Read before the box takes the keyboard. On Linux the menu itself may
    // still have it for a moment.
    let target = crate::clipboard_history::frontmost_target();
    if let Some(ready) = ready {
        prepare(ready, target);
    }
    *BOX_TARGET.lock() = target;
    if app.get_webview_window(BOX).is_none() {
        let window = WebviewWindowBuilder::new(app, BOX, WebviewUrl::App("index.html#act-box".into()))
            .title(t("windowTitles.do"))
            .inner_size(BOX_SIZE.0, BOX_SIZE.1)
            .decorations(false)
            .transparent(true)
            .shadow(!cfg!(target_os = "windows"))
            .always_on_top(true)
            .skip_taskbar(true)
            .resizable(false)
            .accept_first_mouse(true)
            .center()
            .visible(false)
            .build()
            .map_err(|e| format!("open the Do box: {e}"))?;
        // Clicking anywhere else puts it away.
        let handle = window.clone();
        window.on_window_event(move |event| {
            if let WindowEvent::Focused(false) = event {
                let _ = handle.hide();
                drop_prepared();
            }
        });
        #[cfg(target_os = "macos")]
        let _ = window.set_visible_on_all_workspaces(true);
    }
    let window = app.get_webview_window(BOX).ok_or("the Do box is gone")?;
    let _ = window.center();
    let _ = app.emit_to(BOX, EVENT_BOX, ());
    window.show().map_err(|e| e.to_string())?;
    window.set_focus().ok();
    Ok(())
}

#[tauri::command]
pub async fn act_close_box(app: AppHandle) {
    drop_prepared();
    let target = BOX_TARGET.lock().take();
    if let Some(target) = target {
        crate::clipboard_history::activate_target(target);
    }
    if let Some(window) = app.get_webview_window(BOX) {
        let _ = window.hide();
    }
}

/// Runs what was typed, in the app the person came from.
#[tauri::command]
pub async fn act_run_typed(app: AppHandle, task: String) -> Result<(), String> {
    if task.trim().is_empty() {
        return Ok(());
    }
    // The box offers a guide for these. They are never a task that acts.
    if guide::is_tutorial(&app, &task) {
        return Err("a tutorial is guided through".into());
    }
    // Neither a lesson nor a saved task needs a model.
    let lesson = teach::on(&app) && clipy_local_act::lesson(&task).is_some();
    let saved = saved::named(&app, &task).filter(|_| !lesson);
    if !lesson && saved.is_none() {
        check(&app)?;
    }
    // Before the box loses the keyboard, which lets go of it.
    let prepared = PREPARED.lock().take();
    let target = BOX_TARGET.lock().take();
    // Its app first: Windows only lets the app in front give the front away.
    if let Some(target) = target {
        crate::clipboard_history::activate_target(target);
    }
    if let Some(window) = app.get_webview_window(BOX) {
        let _ = window.hide();
    }
    if lesson && teach::heard(&app, &task) {
        return Ok(());
    }
    let started = match saved {
        Some(saved) => saved::run(&app, saved, None, target).await,
        None => begin(&app, task, Vec::new(), None, target, prepared, false).await.map(drop),
    };
    if let Err(message) = &started {
        overlay::set(&app, None);
        notify(&app, message);
    }
    Ok(())
}

/// Opens Settings on Do, from a card or the box.
#[tauri::command]
pub async fn act_open_settings(app: AppHandle) -> Result<(), String> {
    crate::settings_window::show_settings_window(app, Some("do".into())).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sentence_starts_what_is_clear_and_no_run_for_opening_an_app() {
        let mut take = Take::default();
        assert_eq!(take.hear("Open the", false), Move::OpenAhead);
        assert_eq!(take.hear("Open Safari.", true), Move::OpenAhead);
        // More follows, so there is a run, and it gets both.
        let two = "Open Safari. Scroll down and";
        assert_eq!(take.hear(two, false), Move::Wait);
        assert_eq!(take.hear("Open Safari. Scroll down, click", false), Move::Start);
        assert_eq!(take.clear, ["Open Safari", "Scroll down"]);
        // What is said until it is up waits for it.
        take.starting = true;
        take.clear.remove(0);
        let three = "Open Safari. Scroll down, click Next, go";
        assert_eq!(take.hear(three, false), Move::Wait);
        assert_eq!(take.clear, ["Scroll down", "click Next"]);
        take.starting = false;
        take.run = Some(7);
        take.clear.clear();
        let four = "Open Safari. Scroll down, click Next, go back.";
        assert_eq!(take.hear(four, true), Move::HandOver);
        assert_eq!(take.clear, ["go back"]);
        let five = format!("{four} No, click Help.");
        assert_eq!(take.hear(&five, false), Move::Correct("No, click Help.".into()));
        let end = format!("{five} Never mind.");
        assert_eq!(take.hear(&end, false), Move::Stop);

        // Taken back before there was a run: it is one task, as it was said.
        let mut take = Take::default();
        assert_eq!(take.hear("Open Safari.", true), Move::OpenAhead);
        assert_eq!(take.hear("Open Safari. No, in Brave.", false), Move::Wait);
        assert!(take.whole);
    }

    #[test]
    fn a_task_goes_on_only_from_runs_whose_data_went_to_the_same_place() {
        PAST.lock().clear();
        let run = |task: &str| Before {
            task: task.into(),
            outcome: Some(Outcome::Done),
            summary: String::new(),
            steps: Vec::new(),
        };
        for task in ["one", "two", "three", "four"] {
            remember(run(task), vec!["claude-plan+pictures".into()]);
        }
        remember(run("private"), vec!["this-computer".into()]);
        let tasks = |to: &str| before(to).into_iter().map(|b| b.task).collect::<Vec<_>>();
        assert_eq!(tasks("claude-plan+pictures"), ["three", "four"]);
        assert_eq!(tasks("this-computer"), ["private"]);
        assert!(tasks("codex-plan+pictures").is_empty());
        // One that the backup finished went to both.
        remember(run("both"), vec!["claude-plan+pictures".into(), "codex-plan+pictures".into()]);
        assert_eq!(tasks("claude-plan+pictures"), ["four", "both"]);
        assert_eq!(tasks("codex-plan+pictures"), ["both"]);
        PAST.lock().clear();
    }

    #[test]
    fn a_refused_start_leaves_the_first_one_holding() {
        let first = Starting::take();
        assert!(first.is_some());
        assert!(Starting::take().is_none());
        assert!(Starting::take().is_none());
        drop(first);
        assert!(Starting::take().is_some());
    }

    fn line(n: u32, label: &str, status: StepStatus) -> (u32, StepLine) {
        (
            n,
            StepLine {
                n,
                label: label.into(),
                status,
            },
        )
    }

    #[test]
    fn steps_become_notes_at_their_time_on_the_video() {
        let steps = BTreeMap::from([
            line(1, "Press \"Name\"", StepStatus::Done),
            line(2, "Press \"Send\"", StepStatus::Declined),
        ]);
        let jsonl = concat!(
            "{\"schema\":1,\"n\":1,\"tMs\":1200,\"action\":\"press\",\"ok\":true}\n",
            "not json\n",
            "{\"schema\":1,\"n\":2,\"tMs\":5400,\"action\":\"press\",\"ok\":false}\n",
            "{\"schema\":1,\"n\":9,\"tMs\":6000}\n",
            "{\"schema\":1,\"n\":1}\n",
        );
        let notes = notes_from(jsonl, &steps);
        assert_eq!(notes.len(), 2);
        assert_eq!((notes[0].start_ms, notes[0].text.as_str()), (1200, "Press \"Name\""));
        assert_eq!(notes[1].start_ms, 5400);
        assert!(notes[1].text.ends_with("(you said no, so not done)"));
        assert!(notes_from("", &steps).is_empty());
    }

    /// Someone who pressed Esc knows it stopped; every other end is said.
    #[test]
    fn the_end_is_said_unless_the_person_stopped_it() {
        assert_eq!(end_news("stopped"), None);
        for how in ["done", "question", "limit", "failed", "lost"] {
            assert!(end_news(how).is_some(), "{how}");
        }
        assert_ne!(end_news("limit"), end_news("done"), "running out of time is not done");
    }

    #[test]
    fn the_question_never_names_an_app_the_run_has_left() {
        assert_eq!(opened_place("Open Mail").as_deref(), Some("Mail"));
        for label in ["Open https://example.com/a", "Open example.com", "Open ", "Press \"Open\""] {
            assert_eq!(opened_place(label), None, "{label}");
        }
    }

    #[test]
    fn turning_drive_off_leaves_drive() {
        let mut stored = Stored {
            mode: Mode::Drive,
            drive_allowed: true,
            ..Stored::default()
        };
        let change: ActSettingsChange = serde_json::from_str(r#"{"driveAllowed":false}"#).unwrap();
        apply(&mut stored, change);
        assert_eq!(stored.mode, Mode::Background);
        // Asking for it without the switch still does not give it.
        let change: ActSettingsChange = serde_json::from_str(r#"{"mode":"drive","record":false}"#).unwrap();
        apply(&mut stored, change);
        assert_eq!(stored.effective_mode(), Mode::Background);
        assert!(stored.skip_recording);
    }

    #[test]
    fn the_backup_is_another_one_or_none() {
        let mut stored = Stored::default();
        let mut change = |json: &str| {
            apply(&mut stored, serde_json::from_str(json).unwrap());
            stored.backup
        };
        assert_eq!(change(r#"{"backup":"codex"}"#), Some(Brain::Codex));
        assert_eq!(change(r#"{"pictures":true}"#), Some(Brain::Codex), "left out is not none");
        assert_eq!(change(r#"{"backup":null}"#), None);
        assert_eq!(change(r#"{"backup":"claude"}"#), None);
        change(r#"{"backup":"codex"}"#);
        assert_eq!(change(r#"{"brain":"codex"}"#), None);
        assert!(stored.agreed.is_empty(), "a choice is not an agreement");
    }

    #[test]
    fn each_part_gets_what_its_own_words_pointed_at() {
        let at = |word: &str, x: f64| Pointed { word: word.into(), x, y: 0.0, moved: true };
        let mut take = Take {
            pointed: vec![Some(at("this", 1.0)), None, Some(at("here", 3.0))],
            ..Take::default()
        };
        assert_eq!(take.points_at("open Notes"), []);
        assert_eq!(take.points_at("move this"), [at("this", 1.0)]);
        // "that" meant nothing on the screen, and still counts.
        assert_eq!(take.points_at("tell them that, and put it here"), [at("here", 3.0)]);
        assert_eq!(take.points_at("click this"), []);
    }
}
