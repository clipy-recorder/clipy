//! A made-up run for building a user interface: no driver, no model, no
//! input. The events have the shape and order of a real run.

use std::path::PathBuf;
use std::time::Duration;

use tokio::sync::mpsc::UnboundedSender;

use crate::config::{ActConfig, Mode, WindowRef};
use crate::control::{Control, Stopped};
use crate::event::{ActEvent, Bounds, Outcome, PauseReason, RecordingScope, Shape, StepStatus};

struct Fake {
    tx: UnboundedSender<ActEvent>,
    control: Control,
    run_dir: PathBuf,
    mode: Mode,
    confirm_ms: u64,
    steps: u32,
}

const NAME: Bounds = Bounds {
    x: 420.0,
    y: 300.0,
    w: 260.0,
    h: 28.0,
};
const SEND: Bounds = Bounds {
    x: 640.0,
    y: 520.0,
    w: 88.0,
    h: 32.0,
};

pub(crate) async fn run(
    task: String,
    config: ActConfig,
    control: Control,
    tx: UnboundedSender<ActEvent>,
) {
    let run_dir = config.runs_dir.join("fake-run");
    let recording = config.record.then_some(RecordingScope::Window);
    let _ = tx.send(ActEvent::Started {
        run_id: "fake-run".into(),
        run_dir: run_dir.clone(),
        mode: config.mode,
        task,
        target: Some(config.focus.clone().unwrap_or(WindowRef {
            pid: 4242,
            window_id: Some(7),
            app: Some("Contacts".into()),
            title: Some("New contact".into()),
        })),
        recording,
    });
    let mut fake = Fake {
        tx,
        control,
        run_dir,
        mode: config.mode,
        confirm_ms: config.limits.confirm_timeout.as_millis() as u64,
        steps: 0,
    };
    let result = if config.mode == Mode::Guide {
        fake.guide().await
    } else {
        fake.act().await
    };
    let (outcome, summary) = match result {
        Ok(summary) => (Outcome::Done, summary),
        Err(Stopped) => (Outcome::Stopped, "Stopped.".to_string()),
    };
    let _ = fake.tx.send(ActEvent::Finished {
        outcome,
        summary,
        run_dir: fake.run_dir.clone(),
        video: recording.map(|_| fake.run_dir.join("recording.mp4")),
        recording,
        steps: fake.steps,
        timings: None,
    });
}

impl Fake {
    fn send(&self, event: ActEvent) {
        let _ = self.tx.send(event);
    }

    fn step(&self, action: &str, label: &str, bounds: Bounds, status: StepStatus) {
        self.send(ActEvent::Step {
            n: self.steps,
            action: action.into(),
            label: label.into(),
            bounds: Some(bounds),
            status,
            note: None,
        });
    }

    async fn wait(&self, ms: u64) -> Result<(), Stopped> {
        self.control.sleep(Duration::from_millis(ms)).await?;
        if self.control.is_paused() {
            self.send(ActEvent::Paused {
                reason: PauseReason::Asked,
            });
            self.control.unpaused().await?;
            self.send(ActEvent::Resumed);
        }
        Ok(())
    }

    async fn think(&self) -> Result<(), Stopped> {
        self.send(ActEvent::Thinking);
        self.wait(900).await
    }

    async fn one(&mut self, action: &str, label: &str, bounds: Bounds) -> Result<(), Stopped> {
        self.steps += 1;
        if self.mode == Mode::Preview {
            self.step(action, label, bounds, StepStatus::Planned);
            return self.wait(400).await;
        }
        self.step(action, label, bounds, StepStatus::Running);
        self.wait(500).await?;
        self.step(action, label, bounds, StepStatus::Done);
        self.wait(200).await
    }

    async fn act(&mut self) -> Result<String, Stopped> {
        self.think().await?;
        self.send(ActEvent::Say {
            text: "Filling in the form.".into(),
        });
        self.one("press", "Press \"Name\"", NAME).await?;
        self.one("type", "Type 12 characters into \"Name\"", NAME)
            .await?;
        self.think().await?;
        if self.mode == Mode::Preview {
            self.one("press", "Press \"Send\"", SEND).await?;
            return Ok("It would fill in the name and press Send.".into());
        }
        self.steps += 1;
        let id = format!("fake-confirm-{}", self.steps);
        let answer = self.control.question(&id);
        self.send(ActEvent::Confirm {
            id: id.clone(),
            kind: "send".into(),
            why: "This sends something to other people.".into(),
            label: "Press \"Send\"".into(),
            bounds: Some(SEND),
            expires_in_ms: self.confirm_ms,
        });
        let allowed = self
            .control
            .or_stop(tokio::time::timeout(
                Duration::from_millis(self.confirm_ms),
                answer,
            ))
            .await;
        self.control.close_question(&id);
        let allowed = matches!(allowed?, Ok(Ok(true)));
        self.send(ActEvent::ConfirmClosed { id, allowed });
        if !allowed {
            self.step("press", "Press \"Send\"", SEND, StepStatus::Declined);
            return Ok("Filled in the form. It was not sent.".into());
        }
        self.step("press", "Press \"Send\"", SEND, StepStatus::Running);
        self.wait(600).await?;
        self.step("press", "Press \"Send\"", SEND, StepStatus::Done);
        self.think().await?;
        Ok("Filled in the form and sent it.".into())
    }

    async fn guide(&mut self) -> Result<String, Stopped> {
        for (bounds, label) in [(NAME, "Type the name here"), (SEND, "Then press Send")] {
            self.think().await?;
            self.steps += 1;
            self.send(ActEvent::Say { text: label.into() });
            let (x, y) = bounds.center();
            self.send(ActEvent::Overlay {
                shape: Shape::Point {
                    x,
                    y,
                    bounds: Some(bounds),
                    label: Some(label.into()),
                },
            });
            self.send(ActEvent::Overlay {
                shape: Shape::Highlight {
                    x: bounds.x,
                    y: bounds.y,
                    w: bounds.w,
                    h: bounds.h,
                    label: None,
                },
            });
            self.step("point", label, bounds, StepStatus::Waiting);
            let _ = self
                .control
                .or_stop(tokio::time::timeout(
                    Duration::from_secs(3),
                    self.control.nudged(),
                ))
                .await?;
            self.step("point", label, bounds, StepStatus::Done);
            self.send(ActEvent::Overlay {
                shape: Shape::Clear,
            });
        }
        Ok("That is all of it.".into())
    }
}
