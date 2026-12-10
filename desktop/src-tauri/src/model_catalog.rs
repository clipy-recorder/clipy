//! Clipy's speech model catalog (`GET /api/desktop/transcription-models`):
//! where models download from and which ones Settings lists, so both change
//! without an app release.
//!
//! - `mirrors`: for a file's built-in download address, the addresses to try
//!   first (Clipy's CDN copy). The original address is always tried last.
//! - `fluidAudioRegistry`: the host FluidAudio (Parakeet and Nemotron on the
//!   Neural Engine) downloads from first, laid out like Hugging Face; a
//!   download that fails there goes to Hugging Face.
//! - `hiddenModels`: model ids Settings does not list. The model in use stays
//!   listed, and the default model still downloads by itself.
//!
//! The checksum of every file stays built into the app, so the catalog can
//! change where a model comes from, never what gets installed; a new model
//! still needs a release. The last catalog is kept in settings.json and
//! applied at launch before the fresh one arrives; with none (first launch
//! offline, Clipy Local, which never asks Clipy), downloads use the built-in
//! addresses.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};

/// The catalog shape this build reads. Fields are only ever added.
const MIN_VERSION: u32 = 1;
#[allow(dead_code)]
const STORE_KEY: &str = "transcription_model_catalog";

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Catalog {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub mirrors: HashMap<String, Vec<String>>,
    #[serde(default)]
    pub fluid_audio_registry: Option<String>,
    #[serde(default)]
    pub hidden_models: Vec<String>,
}

fn current() -> &'static Mutex<Option<Catalog>> {
    static CURRENT: OnceLock<Mutex<Option<Catalog>>> = OnceLock::new();
    CURRENT.get_or_init(Default::default)
}

/// A catalog from the server or settings.json; `None` for anything this
/// build cannot read.
pub(crate) fn parse(value: serde_json::Value) -> Option<Catalog> {
    let catalog: Catalog = serde_json::from_value(value).ok()?;
    (catalog.version >= MIN_VERSION).then_some(catalog)
}

/// Whether Settings leaves `id` out of its model list.
pub(crate) fn hidden(id: &str) -> bool {
    current()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .as_ref()
        .is_some_and(|catalog| catalog.hidden_models.iter().any(|hidden| hidden == id))
}

#[allow(dead_code)]
fn apply(catalog: Catalog) {
    clipy_local_stt::set_download_mirrors(catalog.mirrors.clone());
    #[cfg(target_os = "macos")]
    crate::parakeet_ane::set_registry(catalog.fluid_audio_registry.as_deref());
    tracing::info!(
        mirrored = catalog.mirrors.len(),
        registry = catalog.fluid_audio_registry.is_some(),
        hidden = catalog.hidden_models.len(),
        "model catalog applied"
    );
    *current().lock().unwrap_or_else(|p| p.into_inner()) = Some(catalog);
}

/// Applies the saved catalog, then fetches a fresh one (official app only)
/// at launch and every six hours.

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_servers_catalog() {
        let catalog = parse(serde_json::json!({
            "version": 1,
            "mirrors": { "https://github.com/a.tar.bz2": ["https://cdn.clipy.online/models/github.com/a.tar.bz2"] },
            "fluidAudioRegistry": "https://cdn.clipy.online/models/huggingface.co",
            "hiddenModels": ["whisper-base"],
            "somethingNew": true
        }))
        .unwrap();
        assert_eq!(
            catalog.mirrors["https://github.com/a.tar.bz2"],
            vec!["https://cdn.clipy.online/models/github.com/a.tar.bz2".to_string()]
        );
        assert_eq!(
            catalog.fluid_audio_registry.as_deref(),
            Some("https://cdn.clipy.online/models/huggingface.co")
        );
        assert_eq!(catalog.hidden_models, vec!["whisper-base".to_string()]);
    }

    #[test]
    fn ignores_what_it_cannot_read() {
        assert!(parse(serde_json::json!({ "mirrors": {} })).is_none());
        assert!(parse(serde_json::json!({ "version": 1, "mirrors": [] })).is_none());
        assert!(parse(serde_json::json!("nope")).is_none());
        let empty = parse(serde_json::json!({ "version": 1 })).unwrap();
        assert!(empty.mirrors.is_empty() && empty.fluid_audio_registry.is_none());
    }
}
