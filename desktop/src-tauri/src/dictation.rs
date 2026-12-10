//! Dictation (the Dictate key in `talk.rs`): the microphone only, no
//! recording. Hold the key, talk, let go, and the words are pasted.
//!
//! Nothing here starts a `RecordingController` take: no ScreenCaptureKit, no
//! encoder, no MP4, no take folder, no AREC, no moment selection and nothing
//! moved to the Trash. The microphone (the one saved in recording settings)
//! is opened with the same `MicSupervisor` a recording uses, and its audio
//! goes two ways while the user talks:
//!
//! - into `live_stt` as a dictation session, so Apple Speech (SpeechAnalyzer,
//!   or SFSpeech before macOS 26) transcribes while the key is held, with the
//!   dictionary's saved words as contextual strings. The session starts only
//!   once the account and Speech checks pass (on the first dictation the
//!   check is the Speech Recognition prompt, and both engines refuse to open
//!   before it is answered); until then the audio is held back (`Backlog`)
//!   and fed in order when it starts;
//! - into a bounded 16 kHz mono copy in memory (`Pcm16k`), which a downloaded
//!   model (Settings → Transcription) transcribes after the key is let go.
//!   Apple's live words are the fallback when the model fails or hears
//!   nothing.
//!
//! The words then get the passes every local transcript gets (junk and, when
//! turned on, English filler removal from `transcript_cleanup`, then the
//! dictionary's saved spellings) before `talk.rs` pastes them. Names from the
//! screen are not read for a dictation: the capture and text recognition can
//! take up to 2.5 s, longer than a short dictation, and the setting's names
//! belong to a recording's take.
//!
//! While it listens, a small pill near the bottom of the display under the
//! pointer shows a live mic level (`pill`), then a working state between the
//! release and the paste. Levels are the only thing sent to it; never audio
//! or words.
//!
//! The pure parts (downmix, the 16 kHz buffer, live batching, the level
//! meter, choosing whose words win) are std-only and tested on every
//! platform; the capture and the pill are macOS only, like Talk.
//!
//! Linux (X11) shares Windows' capture: no live recognizer, the downloaded
//! model transcribes the 16 kHz copy after the release. The microphone is
//! opened through cpal's ALSA host (`linux_mic`), whose default device
//! PipeWire and PulseAudio both serve.

use serde_json::Value;

/// The rate downloaded models take.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) const PCM_RATE: u32 = 16_000;
/// How much audio a live batch holds before it goes to the recognizer.
/// Batching keeps the live queue (256 messages) about ten times deeper than
/// at the microphone's own buffer size, so a slow SpeechAnalyzer start loses
/// nothing.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const LIVE_BATCH_MS: u64 = 100;
/// How often the pill gets a level, at most (about 30 a second).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const LEVEL_EVERY_MS: u64 = 33;

/// Interleaved PCM to mono, by averaging the channels of each frame.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn downmix(interleaved: &[f32], channels: u16) -> Vec<f32> {
    let channels = usize::from(channels.max(1));
    if channels == 1 {
        return interleaved.to_vec();
    }
    interleaved
        .chunks_exact(channels)
        .map(|frame| frame.iter().sum::<f32>() / channels as f32)
        .collect()
}

/// A bounded 16 kHz mono copy of what the microphone heard, for a
/// downloaded model. Downsampling averages every input sample that falls in
/// an output sample's period (an area average, which filters what would
/// otherwise alias); a microphone below 16 kHz is interpolated linearly. The
/// position is kept as an integer count of input frames, so it never drifts.
/// A rate change (the supervisor switched microphones) starts a fresh count.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) struct Pcm16k {
    out: Vec<f32>,
    cap: usize,
    rate: u32,
    in_frames: u64,
    /// The output sample being filled: its index, the sum and the count.
    current: Option<(u64, f32, u32)>,
    truncated: bool,
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
impl Pcm16k {
    pub(crate) fn new(max_seconds: u64) -> Self {
        let cap = (max_seconds * u64::from(PCM_RATE)) as usize;
        Self {
            out: Vec::with_capacity(cap.min(PCM_RATE as usize * 30)),
            cap,
            rate: 0,
            in_frames: 0,
            current: None,
            truncated: false,
        }
    }

    pub(crate) fn push(&mut self, mono: &[f32], rate: u32) {
        if rate == 0 {
            return;
        }
        if rate != self.rate {
            self.flush();
            self.rate = rate;
            self.in_frames = 0;
        }
        for &x in mono {
            let bin = self.in_frames * u64::from(PCM_RATE) / u64::from(rate);
            self.in_frames += 1;
            self.current = Some(match self.current {
                None => (bin, x, 1),
                Some((at, sum, n)) if at == bin => (at, sum + x, n + 1),
                Some((at, sum, n)) => {
                    let value = sum / n as f32;
                    self.emit(value);
                    // Output samples no input landed in (a microphone below
                    // 16 kHz): a straight line to the next input sample.
                    let gap = bin.saturating_sub(at);
                    for step in 1..gap {
                        self.emit(value + (x - value) * step as f32 / gap as f32);
                    }
                    (bin, x, 1)
                }
            });
        }
    }

    fn emit(&mut self, value: f32) {
        if self.out.len() < self.cap {
            self.out.push(value);
        } else {
            self.truncated = true;
        }
    }

    fn flush(&mut self) {
        if let Some((_, sum, n)) = self.current.take() {
            self.emit(sum / n as f32);
        }
    }

    /// The samples so far, without the one still being averaged.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub(crate) fn samples(&self) -> &[f32] {
        &self.out
    }

    /// The samples, and whether the cap cut any off.
    pub(crate) fn finish(mut self) -> (Vec<f32>, bool) {
        self.flush();
        (self.out, self.truncated)
    }
}

/// Transcribes a dictation while the key is still held. Each time the
/// speaker pauses for `CUT_PAUSE_SEC` after at least `MIN_PIECE_SEC` of new
/// audio, the audio up to that pause goes to the chosen model on a
/// background thread, so the release only waits for the words after the
/// last pause. Cuts fall inside a pause, so no word is split.
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub(crate) mod ahead {
    use super::PCM_RATE;
    use crate::transcription_models::{self, ChosenModel};
    use clipy_local_stt::audio::{detect_silences, SILENCE_NOISE_DB};
    use clipy_local_stt::{Gap, Segment, Transcript};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{mpsc, Arc};
    use std::thread::JoinHandle;

    const MIN_PIECE_SEC: usize = 5;
    /// The shortest pause cut at. The model ends every piece as a sentence
    /// (a full stop, the next piece capitalized), so a cut at a breath in
    /// mid-sentence shows up in the text. A pause this long is usually
    /// between sentences; shorter ones (`SILENCE_MIN_SEC`) often are not.
    const CUT_PAUSE_SEC: f64 = 0.8;
    /// How much new audio between looks for a pause.
    const LOOK_EVERY: usize = PCM_RATE as usize / 4;
    /// Where in a pause the cut goes, at most this far past its start.
    const CUT_INTO_PAUSE_SEC: f64 = 0.2;
    /// A tail shorter than this holds no word.
    const MIN_TAIL: usize = PCM_RATE as usize * 3 / 10;

    type Part = (usize, Result<Transcript, String>);

    pub(crate) struct Ahead {
        model: ChosenModel,
        words: Arc<Vec<String>>,
        /// Samples handed to the background thread.
        handed: usize,
        /// Length at the last look.
        looked: usize,
        jobs: Option<mpsc::Sender<(usize, Vec<f32>)>>,
        join: Option<JoinHandle<Vec<Part>>>,
        cancel: Arc<AtomicBool>,
    }

    impl Ahead {
        pub(crate) fn start(model: ChosenModel, words: Vec<String>) -> std::io::Result<Self> {
            let words = Arc::new(words);
            let cancel = Arc::new(AtomicBool::new(false));
            let (jobs, rx) = mpsc::channel::<(usize, Vec<f32>)>();
            let (thread_words, thread_cancel) = (words.clone(), cancel.clone());
            let join = std::thread::Builder::new()
                .name("clipy-dictation-ahead".into())
                .spawn(move || {
                    let mut parts = Vec::new();
                    for (at, pcm) in rx {
                        if thread_cancel.load(Ordering::SeqCst) {
                            break;
                        }
                        let result =
                            transcription_models::transcribe(model, &pcm, &thread_cancel, &thread_words);
                        parts.push((at, result));
                    }
                    parts
                })?;
            Ok(Self {
                model,
                words,
                handed: 0,
                looked: 0,
                jobs: Some(jobs),
                join: Some(join),
                cancel,
            })
        }

        pub(crate) fn model(&self) -> ChosenModel {
            self.model
        }

        /// Called with the whole dictation so far; cheap between looks.
        pub(crate) fn offer(&mut self, pcm: &[f32]) {
            if pcm.len() < self.looked + LOOK_EVERY {
                return;
            }
            self.looked = pcm.len();
            let Some(cut) = next_cut(&pcm[self.handed..]) else {
                return;
            };
            let piece = pcm[self.handed..self.handed + cut].to_vec();
            let sent = self.jobs.as_ref().is_some_and(|jobs| jobs.send((self.handed, piece)).is_ok());
            if sent {
                self.handed += cut;
            }
        }

        /// Waits for the pieces already handed over, transcribes the rest,
        /// and joins them onto one timeline. Blocking.
        pub(crate) fn finish(self, pcm: &[f32]) -> Result<Transcript, String> {
            self.finish_or_stop(pcm, &AtomicBool::new(false))
        }

        /// `finish`, given up as soon as `stop` is set: the piece in progress
        /// and the tail see it, and no further piece starts.
        pub(crate) fn finish_or_stop(mut self, pcm: &[f32], stop: &AtomicBool) -> Result<Transcript, String> {
            drop(self.jobs.take());
            let join = self.join.take().ok_or("the dictation transcriber stopped")?;
            while !join.is_finished() {
                if stop.load(Ordering::SeqCst) {
                    self.cancel.store(true, Ordering::SeqCst);
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            let mut parts = join.join().map_err(|_| "the dictation transcriber stopped")?;
            if stop.load(Ordering::SeqCst) {
                return Err("transcription cancelled".into());
            }
            let pieces = parts.len();
            let handed = self.handed.min(pcm.len());
            if pcm.len() - handed >= MIN_TAIL {
                let tail = transcription_models::transcribe(self.model, &pcm[handed..], stop, &self.words);
                parts.push((handed, tail));
            }
            tracing::info!(
                pieces,
                ahead_ms = handed as u64 * 1000 / u64::from(PCM_RATE),
                tail_ms = (pcm.len() - handed) as u64 * 1000 / u64::from(PCM_RATE),
                "dictation transcribed ahead"
            );
            let parts = parts
                .into_iter()
                .map(|(at, result)| result.map(|t| (at, t)))
                .collect::<Result<Vec<_>, _>>()?;
            complete_transcript(join_parts(parts))
        }
    }

    impl Drop for Ahead {
        /// An abandoned dictation: the thread stops after its current piece.
        fn drop(&mut self) {
            self.cancel.store(true, Ordering::SeqCst);
        }
    }

    /// Where to cut `fresh` (audio not yet handed over): inside the latest
    /// pause of `CUT_PAUSE_SEC` or more that starts at least `MIN_PIECE_SEC`
    /// in.
    pub(crate) fn next_cut(fresh: &[f32]) -> Option<usize> {
        let min = MIN_PIECE_SEC * PCM_RATE as usize;
        if fresh.len() < min {
            return None;
        }
        let rate = f64::from(PCM_RATE);
        detect_silences(fresh, SILENCE_NOISE_DB, CUT_PAUSE_SEC)
            .iter()
            .rev()
            .map(|pause| {
                let into = CUT_INTO_PAUSE_SEC.min((pause.end_sec - pause.start_sec) / 2.0);
                ((pause.start_sec + into) * rate) as usize
            })
            .find(|&cut| cut >= min && cut <= fresh.len())
    }

    /// Use complete background words, otherwise transcribe the whole audio once.
    /// A failed recovery stays an error; partial text must not reach the paste path.
    pub(crate) fn finish_or_transcribe(
        ahead: Option<Ahead>,
        pcm: &[f32],
        whole: impl FnOnce(&[f32]) -> Result<Transcript, String>,
    ) -> Result<Transcript, String> {
        if let Some(ahead) = ahead {
            match ahead.finish(pcm) {
                Ok(transcript) => return Ok(transcript),
                Err(error) => {
                    tracing::warn!("dictation pieces failed, transcribing it whole: {error}");
                }
            }
        }
        whole(pcm).and_then(complete_transcript)
    }

    /// On-device models report failed speech pieces as gaps, not necessarily
    /// as an error. Silence is skipped without a gap. Dictation cannot show
    /// missing-audio markers in pasted text, so it requires a complete result.
    fn complete_transcript(transcript: Transcript) -> Result<Transcript, String> {
        if transcript.gaps.is_empty() {
            Ok(transcript)
        } else {
            Err("the dictation model could not transcribe all of the audio".into())
        }
    }

    /// Pieces transcribed separately, each starting `at` samples in, as one
    /// transcript.
    pub(crate) fn join_parts(parts: Vec<(usize, Transcript)>) -> Transcript {
        let ms = |at: usize| at as u64 * 1000 / u64::from(PCM_RATE);
        let language = parts
            .iter()
            .filter(|(_, t)| t.language.is_some())
            .max_by_key(|(_, t)| t.segments.iter().map(|s| s.text.len()).sum::<usize>())
            .and_then(|(_, t)| t.language.clone());
        let engine = parts.first().map(|(_, t)| t.engine.clone()).unwrap_or_default();
        let mut segments: Vec<Segment> = Vec::new();
        let mut gaps = Vec::new();
        for (at, t) in parts {
            let shift = ms(at);
            // The model ends every piece with a full stop; a piece that goes
            // on in lowercase was cut mid-sentence.
            let continues = t
                .segments
                .first()
                .and_then(|s| s.text.trim_start().chars().next())
                .is_some_and(char::is_lowercase);
            if continues {
                if let Some(last) = segments.last_mut() {
                    let trimmed = last.text.trim_end();
                    if trimmed.ends_with('.') && !trimmed.ends_with("..") {
                        last.text = trimmed[..trimmed.len() - 1].to_string();
                    }
                }
            }
            segments.extend(t.segments.into_iter().map(|s| Segment {
                start_ms: s.start_ms + shift,
                end_ms: s.end_ms + shift,
                text: s.text,
            }));
            gaps.extend(t.gaps.into_iter().map(|g| Gap {
                start_ms: g.start_ms + shift,
                end_ms: g.end_ms + shift,
                reason: g.reason,
            }));
        }
        Transcript {
            segments,
            engine,
            language,
            gaps,
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn audio(spans: &[(f64, bool)]) -> Vec<f32> {
            let mut pcm = Vec::new();
            for &(sec, speech) in spans {
                let n = (sec * f64::from(PCM_RATE)) as usize;
                pcm.extend((0..n).map(|i| if speech { (i as f32 * 0.07).sin() * 0.5 } else { 0.0 }));
            }
            pcm
        }

        fn part(text: &str, failed: bool) -> Transcript {
            Transcript {
                segments: vec![Segment {
                    start_ms: 0,
                    end_ms: 1000,
                    text: text.into(),
                }],
                engine: "local:english-words".into(),
                language: Some("en".into()),
                gaps: if failed {
                    vec![Gap {
                        start_ms: 1000,
                        end_ms: 2000,
                        reason: "the local model could not transcribe this part".into(),
                    }]
                } else {
                    Vec::new()
                },
            }
        }

        // Finished background jobs, with all audio already handed over. No model is invoked.
        fn finished(parts: Vec<Part>) -> Ahead {
            Ahead {
                model: ChosenModel::Sherpa(clipy_local_stt::LocalModelId::EnglishWords),
                words: Arc::new(vec!["Clipy".into()]),
                handed: PCM_RATE as usize * 8,
                looked: PCM_RATE as usize * 8,
                jobs: None,
                join: Some(std::thread::spawn(move || parts)),
                cancel: Arc::new(AtomicBool::new(false)),
            }
        }

        #[test]
        fn failed_audio_in_successful_parts_reaches_whole_recording_fallback() {
            let pcm = vec![0.0; PCM_RATE as usize * 8];
            let parts = vec![
                (0, Ok(part("First sentence.", false))),
                (PCM_RATE as usize * 6, Ok(part("Partial sentence.", true))),
            ];
            let mut retried = false;
            let result = finish_or_transcribe(Some(finished(parts)), &pcm, |whole_pcm| {
                assert_eq!(whole_pcm, pcm.as_slice());
                retried = true;
                Ok::<_, String>(part("First sentence. Complete second sentence.", false))
            })
            .unwrap();
            assert!(
                retried,
                "failed audio must trigger the existing whole-recording fallback"
            );
            assert!(result.gaps.is_empty());
            assert_eq!(
                result.segments[0].text,
                "First sentence. Complete second sentence."
            );
        }

        #[test]
        fn complete_background_transcription_does_not_retry() {
            let pcm = vec![0.0; PCM_RATE as usize * 8];
            let result = finish_or_transcribe(
                Some(finished(vec![(0, Ok(part("Complete sentence.", false)))])),
                &pcm,
                |_| -> Result<Transcript, String> { panic!("unexpected retry") },
            )
            .unwrap();
            assert_eq!(result.segments[0].text, "Complete sentence.");
        }

        #[test]
        fn silence_without_failed_audio_is_a_complete_result() {
            let silence = Transcript {
                segments: vec![],
                engine: "local:english-words".into(),
                language: None,
                gaps: vec![],
            };
            assert_eq!(complete_transcript(silence.clone()).unwrap(), silence);
            let joined = finished(vec![(0, Ok(silence))])
                .finish(&vec![0.0; PCM_RATE as usize * 8])
                .unwrap();
            assert!(joined.segments.is_empty());
            assert!(joined.gaps.is_empty());
        }

        #[test]
        fn incomplete_or_failed_whole_recovery_is_not_accepted() {
            for recovery in [
                Ok(part("Still incomplete.", true)),
                Err("decoder failed".into()),
            ] {
                let mut retries = 0;
                let result = finish_or_transcribe(
                    Some(finished(vec![(0, Ok(part("Incomplete.", true)))])),
                    &vec![0.0; PCM_RATE as usize * 8],
                    |_| {
                        retries += 1;
                        recovery
                    },
                );
                assert_eq!(retries, 1);
                assert!(result.is_err());
            }
        }

        #[test]
        fn background_error_still_allows_complete_recovery() {
            let result = finish_or_transcribe(
                Some(finished(vec![(0, Err("decoder failed".into()))])),
                &vec![0.0; PCM_RATE as usize * 8],
                |_| Ok(part("Recovered.", false)),
            )
            .unwrap();
            assert_eq!(result.segments[0].text, "Recovered.");
        }

        #[test]
        fn without_background_work_the_whole_result_must_also_be_complete() {
            for failed in [false, true] {
                let mut calls = 0;
                let result = finish_or_transcribe(None, &[0.0], |pcm| {
                    calls += 1;
                    assert_eq!(pcm, &[0.0]);
                    Ok(part("Words.", failed))
                });
                assert_eq!(calls, 1);
                assert_eq!(result.is_err(), failed);
            }
        }

        #[test]
        fn abandoning_background_dictation_still_signals_cancellation() {
            let ahead = finished(vec![]);
            let cancel = ahead.cancel.clone();
            assert!(!cancel.load(Ordering::SeqCst));
            drop(ahead);
            assert!(cancel.load(Ordering::SeqCst));
        }

        #[test]
        fn cuts_inside_a_long_pause_after_five_seconds_only() {
            let rate = PCM_RATE as usize;
            assert_eq!(next_cut(&audio(&[(4.0, true)])), None);
            // A pause at 2 s is too early; speech with no pause gives no cut.
            assert_eq!(next_cut(&audio(&[(2.0, true), (1.0, false), (4.0, true)])), None);
            assert_eq!(next_cut(&audio(&[(7.0, true)])), None);
            // A short breath, as in mid-sentence, is not cut at.
            assert_eq!(next_cut(&audio(&[(6.0, true), (0.5, false), (1.0, true)])), None);
            let cut = next_cut(&audio(&[(6.0, true), (1.0, false), (1.0, true)])).unwrap();
            assert!(cut > 6 * rate && cut < 6 * rate + rate * 6 / 10, "{cut}");
            // A pause still running at the end is cut into, too.
            let cut = next_cut(&audio(&[(6.0, true), (0.9, false)])).unwrap();
            assert!(cut > 6 * rate && cut <= 6 * rate + rate / 2, "{cut}");
        }

        #[test]
        fn joined_parts_land_on_one_timeline() {
            let part = |text: &str, language: Option<&str>| Transcript {
                segments: vec![Segment {
                    start_ms: 100,
                    end_ms: 900,
                    text: text.into(),
                }],
                engine: "local:parakeet-en".into(),
                language: language.map(str::to_string),
                gaps: vec![],
            };
            let joined = join_parts(vec![
                (0, part("first sentence here.", Some("en"))),
                (PCM_RATE as usize * 6, part("and it goes on.", None)),
                (PCM_RATE as usize * 9, part("New sentence.", None)),
            ]);
            let times: Vec<_> = joined.segments.iter().map(|s| (s.start_ms, s.end_ms)).collect();
            assert_eq!(times, [(100, 900), (6100, 6900), (9100, 9900)]);
            let texts: Vec<_> = joined.segments.iter().map(|s| s.text.as_str()).collect();
            assert_eq!(texts, ["first sentence here", "and it goes on.", "New sentence."]);
            assert_eq!(joined.language.as_deref(), Some("en"));
            assert_eq!(joined.engine, "local:parakeet-en");
        }
    }
}

/// Groups mono microphone audio into `LIVE_BATCH_MS` batches for the live
/// recognizer, each stamped with where it starts on the dictation's clock.
/// The clock counts frames exactly (see `live_stt::FedClock` for why a
/// per-chunk floor would drift) and carries across a rate change.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Default)]
pub(crate) struct LiveBatcher {
    samples: Vec<f32>,
    rate: u32,
    start_ms: u64,
    base_ms: u64,
    frames: u64,
}

/// One batch: mono samples, their rate, and their start in milliseconds.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) type LiveBatch = (Vec<f32>, u32, u64);

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
impl LiveBatcher {
    fn clock_ms(&self) -> u64 {
        if self.rate == 0 {
            self.base_ms
        } else {
            self.base_ms + self.frames * 1000 / u64::from(self.rate)
        }
    }

    pub(crate) fn push(&mut self, mono: &[f32], rate: u32) -> Vec<LiveBatch> {
        let mut ready = Vec::new();
        if rate == 0 || mono.is_empty() {
            return ready;
        }
        if rate != self.rate {
            ready.extend(self.flush());
            self.base_ms = self.clock_ms();
            self.frames = 0;
            self.rate = rate;
            self.start_ms = self.base_ms;
        }
        if self.samples.is_empty() {
            self.start_ms = self.clock_ms();
        }
        self.samples.extend_from_slice(mono);
        self.frames += mono.len() as u64;
        let batch = (u64::from(rate) * LIVE_BATCH_MS / 1000) as usize;
        if self.samples.len() >= batch.max(1) {
            ready.extend(self.flush());
        }
        ready
    }

    pub(crate) fn flush(&mut self) -> Option<LiveBatch> {
        if self.samples.is_empty() {
            return None;
        }
        Some((std::mem::take(&mut self.samples), self.rate, self.start_ms))
    }
}

/// Live batches held back until recognition may start (Speech Recognition
/// still being authorized, the account check still running, or a
/// recording's session still finishing). Bounded below the live queue's
/// depth (256 messages), so handing the whole backlog over at once never
/// overflows it; past the bound the oldest batches go first, and how much
/// went is reported.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Default)]
pub(crate) struct Backlog {
    batches: std::collections::VecDeque<LiveBatch>,
    ms: u64,
    dropped_ms: u64,
}

/// At most this much audio is held back.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const BACKLOG_MAX_MS: u64 = 20_000;
/// And at most this many batches (a rate change can make short ones).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const BACKLOG_MAX_BATCHES: usize = 200;

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn batch_ms((samples, rate, _): &LiveBatch) -> u64 {
    if *rate == 0 {
        0
    } else {
        samples.len() as u64 * 1000 / u64::from(*rate)
    }
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
impl Backlog {
    pub(crate) fn push(&mut self, batch: LiveBatch) {
        self.ms += batch_ms(&batch);
        self.batches.push_back(batch);
        while self.batches.len() > BACKLOG_MAX_BATCHES || self.ms > BACKLOG_MAX_MS {
            let Some(oldest) = self.batches.pop_front() else {
                break;
            };
            let ms = batch_ms(&oldest);
            self.ms -= ms;
            self.dropped_ms += ms;
        }
    }

    /// Everything held, oldest first, and how many milliseconds were
    /// dropped. Leaves the backlog empty.
    pub(crate) fn take(&mut self) -> (Vec<LiveBatch>, u64) {
        let batches = std::mem::take(&mut self.batches).into_iter().collect();
        let dropped = std::mem::take(&mut self.dropped_ms);
        self.ms = 0;
        (batches, dropped)
    }
}

/// Turns per-chunk levels into at most one level every `LEVEL_EVERY_MS`: the
/// loudest since the last one, so a short syllable still moves the bars.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Default)]
pub(crate) struct LevelMeter {
    peak: f32,
    last_ms: Option<u64>,
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
impl LevelMeter {
    pub(crate) fn observe(&mut self, level: f32, now_ms: u64) -> Option<f32> {
        let level = if level.is_finite() {
            level.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.peak = self.peak.max(level);
        if self
            .last_ms
            .is_some_and(|last| now_ms.saturating_sub(last) < LEVEL_EVERY_MS)
        {
            return None;
        }
        self.last_ms = Some(now_ms);
        Some(std::mem::take(&mut self.peak))
    }
}

/// What a downloaded model made of the dictation.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Debug)]
pub(crate) enum ModelHeard {
    /// Apple Speech is the chosen engine.
    NotChosen,
    /// The model errored; Apple's words stand.
    Failed,
    /// The model ran and heard nothing.
    Empty,
    /// The model's segments (Apple's kept where the model left a gap).
    Heard {
        segments: Vec<Value>,
        language: Option<String>,
    },
}

/// What Apple's live session made of it.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Debug)]
pub(crate) struct LiveHeard {
    pub segments: Vec<Value>,
    /// The session opened and audio reached it, so no segments means
    /// silence rather than a failure.
    pub usable: bool,
}

/// The segments to paste from, before cleanup and the dictionary.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Debug)]
pub(crate) struct Picked {
    pub segments: Vec<Value>,
    pub language: Option<String>,
    /// `model`, `apple` or `none`, for the log.
    pub source: &'static str,
    /// No engine produced a usable answer, so "nothing heard" would be a lie.
    pub failed: bool,
}

/// The model's words when it heard something, else Apple's. `failed` only
/// when neither engine can vouch that the silence was real.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn pick(
    model: ModelHeard,
    live: Option<LiveHeard>,
    apple_language: Option<String>,
) -> Picked {
    let model_heard_silence = matches!(model, ModelHeard::Empty);
    if let ModelHeard::Heard { segments, language } = model {
        if !segments.is_empty() {
            return Picked {
                segments,
                language,
                source: "model",
                failed: false,
            };
        }
    }
    match live {
        Some(live) => Picked {
            failed: live.segments.is_empty() && !live.usable && !model_heard_silence,
            segments: live.segments,
            language: apple_language,
            source: "apple",
        },
        None => Picked {
            segments: Vec::new(),
            language: apple_language,
            source: "none",
            failed: !model_heard_silence,
        },
    }
}

/// What a finished dictation does.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Paste(String),
    NothingHeard,
    Failed,
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn outcome(words: Option<String>, failed: bool) -> Outcome {
    match words
        .map(|w| w.trim().to_string())
        .filter(|w| !w.is_empty())
    {
        Some(words) => Outcome::Paste(words),
        None if failed => Outcome::Failed,
        None => Outcome::NothingHeard,
    }
}

#[cfg(target_os = "macos")]
pub(crate) use mac::{start, Capture};

#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use crate::capture::audio::MicSupervisor;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::thread::JoinHandle;
    use std::time::{Duration, Instant};
    use tauri::AppHandle;
    use tokio::sync::mpsc::error::TryRecvError;

    /// Audio kept for a downloaded model: `talk::MAX_TAKE` plus a margin.
    const MAX_PCM_SECONDS: u64 = crate::talk::MAX_TAKE.as_secs() + 10;

    /// A running dictation capture. Dropping it without `stop` or `abort`
    /// leaves the thread to stop the microphone and exit on its own; always
    /// end it.
    pub(crate) struct Capture {
        flags: Arc<Flags>,
        join: Option<JoinHandle<(Vec<f32>, Option<super::ahead::Ahead>)>>,
        /// The Clipy cloud stream this capture feeds, when one was opened.
        stream: Option<crate::cloud_stream::Stream>,
    }

    /// What `talk.rs` has decided, read by the capture thread.
    #[derive(Default)]
    struct Flags {
        /// The key was let go (or Esc): stop the microphone now and keep
        /// nothing heard after it.
        released: AtomicBool,
        /// The account and Speech checks passed: live recognition may start.
        recognize: AtomicBool,
        /// Throw the audio away; never start recognition.
        discard: AtomicBool,
        /// Finish and return the 16 kHz copy.
        done: AtomicBool,
        /// The microphone is closed: nothing played from now on (the Stop
        /// cue) can reach the 16 kHz copy or the live session.
        mic_stopped: AtomicBool,
    }

    /// Opens the microphone (blocking, up to the supervisor's 5 s) and starts
    /// the capture thread. Live recognition does not start yet: on the first
    /// dictation Speech Recognition may not be authorized, and both engines
    /// refuse to open until it is. The thread holds the batches back
    /// (`Backlog`) until `recognize`, then starts the session and feeds them
    /// in order. The 16 kHz copy for a downloaded model is kept either way,
    /// and `ahead`, when given, transcribes it with that model at each pause
    /// while the key is held, as on Windows.
    pub(crate) fn start(
        app: &AppHandle,
        device_id: Option<String>,
        ahead: Option<super::ahead::Ahead>,
        stream: Option<(crate::cloud_stream::Feed, crate::cloud_stream::Stream)>,
    ) -> anyhow::Result<Capture> {
        let mut stream = stream;
        let opened = MicSupervisor::start(device_id, Box::new(|_| {}));
        if opened.is_err() {
            // No audio will come: stop the stream before it asks for a token.
            if let Some((_, stream)) = stream.take() {
                stream.abort();
            }
        }
        let (mic, rx) = opened.map_err(|error| {
            // Not interpolated: the cpal error names the device, and this
            // message reaches the notification and the warning log, as
            // recording.rs does for the same failure.
            tracing::debug!(?error, "dictation microphone failure details");
            anyhow::anyhow!(crate::i18n::t("errors.dictationMicUnavailable"))
        })?;
        let flags = Arc::new(Flags::default());
        let thread_flags = flags.clone();
        let thread_app = app.clone();
        let (feed, stream) = match stream {
            Some((feed, stream)) => (Some(feed), Some(stream)),
            None => (None, None),
        };
        let join = std::thread::Builder::new()
            .name("clipy-dictation".into())
            .spawn(move || pump(thread_app, mic, rx, thread_flags, ahead, feed))?;
        Ok(Capture {
            flags,
            join: Some(join),
            stream,
        })
    }

    impl Capture {
        /// The key was let go or Esc pressed, possibly while the account and
        /// Speech checks are still running: the microphone stops now, and
        /// nothing said after this reaches the paste. Never blocks.
        pub(crate) fn release(&self) {
            self.flags.released.store(true, Ordering::SeqCst);
        }

        /// True once the capture thread has closed the microphone (after
        /// `release`). Never blocks.
        pub(crate) fn mic_stopped(&self) -> bool {
            self.flags.mic_stopped.load(Ordering::SeqCst)
        }

        /// The checks passed: start live recognition and feed it what was
        /// held back. Never blocks.
        pub(crate) fn recognize(&self) {
            self.flags.recognize.store(true, Ordering::SeqCst);
        }

        /// The account check passed: the Clipy cloud stream may send audio.
        pub(crate) fn allow_stream(&self) {
            if let Some(stream) = &self.stream {
                stream.allow();
            }
        }

        /// The Clipy cloud stream, to read after `stop`, which finalizes it.
        pub(crate) fn take_stream(&mut self) -> Option<crate::cloud_stream::Stream> {
            self.stream.take()
        }

        /// Stops the microphone, hands the last audio to the live session and
        /// returns the 16 kHz copy, with the transcriber that worked through
        /// it during the hold. Blocking.
        pub(crate) fn stop(mut self) -> (Vec<f32>, Option<super::ahead::Ahead>) {
            self.flags.released.store(true, Ordering::SeqCst);
            self.flags.done.store(true, Ordering::SeqCst);
            self.join
                .take()
                .and_then(|join| join.join().ok())
                .unwrap_or_default()
        }

        /// Stops everything and keeps nothing (Esc, an accidental tap, a
        /// failed check, a recording that started). Blocking.
        pub(crate) fn abort(mut self) {
            self.flags.discard.store(true, Ordering::SeqCst);
            if let Some(stream) = self.stream.take() {
                stream.abort();
            }
            drop(self.stop());
            crate::local::live_stt::abort_dictation();
        }
    }

    impl Drop for Capture {
        fn drop(&mut self) {
            if self.join.is_some() {
                self.flags.discard.store(true, Ordering::SeqCst);
                self.flags.released.store(true, Ordering::SeqCst);
                self.flags.done.store(true, Ordering::SeqCst);
            }
        }
    }

    /// How often a live session that could not open is tried again (a
    /// recording's session still finishing, or the engine refusing).
    const RETRY_EVERY: Duration = Duration::from_millis(100);

    struct Pump {
        app: AppHandle,
        flags: Arc<Flags>,
        started: Instant,
        pcm: Pcm16k,
        batcher: LiveBatcher,
        meter: LevelMeter,
        backlog: Backlog,
        live: bool,
        last_try: Option<Instant>,
        chunks: u64,
        /// The Clipy cloud stream's end, and how much of `pcm` it has been
        /// sent. Dropped with the pump, which finalizes the stream.
        feed: Option<crate::cloud_stream::Feed>,
        fed: usize,
        /// The downloaded model working through `pcm` at each pause.
        ahead: Option<super::ahead::Ahead>,
    }

    impl Pump {
        fn chunk(&mut self, samples: &[f32], rate: u32, channels: u16, levels: bool) {
            self.chunks += 1;
            let mono = downmix(samples, channels);
            self.pcm.push(&mono, rate);
            if let Some(ahead) = self.ahead.as_mut() {
                ahead.offer(self.pcm.samples());
            }
            if let Some(feed) = &self.feed {
                let heard = self.pcm.samples();
                feed.send(&heard[self.fed.min(heard.len())..]);
                self.fed = heard.len();
            }
            if levels {
                let now_ms = self.started.elapsed().as_millis() as u64;
                let level = crate::capture::level::samples_level(samples);
                if let Some(level) = self.meter.observe(level, now_ms) {
                    pill::level(&self.app, level);
                }
            }
            for batch in self.batcher.push(&mono, rate) {
                self.batch(batch);
            }
        }

        fn batch(&mut self, batch: LiveBatch) {
            if self.live {
                let (samples, rate, start_ms) = batch;
                crate::local::live_stt::push_dictation(&samples, rate, 1, start_ms);
            } else {
                self.backlog.push(batch);
                self.try_start(false);
            }
        }

        /// Starts the live session once the checks passed and the session is
        /// free, then feeds it everything held back, in order. `now` skips
        /// the retry interval (the last chance before the result is read).
        fn try_start(&mut self, now: bool) {
            if self.live
                || !self.flags.recognize.load(Ordering::SeqCst)
                || self.flags.discard.load(Ordering::SeqCst)
            {
                return;
            }
            if !now && self.last_try.is_some_and(|at| at.elapsed() < RETRY_EVERY) {
                return;
            }
            self.last_try = Some(Instant::now());
            match crate::local::live_stt::begin_dictation() {
                Ok(()) => {
                    self.live = true;
                    let (held, dropped_ms) = self.backlog.take();
                    if dropped_ms > 0 {
                        tracing::info!(
                            dropped_ms,
                            "dictation held more audio than the live queue takes"
                        );
                    }
                    for (samples, rate, start_ms) in held {
                        crate::local::live_stt::push_dictation(&samples, rate, 1, start_ms);
                    }
                }
                Err(error) => {
                    tracing::debug!("dictation live transcription not started yet: {error:#}");
                }
            }
        }
    }

    fn pump(
        app: AppHandle,
        mic: MicSupervisor,
        mut rx: tokio::sync::mpsc::Receiver<crate::capture::audio::AudioPcmF32>,
        flags: Arc<Flags>,
        ahead: Option<super::ahead::Ahead>,
        feed: Option<crate::cloud_stream::Feed>,
    ) -> (Vec<f32>, Option<super::ahead::Ahead>) {
        let mut pump = Pump {
            app,
            flags: flags.clone(),
            started: Instant::now(),
            pcm: Pcm16k::new(MAX_PCM_SECONDS),
            batcher: LiveBatcher::default(),
            meter: LevelMeter::default(),
            backlog: Backlog::default(),
            live: false,
            last_try: None,
            chunks: 0,
            feed,
            fed: 0,
            ahead,
        };
        let mut mic = Some(mic);
        let mut mic_gone = false;
        loop {
            if mic.is_some() && (mic_gone || flags.released.load(Ordering::SeqCst)) {
                // Stop the microphone first, then take what it already
                // delivered, so the last syllable before the release is kept
                // and nothing after it is.
                if let Some(mic) = mic.take() {
                    if let Err(error) = mic.stop() {
                        tracing::warn!("dictation microphone stop failed: {error:#}");
                    }
                }
                // What is drained below was captured before the stop.
                flags.mic_stopped.store(true, Ordering::SeqCst);
                while let Ok(chunk) = rx.try_recv() {
                    pump.chunk(&chunk.samples, chunk.sample_rate, chunk.channels, false);
                }
                if let Some(batch) = pump.batcher.flush() {
                    pump.batch(batch);
                }
            }
            let done = flags.done.load(Ordering::SeqCst);
            pump.try_start(done);
            if done {
                break;
            }
            if mic.is_none() {
                // Released while the checks run: wait for their outcome.
                std::thread::sleep(Duration::from_millis(10));
                continue;
            }
            match rx.try_recv() {
                Ok(chunk) => pump.chunk(&chunk.samples, chunk.sample_rate, chunk.channels, true),
                Err(TryRecvError::Empty) => std::thread::sleep(Duration::from_millis(5)),
                Err(TryRecvError::Disconnected) => mic_gone = true,
            }
        }
        if !pump.live && !flags.discard.load(Ordering::SeqCst) {
            tracing::info!(
                recognize = flags.recognize.load(Ordering::SeqCst),
                "dictation live transcription never started"
            );
        }
        let (pcm, truncated) = std::mem::replace(&mut pump.pcm, Pcm16k::new(0)).finish();
        tracing::info!(
            chunks = pump.chunks,
            audio_ms = pcm.len() as u64 * 1000 / u64::from(PCM_RATE),
            truncated,
            "dictation capture stopped"
        );
        (pcm, pump.ahead.take())
    }

}

#[cfg(any(target_os = "windows", target_os = "linux"))]
pub(crate) use win::{start, Capture, Heard};

/// Windows: the same microphone-only capture, with no live recognizer
/// (Windows has no on-device engine to stream to). The audio goes into the
/// 16 kHz copy and the pill's level meter; on release the downloaded model
/// transcribes the copy (`talk.rs`). The microphone is the one saved in
/// recording settings, opened with the recorder's WASAPI capturer
/// (`capture::windows::MicCapturer`); when that device is gone, the default
/// microphone is used rather than refusing to dictate.
///
/// Linux runs this same module with `linux_mic::MicCapturer` in place of
/// the WASAPI one.
#[cfg(any(target_os = "windows", target_os = "linux"))]
mod win {
    #[cfg(target_os = "linux")]
    use super::linux_mic::{AudioChunk, MicCapturer};
    use super::*;
    #[cfg(target_os = "windows")]
    use crate::capture::windows::{AudioChunk, MicCapturer};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::thread::JoinHandle;
    use std::time::{Duration, Instant};
    use tauri::AppHandle;
    use tokio::sync::mpsc::error::TryRecvError;

    /// Audio kept for the model: `talk::MAX_TAKE` plus a margin.
    const MAX_PCM_SECONDS: u64 = crate::talk::MAX_TAKE.as_secs() + 10;

    /// A running dictation capture. Always end it with `stop` or `abort`;
    /// dropping it tells the thread to stop the microphone and exit.
    pub(crate) struct Capture {
        flags: Arc<Flags>,
        join: Option<JoinHandle<Heard>>,
        /// The Clipy cloud stream this capture feeds, when one was opened.
        stream: Option<crate::cloud_stream::Stream>,
    }

    /// What a stopped capture hands back: the 16 kHz copy, and the
    /// transcriber that has been working through it during the hold.
    #[derive(Default)]
    pub(crate) struct Heard {
        pub(crate) pcm: Vec<f32>,
        pub(crate) ahead: Option<super::ahead::Ahead>,
    }

    #[derive(Default)]
    struct Flags {
        /// The key was let go (or Esc): stop the microphone now.
        released: AtomicBool,
        /// Throw the audio away.
        discard: AtomicBool,
        /// Finish and return the 16 kHz copy.
        done: AtomicBool,
        /// The microphone is closed: nothing played from now on (the Stop
        /// cue) can reach the 16 kHz copy.
        mic_stopped: AtomicBool,
    }

    /// Opens the microphone and starts the capture thread. Call it off the
    /// async runtime's worker threads (`spawn_blocking`): opening a WASAPI
    /// stream can take a moment, and the capturer needs the runtime's
    /// context for its forwarding task.
    pub(crate) fn start(
        app: &AppHandle,
        device_id: Option<String>,
        ahead: Option<super::ahead::Ahead>,
        stream: Option<(crate::cloud_stream::Feed, crate::cloud_stream::Stream)>,
    ) -> anyhow::Result<Capture> {
        let mut stream = stream;
        let opened = MicCapturer::start_with_device(device_id.as_deref()).or_else(|error| {
            if device_id.is_none() {
                return Err(error);
            }
            tracing::info!("saved dictation microphone unavailable, using the default one");
            tracing::debug!(?error, "saved dictation microphone failure details");
            MicCapturer::start_with_device(None)
        });
        if opened.is_err() {
            // No audio will come: stop the stream before it asks for a token.
            if let Some((_, stream)) = stream.take() {
                stream.abort();
            }
        }
        let (mic, rx) = opened.map_err(|error| {
            // Not interpolated: the cpal error names the device.
            tracing::debug!(?error, "dictation microphone failure details");
            anyhow::anyhow!(mic_unavailable_message())
        })?;
        let flags = Arc::new(Flags::default());
        let thread_flags = flags.clone();
        let thread_app = app.clone();
        let (feed, stream) = match stream {
            Some((feed, stream)) => (Some(feed), Some(stream)),
            None => (None, None),
        };
        let join = std::thread::Builder::new()
            .name("clipy-dictation".into())
            .spawn(move || pump(thread_app, mic, rx, thread_flags, ahead, feed))?;
        Ok(Capture {
            flags,
            join: Some(join),
            stream,
        })
    }

    impl Capture {
        /// The key was let go or Esc pressed: the microphone stops now.
        /// Never blocks.
        pub(crate) fn release(&self) {
            self.flags.released.store(true, Ordering::SeqCst);
        }

        /// True once the capture thread has closed the microphone (after
        /// `release`). Never blocks.
        pub(crate) fn mic_stopped(&self) -> bool {
            self.flags.mic_stopped.load(Ordering::SeqCst)
        }

        /// Nothing to start on Windows: there is no live recognizer. Kept so
        /// `talk.rs` treats both platforms alike.
        pub(crate) fn recognize(&self) {}

        /// The account check passed: the Clipy cloud stream may send audio.
        pub(crate) fn allow_stream(&self) {
            if let Some(stream) = &self.stream {
                stream.allow();
            }
        }

        /// The Clipy cloud stream, to read after `stop`, which finalizes it.
        pub(crate) fn take_stream(&mut self) -> Option<crate::cloud_stream::Stream> {
            self.stream.take()
        }

        /// Stops the microphone and returns what was heard. Blocking.
        pub(crate) fn stop(mut self) -> Heard {
            self.flags.released.store(true, Ordering::SeqCst);
            self.flags.done.store(true, Ordering::SeqCst);
            self.join
                .take()
                .and_then(|join| join.join().ok())
                .unwrap_or_default()
        }

        /// Stops everything and keeps nothing. Blocking.
        pub(crate) fn abort(mut self) {
            self.flags.discard.store(true, Ordering::SeqCst);
            if let Some(stream) = self.stream.take() {
                stream.abort();
            }
            drop(self.stop());
        }
    }

    impl Drop for Capture {
        fn drop(&mut self) {
            if self.join.is_some() {
                self.flags.discard.store(true, Ordering::SeqCst);
                self.flags.released.store(true, Ordering::SeqCst);
                self.flags.done.store(true, Ordering::SeqCst);
            }
        }
    }

    #[cfg(target_os = "windows")]
    fn mic_unavailable_message() -> String {
        crate::i18n::t("errors.dictationMicUnavailableWindows")
    }

    /// The Windows one points at Windows Settings.
    #[cfg(target_os = "linux")]
    fn mic_unavailable_message() -> String {
        crate::i18n::t("errors.dictationMicUnavailableLinux")
    }

    fn pump(
        app: AppHandle,
        mic: MicCapturer,
        mut rx: tokio::sync::mpsc::Receiver<AudioChunk>,
        flags: Arc<Flags>,
        mut ahead: Option<super::ahead::Ahead>,
        feed: Option<crate::cloud_stream::Feed>,
    ) -> Heard {
        let started = Instant::now();
        let mut pcm = Pcm16k::new(MAX_PCM_SECONDS);
        let mut meter = LevelMeter::default();
        let mut chunks = 0u64;
        // The Clipy cloud stream's end, and how much of `pcm` it has been
        // sent. Dropped as soon as the microphone stops, which finalizes the
        // stream while the copy is handed back.
        let mut feed = feed;
        let mut fed = 0usize;
        let mut take = |samples: &[f32], rate: u32, channels: u16, levels: bool, feed: Option<&crate::cloud_stream::Feed>| {
            chunks += 1;
            pcm.push(&downmix(samples, channels), rate);
            if let Some(feed) = feed {
                let heard = pcm.samples();
                feed.send(&heard[fed.min(heard.len())..]);
                fed = heard.len();
            }
            if let Some(ahead) = ahead.as_mut() {
                ahead.offer(pcm.samples());
            }
            if levels {
                let now_ms = started.elapsed().as_millis() as u64;
                let level = crate::capture::level::samples_level(samples);
                if let Some(level) = meter.observe(level, now_ms) {
                    pill::level(&app, level);
                }
            }
        };
        let mut mic = Some(mic);
        loop {
            if mic.is_some() && flags.released.load(Ordering::SeqCst) {
                // Stop first, then take what was already delivered, so the
                // last syllable before the release is kept.
                if let Some(mic) = mic.take() {
                    if let Err(error) = mic.stop() {
                        tracing::warn!("dictation microphone stop failed: {error:#}");
                    }
                }
                // What is drained below was captured before the stop.
                flags.mic_stopped.store(true, Ordering::SeqCst);
                while let Ok(chunk) = rx.try_recv() {
                    take(&chunk.samples, chunk.sample_rate, chunk.channels, false, feed.as_ref());
                }
                // Everything before the release is sent: Finalize now.
                drop(feed.take());
            }
            if flags.done.load(Ordering::SeqCst) {
                break;
            }
            if mic.is_none() {
                std::thread::sleep(Duration::from_millis(10));
                continue;
            }
            match rx.try_recv() {
                Ok(chunk) => take(&chunk.samples, chunk.sample_rate, chunk.channels, true, feed.as_ref()),
                Err(TryRecvError::Empty) => std::thread::sleep(Duration::from_millis(5)),
                // The stream died (device unplugged): keep what was heard.
                Err(TryRecvError::Disconnected) => flags.released.store(true, Ordering::SeqCst),
            }
        }
        drop(take);
        drop(feed);
        if flags.discard.load(Ordering::SeqCst) {
            return Heard::default();
        }
        let (pcm, truncated) = pcm.finish();
        tracing::info!(
            chunks,
            audio_ms = pcm.len() as u64 * 1000 / u64::from(PCM_RATE),
            truncated,
            "dictation capture stopped"
        );
        Heard { pcm, ahead }
    }
}

/// Linux: the dictation microphone, opened through cpal's ALSA host. The
/// same shape as `capture::windows::MicCapturer` (chunks of interleaved f32
/// on a channel, `stop` to close it), so `win` runs unchanged. A saved
/// microphone is matched by its cpal name, the id the recorder saves.
#[cfg(target_os = "linux")]
mod linux_mic {
    use anyhow::{anyhow, bail, Context, Result};
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use std::sync::mpsc as std_mpsc;
    use std::thread::JoinHandle;
    use tokio::sync::mpsc;

    /// Chunks waiting for the dictation thread: several seconds at ALSA's
    /// usual period sizes. A full queue drops the newest chunk rather than
    /// blocking the audio callback.
    const QUEUE: usize = 512;

    /// Interleaved f32 samples as the microphone delivered them.
    pub(super) struct AudioChunk {
        pub(super) samples: Vec<f32>,
        pub(super) sample_rate: u32,
        pub(super) channels: u16,
    }

    /// An open microphone. cpal streams are not `Send`, so one thread builds
    /// the stream, keeps it and drops it when told to stop; this handle only
    /// holds that thread.
    pub(super) struct MicCapturer {
        stop: Option<std_mpsc::Sender<()>>,
        join: Option<JoinHandle<()>>,
    }

    impl MicCapturer {
        /// Opens `device_id` (a cpal device name), or the default microphone
        /// when `None`. Returns once the stream is playing, or with the
        /// reason it could not open.
        pub(super) fn start_with_device(
            device_id: Option<&str>,
        ) -> Result<(Self, mpsc::Receiver<AudioChunk>)> {
            let device_id = device_id.map(str::to_owned);
            let (tx, rx) = mpsc::channel(QUEUE);
            let (opened_tx, opened_rx) = std_mpsc::channel::<Result<()>>();
            let (stop_tx, stop_rx) = std_mpsc::channel::<()>();
            let join = std::thread::Builder::new()
                .name("clipy-dictation-mic".into())
                .spawn(move || {
                    let stream = match open(device_id.as_deref(), tx) {
                        Ok(stream) => stream,
                        Err(error) => {
                            let _ = opened_tx.send(Err(error));
                            return;
                        }
                    };
                    let _ = opened_tx.send(Ok(()));
                    // A stop, or the handle dropped.
                    let _ = stop_rx.recv();
                    drop(stream);
                })?;
            let opened = opened_rx
                .recv()
                .unwrap_or_else(|_| Err(anyhow!("the microphone thread ended")));
            let mut capturer = Self {
                stop: Some(stop_tx),
                join: Some(join),
            };
            match opened {
                Ok(()) => Ok((capturer, rx)),
                Err(error) => {
                    capturer.shutdown();
                    Err(error)
                }
            }
        }

        /// Closes the microphone. Chunks it already delivered stay on the
        /// channel. Blocking, briefly.
        pub(super) fn stop(mut self) -> Result<()> {
            self.shutdown();
            Ok(())
        }

        fn shutdown(&mut self) {
            if let Some(stop) = self.stop.take() {
                let _ = stop.send(());
            }
            if let Some(join) = self.join.take() {
                let _ = join.join();
            }
        }
    }

    impl Drop for MicCapturer {
        fn drop(&mut self) {
            self.shutdown();
        }
    }

    fn open(device_id: Option<&str>, tx: mpsc::Sender<AudioChunk>) -> Result<cpal::Stream> {
        let host = cpal::default_host();
        let device = match device_id {
            Some(name) => host
                .input_devices()
                .context("list microphones")?
                .find(|device| device.name().is_ok_and(|n| n == name))
                .ok_or_else(|| anyhow!("the saved microphone is not connected"))?,
            None => host
                .default_input_device()
                .ok_or_else(|| anyhow!("no default microphone"))?,
        };
        let supported = device
            .default_input_config()
            .context("read the microphone's format")?;
        let format = supported.sample_format();
        let config: cpal::StreamConfig = supported.into();
        let (rate, channels) = (config.sample_rate.0, config.channels);
        let send = move |samples: Vec<f32>| {
            let _ = tx.try_send(AudioChunk {
                samples,
                sample_rate: rate,
                channels,
            });
        };
        let error = |error: cpal::StreamError| {
            tracing::warn!("dictation microphone stream error: {error}");
        };
        let stream = match format {
            cpal::SampleFormat::F32 => device.build_input_stream(
                &config,
                move |data: &[f32], _: &_| send(data.to_vec()),
                error,
                None,
            ),
            cpal::SampleFormat::I16 => device.build_input_stream(
                &config,
                move |data: &[i16], _: &_| send(data.iter().map(|s| i16_to_f32(*s)).collect()),
                error,
                None,
            ),
            cpal::SampleFormat::I32 => device.build_input_stream(
                &config,
                move |data: &[i32], _: &_| send(data.iter().map(|s| i32_to_f32(*s)).collect()),
                error,
                None,
            ),
            cpal::SampleFormat::U16 => device.build_input_stream(
                &config,
                move |data: &[u16], _: &_| send(data.iter().map(|s| u16_to_f32(*s)).collect()),
                error,
                None,
            ),
            other => bail!("unsupported microphone sample format {other:?}"),
        }
        .context("open the microphone")?;
        stream.play().context("start the microphone")?;
        Ok(stream)
    }

    pub(super) fn i16_to_f32(sample: i16) -> f32 {
        f32::from(sample) / 32_768.0
    }

    pub(super) fn i32_to_f32(sample: i32) -> f32 {
        (f64::from(sample) / 2_147_483_648.0) as f32
    }

    pub(super) fn u16_to_f32(sample: u16) -> f32 {
        (f32::from(sample) - 32_768.0) / 32_768.0
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn integer_samples_scale_to_minus_one_to_one() {
            assert_eq!(i16_to_f32(0), 0.0);
            assert_eq!(i16_to_f32(i16::MIN), -1.0);
            assert!((i16_to_f32(i16::MAX) - 1.0).abs() < 1e-4);
            assert_eq!(i32_to_f32(i32::MIN), -1.0);
            assert!((i32_to_f32(i32::MAX) - 1.0).abs() < 1e-6);
            assert_eq!(u16_to_f32(32_768), 0.0);
            assert_eq!(u16_to_f32(0), -1.0);
        }
    }
}

/// The listening pill: a small capsule near the bottom of the display
/// under the pointer, made when first needed and kept hidden between
/// dictations. Not focusable and click-through, so the app being
/// dictated into keeps focus and gets the paste; excluded from screen
/// capture (NSWindowSharingNone on macOS, WDA_EXCLUDEFROMCAPTURE on
/// Windows), so a shared screen does not show it. Every window call runs
/// on the main thread.
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
pub(crate) mod pill {
    use parking_lot::Mutex;
    #[cfg(target_os = "macos")]
    use tauri::{LogicalPosition, LogicalSize};
    use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

    pub(crate) const LABEL: &str = "dictation-pill";
    const EVENT_STATE: &str = "dictation-pill-state";
    const EVENT_LEVEL: &str = "dictation-pill-level";
    const WIDTH: f64 = 172.0;
    const HEIGHT: f64 = 48.0;
    /// Above the bottom edge of the display, clear of the Dock.
    const BOTTOM_MARGIN: f64 = 96.0;

    /// What the pill should be doing; `None` is hidden. A show that
    /// finishes building the window after a hide was asked for checks
    /// this and stays hidden.
    static WANTED: Mutex<Option<&'static str>> = parking_lot::const_mutex(None);

    /// `listening`, `working` or `None` (hidden).
    pub(crate) fn wanted_state() -> Option<&'static str> {
        *WANTED.lock()
    }

    /// Shows the pill listening. Never blocks the caller: the window is
    /// built and placed on a task.
    pub(crate) fn show(app: &AppHandle) {
        *WANTED.lock() = Some("listening");
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            if let Err(error) = place_and_show(&app) {
                tracing::debug!("dictation pill not shown: {error}");
            }
        });
    }

    /// Between the release and the paste.
    pub(crate) fn working(app: &AppHandle) {
        let mut wanted = WANTED.lock();
        if wanted.is_some() {
            *wanted = Some("working");
            let _ = app.emit_to(LABEL, EVENT_STATE, "working");
        }
    }

    pub(crate) fn hide(app: &AppHandle) {
        if WANTED.lock().take().is_none() {
            return;
        }
        let _ = app.emit_to(LABEL, EVENT_STATE, Option::<&str>::None);
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            if WANTED.lock().is_some() {
                return;
            }
            if let Some(window) = handle.get_webview_window(LABEL) {
                let _ = window.hide();
            }
        });
    }

    /// A level from 0 to 1. Called from the capture thread; an event is
    /// IPC to the page, never a window call.
    pub(crate) fn level(app: &AppHandle, level: f32) {
        if WANTED.lock().is_some() {
            let _ = app.emit_to(LABEL, EVENT_LEVEL, level);
        }
    }

    fn place_and_show(app: &AppHandle) -> Result<(), String> {
        if app.get_webview_window(LABEL).is_none() {
            // Built off the main thread, like the clipboard picker; Tauri
            // hands the work to the event loop.
            WebviewWindowBuilder::new(
                app,
                LABEL,
                WebviewUrl::App("index.html#dictation-pill".into()),
            )
            .title(crate::i18n::t("windowTitles.dictation"))
            .inner_size(WIDTH, HEIGHT)
            .decorations(false)
            .transparent(true)
            .shadow(false)
            .always_on_top(true)
            .skip_taskbar(true)
            .resizable(false)
            .focused(false)
            .focusable(false)
            .visible(false)
            .build()
            .map_err(|e| format!("create dictation pill: {e}"))?;
        }
        #[cfg(target_os = "macos")]
        let cursor = crate::cursor_track::current_cursor_position();
        crate::commands::run_on_main_thread_result(app, "show dictation pill", move |app| {
            let wanted = *WANTED.lock();
            let Some(state) = wanted else {
                return Ok(());
            };
            let window = app
                .get_webview_window(LABEL)
                .ok_or_else(|| "dictation pill missing".to_string())?;
            #[cfg(target_os = "macos")]
            {
                if let Some((x, y)) = place(&window, cursor) {
                    window
                        .set_position(LogicalPosition::new(x, y))
                        .map_err(|e| format!("dictation pill position: {e}"))?;
                }
                window
                    .set_size(LogicalSize::new(WIDTH, HEIGHT))
                    .map_err(|e| format!("dictation pill size: {e}"))?;
            }
            #[cfg(any(target_os = "windows", target_os = "linux"))]
            place_windows(&app, &window);
            window.set_focusable(false).map_err(|e| e.to_string())?;
            #[cfg(not(target_os = "linux"))]
            crate::cursor_track::set_ignore_cursor_events(&window, true)
                .map_err(|e| format!("dictation pill cursor events: {e}"))?;
            // X11 click-through is not built (`set_ignore_cursor_events`
            // refuses it); the pill is small, unfocusable and gone at the
            // release, so it shows without it.
            #[cfg(target_os = "linux")]
            if let Err(error) = crate::cursor_track::set_ignore_cursor_events(&window, true) {
                tracing::debug!("dictation pill stays clickable: {error}");
            }
            window
                .set_always_on_top(true)
                .map_err(|e| format!("dictation pill always-on-top: {e}"))?;
            #[cfg(target_os = "macos")]
            if let Ok(ns_window) = window.ns_window() {
                // SAFETY: the live Tauri window owns this NSWindow, and
                // AppKit is called on the main thread.
                unsafe {
                    crate::annotation::join_all_spaces_including_fullscreen(ns_window);
                    crate::commands::set_window_sharing_none(ns_window);
                }
            }
            // Dictated words, and that you are dictating, stay off a shared
            // screen and out of recordings.
            #[cfg(target_os = "windows")]
            crate::commands::exclude_window_from_capture(&window);
            let _ = app.emit_to(LABEL, EVENT_STATE, state);
            window
                .show()
                .map_err(|e| format!("dictation pill show: {e}"))?;
            Ok(())
        })
    }

    /// Windows: bottom centre of the work area (above the taskbar) of the
    /// display under the pointer, in physical pixels, sized for that
    /// display's scale; the primary display when the pointer is unknown.
    /// Move, size, move, as `clipboard_history::place` does, so a window
    /// crossing to a display of another scale lands where it was put.
    /// Linux places it the same way (the work area is the display less the
    /// panels the window manager reports).
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    fn place_windows(app: &AppHandle, window: &tauri::WebviewWindow) {
        const WORK_AREA_MARGIN: f64 = 24.0;
        let monitor = app
            .cursor_position()
            .ok()
            .and_then(|p| app.monitor_from_point(p.x, p.y).ok().flatten())
            .or_else(|| app.primary_monitor().ok().flatten());
        let Some(monitor) = monitor else { return };
        let scale = monitor.scale_factor().max(f64::MIN_POSITIVE);
        let work = monitor.work_area();
        let (width, height) = ((WIDTH * scale).round(), (HEIGHT * scale).round());
        let x = f64::from(work.position.x) + (f64::from(work.size.width) - width) / 2.0;
        let y = f64::from(work.position.y) + f64::from(work.size.height)
            - height
            - WORK_AREA_MARGIN * scale;
        let position = tauri::PhysicalPosition::new(x.round() as i32, y.round() as i32);
        let _ = window.set_position(position);
        let _ = window.set_size(tauri::PhysicalSize::new(width as u32, height as u32));
        let _ = window.set_position(position);
    }

    /// Bottom centre of the display under the pointer, in logical points
    /// (the cursor is read in points on macOS); the primary display when
    /// the pointer is unknown.
    #[cfg(target_os = "macos")]
    fn place(window: &tauri::WebviewWindow, cursor: Option<(i32, i32)>) -> Option<(f64, f64)> {
        let monitors = window.available_monitors().ok()?;
        let rects: Vec<(f64, f64, f64, f64)> = monitors
            .iter()
            .map(|monitor| {
                let scale = monitor.scale_factor().max(f64::MIN_POSITIVE);
                let position = monitor.position();
                let size = monitor.size();
                (
                    position.x as f64 / scale,
                    position.y as f64 / scale,
                    size.width as f64 / scale,
                    size.height as f64 / scale,
                )
            })
            .collect();
        let under = cursor.and_then(|(cx, cy)| {
            let (cx, cy) = (cx as f64, cy as f64);
            rects
                .iter()
                .copied()
                .find(|(x, y, w, h)| cx >= *x && cx < x + w && cy >= *y && cy < y + h)
        });
        let (x, y, w, h) = under.or_else(|| rects.first().copied())?;
        Some((
            (x + (w - WIDTH) / 2.0).round(),
            (y + h - HEIGHT - BOTTOM_MARGIN).round(),
        ))
    }
}


/// The pill's state when its page loads (`listening`, `working`, or `None`
/// when hidden), since the first event can arrive before it listens.
#[tauri::command]
pub fn dictation_pill_state() -> Option<&'static str> {
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    {
        pill::wanted_state()
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn downmix_averages_each_frame() {
        assert_eq!(downmix(&[1.0, 0.0, 0.5, 0.5], 2), vec![0.5, 0.5]);
        assert_eq!(downmix(&[0.25, -0.25], 1), vec![0.25, -0.25]);
        // A trailing partial frame is dropped, never read past the end.
        assert_eq!(downmix(&[1.0, 1.0, 1.0], 2), vec![1.0]);
    }

    #[test]
    fn forty_eight_khz_becomes_one_third_as_many_averaged_samples() {
        let mut pcm = Pcm16k::new(10);
        let input: Vec<f32> = (0..48_000).map(|i| (i % 3) as f32).collect();
        // Chunk boundaries that do not line up with the 3:1 ratio.
        for chunk in input.chunks(511) {
            pcm.push(chunk, 48_000);
        }
        let (out, truncated) = pcm.finish();
        assert!(!truncated);
        assert_eq!(out.len(), 16_000);
        assert!(
            out.iter().all(|v| (*v - 1.0).abs() < 1e-6),
            "0, 1, 2 average to 1"
        );
    }

    #[test]
    fn forty_four_one_khz_keeps_the_duration_without_drift() {
        let mut pcm = Pcm16k::new(60);
        let second = vec![0.5f32; 44_100];
        for _ in 0..30 {
            pcm.push(&second, 44_100);
        }
        let (out, _) = pcm.finish();
        assert_eq!(out.len(), 30 * 16_000);
        assert!(out.iter().all(|v| (*v - 0.5).abs() < 1e-6));
    }

    #[test]
    fn eight_khz_is_interpolated_up() {
        let mut pcm = Pcm16k::new(10);
        pcm.push(&[0.0, 1.0, 0.0], 8_000);
        let (out, _) = pcm.finish();
        assert_eq!(out, vec![0.0, 0.5, 1.0, 0.5, 0.0]);
    }

    #[test]
    fn a_microphone_switch_keeps_both_parts() {
        let mut pcm = Pcm16k::new(10);
        pcm.push(&vec![0.2; 4_800], 48_000);
        pcm.push(&vec![0.4; 2_400], 24_000);
        let (out, _) = pcm.finish();
        assert_eq!(out.len(), 1_600 + 1_600);
        assert!((out[0] - 0.2).abs() < 1e-6);
        assert!((out[out.len() - 1] - 0.4).abs() < 1e-6);
    }

    #[test]
    fn the_buffer_stops_at_its_cap_and_says_so() {
        let mut pcm = Pcm16k::new(1);
        pcm.push(&vec![0.1; 16_000 * 3], 16_000);
        let (out, truncated) = pcm.finish();
        assert_eq!(out.len(), 16_000);
        assert!(truncated);
    }

    #[test]
    fn live_batches_are_a_tenth_of_a_second_on_an_exact_clock() {
        let mut batcher = LiveBatcher::default();
        let mut batches = Vec::new();
        // 512-frame 48 kHz callbacks are 10.667 ms each.
        for _ in 0..94 {
            batches.extend(batcher.push(&[0.0; 512], 48_000));
        }
        batches.extend(batcher.flush());
        let total: usize = batches.iter().map(|b| b.0.len()).sum();
        assert_eq!(total, 94 * 512);
        assert!(batches.iter().all(|b| b.0.len() <= 4_800 + 512));
        assert_eq!(batches[0].2, 0);
        // The second batch starts where the first one's frames end.
        assert_eq!(batches[1].2, batches[0].0.len() as u64 * 1000 / 48_000);
    }

    #[test]
    fn a_rate_change_flushes_and_carries_the_clock() {
        let mut batcher = LiveBatcher::default();
        assert!(batcher.push(&vec![0.0; 2_400], 48_000).is_empty());
        let flushed = batcher.push(&vec![0.0; 800], 16_000);
        assert_eq!(flushed.len(), 1);
        assert_eq!(flushed[0].1, 48_000);
        let rest = batcher.flush().unwrap();
        assert_eq!(rest.1, 16_000);
        assert_eq!(rest.2, 50, "2400 frames at 48 kHz is 50 ms");
    }

    #[test]
    fn the_backlog_hands_everything_over_in_order() {
        let mut backlog = Backlog::default();
        for i in 0..5u64 {
            backlog.push((vec![0.0; 4_800], 48_000, i * 100));
        }
        let (held, dropped) = backlog.take();
        assert_eq!(dropped, 0);
        assert_eq!(
            held.iter().map(|b| b.2).collect::<Vec<_>>(),
            vec![0, 100, 200, 300, 400]
        );
        assert!(backlog.take().0.is_empty(), "taking empties it");
    }

    #[test]
    fn the_backlog_stays_under_the_live_queue_and_drops_the_oldest() {
        let mut backlog = Backlog::default();
        // 30 s of 100 ms batches, while Speech is still being authorized.
        for i in 0..300u64 {
            backlog.push((vec![0.0; 4_800], 48_000, i * 100));
        }
        let (held, dropped) = backlog.take();
        assert_eq!(held.len(), 200);
        assert_eq!(dropped, 10_000);
        assert_eq!(held[0].2, 10_000, "the oldest went first");
        assert_eq!(held.last().unwrap().2, 29_900);
        // Many short batches are bounded by count too.
        let mut short = Backlog::default();
        for i in 0..1_000u64 {
            short.push((vec![0.0; 48], 48_000, i));
        }
        let (held, _) = short.take();
        assert_eq!(held.len(), 200, "fits the 256-message live queue");
        assert_eq!(held[0].2, 800);
    }

    #[test]
    fn the_level_meter_sends_the_loudest_at_most_thirty_times_a_second() {
        let mut meter = LevelMeter::default();
        assert_eq!(meter.observe(0.1, 0), Some(0.1));
        assert_eq!(meter.observe(0.9, 10), None);
        assert_eq!(meter.observe(0.2, 20), None);
        assert_eq!(meter.observe(0.3, 40), Some(0.9));
        assert_eq!(meter.observe(f32::NAN, 80), Some(0.0));
        assert_eq!(meter.observe(3.0, 120), Some(1.0));
    }

    fn seg(text: &str) -> Value {
        json!({"startMs": 0, "endMs": 500, "text": text})
    }

    #[test]
    fn the_model_wins_when_it_heard_something() {
        let picked = pick(
            ModelHeard::Heard {
                segments: vec![seg("model words")],
                language: Some("en".into()),
            },
            Some(LiveHeard {
                segments: vec![seg("apple words")],
                usable: true,
            }),
            Some("en_US".into()),
        );
        assert_eq!(picked.source, "model");
        assert_eq!(picked.segments, vec![seg("model words")]);
        assert_eq!(picked.language.as_deref(), Some("en"));
        assert!(!picked.failed);
    }

    #[test]
    fn apple_stands_when_the_model_fails_or_hears_nothing() {
        for model in [ModelHeard::Failed, ModelHeard::Empty, ModelHeard::NotChosen] {
            let picked = pick(
                model,
                Some(LiveHeard {
                    segments: vec![seg("apple words")],
                    usable: true,
                }),
                Some("en_US".into()),
            );
            assert_eq!(picked.source, "apple");
            assert_eq!(picked.language.as_deref(), Some("en_US"));
            assert!(!picked.failed);
        }
    }

    #[test]
    fn silence_is_only_reported_when_an_engine_vouches_for_it() {
        // Apple ran and heard nothing: silence.
        let heard_nothing = pick(
            ModelHeard::NotChosen,
            Some(LiveHeard {
                segments: vec![],
                usable: true,
            }),
            None,
        );
        assert!(!heard_nothing.failed);
        // Apple never got audio and no model ran: a failure, not silence.
        assert!(pick(ModelHeard::NotChosen, None, None).failed);
        assert!(
            pick(
                ModelHeard::Failed,
                Some(LiveHeard {
                    segments: vec![],
                    usable: false
                }),
                None
            )
            .failed
        );
        // The model ran and heard nothing: silence, even with Apple down.
        assert!(!pick(ModelHeard::Empty, None, None).failed);
    }

    #[test]
    fn the_outcome_pastes_words_and_tells_silence_from_failure() {
        assert_eq!(
            outcome(Some(" hi ".into()), true),
            Outcome::Paste("hi".into())
        );
        assert_eq!(outcome(Some("  ".into()), false), Outcome::NothingHeard);
        assert_eq!(outcome(None, false), Outcome::NothingHeard);
        assert_eq!(outcome(None, true), Outcome::Failed);
    }
}
