//! The transcription dictionary: words the user adds in Settings →
//! Preferences → Transcription so local transcripts spell them right (names,
//! products, jargon), the way Wispr's dictionary works.
//!
//! Two uses, both on this machine only; the list is never uploaded:
//! - Apple Speech gets the words as contextual strings when a session opens
//!   (live SpeechAnalyzer, live SFSpeech, and the file fallback), so it
//!   prefers them while it listens.
//! - Every local transcript, whichever engine wrote it, goes through the
//!   spelling pass in `rules` before anything reads it: "sounds like"
//!   aliases become their word and the word gets the user's casing.
//!
//! Stored in `settings.json` under `transcription_dictionary`. A copy is kept
//! in memory (`CURRENT`) because the live engines open from the capture path,
//! which has no `AppHandle` and must not touch the store.

pub mod rules;

use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{AppHandle, Runtime};
use tauri_plugin_store::StoreExt;

use crate::commands::SETTINGS_STORE;

const STORE_KEY: &str = "transcription_dictionary";

static CURRENT: RwLock<Vec<rules::Entry>> = parking_lot::const_rwlock(Vec::new());
/// Saves read, check and write the store; one at a time.
static SAVE: parking_lot::Mutex<()> = parking_lot::const_mutex(());

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EntryDto {
    pub word: String,
    #[serde(default)]
    pub sounds_like: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DictionaryDto {
    /// False where no local engine reads it (everything but macOS).
    supported: bool,
    entries: Vec<EntryDto>,
    max_entries: usize,
    /// How many words Apple Speech is given; the rest still get the
    /// spelling pass.
    apple_limit: usize,
}

fn to_rules(entries: Vec<EntryDto>) -> Vec<rules::Entry> {
    entries
        .into_iter()
        .map(|e| rules::Entry {
            word: e.word,
            sounds_like: e.sounds_like,
        })
        .collect()
}

fn to_dto(entries: &[rules::Entry]) -> DictionaryDto {
    DictionaryDto {
        supported: cfg!(target_os = "macos"),
        entries: entries
            .iter()
            .map(|e| EntryDto {
                word: e.word.clone(),
                sounds_like: e.sounds_like.clone(),
            })
            .collect(),
        max_entries: rules::MAX_ENTRIES,
        apple_limit: rules::MAX_CONTEXT_STRINGS,
    }
}

/// What the store holds. Anything unreadable reads as an empty dictionary,
/// and a stored list that no longer passes `clean` keeps what does.
fn load<R: Runtime>(app: &AppHandle<R>) -> Vec<rules::Entry> {
    let stored = app
        .store(SETTINGS_STORE)
        .ok()
        .and_then(|store| store.get(STORE_KEY))
        .and_then(|value| serde_json::from_value::<Vec<EntryDto>>(value).ok())
        .unwrap_or_default();
    let entries = to_rules(stored);
    match rules::clean(entries.clone()) {
        Ok(cleaned) => cleaned,
        Err(error) => {
            tracing::warn!("transcription dictionary did not validate, keeping what does: {error}");
            entries
                .into_iter()
                .filter_map(|entry| rules::clean(vec![entry]).ok())
                .flatten()
                .take(rules::MAX_ENTRIES)
                .collect()
        }
    }
}

/// Reads the stored dictionary into memory. Called once at launch.
pub fn init<R: Runtime>(app: &AppHandle<R>) {
    *CURRENT.write() = load(app);
}

#[tauri::command]
pub fn get_transcription_dictionary() -> DictionaryDto {
    to_dto(&CURRENT.read())
}

#[tauri::command]
pub fn set_transcription_dictionary(
    app: AppHandle,
    entries: Vec<EntryDto>,
) -> Result<DictionaryDto, String> {
    let _one_at_a_time = SAVE.lock();
    let cleaned = rules::clean(to_rules(entries))?;
    let stored: Vec<EntryDto> = to_dto(&cleaned).entries;
    let store = app.store(SETTINGS_STORE).map_err(|e| e.to_string())?;
    store.set(
        STORE_KEY,
        serde_json::to_value(&stored).map_err(|e| e.to_string())?,
    );
    store.save().map_err(|e| e.to_string())?;
    *CURRENT.write() = cleaned;
    Ok(to_dto(&CURRENT.read()))
}

/// The phrases to give Apple Speech when a session opens.
#[cfg_attr(target_os = "windows", allow(dead_code))]
pub fn contextual_strings() -> Vec<String> {
    rules::contextual_strings(&CURRENT.read())
}

/// `contextual_strings` as a JSON array, for the C entry points.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn contextual_strings_json() -> String {
    serde_json::to_string(&contextual_strings()).unwrap_or_else(|_| "[]".into())
}

/// Applies the spelling pass to transcript segments (`startMs`, `endMs`,
/// `text`). Returns how many segments changed. Segments an alias spanned are
/// merged into one covering their time; other fields of the first are kept.
/// Segments `protected` accepts (agent narration) are never rewritten, and a
/// spelling never spans one.
pub fn correct_segments(segments: &mut Vec<Value>, protected: impl Fn(&str) -> bool) -> usize {
    let entries = CURRENT.read().clone();
    correct_with(segments, &entries, protected)
}

fn correct_with(
    segments: &mut Vec<Value>,
    entries: &[rules::Entry],
    protected: impl Fn(&str) -> bool,
) -> usize {
    if entries.is_empty() || segments.is_empty() {
        return 0;
    }
    let is_protected = |segment: &Value| protected(segment["text"].as_str().unwrap_or(""));
    let mut changed = 0;
    let mut out = Vec::with_capacity(segments.len());
    let mut run: Vec<Value> = Vec::new();
    for segment in std::mem::take(segments) {
        if is_protected(&segment) {
            changed += correct_run(&mut run, entries);
            out.append(&mut run);
            out.push(segment);
        } else {
            run.push(segment);
        }
    }
    changed += correct_run(&mut run, entries);
    out.append(&mut run);
    *segments = out;
    changed
}

/// The spelling pass over consecutive unprotected segments.
fn correct_run(segments: &mut Vec<Value>, entries: &[rules::Entry]) -> usize {
    if segments.is_empty() {
        return 0;
    }
    let texts: Vec<&str> = segments
        .iter()
        .map(|s| s["text"].as_str().unwrap_or(""))
        .collect();
    let Some(groups) = rules::correct(&texts, entries) else {
        return 0;
    };
    let mut changed = 0;
    let mut out = Vec::with_capacity(groups.len());
    for group in groups {
        let mut segment = segments[group.first].clone();
        if group.changed {
            changed += 1;
            segment["text"] = Value::String(group.text);
            if group.last > group.first {
                let end = segments[group.first..=group.last]
                    .iter()
                    .filter_map(|s| s["endMs"].as_u64())
                    .max()
                    .unwrap_or(0);
                segment["endMs"] = Value::from(end);
            }
        }
        out.push(segment);
    }
    *segments = out;
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn segments_keep_their_shape_and_merge_time() {
        let entries = rules::clean(vec![rules::Entry {
            word: "Codewright".into(),
            sounds_like: vec!["code wright".into()],
        }])
        .unwrap();
        let mut segments = vec![
            json!({"startMs": 0, "endMs": 100, "text": "ask"}),
            json!({"startMs": 100, "endMs": 200, "text": "code"}),
            json!({"startMs": 200, "endMs": 300, "text": "wright"}),
        ];
        assert_eq!(correct_with(&mut segments, &entries, |_| false), 1);
        assert_eq!(
            segments,
            vec![
                json!({"startMs": 0, "endMs": 100, "text": "ask"}),
                json!({"startMs": 100, "endMs": 300, "text": "Codewright"}),
            ]
        );
    }

    #[test]
    fn protected_segments_are_untouched_and_never_spanned() {
        let entries = rules::clean(vec![rules::Entry {
            word: "Codewright".into(),
            sounds_like: vec!["code wright".into(), "clippy".into()],
        }])
        .unwrap();
        let narration = |text: &str| text.starts_with("Narration: ");
        let mut segments = vec![
            json!({"startMs": 0, "endMs": 100, "text": "code"}),
            json!({"startMs": 100, "endMs": 200, "text": "Narration: open clippy"}),
            json!({"startMs": 200, "endMs": 300, "text": "wright"}),
            json!({"startMs": 300, "endMs": 400, "text": "clippy"}),
        ];
        assert_eq!(correct_with(&mut segments, &entries, narration), 1);
        assert_eq!(
            segments,
            vec![
                json!({"startMs": 0, "endMs": 100, "text": "code"}),
                json!({"startMs": 100, "endMs": 200, "text": "Narration: open clippy"}),
                json!({"startMs": 200, "endMs": 300, "text": "wright"}),
                json!({"startMs": 300, "endMs": 400, "text": "Codewright"}),
            ]
        );
    }

    #[test]
    fn nothing_listed_changes_nothing() {
        let mut segments = vec![json!({"startMs": 0, "endMs": 1, "text": "hello"})];
        assert_eq!(correct_with(&mut segments, &[], |_| false), 0);
        assert_eq!(
            segments,
            vec![json!({"startMs": 0, "endMs": 1, "text": "hello"})]
        );
    }
}
