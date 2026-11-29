//! Audio helpers: a small WAV reader and writer, and silence detection.
//!
//! Every engine works on the same audio: 16 kHz mono samples in [-1, 1].
//! The caller decodes the recording itself (the desktop app with its own
//! FFmpeg); [`read_wav`] is for tests and callers that already hold a PCM WAV.

use std::path::Path;

use crate::chunking::{speech_sec_in, ChunkPlan, SilenceSpan};
use crate::error::{Result, SttError};

pub const SAMPLE_RATE: u32 = 16_000;

/// Decoded WAV audio, downmixed to mono.
#[derive(Clone, Debug, PartialEq)]
pub struct WavAudio {
    pub sample_rate: u32,
    pub samples: Vec<f32>,
}

/// Read a 16 kHz PCM WAV file as mono samples. 16-bit integer and 32-bit
/// float data are accepted; more than one channel is averaged. Any other
/// sample rate is refused (this crate does not resample).
pub fn read_wav(path: &Path) -> Result<Vec<f32>> {
    let bytes = std::fs::read(path)?;
    let wav = read_wav_bytes(&bytes)?;
    if wav.sample_rate != SAMPLE_RATE {
        return Err(SttError::InvalidInput(format!(
            "the WAV is {} Hz; transcription needs 16000 Hz mono audio",
            wav.sample_rate
        )));
    }
    Ok(wav.samples)
}

/// Parse a WAV held in memory (RIFF chunks, so LIST and other chunks are skipped).
pub fn read_wav_bytes(buf: &[u8]) -> Result<WavAudio> {
    let bad = |m: &str| SttError::InvalidInput(m.to_string());
    if buf.len() < 12 || &buf[0..4] != b"RIFF" || &buf[8..12] != b"WAVE" {
        return Err(bad("not a WAV file"));
    }
    let u16_at = |p: usize| u16::from_le_bytes([buf[p], buf[p + 1]]);
    let u32_at = |p: usize| u32::from_le_bytes([buf[p], buf[p + 1], buf[p + 2], buf[p + 3]]);
    let mut pos = 12usize;
    let mut fmt: Option<(u16, u16, u32, u16)> = None; // format, channels, rate, bits
    while pos + 8 <= buf.len() {
        let id = &buf[pos..pos + 4];
        let len = u32_at(pos + 4) as usize;
        let body = pos + 8;
        if id == b"fmt " {
            if body + 16 > buf.len() {
                return Err(bad("truncated WAV format chunk"));
            }
            let mut format = u16_at(body);
            // WAVE_FORMAT_EXTENSIBLE: the real format is the sub-format GUID's first two bytes.
            if format == 0xFFFE && len >= 40 && body + 26 <= buf.len() {
                format = u16_at(body + 24);
            }
            fmt = Some((
                format,
                u16_at(body + 2),
                u32_at(body + 4),
                u16_at(body + 14),
            ));
        } else if id == b"data" {
            let (format, channels, rate, bits) =
                fmt.ok_or_else(|| bad("WAV data before its format chunk"))?;
            if channels == 0 {
                return Err(bad("WAV has no channels"));
            }
            // A streamed WAV can carry a placeholder length; trust the buffer.
            let end = body.saturating_add(len).min(buf.len());
            let data = &buf[body..end];
            let ch = channels as usize;
            let samples = match (format, bits) {
                (1, 16) => downmix(
                    data.chunks_exact(2)
                        .map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0),
                    ch,
                ),
                (3, 32) => downmix(
                    data.chunks_exact(4)
                        .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])),
                    ch,
                ),
                _ => return Err(bad("only 16-bit PCM and 32-bit float WAV are supported")),
            };
            return Ok(WavAudio {
                sample_rate: rate,
                samples,
            });
        }
        pos = body.saturating_add(len).saturating_add(len % 2);
    }
    Err(bad("WAV has no data chunk"))
}

fn downmix(it: impl Iterator<Item = f32>, channels: usize) -> Vec<f32> {
    if channels == 1 {
        return it.collect();
    }
    let all: Vec<f32> = it.collect();
    all.chunks_exact(channels)
        .map(|f| f.iter().sum::<f32>() / channels as f32)
        .collect()
}

/// A complete 16-bit mono WAV file holding the given samples.
pub fn wav_from_pcm(samples: &[f32], sample_rate: u32) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + samples.len() * 2);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        let v = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

/// Samples of [start_sec, start_sec + dur_sec), clamped to the buffer.
pub(crate) fn slice_secs(pcm: &[f32], start_sec: f64, dur_sec: f64) -> &[f32] {
    let rate = SAMPLE_RATE as f64;
    let a = ((start_sec * rate).round().max(0.0) as usize).min(pcm.len());
    let b = (((start_sec + dur_sec) * rate).round().max(0.0) as usize).min(pcm.len());
    &pcm[a..b.max(a)]
}

pub(crate) fn duration_sec(pcm: &[f32]) -> f64 {
    pcm.len() as f64 / SAMPLE_RATE as f64
}

/// Default silence threshold and minimum length, the same as the TS package
/// and Clipy's hosted worker (ffmpeg `silencedetect=noise=-30dB:d=0.4`).
/// [`Silences::measure`] uses it for recordings at a normal level; a quiet
/// one gets thresholds that follow it down (see [`silence_thresholds`]).
pub const SILENCE_NOISE_DB: f64 = -30.0;
pub const SILENCE_MIN_SEC: f64 = 0.4;

/// A recording whose level is under this is quiet: its silence thresholds
/// follow it down. The same as `QUIET_MEAN_DB` in the TS package.
pub const QUIET_LEVEL_DB: f64 = -35.0;

/// 20 ms frames for [`recording_level_db`].
const LEVEL_FRAME: usize = (SAMPLE_RATE / 50) as usize;
/// Frames louder than this share of the non-silent ones are capped.
const LEVEL_CAP_QUANTILE: f64 = 0.9;

/// The recording's level in dBFS, or `None` when it is all digital silence.
///
/// It is the mean power, as ffmpeg's `volumedetect` reports it (which the TS
/// package uses), except that 20 ms frames louder than 90% of the non-silent
/// ones count only as loud as that 90th-percentile frame. A
/// notification, a cough or a door is then not enough to make quiet speech
/// look like a recording at a normal level: with a plain mean, one second at
/// -6 dBFS lifts two minutes of speech at -48 dB to about -27 dB, and its
/// silences are looked for at -30 dB again. Capping only ever lowers the
/// level, so it never makes a threshold stricter than the plain mean would,
/// and digital silence never sets the cap, so speech that fills only a small
/// part of a long recording still counts in full.
pub fn recording_level_db(pcm: &[f32]) -> Option<f64> {
    let powers: Vec<(f64, usize)> = pcm
        .chunks(LEVEL_FRAME)
        .map(|f| {
            let sum: f64 = f.iter().map(|&s| (s as f64) * (s as f64)).sum();
            (sum / f.len() as f64, f.len())
        })
        .collect();
    let mut live: Vec<f64> = powers.iter().map(|p| p.0).filter(|&p| p > 0.0).collect();
    if live.is_empty() {
        return None;
    }
    let rank = ((live.len() as f64 * LEVEL_CAP_QUANTILE).ceil() as usize).clamp(1, live.len()) - 1;
    let (_, cap, _) = live.select_nth_unstable_by(rank, f64::total_cmp);
    let cap = *cap;
    let capped: f64 = powers.iter().map(|&(p, n)| p.min(cap) * n as f64).sum();
    Some(10.0 * (capped / pcm.len() as f64).log10())
}

/// Silence thresholds for one recording, from its level. A port of
/// `silenceThresholds` in `packages/transcribe/src/audio.ts`; keep the two in step.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SilenceThresholds {
    /// Finds the pauses to cut long audio at, and decides that a piece holds
    /// nothing worth sending to an engine that invents words in silence.
    /// -30 dB, or for a quiet recording 12 dB under its level, so quiet
    /// speech is not one long "silence".
    pub split_db: f64,
    /// Decides that a piece holds no speech at all. Skipping loses words when
    /// it is wrong, so it is far stricter: at most -50 dB and 30 dB under the level.
    pub skip_db: f64,
    /// The level is under [`QUIET_LEVEL_DB`]. Speech at a normal level (a mic
    /// take averages about -25 dB) is not quiet.
    pub quiet: bool,
}

pub fn silence_thresholds(level_db: Option<f64>) -> SilenceThresholds {
    let Some(level) = level_db.filter(|l| l.is_finite()) else {
        return SilenceThresholds {
            split_db: SILENCE_NOISE_DB,
            skip_db: -50.0,
            quiet: false,
        };
    };
    let quiet = level < QUIET_LEVEL_DB;
    SilenceThresholds {
        split_db: if quiet {
            (level - 12.0).clamp(-70.0, SILENCE_NOISE_DB)
        } else {
            SILENCE_NOISE_DB
        },
        skip_db: (level - 30.0).clamp(-80.0, -50.0),
        quiet,
    }
}

/// A recording's silences at thresholds that follow its own loudness, so
/// quiet speech is not taken for silence.
#[derive(Clone, Debug, PartialEq)]
pub struct Silences {
    /// Pauses to cut at and to trim segment edges, at `split_db`.
    pub split: Vec<SilenceSpan>,
    /// Spans so quiet that no speech can be in them, at `skip_db`.
    pub no_speech: Vec<SilenceSpan>,
    pub quiet: bool,
}

impl Silences {
    pub fn measure(pcm: &[f32]) -> Self {
        let t = silence_thresholds(recording_level_db(pcm));
        Silences {
            split: detect_silences(pcm, t.split_db, SILENCE_MIN_SEC),
            no_speech: detect_silences(pcm, t.skip_db, SILENCE_MIN_SEC),
            quiet: t.quiet,
        }
    }
}

/// How an engine behaves on audio with no speech in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EngineKind {
    /// Says nothing over noise (Parakeet).
    Strict,
    /// Turns fan noise into "Thank you." (Whisper and the hosted providers).
    Invents,
}

/// A piece with less speech than this is not sent.
pub const MIN_SPEECH_SEC: f64 = 0.3;

/// The reason on the gap of a piece skipped for having no speech, as in the TS package.
pub const NO_SPEECH_GAP_REASON: &str = "no speech detected";

/// Of a plan, whether each piece has no speech and is not sent. A port of
/// `piecesWithoutSpeech` in `packages/transcribe/src/providers/common.ts`:
///
/// - [`EngineKind::Strict`]: only pieces that the strict `no_speech` spans cover.
/// - [`EngineKind::Invents`]: also pieces the `split` spans cover, unless the
///   recording is quiet, where those spans could hide speech.
///
/// A recording that is one piece is always sent.
pub fn pieces_without_speech(
    plan: &[ChunkPlan],
    silences: &Silences,
    engine: EngineKind,
) -> Vec<bool> {
    if plan.len() <= 1 {
        return vec![false; plan.len()];
    }
    let spans = if engine == EngineKind::Invents && !silences.quiet {
        &silences.split
    } else {
        &silences.no_speech
    };
    plan.iter()
        .map(|p| {
            speech_sec_in(
                spans,
                p.extract_start_sec,
                p.extract_start_sec + p.extract_dur_sec,
            ) < MIN_SPEECH_SEC
        })
        .collect()
}

/// Energy-based silence detection that mirrors ffmpeg's `silencedetect` on
/// mono audio: a sample is quiet when its magnitude is under the threshold,
/// and a run of quiet samples at least `min_sec` long is a silence. A
/// silence still open at the end runs to the end of the audio.
pub fn detect_silences(pcm: &[f32], noise_db: f64, min_sec: f64) -> Vec<SilenceSpan> {
    let threshold = 10f64.powf(noise_db / 20.0) as f32;
    let min_samples = (min_sec * SAMPLE_RATE as f64).ceil().max(1.0) as usize;
    let rate = SAMPLE_RATE as f64;
    let mut spans = Vec::new();
    let mut run_start: Option<usize> = None;
    for (i, s) in pcm.iter().enumerate() {
        if s.abs() < threshold {
            if run_start.is_none() {
                run_start = Some(i);
            }
        } else if let Some(start) = run_start.take() {
            if i - start >= min_samples {
                spans.push(SilenceSpan {
                    start_sec: start as f64 / rate,
                    end_sec: i as f64 / rate,
                });
            }
        }
    }
    if let Some(start) = run_start {
        if pcm.len() - start >= min_samples {
            spans.push(SilenceSpan {
                start_sec: start as f64 / rate,
                end_sec: pcm.len() as f64 / rate,
            });
        }
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(sec: f64, amp: f32) -> Vec<f32> {
        let n = (sec * SAMPLE_RATE as f64) as usize;
        (0..n)
            .map(|i| amp * ((i as f32) * 0.05).sin().signum())
            .collect()
    }

    #[test]
    fn wav_round_trips() {
        let pcm: Vec<f32> = (0..1600)
            .map(|i| ((i as f32) / 100.0).sin() * 0.5)
            .collect();
        let wav = wav_from_pcm(&pcm, SAMPLE_RATE);
        assert_eq!(wav.len(), 44 + 3200);
        let back = read_wav_bytes(&wav).unwrap();
        assert_eq!(back.sample_rate, 16_000);
        assert_eq!(back.samples.len(), pcm.len());
        for (a, b) in pcm.iter().zip(&back.samples) {
            assert!((a - b).abs() < 1e-4);
        }
    }

    #[test]
    fn wav_reader_skips_extra_chunks_and_downmixes_stereo() {
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF\0\0\0\0WAVE");
        wav.extend_from_slice(b"LIST");
        wav.extend_from_slice(&3u32.to_le_bytes());
        wav.extend_from_slice(b"abc\0"); // odd length plus pad byte
        wav.extend_from_slice(b"fmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16_000u32.to_le_bytes());
        wav.extend_from_slice(&64_000u32.to_le_bytes());
        wav.extend_from_slice(&4u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes()); // streamed placeholder length
        for (l, r) in [(16384i16, 0i16), (-16384, -16384)] {
            wav.extend_from_slice(&l.to_le_bytes());
            wav.extend_from_slice(&r.to_le_bytes());
        }
        let got = read_wav_bytes(&wav).unwrap();
        assert_eq!(got.samples, vec![0.25, -0.5]);
    }

    #[test]
    fn wav_reader_refuses_garbage_and_other_rates() {
        assert!(read_wav_bytes(b"not a wav file at all").is_err());
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.wav");
        std::fs::write(&p, wav_from_pcm(&[0.0; 10], 22_050)).unwrap();
        assert!(matches!(read_wav(&p), Err(SttError::InvalidInput(_))));
    }

    #[test]
    fn silences_are_found_between_speech() {
        let mut pcm = tone(1.0, 0.5);
        pcm.extend(vec![0.001; 8000]); // 0.5 s quiet
        pcm.extend(tone(1.0, 0.5));
        pcm.extend(vec![0.0; 3200]); // 0.2 s: too short
        pcm.extend(tone(0.5, 0.5));
        pcm.extend(vec![0.0; 16000]); // trailing 1 s, open at the end
        let s = detect_silences(&pcm, SILENCE_NOISE_DB, SILENCE_MIN_SEC);
        assert_eq!(s.len(), 2);
        assert!((s[0].start_sec - 1.0).abs() < 0.01 && (s[0].end_sec - 1.5).abs() < 0.01);
        assert!((s[1].end_sec - duration_sec(&pcm)).abs() < 1e-9);
    }

    #[test]
    fn thresholds_keep_minus_30_at_a_normal_level_and_follow_quiet_ones_down() {
        // The same cases as the TS package's silenceThresholds test.
        let t = |l: f64| silence_thresholds(Some(l));
        let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
        assert_eq!(
            t(-25.0),
            SilenceThresholds {
                split_db: -30.0,
                skip_db: -55.0,
                quiet: false
            }
        );
        assert_eq!(
            t(-18.6),
            SilenceThresholds {
                split_db: -30.0,
                skip_db: -50.0,
                quiet: false
            }
        );
        assert_eq!(t(-34.9).split_db, -30.0);
        let quiet = t(-47.4);
        assert!(quiet.quiet && near(quiet.split_db, -59.4) && near(quiet.skip_db, -77.4));
        assert_eq!(
            t(-91.0),
            SilenceThresholds {
                split_db: -70.0,
                skip_db: -80.0,
                quiet: true
            }
        );
        let none = SilenceThresholds {
            split_db: -30.0,
            skip_db: -50.0,
            quiet: false,
        };
        assert_eq!(silence_thresholds(None), none);
        assert_eq!(silence_thresholds(Some(f64::NEG_INFINITY)), none);
    }

    #[test]
    fn level_is_the_mean_power_with_short_loud_sounds_capped() {
        // A steady signal: its own level, as volumedetect would say.
        let l = recording_level_db(&tone(10.0, 0.004)).unwrap();
        assert!((l - 20.0 * 0.004f64.log10()).abs() < 0.01, "{l}");
        assert_eq!(recording_level_db(&[0.0; 16_000]), None);
        assert_eq!(recording_level_db(&[]), None);
        // One second at -6 dBFS in two minutes at -48 dB is still a quiet recording.
        let mut pcm = tone(120.0, 0.004);
        pcm[16_000..32_000].copy_from_slice(&tone(1.0, 0.5));
        let mean =
            10.0 * (pcm.iter().map(|&s| (s * s) as f64).sum::<f64>() / pcm.len() as f64).log10();
        assert!(mean > QUIET_LEVEL_DB, "{mean}");
        let l = recording_level_db(&pcm).unwrap();
        assert!((l - -47.96).abs() < 0.1, "{l}");
        // Digital silence never sets the cap: 30 s of speech in 10 minutes counts in full.
        let mut pcm = vec![0.0; 16_000 * 600];
        pcm[16_000 * 300..16_000 * 330].copy_from_slice(&tone(30.0, 0.4));
        let l = recording_level_db(&pcm).unwrap();
        assert!(
            (l - (20.0 * 0.4f64.log10() + 10.0 * (30.0f64 / 600.0).log10())).abs() < 0.01,
            "{l}"
        );
    }

    #[test]
    fn quiet_speech_is_not_one_long_silence() {
        // Speech at about -48 dBFS with a 1 s pause: -30 dB took all of it for silence.
        let mut pcm = tone(5.0, 0.004);
        pcm.extend(vec![0.0; 16_000]);
        pcm.extend(tone(5.0, 0.004));
        assert_eq!(
            detect_silences(&pcm, SILENCE_NOISE_DB, SILENCE_MIN_SEC).len(),
            1
        );
        let s = Silences::measure(&pcm);
        assert!(s.quiet);
        for spans in [&s.split, &s.no_speech] {
            assert_eq!(spans.len(), 1);
            assert!(
                (spans[0].start_sec - 5.0).abs() < 0.01 && (spans[0].end_sec - 6.0).abs() < 0.01
            );
        }
    }

    #[test]
    fn engines_that_invent_words_skip_noise_only_at_a_normal_level() {
        let piece = |i: usize| ChunkPlan {
            index: i,
            extract_start_sec: i as f64 * 100.0,
            extract_dur_sec: 100.0,
            keep_start_sec: i as f64 * 100.0,
            keep_end_sec: (i + 1) as f64 * 100.0,
            hard_cut: false,
        };
        let plan = [piece(0), piece(1), piece(2)];
        // 100-200 s is silent to the split threshold (noise) but not to the strict one.
        let s = |quiet| Silences {
            split: vec![SilenceSpan {
                start_sec: 100.0,
                end_sec: 200.0,
            }],
            no_speech: vec![],
            quiet,
        };
        assert_eq!(
            pieces_without_speech(&plan, &s(false), EngineKind::Invents),
            [false, true, false]
        );
        assert_eq!(
            pieces_without_speech(&plan, &s(false), EngineKind::Strict),
            [false; 3]
        );
        assert_eq!(
            pieces_without_speech(&plan, &s(true), EngineKind::Invents),
            [false; 3]
        );
        // One piece is always sent, even over silence.
        let all = Silences {
            split: vec![],
            no_speech: vec![SilenceSpan {
                start_sec: 0.0,
                end_sec: 100.0,
            }],
            quiet: false,
        };
        assert_eq!(
            pieces_without_speech(&plan[..1], &all, EngineKind::Strict),
            [false]
        );
    }
}
