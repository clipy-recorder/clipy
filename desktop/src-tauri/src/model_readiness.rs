//! When the downloaded transcription model takes over from Clipy cloud.
//! Pure std, no Tauri, so it is tested anywhere:
//! `rustc --edition 2021 --test model_readiness.rs`.
//!
//! While the model is not on the computer, Clipy cloud transcribes
//! (signed in, nothing picked). The model takes over only once
//! it is downloaded, has loaded and transcribed a warm-up clip, and was fast
//! enough on this computer. Until then, and when it is too slow, Clipy cloud
//! stays and the model is its fallback.
//!
//! The check ([`probe_audio`]): load the model and transcribe a short clip
//! once (the warm-up, which includes the load), then time a second pass
//! over the same clip, now warm. The warm pass is what a dictation pays
//! after its release, so it decides [`fast_enough`]. The result is stored
//! with the model and the app version, so it is checked again after an
//! update (the engine libraries ship with the app) and when the model
//! changes, and a failed check is tried again at the next launch.

/// The sample rate every engine takes.
pub const SAMPLE_RATE: u32 = 16_000;
/// Length of the warm-up clip.
pub const PROBE_MS: u64 = 4_000;
/// The slowest warm pass, as a fraction of the audio's length, that still
/// counts as fast: a 10 s dictation waits at most 3 s after its release.
/// Parakeet on the Neural Engine runs at about 0.02 and Parakeet English on
/// a 4-core laptop CPU at about 0.13; Clipy cloud's stream answers in 0.3 to
/// 0.6 s, so a model slower than this would make dictation feel worse.
pub const FAST_RATIO: f64 = 0.3;

/// What the last check found for a model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Loaded, transcribed, and fast enough.
    Fast,
    /// Loaded and transcribed, but too slow on this computer.
    Slow,
    /// Did not load or did not transcribe.
    Failed,
}

impl Outcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Outcome::Fast => "fast",
            Outcome::Slow => "slow",
            Outcome::Failed => "failed",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "fast" => Some(Outcome::Fast),
            "slow" => Some(Outcome::Slow),
            "failed" => Some(Outcome::Failed),
            _ => None,
        }
    }
}

/// A stored check: which model, on which app version, and what it found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Check<'a> {
    pub model: &'a str,
    pub version: &'a str,
    pub outcome: Outcome,
}

/// Where the model in use stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Readiness {
    /// No model on the computer (none chosen, or its files are gone).
    NoModel,
    /// A model is on the computer but has not passed a check on this
    /// version yet (never checked, checked on another version or for
    /// another model, or the last check failed).
    Unchecked,
    /// Checked on this version: loaded and fast enough.
    Ready,
    /// Checked on this version: works, but too slow here.
    Slow,
}

/// Where `model` (the installed model in use, if any) stands, given the
/// stored check and the running app's version.
pub fn readiness(model: Option<&str>, check: Option<&Check<'_>>, version: &str) -> Readiness {
    let Some(model) = model else {
        return Readiness::NoModel;
    };
    match check {
        Some(check) if check.model == model && check.version == version => match check.outcome {
            Outcome::Fast => Readiness::Ready,
            Outcome::Slow => Readiness::Slow,
            Outcome::Failed => Readiness::Unchecked,
        },
        _ => Readiness::Unchecked,
    }
}

/// Whether a check should run now: only for a model that has not passed
/// one on this version, and only where its answer matters (the unset
/// "Transcribe with" choice decides, and the computer is not one that stays
/// on Clipy cloud anyway).
pub fn needs_check(readiness: Readiness, default_decides: bool, stays_on_cloud: bool) -> bool {
    readiness == Readiness::Unchecked && default_decides && !stays_on_cloud
}

/// Whether the model on the computer takes over from Clipy cloud: it
/// passed the check, and the computer is not one that stays on the cloud
/// regardless (a low-end PC).
pub fn model_takes_over(readiness: Readiness, stays_on_cloud: bool) -> bool {
    readiness == Readiness::Ready && !stays_on_cloud
}

/// Whether a warm pass of `warm_ms` over `audio_ms` of audio is fast
/// enough ([`FAST_RATIO`]).
pub fn fast_enough(audio_ms: u64, warm_ms: u64) -> bool {
    audio_ms > 0 && (warm_ms as f64) <= (audio_ms as f64) * FAST_RATIO
}

/// The warm-up clip: [`PROBE_MS`] of speech-like sound at 16 kHz mono, a
/// voiced tone with harmonics and a little noise under a syllable-rate
/// envelope. Not silence, so an engine that skips quiet stretches (or cuts
/// at pauses, like Nemotron's pieces) still runs its encoder over all of
/// it. Deterministic, so every computer is timed on the same input.
pub fn probe_audio() -> Vec<f32> {
    let samples = (PROBE_MS * u64::from(SAMPLE_RATE) / 1000) as usize;
    let rate = f64::from(SAMPLE_RATE);
    let mut noise: u32 = 0x1234_5678;
    (0..samples)
        .map(|i| {
            let t = i as f64 / rate;
            // About four syllables a second.
            let envelope = 0.5 - 0.5 * (2.0 * std::f64::consts::PI * 4.0 * t).cos();
            // A pitch that wanders between about 110 and 150 Hz.
            let pitch = 130.0 + 20.0 * (2.0 * std::f64::consts::PI * 0.7 * t).sin();
            let phase = 2.0 * std::f64::consts::PI * pitch * t;
            let voiced = phase.sin() + 0.5 * (2.0 * phase).sin() + 0.25 * (3.0 * phase).sin();
            // xorshift32: the same noise everywhere.
            noise ^= noise << 13;
            noise ^= noise >> 17;
            noise ^= noise << 5;
            let hiss = (f64::from(noise) / f64::from(u32::MAX)) * 2.0 - 1.0;
            ((0.12 * voiced + 0.02 * hiss) * envelope) as f32
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(model: &'static str, version: &'static str, outcome: Outcome) -> Check<'static> {
        Check {
            model,
            version,
            outcome,
        }
    }

    #[test]
    fn no_model_on_the_computer() {
        assert_eq!(readiness(None, None, "1.2.0"), Readiness::NoModel);
        let passed = check("parakeet-en", "1.2.0", Outcome::Fast);
        assert_eq!(readiness(None, Some(&passed), "1.2.0"), Readiness::NoModel);
    }

    #[test]
    fn a_model_is_ready_only_after_a_fast_check_on_this_version() {
        assert_eq!(
            readiness(Some("parakeet-en"), None, "1.2.0"),
            Readiness::Unchecked
        );
        let passed = check("parakeet-en", "1.2.0", Outcome::Fast);
        assert_eq!(
            readiness(Some("parakeet-en"), Some(&passed), "1.2.0"),
            Readiness::Ready
        );
        // An update checks again.
        assert_eq!(
            readiness(Some("parakeet-en"), Some(&passed), "1.2.1"),
            Readiness::Unchecked
        );
        // Another model checks again.
        assert_eq!(
            readiness(Some("whisper-small"), Some(&passed), "1.2.0"),
            Readiness::Unchecked
        );
    }

    #[test]
    fn a_failed_check_is_tried_again_and_a_slow_one_is_kept() {
        let failed = check("parakeet-en", "1.2.0", Outcome::Failed);
        assert_eq!(
            readiness(Some("parakeet-en"), Some(&failed), "1.2.0"),
            Readiness::Unchecked
        );
        let slow = check("parakeet-en", "1.2.0", Outcome::Slow);
        assert_eq!(
            readiness(Some("parakeet-en"), Some(&slow), "1.2.0"),
            Readiness::Slow
        );
    }

    #[test]
    fn the_model_takes_over_only_when_ready_and_the_computer_can_run_it() {
        assert!(model_takes_over(Readiness::Ready, false));
        assert!(!model_takes_over(Readiness::Ready, true));
        assert!(!model_takes_over(Readiness::Unchecked, false));
        assert!(!model_takes_over(Readiness::Slow, false));
        assert!(!model_takes_over(Readiness::NoModel, false));
    }

    #[test]
    fn a_check_runs_only_where_its_answer_matters() {
        assert!(needs_check(Readiness::Unchecked, true, false));
        assert!(!needs_check(Readiness::Ready, true, false));
        assert!(!needs_check(Readiness::Slow, true, false));
        assert!(!needs_check(Readiness::NoModel, true, false));
        // The user chose "Transcribe with" or an engine themselves.
        assert!(!needs_check(Readiness::Unchecked, false, false));
        // A low-end PC stays on the cloud whatever the check says.
        assert!(!needs_check(Readiness::Unchecked, true, true));
    }

    #[test]
    fn fast_enough_is_at_most_three_tenths_of_the_audio() {
        assert!(fast_enough(4_000, 80));
        assert!(fast_enough(4_000, 1_200));
        assert!(!fast_enough(4_000, 1_201));
        assert!(!fast_enough(4_000, 6_000));
        assert!(!fast_enough(0, 0));
    }

    #[test]
    fn outcomes_round_trip() {
        for outcome in [Outcome::Fast, Outcome::Slow, Outcome::Failed] {
            assert_eq!(Outcome::parse(outcome.as_str()), Some(outcome));
        }
        assert_eq!(Outcome::parse("maybe"), None);
    }

    #[test]
    fn the_probe_is_four_seconds_of_sound_not_silence() {
        let audio = probe_audio();
        assert_eq!(audio.len(), 64_000);
        assert_eq!(audio, probe_audio());
        let peak = audio
            .iter()
            .fold(0f32, |peak, sample| peak.max(sample.abs()));
        assert!(peak > 0.05 && peak < 1.0, "peak {peak}");
        // Loud through most of it: every 250 ms window has sound.
        for window in audio.chunks(4_000) {
            let loudest = window
                .iter()
                .fold(0f32, |peak, sample| peak.max(sample.abs()));
            assert!(loudest > 0.02, "a quiet window: {loudest}");
        }
    }
}
