//! Any OpenAI-compatible `/audio/transcriptions` endpoint: OpenAI
//! (`whisper-1`, `gpt-4o-transcribe`, `gpt-4o-mini-transcribe`), Groq
//! (`whisper-large-v3-turbo`), OpenRouter (`openai/whisper-large-v3-turbo`
//! and the other transcription models it routes to), or a self-hosted server
//! speaking the same API.
//! Models that offer it request `response_format=verbose_json` with segment
//! timestamps; `gpt-4o-*-transcribe` and `gpt-transcribe` only accept
//! `response_format=json` and come back as one segment per piece, trimmed
//! to its speech.

use reqwest::blocking::multipart::Form;
use serde::Deserialize;

use super::http::{client, file_part, request_json_retrying};
use super::{
    engine_name, max_sec_for_bytes, run_in_pieces, whole_piece_segment, AudioInput, PieceOutput,
};
use crate::audio::{SAMPLE_RATE, SILENCE_MIN_SEC, SILENCE_NOISE_DB};
use crate::chunking::{trim_to_speech, RelativeSegment, SilenceSpan};
use crate::error::{ProviderError, Result};
use crate::util::join_url;
use crate::Transcript;

pub const OPENAI_BASE_URL: &str = "https://api.openai.com/v1";
pub const OPENAI_DEFAULT_MODEL: &str = "whisper-1";
pub const GROQ_BASE_URL: &str = "https://api.groq.com/openai/v1";
pub const GROQ_DEFAULT_MODEL: &str = "whisper-large-v3-turbo";
/// OpenAI rejects uploads over 25 MB; stay under it with room for the form.
pub const OPENAI_MAX_UPLOAD_BYTES: u64 = 24 * 1024 * 1024;
/// OpenRouter's speech-to-text endpoint, which takes OpenAI's multipart form
/// and model ids with a provider prefix.
pub const OPENROUTER_BASE_URL: &str = "https://openrouter.ai/api/v1";
pub const OPENROUTER_DEFAULT_MODEL: &str = "openai/whisper-large-v3-turbo";
/// OpenRouter gives the upstream provider 60 seconds per request, so pieces
/// are kept to about two and a half minutes of audio (6 MB of 16 kHz WAV).
pub const OPENROUTER_MAX_UPLOAD_BYTES: u64 = 6 * 1024 * 1024;

const PROVIDER: &str = "openai-compatible";

#[derive(Deserialize)]
struct VerboseJson {
    text: Option<String>,
    language: Option<String>,
    segments: Option<Vec<Seg>>,
}

#[derive(Deserialize)]
struct Seg {
    start: f64,
    end: f64,
    text: String,
}

/// OpenAI's `gpt-4o-*-transcribe` and `gpt-transcribe` models reject
/// `verbose_json` and `timestamp_granularities[]`; they only accept `json`
/// and return `{ "text": "..." }` with no `segments` array.
///
/// Through OpenRouter a few other models answer in `json` only too (its
/// `/audio/transcriptions/models` list, 2026-12-02): Microsoft MAI Transcribe
/// 1.5, Google Chirp 3, Meta Muse Voice and the 2507 Voxtral models.
fn supports_verbose_json(model: &str) -> bool {
    let base = model.trim().rsplit('/').next().unwrap_or("");
    let name = base.to_ascii_lowercase();
    let gpt4o_transcribe = name.starts_with("gpt-4o-")
        && name
            .split_once("-transcribe")
            .is_some_and(|(_, tail)| tail.is_empty() || tail.starts_with('-'));
    let gpt_transcribe = name == "gpt-transcribe" || name.starts_with("gpt-transcribe-");
    let json_only_elsewhere = name == "mai-transcribe-1.5"
        || name.starts_with("chirp-")
        || name.starts_with("muse-voice-transcribe")
        || (name.starts_with("voxtral-") && name.contains("-2507"));
    !(gpt4o_transcribe || gpt_transcribe || json_only_elsewhere)
}

/// The largest upload for `base_url`: OpenRouter's per-request time limit
/// makes its pieces shorter than OpenAI's size limit would.
pub(crate) fn max_upload_bytes_for(base_url: &str) -> Option<u64> {
    let host = base_url
        .split("://")
        .nth(1)
        .unwrap_or(base_url)
        .split(['/', ':'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    (host == "openrouter.ai").then_some(OPENROUTER_MAX_UPLOAD_BYTES)
}

/// Leading and trailing silence spans for one 16 kHz 16-bit mono WAV built by
/// `wav_from_pcm`, matching `detect_silences` without allocating a second
/// decoded sample buffer.
fn edge_silences_from_wav(wav: &[u8]) -> Vec<SilenceSpan> {
    const WAV_HEADER: usize = 44;
    if wav.len() <= WAV_HEADER
        || &wav[..4] != b"RIFF"
        || &wav[8..12] != b"WAVE"
        || &wav[36..40] != b"data"
    {
        return Vec::new();
    }
    let pcm = &wav[WAV_HEADER..];
    let total_samples = pcm.len() / 2;
    if total_samples == 0 {
        return Vec::new();
    }
    let threshold = 10f64.powf(SILENCE_NOISE_DB / 20.0) as f32;
    let min_samples = (SILENCE_MIN_SEC * SAMPLE_RATE as f64).ceil().max(1.0) as usize;
    let is_quiet = |idx: usize| -> bool {
        let off = idx * 2;
        let sample = i16::from_le_bytes([pcm[off], pcm[off + 1]]) as f32 / 32768.0;
        sample.abs() < threshold
    };
    let rate = SAMPLE_RATE as f64;
    let mut spans = Vec::new();
    let lead_end = (0..total_samples)
        .find(|&i| !is_quiet(i))
        .unwrap_or(total_samples);
    if lead_end >= min_samples {
        spans.push(SilenceSpan {
            start_sec: 0.0,
            end_sec: lead_end as f64 / rate,
        });
    }
    if lead_end < total_samples {
        let tail_len = (0..total_samples)
            .rev()
            .take_while(|&i| is_quiet(i))
            .count();
        if tail_len >= min_samples {
            let tail_start = total_samples - tail_len;
            spans.push(SilenceSpan {
                start_sec: tail_start as f64 / rate,
                end_sec: total_samples as f64 / rate,
            });
        }
    }
    spans
}

fn trim_whole_piece(text: &str, dur_sec: f64, silences: &[SilenceSpan]) -> Vec<RelativeSegment> {
    let mut segments = whole_piece_segment(text, dur_sec);
    if let Some(seg) = segments.first_mut() {
        let (start, end) = trim_to_speech(silences, seg.start, seg.end);
        if end > start {
            seg.start = start;
            seg.end = end;
        }
    }
    segments
}

pub(crate) fn transcribe(
    input: &AudioInput,
    base_url: &str,
    api_key: &str,
    model: &str,
    max_upload_bytes: Option<u64>,
) -> Result<Transcript> {
    let max_sec = max_sec_for_bytes(max_upload_bytes.unwrap_or(OPENAI_MAX_UPLOAD_BYTES));
    let target_sec = 600f64.min((max_sec * 0.8).floor());
    let url = join_url(base_url, "audio/transcriptions");
    let http = client()?;
    let verbose = supports_verbose_json(model);
    let response_format = if verbose { "verbose_json" } else { "json" };
    let (segments, language, gaps) = run_in_pieces(input, target_sec, max_sec, |wav, dur_sec| {
        let silences = edge_silences_from_wav(&wav);
        let raw = request_json_retrying(PROVIDER, input.cancel, || {
            let mut form = Form::new()
                .part(
                    "file",
                    file_part(wav.clone(), "audio.wav", "audio/wav", input.cancel)?,
                )
                .text("model", model.to_string())
                .text("response_format", response_format);
            if verbose {
                form = form.text("timestamp_granularities[]", "segment");
            }
            let mut req = http.post(&url).multipart(form);
            if !api_key.is_empty() {
                req = req.bearer_auth(api_key);
            }
            Ok(req)
        })?;
        let parsed: VerboseJson = serde_json::from_value(raw).map_err(|_| {
            ProviderError::new(PROVIDER, Some(200), Some("unexpected answer shape"))
        })?;
        // A transcript has its text or its segments (even when empty). An answer
        // with neither, such as a gateway's error object, is not "no speech".
        if parsed.text.is_none() && parsed.segments.is_none() {
            return Err(
                ProviderError::new(PROVIDER, Some(200), Some("unexpected answer shape")).into(),
            );
        }
        let segments = match parsed.segments {
            Some(segs) if !segs.is_empty() => segs
                .into_iter()
                .map(|s| RelativeSegment {
                    start: s.start,
                    end: s.end,
                    text: s.text,
                })
                .collect(),
            _ => trim_whole_piece(parsed.text.as_deref().unwrap_or(""), dur_sec, &silences),
        };
        Ok(PieceOutput {
            segments,
            // verbose_json's "language" is Whisper's own name ("english"),
            // not an ISO code; normalize it the same way the TS package
            // does, or filler cleanup never recognizes an English transcript.
            language: super::language::language_code(parsed.language.as_deref()),
        })
    })?;
    Ok(Transcript {
        segments,
        engine: engine_name(PROVIDER, Some(model)),
        language,
        gaps,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::audio::{detect_silences, duration_sec, wav_from_pcm};
    use crate::test_server::{Reply, TestServer};
    use crate::{transcribe_with_provider, CancelToken, ProviderConfig, Segment};

    fn tone(total_sec: f64, quiet: &[(f64, f64)]) -> Vec<f32> {
        let n = (total_sec * SAMPLE_RATE as f64) as usize;
        (0..n)
            .map(|i| {
                let t = i as f64 / SAMPLE_RATE as f64;
                if quiet.iter().any(|(a, b)| t >= *a && t < *b) {
                    0.0
                } else if i % 2 == 0 {
                    0.4
                } else {
                    -0.4
                }
            })
            .collect()
    }

    #[test]
    fn gpt4o_transcribe_models_skip_verbose_json_while_whisper_keeps_it() {
        for json_only in [
            "gpt-4o-transcribe",
            "gpt-4o-mini-transcribe",
            "gpt-4o-transcribe-2025-03-20",
            "gpt-4o-mini-transcribe-2025-12-15",
            "gpt-transcribe",
            "openai/gpt-4o-transcribe",
            "openai/gpt-transcribe",
            "microsoft/mai-transcribe-1.5",
            "google/chirp-3",
            "meta/muse-voice-transcribe-1.0",
            "mistralai/voxtral-mini-3b-2507",
            "mistralai/voxtral-small-24b-2507-stt",
        ] {
            assert!(!supports_verbose_json(json_only), "{json_only}");
        }
        for verbose in [
            "whisper-1",
            "whisper-large-v3-turbo",
            "whisper-large-v3",
            "distil-whisper-large-v3-en",
            OPENROUTER_DEFAULT_MODEL,
            "openai/whisper-1",
            "deepgram/nova-3",
            "elevenlabs/scribe-v2",
            "mistralai/voxtral-mini-transcribe",
            "microsoft/mai-transcribe-2",
        ] {
            assert!(supports_verbose_json(verbose), "{verbose}");
        }
    }

    #[test]
    fn openrouter_gets_shorter_pieces() {
        assert_eq!(
            max_upload_bytes_for(OPENROUTER_BASE_URL),
            Some(OPENROUTER_MAX_UPLOAD_BYTES)
        );
        assert_eq!(
            max_upload_bytes_for("https://OpenRouter.ai/api/v1/"),
            Some(OPENROUTER_MAX_UPLOAD_BYTES)
        );
        assert_eq!(max_upload_bytes_for(OPENAI_BASE_URL), None);
        assert_eq!(max_upload_bytes_for(GROQ_BASE_URL), None);
        assert_eq!(
            max_upload_bytes_for("https://openrouter.ai.example.com/v1"),
            None
        );
        // About two and a half minutes of 16 kHz mono 16-bit audio per piece.
        let max_sec = super::max_sec_for_bytes(OPENROUTER_MAX_UPLOAD_BYTES);
        assert!((150.0..=200.0).contains(&max_sec), "{max_sec}");
    }

    #[test]
    fn gpt4o_transcribe_sends_json_without_granularity_and_trims_to_speech() {
        let server = TestServer::start(|req| {
            let body = req.body_text();
            if body.contains("gpt-4o-")
                && (body.contains("verbose_json") || body.contains("timestamp_granularities[]"))
            {
                return Reply::json(400, json!({ "error": { "message": "unsupported format" } }));
            }
            Reply::json(200, json!({ "text": "  spoken inside silences  " }))
        });
        let pcm = tone(4.0, &[(0.0, 0.8), (2.6, 4.0)]);
        for model in ["gpt-4o-transcribe", "gpt-4o-mini-transcribe"] {
            let transcript = transcribe_with_provider(
                &pcm,
                &ProviderConfig::OpenAiCompatible {
                    base_url: server.base(),
                    api_key: "sk-test".into(),
                    model: model.into(),
                },
                &CancelToken::new(),
            )
            .unwrap();
            assert_eq!(
                transcript.segments,
                vec![Segment {
                    start_ms: 800,
                    end_ms: 2600,
                    text: "spoken inside silences".into(),
                }]
            );
            assert_eq!(transcript.language, None);
        }
        let reqs = server.requests();
        assert_eq!(reqs.len(), 2);
        for req in &reqs {
            let body = req.body_text();
            assert!(body.contains("name=\"response_format\"\r\n\r\njson\r\n"));
            assert!(!body.contains("verbose_json"));
            assert!(!body.contains("timestamp_granularities[]"));
        }
    }

    #[test]
    fn normalizes_whisper_s_english_language_name_to_an_iso_code() {
        // verbose_json's "language" field is Whisper's own name for the
        // language ("english", "spanish", ...), not an ISO 639-1 code (see
        // the module doc and the TypeScript package's languageCode, which
        // this must match): is_english() downstream only recognizes "en" or
        // "eng", so a raw "english" silently turns off filler-word cleanup
        // for a transcript that actually is English.
        let server = TestServer::start(|_req| {
            Reply::json(
                200,
                json!({
                    "language": "english",
                    "segments": [{"start": 0.0, "end": 1.0, "text": "hello"}]
                }),
            )
        });
        let pcm = tone(1.0, &[]);
        let transcript = transcribe_with_provider(
            &pcm,
            &ProviderConfig::OpenAiCompatible {
                base_url: server.base(),
                api_key: "sk-test".into(),
                model: "whisper-1".into(),
            },
            &CancelToken::new(),
        )
        .unwrap();
        assert_eq!(transcript.language.as_deref(), Some("en"));
    }

    #[test]
    fn edge_silences_trim_matches_detect_silences_across_shapes() {
        for pcm in [
            tone(3.0, &[(0.0, 0.6), (2.2, 3.0)]),
            tone(2.0, &[(0.0, 2.0)]),
            tone(1.5, &[]),
            tone(0.2, &[(0.0, 0.2)]),
        ] {
            let wav = wav_from_pcm(&pcm, SAMPLE_RATE);
            let dur = duration_sec(&pcm);
            let expected = trim_to_speech(
                &detect_silences(&pcm, SILENCE_NOISE_DB, SILENCE_MIN_SEC),
                0.0,
                dur,
            );
            let actual = trim_to_speech(&edge_silences_from_wav(&wav), 0.0, dur);
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn trim_whole_piece_keeps_full_span_when_entire_chunk_is_quiet() {
        let all_quiet = vec![SilenceSpan {
            start_sec: 0.0,
            end_sec: 5.0,
        }];
        let segs = trim_whole_piece("quiet speech", 5.0, &all_quiet);
        assert_eq!(segs.len(), 1);
        assert_eq!(segs[0].start, 0.0);
        assert_eq!(segs[0].end, 5.0);
        assert_eq!(segs[0].text, "quiet speech");

        // Normal leading/trailing silence is still trimmed.
        let edges = vec![
            SilenceSpan {
                start_sec: 0.0,
                end_sec: 1.0,
            },
            SilenceSpan {
                start_sec: 4.0,
                end_sec: 5.0,
            },
        ];
        let trimmed = trim_whole_piece("clear speech", 5.0, &edges);
        assert_eq!(trimmed[0].start, 1.0);
        assert_eq!(trimmed[0].end, 4.0);
    }

    #[test]
    fn supports_verbose_json_does_not_misclassify_gpt4o_transcriber() {
        assert!(!supports_verbose_json("gpt-4o-transcribe"));
        assert!(!supports_verbose_json("gpt-4o-mini-transcribe-2025-12-15"));
        assert!(supports_verbose_json("gpt-4o-transcriber"));
    }
}
