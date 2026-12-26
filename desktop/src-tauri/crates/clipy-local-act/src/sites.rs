//! Web sites people ask for by name, and how to search them. An app with the
//! same name comes first (`desk::pick_app`).

use std::sync::LazyLock;

use regex::Regex;

/// Names as [`plain`] writes them, the site, and its search address, which
/// the words go to the end of.
const SITES: &[(&[&str], &str, Option<&str>)] = &[
    (
        &["twitter", "x", "xcom"],
        "https://x.com/",
        Some("https://x.com/search?q="),
    ),
    (
        &["youtube"],
        "https://www.youtube.com/",
        Some("https://www.youtube.com/results?search_query="),
    ),
    (
        &["google"],
        "https://www.google.com/",
        Some("https://www.google.com/search?q="),
    ),
    (
        &["gmail", "googlemail"],
        "https://mail.google.com/",
        Some("https://mail.google.com/mail/#search/"),
    ),
    (
        &["googlemaps"],
        "https://www.google.com/maps",
        Some("https://www.google.com/maps/search/"),
    ),
    (
        &["googledrive"],
        "https://drive.google.com/",
        Some("https://drive.google.com/drive/search?q="),
    ),
    (&["googledocs"], "https://docs.google.com/document/", None),
    (
        &["googlesheets"],
        "https://docs.google.com/spreadsheets/",
        None,
    ),
    (
        &["googleslides"],
        "https://docs.google.com/presentation/",
        None,
    ),
    (&["googlecalendar"], "https://calendar.google.com/", None),
    (&["googlemeet"], "https://meet.google.com/", None),
    (&["googletranslate"], "https://translate.google.com/", None),
    (&["googlephotos"], "https://photos.google.com/", None),
    (&["gemini"], "https://gemini.google.com/", None),
    (
        &["linkedin"],
        "https://www.linkedin.com/",
        Some("https://www.linkedin.com/search/results/all/?keywords="),
    ),
    (
        &["facebook"],
        "https://www.facebook.com/",
        Some("https://www.facebook.com/search/top?q="),
    ),
    (&["instagram"], "https://www.instagram.com/", None),
    (&["threads"], "https://www.threads.com/", None),
    (
        &["tiktok"],
        "https://www.tiktok.com/",
        Some("https://www.tiktok.com/search?q="),
    ),
    (
        &["reddit"],
        "https://www.reddit.com/",
        Some("https://www.reddit.com/search/?q="),
    ),
    (
        &["pinterest"],
        "https://www.pinterest.com/",
        Some("https://www.pinterest.com/search/pins/?q="),
    ),
    (
        &["quora"],
        "https://www.quora.com/",
        Some("https://www.quora.com/search?q="),
    ),
    (
        &["medium"],
        "https://medium.com/",
        Some("https://medium.com/search?q="),
    ),
    (
        &["wikipedia"],
        "https://www.wikipedia.org/",
        Some("https://en.wikipedia.org/w/index.php?search="),
    ),
    (
        &["github"],
        "https://github.com/",
        Some("https://github.com/search?q="),
    ),
    (&["gitlab"], "https://gitlab.com/", None),
    (
        &["stackoverflow"],
        "https://stackoverflow.com/",
        Some("https://stackoverflow.com/search?q="),
    ),
    (
        &["hackernews"],
        "https://news.ycombinator.com/",
        Some("https://hn.algolia.com/?q="),
    ),
    (
        &["producthunt"],
        "https://www.producthunt.com/",
        Some("https://www.producthunt.com/search?q="),
    ),
    (&["chatgpt"], "https://chatgpt.com/", None),
    (&["claude"], "https://claude.ai/", None),
    (
        &["perplexity"],
        "https://www.perplexity.ai/",
        Some("https://www.perplexity.ai/search?q="),
    ),
    (
        &["huggingface"],
        "https://huggingface.co/",
        Some("https://huggingface.co/search/full-text?q="),
    ),
    (&["clipy"], "https://clipy.online/", None),
    (&["notion"], "https://www.notion.so/", None),
    (&["figma"], "https://www.figma.com/", None),
    (&["canva"], "https://www.canva.com/", None),
    (&["linear"], "https://linear.app/", None),
    (&["trello"], "https://trello.com/", None),
    (&["asana"], "https://app.asana.com/", None),
    (&["slack"], "https://app.slack.com/client", None),
    (&["discord"], "https://discord.com/app", None),
    (
        &["whatsapp", "whatsappweb"],
        "https://web.whatsapp.com/",
        None,
    ),
    (
        &["telegram", "telegramweb"],
        "https://web.telegram.org/",
        None,
    ),
    (&["outlook"], "https://outlook.live.com/mail/", None),
    (
        &["spotify"],
        "https://open.spotify.com/",
        Some("https://open.spotify.com/search/"),
    ),
    (
        &["netflix"],
        "https://www.netflix.com/",
        Some("https://www.netflix.com/search?q="),
    ),
    (
        &["twitch"],
        "https://www.twitch.tv/",
        Some("https://www.twitch.tv/search?term="),
    ),
    (
        &["amazon"],
        "https://www.amazon.com/",
        Some("https://www.amazon.com/s?k="),
    ),
    (
        &["ebay"],
        "https://www.ebay.com/",
        Some("https://www.ebay.com/sch/i.html?_nkw="),
    ),
    (&["airbnb"], "https://www.airbnb.com/", None),
    (&["vercel"], "https://vercel.com/dashboard", None),
    (&["cloudflare"], "https://dash.cloudflare.com/", None),
    (&["stripe"], "https://dashboard.stripe.com/", None),
    (
        &["bing"],
        "https://www.bing.com/",
        Some("https://www.bing.com/search?q="),
    ),
    (
        &["duckduckgo"],
        "https://duckduckgo.com/",
        Some("https://duckduckgo.com/?q="),
    ),
];

/// Only letters and digits, so that "chat GPT" is "ChatGPT".
pub(crate) fn plain(name: &str) -> String {
    let lower = name.to_lowercase();
    lower.chars().filter(|c| c.is_alphanumeric()).collect()
}

fn find(
    name: &str,
) -> Option<&'static (&'static [&'static str], &'static str, Option<&'static str>)> {
    let name = plain(name);
    SITES
        .iter()
        .find(|(names, ..)| names.contains(&name.as_str()))
}

/// The address of a site named the way people say it.
pub(crate) fn site(name: &str) -> Option<&'static str> {
    find(name).map(|(_, url, _)| *url)
}

/// Is this the front page of a site named here, or its own search? Nothing
/// that is put in such an address gets to anyone else.
pub(crate) fn is_front_or_search(url: &str) -> bool {
    // As the browser reads it: "maps/search/../../url" is another page.
    let Ok(url) = reqwest::Url::parse(url) else {
        return false;
    };
    let text = |said: &str| {
        // Some searches lead on: "!g" to another site, a leading backslash to
        // the first result.
        let said = said.trim_start();
        !said.is_empty() && !said.contains('!') && !said.starts_with(['\\', '%'])
    };
    let is_search = |search: &str| {
        let Ok(like) = reqwest::Url::parse(search) else {
            return false;
        };
        let host = |u: &reqwest::Url| {
            let host = u.host_str().unwrap_or("");
            host.trim_start_matches("www.").to_string()
        };
        let same = host(&like) == host(&url)
            && url.scheme() == "https"
            && url.port().is_none()
            && url.username().is_empty();
        if !same {
            return false;
        }
        if let Some((key, _)) = like.query_pairs().next() {
            // Which kind of results: pictures, news.
            let kind = |k: &str, v: &str| matches!(k, "tbm" | "udm") && v.len() <= 4;
            let said: Vec<_> = url.query_pairs().filter(|(k, v)| !kind(k, v)).collect();
            return like.path() == url.path()
                && url.fragment().is_none()
                && matches!(said.as_slice(), [(k, words)] if *k == key && text(words));
        }
        if let Some(start) = like.fragment() {
            let words = url.fragment().and_then(|f| f.strip_prefix(start));
            return like.path() == url.path() && url.query().is_none() && words.is_some_and(text);
        }
        let words = url.path().strip_prefix(like.path());
        url.query().is_none()
            && url.fragment().is_none()
            && words.is_some_and(|w| text(w) && !w.contains('/'))
    };
    SITES.iter().any(|(names, front, search)| {
        reqwest::Url::parse(front).is_ok_and(|front| front == url)
            // What Perplexity is told, it can act on.
            || (!names.contains(&"perplexity") && search.is_some_and(is_search))
    })
}

static SEARCH: LazyLock<[Regex; 5]> = LazyLock::new(|| {
    [
        r"(?i)^(?:open|go to|launch)(?: up)? (?P<site>[\w. ]+?),? (?:and |then |and then )(?:search|look)(?: up)?(?: for)? (?P<words>.+)$",
        r"(?i)^(?:search|look)(?: up| for)? (?P<words>.+) on (?P<site>[\w. ]+)$",
        r"(?i)^(?:search|look)(?: on)? (?P<site>[\w. ]+?) for (?P<words>.+)$",
        r"(?i)^(?P<site>google) (?P<words>.+)$",
        r"(?i)^(?:search|look)(?: up| for)? (?P<words>.+) (?P<site>online)$",
    ]
    .map(|p| Regex::new(p).expect("a valid pattern"))
});

/// More than a search, or it can be: "newsletters and delete them". Which
/// words go on with the task is for the model to say.
static MORE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(?:and|then)\b|[,;]").expect("a valid pattern"));

/// "Search the web" is a search on Google.
const WEB: &[&str] = &["web", "theweb", "internet", "theinternet", "online"];

/// "Look it up on Google" does not say what.
const POINTS: &[&str] = &["it", "this", "that", "them", "these", "those"];

/// Said after "Google", these are its products.
const PRODUCTS: &[&str] = &[
    "chrome", "earth", "play", "home", "photos", "keep", "chat", "tasks", "tv", "pay", "lens",
    "one",
];

/// The results page for "search YouTube for cats". None when it is not a
/// search on a site named here, or not only that.
pub(crate) fn search(said: &str) -> Option<String> {
    SEARCH.iter().find_map(|pattern| {
        let found = pattern.captures(said)?;
        let words = found["words"].trim();
        // "google docs" is a site, not a search for "docs".
        let product = PRODUCTS.contains(&words.to_lowercase().as_str());
        if product && said.to_lowercase().starts_with("google ") {
            return None;
        }
        if site(said).is_some() || MORE.is_match(words) || words.chars().count() > 200 {
            return None;
        }
        let low = words.to_lowercase();
        if POINTS.contains(&low.trim_end_matches(" up")) {
            return None;
        }
        let on = &found["site"];
        let web = WEB.contains(&plain(on).as_str());
        let address = find(if web { "google" } else { on })?.2?;
        let mut url = String::from(address);
        for byte in words.bytes() {
            if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
                url.push(byte as char);
            } else {
                url.push_str(&format!("%{byte:02X}"));
            }
        }
        Some(url)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sites_are_found_the_way_people_say_them() {
        for (said, url) in [
            ("Twitter", "https://x.com/"),
            ("X", "https://x.com/"),
            ("you tube", "https://www.youtube.com/"),
            ("Google Docs", "https://docs.google.com/document/"),
            ("GitHub", "https://github.com/"),
        ] {
            assert_eq!(site(said), Some(url), "{said}");
        }
        assert_eq!(site("Calculator"), None);
        for (names, url, search) in SITES {
            assert!(url.starts_with("https://"), "{names:?}");
            assert!(
                search.is_none_or(|s| s.starts_with("https://")),
                "{names:?}"
            );
            assert!(names.iter().all(|n| plain(n) == *n), "{names:?}");
        }
    }

    #[test]
    fn a_search_goes_to_the_results() {
        for (said, url) in [
            (
                "search YouTube for cats & dogs",
                "https://www.youtube.com/results?search_query=cats%20%26%20dogs",
            ),
            (
                "open YouTube and search for lo-fi",
                "https://www.youtube.com/results?search_query=lo-fi",
            ),
            (
                "look up rust on Wikipedia",
                "https://en.wikipedia.org/w/index.php?search=rust",
            ),
            (
                "google weather in Delhi",
                "https://www.google.com/search?q=weather%20in%20Delhi",
            ),
            (
                "search for café on Google Maps",
                "https://www.google.com/maps/search/caf%C3%A9",
            ),
            (
                "search the web for cheap flights",
                "https://www.google.com/search?q=cheap%20flights",
            ),
            (
                "search the internet for that new phone",
                "https://www.google.com/search?q=that%20new%20phone",
            ),
            (
                "search Google for cats",
                "https://www.google.com/search?q=cats",
            ),
            (
                "look up opening hours online",
                "https://www.google.com/search?q=opening%20hours",
            ),
            (
                "search for running shoes on the web",
                "https://www.google.com/search?q=running%20shoes",
            ),
        ] {
            assert_eq!(search(said).as_deref(), Some(url), "{said}");
        }
        for said in [
            "google docs",
            "Google Chrome",
            "search Gmail for newsletters and delete them",
            "search Gmail for invoices then archive the old ones",
            "search for calculator",
            "search for the invoice on this page",
            "search YouTube for cats and play the first one",
            "search for shoes on Amazon, then add them to the cart",
            "search Notes for milk",
            "look it up on Google",
            "search the web for this",
            "search the web",
            "search the web page for prices",
            "search the web for flights and book the first one",
        ] {
            assert_eq!(search(said), None, "{said}");
        }
    }
}
