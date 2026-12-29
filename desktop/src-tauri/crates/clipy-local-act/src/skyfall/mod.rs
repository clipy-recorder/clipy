//! "Gemma 4 E2B Skyfall" as the small model that picks a control
//! (`crate::pick`): a model on the person's own Mac that was trained to
//! choose one element of a screen. Nothing it reads leaves the computer.
//!
//! Derived from Skyfall, https://github.com/PycKamil/skyfall at commit
//! 04da3e61e0dccfdb36538f21469e06a00a274afe. MIT License, Copyright (c) 2026
//! Kamil Pyć (see NOTICE). From it are the words of the question, which the
//! model was trained on and which must stay as they are, letter by letter;
//! the list of letters; how a long list is cut to 51 (`ScreenCandidates.swift`);
//! the second question in another order (`Safety.swift`); and how the library
//! is used (`litert.rs`).
//!
//! It answers with the letter of a control, or with nothing when it is not
//! sure, and then the planner decides. What it picks counts only among the
//! controls that the words nearly name, and passes the same safety gate as
//! everything else.

#[cfg(unix)]
pub mod litert;

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::pick::{Control, Controls};

/// How sure it has to be, in both orders: what Skyfall asks of a click
/// (`Cascade.swift`, `--threshold`, 0.9).
pub const SURE: f64 = 0.9;
/// It says so when no control fits.
const NONE: &str = "none";
/// One letter each: A to Z and a to z without n, which begins "none".
const MAX_CONTROLS: usize = 51;
const MAX_NAME: usize = 80;
/// It holds about 3 GB, so it goes after this long without a question.
const KEEP: Duration = Duration::from_secs(5 * 60);

fn letters() -> impl Iterator<Item = char> {
    ('A'..='Z').chain(('a'..='z').filter(|c| *c != 'n'))
}

/// A line of the list, in the words of the model.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Row {
    number: u32,
    role: String,
    label: String,
}

/// The name that macOS has for this kind of control: the model knows only
/// those.
fn ax_role(role: &str) -> String {
    let plain = role.trim();
    if plain.starts_with("AX") {
        return match plain {
            "AXToggle" => "AXCheckBox",
            "AXTabButton" => "AXRadioButton",
            "AXSearchField" => "AXTextField",
            other => other,
        }
        .to_string();
    }
    let plain = plain.to_lowercase().replace([' ', '-', '_'], "");
    let has = |kinds: &[&str]| kinds.iter().any(|k| plain.contains(k));
    let name = if has(&["link"]) {
        "AXLink"
    } else if has(&["checkbox", "checkmenu", "switch", "toggle"]) {
        "AXCheckBox"
    } else if has(&["radio", "tabitem", "pagetab"]) || plain == "tab" {
        "AXRadioButton"
    } else if has(&["menubaritem"]) {
        "AXMenuBarItem"
    } else if has(&["menuitem"]) {
        "AXMenuItem"
    } else if has(&["combobox"]) {
        "AXComboBox"
    } else if has(&["popup", "menubutton"]) {
        "AXPopUpButton"
    } else if has(&["disclosure"]) {
        "AXDisclosureTriangle"
    } else if has(&["row", "listitem", "treeitem"]) {
        "AXRow"
    } else if has(&["cell"]) {
        "AXCell"
    } else {
        "AXButton"
    };
    name.to_string()
}

/// One line without the marks that begin and end a turn: a name comes from
/// another program.
fn one_line(text: &str) -> String {
    let text = text.replace("<|", " ").replace("|>", " ");
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn rows(controls: &Controls) -> Vec<Row> {
    let row = |c: &Control| Row {
        number: c.number,
        role: ax_role(&c.role),
        label: one_line(&c.name).chars().take(MAX_NAME).collect(),
    };
    controls.0.iter().map(row).collect()
}

/// Words that name the same control. Each group is one concept.
const SAME: &[&[&str]] = &[
    &["sign", "log", "login", "logout", "signin", "signout"],
    &["out", "off", "logout", "signout"],
    &["delete", "remove", "trash", "discard", "erase", "bin"],
    &["settings", "preferences", "options", "configuration"],
    &["search", "find", "lookup"],
    &["send", "submit"],
    &["new", "create", "add", "compose"],
    &["close", "dismiss"],
    &["edit", "modify", "change", "rename"],
    &["photo", "picture", "image"],
    &["mail", "email", "message", "messages"],
    &["reload", "refresh"],
    &["buy", "purchase", "checkout", "order"],
    &["cart", "basket", "bag"],
    &["next", "continue", "proceed", "forward"],
    &["previous", "back"],
    &["ok", "accept", "agree", "allow", "confirm"],
    &["cancel", "decline", "reject", "deny"],
    &["profile", "account"],
    &["download", "downloads", "save"],
    &["play", "resume"],
    &["pause", "stop"],
    &["favorite", "favourite", "star", "like", "bookmark"],
    &["help", "support"],
    &["share", "export"],
];
/// They match half of any screen.
const COMMON: &[&str] = &[
    "the", "a", "an", "my", "button", "link", "field", "tab", "to", "of", "in", "on", "for", "and",
    "it", "me", "this", "that", "with", "is", "at", "please", "click", "press", "tap",
];

fn words(text: &str) -> BTreeSet<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty() && !COMMON.contains(w))
        .map(str::to_string)
        .collect()
}

/// How well a name answers what was said: shared words first, then words
/// with the same meaning, then shared beginnings.
fn score(label: &str, said: &BTreeSet<String>) -> u32 {
    let alike = |a: &str, b: &str| SAME.iter().any(|g| g.contains(&a) && g.contains(&b));
    let begins = |a: &str, b: &str| {
        a.chars().count() >= 4 && b.chars().count() >= 4 && (a.starts_with(b) || b.starts_with(a))
    };
    words(label)
        .iter()
        .map(|word| {
            if said.contains(word) {
                10
            } else if said.iter().any(|s| alike(s, word)) {
                6
            } else if said.iter().any(|s| begins(s, word)) {
                3
            } else {
                0
            }
        })
        .sum()
}

/// The most likely ones of a list that has more than the model has letters
/// for. A short list stays as it is, in the order of the window.
fn shortlist(mut rows: Vec<Row>, said: &str) -> Vec<Row> {
    if rows.len() > MAX_CONTROLS {
        let said = words(said);
        rows.sort_by_cached_key(|row| std::cmp::Reverse(score(&row.label, &said)));
        rows.truncate(MAX_CONTROLS);
    }
    rows
}

/// The same rows in another order, always the same one for the same rows. An
/// answer that depends on the order was a guess.
fn shuffled(rows: &[Row]) -> Vec<Row> {
    let mut hash: u64 = 0xCBF2_9CE4_8422_2325;
    let mut eat = |byte: u8| hash = (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01B3);
    for row in rows {
        for text in [&row.role, &row.label] {
            text.bytes().for_each(&mut eat);
            eat(0x1F);
        }
    }
    let mut state = hash;
    let mut next = || {
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    };
    let mut rows = rows.to_vec();
    for i in (1..rows.len()).rev() {
        let j = (next() % (i as u64 + 1)) as usize;
        rows.swap(i, j);
    }
    rows
}

/// The question up to what was said. The model was trained on these words.
fn prefix(rows: &[Row]) -> String {
    let lines: Vec<String> = letters()
        .zip(rows)
        .map(|(id, row)| format!("{id} {} \"{}\"", row.role, row.label))
        .collect();
    format!(
        "<|turn>system\nYou pick the UI element for the next step of a task. Elements of the frontmost screen, one per line as id role \"label\":\n{}\nIf no listed element fits the task, answer none.\nReply with only the element id (a single letter), or none.<turn|>\n<|turn>user\n",
        lines.join("\n")
    )
}

fn suffix(said: &str) -> String {
    format!("{said}<turn|>\n<|turn>model\n")
}

/// The most likely answer (of two alike the first), and how likely it is.
fn most_likely(scores: &[f64]) -> Option<(usize, f64)> {
    let peak = scores.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if !peak.is_finite() || scores.iter().any(|s| s.is_nan()) {
        return None;
    }
    let all: Vec<f64> = scores.iter().map(|s| (s - peak).exp()).collect();
    let best = all.iter().position(|p| *p == 1.0)?;
    Some((best, 1.0 / all.iter().sum::<f64>()))
}

/// What the library does for a model. A reading is dropped before the model.
pub trait Scores {
    type Read;
    /// Reads the beginning of a question.
    fn read(&self, text: &str) -> Result<Self::Read, String>;
    /// Reads on from there. The beginning can be used again.
    fn read_on(&self, from: &Self::Read, text: &str) -> Result<Self::Read, String>;
    /// How likely each answer is after what was read, as logarithms.
    fn score(&self, after: &Self::Read, answers: &[String]) -> Result<Vec<f64>, String>;
}

/// A loaded model and the two lists it has read: most of the wait is for
/// that, and it can be done while the person still speaks.
struct Loaded<S: Scores> {
    read: [Option<(String, S::Read)>; 2],
    model: S,
}

impl<S: Scores> Loaded<S> {
    fn new(model: S) -> Self {
        Self {
            read: [None, None],
            model,
        }
    }

    fn prepare(&mut self, rows: &[Row]) -> Result<(), String> {
        self.read_list(0, rows)?;
        self.read_list(1, &shuffled(rows))
    }

    fn read_list(&mut self, slot: usize, rows: &[Row]) -> Result<(), String> {
        let text = prefix(rows);
        if !matches!(&self.read[slot], Some((have, _)) if *have == text) {
            self.read[slot] = None;
            let read = self.model.read(&text)?;
            self.read[slot] = Some((text, read));
        }
        Ok(())
    }

    fn ask(&mut self, slot: usize, rows: &[Row], said: &str) -> Result<Option<u32>, String> {
        self.read_list(slot, rows)?;
        let Some((_, list)) = &self.read[slot] else {
            return Ok(None);
        };
        let after = self.model.read_on(list, &suffix(said))?;
        let mut answers: Vec<String> = letters()
            .take(rows.len())
            .map(|id| id.to_string())
            .collect();
        answers.push(NONE.to_string());
        let scores = self.model.score(&after, &answers)?;
        if scores.len() != answers.len() {
            return Err(format!("{} of {} scores", scores.len(), answers.len()));
        }
        Ok(most_likely(&scores)
            .filter(|(_, p)| *p >= SURE)
            .and_then(|(best, _)| rows.get(best))
            .map(|row| row.number))
    }

    /// The control that was meant, when it is sure of the same one twice.
    fn choose(&mut self, controls: &Controls, said: &str) -> Result<Option<u32>, String> {
        let said = one_line(&crate::instant::plain(said).1);
        let rows = shortlist(rows(controls), &said);
        if rows.is_empty() || said.is_empty() {
            return Ok(None);
        }
        let Some(first) = self.ask(0, &rows, &said)? else {
            return Ok(None);
        };
        let second = self.ask(1, &shuffled(&rows), &said)?;
        Ok(second.filter(|second| *second == first))
    }
}

/// Where everything is.
#[derive(Clone, Debug)]
pub struct Files {
    /// `liblitert-lm.dylib`.
    pub library: std::path::PathBuf,
    /// The folder with `libLiteRtDispatch_AppleCoreAI.dylib`.
    pub dispatch: std::path::PathBuf,
    /// The `.litertlm` file.
    pub model: std::path::PathBuf,
    /// About 1 GB that the first start makes, so that the next is quick.
    pub cache: std::path::PathBuf,
}

/// What [`Skyfall::pick`] has to say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// It is not loaded (yet), so nobody was asked.
    NotReady,
    /// It is not sure, or took too long.
    Unsure,
    Control(u32),
}

enum Ask {
    /// Load, and read this list when nothing newer came.
    Ready(u64, Controls),
    Pick {
        controls: Controls,
        said: String,
        until: Instant,
        answer: SyncSender<Option<u32>>,
    },
    /// Free the memory, and say when that is done.
    LetGo(SyncSender<()>),
}

/// What happened on the model's thread, for the log.
#[derive(Debug)]
pub enum News {
    Loaded(Duration),
    LetGo,
    Failed(String),
}

/// The model on a thread of its own. Nothing here waits for it longer than
/// it was told to.
pub struct Skyfall {
    asks: Mutex<Sender<Ask>>,
    loaded: Arc<AtomicBool>,
    newest: Arc<AtomicU64>,
}

impl Skyfall {
    /// Nothing is loaded before [`Skyfall::ready`]. After a failure it is not
    /// tried again before [`Skyfall::let_go`].
    pub fn new(files: Files, news: impl Fn(News) + Send + 'static) -> Self {
        #[cfg(unix)]
        let open = move || litert::Model::open(&files);
        // No Mac, so nobody gets here.
        #[cfg(not(unix))]
        let open = move || Err::<Never, _>(format!("not here: {files:?}"));
        Self::with(open, news, KEEP)
    }

    fn with<S: Scores>(
        open: impl Fn() -> Result<S, String> + Send + 'static,
        news: impl Fn(News) + Send + 'static,
        keep: Duration,
    ) -> Self {
        let (asks, next) = mpsc::channel();
        let (loaded, newest) = (Arc::new(AtomicBool::new(false)), Arc::default());
        let (is_loaded, latest) = (loaded.clone(), Arc::clone(&newest));
        // Without the thread nobody answers, and the planner decides.
        let _ = std::thread::Builder::new()
            .name("clipy-control-model".into())
            .spawn(move || work(&next, &open, &news, keep, &is_loaded, &latest));
        Self {
            asks: Mutex::new(asks),
            loaded,
            newest,
        }
    }

    fn send(&self, ask: Ask) -> bool {
        let asks = self.asks.lock().unwrap_or_else(|e| e.into_inner());
        asks.send(ask).is_ok()
    }

    pub fn loaded(&self) -> bool {
        self.loaded.load(Ordering::SeqCst)
    }

    /// Loads it if need be and reads the list, in the background.
    pub fn ready(&self, controls: &Controls) {
        let newest = self.newest.fetch_add(1, Ordering::SeqCst) + 1;
        self.send(Ask::Ready(newest, controls.clone()));
    }

    /// Which control was meant. Takes no longer than `wait`.
    pub fn pick(&self, controls: &Controls, said: &str, wait: Duration) -> Answer {
        if !self.loaded() {
            return Answer::NotReady;
        }
        self.newest.fetch_add(1, Ordering::SeqCst);
        let (answer, hear) = mpsc::sync_channel(1);
        self.send(Ask::Pick {
            controls: controls.clone(),
            said: said.to_string(),
            until: Instant::now() + wait,
            answer,
        });
        match hear.recv_timeout(wait) {
            Ok(Some(number)) => Answer::Control(number),
            _ => Answer::Unsure,
        }
    }

    /// Frees its memory. False when that is not done within `wait`: it is
    /// still loading, which nothing can stop.
    pub fn let_go(&self, wait: Duration) -> bool {
        let (done, hear) = mpsc::sync_channel(1);
        !self.send(Ask::LetGo(done)) || hear.recv_timeout(wait) != Err(RecvTimeoutError::Timeout)
    }
}

fn work<S: Scores>(
    asks: &Receiver<Ask>,
    open: &dyn Fn() -> Result<S, String>,
    news: &dyn Fn(News),
    keep: Duration,
    is_loaded: &AtomicBool,
    newest: &AtomicU64,
) {
    let mut loaded: Option<Loaded<S>> = None;
    let mut broken = false;
    loop {
        let ask = if loaded.is_some() {
            asks.recv_timeout(keep)
        } else {
            asks.recv().map_err(|_| RecvTimeoutError::Disconnected)
        };
        let result = match ask {
            Ok(Ask::Ready(number, controls)) => {
                if loaded.is_none() && !broken {
                    let start = Instant::now();
                    match open() {
                        Ok(model) => {
                            loaded = Some(Loaded::new(model));
                            is_loaded.store(true, Ordering::SeqCst);
                            news(News::Loaded(start.elapsed()));
                        }
                        Err(why) => {
                            broken = true;
                            news(News::Failed(why));
                        }
                    }
                }
                // A longer list waits for the words, which say what to leave
                // out.
                let fits = (1..=MAX_CONTROLS).contains(&controls.0.len());
                match &mut loaded {
                    Some(model) if fits && newest.load(Ordering::SeqCst) == number => {
                        model.prepare(&rows(&controls))
                    }
                    _ => Ok(()),
                }
            }
            Ok(Ask::Pick {
                controls,
                said,
                until,
                answer,
            }) => match &mut loaded {
                Some(model) if Instant::now() < until => {
                    model.choose(&controls, &said).map(|picked| {
                        let _ = answer.send(picked);
                    })
                }
                _ => Ok(()),
            },
            Ok(Ask::LetGo(done)) => {
                is_loaded.store(false, Ordering::SeqCst);
                broken = false;
                if loaded.take().is_some() {
                    news(News::LetGo);
                }
                let _ = done.send(());
                Ok(())
            }
            Err(RecvTimeoutError::Timeout) => {
                is_loaded.store(false, Ordering::SeqCst);
                loaded = None;
                news(News::LetGo);
                Ok(())
            }
            Err(RecvTimeoutError::Disconnected) => return,
        };
        if let Err(why) = result {
            // What it had read can be half done. It is not asked again.
            is_loaded.store(false, Ordering::SeqCst);
            (loaded, broken) = (None, true);
            news(News::Failed(why));
        }
    }
}

#[cfg(not(unix))]
enum Never {}

#[cfg(not(unix))]
impl Scores for Never {
    type Read = ();
    fn read(&self, _: &str) -> Result<(), String> {
        match *self {}
    }
    fn read_on(&self, _: &(), _: &str) -> Result<(), String> {
        match *self {}
    }
    fn score(&self, _: &(), _: &[String]) -> Result<Vec<f64>, String> {
        match *self {}
    }
}

#[cfg(test)]
mod tests;
