//! Settings → Transcription → Dictation language: which language Clipy
//! cloud listens for when you dictate (Dictate and Show keys streamed to
//! Deepgram through Clipy, `cloud_stream.rs`).
//!
//! Automatic (the default) follows the computer's language, so an English
//! computer gets the English model for its region (`en-IN`, `en-GB`). The
//! other choices are one click away: English always, Hindi and English mixed
//! (multilingual, for switching mid-sentence), or one other language.
//! Choosing by hand beats detecting: a live stream cannot detect a language
//! well from a few seconds of speech, and multilingual mode dropped
//! dictionary names that the English model kept.
//!
//! The app sends a choice, not a model: the server (`lib/stt/streamConfig.ts`)
//! turns `languages` plus `languageMode` into Deepgram's parameters, so the
//! mapping can change without a release. Stored in `settings.json` under
//! `dictation_language`, kept in memory because a dictation starts off the
//! main thread.

use std::sync::RwLock;

use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, Runtime};
use tauri_plugin_store::StoreExt;

use crate::commands::SETTINGS_STORE;

const STORE_KEY: &str = "dictation_language";

/// Follow the computer's language.
pub const AUTO: &str = "auto";
/// Always English, in the computer's English region when it has one.
pub const ENGLISH: &str = "en";
/// Hindi and English in one dictation (multilingual with both as hints).
pub const HINDI_ENGLISH: &str = "hi+en";

/// Every choice Settings offers, in its order. Single languages are Nova-3
/// codes the server accepts as given.
pub const CHOICES: [&str; 17] = [
    AUTO,
    ENGLISH,
    HINDI_ENGLISH,
    "hi",
    "es",
    "fr",
    "de",
    "pt",
    "it",
    "nl",
    "ru",
    "uk",
    "pl",
    "tr",
    "ja",
    "ko",
    "zh",
];

static CURRENT: RwLock<Option<&'static str>> = RwLock::new(None);

/// The stored choice, or Automatic.
pub fn current() -> &'static str {
    CURRENT.read().ok().and_then(|c| *c).unwrap_or(AUTO)
}

fn known(id: &str) -> Option<&'static str> {
    CHOICES.into_iter().find(|c| *c == id)
}

/// What a dictation asks the server for, and the `language` an older server
/// (no stream URL in its answer) gets in the URL the app builds itself.
#[derive(Debug, PartialEq, Eq)]
pub struct StreamChoice {
    /// BCP-47 tags, most preferred first.
    pub languages: Vec<String>,
    /// `auto`, `english` or `mixed` (`lib/stt/streamConfig.ts`).
    pub mode: &'static str,
    /// Deepgram's `language` for the fallback URL.
    pub fallback: String,
}

fn is_english(tag: &str) -> bool {
    let lower = tag.to_ascii_lowercase();
    lower == "en" || lower.starts_with("en-")
}

/// The choice for one dictation, from the stored choice and the computer's
/// locale (`en_IN` or `en-IN`).
pub fn stream_choice(choice: &str, locale: Option<&str>) -> StreamChoice {
    let locale = locale
        .map(|l| l.trim().replace('_', "-"))
        .filter(|l| !l.is_empty());
    match choice {
        ENGLISH => {
            // Keep the computer's English region (en-IN, en-GB): Deepgram
            // tunes those per accent.
            let tag = locale.filter(|l| is_english(l)).unwrap_or_else(|| "en".into());
            StreamChoice { languages: vec![tag], mode: "english", fallback: "en".into() }
        }
        HINDI_ENGLISH => {
            // Hindi first so an Indian English region still comes second.
            let english = locale
                .filter(|l| is_english(l))
                .unwrap_or_else(|| "en-IN".into());
            StreamChoice {
                languages: vec!["hi-IN".into(), english],
                mode: "mixed",
                fallback: "multi".into(),
            }
        }
        AUTO => {
            let fallback = match &locale {
                Some(l) if is_english(l) => "en",
                _ => "multi",
            };
            StreamChoice { languages: locale.into_iter().collect(), mode: "auto", fallback: fallback.into() }
        }
        // One language the user picked: it, as is.
        other => StreamChoice {
            languages: vec![other.to_string()],
            mode: "auto",
            fallback: other.to_string(),
        },
    }
}

/// Reads the stored choice into memory. Called once at launch; a missing or
/// unknown value reads as Automatic.
pub fn init<R: Runtime>(app: &AppHandle<R>) {
    let choice = app
        .store(SETTINGS_STORE)
        .ok()
        .and_then(|store| store.get(STORE_KEY))
        .and_then(|value| value.as_str().and_then(known))
        .unwrap_or(AUTO);
    if let Ok(mut current) = CURRENT.write() {
        *current = Some(choice);
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DictationLanguageDto {
    /// False in Clipy Local, which has no Clipy cloud to dictate with.
    supported: bool,
    language: &'static str,
    /// The computer's language (`en-IN`), for "Automatic (English, India)".
    device: Option<String>,
}

fn dto() -> DictationLanguageDto {
    DictationLanguageDto {
        supported: crate::edition::CLOUD,
        language: current(),
        device: crate::cloud_stream::system_locale().map(|l| l.trim().replace('_', "-")),
    }
}

#[tauri::command]
pub async fn get_dictation_language() -> DictationLanguageDto {
    // The locale read can ask the speech helper on the Mac: keep it off the
    // main thread.
    tauri::async_runtime::spawn_blocking(dto)
        .await
        .unwrap_or(DictationLanguageDto { supported: crate::edition::CLOUD, language: current(), device: None })
}

#[tauri::command]
pub async fn set_dictation_language(app: AppHandle, language: String) -> Result<DictationLanguageDto, String> {
    let choice = known(&language).ok_or_else(|| format!("Unknown dictation language: {language}"))?;
    let store = app.store(SETTINGS_STORE).map_err(|e| e.to_string())?;
    store.set(STORE_KEY, Value::String(choice.into()));
    store.save().map_err(|e| e.to_string())?;
    if let Ok(mut current) = CURRENT.write() {
        *current = Some(choice);
    }
    Ok(get_dictation_language().await)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_follows_the_computer() {
        let english = stream_choice(AUTO, Some("en_IN"));
        assert_eq!(english.languages, vec!["en-IN"]);
        assert_eq!(english.mode, "auto");
        assert_eq!(english.fallback, "en");
        let german = stream_choice(AUTO, Some("de-DE"));
        assert_eq!(german.languages, vec!["de-DE"]);
        assert_eq!(german.fallback, "multi");
        let unknown = stream_choice(AUTO, None);
        assert!(unknown.languages.is_empty());
        assert_eq!(unknown.fallback, "multi");
    }

    #[test]
    fn english_keeps_the_english_region_only() {
        assert_eq!(stream_choice(ENGLISH, Some("en_GB")).languages, vec!["en-GB"]);
        assert_eq!(stream_choice(ENGLISH, Some("hi-IN")).languages, vec!["en"]);
        assert_eq!(stream_choice(ENGLISH, None).languages, vec!["en"]);
        assert_eq!(stream_choice(ENGLISH, None).mode, "english");
    }

    #[test]
    fn hindi_and_english_is_mixed() {
        let mixed = stream_choice(HINDI_ENGLISH, Some("en-US"));
        assert_eq!(mixed.languages, vec!["hi-IN", "en-US"]);
        assert_eq!(mixed.mode, "mixed");
        assert_eq!(mixed.fallback, "multi");
        assert_eq!(stream_choice(HINDI_ENGLISH, Some("de-DE")).languages, vec!["hi-IN", "en-IN"]);
    }

    #[test]
    fn a_picked_language_is_sent_as_is() {
        let spanish = stream_choice("es", Some("en-US"));
        assert_eq!(spanish.languages, vec!["es"]);
        assert_eq!(spanish.mode, "auto");
        assert_eq!(spanish.fallback, "es");
    }

    #[test]
    fn only_known_choices_are_stored() {
        assert_eq!(known("hi+en"), Some(HINDI_ENGLISH));
        assert_eq!(known("klingon"), None);
        assert_eq!(CHOICES[0], AUTO);
    }
}
