use anyhow::Result;
use parking_lot::Mutex;
use serde::{de::DeserializeOwned, Serialize};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::{Arc, LazyLock},
    time::UNIX_EPOCH,
};
use tauri::{AppHandle, Manager};

const MAX_RESULTS: usize = 100;
const MAX_QUERY_CHARS: usize = 512;
const SNIPPET_CONTEXT_CHARS: usize = 60;
const MAX_SNIPPET_CHARS: usize = 180;
static PUNCTUATION: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"\p{Punctuation}+").expect("valid Unicode punctuation regex")
});

#[derive(Clone, Debug, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchType {
    Title,
    Description,
    Metadata,
    KeyMoment,
    Transcript,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResult {
    pub recording_id: String,
    pub recording_title: String,
    pub match_type: MatchType,
    pub matched_text: String,
    pub snippet: String,
    pub timestamp_ms: Option<u64>,
    pub relevance_score: u16,
}

#[derive(Default)]
pub struct SearchState {
    index: Arc<Mutex<SearchIndex>>,
}

#[tauri::command]
pub async fn search_local_recordings(
    app: AppHandle,
    query: String,
) -> Result<Vec<SearchResult>, String> {
    let query = query.trim();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    validate_query(query).map_err(|error| error.to_string())?;
    let query = query.to_owned();

    let root = super::root(&app).map_err(|error| error.to_string())?;
    let index = app.state::<SearchState>().index.clone();
    tauri::async_runtime::spawn_blocking(move || index.lock().search(&root, &query))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())
}

#[derive(Default)]
struct SearchIndex {
    recordings: HashMap<String, IndexedRecording>,
}

struct IndexedRecording {
    display_title: String,
    title: String,
    description: String,
    normalized_title: String,
    normalized_description: String,
    normalized_metadata: String,
    documents: Vec<SearchDocument>,
    signature: RecordingSignature,
}

struct SearchDocument {
    match_type: MatchType,
    text: String,
    normalized_text: String,
    timestamp_ms: Option<u64>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct RecordingSignature {
    details: Option<FileSignature>,
    transcript: Option<FileSignature>,
    frames: Option<FileSignature>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct FileSignature {
    len: u64,
    modified_ns: Option<u128>,
}

impl SearchIndex {
    fn search(&mut self, root: &Path, query: &str) -> Result<Vec<SearchResult>> {
        let query = query.trim();
        validate_query(query)?;
        let normalized_query = normalize(query);
        let terms: Vec<String> = normalized_query
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        if terms.is_empty() {
            return Ok(Vec::new());
        }

        self.refresh(root)?;
        let mut results = Vec::new();
        let mut seen = HashSet::new();

        for (recording_id, recording) in &self.recordings {
            let matches_title = terms
                .iter()
                .all(|term| recording.normalized_title.contains(term));
            let matches_description = terms
                .iter()
                .all(|term| recording.normalized_description.contains(term));

            if !matches_title
                && !matches_description
                && terms
                    .iter()
                    .all(|term| recording.normalized_metadata.contains(term))
            {
                let matched_text = [recording.title.as_str(), recording.description.as_str()]
                    .into_iter()
                    .filter(|text| !text.is_empty())
                    .collect::<Vec<_>>()
                    .join(" — ");
                let score = relevance_score(
                    &MatchType::Metadata,
                    &recording.normalized_metadata,
                    &normalized_query,
                );
                push_result(
                    &mut results,
                    &mut seen,
                    SearchResult {
                        recording_id: recording_id.clone(),
                        recording_title: recording.display_title.clone(),
                        match_type: MatchType::Metadata,
                        snippet: make_snippet(&matched_text, &terms),
                        matched_text,
                        timestamp_ms: None,
                        relevance_score: score,
                    },
                    &recording.normalized_metadata,
                );
            }

            for document in &recording.documents {
                if !terms
                    .iter()
                    .all(|term| document.normalized_text.contains(term))
                {
                    continue;
                }

                let score = relevance_score(
                    &document.match_type,
                    &document.normalized_text,
                    &normalized_query,
                );
                push_result(
                    &mut results,
                    &mut seen,
                    SearchResult {
                        recording_id: recording_id.clone(),
                        recording_title: recording.display_title.clone(),
                        match_type: document.match_type.clone(),
                        matched_text: document.text.clone(),
                        snippet: make_snippet(&document.text, &terms),
                        timestamp_ms: document.timestamp_ms,
                        relevance_score: score,
                    },
                    &document.normalized_text,
                );
            }
        }

        sort_results(&mut results);
        results.truncate(MAX_RESULTS);
        Ok(results)
    }

    fn refresh(&mut self, root: &Path) -> Result<()> {
        let mut discovered = HashSet::new();

        for path in super::recording_directories(root)? {
            let Some(id) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            let directory = match super::directory_in_root(root, id) {
                Ok(directory) if directory == path => directory,
                _ => continue,
            };
            let status_path = directory.join("status.json");
            match status_path.try_exists() {
                Ok(false) => continue,
                Ok(true) => {}
                Err(error) => {
                    tracing::warn!(id, "could not inspect local recording status: {error}");
                    continue;
                }
            }
            let Some(status) = super::read_status(&directory) else {
                tracing::warn!(id, "could not parse local recording status");
                continue;
            };
            if status.id != id {
                tracing::warn!(id, "local recording status ID does not match its directory");
                continue;
            }
            discovered.insert(id.to_owned());

            let signature = RecordingSignature::read(&directory);
            if self
                .recordings
                .get(id)
                .is_some_and(|recording| recording.signature == signature)
            {
                continue;
            }

            let mut recording = read_recording(&directory);
            // If a sidecar changed while it was read, the next query will see
            // a signature mismatch and refresh the potentially partial read.
            recording.signature = signature;
            self.recordings.insert(id.to_owned(), recording);
        }

        self.recordings
            .retain(|recording_id, _| discovered.contains(recording_id));
        Ok(())
    }
}

type DedupKey = (String, MatchType, Option<u64>, String);

fn validate_query(query: &str) -> Result<()> {
    if query.chars().count() > MAX_QUERY_CHARS {
        anyhow::bail!("Search query is too long (maximum {MAX_QUERY_CHARS} characters)");
    }
    Ok(())
}

fn result_dedup_key(result: &SearchResult, normalized_text: &str) -> DedupKey {
    (
        result.recording_id.clone(),
        result.match_type.clone(),
        result.timestamp_ms,
        normalized_text.to_owned(),
    )
}

fn sort_results(results: &mut [SearchResult]) {
    results.sort_by(|left, right| {
        right
            .relevance_score
            .cmp(&left.relevance_score)
            .then_with(|| left.recording_id.cmp(&right.recording_id))
            .then_with(|| left.timestamp_ms.cmp(&right.timestamp_ms))
            .then_with(|| left.matched_text.cmp(&right.matched_text))
    });
}

fn push_result(
    results: &mut Vec<SearchResult>,
    seen: &mut HashSet<DedupKey>,
    result: SearchResult,
    normalized_text: &str,
) {
    if !seen.insert(result_dedup_key(&result, normalized_text)) {
        return;
    }
    results.push(result);

    // Keep both matching results and deduplication keys bounded for common terms.
    if results.len() > MAX_RESULTS * 2 {
        sort_results(results);
        results.truncate(MAX_RESULTS);
        seen.clear();
        seen.extend(results.iter().map(|result| {
            result_dedup_key(result, &normalize(&result.matched_text))
        }));
    }
}

impl RecordingSignature {
    fn read(directory: &Path) -> Self {
        Self {
            details: file_signature(&directory.join("agent-details.json")),
            transcript: file_signature(&directory.join("transcript.json")),
            frames: file_signature(&directory.join("frames.json")),
        }
    }
}

fn file_signature(path: &Path) -> Option<FileSignature> {
    let metadata = match std::fs::metadata(path) {
        Ok(metadata) if metadata.is_file() => metadata,
        Ok(_) => return None,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(error) => {
            tracing::warn!(
                path = %path.display(),
                "could not inspect local search sidecar: {error}"
            );
            return None;
        }
    };
    let modified_ns = match metadata.modified() {
        Ok(modified) => modified
            .duration_since(UNIX_EPOCH)
            .ok()
            .map(|duration| duration.as_nanos()),
        Err(error) => {
            tracing::warn!(
                path = %path.display(),
                "could not read local sidecar timestamp: {error}"
            );
            None
        }
    };
    Some(FileSignature {
        len: metadata.len(),
        modified_ns,
    })
}

fn read_recording(directory: &Path) -> IndexedRecording {
    let details = read_json::<super::AgentDetails>(&directory.join("agent-details.json"))
        .unwrap_or_default();
    let title = details.title.unwrap_or_default().trim().to_owned();
    let description = details
        .description
        .unwrap_or_default()
        .trim()
        .to_owned();
    let normalized_title = normalize(&title);
    let normalized_description = normalize(&description);
    let normalized_metadata = normalize(&format!("{title} {description}"));

    let mut documents = Vec::new();
    if !title.is_empty() {
        documents.push(SearchDocument {
            match_type: MatchType::Title,
            text: title.clone(),
            normalized_text: normalized_title.clone(),
            timestamp_ms: None,
        });
    }
    if !description.is_empty() {
        documents.push(SearchDocument {
            match_type: MatchType::Description,
            text: description.clone(),
            normalized_text: normalized_description.clone(),
            timestamp_ms: None,
        });
    }

    if let Some(transcript) = read_json::<Value>(&directory.join("transcript.json")) {
        if let Some(segments) = transcript["segments"].as_array() {
            for segment in segments {
                let Some(timestamp_ms) = segment["startMs"].as_u64() else {
                    continue;
                };
                let text = segment["text"].as_str().unwrap_or_default().trim();
                if !text.is_empty() {
                    documents.push(SearchDocument {
                        match_type: MatchType::Transcript,
                        text: text.to_owned(),
                        normalized_text: normalize(text),
                        timestamp_ms: Some(timestamp_ms),
                    });
                }
            }
        }
    }

    if let Some(frames) = read_json::<Value>(&directory.join("frames.json")) {
        if let Some(frames) = frames.as_array() {
            for frame in frames {
                let Some(timestamp_ms) = frame["timestampMs"].as_u64() else {
                    continue;
                };
                let text = frame["reason"].as_str().unwrap_or_default().trim();
                if !text.is_empty() {
                    documents.push(SearchDocument {
                        match_type: MatchType::KeyMoment,
                        text: text.to_owned(),
                        normalized_text: normalize(text),
                        timestamp_ms: Some(timestamp_ms),
                    });
                }
            }
        }
    }

    IndexedRecording {
        display_title: if title.is_empty() {
            "Local recording".to_owned()
        } else {
            title.clone()
        },
        title,
        description,
        normalized_title,
        normalized_description,
        normalized_metadata,
        documents,
        signature: RecordingSignature::default(),
    }
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(error) => {
            tracing::warn!(path = %path.display(), "could not read local search sidecar: {error}");
            return None;
        }
    };
    match serde_json::from_slice(&bytes) {
        Ok(value) => Some(value),
        Err(error) => {
            tracing::warn!(path = %path.display(), "could not parse local search sidecar: {error}");
            None
        }
    }
}

fn normalize(text: &str) -> String {
    PUNCTUATION
        .replace_all(text, " ")
        .split_whitespace()
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join(" ")
}

fn relevance_score(
    match_type: &MatchType,
    normalized_text: &str,
    normalized_query: &str,
) -> u16 {
    let exact_phrase = contains_phrase(normalized_text, normalized_query);
    match match_type {
        MatchType::Title if normalized_text == normalized_query => 700,
        MatchType::Title if exact_phrase => 600,
        MatchType::Title => 500,
        MatchType::Description if exact_phrase => 550,
        MatchType::Description => 450,
        MatchType::Metadata if exact_phrase => 550,
        MatchType::Metadata => 450,
        MatchType::KeyMoment if exact_phrase => 400,
        MatchType::KeyMoment => 300,
        MatchType::Transcript if exact_phrase => 200,
        MatchType::Transcript => 100,
    }
}

fn contains_phrase(text: &str, phrase: &str) -> bool {
    format!(" {text} ").contains(&format!(" {phrase} "))
}

fn make_snippet(text: &str, terms: &[String]) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= MAX_SNIPPET_CHARS {
        return text.to_owned();
    }

    let mut anchor = 0;
    let mut byte_offset = 0;
    for token in text.split_whitespace() {
        if terms.iter().any(|term| normalize(token).contains(term)) {
            let relative_offset = text[byte_offset..].find(token).unwrap_or(0);
            anchor = text[..byte_offset + relative_offset].chars().count();
            break;
        }
        let relative_offset = text[byte_offset..].find(token).unwrap_or(0);
        byte_offset += relative_offset + token.len();
    }

    let start = anchor.saturating_sub(SNIPPET_CONTEXT_CHARS);
    let end = (start + MAX_SNIPPET_CHARS).min(chars.len());
    let snippet: String = chars[start..end].iter().collect();
    format!(
        "{}{}{}",
        if start > 0 { "…" } else { "" },
        snippet.trim(),
        if end < chars.len() { "…" } else { "" }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{
        fs,
        path::PathBuf,
        thread,
        time::Duration,
    };
    use tempfile::tempdir;

    const RECORDING_ID: &str = "11111111-1111-4111-8111-111111111111";

    fn recording(root: &Path, id: &str) -> PathBuf {
        let directory = root.join(id);
        fs::create_dir_all(&directory).unwrap();
        fs::write(
            directory.join("status.json"),
            serde_json::to_vec(&json!({
                "id": id,
                "stage": "ready",
                "message": "",
                "directory": directory,
                "arec_path": null,
                "updated_at_ms": 1,
                "bytes": 0,
                "kept": false,
                "expires_at_ms": null,
                "arec_copied": false
            }))
            .unwrap(),
        )
        .unwrap();
        directory
    }

    fn write_json(path: &Path, value: &Value) {
        fs::write(path, serde_json::to_vec(value).unwrap()).unwrap();
    }

    fn search(root: &Path, query: &str) -> Vec<SearchResult> {
        SearchIndex::default().search(root, query).unwrap()
    }

    #[test]
    fn matches_case_insensitively_and_trims_whitespace() {
        let root = tempdir().unwrap();
        let directory = recording(root.path(), RECORDING_ID);
        write_json(
            &directory.join("agent-details.json"),
            &json!({"title": "Project ALPHA"}),
        );

        let results = search(root.path(), "  alpha  ");
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].match_type, MatchType::Title);
    }

    #[test]
    fn empty_query_does_not_scan_the_library() {
        let root = tempdir().unwrap();
        let not_a_directory = root.path().join("file");
        fs::write(&not_a_directory, b"").unwrap();

        assert!(SearchIndex::default()
            .search(&not_a_directory, " \t ")
            .unwrap()
            .is_empty());
    }

    #[test]
    fn rejects_queries_that_exceed_the_character_limit() {
        let not_a_directory = PathBuf::from("not-a-recording-library");
        let query = "界".repeat(MAX_QUERY_CHARS + 1);
        let error = SearchIndex::default()
            .search(&not_a_directory, &query)
            .unwrap_err();
        assert!(error.to_string().contains("maximum 512 characters"));
    }

    #[test]
    fn rejects_recording_ids_that_could_escape_the_recordings_root() {
        let root = tempdir().unwrap();
        for id in ["../outside", r"..\outside", "/outside", ""] {
            assert!(super::super::directory_in_root(root.path(), id).is_err());
        }
    }

    #[test]
    fn requires_all_search_terms_in_a_match() {
        let root = tempdir().unwrap();
        let directory = recording(root.path(), RECORDING_ID);
        write_json(
            &directory.join("agent-details.json"),
            &json!({"title": "Alpha investigation"}),
        );

        assert_eq!(search(root.path(), "alpha investigation").len(), 1);
        assert!(search(root.path(), "alpha missing").is_empty());
    }

    #[test]
    fn searches_recording_descriptions() {
        let root = tempdir().unwrap();
        let directory = recording(root.path(), RECORDING_ID);
        write_json(
            &directory.join("agent-details.json"),
            &json!({
                "title": "Weekly review",
                "description": "Investigate the unexpected timeout"
            }),
        );

        let results = search(root.path(), "unexpected timeout");
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].match_type, MatchType::Description);
        assert_eq!(results[0].relevance_score, 550);
    }

    #[test]
    fn ignores_punctuation_when_matching_and_preserves_phrase_ranking() {
        let root = tempdir().unwrap();
        let directory = recording(root.path(), RECORDING_ID);
        write_json(
            &directory.join("transcript.json"),
            &json!({"segments": [
                {"startMs": 321, "text": "Save, button pressed."}
            ]}),
        );

        let results = search(root.path(), "save button");
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].match_type, MatchType::Transcript);
        assert_eq!(results[0].timestamp_ms, Some(321));
        assert_eq!(results[0].relevance_score, 200);
    }

    #[test]
    fn matches_unicode_letters_and_punctuation_without_stripping_marks() {
        let root = tempdir().unwrap();
        let directory = recording(root.path(), RECORDING_ID);
        write_json(
            &directory.join("transcript.json"),
            &json!({"segments": [
                {"startMs": 42, "text": "日本語、テストを確認"},
                {"startMs": 84, "text": "Cafe\u{301} is open"}
            ]}),
        );

        let cjk_results = search(root.path(), "日本語 テスト");
        assert_eq!(cjk_results.len(), 1);
        assert_eq!(cjk_results[0].timestamp_ms, Some(42));
        let combining_mark_results = search(root.path(), "cafe\u{301}");
        assert_eq!(combining_mark_results.len(), 1);
        assert_eq!(combining_mark_results[0].timestamp_ms, Some(84));
    }

    #[test]
    fn matches_multiple_metadata_terms_across_title_and_description() {
        let root = tempdir().unwrap();
        let directory = recording(root.path(), RECORDING_ID);
        write_json(
            &directory.join("agent-details.json"),
            &json!({
                "title": "Project Alpha",
                "description": "Database migration discussion"
            }),
        );

        let results = search(root.path(), "alpha migration");
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].match_type, MatchType::Metadata);
        assert_eq!(results[0].timestamp_ms, None);
        assert!(results[0].matched_text.contains("Project Alpha"));
        assert!(results[0]
            .matched_text
            .contains("Database migration discussion"));
    }

    #[test]
    fn matches_multiple_transcript_terms_within_one_segment() {
        let root = tempdir().unwrap();
        let directory = recording(root.path(), RECORDING_ID);
        write_json(
            &directory.join("transcript.json"),
            &json!({"segments": [
                {"startMs": 123, "text": "Database migration completed successfully"}
            ]}),
        );

        let results = search(root.path(), "database migration");
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].match_type, MatchType::Transcript);
        assert_eq!(results[0].timestamp_ms, Some(123));
    }

    #[test]
    fn does_not_combine_transcript_terms_from_separate_segments() {
        let root = tempdir().unwrap();
        let directory = recording(root.path(), RECORDING_ID);
        write_json(
            &directory.join("transcript.json"),
            &json!({"segments": [
                {"startMs": 123, "text": "Database records were checked"},
                {"startMs": 456, "text": "Migration begins tomorrow"}
            ]}),
        );

        assert!(search(root.path(), "database migration").is_empty());
    }

    #[test]
    fn ranks_exact_titles_above_other_matches() {
        let root = tempdir().unwrap();
        let exact_title = recording(root.path(), RECORDING_ID);
        write_json(
            &exact_title.join("agent-details.json"),
            &json!({"title": "Release notes"}),
        );
        write_json(
            &exact_title.join("transcript.json"),
            &json!({"segments": [{"startMs": 900, "text": "release notes discussed"}]}),
        );
        let phrase_title = recording(
            root.path(),
            "22222222-2222-4222-8222-222222222222",
        );
        write_json(
            &phrase_title.join("agent-details.json"),
            &json!({"title": "Release notes review"}),
        );

        let results = search(root.path(), "release notes");
        assert_eq!(results[0].recording_id, RECORDING_ID);
        assert_eq!(results[0].match_type, MatchType::Title);
        assert_eq!(results[0].relevance_score, 700);
        assert!(results
            .iter()
            .any(|result| result.match_type == MatchType::Transcript));
    }

    #[test]
    fn phrase_matches_rank_above_term_only_moment_and_transcript_matches() {
        let root = tempdir().unwrap();
        let directory = recording(root.path(), RECORDING_ID);
        write_json(
            &directory.join("frames.json"),
            &json!([
                {"timestampMs": 1, "reason": "The save button is visible"},
                {"timestampMs": 2, "reason": "Save before pressing the button"}
            ]),
        );
        write_json(
            &directory.join("transcript.json"),
            &json!({"segments": [
                {"startMs": 3, "text": "Click the save button now"},
                {"startMs": 4, "text": "Save, then later press the button"}
            ]}),
        );

        let results = search(root.path(), "save button");
        let moment_scores: Vec<_> = results
            .iter()
            .filter(|result| result.match_type == MatchType::KeyMoment)
            .map(|result| result.relevance_score)
            .collect();
        let transcript_scores: Vec<_> = results
            .iter()
            .filter(|result| result.match_type == MatchType::Transcript)
            .map(|result| result.relevance_score)
            .collect();
        assert_eq!(moment_scores, vec![400, 300]);
        assert_eq!(transcript_scores, vec![200, 100]);
    }

    #[test]
    fn returns_transcript_and_moment_timestamps() {
        let root = tempdir().unwrap();
        let directory = recording(root.path(), RECORDING_ID);
        write_json(
            &directory.join("transcript.json"),
            &json!({"segments": [{"startMs": 1234, "endMs": 1500, "text": "A useful passage"}]}),
        );
        write_json(
            &directory.join("frames.json"),
            &json!([{"timestampMs": 2345, "reason": "Useful visual change"}]),
        );

        let transcript = search(root.path(), "passage");
        assert_eq!(transcript[0].match_type, MatchType::Transcript);
        assert_eq!(transcript[0].timestamp_ms, Some(1234));
        let moment = search(root.path(), "visual");
        assert_eq!(moment[0].match_type, MatchType::KeyMoment);
        assert_eq!(moment[0].timestamp_ms, Some(2345));
    }

    #[test]
    fn creates_a_contextual_snippet_around_a_late_match() {
        let root = tempdir().unwrap();
        let directory = recording(root.path(), RECORDING_ID);
        let text = format!("{} decisive passage {}", "before ".repeat(45), "after ".repeat(45));
        write_json(
            &directory.join("transcript.json"),
            &json!({"segments": [{"startMs": 10, "text": text}]}),
        );

        let result = &search(root.path(), "decisive")[0];
        assert!(result.snippet.contains("decisive"));
        assert!(result.snippet.starts_with('…'));
        assert!(result.snippet.ends_with('…'));
        assert!(result.snippet.chars().count() <= MAX_SNIPPET_CHARS + 2);
    }

    #[test]
    fn snippet_boundaries_remain_valid_near_multibyte_matches() {
        let root = tempdir().unwrap();
        let directory = recording(root.path(), RECORDING_ID);
        let text = format!("{}café {}", "界".repeat(170), "終".repeat(150));
        write_json(
            &directory.join("transcript.json"),
            &json!({"segments": [{"startMs": 10, "text": text}]}),
        );

        let result = &search(root.path(), "café")[0];
        assert!(result.snippet.contains("café"));
        assert!(result.snippet.starts_with('…'));
        assert!(result.snippet.ends_with('…'));
        assert!(result.snippet.chars().count() <= MAX_SNIPPET_CHARS + 2);
    }

    #[test]
    fn skips_missing_or_malformed_sidecars_and_transcript_free_recordings() {
        let root = tempdir().unwrap();
        let no_transcript = recording(root.path(), RECORDING_ID);
        write_json(
            &no_transcript.join("agent-details.json"),
            &json!({"title": "No transcript"}),
        );
        let malformed = recording(
            root.path(),
            "22222222-2222-4222-8222-222222222222",
        );
        fs::write(malformed.join("transcript.json"), b"{broken").unwrap();
        fs::write(malformed.join("frames.json"), b"{also broken").unwrap();

        let results = search(root.path(), "transcript");
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].recording_title, "No transcript");
    }

    #[test]
    fn indexing_does_not_mutate_recordings_or_apply_retention() {
        let root = tempdir().unwrap();
        let directory = recording(root.path(), RECORDING_ID);
        let details_path = directory.join("agent-details.json");
        write_json(
            &details_path,
            &json!({"title": "Keep this recording"}),
        );
        let status_before = fs::read(directory.join("status.json")).unwrap();
        let details_before = fs::read(&details_path).unwrap();

        assert_eq!(search(root.path(), "keep").len(), 1);
        assert!(directory.is_dir());
        assert_eq!(fs::read(directory.join("status.json")).unwrap(), status_before);
        assert_eq!(fs::read(details_path).unwrap(), details_before);
    }

    #[test]
    fn deduplicates_identical_matches_without_collapsing_distinct_timestamps() {
        let root = tempdir().unwrap();
        let directory = recording(root.path(), RECORDING_ID);
        write_json(
            &directory.join("transcript.json"),
            &json!({"segments": [
                {"startMs": 5, "text": "same phrase"},
                {"startMs": 5, "text": "same phrase"},
                {"startMs": 8, "text": "same phrase"}
            ]}),
        );

        let results = search(root.path(), "same phrase");
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].timestamp_ms, Some(5));
        assert_eq!(results[1].timestamp_ms, Some(8));
    }

    #[test]
    fn caps_results_at_the_configured_limit() {
        let root = tempdir().unwrap();
        let directory = recording(root.path(), RECORDING_ID);
        write_json(
            &directory.join("agent-details.json"),
            &json!({"title": "Needle"}),
        );
        let segments: Vec<Value> = (0..MAX_RESULTS * 3)
            .map(|index| json!({"startMs": index as u64, "text": format!("needle {index}")}))
            .collect();
        write_json(
            &directory.join("transcript.json"),
            &json!({"segments": segments}),
        );

        let results = search(root.path(), "needle");
        assert_eq!(results.len(), MAX_RESULTS);
        assert_eq!(results[0].match_type, MatchType::Title);
        assert_eq!(results[0].relevance_score, 700);
    }

    #[test]
    fn retries_malformed_sidecars_after_the_file_changes() {
        let root = tempdir().unwrap();
        let directory = recording(root.path(), RECORDING_ID);
        let details = directory.join("agent-details.json");
        fs::write(&details, b"{partial").unwrap();
        let mut index = SearchIndex::default();

        assert!(index.search(root.path(), "recovered").unwrap().is_empty());
        write_json(&details, &json!({"title": "Recovered recording"}));
        assert_eq!(index.search(root.path(), "recovered").unwrap().len(), 1);
    }

    #[test]
    fn refreshes_added_changed_and_deleted_recordings() {
        let root = tempdir().unwrap();
        let first = recording(root.path(), RECORDING_ID);
        write_json(
            &first.join("agent-details.json"),
            &json!({"title": "old title"}),
        );
        let mut index = SearchIndex::default();
        assert_eq!(index.search(root.path(), "old").unwrap().len(), 1);

        let second = recording(root.path(), "22222222-2222-4222-8222-222222222222");
        write_json(
            &second.join("agent-details.json"),
            &json!({"title": "new arrival"}),
        );
        assert_eq!(index.search(root.path(), "arrival").unwrap().len(), 1);

        thread::sleep(Duration::from_millis(2));
        write_json(
            &first.join("agent-details.json"),
            &json!({"title": "replacement title with new length"}),
        );
        assert!(index.search(root.path(), "old").unwrap().is_empty());
        assert_eq!(index.search(root.path(), "replacement").unwrap().len(), 1);

        fs::remove_dir_all(&second).unwrap();
        assert!(index.search(root.path(), "arrival").unwrap().is_empty());
    }

    #[test]
    fn removes_matches_when_a_search_sidecar_is_deleted() {
        let root = tempdir().unwrap();
        let directory = recording(root.path(), RECORDING_ID);
        let details = directory.join("agent-details.json");
        write_json(&details, &json!({"title": "Temporary title"}));
        let mut index = SearchIndex::default();

        assert_eq!(index.search(root.path(), "temporary").unwrap().len(), 1);
        fs::remove_file(details).unwrap();
        assert!(index.search(root.path(), "temporary").unwrap().is_empty());
    }
}
