//! The sound and the screen, turned by stand-ins for the system's programs.
//! What "again" repeats is one for the whole program, so these take turns and
//! have a file of their own.
#![cfg(any(target_os = "linux", target_os = "macos"))]

mod common;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use clipy_local_act::{open_ahead, start, ActConfig, ActEvent, Mode, Outcome, WindowRef};
use common::{collect, control, steps, window, Screen};
use serde_json::{json, Value};
use tokio::sync::{Mutex, MutexGuard};

static TURN: Mutex<()> = Mutex::const_new(());

#[test]
fn fake_driver_main() {
    common::fake_driver_main();
}

/// Keeps the volume in a file and prints it the way the system's own does.
#[cfg(target_os = "linux")]
const SOUND: (&str, &str) = (
    "wpctl",
    r#"case "$1" in
get-volume) if [ "$(cat muted)" = 1 ]; then m=" [MUTED]"; fi
  echo "Volume: $(cat volume)$m";;
set-volume) echo "$3" > volume;;
set-mute) echo "$3" > muted;;
*) exit 2;;
esac"#,
);
#[cfg(target_os = "macos")]
const SOUND: (&str, &str) = (
    "osascript",
    r#"case "$*" in
*"output muted true"*) echo 1 > muted;;
*"output muted false"*) echo 0 > muted;;
*"set volume output volume"*) for n; do :; done; printf '%d.%02d\n' $((n/100)) $((n%100)) > volume;;
esac
if [ "$(cat muted)" = 1 ]; then m=true; else m=false; fi
v=$(sed 's/^\([0-9]\)\.0*\(.\)/\1\2/;s/^0*\(.\)/\1/' volume)
echo "output volume:$v, input volume:75, alert volume:100, output muted:$m""#,
);

struct Computer {
    screen: Screen,
    programs: PathBuf,
    _turn: MutexGuard<'static, ()>,
}

impl Computer {
    /// With `app` in front, sound at 40% and no brightness to turn.
    async fn new(app: &str, title: &str) -> Computer {
        let turn = TURN.lock().await;
        let rows = json!([control("push button", "Next", 0)]);
        let screen = Screen::new(json!({"windows": [window(5, app, title, rows, 0)]}));
        let programs = screen.dir.path().join("programs");
        std::fs::create_dir(&programs).unwrap();
        let computer = Computer {
            screen,
            programs,
            _turn: turn,
        };
        computer.write("volume", "0.40\n");
        computer.write("muted", "0\n");
        computer.program(SOUND.0, SOUND.1);
        computer
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.programs.join(name), text).unwrap();
    }

    /// A script that notes how it was called and works in its own folder.
    fn program(&self, name: &str, script: &str) {
        use std::os::unix::fs::PermissionsExt;
        let dir = self.programs.display();
        let text =
            format!("#!/bin/sh\ncd '{dir}' || exit 1\necho \"{name} $*\" >> log\n{script}\n");
        self.write(name, &text);
        let path = self.programs.join(name);
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn read(&self, name: &str) -> String {
        let text = std::fs::read_to_string(self.programs.join(name)).unwrap_or_default();
        text.trim().to_string()
    }

    fn config(&self, mode: Mode, replies: &[&str]) -> ActConfig {
        let mut config = self.screen.script(mode, replies);
        config.system_open = true;
        config.auto = true;
        config.programs = Some(self.programs.clone());
        config
    }

    async fn run(&self, task: &str, config: ActConfig) -> Vec<ActEvent> {
        let (handle, mut events) = start(task.into(), config);
        collect(&handle, &mut events, None).await
    }

    async fn does(&self, task: &str) -> (Outcome, String) {
        finished(&self.run(task, self.config(Mode::Background, &[])).await)
    }
}

fn finished(events: &[ActEvent]) -> (Outcome, String) {
    match events.last() {
        Some(ActEvent::Finished {
            outcome, summary, ..
        }) => (*outcome, summary.clone()),
        other => panic!("{other:#?}\n{:#?}", steps(events)),
    }
}

fn file(dir: &Path, name: &str) -> String {
    std::fs::read_to_string(dir.join(name)).unwrap()
}

#[tokio::test]
async fn the_volume_is_turned_without_a_driver_or_a_model() {
    let computer = Computer::new("Notes", "Shopping").await;
    let done = |said: &str| (Outcome::Done, said.to_string());
    let mut config = computer.config(Mode::Background, &[]);
    // Said a second ago.
    config.said_at = Instant::now().checked_sub(Duration::from_secs(1));
    let seen = computer.run("Turn the volume up.", config).await;
    assert_eq!(finished(&seen), done("Volume 50%."));
    assert_eq!(steps(&seen), ["volume done"]);
    assert_eq!(seen.len(), 3);
    assert_eq!(computer.read("volume"), "0.50");
    // The run is on record like any other.
    let Some(ActEvent::Finished { run_dir, .. }) = seen.last() else {
        panic!()
    };
    let run: Value = serde_json::from_str(&file(run_dir, "run.json")).unwrap();
    assert_eq!(
        (&run["status"], &run["summary"]),
        (&json!("done"), &json!("Volume 50%."))
    );
    let since = |what: &str| run["timings"][what].as_u64().unwrap();
    assert!(since("saidToStartMs") >= 1_000 && since("saidToActMs") >= since("saidToStartMs"));
    let step: Value = serde_json::from_str(file(run_dir, "steps.jsonl").trim()).unwrap();
    assert_eq!(
        (&step["action"], &step["verdict"], &step["note"]),
        (
            &json!("volume"),
            &json!("confirmed"),
            &json!("Turn the volume up")
        )
    );

    assert_eq!(computer.does("again").await, done("Volume 60%."));
    assert_eq!(computer.does("More.").await, done("Volume 70%."));
    assert_eq!(computer.does("a bit quieter").await, done("Volume 65%."));
    assert_eq!(computer.does("volume 30").await, done("Volume 30%."));
    assert_eq!(computer.does("mute the sound").await, done("Sound muted."));
    assert_eq!(
        computer.does("volume down").await,
        done("Volume 20%, still muted.")
    );
    // Louder is meant to be heard.
    assert_eq!(computer.does("louder").await, done("Volume 30%."));
    assert_eq!(computer.read("muted"), "0");
    assert!(computer.screen.calls().is_empty(), "no driver");
}

#[tokio::test]
async fn again_does_not_repeat_a_number_or_a_mute() {
    let computer = Computer::new("Notes", "Shopping").await;
    for task in ["volume 30", "mute the sound"] {
        computer.does("volume up").await;
        computer.does(task).await;
        let log = computer.read("log");
        let config = computer.config(Mode::Background, &["done \"What?\""]);
        let seen = computer.run("again", config).await;
        assert_eq!(finished(&seen).1, "What?", "{task}");
        assert_eq!(computer.read("log"), log, "{task}");
    }
    // A scroll in between is what "again" means then.
    computer.does("volume up").await;
    let log = computer.read("log");
    for task in ["scroll down", "again"] {
        assert_eq!(computer.does(task).await.1, "Done.");
    }
    assert_eq!(computer.screen.acts().len(), 2);
    assert_eq!(computer.read("log"), log);
}

#[tokio::test]
async fn mute_alone_is_the_sound_unless_a_call_is_in_front() {
    let computer = Computer::new("Notes", "Shopping").await;
    let config = computer.config(Mode::Background, &[]);
    let seen = computer.run("Mute.", config).await;
    assert_eq!(finished(&seen), (Outcome::Done, "Sound muted.".into()));
    assert_eq!(steps(&seen), ["volume done"]);
    assert!(!seen.contains(&ActEvent::Thinking));
    // It had to look which app that is, and touched nothing there.
    assert!(!computer.screen.calls().is_empty());
    assert!(computer.screen.acts().is_empty());
    // Known from the start, it does not even look.
    let calls = computer.screen.calls().len();
    let mut config = computer.config(Mode::Background, &[]);
    config.focus = Some(WindowRef {
        pid: 77,
        window_id: Some(5),
        app: Some("Notes".into()),
        title: Some("Shopping".into()),
    });
    let seen = computer.run("unmute", config).await;
    assert_eq!(finished(&seen).1, "Sound on, volume 40%.");
    assert_eq!(computer.screen.calls().len(), calls);
    drop(computer);

    for (app, title) in [
        ("zoom.us", "Zoom Meeting"),
        ("Google Chrome", "Meet - abc-defg-hij"),
    ] {
        let computer = Computer::new(app, title).await;
        let config = computer.config(Mode::Background, &["done \"Muted you.\""]);
        let seen = computer.run("mute", config).await;
        assert_eq!(finished(&seen).1, "Muted you.");
        assert!(seen.contains(&ActEvent::Thinking));
        assert_eq!(
            (computer.read("muted"), computer.read("log")),
            ("0".into(), String::new())
        );
    }
}

#[tokio::test]
async fn a_preview_and_a_guide_leave_the_sound_alone() {
    let computer = Computer::new("Notes", "Shopping").await;
    for task in ["volume up", "mute"] {
        let seen = computer
            .run(task, computer.config(Mode::Preview, &[]))
            .await;
        let summary = "Nothing was done. 1 steps planned.";
        assert_eq!(finished(&seen), (Outcome::Done, summary.into()), "{task}");
        assert_eq!(steps(&seen), ["volume planned"]);
        let config = computer.config(Mode::Guide, &["done \"It is up there.\""]);
        let seen = computer.run(task, config).await;
        assert_eq!(finished(&seen).1, "It is up there.");
        assert!(seen.contains(&ActEvent::Thinking));
    }
    // Neither does a run whose system settings are asked about.
    let mut config = computer.config(Mode::Background, &["done \"Asked.\""]);
    config.auto = false;
    assert_eq!(
        finished(&computer.run("volume up", config).await).1,
        "Asked."
    );
    // And nothing happens before the person has let go of the key.
    let config = computer.config(Mode::Background, &[]);
    assert!(!open_ahead("volume up", &config).await);
    assert!(!open_ahead("mute the sound", &config).await);
    assert_eq!(computer.read("log"), "");
}

/// The message a run failed with.
fn failed(events: &[ActEvent]) -> String {
    match events.last() {
        Some(ActEvent::Failed { message, .. }) => message.clone(),
        other => panic!("{other:#?}"),
    }
}

#[tokio::test]
async fn what_cannot_be_turned_is_said_plainly() {
    let computer = Computer::new("Notes", "Shopping").await;
    let config = || computer.config(Mode::Background, &[]);
    let seen = computer.run("make the screen brighter", config()).await;
    let why = "This screen's brightness cannot be changed from here.";
    assert_eq!(failed(&seen), why);
    assert_eq!(
        steps(&seen),
        [format!("brightness failed: {why}").to_lowercase()]
    );
    // The same after a look at the window.
    let seen = computer.run("brighter", config()).await;
    assert_eq!(failed(&seen), why);

    // It says it worked, and the sound is still on.
    computer.program(
        SOUND.0,
        "echo 'Volume: 0.40'; echo 'output volume:40, output muted:false'",
    );
    let seen = computer.run("mute the sound", config()).await;
    assert_eq!(failed(&seen), "The volume cannot be changed from here.");
    computer.program(SOUND.0, "exit 1");
    let seen = computer.run("volume up", config()).await;
    assert_eq!(failed(&seen), "The volume cannot be changed from here.");
    // One that failed is not what "again" means.
    let config = computer.config(Mode::Background, &["done \"What?\""]);
    assert_eq!(finished(&computer.run("again", config).await).1, "What?");
}

#[tokio::test]
async fn a_program_that_hangs_ends_and_so_does_a_stop() {
    let computer = Computer::new("Notes", "Shopping").await;
    computer.program(SOUND.0, "exec sleep 60");
    let since = std::time::Instant::now();
    let config = computer.config(Mode::Background, &[]);
    let seen = computer.run("volume up", config).await;
    assert_eq!(failed(&seen), "The volume cannot be changed from here.");
    assert!(since.elapsed().as_secs() < 12);

    let since = std::time::Instant::now();
    let config = computer.config(Mode::Background, &[]);
    let (handle, mut events) = start("volume up".into(), config);
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    handle.stop();
    let seen = collect(&handle, &mut events, None).await;
    assert_eq!(finished(&seen).0, Outcome::Stopped);
    assert!(since.elapsed().as_secs() < 3);
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;

    #[tokio::test]
    async fn the_next_program_is_asked_when_one_cannot() {
        let computer = Computer::new("Notes", "Shopping").await;
        computer.program("wpctl", "echo 'Could not connect to PipeWire' >&2; exit 1");
        computer.program(
            "pactl",
            r#"case "$1" in
get-sink-volume) echo "Volume: front-left: 26214 /  $(cat volume)% / -23.88 dB";;
get-sink-mute) echo "Mute: no";;
set-sink-volume) echo "${3%\%}" > volume;;
esac"#,
        );
        computer.write("volume", "40\n");
        assert_eq!(computer.does("volume up a bit").await.1, "Volume 45%.");
        std::fs::remove_file(computer.programs.join("wpctl")).unwrap();
        std::fs::remove_file(computer.programs.join("pactl")).unwrap();
        computer.program(
            "amixer",
            r#"[ "$1" = sset ] && echo "${3%\%}" > volume
echo "  Mono: Playback 87 [$(cat volume)%] [on]""#,
        );
        assert_eq!(
            computer.does("set the volume to ten").await.1,
            "Volume 10%."
        );
    }

    #[tokio::test]
    async fn the_screen_is_dimmed_in_its_own_steps() {
        let computer = Computer::new("Notes", "Shopping").await;
        computer.program(
            "brightnessctl",
            r#"[ "$4" = set ] && echo "$5" > light
echo "intel_backlight,backlight,$(cat light),?%,19200""#,
        );
        computer.write("light", "9600\n");
        assert_eq!(computer.does("dim the screen").await.1, "Brightness 40%.");
        assert_eq!(computer.read("light"), "7680");
        assert_eq!(computer.does("again").await.1, "Brightness 30%.");
        assert_eq!(computer.does("brightness 80").await.1, "Brightness 80%.");
        std::fs::remove_file(computer.programs.join("brightnessctl")).unwrap();
        computer.program(
            "gdbus",
            r#"case "$8" in
*.Set) n=${11#<int32 }; echo "${n%>}" > light; echo "()";;
*.Get) echo "(<$(cat light)>,)";;
esac"#,
        );
        computer.write("light", "50\n");
        assert_eq!(computer.does("brighter").await.1, "Brightness 60%.");
        // GNOME says -1 where there is no screen it can dim.
        computer.write("light", "-1\n");
        let config = computer.config(Mode::Background, &[]);
        let seen = computer.run("brightness up", config).await;
        assert_eq!(
            failed(&seen),
            "This screen's brightness cannot be changed from here."
        );
    }
}
