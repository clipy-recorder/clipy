//! Short commands in Hindi, in either script and mixed with English: "नीचे
//! स्क्रॉल करो", "YouTube kholo", "volume thoda kam karo". They become the
//! English phrase of `instant.rs` or `system.rs`, so they need no model
//! either and pass the same gate. A command matches whole or not at all: with
//! one word that is not known here the planner gets what was said, unchanged.
//!
//! Words are compared without their marks for "no vowel" and the dot below a
//! letter, which the speech models leave out or put in as they like.

use std::collections::HashMap;
use std::sync::LazyLock;

use unicode_normalization::UnicodeNormalization;

/// What a word means here, and the ways it is written.
const WORDS: &[(&str, &str)] = &[
    ("down", "नीचे neeche neechey niche neche डाउन down"),
    ("up", "ऊपर उपर upar oopar uupar अप up"),
    ("scroll", "स्क्रॉल स्क्रोल scroll"),
    (
        "do",
        "करो करें करे करिए करिये कीजिए कीजिये कर दो दें दीजिए दीजिये \
         karo karen karein kariye kijiye keejiye kar do den dein dijiye",
    ),
    (
        "go",
        "जाओ जाइए जाइये जाएं जाएँ चलो चलें jao jaao jaiye jaaiye jayen chalo chalen",
    ),
    (
        "open",
        "खोलो खोलें खोलिए खोलिये खोल ओपन kholo kholen kholein kholiye khol open",
    ),
    ("shut", "बंद बन्द क्लोज़ band close"),
    (
        "back",
        "पीछे वापस वापिस बैक peeche peechhe piche pichhe wapas waapas vapas back",
    ),
    ("forward", "आगे फॉरवर्ड aage aagey forward"),
    ("next", "अगला अगली अगले नेक्स्ट agla agli agle next"),
    (
        "previous",
        "पिछला पिछली पिछले pichla pichli pichle pichhla pichhle previous",
    ),
    ("tab", "टैब टेब tab"),
    ("new", "नया नई नयी न्यू naya nayi new"),
    ("page", "पेज पेज़ page"),
    (
        "volume",
        "आवाज़ वॉल्यूम वॉल्युम वोल्यूम साउंड awaz awaaz aawaz aawaaz avaaz volume sound",
    ),
    ("brightness", "ब्राइटनेस रोशनी roshni brightness"),
    (
        "more",
        "बढ़ाओ बढ़ाइए बढ़ाएं बढ़ाएँ बढ़ा तेज़ ज़्यादा badhao badhaao badhaiye badha tez zyada jyada",
    ),
    (
        "less",
        "घटाओ घटाइए घटाएं घटाएँ घटा कम धीमी धीमा ghatao ghataiye ghata kam dheemi dheema dhimi",
    ),
    ("mute", "म्यूट mute"),
    ("unmute", "अनम्यूट unmute"),
    ("little", "थोड़ा थोड़ी थोड़े ज़रा thoda thodi thode thora zara"),
    ("lot", "बहुत काफ़ी bahut bohot kaafi"),
    ("and", "और aur"),
    ("most", "सबसे sabse"),
    (
        "press",
        "दबाओ दबाइए दबाएं दबाएँ दबा प्रेस dabao dabaao dabaiye press",
    ),
    (
        "search",
        "सर्च खोजो खोजें खोजिए ढूंढो ढूँढो ढूंढें ढूँढें search khojo dhundo dhoondo dhundho dhoondho",
    ),
    ("refresh", "रिफ्रेश रीलोड refresh reload"),
    ("zoom", "ज़ूम zoom"),
    ("in", "इन in"),
    ("out", "आउट out"),
    ("copy", "कॉपी copy"),
    ("paste", "पेस्ट paste"),
    ("cut", "कट cut"),
    ("undo", "अनडू अंडू undo"),
    ("redo", "रीडू redo"),
    ("save", "सेव save"),
    ("select", "सिलेक्ट सेलेक्ट select"),
    ("all", "सब सभी सारा ऑल sab sabhi saara all"),
    ("percent", "प्रतिशत परसेंट percent %"),
    ("on", "पर पे में par pe mein"),
    ("of", "को का की के ko ka ki ke"),
    (
        "please",
        "कृपया प्लीज़ क्लिपी अब भाई बस सा सी please plz clipy ab bhai kripya bas sa si",
    ),
    ("this", "ये यह इस ye yeh yah is current"),
    ("full", "फुल full max"),
    ("start", "चालू चालु chalu chaaloo"),
    ("app", "ऐप एप app"),
    ("1", "पहला पहले pehla pehle pahla pahle"),
    ("2", "दूसरा दूसरे dusra dusre doosra doosre"),
    ("3", "तीसरा तीसरे teesra teesre tisra tisre"),
    ("4", "चौथा चौथे chautha chauthe"),
    ("5", "पांचवां पाँचवाँ पांचवें पाँचवें paanchva panchva paanchve"),
];

/// Of the words above, those that are English too, or part of a name. A
/// sentence with no other word of them is not Hindi.
const NOT_ONLY_HINDI: &str =
    "scroll down up do den open band close back forward next previous tab \
     new page volume sound brightness kam mute unmute press search refresh reload zoom in out \
     copy paste cut undo redo save select all percent % par pe ko ka ki ke please plz clipy ab bas sa si is \
     current full max app";

/// Names that a model writes in the script of the words around them.
const NAMES: &[(&str, &str)] = &[
    ("YouTube", "यूट्यूब यूटयूब यू-ट्यूब"),
    ("Google", "गूगल"),
    ("Chrome", "क्रोम"),
    ("Safari", "सफारी"),
    ("WhatsApp", "व्हाट्सएप व्हाट्सऐप व्हाट्सअप वाट्सएप वॉट्सऐप वॉट्सएप"),
    ("Gmail", "जीमेल"),
    ("Mail", "मेल ईमेल"),
    ("Calculator", "कैलकुलेटर कैल्कुलेटर केलकुलेटर"),
    ("Calendar", "कैलेंडर कैलंडर"),
    ("Notes", "नोट्स"),
    ("Reminders", "रिमाइंडर रिमाइंडर्स"),
    ("Maps", "मैप्स"),
    ("Settings", "सेटिंग सेटिंग्स"),
    ("Finder", "फाइंडर"),
    ("Photos", "फोटोज फोटोस"),
    ("Music", "म्यूजिक"),
    ("Terminal", "टर्मिनल"),
    ("Slack", "स्लैक"),
    ("Spotify", "स्पॉटिफाई स्पोटिफाई"),
    ("Telegram", "टेलीग्राम"),
    ("Instagram", "इंस्टाग्राम"),
    ("Facebook", "फेसबुक"),
    ("Twitter", "ट्विटर"),
    ("LinkedIn", "लिंक्डइन"),
    ("Discord", "डिस्कॉर्ड"),
    ("Notion", "नोशन"),
    ("Figma", "फिग्मा"),
    ("Netflix", "नेटफ्लिक्स"),
    ("Amazon", "अमेज़न"),
    ("GitHub", "गिटहब"),
    ("ChatGPT", "चैटजीपीटी"),
    ("Zoom", "ज़ूम zoom"),
];

const KEYS: &[(&str, &str)] = &[
    ("enter", "एंटर enter"),
    ("escape", "एस्केप escape"),
    ("space", "स्पेस space"),
    ("tab", "टैब tab"),
    ("backspace", "बैकस्पेस backspace"),
];

/// In front of "kholo" they mean something on the screen, not an app.
const NO_NAMES: &str = "mera meri mere apna apni apne ye yeh is us wo woh vo ek koi kuch jo wala \
     wali wale pehla pehli pehle dusra dusri doosra doosri teesra teesri phir fir se mat nahi na \
     link file folder window menu app";

/// "Search for it" does not say what.
const POINTS: &str = "ise isse isko ye yeh use usko इसे इसको यह ये उसे उसको";

/// Next to the verb these say not to.
const NOT: &str = "mat na nahi nahin nahee मत ना न नहीं";

/// "Again", as a whole.
const AGAIN: &str = "फिर से,फिर से करो,दोबारा,दोबारा करो,दुबारा,दुबारा करो,एक बार और,एक बार फिर,\
     phir se,phir se karo,fir se,fir se karo,dobara,dobara karo,dubara,dubara karo,ek baar aur,\
     ek baar phir";

type Known = HashMap<String, &'static str>;

fn known(list: &'static [(&'static str, &'static str)]) -> Known {
    let each = list
        .iter()
        .flat_map(|(means, ways)| ways.split_whitespace().map(|way| (word(way), *means)));
    each.collect()
}

static MEANS: LazyLock<Known> = LazyLock::new(|| known(WORDS));
static NAMED: LazyLock<Known> = LazyLock::new(|| known(NAMES));
static KEY: LazyLock<Known> = LazyLock::new(|| known(KEYS));

/// A word as it is compared.
fn word(token: &str) -> String {
    let letters = token
        .nfkc()
        .filter(|c| c.is_alphanumeric() || *c == '%')
        .flat_map(char::to_lowercase);
    letters
        .map(|c| match c {
            // The digits of Hindi.
            '\u{966}'..='\u{96f}' => char::from(b'0' + (c as u32 - 0x966) as u8),
            c => c,
        })
        .collect()
}

fn is_devanagari(word: &str) -> bool {
    word.chars().any(|c| ('\u{900}'..='\u{97f}').contains(&c))
}

fn has(list: &str, word: &str) -> bool {
    list.split_whitespace().any(|w| w == word)
}

/// The English phrase for a short command in Hindi. None: it is not one, or
/// it asks for more than is known here.
pub(crate) fn in_english(said: &str) -> Option<String> {
    const MOST: usize = 24;
    let tokens: Vec<(&str, String)> = said.split_whitespace().map(|t| (t, word(t))).collect();
    // "Volume - 50 karo": a sign by itself can mean something.
    if tokens.is_empty() || tokens.len() > MOST || tokens.iter().any(|(_, w)| w.is_empty()) {
        return None;
    }
    let all: Vec<&str> = tokens.iter().map(|(_, w)| w.as_str()).collect();
    if AGAIN.split(',').any(|way| {
        let way = way.split_whitespace().map(word);
        way.eq(all.iter().map(|w| w.to_string()))
    }) {
        return Some("again".into());
    }
    let hindi = all
        .iter()
        .any(|w| is_devanagari(w) || (MEANS.contains_key(*w) && !has(NOT_ONLY_HINDI, w)));
    if !hindi {
        return None;
    }
    // A last "na" only asks nicely.
    let tokens = match tokens.split_last() {
        Some(((_, na), rest)) if na == "na" || na == "ना" => rest,
        _ => &tokens[..],
    };
    let tokens: Vec<Token> = tokens
        .iter()
        .map(|(said, word)| Token {
            said,
            word,
            means: MEANS.get(word).copied(),
        })
        .collect();
    // Whatever is searched for keeps all its words.
    if let Some(found) = search(&tokens) {
        return Some(found);
    }
    // Elsewhere "please" and the like can stand anywhere.
    let tokens: Vec<Token> = tokens.into_iter().filter(|t| !t.is("please")).collect();
    // "Awaz kam karo aur": there is more to come.
    if tokens.last().is_some_and(|t| t.is("and")) {
        return None;
    }
    step(&tokens)
        .or_else(|| open(&tokens))
        .or_else(|| press(&tokens))
}

struct Token<'a> {
    said: &'a str,
    word: &'a str,
    means: Option<&'static str>,
}

impl Token<'_> {
    fn is(&self, means: &str) -> bool {
        self.means == Some(means)
    }
}

/// Without "karo", "kar do" and "jao" at the end.
fn without_do<'a>(tokens: &'a [Token<'a>]) -> &'a [Token<'a>] {
    let end = tokens.iter().rposition(|t| !t.is("do") && !t.is("of"));
    &tokens[..end.map_or(0, |end| end + 1)]
}

/// "YouTube par lo-fi search karo", "lo-fi YouTube par search karo", "YouTube
/// par search karo lo-fi", "YouTube kholo aur lo-fi search karo".
fn search(tokens: &[Token]) -> Option<String> {
    let start = tokens.iter().position(|t| !t.is("please"))?;
    let end = tokens.iter().rposition(|t| !t.is("please"))?;
    let tokens = without_do(&tokens[start..=end]);
    let site_of = |token: &Token| {
        let name = NAMED.get(token.word).copied().unwrap_or(token.said);
        let name = name.to_lowercase();
        ["youtube", "google"]
            .contains(&name.as_str())
            .then_some(name)
    };
    let (site, what) = match tokens {
        [site, on, what @ .., last] if on.is("on") && last.is("search") => (site, what),
        [site, on, search, karo, what @ ..]
            if on.is("on") && search.is("search") && karo.is("do") =>
        {
            (site, what)
        }
        [what @ .., site, on, last] if on.is("on") && last.is("search") => (site, what),
        [site, open, and, what @ .., last]
            if open.is("open") && and.is("and") && last.is("search") =>
        {
            (site, what)
        }
        [site, open, more, and, what @ .., last]
            if open.is("open") && more.is("do") && and.is("and") && last.is("search") =>
        {
            (site, what)
        }
        _ => return None,
    };
    let site = site_of(site)?;
    // "Google par mat search karo". A yoga mat goes to the planner too.
    let not =
        |t: Option<&Token>| t.is_some_and(|t| NOT.split_whitespace().any(|n| word(n) == t.word));
    if not(what.first()) || not(what.last()) {
        return None;
    }
    // "Lo-fi ko search karo". All other words stay: "what can I do".
    let what = match what {
        [what @ .., ko] if ko.word == "ko" || ko.word == "को" => what,
        what => what,
    };
    // "Lo-fi chalao aur ..." is more than a search, and "ise" is not said here.
    let more = what.iter().any(|t| t.is("and"));
    if more || matches!(what, [it] if POINTS.split_whitespace().any(|p| word(p) == it.word)) {
        return None;
    }
    let what: Vec<&str> = what.iter().map(|t| t.said).collect();
    (!what.is_empty()).then(|| format!("search {site} for {}", what.join(" ")))
}

/// "30", "30%", "३०,": from 0 to 100, and no sign or point in it, since "1.5"
/// and "-50" are something else than 15 and 50.
fn whole_number(token: &Token) -> Option<u32> {
    let ends: &[char] = &['%', ',', '.', '\u{964}'];
    let digits = token.said.trim_end_matches(ends);
    let same = !digits.is_empty() && digits.chars().count() == word(digits).len();
    let n = word(digits).parse().ok()?;
    (same && n <= 100).then_some(n)
}

/// Everything whose words are all known. Their order does not matter: "awaz
/// thodi kam karo", "thodi awaz kam karo".
fn step(tokens: &[Token]) -> Option<String> {
    let mut number = None;
    let mut means = Vec::new();
    for token in tokens {
        match token.means {
            Some(m) => means.push(m),
            None if number.is_none() => number = Some(whole_number(token)?),
            None => return None,
        }
    }
    let had = |what: &str| means.contains(&what);
    let (asked, little, lot, and, most) = (
        had("do") || had("go") || had("open") || had("start"),
        had("little"),
        had("lot"),
        had("and"),
        had("most"),
    );
    let around = [
        "do", "go", "page", "of", "little", "lot", "and", "most", "percent", "on",
    ];
    let mut core: Vec<&str> = means
        .iter()
        .copied()
        .filter(|m| !around.contains(m))
        .collect();
    core.sort_unstable();
    if let Some(n) = number {
        return match core.as_slice() {
            [dial @ ("volume" | "brightness")] if asked => Some(format!("set the {dial} to {n}")),
            ["tab"] if asked && (1..=8).contains(&n) => Some(format!("switch to tab {n}")),
            _ => None,
        };
    }
    if let [n @ ("1" | "2" | "3" | "4" | "5"), "tab"]
    | [n @ ("1" | "2" | "3" | "4" | "5"), "open", "tab"] = core.as_slice()
    {
        return asked.then(|| format!("switch to tab {n}"));
    }
    // "Pichle tab par jao".
    if had("percent") || (had("on") && !(had("go") && had("tab"))) {
        return None;
    }
    let how = match (little, lot, and) {
        (true, false, _) => " a bit",
        (false, true, false) => " a lot",
        (false, false, true) => " more",
        (false, false, false) => "",
        _ => return None,
    };
    let plain = how.is_empty() && !most;
    match core.as_slice() {
        [way @ ("down" | "up")] | [way @ ("down" | "up"), "scroll"] | ["scroll", way @ "up"] => {
            let end = if *way == "up" { "top" } else { "bottom" };
            match most {
                true if how.is_empty() => Some(format!("scroll to the {end}")),
                true => None,
                // "Neeche" alone can be the start of anything.
                false if asked || had("scroll") || and || little => {
                    Some(format!("scroll {way}{how}"))
                }
                false => None,
            }
        }
        ["up", dial @ "volume"] | [dial @ "brightness", "up"] if !most => {
            Some(format!("turn the {dial} up{how}"))
        }
        ["down", dial @ "volume"] | [dial @ "brightness", "down"] if !most => {
            Some(format!("turn the {dial} down{how}"))
        }
        [dial @ "brightness", way] | [way @ ("less" | "more"), dial @ "volume"]
            if !most && ["less", "more"].contains(way) =>
        {
            let way = if *way == "more" { "up" } else { "down" };
            Some(format!("turn the {dial} {way}{how}"))
        }
        _ if !plain => None,
        ["back"] if asked => Some("go back".into()),
        ["forward"] if asked => Some("go forward".into()),
        ["next", "tab"] | ["next", "open", "tab"] => Some("next tab".into()),
        ["previous", "tab"] | ["open", "previous", "tab"] => Some("previous tab".into()),
        ["new", "open", "tab"] => Some("new tab".into()),
        ["shut", "tab"] | ["shut", "tab", "this"] => Some("close the tab".into()),
        ["in", "zoom"] => Some("zoom in".into()),
        ["out", "zoom"] => Some("zoom out".into()),
        ["full", dial @ "volume"] | [dial @ "brightness", "full"] => {
            Some(format!("set the {dial} to 100"))
        }
        ["start", "volume"] => Some("unmute the volume".into()),
        ["shut", "volume"] | ["mute", "volume"] => Some("mute the volume".into()),
        ["all", "select"] => Some("select all".into()),
        [one @ ("refresh" | "mute" | "unmute" | "copy" | "paste" | "cut" | "undo" | "redo"
        | "save")]
            if asked =>
        {
            Some(one.to_string())
        }
        _ => None,
    }
}

/// "YouTube kholo", "kholo YouTube", "YouTube ko open kar do".
fn open(tokens: &[Token]) -> Option<String> {
    let tokens = without_do(tokens);
    let names = match tokens {
        [names @ .., open] if open.is("open") || open.is("start") => names,
        [open, names @ ..] if open.is("open") => names,
        _ => return None,
    };
    let names = without_do(names);
    let names = match names {
        [names @ .., app] if app.is("app") => names,
        names => names,
    };
    let mut name = Vec::new();
    for token in names {
        let latin = !is_devanagari(token.word) && token.means.is_none();
        name.push(match NAMED.get(token.word) {
            Some(name) => name,
            None if latin && !has(NO_NAMES, token.word) => token.said.trim_end_matches(','),
            None => return None,
        });
    }
    (1..=3)
        .contains(&name.len())
        .then(|| format!("open {}", name.join(" ")))
}

/// "Enter dabao".
fn press(tokens: &[Token]) -> Option<String> {
    match without_do(tokens) {
        [key, press] if press.is("press") => KEY.get(key.word).map(|key| format!("press {key}")),
        [key, of, press] if of.is("of") && press.is("press") => {
            KEY.get(key.word).map(|key| format!("press {key}"))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_commands_are_understood_in_either_script() {
        for (said, means) in [
            ("नीचे स्क्रॉल करो", "scroll down"),
            ("नीचे स्क्रोल करें।", "scroll down"),
            ("neeche scroll karo", "scroll down"),
            ("Scroll neeche karo.", "scroll down"),
            ("page ko thoda neeche karo", "scroll down a bit"),
            ("थोड़ा ऊपर जाओ", "scroll up a bit"),
            ("aur neeche", "scroll down more"),
            ("sabse upar jao", "scroll to the top"),
            ("सबसे नीचे जाओ", "scroll to the bottom"),
            ("wapas jao", "go back"),
            ("पीछे जाओ", "go back"),
            ("अगला टैब", "next tab"),
            ("pichle tab par jao", "previous tab"),
            ("naya tab kholo", "new tab"),
            ("नया टैब खोलो", "new tab"),
            ("tab band karo", "close the tab"),
            ("page refresh karo", "refresh"),
            ("ज़ूम इन करो", "zoom in"),
            ("awaz kam karo", "turn the volume down"),
            ("आवाज़ थोड़ी बढ़ाओ", "turn the volume up a bit"),
            ("आवाज थोडी बढाओ", "turn the volume up a bit"),
            ("volume 30 kar do", "set the volume to 30"),
            ("volume ko 30% par kar do", "set the volume to 30"),
            ("वॉल्यूम ५० करो", "set the volume to 50"),
            ("brightness badhao", "turn the brightness up"),
            ("roshni kam karo", "turn the brightness down"),
            ("आवाज़ बंद करो", "mute the volume"),
            ("scroll down karo", "scroll down"),
            ("volume thoda up karo", "turn the volume up a bit"),
            ("वॉल्यूम डाउन कर दो", "turn the volume down"),
            (
                "Google par what can I do search karo",
                "search google for what can I do",
            ),
            (
                "Google par ab kya kare search karo",
                "search google for ab kya kare",
            ),
            ("Google par lo-fi ko search karo", "search google for lo-fi"),
            ("tab 3 par jao", "switch to tab 3"),
            ("teesra tab kholo", "switch to tab 3"),
            ("thoda sa neeche karo", "scroll down a bit"),
            ("बस थोड़ा नीचे", "scroll down a bit"),
            ("ye tab band kar do", "close the tab"),
            ("volume full karo", "set the volume to 100"),
            ("awaz chalu karo", "unmute the volume"),
            ("YouTube chalu karo", "open YouTube"),
            ("नोट्स ऐप खोलो", "open Notes"),
            ("WhatsApp kholo na", "open WhatsApp"),
            (
                "arijit singh YouTube par search karo",
                "search youtube for arijit singh",
            ),
            (
                "Google par search karo Delhi weather",
                "search google for Delhi weather",
            ),
            (
                "YouTube par ab tak chhappan search karo",
                "search youtube for ab tak chhappan",
            ),
            ("copy karo", "copy"),
            ("sab select karo", "select all"),
            ("YouTube kholo", "open YouTube"),
            ("Clipy, YouTube kholo please", "open YouTube"),
            ("यूट्यूब खोलो", "open YouTube"),
            ("गूगल क्रोम खोल दो", "open Google Chrome"),
            ("कैलकुलेटर खोलिए", "open Calculator"),
            ("VS Code open karo", "open VS Code"),
            ("Zoom kholo", "open Zoom"),
            ("enter dabao", "press enter"),
            (
                "YouTube par lo-fi music search karo",
                "search youtube for lo-fi music",
            ),
            (
                "गूगल पर दिल्ली का मौसम सर्च करो",
                "search google for दिल्ली का मौसम",
            ),
            (
                "YouTube kholo aur lo-fi search karo",
                "search youtube for lo-fi",
            ),
            ("phir se", "again"),
            ("एक बार और", "again"),
        ] {
            assert_eq!(in_english(said).unwrap_or_default(), means, "{said}");
        }
    }

    #[test]
    fn anything_else_is_for_the_planner() {
        for said in [
            "scroll down",
            "open a new tab",
            "close the tab",
            "do it",
            "open the band page",
            "search YouTube for kholo",
            "scroll mat karo",
            "स्क्रॉल मत करो",
            "neeche",
            "meri file kholo",
            "pehla link kholo",
            "YouTube par gaana chalao",
            "YouTube kholo aur gaana chalao",
            "YouTube par gaana chalao aur lyrics search karo",
            "Google par ise search karo",
            "Google par search karo",
            "Google par mat search karo",
            "गूगल पर मत खोजो",
            "Google par lo-fi mat search karo",
            "mat Google par search karo",
            "YouTube par lo-fi search mat karo",
            "YouTube mat kholo",
            "यूट्यूब मत खोलो",
            "naya tab mat kholo",
            "Mail kholo aur YouTube par lo-fi search karo",
            "na karo",
            "awaz kam karo aur",
            "neeche aur",
            "is app band karo",
            "teesra link kholo",
            "Rahul ko message karo",
            "राहुल को मैसेज करो",
            "awaz kam mat karo",
            "volume 300 karo",
            "volume 1.5 karo",
            "volume -50 karo",
            "volume - 50 karo",
            "volume +5 karo",
            "वॉल्यूम १.५ करो",
            "volume 30-40 karo",
            "tab -3 par jao",
            "दरवाज़ा खोलो",
            "sab band karo",
            "delete karo",
        ] {
            assert_eq!(in_english(said), None, "{said}");
        }
    }
}
