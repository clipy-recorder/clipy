//! Runs whose first model reaches its limit, through the public API.
#![cfg(unix)]

mod common;

use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use clipy_local_act::{
    prepare, start, ActConfig, ActEvent, Backup, Before, Guide, Material, MaterialLine, Mode,
    Outcome, PlannerConfig, Preset, ProviderConfig,
};
use common::{collect, control, endpoint, openai, steps, window, Screen};
use serde_json::{json, Value};

#[test]
fn fake_driver_main() {
    common::fake_driver_main();
}

/// Save (#1) and Send (#2).
fn form(black: u32) -> Value {
    let rows = json!([
        control("push button", "Next", 0),
        control("push button", "Send", 1),
    ]);
    json!({"windows": [window(5, "Forms", "Form", rows, black)], "cursor": {"x": 1, "y": 1}})
}

fn in_an_hour() -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    now.as_secs() + 3600
}

/// `claude` at its limit, as version 2.1.358 says it. `first` is what it
/// answers before that. Each question is a line in `asked` beside it.
fn claude(screen: &Screen, first: &str, resets: u64) -> PathBuf {
    let path = screen.config(Mode::Background, PlannerConfig::Scripted(vec![]));
    let path = path.driver.path.unwrap().with_file_name("claude");
    let piece = json!({"type": "stream_event", "event": {"type": "content_block_delta",
        "delta": {"type": "text_delta", "text": first}}});
    let script = format!(
        r##"#!/bin/sh
read -r line || exit
echo asked >> "$0.asked"
cat <<'EOF'
{{"type":"system","subtype":"init","tools":[],"mcp_servers":[]}}
{piece}
{{"type":"rate_limit_event","rate_limit_info":{{"status":"rejected","resetsAt":{resets},"rateLimitType":"five_hour"}}}}
{{"type":"assistant","message":{{"content":[{{"type":"text","text":"You've hit your 5-hour limit"}}]}},"error":"rate_limit"}}
{{"type":"result","subtype":"success","is_error":true,"api_error_status":429,"result":"You've hit your 5-hour limit"}}
EOF
"##
    );
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn asked(claude: &std::path::Path) -> usize {
    let text = std::fs::read_to_string(claude.with_extension("asked")).unwrap_or_default();
    text.lines().count()
}

fn plan(path: &std::path::Path) -> PlannerConfig {
    PlannerConfig::ClaudeCli {
        path: Some(path.to_path_buf()),
        model: None,
    }
}

fn backup(planner: PlannerConfig) -> Option<Backup> {
    let before = vec![];
    Some(Backup { planner, before })
}

fn script(replies: &[&str]) -> Option<Backup> {
    let replies = replies.iter().map(|r| r.to_string()).collect();
    backup(PlannerConfig::Scripted(replies))
}

fn earlier(task: &str) -> Vec<Before> {
    vec![Before {
        task: task.into(),
        outcome: Some(Outcome::Done),
        summary: "Done.".into(),
        steps: vec![],
    }]
}

async fn run(config: ActConfig) -> Vec<ActEvent> {
    let (handle, mut events) = start("Fill in the form".into(), config);
    collect(&handle, &mut events, None).await
}

fn limits(events: &[ActEvent]) -> Vec<&ActEvent> {
    let is = |e: &&ActEvent| matches!(e, ActEvent::LimitReached { .. });
    events.iter().filter(is).collect()
}

fn outcome(events: &[ActEvent]) -> Outcome {
    match events.last() {
        Some(ActEvent::Finished { outcome, .. }) => *outcome,
        other => panic!("{other:#?}"),
    }
}

fn failure(events: &[ActEvent]) -> &str {
    match events.last() {
        Some(ActEvent::Failed { message, .. }) => message,
        other => panic!("{other:#?}"),
    }
}

/// Answers every question with this refusal, and counts them.
fn refuses(status: &'static str, body: &'static str) -> (String, Arc<Mutex<usize>>) {
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", server.local_addr().unwrap());
    let count = Arc::new(Mutex::new(0));
    let counted = Arc::clone(&count);
    std::thread::spawn(move || {
        for stream in server.incoming() {
            let mut stream = stream.unwrap();
            let mut data = Vec::new();
            let mut buf = [0; 65536];
            loop {
                let n = stream.read(&mut buf).unwrap_or(0);
                data.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&data).to_lowercase();
                let Some((head, sent)) = text.split_once("\r\n\r\n") else {
                    if n == 0 {
                        break;
                    }
                    continue;
                };
                let length = head
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length: "))
                    .map_or(0, |l| l.trim().parse().unwrap());
                if n == 0 || sent.len() >= length {
                    break;
                }
            }
            if data.starts_with(b"POST") {
                *counted.lock().unwrap() += 1;
            }
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (url, count)
}

#[tokio::test]
async fn the_backup_goes_on_and_nothing_is_done_twice() {
    let mut state = form(0);
    state["then"]["click"] = form(60);
    let screen = Screen::new(state);
    let resets = in_an_hour();
    let path = claude(&screen, "press #1\npress #2", resets);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    let url = endpoint(move |body| {
        log.lock().unwrap().push(body.clone());
        vec![(0, "done \"Filled in.\"".into())]
    });
    let mut config = screen.config(Mode::Background, plan(&path));
    config.before = earlier("only for Claude");
    config.backup = backup(openai(&url));
    let events = run(config).await;
    assert_eq!(outcome(&events), Outcome::Done);
    // The line that was cut off never ran, the one before it ran once.
    assert_eq!(steps(&events), ["press done"]);
    assert_eq!(screen.acts().len(), 1);
    assert_eq!(asked(&path), 1);
    let until_ms = Some(resets as i64 * 1000);
    let switched = ActEvent::LimitReached {
        until_ms,
        backup: true,
        asked: true,
    };
    assert_eq!(limits(&events), [&switched]);

    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    let messages = seen[0]["messages"].as_array().unwrap();
    assert_eq!(messages[0]["role"], "system");
    assert!(messages[1].to_string().contains("Fill in the form"));
    assert!(!seen[0].to_string().contains("only for Claude"));
    assert_eq!(messages[2]["role"], "assistant");
    assert!(messages[2].to_string().contains("press #1"));
    let now = messages[3].to_string();
    assert!(now.contains("Your last answer broke off"), "{now}");
    assert!(now.contains("Next") && now.contains("image_url"));

    let Some(ActEvent::Finished { run_dir, .. }) = events.last() else {
        panic!()
    };
    let file = std::fs::read(run_dir.join("run.json")).unwrap();
    let file: Value = serde_json::from_slice(&file).unwrap();
    assert_eq!(file["agent"], "claude, test");
}

#[tokio::test]
async fn a_known_limit_is_not_asked_again() {
    let screen = Screen::new(form(0));
    let path = claude(&screen, "", in_an_hour());
    let mut config = screen.config(Mode::Background, plan(&path));
    config.backup = script(&["done \"One.\""]);
    let events = run(config.clone()).await;
    assert_eq!(limits(&events).len(), 1);
    // The next one starts with the backup, prepared or not, and says so.
    for ahead in [false, true] {
        let (handle, mut events) = if ahead {
            prepare(config.clone()).start("Fill in the form".into(), config.clone())
        } else {
            start("Fill in the form".into(), config.clone())
        };
        let events = collect(&handle, &mut events, None).await;
        assert_eq!(outcome(&events), Outcome::Done);
        assert!(matches!(events[0], ActEvent::Started { .. }));
        assert!(matches!(
            limits(&events)[..],
            [ActEvent::LimitReached {
                until_ms: Some(_),
                backup: true,
                asked: false,
            }]
        ));
    }
    assert_eq!(asked(&path), 1);
    // Without a backup there is nothing to lose by asking.
    config.backup = None;
    assert_eq!(failure(&run(config).await), "Claude's limit is reached.");
    assert_eq!(asked(&path), 2);
}

#[tokio::test]
async fn a_run_on_the_backup_knows_the_tasks_that_went_there() {
    let screen = Screen::new(form(0));
    let path = claude(&screen, "", in_an_hour());
    let mut config = screen.config(Mode::Background, plan(&path));
    config.backup = script(&["done \"One.\""]);
    run(config.clone()).await;
    let seen = Arc::new(Mutex::new(String::new()));
    let log = Arc::clone(&seen);
    let url = endpoint(move |body| {
        *log.lock().unwrap() += &body.to_string();
        vec![(0, "done \"Two.\"".into())]
    });
    config.before = earlier("only for Claude");
    config.backup = Some(Backup {
        planner: openai(&url),
        before: earlier("for the backup"),
    });
    assert_eq!(outcome(&run(config).await), Outcome::Done);
    let seen = seen.lock().unwrap();
    assert!(seen.contains("for the backup") && !seen.contains("only for Claude"));
}

#[tokio::test]
async fn without_a_backup_the_run_ends_at_the_limit() {
    let screen = Screen::new(form(0));
    let path = claude(&screen, "", in_an_hour());
    let events = run(screen.config(Mode::Background, plan(&path))).await;
    assert_eq!(failure(&events), "Claude's limit is reached.");
    assert!(matches!(
        limits(&events)[..],
        [ActEvent::LimitReached { backup: false, .. }]
    ));
    assert_eq!(asked(&path), 1, "it would only say the same again");
}

#[tokio::test]
async fn a_backup_that_cannot_go_on_is_named_with_the_first() {
    let screen = Screen::new(form(0));
    let missing = screen.config(Mode::Background, PlannerConfig::Scripted(vec![]));
    let missing = missing.runs_dir.join("none");
    let (no_key, _) = refuses("401 No", "{}");
    let (no_credit, asked) = refuses("402 No", "{}");
    for (planner, why) in [
        (
            PlannerConfig::CodexCli {
                path: Some(missing),
                model: None,
            },
            "Claude's limit is reached, and Codex could not go on. Codex was not found on this computer.",
        ),
        (
            openai(&no_key),
            "Claude's limit is reached, and test could not go on. The model provider did not accept the key.",
        ),
        (
            openai(&no_credit),
            "Claude's limit is reached, and so is test's.",
        ),
    ] {
        let path = claude(&screen, "", in_an_hour());
        let mut config = screen.config(Mode::Background, plan(&path));
        config.backup = backup(planner);
        assert_eq!(failure(&run(config).await), why);
    }
    assert_eq!(*asked.lock().unwrap(), 1);
}

#[tokio::test]
async fn an_endpoint_that_is_used_up_hands_over_at_once_and_a_busy_one_later() {
    let quota = r#"{"error":{"code":"insufficient_quota","message":"secret words"}}"#;
    let busy = r#"{"error":{"code":"rate_limit_exceeded","message":"secret words"}}"#;
    for (body, times) in [(quota, 1), (busy, 3)] {
        let screen = Screen::new(form(0));
        let (url, asked) = refuses("429 Too Many Requests", body);
        let mut config = screen.config(Mode::Background, openai(&url));
        config.backup = script(&["done \"Filled in.\""]);
        let events = run(config).await;
        assert_eq!(outcome(&events), Outcome::Done);
        assert_eq!(limits(&events).len(), 1);
        assert_eq!(*asked.lock().unwrap(), times, "{body}");
        assert!(!format!("{events:?}").contains("secret"));
    }
}

#[tokio::test]
async fn any_other_problem_is_not_the_backups() {
    let screen = Screen::new(form(0));
    let (url, asked) = refuses("401 No", "{}");
    let mut config = screen.config(Mode::Background, openai(&url));
    config.backup = script(&["press #1"]);
    let events = run(config).await;
    let why = "The model provider did not accept the key.";
    assert_eq!(failure(&events), why);
    assert_eq!(*asked.lock().unwrap(), 3);
    assert!(limits(&events).is_empty() && screen.acts().is_empty());
}

#[tokio::test]
async fn a_backup_without_pictures_gets_none() {
    let screen = Screen::new(form(0));
    let path = claude(&screen, "", in_an_hour());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&seen);
    let url = endpoint(move |body| {
        log.lock().unwrap().push(body.to_string());
        vec![(0, "done \"Filled in.\"".into())]
    });
    let provider = ProviderConfig::from_preset(Preset::Custom, Some("k"), Some("m"), Some(&url));
    let mut config = screen.config(Mode::Preview, plan(&path));
    config.backup = backup(PlannerConfig::OpenAi {
        provider: provider.unwrap(),
        vision: false,
    });
    // A preview is over after one answer that counts: the one of the backup.
    assert_eq!(outcome(&run(config).await), Outcome::Done);
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    assert!(seen[0].contains("Next"));
    assert!(!seen[0].contains("image_url") && !seen[0].contains("The picture shows"));
}

/// The backup makes the steps too, or gets them when it takes over later. The
/// model that is at its limit is not asked again for the first of them.
#[tokio::test]
async fn a_guide_goes_on_with_its_tutorial() {
    let line = MaterialLine {
        at_ms: None,
        text: "click next to go on".into(),
    };
    for written in [false, true] {
        // A program of its own: the limit of the other one is known.
        let screen = Screen::new(form(0));
        let path = claude(&screen, "", in_an_hour());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&seen);
        let url = endpoint(move |body| {
            let body = body.to_string();
            let answer = match body.contains("What the person wants") {
                true => "1. Press Next.",
                false => "step 1\ndone \"That is all.\"",
            };
            log.lock().unwrap().push(body);
            vec![(0, answer.into())]
        });
        let mut config = screen.config(Mode::Guide, plan(&path));
        config.backup = backup(openai(&url));
        config.guide = Some(Guide {
            material: Material {
                title: "Forms".into(),
                steps: written
                    .then(|| "Press Next.".to_string())
                    .into_iter()
                    .collect(),
                words: vec![line.clone()],
                speak: None,
            },
            front: None,
        });
        let events = run(config).await;
        assert_eq!(outcome(&events), Outcome::Done, "{events:#?}");
        assert!(matches!(
            limits(&events)[..],
            [ActEvent::LimitReached {
                backup: true,
                asked: true,
                ..
            }]
        ));
        assert!(events.contains(&ActEvent::GuideStep { n: 1, of: 1 }));
        assert_eq!(asked(&path), 1);
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), if written { 1 } else { 2 });
        assert_eq!(seen[0].contains("click next to go on"), !written);
        assert!(seen.last().unwrap().contains("1. Press Next."));
    }
}
