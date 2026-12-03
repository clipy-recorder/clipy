//! The saved meeting: `meeting.json` in the recording folder.
//!
//! Speakers are kept by id. `you` is the microphone; the call's voices are
//! `p1`, `p2`, ... in the order they first speak, or `others` when the call
//! track could not be split into voices. A name the user gives a speaker is
//! stored on the speaker, so it survives the notes being written again.

use serde::{Deserialize, Serialize};

/// The file name in the recording folder.
pub const FILE: &str = "meeting.json";
/// The notes as Markdown, next to it, for anyone opening the folder.
pub const NOTES_FILE: &str = "meeting-notes.md";
/// Bumped when the shape of `meeting.json` changes.
pub const VERSION: u32 = 1;

pub const YOU: &str = "you";
pub const OTHERS: &str = "others";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Speaker {
    pub id: String,
    /// The name the user gave, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// A name heard in the meeting ("I'm Priya"), offered but never applied
    /// by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggested_name: Option<String>,
    /// True for the microphone.
    #[serde(default)]
    pub is_self: bool,
}

impl Speaker {
    pub fn new(id: impl Into<String>) -> Self {
        let id = id.into();
        Self {
            is_self: id == YOU,
            id,
            name: None,
            suggested_name: None,
        }
    }

    /// The name shown and given to the model: the user's name for it, else
    /// "You", "Others" or "Person n".
    pub fn label(&self) -> String {
        if let Some(name) = self
            .name
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty())
        {
            return name.to_string();
        }
        match self.id.as_str() {
            YOU => "You".into(),
            OTHERS => "Others".into(),
            id => match id.strip_prefix('p').and_then(|n| n.parse::<u32>().ok()) {
                Some(n) => format!("Person {n}"),
                None => id.to_string(),
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Utterance {
    pub start_ms: u64,
    pub end_ms: u64,
    pub speaker: String,
    pub text: String,
}

/// A line of the notes and the transcript lines it came from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    /// The line's index among the notes' list items and paragraphs
    /// ([`crate::notes::Parsed::lines`]).
    pub line: usize,
    pub start_ms: u64,
    pub end_ms: u64,
    /// The first and last utterance (inclusive) the line came from.
    pub first: usize,
    pub last: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionItem {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    pub task: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due: Option<String>,
    #[serde(default)]
    pub done: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Notes {
    /// The notes as the model wrote them (after checks), Markdown.
    pub markdown: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default)]
    pub decisions: Vec<String>,
    #[serde(default)]
    pub action_items: Vec<ActionItem>,
    #[serde(default)]
    pub sources: Vec<Source>,
    /// "Ollama (localhost)" and the like: where the transcript was sent.
    pub written_by: String,
    pub written_at_ms: u64,
}

/// Where the notes stand.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "state")]
pub enum NotesState {
    /// No notes yet; the transcript is there.
    #[default]
    None,
    Writing,
    Ready,
    /// Why there are no notes, in words the user can act on.
    Failed {
        message: String,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Meeting {
    pub version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The app the call was in, when Clipy knows it ("Zoom").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    pub duration_ms: u64,
    pub speakers: Vec<Speaker>,
    pub utterances: Vec<Utterance>,
    /// Microphone lines left out because they were the call's own audio
    /// heard through the speakers.
    #[serde(default)]
    pub echo_dropped: usize,
    /// True when the call track was split into voices on this computer.
    #[serde(default)]
    pub voices_split: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<Notes>,
    #[serde(default)]
    pub notes_state: NotesState,
}

impl Meeting {
    pub fn speaker(&self, id: &str) -> Option<&Speaker> {
        self.speakers.iter().find(|s| s.id == id)
    }

    /// The speaker's label, or the id when the speaker is unknown.
    pub fn label(&self, id: &str) -> String {
        self.speaker(id)
            .map(Speaker::label)
            .unwrap_or_else(|| id.to_string())
    }

    /// Names a speaker. An empty name clears it. Returns false for an unknown
    /// id.
    pub fn rename(&mut self, id: &str, name: &str) -> bool {
        let name = name.trim();
        match self.speakers.iter_mut().find(|s| s.id == id) {
            Some(speaker) => {
                speaker.name = (!name.is_empty()).then(|| name.chars().take(80).collect());
                true
            }
            None => false,
        }
    }

    /// Names a speaker, and changes the label the notes already use for them
    /// ("Person 2") to the new one wherever it stands as a whole name.
    /// Returns false for an unknown id.
    pub fn rename_everywhere(&mut self, id: &str, name: &str) -> bool {
        let before = self.label(id);
        if !self.rename(id, name) {
            return false;
        }
        let after = self.label(id);
        if before == after {
            return true;
        }
        if let Some(notes) = self.notes.as_mut() {
            notes.markdown = replace_name(&notes.markdown, &before, &after);
            for d in &mut notes.decisions {
                *d = replace_name(d, &before, &after);
            }
            for a in &mut notes.action_items {
                if a.owner.as_deref() == Some(before.as_str()) {
                    a.owner = Some(after.clone());
                }
                a.task = replace_name(&a.task, &before, &after);
            }
        }
        true
    }

    /// Ticks or unticks the `index`th action item (as [`crate::notes::parse`]
    /// numbers them), in the notes' Markdown and in the list. Returns false
    /// when there is no such item.
    pub fn set_action_done(&mut self, index: usize, done: bool) -> bool {
        let Some(notes) = self.notes.as_mut() else {
            return false;
        };
        let parsed = crate::notes::parse(&notes.markdown);
        let Some(line) = parsed.lines.iter().find(|l| l.action == Some(index)) else {
            return false;
        };
        let mut lines: Vec<String> = notes.markdown.lines().map(str::to_string).collect();
        lines[line.raw] = crate::notes::with_checkbox(&lines[line.raw], done);
        notes.markdown = lines.join("\n");
        let parsed = crate::notes::parse(&notes.markdown);
        notes.action_items = parsed.action_items;
        notes.decisions = parsed.decisions;
        true
    }

    /// Carries the names given in `previous` to the voices of this meeting
    /// that spoke at the same times, so a transcript made again (where
    /// "Person 2" may now be someone else) keeps each name on its person.
    pub fn carry_names(&mut self, previous: &Meeting) {
        if let Some(old) = previous
            .speakers
            .iter()
            .find(|s| s.is_self && s.name.is_some())
        {
            if let Some(now) = self
                .speakers
                .iter_mut()
                .find(|s| s.id == YOU && s.name.is_none())
            {
                now.name = old.name.clone();
            }
        }
        let old: Vec<_> = previous
            .speakers
            .iter()
            .filter(|s| !s.is_self && s.name.is_some())
            .collect();
        // Include already named destinations in the assignment so their evidence
        // cannot redirect an old name onto a different, weaker voice.
        let targets: Vec<_> = self
            .speakers
            .iter()
            .enumerate()
            .filter(|(_, s)| !s.is_self && s.id != YOU)
            .map(|(i, _)| i)
            .collect();
        let weights: Vec<Vec<u64>> = old
            .iter()
            .map(|speaker| {
                targets
                    .iter()
                    .map(|&i| {
                        let mut overlap = 0u64;
                        for before in previous
                            .utterances
                            .iter()
                            .filter(|u| u.speaker == speaker.id)
                        {
                            for now in self
                                .utterances
                                .iter()
                                .filter(|u| u.speaker == self.speakers[i].id)
                            {
                                overlap = overlap.saturating_add(
                                    before
                                        .end_ms
                                        .min(now.end_ms)
                                        .saturating_sub(before.start_ms.max(now.start_ms)),
                                );
                            }
                        }
                        overlap
                    })
                    .collect()
            })
            .collect();
        let (best, assignment) = name_assignment(&weights, None);
        for (i, target) in assignment.into_iter().enumerate() {
            let Some(j) = target else { continue };
            // Transfer only edges required by every optimum. An equal-scoring
            // split/merge provides no evidence for choosing one identity.
            if name_assignment(&weights, Some((i, j))).0 == best {
                continue;
            }
            let speaker = &mut self.speakers[targets[j]];
            if speaker.name.is_none() {
                speaker.name = old[i].name.clone();
            }
        }
    }

    pub fn from_json(bytes: &[u8]) -> Result<Self, serde_json::Error> {
        serde_json::from_slice(bytes)
    }

    pub fn to_json(&self) -> Vec<u8> {
        serde_json::to_vec_pretty(self).expect("a meeting always serializes")
    }
}

/// Maximum-weight one-to-one assignment, with an unmatched dummy column per
/// old speaker. Hungarian shortest augmenting paths: O(n²(m+n)) per solve.
/// Re-solving without each selected edge detects ambiguity in polynomial time.
/// Costs/potentials use i128 so u64 overlap weights cannot overflow signed costs.
fn name_assignment(
    weights: &[Vec<u64>],
    excluded: Option<(usize, usize)>,
) -> (u128, Vec<Option<usize>>) {
    let n = weights.len();
    let real = weights.first().map_or(0, Vec::len);
    let m = real + n;
    let (mut u, mut v) = (vec![0i128; n + 1], vec![0i128; m + 1]);
    let (mut matched, mut way) = (vec![0usize; m + 1], vec![0usize; m + 1]);
    let weight = |i: usize, j: usize| {
        if j >= real || excluded == Some((i, j)) {
            0
        } else {
            weights[i][j]
        }
    };
    for row in 1..=n {
        matched[0] = row;
        let mut column = 0;
        let mut min = vec![i128::MAX; m + 1];
        let mut used = vec![false; m + 1];
        loop {
            used[column] = true;
            let i = matched[column];
            let (mut delta, mut next) = (i128::MAX, 0);
            for j in 1..=m {
                if used[j] {
                    continue;
                }
                let cost = -(weight(i - 1, j - 1) as i128) - u[i] - v[j];
                if cost < min[j] {
                    min[j] = cost;
                    way[j] = column;
                }
                if min[j] < delta {
                    delta = min[j];
                    next = j;
                }
            }
            for j in 0..=m {
                if used[j] {
                    u[matched[j]] += delta;
                    v[j] -= delta;
                } else {
                    min[j] -= delta;
                }
            }
            column = next;
            if matched[column] == 0 {
                break;
            }
        }
        loop {
            let previous = way[column];
            matched[column] = matched[previous];
            column = previous;
            if column == 0 {
                break;
            }
        }
    }
    let mut out = vec![None; n];
    let mut total = 0u128;
    for (j, &i) in matched.iter().enumerate().take(real + 1).skip(1) {
        if i != 0 && weight(i - 1, j - 1) > 0 {
            out[i - 1] = Some(j - 1);
            total += weight(i - 1, j - 1) as u128;
        }
    }
    (total, out)
}

/// `before` replaced by `after` where it stands as a whole name (not inside
/// a longer word: "Person 1" is not part of "Person 10").
fn replace_name(text: &str, before: &str, after: &str) -> String {
    if before.is_empty() {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(before) {
        let prev = rest[..at].chars().next_back();
        let next = rest[at + before.len()..].chars().next();
        let whole =
            !prev.is_some_and(char::is_alphanumeric) && !next.is_some_and(char::is_alphanumeric);
        out.push_str(&rest[..at]);
        out.push_str(if whole { after } else { before });
        rest = &rest[at + before.len()..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_notes() -> Meeting {
        Meeting {
            version: VERSION,
            title: None,
            app: None,
            duration_ms: 0,
            speakers: vec![Speaker::new("you"), Speaker::new("p1"), Speaker::new("p10")],
            utterances: vec![],
            echo_dropped: 0,
            voices_split: true,
            notes: Some(Notes {
                markdown: "## Decisions\n- Person 1 owns launch.\n\n## Action items\n- [ ] **Person 1**: Ship it\n- [ ] **Person 10**: Review with Person 1\n".into(),
                title: None,
                decisions: vec!["Person 1 owns launch.".into()],
                action_items: vec![
                    ActionItem { owner: Some("Person 1".into()), task: "Ship it".into(), due: None, done: false },
                    ActionItem { owner: Some("Person 10".into()), task: "Review with Person 1".into(), due: None, done: false },
                ],
                sources: vec![],
                written_by: "test".into(),
                written_at_ms: 0,
            }),
            notes_state: NotesState::Ready,
        }
    }

    #[test]
    fn renaming_updates_the_notes_but_not_a_longer_name() {
        let mut m = with_notes();
        assert!(m.rename_everywhere("p1", "Maya"));
        let notes = m.notes.as_ref().unwrap();
        assert_eq!(notes.markdown, "## Decisions\n- Maya owns launch.\n\n## Action items\n- [ ] **Maya**: Ship it\n- [ ] **Person 10**: Review with Maya\n");
        assert_eq!(notes.decisions, ["Maya owns launch."]);
        assert_eq!(notes.action_items[0].owner.as_deref(), Some("Maya"));
        assert_eq!(notes.action_items[1].owner.as_deref(), Some("Person 10"));
        assert!(!m.rename_everywhere("p9", "X"));
    }

    #[test]
    fn ticking_an_action_item_keeps_its_trailing_spaces() {
        let mut m = with_notes();
        let input =
            "## Action items\n- Ship the report  \n- Call support\n\n## Discussion\nMore detail.";
        m.notes.as_mut().unwrap().markdown = input.into();
        assert!(m.set_action_done(0, true));
        let notes = m.notes.as_ref().unwrap();
        assert_eq!(notes.markdown, input.replacen("- Ship", "- [x] Ship", 1));
        assert!(notes.action_items[0].done);
        assert_eq!(notes.action_items[0].task, "Ship the report");
        assert!(m.set_action_done(0, false));
        let notes = m.notes.as_ref().unwrap();
        assert_eq!(notes.markdown, input.replacen("- Ship", "- [ ] Ship", 1));
        assert!(!notes.action_items[0].done);
    }

    #[test]
    fn ticking_skips_an_intro_line_and_handles_numbered_items() {
        let mut m = with_notes();
        m.notes.as_mut().unwrap().markdown =
            "## Action items\nOwners agreed:\n1. [ ] **A**: one\n2. **B**: two\n".into();
        assert!(m.set_action_done(1, true));
        let notes = m.notes.as_ref().unwrap();
        assert_eq!(
            notes.markdown,
            "## Action items\nOwners agreed:\n1. [ ] **A**: one\n2. [x] **B**: two"
        );
        assert_eq!(notes.action_items.len(), 2);
        assert!(notes.action_items[1].done && !notes.action_items[0].done);
        assert!(!m.set_action_done(2, true));
    }

    #[test]
    fn a_decisions_and_actions_heading_has_no_action_items() {
        let mut m = with_notes();
        m.notes.as_mut().unwrap().markdown =
            "## Decisions and action items\n- [ ] **A**: one\n".into();
        assert!(!m.set_action_done(0, true));
    }

    #[test]
    fn name_matching_handles_splits_merges_and_existing_names() {
        let cases = [
            (vec![vec![5, 5]], vec![None, None]),
            (vec![vec![5], vec![5]], vec![None]),
            (vec![vec![9], vec![4]], vec![Some("Old0")]),
            (vec![vec![0, 0], vec![0, 0]], vec![None, None]),
            (
                vec![vec![9, 0, 0], vec![0, 8, 0]],
                vec![Some("Old0"), Some("Old1"), None],
            ),
        ];
        for (weights, expected) in cases {
            let mut before = with_notes();
            before.speakers.clear();
            before.utterances.clear();
            let mut now = before.clone();
            now.speakers = (0..expected.len())
                .map(|j| Speaker::new(format!("p{j}")))
                .collect();
            for (i, row) in weights.iter().enumerate() {
                let id = format!("old{i}");
                let mut speaker = Speaker::new(&id);
                speaker.name = Some(format!("Old{i}"));
                before.speakers.push(speaker);
                let start = i as u64 * 100;
                before.utterances.push(Utterance {
                    start_ms: start,
                    end_ms: start + 100,
                    speaker: id,
                    text: "x".into(),
                });
                for (j, &weight) in row.iter().enumerate() {
                    now.utterances.push(Utterance {
                        start_ms: start,
                        end_ms: start + weight,
                        speaker: format!("p{j}"),
                        text: "x".into(),
                    });
                }
            }
            now.carry_names(&before);
            assert_eq!(
                now.speakers
                    .iter()
                    .map(|s| s.name.as_deref())
                    .collect::<Vec<_>>(),
                expected,
                "{weights:?}"
            );
        }
        let mut before = with_notes();
        before.speakers = vec![Speaker::new(YOU), Speaker::new("p1")];
        before.rename(YOU, "Old self");
        before.rename("p1", "Old remote");
        before.utterances = vec![Utterance {
            start_ms: 0,
            end_ms: 100,
            speaker: "p1".into(),
            text: "x".into(),
        }];
        let mut now = before.clone();
        now.rename(YOU, "Current self");
        now.rename("p1", "Current remote");
        now.carry_names(&before);
        assert_eq!(now.label(YOU), "Current self");
        assert_eq!(now.label("p1"), "Current remote");
    }

    #[test]
    fn assignment_matches_exhaustive_small_matrices() {
        fn exhaustive(
            w: &[Vec<u64>],
            row: usize,
            used: usize,
            excluded: Option<(usize, usize)>,
        ) -> u128 {
            if row == w.len() {
                return 0;
            }
            let mut best = exhaustive(w, row + 1, used, excluded);
            for j in 0..w[row].len() {
                if used & (1 << j) == 0 && excluded != Some((row, j)) {
                    best = best
                        .max(w[row][j] as u128 + exhaustive(w, row + 1, used | (1 << j), excluded));
                }
            }
            best
        }
        assert_eq!(name_assignment(&[], None), (0, vec![]));
        assert_eq!(name_assignment(&[vec![]], None), (0, vec![None]));
        for (rows, cols, radix) in [(3, 3, 2usize), (2, 3, 3), (3, 2, 3)] {
            for bits in 0..radix.pow(rows * cols) {
                let mut value = bits;
                let w: Vec<Vec<u64>> = (0..rows)
                    .map(|_| {
                        (0..cols)
                            .map(|_| {
                                let weight = value % radix;
                                value /= radix;
                                weight as u64
                            })
                            .collect()
                    })
                    .collect();
                let (score, selected) = name_assignment(&w, None);
                assert_eq!(score, exhaustive(&w, 0, 0, None));
                for (i, j) in selected.into_iter().enumerate() {
                    if let Some(j) = j {
                        assert_eq!(
                            name_assignment(&w, Some((i, j))).0,
                            exhaustive(&w, 0, 0, Some((i, j)))
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn name_collisions_use_the_best_joint_assignment() {
        let utterance = |speaker: &str, start_ms, end_ms| Utterance {
            speaker: speaker.into(),
            start_ms,
            end_ms,
            text: "hello".into(),
        };
        for reverse in [true, false] {
            for named in [false, true] {
                let mut previous = with_notes();
                previous.speakers = vec![Speaker::new("p1"), Speaker::new("p2")];
                previous.rename("p1", "Maya");
                previous.rename("p2", "Theo");
                previous.utterances =
                    vec![utterance("p1", 0, 10_000), utterance("p2", 10_000, 19_000)];
                if reverse {
                    previous.speakers.reverse();
                }
                let mut now = with_notes();
                now.speakers = vec![Speaker::new("p1"), Speaker::new("p2")];
                now.utterances = vec![
                    utterance("p1", 0, 6_000),
                    utterance("p2", 6_000, 10_000),
                    utterance("p1", 10_000, 19_000),
                ];
                if named {
                    now.rename("p1", "Existing");
                }
                now.carry_names(&previous);
                assert_eq!(
                    now.label("p1"),
                    if named { "Existing" } else { "Theo" },
                    "reverse={reverse}, {:?}",
                    now.speakers
                );
                assert_eq!(now.label("p2"), "Maya");
                let lines = crate::notes::transcript_lines(&now);
                assert!(lines[0].contains(if named {
                    "Existing: hello"
                } else {
                    "Theo: hello"
                }));
                assert!(lines[1].contains("Maya: hello"));
            }
        }
    }

    #[test]
    fn names_follow_the_voice_that_spoke_at_the_same_time() {
        let utt = |s: u64, speaker: &str| Utterance {
            start_ms: s,
            end_ms: s + 1_000,
            speaker: speaker.into(),
            text: "x".into(),
        };
        let mut before = with_notes();
        before.utterances = vec![utt(0, "p1"), utt(5_000, "p2")];
        before.speakers = vec![Speaker::new("you"), Speaker::new("p1"), Speaker::new("p2")];
        before.rename("p1", "Maya");
        before.rename("p2", "Theo");
        before.rename("you", "Sam");
        let mut now = with_notes();
        now.notes = None;
        now.speakers = vec![Speaker::new("you"), Speaker::new("p1"), Speaker::new("p2")];
        // Diarized again: the voices are numbered the other way round.
        now.utterances = vec![utt(0, "p2"), utt(5_000, "p1")];
        now.carry_names(&before);
        assert_eq!(now.label("p2"), "Maya");
        assert_eq!(now.label("p1"), "Theo");
        assert_eq!(now.label("you"), "Sam");
    }

    #[test]
    fn ticking_an_action_item_updates_the_markdown() {
        let mut m = with_notes();
        assert!(m.set_action_done(1, true));
        let notes = m.notes.as_ref().unwrap();
        assert!(notes.action_items[1].done);
        assert!(notes.markdown.contains("- [x] **Person 10**"));
        assert!(notes.markdown.contains("- [ ] **Person 1**: Ship it"));
        assert!(!m.set_action_done(5, true));
    }

    #[test]
    fn labels_fall_back_to_you_others_and_person_n() {
        assert_eq!(Speaker::new("you").label(), "You");
        assert_eq!(Speaker::new("others").label(), "Others");
        assert_eq!(Speaker::new("p3").label(), "Person 3");
        let mut named = Speaker::new("p1");
        named.name = Some("  Priya ".into());
        assert_eq!(named.label(), "Priya");
        named.name = Some("   ".into());
        assert_eq!(named.label(), "Person 1");
    }

    #[test]
    fn rename_sets_and_clears() {
        let mut m = Meeting {
            version: VERSION,
            title: None,
            app: None,
            duration_ms: 0,
            speakers: vec![Speaker::new("you"), Speaker::new("p1")],
            utterances: vec![],
            echo_dropped: 0,
            voices_split: true,
            notes: None,
            notes_state: NotesState::None,
        };
        assert!(m.rename("p1", "Ben"));
        assert_eq!(m.label("p1"), "Ben");
        assert!(m.rename("p1", ""));
        assert_eq!(m.label("p1"), "Person 1");
        assert!(!m.rename("p9", "X"));
        let back = Meeting::from_json(&m.to_json()).unwrap();
        assert_eq!(back, m);
    }

    #[test]
    fn notes_state_round_trips_with_a_tag() {
        let s = NotesState::Failed {
            message: "No model provider".into(),
        };
        let json = serde_json::to_string(&s).unwrap();
        assert_eq!(json, r#"{"state":"failed","message":"No model provider"}"#);
        assert_eq!(serde_json::from_str::<NotesState>(&json).unwrap(), s);
    }
}
