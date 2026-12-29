//! Who spoke when in one track: the voices on the other end of a call.
//!
//! sherpa-onnx's offline speaker diarization, already linked for
//! transcription, with two small models downloaded only when the user turns
//! meeting notes on: pyannote segmentation 3.0 finds where each voice talks,
//! and NVIDIA TitaNet small turns each stretch into a voice print that is
//! grouped with the others. Nothing leaves the computer.

use std::path::{Path, PathBuf};

use crate::error::{Result, SttError};
use crate::models::{
    download_spec, remove_spec, spec_status, ArchiveMember, LocalModel, ModelFile, ModelInUse,
    ModelStatus, ModelUse,
};
use crate::CancelToken;

// pyannote segmentation 3.0 (MIT, CNRS) as the sherpa-onnx project's int8
// export, and NVIDIA TitaNet small (CC-BY-4.0) as its ONNX export: 47 MB
// together. TitaNet rather than a VoxCeleb-trained embedding: its licence is
// the one the Parakeet models already carry.
pub static VOICES: LocalModel = LocalModel {
    id: "speaker-voices",
    label: "Voices in a call (pyannote segmentation 3.0 and TitaNet small)",
    license: "MIT AND CC-BY-4.0",
    attribution: "pyannote segmentation 3.0 (https://huggingface.co/pyannote/segmentation-3.0), MIT, Copyright (c) 2022 CNRS; NVIDIA TitaNet small (https://catalog.ngc.nvidia.com/orgs/nvidia/teams/nemo/models/titanet_small), CC-BY-4.0; both converted to ONNX by the sherpa-onnx project",
    version: "pyannote-seg-3.0-int8-titanet-small-1",
    size_bytes: 6_958_444 + 40_257_283,
    resume: false,
    files: &[
        ModelFile {
            url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-segmentation-models/sherpa-onnx-pyannote-segmentation-3-0.tar.bz2",
            sha256: "24615ee884c897d9d2ba09bb4d30da6bb1b15e685065962db5b02e76e4996488",
            path: "segmentation.tar.bz2",
            bytes: 6_958_444,
            archive: Some(&[
                ArchiveMember {
                    name: "sherpa-onnx-pyannote-segmentation-3-0/model.int8.onnx",
                    path: "segmentation.int8.onnx",
                    sha256: "d582f4b4c6b48205de7e0643c57df0df5615a3c176189be3fc461e9d18827b5d",
                },
                ArchiveMember {
                    name: "sherpa-onnx-pyannote-segmentation-3-0/LICENSE",
                    path: "segmentation-LICENSE.txt",
                    sha256: "14d7016ad68e7394d6e6b78d96cc2ae431c905287b89674cfdf021e79e62b8ba",
                },
            ]),
        },
        ModelFile {
            url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-recongition-models/nemo_en_titanet_small.onnx",
            sha256: "ad4a1802485d8b34c722d2a9d04249662f2ece5d28a7a039063ca22f515a789e",
            path: "titanet-small.onnx",
            bytes: 40_257_283,
            archive: None,
        },
    ],
};

/// Voice prints closer than this are one voice; lower splits more voices.
/// Measured 2026-12-01 on sherpa-onnx's four-speaker test recording
/// (`0-four-speakers-zh.wav`, 57 s) with `examples/diarize.rs`: 0.5 and 0.6
/// found 7 voices, 0.7 to 0.9 the right 4, 1.0 found 3 and 1.1 found 2.
/// 0.8 is the middle of the range that was right.
pub const CLUSTER_THRESHOLD: f32 = 0.8;

/// A stretch where one voice talks, in milliseconds from the track's start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Turn {
    pub start_ms: u64,
    pub end_ms: u64,
    /// A label for the voice: equal numbers are the same voice.
    pub speaker: u32,
}

/// Whether the voice models are installed under `root` (the default model
/// dir when `None`).
pub fn voices_status(root: Option<&Path>) -> ModelStatus {
    spec_status(&VOICES, root)
}

/// Downloads, verifies and installs the voice models. Safe to call again.
pub fn download_voices(
    root: Option<&Path>,
    progress: &mut dyn FnMut(f64),
    cancel: &CancelToken,
) -> Result<PathBuf> {
    download_spec(&VOICES, root, progress, cancel)
}

pub fn remove_voices(root: Option<&Path>) -> Result<()> {
    remove_spec(&VOICES, root)
}

/// Whether this build can split voices (the `local` feature).
pub const VOICES_ENGINE_AVAILABLE: bool = cfg!(feature = "local");

/// The voices in `pcm` (16 kHz mono). Blocking, and not interruptible once
/// the models run: `cancel` is checked before and after. An hour of audio
/// takes a few minutes on a laptop.
pub fn diarize(pcm: &[f32], root: Option<&Path>, cancel: &CancelToken) -> Result<Vec<Turn>> {
    diarize_with_threshold(pcm, root, CLUSTER_THRESHOLD, cancel)
}

/// [`diarize`] with another clustering threshold, for tuning.
pub fn diarize_with_threshold(
    pcm: &[f32],
    root: Option<&Path>,
    threshold: f32,
    cancel: &CancelToken,
) -> Result<Vec<Turn>> {
    let _reading = ModelInUse::new(&voices_status(root).dir, ModelUse::Read);
    let status = voices_status(root);
    if !status.installed {
        return Err(SttError::ModelNotInstalled {
            model: VOICES.id,
            label: VOICES.label,
            size_bytes: VOICES.size_bytes,
        });
    }
    if !VOICES_ENGINE_AVAILABLE {
        return Err(SttError::Engine(
            "This build of Clipy has no local speech engine.".into(),
        ));
    }
    cancel.check()?;
    if pcm.len() < crate::SAMPLE_RATE as usize {
        return Ok(Vec::new());
    }
    let turns = run(pcm, &status.dir, threshold)?;
    cancel.check()?;
    Ok(turns)
}

#[cfg(not(feature = "local"))]
fn run(_: &[f32], _: &Path, _: f32) -> Result<Vec<Turn>> {
    Err(SttError::Engine(
        "This build of Clipy has no local speech engine.".into(),
    ))
}

#[cfg(feature = "local")]
fn run(pcm: &[f32], dir: &Path, threshold: f32) -> Result<Vec<Turn>> {
    use std::ffi::CString;

    use sherpa_onnx_sys as sys;

    let path = |name: &str| -> Result<CString> {
        let p = dir.join(name);
        let s = p
            .to_str()
            .ok_or_else(|| SttError::Engine("the model folder path is not valid UTF-8".into()))?;
        CString::new(s).map_err(|_| SttError::Engine("a model path contains a NUL byte".into()))
    };
    let segmentation = path("segmentation.int8.onnx")?;
    let embedding = path("titanet-small.onnx")?;
    let provider = CString::new("cpu").expect("no NUL");
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .div_ceil(2)
        .clamp(1, 4) as i32;
    let n = i32::try_from(pcm.len()).map_err(|_| {
        SttError::InvalidInput("The call track is too long to split into voices.".into())
    })?;

    // SAFETY: every field is a pointer or a number; the strings outlive the
    // calls below.
    let mut cfg: sys::OfflineSpeakerDiarizationConfig = unsafe { std::mem::zeroed() };
    cfg.segmentation.pyannote.model = segmentation.as_ptr();
    cfg.segmentation.num_threads = threads;
    cfg.segmentation.provider = provider.as_ptr();
    cfg.embedding.model = embedding.as_ptr();
    cfg.embedding.num_threads = threads;
    cfg.embedding.provider = provider.as_ptr();
    cfg.clustering.num_clusters = -1;
    cfg.clustering.threshold = threshold;
    cfg.min_duration_on = 0.3;
    cfg.min_duration_off = 0.5;

    // SAFETY: the config and its strings are valid for the call.
    let sd = unsafe { sys::SherpaOnnxCreateOfflineSpeakerDiarization(&cfg) };
    if sd.is_null() {
        return Err(SttError::Engine(
            "The voice models could not be loaded. Remove them in Settings and download them again.".into(),
        ));
    }
    // SAFETY: `sd` is valid; `pcm` holds `n` samples for the call's length.
    let result = unsafe { sys::SherpaOnnxOfflineSpeakerDiarizationProcess(sd, pcm.as_ptr(), n) };
    let mut turns = Vec::new();
    if !result.is_null() {
        // SAFETY: `result` is valid until destroyed below; the segment array
        // holds `count` entries until it is destroyed.
        unsafe {
            let count = sys::SherpaOnnxOfflineSpeakerDiarizationResultGetNumSegments(result);
            let segments = sys::SherpaOnnxOfflineSpeakerDiarizationResultSortByStartTime(result);
            if !segments.is_null() && count > 0 {
                for s in std::slice::from_raw_parts(segments, count as usize) {
                    if !(s.start.is_finite() && s.end.is_finite()) || s.speaker < 0 {
                        continue;
                    }
                    let start_ms = (s.start.max(0.0) * 1000.0).round() as u64;
                    let end_ms = (s.end.max(0.0) * 1000.0).round() as u64;
                    if end_ms > start_ms {
                        turns.push(Turn {
                            start_ms,
                            end_ms,
                            speaker: s.speaker as u32,
                        });
                    }
                }
                sys::SherpaOnnxOfflineSpeakerDiarizationDestroySegment(segments);
            }
            sys::SherpaOnnxOfflineSpeakerDiarizationDestroyResult(result);
        }
    }
    // SAFETY: created above, destroyed once.
    unsafe { sys::SherpaOnnxDestroyOfflineSpeakerDiarization(sd) };
    if result.is_null() {
        return Err(SttError::Engine(
            "The voices in the call could not be told apart.".into(),
        ));
    }
    Ok(turns)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_download_size_is_the_sum_of_its_files() {
        assert_eq!(
            VOICES.files.iter().map(|f| f.bytes).sum::<u64>(),
            VOICES.size_bytes
        );
    }

    #[test]
    fn not_installed_until_downloaded() {
        let root = tempfile::tempdir().unwrap();
        let err = diarize(&[0.0; 32_000], Some(root.path()), &CancelToken::new()).unwrap_err();
        assert!(matches!(
            err,
            SttError::ModelNotInstalled {
                model: "speaker-voices",
                ..
            }
        ));
        assert!(!voices_status(Some(root.path())).installed);
    }
}
