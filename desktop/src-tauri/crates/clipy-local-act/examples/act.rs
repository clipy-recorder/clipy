//! One task from the terminal, with the events printed as JSON lines.
//!
//! ```sh
//! cargo run --example act -- [background|preview|drive|guide] [claude|codex] "task" [pid]
//! cargo run --example act -- install
//! ```
//!
//! Asks on the terminal before anything that needs a yes. Enter in a guide
//! means "I did it". The runs go to a folder in the temporary directory.

use clipy_local_act::{
    driver, start, ActConfig, ActEvent, DriverConfig, Mode, PlannerConfig, WindowRef,
};
use std::io::BufRead;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args == ["install"] {
        let config = DriverConfig::default();
        let path = driver::install(&config, |p| println!("{p:?}")).await;
        return println!("{path:?}\n{:?}", driver::status(&config));
    }
    let (mode, planner, task) = match args.as_slice() {
        [mode, planner, task, ..] => (mode.as_str(), planner.as_str(), task.clone()),
        _ => panic!("usage: act MODE PLANNER TASK [PID]"),
    };
    let mode = match mode {
        "preview" => Mode::Preview,
        "background" => Mode::Background,
        "drive" => Mode::Drive,
        "guide" => Mode::Guide,
        other => panic!("no mode {other}"),
    };
    let planner = match planner {
        "claude" => PlannerConfig::ClaudeCli {
            path: None,
            model: std::env::var("ACT_MODEL").ok(),
        },
        "codex" => PlannerConfig::CodexCli {
            path: None,
            model: None,
        },
        other => panic!("no planner {other}"),
    };
    let mut config = ActConfig::new(mode, planner);
    config.runs_dir = std::env::temp_dir().join("clipy-act-example");
    config.may_come_forward = std::env::var_os("ACT_FORWARD").is_some();
    config.system_open = true;
    config.auto = std::env::var_os("ACT_ASK").is_none();
    config.focus = args.get(3).map(|pid| WindowRef {
        pid: pid.parse().expect("a process id"),
        window_id: None,
        app: None,
        title: None,
    });

    let (lines, mut typed) = tokio::sync::mpsc::unbounded_channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            let _ = lines.send(line);
        }
    });
    // As in the app, where the driver and the model start while the person
    // still talks.
    let (handle, mut events) = if std::env::var_os("ACT_PREPARE").is_some() {
        let prepared = clipy_local_act::prepare(config.clone());
        tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
        println!("--- the task is known now");
        prepared.start(task, config)
    } else {
        start(task, config)
    };
    let mut asked = None;
    loop {
        tokio::select! {
            event = events.recv() => {
                let Some(event) = event else { break };
                println!("{}", serde_json::to_string(&event).unwrap());
                match event {
                    ActEvent::Confirm { id, .. } => {
                        println!("Allow it? y or n");
                        asked = Some(id);
                    }
                    ActEvent::ConfirmClosed { .. } => asked = None,
                    _ => {}
                }
            }
            Some(line) = typed.recv() => match asked.take() {
                Some(id) => {
                    handle.answer(&id, line.trim().eq_ignore_ascii_case("y"));
                }
                None if line.trim() == "stop" => handle.stop(),
                None => handle.resume(),
            },
            _ = tokio::signal::ctrl_c() => handle.stop(),
        }
    }
}
