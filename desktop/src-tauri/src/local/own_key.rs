//! Transcription with a provider and the user's own key (OpenRouter, OpenAI,
//! Groq, Deepgram, AssemblyAI, ElevenLabs, Gemini), for a recording saved on
//! this computer. Chosen in the local edition's settings (`local_edition` in
//! settings.json, keys in `local-keys.json`), which both editions read: Clipy
//! Local offers it next to Apple Speech or the downloaded models, the
//! official app as "Your own key" in Settings, Transcription.
//!
//! When a provider is chosen it replaces the built-in engine for recordings
//! (Apple Speech or a downloaded model on the Mac, Clipy's server or a model
//! on Windows). Dictation keeps its own engine. The audio goes to that
//! provider only: a failure fails the take with Retry and never falls back
//! to another engine or to Clipy. Before any audio is sent, `before_send`
//! records where it is going, so the AREC never understates it.
//!
//! Clipy Local on Windows runs providers through `edition::transcribe`, which
//! predates this module; everything else comes here.
//!
//! The official app also runs Clipy transcription (beta) here: Clipy's hosted
//! service, which transcribes with Deepgram on Clipy's key, reached with the
//! signed-in Clipy token. It is a choice in Settings, Transcription on the
//! Mac, Windows and Linux, and the default on Windows and Linux until the
//! user picks a speech model. Same rules as a provider: the
//! recipient is recorded before any audio leaves, a failure fails the take
//! with Retry, nothing falls back, and Dictate keeps its engine.

use clipy_local_edition::disclosure::Recipient;
use clipy_local_edition::settings::{stt_config, transcription_plan, TranscriptionPlan};
use tauri::{AppHandle, Runtime};

use super::settings::{load_keys, load_settings};

/// What the settings ask for.
pub(crate) enum OwnKey {
    /// No provider chosen: the built-in engine transcribes.
    Off,
    /// A provider is chosen but cannot run (no key). The take ends with a gap
    /// that says so, and Retry transcribes again once it is fixed.
    Unusable(String),
    /// Clipy transcription is chosen and nobody is signed in: a gap that
    /// says to sign in, then Retry.
    #[allow(dead_code)]
    SignedOut,
    /// A provider is chosen and has its key.
    Ready {
        config: clipy_local_stt::ProviderConfig,
        recipient: Recipient,
    },
}

/// The provider the settings choose for recordings, if any.
pub(crate) fn chosen<R: Runtime>(app: &AppHandle<R>) -> OwnKey {
    let settings = load_settings(app);
    match transcription_plan(&settings) {
        TranscriptionPlan::Provider { kind, recipient } => {
            let keys = load_keys(app);
            match stt_config(
                kind,
                settings.transcription.model.as_deref(),
                keys.transcription_key(kind),
            ) {
                Ok(config) => OwnKey::Ready { config, recipient },
                Err(message) => OwnKey::Unusable(message),
            }
        }
        _ => clipy_choice(app).unwrap_or(OwnKey::Off),
    }
}

/// Whether a provider, or Clipy transcription, is chosen for recordings
/// (usable or not). Cheap: settings reads. The Mac uses it to skip Apple
/// Speech.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn provider_chosen<R: Runtime>(app: &AppHandle<R>) -> bool {
    matches!(
        transcription_plan(&load_settings(app)),
        TranscriptionPlan::Provider { .. }
    ) || clipy_chosen(app)
}

/// `config` with `words` for Clipy transcription to listen for (Deepgram
/// keyterms). Other providers are returned as they are.
pub(crate) fn with_keyterms(
    config: clipy_local_stt::ProviderConfig,
    words: Vec<String>,
) -> clipy_local_stt::ProviderConfig {
    match config {
        clipy_local_stt::ProviderConfig::Clipy { token, base_url, .. } => {
            clipy_local_stt::ProviderConfig::Clipy {
                token,
                base_url,
                keyterms: words,
            }
        }
        other => other,
    }
}

/// The recipient name of Clipy transcription.
const CLIPY: &str = "Clipy";

/// Whether `recipient` is Clipy transcription rather than a provider with
/// the user's key.
pub(crate) fn is_clipy(recipient: &Recipient) -> bool {
    recipient.name == CLIPY
}

/// Clipy transcription for recordings: chosen in Settings (Mac, Windows,
/// Linux), and the default on Windows and Linux until the user picks a
/// speech model (`settings::clipy_transcription_on`).

fn clipy_chosen<R: Runtime>(_app: &AppHandle<R>) -> bool {
    false
}

fn clipy_choice<R: Runtime>(_app: &AppHandle<R>) -> Option<OwnKey> {
    None
}

/// Clipy at the host of its API base, e.g. `https://clipy.online` gives
/// `clipy.online`.
#[allow(dead_code)]
fn clipy_recipient(base_url: &str) -> Recipient {
    let host = base_url
        .split_once("://")
        .map_or(base_url, |(_, rest)| rest)
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default();
    let host = if host.is_empty() {
        "clipy.online"
    } else {
        host
    };
    Recipient {
        name: CLIPY.into(),
        host: host.into(),
    }
}

/// The AREC's sentence on where a take's audio was sent for transcription.
#[allow(dead_code)]
pub(crate) fn sent_statement(recipient: &Recipient) -> String {
    if is_clipy(recipient) {
        format!(
            "The audio was sent to Clipy ({}), which transcribed it with Deepgram.",
            recipient.host
        )
    } else {
        format!(
            "The audio was sent to {} ({}) with your own key for transcription.",
            recipient.name, recipient.host
        )
    }
}

/// The status line while a take waits for its provider.
pub(crate) fn waiting_message(recipient: &Recipient) -> String {
    if is_clipy(recipient) {
        return "Waiting for the recording to finish, then transcribing through Clipy".into();
    }
    format!(
        "Waiting for the recording to finish, then transcribing with {} using your key",
        recipient.name
    )
}

/// The status line while the audio is with its provider.
fn sending_message(recipient: &Recipient) -> String {
    if is_clipy(recipient) {
        return "Transcribing through Clipy".into();
    }
    format!(
        "Transcribing with {} ({}) using your key",
        recipient.name, recipient.host
    )
}

/// Clipy's upload limit is 100 MB, about 54 minutes of the WAV sent. Longer
/// takes get a gap rather than a request Clipy would refuse.
const CLIPY_MAX_MS: u64 = 50 * 60 * 1000;

/// The gap for a take Clipy transcription was chosen for while signed out.
const SIGNED_OUT_GAP: &str = "0 ms: Sign in to Clipy to use Clipy transcription. No transcript was made; the recorded audio is unchanged. Sign in, then Retry.";

/// Wait for the seal, then transcribe `video` with the chosen provider.
/// `before_send` runs once, before any audio leaves, and must record the
/// recipient; if it fails nothing is sent.
#[cfg(any(target_os = "macos", target_os = "windows"))]
#[allow(clippy::too_many_arguments)]
/// How long a recording waits before asking Clipy cloud again after a
/// transient failure: three more tries over about 20 s.
const CLIPY_RETRY_WAITS: [std::time::Duration; 3] = [
    std::time::Duration::from_secs(2),
    std::time::Duration::from_secs(5),
    std::time::Duration::from_secs(15),
];

pub(crate) fn transcribe<R: Runtime>(
    app: &AppHandle<R>,
    dir: &std::path::Path,
    cancel: &std::sync::atomic::AtomicBool,
    video: &std::path::Path,
    transcript: &mut super::Transcript,
    transcript_path: &std::path::Path,
    choice: OwnKey,
    before_send: impl FnOnce(&Recipient) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use anyhow::bail;
    use clipy_local_edition::transcript as gaps;
    use clipy_local_stt::{CancelToken, SttError};

    use super::{media, status, write_json, DEVICE};

    let cancelled = || format!("Local processing cancelled. Saved files remain on this {DEVICE}.");
    // The whole take is sent, so this waits for the seal.
    while !dir.join("metadata.json").exists() {
        if cancel.load(Ordering::SeqCst) {
            bail!(cancelled());
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    let duration_ms = std::fs::read(dir.join("metadata.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|metadata| metadata["duration_ms"].as_u64())
        .unwrap_or(0);
    // A retry after a finished transcript keeps it, unless it ended on a
    // setting the user has had the chance to fix.
    if duration_ms > 0
        && transcript.through_ms >= duration_ms
        && !gaps::needs_retry(&transcript.gaps)
    {
        return Ok(());
    }
    // Pieces are not resumable: start over.
    *transcript = super::Transcript::default();
    let finish = |transcript: &mut super::Transcript, gap: &str, through_ms: u64| {
        transcript.gaps.push(gap.to_string());
        transcript.through_ms = through_ms;
        write_json(transcript_path, transcript)
    };
    let (config, recipient) = match choice {
        OwnKey::Off => bail!("No transcription provider is chosen."),
        OwnKey::Unusable(message) => {
            return finish(transcript, &gaps::missing_key_gap(&message), duration_ms);
        }
        OwnKey::SignedOut => return finish(transcript, SIGNED_OUT_GAP, duration_ms),
        OwnKey::Ready { config, recipient } => (config, recipient),
    };
    // Clipy transcription listens for the saved dictionary words only. Names
    // read from the screen stay on this computer, as that setting promises.
    let config = with_keyterms(config, crate::transcription_dictionary::saved_prompt_words());

    status(
        app,
        dir,
        "transcribing",
        "Preparing audio for transcription",
    )?;
    let Some(pcm) = media::extract_pcm(video, &dir.join("cancelled"))? else {
        return finish(transcript, gaps::NO_AUDIO_GAP, duration_ms);
    };
    if cancel.load(Ordering::SeqCst) {
        bail!(cancelled());
    }
    let pcm_ms = pcm.len() as u64 * 1000 / u64::from(media::AUDIO_SAMPLE_RATE);
    let through_ms = if duration_ms > 0 { duration_ms } else { pcm_ms };
    if is_clipy(&recipient) && pcm_ms > CLIPY_MAX_MS {
        let gap = format!(
            "0 ms: Recording is longer than {} minutes, so no transcript was requested from Clipy; the recorded audio is unchanged. To transcribe it, choose Speech model in Settings, Transcription, then Retry.",
            CLIPY_MAX_MS / 60_000
        );
        return finish(transcript, &gap, through_ms);
    }

    // Recorded before any audio leaves the computer.
    before_send(&recipient)?;
    status(app, dir, "transcribing", &sending_message(&recipient))?;

    // The providers poll a CancelToken; the job is cancelled through an
    // AtomicBool. A watcher on a scoped thread joins the two.
    let token = CancelToken::new();
    let finished = AtomicBool::new(false);
    let result = std::thread::scope(|scope| {
        scope.spawn(|| {
            while !finished.load(Ordering::SeqCst) {
                if cancel.load(Ordering::SeqCst) {
                    token.cancel();
                    return;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        });
        // Clipy cloud is asked again after a dropped connection, a timeout
        // or a server error, before the take fails with Retry.
        let waits: &[Duration] = if is_clipy(&recipient) { &CLIPY_RETRY_WAITS } else { &[] };
        let result = clipy_local_stt::transcribe_with_provider_retrying(&pcm, &config, &token, waits, |attempt, error| {
            tracing::warn!(attempt, "cloud transcription failed, trying again: {error}");
            let _ = status(
                app,
                dir,
                "transcribing",
                &format!("Clipy did not answer, trying again ({attempt} of {})", waits.len() + 1),
            );
        });
        finished.store(true, Ordering::SeqCst);
        result
    });
    drop(pcm);

    match result {
        Ok(result) => {
            transcript.segments = gaps::segment_values(
                result
                    .segments
                    .into_iter()
                    .map(|s| (s.start_ms, s.end_ms, s.text)),
                through_ms,
            );
            transcript.gaps.extend(
                result
                    .gaps
                    .iter()
                    .map(|g| gaps::gap_line(g.start_ms, g.end_ms, &g.reason)),
            );
            if transcript.segments.is_empty() && transcript.gaps.is_empty() {
                transcript.gaps.push(gaps::NO_SPEECH_GAP.to_string());
            }
            transcript.language = result.language;
            transcript.through_ms = through_ms;
            write_json(transcript_path, transcript)
        }
        Err(SttError::Cancelled) => bail!(cancelled()),
        // Provider errors name the provider and the HTTP status only, never
        // the key or a response body.
        Err(error) => bail!(
            "{}. Your recording remains on this {DEVICE}; Retry to transcribe again.",
            error.to_string().trim_end_matches('.')
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipy_is_named_at_its_api_host() {
        let clipy = clipy_recipient("https://clipy.online");
        assert!(is_clipy(&clipy));
        assert_eq!(clipy.host, "clipy.online");
        let local = clipy_recipient("http://localhost:3000/");
        assert_eq!(local.host, "localhost:3000");
        assert_eq!(
            sent_statement(&clipy),
            "The audio was sent to Clipy (clipy.online), which transcribed it with Deepgram."
        );
        assert_eq!(
            waiting_message(&clipy),
            "Waiting for the recording to finish, then transcribing through Clipy"
        );
        let provider = Recipient {
            name: "OpenRouter".into(),
            host: "openrouter.ai".into(),
        };
        assert!(!is_clipy(&provider));
        assert_eq!(
            sent_statement(&provider),
            "The audio was sent to OpenRouter (openrouter.ai) with your own key for transcription."
        );
        assert!(SIGNED_OUT_GAP.ends_with(clipy_local_edition::transcript::RETRY_HINT));
        for line in [SIGNED_OUT_GAP, &sent_statement(&clipy)] {
            assert!(!line.contains('\u{2014}'), "{line}");
        }
    }
}
