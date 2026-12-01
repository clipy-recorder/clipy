//! Which part of the transcript each line of the notes came from, so a click
//! on a decision plays the moment it was made.
//!
//! A line is matched against windows of a few consecutive transcript lines by
//! the words they share, rare words counting for more (inverse document
//! frequency over the transcript). A wrong link costs more trust than a
//! missing one, so a line is linked only when the match is clear:
//!
//! - at least [`MIN_SHARED`] shared words,
//! - at least [`MIN_COVERAGE`] of the line's weighted words found there,
//! - and at least [`MIN_LEAD`] ahead of the best match elsewhere in the
//!   meeting.

use std::collections::{HashMap, HashSet};

use crate::model::{Source, Utterance};
use crate::notes::Line;
use crate::text;

pub const MIN_SHARED: usize = 3;
pub const MIN_COVERAGE: f64 = 0.5;
pub const MIN_LEAD: f64 = 0.15;
/// Transcript lines per window.
const WINDOW: usize = 3;

/// The links for `lines` (indexes into it), best first, at most one per line.
pub fn link(lines: &[Line], utterances: &[Utterance]) -> Vec<Source> {
    if utterances.is_empty() {
        return Vec::new();
    }
    let words: Vec<HashSet<String>> = utterances
        .iter()
        .map(|u| text::content_words(&u.text).into_iter().collect())
        .collect();
    let mut df: HashMap<&str, usize> = HashMap::new();
    for set in &words {
        for w in set {
            *df.entry(w.as_str()).or_default() += 1;
        }
    }
    let n = utterances.len() as f64;
    let idf = |w: &str| -> Option<f64> { df.get(w).map(|d| (1.0 + n / *d as f64).ln()) };

    let mut out = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let mut bullet: Vec<String> = text::content_words(&line.text);
        bullet.sort();
        bullet.dedup();
        // Only words said somewhere can be found; the rest is the model's own
        // phrasing and says nothing about where the line came from.
        let weighted: Vec<(&str, f64)> = bullet
            .iter()
            .filter_map(|w| idf(w).map(|weight| (w.as_str(), weight)))
            .collect();
        let total: f64 = weighted.iter().map(|(_, w)| w).sum();
        if weighted.len() < MIN_SHARED || total <= 0.0 {
            continue;
        }
        let mut scored: Vec<(usize, f64, usize)> = Vec::new();
        for start in 0..utterances.len() {
            let end = (start + WINDOW).min(utterances.len());
            let mut shared = 0usize;
            let mut score = 0.0;
            for (w, weight) in &weighted {
                if words[start..end].iter().any(|set| set.contains(*w)) {
                    shared += 1;
                    score += weight;
                }
            }
            scored.push((start, score / total, shared));
        }
        let Some(&(best_start, best, shared)) = scored
            .iter()
            .max_by(|a, b| a.1.total_cmp(&b.1).then_with(|| b.0.cmp(&a.0)))
        else {
            continue;
        };
        if shared < MIN_SHARED || best < MIN_COVERAGE {
            continue;
        }
        let elsewhere = scored
            .iter()
            .filter(|(start, _, _)| start.abs_diff(best_start) >= WINDOW)
            .map(|(_, score, _)| *score)
            .fold(0.0, f64::max);
        if best - elsewhere < MIN_LEAD {
            continue;
        }
        // Tighten to the lines in the window that hold matched words.
        let end = (best_start + WINDOW).min(utterances.len());
        let holds = |i: usize| weighted.iter().any(|(w, _)| words[i].contains(*w));
        let first = (best_start..end).find(|&i| holds(i)).unwrap_or(best_start);
        let last = (best_start..end).rev().find(|&i| holds(i)).unwrap_or(first);
        out.push(Source {
            line: index,
            start_ms: utterances[first].start_ms,
            end_ms: utterances[last].end_ms,
            first,
            last,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notes::{parse, Section};

    fn utt(i: u64, text: &str) -> Utterance {
        Utterance {
            start_ms: i * 5_000,
            end_ms: i * 5_000 + 4_000,
            speaker: "p1".into(),
            text: text.into(),
        }
    }

    fn line(text: &str) -> Line {
        Line {
            section: Section::Decisions,
            heading: "Decisions".into(),
            text: text.into(),
            raw: 0,
            action: None,
            done: false,
        }
    }

    fn transcript() -> Vec<Utterance> {
        vec![
            utt(0, "Okay, let's get started with the goals for the quarter."),
            utt(1, "I pulled the onboarding numbers this morning."),
            utt(2, "About sixty percent of new teams finish setup."),
            utt(3, "Only a third share a recording in the first week."),
            utt(4, "Let's talk about the website for a minute."),
            utt(
                5,
                "The pricing refresh should move to Q4 so it can use the new activation numbers.",
            ),
            utt(6, "Agreed, pricing refresh in Q4."),
            utt(7, "Anything else? No? Great, thanks all."),
        ]
    }

    #[test]
    fn a_decision_links_to_where_it_was_made() {
        let links = link(
            &[line(
                "The pricing refresh moves to Q4 to use the new activation numbers.",
            )],
            &transcript(),
        );
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].first, 5);
        assert_eq!(links[0].start_ms, 25_000);
        assert!(links[0].last >= 5);
    }

    #[test]
    fn a_vague_line_gets_no_link() {
        let links = link(
            &[line("The meeting covered several topics.")],
            &transcript(),
        );
        assert!(links.is_empty());
    }

    #[test]
    fn a_line_that_matches_two_places_equally_gets_no_link() {
        let mut t = transcript();
        t.push(utt(
            8,
            "Recap: the onboarding numbers show sixty percent of new teams finish setup.",
        ));
        let links = link(
            &[line("Sixty percent of teams finish onboarding setup.")],
            &t,
        );
        assert!(links.is_empty(), "{links:?}");
    }

    #[test]
    fn lines_are_indexed_as_parsed() {
        let parsed = parse("## Summary\nGoals for the quarter.\n\n## Decisions\n- Pricing refresh moves to Q4 with the new activation numbers.");
        let links = link(&parsed.lines, &transcript());
        assert_eq!(links.iter().map(|l| l.line).collect::<Vec<_>>(), [1]);
    }
}
