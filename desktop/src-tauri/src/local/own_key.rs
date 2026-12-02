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
        _ => OwnKey::Off,
    }
}

/// Whether a provider is chosen for recordings (with or without its key).
/// Cheap: one settings read. The Mac uses it to skip Apple Speech.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn provider_chosen<R: Runtime>(app: &AppHandle<R>) -> bool {
    matches!(
        transcription_plan(&load_settings(app)),
        TranscriptionPlan::Provider { .. }
    )
}

/// The status line while a take waits for its provider.
pub(crate) fn waiting_message(recipient: &Recipient) -> String {
    format!(
        "Waiting for the recording to finish, then transcribing with {} using your key",
        recipient.name
    )
}

/// Wait for the seal, then transcribe `video` with the chosen provider.
/// `before_send` runs once, before any audio leaves, and must record the
/// recipient; if it fails nothing is sent.
#[cfg(any(target_os = "macos", target_os = "windows"))]
#[allow(clippy::too_many_arguments)]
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
        OwnKey::Ready { config, recipient } => (config, recipient),
    };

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

    // Recorded before any audio leaves the computer.
    before_send(&recipient)?;
    status(
        app,
        dir,
        "transcribing",
        &format!(
            "Transcribing with {} ({}) using your key",
            recipient.name, recipient.host
        ),
    )?;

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
        let result = clipy_local_stt::transcribe_with_provider(&pcm, &config, &token);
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
