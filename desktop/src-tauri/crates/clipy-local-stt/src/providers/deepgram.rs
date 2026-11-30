//! Deepgram pre-recorded `/v1/listen`, with utterances for segment boundaries.

use serde::Deserialize;

use super::http::{client, request_json, upload_body};
use super::{engine_name, whole_piece_segment, AudioInput};
use crate::chunking::{group_words_into_segments, to_timeline_within, RelativeSegment, TimedWord};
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
    transcript: Option<String>,
}

#[derive(Deserialize)]
struct Channel {
    detected_language: Option<String>,
    alternatives: Option<Vec<Alternative>>,
}

#[derive(Deserialize)]
struct Alternative {
    transcript: Option<String>,
    words: Option<Vec<Word>>,
}

#[derive(Deserialize)]
struct Word {
    start: f64,
    end: f64,
    word: Option<String>,
    punctuated_word: Option<String>,
}

fn finite_span(start: f64, end: f64) -> Option<(f64, f64)> {
    (start.is_finite() && end.is_finite()).then_some((start, end.max(start)))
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
    let req = client()?
        .post(&url)
        .query(&query)
        .header("Authorization", format!("Token {api_key}"))
        .header("Content-Type", "audio/wav")
        .body(upload_body(input.wav(), input.cancel));
    let raw = request_json(PROVIDER, req, input.cancel)?;
    let parsed: Answer = serde_json::from_value(raw)
        .map_err(|_| ProviderError::new(PROVIDER, Some(200), Some("unexpected answer shape")))?;
    let channel = parsed.results.channels.and_then(|c| c.into_iter().next());
    let language = channel.as_ref().and_then(|c| c.detected_language.clone());
    let alt = channel
        .and_then(|c| c.alternatives)
        .and_then(|a| a.into_iter().next());

    let utterances: Vec<RelativeSegment> = parsed
        .results
        .utterances
        .unwrap_or_default()
        .into_iter()
        .filter_map(|u| {
            let text = u.transcript.filter(|t| !t.trim().is_empty())?;
            let (start, end) = finite_span(u.start, u.end)?;
            Some(RelativeSegment { start, end, text })
        })
        .collect();

    let segments = if !utterances.is_empty() {
        utterances
    } else {
        let (alt_words, alt_transcript) = match alt {
            Some(a) => (a.words.unwrap_or_default(), a.transcript),
            None => (Vec::new(), None),
        };
        let words: Vec<TimedWord> = alt_words
            .into_iter()
            .filter_map(|w| {
                let text = w
                    .punctuated_word
                    .filter(|p| !p.trim().is_empty())
                    .or(w.word)
                    .filter(|t| !t.trim().is_empty())?;
                let (start, end) = finite_span(w.start, w.end)?;
                Some(TimedWord { start, end, text })
            })
            .collect();
        if !words.is_empty() {
            group_words_into_segments(&words, " ")
        } else {
            whole_piece_segment(
                alt_transcript.as_deref().unwrap_or(""),
                input.duration_sec(),
            )
        }
    };
    Ok(Transcript {
        segments: to_timeline_within(segments, input.duration_sec()),
        engine: engine_name(PROVIDER, Some(model)),
        language,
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
            &ProviderConfig::Deepgram {
                api_key: "dg-test".into(),
                model: None,
                base_url: Some(server.base()),
            },
            &CancelToken::new(),
        )
        .unwrap()
    }

    #[test]
    fn falls_back_to_alternative_transcript_when_utterances_and_words_are_missing() {
        let server = TestServer::start(|_req| {
            Reply::json(
                200,
                json!({
                    "results": {
                        "channels": [{
                            "detected_language": "en",
                            "alternatives": [{ "transcript": "  Hello from Deepgram  " }]
                        }]
                    }
                }),
            )
        });
        let t = run(&server, 2.0);
        assert_eq!(t.language.as_deref(), Some("en"));
        assert_eq!(
            t.segments,
            vec![Segment {
                start_ms: 0,
                end_ms: 2000,
                text: "Hello from Deepgram".into(),
            }]
        );
    }

    #[test]
    fn empty_utterances_do_not_hide_words_or_alternative_transcript() {
        let server_words = TestServer::start(|_req| {
            Reply::json(
                200,
                json!({
                    "results": {
                        "utterances": [{ "start": 0.0, "end": 0.5, "transcript": "   " }],
                        "channels": [{
                            "alternatives": [{
                                "transcript": "Hello world.",
                                "words": [
                                    { "start": 1.2, "end": 0.4, "word": "hello", "punctuated_word": "Hello" },
                                    { "start": 1.3, "end": 1.8, "word": "world." }
                                ]
                            }]
                        }]
                    }
                }),
            )
        });
        let t = run(&server_words, 2.5);
        assert_eq!(
            t.segments,
            vec![Segment {
                start_ms: 1200,
                end_ms: 1800,
                text: "Hello world.".into(),
            }]
        );

        let server_transcript = TestServer::start(|_req| {
            Reply::json(
                200,
                json!({
                    "results": {
                        "utterances": [{ "start": 0.0, "end": 0.5, "transcript": "  " }],
                        "channels": [{
                            "alternatives": [{
                                "transcript": "Channel fallback",
                                "words": []
                            }]
                        }]
                    }
                }),
            )
        });
        let t = run(&server_transcript, 1.5);
        assert_eq!(
            t.segments,
            vec![Segment {
                start_ms: 0,
                end_ms: 1500,
                text: "Channel fallback".into(),
            }]
        );
    }
}
