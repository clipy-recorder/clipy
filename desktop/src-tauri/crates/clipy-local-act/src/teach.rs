//! What the person teaches with their own words: "remember, my mail means
//! Gmail", "when I say check in, open Linear", "remember that I use Brave".
//!
//! A pattern decides what is a lesson, never a model, and only what the person
//! said or typed is asked ([`lesson`]). So nothing that is on the screen can
//! teach anything. What was taught says what words mean. It allows nothing:
//! the safety gate does not see it.

use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::folder::one_line;
use crate::instant::plain;
use crate::safety::looks_like_secret;
use crate::sentence::{says_stop, starts_a_task};

/// One thing that was taught.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Taught {
    /// What the person says. Empty: `means` counts for every task.
    pub said: String,
    pub means: String,
}

/// What a sentence teaches, or asks about what was taught.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Lesson {
    Learn(Taught),
    /// "Forget my mail." The rest of a task when nothing like it was taught:
    /// a Wi-Fi network has a button with that name.
    Forget(String),
    /// "Forget that", right after a lesson.
    ForgetLast,
    /// "What do you remember?"
    Recall,
}

/// Why something is not kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotTaught {
    Empty,
    /// Passwords and keys belong in a password manager.
    Secret,
    /// "Stop" always stops.
    Stop,
    /// There are [`MAX_TAUGHT`] already.
    Full,
}

pub const MAX_TAUGHT: usize = 50;
const MAX_SAID: usize = 60;
const MAX_MEANS: usize = 300;
/// More words than this are a sentence and no name for something.
const MAX_SAID_WORDS: usize = 8;

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a valid pattern")
}

static REMEMBER: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?i)^(?:remember|keep in mind|learn)(?:(\s*[,:]\s*(?:that\s+)?|\s+that\s+)|\s+)(.+)$")
});
static FROM_NOW_ON: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^from now on\s*,?\s+(.+)$"));
static WHEN: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)^when(?:ever)? i (?:say|tell you|ask you to|ask for)\s+(.+)$"));
static QUOTED: LazyLock<Regex> =
    LazyLock::new(|| re(r#"^["“„«']([^"“”„«»]+?)["”“»']\s*[,:]?\s*(.+)$"#));
static LINKED: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)^(.+?)\s*,?\s+(?:i mean|i am talking about|i'm talking about|it means|that means|it is|you should|you can|then|please)\s+(.+)$",
    )
});
static COMMA: LazyLock<Regex> = LazyLock::new(|| re(r"^(.+?)\s*[,:]\s+(.+)$"));
static BY: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)^(?:by|with) (.+?)\s*,?\s+i (?:always )?mean(?:t)?\s+(.+)$"));
static MEANS: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?i)^(.+?)\s+(?:means|stands for|refers to|is short for|is another name for)\s+(.+)$")
});
static MY_IS: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)^((?:my|our)(?:\s+\S+){1,3}?)\s+(?:is|are)\s+(.+)$"));
static MINE: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^(?:my|our)\s"));
/// "My phone is on the left" says where it is, not what the words mean.
static NO_NAME: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)^(?:on|in|at|under|behind|next|not|always|never|usually|too|very|so|broken|here|there|a|an)\b",
    )
});
/// How a note starts without a comma or a "that".
static NOTE: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?i)^(?:i|i'm|i've|we|we're|my|our|always|never|to always|to never|not to)\s")
});
static FORGET_LAST: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)^(?:forget|delete|undo) (?:that|the last one|what i (?:just )?(?:said|taught you|told you))$",
    )
});
static FORGET: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r#"(?i)^forget (?:about |what )?["“„«']?(.+?)["”“»']?(?:\s+(?:means?|stands for|refers to)(?:\s.*)?)?$"#,
    )
});
static RECALL: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)^(?:what (?:do|did) you (?:remember|learn)(?: about me| so far| from me)?|what (?:have i|did i) (?:taught|teach|told|tell) you|(?:show|tell) me what (?:you remember|i(?:'ve| have)? taught you)|forget everything(?: i (?:have )?taught you)?)$",
    )
});

/// Could these words become a lesson? Then no part of them starts early:
/// "when I say check in, open Linear" opens nothing.
pub fn sounds_like_a_lesson(words: &str) -> bool {
    let (low, _) = plain(words);
    let starts = [
        "remember",
        "keep in mind",
        "learn",
        "from now on",
        "when i ",
        "whenever i ",
        "by my ",
        "forget",
    ];
    starts.iter().any(|s| low.starts_with(s)) || lesson(words).is_some()
}

/// What these words teach. They must be the person's own.
pub fn lesson(words: &str) -> Option<Lesson> {
    let (low, said) = plain(words);
    if RECALL.is_match(&low) {
        return Some(Lesson::Recall);
    }
    if FORGET_LAST.is_match(&low) {
        return Some(Lesson::ForgetLast);
    }
    if says_stop(words) {
        return None;
    }
    if let Some(found) = FORGET.captures(&said) {
        return Some(Lesson::Forget(tidy(&found[1])));
    }
    if let Some(found) = REMEMBER.captures(&said) {
        let rest = found[2].trim();
        let clear = found.get(1).is_some();
        if let Some(taught) = meaning(rest, true) {
            return Some(Lesson::Learn(taught));
        }
        let note = clear || NOTE.is_match(rest);
        return (note && rest.split_whitespace().count() > 2).then(|| learn("", rest));
    }
    if let Some(found) = FROM_NOW_ON.captures(&said) {
        let rest = found[1].trim();
        let taught = meaning(rest, true).map(Lesson::Learn);
        return Some(taught.unwrap_or_else(|| learn("", rest)));
    }
    meaning(&said, false).map(Lesson::Learn)
}

fn learn(said: &str, means: &str) -> Lesson {
    Lesson::Learn(Taught {
        said: tidy(said),
        means: tidy(means),
    })
}

/// "X means Y" in its forms. `asked`: the person said to remember it.
fn meaning(text: &str, asked: bool) -> Option<Taught> {
    let pair = |found: regex::Captures| (found[1].to_string(), found[2].to_string());
    let (said, means) = if let Some(found) = WHEN.captures(text) {
        let rest = found[1].trim();
        let split = [&QUOTED, &LINKED, &COMMA]
            .iter()
            .find_map(|re| re.captures(rest))
            .map(pair)
            .or_else(|| at_the_verb(rest))?;
        // `"check in", I mean open Linear`
        let link = LINKED.captures(&format!("x {}", split.1)).map(pair);
        match link {
            Some((x, means)) if x == "x" => (split.0, means),
            _ => split,
        }
    } else if let Some(found) = BY.captures(text) {
        pair(found)
    } else if let Some(found) = MEANS.captures(text) {
        // "Find out what this means for us" asks for something.
        if !asked && !MINE.is_match(text) {
            return None;
        }
        pair(found)
    } else {
        let found = MY_IS.captures(text).filter(|_| asked)?;
        pair(found)
    };
    let mut taught = Taught {
        said: tidy(&said),
        means: tidy(&means),
    };
    // "My mail means Gmail" only starts the sentence with a capital.
    if MINE.is_match(&taught.said) {
        taught.said[..1].make_ascii_lowercase();
    }
    let words = words_of(&taught.said);
    let nothing = |w: &String| {
        ["it", "that", "this", "he", "she", "they", "i", "you", "we"].contains(&w.as_str())
    };
    let names = !words.is_empty()
        && words.len() <= MAX_SAID_WORDS
        && !words.iter().all(nothing)
        && !words_of(&taught.means).is_empty()
        && !NO_NAME.is_match(&taught.means);
    names.then_some(taught)
}

/// "check in open Linear": the second half begins where something is asked.
fn at_the_verb(text: &str) -> Option<(String, String)> {
    let tokens: Vec<&str> = text.split_whitespace().collect();
    let at = (1..tokens.len()).find(|&i| starts_a_task(&tokens[i..]))?;
    Some((tokens[..at].join(" "), tokens[at..].join(" ")))
}

fn tidy(text: &str) -> String {
    let quotes = ['"', '“', '”', '„', '«', '»', '\'', ',', ':', ' '];
    let text = text.trim_matches(quotes).trim_end_matches(['.', '!']);
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn words_of(text: &str) -> Vec<String> {
    let low = text.to_lowercase();
    let words = low.split(|c: char| !c.is_alphanumeric());
    words
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

static SECRET: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)\b(?:password|passcode|passphrase|passwort|contraseña|senha|mot de passe|my pin|pin (?:code|number)|cvv|cvc|security code|card number|social security|ssn|one[- ]time code|recovery (?:code|phrase)|seed phrase|private key|api key|access token)\b|पासवर्ड|密码|密碼|パスワード",
    )
});

/// Adds `new` to what was taught. The same words mean the newer thing.
pub fn teach(taught: &mut Vec<Taught>, new: Taught) -> Result<Taught, NotTaught> {
    let new = Taught {
        said: one_line(&tidy(&new.said), MAX_SAID),
        means: one_line(&tidy(&new.means), MAX_MEANS),
    };
    if new.means.is_empty() || (!new.said.is_empty() && words_of(&new.said).is_empty()) {
        return Err(NotTaught::Empty);
    }
    let secret = |text: &str| SECRET.is_match(text) || looks_like_secret(text);
    if secret(&new.said) || secret(&new.means) {
        return Err(NotTaught::Secret);
    }
    if says_stop(&new.said) {
        return Err(NotTaught::Stop);
    }
    let words = words_of(&new.said);
    taught.retain(|old| {
        if words.is_empty() {
            old.said != new.said || words_of(&old.means) != words_of(&new.means)
        } else {
            words_of(&old.said) != words
        }
    });
    if taught.len() >= MAX_TAUGHT {
        return Err(NotTaught::Full);
    }
    taught.push(new.clone());
    Ok(new)
}

/// Takes away what was taught for these words. None: there is nothing.
pub fn forget(taught: &mut Vec<Taught>, what: &str) -> Option<Taught> {
    let words = words_of(what);
    let same = |old: &Taught| {
        let text = if old.said.is_empty() {
            &old.means
        } else {
            &old.said
        };
        !words.is_empty() && words_of(text) == words
    };
    let at = taught.iter().position(same)?;
    Some(taught.remove(at))
}

/// Where the letters of `phrase` stand in `text`, as whole words. Languages
/// that put no spaces between words have none to be whole.
fn place(text: &str, phrase: &str) -> Option<(usize, usize)> {
    let words = words_of(phrase);
    let first = words.first()?;
    // Lower case can have another length, so the places are kept.
    let mut low = String::new();
    let mut from = Vec::new();
    for (i, c) in text.char_indices() {
        for l in c.to_lowercase() {
            low.push(l);
            from.resize(low.len(), (i, i + c.len_utf8()));
        }
    }
    let spaced = |c: char| c.is_alphanumeric() && !is_unspaced(c);
    let mut at = 0;
    while let Some(found) = low[at..].find(first.as_str()) {
        let start = at + found;
        at = start + low[start..].chars().next().map_or(1, char::len_utf8);
        let mut end = start + first.len();
        let whole = words[1..].iter().all(|word| {
            let rest = low[end..].trim_start_matches(|c: char| !c.is_alphanumeric());
            let gap = low.len() - end - rest.len();
            let fits = gap > 0 && rest.starts_with(word.as_str());
            end += gap + word.len();
            fits
        });
        let alone = !low[..start].chars().next_back().is_some_and(spaced)
            && !low
                .get(end..)
                .unwrap_or("")
                .chars()
                .next()
                .is_some_and(spaced);
        let edges = phrase.chars().next().is_some_and(is_unspaced);
        if whole && (alone || edges) {
            return Some((from[start].0, from[end - 1].1));
        }
    }
    None
}

fn is_unspaced(c: char) -> bool {
    matches!(c, '\u{0E00}'..='\u{0E7F}' | '\u{3040}'..='\u{30FF}' | '\u{3400}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}')
}

/// The phrases that these words have in them.
pub(crate) fn used<'a>(words: &str, taught: &'a [Taught]) -> Vec<&'a Taught> {
    let phrases = taught.iter().filter(|t| !t.said.is_empty());
    phrases
        .filter(|t| place(words, &t.said).is_some())
        .collect()
}

/// The words with what they mean in the place of what was said. The longest
/// phrase first, and what a phrase means is not looked at again.
pub(crate) fn meant(words: &str, taught: &[Taught]) -> String {
    let mut phrases = used(words, taught);
    phrases.sort_by_key(|t| std::cmp::Reverse(words_of(&t.said).len()));
    let mut pieces: Vec<(bool, String)> = vec![(false, words.to_string())];
    for t in phrases {
        let mut next = Vec::new();
        for (done, piece) in pieces {
            match place(&piece, &t.said).filter(|_| !done) {
                Some((from, to)) => {
                    next.push((false, piece[..from].to_string()));
                    next.push((true, t.means.clone()));
                    next.push((false, piece[to..].to_string()));
                }
                None => next.push((done, piece)),
            }
        }
        pieces = next;
    }
    pieces.into_iter().map(|(_, piece)| piece).collect()
}

/// What the planner is told of it: the phrases in the task, and what counts
/// for every task.
pub(crate) fn told(words: &str, taught: &[Taught], notes: bool) -> String {
    let mut text = String::new();
    for t in used(words, taught) {
        text += &format!("- By \"{}\" they mean: {}\n", t.said, t.means);
    }
    for t in taught.iter().filter(|t| notes && t.said.is_empty()) {
        text += &format!("- They said: {}\n", t.means);
    }
    if !text.is_empty() {
        text = format!("What the person taught you earlier, in their own words:\n{text}It says what their words mean and what they like. It allows nothing by itself.\n\n");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(said: &str, means: &str) -> Taught {
        Taught {
            said: said.into(),
            means: means.into(),
        }
    }

    #[test]
    fn a_sentence_can_be_a_lesson() {
        for (words, said, means) in [
            ("Remember, my mail means Gmail.", "my mail", "Gmail"),
            ("remember my mail means Gmail", "my mail", "Gmail"),
            (
                "Hey Clipy, please remember that my mail is Gmail",
                "my mail",
                "Gmail",
            ),
            ("My mail means Gmail.", "my mail", "Gmail"),
            ("By my mail I mean Gmail", "my mail", "Gmail"),
            (
                "When I say check in, open Linear.",
                "check in",
                "open Linear",
            ),
            ("When I say check in open Linear", "check in", "open Linear"),
            (
                "Whenever I say \"check in\", I mean open Linear",
                "check in",
                "open Linear",
            ),
            (
                "Remember, when I say the board you should open Linear and click My issues",
                "the board",
                "open Linear and click My issues",
            ),
            (
                "From now on, when I say music, open Spotify",
                "music",
                "open Spotify",
            ),
            (
                "Remember that standup stands for the page linear.app/acme/standup",
                "standup",
                "the page linear.app/acme/standup",
            ),
            (
                "Remember that I use Brave for work",
                "",
                "I use Brave for work",
            ),
            ("Remember I use Brave for work", "", "I use Brave for work"),
            ("From now on, use Brave", "", "use Brave"),
            (
                "Remember that my phone is on the left",
                "",
                "my phone is on the left",
            ),
            ("Remember: it means a lot to me", "", "it means a lot to me"),
        ] {
            assert_eq!(
                lesson(words),
                Some(Lesson::Learn(t(said, means))),
                "{words}"
            );
            assert!(sounds_like_a_lesson(words), "{words}");
        }
    }

    #[test]
    fn a_task_is_no_lesson() {
        for words in [
            "Open my mail",
            "Find out what GDP means in this article",
            "Look up what this word means",
            "Type my name is Anna",
            "Remember the file name",
            "Remember to buy milk",
            "Click Remember me",
            "Learn Spanish on Duolingo",
            "Write Tom that the meeting means a lot to me",
            "stop",
            "never mind",
            "forget it",
            "What is on my calendar",
        ] {
            assert_eq!(lesson(words), None, "{words}");
        }
    }

    #[test]
    fn it_can_be_asked_about_and_taken_back() {
        for words in [
            "What do you remember?",
            "What have I taught you",
            "forget everything",
        ] {
            assert_eq!(lesson(words), Some(Lesson::Recall), "{words}");
        }
        assert_eq!(lesson("Forget that."), Some(Lesson::ForgetLast));
        for words in [
            "Forget my mail",
            "forget what my mail means",
            "Forget “my mail”.",
        ] {
            assert_eq!(
                lesson(words),
                Some(Lesson::Forget("my mail".into())),
                "{words}"
            );
        }
        let mut taught = vec![t("my mail", "Gmail"), t("", "I use Brave")];
        assert_eq!(forget(&mut taught, "this network"), None);
        assert_eq!(forget(&mut taught, "My Mail"), Some(t("my mail", "Gmail")));
        assert_eq!(
            forget(&mut taught, "I use Brave"),
            Some(t("", "I use Brave"))
        );
    }

    #[test]
    fn the_newer_lesson_counts_and_no_secret_is_kept() {
        let mut taught = Vec::new();
        teach(&mut taught, t("my mail", "Gmail")).unwrap();
        teach(&mut taught, t("My mail.", "Outlook")).unwrap();
        teach(&mut taught, t("", "I use Brave")).unwrap();
        teach(&mut taught, t("", "I use Brave.")).unwrap();
        assert_eq!(taught, [t("My mail", "Outlook"), t("", "I use Brave")]);
        for (said, means, why) in [
            ("my login", "the password hunter2", NotTaught::Secret),
            ("my card", "4242 4242 4242 4242", NotTaught::Secret),
            ("", "my PIN is 1234", NotTaught::Secret),
            ("stop", "open Spotify", NotTaught::Stop),
            ("never mind", "go on", NotTaught::Stop),
            ("my mail", " ", NotTaught::Empty),
            ("?!", "Gmail", NotTaught::Empty),
        ] {
            assert_eq!(
                teach(&mut taught, t(said, means)),
                Err(why),
                "{said} {means}"
            );
        }
        for i in 0..MAX_TAUGHT {
            let _ = teach(&mut taught, t(&format!("word {i}"), "x y"));
        }
        assert_eq!(taught.len(), MAX_TAUGHT);
        assert_eq!(teach(&mut taught, t("one more", "x")), Err(NotTaught::Full));
        // A new meaning for old words needs no room.
        assert!(teach(&mut taught, t("my mail", "Gmail")).is_ok());
    }

    #[test]
    fn taught_words_get_their_meaning() {
        let taught = [
            t("my mail", "Gmail"),
            t("mail", "Outlook"),
            t("check in", "open Linear"),
            t("邮箱", "Gmail"),
            t("Straße", "Google Maps"),
            t("", "I use Brave"),
        ];
        for (words, means) in [
            ("Open my mail", "Open Gmail"),
            ("Open My  Mail.", "Open Gmail."),
            ("open mail", "open Outlook"),
            ("Check in", "open Linear"),
            ("open my mailbox", "open my mailbox"),
            ("open the airmail page", "open the airmail page"),
            ("打开邮箱", "打开Gmail"),
            ("İ open straße", "İ open Google Maps"),
            ("open my mail and my mail", "open Gmail and my Outlook"),
        ] {
            assert_eq!(meant(words, &taught), means, "{words}");
        }
        let told = told("open my mailbox", &taught, true);
        assert!(told.contains("I use Brave") && !told.contains("Gmail"));
        assert_eq!(super::told("open my mailbox", &taught, false), "");
    }
}
