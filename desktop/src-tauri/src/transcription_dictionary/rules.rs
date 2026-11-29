//! The dictionary's rules, with no Tauri or serde in them so they can be
//! tested anywhere: cleaning what the user typed, the phrases handed to Apple
//! Speech, and the spelling pass over a finished transcript.
//!
//! The spelling pass is plain string matching, not a model. It does two
//! things and nothing else:
//! - a "sounds like" alias is replaced by its word ("clippy" → "Clipy",
//!   "code wright" → "Codewright"), across segment boundaries;
//! - the word itself, matched ignoring case, is written the way the user
//!   typed it ("clipy" → "Clipy").
//!
//! It never guesses. A spelling that is merely close to a word is left alone;
//! only what the user listed changes.

use std::collections::HashMap;

/// Most words a dictionary holds.
pub const MAX_ENTRIES: usize = 200;
/// Longest word or alias, in characters.
pub const MAX_CHARS: usize = 64;
/// Most "sounds like" spellings per word.
pub const MAX_ALIASES: usize = 8;
/// Apple documents its contextual strings as up to 100 phrases; past that it
/// gives no guarantee they are used, so only the first 100 words are sent.
pub const MAX_CONTEXT_STRINGS: usize = 100;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    pub word: String,
    pub sounds_like: Vec<String>,
}

/// What the spelling pass made of the segments: each output segment covers
/// input segments `first..=last` (more than one when an alias spanned them).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub first: usize,
    pub last: usize,
    pub text: String,
    pub changed: bool,
}

fn tidy(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn check(value: &str) -> Result<(), String> {
    if value.chars().count() > MAX_CHARS {
        return Err(format!("“{value}” is longer than {MAX_CHARS} characters."));
    }
    if value.chars().any(char::is_control) {
        return Err("Words cannot contain control characters.".into());
    }
    if !value.chars().any(char::is_alphanumeric) {
        return Err(format!("“{value}” has no letters or numbers."));
    }
    Ok(())
}

/// Tidies what the user typed: whitespace collapsed, blanks dropped, the same
/// word listed twice merged into the first. Refuses a list Apple or the
/// spelling pass could not use as the user meant it.
pub fn clean(entries: Vec<Entry>) -> Result<Vec<Entry>, String> {
    let mut out: Vec<Entry> = Vec::new();
    // Lowercased alias → the word it belongs to, to refuse one alias on two
    // different words (which word would it become?).
    let mut alias_owner: HashMap<String, String> = HashMap::new();
    for entry in entries {
        let word = tidy(&entry.word);
        if word.is_empty() {
            continue;
        }
        check(&word)?;
        let index = match out
            .iter()
            .position(|e| e.word.to_lowercase() == word.to_lowercase())
        {
            Some(index) => index,
            None => {
                out.push(Entry {
                    word: word.clone(),
                    sounds_like: Vec::new(),
                });
                out.len() - 1
            }
        };
        for alias in entry.sounds_like {
            let alias = tidy(&alias);
            if alias.is_empty() || alias.to_lowercase() == out[index].word.to_lowercase() {
                continue;
            }
            check(&alias)?;
            let key = alias.to_lowercase();
            if let Some(owner) = alias_owner.get(&key) {
                if owner.to_lowercase() != out[index].word.to_lowercase() {
                    return Err(format!(
                        "“{alias}” is listed under both {owner} and {}.",
                        out[index].word
                    ));
                }
                continue;
            }
            alias_owner.insert(key, out[index].word.clone());
            out[index].sounds_like.push(alias);
        }
        if out[index].sounds_like.len() > MAX_ALIASES {
            return Err(format!(
                "{} has more than {MAX_ALIASES} “sounds like” spellings.",
                out[index].word
            ));
        }
    }
    // A word typed as another word's alias would loop between the two.
    for entry in &out {
        if let Some(owner) = alias_owner.get(&entry.word.to_lowercase()) {
            return Err(format!(
                "{} is a word and also a “sounds like” spelling of {owner}.",
                entry.word
            ));
        }
    }
    if out.len() > MAX_ENTRIES {
        return Err(format!("The dictionary holds up to {MAX_ENTRIES} words."));
    }
    Ok(out)
}

/// The phrases handed to Apple Speech: the words as spelled, in list order,
/// at most `MAX_CONTEXT_STRINGS`. Aliases are not sent; they are the wrong
/// spellings.
pub fn contextual_strings(entries: &[Entry]) -> Vec<String> {
    entries
        .iter()
        .take(MAX_CONTEXT_STRINGS)
        .map(|entry| entry.word.clone())
        .collect()
}

/// A transcript word split into the punctuation around it and the word.
#[derive(Debug)]
struct Token {
    segment: usize,
    lead: String,
    core: String,
    /// "'s" or "’s" kept off the end of the core, so "clippy's" matches.
    possessive: String,
    trail: String,
}

fn split_token(segment: usize, raw: &str) -> Token {
    let start = raw.find(|c: char| c.is_alphanumeric()).unwrap_or(raw.len());
    let end = raw
        .rfind(|c: char| c.is_alphanumeric())
        .map(|i| i + raw[i..].chars().next().map_or(1, char::len_utf8))
        .unwrap_or(start)
        .max(start);
    let mut core = raw[start..end].to_string();
    let mut possessive = String::new();
    for suffix in ["'s", "’s", "'S", "’S"] {
        if core.len() > suffix.len() && core.ends_with(suffix) {
            possessive = core[core.len() - suffix.len()..].to_string();
            core.truncate(core.len() - suffix.len());
            break;
        }
    }
    Token {
        segment,
        lead: raw[..start].to_string(),
        core,
        possessive,
        trail: raw[end..].to_string(),
    }
}

/// One word of a spelling to look for.
struct PatternToken {
    /// The word without any "'s", lowercased.
    core: String,
    /// The spelling itself ends in "'s" ("McDonald's"), so a transcript word
    /// without one ("old mcdonald") is not a match.
    possessive: bool,
}

/// One spelling to look for and the word it becomes.
struct Pattern<'a> {
    tokens: Vec<PatternToken>,
    replacement: &'a str,
}

/// Whether `value` ends in "'s" the way `split_token` would split it off.
fn ends_with_possessive(value: &str) -> bool {
    !split_token(0, value).possessive.is_empty()
}

/// Pattern words are compared with the transcript word's core. A pattern
/// whose own words carry punctuation inside the letters ("node.js") still
/// works, since the core keeps inner punctuation; one with punctuation at the
/// edges ("C++") is skipped, because its core ("c") would match every "c". A
/// word ending in "'s" ("McDonald's", "Let's Encrypt") is kept, and only
/// matches a transcript word that also ends in "'s".
fn pattern_tokens(value: &str) -> Option<Vec<PatternToken>> {
    let mut tokens = Vec::new();
    for raw in value.split_whitespace() {
        let token = split_token(0, raw);
        if !token.lead.is_empty() || !token.trail.is_empty() {
            return None;
        }
        tokens.push(PatternToken {
            core: token.core.to_lowercase(),
            possessive: !token.possessive.is_empty(),
        });
    }
    (!tokens.is_empty()).then_some(tokens)
}

/// Applies the dictionary to the segments' texts, in order. Returns `None`
/// when nothing changed, so the caller can leave its transcript untouched.
pub fn correct(segments: &[&str], entries: &[Entry]) -> Option<Vec<Group>> {
    if entries.is_empty() || segments.is_empty() {
        return None;
    }
    let mut by_first: HashMap<String, Vec<Pattern>> = HashMap::new();
    for entry in entries {
        for spelling in std::iter::once(&entry.word).chain(entry.sounds_like.iter()) {
            if let Some(tokens) = pattern_tokens(spelling) {
                by_first
                    .entry(tokens[0].core.clone())
                    .or_default()
                    .push(Pattern {
                        tokens,
                        replacement: &entry.word,
                    });
            }
        }
    }
    // Longest first, so "code wright" wins over a shorter "code".
    for patterns in by_first.values_mut() {
        patterns.sort_by_key(|p| std::cmp::Reverse(p.tokens.len()));
    }

    let mut tokens: Vec<Token> = Vec::new();
    for (index, segment) in segments.iter().enumerate() {
        for raw in segment.split_whitespace() {
            tokens.push(split_token(index, raw));
        }
    }
    let lower: Vec<String> = tokens.iter().map(|t| t.core.to_lowercase()).collect();

    // Rebuilt text per token; `None` drops the token (it was folded into the
    // first token of a multi-word match).
    let mut rebuilt: Vec<Option<String>> = Vec::with_capacity(tokens.len());
    let mut changed_segment = vec![false; segments.len()];
    // merge_into_previous[s]: segment s joins the group of segment s - 1.
    let mut merge_into_previous = vec![false; segments.len()];
    let mut i = 0;
    while i < tokens.len() {
        let found = by_first.get(&lower[i]).and_then(|patterns| {
            patterns.iter().find(|p| {
                let n = p.tokens.len();
                i + n <= tokens.len()
                    && p.tokens.iter().zip(&lower[i..i + n]).all(|(a, b)| a.core == *b)
                    // A word inside the run has an "'s" only where the
                    // spelling has one ("let's encrypt"), and no punctuation
                    // after it ("code, wright" is not "code wright").
                    && p.tokens[..n - 1]
                        .iter()
                        .zip(&tokens[i..i + n - 1])
                        .all(|(a, t)| a.possessive == !t.possessive.is_empty() && t.trail.is_empty())
                    // The last word may carry an "'s" the spelling lacks
                    // ("clippy's"), but not lack one the spelling has.
                    && (!p.tokens[n - 1].possessive || !tokens[i + n - 1].possessive.is_empty())
                    && tokens[i + 1..i + n].iter().all(|t| t.lead.is_empty())
            })
        });
        let Some(pattern) = found else {
            let t = &tokens[i];
            rebuilt.push(Some(format!(
                "{}{}{}{}",
                t.lead, t.core, t.possessive, t.trail
            )));
            i += 1;
            continue;
        };
        let n = pattern.tokens.len();
        let first = &tokens[i];
        let last = &tokens[i + n - 1];
        // The transcript's own "'s" is carried over unless the word already
        // ends in one ("McDonald's").
        let possessive = if ends_with_possessive(pattern.replacement) {
            ""
        } else {
            last.possessive.as_str()
        };
        let replacement = format!(
            "{}{}{}{}",
            first.lead, pattern.replacement, possessive, last.trail
        );
        let original: Vec<String> = tokens[i..i + n]
            .iter()
            .map(|t| format!("{}{}{}{}", t.lead, t.core, t.possessive, t.trail))
            .collect();
        if original.join(" ") != replacement || first.segment != last.segment {
            for t in &tokens[i..i + n] {
                changed_segment[t.segment] = true;
            }
        }
        merge_into_previous[first.segment + 1..=last.segment].fill(true);
        rebuilt.push(Some(replacement));
        rebuilt.extend(std::iter::repeat_with(|| None).take(n - 1));
        i += n;
    }

    if !changed_segment.iter().any(|&c| c) {
        return None;
    }

    let mut words_by_segment: Vec<Vec<String>> = vec![Vec::new(); segments.len()];
    for (token, text) in tokens.iter().zip(rebuilt) {
        if let Some(text) = text {
            words_by_segment[token.segment].push(text);
        }
    }
    let mut groups: Vec<Group> = Vec::new();
    for (index, segment) in segments.iter().enumerate() {
        let joins = merge_into_previous[index] && !groups.is_empty();
        let changed = changed_segment[index];
        let words = std::mem::take(&mut words_by_segment[index]);
        if joins {
            let group = groups.last_mut().expect("checked non-empty");
            group.last = index;
            group.changed = true;
            if !words.is_empty() {
                if !group.text.is_empty() {
                    group.text.push(' ');
                }
                group.text.push_str(&words.join(" "));
            }
            continue;
        }
        groups.push(Group {
            first: index,
            last: index,
            // An untouched segment keeps its text byte for byte.
            text: if changed {
                words.join(" ")
            } else {
                (*segment).to_string()
            },
            changed,
        });
    }
    Some(groups)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(word: &str, aliases: &[&str]) -> Entry {
        Entry {
            word: word.into(),
            sounds_like: aliases.iter().map(|a| a.to_string()).collect(),
        }
    }

    fn seg(text: &str) -> &str {
        text
    }

    fn texts(groups: &[Group]) -> Vec<&str> {
        groups.iter().map(|g| g.text.as_str()).collect()
    }

    #[test]
    fn clean_tidies_merges_and_drops_blanks() {
        let cleaned = clean(vec![
            entry("  Clipy ", &["clippy", " clippy ", "Clipy", ""]),
            entry("", &["ignored"]),
            entry("clipy", &["klippy"]),
            entry("Code  Wright", &[]),
        ])
        .unwrap();
        assert_eq!(
            cleaned,
            vec![
                entry("Clipy", &["clippy", "klippy"]),
                entry("Code Wright", &[])
            ]
        );
    }

    #[test]
    fn clean_refuses_one_alias_on_two_words() {
        let err = clean(vec![
            entry("Clipy", &["clippy"]),
            entry("Clippie", &["Clippy"]),
        ])
        .unwrap_err();
        assert!(err.contains("both"), "{err}");
    }

    #[test]
    fn clean_refuses_a_word_that_is_also_an_alias() {
        let err = clean(vec![entry("Clipy", &["clippy"]), entry("Clippy", &[])]).unwrap_err();
        assert!(err.contains("also"), "{err}");
    }

    #[test]
    fn clean_enforces_limits() {
        assert!(clean(vec![entry(&"a".repeat(MAX_CHARS + 1), &[])]).is_err());
        assert!(clean(vec![entry("...", &[])]).is_err());
        assert!(clean(vec![entry("tab\u{7}", &[])]).is_err());
        let aliases: Vec<String> = (0..=MAX_ALIASES).map(|i| format!("alias{i}")).collect();
        let refs: Vec<&str> = aliases.iter().map(String::as_str).collect();
        assert!(clean(vec![entry("Word", &refs)]).is_err());
        let many: Vec<Entry> = (0..=MAX_ENTRIES)
            .map(|i| entry(&format!("word{i}"), &[]))
            .collect();
        assert!(clean(many).is_err());
    }

    #[test]
    fn contextual_strings_are_the_words_capped() {
        let many: Vec<Entry> = (0..150)
            .map(|i| entry(&format!("word{i}"), &["x"]))
            .collect();
        let strings = contextual_strings(&many);
        assert_eq!(strings.len(), MAX_CONTEXT_STRINGS);
        assert_eq!(strings[0], "word0");
    }

    #[test]
    fn nothing_to_do_returns_none() {
        let segments = vec![seg("hello"), seg("world")];
        assert_eq!(correct(&segments, &[]), None);
        assert_eq!(correct(&segments, &[entry("Clipy", &["clippy"])]), None);
        // Already spelled right: untouched.
        assert_eq!(correct(&[seg("Clipy.")], &[entry("Clipy", &[])]), None);
    }

    #[test]
    fn alias_and_case_fixes_keep_punctuation() {
        let entries = [entry("Clipy", &["clippy"])];
        let groups = correct(&[seg("Open clippy's,"), seg("(clipy)")], &entries).unwrap();
        assert_eq!(texts(&groups), vec!["Open Clipy's,", "(Clipy)"]);
        assert!(groups.iter().all(|g| g.changed));
    }

    #[test]
    fn multi_word_alias_merges_word_segments() {
        let entries = [entry("Codewright", &["code wright"])];
        let segments = vec![seg("ask"), seg("Code"), seg("wright."), seg("now")];
        let groups = correct(&segments, &entries).unwrap();
        assert_eq!(texts(&groups), vec!["ask", "Codewright.", "now"]);
        assert_eq!((groups[1].first, groups[1].last), (1, 2));
        assert!(!groups[0].changed && groups[1].changed && !groups[2].changed);
    }

    #[test]
    fn multi_word_alias_inside_one_segment() {
        let entries = [entry("Claude Code", &["cloud code"])];
        let groups = correct(&[seg("open cloud code now")], &entries).unwrap();
        assert_eq!(texts(&groups), vec!["open Claude Code now"]);
    }

    #[test]
    fn punctuation_inside_a_run_blocks_a_match() {
        let entries = [entry("Codewright", &["code wright"])];
        assert_eq!(correct(&[seg("code, wright")], &entries), None);
    }

    #[test]
    fn longest_spelling_wins() {
        let entries = [entry("Code", &[]), entry("Codewright", &["code wright"])];
        let groups = correct(&[seg("code wright and code")], &entries).unwrap();
        assert_eq!(texts(&groups), vec!["Codewright and Code"]);
    }

    #[test]
    fn whole_words_only() {
        let entries = [entry("Clipy", &["clip"])];
        assert_eq!(correct(&[seg("clipboard clips eclipse")], &entries), None);
    }

    #[test]
    fn edge_punctuated_words_are_not_patterns() {
        // "C++" would otherwise turn every "c" into "C++".
        let entries = [entry("C++", &[])];
        assert_eq!(correct(&[seg("plan c is fine")], &entries), None);
        // Inner punctuation is fine.
        let entries = [entry("Node.js", &[])];
        let groups = correct(&[seg("use node.js here")], &entries).unwrap();
        assert_eq!(texts(&groups), vec!["use Node.js here"]);
    }

    #[test]
    fn word_ending_in_apostrophe_s_fixes_case() {
        let entries = clean(vec![entry("Let's Encrypt", &[])]).unwrap();
        let groups = correct(&[seg("renew the let's encrypt cert")], &entries).unwrap();
        assert_eq!(texts(&groups), vec!["renew the Let's Encrypt cert"]);
        let entries = clean(vec![entry("McDonald's", &[])]).unwrap();
        let groups = correct(&[seg("lunch at mcdonald's.")], &entries).unwrap();
        assert_eq!(texts(&groups), vec!["lunch at McDonald's."]);
    }

    #[test]
    fn alias_ending_in_apostrophe_s_applies() {
        let entries = clean(vec![entry("McDonald's", &["mick donald's"])]).unwrap();
        let groups = correct(&[seg("lunch at mick donald's")], &entries).unwrap();
        assert_eq!(texts(&groups), vec!["lunch at McDonald's"]);
        // Across segments, and with a curly apostrophe from the transcript.
        let groups = correct(&[seg("lunch at mick"), seg("donald’s now")], &entries).unwrap();
        assert_eq!(texts(&groups), vec!["lunch at McDonald's now"]);
    }

    #[test]
    fn word_without_the_apostrophe_s_does_not_match_one_with_it() {
        let entries = clean(vec![entry("McDonald's", &["mick donald's"])]).unwrap();
        assert_eq!(correct(&[seg("old mcdonald had a farm")], &entries), None);
        assert_eq!(correct(&[seg("mick donald had a farm")], &entries), None);
        let entries = clean(vec![entry("Let's Encrypt", &[])]).unwrap();
        assert_eq!(
            correct(&[seg("let encrypt"), seg("lets encrypt")], &entries),
            None
        );
    }

    #[test]
    fn apostrophe_s_inside_a_run_must_match_the_spelling() {
        let entries = clean(vec![entry("Let's Encrypt", &[])]).unwrap();
        // "let encrypt's" has the 's on the wrong word.
        assert_eq!(correct(&[seg("let encrypt's")], &entries), None);
        // Punctuation inside the run still blocks a match.
        assert_eq!(correct(&[seg("let's, encrypt")], &entries), None);
    }

    #[test]
    fn apostrophe_s_is_not_doubled() {
        // The word already ends in 's: the transcript's 's is part of the match.
        let entries = clean(vec![entry("Macy's", &["macys"])]).unwrap();
        let groups = correct(&[seg("macy's and macys.")], &entries).unwrap();
        assert_eq!(texts(&groups), vec!["Macy's and Macy's."]);
        // The alias has an 's the word does not: it is kept, as for any alias.
        let entries = clean(vec![entry("McDonald", &["mick donald"])]).unwrap();
        let groups = correct(&[seg("mick donald's")], &entries).unwrap();
        assert_eq!(texts(&groups), vec!["McDonald's"]);
    }

    #[test]
    fn already_right_apostrophe_s_is_untouched() {
        let entries = clean(vec![entry("Let's Encrypt", &[])]).unwrap();
        assert_eq!(correct(&[seg("renew Let's Encrypt.")], &entries), None);
    }

    #[test]
    fn unicode_words_match_ignoring_case() {
        let entries = [entry("Ångström", &["ongstrom"])];
        let groups = correct(&[seg("ÅNGSTRÖM and ongstrom")], &entries).unwrap();
        assert_eq!(texts(&groups), vec!["Ångström and Ångström"]);
    }

    #[test]
    fn untouched_segments_keep_their_exact_text() {
        let entries = [entry("Clipy", &["clippy"])];
        let groups = correct(&[seg("  spaced   out "), seg("clippy")], &entries).unwrap();
        assert_eq!(groups[0].text, "  spaced   out ");
        assert_eq!(groups[1].text, "Clipy");
    }
}
