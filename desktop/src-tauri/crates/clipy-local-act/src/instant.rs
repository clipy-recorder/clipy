//! Commands that need no model: "scroll down", "next tab", "press enter",
//! "open Notes", "again". A phrase matches whole or not at all, and what
//! comes out passes the same safety gate as everything else.
//!
//! The phrases are derived from Freefall (MIT, Copyright (c) 2026 Freefall
//! contributors), <https://github.com/walidboulanouar/freefall> at commit
//! c7435af74fcb071677eed4f248e99be0df3bfd54, `src/freefall/instant.py`. Those
//! for back, forward and reload are derived from jevdrive (MIT, Copyright (c) 2026 Samarth
//! Saxena), <https://github.com/awesamarth/jevdrive> at commit
//! 5280813c836b595ddde4550ba23e6fa755d7107d, `src/voice/reflex.ts`. The words
//! around a task, and those for tabs, windows and the size of a page, are
//! derived from Skyfall (MIT, Copyright (c) 2026 Kamil Pyć),
//! <https://github.com/PycKamil/skyfall> at commit
//! 04da3e61e0dccfdb36538f21469e06a00a274afe,
//! `swift/Sources/SkyfallCore/Phrasing.swift` and `Grammar.swift`. See NOTICE.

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
    /// The same, for a browser in front only.
    InBrowser(Vec<Command>),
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
            _ => None,
        }
    }

    fn in_browser(&mut self) -> Option<Vec<Command>> {
        match self.again()? {
            Repeat::InBrowser(commands) => Some(commands),
            _ => None,
        }
    }

    fn step(&mut self) -> Option<SystemCommand> {
        match self.again()? {
            Repeat::Step(step) => Some(step),
            _ => None,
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

/// Said in front of a task.
static BEFORE: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"^(?:(?:hey|hi|ok|okay|clipy|so|um|uh|please|just|now|(?:can|could|would|will) you|(?:can|could) we|i (?:want|need)(?: you)? to|i wanna|i(?: would|['\u{2019}]d) like(?: you)? to|let['\u{2019}]?s|go ahead and)(?:[,.!]*\s+|,))+",
    )
});
/// And at its end.
static AFTER: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)([,.!;]*)\s+(please|for me|thanks|thank you|right now)[\s,.!?]*$"));
/// After these it is what they mean: "click Thank you", "search for right now".
static LEANS: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)(?:^|\s)(?:open|launch|start|click|press|tap|(?:click|tap|press) on|hit|select|choose|find|search|google|look up|type|write|say|play|the|a|for|to|called|named)$",
    )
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

/// Said with "my", or a word of `TASKY`, and still an app.
static OWN: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)^(?:my )?(calendar|email|mail|notes|reminders)$"));

/// The commands `task` asks for when it is simple enough to need no model.
/// None: ask the planner, or `in_front` when the app in front is known. They
/// pass the same safety gate as anything else.
pub fn instant(task: &str) -> Option<Vec<Command>> {
    let (low, said) = plain(task);
    let (low, said) = (low.as_str(), said.as_str());

    if is_repeat(low) {
        return last().commands();
    }
    if matches!(low, "a little more" | "a bit more" | "a little further") {
        return a_little_more(last().commands()?);
    }
    let commands = match_phrase(low, said, &words_of(task, false).1)?;
    // Repeating an "open" makes no sense, and a repeated key press is asked
    // for by name.
    let repeats = matches!(
        commands.as_slice(),
        [Command::Scroll { .. }] | [Command::Key { .. }]
    );
    last().keep(repeats.then(|| Repeat::Commands(commands.clone())));
    Some(commands)
}

/// A small step on in the same direction. What "again" repeats stays.
fn a_little_more(before: Vec<Command>) -> Option<Vec<Command>> {
    let [Command::Scroll { at: None, dx, dy }] = before.as_slice() else {
        return None;
    };
    Some(vec![Command::Scroll {
        at: None,
        dx: dx.signum() * NOTCH,
        dy: dy.signum() * NOTCH,
    }])
}

/// Is this one whole command for a key, a scroll, the sound or the screen, so
/// that hardly anybody says more after it? Not "open Safari" ("and go to ..."),
/// "copy that" ("into Notes") or "close the tab", where a wrong guess costs
/// something. Whether the app in front knows it does not matter: the words are
/// over.
pub(crate) fn is_whole(task: &str) -> bool {
    static GOES_ON: LazyLock<Regex> =
        LazyLock::new(|| re(r"^(?:scroll|more|(?:copy|cut|paste|save|select|close)\b.*)$"));
    if task.trim_end().ends_with([',', ':', '-', '\u{2026}']) || task.trim_end().ends_with("..") {
        return false;
    }
    let (low, said) = plain(task);
    if GOES_ON.is_match(&low) {
        return false;
    }
    is_repeat(&low)
        || match_phrase(&low, &said, &words_of(task, false).1).is_some_and(|c| are_keys(&c))
        || in_a_browser(&low, "Safari").is_some()
        || crate::system::command(task, None).is_some()
}

/// Everything that needs no model while this app is in front.
pub(crate) fn in_front(task: &str, front: &str) -> Option<Vec<Command>> {
    if let Some(commands) = instant(task) {
        return Some(commands);
    }
    let (low, _) = plain(task);
    if is_repeat(&low) {
        let browser = crate::desk::is_browser_name(front);
        return last().in_browser().filter(|_| browser);
    }
    let tab = in_a_browser(&low, front);
    // A step too far back can lose what was typed into a page, and closing
    // twice is never what a word like "more" means.
    let steps = [&TAB, &NEW_TAB, &ZOOM].iter().any(|p| p.is_match(&low));
    let again = tab.clone().filter(|_| steps);
    let found = tab
        .or_else(|| letters(&low, front))
        .or_else(|| new_window(&low, front))
        .or_else(|| quit(task, front))
        .or_else(|| several(task, front))?;
    last().keep(again.map(Repeat::InBrowser));
    Some(found)
}

static BROWSE: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"^(?:(?:go )?(back|forward)(?: (?:a|one) page)?|(?:reload|refresh)(?: (?:the|this) (?:page|tab|site|website))?)$",
    )
});
static TAB: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"^(?:(?:(?:go|switch|move) to |show )?(?:the )?(next|previous|prev|prior|last) tab|switch tabs?)$",
    )
});
static NEW_TAB: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"^(?:(?:(?:open(?: up)?|make|create|start) )?(?:(?:a )?new|another) tab|open(?: up)? a tab)$",
    )
});
static REOPEN_TAB: LazyLock<Regex> =
    LazyLock::new(|| re(r"^reopen (?:(?:the|my|that) )?(?:last |closed |last closed )?tab$"));
static CLOSE_TAB: LazyLock<Regex> = LazyLock::new(|| {
    re(r"^close (?:(?:(?:the|this|that) )?(?:current )?tab|(?:the|this) (?:current )?page)$")
});
static ZOOM: LazyLock<Regex> = LazyLock::new(|| {
    re(r"^(?:zoom (in|out)(?: a bit| a little)?|(?:make (?:the|this) page )?(bigger|smaller))$")
});
static ACTUAL_SIZE: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"^(?:(?:zoom|zoom back|go back|reset) to )?(?:the )?(?:actual size|100 ?%)$|^reset (?:the )?zoom$",
    )
});
static TAB_NUMBER: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"^(?:(?:go|switch|move|jump) to |show |open )?(?:tab(?: number)? (\d|one|two|three|four|five|six|seven|eight)|(?:the )?(first|second|third|fourth|fifth|sixth|seventh|eighth) tab)$",
    )
});
static ADDRESS_BAR: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"^(?:(?:go|jump) to |click(?: on| in)? |focus(?: on)? |select )?(?:the )?(?:address|url|location) bar$",
    )
});
static FIND: LazyLock<Regex> =
    LazyLock::new(|| re(r"^(?:find|search) (?:on |in )?(?:the |this )?page$"));
/// Only with what is meant: "bold" alone can be a word to write.
static LETTERS: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"^(?:(bold|italici[sz]e|underline) (?:this|that|it|the selection|the selected text)|make (?:this|that|it|the selection|the selected text) (bold|italic|underlined))$",
    )
});
static LINE: LazyLock<Regex> = LazyLock::new(|| {
    re(r"^(?:(?:go|jump|move) to )?(?:the )?(start|beginning|end) of (?:the |this )?line$")
});
static NEW_WINDOW: LazyLock<Regex> = LazyLock::new(|| {
    re(r"^(?:(?:open(?: up)?|make|create|start) )?(?:(?:a )?new|another) window$")
});

fn key(keys: &str) -> Option<Vec<Command>> {
    parse_keys(keys).map(|keys| vec![Command::Key { keys }])
}

/// Tabs, the size of a page, "go back" and "reload", while a browser is the
/// app in front. Elsewhere they can mean anything.
fn in_a_browser(low: &str, front: &str) -> Option<Vec<Command>> {
    if !crate::desk::is_browser_name(front) {
        return None;
    }
    let mac = cfg!(target_os = "macos");
    let on = |on_mac: &str, elsewhere: &str| key(if mac { on_mac } else { elsewhere });
    if let Some(found) = BROWSE.captures(low) {
        // On a Mac the arrows would move the cursor in a text field.
        return match found.get(1).map(|m| m.as_str()) {
            Some("back") => on("cmd+[", "alt+left"),
            Some(_) => on("cmd+]", "alt+right"),
            None => on("cmd+r", "ctrl+r"),
        };
    }
    if let Some(found) = TAB.captures(low) {
        return match found.get(1).map_or("next", |m| m.as_str()) {
            "next" => key("ctrl+tab"),
            _ => key("ctrl+shift+tab"),
        };
    }
    if let Some(found) = ZOOM.captures(low) {
        let way = found.get(1).or(found.get(2))?.as_str();
        return match way {
            "in" | "bigger" => on("cmd++", "ctrl++"),
            _ => on("cmd+-", "ctrl+-"),
        };
    }
    if NEW_TAB.is_match(low) {
        return on("cmd+t", "ctrl+t");
    }
    if REOPEN_TAB.is_match(low) {
        return on("shift+cmd+t", "ctrl+shift+t");
    }
    if CLOSE_TAB.is_match(low) {
        return on("cmd+w", "ctrl+w");
    }
    if ACTUAL_SIZE.is_match(low) {
        return on("cmd+0", "ctrl+0");
    }
    if ADDRESS_BAR.is_match(low) {
        return on("cmd+l", "ctrl+l");
    }
    if FIND.is_match(low) {
        return on("cmd+f", "ctrl+f");
    }
    let found = TAB_NUMBER.captures(low)?;
    let said = found.get(1).or(found.get(2))?.as_str();
    const NUMBERS: [[&str; 3]; 8] = [
        ["1", "one", "first"],
        ["2", "two", "second"],
        ["3", "three", "third"],
        ["4", "four", "fourth"],
        ["5", "five", "fifth"],
        ["6", "six", "sixth"],
        ["7", "seven", "seventh"],
        ["8", "eight", "eighth"],
    ];
    // The ninth key is the last tab, whatever its number.
    let n = NUMBERS.iter().position(|ways| ways.contains(&said))? + 1;
    // Firefox on Linux has these on Alt.
    let alt = cfg!(target_os = "linux") && front.to_lowercase().contains("firefox");
    let elsewhere = if alt { "alt" } else { "ctrl" };
    on(&format!("cmd+{n}"), &format!("{elsewhere}+{n}"))
}

/// Bold and the like, for the text that is selected. In a browser the same
/// keys can be for the browser itself.
fn letters(low: &str, front: &str) -> Option<Vec<Command>> {
    if front.trim().is_empty() || crate::desk::is_browser_name(front) {
        return None;
    }
    let found = LETTERS.captures(low)?;
    let letter = found.get(1).or(found.get(2))?.as_str().get(..1)?;
    let main = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    key(&format!("{main}+{letter}"))
}

/// In other apps the same key makes a new file or a message.
fn new_window(low: &str, front: &str) -> Option<Vec<Command>> {
    let has_windows =
        crate::desk::is_browser_name(front) || crate::desk::is_file_manager_name(front);
    if !has_windows || !NEW_WINDOW.is_match(low) {
        return None;
    }
    key(if cfg!(target_os = "macos") {
        "cmd+n"
    } else {
        "ctrl+n"
    })
}

const MAX_PARTS: usize = 6;
static BETWEEN: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)[,;.!]*\s+(?:and then|then|and)\s+|[,;.!]+\s+"));

/// "Scroll down and reload": each part is known by itself. Only keys and
/// scrolls, because what opens leaves the window that the next part is for.
/// Closing something or a new window can come last.
fn several(task: &str, front: &str) -> Option<Vec<Command>> {
    let (_, said) = words_of(task, false);
    let parts: Vec<&str> = BETWEEN.split(&said).collect();
    if !(2..=MAX_PARTS).contains(&parts.len()) {
        return None;
    }
    let mut all = Vec::new();
    for (i, part) in parts.iter().enumerate() {
        let (low, said) = plain(part);
        let stays = match_phrase(&low, &said, &said).or_else(|| in_a_browser(&low, front));
        let stays = stays.filter(|_| !CLOSE_TAB.is_match(&low));
        let leaves = || {
            in_a_browser(&low, front)
                .or_else(|| new_window(&low, front))
                .or_else(|| quit(part, front))
        };
        let last = i + 1 == parts.len();
        let commands = stays.or_else(|| last.then(leaves).flatten())?;
        if !are_keys(&commands) {
            return None;
        }
        all.extend(commands);
    }
    Some(all)
}

/// They go to the window in front, whatever is in it.
pub(crate) fn are_keys(commands: &[Command]) -> bool {
    commands
        .iter()
        .all(|c| matches!(c, Command::Key { .. } | Command::Scroll { at: None, .. }))
}

/// What a command closes, when the task says to close something.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Closes {
    Tab,
    Window,
}

pub(crate) fn closes(task: &str, front: &str, command: &Command) -> Option<Closes> {
    let (low, _) = plain(task);
    let part = BETWEEN.split(&low).last()?;
    let has = |found: Option<Vec<Command>>| found.is_some_and(|all| all.contains(command));
    if CLOSE_TAB.is_match(&plain(part).0) {
        return has(in_a_browser(&plain(part).0, front)).then_some(Closes::Tab);
    }
    has(quit(part, front)).then_some(Closes::Window)
}

static QUIT: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"^(?:close|quit|exit)(?: (?:the|this|that))?(?: current)? (.+?)(?: (?:app|application|window))?$",
    )
});

/// "Close the Weather app" while Weather is the app in front.
fn quit(task: &str, front: &str) -> Option<Vec<Command>> {
    let (low, _) = plain(task);
    let app = QUIT.captures(&low)?.get(1)?.as_str().trim().to_string();
    let front = front.trim().to_lowercase();
    // Google Chrome is "Chrome" to most.
    let named = app == front || front.ends_with(&format!(" {app}"));
    // "That app" can be one they talked about.
    let here = match app.as_str() {
        "this" | "window" => true,
        "app" => !low.contains(" that "),
        _ => false,
    };
    let same = !front.is_empty() && (named || here);
    // "Close this" and "close the Chrome window" leave the app's others alone.
    let this = low == "close this" || low == "quit this" || low == "exit this";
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

static IN_BROWSER: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)^(.+?)(?: website| site)? (?:in|on|using|with)(?: the)? (?:(safari)|((?:google )?chrome)|(firefox)|(brave)|((?:microsoft )?edge)|(arc))(?: browser)?$",
    )
});

/// "example.com in Safari": the page, and the browser as it is installed.
/// None when it names no page or no browser.
pub(crate) fn in_browser(what: &str) -> Option<(String, &'static str)> {
    const NAMES: [&str; 6] = [
        "Safari",
        "Google Chrome",
        "Firefox",
        "Brave Browser",
        "Microsoft Edge",
        "Arc",
    ];
    let found = IN_BROWSER.captures(what)?;
    let page = found[1].trim().replace(" dot ", ".");
    let name = (2..8).position(|i| found.get(i).is_some())?;
    let known = crate::run::web_address(&page).is_some_and(|_| !page.contains(' '))
        || crate::sites::site(&page).is_some();
    known.then(|| (page, NAMES[name]))
}

/// "Open example.com in Safari", as `in_browser` reads it.
fn with_browser(said: &str) -> Option<String> {
    let found = GO.captures(said).or_else(|| {
        // "Switch to YouTube in Chrome" is a tab that is there.
        let opens = said.to_lowercase().starts_with("open ");
        OPEN.captures(said).filter(|_| opens)
    })?;
    let (page, browser) = in_browser(&found[1])?;
    Some(format!("{page} in {browser}"))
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
    words_of(task, true)
}

/// `loose`: "for me" and the like go too when no comma sets them apart. In
/// words to search for they can be a part: "restaurants open right now".
fn words_of(task: &str, loose: bool) -> (String, String) {
    let normal: String = task.nfkc().collect();
    let ends: &[char] = &['.', '!', '?', ',', '\u{964}'];
    let text = normal.trim().trim_end_matches(ends).trim();
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let text = crate::hindi::in_english(&text).unwrap_or(text);
    let lower = text.to_lowercase();
    // The cut is the same length in both only while lowering keeps lengths.
    let skip = BEFORE.find(&lower).map_or(0, |m| m.end());
    let low = without_ending(&lower[skip..], loose);
    let said = text.get(skip..).map_or(low, |t| without_ending(t, loose));
    (low.to_string(), said.to_string())
}

/// Without "please" and "thanks" at the end.
fn without_ending(text: &str, loose: bool) -> &str {
    let end: &[char] = &[',', ' '];
    let mut text = text.trim_end_matches(end).trim();
    while let Some(found) = AFTER.captures(text) {
        let rest = &text[..found.get(0).map_or(0, |m| m.start())];
        let apart = !found[1].is_empty() || found[2].eq_ignore_ascii_case("please");
        if rest.is_empty() || !(apart || (loose && !LEANS.is_match(rest))) {
            break;
        }
        text = rest.trim_end_matches(end);
    }
    text
}

/// As they are said: "command C".
const MODIFIERS: &[&str] = &[
    "command", "cmd", "control", "ctrl", "option", "alt", "shift",
];

/// `words`: what was said with all that can be words to search for.
fn match_phrase(low: &str, said: &str, words: &str) -> Option<Vec<Command>> {
    let mac = cfg!(target_os = "macos");
    let main = if mac { "cmd" } else { "ctrl" };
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
    if let Some(found) = LINE.captures(low) {
        // Not Command and an arrow: outside a text field a browser goes back.
        return match (&found[1], mac) {
            ("end", true) => key("ctrl+e"),
            (_, true) => key("ctrl+a"),
            ("end", _) => key("end"),
            _ => key("home"),
        };
    }
    match low {
        "scroll" => return match_phrase("scroll down", said, words),
        "undo" | "undo that" | "undo it" => return with_main("z"),
        "redo" | "redo that" | "redo it" => return key(if mac { "shift+cmd+z" } else { "ctrl+y" }),
        "copy" | "copy that" | "copy this" | "copy it" => return with_main("c"),
        "cut" | "cut that" | "cut this" => return with_main("x"),
        "paste" | "paste that" | "paste it" | "paste here" | "paste it here" => {
            return with_main("v")
        }
        "select all" => return with_main("a"),
        "save" | "save it" | "save this" => return with_main("s"),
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
        // "Press command shift T".
        let chord = match chord.split(' ').collect::<Vec<_>>().as_slice() {
            [mods @ .., last] if mods.iter().all(|m| MODIFIERS.contains(m)) => {
                [mods, &[*last]].concat().join("+")
            }
            _ => chord.to_string(),
        };
        // "press save" is a button, and finding a button takes a look.
        return if chord.contains(' ') {
            None
        } else {
            key(&chord)
        };
    }
    if let Some(url) = crate::sites::search(words) {
        return Some(vec![Command::Open { what: url }]);
    }
    if cfg!(target_os = "macos") {
        if let Some(what) = with_browser(said) {
            return Some(vec![Command::Open { what }]);
        }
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
    if let Some(own) = OWN.captures(&app) {
        let what = own[1].to_string();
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
            ("press Enter", "key enter".to_string()),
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
    fn hindi_needs_no_model_either() {
        for (hindi, english) in [
            ("नीचे स्क्रॉल करो।", "scroll down"),
            ("YouTube kholo", "open YouTube"),
            (
                "गूगल पर दिल्ली का मौसम सर्च करो",
                "search google for दिल्ली का मौसम",
            ),
            ("copy karo", "copy"),
        ] {
            assert!(lines(hindi).is_some(), "{hindi}");
            assert_eq!(lines(hindi), lines(english), "{hindi}");
        }
        assert_eq!(
            keys_in("naya tab kholo", "Safari"),
            keys_in("new tab", "Safari")
        );
        assert!(keys_in("naya tab kholo", "Safari").is_some());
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
            // It takes the app in front to know what these are for.
            "next tab",
            "open a new tab",
            "open a new window",
            "zoom in",
            "close this",
            // Only the words around them are like those of a task.
            "just",
            "hey",
            "so what is this",
            "I want to know what this says",
            "could you open the last email for me",
            "copy this to my notes",
            "paste it into the report",
            "cut the budget",
            "undo the last change Bo made",
            "open my report",
            "open my latest email",
            "open email settings",
            "open the email from Ada",
        ] {
            assert_eq!(instant(task), None, "{task}");
        }
    }

    #[test]
    fn words_around_a_task_do_not_matter() {
        for task in [
            "Okay, open Safari",
            "Hey, Clipy, open Safari.",
            "Hey Clipy! Open Safari",
            "So, um, open Safari",
            "just open Safari",
            "Let's open Safari",
            "let\u{2019}s open Safari",
            "I want to open Safari",
            "I want you to open Safari",
            "I need you to open Safari",
            "I'd like to open Safari",
            "I\u{2019}d like you to open Safari",
            "I would like to open Safari",
            "I wanna open Safari",
            "would you open Safari",
            "Will you please go ahead and open Safari?",
            "can we open Safari",
            "Open Safari, thanks",
            "Open Safari. Thank you!",
            "open Safari for me",
            "Open Safari for me right now, please.",
            "Could you please open Safari for me? Thanks!",
        ] {
            let open = vec!["open \"Safari\"".to_string()];
            assert_eq!(lines(task), Some(open), "{task}");
        }
        // Here they are what it is about.
        for (task, low) in [
            ("click Thank you", "click thank you"),
            ("press the thank you", "press the thank you"),
            ("write thanks", "write thanks"),
            ("open please", "open"),
            ("thanks", "thanks"),
            ("Hey", "hey"),
            ("open ok.ru", "open ok.ru"),
            ("ok.ru", "ok.ru"),
            ("sort by date", "sort by date"),
            ("history", "history"),
            ("umbrella", "umbrella"),
        ] {
            assert_eq!(plain(task).0, low, "{task}");
        }
        let search = |words: &str| {
            let url = format!("https://www.google.com/search?q={words}");
            Some(vec![Command::Open { what: url }])
        };
        assert_eq!(
            instant("Search Google for shops open right now"),
            search("shops%20open%20right%20now")
        );
        assert_eq!(
            instant("Okay, search the web for cats, thanks."),
            search("cats")
        );
        assert_eq!(instant("google thank you"), search("thank%20you"));
    }

    #[test]
    fn ones_own_calendar_and_mail_are_apps() {
        for (task, app) in [
            ("open my calendar", "calendar"),
            ("Open email.", "email"),
            ("open my email", "email"),
            ("open my notes app", "notes"),
        ] {
            assert_eq!(lines(task), Some(vec![format!("open \"{app}\"")]), "{task}");
        }
    }

    #[test]
    fn a_page_in_a_browser_that_is_named() {
        for (what, page, browser) in [
            ("example.com in Safari", "example.com", "Safari"),
            ("youtube on chrome", "youtube", "Google Chrome"),
            (
                "https://example.com/a?b=c using the Brave browser",
                "https://example.com/a?b=c",
                "Brave Browser",
            ),
            ("example dot com with edge", "example.com", "Microsoft Edge"),
            ("the.dev website in Arc", "the.dev", "Arc"),
            ("GitHub in Firefox", "GitHub", "Firefox"),
        ] {
            assert_eq!(in_browser(what), Some((page.into(), browser)), "{what}");
        }
        for what in [
            "example.com",
            "example.com in Notes",
            "a new tab in Safari",
            "the report in Chrome",
            "Notes on Edge",
            "example.com in Safari and scroll down",
            "example.com and bbc.com in Safari",
            "file:///etc/passwd in Safari",
            "/etc/passwd in Safari",
            "javascript:alert(1) in Chrome",
            "-n in Safari",
        ] {
            assert_eq!(in_browser(what), None, "{what}");
        }
        assert_eq!(
            with_browser("open youtube in chrome").as_deref(),
            Some("youtube in Google Chrome")
        );
        assert_eq!(with_browser("switch to youtube in chrome"), None);
        // Elsewhere it is for the model.
        let opens = instant("Open example.com in Safari, please");
        assert_eq!(opens.is_some(), cfg!(target_os = "macos"));
    }

    fn keys_in(task: &str, front: &str) -> Option<String> {
        let found = in_front(task, front)?;
        let line = |c: &Command| match c {
            Command::Key { keys } => keys.join("+"),
            Command::Scroll { dy, .. } if *dy > 0 => "down".into(),
            other => other.to_string(),
        };
        Some(found.iter().map(line).collect::<Vec<_>>().join(" "))
    }

    #[test]
    fn tabs_and_sizes_are_for_the_browser_in_front() {
        let mac = cfg!(target_os = "macos");
        for (tasks, on_mac, elsewhere) in [
            (
                &[
                    "Next tab.",
                    "go to the next tab",
                    "switch to next tab",
                    "move to the next tab, please",
                    "show the next tab",
                    "switch tabs",
                ][..],
                "ctrl+tab",
                "ctrl+tab",
            ),
            (
                &[
                    "previous tab",
                    "prev tab",
                    "go to the prior tab",
                    "last tab",
                ],
                "ctrl+shift+tab",
                "ctrl+shift+tab",
            ),
            (
                &[
                    "new tab",
                    "open a new tab",
                    "Okay, open another tab for me",
                    "create a new tab",
                    "make a new tab",
                    "start a new tab",
                    "open a tab",
                ],
                "cmd+t",
                "ctrl+t",
            ),
            (
                &[
                    "reopen the last closed tab",
                    "reopen closed tab",
                    "reopen tab",
                ],
                "shift+cmd+t",
                "ctrl+shift+t",
            ),
            (
                &[
                    "close tab",
                    "close this tab",
                    "close that tab",
                    "Close the current tab.",
                    "close current tab",
                    "close this page",
                    "close the page",
                ],
                "cmd+w",
                "ctrl+w",
            ),
            (
                &["zoom in", "bigger", "make the page bigger"],
                "cmd++",
                "ctrl++",
            ),
            (&["zoom out a bit", "smaller"], "cmd+-", "ctrl+-"),
            (
                &["actual size", "100%", "zoom to 100%", "reset the zoom"],
                "cmd+0",
                "ctrl+0",
            ),
            (&["open a new window", "another window"], "cmd+n", "ctrl+n"),
        ] {
            let wanted = parse_keys(if mac { on_mac } else { elsewhere }).unwrap();
            for task in tasks {
                for front in ["Safari", "Google Chrome"] {
                    let keys = keys_in(task, front);
                    assert_eq!(keys, Some(wanted.join("+")), "{task}");
                }
                for front in ["Figma", "Terminal", ""] {
                    assert_eq!(keys_in(task, front), None, "{task} in {front}");
                }
                assert_eq!(instant(task), None, "{task}");
            }
        }
        for task in [
            "close the deal with Bo",
            "close the tab with the invoice",
            "close the other tabs",
            "close all tabs",
            "close the third tab",
            "close page 3 of the report",
            "new tab for my guitar",
            "open a new tab for the invoice",
            "open the tab with my mail",
            "open a tab at the bar",
            "go to the last page of the report",
            "go to the next tab stop",
            "next tab and tell me what it says",
            "next page",
            "previous page",
            "show the last tablet I looked at",
            "reopen the ticket",
            "reopen the closed tab with the recipe",
            "make it bigger",
            "make the picture bigger",
            "zoom in on the map",
            "bigger than last year",
            "100% of the people",
            "the actual size of the file",
            "open a new window seat request",
            "new window for the kitchen",
            "print this page",
            "find the invoice on this page",
        ] {
            assert_eq!(keys_in(task, "Safari"), None, "{task}");
        }
    }

    #[test]
    fn places_in_a_browser_and_in_a_text() {
        let mac = cfg!(target_os = "macos");
        let main = if mac { "cmd" } else { "ctrl" };
        for (tasks, wanted) in [
            (
                &["tab 3", "switch to tab three", "Go to the third tab."][..],
                "3",
            ),
            (&["address bar", "go to the address bar"], "l"),
            (&["find on this page", "search the page"], "f"),
        ] {
            for task in tasks {
                let keys = keys_in(task, "Safari");
                assert_eq!(keys, Some(format!("{main}+{wanted}")), "{task}");
                assert_eq!(keys_in(task, "Notes"), None, "{task}");
            }
        }
        for task in [
            "tab 0",
            "tab 9",
            "tab 12",
            "open the third tab from the left",
            "close tab 3",
            "find on page 3",
            "search the page for invoices",
            "bold this",
        ] {
            assert_eq!(keys_in(task, "Safari"), None, "{task}");
        }
        for (tasks, wanted) in [
            (&["bold this", "make that bold"][..], "b"),
            (&["italicize the selection", "make it italic"], "i"),
            (&["underline that", "make the selection underlined"], "u"),
        ] {
            for task in tasks {
                let keys = keys_in(task, "TextEdit");
                assert_eq!(keys, Some(format!("{main}+{wanted}")), "{task}");
                assert_eq!(keys_in(task, ""), None, "{task}");
            }
        }
        for task in ["bold", "make the title bold", "underline the heading"] {
            assert_eq!(keys_in(task, "TextEdit"), None, "{task}");
        }
        let (start, end) = if mac {
            ("ctrl+a", "ctrl+e")
        } else {
            ("home", "end")
        };
        assert_eq!(
            keys_in("go to the start of the line", "Notes"),
            Some(start.into())
        );
        assert_eq!(keys_in("end of line", "Notes"), Some(end.into()));
        assert_eq!(keys_in("end of the line for Bo", "Notes"), None);
        let keys = parse_keys("cmd+shift+t").unwrap().join("+");
        assert_eq!(keys_in("press command shift T", "Safari"), Some(keys));
        assert_eq!(keys_in("press save now", "Safari"), None);
    }

    #[test]
    fn a_little_more_is_a_small_step_the_same_way() {
        let scroll = |dy| {
            Some(vec![Command::Scroll {
                at: None,
                dx: 0,
                dy,
            }])
        };
        let before = |dy| {
            vec![Command::Scroll {
                at: None,
                dx: 0,
                dy,
            }]
        };
        assert_eq!(a_little_more(before(5 * NOTCH)), scroll(NOTCH));
        assert_eq!(a_little_more(before(-12 * NOTCH)), scroll(-NOTCH));
        assert_eq!(a_little_more(key("enter").unwrap()), None);
    }

    #[test]
    fn a_new_window_is_for_browsers_and_file_managers() {
        for front in ["Finder", "Files", "explorer.exe", "Org.gnome.Nautilus"] {
            assert!(keys_in("open a new window", front).is_some(), "{front}");
            assert_eq!(keys_in("open a new tab", front), None, "{front}");
        }
        // There it is a new file, or a message.
        for front in ["Mail", "TextEdit", "Slack", "Internet Explorer Pro Files"] {
            assert_eq!(keys_in("open a new window", front), None, "{front}");
        }
    }

    #[test]
    fn the_keys_every_app_has() {
        let main = if cfg!(target_os = "macos") {
            "cmd"
        } else {
            "ctrl"
        };
        for (tasks, key) in [
            (&["copy", "copy this", "copy that"][..], "c"),
            (&["paste", "paste that", "Paste it here."], "v"),
            (&["cut", "cut this", "cut that please"], "x"),
            (&["undo it", "undo that, thanks"], "z"),
            (&["select all"], "a"),
            (&["save this", "save it"], "s"),
        ] {
            for task in tasks {
                let wanted = Some(format!("{main}+{key}"));
                assert_eq!(keys_in(task, "TextEdit"), wanted, "{task}");
            }
        }
    }

    #[test]
    fn several_known_things_are_done_in_order() {
        let mac = cfg!(target_os = "macos");
        let key = |rest: &str| format!("{}+{rest}", if mac { "cmd" } else { "ctrl" });
        for (task, wanted) in [
            ("Scroll down and reload.", format!("down {}", key("r"))),
            (
                "select all, copy it, then scroll down",
                format!("{} {} down", key("a"), key("c")),
            ),
            (
                "Okay, next tab. Scroll down, and then close this tab, please.",
                format!("ctrl+tab down {}", key("w")),
            ),
            ("press tab, press enter", "tab enter".into()),
            (
                "open a new tab and zoom in",
                format!("{} {}", key("t"), key("+")),
            ),
        ] {
            assert_eq!(keys_in(task, "Safari"), Some(wanted), "{task}");
        }
        for task in [
            "scroll down and find the invoice",
            "scroll down and don't reload",
            "scroll down, no, reload",
            "reload and tell me what changed",
            "select all and delete it",
            "copy this and send it to Bo",
            // What is closed or opened takes the window along.
            "close this tab and reload",
            "close this window and scroll down",
            "open a new window and zoom in",
            "scroll down and open Notes",
            "open Notes and scroll down",
            "scroll down, scroll down, scroll down, scroll down, scroll down, scroll down, reload",
        ] {
            assert_eq!(keys_in(task, "Safari"), None, "{task}");
        }
        // One part is not for the app in front.
        assert_eq!(keys_in("scroll down and reload", "Notes"), None);
    }

    #[test]
    fn what_a_key_closes() {
        let closing = |task: &str, front: &str| {
            let commands = in_front(task, front).unwrap();
            let all = commands.iter().map(|c| closes(task, front, c));
            all.collect::<Vec<_>>()
        };
        let (tab, window) = (Some(Closes::Tab), Some(Closes::Window));
        assert_eq!(closing("close this tab", "Safari"), [tab]);
        assert_eq!(closing("close the page, thanks", "Safari"), [tab]);
        assert_eq!(closing("close this window", "Safari"), [window]);
        assert_eq!(closing("quit Notes", "Notes"), [window]);
        assert_eq!(closing("scroll down", "Safari"), [None]);
        assert_eq!(
            closing("save it and close the window", "Notes"),
            [None, window]
        );
        assert_eq!(
            closing("scroll down and close the tab", "Safari"),
            [None, tab]
        );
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
            in_a_browser(&plain(task).0, front).map(|mut c| match c.remove(0) {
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
        let scroll = match_phrase("scroll down", "scroll down", "").unwrap();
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
        // The next tab once more, but not in another app.
        let tab = in_a_browser("next tab", "Safari").unwrap();
        last.keep(Some(Repeat::InBrowser(tab.clone())));
        assert_eq!((last.commands(), last.in_browser()), (None, Some(tab)));
    }

    #[test]
    fn quitting_the_app_in_front() {
        let quits = |task: &str, front: &str| quit(task, front).is_some();
        assert!(quits("close the calculator app", "Calculator"));
        assert!(quits("Quit Chrome.", "Google Chrome"));
        assert!(quits("close this window", "Notes"));
        for task in [
            "close the window",
            "close window",
            "close that window",
            "close the current window",
            "close this Notes window",
        ] {
            assert!(quits(task, "Notes"), "{task}");
        }
        for task in [
            "close the deal with Bo",
            "close that",
            "close that app",
            "close the Mail window",
            "close all windows",
            "close the window with the invoice",
            "close the other window",
            "close",
            "quit",
        ] {
            assert!(!quits(task, "Notes"), "{task}");
        }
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
            assert_eq!(keys("close the window", "Notes"), "cmd+w");
            assert_eq!(keys("close that window", "Safari"), "shift+cmd+w");
            assert_eq!(
                keys("close the Chrome window", "Google Chrome"),
                "shift+cmd+w"
            );
        }
    }
}
