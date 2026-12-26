//! Opening an app or a page, or turning the sound or the brightness, at once
//! and with nothing in between: no driver, no model, no video. These are the
//! tasks people give most, and the system does them in a few hundredths of a
//! second.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use tokio::sync::mpsc::UnboundedSender;

use crate::command::Command;
use crate::config::{home_dir, system_open, ActConfig, Mode};
use crate::control::Control;
use crate::desk::{pick_app, App};
use crate::event::{ActEvent, Outcome, StepStatus};
use crate::folder::{one_line, Confirmed, Folder, Step, Verdict};
use crate::run::web_address;
use crate::safety::{self, Action, ModeDecision, Risk};
use crate::sites::site;
use crate::system;

const OPEN_TIMEOUT: Duration = Duration::from_secs(10);

/// Asks the system to open an app's path or a web address. `front`: it comes
/// up before all others.
pub(crate) async fn open(what: &str, front: bool) -> bool {
    // Nothing else may reach the command: it takes options too.
    if !(what.starts_with('/') || what.starts_with("https://") || what.starts_with("http://")) {
        return false;
    }
    let mut command = tokio::process::Command::new("/usr/bin/open");
    if !front {
        command.arg("-g");
    }
    let status = command
        .arg(what)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .status();
    let status = tokio::time::timeout(OPEN_TIMEOUT, status).await;
    matches!(status, Ok(Ok(status)) if status.success())
}

/// The apps in the folders apps are in, one level of subfolders included.
fn installed() -> Vec<App> {
    let mut apps = Vec::new();
    let mut add = |path: &Path| {
        if let (Some(name), Some(path)) = (path.file_stem(), path.to_str()) {
            apps.push(App {
                name: name.to_string_lossy().into_owned(),
                launch_path: Some(path.into()),
                bundle_id: None,
            });
        }
    };
    let is_app = |path: &Path| path.extension().is_some_and(|e| e == "app");
    let list = |dir: &Path| {
        let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
        entries.map(|e| e.path()).collect::<Vec<_>>()
    };
    for dir in [
        Path::new("/Applications"),
        Path::new("/System/Applications"),
        &home_dir().join("Applications"),
    ] {
        for path in list(dir) {
            if is_app(&path) {
                add(&path);
            } else if path.is_dir() {
                list(&path)
                    .iter()
                    .filter(|p| is_app(p))
                    .for_each(|p| add(p));
            }
        }
    }
    add(Path::new("/System/Library/CoreServices/Finder.app"));
    apps
}

/// What is opened: its name for the person, and the places to try.
struct Thing {
    name: String,
    places: Vec<String>,
    app: bool,
}

fn thing(what: &str, installed: impl FnOnce() -> Vec<App>) -> Option<Thing> {
    let page = |url: String| {
        let name = reqwest::Url::parse(&url).ok()?.host_str()?.to_string();
        Some(Thing {
            name: name.trim_start_matches("www.").to_string(),
            places: vec![url],
            app: false,
        })
    };
    if let Some(url) = web_address(what) {
        return page(url);
    }
    match pick_app(&installed(), what) {
        Ok(apps) => Some(Thing {
            name: apps.first()?.name.clone(),
            places: apps.into_iter().filter_map(|a| a.launch_path).collect(),
            app: true,
        }),
        Err(_) => page(site(what)?.to_string()),
    }
}

/// Does the whole task when it is only opening one thing or turning a dial.
/// False: nothing happened and nothing was reported, so it is a run like any
/// other.
pub(crate) async fn run(
    task: &str,
    config: &ActConfig,
    control: &Control,
    tx: &UnboundedSender<ActEvent>,
) -> bool {
    if let Some(command) = system::command(task, in_front(config).as_deref()) {
        return system::on(config) && turn(command, task, config, control, tx).await;
    }
    let Some(thing) = only_opens(task, config) else {
        return false;
    };
    // Stopped: the run that follows says so, and opens nothing.
    if control.check().is_err() || control.or_stop(open_thing(&thing)).await != Ok(true) {
        return false;
    }
    let told = Told {
        action: "open",
        label: format!("Open {}", thing.name),
        target: Some(thing.name.clone()),
        app: thing.app,
        end: End::Done(format!("Opened {}.", thing.name)),
    };
    report(task, config, told, tx);
    true
}

/// The app in front and its window's title, when both are known.
fn in_front(config: &ActConfig) -> Option<String> {
    let front = config.focus.as_ref()?;
    let (app, title) = (front.app.as_ref()?, front.title.as_ref()?);
    Some(format!("{app} {title}"))
}

async fn turn(
    command: system::SystemCommand,
    task: &str,
    config: &ActConfig,
    control: &Control,
    tx: &UnboundedSender<ActEvent>,
) -> bool {
    let end = if config.mode == Mode::Preview {
        End::Planned
    } else {
        match control.or_stop(command.run(config)).await {
            Ok(Ok(said)) => End::Done(said),
            Ok(Err(why)) => End::Failed(why),
            Err(_) => return false,
        }
    };
    let told = Told {
        action: command.action(),
        label: command.label(),
        target: None,
        app: false,
        end,
    };
    report(task, config, told, tx);
    true
}

/// The app in a task that only opens one, opened without a word about it.
pub(crate) async fn open_app(words: &str, config: &ActConfig) -> bool {
    match only_opens(words, config).filter(|thing| thing.app) {
        Some(thing) => open_thing(&thing).await,
        None => false,
    }
}

/// What the task opens, when that is all it does and nothing has to be asked.
fn only_opens(task: &str, config: &ActConfig) -> Option<Thing> {
    if !system_open(config) || !config.mode.acts() {
        return None;
    }
    let commands = crate::instant::instant(task);
    let Some([Command::Open { what }]) = commands.as_deref() else {
        return None;
    };
    let thing = thing(what, installed)?;
    // The same gate as for everything else. What needs a yes is asked there.
    let action = Action::Open {
        what: if thing.app {
            what.clone()
        } else {
            thing.places[0].clone()
        },
    };
    let free = safety::classify(&action, None).risk == Risk::None
        && matches!(
            safety::enforce_mode(config.mode, &action),
            ModeDecision::Allow
        );
    free.then_some(thing)
}

async fn open_thing(thing: &Thing) -> bool {
    for place in &thing.places {
        if open(place, true).await {
            return true;
        }
    }
    false
}

/// The one step of such a run, and how it ended.
struct Told {
    action: &'static str,
    label: String,
    target: Option<String>,
    /// The target is an app.
    app: bool,
    end: End,
}

enum End {
    Done(String),
    /// Preview.
    Planned,
    Failed(String),
}

fn report(task: &str, config: &ActConfig, told: Told, tx: &UnboundedSender<ActEvent>) {
    let (status, verdict, how, words) = match told.end {
        // The system said it did it. An app it opened can still fail to come.
        End::Done(said) if told.action == "open" => {
            (StepStatus::Done, Verdict::Unverifiable, "done", said)
        }
        End::Done(said) => (StepStatus::Done, Verdict::Confirmed, "done", said),
        End::Planned => {
            let words = "Nothing was done. 1 steps planned.".into();
            (StepStatus::Planned, Verdict::Preview, "done", words)
        }
        End::Failed(why) => (StepStatus::Failed, Verdict::Failed, "failed", why),
    };
    let failed = status == StepStatus::Failed;
    let folder = Folder::create(&config.runs_dir, task, config.mode, &config.planner);
    let mut run_dir = config.runs_dir.clone();
    let mut run_id = String::new();
    if let Ok(mut folder) = folder {
        let step = Step {
            schema: 1,
            n: 1,
            t_ms: folder.elapsed_ms(),
            action: told.action.into(),
            target: told.target.clone(),
            text: None,
            text_length: None,
            ok: !failed,
            verdict,
            confirmed: Confirmed::NotNeeded,
            risk: None,
            note: Some(one_line(told.target.as_deref().unwrap_or(&told.label), 200)),
            timing: None,
        };
        folder.step(&step, told.target.as_deref().filter(|_| told.app));
        folder.finish(how, &words, None, None);
        run_dir.clone_from(&folder.dir);
        run_id = folder.id().to_string();
    }
    let started = ActEvent::Started {
        run_id,
        run_dir: run_dir.clone(),
        mode: config.mode,
        task: task.to_string(),
        target: None,
        recording: None,
    };
    let step = ActEvent::Step {
        n: 1,
        action: told.action.into(),
        label: told.label,
        bounds: None,
        status,
        note: failed.then(|| words.clone()),
    };
    let last = if failed {
        ActEvent::Failed {
            message: words,
            run_dir: Some(run_dir),
        }
    } else {
        ActEvent::Finished {
            outcome: Outcome::Done,
            summary: words,
            run_dir,
            video: None,
            recording: None,
            steps: 1,
            timings: None,
        }
    };
    for event in [started, step, last] {
        let _ = tx.send(event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apps(names: &[&str]) -> Vec<App> {
        let app = |name: &&str| App {
            name: name.to_string(),
            launch_path: Some(format!("/Applications/{name}.app")),
            bundle_id: None,
        };
        names.iter().map(app).collect()
    }

    #[test]
    fn an_app_comes_before_the_site_of_that_name() {
        let first =
            |what: &str, names: &[&str]| thing(what, || apps(names)).map(|t| t.places[0].clone());
        let none: &[&str] = &["Xcode", "Calculator"];
        assert_eq!(
            first("Slack", &["Slack"]).as_deref(),
            Some("/Applications/Slack.app")
        );
        assert_eq!(
            first("Slack", none).as_deref(),
            Some("https://app.slack.com/client")
        );
        assert_eq!(first("X", none).as_deref(), Some("https://x.com/"));
        assert_eq!(first("Twitter", none).as_deref(), Some("https://x.com/"));
        assert_eq!(
            first("example.com", none).as_deref(),
            Some("https://example.com")
        );
        assert_eq!(
            first("chrome", &["Google Chrome", "Chrome Remote Desktop"]).as_deref(),
            Some("/Applications/Google Chrome.app")
        );
        assert_eq!(first("gallery del", none), None);
    }

    #[tokio::test]
    async fn only_a_path_or_a_web_address_reaches_the_system() {
        for what in [
            "-a",
            "--args",
            "Calculator",
            "file:///etc/passwd",
            "javascript:1",
            "",
        ] {
            assert!(!open(what, true).await, "{what}");
        }
    }
}
