//! Hosted transcription with the user's own key. Request shapes and limits
//! mirror `packages/transcribe/src/providers/*`.

use std::cell::OnceCell;

use crate::audio::{duration_sec, slice_secs, wav_from_pcm, Silences, SAMPLE_RATE};
use crate::chunking::{
    merge_pieces, plan_chunks, speech_sec_in, trim_to_speech, ChunkPlan, ChunkPlanOptions,
    PieceResult, RelativeSegment, SilenceSpan,
};
use crate::error::{ProviderError, Result, SttError};
use crate::local::transcribe_local;
use crate::models::LocalModelId;
use crate::{CancelToken, Gap, Segment, Transcript};

mod assemblyai;
mod deepgram;
mod elevenlabs;
mod gemini;
pub(crate) mod http;
mod language;
mod openai;

pub use assemblyai::ASSEMBLYAI_BASE_URL;
pub use deepgram::{DEEPGRAM_BASE_URL, DEEPGRAM_DEFAULT_MODEL};
pub use elevenlabs::{ELEVENLABS_BASE_URL, ELEVENLABS_DEFAULT_MODEL};
pub use gemini::{GEMINI_BASE_URL, GEMINI_DEFAULT_MODEL};
pub use http::MAX_RESPONSE_BYTES;
pub use openai::{
    GROQ_BASE_URL, GROQ_DEFAULT_MODEL, OPENAI_BASE_URL, OPENAI_DEFAULT_MODEL,
    OPENAI_MAX_UPLOAD_BYTES, OPENROUTER_BASE_URL, OPENROUTER_DEFAULT_MODEL,
    OPENROUTER_MAX_UPLOAD_BYTES,
};

/// Where the transcript comes from: the Rust form of the TS
/// `TranscriptionConfig`. `Local` runs a downloaded model on this machine;
/// every hosted kind sends the audio to that provider with the user's key.
/// `base_url` on the hosted providers is optional and only needed for a
/// regional endpoint, a proxy or a test server.
#[derive(Clone, PartialEq, Eq)]
pub enum ProviderConfig {
    None,
    Local {
        model: LocalModelId,
    },
    OpenAiCompatible {
        base_url: String,
        api_key: String,
        model: String,
    },
    Deepgram {
        api_key: String,
        model: Option<String>,
        base_url: Option<String>,
    },
    AssemblyAi {
        api_key: String,
        model: Option<String>,
        base_url: Option<String>,
    },
    ElevenLabs {
        api_key: String,
        model: Option<String>,
        base_url: Option<String>,
    },
    Gemini {
        api_key: String,
        model: Option<String>,
        base_url: Option<String>,
    },
    /// Clipy's hosted transcription (Deepgram on Clipy's key), for someone
    /// signed in to Clipy: `token` is their Clipy token, `base_url` Clipy's
    /// API base. Clipy picks the model. `keyterms` are the user's
    /// dictionary words, which Deepgram listens for (at most 50 are sent).
    /// `ogg` is the audio being transcribed as an Ogg Opus file, which is
    /// sent instead of the WAV: without it the WAV made from the samples is.
    Clipy {
        token: String,
        base_url: String,
        keyterms: Vec<String>,
        ogg: Option<std::sync::Arc<Vec<u8>>>,
    },
}

impl ProviderConfig {
    /// OpenAI's own endpoint with `whisper-1`.
    pub fn openai(api_key: impl Into<String>) -> Self {
        ProviderConfig::OpenAiCompatible {
            base_url: OPENAI_BASE_URL.into(),
            api_key: api_key.into(),
            model: OPENAI_DEFAULT_MODEL.into(),
        }
    }

    /// Groq's OpenAI-compatible endpoint with `whisper-large-v3-turbo`.
    pub fn groq(api_key: impl Into<String>) -> Self {
        ProviderConfig::OpenAiCompatible {
            base_url: GROQ_BASE_URL.into(),
            api_key: api_key.into(),
            model: GROQ_DEFAULT_MODEL.into(),
        }
    }

    /// The TS `kind` string.
    pub fn kind(&self) -> &'static str {
        match self {
            ProviderConfig::None => "none",
            ProviderConfig::Local { .. } => "local",
            ProviderConfig::OpenAiCompatible { .. } => "openai-compatible",
            ProviderConfig::Deepgram { .. } => "deepgram",
            ProviderConfig::AssemblyAi { .. } => "assemblyai",
            ProviderConfig::ElevenLabs { .. } => "elevenlabs",
            ProviderConfig::Gemini { .. } => "gemini",
            ProviderConfig::Clipy { .. } => "clipy",
        }
    }
}

/// Debug never prints a key.
impl std::fmt::Debug for ProviderConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProviderConfig::Local { model } => write!(f, "Local({})", model.as_str()),
            ProviderConfig::OpenAiCompatible {
                base_url, model, ..
            } => write!(f, "OpenAiCompatible({base_url}, {model})"),
            other => write!(f, "{}", other.kind()),
        }
    }
}

/// [`transcribe_with_provider`], sent again after each wait in `waits` while
/// the failure is transient ([`SttError::is_transient`]): the provider was
/// not reached, timed out, cut its answer off, or answered 408, 429 or 5xx.
/// A refusal (sign-in, key, size, quota) is returned at once. `on_retry` is
/// told the attempt about to start (2 for the first retry) and the error
/// that caused it. A cancel ends a wait. No attempt starts more than
/// [`RETRY_WITHIN`] after the first.
pub fn transcribe_with_provider_retrying(
    pcm: &[f32],
    config: &ProviderConfig,
    cancel: &CancelToken,
    waits: &[std::time::Duration],
    mut on_retry: impl FnMut(usize, &SttError),
) -> Result<Transcript> {
    retrying(cancel, waits, &mut on_retry, || {
        transcribe_with_provider(pcm, config, cancel)
    })
}

/// Tries that fail quickly all fit. One that failed because no answer came
/// for minutes is sent once more at most: someone is waiting, and what comes
/// after the last failure (another engine, Retry) is better than a fourth.
const RETRY_WITHIN: std::time::Duration = std::time::Duration::from_secs(180);

fn retrying<T>(
    cancel: &CancelToken,
    waits: &[std::time::Duration],
    on_retry: &mut impl FnMut(usize, &SttError),
    mut attempt: impl FnMut() -> Result<T>,
) -> Result<T> {
    retrying_within(RETRY_WITHIN, cancel, waits, on_retry, &mut attempt)
}

fn retrying_within<T>(
    within: std::time::Duration,
    cancel: &CancelToken,
    waits: &[std::time::Duration],
    on_retry: &mut impl FnMut(usize, &SttError),
    attempt: &mut impl FnMut() -> Result<T>,
) -> Result<T> {
    let started = std::time::Instant::now();
    let mut waits = waits.iter();
    let mut number = 1;
    loop {
        match attempt() {
            Err(error) if error.is_transient() && started.elapsed() < within => {
                let Some(wait) = waits.next() else {
                    return Err(error);
                };
                number += 1;
                on_retry(number, &error);
                http::sleep(*wait, cancel)?;
            }
            other => return other,
        }
    }
}

/// Transcribe 16 kHz mono samples with `config`. `None` returns one gap over
/// the whole recording; `Local` uses the default model folder (call
/// [`transcribe_local`] directly for another folder or for progress).
pub fn transcribe_with_provider(
    pcm: &[f32],
    config: &ProviderConfig,
    cancel: &CancelToken,
) -> Result<Transcript> {
    cancel.check()?;
    let total_ms = (duration_sec(pcm) * 1000.0).round() as u64;
    let input = AudioInput::new(pcm, cancel);
    match config {
        ProviderConfig::None => Ok(Transcript {
            segments: Vec::new(),
            engine: "none".into(),
            language: None,
            gaps: if total_ms > 0 {
                vec![Gap {
                    start_ms: 0,
                    end_ms: total_ms,
                    reason: "transcription off".into(),
                }]
            } else {
                Vec::new()
            },
        }),
        ProviderConfig::Local { model } => transcribe_local(pcm, *model, None, &mut |_| {}, cancel),
        ProviderConfig::OpenAiCompatible {
            base_url,
            api_key,
            model,
        } => openai::transcribe(
            &input,
            base_url,
            api_key,
            model,
            openai::max_upload_bytes_for(base_url),
        ),
        ProviderConfig::Deepgram {
            api_key,
            model,
            base_url,
        } => deepgram::transcribe(&input, api_key, model.as_deref(), base_url.as_deref()),
        ProviderConfig::AssemblyAi {
            api_key,
            model,
            base_url,
        } => assemblyai::transcribe(
            &input,
            api_key,
            model.as_deref(),
            base_url.as_deref(),
            &assemblyai::Limits::default(),
        ),
        ProviderConfig::ElevenLabs {
            api_key,
            model,
            base_url,
        } => elevenlabs::transcribe(&input, api_key, model.as_deref(), base_url.as_deref()),
        ProviderConfig::Gemini {
            api_key,
            model,
            base_url,
        } => gemini::transcribe(&input, api_key, model.as_deref(), base_url.as_deref(), None),
        ProviderConfig::Clipy {
            token,
            base_url,
            keyterms,
            ogg,
        } => deepgram::transcribe_clipy(
            &input,
            token,
            base_url,
            keyterms,
            ogg.as_deref().map(Vec::as_slice),
        ),
    }
}

/// What every hosted engine is handed: the samples and a way to find their silences.
pub(crate) struct AudioInput<'a> {
    pub pcm: &'a [f32],
    pub cancel: &'a CancelToken,
    silences: OnceCell<Silences>,
}

impl<'a> AudioInput<'a> {
    pub fn new(pcm: &'a [f32], cancel: &'a CancelToken) -> Self {
        AudioInput {
            pcm,
            cancel,
            silences: OnceCell::new(),
        }
    }
    pub fn duration_sec(&self) -> f64 {
        duration_sec(self.pcm)
    }
    /// The recording's silences, computed once on first use.
    pub fn silences(&self) -> &Silences {
        self.silences.get_or_init(|| Silences::measure(self.pcm))
    }
    /// The whole recording as a 16-bit WAV.
    pub fn wav(&self) -> Vec<u8> {
        wav_from_pcm(self.pcm, SAMPLE_RATE)
    }
}

pub(crate) struct PieceOutput {
    pub segments: Vec<RelativeSegment>,
    pub language: Option<String>,
}

/// Longest WAV (header included) that fits in `max_bytes`, in seconds.
pub(crate) fn max_sec_for_bytes(max_bytes: u64) -> f64 {
    ((max_bytes - 44) / (SAMPLE_RATE as u64 * 2)) as f64
}

/// The part of the timeline a piece owns, as a gap.
fn piece_gap(p: &ChunkPlan, reason: String) -> Gap {
    let start = p.keep_start_sec.max(p.extract_start_sec);
    let end = p.keep_end_sec.min(p.extract_start_sec + p.extract_dur_sec);
    Gap {
        start_ms: (start * 1000.0).round() as u64,
        end_ms: (end * 1000.0).round() as u64,
        reason,
    }
}

/// Whether a failed piece ends the whole run: a status that means a setting
/// is wrong (key, access, URL or model) or the pieces are too large. A 400
/// does only while no piece has succeeded: Gemini can answer 400 to a bad API
/// key, but once the same settings have worked it is about that one piece.
fn ends_run(err: &ProviderError, succeeded: usize) -> bool {
    match err.status {
        Some(401 | 403 | 404 | 413) => true,
        Some(400) => succeeded == 0,
        _ => false,
    }
}

/// Send the audio to a provider in pieces small enough for its limit, cut in
/// silences, one at a time, and merge the results. Pieces with no speech are
/// skipped (no request, no gap).
///
/// A piece the provider fails is a gap with the error's message as its
/// reason, and the rest are still sent, as `runInPieces` does in
/// `packages/transcribe/src/providers/common.ts`. The run fails instead when
/// cancelled, on an error that ends the run (see `ends_run`), on any error
/// that is not a `ProviderError`, and, with the first error, when every piece
/// that was sent failed.
///
/// The language is the one most pieces were heard in, a tie going to the
/// one heard first, as in TypeScript: Whisper often mishears a short or
/// quiet piece, and the first piece is no more reliable than the others.
pub(crate) fn run_in_pieces(
    input: &AudioInput,
    target_sec: f64,
    max_sec: f64,
    mut run: impl FnMut(Vec<u8>, f64) -> Result<PieceOutput>,
) -> Result<(Vec<Segment>, Option<String>, Vec<Gap>)> {
    let total = input.duration_sec();
    // Hosted engines invent words in noise.
    let (silences, without_speech): (&[SilenceSpan], &[SilenceSpan]) = if total > max_sec {
        let s = input.silences();
        (&s.split, s.without_speech(true))
    } else {
        (&[], &[])
    };
    let opts = ChunkPlanOptions {
        target_sec,
        max_sec,
        overlap_sec: 0.0,
        min_sec: 15f64.min(target_sec / 2.0),
    };
    let plan = plan_chunks(silences, total, &opts);
    let mut pieces = Vec::new();
    let mut gaps = Vec::new();
    // Each language heard, with how many pieces, in the order first heard.
    let mut languages: Vec<(String, usize)> = Vec::new();
    let mut first_failure: Option<ProviderError> = None;
    for p in &plan {
        input.cancel.check()?;
        if plan.len() > 1
            && speech_sec_in(
                without_speech,
                p.extract_start_sec,
                p.extract_start_sec + p.extract_dur_sec,
            ) < 0.3
        {
            continue;
        }
        let wav = wav_from_pcm(
            slice_secs(input.pcm, p.extract_start_sec, p.extract_dur_sec),
            SAMPLE_RATE,
        );
        match run(wav, p.extract_dur_sec) {
            Ok(out) => {
                if let Some(heard) = out.language {
                    match languages.iter_mut().find(|(l, _)| *l == heard) {
                        Some((_, count)) => *count += 1,
                        None => languages.push((heard, 1)),
                    }
                }
                pieces.push(PieceResult {
                    plan: *p,
                    segments: out.segments,
                });
            }
            Err(err) => {
                // Cancellation wins over whatever the request failed with.
                input.cancel.check()?;
                // `pieces` holds only the successes so far.
                let failure = match err {
                    SttError::Provider(e) if !ends_run(&e, pieces.len()) => e,
                    other => return Err(other),
                };
                // A ProviderError message never holds a key or a response body.
                gaps.push(piece_gap(p, failure.to_string()));
                first_failure.get_or_insert(failure);
            }
        }
    }
    if pieces.is_empty() {
        if let Some(failure) = first_failure {
            return Err(failure.into());
        }
    }
    let mut language: Option<(String, usize)> = None;
    for (heard, count) in languages {
        if language.as_ref().is_none_or(|(_, most)| count > *most) {
            language = Some((heard, count));
        }
    }
    Ok((merge_pieces(&pieces), language.map(|(l, _)| l), gaps))
}

/// A provider that only returned plain text: one segment over the speech in the piece.
pub(crate) fn whole_piece_segment(text: &str, dur_sec: f64) -> Vec<RelativeSegment> {
    let t = text.trim();
    if t.is_empty() {
        return Vec::new();
    }
    let (s, e) = trim_to_speech(&[], 0.0, dur_sec);
    vec![RelativeSegment {
        start: s,
        end: e.max(s),
        text: t.to_string(),
    }]
}

pub(crate) fn engine_name(provider: &str, model: Option<&str>) -> String {
    match model {
        Some(m) if !m.is_empty() => format!("{provider}:{m}"),
        _ => provider.to_string(),
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod retry_tests {
    use std::time::Duration;

    use super::*;

    fn transient() -> SttError {
        ProviderError::new("Clipy", Some(503), None).into()
    }

    #[test]
    fn a_transient_failure_is_sent_again_until_the_waits_run_out() {
        let cancel = CancelToken::new();
        let waits = [Duration::ZERO, Duration::ZERO];
        let mut calls = 0;
        let mut retries = Vec::new();
        let result: Result<()> = retrying(&cancel, &waits, &mut |n, _| retries.push(n), || {
            calls += 1;
            Err(transient())
        });
        assert!(result.unwrap_err().is_transient());
        assert_eq!(calls, 3);
        assert_eq!(retries, vec![2, 3]);
    }

    #[test]
    fn a_slow_failure_is_not_sent_again_and_again() {
        let cancel = CancelToken::new();
        let mut calls = 0;
        let result: Result<()> = retrying_within(
            Duration::from_millis(30),
            &cancel,
            &[Duration::ZERO; 3],
            &mut |_, _| {},
            &mut || {
                calls += 1;
                std::thread::sleep(Duration::from_millis(20));
                Err(transient())
            },
        );
        assert!(result.unwrap_err().is_transient());
        assert_eq!(calls, 2);
    }

    #[test]
    fn a_retry_that_works_returns_its_answer() {
        let cancel = CancelToken::new();
        let mut calls = 0;
        let result = retrying(&cancel, &[Duration::ZERO; 3], &mut |_, _| {}, || {
            calls += 1;
            if calls < 2 {
                Err(transient())
            } else {
                Ok(calls)
            }
        });
        assert_eq!(result.unwrap(), 2);
    }

    #[test]
    fn a_refusal_is_never_sent_again() {
        let cancel = CancelToken::new();
        for error in [
            ProviderError::new("Clipy", Some(401), None),
            ProviderError::new("Clipy", Some(413), None),
            ProviderError::new("Clipy", None, Some("your monthly minutes are used up")),
        ] {
            let mut calls = 0;
            let result: Result<()> =
                retrying(&cancel, &[Duration::ZERO; 3], &mut |_, _| {}, || {
                    calls += 1;
                    Err(error.clone().into())
                });
            assert!(result.is_err());
            assert_eq!(calls, 1);
        }
    }

    #[test]
    fn only_timeouts_rate_limits_and_server_errors_are_transient() {
        for status in [408, 429, 500, 502, 503, 504] {
            assert!(
                ProviderError::new("x", Some(status), None).transient,
                "{status}"
            );
        }
        for status in [400, 401, 403, 404, 413, 422] {
            assert!(
                !ProviderError::new("x", Some(status), None).transient,
                "{status}"
            );
        }
    }
}
