//! What a run needs to know before it starts.

use crate::event::Outcome;
use crate::guide::Guide;
use crate::pick::Picker;
use crate::pointed::Pointed;
use crate::saved::SavedStep;
use crate::teach::Taught;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use clipy_local_moments::ProviderConfig;
use serde::{Deserialize, Serialize};

/// How far a run may go. Enforced where an action is sent, not in a prompt.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    /// Says what it would do and sends nothing.
    Preview,
    /// Acts without moving the user's pointer or taking focus.
    #[default]
    Background,
    /// Uses the real mouse and keyboard.
    Drive,
    /// Points at where to click. Every acting command is refused.
    Guide,
}

impl Mode {
    /// May this mode change anything on the computer?
    pub fn acts(self) -> bool {
        matches!(self, Mode::Background | Mode::Drive)
    }

    pub fn id(self) -> &'static str {
        match self {
            Mode::Preview => "preview",
            Mode::Background => "background",
            Mode::Drive => "drive",
            Mode::Guide => "guide",
        }
    }
}

/// A window to work in, as the operating system names it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowRef {
    pub pid: i64,
    /// The window's own id (CGWindowID, HWND or XID). None: the app's main window.
    #[serde(default)]
    pub window_id: Option<u64>,
    #[serde(default)]
    pub app: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
}

/// Who decides the next step. Always the user's own: a command line tool they
/// are signed in to, a key, or a local model.
#[derive(Clone, Debug)]
pub enum PlannerConfig {
    /// The `claude` command line tool. `path` None: looked up on PATH and in
    /// the usual install folders.
    ClaudeCli {
        path: Option<PathBuf>,
        model: Option<String>,
    },
    /// The `codex` command line tool.
    CodexCli {
        path: Option<PathBuf>,
        model: Option<String>,
    },
    /// Any OpenAI-compatible endpoint, Ollama and LM Studio included. Build it
    /// with `ProviderConfig::from_preset`. `vision` sends the screenshot too.
    OpenAi {
        provider: ProviderConfig,
        vision: bool,
    },
    /// Anthropic's Messages API.
    Anthropic(AnthropicConfig),
    /// Fixed answers, one per turn. For tests and demos; needs no model.
    Scripted(Vec<String>),
    /// A believable made-up run with no driver and no model (`fake` feature).
    #[cfg(feature = "fake")]
    Fake,
}

/// Anthropic's Messages API with the user's own key.
#[derive(Clone)]
pub struct AnthropicConfig {
    pub api_key: String,
    pub model: String,
    /// None: `https://api.anthropic.com`.
    pub base_url: Option<String>,
}

impl std::fmt::Debug for AnthropicConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnthropicConfig")
            .field("api_key", &"<redacted>")
            .field("model", &self.model)
            .field("base_url", &self.base_url)
            .finish()
    }
}

/// Where the driver is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DriverConfig {
    /// A driver binary to use instead of the installed one. The
    /// `CLIPY_CUA_DRIVER` environment variable names one too.
    pub path: Option<PathBuf>,
    /// The folder drivers are installed under. None:
    /// `~/.config/clipy/computer/driver`.
    pub install_dir: Option<PathBuf>,
}

/// Where a run stops by itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Limits {
    pub max_actions: u32,
    pub max_duration: Duration,
    /// How long a confirmation waits. No answer means no.
    pub confirm_timeout: Duration,
    /// How long one answer from the model may take.
    pub plan_timeout: Duration,
    /// How long a step of a saved task waits for its window and its control.
    pub find_timeout: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_actions: 60,
            max_duration: Duration::from_secs(10 * 60),
            confirm_timeout: Duration::from_secs(60),
            plan_timeout: Duration::from_secs(120),
            find_timeout: Duration::from_secs(10),
        }
    }
}

#[derive(Clone, Debug)]
pub struct ActConfig {
    pub mode: Mode,
    pub planner: PlannerConfig,
    /// Goes on with the run when `planner` has reached its usage limit, and
    /// only then. None: the run ends there.
    pub backup: Option<Backup>,
    pub driver: DriverConfig,
    pub limits: Limits,
    /// Runs are written to `<runs_dir>/<runId>/`. See [`default_runs_dir`].
    pub runs_dir: PathBuf,
    /// Record the run as a video.
    pub record: bool,
    /// Keep typed text in `steps.jsonl`. Off: only its length. Text for a
    /// password field is never kept either way.
    pub keep_text: bool,
    /// The window the task is about. None: the frontmost one.
    pub focus: Option<WindowRef>,
    /// The `ffmpeg` that cuts the video down to the window. None: the one on
    /// this computer. Without one, a run in a window is not recorded.
    pub ffmpeg: Option<PathBuf>,
    /// Background: a web page that sleeps behind another window may be
    /// brought to the front, once it did not react. The person has to have
    /// allowed that. Off: the run says so and ends.
    pub may_come_forward: bool,
    /// Go ahead without a yes where that is safe enough: see
    /// `safety::goes_ahead`. Off: every action the gate asks about is asked.
    pub auto: bool,
    /// Mac: apps and pages are opened by the system itself, which takes no
    /// time, and a task that is only that needs no driver. With `auto`, on
    /// every system: the sound and the screen's brightness too. Off in tests.
    pub system_open: bool,
    /// The folder with the programs that turn the sound and the brightness,
    /// instead of the system's own: for tests, where nothing else may.
    pub programs: Option<PathBuf>,
    /// A small model on this computer for tasks that are one press.
    pub picker: Option<Picker>,
    /// The person is still speaking, and `task` is only its first part. The
    /// run does it, waits for more (`ActHandle::goes_on`, `instead`) and ends
    /// after `ActHandle::said_all`. Until then it asks nothing and does
    /// nothing it would have to ask about.
    pub talking: bool,
    /// What the person asked for just before, the oldest first, so that the
    /// task can go on from it: "make the second one red".
    pub before: Vec<Before>,
    /// What the person pointed at while they said the task.
    pub pointed: Vec<Pointed>,
    /// When the last word of the task was said. None: it was not spoken.
    /// Only for the run's timings.
    pub said_at: Option<Instant>,
    /// What the person taught (`teach`): what their words mean.
    pub taught: Vec<Taught>,
    /// The steps of a saved task, done instead of asking a model. Set by
    /// [`crate::repeat`].
    pub(crate) repeat: Option<Vec<SavedStep>>,
    /// Guide: the recording or tutorial whose steps it shows.
    pub guide: Option<Guide>,
}

/// The model for when the first one is used up. It is sent all of the task
/// that the first one was, so the person has to have agreed to that.
#[derive(Clone, Debug)]
pub struct Backup {
    pub planner: PlannerConfig,
    /// In place of `ActConfig::before`: what it may know of earlier tasks.
    pub before: Vec<Before>,
}

/// A run that is over, for the one that goes on from it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Before {
    /// The person's own words.
    pub task: String,
    /// None: it failed.
    pub outcome: Option<Outcome>,
    pub summary: String,
    /// The labels of its steps.
    pub steps: Vec<String>,
}

/// Can this computer do that?
pub(crate) fn system_open(config: &ActConfig) -> bool {
    config.system_open && cfg!(target_os = "macos")
}

impl ActConfig {
    pub fn new(mode: Mode, planner: PlannerConfig) -> Self {
        ActConfig {
            mode,
            planner,
            backup: None,
            driver: DriverConfig::default(),
            limits: Limits::default(),
            runs_dir: default_runs_dir(),
            record: true,
            keep_text: false,
            focus: None,
            ffmpeg: None,
            may_come_forward: false,
            auto: false,
            system_open: false,
            programs: None,
            picker: None,
            talking: false,
            before: Vec::new(),
            pointed: Vec::new(),
            said_at: None,
            taught: Vec::new(),
            repeat: None,
            guide: None,
        }
    }
}

/// A program by name. An app started from the desktop has a short PATH, so
/// the usual other places count too.
pub(crate) fn find_program(name: &str) -> Option<PathBuf> {
    let home = home_dir();
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    dirs.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    let own = [
        ".local/bin",
        ".claude/local",
        ".npm-global/bin",
        ".bun/bin",
        ".volta/bin",
        "AppData/Roaming/npm",
    ];
    dirs.extend(own.map(|d| home.join(d)));
    if let Ok(versions) = std::fs::read_dir(home.join(".nvm/versions/node")) {
        dirs.extend(versions.flatten().map(|v| v.path().join("bin")));
    }
    let names = if cfg!(windows) {
        vec![format!("{name}.exe"), format!("{name}.cmd")]
    } else {
        vec![name.to_string()]
    };
    dirs.iter()
        .filter(|d| d.is_absolute())
        .flat_map(|d| names.iter().map(move |n| d.join(n)))
        .find(|p| p.is_file())
}

/// The user's home folder.
pub(crate) fn home_dir() -> PathBuf {
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(var)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
}

/// `~/.config/clipy`, or the same under `XDG_CONFIG_HOME`.
pub(crate) fn clipy_dir() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.to_string_lossy().trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".config"))
        .join("clipy")
}

/// `~/.config/clipy/runs`, the same folder the command line tool uses.
pub fn default_runs_dir() -> PathBuf {
    clipy_dir().join("runs")
}
