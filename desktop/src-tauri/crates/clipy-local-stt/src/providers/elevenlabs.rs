//! ElevenLabs Scribe `/v1/speech-to-text`: word timestamps grouped into segments.

use reqwest::blocking::multipart::Form;
use serde::Deserialize;

use super::http::{client, file_part, request_json_retrying};
use super::{engine_name, whole_piece_segment, AudioInput};
use crate::chunking::{group_words_for_language, to_timeline_within, TimedWord};
use crate::error::{ProviderError, Result};
use crate::util::join_url;
use crate::Transcript;

pub const ELEVENLABS_BASE_URL: &str = "https://api.elevenlabs.io";
pub const ELEVENLABS_DEFAULT_MODEL: &str = "scribe_v2";
const PROVIDER: &str = "elevenlabs";

#[derive(Deserialize)]
struct Answer {
    text: Option<String>,
    language_code: Option<String>,
    words: Option<Vec<Word>>,
}

#[derive(Deserialize)]
struct Word {
    text: Option<String>,
    start: Option<f64>,
    end: Option<f64>,
    #[serde(rename = "type")]
    kind: Option<String>,
}

pub(crate) fn transcribe(
    input: &AudioInput,
    api_key: &str,
    model: Option<&str>,
    base_url: Option<&str>,
) -> Result<Transcript> {
    let model = model
        .filter(|m| !m.is_empty())
        .unwrap_or(ELEVENLABS_DEFAULT_MODEL);
    let http = client()?;
    let answer = request_json_retrying(PROVIDER, input.cancel, || {
        let form = Form::new()
            .text("model_id", model.to_string())
            .part(
                "file",
                file_part(input.wav(), "audio.wav", "audio/wav", input.cancel)?,
            )
            .text("timestamps_granularity", "word")
            .text("tag_audio_events", "false");
        Ok(http
            .post(join_url(
                base_url.unwrap_or(ELEVENLABS_BASE_URL),
                "v1/speech-to-text",
            ))
            .header("xi-api-key", api_key)
            .multipart(form))
    })?;
    let parsed: Answer = serde_json::from_value(answer)
        .map_err(|_| ProviderError::new(PROVIDER, Some(200), Some("unexpected answer shape")))?;
    // A transcript has its text or its words (even when empty). An answer with
    // neither, such as a gateway's error object, is not "no speech".
    if parsed.text.is_none() && parsed.words.is_none() {
        return Err(
            ProviderError::new(PROVIDER, Some(200), Some("unexpected answer shape")).into(),
        );
    }
    // Words come with "spacing" and optional "audio_event" entries; keep timed
    // non-empty words and fall back to top-level text if none survive.
    let words: Vec<TimedWord> = parsed
        .words
        .unwrap_or_default()
        .into_iter()
        .filter(|w| w.kind.as_deref().unwrap_or("word") == "word")
        .filter_map(|w| {
            let text = w.text?;
            if text.trim().is_empty() {
                return None;
            }
            let start = w.start.filter(|s| s.is_finite())?;
            let end = w.end.filter(|e| e.is_finite())?;
            Some(TimedWord {
                start,
                end: end.max(start),
                text,
            })
        })
        .collect();
    let duration_sec = input.duration_sec();
    let mut segments = to_timeline_within(
        group_words_for_language(
            &words,
            parsed.language_code.as_deref(),
            parsed.text.as_deref(),
        ),
        duration_sec,
    );
    if segments.is_empty() {
        segments = to_timeline_within(
            whole_piece_segment(parsed.text.as_deref().unwrap_or(""), duration_sec),
            duration_sec,
        );
    }
    Ok(Transcript {
        segments,
        engine: engine_name(PROVIDER, Some(model)),
        // ElevenLabs documents language_code as ISO 639-3 ("eng"); normalize
        // it to the same form every other provider's value comes out as.
        language: super::language::language_code(parsed.language_code.as_deref()),
        gaps: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::audio::SAMPLE_RATE;
    use crate::test_server::{Reply, TestServer};
    use crate::{transcribe_with_provider, CancelToken, ProviderConfig, Segment};

    fn pcm(sec: f64) -> Vec<f32> {
        vec![0.1; (sec * SAMPLE_RATE as f64) as usize]
    }

    fn run(server: &TestServer, sec: f64) -> Transcript {
        transcribe_with_provider(
            &pcm(sec),
            &ProviderConfig::ElevenLabs {
                api_key: "el-test".into(),
                model: None,
                base_url: Some(server.base()),
            },
            &CancelToken::new(),
        )
        .unwrap()
    }

    #[test]
    fn falls_back_to_top_level_text_when_words_are_missing_or_empty() {
        let missing_words = TestServer::start(|_req| {
            Reply::json(
                200,
                json!({
                    "language_code": "en",
                    "text": "  Hello from Scribe  "
                }),
            )
        });
        let t = run(&missing_words, 2.0);
        assert_eq!(t.language.as_deref(), Some("en"));
        assert_eq!(
            t.segments,
            vec![Segment {
                start_ms: 0,
                end_ms: 2000,
                text: "Hello from Scribe".into(),
            }]
        );

        let untimed_words = TestServer::start(|_req| {
            Reply::json(
                200,
                json!({
                    "language_code": "en",
                    "text": "Fallback words",
                    "words": [
                        {"text": "Fallback", "type": "word"},
                        {"text": " ", "type": "spacing", "start": 0.2, "end": 0.3},
                        {"text": "words", "type": "word"}
                    ]
                }),
            )
        });
        let t = run(&untimed_words, 1.5);
        assert_eq!(
            t.segments,
            vec![Segment {
                start_ms: 0,
                end_ms: 1500,
                text: "Fallback words".into(),
            }]
        );
    }

    #[test]
    fn joins_japanese_words_without_spaces() {
        // Scribe sends Japanese as timed words with no spacing entries.
        let server = TestServer::start(|_req| {
            Reply::json(
                200,
                json!({
                    "language_code": "jpn",
                    "text": "画面を開いてください。",
                    "words": [
                        {"text": "画面", "type": "word", "start": 0.0, "end": 0.4},
                        {"text": "を", "type": "word", "start": 0.4, "end": 0.5},
                        {"text": "開いて", "type": "word", "start": 0.5, "end": 0.9},
                        {"text": "ください。", "type": "word", "start": 0.9, "end": 1.4}
                    ]
                }),
            )
        });
        let t = run(&server, 2.0);
        assert_eq!(t.language.as_deref(), Some("ja"));
        assert_eq!(
            t.segments,
            vec![Segment {
                start_ms: 0,
                end_ms: 1400,
                text: "画面を開いてください。".into(),
            }]
        );
    }

    #[test]
    fn groups_valid_words_and_skips_blank_or_inverted_timings() {
        let server = TestServer::start(|_req| {
            Reply::json(
                200,
                json!({
                    "language_code": "en",
                    "text": "ignored when timed words exist",
                    "words": [
                        {"text": " ", "type": "word", "start": 0.0, "end": 0.1},
                        {"text": null, "type": "audio_event", "start": 0.2, "end": 0.3},
                        {"text": "Hello", "type": "word", "start": 1.5, "end": 0.4},
                        {"text": " ", "type": "spacing", "start": 1.5, "end": 1.6},
                        {"text": "world.", "type": "word", "start": 1.6, "end": 2.0}
                    ]
                }),
            )
        });
        let t = run(&server, 3.0);
        assert_eq!(
            t.segments,
            vec![Segment {
                start_ms: 1500,
                end_ms: 2000,
                text: "Hello world.".into(),
            }]
        );
    }
}
