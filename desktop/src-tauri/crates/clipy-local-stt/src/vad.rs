//! Optional neural speech detection (Silero VAD, run by sherpa-onnx) for
//! engines that invent words in noise.
//!
//! The level thresholds in [`crate::audio`] decide first. Silero only checks
//! the pieces they would send, minus their dead silence, so a recording that
//! is mostly silence costs little. Without the model, transcription works
//! exactly as with the thresholds alone.

use std::path::Path;

use crate::audio::SAMPLE_RATE;
use crate::chunking::SilenceSpan;
use crate::{CancelToken, Result};

pub(crate) trait VoiceActivityDetector {
    /// End-exclusive speech intervals in samples, relative to `pcm`, in order.
    fn speech(&mut self, pcm: &[f32], cancel: &CancelToken) -> Result<Vec<(usize, usize)>>;
}

/// The Silero detector when its model is installed under this models root.
pub(crate) fn load_vad(_root: Option<&Path>) -> Option<Box<dyn VoiceActivityDetector>> {
    #[cfg(feature = "local")]
    {
        let status = crate::models::vad_model_status(_root);
        if status.installed {
            return native::Silero::new(&status.dir.join(crate::models::SILERO_FILE))
                .map(|vad| Box::new(vad) as Box<dyn VoiceActivityDetector>);
        }
    }
    None
}

/// Regions shorter than this are not worth a detector pass.
const MIN_REGION_SEC: f64 = 0.1;

/// Everything outside the speech Silero finds in `ranges` (seconds), as
/// silences on the recording's timeline. Parts of `ranges` covered by
/// `no_speech` are not run through the detector and count as silence.
pub(crate) fn silences_outside_speech(
    pcm: &[f32],
    ranges: &[(f64, f64)],
    no_speech: &[SilenceSpan],
    vad: &mut dyn VoiceActivityDetector,
    cancel: &CancelToken,
) -> Result<Vec<SilenceSpan>> {
    let rate = SAMPLE_RATE as f64;
    let mut speech: Vec<(usize, usize)> = Vec::new();
    for (start, end) in subtract(&merge(ranges), no_speech) {
        if end - start < MIN_REGION_SEC {
            continue;
        }
        cancel.check()?;
        let a = ((start * rate) as usize).min(pcm.len());
        let b = ((end * rate).ceil() as usize).min(pcm.len());
        for (s, e) in vad.speech(&pcm[a..b], cancel)? {
            let (s, e) = ((a + s).min(b), (a + e).min(b));
            if e > s {
                speech.push((s, e));
            }
        }
    }
    speech.sort_unstable();
    let mut silences = Vec::new();
    let mut cursor = 0usize;
    for (s, e) in speech {
        if s > cursor {
            silences.push(span(cursor, s));
        }
        cursor = cursor.max(e);
    }
    if cursor < pcm.len() {
        silences.push(span(cursor, pcm.len()));
    }
    Ok(silences)
}

fn span(start: usize, end: usize) -> SilenceSpan {
    let rate = SAMPLE_RATE as f64;
    SilenceSpan {
        start_sec: start as f64 / rate,
        end_sec: end as f64 / rate,
    }
}

/// Overlapping or touching ranges joined, in order.
fn merge(ranges: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let mut sorted: Vec<(f64, f64)> = ranges.iter().copied().filter(|r| r.1 > r.0).collect();
    sorted.sort_by(|x, y| x.0.total_cmp(&y.0));
    let mut out: Vec<(f64, f64)> = Vec::new();
    for (s, e) in sorted {
        match out.last_mut() {
            Some(last) if s <= last.1 => last.1 = last.1.max(e),
            _ => out.push((s, e)),
        }
    }
    out
}

/// `ranges` (merged, in order) minus `spans`.
fn subtract(ranges: &[(f64, f64)], spans: &[SilenceSpan]) -> Vec<(f64, f64)> {
    let mut out = Vec::new();
    for &(start, end) in ranges {
        let mut cursor = start;
        for s in spans {
            if s.end_sec <= cursor || s.start_sec >= end {
                continue;
            }
            if s.start_sec > cursor {
                out.push((cursor, s.start_sec));
            }
            cursor = cursor.max(s.end_sec);
        }
        if cursor < end {
            out.push((cursor, end));
        }
    }
    out
}

/// Answers with fixed speech intervals on the recording's timeline, and
/// records the length of each region it is asked about.
#[cfg(test)]
pub(crate) struct FakeVad<'a> {
    pub recording: &'a [f32],
    pub speech: Vec<(usize, usize)>,
    pub asked: Vec<usize>,
}

#[cfg(test)]
impl<'a> FakeVad<'a> {
    pub fn new(recording: &'a [f32], speech: &[(usize, usize)]) -> Self {
        FakeVad {
            recording,
            speech: speech.to_vec(),
            asked: Vec::new(),
        }
    }
}

#[cfg(test)]
impl VoiceActivityDetector for FakeVad<'_> {
    fn speech(&mut self, pcm: &[f32], _cancel: &CancelToken) -> Result<Vec<(usize, usize)>> {
        // The region is a slice of the recording: where it starts.
        let at =
            (pcm.as_ptr() as usize - self.recording.as_ptr() as usize) / std::mem::size_of::<f32>();
        let end = at + pcm.len();
        self.asked.push(pcm.len());
        Ok(self
            .speech
            .iter()
            .filter(|&&(s, e)| e > at && s < end)
            .map(|&(s, e)| (s.max(at) - at, e.min(end) - at))
            .collect())
    }
}

#[cfg(feature = "local")]
mod native {
    use std::ffi::CString;
    use std::ptr::NonNull;

    use sherpa_onnx_sys as sys;

    use super::*;
    use crate::audio::SILENCE_MIN_SEC;

    const WINDOW: usize = 512;
    /// Quiet input is boosted per block of 32 windows (about 1 s), for the
    /// detector only, so one loud sound sets the gain of its own second.
    const GAIN_BLOCK: usize = 32 * WINDOW;

    pub(super) struct Silero(NonNull<sys::VoiceActivityDetector>);

    impl Silero {
        pub fn new(path: &Path) -> Option<Self> {
            let path = CString::new(path.to_str()?).ok()?;
            let config = sys::VadModelConfig {
                silero_vad: sys::SileroVadModelConfig {
                    model: path.as_ptr(),
                    threshold: 0.35,
                    min_silence_duration: SILENCE_MIN_SEC as f32,
                    min_speech_duration: 0.15,
                    window_size: WINDOW as i32,
                    max_speech_duration: 12.0,
                },
                sample_rate: SAMPLE_RATE as i32,
                num_threads: 2,
                provider: c"cpu".as_ptr(),
                debug: 0,
                // SAFETY: Zero disables the unused Ten VAD config. All fields
                // of this C struct are numbers or a raw pointer.
                ten_vad: unsafe { std::mem::zeroed() },
            };
            // SAFETY: Both strings and config live through the call.
            let ptr = unsafe { sys::SherpaOnnxCreateVoiceActivityDetector(&config, 16.0) };
            NonNull::new(ptr.cast_mut()).map(Self)
        }

        fn drain(&mut self, spans: &mut Vec<(usize, usize)>) {
            let detector = self.0.as_ptr();
            // SAFETY: The detector is live and uniquely owned. Front returns
            // a separately allocated segment, freed before it is popped.
            unsafe {
                while sys::SherpaOnnxVoiceActivityDetectorEmpty(detector) == 0 {
                    let segment = sys::SherpaOnnxVoiceActivityDetectorFront(detector);
                    if let Some(segment_data) = segment.as_ref() {
                        let start = usize::try_from(segment_data.start);
                        if let (Ok(start), true) = (start, segment_data.n > 0) {
                            spans.push((start, start + segment_data.n as usize));
                        }
                        sys::SherpaOnnxDestroySpeechSegment(segment);
                    }
                    sys::SherpaOnnxVoiceActivityDetectorPop(detector);
                }
            }
        }
    }

    impl VoiceActivityDetector for Silero {
        fn speech(&mut self, pcm: &[f32], cancel: &CancelToken) -> Result<Vec<(usize, usize)>> {
            let detector = self.0.as_ptr();
            // SAFETY: The detector is live and exclusively borrowed.
            unsafe { sys::SherpaOnnxVoiceActivityDetectorReset(detector) };
            let mut spans = Vec::new();
            for block in pcm.chunks(GAIN_BLOCK) {
                let peak = block.iter().fold(0.0_f32, |peak, x| peak.max(x.abs()));
                let gain = (0.25 / peak).clamp(1.0, 32.0);
                for frame in block.chunks(WINDOW) {
                    cancel.check()?;
                    let mut samples = [0.0; WINDOW];
                    for (out, &sample) in samples.iter_mut().zip(frame) {
                        *out = sample * gain;
                    }
                    // SAFETY: The fixed-size input is readable for the call.
                    unsafe {
                        sys::SherpaOnnxVoiceActivityDetectorAcceptWaveform(
                            detector,
                            samples.as_ptr(),
                            WINDOW as i32,
                        );
                    }
                    self.drain(&mut spans);
                }
            }
            // SAFETY: The detector is still live. Flush queues trailing speech.
            unsafe { sys::SherpaOnnxVoiceActivityDetectorFlush(detector) };
            self.drain(&mut spans);
            Ok(spans)
        }
    }

    impl Drop for Silero {
        fn drop(&mut self) {
            // SAFETY: The owned handle came from Create and is destroyed once.
            unsafe { sys::SherpaOnnxDestroyVoiceActivityDetector(self.0.as_ptr()) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(a: f64, b: f64) -> SilenceSpan {
        SilenceSpan {
            start_sec: a,
            end_sec: b,
        }
    }

    #[test]
    fn merge_and_subtract() {
        assert_eq!(
            merge(&[(5.0, 8.0), (0.0, 2.0), (1.0, 3.0)]),
            vec![(0.0, 3.0), (5.0, 8.0)]
        );
        assert_eq!(
            subtract(&[(0.0, 10.0)], &[s(2.0, 4.0), s(6.0, 12.0)]),
            vec![(0.0, 2.0), (4.0, 6.0)]
        );
    }

    #[test]
    fn detector_skips_dead_silence_and_maps_back_to_the_timeline() {
        let pcm = vec![0.01; 16_000 * 20];
        let mut vad = FakeVad::new(&pcm, &[(16_000 * 12, 16_000 * 14)]);
        let silences = silences_outside_speech(
            &pcm,
            &[(0.0, 20.0)],
            &[s(0.0, 10.0)],
            &mut vad,
            &CancelToken::new(),
        )
        .unwrap();
        // Only the 10 s after the dead silence went to the detector.
        assert_eq!(vad.asked, vec![16_000 * 10]);
        assert_eq!(silences, vec![s(0.0, 12.0), s(14.0, 20.0)]);
    }
}
