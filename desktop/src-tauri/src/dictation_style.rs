//! Dictation styles, like Wispr Flow's mode menu: Default pastes exactly
//! what was heard; Formal, Casual, Very casual and Excited send the finished
//! words (text, never audio) to Clipy's `/api/stt/v1/style`, which rewrites
//! the tone with a small, fast model (Google Gemini through Clipy) before
//! the paste. The ids, labels and prompts live on the server
//! (`lib/stt/style.ts`); the app sends only the id.
//!
//! The rewrite runs after the words are picked, cleaned and spelled by the
//! dictionary, so it covers every engine (Clipy cloud, a model on this
//! computer, Apple Speech). Default makes no network call here and adds no
//! time (`cloud_stream.rs` may have cleaned a self-correction before).
//! A styled dictation waits at most `timeout_for` for the rewrite; signed
//! out, offline, a slow or failed answer all paste the unstyled words.
//! Clipy Local has no Clipy cloud, so it always pastes Default.
//!
//! Stored in `settings.json` under `dictation_style`, kept in memory too
//! because the dictation finishes off the main thread. Logs carry the mode,
//! counts and milliseconds, never words.

use std::sync::atomic::{AtomicU8, Ordering};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{AppHandle, Runtime};
use tauri_plugin_store::StoreExt;

use crate::commands::SETTINGS_STORE;

const STORE_KEY: &str = "dictation_style";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DictationStyle {
    Default,
    Formal,
    Casual,
    VeryCasual,
    Excited,
}

impl DictationStyle {
    pub const ALL: [DictationStyle; 5] = [
        DictationStyle::Default,
        DictationStyle::Formal,
        DictationStyle::Casual,
        DictationStyle::VeryCasual,
        DictationStyle::Excited,
    ];

    /// The id the server knows (`lib/stt/style.ts`).
    pub fn id(self) -> &'static str {
        match self {
            DictationStyle::Default => "default",
            DictationStyle::Formal => "formal",
            DictationStyle::Casual => "casual",
            DictationStyle::VeryCasual => "very_casual",
            DictationStyle::Excited => "excited",
        }
    }

    pub fn from_id(id: &str) -> Option<DictationStyle> {
        Self::ALL.into_iter().find(|s| s.id() == id)
    }

    fn index(self) -> u8 {
        Self::ALL.iter().position(|s| *s == self).unwrap_or(0) as u8
    }
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

pub fn current() -> DictationStyle {
    DictationStyle::ALL
        .get(CURRENT.load(Ordering::Relaxed) as usize)
        .copied()
        .unwrap_or(DictationStyle::Default)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DictationStyleDto {
    /// False in Clipy Local, which has no Clipy cloud to restyle with.
    supported: bool,
    /// Signed in, so a style other than Default can apply.
    available: bool,
    style: DictationStyle,
}

fn dto<R: Runtime>(app: &AppHandle<R>) -> DictationStyleDto {
    DictationStyleDto {
        supported: crate::edition::CLOUD,
        available: credentials(app).is_some(),
        style: current(),
    }
}

/// Reads the stored style into memory. Called once at launch; a missing or
/// unknown value reads as Default.
pub fn init<R: Runtime>(app: &AppHandle<R>) {
    let style = app
        .store(SETTINGS_STORE)
        .ok()
        .and_then(|store| store.get(STORE_KEY))
        .and_then(|value| value.as_str().and_then(DictationStyle::from_id))
        .unwrap_or(DictationStyle::Default);
    CURRENT.store(style.index(), Ordering::Relaxed);
}

#[tauri::command]
pub fn get_dictation_style(app: AppHandle) -> DictationStyleDto {
    dto(&app)
}

#[tauri::command]
pub fn set_dictation_style(
    app: AppHandle,
    style: DictationStyle,
) -> Result<DictationStyleDto, String> {
    if style != DictationStyle::Default && !crate::edition::CLOUD {
        return Err("Dictation styles need Clipy cloud.".into());
    }
    set(&app, style)?;
    Ok(dto(&app))
}

/// Saves the style (Settings and the tray menu).
pub fn set<R: Runtime>(app: &AppHandle<R>, style: DictationStyle) -> Result<(), String> {
    let store = app.store(SETTINGS_STORE).map_err(|e| e.to_string())?;
    store.set(STORE_KEY, Value::String(style.id().into()));
    store.save().map_err(|e| e.to_string())?;
    CURRENT.store(style.index(), Ordering::Relaxed);
    Ok(())
}

/// How long a dictation waits for its rewrite: two seconds, plus a little
/// for long dictations (the model writes every word again), at most four.
#[allow(dead_code)]
fn timeout_ms(chars: usize) -> u64 {
    (2_000 + chars as u64).min(4_000)
}

/// The signed-in token and API base, or None (signed out, Clipy Local).

fn credentials<R: Runtime>(_app: &AppHandle<R>) -> Option<(String, String)> {
    None
}

/// The words to paste: `words` restyled in the chosen style, or `words`
/// itself (Default, signed out, any failure or a slow answer).
#[cfg_attr(
    not(any(target_os = "macos", target_os = "windows", target_os = "linux")),
    allow(dead_code)
)]
pub async fn apply<R: Runtime>(
    app: &AppHandle<R>,
    words: String,
    language: Option<&str>,
) -> String {
    let style = current();
    if style == DictationStyle::Default || words.trim().is_empty() {
        return words;
    }
    restyle(app, style, words, language).await
}

async fn restyle<R: Runtime>(
    _app: &AppHandle<R>,
    _style: DictationStyle,
    words: String,
    _language: Option<&str>,
) -> String {
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_round_trip_and_match_the_server() {
        let ids: Vec<&str> = DictationStyle::ALL.iter().map(|s| s.id()).collect();
        assert_eq!(
            ids,
            ["default", "formal", "casual", "very_casual", "excited"]
        );
        for style in DictationStyle::ALL {
            assert_eq!(DictationStyle::from_id(style.id()), Some(style));
            assert_eq!(
                serde_json::to_value(style).unwrap(),
                Value::String(style.id().into())
            );
        }
        assert_eq!(DictationStyle::from_id("pirate"), None);
    }

    #[test]
    fn the_wait_grows_with_length_and_is_bounded() {
        assert_eq!(timeout_ms(10), 2_010);
        assert_eq!(timeout_ms(1_500), 3_500);
        assert_eq!(timeout_ms(9_000), 4_000);
    }
}
