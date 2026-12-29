//! Tasks that are saved and done again without a model.
#![cfg(unix)]

mod common;

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

use clipy_local_act::{
    repeat, start, ActConfig, ActEvent, Draft, Mode, Outcome, SaveError, SavedTask, SavedTasks,
    StepStatus, Unsaveable,
};
use common::{collect, control, endpoint, openai, steps, window, Screen};
use serde_json::{json, Value};

#[test]
fn fake_driver_main() {
    common::fake_driver_main();
}

fn screen(rows: Value, black: u32) -> Value {
    json!({"windows": [window(5, "Forms", "Form", rows, black)], "cursor": {"x": 1, "y": 1}})
}

/// A name field (#1), Next (#2) and Send (#3).
fn form(black: u32) -> Value {
    let rows = json!([
        control("text box", "Name", 0),
        control("push button", "Next", 1),
        control("push button", "Send", 2),
    ]);
    screen(rows, black)
}

fn buttons(names: &[&str]) -> Value {
    let rows = names.iter().enumerate();
    let rows: Vec<Value> = rows
        .map(|(i, name)| control("push button", name, i as u32))
        .collect();
    screen(json!(rows), 0)
}

fn finished(events: &[ActEvent]) -> (Outcome, String) {
    match events.last() {
        Some(ActEvent::Finished {
            outcome, summary, ..
        }) => (*outcome, summary.clone()),
        other => panic!("{other:#?}\n{:#?}", steps(events)),
    }
}

/// What a run says about saving it.
fn repeatable(events: &[ActEvent]) -> Option<Result<Draft, Unsaveable>> {
    events.iter().find_map(|e| match e {
        ActEvent::Repeatable {
            draft: Some(draft), ..
        } => Some(Ok(draft.clone())),
        ActEvent::Repeatable { why: Some(why), .. } => Some(Err(*why)),
        _ => None,
    })
}

async fn run(screen: &Screen, config: ActConfig, yes: bool) -> Vec<ActEvent> {
    let (handle, mut events) = start("Add Ada".into(), config);
    let seen = collect(&handle, &mut events, Some(yes)).await;
    assert_eq!(finished(&seen).0, Outcome::Done, "{:?}", screen.acts());
    seen
}

/// Does `lines` with a model on that screen and saves what came of it.
async fn saved(state: Value, lines: &str) -> (Screen, SavedTasks, SavedTask) {
    let screen = Screen::new(state);
    let config = screen.script(Mode::Background, &[lines, "done \"Done it.\""]);
    let seen = run(&screen, config, true).await;
    let draft = repeatable(&seen).unwrap().unwrap();
    let tasks = SavedTasks::new(screen.dir.path().join("tasks"));
    let texts = vec![None; draft.texts.len()];
    let task = tasks.save(&draft, "Add a person", texts).unwrap();
    std::fs::remove_file(screen.dir.path().join("calls.jsonl")).unwrap();
    (screen, tasks, task)
}

/// Does it again, with a model at hand that must not be asked.
async fn again(
    screen: &Screen,
    task: &SavedTask,
    texts: &[&str],
    answer: Option<bool>,
) -> Vec<ActEvent> {
    let asked = Arc::new(AtomicU32::new(0));
    let count = Arc::clone(&asked);
    let url = endpoint(move |_| {
        count.fetch_add(1, Ordering::SeqCst);
        vec![(0, "done \"no\"".into())]
    });
    let mut config = screen.config(Mode::Background, openai(&url));
    config.limits.find_timeout = Duration::from_millis(900);
    let texts = texts.iter().map(|t| t.to_string()).collect();
    let (handle, mut events) = repeat(task, texts, config).unwrap();
    let seen = collect(&handle, &mut events, answer).await;
    assert_eq!(asked.load(Ordering::SeqCst), 0, "a model was asked");
    assert!(!seen.iter().any(|e| matches!(e, ActEvent::Thinking)));
    assert!(repeatable(&seen).is_none());
    seen
}

#[tokio::test]
async fn a_task_is_saved_and_done_again_without_a_model() {
    let lines = "type #1 \"Ada Lovelace\"\nkey tab\npress #2";
    let (screen, tasks, task) = saved(form(0), lines).await;
    // The run was not to keep what it typed, so it is asked for.
    assert_eq!(task.asks(), ["Name"]);
    assert_eq!(tasks.list(), std::slice::from_ref(&task));
    assert!(repeat(&task, vec![], screen.script(Mode::Background, &[])).is_none());

    let seen = again(&screen, &task, &["Grace Hopper"], None).await;
    assert_eq!(
        finished(&seen),
        (Outcome::Done, "All 3 steps are done.".into())
    );
    assert_eq!(steps(&seen), ["type done", "key done", "press done"]);
    let acts = screen.acts();
    let tools: Vec<&str> = acts.iter().map(|(tool, _)| tool.as_str()).collect();
    assert_eq!(tools, ["type_text", "press_key", "click"]);
    assert_eq!(acts[0].1["text"], "Grace Hopper");
    assert_eq!(acts[0].1["delivery_mode"], "background");

    // Recorded and written down like any run, with no one who decided.
    let Some(ActEvent::Finished {
        run_dir,
        video: Some(_),
        timings: Some(timings),
        ..
    }) = seen.last()
    else {
        panic!("{seen:#?}")
    };
    assert_eq!(timings.turns, 0);
    let run: Value =
        serde_json::from_slice(&std::fs::read(run_dir.join("run.json")).unwrap()).unwrap();
    assert!(run["agent"].is_null());
    assert_eq!(run["task"], "Add Ada");

    // Neither text is on the disk, in the runs or with the task.
    let mut dirs = vec![
        screen.dir.path().join("runs"),
        screen.dir.path().join("tasks"),
    ];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            if entry.path().is_dir() {
                dirs.push(entry.path());
                continue;
            }
            let text = std::fs::read(entry.path()).unwrap();
            let text = String::from_utf8_lossy(&text);
            let has = text.contains("Lovelace") || text.contains("Hopper");
            assert!(!has, "{}", entry.path().display());
        }
    }
}

#[tokio::test]
async fn a_text_is_kept_only_when_the_person_says_so() {
    let screen = Screen::new(form(0));
    let mut config = screen.script(
        Mode::Background,
        &["type #1 \"costs ${5}, $$ and ${text_1}\"", "done \"x\""],
    );
    config.keep_text = true;
    let draft = repeatable(&run(&screen, config, true).await)
        .unwrap()
        .unwrap();
    let text = draft.texts[0].text.clone();
    assert_eq!(text.as_deref(), Some("costs ${5}, $$ and ${text_1}"));
    let tasks = SavedTasks::new(screen.dir.path().join("tasks"));
    let kept = tasks.save(&draft, "kept", vec![text.clone()]).unwrap();
    let asks = tasks.save(&draft, "asks", vec![None]).unwrap();
    assert!(kept.asks().is_empty() && asks.asks() == ["Name"]);
    let name = |text: &str| vec![("Name".to_string(), text.to_string())];
    assert_eq!(kept.fills(&[]), name(text.as_deref().unwrap()));
    assert_eq!(asks.fills(&["Bo".into()]), name("Bo"));
    let key = Some(format!("sk-ant-{}", "a1".repeat(30)));
    assert_eq!(tasks.save(&draft, "key", vec![key]), Err(SaveError::Secret));
    std::fs::remove_file(screen.dir.path().join("calls.jsonl")).unwrap();
    let seen = again(&screen, &tasks.get(&kept.id).unwrap(), &[], None).await;
    assert_eq!(finished(&seen).0, Outcome::Done);
    assert_eq!(screen.acts()[0].1["text"], *text.unwrap());
}

#[tokio::test]
async fn a_control_that_is_gone_or_not_clear_ends_it_and_nothing_is_guessed() {
    let (screen, _, task) = saved(buttons(&["Next", "Save"]), "press #1\npress #2").await;
    for (names, why) in [
        (&["Next", "Safe"][..], "It is not there now."),
        (&["Next", "Save", "Save"], "There are several like it now."),
        (&["Next", "SAVE", "save"], "There are several like it now."),
    ] {
        let _ = std::fs::remove_file(screen.dir.path().join("calls.jsonl"));
        screen.show(buttons(names));
        let seen = again(&screen, &task, &[], None).await;
        let what = "Step 2 of 2 could not be done: Press button \"Save\" in Forms.";
        assert_eq!(finished(&seen), (Outcome::Lost, format!("{what} {why}")));
        assert_eq!(steps(&seen), ["press done"]);
        assert_eq!(screen.acts().len(), 1);
    }
    // One that differs only in how it is written, or in a count, is it.
    screen.show(buttons(&["Next (4)", "  save..."]));
    let seen = again(&screen, &task, &[], None).await;
    assert_eq!(finished(&seen).0, Outcome::Done);
    // And one that is turned off is waited for, not passed over.
    let mut off = buttons(&["Next", "Save"]);
    off["windows"][0]["content"]["elements"][1]["enabled"] = json!(false);
    screen.show(off);
    let seen = again(&screen, &task, &[], None).await;
    assert!(finished(&seen).1.ends_with("It is turned off right now."));
}

#[tokio::test]
async fn one_of_several_alike_is_known_by_what_is_beside_it() {
    let rows = ["Anna", "Remove", "Bo", "Remove", "Cy", "Remove"];
    let (screen, _, task) = saved(buttons(&rows), "press #4").await;
    let token = |screen: &Screen| {
        let token = screen.acts().last().unwrap().1["element_token"].clone();
        token
            .as_str()
            .unwrap()
            .rsplit(':')
            .next()
            .unwrap()
            .to_string()
    };
    // It asks: this one deletes something.
    let seen = again(&screen, &task, &[], Some(true)).await;
    assert_eq!(finished(&seen).0, Outcome::Done);
    assert_eq!(token(&screen), "3");
    // Another row came first, so it stands elsewhere now.
    screen.show(buttons(&[
        "Al", "Remove", "Anna", "Remove", "Bo", "Remove", "Cy", "Remove",
    ]));
    let seen = again(&screen, &task, &[], Some(true)).await;
    assert_eq!(finished(&seen).0, Outcome::Done);
    assert_eq!(token(&screen), "5");
    let done = screen.acts().len();
    // The same place, and not the same row.
    for names in [
        &["Anna", "Remove", "Di", "Remove", "Cy", "Remove"][..],
        &["Anna", "Remove", "Cy", "Remove"],
        &["Anna", "Remove"],
    ] {
        screen.show(buttons(names));
        let seen = again(&screen, &task, &[], Some(true)).await;
        assert_eq!(finished(&seen).0, Outcome::Lost, "{names:?}");
        assert_eq!(screen.acts().len(), done);
    }
}

#[tokio::test]
async fn rows_that_look_the_same_all_around_cannot_be_saved() {
    let rows = [
        "Anna", "Edit", "Remove", "More", "Bo", "Edit", "Remove", "More",
    ];
    let screen = Screen::new(buttons(&rows));
    let config = screen.script(Mode::Background, &["press #7", "done \"Removed.\""]);
    let seen = run(&screen, config, true).await;
    assert_eq!(finished(&seen).0, Outcome::Done);
    assert_eq!(repeatable(&seen).unwrap().unwrap_err(), Unsaveable::Place);
}

#[tokio::test]
async fn a_page_that_does_not_turn_gets_nothing_more() {
    let page = |title: &str| {
        let mut state = buttons(&["Next", "Save"]);
        state["windows"][0]["title"] = json!(title);
        state
    };
    let mut first = page("Step one");
    first["then"]["click"] = page("Step two");
    let (screen, _, task) = saved(first, "press #1\npress #2").await;
    // This time the page stays, and it has a Save of its own.
    screen.show(page("Step one"));
    let (outcome, why) = finished(&again(&screen, &task, &[], None).await);
    assert_eq!(outcome, Outcome::Lost, "{why}");
    assert!(why.contains("did not change"), "{why}");
    assert_eq!(screen.acts().len(), 1);
}

#[tokio::test]
async fn sending_is_asked_about_every_time() {
    let (screen, tasks, task) = saved(form(0), "press #3").await;
    let file = std::fs::read_to_string(screen.dir.path().join(format!("tasks/{}.json", task.id)));
    assert!(!file.unwrap().contains("confirm"));
    let asked = |events: &[ActEvent]| {
        let sends = |e: &&ActEvent| matches!(e, ActEvent::Confirm { kind, .. } if kind == "send");
        events.iter().filter(sends).count()
    };
    for _ in 0..2 {
        let before = screen.acts().len();
        let seen = again(&screen, &task, &[], Some(true)).await;
        assert_eq!((finished(&seen).0, asked(&seen)), (Outcome::Done, 1));
        assert_eq!(screen.acts().len(), before + 1);
    }
    let before = screen.acts().len();
    let seen = again(&screen, &tasks.list()[0], &[], Some(false)).await;
    assert_eq!((finished(&seen).0, asked(&seen)), (Outcome::Stopped, 1));
    assert_eq!(screen.acts().len(), before);
}

#[tokio::test]
async fn a_field_that_holds_a_password_now_gets_nothing() {
    let (screen, _, task) = saved(form(0), "type #1 \"Ada\"").await;
    let mut state = form(0);
    state["windows"][0]["content"]["elements"][0]["is_password"] = json!(true);
    screen.show(state);
    let seen = again(&screen, &task, &["Ada"], Some(true)).await;
    assert_eq!(finished(&seen).0, Outcome::Question);
    assert!(steps(&seen)[0].starts_with("type refused"));
    assert!(screen.acts().is_empty());
}

#[tokio::test]
async fn it_waits_for_what_comes_late_and_for_the_window_it_belongs_to() {
    let (screen, _, task) = saved(buttons(&["Next", "Save"]), "press #2").await;
    // Another app is in front, and the button is not there yet.
    let with = |names: &[&str]| {
        let mut state = buttons(names);
        let mut other = window(
            9,
            "Mail",
            "Inbox",
            json!([control("push button", "Save", 0)]),
            0,
        );
        other["pid"] = json!(12);
        state["windows"].as_array_mut().unwrap().push(other);
        state
    };
    screen.show(with(&["Next"]));
    let mut config = screen.script(Mode::Background, &[]);
    config.limits.find_timeout = Duration::from_secs(20);
    let (handle, mut events) = repeat(&task, vec![], config).unwrap();
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(screen.acts().is_empty());
    // It takes no words, and says so.
    assert!(!handle.goes_on("press Next"));
    screen.show(with(&["Next", "Save"]));
    let seen = collect(&handle, &mut events, None).await;
    assert_eq!(finished(&seen).0, Outcome::Done);
    assert_eq!(screen.acts()[0].1["window_id"], 5);

    // With no window of its app, and no such app, nothing is done.
    let mut gone = with(&["Next"]);
    gone["windows"].as_array_mut().unwrap().remove(0);
    gone["apps"] = json!([]);
    screen.show(gone);
    let done = screen.acts().len();
    let seen = again(&screen, &task, &[], None).await;
    let (outcome, why) = finished(&seen);
    assert!(
        outcome == Outcome::Lost && why.ends_with("Forms has no open window."),
        "{why}"
    );

    // Two windows that could be the one.
    let mut two = with(&["Next", "Save"]);
    for (id, title) in [(5, "One"), (6, "Two")] {
        let rows = json!([control("push button", "Save", 0)]);
        let window = window(id, "Forms", title, rows, 0);
        two["windows"][id as usize - 5] = window;
    }
    let mail = json!([control("push button", "Save", 0)]);
    let mut mail = window(9, "Mail", "Inbox", mail, 0);
    mail["pid"] = json!(12);
    two["windows"].as_array_mut().unwrap().push(mail);
    screen.show(two);
    let seen = again(&screen, &task, &[], None).await;
    assert!(
        finished(&seen).1.contains("Forms has 2 windows"),
        "{:?}",
        finished(&seen)
    );
    assert_eq!(screen.acts().len(), done);
}

#[tokio::test]
async fn a_dialog_is_waited_for_and_the_window_under_it_is_left_alone() {
    // "Save" stands in the window and in the dialog that Export opens.
    let main = buttons(&["Export", "Save"]);
    let mut open = main.clone();
    let rows = json!([
        control("push button", "Save", 0),
        control("push button", "Back", 1)
    ]);
    open["windows"]
        .as_array_mut()
        .unwrap()
        .push(window(8, "Forms", "Export", rows, 0));
    let mut state = main.clone();
    state["then"]["click"] = open.clone();
    let screen = Screen::new(state.clone());
    // Numbers: Export 1, Save 2, and in the dialog Save again, as it has the
    // same place and name.
    let config = screen.script(Mode::Background, &["press #1", "press #2", "done \"x\""]);
    let draft = repeatable(&run(&screen, config, true).await)
        .unwrap()
        .unwrap();
    let clicked: Vec<_> = screen
        .acts()
        .iter()
        .map(|(_, a)| a["window_id"].clone())
        .collect();
    assert_eq!(clicked, [5, 8]);
    let tasks = SavedTasks::new(screen.dir.path().join("tasks"));
    let task = tasks.save(&draft, "Export", vec![]).unwrap();

    screen.show(state);
    let seen = again(&screen, &task, &[], None).await;
    assert_eq!(finished(&seen).0, Outcome::Done);
    assert_eq!(screen.acts()[3].1["window_id"], 8);
    // The dialog does not come this time.
    screen.show(main);
    let seen = again(&screen, &task, &[], None).await;
    assert_eq!(finished(&seen).0, Outcome::Lost);
    assert_eq!(screen.acts().len(), 5);
}

#[tokio::test]
async fn a_page_of_another_site_is_not_the_same_page() {
    let page = |url: &str| {
        let mut state = buttons(&["Next"]);
        state["windows"][0]["content"]["url"] = json!(url);
        state
    };
    let (screen, tasks, task) = saved(page("https://shop.example/a?id=77"), "press #1").await;
    // Only the site is kept.
    let file = std::fs::read_to_string(tasks_file(&screen, &task)).unwrap();
    assert!(
        file.contains("\"https://shop.example\"") && !file.contains("77"),
        "{file}"
    );
    assert_eq!(tasks.list().len(), 1);
    screen.show(page("https://shop.example/b"));
    let seen = again(&screen, &task, &[], None).await;
    assert_eq!(finished(&seen).0, Outcome::Done);
    screen.show(page("https://other.example/a"));
    let seen = again(&screen, &task, &[], None).await;
    assert!(finished(&seen)
        .1
        .contains("https://shop.example is not open"));
    assert_eq!(screen.acts().len(), 1);
}

fn tasks_file(screen: &Screen, task: &SavedTask) -> std::path::PathBuf {
    screen.dir.path().join(format!("tasks/{}.json", task.id))
}

#[tokio::test]
async fn a_field_that_still_holds_something_else_ends_it() {
    let page = |value: &str| {
        let mut state = form(0);
        state["effect"]["type_text"] = json!("unverifiable");
        state["windows"][0]["content"]["url"] = json!("https://shop.example/new");
        state["windows"][0]["content"]["elements"][0]["value"] = json!(value);
        state
    };
    let lines = "type #1 \"Bo Li\"\npress #2";
    let (screen, _tasks, task) = saved(page("Bo Li"), lines).await;
    for (value, done) in [
        ("Ann", false),
        ("Bo", false),
        ("bo  li", true),
        ("Bo Li", true),
    ] {
        screen.show(page(value));
        let _ = std::fs::remove_file(screen.dir.path().join("calls.jsonl"));
        let seen = again(&screen, &task, &["Bo Li"], None).await;
        let (outcome, said) = finished(&seen);
        assert_eq!(outcome == Outcome::Done, done, "{value}: {said}");
        let pressed = screen.acts().iter().any(|(tool, _)| tool == "click");
        assert_eq!(pressed, done, "{value}");
        // Nobody who goes on from here may take the text for done.
        let last = seen.iter().rev().find_map(|e| match e {
            ActEvent::Step { n, status, .. } => Some((*n, *status)),
            _ => None,
        });
        let want = if done {
            (2, StepStatus::Done)
        } else {
            (1, StepStatus::Failed)
        };
        assert_eq!(last, Some(want), "{value}");
    }
}

#[tokio::test]
async fn what_has_no_name_cannot_be_saved() {
    let rows = json!([
        control("canvas", "Drawing", 0),
        control("push button", "", 1),
        control("text box", "", 2),
        control("text box", "", 3),
        control("list item", "notes.txt", 4),
    ]);
    for (line, problem) in [
        ("click 5 5", Some(Unsaveable::Place)),
        ("press #2", Some(Unsaveable::Place)),
        ("drag 5 5 50 5", Some(Unsaveable::Drag)),
        ("type #3 \"x\"", Some(Unsaveable::Text)),
        ("key 7", Some(Unsaveable::Text)),
        // By its middle, which is the same thing.
        ("click 5 85 x2", None),
        ("key ctrl+s", None),
        ("scroll 5 5 0 240", None),
    ] {
        let screen = Screen::new(screen(rows.clone(), 0));
        let config = screen.script(Mode::Background, &[line, "done \"x\""]);
        let seen = run(&screen, config, true).await;
        assert_eq!(repeatable(&seen).unwrap().err(), problem, "{line}");
        if problem.is_none() {
            let draft = repeatable(&seen).unwrap().unwrap();
            let tasks = SavedTasks::new(screen.dir.path().join("tasks"));
            let task = tasks.save(&draft, "x", vec![]).unwrap();
            let first = screen.acts();
            let seen = again(&screen, &task, &[], Some(true)).await;
            assert_eq!(finished(&seen).0, Outcome::Done, "{line}");
            let second = &screen.acts()[first.len()];
            assert_eq!(second.0, first[0].0);
            assert_eq!(second.1["count"], first[0].1["count"], "{line}");
            assert_eq!(second.1["amount"], first[0].1["amount"], "{line}");
        }
    }
    // Nothing was done in a preview, and no model was needed for this one.
    let screen = Screen::new(form(0));
    let config = screen.script(Mode::Preview, &["press #2\ndone \"x\""]);
    assert!(repeatable(&run(&screen, config, true).await).is_none());
    let (handle, mut events) = start("scroll down".into(), screen.script(Mode::Background, &[]));
    assert!(repeatable(&collect(&handle, &mut events, None).await).is_none());
}

#[tokio::test]
async fn it_stops_when_told_to_and_does_nothing_in_a_guide() {
    let (screen, _, task) = saved(buttons(&["Next"]), "press #1").await;
    screen.show(buttons(&["Other"]));
    let (handle, mut events) = repeat(&task, vec![], screen.script(Mode::Background, &[])).unwrap();
    tokio::time::sleep(Duration::from_millis(600)).await;
    handle.stop();
    let seen = collect(&handle, &mut events, None).await;
    assert_eq!(finished(&seen).0, Outcome::Stopped);
    screen.show(buttons(&["Next"]));
    for mode in [Mode::Guide, Mode::Preview] {
        let (handle, mut events) = repeat(&task, vec![], screen.script(mode, &[])).unwrap();
        let seen = collect(&handle, &mut events, None).await;
        assert!(matches!(seen.last(), Some(ActEvent::Failed { .. })));
    }
    assert!(screen.acts().is_empty());
}
