//! One transcript of who said what, from the two tracks.
//!
//! - Microphone lines are yours, unless they are the call heard through your
//!   speakers: the same words as a call line at the same time, or a level
//!   that follows the call track ([`crate::level`]). Those are left out.
//! - Call lines take the voice that the speaker turns say was talking for
//!   most of the line. Without turns every call line is "Others".
//! - Voices are numbered in the order they first speak in what is kept, and
//!   a run of lines from one speaker with short pauses becomes one line.
//! - A voice that introduces itself ("I'm Priya", "I am Priya", "Hi, this is
//!   Ben", "my name's Ana") gets that name as a suggestion, never applied by
//!   itself.

use std::collections::{HashMap, HashSet};

use crate::level;
use crate::model::{Meeting, NotesState, Speaker, Utterance, OTHERS, VERSION, YOU};
use crate::text;

/// A line from one track's transcript.
#[derive(Clone, Debug, PartialEq)]
pub struct TrackSegment {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

/// A stretch of the call track where one voice is talking (diarization
/// output). `speaker` numbers are only labels: they need not start at zero
/// or be contiguous.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpeakerTurn {
    pub start_ms: u64,
    pub end_ms: u64,
    pub speaker: u32,
}

/// What [`assemble`] works from.
#[derive(Default)]
pub struct Input<'a> {
    pub mic: &'a [TrackSegment],
    pub call: &'a [TrackSegment],
    /// The call track's speaker turns, when it was split into voices.
    pub turns: Option<&'a [SpeakerTurn]>,
    /// 20 ms envelopes ([`level::envelope`]) of the two tracks, when the
    /// audio was read.
    pub mic_level: Option<&'a [f32]>,
    pub call_level: Option<&'a [f32]>,
    pub duration_ms: u64,
}

/// Mic lines sharing at least this share of their words with call lines at
/// the same time are the call heard through the speakers.
const ECHO_TEXT_SHARE: f64 = 0.6;
/// ... and at least this many words, so "yeah, okay" is never judged.
const ECHO_TEXT_MIN_WORDS: usize = 3;
/// How far apart in time the two lines can be.
const ECHO_WINDOW_MS: u64 = 2_000;
/// Lines from one speaker closer than this are joined.
const JOIN_GAP_MS: u64 = 1_500;
/// ... while the joined line stays under this length.
const JOIN_MAX_MS: u64 = 45_000;
/// Mic lines shorter than this are not judged by level alone (too little
/// audio to tell).
const LEVEL_MIN_MS: u64 = 600;

pub fn assemble(input: &Input) -> Meeting {
    let mut lines: Vec<Utterance> = Vec::new();
    let mut echo_dropped = 0usize;

    for seg in input.mic {
        let text = seg.text.trim();
        if text.is_empty() {
            continue;
        }
        if is_echo(seg, input) {
            echo_dropped += 1;
            continue;
        }
        lines.push(Utterance {
            start_ms: seg.start_ms,
            end_ms: seg.end_ms.max(seg.start_ms),
            speaker: YOU.into(),
            text: text.into(),
        });
    }

    let voices_split = input.turns.is_some_and(|t| !t.is_empty());
    for seg in input.call {
        let text = seg.text.trim();
        if text.is_empty() {
            continue;
        }
        let speaker = match input.turns.filter(|t| !t.is_empty()) {
            Some(turns) => format!("raw{}", voice_for(seg, turns)),
            None => OTHERS.into(),
        };
        lines.push(Utterance {
            start_ms: seg.start_ms,
            end_ms: seg.end_ms.max(seg.start_ms),
            speaker,
            text: text.into(),
        });
    }

    lines.sort_by(|a, b| {
        a.start_ms
            .cmp(&b.start_ms)
            .then_with(|| (a.speaker != YOU).cmp(&(b.speaker != YOU)))
    });

    // Number the voices by first appearance.
    let mut numbering: HashMap<String, String> = HashMap::new();
    let mut speakers = vec![Speaker::new(YOU)];
    for line in &mut lines {
        if line.speaker == YOU {
            continue;
        }
        if line.speaker == OTHERS {
            if !speakers.iter().any(|s| s.id == OTHERS) {
                speakers.push(Speaker::new(OTHERS));
            }
            continue;
        }
        let next = numbering.len() + 1;
        let id = numbering
            .entry(line.speaker.clone())
            .or_insert_with(|| format!("p{next}"))
            .clone();
        if !speakers.iter().any(|s| s.id == id) {
            speakers.push(Speaker::new(id.clone()));
        }
        line.speaker = id;
    }

    let utterances = join_runs(lines);
    for speaker in &mut speakers {
        if !speaker.is_self {
            speaker.suggested_name = heard_name(&speaker.id, &utterances);
        }
    }

    Meeting {
        version: VERSION,
        title: None,
        app: None,
        duration_ms: input.duration_ms,
        speakers,
        utterances,
        echo_dropped,
        voices_split,
        notes: None,
        notes_state: NotesState::None,
    }
}

/// A deliberately narrow English cue guard, not semantic polarity analysis.
/// Keep this local: shared content words also serve unrelated note matching.
fn has_english_negation(value: &str) -> bool {
    value
        .to_lowercase()
        .replace(['’', '‘', 'ʼ'], "'")
        .split(|c: char| !c.is_alphabetic() && c != '\'')
        .any(|word| {
            matches!(
                word.trim_matches('\''),
                "no" | "not"
                    | "never"
                    | "none"
                    | "nobody"
                    | "nothing"
                    | "neither"
                    | "nor"
                    | "cannot"
            ) || word.trim_matches('\'').ends_with("n't")
        })
}

fn is_echo(seg: &TrackSegment, input: &Input) -> bool {
    let words = text::content_words(&seg.text);
    if words.len() >= ECHO_TEXT_MIN_WORDS {
        // A similar line with different explicit negation is evidence against
        // echo, even if envelope correlation is high. Keep ambiguous speech.
        let negated = has_english_negation(&seg.text);
        for call in input.call.iter().filter(|c| {
            c.start_ms <= seg.end_ms + ECHO_WINDOW_MS && c.end_ms + ECHO_WINDOW_MS >= seg.start_ms
        }) {
            let call_words = text::content_words(&call.text);
            let call_set = call_words.iter().map(String::as_str).collect();
            if text::containment(&words, &call_set).1 >= ECHO_TEXT_SHARE
                && negated != has_english_negation(&call.text)
            {
                return false;
            }
        }
        let near: HashSet<String> = input
            .call
            .iter()
            .filter(|c| {
                c.start_ms <= seg.end_ms + ECHO_WINDOW_MS
                    && c.end_ms + ECHO_WINDOW_MS >= seg.start_ms
            })
            .flat_map(|c| text::content_words(&c.text))
            .collect();
        let near: HashSet<&str> = near.iter().map(String::as_str).collect();
        let (_, share) = text::containment(&words, &near);
        if share >= ECHO_TEXT_SHARE {
            return true;
        }
    }
    if let (Some(mic), Some(call)) = (input.mic_level, input.call_level) {
        if seg.end_ms.saturating_sub(seg.start_ms) >= LEVEL_MIN_MS {
            if let Some(score) = level::follow_score(mic, call, seg.start_ms, seg.end_ms) {
                return score >= level::ECHO_CORRELATION;
            }
        }
    }
    false
}

/// The voice talking for most of the line; the nearest turn when no turn
/// overlaps it (diarization can miss the edges of speech).
fn voice_for(seg: &TrackSegment, turns: &[SpeakerTurn]) -> u32 {
    let mut overlap: HashMap<u32, u64> = HashMap::new();
    for turn in turns {
        let from = turn.start_ms.max(seg.start_ms);
        let to = turn.end_ms.min(seg.end_ms.max(seg.start_ms + 1));
        if to > from {
            *overlap.entry(turn.speaker).or_default() += to - from;
        }
    }
    if let Some((speaker, _)) = overlap
        .into_iter()
        .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(&a.0)))
    {
        return speaker;
    }
    let middle = (seg.start_ms + seg.end_ms.max(seg.start_ms)) / 2;
    turns
        .iter()
        .min_by_key(|t| {
            if middle < t.start_ms {
                t.start_ms - middle
            } else {
                middle.saturating_sub(t.end_ms)
            }
        })
        .map_or(0, |t| t.speaker)
}

fn join_runs(lines: Vec<Utterance>) -> Vec<Utterance> {
    let mut out: Vec<Utterance> = Vec::with_capacity(lines.len());
    for line in lines {
        if let Some(last) = out.last_mut() {
            if last.speaker == line.speaker
                && line.start_ms <= last.end_ms + JOIN_GAP_MS
                && line.end_ms.saturating_sub(last.start_ms) <= JOIN_MAX_MS
            {
                last.end_ms = last.end_ms.max(line.end_ms);
                last.text.push(' ');
                last.text.push_str(&line.text);
                continue;
            }
        }
        out.push(line);
    }
    out
}

/// Words that follow "I'm" without being names.
const NOT_NAMES: &[&str] = &[
    "Just",
    "Not",
    "Sure",
    "Sorry",
    "Going",
    "So",
    "Here",
    "Back",
    "Good",
    "Fine",
    "Happy",
    "Glad",
    "Also",
    "Still",
    "Really",
    "Actually",
    "Trying",
    "On",
    "In",
    "At",
    "The",
    "A",
    "An",
    "Okay",
    "OK",
    "Great",
    "Done",
    "Ready",
    "Thinking",
    "Looking",
    "Working",
    "Muted",
    "Sharing",
    "Speaking",
    "Talking",
    "Calling",
    "English",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
    "Thanks",
];

/// A name the speaker gives for themselves in their first few lines.
fn heard_name(id: &str, utterances: &[Utterance]) -> Option<String> {
    if id == OTHERS {
        return None;
    }
    for line in utterances.iter().filter(|u| u.speaker == id).take(4) {
        if let Some(name) = introduced_name(&line.text) {
            return Some(name);
        }
    }
    None
}

/// Words that may come before "this is Name" at the start of a line.
const GREETINGS: &[&str] = &[
    "hi",
    "hello",
    "hey",
    "good",
    "morning",
    "afternoon",
    "evening",
    "everyone",
    "everybody",
    "all",
    "folks",
    "there",
];

fn introduced_name(text: &str) -> Option<String> {
    // Transcribers write the apostrophe either way: "I'm" or "I’m".
    let text = text.replace('\u{2019}', "'");
    let tokens: Vec<&str> = text
        .split_whitespace()
        .map(|t| t.trim_matches(|c: char| !c.is_alphanumeric() && c != '\''))
        .filter(|t| !t.is_empty())
        .collect();
    let lower: Vec<String> = tokens.iter().map(|t| t.to_lowercase()).collect();
    // "this is" opens the line, or follows only a greeting ("Hi, this is").
    let opens_line = |i: usize| lower[..i].iter().all(|w| GREETINGS.contains(&w.as_str()));
    for i in 0..tokens.len() {
        let after = if lower[i] == "i'm"
            || lower[i] == "im"
            || (lower[i] == "name's" && i > 0 && lower[i - 1] == "my")
        {
            Some(i + 1)
        } else if (lower[i] == "i" && lower.get(i + 1).is_some_and(|w| w == "am"))
            || (lower.get(i + 1).is_some_and(|w| w == "is")
                && ((lower[i] == "name" && i > 0 && lower[i - 1] == "my")
                    || (lower[i] == "this" && opens_line(i))))
        {
            Some(i + 2)
        } else {
            None
        };
        let Some(at) = after else { continue };
        let Some(first) = tokens.get(at) else {
            continue;
        };
        if !looks_like_name(first) {
            continue;
        }
        let mut name = first.to_string();
        if let Some(second) = tokens.get(at + 1) {
            if looks_like_name(second) {
                name.push(' ');
                name.push_str(second);
            }
        }
        return Some(name);
    }
    None
}

fn looks_like_name(word: &str) -> bool {
    let mut chars = word.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_uppercase()
        && word.chars().count() >= 2
        && word
            .chars()
            .all(|c| c.is_alphabetic() || c == '-' || c == '\'')
        && !NOT_NAMES.contains(&word)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seg(start: u64, end: u64, text: &str) -> TrackSegment {
        TrackSegment {
            start_ms: start,
            end_ms: end,
            text: text.into(),
        }
    }

    fn turn(start: u64, end: u64, speaker: u32) -> SpeakerTurn {
        SpeakerTurn {
            start_ms: start,
            end_ms: end,
            speaker,
        }
    }

    #[test]
    fn mic_lines_are_you_and_call_lines_are_others_without_turns() {
        let mic = [seg(0, 2_000, "Let's start with the onboarding numbers.")];
        let call = [seg(
            2_500,
            4_000,
            "Sounds good, I pulled them this morning.",
        )];
        let m = assemble(&Input {
            mic: &mic,
            call: &call,
            duration_ms: 5_000,
            ..Default::default()
        });
        let speakers: Vec<_> = m.utterances.iter().map(|u| u.speaker.as_str()).collect();
        assert_eq!(speakers, ["you", "others"]);
        assert_eq!(m.speakers.len(), 2);
        assert!(!m.voices_split);
    }

    #[test]
    fn the_call_heard_through_the_speakers_is_left_out_by_its_words() {
        let call = [seg(
            1_000,
            4_000,
            "About sixty percent of new teams finish setup",
        )];
        let mic = [
            seg(
                1_200,
                4_300,
                "about sixty percent of new teams finished setup",
            ),
            seg(5_000, 6_000, "That matches what we hear on support calls"),
        ];
        let m = assemble(&Input {
            mic: &mic,
            call: &call,
            duration_ms: 7_000,
            ..Default::default()
        });
        assert_eq!(m.echo_dropped, 1);
        assert_eq!(m.utterances.len(), 2);
        assert_eq!(
            m.utterances[1].text,
            "That matches what we hear on support calls"
        );
    }

    #[test]
    fn explicit_disagreement_survives_echo_filtering() {
        let positive = "I approve moving the production database migration to Friday.";
        let negative = "I do not approve moving the production database migration to Friday.";
        for (call_text, mic_text) in [(positive, negative), (negative, positive)] {
            let call = [seg(1_000, 4_000, call_text)];
            let mic = [seg(4_100, 7_000, mic_text)];
            let m = assemble(&Input {
                mic: &mic,
                call: &call,
                duration_ms: 7_000,
                ..Default::default()
            });
            assert_eq!(m.echo_dropped, 0, "{:?}", m.utterances);
            assert_eq!(m.utterances.len(), 2);
            assert_eq!(m.utterances[1].speaker, YOU);
            assert_eq!(m.utterances[1].text, mic_text);
        }
    }

    #[test]
    fn negation_controls_preserve_disagreement_and_real_echoes() {
        let positive = "We approve moving the production database migration to Friday.";
        for negative in [
            "We do not approve moving the production database migration to Friday.",
            "We don't approve moving the production database migration to Friday.",
            "We don’t approve moving the production database migration to Friday.",
            "We cannot approve moving the production database migration to Friday.",
            "We won't approve moving the production database migration to Friday.",
            "We never approve moving the production database migration to Friday.",
        ] {
            for (call_text, mic_text, dropped) in [
                (positive, negative, 0),
                (negative, positive, 0),
                (negative, negative, 1),
                (positive, positive, 1),
            ] {
                let call = [seg(1000, 4000, call_text)];
                let mic = [seg(4100, 7000, mic_text)];
                let m = assemble(&Input {
                    mic: &mic,
                    call: &call,
                    ..Default::default()
                });
                assert_eq!(m.echo_dropped, dropped, "{call_text} / {mic_text}");
                if dropped == 0 {
                    assert!(m
                        .utterances
                        .iter()
                        .any(|u| u.speaker == YOU && u.text == mic_text));
                }
            }
        }
        let call = [seg(1000, 4000, positive)];
        let mic = [seg(8000, 10000, positive)];
        assert_eq!(
            assemble(&Input {
                mic: &mic,
                call: &call,
                ..Default::default()
            })
            .echo_dropped,
            0
        );
    }

    #[test]
    fn unrelated_negation_and_contraction_variants_do_not_block_real_echoes() {
        let expanded = "We do not approve moving the production database migration to Friday.";
        for contracted in [
            "We don't approve moving the production database migration to Friday.",
            "We don’t approve moving the production database migration to Friday.",
            "We donʼt approve moving the production database migration to Friday.",
        ] {
            for (call_text, mic_text) in [(expanded, contracted), (contracted, expanded)] {
                let call = [seg(1000, 4000, call_text)];
                let mic = [seg(4100, 7000, mic_text)];
                assert_eq!(
                    assemble(&Input {
                        mic: &mic,
                        call: &call,
                        ..Default::default()
                    })
                    .echo_dropped,
                    1
                );
            }
        }
        let positive = "We approve moving the production database migration to Friday.";
        let call = [
            seg(1000, 4000, positive),
            seg(4100, 7000, "No flowers are blooming in the garden."),
        ];
        let mic = [seg(4100, 7000, positive)];
        assert_eq!(
            assemble(&Input {
                mic: &mic,
                call: &call,
                ..Default::default()
            })
            .echo_dropped,
            1
        );
    }

    #[test]
    fn conflicting_nearby_text_is_not_overridden_by_envelopes_or_other_lines() {
        let positive = "We approve moving the production database migration to Friday.";
        let negative = "We do not approve moving the production database migration to Friday.";
        let mic = [seg(4100, 7000, negative)];
        let mut state = 17u64;
        let mut noise = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            -40.0 + (state % 2000) as f32 / 100.0
        };
        let call_level: Vec<f32> = (0..400).map(|_| noise()).collect();
        let independent: Vec<f32> = (0..400).map(|_| noise()).collect();
        assert!(
            level::follow_score(&call_level, &call_level, 4100, 7000).unwrap()
                >= level::ECHO_CORRELATION
        );
        assert!(
            level::follow_score(&independent, &call_level, 4100, 7000).unwrap()
                < level::ECHO_CORRELATION
        );
        for mic_level in [&call_level, &independent] {
            for extra in [false, true] {
                let mut call = vec![seg(1000, 4000, positive)];
                if extra {
                    call.push(seg(4100, 7000, negative));
                }
                let m = assemble(&Input {
                    mic: &mic,
                    call: &call,
                    mic_level: Some(mic_level),
                    call_level: Some(&call_level),
                    ..Default::default()
                });
                assert_eq!(m.echo_dropped, 0);
                assert!(m
                    .utterances
                    .iter()
                    .any(|u| u.speaker == YOU && u.text == negative));
            }
        }
        // Without similar contrary text the independent envelope path still works.
        let call = [seg(1000, 4000, "The garden flowers look beautiful today.")];
        assert_eq!(
            assemble(&Input {
                mic: &mic,
                call: &call,
                mic_level: Some(&call_level),
                call_level: Some(&call_level),
                ..Default::default()
            })
            .echo_dropped,
            1
        );
        assert_eq!(
            assemble(&Input {
                mic: &mic,
                call: &call,
                mic_level: Some(&independent),
                call_level: Some(&call_level),
                ..Default::default()
            })
            .echo_dropped,
            0
        );
    }

    #[test]
    fn short_agreement_is_never_taken_for_echo() {
        let call = [seg(0, 1_000, "yeah okay")];
        let mic = [seg(100, 900, "yeah okay")];
        let m = assemble(&Input {
            mic: &mic,
            call: &call,
            ..Default::default()
        });
        assert_eq!(m.echo_dropped, 0);
    }

    #[test]
    fn call_lines_take_the_voice_talking_most_and_voices_are_numbered_by_first_line() {
        let call = [
            seg(0, 3_000, "Okay, the goal today is three goals."),
            seg(3_200, 5_000, "I pulled the numbers."),
            seg(9_000, 11_000, "Back to the goals."),
        ];
        let turns = [
            turn(0, 3_100, 7),
            turn(3_100, 5_100, 2),
            turn(8_900, 11_000, 7),
        ];
        let m = assemble(&Input {
            call: &call,
            turns: Some(&turns),
            ..Default::default()
        });
        let speakers: Vec<_> = m.utterances.iter().map(|u| u.speaker.as_str()).collect();
        assert_eq!(speakers, ["p1", "p2", "p1"]);
        assert!(m.voices_split);
        assert_eq!(
            m.speakers.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
            ["you", "p1", "p2"]
        );
    }

    #[test]
    fn a_line_outside_every_turn_takes_the_nearest_voice() {
        let call = [seg(20_000, 21_000, "Anything else?")];
        let turns = [turn(0, 5_000, 1), turn(18_000, 19_500, 4)];
        let m = assemble(&Input {
            call: &call,
            turns: Some(&turns),
            ..Default::default()
        });
        assert_eq!(m.utterances[0].speaker, "p1");
        assert_eq!(m.speakers.len(), 2);
    }

    #[test]
    fn close_lines_from_one_speaker_are_joined() {
        let mic = [
            seg(0, 1_000, "First part."),
            seg(1_500, 2_500, "Second part."),
            seg(10_000, 11_000, "Later."),
        ];
        let m = assemble(&Input {
            mic: &mic,
            ..Default::default()
        });
        assert_eq!(m.utterances.len(), 2);
        assert_eq!(m.utterances[0].text, "First part. Second part.");
        assert_eq!(m.utterances[0].end_ms, 2_500);
    }

    #[test]
    fn a_voice_that_introduces_itself_gets_a_suggested_name() {
        let call = [
            seg(0, 2_000, "Hi everyone, I'm Priya from design."),
            seg(5_000, 6_000, "I'm not sure about that."),
        ];
        let turns = [turn(0, 2_000, 0), turn(5_000, 6_000, 1)];
        let m = assemble(&Input {
            call: &call,
            turns: Some(&turns),
            ..Default::default()
        });
        assert_eq!(
            m.speaker("p1").unwrap().suggested_name.as_deref(),
            Some("Priya")
        );
        assert_eq!(m.speaker("p2").unwrap().suggested_name, None);
        assert_eq!(m.speaker("p1").unwrap().name, None);
    }

    #[test]
    fn introductions_take_two_capitalised_words_at_most() {
        assert_eq!(
            introduced_name("This is Maya Lindgren speaking").as_deref(),
            Some("Maya Lindgren")
        );
        assert_eq!(introduced_name("my name is Theo.").as_deref(), Some("Theo"));
        assert_eq!(introduced_name("I'm Going to share my screen"), None);
        assert_eq!(introduced_name("this is the plan"), None);
    }

    #[test]
    fn introductions_in_other_common_forms_are_heard() {
        for line in [
            "Hi, I\u{2019}m Elena.",
            "Hi, I am Elena.",
            "Hi, this is Elena.",
            "Good morning everyone, this is Elena.",
            "Hello all, my name\u{2019}s Elena.",
            "my name's Elena",
        ] {
            assert_eq!(introduced_name(line).as_deref(), Some("Elena"), "{line:?}");
        }
        // Not introductions.
        assert_eq!(introduced_name("I think this is Python."), None);
        assert_eq!(introduced_name("So this is Monday's plan."), None);
        assert_eq!(introduced_name("I am Sorry about that."), None);
        assert_eq!(introduced_name("I am going to share."), None);
    }

    #[test]
    fn empty_lines_are_dropped() {
        let mic = [seg(0, 1_000, "   ")];
        let m = assemble(&Input {
            mic: &mic,
            ..Default::default()
        });
        assert!(m.utterances.is_empty());
    }
}
