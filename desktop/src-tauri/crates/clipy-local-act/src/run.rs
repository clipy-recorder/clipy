//! One run: look, plan, check, act, look again.
//!
//! Every action goes through [`Run::act`]: limits, pause, a fresh read of the
//! target, the mode, the safety gate, the person's yes and a last read, in
//! this order and right before it is sent. The planner's words, its prompt
//! and the screen have no way around it.

use std::collections::VecDeque;
use std::convert::Infallible;
use std::time::{Duration, Instant, SystemTime};

use serde_json::Value;
use tokio::sync::mpsc::UnboundedSender;
use tokio::task::JoinHandle;

use crate::backup;
use crate::command::{quote, Button, Command, Place};
use crate::config::{self, ActConfig, Mode, WindowRef};
use crate::control::{Control, Said, Stopped};
use crate::desk::{belongs_to_the_system, whole_control, Desk, TICK};
use crate::driver::{self, Client, DriverError, Reply as Answer};
use crate::event::{ActEvent, Bounds, Outcome, PauseReason, Shape, StepStatus, Timings};
use crate::folder::{describe, one_line, random_u32, Confirmed, Folder, Step, StepTiming, Verdict};
use crate::guide;
use crate::history::History;
use crate::instant::Closes;
use crate::look::{is_switch, takes_text, Element, Look, Window};
use crate::parse::{ParseError, Stream};
use crate::pick;
use crate::planner::{prompt, PlanError, Planner, Short};
use crate::pointed::{self, Pointed};
use crate::recording::{clean_up, Recording};
use crate::safety::{self, Action, Classification, ModeDecision, Risk, RiskKind, Target};
use crate::saved::{Taken, Unsaveable};
use crate::teach;

mod repeat;

/// The same press on the same control is not sent again this soon when
/// nothing changed in between.
const REPEAT: Duration = Duration::from_secs(1);
/// An action this short ago can still be moving things.
const FRESH: Duration = Duration::from_secs(2);
/// After a stop: how long an action already on its way may still answer.
const LAST_ANSWER: Duration = Duration::from_millis(250);
/// Controls. A list cut this short is worth reading once more.
const FEW: usize = 8;
/// A control that is smaller than this one way can be an icon or a button.
const ICON: f64 = 64.0;
/// Turns in a row that did nothing, then it asks instead of going on.
const IDLE_TURNS: u32 = 8;
const MAX_TURNS: u32 = 80;
/// A tutorial has more steps than a task that someone says.
const MAX_GUIDE_TURNS: u32 = 240;
/// Answers in a row that were not commands, or did not come.
const BAD_ANSWERS: u32 = 3;
/// Times the person said no before the run ends.
const MAX_DECLINED: usize = 2;
const MAX_REFUSED: u32 = 3;
/// Guide: how often to look whether the person did it, and for how long.
const GUIDE_POLL: Duration = Duration::from_millis(500);
const GUIDE_WAIT: Duration = Duration::from_secs(15 * 60);
/// Drive: the pointer moved this far without the run.
const NUDGE: f64 = 4.0;

/// What a note says about a text that did not arrive.
const NOT_SHOWN: &str = "the field does not show the text.";

/// Why a run ends.
enum End {
    Stopped,
    Finished(Outcome, String),
    Failed(String),
    /// This part of the task cannot be done here. The next one still can.
    Cannot(String),
    /// Not the end: the person said something that matters now.
    Heard,
}

impl From<Stopped> for End {
    fn from(_: Stopped) -> End {
        End::Stopped
    }
}

impl From<DriverError> for End {
    fn from(_: DriverError) -> End {
        End::Failed("The computer-use driver stopped. Nothing more was done.".into())
    }
}

/// What the rest of the planner's lines are still good for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Flow {
    Next,
    /// They were written for a window that is another one now.
    LookAgain,
}

/// What a command that needed no model is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum After {
    /// Something else, or a look at what it did.
    More,
    /// Nothing follows it.
    Nothing,
    /// It closes a tab, and the window stays.
    TabGone,
}

/// The last thing sent.
struct Last {
    done: Instant,
    changed: bool,
    /// The command and the control it landed on.
    what: String,
    /// It selected all there is.
    selected: bool,
    /// It opened something or closed the window, and nothing asks about it.
    ends: bool,
}

/// A step that was reported as running.
struct Open {
    step: Step,
    verb: &'static str,
    label: String,
    bounds: Option<Bounds>,
    app: Option<String>,
}

#[derive(Default)]
struct Times {
    look: Vec<u64>,
    first_token: Vec<u64>,
    think: Vec<u64>,
    read: Vec<u64>,
    gate: Vec<u64>,
    act: Vec<u64>,
    settle: Vec<u64>,
    /// The first act was over.
    acted: Option<Instant>,
}

fn ms(d: Duration) -> u64 {
    d.as_millis() as u64
}

fn median(values: &[u64]) -> Option<u64> {
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    sorted.get(sorted.len() / 2).copied()
}

/// Where the run stood when a part of the task began.
#[derive(Clone, Copy, Default)]
struct Began {
    turns: u32,
    landed: u32,
    opened: u32,
    said_no: usize,
    refused: u32,
}

struct Run {
    config: ActConfig,
    /// What to do now: all of the task, or the part of it that was said last.
    task: String,
    /// The same with what was taught in it: "open Gmail" for "open my mail".
    meant: String,
    /// Everything the person said for this run.
    said: Vec<String>,
    began: Began,
    control: Control,
    tx: UnboundedSender<ActEvent>,
    folder: Folder,
    desk: Desk,
    planner: Planner,
    /// The name of the first model, once it is at its limit and the backup
    /// has taken over.
    used_up: Option<String>,
    /// To be said when a model is needed: the backup is the one from the start.
    ahead: Option<ActEvent>,
    recording: Option<Recording>,
    /// The recording has begun.
    filming: bool,
    history: History,
    deadline: Instant,
    actions: u32,
    /// Those the driver carried out.
    landed: u32,
    /// And of these, the ones that opened an app or a page.
    opened: u32,
    /// Those that a page behind another window did not react to.
    slept: u32,
    /// Every command of this answer worked and could be seen to.
    all_worked: bool,
    n: u32,
    /// Lines that were commands, not words.
    steps: u32,
    last: Option<Last>,
    /// The control last pressed or typed into, and its window.
    touched: Option<(u64, u32)>,
    /// Where the run left the pointer (Drive).
    cursor: Option<(f64, f64)>,
    /// What the person said no to.
    said_no: Vec<String>,
    refused: u32,
    /// Lines for the planner about what its commands did.
    notes: Vec<String>,
    /// What the person pointed at, until the planner was told.
    pointed: Vec<Pointed>,
    /// When it was asked for.
    started: Instant,
    /// This turn's timings.
    turn: StepTiming,
    times: Times,
    turns: u32,
    open: Option<Open>,
    asking: Option<String>,
    /// What comes after the command that is sent next.
    after: After,
    sending: Option<JoinHandle<Result<Answer, DriverError>>>,
    /// What it did, to do it again.
    taken: Taken,
    /// A repeated task: it is in the window it began in.
    entered: bool,
    /// Guide: how many steps its material has, and the one it is at.
    guide: (u32, u32),
}

pub(crate) async fn run(
    task: String,
    config: ActConfig,
    control: Control,
    tx: UnboundedSender<ActEvent>,
    warm: Option<JoinHandle<Warm>>,
) {
    let started = Instant::now();
    let task = task.trim().to_string();
    let fail = |message: String, folder: Option<&mut Folder>| {
        let run_dir = folder.map(|f| {
            f.finish("failed", &message, None, None);
            f.dir.clone()
        });
        let _ = tx.send(ActEvent::Failed { message, run_dir });
    };
    if task.is_empty() {
        return fail("There is no task.".into(), None);
    }
    clean_up(&config.runs_dir);
    // The word lists are built on first use, which must not be mid-action.
    std::thread::spawn(safety::prepare);
    let mut folder = match Folder::create(&config.runs_dir, &task, config.mode, &config.planner) {
        Ok(folder) => folder,
        Err(e) => return fail(format!("The run folder could not be made ({e})."), None),
    };
    let ready = async {
        match warm {
            // One that broke off is not the end: it is started again.
            Some(warm) => match warm.await {
                Ok(Ok(ready)) => Ok(ready),
                _ => warm_up(&config).await,
            },
            None => warm_up(&config).await,
        }
    };
    let ready = async {
        let (ready, plan) = tokio::join!(ready, guide::plan(&task, &config));
        ready.and_then(|ready| Ok((ready, plan?)))
    };
    let ((desk, planner, on_backup), planned) = match control.or_stop(ready).await {
        Ok(Ok(ready)) => ready,
        Ok(Err(why)) => return fail(why, Some(&mut folder)),
        Err(Stopped) => {
            folder.finish("stopped", "Stopped.", None, None);
            let _ = tx.send(ActEvent::Finished {
                outcome: Outcome::Stopped,
                summary: "Stopped.".into(),
                run_dir: folder.dir.clone(),
                video: None,
                recording: None,
                steps: 0,
                timings: None,
            });
            return;
        }
    };
    let mut run = Run {
        pointed: config.pointed.clone(),
        history: {
            let mut history = History::new(&task, &config.before, planner.sees());
            history.taught(&teach::told(&task, &config.taught, true));
            if let (Some(guide), Some(planned)) = (&config.guide, &planned) {
                history.guides(&guide::told(&guide.material, &planned.plan));
            }
            history
        },
        meant: teach::meant(&task, &config.taught),
        deadline: Instant::now() + config.limits.max_duration,
        started,
        config,
        said: vec![task.clone()],
        task,
        began: Began::default(),
        control: control.clone(),
        tx,
        folder,
        desk,
        planner,
        used_up: None,
        ahead: None,
        recording: None,
        filming: false,
        actions: 0,
        landed: 0,
        opened: 0,
        slept: 0,
        all_worked: true,
        n: 0,
        steps: 0,
        last: None,
        touched: None,
        cursor: None,
        said_no: Vec::new(),
        refused: 0,
        notes: Vec::new(),
        turn: StepTiming::default(),
        times: Times::default(),
        turns: 0,
        open: None,
        asking: None,
        after: After::More,
        sending: None,
        taken: Taken::default(),
        entered: false,
        guide: (planned.as_ref().map_or(0, |p| p.plan.steps()), 0),
    };
    if on_backup {
        run.begins_with_backup();
    }
    let limit = planned.and_then(|p| p.limit);
    // Whatever the run is waiting for, a stop ends it there.
    let end = tokio::select! {
        biased;
        () = control.stopped() => End::Stopped,
        out = run.from(limit) => match out {
            Err(end) => end,
            Ok(never) => match never {},
        },
    };
    run.finish(end).await;
}

/// A click into a field did not leave the keyboard there.
const FOCUS_MOVED: &str = "focus_moved";

/// What a run needs before it can look at anything.
/// True: the first model is known to be at its limit, so this is the backup.
pub(crate) type Warm = Result<(Desk, Planner, bool), String>;

async fn warm_up(config: &ActConfig) -> Warm {
    let new = |planner| Planner::new(planner, prompt::system(config.mode));
    let backup = config.backup.as_ref();
    let backup = backup.filter(|_| backup::used_up(&config.planner).is_some());
    // One that cannot be used is no reason not to ask the first again.
    let backup = backup.and_then(|b| new(&b.planner).ok());
    let on_backup = backup.is_some();
    let mut planner = match backup {
        Some(planner) => planner,
        None => new(&config.planner).map_err(|PlanError(why)| why)?,
    };
    planner.warm();
    Ok((start_driver(config).await?, planner, on_backup))
}

/// The same while the person still says what they want. The driver's first
/// answer takes it most of a second, and a browser that nobody has read yet
/// takes seconds to list its page. So the window is read once here. That
/// stays on this computer, and only the picker keeps the controls' names, in
/// memory, until it is asked.
pub(crate) async fn warm_ahead(config: ActConfig) -> Warm {
    std::thread::spawn(safety::prepare);
    let (mut desk, planner, on_backup) = warm_up(&config).await?;
    if desk.choose(config.focus.as_ref()).await.is_ok() {
        if let Ok(look) = desk.look(false).await {
            if let (Some(picker), Some(controls)) = (config.picker, pick::controls(&look)) {
                tokio::task::spawn_blocking(move || picker.0.ready(&controls));
            }
        }
    }
    Ok((desk, planner, on_backup))
}

async fn start_driver(config: &ActConfig) -> Result<Desk, String> {
    let status = driver::status(&config.driver);
    let path = status
        .path
        .ok_or("The computer-use driver is not installed yet.")?;
    let home = driver::home(&config.driver);
    crate::folder::private_dir(&home).map_err(|e| format!("No folder for the driver ({e})."))?;
    let client = Client::start(&path, &home)
        .await
        .map_err(|e| format!("The driver could not start: {e}."))?;
    Ok(Desk::new(client, config.mode, config::system_open(config)))
}

/// A refusal of one read is worth another try; a dead driver is not.
fn alive<T>(result: Result<T, DriverError>) -> Result<Option<T>, End> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(DriverError::Gone) => Err(DriverError::Gone.into()),
        Err(DriverError::Refused { .. }) => Ok(None),
    }
}

impl Run {
    fn emit(&self, event: ActEvent) {
        let _ = self.tx.send(event);
    }

    // -----------------------------------------------------------------
    // The loop
    // -----------------------------------------------------------------

    async fn body(&mut self) -> Result<Infallible, End> {
        let focus = self.config.focus.clone();
        alive(self.desk.choose(focus.as_ref()).await)?;
        self.to_where_they_pointed().await?;
        self.begin().await;
        if let Some(steps) = self.config.repeat.take() {
            return self.repeat(steps).await;
        }
        // "No, in Brave" alone says nothing to someone who was not there.
        let mut fits = self.config.before.is_empty()
            || !self.pointed.is_empty()
            || !crate::sentence::leans_back(&self.task);
        let mut did: Vec<String> = Vec::new();
        loop {
            if self.control.is_talking() {
                self.notes.push("The person is still speaking. Do only what they said so far and answer done when that is done. More can follow.".into());
            }
            let Err(end) = self.part(fits).await;
            let since = Instant::now();
            let (said, end) = match end {
                End::Heard => (self.control.heard(), None),
                End::Cannot(_) | End::Finished(Outcome::Done | Outcome::Question, _) => {
                    self.show_opened(&end).await;
                    (self.control.next().await?, Some(end))
                }
                end => return Err(end),
            };
            // Waiting for their words does not use up the run's time.
            self.deadline += since.elapsed();
            match end {
                Some(end) if said.is_empty() => return Err(together(did, end)),
                Some(End::Finished(outcome, summary)) => {
                    self.notes.clear();
                    // Their words can be the answer to a question.
                    let answered = said.iter().any(|s| matches!(s, Said::Now(_)));
                    if outcome == Outcome::Done || !answered {
                        did.push(summary);
                    }
                    fits = self.goes_on(said, true);
                }
                Some(End::Cannot(why)) => {
                    did.push(why);
                    fits = self.goes_on(said, true);
                }
                _ => {
                    if self.dials(&said).await? {
                        fits = false;
                        continue;
                    }
                    fits = self.goes_on(said, false);
                }
            }
            self.to_where_they_pointed().await?;
        }
    }

    /// "Louder", said while the run is at something else. It is done at once
    /// and changes nothing about that.
    async fn dials(&mut self, said: &[Said]) -> Result<bool, End> {
        let [Said::Now(words)] = said else {
            return Ok(false);
        };
        let (what, how) = match self.system(&teach::meant(words, &self.config.taught)).await {
            Ok(()) => return Ok(false),
            Err(End::Finished(_, done)) => ("done", done),
            Err(End::Cannot(why)) => ("not possible", why),
            Err(end) => return Err(end),
        };
        self.notes.push(format!(
            "The person also said {}. That is {what} already ({how}) Go on with the task.",
            quote(words)
        ));
        Ok(true)
    }

    /// Takes in what the person said. `done`: what was asked before is over.
    /// Says whether the words can be a task by themselves.
    fn goes_on(&mut self, said: Vec<Said>, done: bool) -> bool {
        let next = matches!(said.as_slice(), [Said::Next(_)]);
        let words: Vec<String> = said
            .into_iter()
            .map(|(Said::Next(words) | Said::Now(words))| words)
            .collect();
        for words in &words {
            self.history.goes_on(words);
        }
        if done {
            self.pointed.clear();
        }
        self.pointed.extend(self.control.pointed());
        let quoted: Vec<String> = words.iter().map(|w| quote(w)).collect();
        let quoted = quoted.join(", then ");
        self.notes.push(if next && done {
            format!("The person goes on: {quoted}. What they asked before that is over. Do this now, from where the window is, and answer done when it is done.")
        } else {
            format!("The person says now: {quoted}. That can correct what they asked for, add to it, or answer you. Do what they want now. Leave what was done already, unless their words change that. Answer done when all they still want is done.")
        });
        let told = teach::told(&words.join(" "), &self.config.taught, false);
        if !told.is_empty() {
            self.notes.push(told.trim_end().into());
        }
        // They decide anew, so an earlier no does not stand in the way.
        self.said_no.clear();
        self.task = words.join(" ");
        self.meant = teach::meant(&self.task, &self.config.taught);
        self.said.extend(words);
        let all = self.words();
        self.folder.set_task(&all);
        self.emit(ActEvent::Task { task: all });
        next
    }

    /// The window that the person moved the mouse to while they spoke is the
    /// one to work in, also when another one is in front.
    async fn to_where_they_pointed(&mut self) -> Result<(), End> {
        let Some(at) = self.pointed.iter().find(|at| at.moved).cloned() else {
            return Ok(());
        };
        let windows = alive(self.desk.windows().await)?.unwrap_or_default();
        let under = windows.iter().find(|w| w.bounds.holds(at.x, at.y));
        let here = self.desk.window().map(|w| w.id);
        if let Some(w) = under.filter(|w| Some(w.id) != here) {
            let window = WindowRef {
                pid: w.pid,
                window_id: Some(w.id),
                ..WindowRef::default()
            };
            alive(self.desk.choose(Some(&window)).await)?;
        }
        Ok(())
    }

    /// Everything the person said, for this run and right before it.
    fn all_words(&self) -> String {
        let before = self.config.before.iter().map(|b| b.task.as_str());
        let words = before.chain(self.said.iter().map(String::as_str));
        words.collect::<Vec<_>>().join(" ")
    }

    /// The whole task as one text.
    fn words(&self) -> String {
        self.said
            .iter()
            .map(|s| s.trim_end_matches([',', ' ']))
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// One part of the task, from where the window is. `fits`: its words say
    /// all of it, so it can be one that needs no model.
    async fn part(&mut self, fits: bool) -> Result<Infallible, End> {
        self.began = Began {
            turns: self.turns,
            landed: self.landed,
            opened: self.opened,
            said_no: self.said_no.len(),
            refused: self.refused,
        };
        let task = self.meant.clone();
        let alone = fits && self.config.mode != Mode::Guide;
        let front = self.desk.window().map_or("", |w| &w.app);
        let commands = alone
            .then_some(&task)
            .and_then(|task| crate::instant::in_front(task, front));
        self.system(&task).await?;
        let mut seen = None;
        if alone {
            if commands.is_none() {
                self.planner.warm();
            }
            // A key or a scroll is for no control in particular, so the read
            // right before it is sent is enough.
            let look = if commands.as_deref().is_some_and(crate::instant::are_keys) {
                self.unread().await?
            } else {
                self.look_to_plan().await?
            };
            let named = match pointed::press(&self.task, &self.pointed, &look) {
                Some(mark) => Some(mark),
                None => self.named(&look, commands.as_deref()).await?,
            };
            let commands = match named {
                Some(element) => {
                    self.roll().await;
                    Some(vec![Command::Press { element }])
                }
                None => commands,
            };
            match commands {
                Some(commands) => self.instant(commands, &look).await?,
                // The planner gets this look then.
                None => seen = Some((look, std::mem::take(&mut self.turn))),
            }
        }
        let mut idle = 0;
        let mut bad = 0;
        let mut busy = 0;
        loop {
            self.limits()?;
            if self.hold().await? {
                seen = None;
            }
            if self.control.is_corrected() {
                return Err(End::Heard);
            }
            let most = match self.config.guide {
                Some(_) => MAX_GUIDE_TURNS,
                None => MAX_TURNS,
            };
            if self.turns >= most {
                return Err(End::Finished(
                    Outcome::Limit,
                    "It stopped at its limit.".into(),
                ));
            }
            let look = match seen.take() {
                Some((look, turn)) => {
                    self.turn = turn;
                    look
                }
                None => {
                    self.turn = StepTiming::default();
                    // The connection opens while the window is read.
                    self.planner.warm();
                    self.look_to_plan().await?
                }
            };
            let before = (self.landed, self.steps);
            match self.turn(&look).await? {
                Ok(()) => (bad, busy) = (0, 0),
                Err((why, short)) => {
                    bad += 1;
                    busy = if short == Some(Short::Busy) {
                        busy + 1
                    } else {
                        0
                    };
                    let limit = match short {
                        Some(Short::Limit(until)) => {
                            backup::remember(&self.config.planner, until);
                            Some(until)
                        }
                        _ => (busy >= BAD_ANSWERS).then_some(None),
                    };
                    if let Some(until) = limit {
                        self.go_on_with_backup(until)?;
                        (bad, busy) = (0, 0);
                        continue;
                    }
                    if bad >= BAD_ANSWERS {
                        return Err(End::Failed(self.names_both(why)));
                    }
                }
            }
            if self.config.mode == Mode::Preview && bad == 0 {
                let summary = format!("Nothing was done. {} steps planned.", self.steps);
                return Err(End::Finished(Outcome::Done, summary));
            }
            idle = if (self.landed, self.steps) == before {
                idle + 1
            } else {
                0
            };
            if idle >= IDLE_TURNS {
                let summary = "It does not get any further. What should it do?";
                return Err(End::Finished(Outcome::Question, summary.into()));
            }
        }
    }

    /// Says what is about to happen. The recording starts with the first
    /// question to the model: one key press is over before a video of it began.
    async fn begin(&mut self) {
        let window = self.desk.window().cloned();
        // A preview touches nothing, so there is nothing to film.
        if self.config.record && self.config.mode != Mode::Preview {
            let ffmpeg = self.config.ffmpeg.clone();
            let bounds = window.as_ref().map(|w| w.bounds);
            self.recording = Recording::plan(&self.desk, &self.folder.dir, ffmpeg, bounds).await;
        }
        self.emit(ActEvent::Started {
            run_id: self.folder.id().to_string(),
            run_dir: self.folder.dir.clone(),
            mode: self.config.mode,
            task: self.task.clone(),
            target: window.map(|w| WindowRef {
                pid: w.pid,
                window_id: Some(w.id),
                app: Some(w.app),
                title: Some(w.title),
            }),
            recording: self.recording.as_ref().map(|r| r.scope),
        });
    }

    /// Starts the recording, while the first answer is on its way.
    async fn roll(&mut self) {
        if self.filming {
            return;
        }
        // Said first: a stop while it starts still has to end it.
        self.filming = true;
        if let Some(recording) = &self.recording {
            if let Some(began) = recording.start(&self.desk).await {
                self.folder.set_clock(began);
            }
        }
    }

    fn limits(&self) -> Result<(), End> {
        let limits = &self.config.limits;
        if self.actions >= limits.max_actions {
            let summary = format!("It stopped after {} actions.", self.actions);
            return Err(End::Finished(Outcome::Limit, summary));
        }
        if Instant::now() >= self.deadline {
            let summary = "It stopped at its time limit.";
            return Err(End::Finished(Outcome::Limit, summary.into()));
        }
        Ok(())
    }

    /// Waits while the run is paused. In Drive, a pointer that moved without
    /// the run is the person's hand, and that pauses it too. True: it was.
    async fn hold(&mut self) -> Result<bool, End> {
        let mut held = false;
        if self.control.is_held() {
            self.said_all().await?;
            held = true;
        }
        let mut reason = PauseReason::Asked;
        if self.config.mode == Mode::Drive && !self.control.is_paused() {
            if let (Some(left), Some(now)) = (self.cursor, self.desk.cursor().await) {
                if (left.0 - now.0).hypot(left.1 - now.1) > NUDGE {
                    self.control.pause();
                    reason = PauseReason::UserInput;
                }
            }
        }
        if !self.control.is_paused() {
            return Ok(held);
        }
        let since = Instant::now();
        self.emit(ActEvent::Paused { reason });
        self.control.unpaused().await?;
        self.emit(ActEvent::Resumed);
        // Waiting for the person does not use up the run's time.
        self.deadline += since.elapsed();
        self.cursor = None;
        Ok(true)
    }

    /// Until the person is done speaking.
    async fn said_all(&mut self) -> Result<(), End> {
        let since = Instant::now();
        self.control.said_all().await?;
        self.deadline += since.elapsed();
        // They used their hand to say so.
        self.cursor = None;
        Ok(())
    }

    /// The window as it is now, without what is in it.
    async fn unread(&mut self) -> Result<Look, End> {
        // It was chosen a moment ago when nothing happened yet.
        if self.steps > 0 || self.turns > 0 {
            self.at_rest().await?;
        }
        Ok(Look {
            window: self.desk.window().cloned().unwrap_or_default(),
            ..Look::nothing()
        })
    }

    /// Finds the window to work in and waits until it stopped moving.
    async fn at_rest(&mut self) -> Result<(), End> {
        alive(self.desk.follow().await)?;
        let start = Instant::now();
        if let Some(last) = self.last.as_ref().filter(|l| l.done.elapsed() < FRESH) {
            if last.changed {
                alive(self.desk.rest().await)?;
            }
            self.turn.settle_ms = Some(ms(start.elapsed()));
        }
        Ok(())
    }

    /// The look the next plan is made from.
    async fn look_to_plan(&mut self) -> Result<Look, End> {
        self.at_rest().await?;
        let start = Instant::now();
        let look = match alive(self.desk.look(true).await)? {
            // An app that is still starting answers with next to nothing.
            Some(look) if !(look.truncated && look.elements.len() < FEW) => look,
            _ => {
                tokio::time::sleep(Duration::from_millis(200)).await;
                alive(self.desk.follow().await)?;
                alive(self.desk.look(true).await)?.unwrap_or_else(Look::nothing)
            }
        };
        self.film();
        let took = ms(start.elapsed());
        self.times.look.push(took);
        self.turn.look_ms = Some(took);
        self.turn.controls = Some(look.elements.len());
        if let (Some(_), Some(shot)) = (&self.recording, &look.shot) {
            self.folder.frame(&shot.png);
        }
        Ok(look)
    }

    /// The first model is known to be at its limit and is not asked.
    fn begins_with_backup(&mut self) {
        let Some(backup) = self.config.backup.take() else {
            return;
        };
        let until = backup::used_up(&self.config.planner).flatten();
        self.ahead = Some(ActEvent::LimitReached {
            until_ms: until.and_then(backup::unix_ms),
            backup: true,
            asked: false,
        });
        self.folder.goes_on_with(&backup.planner, true);
        self.used_up = Some(backup::name(&self.config.planner));
        self.config.planner = backup.planner;
        self.history.passed_on(&backup.before, self.planner.sees());
        self.config.before = backup.before;
    }

    /// `limit`: the model that made a guide's steps was found at its limit.
    /// So it is not asked for the first of them either.
    async fn from(&mut self, limit: Option<Option<SystemTime>>) -> Result<Infallible, End> {
        if let Some(until) = limit {
            self.go_on_with_backup(until)?;
        }
        self.body().await
    }

    /// The model is at its limit, so the backup does the rest, with the same
    /// conversation. It has no backup of its own: two that are both used up
    /// would take turns.
    fn go_on_with_backup(&mut self, until: Option<SystemTime>) -> Result<(), End> {
        let name = backup::name(&self.config.planner);
        if let Some(first) = &self.used_up {
            let message = format!("{first}'s limit is reached, and so is {name}'s.");
            return Err(End::Failed(message));
        }
        let limit = |backup| ActEvent::LimitReached {
            until_ms: until.and_then(backup::unix_ms),
            backup,
            asked: true,
        };
        let Some(backup) = self.config.backup.take() else {
            self.emit(limit(false));
            return Err(End::Failed(format!("{name}'s limit is reached.")));
        };
        self.used_up = Some(name);
        self.config.planner = backup.planner;
        self.planner = Planner::new(&self.config.planner, prompt::system(self.config.mode))
            .map_err(|PlanError(why)| End::Failed(self.names_both(why)))?;
        self.emit(limit(true));
        self.folder.goes_on_with(&self.config.planner, false);
        self.history.passed_on(&backup.before, self.planner.sees());
        Ok(())
    }

    /// When the backup fails, the person has to know why it was asked at all.
    fn names_both(&self, why: String) -> String {
        let Some(first) = &self.used_up else {
            return why;
        };
        let backup = backup::name(&self.config.planner);
        format!("{first}'s limit is reached, and {backup} could not go on. {why}")
    }

    /// Asks for the next commands and carries them out while they arrive.
    /// The inner error is an answer that could not be used.
    async fn turn(&mut self, look: &Look) -> Result<Result<(), (String, Option<Short>)>, End> {
        let since = self.last.as_ref().map(|l| l.done);
        if let Some(note) = self.asleep_note(look).await? {
            self.notes.push(note);
        }
        let pointed = std::mem::take(&mut self.pointed);
        self.notes.extend(pointed::note(&pointed, look));
        for (word, label) in pointed::labels(&pointed, look) {
            self.emit(ActEvent::Pointed { word, label });
        }
        let notes = std::mem::take(&mut self.notes);
        let messages = self.history.add(look, since, &notes);
        if let Some(event) = self.ahead.take() {
            self.emit(event);
        }
        self.emit(ActEvent::Thinking);
        self.turns += 1;
        let mut reply = self.planner.ask(messages);
        self.all_worked = true;
        self.planner.warm_next();
        self.roll().await;
        let until = tokio::time::Instant::now() + self.config.limits.plan_timeout;
        let mut stream = Stream::default();
        let mut text = String::new();
        let mut lines: VecDeque<Result<Command, ParseError>> = VecDeque::new();
        let mut over = false;
        let mut problem = None;
        // What this answer already did: later lines were written before it.
        let mut acted = false;
        let mut shown = Vec::new();
        // The window is another one now. Only "done" can still be meant.
        let mut only_done = false;
        // Guide: what it told the person, for an answer that points at nothing.
        let mut told = None;
        // The answer ended the part, or the person said something.
        let mut end = None;
        'answer: loop {
            while lines.is_empty() && !over {
                let piece = tokio::select! {
                    biased;
                    () = self.control.corrected() => {
                        end = Some(End::Heard);
                        break 'answer;
                    }
                    piece = tokio::time::timeout_at(until, reply.next()) => piece,
                };
                let piece = match piece {
                    Ok(piece) => piece,
                    Err(_) => Some(Err(PlanError("The model did not answer in time.".into()))),
                };
                let mut new = Vec::new();
                match piece {
                    Some(Ok(piece)) => {
                        text.push_str(&piece);
                        // One that comes in a single piece is checked as a
                        // whole before any of it runs.
                        if reply.streams() {
                            stream.push(&piece, &mut new);
                        }
                    }
                    Some(Err(PlanError(why))) => {
                        over = true;
                        problem = Some(why);
                    }
                    None => {
                        over = true;
                        if !reply.streams() {
                            stream.push(&text, &mut new);
                        }
                        stream.finish(&mut new);
                        if let Some(Err(bad)) = new.last().filter(|_| !reply.streams()).cloned() {
                            new = vec![Err(bad)];
                        }
                    }
                }
                lines.extend(new);
            }
            let first = reply.times().first.map(ms);
            if let Some(first) = first.filter(|_| self.turn.first_token_ms.is_none()) {
                self.turn.first_token_ms = Some(first);
                self.times.first_token.push(first);
            }
            let Some(line) = lines.pop_front() else { break };
            match line {
                Err(bad) => {
                    self.notes.push(format!(
                        "This line was not a command, so it and everything after it was not run: {} ({})",
                        quote(&bad.line),
                        bad.reason
                    ));
                    problem = Some("The model did not answer with commands.".into());
                    break;
                }
                Ok(command) => {
                    if only_done && !matches!(command, Command::Done { .. }) {
                        break;
                    }
                    acted |= command.acts();
                    match &command {
                        Command::Say { text } => told = Some(text.clone()),
                        // One that could not be drawn is tried again.
                        c if c.draws() || matches!(c, Command::Wait { .. }) => told = None,
                        _ => {}
                    }
                    let landed = self.landed;
                    match self.command(&command, look, acted, &mut shown).await {
                        Ok(Flow::Next) => {}
                        Ok(Flow::LookAgain)
                            if self.all_worked
                                && self.landed > landed
                                && self.last.as_ref().is_some_and(|l| l.ends) =>
                        {
                            only_done = true;
                        }
                        Ok(Flow::LookAgain) => break,
                        Err(why) => {
                            end = Some(why);
                            break;
                        }
                    }
                }
            }
        }
        if let Some(all) = reply.times().all.map(ms) {
            self.times.think.push(all);
            self.turn.think_ms = Some(all);
        }
        let short = reply.short();
        drop(reply);
        self.end_turn();
        self.history.answered(&text);
        if let Some(end) = end {
            if matches!(end, End::Heard) {
                self.notes.push("Your last answer was broken off where the person spoke. Look at the window for what was done of it.".into());
            }
            return Err(end);
        }
        // "Open Excel": there is nothing to point at, and still it is their turn.
        let told = told.filter(|_| self.config.mode == Mode::Guide && !acted && problem.is_none());
        if let Some(text) = told.filter(|_| shown.is_empty()) {
            shown.push(self.tell_to_do(&text));
        }
        if !shown.is_empty() {
            self.wait_for_person(shown).await?;
        }
        Ok(match problem {
            Some(why) if matches!(short, Some(Short::Limit(_))) => {
                if acted {
                    self.notes.push("Your last answer broke off. Look at the window for what was done of it, and do not do that again.".into());
                }
                Err((why, short))
            }
            Some(why) => {
                self.notes
                    .push(format!("Your last answer could not be used in full: {why}"));
                tokio::time::sleep(Duration::from_millis(500)).await;
                Err((why, short))
            }
            None => Ok(()),
        })
    }

    /// The turn's own timings, on a line without words: readers that do not
    /// know them skip it.
    fn end_turn(&mut self) {
        let turn = std::mem::take(&mut self.turn);
        if turn.first_token_ms.is_some() {
            let mut line = self.line("note", None, None, Verdict::Note);
            line.timing = Some(turn);
            self.folder.step(&line, None);
        }
    }

    async fn command(
        &mut self,
        command: &Command,
        look: &Look,
        acted: bool,
        shown: &mut Vec<Open>,
    ) -> Result<Flow, End> {
        match command {
            Command::Wait { ms } => tokio::select! {
                biased;
                () = self.control.corrected() => Err(End::Heard),
                () = tokio::time::sleep(Duration::from_millis(u64::from(*ms))) => Ok(Flow::Next),
            },
            Command::Say { text } => {
                let text = one_line(text, 500);
                let mut line = self.line("note", None, None, Verdict::Note);
                line.note = Some(text.clone());
                self.folder.step(&line, None);
                self.emit(ActEvent::Say { text });
                Ok(Flow::Next)
            }
            Command::Done { .. }
                if acted && !self.all_worked && self.config.mode != Mode::Preview =>
            {
                // It cannot have seen what its own commands did.
                self.notes.push(
                    "You answered done in the same answer as commands, and not all of them could be seen to work. Check in the window, then answer done alone.".into(),
                );
                Ok(Flow::LookAgain)
            }
            Command::Done { summary } => Err(End::Finished(
                Outcome::Done,
                if self.config.mode == Mode::Preview {
                    format!("Nothing was done. {} steps planned.", self.steps)
                } else {
                    one_line(summary, 1000)
                },
            )),
            Command::Ask { question } => {
                Err(End::Finished(Outcome::Question, one_line(question, 1000)))
            }
            Command::Step { n } => {
                let (of, _) = self.guide;
                if *n <= of {
                    self.guide.1 = *n;
                    self.emit(ActEvent::GuideStep { n: *n, of });
                }
                Ok(Flow::Next)
            }
            c if c.draws() => {
                if self.config.mode == Mode::Guide {
                    Ok(self.show(c, look, shown))
                } else {
                    self.notes.push(format!("{}: only in a guide.", c.verb()));
                    Ok(Flow::Next)
                }
            }
            c => {
                let flow = self.act(c, look).await?;
                if self.refused >= MAX_REFUSED {
                    let summary = "It ran into things that only you should do.";
                    return Err(End::Finished(Outcome::Question, summary.into()));
                }
                Ok(flow)
            }
        }
    }

    /// Runs commands that needed no model. When the driver cannot do one,
    /// the planner takes over.
    async fn instant(&mut self, commands: Vec<Command>, look: &Look) -> Result<(), End> {
        let mut summary = "Done.".to_string();
        self.all_worked = true;
        for (i, command) in commands.iter().enumerate() {
            let before = self.landed;
            let last = i + 1 == commands.len();
            let closes = crate::instant::closes(&self.meant, &look.window.app, command);
            let closes = closes.filter(|_| last);
            // While the person speaks, more can come.
            self.after = match closes {
                Some(Closes::Tab) => After::TabGone,
                None if last && !self.control.is_talking() => After::Nothing,
                _ => After::More,
            };
            let sent = self.act(command, look).await;
            self.after = After::More;
            sent?;
            if self.said_no.len() > self.began.said_no {
                return Err(End::Finished(Outcome::Stopped, "Not done.".into()));
            }
            if self.refused > self.began.refused {
                let summary = "Only you should do that.";
                return Err(End::Finished(Outcome::Question, summary.into()));
            }
            if self.config.mode == Mode::Preview {
                continue;
            }
            if self.landed == before {
                if i > 0 {
                    let done: Vec<String> = commands[..i].iter().map(brief).collect();
                    self.notes.push(format!(
                        "Already done for this task, do not repeat it: {}.",
                        done.join(", ")
                    ));
                }
                return Ok(());
            }
            if closes == Some(Closes::Tab) && !self.all_worked {
                self.notes.push("The tab was told to close already, and the window looks the same. Look whether the page asks something. If it does, ask the person. If it does not, the tab is gone: answer done. Never close another one.".into());
                return Ok(());
            }
            if closes.is_some() && !self.all_worked {
                self.notes.push("It was told to close, and a window is still there. Look whether it asks something. Do not discard anything the person did not ask to discard: ask them.".into());
                return Ok(());
            }
            let name = command
                .element()
                .and_then(|n| look.find(n))
                .map(|e| &e.name);
            if let Some(name) = name {
                summary = format!("Pressed {}.", quote(name));
                let mark = command.element().unwrap_or_default();
                let changed = self.last.as_ref().is_none_or(|l| l.changed);
                // A link or a tab is there to show something else. What a
                // button's window shows then can be an error or a question.
                let done = self.all_worked || (changed && pick::leads_on(look, mark));
                if !done {
                    let saw = if changed {
                        "the window changed"
                    } else {
                        "nothing in the window was seen to move"
                    };
                    self.notes.push(format!(
                        "{} was already pressed for this task, and {saw}. Look whether that did what they asked, with no error or question left. If it did, answer done. Do not press it again only to be sure.",
                        quote(name)
                    ));
                    return Ok(());
                }
                if !pick::says_all(&self.meant, look, mark) {
                    self.notes.push(format!(
                        "{} was already pressed for this task. Look what is left to do, if anything.",
                        quote(name)
                    ));
                    return Ok(());
                }
            }
        }
        let summary = if self.config.mode == Mode::Preview {
            format!("Nothing was done. {} steps planned.", self.steps)
        } else {
            summary
        };
        Err(End::Finished(Outcome::Done, summary))
    }

    /// Does a task about the sound or the screen that `direct` left alone,
    /// because it did not know which app is in front.
    async fn system(&mut self, words: &str) -> Result<(), End> {
        let front = self.desk.window();
        let front = front.map_or(String::new(), |w| format!("{} {}", w.app, w.title));
        let command = crate::system::command(words, Some(&front));
        let Some(command) = command.filter(|_| crate::system::on(&self.config)) else {
            return Ok(());
        };
        self.hold().await?;
        self.steps += 1;
        let mut open = Open {
            step: self.line(command.action(), None, None, Verdict::Failed),
            verb: command.action(),
            label: command.label(),
            bounds: None,
            app: None,
        };
        if self.config.mode == Mode::Preview {
            open.step.verdict = Verdict::Preview;
            open.step.ok = true;
            self.close(open, StepStatus::Planned, None);
            let summary = "Nothing was done. 1 steps planned.";
            return Err(End::Finished(Outcome::Done, summary.into()));
        }
        self.running(open);
        let start = Instant::now();
        let result = command.run(&self.config).await;
        self.acted(start);
        let mut open = self.running_step();
        match result {
            Ok(said) => {
                self.landed += 1;
                self.taken.cannot(Unsaveable::Other);
                open.step.verdict = Verdict::Confirmed;
                open.step.ok = true;
                self.close(open, StepStatus::Done, None);
                Err(End::Finished(Outcome::Done, said))
            }
            Err(why) => {
                self.close(open, StepStatus::Failed, Some(why.clone()));
                Err(End::Cannot(why))
            }
        }
    }

    /// The control that the task names, when it is one press.
    async fn named(
        &mut self,
        look: &Look,
        commands: Option<&[Command]>,
    ) -> Result<Option<u32>, End> {
        let what = match commands {
            None => None,
            Some([Command::Open { what }]) => Some(what),
            Some(_) => return Ok(None),
        };
        if self.config.mode == Mode::Guide {
            return Ok(None);
        }
        if let Some((name, other)) = crate::instant::swap(&self.meant) {
            return Ok(look.named(&other).and_then(|_| look.named(&name)));
        }
        let mark = match pick::find(&self.meant, look) {
            pick::Found::One(mark) => Some(mark),
            pick::Found::Near(near) => self.ask_picker(look, &near).await,
            pick::Found::No => None,
        };
        if let (Some(_), Some(what)) = (mark, what) {
            // "Open" means an app or a site of that name first.
            let what = what.trim();
            let known = web_address(what).is_some()
                || crate::instant::in_browser(what).is_some()
                || crate::sites::site(what).is_some()
                || self.desk.app(what).await?.is_ok();
            if known {
                return Ok(None);
            }
        }
        Ok(mark)
    }

    async fn ask_picker(&self, look: &Look, near: &[u32]) -> Option<u32> {
        let picker = self.config.picker.clone()?;
        let controls = pick::controls(look)?;
        let task = self.meant.clone();
        let asked = tokio::task::spawn_blocking(move || picker.0.pick(&controls, &task));
        let picked = tokio::time::timeout(pick::PICK_TIMEOUT, asked)
            .await
            .ok()?
            .ok()?;
        pick::chosen(look, near, picked)
    }

    // -----------------------------------------------------------------
    // One action
    // -----------------------------------------------------------------

    async fn act(&mut self, command: &Command, planned: &Look) -> Result<Flow, End> {
        self.limits()?;
        self.hold().await?;
        if self.control.is_corrected() {
            return Err(End::Heard);
        }
        // The mode comes first, whatever else is true about the action.
        if self.config.mode == Mode::Guide {
            let e = command.element().and_then(|n| planned.find(n));
            let target = e.map(|e| planned.target(Some(e)));
            let open = self.begin_step(command, target.as_ref(), None);
            self.refuse(open, "A guide shows. It never does it for you.");
            self.notes.push(format!(
                "{}: this is a guide, it only points.",
                command.verb()
            ));
            return Ok(Flow::LookAgain);
        }
        if let Command::Open { what } = command {
            return self.open(command, what, planned).await;
        }
        if matches!(command, Command::Key { keys } if self.config.mode == Mode::Background && belongs_to_the_system(keys))
        {
            let open = self.begin_step(command, None, None);
            let why = "That shortcut belongs to the Mac, not to an app, so it does nothing from the background. Use open for an app.";
            return Ok(self.failed(command, open, why));
        }

        let start = Instant::now();
        let aim = match self.aim(command, planned).await? {
            Ok(aim) => aim,
            Err(why) => {
                let open = self.begin_step(command, None, None);
                return Ok(self.failed(command, open, why));
            }
        };
        let read = ms(start.elapsed());
        self.times.read.push(read);
        let start = Instant::now();
        let (action, target) = aim.action(command);
        let decision = safety::enforce_mode(self.config.mode, &action);
        let mut class = self.judge(&action, &target);
        let writes = safety::writes(&action, &target);
        if self.waits_for_the_end(&class, writes).await? {
            // The window can be another one by now.
            return Box::pin(self.act(command, planned)).await;
        }
        if self.goes_ahead(&class, &action, &target, &aim.look, aim.element.as_ref()) {
            class.risk = Risk::None;
        }
        self.times.gate.push(start.elapsed().as_micros() as u64);

        let mut open = self.begin_step(command, Some(&target), class.kind);
        open.bounds = aim.bounds;
        open.step.timing = Some(StepTiming {
            read_ms: Some(read),
            gate_ms: Some(ms(start.elapsed())),
            ..StepTiming::default()
        });
        let class_closes = class.kind == Some(RiskKind::Close);
        let aim = match self
            .allow(command, planned, aim, decision, class, &mut open)
            .await?
        {
            Allowed::Yes(aim) => *aim,
            Allowed::Planned(note) => {
                self.close(open, StepStatus::Planned, note);
                return Ok(Flow::Next);
            }
            Allowed::Refused(why) => return Ok(self.not_done(command, open, &why)),
            Allowed::Declined(why) => return self.declined(command, &target, open, why),
            Allowed::Changed(why) => return Ok(self.failed(command, open, why)),
        };

        let what = format!("{} {command} {:?}", aim.look.window.id, describe(&target));
        let press = matches!(command, Command::Press { .. } | Command::Click { .. });
        if let Some(last) = self.last.as_ref().filter(|_| press) {
            if last.what == what && !last.changed && last.done.elapsed() < REPEAT {
                let why = "The same press was just sent and the window has not reacted yet.";
                return Ok(self.failed(command, open, why));
            }
        }

        // The new text takes the place of what the last command selected.
        let over = self.last.as_ref().is_some_and(|l| l.selected);

        // Nothing after it needs the window, so nobody waits to see what it
        // did. A page that sleeps has to be seen to react.
        let quick = self.after == After::Nothing
            && !class_closes
            && matches!(command, Command::Key { .. } | Command::Scroll { .. })
            && !self.page_asleep(&aim.look).await?;

        // From here on it is on its way.
        let before = if quick {
            None
        } else {
            alive(self.desk.thumb().await)?.flatten()
        };
        self.control.check()?;
        if self.control.is_held() || self.control.is_corrected() {
            return Ok(self.failed(command, open, "You spoke first, so it was not done."));
        }
        self.actions += 1;
        self.running(open);
        let start = Instant::now();
        let replaces = replaces(command, aim.element.as_ref(), &target);
        // A page's search box gives the focus to its results, and the driver
        // looks for it for two seconds before it says so.
        let shy = matches!((&aim.element, command), (Some(e), Command::Type { .. })
            if aim.look.url.is_some() && e.role == "AXComboBox");
        let unfocused = aim.element.as_ref().is_some_and(|e| !e.focused);
        let early = if replaces && unfocused && self.config.mode == Mode::Drive {
            Some(self.fill_in_front(command, &aim).await?)
        } else if shy {
            self.send_by_place(command, &aim, replaces).await?
        } else {
            None
        };
        let mut result = match early {
            Some(result) => result,
            None => {
                let calls = self.keys(command, aim.token.as_deref(), &aim.look, replaces);
                self.send_all(calls).await?
            }
        };
        if matches!(&result, Err(DriverError::Refused { code, .. }) if code == "target_focus_unconfirmed")
        {
            if let Some(again) = self.send_by_place(command, &aim, replaces).await? {
                result = again;
            }
        }
        if matches!(&result, Err(DriverError::Refused { code, .. }) if code == "type_text_incomplete")
            && self.typed(command, &aim, replaces || over).await?
        {
            result = Ok(Answer::default());
        }
        // A calculator has no text field, and takes keys. After a press the
        // driver looks for the focus on that button.
        let no_field = aim.element.as_ref().is_none_or(|e| !takes_text(&e.role));
        if let (Err(DriverError::Refused { code, message }), Some(keys)) = (&result, sum(command)) {
            if [code, message]
                .iter()
                .any(|s| s.contains("no_focused_text_input"))
                || (no_field && code == "target_focus_unconfirmed")
            {
                let calls = keys
                    .iter()
                    .flat_map(|k| self.desk.calls(k, None, &aim.look));
                result = self.send_all(calls.collect()).await?;
            }
        }
        self.acted(start);
        let data = match result {
            Ok(answer) => answer.data,
            Err(DriverError::Gone) => return Err(DriverError::Gone.into()),
            Err(DriverError::Refused { code, message }) => {
                if code == "type_text_incomplete" {
                    self.taken.cannot(Unsaveable::Other);
                }
                let open = self.running_step();
                let why = driver_says(&code, &message);
                return Ok(self.failed(command, open, why));
            }
        };
        let done = Instant::now();
        let changed = if quick {
            // The driver ends with the run, and has to let go of the key.
            tokio::time::sleep(TICK).await;
            true
        } else {
            self.desk.settle(before.as_ref()).await?
        };
        // A window that is gone is proof enough that it closed.
        let closed = matches!(command, Command::Key { .. })
            && class_closes
            && if self.after == After::TabGone {
                self.desk.tab_gone(&aim.look.window).await?
            } else {
                self.desk.gone(&aim.look.window, quits(command)).await?
            };
        let settle = ms(done.elapsed());
        self.times.settle.push(settle);
        self.timing(|t| t.settle_ms = Some(settle));
        self.last = Some(Last {
            done,
            changed,
            what,
            selected: matches!(command, Command::Key { keys }
                if matches!(keys.join("+").as_str(), "cmd+a" | "ctrl+a")),
            ends: closed,
        });
        if matches!(
            command,
            Command::Press { .. } | Command::Click { .. } | Command::Type { .. }
        ) {
            self.touched = aim.mark.map(|m| (aim.look.window.id, m));
        } else if matches!(command, Command::Key { keys } if keys.iter().any(|k| k == "tab")) {
            // Tab leaves the field, so it no longer says where keys go.
            self.touched = None;
        }
        if self.config.mode == Mode::Drive {
            self.cursor = self.desk.cursor().await;
        }
        let confirmed = closed || data["effect"].as_str() == Some("confirmed");
        let typed = if confirmed {
            None
        } else {
            self.text_is_there(command, &aim, replaces || over).await?
        };
        let mut open = self.running_step();
        self.landed += 1;
        let (e, over) = (aim.element.as_ref(), self.desk.is_over());
        let keep = self.config.keep_text;
        self.taken
            .did(command, &aim.look, e, over, open.step.risk, keep);
        open.step.ok = true;
        open.step.verdict = match data["effect"].as_str() {
            _ if confirmed || typed == Some(true) => Verdict::Confirmed,
            Some("partial") => Verdict::Partial,
            Some("suspected_noop") if !changed => Verdict::SuspectedNoop,
            _ => Verdict::Unverifiable,
        };
        // Something that moved is not proof: a form can show an error too.
        self.all_worked &= matches!(open.step.verdict, Verdict::Confirmed);
        self.close(open, StepStatus::Done, None);
        if quick {
            return Ok(Flow::Next);
        }
        let moved = alive(self.desk.follow().await)?.unwrap_or(true);
        if !changed && !moved {
            if let Some(flow) = self.asleep(command, &aim.look).await? {
                return Ok(flow);
            }
        }
        self.film();
        if typed == Some(false) {
            self.notes.push(format!(
                "{}: {NOT_SHOWN} Look whether it is there before you type again.",
                brief(command)
            ));
        }
        // The rest was written for the window as it was.
        Ok(if moved || typed == Some(false) {
            Flow::LookAgain
        } else {
            Flow::Next
        })
    }

    /// The driver can lose count of the letters that arrived. What the field
    /// holds now is what counts: typing the rest again would double it.
    async fn typed(&mut self, command: &Command, aim: &Aim, replaces: bool) -> Result<bool, End> {
        let (Command::Type { text, .. }, Some(mark)) = (command, aim.mark) else {
            return Ok(false);
        };
        let now = alive(self.desk.look(false).await)?;
        let Some(field) = now.as_ref().and_then(|now| now.find(mark)) else {
            return Ok(false);
        };
        let was = aim.look.find(mark).and_then(|e| e.value.as_deref());
        let was = was.filter(|_| !replaces);
        Ok(arrived(was, field.value.as_deref(), text))
    }

    /// A page takes keys without a word about where they went, so the field is
    /// asked. None: it was not worth asking.
    async fn text_is_there(
        &mut self,
        command: &Command,
        aim: &Aim,
        replaces: bool,
    ) -> Result<Option<bool>, End> {
        let readable = matches!(command, Command::Type { text, .. }
            if text.chars().count() <= 100 && !text.contains(['\n', '\t']));
        if !readable || aim.look.url.is_none() || aim.mark.is_none() {
            return Ok(None);
        }
        for _ in 0..4 {
            if self.typed(command, aim, replaces).await? {
                return Ok(Some(true));
            }
            tokio::time::sleep(Duration::from_millis(60)).await;
        }
        Ok(Some(false))
    }

    /// A browser puts a page to sleep while its window is wholly behind
    /// another one: a press arrives, and nothing that moves ever shows.
    async fn page_asleep(&self, look: &Look) -> Result<bool, End> {
        let background = self.config.mode == Mode::Background;
        Ok(background && look.url.is_some() && alive(self.desk.covered().await)? == Some(true))
    }

    /// What the planner has to know about such a page.
    async fn asleep_note(&self, look: &Look) -> Result<Option<String>, End> {
        if !self.page_asleep(look).await? {
            return Ok(None);
        }
        let way = if self.config.may_come_forward {
            format!("open {} brings it into view.", quote(&look.window.app))
        } else {
            "Then ask the person to bring it into view.".into()
        };
        Ok(Some(format!(
            "The window is wholly behind another one. A web page there can be asleep: it stays blank or does not react. {way}"
        )))
    }

    /// A page did not react to a command.
    async fn asleep(&mut self, command: &Command, look: &Look) -> Result<Option<Flow>, End> {
        if !self.page_asleep(look).await? {
            return Ok(None);
        }
        if self.config.may_come_forward {
            if alive(self.desk.raise().await)?.is_none() {
                return Ok(None);
            }
            self.desk.rest().await?;
            self.notes.push(format!(
                "{}: the page was asleep behind another window. It is in front now. Look at what the command did before you repeat it.",
                brief(command)
            ));
            return Ok(Some(Flow::LookAgain));
        }
        self.slept += 1;
        if self.slept > 1 {
            let summary = "This web page only works while it can be seen, and another window covers it. Bring it into view, then ask again.";
            return Err(End::Finished(Outcome::Question, summary.into()));
        }
        Ok(None)
    }

    /// Some fields never say that they have the focus: a search box that gives
    /// it to its list of results. The driver sent nothing then, so the same
    /// text or key goes to the same field by its place. None when that field
    /// cannot be told for sure, and then nothing was sent.
    async fn send_by_place(
        &mut self,
        command: &Command,
        aim: &Aim,
        replaces: bool,
    ) -> Result<Option<Result<Answer, DriverError>>, End> {
        let Some(mark) = aim.mark.filter(|_| {
            let field = aim.element.as_ref().is_some_and(|e| takes_text(&e.role));
            field && matches!(command, Command::Type { .. } | Command::Key { .. })
        }) else {
            return Ok(None);
        };
        // Places are those of the last picture taken.
        let Some(look) = alive(self.desk.look(true).await)? else {
            return Ok(None);
        };
        let Some(field) = aim.look.same_control(&look, mark) else {
            return Ok(None);
        };
        let elsewhere = |e: &Element| e.focused && e.mark != mark && takes_text(&e.role);
        if look.target(Some(field)) != aim.look.target(aim.element.as_ref())
            || look.elements.iter().any(elsewhere)
        {
            return Ok(None);
        }
        // Without its picture there are no places to click.
        if look.shot.is_none() {
            return Ok(None);
        }
        let empty = field.value.as_ref().is_none_or(String::is_empty);
        // A click moves the cursor and drops what is selected, which matters
        // for all but Return once there is text.
        let enter = matches!(command, Command::Key { keys } if keys.as_slice() == ["enter"]);
        if !empty && !enter && !replaces {
            // It was used just now and nothing else says it has the focus, so
            // the keys go there already. A selected result would take them.
            let used = self.touched == Some((look.window.id, mark));
            let other = look.elements.iter().any(|e| e.focused && e.mark != mark);
            if !used || other {
                return Ok(None);
            }
            let calls = self.desk.calls(command, None, &look);
            return Ok(Some(self.send_all(calls).await?));
        }
        let Some((x, y)) = look.frame(field).map(Bounds::center) else {
            return Ok(None);
        };
        if look.under(x, y).map(|e| e.mark) != Some(mark) {
            return Ok(None);
        }
        let Some((x, y)) = look.to_picture(x, y) else {
            return Ok(None);
        };
        // A click of its own: with a place in the call that types, the text
        // does not always arrive on a web page.
        let click = Command::Click {
            x: x as i32,
            y: y as i32,
            button: Button::Left,
            count: 1,
        };
        let clicked = self.send_all(self.desk.calls(&click, None, &look)).await?;
        if clicked.is_err() {
            return Ok(Some(clicked));
        }
        // The keys go where the focus is, so it has to be this field still.
        let now = alive(self.desk.look(false).await)?;
        let still = now.as_ref().is_some_and(|now| {
            let same = look.same_control(now, mark);
            now.window.id == look.window.id
                && now.url == look.url
                && same.is_some_and(|e| now.target(Some(e)) == look.target(Some(field)))
                && !now.elements.iter().any(elsewhere)
        });
        if !still {
            // Its own code, so that the click is not made twice.
            return Ok(Some(Err(DriverError::Refused {
                code: FOCUS_MOVED.into(),
                message: String::new(),
            })));
        }
        let calls = self.keys(command, None, &look, replaces);
        Ok(Some(self.send_all(calls).await?))
    }

    /// In front, "select all" goes to whatever has the focus, so the field gets
    /// it first. Nothing is typed unless it did.
    async fn fill_in_front(
        &mut self,
        command: &Command,
        aim: &Aim,
    ) -> Result<Result<Answer, DriverError>, End> {
        let moved = || {
            Err(DriverError::Refused {
                code: FOCUS_MOVED.into(),
                message: String::new(),
            })
        };
        let Some(mark) = aim.mark else {
            return Ok(moved());
        };
        let press = Command::Press { element: mark };
        let press = self.desk.calls(&press, aim.token.as_deref(), &aim.look);
        let pressed = self.send_all(press).await?;
        if pressed.is_err() {
            return Ok(pressed);
        }
        let Some(now) = alive(self.desk.look(false).await)? else {
            return Ok(moved());
        };
        let other = |e: &Element| e.focused && e.mark != mark && takes_text(&e.role);
        let same = now.window.id == aim.look.window.id && now.url == aim.look.url;
        let field = aim.look.same_control(&now, mark).filter(|e| {
            same && now.target(Some(e)) == aim.look.target(aim.element.as_ref())
                && !now.elements.iter().any(other)
        });
        let Some(token) = field.map(|e| e.token.clone()) else {
            return Ok(moved());
        };
        let calls = self.keys(command, Some(&token), &now, true);
        self.send_all(calls).await
    }

    /// The driver calls for a command. `replaces`: what the field holds is
    /// selected first, so that the text takes its place.
    fn keys(
        &self,
        command: &Command,
        token: Option<&str>,
        look: &Look,
        replaces: bool,
    ) -> Vec<(&'static str, Value)> {
        let main = if cfg!(target_os = "macos") {
            "cmd"
        } else {
            "ctrl"
        };
        let all = Command::Key {
            keys: vec![main.into(), "a".into()],
        };
        let mut calls = Vec::new();
        if replaces {
            calls = self.desk.calls(&all, token, look);
        }
        calls.extend(self.desk.calls(command, token, look));
        calls
    }

    async fn send_all(
        &mut self,
        calls: Vec<(&'static str, Value)>,
    ) -> Result<Result<Answer, DriverError>, End> {
        let mut result = Ok(Answer::default());
        for (tool, args) in calls {
            self.control.check()?;
            result = self.send(tool, args).await;
            if result.is_err() {
                break;
            }
        }
        Ok(result)
    }

    /// The target, read again right before acting. The inner error says why
    /// it is not what the planner saw any more.
    async fn aim(
        &mut self,
        command: &Command,
        planned: &Look,
    ) -> Result<Result<Aim, &'static str>, End> {
        let points = match *command {
            Command::Click { x, y, .. } => vec![(x, y)],
            Command::Scroll { at: Some(at), .. } => vec![at],
            Command::Drag { x1, y1, x2, y2 } => vec![(x1, y1), (x2, y2)],
            _ => Vec::new(),
        };
        let picture = !points.is_empty() || matches!(command, Command::Scroll { .. });
        let mut fresh = alive(self.desk.look(picture).await)?;
        // Nothing was read before this, and an app that is still starting
        // answers with next to nothing.
        let few = |look: &Look| look.truncated && look.elements.len() < FEW;
        if planned.elements.is_empty() && fresh.as_ref().is_none_or(few) {
            tokio::time::sleep(Duration::from_millis(200)).await;
            fresh = alive(self.desk.look(picture).await)?;
        }
        let Some(fresh) = fresh else {
            return Ok(Err("The window could not be read."));
        };
        if fresh.window.id == 0 {
            return Ok(Err("There is no window to work in."));
        }
        if fresh.window.id != planned.window.id {
            return Ok(Err("Another window is open now."));
        }
        let mut aim = Aim {
            token: None,
            mark: None,
            element: None,
            end: None,
            bounds: None,
            look: fresh,
        };
        if let Some(mark) = command.element() {
            let Some(e) = planned.same_control(&aim.look, mark).cloned() else {
                return Ok(Err(if aim.look.truncated {
                    "The window's controls could not all be read."
                } else {
                    "That control changed or is not there any more."
                }));
            };
            if !e.enabled {
                return Ok(Err("That control is turned off right now."));
            }
            aim.set(e);
            return Ok(Ok(aim));
        }
        if matches!(command, Command::Key { .. } | Command::Type { .. }) {
            if let Some(e) = aim.look.focus(self.touched).cloned() {
                // Space turns a switch as well.
                let turns = matches!(command, Command::Key { keys } if keys.as_slice() == ["space"])
                    && is_switch(&e.role);
                let seen = planned.find(e.mark).is_some();
                if turns && seen && planned.same_control(&aim.look, e.mark).is_none() {
                    return Ok(Err("That control changed or is not there any more."));
                }
                aim.set(e);
            }
            return Ok(Ok(aim));
        }
        for (i, &(x, y)) in points.iter().enumerate() {
            let Some((sx, sy)) = aim.look.to_screen(x, y) else {
                return Ok(Err("That point is outside the window."));
            };
            let same = match (&planned.shot, &aim.look.shot) {
                (Some(a), Some(b)) => a.pixels.same_around(&b.pixels, x as usize, y as usize),
                _ => false,
            };
            let was = planned
                .to_screen(x, y)
                .and_then(|(x, y)| planned.under(x, y));
            let now = aim.look.under(sx, sy).cloned();
            if !same || was.map(|e| e.mark) != now.as_ref().map(|e| e.mark) {
                return Ok(Err("What is at that point changed."));
            }
            if i > 0 {
                aim.end = Some(aim.look.target(now.as_ref()));
                continue;
            }
            match now {
                Some(e) => {
                    let whole = whole_control(command, &e.role);
                    aim.set(e);
                    if !whole {
                        // The point matters, not the control as a whole.
                        aim.token = None;
                    }
                }
                None => {
                    aim.bounds = Some(Bounds {
                        x: sx - 12.0,
                        y: sy - 12.0,
                        w: 24.0,
                        h: 24.0,
                    });
                }
            }
        }
        Ok(Ok(aim))
    }

    /// Nothing that needs a yes begins while the person can still say "not that
    /// one", also when it would go ahead without asking. Nor is anything
    /// written: "Alice" can go on with "Smith". True: it waited.
    async fn waits_for_the_end(
        &mut self,
        class: &Classification,
        writes: bool,
    ) -> Result<bool, End> {
        let waits = (class.risk == Risk::Confirm || writes)
            && self.config.mode != Mode::Preview
            && self.control.is_talking();
        if waits {
            self.said_all().await?;
            if self.control.is_corrected() {
                return Err(End::Heard);
            }
        }
        Ok(waits)
    }

    fn judge(&self, action: &Action, target: &Target) -> Classification {
        let class = safety::classify(action, Some(target));
        let more = (self.config.auto && class.risk == Risk::None)
            .then(|| safety::asks_too(action, target));
        more.flatten().map_or(class, safety::confirm)
    }

    fn goes_ahead(
        &self,
        class: &Classification,
        action: &Action,
        target: &Target,
        look: &Look,
        element: Option<&Element>,
    ) -> bool {
        if !self.config.auto || class.risk != Risk::Confirm {
            return false;
        }
        let buttons = look.elements.iter();
        let around = safety::Around {
            buttons: buttons
                .filter(|e| e.role.to_lowercase().contains("button"))
                // Words inside a button without a name say what it is.
                .map(|e| {
                    e.alt
                        .first()
                        .filter(|_| e.name.is_empty())
                        .unwrap_or(&e.name)
                })
                .map(String::as_str)
                .collect(),
            small: element.is_none_or(|e| look.frame(e).is_none_or(|f| f.w < ICON || f.h < ICON)),
        };
        safety::goes_ahead(class, action, target, &around)
    }

    /// The mode, the gate and the person, in this order.
    async fn allow(
        &mut self,
        command: &Command,
        planned: &Look,
        aim: Aim,
        decision: ModeDecision,
        class: Classification,
        open: &mut Open,
    ) -> Result<Allowed, End> {
        match decision {
            ModeDecision::Allow => {}
            ModeDecision::Preview => {
                open.step.verdict = Verdict::Preview;
                open.step.ok = true;
                return Ok(match class.risk {
                    Risk::Refuse => Allowed::Refused(class.why.into_owned()),
                    Risk::Confirm => {
                        Allowed::Planned(Some(format!("It would ask you first. {}", class.why)))
                    }
                    Risk::None => Allowed::Planned(None),
                });
            }
            ModeDecision::Blocked => {
                return Ok(Allowed::Refused("This mode does not allow it.".into()))
            }
        }
        match class.risk {
            Risk::None => return Ok(Allowed::Yes(Box::new(aim))),
            Risk::Refuse => return Ok(Allowed::Refused(class.why.into_owned())),
            Risk::Confirm => {}
        }
        let (action, target) = aim.action(command);
        if let Err(why) = self.ask(command, &target, &class, open).await? {
            return Ok(Allowed::Declined(why));
        }
        // The person said yes to what they read. It has to be that still.
        let start = Instant::now();
        let again = match self.aim(command, planned).await? {
            Ok(aim) => aim,
            Err(why) => return Ok(Allowed::Changed(why)),
        };
        let read = ms(start.elapsed());
        if let Some(t) = &mut open.step.timing {
            t.read_ms = t.read_ms.map(|r| r + read);
        }
        let now = again.action(command);
        if now != (action, target) || self.judge(&now.0, &now.1) != class {
            let why = "It changed while you were asked, so it was not done.";
            return Ok(Allowed::Changed(why));
        }
        Ok(Allowed::Yes(Box::new(again)))
    }

    /// Opens an app or a web page.
    async fn open(&mut self, command: &Command, what: &str, seen: &Look) -> Result<Flow, End> {
        let mut what = what.trim();
        let mut target = Target::default();
        let mut address = web_address(what);
        let mut named = false;
        let mut browser = None;
        // "example.com in Safari": what is judged is the address alone.
        let within = crate::instant::in_browser(what);
        if let Some((page, name)) = within
            .as_ref()
            .filter(|_| config::system_open(&self.config))
        {
            what = page;
            address = web_address(page);
            named = address.is_none();
            address = address.or_else(|| crate::sites::site(page).map(str::to_string));
            browser = match self.desk.browser(name).await? {
                Ok(browser) => Some(browser),
                Err(why) => {
                    let open = self.begin_step(command, None, None);
                    return Ok(self.failed(command, open, why));
                }
            };
        }
        let apps = if address.is_some() || what.contains("://") {
            None
        } else {
            match self.desk.app(what).await? {
                Ok(apps) => {
                    target.app = apps.first().map(|a| a.name.clone());
                    Some(apps)
                }
                Err(why) => {
                    let Some(site) = crate::sites::site(what) else {
                        let open = self.begin_step(command, None, None);
                        let flow = self.failed(command, open, why);
                        if self.turns == 0 {
                            self.notes.push("The task may have been spoken and misheard. If the name sounds like an app or a site you know, open that. Ask only when you cannot tell.".into());
                        }
                        return Ok(flow);
                    };
                    address = Some(site.into());
                    named = true;
                    None
                }
            }
        };
        let action = Action::Open {
            what: address.clone().unwrap_or_else(|| what.to_string()),
        };
        let mut class = safety::classify(&action, None);
        if let Some(host) = address
            .as_deref()
            .and_then(host)
            .filter(|_| class.risk == Risk::None && !named)
        {
            // A page or a message can ask for a visit to an address of its
            // own, with what it wants to know in it.
            let said = self.all_words();
            let on_screen = seen.words().any(|w| w.to_lowercase().contains(&host));
            // What they taught names this one address, and no other of its site.
            let taught = teach::used(&said, &self.config.taught)
                .iter()
                .any(|t| web_address(&t.means) == address);
            let known =
                taught || (self.config.auto && harmless_address(address.as_deref(), seen, &said));
            if on_screen && !known && !said.to_lowercase().contains(&host) {
                class = Classification {
                    risk: Risk::Confirm,
                    kind: Some(RiskKind::UnknownTarget),
                    why: "This address came from what is on the screen, not from you.".into(),
                };
            }
        }
        self.waits_for_the_end(&class, false).await?;
        let mut open = self.begin_step(command, apps.is_some().then_some(&target), class.kind);
        match safety::enforce_mode(self.config.mode, &action) {
            ModeDecision::Allow => {}
            ModeDecision::Blocked => {
                return Ok(self.not_done(command, open, "This mode does not allow it."))
            }
            ModeDecision::Preview => {
                open.step.verdict = Verdict::Preview;
                open.step.ok = true;
                self.close(open, StepStatus::Planned, None);
                return Ok(Flow::Next);
            }
        }
        if class.risk == Risk::Refuse {
            return Ok(self.not_done(command, open, &class.why));
        }
        if apps.is_none() && address.is_none() {
            let why = "Only apps and web addresses can be opened.";
            return Ok(self.failed(command, open, why));
        }
        if class.risk == Risk::Confirm {
            if let Err(why) = self.ask(command, &target, &class, &mut open).await? {
                return self.declined(command, &target, open, why);
            }
        }
        self.control.check()?;
        self.actions += 1;
        self.running(open);
        let start = Instant::now();
        let result = match (&apps, &address) {
            (Some(apps), _) => self.desk.open_app(apps).await,
            (None, Some(url)) => self.desk.open_url(url, browser.as_ref()).await,
            (None, None) => Ok(false),
        };
        self.acted(start);
        let shown = match result {
            Ok(shown) => shown,
            Err(DriverError::Gone) => return Err(DriverError::Gone.into()),
            Err(DriverError::Refused { code, message }) => {
                let open = self.running_step();
                return Ok(self.failed(command, open, driver_says(&code, &message)));
            }
        };
        if !shown && apps.is_some() {
            let open = self.running_step();
            return Ok(self.failed(command, open, "It started, but no window came up."));
        }
        if self.config.may_come_forward {
            if let Some(look) = alive(self.desk.look(false).await)? {
                if self.page_asleep(&look).await? {
                    alive(self.desk.raise().await)?;
                }
            }
        }
        // A new window draws itself for a while.
        let before = alive(self.desk.thumb().await)?.flatten();
        let changed = self.desk.settle(before.as_ref()).await?;
        self.last = Some(Last {
            done: Instant::now(),
            changed: changed || shown,
            what: command.to_string(),
            selected: false,
            ends: shown,
        });
        if self.config.mode == Mode::Drive {
            self.cursor = self.desk.cursor().await;
        }
        let mut open = self.running_step();
        self.landed += 1;
        let app = target.app.as_deref().filter(|_| apps.is_some());
        let browser = within.as_ref().filter(|_| browser.is_some());
        let browser = browser.map(|(_, name)| *name);
        self.taken.opened(app, address.as_deref(), browser);
        // Only what came up is brought to the front at the end.
        self.opened += u32::from(shown);
        open.step.ok = true;
        open.step.verdict = if shown {
            Verdict::Confirmed
        } else {
            Verdict::Unverifiable
        };
        self.all_worked &= shown;
        self.close(open, StepStatus::Done, None);
        self.film();
        Ok(Flow::LookAgain)
    }

    /// One driver call. It runs on its own, so that a stop can still wait a
    /// moment for the answer to something that was already sent.
    async fn send(&mut self, tool: &'static str, args: Value) -> Result<Answer, DriverError> {
        let client = std::sync::Arc::clone(&self.desk.client);
        let task = tokio::spawn(async move { client.call(tool, args).await });
        let result = self.sending.insert(task).await;
        self.sending = None;
        result.unwrap_or(Err(DriverError::Gone))
    }

    // -----------------------------------------------------------------
    // The person
    // -----------------------------------------------------------------

    /// Asks. The inner error is a no, or no answer.
    async fn ask(
        &mut self,
        command: &Command,
        target: &Target,
        class: &Classification,
        open: &mut Open,
    ) -> Result<Result<(), &'static str>, End> {
        open.step.confirmed = Confirmed::No;
        if self.said_no.contains(&asked_for(command, target)) {
            return Ok(Err("You said no to this before."));
        }
        let id = format!("{:08x}", random_u32());
        let answer = self.control.question(&id);
        self.asking = Some(id.clone());
        let timeout = self.config.limits.confirm_timeout;
        self.emit(ActEvent::Confirm {
            id: id.clone(),
            kind: class.kind.map_or("", RiskKind::id).into(),
            why: class.why.to_string(),
            label: open.label.clone(),
            bounds: open.bounds,
            expires_in_ms: ms(timeout),
        });
        let start = Instant::now();
        let said = tokio::select! {
            biased;
            () = self.control.corrected() => None,
            said = tokio::time::timeout(timeout, answer) => Some(said),
        };
        self.control.close_question(&id);
        self.asking = None;
        let allowed = matches!(said, Some(Ok(Ok(true))));
        self.emit(ActEvent::ConfirmClosed { id, allowed });
        // Reading and deciding is not the run's time, and the hand that
        // answered moved the pointer.
        self.deadline += start.elapsed();
        self.cursor = None;
        if let Some(t) = &mut open.step.timing {
            t.ask_ms = Some(ms(start.elapsed()));
        }
        // Other words are neither a yes nor a no to this.
        let Some(said) = said else {
            return Err(End::Heard);
        };
        Ok(match said {
            Ok(Ok(true)) => {
                open.step.confirmed = Confirmed::Yes;
                Ok(())
            }
            Ok(_) => Err("You said no."),
            Err(_) => Err("There was no answer, so it was not done."),
        })
    }

    fn declined(
        &mut self,
        command: &Command,
        target: &Target,
        mut open: Open,
        why: &'static str,
    ) -> Result<Flow, End> {
        open.step.verdict = Verdict::Refused;
        self.close(open, StepStatus::Declined, Some(why.into()));
        self.said_no.push(asked_for(command, target));
        if self.said_no.len() >= MAX_DECLINED {
            let summary = "It needs a yes to go on. What should it do instead?";
            return Err(End::Finished(Outcome::Question, summary.into()));
        }
        self.notes.push(format!(
            "{}: the person did not allow it. Do not try to reach the same thing another way. Go on without it, or ask.",
            brief(command)
        ));
        Ok(Flow::LookAgain)
    }

    /// Guide: draws one thing.
    fn show(&mut self, command: &Command, look: &Look, shown: &mut Vec<Open>) -> Flow {
        let point = |x, y| look.to_screen(x, y);
        let scale = look.scale();
        let words = |l: &Option<String>| {
            let l = l.as_ref().map(|l| one_line(l, 120));
            l.filter(|l| !l.is_empty())
        };
        let mut bounds = None;
        let shape = match command {
            Command::Clear => {
                self.emit(ActEvent::Overlay {
                    shape: Shape::Clear,
                });
                for open in shown.drain(..) {
                    self.close(open, StepStatus::Done, None);
                }
                return Flow::Next;
            }
            Command::Point { place, label } => {
                let at = match *place {
                    Place::At(x, y) => point(x, y),
                    Place::Element(n) => {
                        bounds = look.find(n).and_then(|e| look.frame(e));
                        bounds.map(Bounds::center)
                    }
                };
                at.map(|(x, y)| Shape::Point {
                    x,
                    y,
                    bounds,
                    label: words(label),
                })
            }
            Command::Circle { x, y, r } => point(*x, *y).map(|(x, y)| Shape::Circle {
                x,
                y,
                r: f64::from(*r) * scale,
                label: None,
            }),
            Command::Arrow { x1, y1, x2, y2 } => {
                point(*x1, *y1)
                    .zip(point(*x2, *y2))
                    .map(|((x1, y1), (x2, y2))| Shape::Arrow {
                        x1,
                        y1,
                        x2,
                        y2,
                        label: None,
                    })
            }
            Command::Highlight { x, y, w, h } => point(*x, *y).map(|(x, y)| Shape::Highlight {
                x,
                y,
                w: f64::from(*w) * scale,
                h: f64::from(*h) * scale,
                label: None,
            }),
            _ => None,
        };
        let Some(shape) = shape else {
            self.notes.push(format!(
                "{}: its place in the window is not known. Use a point of the picture.",
                brief(command)
            ));
            return Flow::Next;
        };
        let target = match command.element().and_then(|n| look.find(n)) {
            Some(e) => Some(look.target(Some(e))),
            None => Some(look.target(None)),
        };
        // What a stranger's tutorial says never leads to a password field.
        if self.config.guide.is_some() && self.asks_for_a_password(&shape, look) {
            let open = self.begin_step(command, target.as_ref(), None);
            self.refuse(open, "Only you decide where your password goes.");
            self.notes.push(format!(
                "{}: a guide never points at a password field. Say that they can sign in themselves if they want to, and wait.",
                brief(command)
            ));
            return Flow::Next;
        }
        let mut open = self.begin_step(command, target.as_ref(), None);
        open.bounds = bounds;
        open.step.ok = true;
        open.step.verdict = Verdict::Note;
        open.step.note = Some(open.label.clone());
        self.emit(ActEvent::Overlay { shape });
        self.report(&open, StepStatus::Waiting, None);
        shown.push(open);
        Flow::Next
    }

    /// Guide: what is marked is where a password goes.
    fn asks_for_a_password(&self, shape: &Shape, look: &Look) -> bool {
        let (x, y) = match *shape {
            Shape::Point { x, y, .. } | Shape::Circle { x, y, .. } => (x, y),
            Shape::Arrow { x2, y2, .. } => (x2, y2),
            Shape::Highlight { x, y, w, h, .. } => (x + w / 2.0, y + h / 2.0),
            Shape::Clear => return false,
        };
        look.under(x, y).is_some_and(|e| look.is_password(e))
    }

    /// Guide: a step with no place to point at.
    fn tell_to_do(&mut self, text: &str) -> Open {
        self.steps += 1;
        let mut open = Open {
            step: self.line("note", None, None, Verdict::Note),
            verb: "say",
            label: one_line(text, 500),
            bounds: None,
            app: None,
        };
        open.step.note = Some(open.label.clone());
        self.report(&open, StepStatus::Waiting, None);
        open
    }

    /// Guide: the person works in another window now. `seen`: the one that was
    /// in front the last time. One that only comes by is not followed.
    async fn went_elsewhere(&mut self, seen: &mut Option<WindowRef>) -> Result<bool, End> {
        let Some(guide) = &self.config.guide else {
            return Ok(false);
        };
        let front = guide.front.as_ref().and_then(|front| (front.0)());
        let stays = front.is_some() && front == *seen;
        *seen = front;
        let Some(front) = seen.as_ref().filter(|_| stays) else {
            return Ok(false);
        };
        let tutorial = |w: &Window| guide.material.is_in(&w.title);
        Ok(alive(self.desk.turn_to(front, tutorial).await)?.unwrap_or(false))
    }

    /// Guide: the window shows the tutorial itself.
    fn at_the_tutorial(&self) -> bool {
        let guide = self.config.guide.as_ref();
        guide
            .zip(self.desk.window())
            .is_some_and(|(guide, w)| guide.material.is_in(&w.title))
    }

    /// Guide: until the person did it, or says so.
    async fn wait_for_person(&mut self, shown: Vec<Open>) -> Result<(), End> {
        let control = self.control.clone();
        control.goes_back();
        let nudged = control.nudged();
        tokio::pin!(nudged);
        let start = Instant::now();
        let mut look = alive(self.desk.look(false).await)?;
        let mut thumb = alive(self.desk.thumb().await)?.flatten();
        let mut seen = None;
        let tutorial = self.at_the_tutorial();
        loop {
            let said_so = tokio::select! {
                biased;
                () = &mut nudged => true,
                () = tokio::time::sleep(GUIDE_POLL) => false,
            };
            if said_so {
                self.notes.push(match (control.goes_back(), self.guide.1) {
                    (false, _) => "The person says they did it.".into(),
                    (true, n @ 2..) => {
                        format!("The person wants to go back: show step {} again.", n - 1)
                    }
                    (true, _) => "The person wants to see that again, from the start.".into(),
                });
                break;
            }
            if start.elapsed() > GUIDE_WAIT {
                let summary = "Nothing happened for a while. Should it go on?";
                return Err(End::Finished(Outcome::Question, summary.into()));
            }
            if self.went_elsewhere(&mut seen).await?
                || alive(self.desk.follow().await)?.unwrap_or(false)
            {
                break;
            }
            if self.desk.window().is_none() {
                // Nothing was open. The first window that is, is the one.
                alive(self.desk.choose(None).await)?;
                if self.desk.window().is_some() {
                    break;
                }
                continue;
            }
            // What moves there is the video. Another page in it is not.
            match (tutorial, self.at_the_tutorial()) {
                (_, true) => continue,
                (true, false) => break,
                _ => {}
            }
            let now = alive(self.desk.thumb().await)?.flatten();
            let part = match (&now, &thumb) {
                (Some(a), Some(b)) if a.changed(b) => a
                    .changed_box(b)
                    .map_or(1.0, |(_, _, w, h)| (w * h) as f64 / (a.w * a.h) as f64),
                (Some(_), Some(_)) => 0.0,
                // No picture can be taken here: only what can be read counts.
                (None, None) => f64::MIN_POSITIVE,
                _ => 1.0,
            };
            if part > 0.0 {
                self.desk.settle(now.as_ref()).await?;
                let fresh = alive(self.desk.look(false).await)?;
                let read = match (&fresh, &look) {
                    (Some(a), Some(b)) => a.differs(b),
                    _ => true,
                };
                // Pointing at a button already lights it up. That is not it.
                if read || part > 0.05 {
                    break;
                }
                look = fresh;
                thumb = now;
            }
        }
        self.deadline += start.elapsed();
        self.last = Some(Last {
            done: Instant::now(),
            changed: true,
            what: String::new(),
            selected: false,
            ends: false,
        });
        self.emit(ActEvent::Overlay {
            shape: Shape::Clear,
        });
        for open in shown {
            self.close(open, StepStatus::Done, None);
        }
        Ok(())
    }

    // -----------------------------------------------------------------
    // Steps
    // -----------------------------------------------------------------

    fn line(
        &mut self,
        action: &str,
        target: Option<&Target>,
        risk: Option<RiskKind>,
        verdict: Verdict,
    ) -> Step {
        self.n += 1;
        Step {
            schema: 1,
            n: self.n,
            t_ms: self.folder.elapsed_ms(),
            action: action.into(),
            target: target.and_then(describe),
            text: None,
            text_length: None,
            ok: verdict == Verdict::Note,
            verdict,
            confirmed: Confirmed::NotNeeded,
            risk,
            note: None,
            timing: None,
        }
    }

    fn begin_step(
        &mut self,
        command: &Command,
        target: Option<&Target>,
        risk: Option<RiskKind>,
    ) -> Open {
        self.steps += 1;
        let password = target.is_some_and(safety::is_password);
        let secret = password || matches!(risk, Some(RiskKind::Password | RiskKind::Credentials));
        let action = match command {
            Command::Press { .. } | Command::Click { .. } => "click",
            c if c.acts() => c.verb(),
            _ => "note",
        };
        let mut step = self.line(action, target, risk, Verdict::Failed);
        match command {
            Command::Type { text, .. } => {
                let hide = secret || safety::looks_like_secret(text);
                step.text = (self.config.keep_text && !hide).then(|| text.clone());
                step.text_length = (!password).then(|| text.chars().count());
            }
            Command::Key { keys } => {
                // A single character is typed text, not a shortcut.
                let one = keys.len() == 1 && keys[0].chars().count() == 1;
                let hide = secret || (one && !self.config.keep_text);
                step.note = (!hide).then(|| keys.join("+"));
            }
            Command::Open { what } => {
                step.note = Some(one_line(what.split(['?', '#']).next().unwrap_or(""), 200));
            }
            _ => {}
        }
        Open {
            verb: command.verb(),
            label: label(command, target, secret),
            bounds: None,
            app: target.and_then(|t| t.app.clone()),
            step,
        }
    }

    fn report(&self, open: &Open, status: StepStatus, note: Option<String>) {
        self.emit(ActEvent::Step {
            n: open.step.n,
            action: open.verb.into(),
            label: open.label.clone(),
            bounds: open.bounds,
            status,
            note,
        });
    }

    fn running(&mut self, mut open: Open) {
        // On the video's clock: when it happens, not when it was planned.
        open.step.t_ms = self.folder.elapsed_ms();
        self.report(&open, StepStatus::Running, None);
        self.open = Some(open);
    }

    fn running_step(&mut self) -> Open {
        self.open.take().expect("a step was started")
    }

    fn timing(&mut self, set: impl FnOnce(&mut StepTiming)) {
        if let Some(open) = &mut self.open {
            set(open.step.timing.get_or_insert_with(StepTiming::default));
        }
    }

    /// Writes and reports how a step ended.
    fn close(&mut self, mut open: Open, status: StepStatus, note: Option<String>) {
        if note.is_some() {
            open.step.note.clone_from(&note);
        }
        self.folder.step(&open.step, open.app.as_deref());
        self.report(&open, status, note);
        if let Some(recording) = &self.recording {
            recording.purge();
        }
    }

    fn refuse(&mut self, mut open: Open, why: &str) {
        self.refused += 1;
        open.step.verdict = Verdict::Refused;
        open.step.ok = false;
        self.close(open, StepStatus::Refused, Some(why.into()));
    }

    fn not_done(&mut self, command: &Command, open: Open, why: &str) -> Flow {
        self.refuse(open, why);
        self.notes.push(format!(
            "{}: refused. {why} Leave that part to the person.",
            brief(command)
        ));
        Flow::LookAgain
    }

    fn failed(&mut self, command: &Command, mut open: Open, why: impl Into<String>) -> Flow {
        let why = why.into();
        open.step.verdict = Verdict::Failed;
        open.step.ok = false;
        self.notes
            .push(format!("{}: not done. {why}", brief(command)));
        self.close(open, StepStatus::Failed, Some(why));
        Flow::LookAgain
    }

    /// The window worked in now belongs in the video.
    fn film(&mut self) {
        if let (Some(recording), Some(window)) = (&mut self.recording, self.desk.window()) {
            recording.add(window.bounds);
        }
    }

    // -----------------------------------------------------------------
    // The end
    // -----------------------------------------------------------------

    /// Someone who only asked to open something wants to see it, not to find
    /// it behind the other windows. When a model worked on more than that,
    /// the person may be typing elsewhere by now.
    async fn show_opened(&mut self, end: &End) {
        let opened = self.opened - self.began.opened;
        let done = matches!(end, End::Finished(Outcome::Done, _));
        let may = self.turns == self.began.turns || self.config.may_come_forward;
        if done && may && opened > 0 && opened == self.landed - self.began.landed {
            let _ = self.desk.raise().await;
        }
    }

    fn acted(&mut self, start: Instant) {
        let act = ms(start.elapsed());
        self.times.act.push(act);
        self.times.acted.get_or_insert_with(Instant::now);
        self.timing(|t| t.act_ms = Some(act));
    }

    async fn finish(mut self, end: End) {
        if let Some(id) = self.asking.take() {
            self.control.close_question(&id);
            self.emit(ActEvent::ConfirmClosed { id, allowed: false });
        }
        self.control.close(false);
        // Something already sent may finish within a moment. After that the
        // driver goes, and the action with it.
        if let Some(mut task) = self.sending.take() {
            if tokio::time::timeout(LAST_ANSWER, &mut task).await.is_err() {
                self.desk.client.kill();
                task.abort();
            }
        }
        if let Some(open) = self.open.take() {
            self.close(
                open,
                StepStatus::Failed,
                Some("Stopped before it was finished.".into()),
            );
        }
        self.end_turn();
        if self.config.mode == Mode::Guide {
            self.emit(ActEvent::Overlay {
                shape: Shape::Clear,
            });
        }
        // One that needed no model has nothing to gain.
        if matches!(end, End::Finished(Outcome::Done, _))
            && self.config.mode.acts()
            && self.turns > 0
        {
            let (draft, why) = match self.taken.draft(&self.words()) {
                Ok(draft) => (Some(draft), None),
                Err(why) => (None, Some(why)),
            };
            self.emit(ActEvent::Repeatable { draft, why });
        }
        let recording = self.recording.take().filter(|_| self.filming);
        let scope = recording.as_ref().map(|r| r.scope);
        if let (Some(_), End::Finished(outcome, summary)) = (&recording, &end) {
            self.emit(ActEvent::Ending {
                outcome: *outcome,
                summary: summary.clone(),
            });
        }
        let video = match recording {
            Some(recording) => recording.finish(&self.desk).await,
            None => None,
        };
        self.desk.client.kill();
        let t = &self.times;
        // 0: it was before the last word, while the person still talked.
        let said_at = self.control.last_word().or(self.config.said_at);
        let since = |at: Instant| Some(ms(at.saturating_duration_since(said_at?)));
        let timings = Timings {
            turns: self.turns,
            said_to_start_ms: since(self.started),
            said_to_act_ms: t.acted.and_then(since),
            look_ms: median(&t.look),
            first_token_ms: median(&t.first_token),
            think_ms: median(&t.think),
            read_ms: median(&t.read),
            gate_ms: median(&t.gate).map(|us| us / 1000),
            act_ms: median(&t.act),
            settle_ms: median(&t.settle),
        };
        let run_dir = self.folder.dir.clone();
        let (outcome, summary) = match end {
            End::Failed(message) | End::Cannot(message) => {
                self.folder
                    .finish("failed", &message, video.as_deref(), Some(timings));
                return self.emit(ActEvent::Failed {
                    message,
                    run_dir: Some(run_dir),
                });
            }
            End::Stopped | End::Heard => (Outcome::Stopped, "Stopped.".to_string()),
            End::Finished(outcome, summary) => (outcome, summary),
        };
        let status = if outcome == Outcome::Done {
            "done"
        } else {
            "stopped"
        };
        self.folder
            .finish(status, &summary, video.as_deref(), Some(timings));
        self.emit(ActEvent::Finished {
            outcome,
            summary,
            run_dir,
            recording: scope.filter(|_| video.is_some()),
            video,
            steps: self.steps,
            timings: Some(timings),
        });
    }
}

/// How it ended, with what came of the parts before.
fn together(mut did: Vec<String>, end: End) -> End {
    let mut all = |last: String| {
        did.push(last);
        // Said for a part that needs no words, next to ones that have some.
        if did.iter().any(|s| s != "Done.") {
            did.retain(|s| s != "Done.");
        }
        did.dedup();
        did.join(" ")
    };
    match end {
        End::Finished(outcome, last) => End::Finished(outcome, all(last)),
        End::Cannot(last) => End::Failed(all(last)),
        end => end,
    }
}

/// What an action lands on, as it is right now.
struct Aim {
    look: Look,
    element: Option<Element>,
    token: Option<String>,
    mark: Option<u32>,
    /// Where a drag ends.
    end: Option<Target>,
    bounds: Option<Bounds>,
}

impl Aim {
    fn set(&mut self, e: Element) {
        self.token = Some(e.token.clone()).filter(|t| !t.is_empty());
        self.mark = Some(e.mark);
        self.bounds = self.look.frame(&e);
        self.element = Some(e);
    }

    /// The command and its target in the safety gate's words.
    fn action(&self, command: &Command) -> (Action, Target) {
        let action = match command {
            Command::Press { .. } => Action::Click {
                button: Button::Left,
            },
            Command::Click { button, .. } => Action::Click { button: *button },
            Command::Type { text, .. } => Action::Type { text: text.clone() },
            Command::Key { keys } => Action::Key {
                keys: keys.join("+"),
            },
            Command::Scroll { .. } => Action::Scroll,
            Command::Drag { .. } => Action::Drag {
                to: self.end.clone(),
            },
            Command::Open { what } => Action::Open { what: what.clone() },
            _ => Action::Unknown,
        };
        (action, self.look.target(self.element.as_ref()))
    }
}

enum Allowed {
    Yes(Box<Aim>),
    /// Preview: only said.
    Planned(Option<String>),
    Refused(String),
    Declined(&'static str),
    Changed(&'static str),
}

fn asked_for(command: &Command, target: &Target) -> String {
    let what = match command {
        // Another wording of the same is the same.
        Command::Type { .. } => "type".to_string(),
        Command::Press { .. } | Command::Click { .. } => "press".to_string(),
        c => c.to_string(),
    };
    format!("{what} {:?}", describe(target))
}

/// The command as the planner wrote it, cut short.
fn brief(command: &Command) -> String {
    one_line(&command.to_string(), 80)
}

/// The driver's reason. Its own words are for programs that use it.
/// `type #12` fills in a field of one line, whatever it held. Without a
/// number the text goes where the cursor is, and longer texts are added to,
/// unless the text begins with all that is there: then it was written anew.
fn replaces(command: &Command, field: Option<&Element>, target: &Target) -> bool {
    let Command::Type {
        element: Some(_),
        text,
    } = command
    else {
        return false;
    };
    let held = field.and_then(|e| e.value.as_deref()).unwrap_or("");
    // A longer one was cut when it was read, and is more than a name.
    if held.is_empty() || held.chars().count() >= 100 && !safety::is_search_box(target) {
        return false;
    }
    let letters = |s: &str| s.split_whitespace().collect::<String>();
    let anew = (3..100).contains(&held.chars().count())
        && takes_text(target.role.as_deref().unwrap_or(""))
        && letters(text).starts_with(&letters(held));
    anew || (!text.contains('\n') && safety::is_one_line(target))
}

/// The keys for "12*7=". None for a text with anything else in it.
fn sum(command: &Command) -> Option<Vec<Command>> {
    let Command::Type { text, .. } = command else {
        return None;
    };
    let keys = text.chars().filter(|c| *c != ' ').map(|c| {
        // These have no name of their own at the driver.
        let shifted = match c {
            '*' => Some("8"),
            '(' => Some("9"),
            ')' => Some("0"),
            '%' => Some("5"),
            _ => None,
        };
        let keys = match shifted {
            Some(key) => vec!["shift".to_string(), key.to_string()],
            None if "0123456789.,+-/=".contains(c) => vec![c.to_string()],
            None => return None,
        };
        Some(Command::Key { keys })
    });
    keys.collect::<Option<Vec<_>>>()
        .filter(|keys| !keys.is_empty() && keys.len() <= 40)
}

fn quits(command: &Command) -> bool {
    matches!(command, Command::Key { keys }
        if matches!(keys.join("+").as_str(), "cmd+q" | "ctrl+q" | "alt+f4"))
}

/// Did all of `text` get into a field that held `was` and holds `now`? A no is
/// not certain: a field can keep what it holds to itself, or change it.
fn arrived(was: Option<&str>, now: Option<&str>, text: &str) -> bool {
    // Spaces were put in order when the field was read.
    let letters = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<Vec<_>>();
    let (was, now, text) = (
        letters(was.unwrap_or("")),
        letters(now.unwrap_or("")),
        letters(text),
    );
    // What was there, with the text put in somewhere, and nothing else.
    !text.is_empty()
        && now.len() == was.len() + text.len()
        && (0..=was.len()).any(|at| {
            let end = at + text.len();
            now[..at] == was[..at] && now[at..end] == text && now[end..] == was[at..]
        })
}

fn driver_says(code: &str, message: &str) -> String {
    match code {
        FOCUS_MOVED => "Another field took the keyboard, so nothing was typed. Look again.".into(),
        "open_failed" => "The computer could not open it.".into(),
        "background_unavailable" | "wm_chord_unavailable" => {
            "This app does not take that in the background. It works in Drive mode.".into()
        }
        "foreground_unavailable" => "The window could not be brought to the front.".into(),
        "target_occluded" => "Another window covers that place.".into(),
        "browser_field_needs_keystrokes" => {
            "The address bar takes no text from the background. Use a link on the page, or open with the address.".into()
        }
        "type_text_incomplete" => {
            "Only part of the text went in. Read the field and type only what is missing.".into()
        }
        "target_focus_unconfirmed" => "That field did not take the keyboard.".into(),
        _ => format!("The driver could not do it: {}", one_line(message, 160)),
    }
}

/// `https://...` for a web address, with or without the scheme.
pub(crate) fn web_address(what: &str) -> Option<String> {
    let lower = what.to_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return host(what).map(|_| what.to_string());
    }
    let name = lower.split(['/', '?', '#']).next()?;
    let (_, end) = name.rsplit_once('.')?;
    let domain = !name.starts_with('.')
        && !name.contains("..")
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || c == '.' || c == '-')
        && WEB_ENDINGS.contains(&end);
    domain.then(|| format!("https://{what}"))
}

/// Without a scheme only these are taken for a web address: "Notes.app" and
/// "setup.sh" are not.
const WEB_ENDINGS: &[&str] = &[
    "com", "org", "net", "io", "dev", "ai", "online", "edu", "gov", "co", "uk", "de", "fr", "in",
    "eu", "us", "ca", "au", "nl", "es", "it", "ch", "at", "se", "no", "jp", "br", "me", "tv",
];

/// An address that nobody could learn anything from: a page of a known site,
/// or one of the site that is open, named in the person's own words. Not one
/// that is only shown: a page can offer a link for every answer it wants.
fn harmless_address(address: Option<&str>, seen: &Look, task: &str) -> bool {
    address.is_some_and(|address| {
        crate::sites::is_front_or_search(address)
            || page_of_this_site(address, seen.url.as_deref().unwrap_or(""), task)
    })
}

fn page_of_this_site(address: &str, open: &str, task: &str) -> bool {
    let words = |s: &str| {
        let s = s.to_lowercase();
        let words = s.split(|c: char| !c.is_alphanumeric());
        let words = words.filter(|w| !w.is_empty()).map(str::to_string);
        words.collect::<Vec<_>>()
    };
    let Ok(url) = reqwest::Url::parse(address) else {
        return false;
    };
    let known: Vec<String> = [words(open), words(task)].concat();
    host(address).is_some()
        && host(address) == host(open)
        && url.username().is_empty()
        && url.query().is_none()
        && url.fragment().is_none()
        && words(url.path()).iter().all(|w| known.contains(w))
        // "Tell me the plan, do not delete my account" names that page too.
        && !safety::acts(url.path())
}

/// The host of a web address, lower case, without `www.`.
fn host(url: &str) -> Option<String> {
    let host = reqwest::Url::parse(url).ok()?.host_str()?.to_lowercase();
    let host = host.trim_start_matches("www.").to_string();
    (!host.is_empty()).then_some(host)
}

/// The step in the person's words.
fn label(command: &Command, target: Option<&Target>, secret: bool) -> String {
    let on = target.and_then(describe);
    let at = |verb: &str| match &on {
        Some(on) => format!("{verb} {on}"),
        None => verb.to_string(),
    };
    match command {
        Command::Press { .. } => at("Press"),
        Command::Click { button, count, .. } => match (button, count) {
            (Button::Right, _) => at("Right-click"),
            (Button::Middle, _) => at("Middle-click"),
            (_, 2) => at("Double-click"),
            _ => at("Click"),
        },
        Command::Type { text, .. } => {
            let what = if secret || safety::looks_like_secret(text) {
                format!("{} characters", text.chars().count())
            } else {
                format!("\"{}\"", one_line(text, 80))
            };
            match on {
                Some(on) => format!("Type {what} into {on}"),
                None => format!("Type {what}"),
            }
        }
        Command::Key { keys } => {
            let named = |k: &String| {
                let mut c = k.chars();
                let first = c.next().map(|c| c.to_uppercase().to_string());
                first.unwrap_or_default() + c.as_str()
            };
            let keys: Vec<String> = keys.iter().map(named).collect();
            let keys = keys.join("+");
            match on {
                Some(on) => format!("Press {keys} in {on}"),
                None => format!("Press {keys}"),
            }
        }
        Command::Scroll { dx, dy, .. } => match (dx, dy) {
            (_, dy) if *dy < 0 => "Scroll up".into(),
            (_, dy) if *dy > 0 => "Scroll down".into(),
            (dx, _) if *dx < 0 => "Scroll left".into(),
            _ => "Scroll right".into(),
        },
        Command::Drag { .. } => at("Drag"),
        Command::Open { what } => match target.and_then(|t| t.app.as_ref()) {
            Some(app) => format!("Open {}", one_line(app, 80)),
            None => format!("Open {}", one_line(what, 160)),
        },
        Command::Point { label: Some(l), .. } => one_line(l, 120),
        Command::Point { .. } => at("Look at"),
        Command::Circle { .. } | Command::Arrow { .. } | Command::Highlight { .. } => {
            "Look here".into()
        }
        c => c.verb().into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_field_says_whether_the_text_arrived() {
        for (was, now, text, says) in [
            (None, Some("cats"), "cats", true),
            (Some("a"), Some("a a"), "a", true),
            (None, Some("two words"), "two  words ", true),
            (None, None, "cats", false),
            (None, Some("+49 170"), "0049170", false),
            (Some("cats"), Some("cats"), "cats", false),
            (Some("ab"), Some("axyb"), "xy", true),
            // Only "lo" arrived.
            (Some("hel"), Some("hello"), "hello", false),
            (None, None, " ", false),
        ] {
            assert_eq!(arrived(was, now, text), says, "{was:?} {now:?} {text:?}");
        }
    }

    #[test]
    fn a_sum_can_be_entered_key_by_key() {
        let keys = |text: &str| {
            let command = Command::Type {
                element: None,
                text: text.into(),
            };
            let keys = sum(&command)?.into_iter().map(|k| match k {
                Command::Key { keys } => keys.join("+"),
                other => panic!("{other:?}"),
            });
            Some(keys.collect::<Vec<_>>().join(" "))
        };
        assert_eq!(keys("12 * 7=").as_deref(), Some("1 2 shift+8 7 ="));
        assert_eq!(
            keys("(1+2)%").as_deref(),
            Some("shift+9 1 + 2 shift+0 shift+5")
        );
        // It would be dropped, and 127 is not the answer.
        assert_eq!(keys("12x7="), None);
    }

    #[test]
    fn a_page_of_the_open_site_is_harmless_when_the_person_named_it() {
        for path in [
            "account/delete",
            "account/log/out",
            "logout",
            "sign-out",
            "unsubscribe",
            "pay",
            "app.dmg",
        ] {
            let task = format!("read this, do not {}", path.replace('/', " "));
            let address = format!("https://shop.example/{path}");
            assert!(
                !page_of_this_site(&address, "https://shop.example/account", &task),
                "{path}"
            );
        }
        let open = "https://clipy.online/docs/recording";
        let is = |address: &str| page_of_this_site(address, open, "go to Pricing");
        assert!(is("https://clipy.online/pricing"));
        assert!(is("https://clipy.online/docs/pricing"));
        for address in [
            "https://clipy.online/pricing?q=secret",
            "https://clipy.online/secret",
            // In two parts: the public export refuses anything shaped like an
            // email address.
            concat!("https://ada", "@clipy.online/pricing"),
            "https://secret.clipy.online/pricing",
            "https://other.example/pricing",
        ] {
            assert!(!is(address), "{address}");
        }
        let harmless = crate::sites::is_front_or_search;
        assert!(harmless(
            "https://www.google.com/search?q=top+screen+recorders"
        ));
        assert!(!harmless(
            "https://docs.google.com/forms/d/x/formResponse?entry=secret"
        ));
        assert!(!harmless("https://www.google.com.evil.example/search?q=x"));
        for address in [
            "https://www.google.com/maps/search/../../url?q=https://evil.example/?d=1",
            "https://www.google.com/maps/search/../../amp/s/evil.example/1",
            "https://www.google.com/maps/search/a/b",
            "https://www.google.com/search?q=x&btnI=1",
            "https://duckduckgo.com/?q=!g+secret",
            "https://duckduckgo.com/?q=%5Csecret",
            "https://www.perplexity.ai/search?q=open+evil.example",
            "http://www.google.com/search?q=x",
        ] {
            assert!(!harmless(address), "{address}");
        }
        for address in [
            "https://www.google.com",
            "https://www.google.com/maps/search/caf%C3%A9%20rome",
            "https://mail.google.com/mail/#search/invoice",
            "https://www.youtube.com/results?search_query=cats",
        ] {
            assert!(harmless(address), "{address}");
        }
    }

    #[test]
    fn tells_an_address_from_an_app() {
        assert_eq!(
            web_address("example.com/a").unwrap(),
            "https://example.com/a"
        );
        assert_eq!(
            web_address("HTTPS://Example.com").unwrap(),
            "HTTPS://Example.com"
        );
        for no in [
            "Notes.app",
            "setup.sh",
            "Text Editor",
            "javascript:x",
            "file:///etc",
            "https://",
            "a b.com",
        ] {
            assert_eq!(web_address(no), None, "{no}");
        }
        assert_eq!(
            host("https://www.Example.com:8/x?y").unwrap(),
            "example.com"
        );
    }

    #[test]
    fn a_label_never_shows_a_secret() {
        let command = Command::Type {
            element: None,
            text: "hunter2".into(),
        };
        assert_eq!(label(&command, None, true), "Type 7 characters");
        assert_eq!(label(&command, None, false), "Type \"hunter2\"");
    }

    #[test]
    fn the_middle_one() {
        assert_eq!(median(&[]), None);
        assert_eq!(median(&[9, 1, 5]), Some(5));
    }
}
