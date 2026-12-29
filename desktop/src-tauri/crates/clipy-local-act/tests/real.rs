//! The real driver on real apps, on a private X display (Linux).
//!
//! Needs the driver (installed, or `CLIPY_CUA_DRIVER`), `xvfb-run`,
//! `dbus-run-session`, `openbox`, `xdotool`, `gnome-calculator` and
//! `mousepad`. Without
//! them the tests say so on the terminal and pass; with
//! `CLIPY_ACT_REQUIRE_REAL=1` they fail instead.
//!
//! The "model" is an endpoint in this file that reads the prompt like a model
//! does and answers with prepared lines, so times never include a model.
#![cfg(target_os = "linux")]

mod common;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use clipy_local_act::{
    driver, repeat, start, ActConfig, ActEvent, DriverConfig, Mode, Outcome, SavedTasks, Shape,
    StepStatus, WindowRef,
};
use common::{collect, endpoint, openai, steps};
use serde_json::Value;

const INSIDE: &str = "CLIPY_ACT_TEST_INSIDE";

/// Runs this test again on a display of its own. True inside it.
fn on_a_display(name: &str) -> bool {
    if std::env::var(INSIDE).as_deref() == Ok(name) {
        return true;
    }
    let mut missing: Vec<String> = Vec::new();
    for program in [
        "xvfb-run",
        "dbus-run-session",
        "openbox",
        "xdotool",
        "gnome-calculator",
        "mousepad",
    ] {
        let path = std::env::var_os("PATH").unwrap_or_default();
        if !std::env::split_paths(&path).any(|d| d.join(program).is_file()) {
            missing.push(program.into());
        }
    }
    if !driver::status(&DriverConfig::default()).ready {
        missing.push("the computer-use driver (set CLIPY_CUA_DRIVER to its path)".into());
    }
    if !missing.is_empty() {
        let text = format!("\n*** SKIPPED {name}: needs {}\n", missing.join(", "));
        assert!(
            std::env::var_os("CLIPY_ACT_REQUIRE_REAL").is_none(),
            "{text}"
        );
        // Straight to the terminal: the harness hides what a passing test prints.
        let _ = std::io::stderr().write_all(text.as_bytes());
        return false;
    }
    // One at a time: side by side they slow each other's apps down.
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let status = Command::new("xvfb-run")
        .args([
            "-a",
            "-s",
            "-screen 0 1280x800x24",
            "dbus-run-session",
            "--",
        ])
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env(INSIDE, name)
        .status()
        .unwrap();
    assert!(status.success(), "{name} failed on its display");
    false
}

/// A program started here, and ended with the test.
struct App(Child);

impl App {
    fn start(program: &str, args: &[&str], home: &Path) -> App {
        let mut command = Command::new(program);
        for (name, dir) in [
            ("XDG_CONFIG_HOME", "config"),
            ("XDG_DATA_HOME", "data"),
            ("XDG_CACHE_HOME", "cache"),
            ("XDG_STATE_HOME", "state"),
        ] {
            command.env(name, home.join(dir));
        }
        command
            .args(args)
            .env("GSETTINGS_BACKEND", "memory")
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        App(command.spawn().unwrap())
    }

    fn window(&self) -> Option<WindowRef> {
        Some(WindowRef {
            pid: i64::from(self.0.id()),
            window_id: None,
            app: None,
            title: None,
        })
    }
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// `{role name}` in a line, as in `{button 7}`, becomes the number of the control called 7, from the newest
/// place in the prompt that names it.
fn fill(line: &str, request: &Value) -> String {
    let mut out = line.to_string();
    while let Some((before, rest)) = out.clone().split_once('{') {
        let (what, after) = rest.split_once('}').unwrap();
        let (role, name) = what.split_once(' ').unwrap_or((what, ""));
        let prompt = said(request);
        let row = prompt.lines().rev().find(|l| {
            let l = l.trim_start_matches("new: ").trim_start_matches("now: ");
            l.starts_with('#')
                && l.split_once(' ').is_some_and(|(_, r)| {
                    r.starts_with(role) && (name.is_empty() || r.contains(&format!("\"{name}\"")))
                })
        });
        let row = row.unwrap_or_else(|| panic!("no {what} in\n{prompt}"));
        let number: String = row
            .chars()
            .skip_while(|c| *c != '#')
            .skip(1)
            .take_while(char::is_ascii_digit)
            .collect();
        out = format!("{before}#{number}{after}");
    }
    out
}

/// Every word of the conversation.
fn said(request: &Value) -> String {
    let mut out = String::new();
    for message in request["messages"].as_array().unwrap() {
        match &message["content"] {
            Value::String(s) => out += s,
            Value::Array(parts) => {
                for part in parts {
                    out += part["text"].as_str().unwrap_or("");
                }
            }
            _ => {}
        }
        out.push('\n');
    }
    out
}

type Prompts = Arc<Mutex<Vec<Value>>>;

fn planner(replies: &'static [&'static str]) -> (String, Prompts) {
    let prompts = Prompts::default();
    let seen = Arc::clone(&prompts);
    let mut replies = replies.iter();
    let url = endpoint(move |request| {
        seen.lock().unwrap().push(request.clone());
        let reply = replies.next().copied().unwrap_or("ask \"no more replies\"");
        reply
            .lines()
            .map(|l| (0, fill(l, request) + "\n"))
            .collect()
    });
    (url, prompts)
}

fn config(mode: Mode, url: &str, dir: &Path) -> ActConfig {
    let mut config = ActConfig::new(mode, openai(url));
    config.runs_dir = dir.join("runs");
    config.driver.install_dir = Some(dir.join("computer/driver"));
    config.driver.path = driver::status(&DriverConfig::default()).path;
    config
}

fn show_times(name: &str, seen: &[ActEvent]) {
    if let Some(ActEvent::Finished {
        timings: Some(t),
        steps,
        ..
    }) = seen.last()
    {
        println!("{name}: {steps} steps, medians without model time {t:?}");
    }
}

fn probe(video: &Path) -> String {
    let out = Command::new("ffprobe")
        .args(["-v", "error", "-show_entries"])
        .args(["stream=width,height,duration,nb_frames", "-of", "csv=p=0"])
        .arg(video)
        .output();
    out.map_or("no ffprobe".into(), |o| {
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn calculates() {
    if !on_a_display("calculates") {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let app = App::start("gnome-calculator", &[], dir.path());
    tokio::time::sleep(Duration::from_secs(3)).await;
    let (url, prompts) = planner(&[
        "press {button 7}\npress {button 7}\npress {button ×}\npress {button 6}\npress {button =}",
        "done \"77 times 6 is 462.\"",
    ]);
    let mut config = config(Mode::Background, &url, dir.path());
    config.focus = app.window();
    let begun = Instant::now();
    let (handle, mut events) = start("What is 77 times 6?".into(), config);
    let seen = collect(&handle, &mut events, None).await;
    println!("whole run {:?}\n{:#?}", begun.elapsed(), steps(&seen));
    show_times("calculator", &seen);
    let Some(ActEvent::Finished {
        outcome: Outcome::Done,
        run_dir,
        video,
        recording,
        ..
    }) = seen.last()
    else {
        panic!("{:?}", seen.last())
    };
    println!(
        "{}",
        std::fs::read_to_string(run_dir.join("steps.jsonl")).unwrap()
    );
    println!(
        "{}",
        std::fs::read_to_string(run_dir.join("run.json")).unwrap()
    );
    println!(
        "video {recording:?} {video:?} {:?}",
        video.as_deref().map(probe)
    );
    let last = prompts.lock().unwrap().last().unwrap().clone();
    assert!(said(&last).contains("462"), "{}", said(&last));
    assert!(video.is_some());
}

/// Two parts of one sentence and a correction, each said after the one before
/// was done.
#[tokio::test(flavor = "multi_thread")]
async fn does_a_sentence_in_parts() {
    if !on_a_display("does_a_sentence_in_parts") {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let app = App::start("gnome-calculator", &[], dir.path());
    tokio::time::sleep(Duration::from_secs(3)).await;
    // Nobody can see that a press of a button worked, so the model looks.
    let (url, prompts) = planner(&[
        "done \"Seven.\"",
        "press {button 9}",
        "done \"Nine it is.\"",
    ]);
    let mut config = config(Mode::Background, &url, dir.path());
    config.focus = app.window();
    config.talking = true;
    let (handle, mut events) = start("Press the button 7".into(), config);
    let mut seen = Vec::new();
    let mut presses = 0;
    while let Some(event) = events.recv().await {
        if matches!(
            &event,
            ActEvent::Step {
                status: StepStatus::Done,
                ..
            }
        ) {
            presses += 1;
            match presses {
                1 => assert!(handle.goes_on("press the button 8")),
                2 => {
                    assert!(handle.instead("no, a nine"));
                    handle.said_all();
                }
                _ => {}
            }
        }
        seen.push(event);
    }
    assert_eq!(steps(&seen), ["press done", "press done", "press done"]);
    let last = prompts.lock().unwrap().last().unwrap().clone();
    assert!(said(&last).contains("789"), "{}", said(&last));
}

/// The same sum again from the saved steps, with nobody to ask.
#[tokio::test(flavor = "multi_thread")]
async fn repeats_a_saved_task() {
    if !on_a_display("repeats_a_saved_task") {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let app = App::start("gnome-calculator", &[], dir.path());
    tokio::time::sleep(Duration::from_secs(3)).await;
    let (url, prompts) = planner(&[
        "press {button 7}\npress {button ×}\npress {button 6}\npress {button =}",
        "done \"42\"",
    ]);
    let mut c = config(Mode::Background, &url, dir.path());
    c.focus = app.window();
    let (handle, mut events) = start("What is 7 times 6?".into(), c);
    let seen = collect(&handle, &mut events, None).await;
    let draft = seen.iter().find_map(|e| match e {
        ActEvent::Repeatable { draft, .. } => draft.clone(),
        _ => None,
    });
    let tasks = SavedTasks::new(dir.path().join("tasks"));
    let task = tasks.save(&draft.unwrap(), "The sum", vec![]).unwrap();
    let asked = prompts.lock().unwrap().len();

    // Which window it is, it finds out by itself.
    let config = config(Mode::Background, &url, dir.path());
    let (handle, mut events) = repeat(&task, vec![], config).unwrap();
    let seen = collect(&handle, &mut events, None).await;
    println!("{:#?}", steps(&seen));
    show_times("repeated", &seen);
    assert_eq!(steps(&seen), ["press done"; 4]);
    assert!(matches!(
        seen.last(),
        Some(ActEvent::Finished {
            outcome: Outcome::Done,
            ..
        })
    ));
    assert_eq!(prompts.lock().unwrap().len(), asked);
}

#[tokio::test(flavor = "multi_thread")]
async fn writes_and_answers_a_dialog() {
    if !on_a_display("writes_and_answers_a_dialog") {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let _wm = App::start("openbox", &[], dir.path());
    let file = dir.path().join("note.txt");
    std::fs::write(&file, "first line\n").unwrap();
    let app = App::start("mousepad", &[file.to_str().unwrap()], dir.path());
    tokio::time::sleep(Duration::from_secs(3)).await;

    // In the background: words go in, a shortcut does not work and says so.
    let (url, prompts) = planner(&[
        "type {text} \"hello from the engine \"\nkey ctrl+s",
        "done \"ok\"",
    ]);
    let mut c = config(Mode::Background, &url, dir.path());
    c.focus = app.window();
    let (handle, mut events) = start("Write hello".into(), c);
    let seen = collect(&handle, &mut events, Some(true)).await;
    println!("{:#?}", steps(&seen));
    show_times("mousepad background", &seen);
    assert_eq!(steps(&seen)[0], "type done");
    let last = prompts.lock().unwrap().last().unwrap().clone();
    assert!(said(&last).contains("hello from the engine"));

    // With the real keyboard: save, change it, close, and take it back.
    let (url, _) = planner(&[
        "type {text} \"more \"\nkey ctrl+s",
        "type {text} \"unsaved \"\nkey ctrl+w",
        "press {push Cancel}",
        "done \"ok\"",
    ]);
    let mut c = config(Mode::Drive, &url, dir.path());
    c.focus = app.window();
    let (handle, mut events) = start("Save the note and close it".into(), c);
    let seen = collect(&handle, &mut events, Some(true)).await;
    println!("{:#?}", steps(&seen));
    show_times("mousepad drive", &seen);
    let saved = std::fs::read_to_string(&file).unwrap();
    println!("{saved:?}");
    assert!(saved.contains("hello from the engine") && saved.contains("more"));
    assert!(!saved.contains("unsaved"));
    assert!(matches!(
        seen.last(),
        Some(ActEvent::Finished {
            outcome: Outcome::Done,
            ..
        })
    ));
}

/// The run ends as soon as the last key is sent, and the driver with it.
#[tokio::test(flavor = "multi_thread")]
async fn the_last_key_arrives_although_nobody_waits_for_it() {
    if !on_a_display("the_last_key_arrives_although_nobody_waits_for_it") {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let _wm = App::start("openbox", &[], dir.path());
    let file = dir.path().join("note.txt");
    std::fs::write(&file, "first line\n").unwrap();
    let app = App::start("mousepad", &[file.to_str().unwrap()], dir.path());
    tokio::time::sleep(Duration::from_secs(3)).await;
    let (url, prompts) = planner(&[]);
    let holds = |wanted: &'static str| {
        let file = file.clone();
        async move {
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(3) {
                if std::fs::read_to_string(&file).unwrap_or_default().trim() == wanted {
                    return true;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            false
        }
    };
    for (task, wanted) in [
        ("Okay, select all, cut that and save it.", ""),
        ("paste it here", ""),
        ("save this, thanks", "first line"),
        ("undo", "first line"),
        ("save it", ""),
    ] {
        let mut c = config(Mode::Drive, &url, dir.path());
        c.focus = app.window();
        let begun = Instant::now();
        let (handle, mut events) = start(task.into(), c);
        let seen = collect(&handle, &mut events, Some(true)).await;
        println!("{task}: {:?} {:?}", begun.elapsed(), steps(&seen));
        assert!(steps(&seen).iter().all(|s| s == "key done"), "{task}");
        assert!(holds(wanted).await, "{task}: {:?}", std::fs::read(&file));
    }
    assert!(prompts.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn guides_while_the_person_clicks() {
    if !on_a_display("guides_while_the_person_clicks") {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let _wm = App::start("openbox", &[], dir.path());
    let app = App::start("gnome-calculator", &[], dir.path());
    tokio::time::sleep(Duration::from_secs(3)).await;
    // GTK 4 does not say where its controls are, so by point.
    let (url, _) = planner(&[
        "press {button 7}",
        "point {button 7} \"Press 7\"\nhighlight 10 60 100 40",
        "done \"That is it.\"",
    ]);
    let mut c = config(Mode::Guide, &url, dir.path());
    c.focus = app.window();
    let (handle, mut events) = start("Show me how to enter 7".into(), c);
    let mut seen = Vec::new();
    let mut did = None;
    while let Some(event) = events.recv().await {
        match &event {
            ActEvent::Step {
                status: StepStatus::Waiting,
                ..
            } => {
                tokio::time::sleep(Duration::from_millis(1500)).await;
                // The person's own keyboard.
                let done = Command::new("xdotool").args(["key", "7"]).status();
                assert!(done.unwrap().success());
                did = Some(Instant::now());
            }
            ActEvent::Step {
                status: StepStatus::Done,
                ..
            } => println!("noticed after {:?}", did.unwrap().elapsed()),
            _ => {}
        }
        seen.push(event);
    }
    drop(handle);
    println!("{:#?}", steps(&seen));
    assert_eq!(seen.iter().filter(|e| **e == ActEvent::Thinking).count(), 3);
    assert!(steps(&seen)[0].starts_with("press refused"));
    assert_eq!(steps(&seen)[1], "highlight done");
    assert!(seen.iter().any(|e| matches!(
        e,
        ActEvent::Overlay {
            shape: Shape::Highlight { .. }
        }
    )));
    show_times("guide", &seen);
}

/// The driver under `strace`: no connection to anything but this computer.
#[tokio::test(flavor = "multi_thread")]
async fn the_driver_talks_to_nobody() {
    if !on_a_display("the_driver_talks_to_nobody") {
        return;
    }
    if !Path::new("/usr/bin/strace").exists() {
        let _ = std::io::stderr().write_all(b"\n*** SKIPPED the network check: needs strace\n");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let app = App::start("gnome-calculator", &[], dir.path());
    tokio::time::sleep(Duration::from_secs(3)).await;
    let (url, _) = planner(&["press {button 7}", "done \"ok\""]);
    let mut c = config(Mode::Background, &url, dir.path());
    c.focus = app.window();
    let real: PathBuf = c.driver.path.take().unwrap();
    let log = dir.path().join("net");
    let script = dir.path().join("driver");
    let text = format!(
        "#!/bin/sh\nexec strace -f -qq -e trace=network -o '{}' '{}' \"$@\"\n",
        log.display(),
        real.display()
    );
    std::fs::write(&script, text).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    c.driver.path = Some(script);
    // Not "press the button 7", which needs no model.
    let (handle, mut events) = start("Enter a seven".into(), c);
    let mut seen = Vec::new();
    while let Some(event) = events.recv().await {
        if matches!(
            event,
            ActEvent::Step {
                status: StepStatus::Done,
                ..
            }
        ) {
            // Something that waits before it phones home gets the time to.
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
        seen.push(event);
    }
    drop(handle);
    assert_eq!(steps(&seen), ["press done"]);
    let log = std::fs::read_to_string(log).unwrap();
    assert!(log.contains("AF_UNIX"), "strace saw nothing");
    let out: Vec<&str> = log
        .lines()
        .filter(|l| l.contains("AF_INET") || l.contains("sin_addr"))
        .collect();
    println!(
        "{} network calls, {} not local",
        log.lines().count(),
        out.len()
    );
    assert!(out.is_empty(), "{out:#?}");
}
