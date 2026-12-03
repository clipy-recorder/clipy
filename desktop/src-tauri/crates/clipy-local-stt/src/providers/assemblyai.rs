//! AssemblyAI: upload the audio, start a transcript job, poll until it finishes.

use std::time::{Duration, Instant};

use serde::Deserialize;

use super::http::{client, request_json, request_json_retrying, sleep, upload_body};
use super::{engine_name, whole_piece_segment, AudioInput};
use crate::chunking::{group_words_for_language, to_timeline_within, RelativeSegment, TimedWord};
use crate::error::{ProviderError, Result, SttError};
use crate::util::{join_url, urlencode};
use crate::Transcript;

pub const ASSEMBLYAI_BASE_URL: &str = "https://api.assemblyai.com";
const PROVIDER: &str = "assemblyai";

pub(crate) struct Limits {
    pub poll_interval: Duration,
    /// Give up after this long; long recordings take a while to process.
    pub timeout: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            poll_interval: Duration::from_secs(3),
            timeout: Duration::from_secs(60 * 60),
        }
    }
}

#[derive(Deserialize)]
struct Upload {
    upload_url: String,
}

#[derive(Deserialize)]
struct Job {
    id: String,
    status: String,
    language_code: Option<String>,
    text: Option<String>,
    words: Option<Vec<Timed>>,
    utterances: Option<Vec<Timed>>,
}

/// Times are milliseconds.
#[derive(Deserialize)]
struct Timed {
    text: String,
    start: f64,
    end: f64,
}

/// Status polls that may fail in a row before the job is given up
/// (`MAX_POLL_FAILURES` in packages/transcribe/src/providers/http.ts).
const MAX_POLL_FAILURES: usize = 5;

/// A failure that may pass if the same poll is sent again: no answer at all,
/// a timeout, a rate limit or a server error (`isTransientProviderError`).
fn is_transient(e: &ProviderError) -> bool {
    match e.status {
        None => true,
        Some(status) => status == 408 || status == 429 || (500..600).contains(&status),
    }
}

fn shape_error() -> ProviderError {
    ProviderError::new(PROVIDER, Some(200), Some("unexpected answer shape"))
}

pub(crate) fn transcribe(
    input: &AudioInput,
    api_key: &str,
    model: Option<&str>,
    base_url: Option<&str>,
    limits: &Limits,
) -> Result<Transcript> {
    let base = base_url.unwrap_or(ASSEMBLYAI_BASE_URL);
    let http = client()?;

    let uploaded = request_json_retrying(PROVIDER, input.cancel, || {
        Ok(http
            .post(join_url(base, "v2/upload"))
            .header("authorization", api_key)
            .header("Content-Type", "application/octet-stream")
            .body(upload_body(input.wav(), input.cancel)))
    })?;
    let up: Upload = serde_json::from_value(uploaded).map_err(|_| {
        ProviderError::new(PROVIDER, Some(200), Some("upload answer had no upload_url"))
    })?;

    let mut body = serde_json::json!({ "audio_url": up.upload_url, "language_detection": true });
    if let Some(m) = model.filter(|m| !m.is_empty()) {
        body["speech_models"] = serde_json::json!([m]);
    }
    let created = request_json_retrying(PROVIDER, input.cancel, || {
        Ok(http
            .post(join_url(base, "v2/transcript"))
            .header("authorization", api_key)
            .header("Content-Type", "application/json")
            .body(body.to_string()))
    })?;
    let mut job: Job = serde_json::from_value(created).map_err(|_| shape_error())?;

    // The deadline holds across the waits and the polls: a status request
    // gets only the time that is left, not the client's own hour.
    let deadline = Instant::now() + limits.timeout;
    let timed_out = || {
        SttError::from(ProviderError::new(
            PROVIDER,
            None,
            Some("timed out waiting for the transcript"),
        ))
    };
    let mut poll_failures = 0;
    while job.status != "completed" {
        if job.status == "error" {
            return Err(ProviderError::new(
                PROVIDER,
                None,
                Some("the provider reported an error for this audio"),
            )
            .into());
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left <= limits.poll_interval {
            // The deadline comes before the next poll would.
            sleep(left, input.cancel)?;
            return Err(timed_out());
        }
        sleep(limits.poll_interval, input.cancel)?;
        let path = format!("v2/transcript/{}", urlencode(&job.id));
        let req = http
            .get(join_url(base, &path))
            .header("authorization", api_key)
            .timeout(left - limits.poll_interval);
        let answer = match request_json(PROVIDER, req, input.cancel) {
            Ok(answer) => answer,
            // A poll that fails at the deadline was cut off by it.
            Err(SttError::Provider(_)) if Instant::now() >= deadline => return Err(timed_out()),
            // A long job is polled many times: one 502 or dropped connection
            // must not lose it. Poll again, up to MAX_POLL_FAILURES in a row.
            Err(SttError::Provider(e)) if is_transient(&e) => {
                poll_failures += 1;
                if poll_failures >= MAX_POLL_FAILURES {
                    return Err(e.into());
                }
                continue;
            }
            Err(e) => return Err(e),
        };
        poll_failures = 0;
        job = serde_json::from_value(answer).map_err(|_| shape_error())?;
    }

    let segments: Vec<RelativeSegment> = match job.utterances {
        Some(u) if !u.is_empty() => u
            .into_iter()
            .map(|u| RelativeSegment {
                start: u.start / 1000.0,
                end: u.end / 1000.0,
                text: u.text,
            })
            .collect(),
        _ => {
            let words: Vec<TimedWord> = job
                .words
                .unwrap_or_default()
                .into_iter()
                .map(|w| TimedWord {
                    start: w.start / 1000.0,
                    end: w.end / 1000.0,
                    text: w.text,
                })
                .collect();
            group_words_for_language(&words, job.language_code.as_deref(), job.text.as_deref())
        }
    };
    // A job can carry its transcript with no usable word timestamps: keep the
    // text as one segment over the audio rather than dropping it.
    let segments = if segments.is_empty() {
        whole_piece_segment(job.text.as_deref().unwrap_or(""), input.duration_sec())
    } else {
        segments
    };
    Ok(Transcript {
        segments: to_timeline_within(segments, input.duration_sec()),
        engine: engine_name(PROVIDER, model),
        // jw is AssemblyAI's own old code for Javanese; normalize it (and
        // any region tag) the same way every other provider's value is.
        language: super::language::language_code(job.language_code.as_deref()),
        gaps: Vec::new(),
    })
}
