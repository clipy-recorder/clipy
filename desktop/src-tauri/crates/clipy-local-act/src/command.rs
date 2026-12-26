//! The commands a planner can give, one per line.

use std::fmt;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Button {
    #[default]
    Left,
    Right,
    Middle,
}

impl Button {
    pub fn id(self) -> &'static str {
        match self {
            Button::Left => "left",
            Button::Right => "right",
            Button::Middle => "middle",
        }
    }
}

/// Where a command points. Coordinates are pixels of the window screenshot the
/// planner was shown; `Element` is a row of the window tree it was shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Place {
    Element(u32),
    At(i32, i32),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "verb", rename_all = "camelCase")]
pub enum Command {
    /// `press #N` and `click #N`.
    Press { element: u32 },
    /// `click X Y [left|right|middle] [xN]`
    Click {
        x: i32,
        y: i32,
        button: Button,
        count: u8,
    },
    /// `type #N "text"` and `type "text"`
    Type { element: Option<u32>, text: String },
    /// `key KEY[+KEY]`, modifiers first, names normalized.
    Key { keys: Vec<String> },
    /// `scroll X Y DX DY`. `at` is None only for instant commands: the middle
    /// of the window.
    Scroll {
        at: Option<(i32, i32)>,
        dx: i32,
        dy: i32,
    },
    /// `drag X1 Y1 X2 Y2`
    Drag { x1: i32, y1: i32, x2: i32, y2: i32 },
    /// `open "App or URL"`
    Open { what: String },
    /// `wait MS`
    Wait { ms: u32 },
    /// `say "text"`
    Say { text: String },
    /// `done "summary"`
    Done { summary: String },
    /// `ask "question"`
    Ask { question: String },
    /// `point #N ["label"]` and `point X Y ["label"]`
    Point { place: Place, label: Option<String> },
    /// `circle X Y R`
    Circle { x: i32, y: i32, r: i32 },
    /// `arrow X1 Y1 X2 Y2`
    Arrow { x1: i32, y1: i32, x2: i32, y2: i32 },
    /// `highlight X Y W H`
    Highlight { x: i32, y: i32, w: i32, h: i32 },
    /// `clear`
    Clear,
    /// `step N`: which step of a guide's material this answer is about.
    Step { n: u32 },
}

impl Command {
    /// The verb as it is written.
    pub fn verb(&self) -> &'static str {
        match self {
            Command::Press { .. } => "press",
            Command::Click { .. } => "click",
            Command::Type { .. } => "type",
            Command::Key { .. } => "key",
            Command::Scroll { .. } => "scroll",
            Command::Drag { .. } => "drag",
            Command::Open { .. } => "open",
            Command::Wait { .. } => "wait",
            Command::Say { .. } => "say",
            Command::Done { .. } => "done",
            Command::Ask { .. } => "ask",
            Command::Point { .. } => "point",
            Command::Circle { .. } => "circle",
            Command::Arrow { .. } => "arrow",
            Command::Highlight { .. } => "highlight",
            Command::Clear => "clear",
            Command::Step { .. } => "step",
        }
    }

    /// Does it change anything on the computer? Written as the list of verbs
    /// that do not, so a verb added later acts until it is listed here.
    pub fn acts(&self) -> bool {
        !matches!(
            self,
            Command::Wait { .. }
                | Command::Say { .. }
                | Command::Done { .. }
                | Command::Ask { .. }
                | Command::Point { .. }
                | Command::Circle { .. }
                | Command::Arrow { .. }
                | Command::Highlight { .. }
                | Command::Clear
                | Command::Step { .. }
        )
    }

    /// Does it only draw on the overlay?
    pub fn draws(&self) -> bool {
        matches!(
            self,
            Command::Point { .. }
                | Command::Circle { .. }
                | Command::Arrow { .. }
                | Command::Highlight { .. }
                | Command::Clear
        )
    }

    /// The window tree row it names.
    pub fn element(&self) -> Option<u32> {
        match self {
            Command::Press { element } => Some(*element),
            Command::Type { element, .. } => *element,
            Command::Point {
                place: Place::Element(n),
                ..
            } => Some(*n),
            _ => None,
        }
    }
}

/// Double-quoted with the escapes the parser reads.
pub fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The command as a line the parser accepts.
impl fmt::Display for Command {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = |l: &Option<String>| {
            l.as_ref()
                .map_or(String::new(), |l| format!(" {}", quote(l)))
        };
        match self {
            Command::Press { element } => write!(f, "press #{element}"),
            Command::Click {
                x,
                y,
                button,
                count,
            } => {
                write!(f, "click {x} {y}")?;
                if *button != Button::Left {
                    write!(f, " {}", button.id())?;
                }
                if *count != 1 {
                    write!(f, " x{count}")?;
                }
                Ok(())
            }
            Command::Type {
                element: None,
                text,
            } => write!(f, "type {}", quote(text)),
            Command::Type {
                element: Some(n),
                text,
            } => write!(f, "type #{n} {}", quote(text)),
            Command::Key { keys } => write!(f, "key {}", keys.join("+")),
            Command::Scroll { at, dx, dy } => {
                let (x, y) = at.unwrap_or((0, 0));
                write!(f, "scroll {x} {y} {dx} {dy}")
            }
            Command::Drag { x1, y1, x2, y2 } => write!(f, "drag {x1} {y1} {x2} {y2}"),
            Command::Open { what } => write!(f, "open {}", quote(what)),
            Command::Wait { ms } => write!(f, "wait {ms}"),
            Command::Say { text } => write!(f, "say {}", quote(text)),
            Command::Done { summary } => write!(f, "done {}", quote(summary)),
            Command::Ask { question } => write!(f, "ask {}", quote(question)),
            Command::Point {
                place: Place::Element(n),
                label: l,
            } => write!(f, "point #{n}{}", label(l)),
            Command::Point {
                place: Place::At(x, y),
                label: l,
            } => write!(f, "point {x} {y}{}", label(l)),
            Command::Circle { x, y, r } => write!(f, "circle {x} {y} {r}"),
            Command::Arrow { x1, y1, x2, y2 } => write!(f, "arrow {x1} {y1} {x2} {y2}"),
            Command::Highlight { x, y, w, h } => write!(f, "highlight {x} {y} {w} {h}"),
            Command::Clear => write!(f, "clear"),
            Command::Step { n } => write!(f, "step {n}"),
        }
    }
}
