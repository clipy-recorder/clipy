//! Commands that need no model: "scroll down", "next tab", "press enter",
//! "open Notes", "again". A phrase matches whole or not at all, and what
//! comes out passes the same safety gate as everything else.
//!
//! The phrases are derived from Freefall (MIT, Copyright (c) 2026 Freefall
//! contributors), <https://github.com/walidboulanouar/freefall> at commit
//! c7435af74fcb071677eed4f248e99be0df3bfd54, `src/freefall/instant.py`. Those
//! of `browse` are derived from jevdrive (MIT, Copyright (c) 2026 Samarth
//! Saxena), <https://github.com/awesamarth/jevdrive> at commit
//! 5280813c836b595ddde4550ba23e6fa755d7107d, `src/voice/reflex.ts`. See
//! NOTICE.

use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use regex::Regex;
use unicode_normalization::UnicodeNormalization;

use crate::command::Command;
use crate::parse::parse_keys;
use crate::system::SystemCommand;

/// One wheel step.
pub(crate) const NOTCH: i32 = 120;
/// "again" repeats something this recent.
const REPEAT_FOR: Duration = Duration::from_secs(15);
const MAX_APP_NAME: usize = 60;

/// What "again" repeats.
#[derive(Clone, Debug, PartialEq)]
enum Repeat {
    Commands(Vec<Command>),
    Step(SystemCommand),
}

struct Memory(Option<(Repeat, Instant)>);

static LAST: Mutex<Memory> = Mutex::new(Memory(None));

fn last() -> MutexGuard<'static, Memory> {
    LAST.lock().unwrap_or_else(|p| p.into_inner())
}

impl Memory {
    fn keep(&mut self, what: Option<Repeat>) {
        self.0 = what.map(|what| (what, Instant::now()));
    }

    fn again(&mut self) -> Option<Repeat> {
        let (what, at) = self.0.as_mut()?;
        if at.elapsed() > REPEAT_FOR {
            return None;
        }
        *at = Instant::now();
        Some(what.clone())
    }

    fn commands(&mut self) -> Option<Vec<Command>> {
        match self.again()? {
            Repeat::Commands(commands) => Some(commands),
            Repeat::Step(_) => None,
        }
    }

    fn step(&mut self) -> Option<SystemCommand> {
        match self.again()? {
            Repeat::Step(step) => Some(step),
            Repeat::Commands(_) => None,
        }
    }
}

pub(crate) fn is_repeat(low: &str) -> bool {
    matches!(
        low,
        "again"
            | "do it again"
            | "do that again"
            | "once more"
            | "one more time"
            | "repeat that"
            | "more"
    )
}

/// The step of the sound or the screen that "again" means now.
pub(crate) fn last_step() -> Option<SystemCommand> {
    last().step()
}

/// None: "again" means nothing from here on.
pub(crate) fn remember_step(step: Option<SystemCommand>) {
    last().keep(step.map(Repeat::Step));
}

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a valid pattern")
}

static POLITE: LazyLock<Regex> = LazyLock::new(|| {
    re(r"^(?:(?:hey|ok|okay)\s+)?(?:clipy\s*,?\s+)?(?:please\s+|can you\s+|could you\s+|now\s+)*")
});
static SCROLL: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"^(?:scroll|page|go)(?: (?:the )?page)? (up|down|left|right)(?: (a bit|a little|a lot|more|a page|one page|\d{1,2}(?: times)?))?$",
    )
});
static EDGE: LazyLock<Regex> =
    LazyLock::new(|| re(r"^(?:scroll|go) (?:all the way )?to the (top|bottom)(?: of the page)?$"));
static PRESS: LazyLock<Regex> = LazyLock::new(|| re(r"^(?:press|hit)(?: the)? (.+?)(?: key)?$"));
static OPEN: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)^(?:open|launch|start|switch to|bring up|pull up)(?: up)?(?: the)? (.+?)(?: app| website| site)?$",
    )
});
/// These lead to places inside an app too, so only a site is meant for sure.
static GO: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)^(?:go to|visit|take me to)(?: the)? (.+?)(?: website| site)?$"));
/// "click Dark instead of Light".
static SWAP: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)^(?:click|tap|press|hit|select|choose|go to)(?: on)?(?: the)? (.+?)(?: (?:button|link|tab|option))? instead of(?: the)? (.+)$",
    )
});
/// Words that make "open ..." a task, not an app's name.
static TASKY: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)\b(?:and|then|in|on|from|with|to|for|my|a|an|new|file|folder|link|page|tab|window|menu|message|email|latest|last|first|next|this|that|it|settings)\b",
    )
});

/// The commands `task` asks for when it is simple enough to need no model.
/// None: ask the planner. They pass the same safety gate as anything else.
pub fn instant(task: &str) -> Option<Vec<Command>> {
    let (low, said) = plain(task);
    let (low, said) = (low.as_str(), said.as_str());

    if is_repeat(low) {
        return last().commands();
    }
    let commands = match_phrase(low, said)?;
    // Repeating an "open" makes no sense, and a repeated key press is asked
    // for by name.
    let repeats = matches!(
        commands.as_slice(),
        [Command::Scroll { .. }] | [Command::Key { .. }]
    );
    last().keep(repeats.then(|| Repeat::Commands(commands.clone())));
    Some(commands)
}

static BROWSE: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"^(?:(?:go )?(back|forward)(?: (?:a|one) page)?|(?:reload|refresh)(?: (?:the|this) (?:page|tab|site|website))?)$",
    )
});

/// "Go back" and "reload" while a browser is the app in front. Elsewhere they
/// can mean anything. "Again" does not repeat them: a step too far back can
/// lose what was typed into a page.
pub(crate) fn browse(task: &str, front: &str) -> Option<Vec<Command>> {
    let (low, _) = plain(task);
    let found = BROWSE.captures(&low)?;
    if !crate::desk::is_browser_name(front) {
        return None;
    }
    let way = found.get(1).map(|m| m.as_str());
    // On a Mac the arrows would move the cursor in a text field.
    let keys = match (way, cfg!(target_os = "macos")) {
        (Some("back"), true) => "cmd+[",
        (Some("back"), false) => "alt+left",
        (Some(_), true) => "cmd+]",
        (Some(_), false) => "alt+right",
        (None, true) => "cmd+r",
        (None, false) => "ctrl+r",
    };
    let keys = parse_keys(keys)?;
    last().keep(None);
    Some(vec![Command::Key { keys }])
}

static QUIT: LazyLock<Regex> =
    LazyLock::new(|| re(r"^(?:close|quit|exit)(?: the)? (.+?)(?: (?:app|application|window))?$"));

/// "Close the Weather app" while Weather is the app in front.
pub(crate) fn quit(task: &str, front: &str) -> Option<Vec<Command>> {
    let (low, _) = plain(task);
    let app = QUIT.captures(&low)?.get(1)?.as_str().trim().to_string();
    let front = front.trim().to_lowercase();
    // Google Chrome is "Chrome" to most.
    let named = app == front || front.ends_with(&format!(" {app}"));
    let same = !front.is_empty() && (named || matches!(app.as_str(), "this" | "app"));
    // "Close this" and "close the Chrome window" leave the app's others alone.
    let this = app == "this" && !low.ends_with(" app") && !low.ends_with(" application");
    let window = low.ends_with(" window");
    let keys = match (cfg!(target_os = "macos"), window) {
        (true, false) if !this => "cmd+q",
        // There Cmd+W closes one tab.
        (true, true) if crate::desk::is_browser_name(&front) => "shift+cmd+w",
        (true, _) => "cmd+w",
        _ => "alt+f4",
    };
    let keys = parse_keys(keys)?;
    same.then(|| vec![Command::Key { keys }])
}

/// The two controls in "click Dark instead of Light". Both have to be there:
/// "instead of Light and then close the window" is a longer task.
pub(crate) fn swap(task: &str) -> Option<(String, String)> {
    let (_, said) = plain(task);
    let found = SWAP.captures(&said)?;
    Some((found[1].trim().into(), found[2].trim().into()))
}

/// The words without greeting, "please" and the final stop: in lower case,
/// and as they were said.
pub(crate) fn plain(task: &str) -> (String, String) {
    let normal: String = task.nfkc().collect();
    let text = normal.trim().trim_end_matches(['.', '!', '?', ',']).trim();
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let lower = text.to_lowercase();
    // The cut is the same length in both only while lowering keeps lengths.
    let skip = POLITE.find(&lower).map_or(0, |m| m.end());
    // "Scroll down, please."
    let end: &[char] = &[',', ' '];
    let low = lower[skip..].trim_end_matches(" please");
    let low = low.trim_end_matches(end).trim();
    let said = text.get(skip..).unwrap_or(low);
    let said = if said.to_lowercase().ends_with(" please") {
        let rest = said.get(..said.len() - " please".len());
        rest.unwrap_or(said).trim_end_matches(end)
    } else {
        said
    };
    (low.to_string(), said.to_string())
}

fn match_phrase(low: &str, said: &str) -> Option<Vec<Command>> {
    let mac = cfg!(target_os = "macos");
    let main = if mac { "cmd" } else { "ctrl" };
    let key = |keys: &str| parse_keys(keys).map(|keys| vec![Command::Key { keys }]);
    let with_main = |rest: &str| key(&format!("{main}+{rest}"));

    if let Some(found) = SCROLL.captures(low) {
        let amount = found.get(2).map_or("", |m| m.as_str());
        let notches = match amount {
            "" | "more" => 5,
            "a bit" | "a little" => 1,
            "a lot" => 12,
            "a page" | "one page" => {
                return key(if &found[1] == "up" {
                    "pageup"
                } else {
                    "pagedown"
                })
            }
            n => {
                5 * n
                    .trim_end_matches(" times")
                    .parse::<i32>()
                    .ok()?
                    .clamp(1, 6)
            }
        };
        let by = notches * NOTCH;
        let (dx, dy) = match &found[1] {
            "up" => (0, -by),
            "down" => (0, by),
            "left" => (-by, 0),
            _ => (by, 0),
        };
        return Some(vec![Command::Scroll { at: None, dx, dy }]);
    }
    if let Some(found) = EDGE.captures(low) {
        return match (&found[1], mac) {
            ("top", true) => key("cmd+up"),
            ("top", false) => key("ctrl+home"),
            (_, true) => key("cmd+down"),
            _ => key("ctrl+end"),
        };
    }
    match low {
        "scroll" => return match_phrase("scroll down", said),
        "next tab" | "switch tab" => return key("ctrl+tab"),
        "previous tab" | "last tab" => return key("ctrl+shift+tab"),
        "new tab" | "open a new tab" => return with_main("t"),
        "undo" | "undo that" => return with_main("z"),
        "redo" | "redo that" => return key(if mac { "shift+cmd+z" } else { "ctrl+y" }),
        "copy" | "copy that" => return with_main("c"),
        "select all" => return with_main("a"),
        "save" | "save it" | "save this" => return with_main("s"),
        "zoom in" => return with_main("+"),
        "zoom out" => return with_main("-"),
        _ => {}
    }
    if let Some(found) = PRESS.captures(low) {
        let chord = found[1]
            .replace(" plus ", "+")
            .replace(" and ", "+")
            .replace(" + ", "+");
        let chord = match chord.as_str() {
            "up arrow" => "up",
            "down arrow" => "down",
            "left arrow" => "left",
            "right arrow" => "right",
            "page up" => "pageup",
            "page down" => "pagedown",
            chord => chord,
        };
        // "press save" is a button, and finding a button takes a look.
        return if chord.contains(' ') {
            None
        } else {
            key(chord)
        };
    }
    if let Some(url) = crate::sites::search(said) {
        return Some(vec![Command::Open { what: url }]);
    }
    if let Some(found) = GO.captures(said) {
        let what = found[1].trim().replace(" dot ", ".");
        let known = crate::sites::site(&what).is_some()
            || (!what.contains(' ') && crate::run::web_address(&what).is_some());
        return known.then(|| vec![Command::Open { what }]);
    }
    let app = OPEN.captures(said)?.get(1)?.as_str().trim();
    let app = app.replace(" dot ", ".");
    if cfg!(target_os = "macos")
        && matches!(
            low,
            "open settings" | "open system settings" | "open system preferences"
        )
    {
        let what = "System Settings".into();
        return Some(vec![Command::Open { what }]);
    }
    let plain = app.chars().count() <= MAX_APP_NAME
        && app.split(' ').count() <= 4
        && !app.contains(['/', '\\', '"', ':', '$', ';', '|', '&'])
        && !TASKY.is_match(&app);
    plain.then(|| vec![Command::Open { what: app.clone() }])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(task: &str) -> Option<Vec<String>> {
        instant(task).map(|c| c.iter().map(|c| c.to_string()).collect())
    }

    #[test]
    fn simple_things_need_no_model() {
        let main = if cfg!(target_os = "macos") {
            "cmd"
        } else {
            "ctrl"
        };
        for (task, line) in [
            ("Next tab.", "key ctrl+tab".to_string()),
            ("press Enter", "key enter".into()),
            ("please hit the escape key", "key escape".into()),
            ("press ctrl plus s", "key ctrl+s".into()),
            ("Press page down!", "key pagedown".into()),
            ("undo", format!("key {main}+z")),
            ("Open Calculator", "open \"Calculator\"".into()),
            (
                "Hey Clipy, launch the Text Editor app",
                "open \"Text Editor\"".into(),
            ),
            ("open Safari please", "open \"Safari\"".into()),
            ("Open Safari, please.", "open \"Safari\"".into()),
            ("go to YouTube", "open \"YouTube\"".into()),
            ("open youtube dot com", "open \"youtube.com\"".into()),
            (
                "Search YouTube for cats.",
                "open \"https://www.youtube.com/results?search_query=cats\"".into(),
            ),
        ] {
            assert_eq!(lines(task), Some(vec![line]), "{task}");
        }
        assert_eq!(
            instant("scroll down a bit"),
            Some(vec![Command::Scroll {
                at: None,
                dx: 0,
                dy: NOTCH
            }])
        );
    }

    #[test]
    fn a_task_goes_to_the_planner() {
        for task in [
            "",
            "open the latest message from Anna",
            "open Notes and write a list",
            "press save",
            "press the blue button",
            "scroll down until you find the invoice",
            "open rm -rf /; ls",
            "open https://example.com",
            "send it",
            "delete everything",
            "İopen Notes and",
            "go to messages",
            "take me to photos",
            "visit the settings",
        ] {
            assert_eq!(instant(task), None, "{task}");
        }
    }

    #[test]
    fn one_control_can_be_meant_and_not_another() {
        let two = |a: &str, b: &str| Some((a.to_string(), b.to_string()));
        assert_eq!(swap("Click Dark instead of light."), two("Dark", "light"));
        assert_eq!(
            swap("click Save instead of Cancel and then close the window"),
            two("Save", "Cancel and then close the window")
        );
        assert_eq!(swap("click Dark"), None);
    }

    #[test]
    fn back_and_reload_are_for_the_browser_in_front() {
        let mac = cfg!(target_os = "macos");
        let keys = |task: &str, front: &str| {
            browse(task, front).map(|mut c| match c.remove(0) {
                Command::Key { keys } => keys.join("+"),
                other => panic!("{other:?}"),
            })
        };
        for (task, on_mac, elsewhere) in [
            ("Go back.", "cmd+[", "alt+left"),
            ("back", "cmd+[", "alt+left"),
            ("go back a page", "cmd+[", "alt+left"),
            ("go forward", "cmd+]", "alt+right"),
            ("forward", "cmd+]", "alt+right"),
            ("reload", "cmd+r", "ctrl+r"),
            ("Refresh this page, please.", "cmd+r", "ctrl+r"),
            ("reload the page", "cmd+r", "ctrl+r"),
        ] {
            let wanted = if mac { on_mac } else { elsewhere };
            assert_eq!(keys(task, "Google Chrome").as_deref(), Some(wanted));
            assert_eq!(keys(task, "Safari").as_deref(), Some(wanted), "{task}");
            assert_eq!(keys(task, "Finder"), None, "{task}");
            assert_eq!(keys(task, ""), None, "{task}");
            // It has no app to go by, so it leaves them alone.
            assert_eq!(instant(task), None, "{task}");
        }
        for task in [
            "go back to the email and reply",
            "go back to YouTube",
            "why did you go back",
            "go back and forward",
            "forward this to Ada",
            "forward the email",
            "reload the page and scroll down",
            "refresh my memory",
            "take it back",
            "back up my files",
        ] {
            assert_eq!(keys(task, "Safari"), None, "{task}");
        }
    }

    #[test]
    fn again_repeats_a_step_of_the_sound_like_a_scroll() {
        let step = crate::system::command("volume up", None).unwrap();
        let scroll = match_phrase("scroll down", "scroll down").unwrap();
        // Its own, because other tests use the shared one.
        let mut last = Memory(None);
        assert_eq!((last.step(), last.commands()), (None, None));
        last.keep(Some(Repeat::Step(step)));
        assert_eq!((last.step(), last.step()), (Some(step), Some(step)));
        assert_eq!(last.commands(), None);
        last.keep(Some(Repeat::Commands(scroll.clone())));
        assert_eq!((last.step(), last.commands()), (None, Some(scroll)));
        last.keep(None);
        assert_eq!((last.step(), last.commands()), (None, None));
    }

    #[test]
    fn quitting_the_app_in_front() {
        let quits = |task: &str, front: &str| quit(task, front).is_some();
        assert!(quits("close the calculator app", "Calculator"));
        assert!(quits("Quit Chrome.", "Google Chrome"));
        assert!(quits("close this window", "Notes"));
        assert!(!quits("close the calculator app", "Notes"));
        assert!(!quits("close the third tab", "Google Chrome"));
        assert!(!quits("close it and open Notes", "Calculator"));
        if cfg!(target_os = "macos") {
            let keys = |task: &str, front: &str| match quit(task, front).unwrap().remove(0) {
                Command::Key { keys } => keys.join("+"),
                other => panic!("{other:?}"),
            };
            assert_eq!(keys("close the Notes app", "Notes"), "cmd+q");
            assert_eq!(keys("close this app", "Notes"), "cmd+q");
            assert_eq!(keys("close the notes window", "Notes"), "cmd+w");
            assert_eq!(keys("close this", "Notes"), "cmd+w");
            assert_eq!(
                keys("close the Chrome window", "Google Chrome"),
                "shift+cmd+w"
            );
        }
    }
}
