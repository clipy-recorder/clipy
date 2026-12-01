//! Words for comparing text: lowercased, split on anything but letters and
//! digits, common words dropped, a plural `s` folded away.

use std::collections::HashSet;

const STOP: &[&str] = &[
    "a", "about", "after", "again", "all", "also", "am", "an", "and", "any", "are", "as", "at",
    "be", "because", "been", "before", "being", "but", "by", "can", "could", "did", "do", "does",
    "doing", "don", "done", "for", "from", "get", "got", "had", "has", "have", "having", "he",
    "her", "here", "him", "his", "how", "i", "if", "in", "into", "is", "it", "its", "just", "know",
    "let", "like", "ll", "me", "more", "my", "no", "not", "now", "of", "off", "ok", "okay", "on",
    "one", "or", "our", "out", "over", "re", "really", "right", "s", "said", "say", "she",
    "should", "so", "some", "such", "t", "than", "that", "the", "their", "them", "then", "there",
    "these", "they", "think", "this", "those", "through", "to", "too", "uh", "um", "up", "us",
    "ve", "very", "was", "way", "we", "well", "were", "what", "when", "where", "which", "who",
    "why", "will", "with", "would", "yeah", "yes", "you", "your",
];

fn stop() -> &'static HashSet<&'static str> {
    use std::sync::OnceLock;
    static SET: OnceLock<HashSet<&'static str>> = OnceLock::new();
    SET.get_or_init(|| STOP.iter().copied().collect())
}

/// Every word, lowercased, in order (common words included).
pub(crate) fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| w.to_lowercase())
        .collect()
}

/// The content words: no common words, no single letters, plural folded.
pub(crate) fn content_words(text: &str) -> Vec<String> {
    words(text)
        .into_iter()
        .filter(|w| w.chars().count() > 1 && !stop().contains(w.as_str()))
        .map(|w| fold(&w))
        .collect()
}

fn fold(word: &str) -> String {
    if word.len() > 3 && word.ends_with('s') && !word.ends_with("ss") {
        word[..word.len() - 1].to_string()
    } else {
        word.to_string()
    }
}

/// The share of `a`'s distinct content words that are also in `b`.
pub(crate) fn containment(a: &[String], b: &HashSet<&str>) -> (usize, f64) {
    let distinct: HashSet<&str> = a.iter().map(String::as_str).collect();
    if distinct.is_empty() {
        return (0, 0.0);
    }
    let shared = distinct.iter().filter(|w| b.contains(*w)).count();
    (shared, shared as f64 / distinct.len() as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_words_drop_filler_and_fold_plurals() {
        assert_eq!(
            content_words("Okay, so the Dashboards are loading slowly, um."),
            vec!["dashboard", "loading", "slowly"]
        );
        assert_eq!(content_words("Class pass"), vec!["class", "pass"]);
    }

    #[test]
    fn containment_counts_distinct_words() {
        let a = content_words("pricing pricing launch");
        let b: HashSet<&str> = ["pricing"].into_iter().collect();
        assert_eq!(containment(&a, &b), (1, 0.5));
    }
}
