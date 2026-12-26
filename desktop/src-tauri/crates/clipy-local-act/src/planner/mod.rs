//! Who decides the next commands: the user's own command line tool, an
//! endpoint with their key, or a model on their computer.
//!
//! A planner only writes text. What the text may do is decided by the parser,
//! the mode and the safety gate.

mod cli;
mod http;
pub(crate) mod prompt;
mod session;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio::task::JoinHandle;

use crate::config::PlannerConfig;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Role {
    Person,
    Model,
}

/// One message of the conversation. Pictures are PNG.
#[derive(Clone, Debug)]
pub(crate) struct Message {
    pub role: Role,
    pub text: String,
    pub images: Vec<Vec<u8>>,
}

/// Why there is no answer. For the person: it never holds a key, a
/// provider's own words or anything from the screen.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub(crate) struct PlanError(pub String);

/// What an answer that did not come says about the ones after it. A provider's
/// own words are only read to tell these apart, and never shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Short {
    /// The plan or the account is used up, until then where that was said.
    Limit(Option<SystemTime>),
    /// Too many questions at once, or it does not say. Worth another try.
    Busy,
}

/// Seconds since 1970, as all of them give a time.
fn at(seconds: &serde_json::Value) -> Option<SystemTime> {
    UNIX_EPOCH.checked_add(Duration::from_secs(seconds.as_u64()?))
}

/// The answer, while it arrives. Dropping it ends the request or the process
/// behind it.
pub(crate) struct Reply {
    rx: UnboundedReceiver<Result<String, PlanError>>,
    task: JoinHandle<()>,
    /// Does it arrive piece by piece? Otherwise it comes all at once.
    streams: bool,
    times: Arc<Mutex<Times>>,
}

/// How long after the question.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Times {
    /// It came all at once, although it could have come piece by piece.
    whole: bool,
    pub first: Option<Duration>,
    pub all: Option<Duration>,
    /// Beside the error: why there is none.
    short: Option<Short>,
}

impl Reply {
    fn spawn<F>(streams: bool, work: impl FnOnce(Sink) -> F) -> Reply
    where
        F: std::future::Future<Output = Result<(), PlanError>> + Send + 'static,
    {
        let (tx, rx) = unbounded_channel();
        let end = tx.clone();
        let times = Arc::<Mutex<Times>>::default();
        let asked = Instant::now();
        let work = work(Sink {
            tx,
            asked,
            times: Arc::clone(&times),
        });
        let done = Arc::clone(&times);
        let task = tokio::spawn(async move {
            let result = work.await;
            lock(&done).all = Some(asked.elapsed());
            if let Err(e) = result {
                let _ = end.send(Err(e));
            }
        });
        Reply {
            rx,
            task,
            streams,
            times,
        }
    }

    /// Known for sure once the first piece is here.
    pub fn streams(&self) -> bool {
        self.streams && !lock(&self.times).whole
    }

    pub fn times(&self) -> Times {
        *lock(&self.times)
    }

    /// After an error: whether it was about how much may be asked.
    pub fn short(&self) -> Option<Short> {
        lock(&self.times).short
    }

    /// The next piece. None: the answer is complete.
    pub async fn next(&mut self) -> Option<Result<String, PlanError>> {
        self.rx.recv().await
    }
}

impl Drop for Reply {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

pub(crate) struct Sink {
    tx: UnboundedSender<Result<String, PlanError>>,
    asked: Instant,
    times: Arc<Mutex<Times>>,
}

impl Sink {
    /// A whole answer, which is checked to its end before any of it runs.
    fn whole(&self, text: &str) {
        lock(&self.times).whole = true;
        self.text(text);
    }

    /// Said right before the error that ends the answer.
    fn short(&self, short: Option<Short>) {
        lock(&self.times).short = short;
    }

    fn text(&self, text: &str) {
        if !text.is_empty() {
            lock(&self.times).first.get_or_insert(self.asked.elapsed());
            let _ = self.tx.send(Ok(text.to_string()));
        }
    }
}

pub(crate) enum Planner {
    Scripted(VecDeque<String>),
    Http(http::Http),
    Cli(cli::Cli),
}

impl Planner {
    /// `system` holds the rules, the same for the whole run.
    pub fn new(config: &PlannerConfig, system: String) -> Result<Planner, PlanError> {
        Ok(match config {
            PlannerConfig::ClaudeCli { path, model } => {
                Planner::Cli(cli::Cli::claude(path.as_deref(), model.clone(), system)?)
            }
            PlannerConfig::CodexCli { path, model } => {
                Planner::Cli(cli::Cli::codex(path.as_deref(), model.clone(), system)?)
            }
            PlannerConfig::OpenAi { provider, vision } => {
                Planner::Http(http::Http::openai(provider, *vision, system)?)
            }
            PlannerConfig::Anthropic(config) => {
                Planner::Http(http::Http::anthropic(config, system)?)
            }
            PlannerConfig::Scripted(replies) => {
                Planner::Scripted(replies.iter().cloned().collect())
            }
            #[cfg(feature = "fake")]
            PlannerConfig::Fake => Planner::Scripted(VecDeque::new()),
        })
    }

    /// Does it look at pictures?
    pub fn sees(&self) -> bool {
        match self {
            Planner::Scripted(_) | Planner::Cli(_) => true,
            Planner::Http(http) => http.vision,
        }
    }

    /// Opens the connection or starts the process, so that the answer can
    /// begin as soon as the look is ready. Sends nothing about the task.
    pub fn warm(&mut self) {
        match self {
            Planner::Scripted(_) => {}
            Planner::Http(http) => http.warm(),
            Planner::Cli(cli) => cli.warm(),
        }
    }

    /// The same for the answer after this one: a process takes longer to
    /// start than a window to read.
    pub fn warm_next(&mut self) {
        if let Planner::Cli(cli) = self {
            cli.warm();
        }
    }

    pub fn ask(&mut self, messages: Vec<Message>) -> Reply {
        match self {
            Planner::Scripted(replies) => {
                let next = replies.pop_front();
                Reply::spawn(false, move |sink| async move {
                    let text = next.ok_or(PlanError("The script has no more lines.".into()))?;
                    sink.text(&text);
                    Ok(())
                })
            }
            Planner::Http(http) => http.ask(&messages),
            Planner::Cli(cli) => cli.ask(messages),
        }
    }
}
