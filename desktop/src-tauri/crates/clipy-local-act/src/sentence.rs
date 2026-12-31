//! What of a spoken task can start while the rest of it is still being said:
//! "open Spotify, go to my gym playlist" is two parts, and the first needs no
//! waiting.
//!
//! Only a part that is whole and clear starts early. One that writes
//! something, does something that cannot be taken back, or could still change
//! with the next word waits for the end, and so does all that follows it. The
//! run has a gate of its own behind this one (`Run::act`).
//!
//! `known`, `unfinished` and the idea to plan only what is new are derived
//! from jevdrive (MIT, Copyright (c) 2026 Samarth Saxena),
//! <https://github.com/awesamarth/jevdrive> at commit
//! 5280813c836b595ddde4550ba23e6fa755d7107d, `src/voice/planner.ts`. See
//! NOTICE.

use crate::instant::plain;
use crate::safety;

/// What to do with the words so far.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Heard {
    /// Nothing new that is clear yet.
    Nothing,
    /// These parts can start, one after the other.
    Go(Vec<String>),
    /// "No, in Brave": it changes what was said before.
    Instead(String),
    /// "Never mind."
    Stop,
}

/// One take's words, which come again and again, each time with more of them.
#[derive(Clone, Debug, Default)]
pub struct Sentence {
    /// The words that were handed out.
    known: Vec<String>,
}

/// A part starts with one of these.
const STARTS: &[&str] = &[
    "open", "launch", "start", "go", "switch", "show", "take", "bring", "pull", "visit", "click",
    "press", "tap", "hit", "select", "choose", "pick", "scroll", "zoom", "play", "turn", "raise",
    "lower", "set", "mute", "unmute", "reload", "refresh", "make", "find", "expand", "collapse",
    "sort", "filter", "move", "drag", "maximize", "minimize",
];
/// These start a part too, one that waits for the end: its words can go on,
/// or it is nothing to do by halves.
const WAITS: &[&str] = &[
    "type",
    "write",
    "enter",
    "fill",
    "search",
    "look",
    "google",
    "say",
    "tell",
    "ask",
    "send",
    "reply",
    "answer",
    "message",
    "email",
    "mail",
    "text",
    "call",
    "add",
    "put",
    "note",
    "draft",
    "create",
    "new",
    "copy",
    "paste",
    "cut",
    "save",
    "rename",
    "name",
    "delete",
    "remove",
    "clear",
    "close",
    "quit",
    "exit",
    "book",
    "buy",
    "order",
    "pay",
    "post",
    "share",
    "publish",
    "submit",
    "sign",
    "log",
    "install",
    "download",
    "upload",
    "remind",
    "schedule",
    "invite",
    "translate",
    "summarize",
    "summarise",
    "read",
    "check",
    "change",
    "replace",
    "undo",
    "redo",
    "stop",
];
/// What follows these can be the words to write: "set the name to Alice".
/// They are clear only for the sound and the screen.
const SETS: &[&str] = &["set", "make"];
/// Anywhere in a part, what follows can be the words to write. Others of
/// `WAITS` are names too: "open Mail", "go to search".
const WRITES: &[&str] = &[
    "type", "write", "enter", "fill", "reply", "tell", "say", "send", "delete", "remove",
];
/// With one of these in it, what follows can still turn it around.
const TURNS: &[&str] = &[
    "if",
    "unless",
    "when",
    "while",
    "until",
    "till",
    "before",
    "after",
    "once",
    "except",
    "but",
    "not",
    "dont",
    "never",
    "without",
    "instead",
    "or",
    "either",
    "otherwise",
    "maybe",
    "called",
    "named",
    "titled",
    "saying",
    "says",
];
/// A part that ends like this goes on.
const DANGLING: &[&str] = &[
    "the", "a", "an", "to", "of", "on", "in", "at", "for", "with", "from", "by", "into", "onto",
    "and", "then", "also", "my", "your", "our", "his", "her", "their", "is", "are", "as", "about",
    "um", "uh", "like", "so", "please", "up",
];
const JOINS: &[&str] = &["and", "then", "also", "next", "now", "afterwards"];
/// "No, in Brave", "actually, the other one".
const TAKES_BACK: &[&str] = &[
    "no", "nope", "nah", "actually", "wait", "sorry", "oops", "rather", "instead", "not",
];
const TAKES_BACK_LONG: &[&str] = &[
    "i mean",
    "i meant",
    "make that",
    "scratch that",
    "on second thought",
    "hold on",
];
const STOPS: &[&str] = &[
    "stop",
    "stop it",
    "stop that",
    "stop now",
    "stop there",
    "stop stop",
    "cancel",
    "cancel it",
    "cancel that",
    "never mind",
    "nevermind",
    "forget it",
    "leave it",
    "abort",
    "ruko",
    "rukiye",
    "ruk jao",
    "ruk jaiye",
    "rehne do",
    "chhodo",
    "chodo",
    "stop karo",
    "cancel karo",
    "रुको",
    "रुकिए",
    "रुकिये",
    "रुक जाओ",
    "रुक जाइए",
    "रहने दो",
    "छोड़ो",
    "स्टॉप",
    "स्टॉप करो",
    "कैंसिल करो",
];
/// A stop only when nothing else was said: "tab, band karo" closes one.
const STOPS_ALONE: &[&str] = &[
    "bas",
    "bas karo",
    "band karo",
    "mat karo",
    "बस",
    "बस करो",
    "बंद करो",
    "मत करो",
];
/// Said in front of a stop or a part, and nothing by themselves.
const FILLERS: &[&str] = &[
    "no", "ok", "okay", "oh", "hey", "clipy", "please", "wait", "just", "actually", "um", "uh",
    "well", "so", "now", "and", "then", "but",
];

/// Letters and digits only, in lower case.
fn word(token: &str) -> String {
    let letters = token.chars().filter(|c| c.is_alphanumeric());
    letters.flat_map(char::to_lowercase).collect()
}

fn joined(tokens: &[&str]) -> String {
    let words = tokens.iter().map(|t| word(t)).filter(|w| !w.is_empty());
    words.collect::<Vec<_>>().join(" ")
}

fn ends_a_part(token: &str) -> bool {
    token.ends_with([',', '.', ';', '!', '?', '\u{2026}', ':', '\u{964}'])
}

/// Is this one of the list, however Hindi writes it? `word` leaves out some of
/// its marks.
fn one_of(list: &[&str], said: &str) -> bool {
    list.contains(&said)
        || (!said.is_ascii()
            && list
                .iter()
                .any(|l| !l.is_ascii() && joined(&l.split(' ').collect::<Vec<_>>()) == said))
}

/// Is all of it a wish to stop?
fn is_stop(tokens: &[&str]) -> bool {
    let mut words: Vec<String> = tokens.iter().map(|t| word(t)).collect();
    words.retain(|w| !w.is_empty());
    let said = |words: &[String]| one_of(STOPS, &words.join(" "));
    let skip = words.iter().take_while(|w| FILLERS.contains(&w.as_str()));
    let skip = skip.count();
    let please = usize::from(words.last().is_some_and(|w| w == "please"));
    said(&words) || (skip + please < words.len() && said(&words[skip..words.len() - please]))
}

/// Do these words change what was said before them?
fn takes_back(tokens: &[&str]) -> bool {
    let said = joined(&tokens[..tokens.len().min(4)]);
    let first = said.split(' ').next().unwrap_or("");
    TAKES_BACK.contains(&first)
        || TAKES_BACK_LONG
            .iter()
            .any(|l| said == *l || said.starts_with(&format!("{l} ")))
}

/// Are these words about what was asked before them, like "no, in Brave"?
pub(crate) fn leans_back(words: &str) -> bool {
    takes_back(&words.split_whitespace().collect::<Vec<_>>())
}

/// Are these words, said to a run that is at work, only a wish to stop it?
pub fn says_stop(words: &str) -> bool {
    let tokens: Vec<&str> = words.split_whitespace().collect();
    is_stop(&tokens) || one_of(STOPS_ALONE, &joined(&tokens))
}

/// Sounds of thinking, as the models write them down.
const HUMS: &[&str] = &[
    "um",
    "umm",
    "uh",
    "uhh",
    "uhm",
    "erm",
    "er",
    "hm",
    "hmm",
    "hmmm",
    "mm",
    "mmm",
    "mhm",
    "mmhmm",
    "ah",
    "oh",
    "huh",
    "so",
    "well",
    "हम्म",
    "अम्म",
];
/// Said to nobody, or to nothing any more.
const MATTERS_NOT: &[&str] = &["never mind", "nevermind", "forget it", "leave it"];
/// An answer, where something was asked. After a task that is done, a word to
/// oneself.
const NODS: &[&str] = &[
    "ok",
    "okay",
    "yeah",
    "yep",
    "yes",
    "right",
    "alright",
    "all right",
    "cool",
    "nice",
    "great",
    "good",
    "perfect",
    "wow",
    "thanks",
    "thank you",
    "thank you so much",
    "thanks a lot",
    "haan",
    "theek hai",
    "thik hai",
    "accha",
    "achha",
    "shukriya",
    "dhanyavaad",
    "हाँ",
    "हां",
    "ठीक है",
    "अच्छा",
    "शुक्रिया",
    "धन्यवाद",
    "थैंक यू",
];

/// Do these words ask for nothing at all? A cough written down as "Um." is no
/// task. `after_done`: they follow a task that is done, so "okay, thanks" is no
/// answer.
pub fn says_nothing(words: &str, after_done: bool) -> bool {
    let tokens: Vec<String> = words.split_whitespace().map(word).collect();
    let said: Vec<&str> = tokens
        .iter()
        .map(String::as_str)
        .filter(|w| !w.is_empty())
        .collect();
    let mut rest = &said[..];
    while !rest.is_empty() {
        // The longest first: "thank you so much".
        let known = (1..=rest.len().min(4)).rev().find(|&n| {
            let part = rest[..n].join(" ");
            let part = part.as_str();
            one_of(HUMS, part) || one_of(MATTERS_NOT, part) || (after_done && one_of(NODS, part))
        });
        let Some(n) = known else { return false };
        rest = &rest[n..];
    }
    // "+" alone is no sound: whoever wrote it meant something.
    !said.is_empty()
}

/// How the words so far end, at the first short pause after them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    /// They are a whole command that nothing is ever said after: "scroll
    /// down".
    Whole,
    /// "Open the", "search for": the rest is still to come.
    Open,
    /// Nobody can tell.
    Unsure,
}

/// These need to be followed by something.
const LEADS_ON: &[&str] = &[
    "the",
    "a",
    "an",
    "to",
    "of",
    "for",
    "with",
    "from",
    "by",
    "into",
    "onto",
    "and",
    "then",
    "or",
    "but",
    "my",
    "your",
    "our",
    "his",
    "their",
    "is",
    "as",
    "about",
    "because",
    "called",
    "named",
    "saying",
    "um",
    "umm",
    "uh",
    "uhh",
    "uhm",
    "erm",
    "hmm",
    // In Hindi what is done comes last, so after these it is still to come.
    "aur",
    "ko",
    "ki",
    "mein",
    "phir",
    "और",
    "को",
    "का",
    "की",
    "के",
    "में",
    "पर",
    "से",
    "फिर",
];
/// And these, when they are all that was said.
const ALONE: &[&str] = &[
    "open",
    "launch",
    "start",
    "show",
    "click",
    "press",
    "tap",
    "select",
    "choose",
    "find",
    "search",
    "type",
    "write",
    "enter",
    "fill",
    "send",
    "email",
    "message",
    "tell",
    "ask",
    "reply",
    "create",
    "make",
    "add",
    "put",
    "play",
    "set",
    "turn",
    "move",
    "delete",
    "rename",
    "remind",
    "book",
    "translate",
    "summarize",
    "go",
    "can",
    "could",
    "please",
    "i",
    "clipy",
    "hey",
];

pub fn ending(words: &str) -> Ending {
    if crate::instant::is_whole(words) {
        return Ending::Whole;
    }
    let tokens: Vec<String> = words.split_whitespace().map(word).collect();
    let said: Vec<&str> = tokens
        .iter()
        .map(String::as_str)
        .filter(|w| !w.is_empty())
        .collect();
    match said.as_slice() {
        [] => Ending::Unsure,
        [only] if ALONE.contains(only) => Ending::Open,
        [.., last] if one_of(LEADS_ON, last) => Ending::Open,
        _ => Ending::Unsure,
    }
}

/// Do they ask for something more, after what is under way? "And then open
/// Notes". Anything else can be about what is being done right now.
pub fn says_more(words: &str) -> bool {
    let tokens: Vec<&str> = words.split_whitespace().collect();
    let joins = skip_joins(&tokens);
    let now = tokens[..joins].iter().any(|t| word(t) == "now");
    joins > 0 && !now && !tokens[joins..].is_empty() && starts_a_part(&tokens[joins..])
}

/// Joining words in front of a part.
fn skip_joins(tokens: &[&str]) -> usize {
    let joins = tokens.iter().take_while(|t| {
        let w = word(t);
        w.is_empty() || JOINS.contains(&w.as_str())
    });
    joins.count()
}

/// The word that a part starts with, after "please" and the like.
fn verb(tokens: &[&str]) -> String {
    let (low, _) = plain(&tokens.join(" "));
    word(low.split(' ').next().unwrap_or(""))
}

/// Do these words ask for something?
pub(crate) fn starts_a_task(tokens: &[&str]) -> bool {
    starts_a_part(tokens)
}

fn starts_a_part(tokens: &[&str]) -> bool {
    let verb = verb(tokens);
    STARTS.contains(&verb.as_str()) || WAITS.contains(&verb.as_str())
}

/// Where the parts begin and end. A new one begins after a comma, a full stop
/// or an "and", and only with a word that asks for something: "Notes and
/// Reminders" is one thing.
fn parts(tokens: &[&str]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = skip_joins(tokens);
    for i in start + 1..tokens.len() {
        // "Click Next, go back": only after a pause does "next" join two.
        let over = ends_a_part(tokens[i - 1]);
        let joins = match over || ["and", "then"].contains(&word(tokens[i]).as_str()) {
            true => skip_joins(&tokens[i..]),
            false => 0,
        };
        let apart = over || joins > 0;
        // From its first joining word on.
        let begins = i + joins;
        if i > start && apart && begins < tokens.len() && starts_a_part(&tokens[begins..]) {
            out.push((start, i));
            start = begins;
        }
    }
    if start < tokens.len() {
        out.push((start, tokens.len()));
    }
    out.retain(|(from, to)| from < to);
    out
}

/// Can this part start before the end is known?
fn is_clear(part: &[&str]) -> bool {
    let words: Vec<String> = part.iter().map(|t| word(t)).collect();
    let has = |list: &[&str]| words.iter().any(|w| list.contains(&w.as_str()));
    let verb = verb(part);
    let sets = SETS.contains(&verb.as_str());
    words.len() >= 2
        && STARTS.contains(&verb.as_str())
        && (!sets || crate::system::command(&part.join(" "), None).is_some())
        && !has(WRITES)
        && !has(TURNS)
        && !unfinished(part)
        && !safety::acts(&part.join(" "))
}

fn unfinished(part: &[&str]) -> bool {
    let Some(last) = part.last() else { return true };
    let trails =
        last.ends_with([',', '-', '\u{2013}', '\u{2014}', '\u{2026}', ':']) || last.ends_with("..");
    trails || DANGLING.contains(&word(last).as_str())
}

/// How many of `now`'s words are the words that are known. The model that
/// hears them can write earlier ones another way once it heard more, so they
/// are not counted: the cut is where the new text is closest to the known
/// one, and on a tie the later place, so that nothing is done twice.
fn known(before: &[String], now: &[String]) -> usize {
    const TAIL: usize = 60;
    let skip = before.len().min(now.len()).saturating_sub(TAIL);
    let (a, b) = (&before[skip..], &now[skip..]);
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, old) in a.iter().enumerate() {
        let mut next = vec![i + 1];
        for (j, new) in b.iter().enumerate() {
            let swap = row[j] + usize::from(old != new);
            next.push(swap.min(row[j + 1] + 1).min(next[j] + 1));
        }
        row = next;
    }
    let mut cut = 0;
    for (j, far) in row.iter().enumerate() {
        if *far <= row[cut] {
            cut = j;
        }
    }
    skip + cut
}

impl Sentence {
    /// Did any of it start?
    pub fn began(&self) -> bool {
        !self.known.is_empty()
    }

    /// Did all of these words start?
    pub fn is_all(&self, words: &str) -> bool {
        let tokens: Vec<&str> = words.split_whitespace().collect();
        self.began() && joined(self.rest(&tokens)).is_empty()
    }

    fn rest<'a>(&self, tokens: &'a [&'a str]) -> &'a [&'a str] {
        if self.known.is_empty() {
            return tokens;
        }
        let words: Vec<String> = tokens.iter().map(|t| word(t)).collect();
        &tokens[known(&self.known, &words)..]
    }

    /// Everything up to the end of `rest`'s first `upto` tokens is known now.
    fn hand_out(&mut self, tokens: &[&str], rest: &[&str], upto: usize) {
        let to = tokens.len() - rest.len() + upto;
        self.known = tokens[..to].iter().map(|t| word(t)).collect();
    }

    /// All the words so far, at a short pause. `settled`: the pause is as
    /// long as the one that ends a task, so the last part may be whole.
    pub fn so_far(&mut self, words: &str, settled: bool) -> Heard {
        let tokens: Vec<&str> = words.split_whitespace().collect();
        let rest = self.rest(&tokens);
        if rest.is_empty() {
            return Heard::Nothing;
        }
        if self.began() {
            if is_stop(rest) {
                return Heard::Stop;
            }
            if takes_back(rest) {
                // "No, in ..." is not known before its last word.
                if rest.len() < 2 || unfinished(rest) {
                    return Heard::Nothing;
                }
                let said = rest.join(" ");
                self.hand_out(&tokens, rest, rest.len());
                return Heard::Instead(said);
            }
        }
        // "Go back. No, click Help": taken back before it began, so it does
        // not begin.
        let after = |i: &usize| ends_a_part(rest[i - 1]);
        if let Some(i) = (1..rest.len())
            .filter(after)
            .find(|&i| takes_back(&rest[i..]) || is_stop(&rest[i..]))
        {
            if !self.began() || unfinished(rest) {
                return Heard::Nothing;
            }
            if is_stop(&rest[i..]) {
                return Heard::Stop;
            }
            let said = rest.join(" ");
            self.hand_out(&tokens, rest, rest.len());
            return Heard::Instead(said);
        }
        let parts = parts(rest);
        let mut go = Vec::new();
        let mut upto = 0;
        for (i, &(from, to)) in parts.iter().enumerate() {
            let last = i + 1 == parts.len();
            // A comma ends the parts before the last. The last may go on.
            let part = &rest[from..to];
            let trimmed: Vec<&str> = if last {
                part.to_vec()
            } else {
                part.iter().map(|t| t.trim_end_matches(',')).collect()
            };
            if (last && !settled) || !is_clear(&trimmed) {
                break;
            }
            go.push(tidy(part));
            upto = to;
        }
        if go.is_empty() {
            return Heard::Nothing;
        }
        self.hand_out(&tokens, rest, upto);
        Heard::Go(go)
    }

    /// All the words, once there are no more. What did not start yet comes
    /// as one part, or as `Instead` when it is about the parts that did.
    pub fn whole(&mut self, words: &str) -> Heard {
        let tokens: Vec<&str> = words.split_whitespace().collect();
        let rest = self.rest(&tokens);
        let said = &rest[skip_joins(rest)..];
        // "Open the invoice, no, never mind."
        let end = tokens.iter().rposition(|t| !word(t).is_empty());
        let end = end.map_or(0, |end| end + 1);
        let begins = tokens[..end.saturating_sub(1)]
            .iter()
            .enumerate()
            .filter(|(_, t)| ends_a_part(t))
            .map(|(i, _)| i + 1);
        if begins.into_iter().any(|i| is_stop(&tokens[i..end])) {
            return Heard::Stop;
        }
        if joined(said).is_empty() {
            return Heard::Nothing;
        }
        if self.began() && is_stop(said) {
            return Heard::Stop;
        }
        // Words that are no task of their own belong to what began: "the one
        // from May". So does what takes a word of its own back.
        let after = |i: usize| i > 0 && ends_a_part(said[i - 1]);
        let turns = (0..said.len()).any(|i| (i == 0 || after(i)) && takes_back(&said[i..]));
        let more = self.began() && (turns || !starts_a_part(said));
        let said = said.join(" ");
        self.hand_out(&tokens, rest, rest.len());
        if more {
            return Heard::Instead(said);
        }
        Heard::Go(vec![said])
    }
}

/// Without the comma or full stop that only set it apart from the next.
fn tidy(part: &[&str]) -> String {
    let text = part.join(" ");
    text.trim_end_matches([',', '.', ';', ' ']).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn go(parts: &[&str]) -> Heard {
        Heard::Go(parts.iter().map(|p| p.to_string()).collect())
    }

    #[test]
    fn hindi_stops_nods_and_goes_on() {
        for stop in [
            "Ruko!",
            "रुको।",
            "रुक जाओ",
            "छोडो",
            "Clipy, ruk jao",
            "band karo",
            "बस",
        ] {
            assert!(says_stop(stop), "{stop}");
        }
        for not in [
            "tab band karo",
            "awaz band karo",
            "scroll mat karo",
            "बस स्टैंड खोजो",
        ] {
            assert!(!says_stop(not), "{not}");
        }
        assert!(says_nothing("ठीक है, शुक्रिया।", true));
        assert!(says_nothing("theek hai", true) && !says_nothing("theek hai", false));
        assert_eq!(ending("neeche scroll karo"), Ending::Whole);
        assert_eq!(ending("आवाज़ कम करो"), Ending::Whole);
        assert_eq!(ending("YouTube kholo"), Ending::Unsure);
        for open in [
            "YouTube kholo aur",
            "awaz kam karo aur",
            "राहुल को",
            "Rahul ko",
            "गूगल पर",
        ] {
            assert_eq!(ending(open), Ending::Open, "{open}");
        }
        let mut s = Sentence::default();
        assert_eq!(s.so_far("YouTube kholo, neeche scroll karo", true), {
            go(&["YouTube kholo", "neeche scroll karo"])
        });
        assert_eq!(
            s.so_far("YouTube kholo, neeche scroll karo, ruko", true),
            Heard::Stop
        );
    }

    #[test]
    fn a_part_starts_once_the_next_one_begins() {
        let mut s = Sentence::default();
        assert_eq!(s.so_far("Open Spotify,", false), Heard::Nothing);
        let two = "Open Spotify, go to my gym playlist.";
        assert_eq!(s.so_far(two, false), go(&["Open Spotify"]));
        // The same words again are nothing new.
        assert_eq!(s.so_far(two, false), Heard::Nothing);
        assert_eq!(s.so_far(two, true), go(&["go to my gym playlist"]));
        assert_eq!(s.so_far(two, true), Heard::Nothing);
        let three = "Open Spotify, go to my gym playlist and play the first song.";
        assert_eq!(s.whole(three), go(&["play the first song."]));
        assert_eq!(s.whole(three), Heard::Nothing);
    }

    #[test]
    fn a_sound_or_a_nod_is_no_task() {
        for hum in [
            "Um.",
            "Uh, um...",
            "Mm-hmm.",
            "Hmm",
            "Never mind.",
            "Oh, forget it.",
        ] {
            assert!(says_nothing(hum, false), "{hum}");
        }
        for nod in [
            "Okay.",
            "Thank you.",
            "Okay, thank you so much!",
            "Yeah, um, nice.",
        ] {
            assert!(says_nothing(nod, true), "{nod}");
            assert!(!says_nothing(nod, false), "{nod}");
        }
        for task in [
            "",
            "+",
            "Open Notes",
            "Okay, open Notes",
            "Um, scroll down",
            "stop",
            "Cancel",
            "Press OK",
            "Thank Priya",
            "Right click",
            "\u{916}\u{94b}\u{932}\u{94b}",
        ] {
            assert!(!says_nothing(task, true), "{task}");
        }
    }

    #[test]
    fn whole_commands_and_open_ones() {
        for whole in [
            "Scroll down.",
            "please scroll down a bit",
            "Scroll to the top",
            "Press Enter.",
            "Go back.",
            "New tab.",
            "Next tab",
            "Zoom in.",
            "Undo that.",
            "Reload the page.",
            "Turn up the volume.",
            "Volume to 40 percent.",
            "Again.",
        ] {
            assert_eq!(ending(whole), Ending::Whole, "{whole}");
        }
        for open in [
            "Open",
            "Open the",
            "Search for",
            "Search for, um,",
            "Send a message to",
            "Click",
            "Write a mail to Priya and",
        ] {
            assert_eq!(ending(open), Ending::Open, "{open}");
        }
        for unsure in [
            "",
            "Scroll",
            "Copy",
            "Copy that",
            "Paste it",
            "Save this",
            "Close the tab",
            "More",
            "Scroll down,",
            "Open Safari",
            "Go to YouTube",
            "Click Send",
            "Search for cats",
            "Scroll down and click Send",
            "Message her",
        ] {
            assert_eq!(ending(unsure), Ending::Unsure, "{unsure}");
        }
    }

    #[test]
    fn several_parts_can_start_at_one_pause() {
        let mut s = Sentence::default();
        let said = "Open Brave and then go to YouTube, then scroll down a bit.";
        assert_eq!(
            s.so_far(said, true),
            go(&["Open Brave", "go to YouTube", "scroll down a bit"])
        );
        assert!(s.began());
    }

    #[test]
    fn what_is_said_in_one_go_starts_only_up_to_what_must_wait() {
        for (said, starts) in [
            // It writes, so all of the rest can be its words.
            (
                "Open Notes and write milk, open the door and close it",
                Some("Open Notes"),
            ),
            (
                "Open Mail, reply to Ada, go to the calendar",
                Some("Open Mail"),
            ),
            ("Open the shop and buy the first one", Some("Open the shop")),
            // "Next" is a button here, and between two parts it is not.
            ("Click Next, go to the", Some("Click Next")),
            ("Open Notes. Next, go to the", Some("Open Notes")),
            // "Alice" can go on with "Smith". A number is all of it.
            ("Set the name to Alice, open Notes", None),
            ("Make the title Clipy, open Notes", None),
            (
                "Set the volume to 40, go to the",
                Some("Set the volume to 40"),
            ),
            // It cannot be taken back, or could be turned around.
            ("Delete the first file, open Notes", None),
            ("Press delete, open Notes", None),
            ("Click place order and open Mail", None),
            ("Open Notes if it is closed, open Mail", None),
            ("Don't open Notes, open Mail", None),
            ("Send it to Bo, open Mail", None),
            // One thing with an "and" in it.
            ("Open Notes and Reminders", Some("Open Notes and Reminders")),
            // Not over yet.
            ("Go to the", None),
            ("Go to settings and", None),
            ("Click on", None),
            ("Open", None),
            ("Open Spotify,", None),
            ("Open Spotify\u{2026}", None),
            // Taken back before it began.
            ("Open Notes. No, open Mail.", None),
            ("Go back, never mind.", None),
            // Nothing that it knows to be a task.
            ("What does this say, open Notes", None),
            ("Escribe hola, abre las notas", None),
            ("Search for cats, then open the first one", None),
            ("", None),
        ] {
            let heard = Sentence::default().so_far(said, true);
            let want = starts.map_or(Heard::Nothing, |s| go(&[s]));
            assert_eq!(heard, want, "{said}");
        }
    }

    #[test]
    fn the_end_of_the_sentence_hands_out_all_that_is_left() {
        let mut s = Sentence::default();
        s.so_far("Open Notes and write milk", true);
        let said = "Open Notes and write milk, open the door and close it.";
        assert_eq!(
            s.whole(said),
            go(&["write milk, open the door and close it."])
        );
        // Nothing started: the task is as it was said.
        let said = "Search for cats, then open the first one.";
        assert_eq!(Sentence::default().whole(said), go(&[said]));
        assert_eq!(Sentence::default().whole(" , "), Heard::Nothing);
    }

    #[test]
    fn what_is_left_can_be_about_what_began() {
        for (left, wanted) in [
            ("and press the first one", Some(false)),
            ("the one from May", Some(true)),
            ("and delete the old one, no, wait, keep it", Some(true)),
            ("and then", None),
        ] {
            let mut s = Sentence::default();
            assert_eq!(s.so_far("Open the report", true), go(&["Open the report"]));
            let heard = s.whole(&format!("Open the report {left}."));
            let about = match heard {
                Heard::Instead(_) => Some(true),
                Heard::Go(_) => Some(false),
                _ => None,
            };
            assert_eq!(about, wanted, "{left}");
        }
        // Nothing began, so it is all one task.
        let said = "The one from May, no, from June";
        assert_eq!(Sentence::default().whole(said), go(&[said]));
    }

    #[test]
    fn what_is_taken_back_before_it_began_does_not_begin() {
        let mut s = Sentence::default();
        s.so_far("Open Safari", true);
        let said = "Open Safari. Go back. No, click Help.";
        assert_eq!(s.so_far("Open Safari. Go back. No,", true), Heard::Nothing);
        assert_eq!(
            s.so_far(said, false),
            Heard::Instead("Go back. No, click Help.".into())
        );
        assert_eq!(
            s.so_far(&format!("{said} Go back, stop."), false),
            Heard::Stop
        );
    }

    #[test]
    fn words_to_a_run_that_is_at_work() {
        for stop in [
            "Stop.",
            "no, stop it",
            "Okay, never mind",
            "please cancel that",
        ] {
            assert!(says_stop(stop), "{stop}");
        }
        for not in ["Stop the music", "cancel the order", "no, in Brave", ""] {
            assert!(!says_stop(not), "{not}");
        }
        for more in [
            "And then open Notes.",
            "then, click Next",
            "also write milk",
        ] {
            assert!(says_more(more), "{more}");
        }
        for now in [
            "open Notes",
            "and in Brave",
            "now open Notes",
            "make it red",
            "and",
            "",
        ] {
            assert!(!says_more(now), "{now}");
        }
        let mut s = Sentence::default();
        assert!(!s.is_all("Open Notes"));
        s.so_far("Open Notes, go to the", true);
        assert!(s.is_all("Open Notes.") && !s.is_all("Open Notes, go to the"));
    }

    #[test]
    fn a_correction_changes_only_what_began() {
        let mut s = Sentence::default();
        s.so_far("Open Safari", true);
        assert_eq!(s.so_far("Open Safari. No, in", true), Heard::Nothing);
        assert_eq!(
            s.so_far("Open Safari. No, in Brave.", false),
            Heard::Instead("No, in Brave.".into())
        );
        assert_eq!(
            s.whole("Open Safari. No, in Brave. I mean the beta."),
            Heard::Instead("I mean the beta.".into())
        );
        // Before anything began there is nothing to correct.
        let said = "Actually, open Safari";
        assert_eq!(Sentence::default().whole(said), go(&[said]));
        assert_eq!(
            Sentence::default().so_far("No, open Safari", true),
            Heard::Nothing
        );
    }

    #[test]
    fn stop_always_stops() {
        for said in [
            "Open Safari, stop",
            "Open Safari. Stop!",
            "Open Safari, no, stop it.",
            "Open Safari and cancel that please",
            "Open Safari... never mind.",
            "Open Safari, oh, forget it",
        ] {
            let mut s = Sentence::default();
            s.so_far("Open Safari", true);
            assert!(s.began());
            assert_eq!(s.so_far(said, false), Heard::Stop, "{said}");
            assert_eq!(s.whole(said), Heard::Stop, "{said}");
        }
        for said in [
            "Open the invoice, never mind.",
            "Send it to Bo. No, stop.",
            "Write a note, cancel that.",
        ] {
            assert_eq!(Sentence::default().whole(said), Heard::Stop, "{said}");
        }
        // Not a wish to stop.
        for said in [
            "stop",
            "stop the music",
            "Open the order and press cancel",
            "Open the order, press cancel",
            "write never mind",
        ] {
            assert_eq!(Sentence::default().whole(said), go(&[said]), "{said}");
        }
    }

    #[test]
    fn words_that_are_heard_another_way_later_are_not_new() {
        let mut s = Sentence::default();
        assert_eq!(s.so_far("Open cloud", true), go(&["Open cloud"]));
        assert_eq!(s.so_far("Open Claude.", true), Heard::Nothing);
        assert_eq!(s.so_far("Okay, open Claude.", true), Heard::Nothing);
        let more = "Okay, open Claude. Go to settings.";
        assert_eq!(s.so_far(more, true), go(&["Go to settings"]));
        assert_eq!(s.whole(more), Heard::Nothing);
    }
}
