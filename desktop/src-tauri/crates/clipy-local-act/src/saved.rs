//! Tasks that are done again without a model: what a finished run did, step
//! by step, as a small file on this computer.
//!
//! Controls are named by role and name and never by a position. The file looks
//! like the command line tool's QA scripts and is not one: that tool finds
//! controls in its own way, so it does not read these. A file is read
//! like one that anybody could have written: what is not known in it, or too
//! long, makes all of it unusable. It never holds a yes. A step that needs
//! one asks again every time.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::command::{Button, Command};
use crate::desk::whole_control;
use crate::folder::{describe, one_line, private_dir, private_file, random_u32, stamp};
use crate::instant::NOTCH;
use crate::look::{can_be_pressed, takes_text, Element, Look};
use crate::parse::parse_keys;
use crate::run::web_address;
use crate::safety::{looks_like_secret, RiskKind, Target};

/// As many as a run may do.
const MAX_STEPS: usize = 60;
const MAX_TASKS: usize = 200;
const MAX_FILE: u64 = 256 * 1024;
const MAX_NAME: usize = 80;
const MAX_TASK: usize = 4_000;
const MAX_TEXT: usize = 10_000;
/// Of a control's name, a title or an app, as they are read.
const MAX_WORDS: usize = 160;
const MAX_ADDRESS: usize = 2_000;

/// A control, the way a person would say which.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Where {
    pub role: String,
    pub name: String,
    /// 1 for the first of several alike.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nth: Option<u32>,
}

/// The window a step happens in, and what tells its control from others.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Place {
    pub app: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// The window came up over another one of its app.
    #[serde(default, skip_serializing_if = "is_false")]
    pub dialog: bool,
    /// The keys went where the keyboard was, to the control in `on`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub keys: bool,
    /// The middle of the control was clicked, not the control pressed.
    #[serde(default, skip_serializing_if = "is_false")]
    pub point: bool,
    /// For a control without a name: the first words that describe it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub among: Option<Among>,
}

/// For one of several alike: how many there were, and what stood beside it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Among {
    pub of: u32,
    pub before: String,
    pub after: String,
}

/// A point as parts of the window's width and height.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Part {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

/// What an `open` command says for this page in this browser. None when it
/// would be read as something else.
pub(crate) fn in_browser(page: &str, browser: &str) -> Option<String> {
    let what = format!("{page} in {browser}");
    let same = crate::instant::in_browser(&what).is_some_and(|(p, b)| p == page && b == browser);
    same.then_some(what)
}

fn is_false(b: &bool) -> bool {
    !b
}

/// `url` is only the site, for a control on a web page.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "lowercase", deny_unknown_fields)]
pub enum SavedStep {
    Open {
        what: String,
        /// Only in this browser, when the run chose one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        browser: Option<String>,
    },
    Click {
        window: Place,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
        on: Where,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        button: Option<Button>,
        #[serde(default, skip_serializing_if = "is_false")]
        double: bool,
    },
    Type {
        window: Place,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
        on: Where,
        /// None: the person gives it each time.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    },
    Press {
        window: Place,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        on: Option<Where>,
        key: String,
    },
    Scroll {
        window: Place,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
        at: Part,
        direction: Direction,
        amount: u32,
    },
}

impl SavedStep {
    pub(crate) fn window(&self) -> Option<(&Place, Option<&str>)> {
        match self {
            SavedStep::Open { .. } => None,
            SavedStep::Click { window, url, .. }
            | SavedStep::Type { window, url, .. }
            | SavedStep::Press { window, url, .. }
            | SavedStep::Scroll { window, url, .. } => Some((window, url.as_deref())),
        }
    }

    /// The step in the person's words. Typed text is not in it.
    pub(crate) fn label(&self) -> String {
        let at = |verb: &str, window: &Place, on: Option<&Where>| {
            let name = |o: &Where| Some(o.name.clone()).filter(|n| !n.is_empty());
            let target = Target {
                app: Some(window.app.clone()),
                role: on.map(|o| o.role.clone()),
                name: on.and_then(name).or_else(|| window.alt.clone()),
                ..Target::default()
            };
            format!("{verb} {}", describe(&target).unwrap_or_default())
        };
        match self {
            SavedStep::Open { what, browser } => {
                let what = one_line(&no_query(what), MAX_WORDS);
                match browser {
                    Some(browser) => format!("Open {what} in {browser}"),
                    None => format!("Open {what}"),
                }
            }
            SavedStep::Click {
                window,
                on,
                button,
                double,
                ..
            } => {
                let verb = match (button, double) {
                    (Some(Button::Right), _) => "Right-click",
                    (Some(_), _) => "Middle-click",
                    (None, true) => "Double-click",
                    (None, false) => "Press",
                };
                at(verb, window, Some(on))
            }
            SavedStep::Type { window, on, .. } => at("Type into", window, Some(on)),
            SavedStep::Press {
                window, on, key, ..
            } => at(&format!("Press {key} in"), window, on.as_ref()),
            SavedStep::Scroll { window, .. } => at("Scroll in", window, None),
        }
    }

    fn is_sound(&self) -> bool {
        let words = |s: &str| s.chars().count() <= MAX_WORDS && !s.contains(char::is_control);
        let is_where = |on: &Where, window: &Place| {
            let several = match (on.nth, &window.among) {
                (None, None) => true,
                (Some(nth), Some(a)) => {
                    nth >= 1 && nth <= a.of && words(&a.before) && words(&a.after)
                }
                _ => false,
            };
            !on.role.is_empty() && words(&on.role) && words(&on.name) && several
        };
        let is_window = self.window().is_none_or(|(w, url)| {
            let site = url.is_none_or(|url| site_of(url).as_deref() == Some(url));
            !w.app.is_empty()
                && words(&w.app)
                && words(&w.title)
                && w.alt.as_deref().is_none_or(words)
                && site
        });
        is_window
            && match self {
                SavedStep::Open { what, browser } => {
                    let within = browser
                        .as_ref()
                        .is_none_or(|b| in_browser(what, b).is_some());
                    let address = web_address(what).is_some() && what.len() <= MAX_ADDRESS;
                    let app = words(what) && !what.trim().is_empty() && !what.contains("://");
                    (address || app) && within && !what.contains(char::is_control)
                }
                SavedStep::Click {
                    window,
                    on,
                    button,
                    double,
                    ..
                } => {
                    let by_place = button.is_some() || *double;
                    is_where(on, window)
                        && *button != Some(Button::Left)
                        && !(button.is_some() && *double)
                        && (window.point || !by_place)
                }
                SavedStep::Type {
                    window, on, text, ..
                } => {
                    let fits = |t: &String| !t.is_empty() && t.chars().count() <= MAX_TEXT;
                    is_where(on, window) && text.as_ref().is_none_or(fits)
                }
                SavedStep::Press {
                    window, on, key, ..
                } => on.as_ref().is_none_or(|on| is_where(on, window)) && parse_keys(key).is_some(),
                SavedStep::Scroll { at, amount, .. } => {
                    [at.x, at.y].iter().all(|n| (0.0..=1.0).contains(n))
                        && (1..=50).contains(amount)
                }
            }
    }
}

/// Without what comes after `?` or `#`.
fn no_query(what: &str) -> String {
    what.split(['?', '#']).next().unwrap_or("").to_string()
}

/// `https://example.com` for a page of it.
pub(crate) fn site_of(url: &str) -> Option<String> {
    let url = reqwest::Url::parse(url).ok()?;
    let web = matches!(url.scheme(), "http" | "https");
    url.host_str()
        .filter(|h| web && !h.is_empty())
        .map(|_| url.origin().ascii_serialization())
}

/// These mean the same whatever has the keyboard, as long as it is this app.
pub(crate) fn is_shortcut(keys: &[String]) -> bool {
    keys.iter().any(|k| {
        let f_key = k.len() > 1 && k.starts_with('f') && k[1..].parse::<u8>().is_ok();
        matches!(k.as_str(), "ctrl" | "cmd" | "super" | "alt" | "escape") || f_key
    })
}

// ---------------------------------------------------------------------------
// What a run did
// ---------------------------------------------------------------------------

/// Why a run cannot be repeated.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Unsaveable {
    /// It clicked a place that no control stands for.
    Place,
    /// It dragged something.
    Drag,
    /// It typed where no field could be named, or single letters as keys.
    Text,
    /// An address with something private in it.
    Address,
    /// Anything else: too long, the sound or the screen turned, a text that
    /// went in only in part.
    Other,
}

/// A text the run typed. Only the person decides whether it is kept.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DraftText {
    step: usize,
    /// The name of its field.
    pub field: String,
    /// None: the run was told not to keep what it types.
    pub text: Option<String>,
    /// It may never be kept: a sign-in, a code, a key.
    pub secret: bool,
}

/// A run that can be saved.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Draft {
    /// The person's words.
    pub task: String,
    pub texts: Vec<DraftText>,
    steps: Vec<SavedStep>,
}

/// Collects them while the run works.
#[derive(Default)]
pub(crate) struct Taken {
    steps: Vec<SavedStep>,
    texts: Vec<DraftText>,
    problem: Option<Unsaveable>,
}

impl Taken {
    pub fn cannot(&mut self, why: Unsaveable) {
        self.problem.get_or_insert(why);
    }

    /// `address` is what was opened when it was not an app, and `browser` the
    /// one it had to be.
    pub fn opened(&mut self, app: Option<&str>, address: Option<&str>, browser: Option<&str>) {
        let browser = browser.map(str::to_string);
        match (app, address) {
            (Some(app), _) => self.steps.push(SavedStep::Open {
                what: app.into(),
                browser: None,
            }),
            (None, Some(url))
                if !is_private(url)
                    && browser
                        .as_ref()
                        .is_none_or(|b| in_browser(url, b).is_some()) =>
            {
                self.steps.push(SavedStep::Open {
                    what: url.into(),
                    browser,
                });
            }
            _ => self.cannot(Unsaveable::Address),
        }
    }

    /// A command that was carried out. `look` was read right before it,
    /// `e` is what it landed on, and `over` says that its window came up over
    /// another one.
    pub fn did(
        &mut self,
        command: &Command,
        look: &Look,
        e: Option<&Element>,
        over: bool,
        risk: Option<RiskKind>,
        keep_text: bool,
    ) {
        let url = look.url.as_deref().and_then(site_of);
        let window = Place {
            app: look.window.app.clone(),
            title: look.window.title.clone(),
            dialog: over,
            ..Place::default()
        };
        let spot = e.and_then(|e| name_it(look, e, &window));
        match command {
            Command::Press { .. } => match spot {
                Some((on, window)) => self.steps.push(SavedStep::Click {
                    window,
                    url,
                    on,
                    button: None,
                    double: false,
                }),
                None => self.cannot(Unsaveable::Place),
            },
            Command::Click { button, count, .. } => {
                let (Some((on, mut window)), Some(e)) = (spot, e) else {
                    return self.cannot(Unsaveable::Place);
                };
                window.point = !whole_control(command, &e.role);
                // Inside a text or a drawing the point is what is meant.
                if window.point
                    && (!can_be_pressed(&e.role) || *count > 2 || look.frame(e).is_none())
                    || *count == 2 && *button != Button::Left
                {
                    return self.cannot(Unsaveable::Place);
                }
                self.steps.push(SavedStep::Click {
                    window,
                    url,
                    on,
                    button: Some(*button).filter(|b| *b != Button::Left),
                    double: *count == 2,
                });
            }
            Command::Type { element, text } => {
                let (Some((on, mut window)), Some(e)) = (spot, e) else {
                    return self.cannot(Unsaveable::Text);
                };
                window.keys = element.is_none();
                let secret = matches!(risk, Some(RiskKind::Password | RiskKind::Credentials))
                    || looks_like_secret(text)
                    || is_for_a_code(e);
                let field = [Some(&e.name), e.alt.first(), Some(&window.app)];
                let field = field.into_iter().flatten().find(|n| !n.is_empty());
                self.texts.push(DraftText {
                    step: self.steps.len(),
                    field: field.cloned().unwrap_or_default(),
                    text: (keep_text && !secret).then(|| text.clone()),
                    secret,
                });
                self.steps.push(SavedStep::Type {
                    window,
                    url,
                    on,
                    text: None,
                });
            }
            Command::Key { keys } => {
                let letter = keys.len() == 1 && keys[0].chars().count() == 1;
                let field = e.is_some_and(|e| takes_text(&e.role));
                let shortcut = is_shortcut(keys);
                if letter && !keep_text || field && spot.is_none() && !shortcut {
                    return self.cannot(Unsaveable::Text);
                }
                let (on, mut window) = match spot.filter(|_| !shortcut) {
                    Some((on, window)) => (Some(on), window),
                    None => (None, window),
                };
                window.keys = on.is_some();
                self.steps.push(SavedStep::Press {
                    window,
                    url,
                    on,
                    key: keys.join("+"),
                });
            }
            Command::Scroll { at, dx, dy } => {
                let (w, h) = look.size();
                let part = |n: i32, of: f64| {
                    (f64::from(n) / of * 1000.0).round().clamp(0.0, 1000.0) / 1000.0
                };
                let at = at.map_or(Part { x: 0.5, y: 0.5 }, |(x, y)| Part {
                    x: part(x, w),
                    y: part(y, h),
                });
                for (d, less, more) in [
                    (dy, Direction::Up, Direction::Down),
                    (dx, Direction::Left, Direction::Right),
                ] {
                    if *d != 0 {
                        self.steps.push(SavedStep::Scroll {
                            window: window.clone(),
                            url: url.clone(),
                            at,
                            direction: if *d < 0 { less } else { more },
                            amount: ((d.unsigned_abs() + NOTCH as u32 / 2) / NOTCH as u32)
                                .clamp(1, 50),
                        });
                    }
                }
            }
            Command::Drag { .. } => self.cannot(Unsaveable::Drag),
            _ => self.cannot(Unsaveable::Other),
        }
    }

    /// What can be saved of a run for `task`.
    pub fn draft(&mut self, task: &str) -> Result<Draft, Unsaveable> {
        let sound = (1..=MAX_STEPS).contains(&self.steps.len())
            && self.steps.iter().all(SavedStep::is_sound);
        if !sound {
            self.cannot(Unsaveable::Other);
        }
        match self.problem {
            Some(why) => Err(why),
            None => Ok(Draft {
                task: task.chars().take(MAX_TASK).collect(),
                texts: std::mem::take(&mut self.texts),
                steps: std::mem::take(&mut self.steps),
            }),
        }
    }
}

/// How to say which control it is. None when it has no name, except for the
/// one field of its kind.
fn name_it(look: &Look, e: &Element, window: &Place) -> Option<(Where, Place)> {
    let mut window = window.clone();
    window.alt = e.alt.first().filter(|_| e.name.is_empty()).cloned();
    let mut on = Where {
        role: e.role.clone(),
        name: e.name.clone(),
        nth: None,
    };
    let alike = alike(look, &on, window.alt.as_deref());
    let nameless = on.name.is_empty() && window.alt.is_none();
    if on.role.is_empty() || nameless && (alike.len() > 1 || !takes_text(&e.role)) {
        return None;
    }
    if alike.len() > 1 {
        // How many there are is not known then.
        if look.cut {
            return None;
        }
        let i = alike.iter().position(|a| a.mark == e.mark)?;
        let (before, after) = beside(look, e);
        // Rows that only differ further away can trade places unseen.
        let same = |a: &&&Element| beside(look, a) == (before.clone(), after.clone());
        if alike.iter().filter(same).count() > 1 {
            return None;
        }
        on.nth = Some(i as u32 + 1);
        window.among = Some(Among {
            of: alike.len() as u32,
            before,
            after,
        });
    }
    Some((on, window))
}

fn alike<'a>(look: &'a Look, on: &Where, alt: Option<&str>) -> Vec<&'a Element> {
    let fits = |e: &&Element| {
        let words = !on.name.is_empty() || e.alt.first().map(String::as_str) == alt;
        e.role == on.role && e.name == on.name && words
    };
    look.elements.iter().filter(fits).collect()
}

/// What stands before and after a control, without counts.
fn beside(look: &Look, e: &Element) -> (String, String) {
    let i = look.elements.iter().position(|o| o.mark == e.mark);
    let words = |i: Option<usize>| {
        let e = i.and_then(|i| look.elements.get(i));
        e.map_or(String::new(), |e| {
            let name = Some(&e.name).filter(|n| !n.is_empty()).or(e.alt.first());
            one_line(
                &format!("{} {}", e.role, plain(name.map_or("", |n| n))),
                MAX_WORDS,
            )
        })
    };
    (
        words(i.and_then(|i| i.checked_sub(1))),
        words(i.map(|i| i + 1)),
    )
}

/// Digits that are sent to a person to sign in with.
fn is_for_a_code(e: &Element) -> bool {
    let names = std::iter::once(&e.name).chain(&e.alt);
    let words = names
        .map(|n| n.to_lowercase())
        .collect::<Vec<_>>()
        .join(" ");
    let mut each = words.split(|c: char| !c.is_alphanumeric());
    each.any(|w| {
        matches!(
            w,
            "otp" | "pin" | "passcode" | "code" | "2fa" | "mfa" | "verification" | "token"
        )
    })
}

/// Does the address hold something that lets others in?
fn is_private(url: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(url) else {
        return true;
    };
    let telling = |key: &str| {
        let key = key.to_lowercase();
        let parts = [
            "token",
            "secret",
            "passw",
            "auth",
            "session",
            "signature",
            "credential",
            "apikey",
        ];
        parts.iter().any(|p| key.contains(p))
            || matches!(
                key.as_str(),
                "key"
                    | "api_key"
                    | "sid"
                    | "sig"
                    | "code"
                    | "otp"
                    | "pwd"
                    | "ticket"
                    | "jwt"
                    | "invite"
            )
    };
    // Some sites put them behind the "#".
    let after = parsed.fragment().unwrap_or("");
    let mut after = after
        .split(['&', '?', '/'])
        .filter_map(|p| p.split_once('='));
    !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query_pairs().any(|(key, _)| telling(&key))
        || after.any(|(key, _)| telling(key))
        || looks_like_secret(url)
}

// ---------------------------------------------------------------------------
// Finding a control again
// ---------------------------------------------------------------------------

/// A name as people read it: case, spaces and the dots of "Save as..." make
/// no difference.
fn plain(name: &str) -> String {
    let name = name.trim().trim_end_matches('…');
    let name = name.strip_suffix("...").unwrap_or(name).to_lowercase();
    name.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Without a count in brackets: "Inbox (3)" is "Inbox".
fn uncounted(name: &str) -> String {
    let mut out = String::new();
    let mut rest = name;
    while let Some(start) = rest.find(['(', '[']) {
        let (before, open) = rest.split_at(start);
        out += before;
        let end = open.find([')', ']']);
        let count = end.map(|end| open[1..end].trim_end_matches('+'));
        match (end, count) {
            (Some(end), Some(n)) if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) => {
                rest = &open[end + 1..];
            }
            _ => {
                out.push_str(&open[..1]);
                rest = &open[1..];
            }
        }
    }
    out += rest;
    plain(&out)
}

/// Two titles that differ in case or in a count.
pub(crate) fn same_title(a: &str, b: &str) -> bool {
    uncounted(a) == uncounted(b)
}

/// The control that is meant, or why it is not clear which. Never one of
/// several that could be.
pub(crate) fn find<'a>(
    look: &'a Look,
    on: &Where,
    window: &Place,
) -> Result<&'a Element, &'static str> {
    // The end of the list is missing, and another one like it can be there.
    if look.cut {
        return Err("The window's controls could not all be read.");
    }
    let exact = alike(look, on, window.alt.as_deref());
    let e = match (&window.among, exact.as_slice()) {
        (Some(among), [_, ..]) => {
            let stands =
                |e: &&&Element| beside(look, e) == (among.before.clone(), among.after.clone());
            let there: Vec<_> = exact.iter().filter(stands).collect();
            match there.as_slice() {
                [one] => **one,
                _ => return Err(MOVED),
            }
        }
        (Some(_), []) => return Err(GONE),
        (None, [one]) => *one,
        (None, [_, ..]) => return Err("There are several like it now."),
        (None, []) => {
            // A count is only ignored where it cannot say which one is meant,
            // as it does in a list of files.
            let role = on.role.to_lowercase();
            let badge = ["button", "tab", "link"].iter().any(|r| role.contains(r))
                && !["table", "row", "cell", "item"]
                    .iter()
                    .any(|r| role.contains(r));
            let name = |s: &str| if badge { uncounted(s) } else { plain(s) };
            let want = name(&on.name);
            let near = look.elements.iter();
            let near: Vec<_> = near
                .filter(|e| e.role == on.role && name(&e.name) == want)
                .collect();
            match near.as_slice() {
                _ if want.is_empty() => return Err(GONE),
                [one] => *one,
                [] => return Err(GONE),
                _ => return Err("There are several like it now."),
            }
        }
    };
    if e.enabled {
        Ok(e)
    } else {
        Err("It is turned off right now.")
    }
}

const GONE: &str = "It is not there now.";
const MOVED: &str = "There are several like it, and they are not the same ones as before.";

// ---------------------------------------------------------------------------
// The files
// ---------------------------------------------------------------------------

/// A task to do again.
#[derive(Clone, Debug, PartialEq)]
pub struct SavedTask {
    pub id: String,
    pub name: String,
    /// The words it was first given with.
    pub task: String,
    pub saved_at: String,
    steps: Vec<SavedStep>,
}

impl SavedTask {
    /// Each text it types: the field, and the text when that is kept.
    fn typed(&self) -> impl Iterator<Item = (String, Option<&String>)> {
        self.steps.iter().filter_map(|s| match s {
            SavedStep::Type {
                window, on, text, ..
            } => {
                let names = [Some(&on.name), window.alt.as_ref(), Some(&window.app)];
                let name = names.into_iter().flatten().find(|n| !n.is_empty())?;
                Some((name.clone(), text.as_ref()))
            }
            _ => None,
        })
    }

    /// The fields whose text the person gives each time.
    pub fn asks(&self) -> Vec<String> {
        let asked = self.typed().filter(|(_, text)| text.is_none());
        asked.map(|(field, _)| field).collect()
    }

    /// Every field it fills in, with its text this time.
    pub fn fills(&self, texts: &[String]) -> Vec<(String, String)> {
        let mut texts = texts.iter();
        self.typed()
            .filter_map(|(field, kept)| Some((field, kept.or_else(|| texts.next())?.clone())))
            .collect()
    }

    pub fn step_count(&self) -> usize {
        self.steps.len()
    }

    /// The steps with the texts the person gave, in the order of `asks`. None
    /// when one is missing or cannot be typed.
    pub(crate) fn ready(&self, texts: Vec<String>) -> Option<Vec<SavedStep>> {
        let mut steps = self.steps.clone();
        let mut texts = texts.into_iter();
        for step in &mut steps {
            if let SavedStep::Type { text, .. } = step {
                if text.is_none() {
                    *text = Some(texts.next()?);
                }
            }
        }
        (texts.next().is_none() && steps.iter().all(SavedStep::is_sound)).then_some(steps)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum SaveError {
    #[error("it needs a name")]
    NoName,
    #[error("another saved task has this name")]
    NameTaken,
    #[error("that text may not be kept")]
    Secret,
    #[error("there are too many saved tasks")]
    TooMany,
    #[error("it is not there any more")]
    Gone,
    #[error("it could not be written: {0}")]
    Disk(String),
}

impl From<std::io::Error> for SaveError {
    fn from(e: std::io::Error) -> SaveError {
        SaveError::Disk(e.to_string())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct File {
    clipy_task: u32,
    name: String,
    title: String,
    task: String,
    saved_at: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    vars: BTreeMap<String, Option<String>>,
    steps: Vec<Value>,
}

const VERSION: u32 = 1;

/// `${` starts a variable there, so a text with it has its `$` doubled.
fn literal(text: &str, back: bool) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let mut run = 0;
    for c in text.chars() {
        if c == '$' {
            run += 1;
            continue;
        }
        let n = match (c, back) {
            ('{', false) => 2 * run,
            // An odd one is a variable, and those stand alone.
            ('{', true) if run % 2 == 1 => return None,
            ('{', true) => run / 2,
            _ => run,
        };
        out.extend(std::iter::repeat_n('$', n));
        run = 0;
        out.push(c);
    }
    out.extend(std::iter::repeat_n('$', run));
    Some(out)
}

fn each_text(value: &mut Value, back: bool) -> Option<()> {
    match value {
        Value::String(s) => *s = literal(s, back)?,
        Value::Array(all) => all.iter_mut().try_for_each(|v| each_text(v, back))?,
        Value::Object(all) => all.values_mut().try_for_each(|v| each_text(v, back))?,
        _ => {}
    }
    Some(())
}

fn to_file(task: &SavedTask) -> Option<Vec<u8>> {
    let mut vars = BTreeMap::new();
    let mut steps = Vec::new();
    for step in &task.steps {
        let mut value = serde_json::to_value(step).ok()?;
        each_text(&mut value, false)?;
        if matches!(step, SavedStep::Type { text: None, .. }) {
            let name = format!("text_{}", vars.len() + 1);
            value["text"] = format!("${{{name}}}").into();
            vars.insert(name, None);
        }
        steps.push(value);
    }
    let file = File {
        clipy_task: VERSION,
        name: task.id.clone(),
        title: task.name.clone(),
        task: task.task.clone(),
        saved_at: task.saved_at.clone(),
        vars,
        steps,
    };
    serde_json::to_vec_pretty(&file).ok()
}

fn from_file(id: &str, json: &[u8]) -> Option<SavedTask> {
    let file: File = serde_json::from_slice(json).ok()?;
    let known = file.clipy_task == VERSION;
    let sizes = (1..=MAX_STEPS).contains(&file.steps.len())
        && file.task.chars().count() <= MAX_TASK
        && file.saved_at.len() <= 40
        && file.vars.values().all(Option::is_none);
    if !known || !sizes || words_of(&file.title).is_empty() || good_name(&file.title)? != file.title
    {
        return None;
    }
    let mut steps = Vec::new();
    for mut value in file.steps {
        let var = value["text"].as_str().and_then(|t| {
            let name = t.strip_prefix("${")?.strip_suffix('}')?;
            file.vars.contains_key(name).then_some(())
        });
        if var.is_some() {
            value.as_object_mut()?.remove("text");
        }
        each_text(&mut value, true)?;
        let step: SavedStep = serde_json::from_value(value).ok()?;
        let asks = matches!(step, SavedStep::Type { text: None, .. });
        if !step.is_sound() || asks != var.is_some() {
            return None;
        }
        steps.push(step);
    }
    Some(SavedTask {
        id: id.into(),
        name: file.title,
        task: file.task,
        saved_at: file.saved_at,
        steps,
    })
}

fn good_name(name: &str) -> Option<String> {
    let name = one_line(name, MAX_NAME);
    (!words_of(&name).is_empty()).then_some(name)
}

/// A name as it is said: no greeting, case or signs.
fn words_of(name: &str) -> String {
    let (low, _) = crate::instant::plain(name);
    let words = low.split(|c: char| !c.is_alphanumeric());
    words
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The saved tasks in a folder, one file each.
#[derive(Clone, Debug)]
pub struct SavedTasks {
    dir: PathBuf,
}

impl SavedTasks {
    pub fn new(dir: impl Into<PathBuf>) -> SavedTasks {
        SavedTasks { dir: dir.into() }
    }

    /// None for an id that is not one: it comes from a page.
    fn path(&self, id: &str) -> Option<PathBuf> {
        let good = id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit());
        good.then(|| self.dir.join(format!("{id}.json")))
    }

    fn read(path: &Path) -> Option<SavedTask> {
        let id = path.file_stem()?.to_str()?;
        // A link can lead anywhere.
        let there = std::fs::symlink_metadata(path).ok()?;
        if !there.is_file() || there.len() > MAX_FILE {
            return None;
        }
        let mut json = Vec::new();
        let file = std::fs::File::open(path).ok()?;
        file.take(MAX_FILE).read_to_end(&mut json).ok()?;
        from_file(id, &json)
    }

    /// Every task that can be used, by name. A file that cannot be read as
    /// one is left where it is and out of the list.
    pub fn list(&self) -> Vec<SavedTask> {
        let files = std::fs::read_dir(&self.dir).into_iter().flatten().flatten();
        let ids = files.filter_map(|f| {
            let name = f.file_name().into_string().ok()?;
            self.path(name.strip_suffix(".json")?)
        });
        let mut tasks: Vec<SavedTask> = ids.filter_map(|p| Self::read(&p)).collect();
        tasks.sort_by_key(|t| (t.name.to_lowercase(), t.id.clone()));
        tasks
    }

    pub fn get(&self, id: &str) -> Option<SavedTask> {
        Self::read(&self.path(id)?)
    }

    /// The task that is meant by exactly its name, or by "run" and its name.
    /// Everything else is a task like any other.
    pub fn named(&self, words: &str) -> Option<SavedTask> {
        let said = words_of(words);
        let mut tasks = self.list();
        let is = |name: &str| tasks.iter().position(|t| words_of(&t.name) == name);
        let i = is(&said).or_else(|| is(said.strip_prefix("run ")?))?;
        Some(tasks.swap_remove(i))
    }

    /// Can these words, still being said, turn into the name of one?
    pub fn may_be_named(&self, words: &str) -> bool {
        let said = words_of(words);
        let after_run = said.strip_prefix("run ").unwrap_or(&said);
        !said.is_empty()
            && self.list().iter().any(|task| {
                let name = words_of(&task.name);
                name.starts_with(&said) || name.starts_with(after_run)
            })
    }

    fn free_name(&self, name: &str, id: &str) -> Result<String, SaveError> {
        let name = good_name(name).ok_or(SaveError::NoName)?;
        let same = |t: &SavedTask| t.id != id && words_of(&t.name) == words_of(&name);
        if self.list().iter().any(same) {
            return Err(SaveError::NameTaken);
        }
        Ok(name)
    }

    fn write(&self, task: &SavedTask) -> Result<(), SaveError> {
        let odd = || SaveError::Disk("it does not fit into a file".into());
        let path = self.path(&task.id).ok_or(SaveError::Gone)?;
        let json = to_file(task).ok_or_else(odd)?;
        // What would not be read again is not written.
        if json.len() as u64 > MAX_FILE || from_file(&task.id, &json).as_ref() != Some(task) {
            return Err(odd());
        }
        private_dir(&self.dir)?;
        let new = path.with_extension("tmp");
        private_file(&new, &json)?;
        Ok(std::fs::rename(&new, &path)?)
    }

    /// Saves a run. `texts` has one entry per text of the draft: the text to
    /// keep, or None to ask for it each time.
    pub fn save(
        &self,
        draft: &Draft,
        name: &str,
        texts: Vec<Option<String>>,
    ) -> Result<SavedTask, SaveError> {
        let name = self.free_name(name, "")?;
        if self.list().len() >= MAX_TASKS {
            return Err(SaveError::TooMany);
        }
        let mut steps = draft.steps.clone();
        for (was, kept) in draft.texts.iter().zip(texts) {
            let kept = kept.filter(|t| !t.is_empty());
            if kept
                .as_deref()
                .is_some_and(|t| was.secret || looks_like_secret(t))
            {
                return Err(SaveError::Secret);
            }
            if let Some(SavedStep::Type { text, .. }) = steps.get_mut(was.step) {
                *text = kept;
            }
        }
        let task = SavedTask {
            id: format!("{:08x}{:08x}", random_u32(), random_u32()),
            name,
            task: draft.task.clone(),
            saved_at: stamp(),
            steps,
        };
        self.write(&task)?;
        Ok(task)
    }

    pub fn rename(&self, id: &str, name: &str) -> Result<(), SaveError> {
        let mut task = self.get(id).ok_or(SaveError::Gone)?;
        task.name = self.free_name(name, id)?;
        self.write(&task)
    }

    pub fn delete(&self, id: &str) -> Result<(), SaveError> {
        let path = self.path(id).ok_or(SaveError::Gone)?;
        // One that was cut off while it was written holds the same texts.
        for path in [path.with_extension("tmp"), path] {
            match std::fs::remove_file(path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
        }
        Ok(())
    }

    /// Everything this module ever wrote here, also what it cannot read.
    pub fn delete_all(&self) -> Result<(), SaveError> {
        let files = match std::fs::read_dir(&self.dir) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            files => files?,
        };
        let mut first = Ok(());
        for file in files {
            let name = file?.file_name();
            let id = Path::new(&name).file_stem().and_then(|id| id.to_str());
            if let Some(id) = id.filter(|id| self.path(id).is_some()) {
                first = first.and(self.delete(id));
            }
        }
        first
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn click(name: &str) -> SavedStep {
        SavedStep::Click {
            window: Place {
                app: "Forms".into(),
                ..Place::default()
            },
            url: None,
            on: Where {
                role: "push button".into(),
                name: name.into(),
                nth: None,
            },
            button: None,
            double: false,
        }
    }

    fn draft(steps: Vec<SavedStep>) -> Draft {
        Draft {
            task: "Do it".into(),
            texts: Vec::new(),
            steps,
        }
    }

    /// A page that had to open in one browser opens in that one again.
    #[test]
    fn a_page_keeps_its_browser() {
        let mut taken = Taken::default();
        for browser in [Some("Safari"), Some("Brave Browser"), None] {
            taken.opened(None, Some("https://example.com/a"), browser);
        }
        assert!(taken.problem.is_none());
        assert!(taken.steps.iter().all(SavedStep::is_sound));
        let said: Vec<String> = taken.steps.iter().map(SavedStep::label).collect();
        assert_eq!(said[0], "Open https://example.com/a in Safari");
        assert_eq!(said[2], "Open https://example.com/a");
        // One that no `open` command can name cannot be saved.
        taken.opened(None, Some("https://example.com/a"), Some("Mosaic"));
        assert_eq!(taken.problem, Some(Unsaveable::Address));
    }

    #[test]
    fn a_new_start_leaves_no_text_behind() {
        let dir = tempfile::tempdir().unwrap();
        let tasks = SavedTasks::new(dir.path().join("tasks"));
        assert_eq!(tasks.delete_all(), Ok(()));
        let task = tasks
            .save(&draft(vec![click("Next")]), "One", Vec::new())
            .unwrap();
        let good = tasks.path(&task.id).unwrap();
        for (name, text) in [
            ("00000000000000aa.json", "{broken"),
            ("00000000000000bb.tmp", "{\"text\": \"Bo Li\""),
            ("notes.txt", "somebody else's"),
        ] {
            std::fs::write(good.with_file_name(name), text).unwrap();
        }
        assert_eq!(tasks.delete_all(), Ok(()));
        let left = std::fs::read_dir(good.parent().unwrap()).unwrap();
        let left: Vec<_> = left.map(|f| f.unwrap().file_name()).collect();
        assert_eq!(left, ["notes.txt"]);
    }

    /// The file is only what this module writes, or it is not used.
    #[test]
    fn a_file_that_was_changed_is_not_used() {
        let dir = tempfile::tempdir().unwrap();
        let tasks = SavedTasks::new(dir.path());
        let steps = vec![
            SavedStep::Open {
                what: "Notes".into(),
                browser: None,
            },
            click("Next"),
        ];
        let task = tasks.save(&draft(steps), "One", Vec::new()).unwrap();
        let path = tasks.path(&task.id).unwrap();
        let good: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        let reads = |file: &Value| {
            std::fs::write(&path, file.to_string()).unwrap();
            tasks.get(&task.id).is_some()
        };
        assert!(reads(&good));
        let with = |pointer: &str, value: Value| {
            let mut file = good.clone();
            match pointer.rsplit_once('/') {
                Some((at, key)) if file.pointer(pointer).is_none() => {
                    file.pointer_mut(at).unwrap()[key] = value;
                }
                _ => *file.pointer_mut(pointer).unwrap() = value,
            }
            file
        };
        for (at, value) in [
            ("/clipyTask", json!(2)),
            ("/clipyQa", json!(1)),
            ("/extra", json!(1)),
            ("/title", json!(" ")),
            ("/title", json!("x".repeat(100))),
            ("/steps", json!([])),
            (
                "/steps",
                json!(vec![json!({"do": "open", "what": "Notes"}); 61]),
            ),
            ("/steps/0/do", json!("run")),
            ("/steps/0/what", json!("file:///etc/passwd")),
            ("/steps/0/what", json!("javascript://x")),
            ("/steps/0/what", json!("a\nb")),
            ("/steps/1/confirmed", json!(true)),
            ("/steps/1/window/app", json!("")),
            ("/steps/1/window/allow", json!(true)),
            ("/steps/1/on/name", json!("x".repeat(200))),
            ("/steps/1/on/nth", json!(2)),
            ("/steps/1/on/css", json!("a")),
            ("/steps/1/double", json!(true)),
            ("/steps/1/url", json!("https://a.example/path")),
            (
                "/steps/1",
                json!({"do": "press", "window": {"app": "A"}, "key": "ctrl+foo"}),
            ),
            (
                "/steps/1",
                json!({"do": "type", "window": {"app": "A"}, "on": {"role": "text", "name": "a"}}),
            ),
            (
                "/steps/1",
                json!({"do": "type", "window": {"app": "A"}, "on": {"role": "text", "name": "a"}, "text": "${other}"}),
            ),
            (
                "/steps/1",
                json!({"do": "scroll", "window": {"app": "A"}, "at": {"x": 2, "y": 0}, "direction": "up", "amount": 1}),
            ),
            (
                "/steps/1",
                json!({"do": "scroll", "window": {"app": "A"}, "at": {"x": 0, "y": 0}, "direction": "up", "amount": 5000}),
            ),
        ] {
            assert!(!reads(&with(at, value.clone())), "{at} {value}");
        }
        std::fs::write(&path, " ".repeat(MAX_FILE as usize + 1)).unwrap();
        assert!(tasks.list().is_empty());
        // An id comes from a page, and never leads out of the folder.
        for id in ["", "../../x", "..", "0123456789abcde/", "0123456789ABCDEFG"] {
            assert!(tasks.path(id).is_none(), "{id}");
        }
    }

    #[test]
    #[cfg(unix)]
    fn only_the_user_can_read_it_and_a_link_is_not_followed() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let tasks = SavedTasks::new(dir.path().join("tasks"));
        let task = tasks
            .save(&draft(vec![click("a")]), "One", Vec::new())
            .unwrap();
        let path = tasks.path(&task.id).unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&path), mode(&tasks.dir)), (0o600, 0o700));
        let elsewhere = dir.path().join("x.json");
        std::fs::rename(&path, &elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &path).unwrap();
        assert!(tasks.list().is_empty());
    }

    #[test]
    fn a_name_starts_it_and_nothing_else_does() {
        let dir = tempfile::tempdir().unwrap();
        let tasks = SavedTasks::new(dir.path());
        let save = |name: &str| tasks.save(&draft(vec![click("a")]), name, Vec::new());
        let one = save(" Weekly  report! ").unwrap();
        assert_eq!(one.name, "Weekly report!");
        assert_eq!(save("weekly report"), Err(SaveError::NameTaken));
        assert_eq!(save(" . "), Err(SaveError::NoName));
        let other = save("\u{092e}\u{0947}\u{0932}").unwrap();
        for said in [
            "weekly report",
            "Run weekly report.",
            "Please run Weekly Report",
            "Weekly, report",
        ] {
            assert_eq!(
                tasks.named(said).map(|t| t.id),
                Some(one.id.clone()),
                "{said}"
            );
        }
        for said in [
            "run",
            "open weekly report",
            "weekly report for Bo",
            "run the numbers",
            "",
        ] {
            assert_eq!(tasks.named(said), None, "{said}");
        }
        for (so_far, may) in [
            ("Weekly", true),
            ("run weekly re", true),
            ("weekly report for", false),
            ("open the", false),
            ("", false),
        ] {
            assert_eq!(tasks.may_be_named(so_far), may, "{so_far}");
        }
        assert_eq!(
            tasks.rename(&other.id, "WEEKLY report"),
            Err(SaveError::NameTaken)
        );
        tasks.rename(&one.id, "weekly report").unwrap();
        tasks.rename(&other.id, "Second").unwrap();
        let names: Vec<_> = tasks.list().into_iter().map(|t| t.name).collect();
        assert_eq!(names, ["Second", "weekly report"]);
        tasks.delete(&one.id).unwrap();
        tasks.delete(&one.id).unwrap();
        assert_eq!(tasks.rename(&one.id, "x"), Err(SaveError::Gone));
        assert_eq!(tasks.list().len(), 1);
    }

    #[test]
    fn an_address_that_lets_others_in_is_not_kept() {
        for url in [
            "https://a.example/login?token=abc",
            "https://a.example/#access_token=abc&x=1",
            "https://a.example/cb?code=1234",
            concat!("https://ada:pw", "@a.example/"),
        ] {
            assert!(is_private(url), "{url}");
        }
        for url in [
            "https://www.google.com/search?q=cats",
            "https://docs.example/d/1/edit#gid=0",
            "https://a.example/keys/tokens",
        ] {
            assert!(!is_private(url), "{url}");
        }
    }

    #[test]
    fn a_count_is_no_part_of_a_name() {
        for (a, b, same) in [
            ("Inbox (3) - Mail", "Inbox - Mail", true),
            ("Inbox (99+)", "inbox [4]", true),
            ("Page 1", "Page 2", false),
            ("Plan (old)", "Plan", false),
            ("a ( b", "a b", false),
        ] {
            assert_eq!(same_title(a, b), same, "{a} {b}");
        }
    }
}
