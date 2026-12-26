//! What the planner is told each turn. It gets the whole window when that is
//! needed and only the changes in between. Older looks leave the conversation.

use std::time::Instant;

use crate::config::Before;
use crate::event::Outcome;
use crate::folder::{one_line, random_u32};
use crate::look::Look;
use crate::planner::{prompt::untrusted, Message, Role};

/// Turns between two complete looks.
const FULL_EVERY: u32 = 4;
/// Exchanges kept. The task is repeated in front of them.
const KEEP: usize = 12;
/// Room around a changed area, so that it can be recognized.
const MARGIN: usize = 32;
/// A blinking caret has moved; nothing worth a picture has.
const SMALL: usize = 24;
/// Steps told of a run that is over.
const MAX_STEPS_TOLD: usize = 20;

struct Turn {
    /// The engine's own words.
    head: String,
    /// What was read from the window. Dropped once a newer full look exists.
    screen: String,
    image: Option<Vec<u8>>,
    full: bool,
    answer: String,
}

pub(crate) struct History {
    /// What the person taught (`teach::told`). It comes first.
    taught: String,
    /// What a guide is made from (`guide::told`).
    guide: String,
    /// What came before the task, the engine's own words around it.
    before: String,
    /// All that the person said for this run.
    task: String,
    turns: Vec<Turn>,
    last: Option<Look>,
    since_full: u32,
    /// The planner looks at pictures. Without, none is sent or spoken of.
    pictures: bool,
}

impl History {
    pub fn new(task: &str, before: &[Before], pictures: bool) -> History {
        History {
            taught: String::new(),
            guide: String::new(),
            before: told(before),
            task: task.to_string(),
            turns: Vec::new(),
            last: None,
            since_full: 0,
            pictures,
        }
    }

    /// What the person taught (`teach::told`). It comes first.
    pub fn taught(&mut self, told: &str) {
        self.taught = told.to_string();
    }

    /// What a guide is made from (`guide::told`).
    pub fn guides(&mut self, told: &str) {
        self.guide = told.to_string();
    }

    /// The person said more. The turn that comes next has to say so too: a
    /// planner that remembers gets only that.
    pub fn goes_on(&mut self, words: &str) {
        self.task += &format!("\nThen they said:\n{words}");
    }

    /// Another planner goes on from here. It gets the whole window next, and
    /// of earlier tasks only what it may know.
    pub fn passed_on(&mut self, before: &[Before], pictures: bool) {
        self.before = told(before);
        self.pictures = pictures;
        self.since_full = FULL_EVERY;
        if pictures {
            return;
        }
        for turn in &mut self.turns {
            turn.image = None;
            let lines = turn.head.lines();
            turn.head = lines
                .filter(|l| !l.starts_with("The picture shows"))
                .map(|l| format!("{l}\n"))
                .collect();
        }
    }

    /// The messages for a turn. `since`: when the last action was finished.
    /// `notes`: what came of the commands before.
    pub fn add(&mut self, look: &Look, since: Option<Instant>, notes: &[String]) -> Vec<Message> {
        let mut head = String::new();
        for note in notes {
            head += &format!("- {note}\n");
        }
        if let (Some(done), Some(old)) = (since, &self.last) {
            let ms = look.at.saturating_duration_since(done).as_millis();
            let changed = if look.differs(old) {
                "It changed since you last saw it."
            } else {
                "Nothing in it changed since you last saw it."
            };
            head += &format!(
                "The window was read {ms} ms after your last command was finished. {changed}\n"
            );
        }
        let changes = match &self.last {
            Some(old) if self.since_full < FULL_EVERY => look.changes_since(old),
            _ => None,
        };
        let full = changes.is_none();
        let mut screen = format!("Window \"{}\" of {}", look.window.title, look.window.app);
        if let Some(url) = &look.url {
            screen += &format!(", page {url}");
        }
        screen.push('\n');
        let image = match changes {
            None => {
                self.since_full = 0;
                // Newer than everything before it.
                for turn in &mut self.turns {
                    turn.image = None;
                    turn.screen.clear();
                }
                screen += &look.full_text();
                look.shot.as_ref().map(|s| s.png.clone())
            }
            Some(changes) => {
                self.since_full += 1;
                screen += "Only what is different from the last look:\n";
                screen += if changes.is_empty() {
                    "(no control or word)"
                } else {
                    &changes
                };
                self.part(look, &mut head)
            }
        }
        .filter(|_| self.pictures);
        if full && image.is_some() {
            head += "The picture shows the whole window.\n";
        }
        if look.window.id == 0 {
            head += "There is no window to work in. Open the app the task needs, or ask.\n";
            screen.clear();
        }
        self.last = Some(look.clone());
        self.turns.push(Turn {
            head,
            screen: if screen.is_empty() {
                screen
            } else {
                untrusted(&screen, &format!("{:08x}", random_u32()))
            },
            image,
            full,
            answer: String::new(),
        });
        if self.turns.len() > KEEP {
            // The last full look has to stay: later ones build on it.
            let last_full = self.turns.iter().rposition(|t| t.full).unwrap_or(0);
            let drop = (self.turns.len() - KEEP).min(last_full);
            self.turns.drain(..drop);
        }
        self.messages()
    }

    /// A picture of what changed, with where it belongs.
    fn part(&self, look: &Look, head: &mut String) -> Option<Vec<u8>> {
        if !self.pictures {
            return None;
        }
        let new = &look.shot.as_ref()?.pixels;
        let old = &self.last.as_ref()?.shot.as_ref()?.pixels;
        let (x, y, w, h) = new.changed_box(old)?;
        if w * h < SMALL {
            return None;
        }
        if w * h * 2 > new.w * new.h {
            *head += "The picture shows the whole window.\n";
            return Some(look.shot.as_ref()?.png.clone());
        }
        let (left, top) = (x.saturating_sub(MARGIN), y.saturating_sub(MARGIN));
        let part = new.crop(left, top, x + w + MARGIN - left, y + h + MARGIN - top);
        *head += &format!(
            "The picture shows only the part that changed: its top left corner is at {left},{top} of the window's picture, and it is {}x{}. Commands always count from the window's corner.\n",
            part.w, part.h
        );
        part.encode()
    }

    /// Right after an answer, while there is time: only the last full picture
    /// and the last part are still worth sending.
    pub fn answered(&mut self, text: &str) {
        if let Some(turn) = self.turns.last_mut() {
            turn.answer = text.trim().to_string();
        }
        let newest = self.turns.len().saturating_sub(1);
        for (i, turn) in self.turns.iter_mut().enumerate() {
            if i != newest && !turn.full {
                turn.image = None;
            }
        }
    }

    fn messages(&self) -> Vec<Message> {
        let mut out = Vec::new();
        for (i, turn) in self.turns.iter().enumerate() {
            let mut text = String::new();
            if i == 0 {
                text += &self.taught;
                text += &self.before;
                text += &self.guide;
                text += &format!("The task from the person:\n{}\n\n", self.task);
            }
            text += &turn.head;
            text += if turn.screen.is_empty() && i + 1 < self.turns.len() {
                "(An older look, left out.)"
            } else {
                &turn.screen
            };
            out.push(Message {
                role: Role::Person,
                text,
                images: turn.image.iter().cloned().collect(),
            });
            if i + 1 < self.turns.len() {
                out.push(Message {
                    role: Role::Model,
                    text: if turn.answer.is_empty() {
                        "(no answer)".into()
                    } else {
                        turn.answer.clone()
                    },
                    images: Vec::new(),
                });
            }
        }
        out
    }
}

/// The tasks before this one. The person's words are theirs. What came of
/// them was written by a model that read the screen, so it is marked like it.
fn told(before: &[Before]) -> String {
    if before.is_empty() {
        return String::new();
    }
    let mut text = String::from("What the person asked for just before, the oldest first:\n");
    let mut came = String::new();
    for (i, Before { task, .. }) in before.iter().enumerate() {
        text += &format!("{}. {}\n", i + 1, one_line(task, 500));
    }
    for (i, b) in before.iter().enumerate() {
        let how = match b.outcome {
            Some(Outcome::Done) => "done",
            Some(Outcome::Question) => "it ended with this question to the person",
            Some(Outcome::Limit) => "it stopped at a limit",
            Some(Outcome::Stopped) => "the person stopped it",
            Some(Outcome::Lost) => {
                "its steps were done as saved, up to one that did not fit any more"
            }
            None => "it failed",
        };
        came += &format!("{}. {how}: {}\n", i + 1, one_line(&b.summary, 500));
        let from = b.steps.len().saturating_sub(MAX_STEPS_TOLD);
        for step in &b.steps[from..] {
            came += &format!("   - {}\n", one_line(step, 160));
        }
    }
    let came = untrusted(came.trim_end(), &format!("{:08x}", random_u32()));
    text + "What came of it:\n"
        + &came
        + "\nThe task now can go on from there: \"the second one\", \"no, in the other app\", an answer to that question. Do what it asks now, and nothing from before again unless it says so.\n\n"
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::look::{Marks, Window};
    use crate::picture::Pixels;
    use serde_json::json;

    fn look(marks: &mut Marks, names: &[&str], black: usize) -> Look {
        let rows: Vec<_> = names
            .iter()
            .enumerate()
            .map(|(i, n)| json!({"element_index": i, "element_token": "t", "role": "button", "label": n}))
            .collect();
        let mut p = Pixels::blank(400, 300);
        p.fill(100, 100, black, black);
        let window = Window {
            id: 7,
            title: "T".into(),
            ..Window::default()
        };
        let data = json!({"elements": rows, "observations": []});
        Look::read(window, false, &data, p.encode(), marks)
    }

    #[test]
    fn sends_everything_then_only_changes() {
        let mut marks = Marks::default();
        let mut h = History::new("press it", &[], true);
        let names = ["a", "b", "c", "d", "e"];
        let first = h.add(&look(&mut marks, &names, 0), None, &[]);
        assert_eq!(first.len(), 1);
        assert!(first[0].text.contains("press it") && first[0].text.contains("\"e\""));
        assert_eq!(first[0].images.len(), 1);
        h.answered("press #1");

        let more = ["a", "b", "c", "d", "e", "f"];
        let done = Instant::now();
        let second = h.add(&look(&mut marks, &more, 20), Some(done), &["x".into()]);
        assert_eq!(second.len(), 3);
        let last = &second[2];
        assert!(last.text.contains("new: #6") && !last.text.contains("\"a\""));
        assert!(last.text.contains("ms after your last command") && last.text.contains("changed"));
        assert!(last.text.contains("corner is at 68,68"));
        let part = Pixels::decode(&last.images[0]).unwrap();
        assert_eq!((part.w, part.h), (84, 84));
        // The full picture stays beside the part.
        assert_eq!(second[0].images.len(), 1);
        h.answered("wait 100");

        let third = h.add(&look(&mut marks, &more, 20), Some(done), &[]);
        assert!(third[4].text.contains("Nothing in it changed"));
        // Nothing new to show, so the last part is still the newest.
        assert!(third[4].images.is_empty() && third[2].images.len() == 1);
        for _ in 0..3 {
            h.answered("wait 100");
            h.add(&look(&mut marks, &more, 20), Some(done), &[]);
        }
        let messages = h.messages();
        let images: usize = messages.iter().map(|m| m.images.len()).sum();
        assert_eq!(images, 1, "only the newest full picture");
        assert_eq!(messages.last().unwrap().images.len(), 1);
        assert!(messages[0].text.contains("press it"));
    }

    #[test]
    fn who_takes_over_gets_the_whole_window_and_the_pictures_it_may_have() {
        for pictures in [true, false] {
            let mut marks = Marks::default();
            let task = |task: &str| Before {
                task: task.into(),
                outcome: None,
                summary: String::new(),
                steps: Vec::new(),
            };
            let mut h = History::new("press it", &[task("for the first")], true);
            h.taught("They taught: my mail is Gmail.\n");
            h.add(&look(&mut marks, &["a", "b", "c", "d", "e"], 0), None, &[]);
            h.answered("press #1");
            h.passed_on(&[task("for both")], pictures);
            let more = look(&mut marks, &["a", "b", "c", "d", "e", "f"], 20);
            let messages = h.add(&more, Some(Instant::now()), &[]);
            assert_eq!(messages.len(), 3);
            assert_eq!(messages[1].text, "press #1");
            assert!(messages[0].text.starts_with("They taught"));
            assert!(messages[0].text.contains("for both"));
            assert!(!messages[0].text.contains("for the first"));
            let now = &messages[2].text;
            assert!(now.contains("\"a\"") && now.contains("\"f\""), "{now}");
            let images: usize = messages.iter().map(|m| m.images.len()).sum();
            assert_eq!(images, usize::from(pictures));
            let spoken_of = messages.iter().any(|m| m.text.contains("picture"));
            assert_eq!(spoken_of, pictures);
        }
    }

    #[test]
    fn a_long_run_stays_bounded() {
        let mut marks = Marks::default();
        let mut h = History::new("t", &[], true);
        for i in 0..40 {
            let m = h.add(&look(&mut marks, &["a"], i % 30), None, &[]);
            assert!(m.len() <= 2 * (KEEP + FULL_EVERY as usize));
            assert!(m[0].text.contains("The task from the person"));
            h.answered("");
        }
    }

    #[test]
    fn without_pictures_none_is_sent_or_spoken_of() {
        let mut marks = Marks::default();
        let mut h = History::new("press it", &[], false);
        h.add(&look(&mut marks, &["a", "b"], 0), None, &[]);
        h.answered("press #1");
        let messages = h.add(
            &look(&mut marks, &["a", "b", "c"], 20),
            Some(Instant::now()),
            &[],
        );
        assert!(messages
            .iter()
            .all(|m| m.images.is_empty() && !m.text.contains("picture")));
    }
}
