//! Settings → Transcription → Dictation languages: which languages Clipy
//! cloud listens for when you dictate (Dictate and Show keys streamed to
//! Deepgram through Clipy, `cloud_stream.rs`).
//!
//! Automatic (the default) follows the computer's language, so an English
//! computer gets the English model for its region (`en-IN`, `en-GB`). One
//! language can be picked instead, or several (multilingual, detected among
//! those). One picked by hand beats detecting: a live stream cannot detect a
//! language well from a few seconds of speech, and multilingual mode dropped
//! dictionary names that the English model kept.
//!
//! The app sends a choice, not a model: the server (`lib/stt/streamConfig.ts`)
//! turns `languages` plus `languageMode` into Deepgram's parameters, so the
//! mapping can change without a release. Stored in `settings.json` under
//! `dictation_language` with commas between them, kept in memory because a dictation starts off the
//! main thread.

use std::sync::RwLock;

use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, Runtime};
use tauri_plugin_store::StoreExt;

use crate::commands::SETTINGS_STORE;

const STORE_KEY: &str = "dictation_language";

const ENGLISH: &str = "en";

/// Every language Settings offers, in its order: codes the server accepts as
/// given.
const LANGUAGES: [&str; 16] = [
    ENGLISH, "hi", "ar", "es", "fr", "de", "pt", "it", "nl", "ru", "uk", "pl", "tr", "ja", "ko", "zh",
];

static CURRENT: RwLock<Vec<&'static str>> = RwLock::new(Vec::new());

/// The picked languages. None is Automatic.
pub fn current() -> Vec<&'static str> {
    CURRENT.read().map(|c| c.clone()).unwrap_or_default()
}

/// Those of `ids` that Settings offers. Before several could be picked, one
/// was stored alone (`ar`), `auto`, or Hindi with English as `hi+en`.
fn known(ids: &str) -> Vec<&'static str> {
    LANGUAGES
        .into_iter()
        .filter(|language| ids.split([',', '+']).any(|id| id == *language))
        .collect()
}

/// What a dictation asks the server for, and the `language` an older server
/// (no stream URL in its answer) gets in the URL the app builds itself.
#[derive(Debug, PartialEq, Eq)]
pub struct StreamChoice {
    /// BCP-47 tags, most preferred first.
    pub languages: Vec<String>,
    /// `auto`, `english`, `mixed` or `picked` (`lib/stt/streamConfig.ts`). An
    /// older server reads `picked` as `auto`.
    pub mode: &'static str,
    /// Deepgram's `language` for the fallback URL.
    pub fallback: String,
}

impl StreamChoice {
    /// The languages picked by hand, for a whole take sent without a token
    /// request.
    pub fn speech(&self) -> Option<String> {
        (self.mode != "auto").then(|| self.languages.join(","))
    }
}

fn is_english(tag: &str) -> bool {
    let lower = tag.to_ascii_lowercase();
    lower == "en" || lower.starts_with("en-")
}

/// The choice for one dictation, from the picked languages and the computer's
/// locale (`en_IN` or `en-IN`).
pub fn stream_choice(picked: &[&str], locale: Option<&str>) -> StreamChoice {
    let locale = locale
        .map(|l| l.trim().replace('_', "-"))
        .filter(|l| !l.is_empty());
    // Keep the computer's English region (en-IN, en-GB): Deepgram tunes those
    // per accent.
    let english = locale.clone().filter(|l| is_english(l)).unwrap_or_else(|| ENGLISH.into());
    let languages = picked
        .iter()
        .map(|&language| if language == ENGLISH { english.clone() } else { language.to_string() })
        .collect();
    match *picked {
        [] => {
            let fallback = match &locale {
                Some(l) if is_english(l) => "en",
                _ => "multi",
            };
            StreamChoice { languages: locale.into_iter().collect(), mode: "auto", fallback: fallback.into() }
        }
        [ENGLISH] => StreamChoice { languages, mode: "english", fallback: "en".into() },
        // Told apart from the computer's own, which the server leaves to be
        // detected.
        [one] => StreamChoice { languages, mode: "picked", fallback: one.into() },
        _ => StreamChoice { languages, mode: "mixed", fallback: "multi".into() },
    }
}

/// Reads the stored choice into memory. Called once at launch; a missing or
/// unknown value reads as Automatic.
pub fn init<R: Runtime>(app: &AppHandle<R>) {
    let picked = app
        .store(SETTINGS_STORE)
        .ok()
        .and_then(|store| store.get(STORE_KEY))
        .and_then(|value| value.as_str().map(known))
        .unwrap_or_default();
    if let Ok(mut current) = CURRENT.write() {
        *current = picked;
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DictationLanguageDto {
    /// False in Clipy Local, which has no Clipy cloud to dictate with.
    supported: bool,
    /// None is Automatic.
    languages: Vec<&'static str>,
    /// The computer's language (`en-IN`), for "Automatic (English, India)".
    device: Option<String>,
}

fn dto() -> DictationLanguageDto {
    DictationLanguageDto {
        supported: crate::edition::CLOUD,
        languages: current(),
        device: crate::cloud_stream::system_locale().map(|l| l.trim().replace('_', "-")),
    }
}

#[tauri::command]
pub async fn get_dictation_languages() -> DictationLanguageDto {
    // The locale read can ask the speech helper on the Mac: keep it off the
    // main thread.
    tauri::async_runtime::spawn_blocking(dto)
        .await
        .unwrap_or(DictationLanguageDto { supported: crate::edition::CLOUD, languages: current(), device: None })
}

#[tauri::command]
pub async fn set_dictation_languages(app: AppHandle, languages: Vec<String>) -> Result<DictationLanguageDto, String> {
    let picked = known(&languages.join(","));
    if picked.len() != languages.len() {
        return Err(format!("Unknown dictation language in {languages:?}"));
    }
    let store = app.store(SETTINGS_STORE).map_err(|e| e.to_string())?;
    store.set(STORE_KEY, Value::String(picked.join(",")));
    store.save().map_err(|e| e.to_string())?;
    if let Ok(mut current) = CURRENT.write() {
        *current = picked;
    }
    Ok(get_dictation_languages().await)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_follows_the_computer() {
        let english = stream_choice(&[], Some("en_IN"));
        assert_eq!(english.languages, vec!["en-IN"]);
        assert_eq!(english.mode, "auto");
        assert_eq!(english.fallback, "en");
        assert_eq!(english.speech(), None);
        let german = stream_choice(&[], Some("de-DE"));
        assert_eq!(german.languages, vec!["de-DE"]);
        assert_eq!(german.fallback, "multi");
        let unknown = stream_choice(&[], None);
        assert!(unknown.languages.is_empty());
        assert_eq!(unknown.fallback, "multi");
    }

    #[test]
    fn english_keeps_the_english_region_only() {
        assert_eq!(stream_choice(&["en"], Some("en_GB")).languages, vec!["en-GB"]);
        assert_eq!(stream_choice(&["en"], Some("hi-IN")).languages, vec!["en"]);
        assert_eq!(stream_choice(&["en"], None).mode, "english");
        assert_eq!(stream_choice(&["en"], Some("en-GB")).speech().as_deref(), Some("en-GB"));
    }

    #[test]
    fn one_language_is_sent_as_is() {
        let spanish = stream_choice(&["es"], Some("en-US"));
        assert_eq!(spanish.languages, vec!["es"]);
        assert_eq!(spanish.mode, "picked");
        assert_eq!(spanish.fallback, "es");
        assert_eq!(spanish.speech().as_deref(), Some("es"));
    }

    #[test]
    fn several_are_mixed() {
        let several = stream_choice(&["en", "ar", "fr"], Some("en_IN"));
        assert_eq!(several.languages, vec!["en-IN", "ar", "fr"]);
        assert_eq!(several.mode, "mixed");
        assert_eq!(several.fallback, "multi");
        assert_eq!(several.speech().as_deref(), Some("en-IN,ar,fr"));
    }

    #[test]
    fn only_known_languages_are_kept() {
        assert_eq!(known("fr,en"), vec!["en", "fr"]);
        assert_eq!(known("klingon,ar"), vec!["ar"]);
        // As stored before several could be picked.
        assert_eq!(known("ar"), vec!["ar"]);
        assert_eq!(known("hi+en"), vec!["en", "hi"]);
        assert!(known("auto").is_empty());
        assert!(known("").is_empty());
    }
}
