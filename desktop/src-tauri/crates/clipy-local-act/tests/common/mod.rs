//! A driver without a screen. The test binary plays it: a small script starts
//! it again with only `fake_driver_main` to run, which speaks the driver's
//! protocol on its standard input and output.
//!
//! What the "screen" shows is in `state.json`. A tool named in its `then`
//! replaces it with the next state, `die` ends the driver in the middle of
//! that call, and `hang` leaves it without an answer.
#![allow(dead_code)]

use std::io::{BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use clipy_local_act::{
    ActConfig, ActEvent, ActHandle, Mode, PlannerConfig, Preset, ProviderConfig,
};
use serde_json::{json, Value};
use tokio::sync::mpsc::UnboundedReceiver;

const DIR: &str = "CLIPY_ACT_TEST_FAKE_DRIVER";

pub fn fake_driver_main() {
    let Some(dir) = std::env::var_os(DIR).map(PathBuf::from) else {
        return;
    };
    // The test harness has printed the start of a line.
    println!();
    let mut snapshot = 0;
    for line in std::io::stdin().lock().lines() {
        let Ok(message) = serde_json::from_str::<Value>(&line.unwrap()) else {
            break;
        };
        let Some(id) = message.get("id") else {
            continue;
        };
        let result = if message["method"] == "initialize" {
            json!({"protocolVersion": "2025-06-18", "capabilities": {}, "serverInfo": {"name": "fake"}})
        } else {
            let tool = message["params"]["name"].as_str().unwrap();
            let args = &message["params"]["arguments"];
            let mut log = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(dir.join("calls.jsonl"))
                .unwrap();
            // In one piece: a test may be reading it right now.
            let line = format!("{}\n", json!({"tool": tool, "args": args}));
            log.write_all(line.as_bytes()).unwrap();
            match tool_call(&dir, tool, args, &mut snapshot) {
                Some(result) => result,
                None => continue,
            }
        };
        println!("{}", json!({"jsonrpc": "2.0", "id": id, "result": result}));
        std::io::stdout().flush().unwrap();
    }
    std::process::exit(0);
}

fn read(dir: &Path) -> Value {
    loop {
        // A test may be writing it right now.
        let text = std::fs::read(dir.join("state.json")).unwrap();
        if let Ok(state) = serde_json::from_slice(&text) {
            return state;
        }
    }
}

fn tool_call(dir: &Path, tool: &str, args: &Value, snapshot: &mut u32) -> Option<Value> {
    let state = read(dir);
    if state["die"] == tool {
        std::process::exit(1);
    }
    // Like the real one, which knows this only on the Mac.
    if !cfg!(target_os = "macos") && !args["post_action_wait"].is_null() {
        let text = "unknown argument post_action_wait";
        return Some(
            json!({"isError": true, "content": [{"type": "text", "text": text}],
                           "structuredContent": {"code": "invalid_args"}}),
        );
    }
    if state["hang"] == tool {
        return None;
    }
    let ok = |data: Value| Some(json!({"content": [], "structuredContent": data}));
    let next = &state["then"][tool];
    if next.is_object() {
        std::fs::write(dir.join("state.json"), next.to_string()).unwrap();
    }
    if let Some(code) = state["refuse"][tool].as_str() {
        return Some(
            json!({"isError": true, "content": [{"type": "text", "text": "no"}],
                           "structuredContent": {"code": code}}),
        );
    }
    match tool {
        "list_windows" => ok(json!({"windows": state["windows"]})),
        "list_apps" => ok(json!({"apps": state["apps"]})),
        "get_screen_size" => ok(json!({"width": 1280, "height": 800})),
        "get_cursor_position" => ok(state["cursor"].clone()),
        "get_window_state" => {
            let window = state["windows"]
                .as_array()
                .unwrap()
                .iter()
                .find(|w| w["window_id"] == args["window_id"]);
            let Some(window) = window else {
                return Some(
                    json!({"isError": true, "content": [{"type": "text", "text": "gone"}]}),
                );
            };
            let content = &window["content"];
            let mut data = json!({"app_name": window["app_name"], "window_title": window["title"],
                "window_bounds": window["bounds"], "elements": [], "observations": [],
                "url": content["url"]});
            if args["include_accessibility_tree"] != false {
                *snapshot += 1;
                let rows = content["elements"].as_array().cloned().unwrap_or_default();
                let rows: Vec<Value> = rows
                    .into_iter()
                    .enumerate()
                    .map(|(i, mut row)| {
                        row["element_index"] = json!(i);
                        row["element_token"] = json!(format!("s{snapshot}:{i}"));
                        row
                    })
                    .collect();
                // `cut`: the reads, by number, that ran out of time.
                let cut = &content["cut"][snapshot.to_string().as_str()];
                if let Some(keep) = cut.as_u64() {
                    data["truncated"] = json!(true);
                    data["elements_complete"] = json!(false);
                    data["elements"] = json!(rows[..keep as usize]);
                } else {
                    data["elements"] = json!(rows);
                }
                data["observations"] = content["observations"].clone();
            }
            let mut out = Vec::new();
            if args["include_screenshot"] != false {
                let png = picture(content["black"].as_u64().unwrap_or(0) as usize);
                use base64::Engine;
                let data = base64::engine::general_purpose::STANDARD.encode(png);
                out.push(json!({"type": "image", "mimeType": "image/png", "data": data}));
            }
            Some(json!({"content": out, "structuredContent": data}))
        }
        "start_recording" => {
            let out = PathBuf::from(args["output_dir"].as_str().unwrap());
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
            let session = json!({"started_at_unix_ms": now.unwrap().as_millis() as u64});
            std::fs::write(out.join("session.json"), session.to_string()).unwrap();
            std::fs::write(out.join("recording.mp4"), "the whole display").unwrap();
            if dir.join("slow").exists() {
                std::thread::sleep(std::time::Duration::from_millis(600));
            }
            ok(json!({"recording": true}))
        }
        "type_text" => {
            // The real one keeps what was typed beside its video.
            for run in std::fs::read_dir(dir.join("runs")).unwrap().flatten() {
                let turn = run.path().join(".recording/turn-00001");
                if turn.parent().unwrap().is_dir() {
                    std::fs::create_dir_all(&turn).unwrap();
                    std::fs::write(turn.join("action.json"), args.to_string()).unwrap();
                }
            }
            let effect = state["effect"][tool].as_str();
            ok(json!({"effect": effect.unwrap_or("confirmed")}))
        }
        "launch_app" => ok(json!({"pid": 77})),
        _ => {
            let effect = state["effect"][tool].as_str();
            ok(json!({"effect": effect.unwrap_or("unverifiable")}))
        }
    }
}

/// White, 200x100, with a black block of this size.
fn picture(black: usize) -> Vec<u8> {
    let (w, h) = (200, 100);
    let mut pixels = vec![255u8; w * h];
    for y in 0..black.min(h) {
        pixels[y * w..y * w + black.min(w)].fill(0);
    }
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, w as u32, h as u32);
    encoder.set_color(png::ColorType::Grayscale);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&pixels).unwrap();
    writer.finish().unwrap();
    out
}

/// One window at 100,100 in 200x100 points, as many as its picture has pixels.
pub fn window(id: u64, app: &str, title: &str, elements: Value, black: u32) -> Value {
    json!({"window_id": id, "pid": 77, "app_name": app, "title": title, "is_on_screen": true,
           "z_index": id, "bounds": {"x": 100, "y": 100, "width": 200, "height": 100},
           "content": {"elements": elements, "observations": [], "black": black}})
}

/// A control in a column: the first at 100,100, each 20 high.
pub fn control(role: &str, label: &str, i: u32) -> Value {
    json!({"role": role, "label": label, "enabled": true,
           "frame": {"x": 100, "y": 100 + 20 * i, "w": 100, "h": 20}})
}

pub struct Screen {
    pub dir: tempfile::TempDir,
}

impl Screen {
    pub fn new(state: Value) -> Screen {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("runs")).unwrap();
        let script = format!(
            "#!/bin/sh\n{DIR}='{}' exec '{}' --exact fake_driver_main --nocapture\n",
            dir.path().display(),
            std::env::current_exe().unwrap().display()
        );
        for (name, text) in [
            ("driver", script.as_str()),
            // `-i in ... out`
            (
                "ffmpeg",
                "#!/bin/sh\nfor last; do :; done\necho \"$@\" > \"$last\"\n",
            ),
        ] {
            let path = dir.path().join(name);
            std::fs::write(&path, text).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let screen = Screen { dir };
        screen.show(state);
        screen
    }

    pub fn show(&self, state: Value) {
        let tmp = self.dir.path().join("state.tmp");
        std::fs::write(&tmp, state.to_string()).unwrap();
        std::fs::rename(tmp, self.dir.path().join("state.json")).unwrap();
    }

    pub fn config(&self, mode: Mode, planner: PlannerConfig) -> ActConfig {
        let mut config = ActConfig::new(mode, planner);
        config.runs_dir = self.dir.path().join("runs");
        config.driver.path = Some(self.dir.path().join("driver"));
        config.driver.install_dir = Some(self.dir.path().join("computer/driver"));
        config.ffmpeg = Some(self.dir.path().join("ffmpeg"));
        config
    }

    pub fn script(&self, mode: Mode, replies: &[&str]) -> ActConfig {
        let replies = replies.iter().map(|r| r.to_string()).collect();
        self.config(mode, PlannerConfig::Scripted(replies))
    }

    /// Every driver call so far.
    /// The recording takes a while to begin.
    pub fn starts_slowly(&self) {
        std::fs::write(self.dir.path().join("slow"), "").unwrap();
    }

    pub fn calls(&self) -> Vec<(String, Value)> {
        let text = std::fs::read_to_string(self.dir.path().join("calls.jsonl")).unwrap_or_default();
        text.lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .map(|v| (v["tool"].as_str().unwrap().to_string(), v["args"].clone()))
            .collect()
    }

    /// Only the ones that change something.
    pub fn acts(&self) -> Vec<(String, Value)> {
        let mut calls = self.calls();
        calls.retain(|(tool, _)| {
            let acting = [
                "click",
                "drag",
                "type_text",
                "press_key",
                "hotkey",
                "scroll",
                "launch_app",
                "bring_to_front",
            ];
            acting.contains(&tool.as_str())
        });
        calls
    }
}

/// Everything until the end, answering every question the same way.
pub async fn collect(
    handle: &ActHandle,
    events: &mut UnboundedReceiver<ActEvent>,
    answer: Option<bool>,
) -> Vec<ActEvent> {
    let mut seen = Vec::new();
    let all = async {
        while let Some(event) = events.recv().await {
            if let (ActEvent::Confirm { id, .. }, Some(answer)) = (&event, answer) {
                assert!(handle.answer(id, answer));
            }
            seen.push(event);
        }
    };
    tokio::time::timeout(Duration::from_secs(60), all)
        .await
        .expect("the run ends");
    assert!(seen.last().is_some_and(ActEvent::is_last), "{seen:#?}");
    seen
}

/// `press done`, `type refused: why`, one per finished step.
pub fn steps(events: &[ActEvent]) -> Vec<String> {
    use clipy_local_act::StepStatus::{Running, Waiting};
    events
        .iter()
        .filter_map(|e| match e {
            ActEvent::Step {
                action,
                status,
                note,
                ..
            } if !matches!(status, Running | Waiting) => {
                let note = note.as_ref().map_or(String::new(), |n| format!(": {n}"));
                Some(format!("{action} {status:?}{note}").to_lowercase())
            }
            _ => None,
        })
        .collect()
}

/// A model endpoint that streams what `answer` returns for each request:
/// a pause in milliseconds, then the text after it.
pub fn endpoint(mut answer: impl FnMut(&Value) -> Vec<(u64, String)> + Send + 'static) -> String {
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", server.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in server.incoming() {
            let mut stream = stream.unwrap();
            let mut data = Vec::new();
            let mut buf = [0; 65536];
            let body = loop {
                let n = stream.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    break None;
                }
                data.extend_from_slice(&buf[..n]);
                let Some(end) = data.windows(4).position(|w| w == b"\r\n\r\n") else {
                    continue;
                };
                let head = String::from_utf8_lossy(&data[..end]).to_lowercase();
                if !head.starts_with("post") {
                    break None;
                }
                let length: usize = head
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length: "))
                    .map_or(0, |n| n.trim().parse().unwrap());
                if data.len() >= end + 4 + length {
                    break Some(data[end + 4..].to_vec());
                }
            };
            let Some(body) = body else {
                let _ = stream
                    .write_all(b"HTTP/1.1 404 x\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
                continue;
            };
            let reply = answer(&serde_json::from_slice(&body).unwrap());
            let _ = stream.write_all(
                b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n",
            );
            for (pause, text) in reply {
                std::thread::sleep(Duration::from_millis(pause));
                let event = json!({"choices": [{"delta": {"content": text}}]});
                let _ = stream.write_all(format!("data: {event}\n\n").as_bytes());
            }
            let _ = stream.write_all(
                b"data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
            );
        }
    });
    url
}

pub fn openai(url: &str) -> PlannerConfig {
    let provider =
        ProviderConfig::from_preset(Preset::Custom, Some("test-key"), Some("test"), Some(url));
    PlannerConfig::OpenAi {
        provider: provider.unwrap(),
        vision: true,
    }
}
