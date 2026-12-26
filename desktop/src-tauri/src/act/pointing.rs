//! "Move this to tomorrow": where the mouse was when the person said "this".
//!
//! While a Do take listens, the places the mouse goes through are kept with
//! their times, in memory only and only until the words of the take are here.
//! The transcript says when each word was said. The engine gets the place and
//! finds the control there (`clipy_local_act::Pointed`).

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use clipy_local_act::Pointed;
use parking_lot::Mutex;
use serde_json::Value;

const SAMPLE_EVERY: Duration = Duration::from_millis(30);
/// Nobody speaks for longer about one task.
const MAX_TRAIL: usize = 20_000;
/// A hand comes to rest a little before or after the word, and the time of a
/// word inside its sentence is only a guess.
const BEFORE: u64 = 600;
const AFTER: u64 = 900;
/// A hand that rests still trembles.
const REST: f64 = 12.0;
const MOVED: f64 = 24.0;
/// How long the microphone needs to open, when its audio never came by here.
const MICROPHONE: u64 = 250;

/// They mean a thing on the screen also when the mouse only rests on it.
#[rustfmt::skip]
const STRONG: &[&str] = &[
    "this", "these", "here", // English
    "esto", "este", "esta", "estos", "estas", "aquí", "aqui", // Spanish
    "isto", "isso", // Portuguese
    "ceci", "ici", "ça", "cet", "cette", // French
    "dies", "diese", "diesen", "dieser", "dieses", "diesem", "hier", // German
    "यह", "ये", "इसे", "इस", "इसको", "यहाँ", "यहां", "yeh", "isko", "yahan", // Hindi
];
/// They often mean something else, so they count only when the mouse moved.
#[rustfmt::skip]
const WEAK: &[&str] = &[
    "that", "those", "there", // English
    "eso", "ese", "esa", "esos", "esas", "ahí", "allí", // Spanish
    "essa", "esse", "aquilo", "ali", "lá", // Portuguese
    "cela", "là", // French
    "वह", "वो", "उसे", "वहाँ", "वहां", "woh", "usko", "wahan", // Hindi
];
/// Japanese and Chinese have no spaces to find a word by.
const STRONG_INSIDE: &[&str] = &["これ", "この", "ここ", "こちら", "这", "這"];
const WEAK_INSIDE: &[&str] = &["それ", "その", "そこ", "あれ", "あの", "あそこ", "那"];

/// "This week", "that I am late", "there is": no place on the screen.
#[rustfmt::skip]
const NOT_BEFORE: &[&str] = &[
    "is", "are", "was", "were", "i", "i'm", "i'll", "we", "you", "he", "she", "they", "it", "the", "my",
    "our", "week", "weekend", "month", "morning", "afternoon", "evening", "night", "year", "quarter", "time",
    "way", "monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday", //
    "semana", "mes", "mañana", "tarde", "noche", "año", "vez", "mês", "manhã", "noite", "ano", //
    "semaine", "mois", "matin", "soir", "année", "fois", "après-midi", "nuit", //
    "woche", "monat", "morgen", "abend", "jahr", "mal", "wochenende", "nacht", //
    "हफ्ते", "हफ़्ते", "सप्ताह", "महीने", "साल", "शाम", "सुबह", "बार", "hafte", "mahine", "baar",
];
#[rustfmt::skip]
const NOT_BEFORE_INSIDE: &[&str] = &[
    "週", "周", "月", "年", "朝", "夜", "後", "まま", "时候", "時", "次", "样", "様", "樣", "么", "麼", "个星期",
    "个月", "から",
];

/// A word that can point, and where in the text it stands, from 0 to 1 of the
/// spoken part it is in.
#[derive(Clone, Debug, PartialEq)]
struct Word {
    text: String,
    strong: bool,
    /// Which of the text's words, separated by spaces, and how far into it.
    token: usize,
    into: f64,
}

fn words_that_point(text: &str) -> Vec<Word> {
    let bare = |token: &str| {
        token
            .trim_matches(|c: char| c.is_ascii_punctuation() || "¿¡“”‘’«»।…".contains(c))
            .to_lowercase()
            .replace('’', "'")
    };
    let tokens: Vec<&str> = text.split_whitespace().collect();
    let mut words = Vec::new();
    for (i, token) in tokens.iter().enumerate() {
        let word = bare(token);
        let strong = STRONG.contains(&word.as_str());
        if strong || WEAK.contains(&word.as_str()) {
            // Only the next word of the same sentence belongs to it.
            let ends = token.ends_with(['.', ',', '!', '?', ';', ':', '।']);
            let next = tokens.get(i + 1).filter(|_| !ends).map(|t| bare(t));
            if !next.is_some_and(|next| NOT_BEFORE.contains(&next.as_str())) {
                words.push(Word { text: word, strong, token: i, into: 0.5 });
            }
            continue;
        }
        let mut at = 0;
        while let Some(c) = token[at..].chars().next() {
            let rest = &token[at..];
            let found = |list: &[&'static str]| list.iter().copied().find(|w| rest.starts_with(w));
            let strong = found(STRONG_INSIDE);
            match strong.or_else(|| found(WEAK_INSIDE)) {
                Some(word) => {
                    let after = &rest[word.len()..];
                    if !NOT_BEFORE_INSIDE.iter().any(|w| after.starts_with(w)) {
                        words.push(Word {
                            text: word.into(),
                            strong: strong.is_some(),
                            token: i,
                            into: at as f64 / token.len() as f64,
                        });
                    }
                    at += word.len();
                }
                None => at += c.len_utf8(),
            }
        }
    }
    words
}

/// How many places the words of one part take from [`places`].
pub(super) fn count(words: &str) -> usize {
    words_that_point(words).len()
}

/// The mouse came to `x`, `y` at `at`, in milliseconds after the take began.
#[derive(Clone, Copy, Debug)]
struct Stop {
    at: u64,
    x: f64,
    y: f64,
}

struct Track {
    id: u64,
    began: Instant,
    trail: Vec<Stop>,
    /// The last look at the mouse.
    looked: u64,
    /// When the audio began, on the trail's clock.
    audio_from: Option<u64>,
    audio_ms: u64,
    /// The words that the transcript has so far, with when each was said.
    said: Vec<(String, u64, u64)>,
}

static TRACK: Mutex<Option<Track>> = parking_lot::const_mutex(None);
static NEXT: AtomicU64 = AtomicU64::new(1);

/// The Do key listens: the mouse is followed until the words are here.
pub(super) fn begins() {
    let id = NEXT.fetch_add(1, Ordering::SeqCst);
    *TRACK.lock() = Some(Track::new(id));
    let follow = move || loop {
        let place = crate::cursor_track::current_cursor_position();
        {
            let mut track = TRACK.lock();
            let Some(track) = track.as_mut().filter(|t| t.id == id && t.trail.len() < MAX_TRAIL) else {
                return;
            };
            if let Some((x, y)) = place {
                track.mouse_at(track.now(), f64::from(x), f64::from(y));
            }
        }
        std::thread::sleep(SAMPLE_EVERY);
    };
    if let Err(error) = std::thread::Builder::new().name("clipy-do-pointing".into()).spawn(follow) {
        tracing::warn!("Do: the mouse is not followed: {error}");
    }
}

/// The words were used, or there were none.
pub(super) fn over() {
    *TRACK.lock() = None;
}

/// The microphone has given this much audio by now.
pub(crate) fn audio(ms: u64) {
    if let Some(track) = TRACK.lock().as_mut() {
        track.audio(track.now(), ms);
    }
}

/// The transcript so far: segments with `startMs`, `endMs` and `text`, which
/// the words of the task are then made of.
pub(crate) fn heard(segments: &[Value]) {
    if let Some(track) = TRACK.lock().as_mut() {
        track.said = timed(segments);
    }
}

/// What each pointing word of `words` pointed at, one entry for each word
/// that [`count`] counts. None: the word means nothing on the screen.
pub(super) fn places(words: &str) -> Vec<Option<Pointed>> {
    match &*TRACK.lock() {
        Some(track) => track.places(words),
        None => vec![None; count(words)],
    }
}

fn timed(segments: &[Value]) -> Vec<(String, u64, u64)> {
    let mut words = Vec::new();
    for segment in segments {
        let ms = |key: &str| segment[key].as_u64().unwrap_or(0);
        let (from, to) = (ms("startMs"), ms("endMs").max(ms("startMs")));
        let text = segment["text"].as_str().unwrap_or_default();
        let tokens: Vec<&str> = text.split_whitespace().collect();
        // Longer words take longer to say.
        let all: usize = tokens.iter().map(|t| t.chars().count() + 1).sum();
        let time = |chars: usize| from + (to - from) * chars as u64 / all.max(1) as u64;
        let mut before = 0;
        for token in tokens {
            let start = time(before);
            before += token.chars().count() + 1;
            words.push((token.to_string(), start, time(before)));
        }
    }
    words
}

impl Track {
    fn new(id: u64) -> Self {
        Track {
            id,
            began: Instant::now(),
            trail: Vec::new(),
            looked: 0,
            audio_from: None,
            audio_ms: 0,
            said: Vec::new(),
        }
    }

    fn now(&self) -> u64 {
        self.began.elapsed().as_millis() as u64
    }

    fn mouse_at(&mut self, at: u64, x: f64, y: f64) {
        self.looked = at;
        if self.trail.last().is_none_or(|last| (last.x, last.y) != (x, y)) {
            self.trail.push(Stop { at, x, y });
        }
    }

    /// Audio comes in batches, so the earliest answer is the closest one.
    fn audio(&mut self, now: u64, ms: u64) {
        let from = now.saturating_sub(ms);
        self.audio_from = Some(self.audio_from.map_or(from, |known| known.min(from)));
        self.audio_ms = self.audio_ms.max(ms);
    }

    fn places(&self, words: &str) -> Vec<Option<Pointed>> {
        let tokens: Vec<&str> = words.split_whitespace().collect();
        let same = self.said.len() == tokens.len();
        let spread;
        let said = if same {
            &self.said
        } else {
            // The words are not the ones with times: spread over the audio.
            let whole = serde_json::json!({ "startMs": 0, "endMs": self.audio_ms, "text": words });
            spread = timed(&[whole]);
            &spread
        };
        let from = self.audio_from.unwrap_or(MICROPHONE);
        words_that_point(words)
            .into_iter()
            .map(|word| {
                let (_, start, end) = said.get(word.token)?;
                let at = from + start + ((end - start) as f64 * word.into) as u64;
                let rest = self.rested(at)?;
                let first = self.trail.first()?;
                let moved = (rest.x - first.x).hypot(rest.y - first.y) > MOVED;
                (word.strong || moved).then(|| Pointed {
                    word: word.text,
                    x: rest.x,
                    y: rest.y,
                    moved,
                })
            })
            .collect()
    }

    /// Where the mouse stayed longest around that time.
    fn rested(&self, at: u64) -> Option<Stop> {
        let (from, to) = (at.saturating_sub(BEFORE), at + AFTER);
        let mut best: Option<(u64, Stop)> = None;
        // How long, where it began to rest, and where it is now.
        let mut here: Option<(u64, Stop, Stop)> = None;
        for (i, stop) in self.trail.iter().enumerate() {
            let until = self.trail.get(i + 1).map_or(self.looked, |next| next.at).min(to);
            let since = stop.at.max(from);
            if until <= since {
                continue;
            }
            let stayed = until - since;
            here = match here {
                Some((time, began, _)) if (stop.x - began.x).hypot(stop.y - began.y) <= REST => {
                    Some((time + stayed, began, *stop))
                }
                _ => Some((stayed, *stop, *stop)),
            };
            if let Some((time, _, place)) = here {
                if best.is_none_or(|(longest, _)| time >= longest) {
                    best = Some((time, place));
                }
            }
        }
        // Nothing was seen around the word: the last place before it.
        let before = || self.trail.iter().rev().find(|stop| stop.at <= at);
        let place = best.map(|(_, place)| place);
        place.or_else(|| before().or(self.trail.first()).copied())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn found(text: &str) -> Vec<String> {
        words_that_point(text).into_iter().map(|w| w.text).collect()
    }

    #[test]
    fn only_words_that_can_point_do() {
        for (text, words) in [
            ("Move this to tomorrow.", vec!["this"]),
            ("Drag that over here, please", vec!["that", "here"]),
            ("Remind me this week", vec![]),
            ("Tell Bob that I'm late", vec![]),
            ("There is a file on my desktop", vec![]),
            ("Delete this. The rest stays", vec!["this"]),
            ("Mueve esto a mañana", vec!["esto"]),
            ("इसे हटाओ", vec!["इसे"]),
            ("これを削除して、ここに置いて", vec!["これ", "ここ"]),
            ("把这个移到那里", vec!["这", "那"]),
            ("今週のこの週", vec![]),
            ("Open Calculator", vec![]),
        ] {
            assert_eq!(found(text), words, "{text}");
            assert_eq!(count(text), words.len());
        }
    }

    /// The mouse rests at 10,10, goes to 400,300 for a second, and on to
    /// 700,500. The microphone opens at 200 ms.
    fn track() -> Track {
        let mut track = Track::new(0);
        track.mouse_at(0, 10.0, 10.0);
        for i in 0..10 {
            track.mouse_at(1000 + i * 30, 50.0 + i as f64 * 35.0, 40.0 + i as f64 * 26.0);
        }
        track.mouse_at(1300, 400.0, 300.0);
        track.mouse_at(1700, 402.0, 301.0);
        track.mouse_at(2500, 550.0, 400.0);
        track.mouse_at(2560, 700.0, 500.0);
        track.mouse_at(3400, 700.0, 500.0);
        track.audio(1300, 1000);
        track.audio(1900, 1700);
        track.audio(3400, 3150);
        track
    }

    #[test]
    fn a_word_gets_the_place_where_the_mouse_rested_then() {
        let mut track = track();
        assert_eq!(track.audio_from, Some(200));
        track.said = timed(&[json!({ "startMs": 1000, "endMs": 3000, "text": "Drag this over here" })]);
        let places = track.places("Drag this over here");
        let places: Vec<_> = places.into_iter().flatten().collect();
        assert_eq!(places.len(), 2);
        assert_eq!((places[0].word.as_str(), places[0].x, places[0].y), ("this", 402.0, 301.0));
        assert_eq!((places[1].word.as_str(), places[1].x, places[1].y), ("here", 700.0, 500.0));
        assert!(places.iter().all(|p| p.moved));
        // Other words than the ones with times: still in the right order.
        let places = track.places("Please drag this right over here");
        assert_eq!(places.iter().flatten().count(), 2);
    }

    #[test]
    fn a_slow_hand_is_not_a_hand_at_rest() {
        let mut track = Track::new(0);
        track.mouse_at(0, 0.0, 0.0);
        // Half a second on one thing, then slowly away from it.
        track.mouse_at(700, 100.0, 0.0);
        for i in 1..60 {
            track.mouse_at(1200 + i * 30, 100.0 + i as f64 * 6.0, 0.0);
        }
        assert!(track.rested(1000).unwrap().x <= 100.0 + REST);
    }

    #[test]
    fn what_was_not_seen_yet_is_no_rest() {
        let mut track = Track::new(0);
        track.mouse_at(0, 10.0, 10.0);
        track.mouse_at(1050, 200.0, 10.0);
        track.mouse_at(1080, 400.0, 10.0);
        // The key was let go right after the word, on the way to somewhere else.
        assert_eq!(track.rested(1000).unwrap().x, 10.0);
        // A word that comes after the last look.
        assert_eq!(track.rested(5000).unwrap().x, 400.0);
    }

    #[test]
    fn a_mouse_that_never_moved_answers_only_a_clear_word() {
        let mut track = Track::new(0);
        track.mouse_at(0, 10.0, 10.0);
        track.audio(2100, 2000);
        let places = track.places("Archive this and that");
        assert_eq!(places.len(), 2);
        assert!(places[0].as_ref().is_some_and(|p| p.word == "this" && !p.moved));
        assert_eq!(places[1], None);
        // No mouse at all.
        assert_eq!(Track::new(0).places("Archive this"), [None]);
    }
}
