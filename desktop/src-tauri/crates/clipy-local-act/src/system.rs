//! The computer's own sound and screen brightness: "volume up", "mute",
//! "set the brightness to 50". No window is needed for these, so there is no
//! driver, no model and no video. A phrase matches whole or not at all.
//!
//! Only fixed programs in the system's own folders are started, and of the
//! task's words only a number from 0 to 100 ever reaches one.
//!
//! The list of what can be turned and the size of a step are derived from
//! jevdrive (MIT, Copyright (c) 2026 Samarth Saxena),
//! <https://github.com/awesamarth/jevdrive> at commit
//! 5280813c836b595ddde4550ba23e6fa755d7107d, `src/voice/planner.ts`. See
//! NOTICE.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;

use crate::config::{ActConfig, Mode};
use crate::instant;

/// All of it, whatever is tried.
const TIMEOUT: Duration = Duration::from_secs(10);
/// One program, so that one that hangs leaves time for the next.
const ANSWER: Duration = Duration::from_secs(3);
const STEP: u32 = 10;
const SMALL_STEP: u32 = 5;
const LARGE_STEP: u32 = 25;
/// A screen turned down step by step must stay readable.
const DIMMEST: u32 = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Dial {
    Volume,
    Brightness,
}

/// Numbers are in percent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Turn {
    Up(u32),
    Down(u32),
    To(u32),
    Mute,
    Unmute,
}

/// One thing to do to the sound or the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SystemCommand {
    dial: Dial,
    turn: Turn,
}

/// Where a dial stands, in its own units.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Level {
    now: u32,
    max: u32,
    muted: bool,
}

impl Level {
    fn percent(self) -> u32 {
        (self.now * 100 + self.max / 2) / self.max.max(1)
    }
}

// ---------------------------------------------------------------------------
// The words
// ---------------------------------------------------------------------------

const VOLUME: &str = r"(?:(?:the|my) )?(?:(?:system|computer|laptop|mac|pc|speaker|sound|audio|master)(?:'s)? )?volume";
const SOUND: &str =
    r"(?:(?:the|my) )?(?:(?:system|computer|laptop|mac|pc)(?:'s)? )?(?:sound|audio)";
const BRIGHTNESS: &str =
    r"(?:(?:the|my) )?(?:(?:screen|display|monitor|computer|laptop|mac|pc)(?:'s)? )?brightness";
const SCREEN: &str = r"(?:the|my|this) (?:screen|display)";
/// Any words here: `percent` says whether they are a number.
const NUMBER: &str = r"[a-z0-9 -]+?(?: ?%)?";
const HOW: &str =
    r"a bit|a little|a little bit|slightly|a lot|much|more|all the way|(?:by )?NUMBER";

fn re(pattern: &str) -> Regex {
    let pattern = pattern
        .replace("VOLUME", VOLUME)
        .replace("SOUND", SOUND)
        .replace("BRIGHTNESS", BRIGHTNESS)
        .replace("SCREEN", SCREEN)
        .replace("HOW", HOW)
        .replace("NUMBER", NUMBER);
    Regex::new(&format!("^(?:{pattern})$")).expect("a valid pattern")
}

/// "Turn the volume up a bit", "volume up", "turn it all the way down".
static STEPS: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?:turn )?(?<what>VOLUME|SOUND|BRIGHTNESS)(?: (?<first>all the way))? (?<way>up|down)(?: (?<how>HOW))?|turn (?<it>it)(?: (?<first2>all the way))? (?<way2>up|down)(?: (?<how2>HOW))?",
    )
});
/// "Turn up the volume", "lower the brightness by 20 percent".
static STEPS_FIRST: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?<way>turn up|turn down|increase|raise|lower|decrease|reduce) (?<what>VOLUME|SOUND|BRIGHTNESS)(?: (?<how>HOW))?",
    )
});
/// "Louder", "make the screen a bit brighter", "dim the screen".
static WORDS: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?:make (?<screen>SCREEN) )?(?:(?<first>a bit|a little|a little bit|slightly|a lot|much) )?(?<way>louder|quieter|brighter|dimmer|darker)(?: (?<how>a bit|a little|a lot))?|(?<way2>brighten|dim) (?<screen2>SCREEN)(?: (?<how2>a bit|a little|a lot))?",
    )
});
/// "Set the volume to 30", "volume 30", "turn the brightness down to 20%".
static TO: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?:(?:set|turn|put|bring|change) )?(?<what>VOLUME|BRIGHTNESS)(?: level)?(?:(?: up| down)? to| at)? (?<n>NUMBER)|(?:turn up|turn down|increase|raise|lower|decrease|reduce) (?<what2>VOLUME|BRIGHTNESS) to (?<n2>NUMBER)",
    )
});
static MUTE: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?<not>un)?mute(?: (?<what>(?:(?:the|my) )?(?:system |computer |computer's )?(?:sound|volume|speakers?)|(?:the|my|this) (?:computer|laptop|mac|pc)))?|turn (?<off>off|on|back on) the (?:sound|volume)|turn the (?:sound|volume) (?<off2>off|on|back on)",
    )
});

/// Apps with a microphone or a call of their own to mute. Web pages count by
/// their title, "Meet - abc-defg-hij".
static CALLS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(?:zoom|teams|meet|meeting|call|slack|discord|webex|skype|facetime|whatsapp|telegram|signal|messenger|wechat|viber|huddle|jitsi|whereby|gotomeeting|bluejeans|chime|ringcentral|dialpad|aircall|teamspeak|mumble|gather|tuple|phone|riverside|streamyard|zencastr|obs|loom|clipy)\b")
        .expect("a valid pattern")
});
/// Apps where a picture can be brighter, and a track mute.
static EDITORS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(?:photoshop|lightroom|illustrator|affinity|gimp|krita|inkscape|figma|sketch|canva|pixelmator|photomator|capture one|darktable|rawtherapee|photopea|paint|photos|preview|premiere|after effects|final cut|davinci|resolve|imovie|capcut|clipchamp|kdenlive|shotcut|openshot|camtasia|screenflow|descript|blender|logic|garageband|ableton|audacity|audition|reaper|fl studio|pro tools|cubase|clipy)\b")
        .expect("a valid pattern")
});

/// The whole phrase as something to do to the sound or the screen. `front`
/// is the app in front and its window's title, "" when there is none. None
/// there means that nobody knows, and then a word that the app could mean
/// too ("mute" in a call) is not taken.
///
/// "Again" is the last step here, when no other instant command came since.
pub(crate) fn command(task: &str, front: Option<&str>) -> Option<SystemCommand> {
    let (low, _) = instant::plain(task);
    let low = low.replace('\u{2019}', "'");
    if instant::is_repeat(&low) {
        return instant::last_step();
    }
    let front = front.map(str::to_lowercase);
    let not_in = |apps: &[&LazyLock<Regex>]| {
        let front = front.as_deref();
        front.is_some_and(|front| !apps.iter().any(|a| a.is_match(front)))
    };
    let new = |dial, turn| Some(SystemCommand { dial, turn });

    if let Some(found) = MUTE.captures(&low) {
        let bare = low == "mute" || low == "unmute";
        if bare && !not_in(&[&CALLS, &EDITORS]) {
            return None;
        }
        let off = found.name("off").or(found.name("off2"));
        let mutes = match off {
            Some(off) => off.as_str() == "off",
            None => found.name("not").is_none(),
        };
        return new(Dial::Volume, if mutes { Turn::Mute } else { Turn::Unmute });
    }
    if let Some(found) = TO.captures(&low) {
        let n = found.name("n").or(found.name("n2"));
        if let Some(n) = n.and_then(|n| percent(n.as_str())) {
            let what = found.name("what").or(found.name("what2"))?;
            return new(dial(what.as_str()), Turn::To(n));
        }
    }
    if let Some(found) = STEPS.captures(&low).or_else(|| STEPS_FIRST.captures(&low)) {
        let get = |name: &str| found.name(name).map(|m| m.as_str());
        let way = get("way").or(get("way2"))?;
        let how = get("first").or(get("first2"));
        let how = how.or(get("how")).or(get("how2"));
        // "It" is what one hears.
        let dial = get("what").map_or(Dial::Volume, dial);
        let up = way.ends_with("up") || way == "increase" || way == "raise";
        return new(dial, step(up, how)?);
    }
    let found = WORDS.captures(&low)?;
    let get = |name: &str| found.name(name).map(|m| m.as_str());
    let screen = get("screen").or(get("screen2")).is_some();
    let how = get("first").or(get("how")).or(get("how2"));
    let (dial, up) = match get("way").or(get("way2"))? {
        "louder" if !screen => (Dial::Volume, true),
        "quieter" if !screen => (Dial::Volume, false),
        "brighter" | "brighten" => (Dial::Brightness, true),
        "dimmer" | "dim" => (Dial::Brightness, false),
        "darker" if screen => (Dial::Brightness, false),
        _ => return None,
    };
    if dial == Dial::Brightness && !screen && !not_in(&[&EDITORS]) {
        return None;
    }
    new(dial, step(up, how)?)
}

fn dial(what: &str) -> Dial {
    if what.ends_with("brightness") {
        Dial::Brightness
    } else {
        Dial::Volume
    }
}

fn step(up: bool, how: Option<&str>) -> Option<Turn> {
    let by = match how.unwrap_or("") {
        "" | "more" => STEP,
        "a bit" | "a little" | "a little bit" | "slightly" => SMALL_STEP,
        "a lot" | "much" => LARGE_STEP,
        "all the way" => 100,
        n => percent(n.strip_prefix("by ").unwrap_or(n))?,
    };
    Some(if up { Turn::Up(by) } else { Turn::Down(by) })
}

/// "30", "30%", "thirty-five percent", "a hundred", "half". None: not a
/// number from 0 to 100.
fn percent(said: &str) -> Option<u32> {
    let ends = ["%", " percent", " per cent"];
    let end = ends.iter().find_map(|end| said.strip_suffix(end));
    let said = end.unwrap_or(said).trim_end();
    if !said.is_empty() && said.len() <= 3 && said.bytes().all(|b| b.is_ascii_digit()) {
        return said.parse().ok().filter(|n| *n <= 100);
    }
    const SMALL: [&str; 20] = [
        "zero",
        "one",
        "two",
        "three",
        "four",
        "five",
        "six",
        "seven",
        "eight",
        "nine",
        "ten",
        "eleven",
        "twelve",
        "thirteen",
        "fourteen",
        "fifteen",
        "sixteen",
        "seventeen",
        "eighteen",
        "nineteen",
    ];
    const TENS: [&str; 8] = [
        "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
    ];
    let small = |w: &str| SMALL.iter().position(|s| *s == w).map(|n| n as u32);
    let tens = |w: &str| {
        TENS.iter()
            .position(|t| *t == w)
            .map(|n| n as u32 * 10 + 20)
    };
    match said {
        "half" => return Some(50),
        "a hundred" | "one hundred" | "hundred" | "full" | "max" | "maximum" => return Some(100),
        _ => {}
    }
    match said.split([' ', '-']).collect::<Vec<_>>().as_slice() {
        [one] => small(one).or_else(|| tens(one)),
        [ten, one] => Some(tens(ten)? + small(one).filter(|n| (1..10).contains(n))?),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Doing it
// ---------------------------------------------------------------------------

/// Are these phrases for the system in this run? A guide shows how instead,
/// and without `auto` a system setting is asked about like any other.
pub(crate) fn on(config: &ActConfig) -> bool {
    config.system_open && config.auto && config.mode != Mode::Guide
}

impl SystemCommand {
    /// Does it, and says in a sentence where the dial stands now, or why it
    /// could not. Never in a mode that does not act.
    pub(crate) async fn run(self, config: &ActConfig) -> Result<String, String> {
        // Whatever comes of it, "again" no longer means what was before.
        instant::remember_step(None);
        if !on(config) || !config.mode.acts() {
            return Err(self.cannot());
        }
        let turned = self.turned(config.programs.as_deref());
        let level = tokio::time::timeout(TIMEOUT, turned).await.ok().flatten();
        let said = level.and_then(|level| self.said(level));
        if said.is_some() && matches!(self.turn, Turn::Up(_) | Turn::Down(_)) {
            instant::remember_step(Some(self));
        }
        said.ok_or_else(|| self.cannot())
    }

    /// For the run's step list.
    pub(crate) fn action(self) -> &'static str {
        match self.dial {
            Dial::Volume => "volume",
            Dial::Brightness => "brightness",
        }
    }

    pub(crate) fn label(self) -> String {
        let what = self.action();
        match self.turn {
            Turn::Up(_) => format!("Turn the {what} up"),
            Turn::Down(_) => format!("Turn the {what} down"),
            Turn::To(n) => format!("Set the {what} to {n}%"),
            Turn::Mute => "Mute the sound".into(),
            Turn::Unmute => "Unmute the sound".into(),
        }
    }

    /// None: the system took it and did something else.
    fn said(self, level: Level) -> Option<String> {
        let n = level.percent();
        match (self.dial, self.turn) {
            // Not only "Muted": in a call that would be the microphone.
            (_, Turn::Mute) => level.muted.then(|| "Sound muted.".into()),
            (_, Turn::Unmute) => (!level.muted).then(|| format!("Sound on, volume {n}%.")),
            (Dial::Volume, _) if level.muted => Some(format!("Volume {n}%, still muted.")),
            (Dial::Volume, _) => Some(format!("Volume {n}%.")),
            (Dial::Brightness, _) => Some(format!("Brightness {n}%.")),
        }
    }

    fn cannot(self) -> String {
        match self.dial {
            Dial::Volume => "The volume cannot be changed from here.".into(),
            Dial::Brightness => "This screen's brightness cannot be changed from here.".into(),
        }
    }

    /// Where the dial has to go, in its own units.
    fn aim(self, level: Level) -> u32 {
        let n = level.percent();
        let bright = self.dial == Dial::Brightness;
        // At 0 some screens are simply off.
        let least = if bright { 1 } else { 0 };
        let want = match self.turn {
            // Some systems go above 100, and louder must not mean quieter.
            Turn::Up(by) => (n + by).min(100).max(n),
            Turn::Down(by) => {
                let floor = if bright { DIMMEST.min(n) } else { 0 };
                n.saturating_sub(by).max(floor)
            }
            Turn::To(n) => n.max(least),
            Turn::Mute | Turn::Unmute => return level.now,
        };
        let to = (want * level.max + 50) / 100;
        // Some screens have only a few steps, larger than ours.
        let to = match self.turn {
            Turn::Up(_) if to <= level.now && level.now < level.max => level.now + 1,
            Turn::Down(_) if to >= level.now && want < n => level.now.saturating_sub(1),
            _ => to,
        };
        to.max(least)
    }

    /// Sound that is turned up or set is meant to be heard.
    fn mutes(self) -> Option<bool> {
        match (self.dial, self.turn) {
            (Dial::Volume, Turn::Mute) => Some(true),
            (Dial::Volume, Turn::Unmute | Turn::Up(_) | Turn::To(_)) => Some(false),
            _ => None,
        }
    }

    /// Turns it and reads where it is then. `programs`: see `ActConfig`.
    async fn turned(self, programs: Option<&Path>) -> Option<Level> {
        for program in Program::for_dial(self.dial) {
            if let Some(path) = find(program.name, programs) {
                if let Some(level) = program.turn(&path, self).await {
                    return Some(level);
                }
            }
        }
        // Nothing stands in for the rest, which is the real computer.
        if programs.is_some() {
            return None;
        }
        native::turn(self).await
    }
}

/// The system's own folders, never PATH.
const FOLDERS: &[&str] = &[
    "/usr/bin",
    "/bin",
    "/usr/local/bin",
    "/run/current-system/sw/bin",
];

fn find(name: &str, programs: Option<&Path>) -> Option<PathBuf> {
    let folders = match programs {
        Some(folder) => vec![folder.to_path_buf()],
        None => FOLDERS.iter().map(PathBuf::from).collect(),
    };
    let mut paths = folders.into_iter().map(|folder| folder.join(name));
    paths.find(|path| path.is_file())
}

/// A program that reads and turns a dial.
struct Program {
    name: &'static str,
    /// Together these print where the dial stands.
    read: &'static [&'static [&'static str]],
    set: fn(u32) -> Vec<String>,
    mute: fn(bool) -> Vec<String>,
    level: fn(&str) -> Option<Level>,
}

fn words(all: &[&str]) -> Vec<String> {
    all.iter().map(|w| w.to_string()).collect()
}

fn one_or_zero(yes: bool) -> &'static str {
    if yes {
        "1"
    } else {
        "0"
    }
}

/// Standard Additions, which need no permission. The number is an argument
/// of the script, never a part of it.
const OSASCRIPT: Program = Program {
    name: "osascript",
    read: &[&["-e", "get volume settings"]],
    set: |n| {
        let script = [
            "-e",
            "on run argv",
            "-e",
            "set volume output volume ((item 1 of argv) as integer)",
            "-e",
            "get volume settings",
            "-e",
            "end run",
        ];
        let mut args = words(&script);
        args.push(n.to_string());
        args
    },
    mute: |yes| {
        let mute = if yes {
            "set volume output muted true"
        } else {
            "set volume output muted false"
        };
        words(&["-e", mute, "-e", "get volume settings"])
    },
    level: sound_level,
};

const WPCTL: Program = Program {
    name: "wpctl",
    read: &[&["get-volume", "@DEFAULT_AUDIO_SINK@"]],
    set: |n| {
        let n = format!("{}.{:02}", n / 100, n % 100);
        words(&["set-volume", "@DEFAULT_AUDIO_SINK@", &n])
    },
    mute: |yes| words(&["set-mute", "@DEFAULT_AUDIO_SINK@", one_or_zero(yes)]),
    level: sound_level,
};

const PACTL: Program = Program {
    name: "pactl",
    read: &[
        &["get-sink-volume", "@DEFAULT_SINK@"],
        &["get-sink-mute", "@DEFAULT_SINK@"],
    ],
    set: |n| words(&["set-sink-volume", "@DEFAULT_SINK@", &format!("{n}%")]),
    mute: |yes| words(&["set-sink-mute", "@DEFAULT_SINK@", one_or_zero(yes)]),
    level: sound_level,
};

const AMIXER: Program = Program {
    name: "amixer",
    read: &[&["sget", "Master"]],
    set: |n| words(&["sset", "Master", &format!("{n}%")]),
    mute: |yes| words(&["sset", "Master", if yes { "mute" } else { "unmute" }]),
    level: sound_level,
};

/// The class is named, or it takes a keyboard's light where there is no
/// screen to dim.
const BRIGHTNESSCTL: Program = Program {
    name: "brightnessctl",
    read: &[&["-m", "-c", "backlight"]],
    set: |n| words(&["-m", "-c", "backlight", "set", &n.to_string()]),
    mute: |_| Vec::new(),
    level: |out| {
        // intel_backlight,backlight,500,50%,1000
        let fields: Vec<&str> = out.lines().next()?.trim().split(',').collect();
        let [_, "backlight", now, _, max] = fields.as_slice() else {
            return None;
        };
        let (now, max) = (now.parse().ok()?, max.parse().ok()?);
        // A percentage of it has to fit.
        (1..=u32::MAX / 200).contains(&max).then_some(Level {
            now: u32::min(now, max),
            max,
            muted: false,
        })
    },
};

macro_rules! gnome {
    ($method:literal) => {
        [
            "call",
            "--session",
            "--dest",
            "org.gnome.SettingsDaemon.Power",
            "--object-path",
            "/org/gnome/SettingsDaemon/Power",
            "--method",
            concat!("org.freedesktop.DBus.Properties.", $method),
            "org.gnome.SettingsDaemon.Power.Screen",
            "Brightness",
        ]
    };
}

const GDBUS: Program = Program {
    name: "gdbus",
    read: &[&gnome!("Get")],
    set: |n| {
        let mut args = words(&gnome!("Set"));
        args.push(format!("<int32 {n}>"));
        args
    },
    mute: |_| Vec::new(),
    level: |out| {
        // (<40>,), and (<-1>,) without a screen it can dim.
        let n = out.trim().strip_prefix("(<")?.strip_suffix(">,)")?;
        let now = n.parse().ok().filter(|n| *n <= 100)?;
        Some(Level {
            now,
            max: 100,
            muted: false,
        })
    },
};

/// What the sound programs print. A Mac's output without a volume of its own
/// (HDMI) says "missing value", which is none.
fn sound_level(out: &str) -> Option<Level> {
    static PERCENT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?:output volume:|\[| )(\d{1,3})(?:%|,)").expect("a valid pattern")
    });
    static PART: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"Volume: (\d{1,2})\.(\d\d)").expect("a valid pattern"));
    let number = |m: Option<regex::Match>| m?.as_str().parse::<u32>().ok();
    let now = if let Some(found) = PART.captures(out) {
        number(found.get(1))? * 100 + number(found.get(2))?
    } else {
        number(PERCENT.captures(out)?.get(1))?
    };
    let muted = ["[MUTED]", "Mute: yes", "[off]", "output muted:true"];
    Some(Level {
        now,
        max: 100,
        muted: muted.iter().any(|m| out.contains(m)),
    })
}

impl Program {
    /// In the order they are tried.
    fn for_dial(dial: Dial) -> &'static [Program] {
        const MAC: bool = cfg!(target_os = "macos");
        const LINUX: bool = cfg!(target_os = "linux");
        match dial {
            Dial::Volume if MAC => &[OSASCRIPT],
            Dial::Volume if LINUX => &[WPCTL, PACTL, AMIXER],
            Dial::Brightness if LINUX => &[BRIGHTNESSCTL, GDBUS],
            _ => &[],
        }
    }

    async fn turn(&self, path: &Path, command: SystemCommand) -> Option<Level> {
        let level = self.look(path).await?;
        // Some say themselves where the dial is then.
        let mut now = Some(level);
        let to = command.aim(level);
        if to != level.now {
            now = (self.level)(&output(path, &(self.set)(to)).await?);
        }
        if let Some(mute) = command.mutes().filter(|mute| *mute != level.muted) {
            now = (self.level)(&output(path, &(self.mute)(mute)).await?);
        }
        match now {
            Some(level) => Some(level),
            None => self.look(path).await,
        }
    }

    async fn look(&self, path: &Path) -> Option<Level> {
        let mut out = String::new();
        for args in self.read {
            out += &output(path, &words(args)).await?;
        }
        (self.level)(&out)
    }
}

/// What a program prints when it worked.
async fn output(path: &Path, args: &[String]) -> Option<String> {
    let mut command = tokio::process::Command::new(path);
    command
        .args(args)
        // Numbers with a point, and words that are known here.
        .env("LC_ALL", "C")
        // An AppImage's own libraries are not for the system's programs.
        .env_remove("LD_LIBRARY_PATH");
    finished(command, ANSWER).await
}

async fn finished(mut command: tokio::process::Command, within: Duration) -> Option<String> {
    let run = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .output();
    let out = tokio::time::timeout(within, run).await.ok()?.ok()?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    out.status.success().then_some(text)
}

/// Calls into the system can hang too, and a thread cannot be ended, so it is
/// left behind then.
#[cfg(any(target_os = "macos", windows))]
async fn on_a_thread(work: impl FnOnce() -> Option<Level> + Send + 'static) -> Option<Level> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("clipy-system".into())
        .spawn(move || {
            let _ = tx.send(work());
        })
        .ok()?;
    rx.await.ok().flatten()
}

/// Linux has programs for all of it.
#[cfg(not(any(target_os = "macos", windows)))]
mod native {
    use super::*;

    pub(super) async fn turn(_: SystemCommand) -> Option<Level> {
        None
    }
}

/// A Mac's brightness has no public interface. DisplayServices is what the
/// system's own slider uses: it takes a number, says what the display is at,
/// needs no permission and refuses a display it cannot dim. A press of the
/// brightness key could do none of that. It is looked up at run time, so a
/// Mac without it only loses this.
#[cfg(target_os = "macos")]
mod native {
    use super::*;
    use std::ffi::{c_void, CStr};

    const LIBRARY: &CStr =
        c"/System/Library/PrivateFrameworks/DisplayServices.framework/DisplayServices";
    const MAX_DISPLAYS: usize = 16;

    type CanChange = unsafe extern "C" fn(u32) -> u8;
    type Get = unsafe extern "C" fn(u32, *mut f32) -> i32;
    type Set = unsafe extern "C" fn(u32, f32) -> i32;

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGMainDisplayID() -> u32;
        fn CGGetOnlineDisplayList(max: u32, displays: *mut u32, count: *mut u32) -> i32;
    }

    pub(super) async fn turn(command: SystemCommand) -> Option<Level> {
        if command.dial != Dial::Brightness {
            return None;
        }
        on_a_thread(move || dim(command)).await
    }

    /// The main display first, then the ones beside it.
    fn displays() -> Vec<u32> {
        let mut found = [0u32; MAX_DISPLAYS];
        let mut count = 0;
        // SAFETY: the list has room for as many as are asked for.
        let (main, failed) = unsafe {
            (
                CGMainDisplayID(),
                CGGetOnlineDisplayList(MAX_DISPLAYS as u32, found.as_mut_ptr(), &mut count),
            )
        };
        let count = if failed == 0 { count as usize } else { 0 };
        let others = found.into_iter().take(count).filter(|d| *d != main);
        std::iter::once(main).chain(others).collect()
    }

    fn symbol(library: *mut c_void, name: &CStr) -> Option<*mut c_void> {
        // SAFETY: `library` came from `dlopen` and is never closed.
        let found = unsafe { libc::dlsym(library, name.as_ptr()) };
        (!found.is_null()).then_some(found)
    }

    fn dim(command: SystemCommand) -> Option<Level> {
        // SAFETY: a system library by its full path.
        let library = unsafe { libc::dlopen(LIBRARY.as_ptr(), libc::RTLD_LAZY) };
        if library.is_null() {
            return None;
        }
        // SAFETY: the types other open-source tools have called these with
        // for years; no header has them.
        let (can_change, get, set) = unsafe {
            (
                std::mem::transmute::<*mut c_void, CanChange>(symbol(
                    library,
                    c"DisplayServicesCanChangeBrightness",
                )?),
                std::mem::transmute::<*mut c_void, Get>(symbol(
                    library,
                    c"DisplayServicesGetBrightness",
                )?),
                std::mem::transmute::<*mut c_void, Set>(symbol(
                    library,
                    c"DisplayServicesSetBrightness",
                )?),
            )
        };
        let read = |display: u32| {
            let mut now = 0f32;
            // SAFETY: `now` outlives the call.
            let fine = unsafe { get(display, &mut now) } == 0 && now.is_finite();
            fine.then(|| Level {
                now: (now.clamp(0.0, 1.0) * 100.0).round() as u32,
                max: 100,
                muted: false,
            })
        };
        // SAFETY: takes any display's number.
        let dims = |display: &u32| unsafe { can_change(*display) } != 0;
        displays().into_iter().filter(dims).find_map(|display| {
            let to = command.aim(read(display)?) as f32 / 100.0;
            // SAFETY: a display that can be changed, and a number up to 1.
            let set = unsafe { set(display, to) } == 0;
            set.then(|| read(display))?
        })
    }
}

/// Windows: Core Audio for the sound, which can set a number where the volume
/// keys only step, and WMI for a built-in screen.
#[cfg(windows)]
mod native {
    use super::*;
    use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
    use windows::Win32::Media::Audio::{
        eConsole, eRender, IMMDeviceEnumerator, MMDeviceEnumerator,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
    };

    pub(super) async fn turn(command: SystemCommand) -> Option<Level> {
        match command.dial {
            Dial::Volume => {
                on_a_thread(move || {
                    // SAFETY: a thread of its own, and what COM gave out is
                    // gone when `sound` returns.
                    unsafe {
                        CoInitializeEx(None, COINIT_MULTITHREADED).ok().ok()?;
                        let level = sound(command).ok();
                        CoUninitialize();
                        level
                    }
                })
                .await
            }
            Dial::Brightness => {
                let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
                let shell = Path::new(&root).join(POWERSHELL);
                let mut powershell = tokio::process::Command::new(shell);
                powershell
                    .args(powershell_args())
                    .envs(brightness_env(command)?);
                powershell.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
                brightness_level(&finished(powershell, TIMEOUT).await?)
            }
        }
    }

    unsafe fn sound(command: SystemCommand) -> windows::core::Result<Level> {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = devices.GetDefaultAudioEndpoint(eRender, eConsole)?;
        let volume: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
        let read = || -> windows::core::Result<Level> {
            Ok(Level {
                now: (volume.GetMasterVolumeLevelScalar()? * 100.0).round() as u32,
                max: 100,
                muted: volume.GetMute()?.as_bool(),
            })
        };
        let level = read()?;
        let to = command.aim(level);
        if to != level.now {
            volume.SetMasterVolumeLevelScalar(to as f32 / 100.0, std::ptr::null())?;
        }
        if let Some(mute) = command.mutes().filter(|mute| *mute != level.muted) {
            volume.SetMute(mute, std::ptr::null())?;
        }
        read()
    }
}

// The Windows brightness script and what goes in and out of it, here so that
// they are tested on every system.

#[cfg(any(windows, test))]
const POWERSHELL: &str = "System32\\WindowsPowerShell\\v1.0\\powershell.exe";

/// A screen on a cable has no such object, and the script fails then. The
/// number asked for is what counts afterwards: the screen fades there.
#[cfg(any(windows, test))]
const BRIGHTNESS_SCRIPT: &str = "$ErrorActionPreference='Stop';\
    try{\
    $s=Get-CimInstance -Namespace root/WMI -ClassName WmiMonitorBrightness|Where-Object{$_.Active}|Select-Object -First 1;\
    if(-not $s){exit 1};\
    $now=[int]$s.CurrentBrightness;\
    $n=[int]$env:CLIPY_DO_NUMBER;\
    $least=[int]$env:CLIPY_DO_LEAST;\
    if($env:CLIPY_DO_TURN -eq 'up'){$n=$now+$n;if($n -gt 100){$n=100}};\
    if($env:CLIPY_DO_TURN -eq 'down'){$n=$now-$n;if($n -lt $least){$n=$least};if($n -gt $now){$n=$now}};\
    Get-CimInstance -Namespace root/WMI -ClassName WmiMonitorBrightnessMethods|Where-Object{$_.InstanceName -eq $s.InstanceName}|Invoke-CimMethod -MethodName WmiSetBrightness -Arguments @{Timeout=[uint32]1;Brightness=[byte]$n}|Out-Null;\
    $n\
    }catch{exit 1}";

#[cfg(any(windows, test))]
fn powershell_args() -> Vec<String> {
    use base64::Engine;
    let script: Vec<u8> = BRIGHTNESS_SCRIPT
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let script = base64::engine::general_purpose::STANDARD.encode(script);
    let mut args = words(&["-NoProfile", "-NonInteractive", "-EncodedCommand"]);
    args.push(script);
    args
}

/// Starting PowerShell takes a while, so it reads and sets in one go and does
/// the sum in between: `aim`, in percent.
#[cfg(any(windows, test))]
fn brightness_env(command: SystemCommand) -> Option<[(&'static str, String); 3]> {
    let (turn, n) = match command.turn {
        Turn::Up(by) => ("up", by),
        Turn::Down(by) => ("down", by),
        Turn::To(n) => ("to", n.max(1)),
        Turn::Mute | Turn::Unmute => return None,
    };
    Some([
        ("CLIPY_DO_TURN", turn.into()),
        ("CLIPY_DO_NUMBER", n.to_string()),
        ("CLIPY_DO_LEAST", DIMMEST.to_string()),
    ])
}

#[cfg(any(windows, test))]
fn brightness_level(out: &str) -> Option<Level> {
    let now = out.trim().parse().ok().filter(|n| *n <= 100)?;
    Some(Level {
        now,
        max: 100,
        muted: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "volume up 10", with nothing known about the app in front.
    fn said(task: &str) -> Option<String> {
        with(task, None)
    }

    fn with(task: &str, front: Option<&str>) -> Option<String> {
        let command = command(task, front)?;
        let turn = match command.turn {
            Turn::Up(n) => format!("up {n}"),
            Turn::Down(n) => format!("down {n}"),
            Turn::To(n) => format!("to {n}"),
            Turn::Mute => "mute".into(),
            Turn::Unmute => "unmute".into(),
        };
        Some(format!("{} {turn}", command.action()))
    }

    #[test]
    fn the_sound_and_the_screen_are_turned_by_these_words() {
        for (task, wanted) in [
            ("Volume up.", "volume up 10"),
            ("volume down", "volume down 10"),
            ("Turn the volume up a bit", "volume up 5"),
            ("turn the volume down a lot, please", "volume down 25"),
            ("Hey Clipy, turn up the volume", "volume up 10"),
            ("can you turn the sound down a little", "volume down 5"),
            ("turn it up", "volume up 10"),
            ("Turn it down a bit.", "volume down 5"),
            ("turn it all the way down", "volume down 100"),
            ("raise the volume by 20 percent", "volume up 20"),
            ("volume up 30", "volume up 30"),
            ("lower the volume 15", "volume down 15"),
            ("louder", "volume up 10"),
            ("a bit quieter", "volume down 5"),
            ("Set the volume to 30", "volume to 30"),
            ("set the volume to 30%", "volume to 30"),
            ("Set the volume to thirty-five percent.", "volume to 35"),
            ("volume 30", "volume to 30"),
            ("volume to max", "volume to 100"),
            ("turn the volume down to 20 %", "volume to 20"),
            ("turn up the volume to fifty", "volume to 50"),
            ("lower the volume to 0", "volume to 0"),
            (
                "set the computer\u{2019}s volume to a hundred",
                "volume to 100",
            ),
            ("mute the sound", "volume mute"),
            ("mute my computer", "volume mute"),
            ("unmute the sound", "volume unmute"),
            ("turn off the sound", "volume mute"),
            ("turn the sound back on", "volume unmute"),
            ("Brightness up", "brightness up 10"),
            ("turn the brightness down a lot", "brightness down 25"),
            ("turn down the screen brightness", "brightness down 10"),
            ("make the screen brighter", "brightness up 10"),
            ("make the screen a bit darker", "brightness down 5"),
            ("dim the screen", "brightness down 10"),
            ("Set the brightness to fifty percent", "brightness to 50"),
            ("brightness 50", "brightness to 50"),
        ] {
            assert_eq!(said(task).as_deref(), Some(wanted), "{task}");
        }
    }

    #[test]
    fn anything_else_is_a_task() {
        for task in [
            "",
            "volume",
            "set the volume",
            "volume 101",
            "volume 0.5",
            "volume 1000",
            "set the volume to 30 and open Notes",
            "turn the volume up and play the song",
            "turn the volume up in Spotify",
            "turn up the volume on the TV",
            "set the volume to whatever it was",
            "turn it up to 11",
            "turn it off",
            "turn it on",
            "turn up the heat",
            "turn up",
            "turn on the sound effects",
            "turn the volume up a page",
            "make it brighter",
            "make the picture brighter",
            "make it louder",
            "brighten the photo",
            "darker",
            "set the keyboard brightness to 50",
            "mute me",
            "mute my audio",
            "mute my microphone",
            "mute this tab",
            "mute the conversation with Ada",
            "unmute Ada",
            "don't mute the sound",
            "why is the volume up",
            "volume two of the report",
            "open volume",
            "volume one hundred and one",
            "volume twenty eleven",
        ] {
            assert_eq!(said(task), None, "{task}");
        }
    }

    #[test]
    fn a_word_the_app_in_front_could_mean_is_left_to_it() {
        // Nobody knows what is in front.
        for task in ["mute", "Unmute.", "brighter", "a bit dimmer"] {
            assert_eq!(said(task), None, "{task}");
        }
        for front in ["", "Notes Shopping", "Google Chrome Cats - YouTube"] {
            let with = |task| with(task, Some(front));
            assert_eq!(with("mute").as_deref(), Some("volume mute"), "{front}");
            assert_eq!(with("unmute").as_deref(), Some("volume unmute"));
            assert_eq!(with("brighter").as_deref(), Some("brightness up 10"));
        }
        for front in [
            "zoom.us Zoom Meeting",
            "Microsoft Teams Chat",
            "Slack general",
            "Discord",
            "FaceTime",
            "Google Chrome Meet - abc-defg-hij",
            "Logic Pro Song",
        ] {
            assert_eq!(with("mute", Some(front)), None, "{front}");
            assert_eq!(with("unmute", Some(front)), None, "{front}");
            // This says which sound.
            let clear = with("mute the sound", Some(front));
            assert_eq!(clear.as_deref(), Some("volume mute"));
        }
        for front in ["Adobe Photoshop 2026 cat.png", "Photos Library"] {
            assert_eq!(with("brighter", Some(front)), None, "{front}");
            let clear = with("make the screen brighter", Some(front));
            assert_eq!(clear.as_deref(), Some("brightness up 10"));
        }
    }

    #[test]
    fn numbers_are_read_as_they_are_said() {
        for (words, n) in [
            ("0", 0),
            ("007", 7),
            ("100", 100),
            ("40 percent", 40),
            ("zero", 0),
            ("twelve", 12),
            ("ninety nine", 99),
            ("one hundred per cent", 100),
            ("half", 50),
        ] {
            assert_eq!(percent(words), Some(n), "{words}");
        }
        for words in [
            "",
            "%",
            "-5",
            "+5",
            "\u{0663}",
            "ten five",
            "twenty zero",
            "one ten",
        ] {
            assert_eq!(percent(words), None, "{words}");
        }
    }

    fn at(now: u32, max: u32) -> Level {
        Level {
            now,
            max,
            muted: false,
        }
    }

    fn aims(task: &str, level: Level) -> u32 {
        command(task, Some("")).unwrap().aim(level)
    }

    #[test]
    fn a_step_never_goes_too_far_or_the_wrong_way() {
        assert_eq!(aims("volume up", at(40, 100)), 50);
        assert_eq!(aims("volume up", at(95, 100)), 100);
        assert_eq!(aims("volume down", at(5, 100)), 0);
        assert_eq!(aims("volume 30", at(80, 100)), 30);
        // Linux lets the sound go above 100.
        assert_eq!(aims("volume up", at(130, 100)), 130);
        assert_eq!(aims("volume down", at(130, 100)), 120);
        // A screen stays readable, and is never off.
        assert_eq!(aims("brightness down", at(12, 100)), 5);
        assert_eq!(aims("brightness down", at(3, 100)), 3);
        assert_eq!(aims("brightness 0", at(50, 100)), 1);
        assert_eq!(aims("brightness 50", at(100, 19200)), 9600);
        // Only seven steps, each of them larger than ours.
        assert_eq!(aims("brightness up a bit", at(3, 7)), 4);
        assert_eq!(aims("brightness down a bit", at(3, 7)), 2);
        assert_eq!(aims("brightness down", at(1, 7)), 1);
        assert_eq!(aims("brightness up", at(7, 7)), 7);
    }

    #[test]
    fn what_the_programs_print_is_understood() {
        let level = |now, muted| {
            Some(Level {
                now,
                max: 100,
                muted,
            })
        };
        for (out, wanted) in [
            ("Volume: 0.40\n", level(40, false)),
            ("Volume: 1.25 [MUTED]\n", level(125, true)),
            (
                "Volume: front-left: 26214 /  40% / -23.88 dB,   front-right: 26214 /  40% / -23.88 dB\n        balance 0.00\nMute: no\n",
                level(40, false),
            ),
            (
                "Volume: mono: 3277 /   5% / -78.06 dB\n        balance 0.00\nMute: yes\n",
                level(5, true),
            ),
            (
                "Simple mixer control 'Master',0\n  Limits: Playback 0 - 65536\n  Front Left: Playback 26214 [40%] [off]\n",
                level(40, true),
            ),
            (
                "output volume:44, input volume:75, alert volume:100, output muted:false\n",
                level(44, false),
            ),
            (
                "output volume:44, input volume:75, alert volume:100, output muted:true\n",
                level(44, true),
            ),
            // HDMI, and nothing at all.
            (
                "output volume:missing value, input volume:75, alert volume:100, output muted:missing value\n",
                None,
            ),
            ("", None),
            ("Could not connect to PipeWire\n", None),
        ] {
            assert_eq!(sound_level(out), wanted, "{out}");
        }
        let screen = BRIGHTNESSCTL.level;
        let line = "intel_backlight,backlight,9600,50%,19200\n";
        assert_eq!(screen(line), Some(at(9600, 19200)));
        assert_eq!(screen("kbd,leds,1,50%,2\n"), None);
        assert_eq!(screen("x,backlight,0,0%,0\n"), None);
        assert_eq!((GDBUS.level)("(<40>,)\n"), Some(at(40, 100)));
        assert_eq!((GDBUS.level)("(<-1>,)\n"), None);
        assert_eq!(brightness_level("60\r\n"), Some(at(60, 100)));
        assert_eq!(brightness_level(""), None);
    }

    #[test]
    fn only_a_number_reaches_a_program() {
        let shown = |args: Vec<String>| args.join(" ");
        assert_eq!(
            shown((WPCTL.set)(5)),
            "set-volume @DEFAULT_AUDIO_SINK@ 0.05"
        );
        assert_eq!(
            shown((WPCTL.set)(100)),
            "set-volume @DEFAULT_AUDIO_SINK@ 1.00"
        );
        assert_eq!(shown((PACTL.set)(40)), "set-sink-volume @DEFAULT_SINK@ 40%");
        assert_eq!(shown((AMIXER.mute)(true)), "sset Master mute");
        assert_eq!(shown((BRIGHTNESSCTL.set)(960)), "-m -c backlight set 960");
        assert!(shown((GDBUS.set)(40)).ends_with(".Power.Screen Brightness <int32 40>"));
        // The Mac's script is the same for every number.
        let (a, b) = ((OSASCRIPT.set)(1), (OSASCRIPT.set)(99));
        assert_eq!(a[..a.len() - 1], b[..b.len() - 1]);
        assert_eq!(b.last().unwrap(), "99");
        // And so is the one on Windows.
        let one = command("brightness down", None).unwrap();
        let env = brightness_env(one).unwrap().map(|(_, value)| value);
        assert_eq!(env, ["down", "10", "5"]);
        let args = powershell_args();
        assert_eq!(args.len(), 4);
        assert!(args[3]
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b)));
        assert!(!BRIGHTNESS_SCRIPT.contains(['"', '\n']));
        assert!(brightness_env(command("mute the sound", None).unwrap()).is_none());
        assert!(POWERSHELL.starts_with("System32"));
    }

    #[test]
    fn nothing_is_claimed_that_did_not_happen() {
        let muted = Level {
            muted: true,
            ..at(40, 100)
        };
        let told = |task: &str, level| command(task, Some("")).unwrap().said(level);
        assert_eq!(told("mute", muted).as_deref(), Some("Sound muted."));
        assert_eq!(told("mute", at(40, 100)), None);
        assert_eq!(
            told("unmute", at(40, 100)).as_deref(),
            Some("Sound on, volume 40%.")
        );
        assert_eq!(told("unmute", muted), None);
        assert_eq!(
            told("volume down", muted).as_deref(),
            Some("Volume 40%, still muted.")
        );
        assert_eq!(
            told("brightness 50", at(9600, 19200)).as_deref(),
            Some("Brightness 50%.")
        );
    }

    #[test]
    fn every_pattern_compiles() {
        for pattern in [&STEPS, &STEPS_FIRST, &WORDS, &TO, &MUTE, &CALLS, &EDITORS] {
            LazyLock::force(pattern);
        }
    }
}
