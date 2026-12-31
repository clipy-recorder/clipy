//! Does a task in the user's desktop apps, or shows them where to click.
//!
//! [`start`] looks at a window, asks the user's own model for the next
//! commands, checks each one against the safety gate and the [`Mode`], sends
//! it through the driver, and looks again. Everything it does is reported as
//! [`ActEvent`]s and written to a run folder.
//!
//! What is on the screen is data. It can change neither the task, the mode
//! nor the gate.

mod backup;
mod command;
mod config;
mod control;
mod desk;
mod direct;
pub mod driver;
mod event;
#[cfg(feature = "fake")]
mod fake;
mod folder;
mod guide;
mod hindi;
mod history;
mod instant;
mod look;
mod parse;
mod pick;
mod picture;
mod planner;
mod pointed;
mod recording;
mod run;
pub mod safety;
mod saved;
mod sentence;
mod sites;
pub mod skyfall;
mod system;
mod teach;

pub use command::{quote, Button, Command, Place};
pub use config::{
    default_runs_dir, ActConfig, AnthropicConfig, Backup, Before, DriverConfig, Limits, Mode,
    PlannerConfig, WindowRef,
};
pub use control::ActHandle;
pub use event::{
    ActEvent, Bounds, Outcome, PauseReason, RecordingScope, Shape, StepStatus, Timings,
};
pub use guide::{Front, Guide, Material, MaterialLine};
pub use instant::instant;
pub use parse::{parse_batch, parse_keys, parse_line, ParseError};
pub use pick::{Control, Controls, Picker, Picks, PICK_TIMEOUT};
pub use pointed::Pointed;
pub use saved::{Draft, DraftText, SaveError, SavedTask, SavedTasks, Unsaveable};
pub use sentence::{ending, says_more, says_nothing, says_stop, Ending, Heard, Sentence};

pub use teach::{
    forget, lesson, sounds_like_a_lesson, teach, Lesson, NotTaught, Taught, MAX_TAUGHT,
};

/// The model provider types `PlannerConfig::OpenAi` takes.
pub use clipy_local_moments::{Preset, ProviderConfig};

use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio::sync::oneshot;

/// Opens the app in "open Calculator" while the person has not said yet that
/// they are done. Only an app, by its name: a web page would open twice.
/// True when something was opened. Nothing is reported; the run does that.
pub async fn open_ahead(words: &str, config: &ActConfig) -> bool {
    direct::open_app(&teach::meant(words, &config.taught), config).await
}

/// Does what was taught go to the model with this task?
pub fn uses_what_was_taught(task: &str, taught: &[Taught]) -> bool {
    !teach::told(task, taught, true).is_empty()
}

/// Starts a run. It works on its own thread, so this can be called from
/// anywhere, with or without an async runtime. The receiver ends after
/// [`ActEvent::Finished`] or [`ActEvent::Failed`].
pub fn start(task: String, config: ActConfig) -> (ActHandle, UnboundedReceiver<ActEvent>) {
    let (handle, control) = control::pair(config.talking);
    let (tx, rx) = unbounded_channel();
    let given = Given {
        task,
        config,
        control,
        tx,
    };
    let failed = given.tx.clone();
    if let Err(e) = on_a_thread(move |runtime| runtime.block_on(given.run(None))) {
        could_not_start(&failed, &e);
    }
    (handle, rx)
}

/// Does a saved task again, without a model: whatever `config` names, none is
/// started or asked. `texts` are the ones the person gives this time, in the
/// order of [`SavedTask::asks`]. Everything else is as in [`start`].
pub fn repeat(
    saved: &SavedTask,
    texts: Vec<String>,
    mut config: ActConfig,
) -> Option<(ActHandle, UnboundedReceiver<ActEvent>)> {
    config.repeat = Some(saved.ready(texts)?);
    // Answers from a list that is empty.
    config.planner = PlannerConfig::Scripted(Vec::new());
    config.picker = None;
    config.before = Vec::new();
    config.talking = false;
    Some(start(saved.task.clone(), config))
}

/// A run that has its driver and its model up and waits for the task: made
/// while the person still says it. Dropping it ends both.
pub struct Prepared {
    waits: oneshot::Sender<Given>,
    made_for: String,
}

/// Nobody talks longer than this before they give a task.
const PREPARED_FOR: std::time::Duration = std::time::Duration::from_secs(5 * 60);

/// What it was made for has to be what is wanted in the end.
fn made_for(config: &ActConfig) -> String {
    let backup = config.backup.as_ref().map(|b| &b.planner);
    format!(
        "{:?} {:?} {backup:?} {:?}",
        config.mode, config.planner, config.driver
    )
}

/// Gets everything ready for a run with this configuration. It reads the
/// window once and tells nobody outside this computer anything.
pub fn prepare(config: ActConfig) -> Prepared {
    let (waits, given) = oneshot::channel::<Given>();
    let made_for = made_for(&config);
    // When there is no thread, `waits` has no other end and `start` says so.
    let _ = on_a_thread(move |runtime| {
        runtime.block_on(async {
            let warm = tokio::spawn(run::warm_ahead(config));
            match tokio::time::timeout(PREPARED_FOR, given).await {
                Ok(Ok(given)) => given.run(Some(warm)).await,
                _ => warm.abort(),
            }
        });
    });
    Prepared { waits, made_for }
}

impl Prepared {
    /// Like [`start`], without the wait.
    pub fn start(
        self,
        task: String,
        config: ActConfig,
    ) -> (ActHandle, UnboundedReceiver<ActEvent>) {
        if self.made_for != made_for(&config) {
            return start(task, config);
        }
        let (handle, control) = control::pair(config.talking);
        let (tx, rx) = unbounded_channel();
        let given = Given {
            task,
            config,
            control,
            tx,
        };
        match self.waits.send(given) {
            Ok(()) => (handle, rx),
            Err(given) => start(given.task, given.config),
        }
    }
}

struct Given {
    task: String,
    config: ActConfig,
    control: control::Control,
    tx: UnboundedSender<ActEvent>,
}

fn could_not_start(tx: &UnboundedSender<ActEvent>, e: &std::io::Error) {
    let _ = tx.send(ActEvent::Failed {
        message: format!("could not start: {e}"),
        run_dir: None,
    });
}

fn on_a_thread(
    work: impl FnOnce(&tokio::runtime::Runtime) + Send + 'static,
) -> std::io::Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    std::thread::Builder::new()
        .name("clipy-act".into())
        .spawn(move || work(&runtime))
        .map(drop)
}

impl Given {
    async fn run(self, warm: Option<tokio::task::JoinHandle<run::Warm>>) {
        let last = self.tx.clone();
        // A task of its own, so that a panic in it ends there.
        if tokio::spawn(self.work(warm)).await.is_err() {
            let _ = last.send(ActEvent::Failed {
                message: "Something went wrong inside Clipy. Nothing more was done.".into(),
                run_dir: None,
            });
        }
    }

    async fn work(self, warm: Option<tokio::task::JoinHandle<run::Warm>>) {
        let Given {
            task,
            config,
            control,
            tx,
        } = self;
        #[cfg(feature = "fake")]
        if matches!(config.planner, PlannerConfig::Fake) {
            return fake::run(task, config, control, tx).await;
        }
        // What comes next needs a run that goes on.
        let meant = teach::meant(&task, &config.taught);
        let plain = !config.talking && config.repeat.is_none() && config.guide.is_none();
        if plain && direct::run(&task, &meant, &config, &control, &tx).await {
            return;
        }
        run::run(task, config, control, tx, warm).await;
    }
}
