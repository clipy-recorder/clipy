//! Deepgram pre-recorded `/v1/listen`, with utterances for segment boundaries.
//! Also Clipy's hosted transcription, which serves the same `/v1/listen`
//! with the signed-in Clipy token and runs Deepgram on Clipy's key.

use serde::Deserialize;

use super::http::{client, request_json_retrying, request_json_retrying_clipy, upload_body};
use super::{engine_name, AudioInput};
use crate::chunking::{group_words_for_language, to_timeline_within, RelativeSegment, TimedWord};
use crate::error::{ProviderError, Result};
use crate::util::join_url;
use crate::Transcript;

pub const DEEPGRAM_BASE_URL: &str = "https://api.deepgram.com";
pub const DEEPGRAM_DEFAULT_MODEL: &str = "nova-3";
const PROVIDER: &str = "deepgram";

#[derive(Deserialize)]
struct Answer {
    results: Results,
}

#[derive(Deserialize)]
struct Results {
    utterances: Option<Vec<Utterance>>,
    channels: Option<Vec<Channel>>,
}

#[derive(Deserialize)]
struct Utterance {
    start: f64,
    end: f64,
    transcript: String,
}

#[derive(Deserialize)]
struct Channel {
    detected_language: Option<String>,
    alternatives: Option<Vec<Alternative>>,
}

#[derive(Deserialize)]
struct Alternative {
    words: Option<Vec<Word>>,
    /// `language=multi` names no detected language; it lists the languages
    /// it heard, the one with the most words first.
    languages: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct Word {
    start: f64,
    end: f64,
    word: String,
    punctuated_word: Option<String>,
}

pub(crate) fn transcribe(
    input: &AudioInput,
    api_key: &str,
    model: Option<&str>,
    base_url: Option<&str>,
) -> Result<Transcript> {
    let model = model
        .filter(|m| !m.is_empty())
        .unwrap_or(DEEPGRAM_DEFAULT_MODEL);
    let url = join_url(base_url.unwrap_or(DEEPGRAM_BASE_URL), "v1/listen");
    let query = [
        ("model", model),
        ("smart_format", "true"),
        ("punctuate", "true"),
        ("utterances", "true"),
        ("detect_language", "true"),
    ];
    let http = client()?;
    let raw = request_json_retrying(PROVIDER, input.cancel, || {
        Ok(http
            .post(&url)
            .query(&query)
            .header("Authorization", format!("Token {api_key}"))
            .header("Content-Type", "audio/wav")
            .body(upload_body(input.wav(), input.cancel)))
    })?;
    parse(raw, input, PROVIDER, engine_name(PROVIDER, Some(model)))
}

/// Clipy's proxy forwards at most 50 keyterms of at most 100 characters
/// (`lib/stt/deepgramProxy.ts`); duplicates and blanks are dropped first.
const CLIPY_MAX_KEYTERMS: usize = 50;
const CLIPY_MAX_KEYTERM_CHARS: usize = 100;

fn clipy_keyterms(words: &[String]) -> Vec<&str> {
    let mut out: Vec<&str> = Vec::new();
    for word in words {
        let term = word.trim();
        if term.is_empty()
            || term.chars().count() > CLIPY_MAX_KEYTERM_CHARS
            || out.iter().any(|seen| seen.eq_ignore_ascii_case(term))
        {
            continue;
        }
        out.push(term);
        if out.len() == CLIPY_MAX_KEYTERMS {
            break;
        }
    }
    out
}

/// Clipy's hosted transcription: `base_url` is Clipy's API base (for
/// example `https://clipy.online`), `token` the signed-in Clipy token. Clipy
/// picks the model; its error messages are shown as they are.
///
/// Always `language=multi`, Nova-3's code-switching mode:
/// `detect_language` picks one language for the whole take, and a
/// Hindi-English take came back as a few English words.
pub(crate) fn transcribe_clipy(
    input: &AudioInput,
    token: &str,
    base_url: &str,
    keyterms: &[String],
) -> Result<Transcript> {
    let url = join_url(base_url, "api/stt/v1/listen");
    let mut query: Vec<(&str, &str)> = vec![
        ("smart_format", "true"),
        ("punctuate", "true"),
        ("utterances", "true"),
        ("language", "multi"),
    ];
    query.extend(
        clipy_keyterms(keyterms)
            .into_iter()
            .map(|term| ("keyterm", term)),
    );
    let http = client()?;
    let raw = request_json_retrying_clipy(input.cancel, || {
        Ok(http
            .post(&url)
            .query(&query)
            .header("Authorization", format!("Bearer {token}"))
            .header("Content-Type", "audio/wav")
            .body(upload_body(input.wav(), input.cancel)))
    })?;
    parse(
        raw,
        input,
        CLIPY_PROVIDER,
        engine_name(CLIPY_PROVIDER, Some(PROVIDER)),
    )
}

const CLIPY_PROVIDER: &str = "Clipy";

fn parse(
    raw: serde_json::Value,
    input: &AudioInput,
    provider: &str,
    engine: String,
) -> Result<Transcript> {
    let parsed: Answer = serde_json::from_value(raw)
        .map_err(|_| ProviderError::new(provider, Some(200), Some("unexpected answer shape")))?;
    let channel = parsed.results.channels.and_then(|c| c.into_iter().next());
    // Deepgram's detected_language is already a bare ISO 639-1 code in
    // practice, but normalize it the same way every other provider's value
    // is, so a region tag or unexpected case still comes out clean.
    let heard_most = channel
        .as_ref()
        .and_then(|c| c.alternatives.as_ref())
        .and_then(|a| a.first())
        .and_then(|a| a.languages.as_ref())
        .and_then(|l| l.first())
        .map(String::as_str);
    let language = super::language::language_code(
        channel
            .as_ref()
            .and_then(|c| c.detected_language.as_deref())
            .or(heard_most),
    );
    let segments: Vec<RelativeSegment> = match parsed.results.utterances {
        Some(u) if !u.is_empty() => u
            .into_iter()
            .map(|u| RelativeSegment {
                start: u.start,
                end: u.end,
                text: u.transcript,
            })
            .collect(),
        _ => {
            let words: Vec<TimedWord> = channel
                .and_then(|c| c.alternatives)
                .and_then(|a| a.into_iter().next())
                .and_then(|a| a.words)
                .unwrap_or_default()
                .into_iter()
                .map(|w| TimedWord {
                    start: w.start,
                    end: w.end,
                    text: w.punctuated_word.unwrap_or(w.word),
                })
                .collect();
            group_words_for_language(&words, language.as_deref(), None)
        }
    };
    Ok(Transcript {
        segments: to_timeline_within(segments, input.duration_sec()),
        engine,
        language,
        gaps: Vec::new(),
    })
}
