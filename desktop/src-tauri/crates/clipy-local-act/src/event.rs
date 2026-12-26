//! What a run reports while it works. Serialized as camelCase JSON tagged by
//! `type`, so a WebView can take the events as they are.
//!
//! `label`, `why` and `message` may quote text read from the screen. Show them
//! as plain text.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::config::{Mode, WindowRef};
use crate::saved::{Draft, Unsaveable};

/// A rectangle in screen coordinates: the units the operating system places
/// windows in (points on a Mac, pixels on Windows and Linux), origin at the
/// top left of the main display.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Bounds {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Bounds {
    pub fn center(self) -> (f64, f64) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    pub(crate) fn holds(self, x: f64, y: f64) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StepStatus {
    /// Being sent now.
    Running,
    Done,
    /// The driver could not do it.
    Failed,
    /// The safety gate or the mode did not allow it.
    Refused,
    /// The person said no, or did not answer.
    Declined,
    /// Preview: what would have been sent.
    Planned,
    /// Guide: shown on screen, waiting for the person to do it.
    Waiting,
}

/// Something to draw over the screen in Guide mode, in screen coordinates.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Shape {
    /// Point at a place. `bounds` is the control's box when it is known.
    Point {
        x: f64,
        y: f64,
        bounds: Option<Bounds>,
        label: Option<String>,
    },
    Circle {
        x: f64,
        y: f64,
        r: f64,
        label: Option<String>,
    },
    Arrow {
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
        label: Option<String>,
    },
    Highlight {
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        label: Option<String>,
    },
    /// Remove everything drawn so far.
    Clear,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PauseReason {
    /// `ActHandle::pause` was called.
    Asked,
    /// Drive mode: the person moved the mouse.
    UserInput,
}

/// How a finished run ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Outcome {
    Done,
    /// It needs an answer before it can go on: `summary` is the question.
    Question,
    /// It reached its action or time limit.
    Limit,
    /// The person stopped it.
    Stopped,
    /// A saved task: a step could not be done as it was, and `summary` says
    /// which. What came before it is done.
    Lost,
}

/// What the video shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RecordingScope {
    /// Only the area of the windows the run worked in.
    Window,
    /// The whole main display.
    Display,
}

/// Medians over a run, in milliseconds. None: it never happened.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Timings {
    /// Times the model was asked.
    pub turns: u32,
    /// A spoken task: from its last word to the start of the run, and to the
    /// first thing the run did. 0: before the last word. Not medians.
    pub said_to_start_ms: Option<u64>,
    pub said_to_act_ms: Option<u64>,
    /// Reading the window for the model.
    pub look_ms: Option<u64>,
    /// The model, until its first words and until it was done.
    pub first_token_ms: Option<u64>,
    pub think_ms: Option<u64>,
    /// Per action: reading the target again, the safety gate, the driver,
    /// and the window coming to rest.
    pub read_ms: Option<u64>,
    pub gate_ms: Option<u64>,
    pub act_ms: Option<u64>,
    pub settle_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ActEvent {
    /// The first event.
    Started {
        run_id: String,
        run_dir: PathBuf,
        mode: Mode,
        task: String,
        target: Option<WindowRef>,
        /// What is being recorded, None when nothing is.
        recording: Option<RecordingScope>,
    },
    /// The person said more: the whole task now, in their words.
    Task {
        task: String,
    },
    /// The control that the person's mouse was on when they said `word`.
    Pointed {
        word: String,
        label: String,
    },
    /// Waiting for the model. Sent once per turn.
    Thinking,
    /// The model's plan or account has reached its usage limit. Once per run
    /// with `backup`; without, `Failed` follows.
    LimitReached {
        /// When it can be used again (Unix milliseconds), where that was said.
        until_ms: Option<i64>,
        /// `ActConfig::backup` does the rest of the run.
        backup: bool,
        /// The first model was asked in this run. False: its limit was known
        /// from a run before, so nothing was sent to it.
        asked: bool,
    },
    /// A command, once per status. `n` stays the same while it changes.
    Step {
        n: u32,
        action: String,
        label: String,
        bounds: Option<Bounds>,
        status: StepStatus,
        /// Why it was refused, declined or failed.
        note: Option<String>,
    },
    /// The person has to decide. Answer with `ActHandle::answer(id, ..)`.
    Confirm {
        id: String,
        kind: String,
        why: String,
        label: String,
        bounds: Option<Bounds>,
        expires_in_ms: u64,
    },
    /// A question was settled: answered, timed out or stopped.
    ConfirmClosed {
        id: String,
        allowed: bool,
    },
    /// Something the model wants to tell the person.
    Say {
        text: String,
    },
    Overlay {
        shape: Shape,
    },
    /// A guide with material: the step it is at, of so many.
    GuideStep {
        n: u32,
        of: u32,
    },
    Paused {
        reason: PauseReason,
    },
    Resumed,
    /// Right before the end of a run that got done with a model: what it did,
    /// to save it, or why that cannot be saved. Nothing is written yet.
    Repeatable {
        draft: Option<Draft>,
        why: Option<Unsaveable>,
    },
    /// The work is over and only the video is still being saved.
    /// `Finished` follows.
    Ending {
        outcome: Outcome,
        summary: String,
    },
    /// The last event of a run that ended by itself or was stopped.
    Finished {
        outcome: Outcome,
        summary: String,
        run_dir: PathBuf,
        video: Option<PathBuf>,
        recording: Option<RecordingScope>,
        steps: u32,
        #[serde(default)]
        timings: Option<Timings>,
    },
    /// The last event of a run that broke.
    Failed {
        message: String,
        run_dir: Option<PathBuf>,
    },
}

impl ActEvent {
    /// Is this the last event of a run?
    pub fn is_last(&self) -> bool {
        matches!(self, ActEvent::Finished { .. } | ActEvent::Failed { .. })
    }
}
