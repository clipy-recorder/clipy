//! Normalizes a provider's own language value into one form: the lowercase
//! ISO 639-1 code (`"en"`), or for a language that has none, its ISO 639-3
//! code (`"yue"`, `"haw"`). Mirrors `packages/transcribe/src/providers/
//! common.ts`'s `languageCode`, including its tables, so a provider reports
//! the same language whichever edition asks it.
//!
//! Accepts what the engines send: Whisper's own names (`"english"`, from
//! OpenAI and Groq's `verbose_json`), ISO 639-3 (`"eng"`), regional tags
//! (`"en_us"`, `"en-US"`) and two-letter codes in any case. Anything else,
//! and blank or undetermined values, is `None`.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

/// Every ISO 639-1 code, so a two-letter value can be told from noise.
const ISO_639_1: &[&str] = &[
    "aa", "ab", "ae", "af", "ak", "am", "an", "ar", "as", "av", "ay", "az", "ba", "be", "bg", "bh",
    "bi", "bm", "bn", "bo", "br", "bs", "ca", "ce", "ch", "co", "cr", "cs", "cu", "cv", "cy", "da",
    "de", "dv", "dz", "ee", "el", "en", "eo", "es", "et", "eu", "fa", "ff", "fi", "fj", "fo", "fr",
    "fy", "ga", "gd", "gl", "gn", "gu", "gv", "ha", "he", "hi", "ho", "hr", "ht", "hu", "hy", "hz",
    "ia", "id", "ie", "ig", "ii", "ik", "io", "is", "it", "iu", "ja", "jv", "ka", "kg", "ki", "kj",
    "kk", "kl", "km", "kn", "ko", "kr", "ks", "ku", "kv", "kw", "ky", "la", "lb", "lg", "li", "ln",
    "lo", "lt", "lu", "lv", "mg", "mh", "mi", "mk", "ml", "mn", "mr", "ms", "mt", "my", "na", "nb",
    "nd", "ne", "ng", "nl", "nn", "no", "nr", "nv", "ny", "oc", "oj", "om", "or", "os", "pa", "pi",
    "pl", "ps", "pt", "qu", "rm", "rn", "ro", "ru", "rw", "sa", "sc", "sd", "se", "sg", "si", "sk",
    "sl", "sm", "sn", "so", "sq", "sr", "ss", "st", "su", "sv", "sw", "ta", "te", "tg", "th", "ti",
    "tk", "tl", "tn", "to", "tr", "ts", "tt", "tw", "ty", "ug", "uk", "ur", "uz", "ve", "vi", "vo",
    "wa", "wo", "xh", "yi", "yo", "za", "zh", "zu",
];

/// Withdrawn or non-standard two-letter codes still in use: `jw` is
/// Whisper's and AssemblyAI's code for Javanese.
const OLD_TWO_LETTER: &[(&str, &str)] = &[
    ("iw", "he"),
    ("in", "id"),
    ("ji", "yi"),
    ("jw", "jv"),
    ("mo", "ro"),
];

/// Three-letter codes (ISO 639-3 and 639-2/B, plus the individual languages
/// providers report for a macrolanguage, such as `cmn` for Mandarin) that
/// have a two-letter form. ElevenLabs documents its `language_code` as ISO
/// 639-3 (`eng`); Rev.ai reports Mandarin as `cmn`.
const THREE_TO_TWO: &[(&str, &str)] = &[
    ("afr", "af"),
    ("amh", "am"),
    ("ara", "ar"),
    ("arb", "ar"),
    ("asm", "as"),
    ("aze", "az"),
    ("azj", "az"),
    ("bak", "ba"),
    ("bel", "be"),
    ("ben", "bn"),
    ("bod", "bo"),
    ("tib", "bo"),
    ("bos", "bs"),
    ("bre", "br"),
    ("bul", "bg"),
    ("cat", "ca"),
    ("ces", "cs"),
    ("cze", "cs"),
    ("cmn", "zh"),
    ("cym", "cy"),
    ("wel", "cy"),
    ("dan", "da"),
    ("deu", "de"),
    ("ger", "de"),
    ("ell", "el"),
    ("gre", "el"),
    ("eng", "en"),
    ("est", "et"),
    ("ekk", "et"),
    ("eus", "eu"),
    ("baq", "eu"),
    ("fao", "fo"),
    ("fas", "fa"),
    ("per", "fa"),
    ("pes", "fa"),
    ("fin", "fi"),
    ("fra", "fr"),
    ("fre", "fr"),
    ("ful", "ff"),
    ("gle", "ga"),
    ("glg", "gl"),
    ("guj", "gu"),
    ("hat", "ht"),
    ("hau", "ha"),
    ("heb", "he"),
    ("hin", "hi"),
    ("hrv", "hr"),
    ("hun", "hu"),
    ("hye", "hy"),
    ("arm", "hy"),
    ("ibo", "ig"),
    ("ind", "id"),
    ("isl", "is"),
    ("ice", "is"),
    ("ita", "it"),
    ("jav", "jv"),
    ("jpn", "ja"),
    ("kan", "kn"),
    ("kat", "ka"),
    ("geo", "ka"),
    ("kaz", "kk"),
    ("khm", "km"),
    ("kir", "ky"),
    ("kor", "ko"),
    ("kur", "ku"),
    ("lao", "lo"),
    ("lat", "la"),
    ("lav", "lv"),
    ("lvs", "lv"),
    ("lin", "ln"),
    ("lit", "lt"),
    ("ltz", "lb"),
    ("lug", "lg"),
    ("mal", "ml"),
    ("mar", "mr"),
    ("mkd", "mk"),
    ("mac", "mk"),
    ("mlg", "mg"),
    ("mlt", "mt"),
    ("mon", "mn"),
    ("khk", "mn"),
    ("mri", "mi"),
    ("mao", "mi"),
    ("msa", "ms"),
    ("may", "ms"),
    ("zsm", "ms"),
    ("mya", "my"),
    ("bur", "my"),
    ("nep", "ne"),
    ("npi", "ne"),
    ("nld", "nl"),
    ("dut", "nl"),
    ("nno", "nn"),
    ("nob", "nb"),
    ("nor", "no"),
    ("nya", "ny"),
    ("oci", "oc"),
    ("ori", "or"),
    ("ory", "or"),
    ("pan", "pa"),
    ("pol", "pl"),
    ("por", "pt"),
    ("pus", "ps"),
    ("pbt", "ps"),
    ("ron", "ro"),
    ("rum", "ro"),
    ("rus", "ru"),
    ("san", "sa"),
    ("sin", "si"),
    ("slk", "sk"),
    ("slo", "sk"),
    ("slv", "sl"),
    ("sna", "sn"),
    ("snd", "sd"),
    ("som", "so"),
    ("spa", "es"),
    ("sqi", "sq"),
    ("alb", "sq"),
    ("srp", "sr"),
    ("sun", "su"),
    ("swa", "sw"),
    ("swh", "sw"),
    ("swe", "sv"),
    ("tam", "ta"),
    ("tat", "tt"),
    ("tel", "te"),
    ("tgk", "tg"),
    ("tgl", "tl"),
    ("tha", "th"),
    ("tuk", "tk"),
    ("tur", "tr"),
    ("ukr", "uk"),
    ("urd", "ur"),
    ("uzb", "uz"),
    ("uzn", "uz"),
    ("vie", "vi"),
    ("wol", "wo"),
    ("xho", "xh"),
    ("yid", "yi"),
    ("yor", "yo"),
    ("zho", "zh"),
    ("chi", "zh"),
    ("zul", "zu"),
];

/// Three-letter values that name no language: undetermined, multiple, no
/// linguistic content.
const NOT_A_LANGUAGE: &[&str] = &["und", "mul", "zxx", "mis"];

/// English language names, as OpenAI and Groq `verbose_json` report them
/// (Whisper's names, `"english"`), with Whisper's aliases. Names of
/// languages with no two-letter code map to their three-letter code.
const NAME_TO_CODE: &[(&str, &str)] = &[
    ("afrikaans", "af"),
    ("albanian", "sq"),
    ("amharic", "am"),
    ("arabic", "ar"),
    ("armenian", "hy"),
    ("assamese", "as"),
    ("azerbaijani", "az"),
    ("bashkir", "ba"),
    ("basque", "eu"),
    ("belarusian", "be"),
    ("bengali", "bn"),
    ("bosnian", "bs"),
    ("breton", "br"),
    ("bulgarian", "bg"),
    ("burmese", "my"),
    ("myanmar", "my"),
    ("cantonese", "yue"),
    ("castilian", "es"),
    ("catalan", "ca"),
    ("chinese", "zh"),
    ("mandarin", "zh"),
    ("croatian", "hr"),
    ("czech", "cs"),
    ("danish", "da"),
    ("dutch", "nl"),
    ("flemish", "nl"),
    ("english", "en"),
    ("estonian", "et"),
    ("faroese", "fo"),
    ("finnish", "fi"),
    ("french", "fr"),
    ("galician", "gl"),
    ("georgian", "ka"),
    ("german", "de"),
    ("greek", "el"),
    ("gujarati", "gu"),
    ("haitian creole", "ht"),
    ("haitian", "ht"),
    ("hausa", "ha"),
    ("hawaiian", "haw"),
    ("hebrew", "he"),
    ("hindi", "hi"),
    ("hungarian", "hu"),
    ("icelandic", "is"),
    ("indonesian", "id"),
    ("irish", "ga"),
    ("italian", "it"),
    ("japanese", "ja"),
    ("javanese", "jv"),
    ("kannada", "kn"),
    ("kazakh", "kk"),
    ("khmer", "km"),
    ("korean", "ko"),
    ("lao", "lo"),
    ("latin", "la"),
    ("latvian", "lv"),
    ("lingala", "ln"),
    ("lithuanian", "lt"),
    ("luxembourgish", "lb"),
    ("letzeburgesch", "lb"),
    ("macedonian", "mk"),
    ("malagasy", "mg"),
    ("malay", "ms"),
    ("malayalam", "ml"),
    ("maltese", "mt"),
    ("maori", "mi"),
    ("marathi", "mr"),
    ("moldavian", "ro"),
    ("moldovan", "ro"),
    ("mongolian", "mn"),
    ("nepali", "ne"),
    ("norwegian", "no"),
    ("nynorsk", "nn"),
    ("occitan", "oc"),
    ("pashto", "ps"),
    ("pushto", "ps"),
    ("persian", "fa"),
    ("polish", "pl"),
    ("portuguese", "pt"),
    ("punjabi", "pa"),
    ("panjabi", "pa"),
    ("romanian", "ro"),
    ("russian", "ru"),
    ("sanskrit", "sa"),
    ("serbian", "sr"),
    ("shona", "sn"),
    ("sindhi", "sd"),
    ("sinhala", "si"),
    ("sinhalese", "si"),
    ("slovak", "sk"),
    ("slovenian", "sl"),
    ("somali", "so"),
    ("spanish", "es"),
    ("sundanese", "su"),
    ("swahili", "sw"),
    ("swedish", "sv"),
    ("tagalog", "tl"),
    ("tajik", "tg"),
    ("tamil", "ta"),
    ("tatar", "tt"),
    ("telugu", "te"),
    ("thai", "th"),
    ("tibetan", "bo"),
    ("turkish", "tr"),
    ("turkmen", "tk"),
    ("ukrainian", "uk"),
    ("urdu", "ur"),
    ("uzbek", "uz"),
    ("valencian", "ca"),
    ("vietnamese", "vi"),
    ("welsh", "cy"),
    ("yiddish", "yi"),
    ("yoruba", "yo"),
];

fn iso_639_1() -> &'static HashSet<&'static str> {
    static SET: OnceLock<HashSet<&'static str>> = OnceLock::new();
    SET.get_or_init(|| ISO_639_1.iter().copied().collect())
}

fn old_two_letter() -> &'static HashMap<&'static str, &'static str> {
    static MAP: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    MAP.get_or_init(|| OLD_TWO_LETTER.iter().copied().collect())
}

fn three_to_two() -> &'static HashMap<&'static str, &'static str> {
    static MAP: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    MAP.get_or_init(|| THREE_TO_TWO.iter().copied().collect())
}

fn not_a_language() -> &'static HashSet<&'static str> {
    static SET: OnceLock<HashSet<&'static str>> = OnceLock::new();
    SET.get_or_init(|| NOT_A_LANGUAGE.iter().copied().collect())
}

fn name_to_code() -> &'static HashMap<&'static str, &'static str> {
    static MAP: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    MAP.get_or_init(|| NAME_TO_CODE.iter().copied().collect())
}

/// One form for the language a provider reports, or `None` for a blank,
/// undetermined, or unrecognized value.
pub fn language_code(raw: Option<&str>) -> Option<String> {
    let value = raw?.trim().to_lowercase();
    if value.is_empty() {
        return None;
    }
    if let Some(named) = name_to_code().get(value.as_str()) {
        return Some((*named).to_string());
    }
    // The language subtag of a regional or script tag: en_us, en-US, zh-Hant-TW.
    let base = value.split(['-', '_']).next().unwrap_or("");
    if base.len() == 2 && base.bytes().all(|b| b.is_ascii_lowercase()) {
        if let Some(mapped) = old_two_letter().get(base) {
            return Some(mapped.to_string());
        }
        return iso_639_1().contains(base).then(|| base.to_string());
    }
    if base.len() == 3 && base.bytes().all(|b| b.is_ascii_lowercase()) {
        if let Some(two) = three_to_two().get(base) {
            return Some(two.to_string());
        }
        if not_a_language().contains(base) {
            return None;
        }
        return Some(base.to_string());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::language_code;

    #[test]
    fn maps_whisper_s_full_language_names() {
        assert_eq!(language_code(Some("english")).as_deref(), Some("en"));
        assert_eq!(language_code(Some("Spanish")).as_deref(), Some("es"));
        assert_eq!(language_code(Some("Mandarin")).as_deref(), Some("zh"));
        // A name whose code has no two-letter form keeps the three-letter one.
        assert_eq!(language_code(Some("Cantonese")).as_deref(), Some("yue"));
        assert_eq!(language_code(Some("Hawaiian")).as_deref(), Some("haw"));
    }

    #[test]
    fn accepts_two_letter_codes_in_any_case_and_with_a_region_or_script() {
        assert_eq!(language_code(Some("EN")).as_deref(), Some("en"));
        assert_eq!(language_code(Some("en-US")).as_deref(), Some("en"));
        assert_eq!(language_code(Some("en_US")).as_deref(), Some("en"));
        assert_eq!(language_code(Some("zh-Hant-TW")).as_deref(), Some("zh"));
    }

    #[test]
    fn maps_three_letter_iso_639_3_codes_and_old_two_letter_codes() {
        assert_eq!(language_code(Some("eng")).as_deref(), Some("en"));
        assert_eq!(language_code(Some("cmn")).as_deref(), Some("zh"));
        // jw: Whisper's and AssemblyAI's old code for Javanese.
        assert_eq!(language_code(Some("jw")).as_deref(), Some("jv"));
        // A macrolanguage with no two-letter form keeps its own code.
        assert_eq!(language_code(Some("yue")).as_deref(), Some("yue"));
    }

    #[test]
    fn rejects_blank_and_undetermined_values() {
        assert_eq!(language_code(None), None);
        assert_eq!(language_code(Some("")), None);
        assert_eq!(language_code(Some("   ")), None);
        assert_eq!(language_code(Some("und")), None);
        assert_eq!(language_code(Some("not a language code")), None);
    }
}
