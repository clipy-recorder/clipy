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

mod on_device;
pub(crate) mod overlay;
pub(crate) mod settings;
pub(crate) mod watch;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use clipy_local_act::driver::{self, InstallProgress};
use clipy_local_act::{ActConfig, ActEvent, ActHandle, DriverConfig, Mode, Outcome, PauseReason, Shape, StepStatus, WindowRef};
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
}

/// Also while a take is being saved or uploaded: its windows and its Local
/// processing are still at work.
fn busy_recording(app: &AppHandle) -> bool {
    app.state::<crate::recording::RecordingController>().dto().phase != crate::types::RecordingPhase::Idle
        || crate::talk::show_take_in_progress()
}

fn check(app: &AppHandle) -> Result<Ready, String> {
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
    let (planner, destination) = settings::chosen_planner(app, &stored)?;
    if !stored.agreed.contains(&destination.agreement()) {
        return Err(t("errors.doNotAgreed"));
    }
    #[cfg(feature = "act-fake")]
    let planner = if made_up() { clipy_local_act::PlannerConfig::Fake } else { planner };
    Ok(Ready { stored, planner, destination })
}

/// Is a choice, an agreement, the helper app or a permission missing, rather
/// than something else going on right now?
fn needs_setup(app: &AppHandle) -> bool {
    !running() && !busy_recording(app) && check(app).is_err()
}

/// Before the Do key listens: whether a run could start at all. When
/// something has to be set up first, Settings opens where it is.
pub(crate) fn ready_to_listen(app: &AppHandle) -> Result<(), String> {
    let ready = check(app).map(|_| ());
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
    let prepared = clipy_local_act::prepare(run_config(ready.stored, ready.planner, target));
    *PREPARED.lock() = Some(prepared);
}

/// There was no task after all.
pub(crate) fn drop_prepared() {
    *PREPARED.lock() = None;
}

fn run_config(
    stored: Stored,
    planner: clipy_local_act::PlannerConfig,
    target: Option<PasteTarget>,
) -> ActConfig {
    let mut config = ActConfig::new(stored.effective_mode(), planner);
    config.record = !stored.skip_recording;
    config.may_come_forward = stored.drive_allowed;
    config.auto = true;
    config.system_open = !made_up();
    config.picker = on_device::picker();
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

/// What was said so far, at a pause while the Do key is still held. "Open
/// Calculator" needs no key release to be clear: it opens now, and the run
/// that follows finds it in front.
pub(crate) fn heard_so_far(app: &AppHandle, words: &str) {
    if made_up() {
        return;
    }
    let Ok(ready) = check(app) else { return };
    let config = run_config(ready.stored, ready.planner, None);
    let words = words.to_string();
    tauri::async_runtime::spawn(async move {
        if clipy_local_act::open_ahead(&words, &config).await {
            tracing::info!("Do: opened before the key was let go");
        }
    });
}

/// The words of a Do take.
pub(crate) fn run_spoken(app: &AppHandle, words: String) {
    // What was prepared goes when the take ends.
    if crate::do_mode::words_dropped() {
        return;
    }
    // The companion never takes the keyboard, so the app in front is still
    // the one the person was looking at.
    let target = crate::clipboard_history::frontmost_target();
    // Shown at once: the take's own state ends as this returns, and what was
    // prepared for it with it.
    overlay::set(app, Some(first_ui(app, &words)));
    let prepared = PREPARED.lock().take();
    let app = app.clone();
    crate::do_mode::task_begins();
    tauri::async_runtime::spawn(async move {
        if let Err(message) = begin(&app, words, target, prepared).await {
            crate::do_mode::task_over(false);
            overlay::set(&app, None);
            notify(&app, &message);
        }
    });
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

async fn begin(
    app: &AppHandle,
    task: String,
    target: Option<PasteTarget>,
    prepared: Option<clipy_local_act::Prepared>,
) -> Result<(), String> {
    let task: String = task.trim().chars().take(MAX_TASK_CHARS).collect();
    if task.is_empty() {
        return Err(t("notifications.doNoWords"));
    }
    let ready = check(app)?;
    let Some(starting) = Starting::take() else {
        return Err(t("errors.doRunning"));
    };
    let mode = ready.stored.effective_mode();
    let id = NEXT_RUN.fetch_add(1, Ordering::SeqCst);

    let signal_app = app.clone();
    let watch = Watch::start(mode == Mode::Drive, move |signal| match signal {
        Signal::Stop => stop_run(&signal_app, id),
        Signal::PersonInput => person_input(id),
    });
    if !watch.ready().await {
        return Err(t("errors.doNoStopKey"));
    }

    let config = run_config(ready.stored, ready.planner, target);
    tracing::info!(mode = mode.id(), record = config.record, "Do: a run starts");
    let (handle, mut events) = match prepared {
        Some(prepared) => prepared.start(task.clone(), config),
        None => clipy_local_act::start(task.clone(), config),
    };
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
    overlay::set(app, Some(first_ui(app, &task)));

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
            destination: ready.destination,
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
    Ok(())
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
    overlay::update(app, |ui| {
        ui.phase = Phase::Stopped;
        ui.card = None;
    });
}

/// The person typed, clicked or moved the mouse while run `id` was on.
/// Called on the watching thread.
fn person_input(id: u64) {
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
    destination: Destination,
}

impl Shown {
    fn with_run(&self, change: impl FnOnce(&mut Run)) {
        if let Some(run) = RUN.lock().as_mut().filter(|run| run.id == self.run) {
            change(run);
        }
    }

    fn show(&self, change: impl FnOnce(&mut overlay::Ui)) {
        overlay::update(&self.app, |ui| {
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
            ActEvent::Thinking => {
                self.turn = None;
                self.with_run(|run| run.watch.run_types(false));
                self.show(|ui| {
                    ui.phase = Phase::Thinking;
                    ui.card = None;
                });
            }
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
        self.show(|ui| {
            ui.phase = Phase::Working;
            match status {
                StepStatus::Waiting => ui.card = Some(Card::Step { n, text: turn }),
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

    fn ended_card(&self, how: &'static str, summary: String, recording: bool) -> Card {
        Card::Ended {
            how,
            summary,
            steps: self.steps.values().cloned().collect(),
            recording,
            guide: self.mode == Mode::Guide && how == "done",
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
        let video = video.filter(|video| video.is_file());
        *ENDED.lock() = Ended {
            id: self.run,
            recording: None,
            failed: false,
        };
        let recording = video.is_some();
        self.show(|ui| {
            ui.phase = phase;
            ui.card = Some(self.ended_card(how, summary.clone(), recording));
        });
        crate::do_mode::task_over(how == "done");
        // Never the summary: it can quote the screen, and a notification can
        // show on a locked one. Stopping it by hand needs no news.
        // Nor does Do mode: it listens again, and its bar shows the result.
        if let Some(news) = end_news(how).filter(|_| !crate::do_mode::on()) {
            notify(&self.app, &t(news));
        }
        let (Some(video), Some(run_dir)) = (video, run_dir) else {
            return;
        };
        let import = crate::local::act_run::Run {
            video,
            title: self.task.clone(),
            summary,
            notes: notes(&run_dir, &self.steps),
            statement: self.destination.statement(),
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
}

fn dto(app: &AppHandle) -> ActSettingsDto {
    let stored = settings::load(app);
    let driver = driver::status(&DriverConfig::default());
    let (destination, problem) = match settings::chosen_planner(app, &stored) {
        Ok((_, destination)) => (Some(destination), None),
        Err(message) => (None, Some(message)),
    };
    let supported = supported();
    ActSettingsDto {
        supported,
        enabled: supported && stored.enabled,
        mode: stored.effective_mode(),
        drive_allowed: stored.drive_allowed,
        brain: stored.brain,
        pictures: stored.pictures,
        record: !stored.skip_recording,
        local_app: stored.local_app,
        agreed: destination
            .as_ref()
            .is_some_and(|to| stored.agreed.contains(&to.agreement())),
        local_model: stored.local_model,
        driver: DriverDto {
            ready: made_up() || driver.ready,
            version: driver.version,
            supported: driver.supported,
        },
        destination,
        problem,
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
    pictures: Option<bool>,
    record: Option<bool>,
    local_app: Option<LocalApp>,
    local_model: Option<String>,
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
        let (_, now) = settings::chosen_planner(&handle, stored)?;
        let shown = now.kind == destination.kind && now.host == destination.host && now.pictures == destination.pictures;
        if !shown {
            return Err(t("errors.doNotAgreed"));
        }
        let agreement = now.agreement();
        if !stored.agreed.contains(&agreement) {
            stored.agreed.push(agreement);
        }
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
    let ready = check(app)?;
    // Read before the box takes the keyboard. On Linux the menu itself may
    // still have it for a moment.
    let target = crate::clipboard_history::frontmost_target();
    prepare(ready, target);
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
    check(&app)?;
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
    let started = begin(&app, task, target, prepared).await;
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
        for how in ["done", "question", "limit", "failed"] {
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
}
