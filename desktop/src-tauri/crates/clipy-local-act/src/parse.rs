//! Reads a planner's reply: one command per line, by a strict grammar. A line
//! that is unknown or malformed stops everything after it.
//!
//! The limits are derived from Freefall (MIT, Copyright (c) 2026 Freefall
//! contributors), <https://github.com/walidboulanouar/freefall> at commit
//! c7435af74fcb071677eed4f248e99be0df3bfd54, `src/freefall/commands.py`. See
//! NOTICE.

use crate::command::{Button, Command, Place};
use crate::safety::Chord;

/// Commands in one reply.
pub const MAX_COMMANDS: usize = 12;
/// Characters in one quoted text.
pub const MAX_TEXT: usize = 4000;
pub const MAX_WAIT_MS: u32 = 10_000;
const MAX_COORDINATE: i32 = 20_000;
const MAX_SCROLL: i32 = 5000;
/// A line longer than this is not a command, whatever it starts with.
const MAX_LINE: usize = MAX_TEXT * 4 + 200;

/// Why a line is not a command. `line` is cut short.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("\"{line}\": {reason}")]
pub struct ParseError {
    pub line: String,
    pub reason: String,
}

#[derive(Debug)]
struct Token {
    quoted: bool,
    text: String,
}

fn tokenize(line: &str) -> Result<Vec<Token>, String> {
    let mut tokens = Vec::new();
    let mut chars = line.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c == ' ' || c == '\t' {
            chars.next();
            continue;
        }
        let mut text = String::new();
        if c == '"' {
            chars.next();
            loop {
                match chars.next() {
                    None => return Err("the quote is not closed".into()),
                    Some('"') => break,
                    Some('\\') => match chars.next() {
                        Some('"') => text.push('"'),
                        Some('\\') => text.push('\\'),
                        Some('n') => text.push('\n'),
                        Some('t') => text.push('\t'),
                        other => {
                            let other = other.map(String::from).unwrap_or_default();
                            return Err(format!("unknown escape \\{other}"));
                        }
                    },
                    Some(c) => text.push(c),
                }
            }
            if chars.peek().is_some_and(|c| *c != ' ' && *c != '\t') {
                return Err("text after the closing quote".into());
            }
            tokens.push(Token { quoted: true, text });
            continue;
        }
        while let Some(&c) = chars.peek() {
            match c {
                ' ' | '\t' => break,
                '"' => return Err("a quote inside a word".into()),
                c => text.push(c),
            }
            chars.next();
        }
        tokens.push(Token {
            quoted: false,
            text,
        });
    }
    Ok(tokens)
}

/// The words after the verb.
struct Args(std::vec::IntoIter<Token>);

impl Args {
    fn peek(&self) -> Option<&Token> {
        self.0.as_slice().first()
    }

    fn word(&self) -> Option<&str> {
        self.peek().filter(|t| !t.quoted).map(|t| t.text.as_str())
    }

    fn is_mark(&self) -> bool {
        self.word().is_some_and(|w| w.starts_with('#'))
    }

    fn mark(&mut self) -> Result<u32, String> {
        self.0
            .next()
            .filter(|t| !t.quoted)
            .and_then(|t| {
                let digits = t.text.strip_prefix('#')?;
                let plain =
                    (1..=5).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit());
                plain.then(|| digits.parse().ok())?
            })
            .ok_or_else(|| "expected a mark like #12".into())
    }

    fn int(&mut self, what: &str, min: i32, max: i32) -> Result<i32, String> {
        let token = self.0.next().filter(|t| !t.quoted);
        let digits = token.as_ref().map(|t| t.text.as_str()).unwrap_or("");
        let bare = digits.strip_prefix('-').unwrap_or(digits);
        if bare.is_empty() || bare.len() > 6 || !bare.bytes().all(|b| b.is_ascii_digit()) {
            return Err(format!("expected a whole number for {what}"));
        }
        let n: i32 = digits.parse().map_err(|_| "not a number".to_string())?;
        if n < min || n > max {
            return Err(format!("{what} is out of range"));
        }
        Ok(n)
    }

    fn at(&mut self, what: &str) -> Result<i32, String> {
        self.int(what, 0, MAX_COORDINATE)
    }

    fn text(&mut self, what: &str) -> Result<String, String> {
        let token = self
            .0
            .next()
            .filter(|t| t.quoted)
            .ok_or_else(|| format!("expected {what} in quotes"))?;
        if token.text.trim().is_empty() {
            return Err(format!("{what} is empty"));
        }
        if token.text.chars().count() > MAX_TEXT {
            return Err(format!("{what} is too long"));
        }
        Ok(token.text)
    }

    fn label(&mut self) -> Result<Option<String>, String> {
        self.peek()
            .is_some()
            .then(|| self.text("a label"))
            .transpose()
    }
}

/// Named keys the driver knows, besides single characters.
fn is_key(name: &str) -> bool {
    let mut chars = name.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        return !c.is_control() && !c.is_whitespace();
    }
    matches!(
        name,
        "enter"
            | "tab"
            | "escape"
            | "space"
            | "backspace"
            | "delete"
            | "insert"
            | "home"
            | "end"
            | "pageup"
            | "pagedown"
            | "up"
            | "down"
            | "left"
            | "right"
    ) || name
        .strip_prefix('f')
        .and_then(|n| n.parse::<u8>().ok())
        .is_some_and(|n| (1..=24).contains(&n))
}

/// "Control+Shift+T" as `["ctrl", "shift", "t"]`. None: not one key press.
pub fn parse_keys(keys: &str) -> Option<Vec<String>> {
    let chord = Chord::parse(keys)?;
    if !is_key(&chord.key) {
        return None;
    }
    let mut out: Vec<String> = chord.mods.iter().map(|m| m.to_string()).collect();
    out.push(chord.key);
    Some(out)
}

fn command(line: &str) -> Result<Command, String> {
    if line.len() > MAX_LINE {
        return Err("too long".into());
    }
    if line.chars().any(|c| c.is_control() && c != '\t') {
        return Err("control characters".into());
    }
    let mut tokens = tokenize(line)?.into_iter();
    let verb = tokens
        .next()
        .filter(|t| !t.quoted)
        .ok_or("no command")?
        .text;
    let mut args = Args(tokens);
    let command = match verb.as_str() {
        "press" => Command::Press {
            element: args.mark()?,
        },
        "click" if args.is_mark() => Command::Press {
            element: args.mark()?,
        },
        "click" => {
            let (x, y) = (args.at("X")?, args.at("Y")?);
            let button = match args.word() {
                Some("left") => Some(Button::Left),
                Some("right") => Some(Button::Right),
                Some("middle") => Some(Button::Middle),
                _ => None,
            };
            if button.is_some() {
                args.0.next();
            }
            let count = match args.word() {
                Some("x1") => Some(1),
                Some("x2") => Some(2),
                Some("x3") => Some(3),
                _ => None,
            };
            if count.is_some() {
                args.0.next();
            }
            Command::Click {
                x,
                y,
                button: button.unwrap_or_default(),
                count: count.unwrap_or(1),
            }
        }
        "type" => Command::Type {
            element: args.is_mark().then(|| args.mark()).transpose()?,
            text: args.text("the text")?,
        },
        "key" => {
            let token = args
                .0
                .next()
                .filter(|t| !t.quoted)
                .ok_or("expected a key like Return or ctrl+s")?;
            Command::Key {
                keys: parse_keys(&token.text).ok_or(format!("unknown key {}", token.text))?,
            }
        }
        "scroll" => Command::Scroll {
            at: Some((args.at("X")?, args.at("Y")?)),
            dx: args.int("DX", -MAX_SCROLL, MAX_SCROLL)?,
            dy: args.int("DY", -MAX_SCROLL, MAX_SCROLL)?,
        },
        "drag" => Command::Drag {
            x1: args.at("X1")?,
            y1: args.at("Y1")?,
            x2: args.at("X2")?,
            y2: args.at("Y2")?,
        },
        "open" => Command::Open {
            what: args.text("an app or address")?,
        },
        "wait" => Command::Wait {
            ms: args.int("MS", 0, MAX_WAIT_MS as i32)? as u32,
        },
        "say" => Command::Say {
            text: args.text("the words")?,
        },
        "done" => Command::Done {
            // Some models end with the bare word.
            summary: match args.peek() {
                None => "Done.".into(),
                Some(_) => args.text("a summary")?,
            },
        },
        "ask" => Command::Ask {
            question: args.text("a question")?,
        },
        "point" => {
            let place = if args.is_mark() {
                Place::Element(args.mark()?)
            } else {
                Place::At(args.at("X")?, args.at("Y")?)
            };
            Command::Point {
                place,
                label: args.label()?,
            }
        }
        "circle" => Command::Circle {
            x: args.at("X")?,
            y: args.at("Y")?,
            r: args.int("R", 1, 5000)?,
        },
        "arrow" => Command::Arrow {
            x1: args.at("X1")?,
            y1: args.at("Y1")?,
            x2: args.at("X2")?,
            y2: args.at("Y2")?,
        },
        "highlight" => Command::Highlight {
            x: args.at("X")?,
            y: args.at("Y")?,
            w: args.int("W", 1, MAX_COORDINATE)?,
            h: args.int("H", 1, MAX_COORDINATE)?,
        },
        "clear" => Command::Clear,
        "step" => Command::Step {
            n: args.int("N", 1, 999)? as u32,
        },
        other => return Err(format!("unknown command {}", short(other))),
    };
    match args.peek() {
        Some(extra) => Err(format!("unexpected {}", short(&extra.text))),
        None => Ok(command),
    }
}

fn short(text: &str) -> String {
    text.chars().take(60).collect()
}

/// One line, spaces around it ignored.
pub fn parse_line(line: &str) -> Result<Command, ParseError> {
    let line = line.trim_matches([' ', '\t', '\r']);
    command(line).map_err(|reason| ParseError {
        line: line.chars().take(120).collect(),
        reason,
    })
}

/// Reads a reply while it is still arriving. A command comes out when its
/// whole line is there, never before.
#[derive(Debug, Default)]
pub(crate) struct Stream {
    rest: String,
    count: usize,
    /// `done` and `ask` end a reply.
    ended: bool,
    broken: bool,
}

impl Stream {
    pub fn push(&mut self, text: &str, out: &mut Vec<Result<Command, ParseError>>) {
        if self.broken {
            return;
        }
        self.rest.push_str(text);
        while let Some(end) = self.rest.find('\n') {
            let line: String = self.rest.drain(..=end).collect();
            self.line(&line[..end], out);
            if self.broken {
                return;
            }
        }
        // A line that will never be a command is not worth waiting for.
        if self.rest.len() > MAX_LINE {
            let line = std::mem::take(&mut self.rest);
            self.line(&line, out);
        }
    }

    /// The reply is complete, so its last line is too.
    pub fn finish(&mut self, out: &mut Vec<Result<Command, ParseError>>) {
        let line = std::mem::take(&mut self.rest);
        if !self.broken {
            self.line(&line, out);
        }
    }

    fn line(&mut self, line: &str, out: &mut Vec<Result<Command, ParseError>>) {
        if line.trim().is_empty() {
            return;
        }
        let refuse = |reason: String| {
            Err(ParseError {
                line: line.trim().chars().take(120).collect(),
                reason,
            })
        };
        let parsed = if self.ended {
            refuse("nothing may follow done or ask".into())
        } else if self.count >= MAX_COMMANDS {
            refuse(format!("more than {MAX_COMMANDS} commands in one go"))
        } else {
            parse_line(line)
        };
        self.count += 1;
        match &parsed {
            Ok(command) => {
                self.ended = matches!(command, Command::Done { .. } | Command::Ask { .. })
            }
            Err(_) => self.broken = true,
        }
        out.push(parsed);
    }
}

/// A complete reply: every command, or the first bad line and nothing at all.
pub fn parse_batch(reply: &str) -> Result<Vec<Command>, ParseError> {
    let mut stream = Stream::default();
    let mut out = Vec::new();
    stream.push(reply, &mut out);
    stream.finish(&mut out);
    let commands: Vec<Command> = out.into_iter().collect::<Result<_, _>>()?;
    if commands.is_empty() {
        return Err(ParseError {
            line: String::new(),
            reason: "no commands".into(),
        });
    }
    Ok(commands)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_command_prints_as_a_line_that_reads_back() {
        for line in [
            "press #12",
            "click 10 20",
            "click 10 20 right",
            "click 10 20 x2",
            "click 10 20 middle x3",
            "type #4 \"say \\\"hi\\\"\\n\\tback\\\\slash\"",
            "type \"naïve 日本 😀\"",
            "key ctrl+shift+t",
            "key enter",
            "key +",
            "key ctrl++",
            "key f12",
            "scroll 5 6 0 -240",
            "drag 1 2 3 4",
            "open \"Text Editor\"",
            "wait 300",
            "say \"Looking\"",
            "done \"Saved\"",
            "ask \"Which file?\"",
            "point #3 \"Here\"",
            "point 1 2",
            "circle 1 2 3",
            "arrow 1 2 3 4",
            "highlight 1 2 3 4",
            "clear",
            "step 3",
        ] {
            let command = parse_line(line).unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(command.to_string(), line);
        }
        assert_eq!(parse_line("click #3"), parse_line("press #3"));
        assert_eq!(
            parse_line("key Control+Return"),
            parse_line("key ctrl+enter")
        );
    }

    #[test]
    fn anything_else_is_not_a_command() {
        for line in [
            "",
            "Press #1",
            "press 1",
            "press #",
            "press #123456",
            "press #1 #2",
            "press \"#1\"",
            "click 1",
            "click -1 2",
            "click 1.5 2",
            "click 1 2 x9",
            "click 1 2 x2 right",
            "click 99999999 1",
            "type #1 hello",
            "type \"\"",
            "type \"a",
            "type \"a\"b",
            "type \"a\\x\"",
            "type \"a\" \"b\"",
            "key",
            "key ctrl",
            "key hyper+a",
            "key banana",
            "key \"a\"",
            "scroll 1 2 3",
            "scroll 1 2 0 99999",
            "wait -1",
            "wait 60000",
            "open Notes",
            "open \"  \"",
            "run \"rm -rf /\"",
            "mode drive",
            "```",
            "I will press the button.",
            "press #1; press #2",
            "say \"a\u{7}\"",
            "circle 1 2 0",
            "\"press\" #1",
        ] {
            assert!(parse_line(line).is_err(), "{line:?} was read as a command");
        }
        let long = format!("type \"{}\"", "a".repeat(MAX_TEXT + 1));
        assert!(parse_line(&long).is_err());
    }

    #[test]
    fn one_bad_line_stops_the_whole_reply() {
        let bad = parse_batch("press #1\nSure, now the next one:\npress #2").unwrap_err();
        assert!(bad.to_string().contains("Sure"));
        assert!(parse_batch("done \"x\"\npress #1").is_err());
        assert!(parse_batch("done").is_ok() && parse_batch("done it").is_err());
        assert!(parse_batch(" \n\n").is_err());
        let many = "wait 1\n".repeat(MAX_COMMANDS + 1);
        assert!(parse_batch(&many).is_err());
        assert_eq!(
            parse_batch("\r\npress #1\r\n\n  press #2 \n")
                .unwrap()
                .len(),
            2
        );
    }

    #[test]
    fn a_line_runs_once_it_is_whole_and_not_before() {
        let mut stream = Stream::default();
        let mut out = Vec::new();
        for piece in ["pre", "ss #1", "2\nty", "pe \"half of", " it\""] {
            stream.push(piece, &mut out);
        }
        assert_eq!(out, [Ok(Command::Press { element: 12 })]);
        stream.push("\n", &mut out);
        assert_eq!(out.len(), 2);
        // Nothing after a bad line.
        out.clear();
        stream.push("oops\npress #1\n", &mut out);
        stream.push("press #2\n", &mut out);
        stream.finish(&mut out);
        assert_eq!(out.len(), 1);
        assert!(out[0].is_err());
    }
}
