//! Downloadable speech models for on-device transcription.
//!
//! The same models, pinned checksums, folder layout and install marker as
//! `packages/transcribe/src/models.ts`, so a model downloaded by the CLI
//! is reused by the app and the other way round. Nothing is downloaded unless
//! [`download_model`] is called, which the app does only after the user
//! agrees. Every file is checked against a pinned SHA-256, and a model is
//! staged in a temporary folder that is renamed into place only once every
//! file has verified, so a model folder is either complete or absent.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::thread;
use std::time::Duration;

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::error::{Result, SttError};
use crate::util::{hex, iso_now, process_alive, random_hex};
use crate::CancelToken;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LocalModelId {
    /// NVIDIA Parakeet TDT-CTC 110M, English only, int8, run as a CTC model.
    EnglishFast,
    /// The same Parakeet 110M exported as a transducer, so it can take the
    /// user's dictionary as sherpa-onnx hotwords. The Mac app's English
    /// fallback where the Neural Engine model cannot run. Its own folder
    /// (`english-words`): the CLI's `english-fast` download stays untouched,
    /// and the TS package and the CLI do not know it.
    EnglishWords,
    /// OpenAI Whisper base, about 99 languages, int8.
    Multilingual,
    /// OpenAI Whisper small, about 99 languages, ggml q5_1, run through
    /// whisper.cpp (the `whisper` feature). The one model that takes the
    /// user's dictionary as a prompt. The Mac app's only; the TS package and
    /// the CLI do not know it, and its folder (`whisper-small`) is its own.
    WhisperSmall,
    /// OpenAI Whisper large-v3-turbo, about 99 languages, ggml q5_0, run
    /// through whisper.cpp like `whisper-small`. The more accurate Whisper,
    /// for mixed-language speech (Hindi and English in one sentence). The
    /// Mac app's only; its folder (`whisper-turbo`) is its own.
    WhisperTurbo,
    /// NVIDIA Parakeet TDT 0.6B v2, English only, int8 transducer on the CPU.
    /// The Windows app's default (the Mac runs the same model on the Neural
    /// Engine instead). Takes the dictionary as hotwords like
    /// `english-words`. Its folder (`parakeet-en`) is its own; the TS package
    /// and the CLI do not know it.
    ParakeetEn,
}

impl LocalModelId {
    pub const ALL: [LocalModelId; 6] = [
        LocalModelId::EnglishFast,
        LocalModelId::EnglishWords,
        LocalModelId::Multilingual,
        LocalModelId::WhisperSmall,
        LocalModelId::WhisperTurbo,
        LocalModelId::ParakeetEn,
    ];

    /// The id shared with the TS package and the CLI (`english-fast`,
    /// `multilingual`); `english-words`, `whisper-small` and `parakeet-en`
    /// exist in this crate only.
    pub fn as_str(self) -> &'static str {
        match self {
            LocalModelId::EnglishFast => "english-fast",
            LocalModelId::EnglishWords => "english-words",
            LocalModelId::Multilingual => "multilingual",
            LocalModelId::WhisperSmall => "whisper-small",
            LocalModelId::WhisperTurbo => "whisper-turbo",
            LocalModelId::ParakeetEn => "parakeet-en",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.as_str() == s)
    }

    pub fn spec(self) -> &'static LocalModel {
        match self {
            LocalModelId::EnglishFast => &ENGLISH_FAST,
            LocalModelId::EnglishWords => &ENGLISH_WORDS,
            LocalModelId::Multilingual => &MULTILINGUAL,
            LocalModelId::WhisperSmall => &WHISPER_SMALL,
            LocalModelId::WhisperTurbo => &WHISPER_TURBO,
            LocalModelId::ParakeetEn => &PARAKEET_EN,
        }
    }

    /// Whether this build can run the model: sherpa-onnx models need the
    /// `local` feature, `whisper-small` the `whisper` feature. A model this
    /// build cannot run should not be offered for download.
    pub fn engine_available(self) -> bool {
        match self {
            LocalModelId::EnglishFast
            | LocalModelId::EnglishWords
            | LocalModelId::Multilingual
            | LocalModelId::ParakeetEn => cfg!(feature = "local"),
            LocalModelId::WhisperSmall | LocalModelId::WhisperTurbo => cfg!(feature = "whisper"),
        }
    }

    /// Whether the model runs through whisper.cpp rather than sherpa-onnx.
    pub fn is_whisper_cpp(self) -> bool {
        matches!(
            self,
            LocalModelId::WhisperSmall | LocalModelId::WhisperTurbo
        )
    }

    /// Whether the model reads the dictionary words passed to
    /// [`crate::transcribe_local_with_words`]: `english-words` and
    /// `parakeet-en` as hotwords.
    /// `whisper-small` reads them as its prompt only while
    /// `whisper_engine::WHISPER_DICTIONARY_PROMPT` is on (off: the
    /// 2026-11-29 benchmark measured the prompt rewriting 9% of the words
    /// that were not dictionary words). The others ignore them (the caller's
    /// spelling pass still applies).
    pub fn takes_words(self) -> bool {
        match self {
            LocalModelId::EnglishWords | LocalModelId::ParakeetEn => true,
            LocalModelId::WhisperSmall | LocalModelId::WhisperTurbo => {
                crate::whisper_engine::WHISPER_DICTIONARY_PROMPT
            }
            LocalModelId::EnglishFast | LocalModelId::Multilingual => false,
        }
    }
}

#[derive(Debug)]
pub struct ArchiveMember {
    /// Path inside the archive.
    pub name: &'static str,
    /// Path inside the model folder.
    pub path: &'static str,
    pub sha256: &'static str,
}

#[derive(Debug)]
pub struct ModelFile {
    pub url: &'static str,
    pub sha256: &'static str,
    /// Path inside the model folder (for an archive, its name while it downloads).
    pub path: &'static str,
    /// Download size in bytes; the download is cut off past it.
    pub bytes: u64,
    /// Set when `url` is a `.tar.bz2`: the files to keep from it, each with its own checksum.
    pub archive: Option<&'static [ArchiveMember]>,
}

#[derive(Debug)]
pub struct LocalModel {
    pub id: &'static str,
    pub label: &'static str,
    /// SPDX id of the model weights' license.
    pub license: &'static str,
    /// Who made the model and where it comes from, for notices.
    pub attribution: &'static str,
    /// Bumped when the files change, so an older install reads as not installed.
    pub version: &'static str,
    /// Total download size in bytes.
    pub size_bytes: u64,
    /// A stopped or broken download stays and goes on from there. For a model
    /// of gigabytes; the others start again.
    pub resume: bool,
    pub files: &'static [ModelFile],
}

// It is only published as an archive (104 MB download, 132 MB unpacked). It
// fails on long input, so audio is fed in pieces of at most 180 seconds.
static ENGLISH_FAST: LocalModel = LocalModel {
    id: "english-fast",
    label: "English, fast (Parakeet TDT-CTC 110M)",
    license: "CC-BY-4.0",
    attribution: "NVIDIA Parakeet TDT-CTC 110M (https://huggingface.co/nvidia/parakeet-tdt_ctc-110m), CC-BY-4.0, converted to ONNX int8 by the sherpa-onnx project",
    version: "parakeet-tdt-ctc-110m-en-int8-1",
    size_bytes: 104_337_827,
    resume: false,
    files: &[ModelFile {
        url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-nemo-parakeet_tdt_ctc_110m-en-36000-int8.tar.bz2",
        sha256: "17f945007b52ccd8b7200ffc7c5652e9e8e961dfdf479cefcabd06cf5703630b",
        path: "parakeet.tar.bz2",
        bytes: 104_337_827,
        archive: Some(&[
            ArchiveMember {
                name: "sherpa-onnx-nemo-parakeet_tdt_ctc_110m-en-36000-int8/model.int8.onnx",
                path: "model.int8.onnx",
                sha256: "9177a9146cf32ee0cc8152276ef95116f312018d316be37ccf57f7efea81fc1a",
            },
            ArchiveMember {
                name: "sherpa-onnx-nemo-parakeet_tdt_ctc_110m-en-36000-int8/tokens.txt",
                path: "tokens.txt",
                sha256: "450e56bd2f036fe5b6aa821865838cc5aa9d8b0106134ce9a9ba0664abe6cd10",
            },
        ]),
    }],
};

// The same 110M model as ENGLISH_FAST, exported with its transducer head
// (108 MB download). Decoded with beam search when a word list is given, which
// is what lets it prefer the user's dictionary words; same 180 s piece limit.
// On the 2026-11-29 benchmark (9 English recordings, 92 dictionary words) it
// matched english-fast's accuracy and, with the spelling pass, got 76% of the
// dictionary words right without hotwords (english-fast 64%), 94% with them.
static ENGLISH_WORDS: LocalModel = LocalModel {
    id: "english-words",
    label: "Parakeet English, small (TDT 110M)",
    license: "CC-BY-4.0",
    attribution: "NVIDIA Parakeet TDT-CTC 110M (https://huggingface.co/nvidia/parakeet-tdt_ctc-110m), CC-BY-4.0, transducer head converted to ONNX int8 by the sherpa-onnx project",
    version: "parakeet-tdt-transducer-110m-en-int8-1",
    size_bytes: 108_035_095,
    resume: false,
    files: &[ModelFile {
        url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-nemo-parakeet_tdt_transducer_110m-en-36000-int8.tar.bz2",
        sha256: "f628312e9fdf8686374cb01a69425c41732529d540860311f16f37cbc32cfe9b",
        path: "parakeet-transducer.tar.bz2",
        bytes: 108_035_095,
        archive: Some(&[
            ArchiveMember {
                name: "sherpa-onnx-nemo-parakeet_tdt_transducer_110m-en-36000-int8/encoder.int8.onnx",
                path: "encoder.int8.onnx",
                sha256: "0f35509ddeb9b39002fb077d979a9fe74f06eb0bc4dd5c34f512f82e5111d657",
            },
            ArchiveMember {
                name: "sherpa-onnx-nemo-parakeet_tdt_transducer_110m-en-36000-int8/decoder.int8.onnx",
                path: "decoder.int8.onnx",
                sha256: "f7c331c5504c2e593c76ed22b728e3f554af6c4a383dde862e719ced08b1da19",
            },
            ArchiveMember {
                name: "sherpa-onnx-nemo-parakeet_tdt_transducer_110m-en-36000-int8/joiner.int8.onnx",
                path: "joiner.int8.onnx",
                sha256: "bf7dff69e9f2cdbe9943d70da358f38b361c115ba0105bae7e908e0d6ec782f6",
            },
            ArchiveMember {
                name: "sherpa-onnx-nemo-parakeet_tdt_transducer_110m-en-36000-int8/tokens.txt",
                path: "tokens.txt",
                sha256: "450e56bd2f036fe5b6aa821865838cc5aa9d8b0106134ce9a9ba0664abe6cd10",
            },
        ]),
    }],
};

// Pinned to a Hugging Face commit so the bytes behind the URL cannot change
// under the checksum. Base rather than tiny: tiny is a third smaller but
// noticeably worse outside English. Whisper reads at most 30 s at a time.
static MULTILINGUAL: LocalModel = LocalModel {
    id: "multilingual",
    label: "All languages (Whisper base)",
    license: "MIT",
    attribution: "OpenAI Whisper base (https://github.com/openai/whisper), MIT, converted to ONNX int8 by the sherpa-onnx project",
    version: "whisper-base-int8-1",
    size_bytes: 160_609_290,
    resume: false,
    files: &[
        ModelFile {
            url: "https://huggingface.co/csukuangfj/sherpa-onnx-whisper-base/resolve/bb53ee204431c90d314c1cc08d28d23e5b7927cc/base-encoder.int8.onnx",
            sha256: "0b8fb1304b6109976038efff5ace81720e00386f3ff6b54ee8c75291ca0a1e11",
            path: "encoder.int8.onnx",
            bytes: 29_120_534,
            archive: None,
        },
        ModelFile {
            url: "https://huggingface.co/csukuangfj/sherpa-onnx-whisper-base/resolve/bb53ee204431c90d314c1cc08d28d23e5b7927cc/base-decoder.int8.onnx",
            sha256: "9759d217388a01b3a4c7c15533201067b48ae819c4daafc8624e64b9409dc02d",
            path: "decoder.int8.onnx",
            bytes: 130_672_026,
            archive: None,
        },
        ModelFile {
            url: "https://huggingface.co/csukuangfj/sherpa-onnx-whisper-base/resolve/bb53ee204431c90d314c1cc08d28d23e5b7927cc/base-tokens.txt",
            sha256: "b34b360dbb493e781e479794586d661700670d65564001f23024971d1f2fa126",
            path: "tokens.txt",
            bytes: 816_730,
            archive: None,
        },
    ],
};

// whisper.cpp's own ggml conversion, pinned to a Hugging Face commit of
// ggerganov/whisper.cpp (the checksum is the file's LFS oid there). Small
// rather than base or large-v3-turbo: on a 65 s test with 14 names, a prompt
// listing them took small from 10 to 27 of 30 names right (turbo 8 to 25), at
// about a third of turbo's time and download. q5_1 is 39% of the f16 file.
static WHISPER_SMALL: LocalModel = LocalModel {
    id: "whisper-small",
    label: "All languages (Whisper small)",
    license: "MIT",
    attribution: "OpenAI Whisper small (https://github.com/openai/whisper), MIT, converted to ggml q5_1 by the whisper.cpp project (https://huggingface.co/ggerganov/whisper.cpp)",
    version: "whisper-small-q5_1-1",
    size_bytes: 190_085_487,
    resume: false,
    files: &[ModelFile {
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-small-q5_1.bin",
        sha256: "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb",
        path: "ggml-small-q5_1.bin",
        bytes: 190_085_487,
        archive: None,
    }],
};

// Whisper large-v3-turbo, whisper.cpp's own ggml q5_0 conversion, pinned to
// the same Hugging Face commit as Whisper small (checksum and size checked
// against that commit's LFS listing, 2026-12-10). Offered for speech that
// mixes languages: on FLEURS Hindi, English and Hindi-then-English clips
// (2026-12-10 benchmark, `transcription_choice`), it kept both languages of a
// mixed clip where streaming Nemotron dropped the second one.
static WHISPER_TURBO: LocalModel = LocalModel {
    id: "whisper-turbo",
    label: "All languages, most accurate (Whisper large-v3-turbo)",
    license: "MIT",
    attribution: "OpenAI Whisper large-v3-turbo (https://github.com/openai/whisper), MIT, converted to ggml q5_0 by the whisper.cpp project (https://huggingface.co/ggerganov/whisper.cpp)",
    version: "whisper-large-v3-turbo-q5_0-1",
    size_bytes: 574_041_195,
    resume: false,
    files: &[ModelFile {
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-large-v3-turbo-q5_0.bin",
        sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
        path: "ggml-large-v3-turbo-q5_0.bin",
        bytes: 574_041_195,
        archive: None,
    }],
};

// NVIDIA Parakeet TDT 0.6B v2 as the sherpa-onnx project's int8 transducer
// export (482 MB download, 661 MB unpacked). The Windows app's default: on
// the 2026-11-29 benchmark v2 had the lowest word error rate of every model
// tried (7.1%, against 9.0 to 9.3% for the 110M models). Measured 2026-11-30
// on a 4-core x86 Linux box: 0.13x real time on 2 threads for 30 s of speech
// (a 10 s dictation in about 1.3 s), 0.09x on 4 threads. Long pieces drop
// words: on a 5-minute reading, 130 s pieces lost 190 of 812 words and one
// 300 s pass lost about 100, while 20 to 60 s pieces were all complete, so
// pieces stay at 30 s or less (`local::chunking_for`).
static PARAKEET_EN: LocalModel = LocalModel {
    id: "parakeet-en",
    label: "Parakeet English (TDT 0.6B v2)",
    license: "CC-BY-4.0",
    attribution: "NVIDIA Parakeet TDT 0.6B v2 (https://huggingface.co/nvidia/parakeet-tdt-0.6b-v2), CC-BY-4.0, converted to ONNX int8 by the sherpa-onnx project",
    version: "parakeet-tdt-0.6b-v2-int8-1",
    size_bytes: 482_440_461,
    resume: false,
    files: &[ModelFile {
        url: "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8.tar.bz2",
        sha256: "6fc4426b54aa549a0019b8a75b8dea59164e71790a37ac56a045ad57f915f714",
        path: "parakeet-tdt-0.6b-v2.tar.bz2",
        bytes: 482_440_461,
        archive: Some(&[
            ArchiveMember {
                name: "sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8/encoder.int8.onnx",
                path: "encoder.int8.onnx",
                sha256: "92a10bd9c23936ea0566c29f963bc57c2a5df4261b6a8921c39abea66557ca8b",
            },
            ArchiveMember {
                name: "sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8/decoder.int8.onnx",
                path: "decoder.int8.onnx",
                sha256: "4d097bae3bac5c96018d5293ba39f1b657296102b142affda40378f38b020f41",
            },
            ArchiveMember {
                name: "sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8/joiner.int8.onnx",
                path: "joiner.int8.onnx",
                sha256: "77a29f3e5ac7d37074e0af465391b80f314015d5b97f0f90c6c7767f1d56f428",
            },
            ArchiveMember {
                name: "sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8/tokens.txt",
                path: "tokens.txt",
                sha256: "ec182b70dd42113aff6c5372c75cac58c952443eb22322f57bbd7f53977d497d",
            },
        ]),
    }],
};

const MARKER: &str = ".installed.json";

/// Platform cache folder for models, the same one the CLI uses:
/// `~/.cache/clipy-local/models` on Linux (or `$XDG_CACHE_HOME`),
/// `~/Library/Caches/clipy-local/models` on macOS,
/// `%LOCALAPPDATA%\clipy-local\models` on Windows.
pub fn default_model_dir() -> PathBuf {
    #[cfg(windows)]
    if let Some(base) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
        return PathBuf::from(base).join("clipy-local").join("models");
    }
    dirs::cache_dir()
        .or_else(|| dirs::home_dir().map(|h| h.join(".cache")))
        .unwrap_or_else(std::env::temp_dir)
        .join("clipy-local")
        .join("models")
}

/// Final paths of a model's files inside its folder, by file name.
pub fn model_file_paths(model: LocalModelId, dir: &Path) -> Vec<(&'static str, PathBuf)> {
    spec_file_paths(model.spec(), dir)
}

pub(crate) fn spec_file_paths(spec: &LocalModel, dir: &Path) -> Vec<(&'static str, PathBuf)> {
    let mut out = Vec::new();
    for f in spec.files {
        match f.archive {
            Some(members) => out.extend(members.iter().map(|m| (m.path, dir.join(m.path)))),
            None => out.push((f.path, dir.join(f.path))),
        }
    }
    out
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelStatus {
    pub installed: bool,
    /// The model's own folder (`<root>/<model id>`), whether or not it exists.
    pub dir: PathBuf,
    pub label: &'static str,
    pub size_bytes: u64,
}

/// Whether `model` is installed under `root` (the default model dir when `None`).
pub fn model_status(model: LocalModelId, root: Option<&Path>) -> ModelStatus {
    spec_status(model.spec(), root)
}

/// [`model_status`] for any model, also one that is not a speech model.
pub fn spec_status(spec: &LocalModel, root: Option<&Path>) -> ModelStatus {
    let root = root
        .map(Path::to_path_buf)
        .unwrap_or_else(default_model_dir);
    let dir = root.join(spec.id);
    #[derive(Deserialize)]
    struct Marker {
        version: Option<String>,
    }
    let installed = fs::read(dir.join(MARKER))
        .ok()
        .and_then(|b| serde_json::from_slice::<Marker>(&b).ok())
        .is_some_and(|m| m.version.as_deref() == Some(spec.version))
        && spec_file_paths(spec, &dir).iter().all(|(_, p)| p.is_file());
    ModelStatus {
        installed,
        dir,
        label: spec.label,
        size_bytes: spec.size_bytes,
    }
}

/// Where a download that goes on later keeps its files.
fn kept_stage(spec: &LocalModel, root: &Path) -> PathBuf {
    root.join(format!(".{}.partial", spec.id))
}

/// How much of a model a stopped download left (`LocalModel::resume`).
pub fn partial_bytes(spec: &LocalModel, root: Option<&Path>) -> u64 {
    let root = root
        .map(Path::to_path_buf)
        .unwrap_or_else(default_model_dir);
    let stage = kept_stage(spec, &root);
    let size = |f: &ModelFile| fs::metadata(stage.join(f.path)).map_or(0, |m| m.len());
    spec.files.iter().map(size).sum()
}

/// Addresses to try before a file's own download address, by that address
/// (Clipy's CDN copy of each model). Set by the app from Clipy's model
/// catalog; empty unless it is set, so the CLI and Clipy Local download from
/// the original hosts. Every address must serve the same bytes: the file is
/// checked against its built-in checksum whichever address it came from.
fn mirrors() -> &'static Mutex<HashMap<String, Vec<String>>> {
    static MIRRORS: OnceLock<Mutex<HashMap<String, Vec<String>>>> = OnceLock::new();
    MIRRORS.get_or_init(Default::default)
}

/// Replaces the addresses tried before each file's own (see `mirrors`).
/// Only https addresses are kept.
pub fn set_download_mirrors(map: HashMap<String, Vec<String>>) {
    *mirrors().lock().unwrap_or_else(|p| p.into_inner()) = https_only(map);
}

fn https_only(map: HashMap<String, Vec<String>>) -> HashMap<String, Vec<String>> {
    map.into_iter()
        .map(|(origin, urls)| {
            let urls = urls
                .into_iter()
                .filter(|u| u.starts_with("https://"))
                .collect::<Vec<_>>();
            (origin, urls)
        })
        .filter(|(_, urls)| !urls.is_empty())
        .collect()
}

/// The addresses a file is fetched from, in order: its mirrors, then its own.
fn download_candidates(origin: &str) -> Vec<String> {
    let mut out: Vec<String> = mirrors()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(origin)
        .cloned()
        .unwrap_or_default();
    out.retain(|u| u != origin);
    out.dedup();
    out.push(origin.to_string());
    out
}

/// Download, verify and install a model under `root` (the default model dir
/// when `None`). Returns its folder. Safe to call again: an installed model is
/// returned as is. `progress` receives 0..=1.
pub fn download_model(
    model: LocalModelId,
    root: Option<&Path>,
    progress: &mut dyn FnMut(f64),
    cancel: &CancelToken,
) -> Result<PathBuf> {
    download_spec(model.spec(), root, progress, cancel)
}

/// [`download_model`] for any model, also one that is not a speech model.
pub fn download_spec(
    spec: &LocalModel,
    root: Option<&Path>,
    progress: &mut dyn FnMut(f64),
    cancel: &CancelToken,
) -> Result<PathBuf> {
    // Taken before the status is read, so a removal under way finishes first.
    let _downloading = ModelInUse::new(&spec_status(spec, root).dir, ModelUse::Download);
    let status = spec_status(spec, root);
    if status.installed {
        progress(1.0);
        return Ok(status.dir);
    }
    let root = status
        .dir
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    fs::create_dir_all(&root)?;
    remove_abandoned_stages(&root);
    let stage = if spec.resume {
        kept_stage(spec, &root)
    } else {
        root.join(format!(
            ".{}.partial-{}-{}",
            spec.id,
            std::process::id(),
            random_hex()
        ))
    };
    fs::create_dir_all(&stage)?;

    let result = (|| -> Result<()> {
        let client = download_client()?;
        let has_archive = spec.files.iter().any(|f| f.archive.is_some());
        let total: u64 = spec.files.iter().map(|f| f.bytes).sum::<u64>().max(1);
        let share = if has_archive { 0.85 } else { 1.0 };
        let mut done = 0u64;
        progress(0.0);
        for f in spec.files {
            cancel.check()?;
            let dest = stage.join(f.path);
            let mut failure = None;
            for url in download_candidates(f.url) {
                let length = || fs::metadata(&dest).map_or(0, |m| m.len());
                loop {
                    cancel.check()?;
                    let before = length();
                    let mut fetched = 0u64;
                    let result =
                        download_verified(&client, &url, &dest, f, spec, cancel, &mut |n| {
                            fetched += n;
                            done += n;
                            progress((done as f64 / total as f64 * share).min(share));
                        });
                    let Err(e) = result else {
                        failure = None;
                        break;
                    };
                    done -= fetched;
                    let other_file =
                        matches!(e, SttError::Checksum(_) | SttError::DownloadTooLarge { .. });
                    let keep = spec.resume && !other_file;
                    if matches!(e, SttError::Cancelled) {
                        return Err(e);
                    }
                    if !keep {
                        // The next address starts the file again.
                        let _ = fs::remove_file(&dest);
                    }
                    failure = Some(e);
                    // The connection dropped on the way: go on from there.
                    if !keep || length() <= before {
                        break;
                    }
                }
                if failure.is_none() {
                    break;
                }
            }
            if let Some(e) = failure {
                return Err(e);
            }
            if let Some(members) = f.archive {
                extract_archive_members(&dest, members, &stage, spec.label, cancel)?;
                fs::remove_file(&dest)?;
            }
        }
        let marker = serde_json::json!({ "model": spec.id, "version": spec.version, "installedAt": iso_now() });
        fs::write(
            stage.join(MARKER),
            serde_json::to_vec_pretty(&marker).unwrap_or_default(),
        )?;
        cancel.check()?;
        if status.dir.exists() {
            fs::remove_dir_all(&status.dir)?;
        }
        fs::rename(&stage, &status.dir)?;
        Ok(())
    })();
    match result {
        Ok(()) => {
            progress(1.0);
            Ok(status.dir)
        }
        Err(e) => {
            if !spec.resume {
                let _ = fs::remove_dir_all(&stage);
            }
            if cancel.is_cancelled() {
                Err(SttError::Cancelled)
            } else {
                Err(e)
            }
        }
    }
}

/// How a model's folder is being used right now: downloads into it and
/// transcriptions reading it. `remove_model` refuses while either runs.
#[derive(Default)]
struct Uses {
    downloads: usize,
    readers: usize,
}

/// The uses of every model folder, by folder. Removal holds this lock while it
/// deletes, so a download or transcription that starts meanwhile waits for it
/// and then finds the model gone instead of losing its files mid-way.
fn uses() -> MutexGuard<'static, HashMap<PathBuf, Uses>> {
    static USES: OnceLock<Mutex<HashMap<PathBuf, Uses>>> = OnceLock::new();
    USES.get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ModelUse {
    Download,
    Read,
}

/// Marks a model folder as in use until dropped.
pub(crate) struct ModelInUse {
    dir: PathBuf,
    kind: ModelUse,
}

impl ModelInUse {
    pub(crate) fn new(dir: &Path, kind: ModelUse) -> Self {
        let mut uses = uses();
        let entry = uses.entry(dir.to_path_buf()).or_default();
        match kind {
            ModelUse::Download => entry.downloads += 1,
            ModelUse::Read => entry.readers += 1,
        }
        Self {
            dir: dir.to_path_buf(),
            kind,
        }
    }
}

impl Drop for ModelInUse {
    fn drop(&mut self) {
        let mut uses = uses();
        if let Some(entry) = uses.get_mut(&self.dir) {
            match self.kind {
                ModelUse::Download => entry.downloads = entry.downloads.saturating_sub(1),
                ModelUse::Read => entry.readers = entry.readers.saturating_sub(1),
            }
            if entry.downloads == 0 && entry.readers == 0 {
                uses.remove(&self.dir);
            }
        }
    }
}

/// Delete an installed model under `root` (the default model dir when
/// `None`), so it reads as not installed and can be downloaded again.
///
/// Refuses while the model is downloading or a transcription is using it.
/// The marker goes first: without it the model reads as not installed, so a
/// removal stopped part way (a file another program holds open) never leaves
/// a model that looks usable, and the next download clears what is left.
/// Removing a model that is not installed does nothing.
pub fn remove_model(model: LocalModelId, root: Option<&Path>) -> Result<()> {
    remove_spec(model.spec(), root)
}

/// [`remove_model`] for any model, and what a stopped download left.
pub fn remove_spec(spec: &LocalModel, root: Option<&Path>) -> Result<()> {
    let dir = spec_status(spec, root).dir;
    let uses = uses();
    if let Some(current) = uses.get(&dir) {
        if current.downloads > 0 {
            return Err(SttError::ModelBusy(format!(
                "The {} model is downloading. Cancel the download before removing it.",
                spec.label
            )));
        }
        if current.readers > 0 {
            return Err(SttError::ModelBusy(format!(
                "The {} model is transcribing a recording. Remove it once that has finished.",
                spec.label
            )));
        }
    }
    let gone = |result: io::Result<()>| match result {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    };
    gone(fs::remove_file(dir.join(MARKER)))?;
    gone(fs::remove_dir_all(&dir))?;
    if let Some(root) = dir.parent().filter(|_| spec.resume) {
        gone(fs::remove_dir_all(kept_stage(spec, root)))?;
    }
    drop(uses);
    Ok(())
}

fn download_client() -> Result<reqwest::blocking::Client> {
    // Redirects are followed: the model hosts serve from a CDN, and no key or
    // other credential is sent with these requests. The total timeout is a
    // backstop only: a stalled connection is caught by `STALL_TIMEOUT`.
    reqwest::blocking::Client::builder()
        .redirect(reqwest::redirect::Policy::limited(10))
        .connect_timeout(Duration::from_secs(30))
        .timeout(Duration::from_secs(2 * 60 * 60))
        .user_agent(concat!("clipy-local-stt/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|_| SttError::Download("Could not start the model download".into()))
}

enum Chunk {
    /// The status, the length, and where in the file the answer begins.
    Head(u16, Option<u64>, u64),
    Data(Vec<u8>),
    End,
    Failed(&'static str),
}

const POLL: Duration = Duration::from_millis(50);
/// A download that receives nothing for this long is given up.
const STALL_TIMEOUT: Duration = Duration::from_secs(60);

/// What an earlier download left at `dest`, hashed, and its length. A file
/// longer than expected is not one of ours.
fn hash_kept(dest: &Path, max_bytes: u64, cancel: &CancelToken) -> Result<(Sha256, u64)> {
    let mut hash = Sha256::new();
    let Ok(mut file) = File::open(dest) else {
        return Ok((hash, 0));
    };
    let mut buf = vec![0u8; 1024 * 1024];
    let mut length = 0u64;
    loop {
        cancel.check()?;
        let n = file.read(&mut buf)?;
        if n == 0 {
            return Ok((hash, length));
        }
        length += n as u64;
        if length > max_bytes {
            return Ok((Sha256::new(), 0));
        }
        hash.update(&buf[..n]);
    }
}

/// Stream `url` to `dest`, hashing as it goes. A server that sends more than
/// the file's expected size is cut off at that size instead of filling the
/// disk. With `LocalModel::resume` it asks only for what is missing.
fn download_verified(
    client: &reqwest::blocking::Client,
    url: &str,
    dest: &Path,
    file: &ModelFile,
    spec: &LocalModel,
    cancel: &CancelToken,
    on_bytes: &mut dyn FnMut(u64),
) -> Result<()> {
    let (label, max_bytes) = (spec.label, file.bytes);
    let (mut hash, mut received) = if spec.resume {
        hash_kept(dest, max_bytes, cancel)?
    } else {
        (Sha256::new(), 0)
    };
    let verify = |hash: Sha256| {
        if hex(&hash.finalize()) == file.sha256.to_ascii_lowercase() {
            Ok(())
        } else {
            Err(SttError::Checksum(label.to_string()))
        }
    };
    if received == max_bytes && received > 0 {
        on_bytes(received);
        return verify(hash);
    }
    // The request and every read run on a helper thread, so a cancel or a
    // stalled connection is noticed at once instead of after a blocked read.
    let (tx, rx) = mpsc::sync_channel::<Chunk>(8);
    let mut req = client.get(url);
    if received > 0 {
        req = req.header("Range", format!("bytes={received}-"));
    }
    thread::Builder::new()
        .name("clipy-model-download".into())
        .spawn(move || {
            let mut res = match req.send() {
                Ok(r) => r,
                Err(e) => {
                    let _ = tx.send(Chunk::Failed(if e.is_timeout() {
                        "the server did not answer in time"
                    } else {
                        "the server could not be reached"
                    }));
                    return;
                }
            };
            // "bytes 100-199/200"
            let from = res
                .headers()
                .get("content-range")
                .and_then(|v| v.to_str().ok()?.strip_prefix("bytes ")?.split('-').next())
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            let head = Chunk::Head(res.status().as_u16(), res.content_length(), from);
            if tx.send(head).is_err() {
                return;
            }
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                match res.read(&mut buf) {
                    Ok(0) => {
                        let _ = tx.send(Chunk::End);
                        return;
                    }
                    Ok(n) => {
                        if tx.send(Chunk::Data(buf[..n].to_vec())).is_err() {
                            return;
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => {
                        let _ = tx.send(Chunk::Failed("the connection dropped"));
                        return;
                    }
                }
            }
        })?;
    let next = || -> Result<Chunk> {
        let mut waited = Duration::ZERO;
        loop {
            cancel.check()?;
            match rx.recv_timeout(POLL) {
                Ok(c) => return Ok(c),
                Err(RecvTimeoutError::Timeout) => {
                    waited += POLL;
                    if waited >= STALL_TIMEOUT {
                        return Err(SttError::Download(format!(
                            "Could not download {label}: the connection stalled"
                        )));
                    }
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(SttError::Download(format!(
                        "Could not download {label}: the connection dropped"
                    )))
                }
            }
        }
    };
    match next()? {
        Chunk::Head(status, len, from) => {
            if !(200..300).contains(&status) {
                return Err(SttError::Download(format!(
                    "Could not download {label} (HTTP {status})"
                )));
            }
            if from != received {
                // The whole file again.
                (hash, received) = (Sha256::new(), 0);
                if from != 0 {
                    return Err(SttError::Download(format!("Could not download {label}")));
                }
            }
            if len.is_some_and(|n| n > max_bytes - received) {
                return Err(SttError::DownloadTooLarge {
                    what: label.to_string(),
                    max_bytes,
                });
            }
        }
        Chunk::Failed(why) => {
            return Err(SttError::Download(format!(
                "Could not download {label}: {why}"
            )))
        }
        _ => return Err(SttError::Download(format!("Could not download {label}"))),
    }
    let mut out = BufWriter::new(if received > 0 {
        on_bytes(received);
        File::options().append(true).open(dest)?
    } else {
        File::create(dest)?
    });
    loop {
        let data = match next()? {
            Chunk::Data(d) => d,
            Chunk::End => break,
            Chunk::Failed(why) => {
                return Err(SttError::Download(format!(
                    "Could not download {label}: {why}"
                )))
            }
            Chunk::Head(..) => continue,
        };
        received += data.len() as u64;
        if received > max_bytes {
            return Err(SttError::DownloadTooLarge {
                what: label.to_string(),
                max_bytes,
            });
        }
        hash.update(&data);
        out.write_all(&data)?;
        on_bytes(data.len() as u64);
    }
    out.flush()?;
    drop(out);
    verify(hash)
}

/// A reader that stops with an error once the token is cancelled.
struct CancelRead<'a, R> {
    inner: R,
    cancel: &'a CancelToken,
}

impl<R: Read> Read for CancelRead<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.cancel.is_cancelled() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        self.inner.read(buf)
    }
}

/// Pull the listed members out of a verified `.tar.bz2`, streaming each one
/// to a temporary file while hashing it, and rename it into place only when
/// its checksum matches.
fn extract_archive_members(
    archive_path: &Path,
    members: &[ArchiveMember],
    out_dir: &Path,
    label: &str,
    cancel: &CancelToken,
) -> Result<()> {
    let unpack_err = || SttError::Download(format!("The {label} archive could not be unpacked"));
    let file = File::open(archive_path)?;
    let reader = CancelRead {
        inner: bzip2::read::BzDecoder::new(io::BufReader::new(file)),
        cancel,
    };
    let mut tar = tar::Archive::new(reader);
    let mut found = vec![false; members.len()];
    let entries = tar.entries().map_err(|_| unpack_err())?;
    for entry in entries {
        cancel.check()?;
        let mut entry = entry.map_err(|_| {
            if cancel.is_cancelled() {
                SttError::Cancelled
            } else {
                unpack_err()
            }
        })?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let name = match entry.path() {
            Ok(p) => p.to_string_lossy().replace('\\', "/"),
            Err(_) => continue,
        };
        let name = name.strip_prefix("./").unwrap_or(&name).to_string();
        let Some(i) = members.iter().position(|m| m.name == name) else {
            continue;
        };
        let m = &members[i];
        let tmp = out_dir.join(format!(".{}.{}.tmp", m.path, random_hex()));
        let mut hash = Sha256::new();
        {
            let mut out = BufWriter::new(File::create(&tmp)?);
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                let n = match entry.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(_) => {
                        let _ = fs::remove_file(&tmp);
                        cancel.check()?;
                        return Err(unpack_err());
                    }
                };
                hash.update(&buf[..n]);
                out.write_all(&buf[..n])?;
            }
            out.flush()?;
        }
        if hex(&hash.finalize()) != m.sha256.to_ascii_lowercase() {
            let _ = fs::remove_file(&tmp);
            return Err(SttError::Checksum(format!("{label} ({})", m.path)));
        }
        fs::rename(&tmp, out_dir.join(m.path))?;
        found[i] = true;
        if found.iter().all(|f| *f) {
            break;
        }
    }
    let missing: Vec<&str> = members
        .iter()
        .zip(&found)
        .filter(|(_, f)| !**f)
        .map(|(m, _)| m.path)
        .collect();
    if !missing.is_empty() {
        return Err(SttError::Download(format!(
            "The {label} archive is missing {}",
            missing.join(", ")
        )));
    }
    Ok(())
}

/// Remove staging folders left by a download whose process died before it
/// could clean up (killed, power loss). A folder whose process is still
/// alive belongs to a download in progress and is left alone. The name
/// pattern is the TS package's, so the CLI and the app clean up each other's
/// leftovers.
fn remove_abandoned_stages(root: &Path) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let Some(pid) = stage_pid(&name) else {
            continue;
        };
        if pid == std::process::id() || process_alive(pid) {
            continue;
        }
        let _ = fs::remove_dir_all(entry.path());
    }
}

/// The process id in `.<model>.partial-<pid>-<hex>`.
fn stage_pid(name: &str) -> Option<u32> {
    let rest = name.strip_prefix('.')?;
    let (_, tail) = rest.rsplit_once(".partial-")?;
    let (pid, hexpart) = tail.split_once('-')?;
    if hexpart.is_empty() || !hexpart.chars().all(|c| c.is_ascii_hexdigit()) || pid.is_empty() {
        return None;
    }
    pid.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_server::{Reply, TestServer};

    fn sha(b: &[u8]) -> String {
        hex(&Sha256::digest(b))
    }

    fn leak(s: String) -> &'static str {
        Box::leak(s.into_boxed_str())
    }

    fn plain_spec(
        url: String,
        body: &[u8],
        bytes: u64,
        sha256: Option<String>,
    ) -> &'static LocalModel {
        let files: &'static [ModelFile] = Box::leak(Box::new([ModelFile {
            url: leak(url),
            sha256: leak(sha256.unwrap_or_else(|| sha(body))),
            path: "weights.bin",
            bytes,
            archive: None,
        }]));
        Box::leak(Box::new(LocalModel {
            id: "test-model",
            label: "Test model",
            license: "MIT",
            attribution: "test",
            version: "test-1",
            size_bytes: bytes,
            resume: false,
            files,
        }))
    }

    /// The same, as a model that goes on where a download stopped.
    fn resuming_spec(url: String, body: &[u8]) -> &'static LocalModel {
        let spec = plain_spec(url, body, body.len() as u64, None);
        Box::leak(Box::new(LocalModel {
            resume: true,
            ..*spec
        }))
    }

    /// Answers a `Range` request with that part.
    fn part(req: &crate::test_server::Recorded, body: &[u8]) -> Reply {
        let from = req
            .header("range")
            .and_then(|r| r.strip_prefix("bytes=")?.strip_suffix('-')?.parse().ok());
        match from {
            None => Reply::bytes(200, body.to_vec()),
            Some(from) => Reply::bytes(206, body[from..].to_vec()).with_header(
                "Content-Range",
                &format!("bytes {from}-{}/{}", body.len() - 1, body.len()),
            ),
        }
    }

    #[test]
    fn a_large_model_goes_on_where_its_download_stopped() {
        let body: Vec<u8> = (0..400_000u32).flat_map(u32::to_le_bytes).collect();
        let slow = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let server = TestServer::start({
            let (body, slow) = (body.clone(), slow.clone());
            move |req| match slow.load(std::sync::atomic::Ordering::SeqCst) {
                true => Reply::slow(200, body.clone()),
                false => part(req, &body),
            }
        });
        let spec = resuming_spec(server.url("/w"), &body);
        let root = tempfile::tempdir().unwrap();
        let cancel = CancelToken::new();
        let stopped = download_spec(
            spec,
            Some(root.path()),
            &mut |p| {
                if p > 0.1 {
                    cancel.cancel()
                }
            },
            &cancel,
        );
        assert!(matches!(stopped, Err(SttError::Cancelled)));
        let kept = partial_bytes(spec, Some(root.path()));
        assert!(kept > 0 && kept < body.len() as u64);
        assert!(!spec_status(spec, Some(root.path())).installed);

        slow.store(false, std::sync::atomic::Ordering::SeqCst);
        let mut seen = Vec::new();
        let dir = download_spec(
            spec,
            Some(root.path()),
            &mut |p| seen.push(p),
            &CancelToken::new(),
        )
        .unwrap();
        assert_eq!(fs::read(dir.join("weights.bin")).unwrap(), body);
        assert_eq!(
            server.requests().last().unwrap().header("range"),
            Some(format!("bytes={kept}-").as_str())
        );
        // From zero to what was there, and on.
        assert!(seen[1] > 0.1, "{:?}", &seen[..2]);
        assert_eq!(leftovers(root.path()), vec!["test-model".to_string()]);
        assert_eq!(partial_bytes(spec, Some(root.path())), 0);
    }

    #[test]
    fn what_was_kept_is_checked_and_thrown_away_when_it_is_wrong() {
        let body = b"model weights".repeat(1000);
        let server = TestServer::start({
            let body = body.clone();
            move |req| part(req, &body)
        });
        let spec = resuming_spec(server.url("/w"), &body);
        let root = tempfile::tempdir().unwrap();
        let stage = root.path().join(".test-model.partial");
        fs::create_dir_all(&stage).unwrap();
        fs::write(stage.join("weights.bin"), b"something else").unwrap();
        let get = || download_spec(spec, Some(root.path()), &mut |_| {}, &CancelToken::new());
        assert!(matches!(get(), Err(SttError::Checksum(_))));
        assert_eq!(partial_bytes(spec, Some(root.path())), 0);
        let dir = get().unwrap();
        assert_eq!(fs::read(dir.join("weights.bin")).unwrap(), body);

        // A server that sends the whole file again is fine too.
        fs::remove_dir_all(&dir).unwrap();
        let server = TestServer::start({
            let body = body.clone();
            move |_| Reply::bytes(200, body.clone())
        });
        let spec = resuming_spec(server.url("/w"), &body);
        fs::create_dir_all(&stage).unwrap();
        fs::write(stage.join("weights.bin"), &body[..100]).unwrap();
        let get = || download_spec(spec, Some(root.path()), &mut |_| {}, &CancelToken::new());
        assert_eq!(fs::read(get().unwrap().join("weights.bin")).unwrap(), body);
    }

    #[test]
    fn removing_a_large_model_takes_a_stopped_download_too() {
        let spec = resuming_spec("http://127.0.0.1:9/w".into(), b"abc");
        let root = tempfile::tempdir().unwrap();
        let stage = root.path().join(".test-model.partial");
        fs::create_dir_all(&stage).unwrap();
        fs::write(stage.join("weights.bin"), b"ab").unwrap();
        assert_eq!(partial_bytes(spec, Some(root.path())), 2);
        remove_spec(spec, Some(root.path())).unwrap();
        assert!(leftovers(root.path()).is_empty());
    }

    fn leftovers(root: &Path) -> Vec<String> {
        fs::read_dir(root)
            .map(|r| {
                r.flatten()
                    .map(|e| e.file_name().to_string_lossy().to_string())
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn installs_verified_files_with_a_marker_the_cli_reads() {
        let body = b"model weights".repeat(1000);
        let server = TestServer::start({
            let body = body.clone();
            move |_| Reply::bytes(200, body.clone())
        });
        let spec = plain_spec(server.url("/w"), &body, body.len() as u64, None);
        let root = tempfile::tempdir().unwrap();
        let mut seen = Vec::new();
        let dir = download_spec(
            spec,
            Some(root.path()),
            &mut |p| seen.push(p),
            &CancelToken::new(),
        )
        .unwrap();
        assert_eq!(dir, root.path().join("test-model"));
        assert_eq!(fs::read(dir.join("weights.bin")).unwrap(), body);
        let marker: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.join(MARKER)).unwrap()).unwrap();
        assert_eq!(marker["version"], "test-1");
        assert_eq!(marker["model"], "test-model");
        assert!(spec_status(spec, Some(root.path())).installed);
        assert_eq!(*seen.last().unwrap(), 1.0);
        assert_eq!(leftovers(root.path()), vec!["test-model".to_string()]);
        // Already installed: no request.
        let before = server.requests().len();
        download_spec(spec, Some(root.path()), &mut |_| {}, &CancelToken::new()).unwrap();
        assert_eq!(server.requests().len(), before);
    }

    /// An installed model as `download_model` leaves it, without downloading.
    fn install_fake(root: &Path, model: LocalModelId) -> PathBuf {
        let spec = model.spec();
        let dir = root.join(spec.id);
        for (_, path) in spec_file_paths(spec, &dir) {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, b"weights").unwrap();
        }
        let marker = serde_json::json!({ "model": spec.id, "version": spec.version });
        fs::write(dir.join(MARKER), marker.to_string()).unwrap();
        assert!(model_status(model, Some(root)).installed);
        dir
    }

    #[test]
    fn removing_a_model_deletes_its_folder() {
        let root = tempfile::tempdir().unwrap();
        let dir = install_fake(root.path(), LocalModelId::EnglishFast);
        remove_model(LocalModelId::EnglishFast, Some(root.path())).unwrap();
        assert!(!dir.exists(), "the model folder is gone");
        assert!(!model_status(LocalModelId::EnglishFast, Some(root.path())).installed);
    }

    /// Adds mirrors for one address without touching other tests' entries
    /// (the test server is plain http, which `set_download_mirrors` drops).
    fn add_mirror(origin: &str, urls: Vec<String>) {
        mirrors().lock().unwrap().insert(origin.to_string(), urls);
    }

    #[test]
    fn a_mirror_is_tried_before_the_original_address() {
        let body = b"mirrored weights".repeat(500);
        let server = TestServer::start({
            let body = body.clone();
            move |_req| Reply::bytes(200, body.clone())
        });
        let origin = server.url("/origin/w");
        add_mirror(&origin, vec![server.url("/cdn/w")]);
        let spec = plain_spec(origin, &body, body.len() as u64, None);
        let root = tempfile::tempdir().unwrap();
        let dir = download_spec(spec, Some(root.path()), &mut |_| {}, &CancelToken::new()).unwrap();
        assert_eq!(fs::read(dir.join("weights.bin")).unwrap(), body);
        let paths: Vec<String> = server.requests().iter().map(|r| r.url.clone()).collect();
        assert_eq!(paths, vec!["/cdn/w".to_string()]);
    }

    #[test]
    fn a_failing_or_wrong_mirror_falls_back_to_the_original_address() {
        let body = b"real weights".repeat(500);
        let server = TestServer::start({
            let body = body.clone();
            move |req| match req.url.as_str() {
                "/cdn-missing/w" => Reply::bytes(404, b"no".to_vec()),
                "/cdn-wrong/w" => Reply::bytes(200, vec![7u8; body.len()]),
                _ => Reply::bytes(200, body.clone()),
            }
        });
        let origin = server.url("/origin/w2");
        add_mirror(
            &origin,
            vec![server.url("/cdn-missing/w"), server.url("/cdn-wrong/w")],
        );
        let spec = plain_spec(origin, &body, body.len() as u64, None);
        let root = tempfile::tempdir().unwrap();
        let mut last = 0.0;
        let dir = download_spec(
            spec,
            Some(root.path()),
            &mut |p| last = p,
            &CancelToken::new(),
        )
        .unwrap();
        assert_eq!(fs::read(dir.join("weights.bin")).unwrap(), body);
        assert_eq!(last, 1.0);
        let paths: Vec<String> = server.requests().iter().map(|r| r.url.clone()).collect();
        assert_eq!(paths, vec!["/cdn-missing/w", "/cdn-wrong/w", "/origin/w2"]);
    }

    #[test]
    fn only_https_mirrors_are_kept() {
        let origin = "https://example.invalid/only-https/model.bin";
        let mut map = HashMap::new();
        map.insert(
            origin.to_string(),
            vec![
                "http://cdn.invalid/model.bin".to_string(),
                "https://cdn.invalid/model.bin".to_string(),
                origin.to_string(),
            ],
        );
        let kept = https_only(map);
        assert_eq!(
            kept[origin],
            vec![
                "https://cdn.invalid/model.bin".to_string(),
                origin.to_string()
            ]
        );
        add_mirror(origin, kept[origin].clone());
        // The original address is tried once, last.
        assert_eq!(
            download_candidates(origin),
            vec![
                "https://cdn.invalid/model.bin".to_string(),
                origin.to_string()
            ]
        );
        assert_eq!(
            download_candidates("https://example.invalid/other"),
            vec!["https://example.invalid/other".to_string()]
        );
    }

    #[test]
    fn a_model_is_not_removed_while_it_downloads() {
        let root = tempfile::tempdir().unwrap();
        let dir = install_fake(root.path(), LocalModelId::Multilingual);
        let downloading = ModelInUse::new(&dir, ModelUse::Download);
        let err = remove_model(LocalModelId::Multilingual, Some(root.path())).unwrap_err();
        assert!(matches!(err, SttError::ModelBusy(_)), "{err:?}");
        assert!(err.to_string().contains("Cancel the download"), "{err}");
        assert!(model_status(LocalModelId::Multilingual, Some(root.path())).installed);
        drop(downloading);
        remove_model(LocalModelId::Multilingual, Some(root.path())).unwrap();
        assert!(!dir.exists());
    }

    #[test]
    fn a_model_is_not_removed_while_a_transcription_reads_it() {
        let root = tempfile::tempdir().unwrap();
        let dir = install_fake(root.path(), LocalModelId::EnglishWords);
        let reading = ModelInUse::new(&dir, ModelUse::Read);
        let err = remove_model(LocalModelId::EnglishWords, Some(root.path())).unwrap_err();
        assert!(matches!(err, SttError::ModelBusy(_)), "{err:?}");
        assert!(model_status(LocalModelId::EnglishWords, Some(root.path())).installed);
        drop(reading);
        remove_model(LocalModelId::EnglishWords, Some(root.path())).unwrap();
        assert!(!dir.exists());
    }

    #[test]
    fn removing_a_model_that_is_not_installed_does_nothing() {
        let root = tempfile::tempdir().unwrap();
        remove_model(LocalModelId::ParakeetEn, Some(root.path())).unwrap();
        // A folder left without its marker (an interrupted removal) goes too.
        let dir = install_fake(root.path(), LocalModelId::ParakeetEn);
        fs::remove_file(dir.join(MARKER)).unwrap();
        remove_model(LocalModelId::ParakeetEn, Some(root.path())).unwrap();
        assert!(!dir.exists());
    }

    #[test]
    fn a_removed_model_downloads_again() {
        let body = b"model weights".repeat(1000);
        let server = TestServer::start({
            let body = body.clone();
            move |_| Reply::bytes(200, body.clone())
        });
        let spec = plain_spec(server.url("/w"), &body, body.len() as u64, None);
        let root = tempfile::tempdir().unwrap();
        download_spec(spec, Some(root.path()), &mut |_| {}, &CancelToken::new()).unwrap();
        assert!(spec_status(spec, Some(root.path())).installed);
        remove_spec(spec, Some(root.path())).unwrap();
        assert!(!spec_status(spec, Some(root.path())).installed);
        assert!(
            leftovers(root.path()).is_empty(),
            "{:?}",
            leftovers(root.path())
        );
        let before = server.requests().len();
        let dir = download_spec(spec, Some(root.path()), &mut |_| {}, &CancelToken::new()).unwrap();
        assert_eq!(server.requests().len(), before + 1, "downloaded again");
        assert_eq!(fs::read(dir.join("weights.bin")).unwrap(), body);
        assert!(spec_status(spec, Some(root.path())).installed);
    }

    #[test]
    fn checksum_failure_installs_nothing() {
        let body = b"tampered".to_vec();
        let server = TestServer::start(move |_| Reply::bytes(200, body.clone()));
        let spec = plain_spec(server.url("/w"), b"original", 8, Some(sha(b"original")));
        let root = tempfile::tempdir().unwrap();
        let err =
            download_spec(spec, Some(root.path()), &mut |_| {}, &CancelToken::new()).unwrap_err();
        assert!(matches!(err, SttError::Checksum(_)), "{err}");
        assert!(
            leftovers(root.path()).is_empty(),
            "{:?}",
            leftovers(root.path())
        );
        assert!(!spec_status(spec, Some(root.path())).installed);
    }

    #[test]
    fn a_server_sending_more_than_the_pinned_size_is_cut_off() {
        let big = vec![7u8; 200_000];
        // Declared length too large.
        let server = TestServer::start({
            let big = big.clone();
            move |_| Reply::bytes(200, big.clone())
        });
        let spec = plain_spec(server.url("/w"), &big, 1000, None);
        let root = tempfile::tempdir().unwrap();
        let err =
            download_spec(spec, Some(root.path()), &mut |_| {}, &CancelToken::new()).unwrap_err();
        assert!(
            matches!(
                err,
                SttError::DownloadTooLarge {
                    max_bytes: 1000,
                    ..
                }
            ),
            "{err}"
        );
        // No declared length: cut off while streaming.
        let server = TestServer::start({
            let big = big.clone();
            move |_| Reply::chunked(200, big.clone())
        });
        let spec = plain_spec(server.url("/w"), &big, 1000, None);
        let err =
            download_spec(spec, Some(root.path()), &mut |_| {}, &CancelToken::new()).unwrap_err();
        assert!(matches!(err, SttError::DownloadTooLarge { .. }), "{err}");
        assert!(leftovers(root.path()).is_empty());
    }

    #[test]
    fn http_errors_name_the_status() {
        let server = TestServer::start(|_| Reply::bytes(404, b"nope".to_vec()));
        let spec = plain_spec(server.url("/w"), b"x", 1, None);
        let root = tempfile::tempdir().unwrap();
        let err =
            download_spec(spec, Some(root.path()), &mut |_| {}, &CancelToken::new()).unwrap_err();
        assert_eq!(err.to_string(), "Could not download Test model (HTTP 404)");
    }

    #[test]
    fn cancel_mid_download_removes_the_stage() {
        let body = vec![1u8; 4_000_000];
        let server = TestServer::start({
            let body = body.clone();
            move |_| Reply::slow(200, body.clone())
        });
        let spec = plain_spec(server.url("/w"), &body, body.len() as u64, None);
        let root = tempfile::tempdir().unwrap();
        let cancel = CancelToken::new();
        let c2 = cancel.clone();
        let mut stage_seen = false;
        let root_path = root.path().to_path_buf();
        let err = download_spec(
            spec,
            Some(root.path()),
            &mut |p| {
                if p > 0.0 {
                    stage_seen |= leftovers(&root_path)
                        .iter()
                        .any(|n| n.contains(".partial-"));
                    c2.cancel();
                }
            },
            &cancel,
        )
        .unwrap_err();
        assert!(matches!(err, SttError::Cancelled), "{err}");
        assert!(stage_seen);
        assert!(
            leftovers(root.path()).is_empty(),
            "{:?}",
            leftovers(root.path())
        );
    }

    #[test]
    fn abandoned_stages_of_dead_processes_are_swept() {
        let root = tempfile::tempdir().unwrap();
        let dead = root
            .path()
            .join(".english-fast.partial-2147480000-abcd1234");
        let mine = root.path().join(format!(
            ".english-fast.partial-{}-abcd1234",
            std::process::id()
        ));
        let other = root.path().join("english-fast");
        for d in [&dead, &mine, &other] {
            fs::create_dir_all(d).unwrap();
        }
        remove_abandoned_stages(root.path());
        assert!(!dead.exists());
        assert!(mine.exists() && other.exists());
        assert_eq!(stage_pid(".multilingual.partial-12-0f"), Some(12));
        assert_eq!(stage_pid(".multilingual.partial-12-"), None);
        assert_eq!(stage_pid("english-fast"), None);
    }

    fn tar_bz2(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        for (name, data) in entries {
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o644);
            h.set_entry_type(tar::EntryType::Regular);
            h.set_cksum();
            builder.append_data(&mut h, name, *data).unwrap();
        }
        let tar = builder.into_inner().unwrap();
        let mut enc = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::fast());
        enc.write_all(&tar).unwrap();
        enc.finish().unwrap()
    }

    fn archive_spec(
        url: String,
        archive: &[u8],
        members: Vec<(&'static str, &'static str, String)>,
    ) -> &'static LocalModel {
        let members: &'static [ArchiveMember] = Box::leak(
            members
                .into_iter()
                .map(|(name, path, sha256)| ArchiveMember {
                    name,
                    path,
                    sha256: leak(sha256),
                })
                .collect::<Vec<_>>()
                .into_boxed_slice(),
        );
        let files: &'static [ModelFile] = Box::leak(Box::new([ModelFile {
            url: leak(url),
            sha256: leak(sha(archive)),
            path: "a.tar.bz2",
            bytes: archive.len() as u64,
            archive: Some(members),
        }]));
        Box::leak(Box::new(LocalModel {
            id: "archived",
            label: "Archived",
            license: "MIT",
            attribution: "test",
            version: "a-1",
            size_bytes: archive.len() as u64,
            resume: false,
            files,
        }))
    }

    #[test]
    fn archive_members_are_extracted_and_each_verified() {
        let archive = tar_bz2(&[
            ("pkg/readme.txt", b"skip me"),
            ("./pkg/model.onnx", b"onnx bytes"),
            ("pkg/tokens.txt", b"a 0\nb 1\n"),
        ]);
        let server = TestServer::start({
            let a = archive.clone();
            move |_| Reply::bytes(200, a.clone())
        });
        let spec = archive_spec(
            server.url("/a"),
            &archive,
            vec![
                ("pkg/model.onnx", "model.onnx", sha(b"onnx bytes")),
                ("pkg/tokens.txt", "tokens.txt", sha(b"a 0\nb 1\n")),
            ],
        );
        let root = tempfile::tempdir().unwrap();
        let dir = download_spec(spec, Some(root.path()), &mut |_| {}, &CancelToken::new()).unwrap();
        assert_eq!(fs::read(dir.join("model.onnx")).unwrap(), b"onnx bytes");
        assert!(!dir.join("a.tar.bz2").exists() && !dir.join("readme.txt").exists());

        // A member whose checksum does not match fails the install.
        let spec = archive_spec(
            server.url("/a"),
            &archive,
            vec![("pkg/model.onnx", "model.onnx", sha(b"other"))],
        );
        let root = tempfile::tempdir().unwrap();
        let err =
            download_spec(spec, Some(root.path()), &mut |_| {}, &CancelToken::new()).unwrap_err();
        assert!(
            matches!(err, SttError::Checksum(ref w) if w.contains("model.onnx")),
            "{err}"
        );
        assert!(leftovers(root.path()).is_empty());

        // A missing member is named.
        let spec = archive_spec(
            server.url("/a"),
            &archive,
            vec![("pkg/absent.bin", "absent.bin", sha(b""))],
        );
        let err =
            download_spec(spec, Some(root.path()), &mut |_| {}, &CancelToken::new()).unwrap_err();
        assert!(err.to_string().contains("missing absent.bin"), "{err}");
    }

    #[test]
    fn pinned_specs_match_the_ts_package() {
        let e = LocalModelId::EnglishFast.spec();
        assert_eq!(
            e.files[0].sha256,
            "17f945007b52ccd8b7200ffc7c5652e9e8e961dfdf479cefcabd06cf5703630b"
        );
        assert!(e.files[0].archive.unwrap()[0]
            .name
            .starts_with("sherpa-onnx-nemo-parakeet_tdt_ctc_110m-en-36000-int8/"));
        let m = LocalModelId::Multilingual.spec();
        assert_eq!(m.files.iter().map(|f| f.bytes).sum::<u64>(), m.size_bytes);
        assert_eq!(
            LocalModelId::parse("multilingual"),
            Some(LocalModelId::Multilingual)
        );
        assert!(default_model_dir().ends_with("clipy-local/models"));
    }

    #[test]
    fn english_words_is_the_transducer_archive_in_its_own_folder() {
        let m = LocalModelId::EnglishWords.spec();
        assert_eq!(m.id, "english-words");
        assert_eq!(
            LocalModelId::parse("english-words"),
            Some(LocalModelId::EnglishWords)
        );
        assert_eq!(m.files.len(), 1);
        assert_eq!(m.files[0].bytes, m.size_bytes);
        let names: Vec<&str> = model_file_paths(LocalModelId::EnglishWords, Path::new("/m"))
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        assert_eq!(
            names,
            [
                "encoder.int8.onnx",
                "decoder.int8.onnx",
                "joiner.int8.onnx",
                "tokens.txt"
            ]
        );
        assert_eq!(
            LocalModelId::EnglishWords.engine_available(),
            cfg!(feature = "local")
        );
    }

    #[test]
    fn parakeet_en_is_the_0_6b_transducer_archive_in_its_own_folder() {
        let m = LocalModelId::ParakeetEn.spec();
        assert_eq!(m.id, "parakeet-en");
        assert_eq!(
            LocalModelId::parse("parakeet-en"),
            Some(LocalModelId::ParakeetEn)
        );
        assert_eq!(m.files.len(), 1);
        assert_eq!(m.files[0].bytes, m.size_bytes);
        assert!(m.files[0]
            .url
            .ends_with("/sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8.tar.bz2"));
        let members = m.files[0].archive.expect("an archive");
        assert!(members.iter().all(|member| member.sha256.len() == 64
            && member
                .name
                .starts_with("sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8/")));
        let names: Vec<&str> = model_file_paths(LocalModelId::ParakeetEn, Path::new("/m"))
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        assert_eq!(
            names,
            [
                "encoder.int8.onnx",
                "decoder.int8.onnx",
                "joiner.int8.onnx",
                "tokens.txt"
            ]
        );
        assert!(LocalModelId::ParakeetEn.takes_words());
        assert_eq!(
            LocalModelId::ParakeetEn.engine_available(),
            cfg!(feature = "local")
        );
    }

    #[test]
    fn whisper_small_is_one_pinned_file_in_its_own_folder() {
        let w = LocalModelId::WhisperSmall.spec();
        assert_eq!(w.id, LocalModelId::WhisperSmall.as_str());
        assert_eq!(
            LocalModelId::parse("whisper-small"),
            Some(LocalModelId::WhisperSmall)
        );
        assert_eq!(w.files.len(), 1);
        assert_eq!(w.files[0].bytes, w.size_bytes);
        assert!(w.files[0]
            .url
            .contains("/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/"));
        assert_eq!(w.files[0].sha256.len(), 64);
        // Every id names its own folder, so no model overwrites another's files.
        let mut ids: Vec<&str> = LocalModelId::ALL.iter().map(|m| m.spec().id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), LocalModelId::ALL.len());
        assert_eq!(
            LocalModelId::WhisperSmall.takes_words(),
            crate::whisper_engine::WHISPER_DICTIONARY_PROMPT
        );
        assert!(
            !LocalModelId::WhisperSmall.takes_words(),
            "prompt off by default"
        );
        assert!(LocalModelId::EnglishWords.takes_words());
        assert!(!LocalModelId::EnglishFast.takes_words());
        assert!(!LocalModelId::Multilingual.takes_words());
        assert_eq!(
            LocalModelId::WhisperSmall.engine_available(),
            cfg!(feature = "whisper")
        );
    }

    #[test]
    fn status_requires_marker_version_and_files() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("english-fast");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("model.int8.onnx"), b"x").unwrap();
        fs::write(dir.join("tokens.txt"), b"x").unwrap();
        assert!(!model_status(LocalModelId::EnglishFast, Some(root.path())).installed);
        fs::write(
            dir.join(MARKER),
            br#"{"version":"parakeet-tdt-ctc-110m-en-int8-0"}"#,
        )
        .unwrap();
        assert!(!model_status(LocalModelId::EnglishFast, Some(root.path())).installed);
        fs::write(
            dir.join(MARKER),
            br#"{"model":"english-fast","version":"parakeet-tdt-ctc-110m-en-int8-1"}"#,
        )
        .unwrap();
        assert!(model_status(LocalModelId::EnglishFast, Some(root.path())).installed);
        fs::remove_file(dir.join("tokens.txt")).unwrap();
        assert!(!model_status(LocalModelId::EnglishFast, Some(root.path())).installed);
    }
}
