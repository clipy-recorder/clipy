//! "Move this to tomorrow", said with the mouse on something.
#![cfg(unix)]

mod common;

use std::sync::mpsc;

use clipy_local_act::{start, ActEvent, Mode, Outcome, Pointed};
use common::{collect, control, endpoint, openai, steps, window, Screen};
use serde_json::{json, Value};

#[test]
fn fake_driver_main() {
    common::fake_driver_main();
}

fn rows(names: [&str; 3]) -> Value {
    let row = |i: usize| control("push button", names[i], i as u32);
    json!([row(0), row(1), row(2)])
}

fn on(word: &str, window: &Value, row: usize, moved: bool) -> Pointed {
    let frame = &window["content"]["elements"][row]["frame"];
    let n = |k: &str| frame[k].as_f64().unwrap();
    Pointed {
        word: word.into(),
        x: n("x") + n("w") / 2.0,
        y: n("y") + n("h") / 2.0,
        moved,
    }
}

#[tokio::test]
async fn a_press_of_what_is_under_the_mouse_asks_no_model() {
    let form = window(5, "Forms", "Form", rows(["Back", "Next", "Help"]), 0);
    let at = on("this", &form, 1, false);
    let screen = Screen::new(json!({"windows": [form], "cursor": {"x": 1, "y": 1}}));
    let mut config = screen.script(Mode::Background, &[]);
    config.pointed = vec![at];
    let (handle, mut events) = start("Click this".into(), config);
    let seen = collect(&handle, &mut events, None).await;
    assert_eq!(steps(&seen), ["press done"]);
    let acts = screen.acts();
    let token = acts[0].1["element_token"].as_str().unwrap();
    assert!(token.ends_with(":1"), "{token}");
}

#[tokio::test]
async fn sending_what_is_under_the_mouse_still_asks() {
    let form = window(5, "Forms", "Form", rows(["Back", "Send", "Help"]), 0);
    let at = on("this", &form, 1, true);
    let screen = Screen::new(json!({"windows": [form], "cursor": {"x": 1, "y": 1}}));
    let mut config = screen.script(Mode::Background, &[]);
    config.pointed = vec![at];
    let (handle, mut events) = start("Press this".into(), config);
    let seen = collect(&handle, &mut events, Some(false)).await;
    assert!(seen.iter().any(|e| matches!(e, ActEvent::Confirm { .. })));
    assert!(screen.acts().is_empty());
}

#[tokio::test]
async fn the_model_is_told_which_control_and_the_person_too() {
    let form = window(5, "Forms", "Form", rows(["Call Ana", "Next", "Help"]), 0);
    let at = on("this", &form, 0, false);
    let screen = Screen::new(json!({"windows": [form], "cursor": {"x": 1, "y": 1}}));
    let (tx, asked) = mpsc::channel();
    let url = endpoint(move |body| {
        let _ = tx.send(body["messages"].to_string());
        vec![(0, "done \"Moved it.\"".into())]
    });
    let mut config = screen.config(Mode::Background, openai(&url));
    config.pointed = vec![at];
    let (handle, mut events) = start("Move this to tomorrow".into(), config);
    let seen = collect(&handle, &mut events, None).await;
    let prompt = asked.recv().unwrap();
    assert!(prompt.contains("on control #1, at"), "{prompt}");
    let shown = ActEvent::Pointed {
        word: "this".into(),
        label: "Call Ana".into(),
    };
    assert!(seen.contains(&shown));
    assert!(matches!(
        seen.last(),
        Some(ActEvent::Finished {
            outcome: Outcome::Done,
            ..
        })
    ));
}
