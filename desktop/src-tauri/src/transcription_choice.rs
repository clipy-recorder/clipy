//! Which downloadable transcription model is the default on this Mac (or
//! on a Windows PC), which others Settings → Transcription lists, and when
//! a finished download becomes the engine. Pure std, no Tauri, so it is tested anywhere:
//! `rustc --edition 2021 --test transcription_choice.rs`.
//!
//! The default model follows the hardware, and on Apple silicon the Mac's
//! language too: the most accurate model for that language is the default.
//!
//! - Apple silicon with the Neural Engine library (macOS 14+, a build that
//!   bundles `libClipyParakeet.dylib`): Parakeet TDT 0.6B v2, "Parakeet
//!   English (Neural Engine)", on an English Mac and on a Mac in a language
//!   Parakeet does not transcribe. On a Mac in one of the other 24 languages
//!   Parakeet v3 transcribes ([`PARAKEET_V3_LANGUAGES`]), Parakeet Ultra,
//!   where the library knows it, else v2 as before.
//! - A Mac in a language no Parakeet model transcribes (Hindi, Japanese,
//!   Chinese, Arabic and so on): Nemotron Multilingual 0.6B on the Neural
//!   Engine (`nemotron-ane-multilingual`), where the library knows it and
//!   the language is one of [`NEMOTRON_LANGUAGES`] (Hindi, Japanese,
//!   Chinese, Korean, Arabic, Hebrew, Thai, Turkish, Vietnamese, Norwegian),
//!   else Whisper small (since 2026-12-10).
//! - Anything else (Intel, macOS before 14, a build without the library):
//!   the Parakeet 110M transducer `english-words`, which listens for the
//!   dictionary words as hotwords.
//!
//! The default is the one model that downloads by itself
//! (`model_auto_download`). Settings lists it first, marked Recommended,
//! then the other models this Mac can run, each with its own Download, Use
//! and Remove (since 2026-11-30): Parakeet English and Parakeet in 25
//! languages (v2 and v3, Neural Engine only), Parakeet Ultra (Moondream's
//! post-training of v3, Neural Engine only, where the library knows it),
//! Whisper small (about 99 languages) and the Parakeet 110M word-list model
//! `english-words`. Since 2026-12-10 it also lists Nemotron Multilingual
//! (Neural Engine) and Whisper large-v3-turbo (whisper.cpp, about 99
//! languages), and marks the best of them for many languages
//! ([`multilingual_pick`], Nemotron, else turbo) "Recommended for multiple
//! languages" when it is not already the default. Apple Speech has its own row and stays in the engine
//! menu. A hidden model someone already uses (`english-fast`, Whisper base)
//! stays listed until they pick something else.
//!
//! Benchmark, 2026-11-29 (9 English recordings, hand-checked references, 92
//! dictionary words): v2 had the lowest word error rate (7.1%, 5.5% with the
//! dictionary's spelling pass). Of the two 110M English models, the
//! transducer (`english-words`) got 76% of the dictionary words right with
//! the spelling pass against 64% for `english-fast`, at the same size and
//! word error rate, so it is the default where the Neural Engine cannot run.
//!
//! Benchmark, 2026-11-30 (LibriSpeech test-clean, two 5-minute and three
//! 30 s clips, CPU int8 builds, 15 s windows started at quiet points the
//! way FluidAudio does): v2 2.3 to 3.2% word error rate, Ultra 0 to 4.2%
//! with no dropped sentences, v3 up to 12.5% (it dropped a stretch of one
//! 5-minute clip). FluidAudio's own numbers for the Core ML builds agree:
//! Ultra 2.13% against v3's 2.27% on test-clean, and 11.7% against 14.8%
//! across 24 FLEURS languages, at the same speed. So English keeps v2, and
//! Ultra replaces v2 for v3's other languages, which v2 cannot transcribe.
//!
//! Benchmark, 2026-12-10 (FLEURS, 60 Hindi and 40 English clips, plus 20
//! Hindi-then-English clips made by joining one of each; CPU int8/q5 builds
//! of the same weights, so speed is relative only). Nemotron with language
//! detection: Hindi 9.3% word error rate (6.2% characters, 99% of the
//! letters Devanagari), English 8.0%. In one stream Nemotron keeps the first
//! language it detects, so English after Hindi came out wrong (36.7% on the
//! mixed clips); restarting detection at each pause (pieces of 2 to 30 s
//! cut in quiet of at least 300 ms, `nemotronPieces` in the Swift bridge)
//! brought the mixed clips to 12.0%. On a 31-clip subset (15 Hindi, 10
//! English, 6 mixed) large-v3-turbo scored Hindi 24.2%, English 4.0%, mixed
//! 64.6%, and Whisper small 40.9%, 5.8% and 64.3%, against Nemotron's 9.5%,
//! 11.9% and 38.7% (8.0% split at pauses). Nemotron is the pick for many
//! languages: its Core ML build runs on the Neural Engine and streams, where
//! Whisper runs on the GPU over 30 s windows.
//!
//! Windows ([`recommended_windows`], [`listed_windows`]) follows the PC's
//! language, and has no Neural Engine and no whisper.cpp, so it runs the
//! sherpa-onnx models on the CPU. Since 2026-11-30 (owner) the default on an
//! English PC is Parakeet TDT 0.6B v2 (`parakeet-en`, 482 MB), the model with
//! the lowest word error rate in the benchmark below, and it downloads by
//! itself like the Mac's. A PC in another language keeps Whisper base
//! (`multilingual`, about 161 MB): v2 is English only, and switching such a
//! PC from Clipy's multilingual server transcript to an English model would
//! garble every take. Settings lists the default first, marked Recommended,
//! then the other CPU models: Parakeet English, the Parakeet 110M transducer
//! `english-words` (the light option, about five times less compute) and
//! Whisper base. Parakeet v3 and Ultra are not offered on Windows: v3's
//! sherpa-onnx int8 export dropped sentences on long audio, and Ultra exists
//! only as a Core ML build. Whisper small needs whisper.cpp, which the
//! Windows build does not carry.
//!
//! Speed on the CPU, measured 2026-11-30 on a 4-core x86 box: v2 int8 runs at
//! about 0.13 times real time on 2 threads (a 10 s dictation in about 1.3 s)
//! and 0.09 on 4; the 110M models are 25 to 50 times faster than real time on
//! one desktop core. On a slow two-core laptop v2 can make a dictation wait a
//! few seconds, which is what `english-words` in the picker is for.
//!
//! Linux runs the same sherpa-onnx CPU models as Windows and no whisper.cpp,
//! so it uses the Windows choices as they are: [`recommended_windows`] and
//! [`listed_windows`], by the user's locale (`LANG`).
//!
//! A low-end PC ([`low_end`], decided 2026-12-07, widened 2026-12-10) never
//! runs the 482 MB Parakeet English by default: under [`LOW_END_MEMORY_MB`]
//! of memory or under [`LOW_END_CPUS`] logical processors. From the numbers
//! above, v2 needs 2 threads at 0.13 times real time on a 4-core box; on a
//! 4-thread laptop those 2 threads are half the machine, and the model
//! (482 MB on disk, about 660 MB in memory once loaded) is a large share of
//! an 8 GB PC next to the browser it is dictating into. The line moved from
//! 7 GiB and 4 threads in 1.1.103, so lesser machines keep Clipy cloud,
//! after a 16 GB Windows PC held the loaded model through a
//! recording at about 1 GB of process memory.
//! Such a PC transcribes with Clipy cloud by default (`local::settings`), and
//! its offline fallback is the light `english-words` (108 MB, 25 to 50 times
//! faster than real time on one core) on an English PC. Settings still lists
//! Parakeet English for anyone who picks it.

pub const PARAKEET_ANE_EN: &str = "parakeet-ane-en";
pub const PARAKEET_ANE_MULTILINGUAL: &str = "parakeet-ane-multilingual";
pub const PARAKEET_ANE_ULTRA: &str = "parakeet-ane-ultra";
/// Nemotron Multilingual on the Neural Engine, about 40 languages.
pub const NEMOTRON_ANE: &str = "nemotron-ane-multilingual";
/// Whisper large-v3-turbo through whisper.cpp, about 99 languages.
pub const WHISPER_TURBO: &str = "whisper-turbo";
pub const ENGLISH_FAST: &str = "english-fast";
pub const ENGLISH_WORDS: &str = "english-words";
pub const MULTILINGUAL: &str = "multilingual";
pub const WHISPER_SMALL: &str = "whisper-small";
/// Parakeet TDT 0.6B v2 on the CPU (sherpa-onnx), the Windows default.
pub const PARAKEET_EN: &str = "parakeet-en";

/// What this build, on this Mac, can run.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Engines {
    /// Parakeet on the Neural Engine: Apple silicon, macOS 14+, and the
    /// library bundled with the expected contract.
    pub neural_engine: bool,
    /// Parakeet Ultra on the Neural Engine: `neural_engine`, and a library
    /// that knows the Ultra model.
    pub ultra: bool,
    /// The sherpa-onnx models (Parakeet 110M, Whisper base) on the CPU.
    pub sherpa: bool,
    /// Whisper small through whisper.cpp on Metal.
    pub whisper_small: bool,
    /// Nemotron Multilingual on the Neural Engine: `neural_engine`, and a
    /// library that knows the Nemotron model.
    pub nemotron: bool,
    /// Whisper large-v3-turbo through whisper.cpp on Metal.
    pub whisper_turbo: bool,
}

/// The languages Parakeet TDT 0.6B v3, and so Parakeet Ultra, transcribes,
/// as ISO 639-1 codes: Bulgarian, Croatian, Czech, Danish, Dutch, English,
/// Estonian, Finnish, French, German, Greek, Hungarian, Italian, Latvian,
/// Lithuanian, Maltese, Polish, Portuguese, Romanian, Slovak, Slovenian,
/// Spanish, Swedish, Russian and Ukrainian. From NVIDIA's model card
/// (https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3, checked 2026-11-29).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub const PARAKEET_V3_LANGUAGES: [&str; 25] = [
    "bg", "hr", "cs", "da", "nl", "en", "et", "fi", "fr", "de", "el", "hu", "it", "lv", "lt", "mt",
    "pl", "pt", "ro", "sk", "sl", "es", "sv", "ru", "uk",
];

/// Whether the Mac's language (`None` when unreadable) is one Parakeet v3
/// and Ultra transcribe other than English, where Ultra beats v2.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn ultra_language(language: Option<&str>) -> bool {
    primary_subtag(language)
        .is_some_and(|primary| primary != "en" && PARAKEET_V3_LANGUAGES.contains(&primary.as_str()))
}

/// The languages Nemotron Multilingual 0.6B transcribes, as ISO 639-1
/// codes: the language prompts in the model's own vocabulary (`<hi-IN>` and
/// so on, `tokens.txt` of the 2240 ms export, checked 2026-12-10), plus `no`,
/// the code a Mac may report for Norwegian instead of `nb`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub const NEMOTRON_LANGUAGES: [&str; 36] = [
    "ar", "bg", "cs", "da", "de", "el", "en", "es", "et", "fi", "fr", "he", "hi", "hr", "hu", "it",
    "ja", "ko", "lt", "lv", "nb", "nl", "nn", "no", "pl", "pt", "ro", "ru", "sk", "sl", "sv", "th",
    "tr", "uk", "vi", "zh",
];

/// Whether Nemotron Multilingual transcribes the Mac's language.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn nemotron_language(language: Option<&str>) -> bool {
    primary_subtag(language).is_some_and(|primary| NEMOTRON_LANGUAGES.contains(&primary.as_str()))
}

/// Whether the Mac's language is known and none of the Parakeet models
/// transcribe it (Hindi, Japanese, Chinese, Arabic and so on).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn beyond_parakeet(language: Option<&str>) -> bool {
    primary_subtag(language).is_some_and(|primary| {
        !primary.is_empty() && !PARAKEET_V3_LANGUAGES.contains(&primary.as_str())
    })
}

/// The default model for this Mac, the one that downloads by itself, or
/// `None` when only Apple Speech can run here. `language` is the Mac's
/// first preferred language (`None` when unreadable, read as English).
/// For a language no Parakeet model transcribes: Nemotron Multilingual
/// (Neural Engine) when it transcribes that language
/// ([`NEMOTRON_LANGUAGES`]), else Whisper small (about 99 languages);
/// otherwise Parakeet on the Neural Engine where it runs (Ultra
/// for v3's languages other than English, where the library knows it, else
/// English v2), else the Parakeet 110M transducer, else Whisper small (a
/// build with neither, which no release ships).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn recommended(engines: Engines, language: Option<&str>) -> Option<&'static str> {
    if engines.nemotron && beyond_parakeet(language) && nemotron_language(language) {
        Some(NEMOTRON_ANE)
    } else if engines.whisper_small && beyond_parakeet(language) {
        Some(WHISPER_SMALL)
    } else if engines.neural_engine {
        if engines.ultra && ultra_language(language) {
            Some(PARAKEET_ANE_ULTRA)
        } else {
            Some(PARAKEET_ANE_EN)
        }
    } else if engines.sherpa {
        Some(ENGLISH_WORDS)
    } else if engines.whisper_small {
        Some(WHISPER_SMALL)
    } else {
        None
    }
}

/// The primary subtag of a system language tag (`en` for `en-US`, `zh` for
/// `zh-Hans-CN`), lowercase, or `None` when the tag is missing or blank.
#[cfg_attr(
    not(any(target_os = "macos", target_os = "windows", target_os = "linux")),
    allow(dead_code)
)]
fn primary_subtag(language: Option<&str>) -> Option<String> {
    let language = language.map(str::trim).filter(|l| !l.is_empty())?;
    Some(
        language
            .split(['-', '_'])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase(),
    )
}

/// Whether a system language tag (`en`, `en-US`, `en_GB`) is English. An
/// unknown language counts as English, the language most takes are in.
#[cfg_attr(not(any(target_os = "windows", target_os = "linux")), allow(dead_code))]
pub fn is_english(language: Option<&str>) -> bool {
    primary_subtag(language).is_none_or(|primary| primary == "en")
}

/// Total memory under this, in MiB, makes a PC low-end. Machines sold with
/// 8 GB report 7.2 to 7.9 GiB once firmware and integrated graphics take
/// their share, and 12 GB ones about 11.6 to 11.9 GiB, so the line sits at
/// 11 GiB: 4, 6 and 8 GB PCs are low-end, 12 and 16 GB ones are not.
pub const LOW_END_MEMORY_MB: u64 = 11 * 1024;
/// Fewer logical processors than this make a PC low-end: the CPU model runs
/// on 2 threads, which is half of a 4-thread laptop (a dual-core i3 or a
/// quad-core Celeron) or all of a smaller one.
pub const LOW_END_CPUS: u32 = 6;

/// What a PC runs speech on, as far as it could be read (`None` for a value
/// that could not be).
#[cfg_attr(not(any(target_os = "windows", target_os = "linux")), allow(dead_code))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Hardware {
    /// Total physical memory the OS reports, in MiB.
    pub memory_mb: Option<u64>,
    /// Logical processors.
    pub logical_cpus: Option<u32>,
}

/// Whether a PC is too slow to run speech-to-text on its CPU without
/// slowing the user down: under [`LOW_END_MEMORY_MB`] of memory or under
/// [`LOW_END_CPUS`] logical processors. A value that could not be read says
/// nothing; a PC with neither known is not low-end, so a failed read never
/// changes what Clipy did before.
#[cfg_attr(not(any(target_os = "windows", target_os = "linux")), allow(dead_code))]
pub fn low_end(hardware: Hardware) -> bool {
    hardware.memory_mb.is_some_and(|mb| mb < LOW_END_MEMORY_MB)
        || hardware
            .logical_cpus
            .is_some_and(|cpus| cpus < LOW_END_CPUS)
}

/// The model Windows Settings recommends for the PC's locale (`None` when
/// unreadable, read as English), the one that downloads by itself there:
/// Parakeet English (0.6B v2) on an English PC, Whisper base otherwise. A
/// low-end PC ([`low_end`]) gets the light `english-words` instead of
/// Parakeet English, so the 482 MB model never downloads or runs by itself
/// there.
#[cfg_attr(not(any(target_os = "windows", target_os = "linux")), allow(dead_code))]
pub fn recommended_windows(language: Option<&str>, low_end: bool) -> &'static str {
    match (is_english(language), low_end) {
        (true, false) => PARAKEET_EN,
        (true, true) => ENGLISH_WORDS,
        (false, _) => MULTILINGUAL,
    }
}

/// The CPU models Windows Settings offers, in order, the default included
/// (`list` drops the repeat).
#[cfg_attr(not(any(target_os = "windows", target_os = "linux")), allow(dead_code))]
const WINDOWS_MODELS: [&str; 3] = [PARAKEET_EN, ENGLISH_WORDS, MULTILINGUAL];

/// The models Settings offers besides the default, in order: Parakeet
/// English, Parakeet in 25 languages and Parakeet Ultra where the Neural
/// Engine runs (Ultra only where the library knows it), Whisper small where
/// the build has it, and the Parakeet 110M word-list model where the
/// sherpa-onnx models run. The default for `language` is left out here.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn others(engines: Engines, language: Option<&str>) -> Vec<&'static str> {
    let mut out = Vec::new();
    // The pick for several languages first, so someone who speaks more than
    // one finds it at once.
    if let Some(model) = multilingual_pick(engines) {
        out.push(model);
    }
    if engines.neural_engine {
        out.push(PARAKEET_ANE_EN);
        out.push(PARAKEET_ANE_MULTILINGUAL);
        if engines.ultra {
            out.push(PARAKEET_ANE_ULTRA);
        }
    }
    if engines.whisper_turbo {
        out.push(WHISPER_TURBO);
    }
    if engines.whisper_small {
        out.push(WHISPER_SMALL);
    }
    if engines.sherpa {
        out.push(ENGLISH_WORDS);
    }
    let default_model = recommended(engines, language);
    let mut seen = Vec::new();
    out.retain(|model| {
        let keep = Some(*model) != default_model && !seen.contains(model);
        seen.push(*model);
        keep
    });
    out
}

/// The model Settings marks "Recommended for multiple languages", for
/// someone who speaks more than one language (Hindi and English, say):
/// Nemotron on the Neural Engine where it runs (about 40 languages, Hindi
/// included, detected again after each pause, fast), else Whisper
/// large-v3-turbo (about 99 languages, heavier). `None` where neither runs.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn multilingual_pick(engines: Engines) -> Option<&'static str> {
    if engines.nemotron {
        Some(NEMOTRON_ANE)
    } else if engines.whisper_turbo {
        Some(WHISPER_TURBO)
    } else {
        None
    }
}

/// The model rows Settings lists, in order: the default model, the other
/// models this Mac can run, then the model in use when it is none of those
/// (an earlier choice, now hidden), so it keeps working and can be switched
/// away from. `in_use` is the model transcripts are written with right now
/// (installed and chosen), `None` for Apple Speech. `language` is the
/// Mac's, as for [`recommended`].
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn listed(engines: Engines, language: Option<&str>, in_use: Option<&str>) -> Vec<String> {
    list(
        recommended(engines, language),
        &others(engines, language),
        in_use,
    )
}

/// Windows Settings' rows: the model recommended for the PC's language,
/// then the other CPU models (Parakeet English, the 110M word-list model,
/// Whisper base), then the model in use when it is none of those.
#[cfg_attr(not(any(target_os = "windows", target_os = "linux")), allow(dead_code))]
pub fn listed_windows(language: Option<&str>, low_end: bool, in_use: Option<&str>) -> Vec<String> {
    list(
        Some(recommended_windows(language, low_end)),
        &WINDOWS_MODELS,
        in_use,
    )
}

fn list(default_model: Option<&str>, others: &[&str], in_use: Option<&str>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |model: &str| {
        if !out.iter().any(|listed| listed == model) {
            out.push(model.to_string());
        }
    };
    if let Some(model) = default_model {
        push(model);
    }
    for model in others {
        push(model);
    }
    if let Some(model) = in_use {
        push(model);
    }
    out
}

/// What most people speak where somebody's computer is set to English, by
/// region. Only regions whose language a model here transcribes.
const REGION_LANGUAGES: [(&str, &str); 31] = [
    ("AE", "ar"), ("AT", "de"), ("BR", "pt"), ("CN", "zh"), ("CZ", "cs"), ("DE", "de"),
    ("DK", "da"), ("EG", "ar"), ("ES", "es"), ("FI", "fi"), ("FR", "fr"), ("GR", "el"),
    ("HK", "zh"), ("HU", "hu"), ("IL", "he"), ("IN", "hi"), ("IT", "it"), ("JP", "ja"),
    ("KR", "ko"), ("MX", "es"), ("NL", "nl"), ("NO", "nb"), ("PL", "pl"), ("PT", "pt"),
    ("RO", "ro"), ("SA", "ar"), ("SE", "sv"), ("TH", "th"), ("TR", "tr"), ("TW", "zh"),
    ("VN", "vi"),
];

/// A language that somebody probably speaks to Do and that `in_use` does not
/// transcribe, as a primary subtag. An English model turns Hindi into English
/// nonsense, which nobody would take for a missing model. `dictation`: the
/// Dictation language chosen in Settings (`hi+en`). `preferred`: the system's
/// languages, the first first. `region`: where it is. What the person chose
/// counts before where they are.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn missing_language(
    in_use: &str,
    dictation: &str,
    preferred: &[String],
    region: Option<&str>,
) -> Option<String> {
    let covered = |language: &str| match scope(in_use) {
        "english" => language == "en",
        "languages25" => PARAKEET_V3_LANGUAGES.contains(&language),
        _ => true,
    };
    let region = region.and_then(|region| {
        let known = |(place, _): &&(&str, &str)| place.eq_ignore_ascii_case(region);
        REGION_LANGUAGES.iter().find(known).map(|(_, language)| *language)
    });
    let chosen = dictation.split('+');
    chosen
        .chain(preferred.iter().map(String::as_str))
        .chain(region)
        .filter_map(|tag| primary_subtag(Some(tag)))
        .find(|language| NEMOTRON_LANGUAGES.contains(&language.as_str()) && !covered(language))
}

/// What a model transcribes, for its one-line description in Settings:
/// `english`, `languages25`, `languages40` or `languages99`.
pub fn scope(model: &str) -> &'static str {
    match model {
        PARAKEET_ANE_MULTILINGUAL | PARAKEET_ANE_ULTRA => "languages25",
        NEMOTRON_ANE => "languages40",
        WHISPER_SMALL | WHISPER_TURBO | MULTILINGUAL => "languages99",
        _ => "english",
    }
}

/// Whether a download that just finished makes its model the engine: when
/// the model was not installed already (a second download that adds files
/// to an installed model, such as Parakeet English's dictionary helper,
/// never switches engines) and nobody chose an engine while it downloaded
/// (choosing Apple meanwhile means Apple). That covers the default model's
/// automatic download and a model the user downloads from Settings, which
/// they asked for. Starting a download from Settings counts as a choice, so
/// an automatic download still running then never takes over.
pub fn select_after_download(was_installed: bool, engine_chosen_meanwhile: bool) -> bool {
    !was_installed && !engine_chosen_meanwhile
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An English Mac.
    const EN: Option<&str> = Some("en-US");

    #[test]
    fn a_language_that_the_model_in_use_does_not_know_is_found() {
        let langs = |tags: &[&str]| tags.iter().map(|t| t.to_string()).collect::<Vec<_>>();
        let missing = |model, dictation, preferred: &[&str], region| {
            missing_language(model, dictation, &langs(preferred), region)
        };
        let english = PARAKEET_ANE_EN;
        // An English Mac in India, and one that lists Hindi second.
        assert_eq!(missing(english, "auto", &["en-IN"], Some("IN")).as_deref(), Some("hi"));
        assert_eq!(missing(english, "auto", &["en-US", "hi-IN"], Some("US")).as_deref(), Some("hi"));
        // What was chosen comes first.
        assert_eq!(missing(english, "ja", &["en-IN"], Some("IN")).as_deref(), Some("ja"));
        assert_eq!(missing(english, "hi+en", &["en-US"], Some("US")).as_deref(), Some("hi"));
        assert_eq!(missing(english, "auto", &["en-US"], Some("US")), None);
        assert_eq!(missing(english, "auto", &["en-GB"], None), None);
        // German is known to one model and not to the other.
        assert_eq!(missing(english, "auto", &["en-US", "de-DE"], None).as_deref(), Some("de"));
        assert_eq!(missing(PARAKEET_ANE_ULTRA, "auto", &["en-US", "de-DE"], Some("DE")), None);
        for all in [NEMOTRON_ANE, WHISPER_TURBO, WHISPER_SMALL] {
            assert_eq!(missing(all, "auto", &["en-IN", "hi-IN"], Some("IN")), None, "{all}");
        }
        // No model here knows it.
        assert_eq!(missing(english, "auto", &["en-US", "ta-IN"], None), None);
        for (_, language) in REGION_LANGUAGES {
            assert!(NEMOTRON_LANGUAGES.contains(&language), "{language}");
        }
    }

    /// An Apple silicon release build on macOS 14 or later.
    const APPLE_SILICON: Engines = Engines {
        neural_engine: true,
        ultra: true,
        sherpa: true,
        whisper_small: true,
        nemotron: true,
        whisper_turbo: true,
    };
    /// An Intel Mac, macOS before 14, or a build without the library.
    const INTEL: Engines = Engines {
        neural_engine: false,
        ultra: false,
        sherpa: true,
        whisper_small: true,
        nemotron: false,
        whisper_turbo: true,
    };

    #[test]
    fn apple_silicon_defaults_to_parakeet_english_on_the_neural_engine() {
        assert_eq!(recommended(APPLE_SILICON, EN), Some(PARAKEET_ANE_EN));
    }

    #[test]
    fn ultra_is_the_default_for_v3s_other_languages() {
        for language in ["de-DE", "fr-FR", "es_ES", "pt-BR", "pl", "UK-ua"] {
            assert_eq!(
                recommended(APPLE_SILICON, Some(language)),
                Some(PARAKEET_ANE_ULTRA),
                "{language}"
            );
        }
        // English and an unknown language keep v2.
        for language in [Some("en-GB"), None, Some(" ")] {
            assert_eq!(
                recommended(APPLE_SILICON, language),
                Some(PARAKEET_ANE_EN),
                "{language:?}"
            );
        }
        // Without the Neural Engine nothing changes by language.
        assert_eq!(recommended(INTEL, Some("de-DE")), Some(ENGLISH_WORDS));
    }

    #[test]
    fn languages_parakeet_does_not_transcribe_default_to_nemotron_or_whisper_small() {
        for language in ["hi-IN", "ja-JP", "zh-Hans-CN", "ar", "ko-KR"] {
            assert_eq!(
                recommended(APPLE_SILICON, Some(language)),
                Some(NEMOTRON_ANE),
                "{language}"
            );
            // Without the Neural Engine, Whisper small as before.
            assert_eq!(
                recommended(INTEL, Some(language)),
                Some(WHISPER_SMALL),
                "{language}"
            );
        }
        // A language Whisper covers but Nemotron does not keeps Whisper small.
        for language in ["bn-IN", "ta-IN", "id-ID", "fa-IR", "ms"] {
            assert_eq!(
                recommended(APPLE_SILICON, Some(language)),
                Some(WHISPER_SMALL),
                "{language}"
            );
        }
        // A library that does not know Nemotron keeps Whisper small.
        let older_library = Engines {
            nemotron: false,
            ..APPLE_SILICON
        };
        assert_eq!(
            recommended(older_library, Some("hi-IN")),
            Some(WHISPER_SMALL)
        );
        // A build without Whisper small keeps its usual default.
        let no_whisper_small = Engines {
            whisper_small: false,
            nemotron: false,
            ..APPLE_SILICON
        };
        assert_eq!(
            recommended(no_whisper_small, Some("ja-JP")),
            Some(PARAKEET_ANE_EN)
        );
    }

    #[test]
    fn a_library_without_ultra_keeps_v2_for_every_language() {
        let older_library = Engines {
            ultra: false,
            ..APPLE_SILICON
        };
        assert_eq!(
            recommended(older_library, Some("de-DE")),
            Some(PARAKEET_ANE_EN)
        );
        assert!(!listed(older_library, Some("de-DE"), None)
            .iter()
            .any(|m| m == PARAKEET_ANE_ULTRA));
    }

    #[test]
    fn a_german_mac_lists_ultra_first_then_the_rest_once() {
        assert_eq!(
            listed(APPLE_SILICON, Some("de-DE"), None),
            [
                PARAKEET_ANE_ULTRA,
                NEMOTRON_ANE,
                PARAKEET_ANE_EN,
                PARAKEET_ANE_MULTILINGUAL,
                WHISPER_TURBO,
                WHISPER_SMALL,
                ENGLISH_WORDS
            ]
        );
    }

    #[test]
    fn without_the_neural_engine_the_default_is_the_word_list_model() {
        assert_eq!(recommended(INTEL, EN), Some(ENGLISH_WORDS));
        let no_whisper_small = Engines {
            whisper_small: false,
            ..INTEL
        };
        assert_eq!(recommended(no_whisper_small, EN), Some(ENGLISH_WORDS));
    }

    #[test]
    fn a_build_with_only_apple_speech_has_no_default() {
        assert_eq!(recommended(Engines::default(), EN), None);
        assert!(listed(Engines::default(), EN, None).is_empty());
        let whisper_only = Engines {
            whisper_small: true,
            ..Engines::default()
        };
        assert_eq!(recommended(whisper_only, EN), Some(WHISPER_SMALL));
        assert_eq!(listed(whisper_only, EN, None), [WHISPER_SMALL]);
    }

    #[test]
    fn apple_silicon_lists_the_default_then_every_other_model() {
        assert_eq!(
            listed(APPLE_SILICON, EN, None),
            [
                PARAKEET_ANE_EN,
                NEMOTRON_ANE,
                PARAKEET_ANE_MULTILINGUAL,
                PARAKEET_ANE_ULTRA,
                WHISPER_TURBO,
                WHISPER_SMALL,
                ENGLISH_WORDS
            ]
        );
    }

    #[test]
    fn nemotron_is_the_pick_for_several_languages_then_whisper_turbo() {
        assert_eq!(multilingual_pick(APPLE_SILICON), Some(NEMOTRON_ANE));
        assert_eq!(multilingual_pick(INTEL), Some(WHISPER_TURBO));
        assert_eq!(multilingual_pick(Engines::default()), None);
        // A Hindi Mac gets Nemotron as its default, listed once.
        let hindi = listed(APPLE_SILICON, Some("hi-IN"), None);
        assert_eq!(hindi[0], NEMOTRON_ANE);
        assert_eq!(hindi.iter().filter(|m| *m == NEMOTRON_ANE).count(), 1);
    }

    #[test]
    fn ultra_is_listed_only_where_the_library_knows_it() {
        let older_library = Engines {
            ultra: false,
            ..APPLE_SILICON
        };
        assert!(!listed(older_library, EN, None)
            .iter()
            .any(|m| m == PARAKEET_ANE_ULTRA));
        assert_eq!(recommended(older_library, EN), Some(PARAKEET_ANE_EN));
    }

    #[test]
    fn the_default_is_never_listed_twice() {
        for engines in [APPLE_SILICON, INTEL] {
            for language in [EN, Some("de-DE"), Some("ja-JP")] {
                let models = listed(engines, language, None);
                let default_model = recommended(engines, language).unwrap();
                assert_eq!(models[0], default_model);
                assert_eq!(models.iter().filter(|m| *m == default_model).count(), 1);
            }
        }
    }

    #[test]
    fn windows_recommends_parakeet_english_on_an_english_pc() {
        assert_eq!(recommended_windows(Some("en-US"), false), PARAKEET_EN);
        assert_eq!(recommended_windows(None, false), PARAKEET_EN);
        // v2 is English only: other languages keep Whisper base.
        assert_eq!(recommended_windows(Some("de-DE"), false), MULTILINGUAL);
        assert_eq!(recommended_windows(Some("hi-IN"), false), MULTILINGUAL);
    }

    #[test]
    fn a_low_end_pc_never_gets_parakeet_english_by_default() {
        assert_eq!(recommended_windows(Some("en-US"), true), ENGLISH_WORDS);
        assert_eq!(recommended_windows(None, true), ENGLISH_WORDS);
        assert_eq!(recommended_windows(Some("de-DE"), true), MULTILINGUAL);
        // Still offered, after the light default, for anyone who picks it.
        assert_eq!(
            listed_windows(Some("en-US"), true, None),
            [ENGLISH_WORDS, PARAKEET_EN, MULTILINGUAL]
        );
    }

    fn pc(memory_gb: f64, cpus: u32) -> Hardware {
        Hardware {
            memory_mb: Some((memory_gb * 1024.0) as u64),
            logical_cpus: Some(cpus),
        }
    }

    #[test]
    fn low_end_is_under_11_gib_or_under_6_logical_processors() {
        // A 4, 6 and 8 GB laptop (an 8 GB one reports a little under 8 GiB).
        assert!(low_end(pc(3.8, 8)));
        assert!(low_end(pc(5.9, 8)));
        assert!(low_end(pc(7.8, 8)));
        assert!(low_end(pc(7.1, 12)));
        // Two to four threads: a dual-core i3, a quad-core Celeron.
        assert!(low_end(pc(16.0, 2)));
        assert!(low_end(pc(16.0, 4)));
        assert!(low_end(pc(15.7, 5)));
        // 12 and 16 GB with 6 threads or more are not.
        assert!(!low_end(pc(11.7, 6)));
        assert!(!low_end(pc(15.7, 8)));
        assert!(!low_end(pc(31.8, 16)));
        // Exactly at the lines.
        assert!(!low_end(Hardware {
            memory_mb: Some(LOW_END_MEMORY_MB),
            logical_cpus: Some(LOW_END_CPUS),
        }));
        assert!(low_end(Hardware {
            memory_mb: Some(LOW_END_MEMORY_MB - 1),
            logical_cpus: Some(LOW_END_CPUS),
        }));
    }

    #[test]
    fn an_unread_value_says_nothing() {
        assert!(!low_end(Hardware::default()));
        assert!(low_end(Hardware {
            memory_mb: None,
            logical_cpus: Some(2),
        }));
        assert!(low_end(Hardware {
            memory_mb: Some(4 * 1024),
            logical_cpus: None,
        }));
        assert!(!low_end(Hardware {
            memory_mb: Some(32 * 1024),
            logical_cpus: None,
        }));
    }

    #[test]
    fn english_is_read_from_the_primary_subtag() {
        assert!(is_english(Some("en")));
        assert!(is_english(Some("en-US")));
        assert!(is_english(Some("en_GB")));
        assert!(is_english(Some("EN-au")));
        assert!(!is_english(Some("de-DE")));
        assert!(!is_english(Some("pt-BR")));
        assert!(!is_english(Some("zh-Hans-CN")));
        assert!(is_english(None), "unknown counts as English");
        assert!(is_english(Some("  ")), "blank counts as English");
    }

    #[test]
    fn windows_lists_its_recommendation_then_the_other_cpu_models() {
        assert_eq!(
            listed_windows(Some("en-US"), false, None),
            [PARAKEET_EN, ENGLISH_WORDS, MULTILINGUAL]
        );
        assert_eq!(
            listed_windows(Some("fr-FR"), false, None),
            [MULTILINGUAL, PARAKEET_EN, ENGLISH_WORDS]
        );
        // A model already in use is never listed twice.
        assert_eq!(
            listed_windows(Some("en-US"), false, Some(ENGLISH_WORDS)),
            [PARAKEET_EN, ENGLISH_WORDS, MULTILINGUAL]
        );
        // An earlier choice no longer offered stays listed, last.
        assert_eq!(
            listed_windows(Some("en-US"), false, Some(ENGLISH_FAST)),
            [PARAKEET_EN, ENGLISH_WORDS, MULTILINGUAL, ENGLISH_FAST]
        );
        // Never v3, Ultra or Whisper small on Windows.
        for model in listed_windows(Some("en-US"), false, None) {
            assert!(
                ![PARAKEET_ANE_MULTILINGUAL, PARAKEET_ANE_ULTRA, WHISPER_SMALL]
                    .contains(&model.as_str())
            );
        }
    }

    #[test]
    fn intel_lists_the_word_list_model_then_whisper_small() {
        assert_eq!(
            listed(INTEL, EN, None),
            [ENGLISH_WORDS, WHISPER_TURBO, WHISPER_SMALL]
        );
        assert!(!listed(INTEL, EN, None)
            .iter()
            .any(|m| m == PARAKEET_ANE_MULTILINGUAL));
    }

    #[test]
    fn english_fast_is_never_offered_but_an_earlier_choice_stays_listed() {
        for engines in [APPLE_SILICON, INTEL] {
            assert_ne!(recommended(engines, EN), Some(ENGLISH_FAST));
            assert!(!others(engines, EN).contains(&ENGLISH_FAST));
        }
        assert_eq!(
            listed(INTEL, EN, Some(ENGLISH_FAST)),
            [ENGLISH_WORDS, WHISPER_TURBO, WHISPER_SMALL, ENGLISH_FAST]
        );
        assert_eq!(
            listed(APPLE_SILICON, EN, Some(MULTILINGUAL)),
            [
                PARAKEET_ANE_EN,
                NEMOTRON_ANE,
                PARAKEET_ANE_MULTILINGUAL,
                PARAKEET_ANE_ULTRA,
                WHISPER_TURBO,
                WHISPER_SMALL,
                ENGLISH_WORDS,
                MULTILINGUAL
            ]
        );
    }

    #[test]
    fn a_model_in_use_that_is_already_listed_is_listed_once() {
        let all = [
            PARAKEET_ANE_EN,
            NEMOTRON_ANE,
            PARAKEET_ANE_MULTILINGUAL,
            PARAKEET_ANE_ULTRA,
            WHISPER_TURBO,
            WHISPER_SMALL,
            ENGLISH_WORDS,
        ];
        assert_eq!(listed(APPLE_SILICON, EN, Some(WHISPER_SMALL)), all);
        assert_eq!(listed(APPLE_SILICON, EN, Some(PARAKEET_ANE_EN)), all);
        assert_eq!(listed(APPLE_SILICON, EN, Some(PARAKEET_ANE_ULTRA)), all);
    }

    #[test]
    fn each_model_says_what_it_transcribes() {
        assert_eq!(scope(PARAKEET_ANE_EN), "english");
        assert_eq!(scope(ENGLISH_WORDS), "english");
        assert_eq!(scope(ENGLISH_FAST), "english");
        assert_eq!(scope(PARAKEET_EN), "english");
        assert_eq!(scope(PARAKEET_ANE_MULTILINGUAL), "languages25");
        assert_eq!(scope(PARAKEET_ANE_ULTRA), "languages25");
        assert_eq!(scope(WHISPER_SMALL), "languages99");
        assert_eq!(scope(WHISPER_TURBO), "languages99");
        assert_eq!(scope(NEMOTRON_ANE), "languages40");
        assert_eq!(scope(MULTILINGUAL), "languages99");
    }

    #[test]
    fn a_finished_download_becomes_the_engine() {
        assert!(select_after_download(false, false));
    }

    #[test]
    fn choosing_an_engine_during_the_download_wins() {
        assert!(!select_after_download(false, true));
    }

    #[test]
    fn adding_files_to_an_installed_model_never_switches_engines() {
        assert!(!select_after_download(true, false));
    }
}
