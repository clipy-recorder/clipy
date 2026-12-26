//! Live guide: Clipy shows the steps of a recording or a YouTube tutorial on
//! the person's own screen, one at a time, and goes on when they did one.
//!
//! It is a run in Guide mode, which can only point. This module finds the
//! words (a recording on this computer, or a link), and the engine
//! makes steps of them with the model the person agreed to for Do. They start
//! it with a button under the sentence that says where the words go: a link to
//! `clipy://guide` or a pasted address only opens that box.

mod youtube;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use clipy_local_act::{Front, Guide, Material, MaterialLine, Mode, WindowRef};
use parking_lot::Mutex;
use pulldown_cmark::{Event, Parser, Tag, TagEnd};
use serde::Serialize;
use tauri::{AppHandle, Manager, Runtime};
use url::Url;

use super::overlay::{self, Card, Phase};
use super::settings::{Destination, DestinationKind};
use super::watch::{Signal, Watch};
use super::{begin_guide, Starting, MAX_TASK_CHARS};
use crate::i18n::{t, t_with};

/// The person thinks and works in between. That is not counted.
pub(super) const MAX_DURATION: Duration = Duration::from_secs(60 * 60);

/// Where the steps come from.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Source {
    /// A recording on this computer.
    Local(String),
    Youtube(String),
}

/// Why there are no steps, in words for the person.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Trouble {
    /// yt-dlp could not be downloaded.
    Helper,
    Offline,
    SignIn,
    NotShared,
    NoCaptions,
    /// The recording is gone, or not for this person.
    #[allow(dead_code)]
    NotOpen,
    NoWords,
}

impl Trouble {
    fn text(self) -> String {
        t(match self {
            Trouble::Helper => "errors.guideHelper",
            Trouble::Offline => "errors.guideOffline",
            Trouble::SignIn => "errors.guideSignIn",
            Trouble::NotShared => "errors.guideNotShared",
            Trouble::NoCaptions => "errors.guideNoCaptions",
            Trouble::NotOpen => "errors.guideNotOpen",
            Trouble::NoWords => "errors.guideNoWords",
        })
    }
}

// ---------- What was pasted ----------

/// The words that may stand before a link that is to be guided through. With
/// others it is a task: "open https://youtu.be/...".
const LEADS: [&str; 4] = ["", "guide me through", "guide me", "show me how"];

/// Do these words ask for a guide through a tutorial?
pub(super) fn is_tutorial(app: &AppHandle, text: &str) -> bool {
    parse(text, api_base(app).as_deref()).is_some()
}

/// A link to guide through, and what else the person typed about it.
fn parse(text: &str, api_base: Option<&str>) -> Option<(Source, String)> {
    // A link copied out of a shell has backslashes in it.
    let text = text.replace('\\', "");
    let mut words = text.split_whitespace();
    let mut lead = Vec::new();
    let link = loop {
        let word = words.next()?;
        if let Some(link) = as_link(word) {
            break link;
        }
        lead.push(word.to_lowercase());
        if lead.len() > 3 {
            return None;
        }
    };
    if !LEADS.contains(&lead.join(" ").as_str()) {
        return None;
    }
    let source = if let Some(id) = youtube::video_id(&link) {
        Source::Youtube(id)
    } else {
        on_clipy(&link, api_base)?
    };
    let rest: Vec<&str> = words.collect();
    Some((source, rest.join(" ")))
}

fn as_link(word: &str) -> Option<Url> {
    let word = word.trim_matches(['<', '>', '"', '\'', ',', '(', ')']);
    let with_scheme = if word.contains("://") { word.to_string() } else { format!("https://{word}") };
    let link = Url::parse(&with_scheme).ok()?;
    let web = matches!(link.scheme(), "http" | "https") && link.host_str().is_some_and(|host| host.contains('.') || host == "localhost");
    web.then_some(link)
}

/// Clipy Local talks to no server of Clipy's.
fn on_clipy(_: &Url, _: Option<&str>) -> Option<Source> {
    None
}

fn api_base(app: &AppHandle) -> Option<String> {
    {
        let _ = app;
        None
    }
}

// ---------- The box ----------

/// What the box was opened with, from the library or a link.
#[derive(Clone, Debug)]
enum Asked {
    Recording { id: String, title: String },
    Link(String),
}
static ASKED: Mutex<Option<Asked>> = parking_lot::const_mutex(None);

/// The box was opened for an ordinary task.
pub(super) fn not_asked() {
    *ASKED.lock() = None;
}

/// What the box says before the person starts a guide.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GuideOffer {
    kind: &'static str,
    /// Of a recording on this computer.
    title: Option<String>,
    /// To show in the field, when the box was opened with it.
    link: Option<String>,
    destination: Option<Destination>,
    /// Gets them too when the first is at its limit.
    backup: Option<Destination>,
    /// yt-dlp has to be downloaded first.
    download: bool,
}

/// Is there something to guide through? `text`: what is in the field. Without
/// it: what the box was opened with.
#[tauri::command]
pub async fn act_guide_offer(app: AppHandle, text: Option<String>) -> Option<GuideOffer> {
    let asked = ASKED.lock().clone();
    let (source, title, link) = match (text, asked) {
        (Some(text), _) => (parse(&text, api_base(&app).as_deref())?.0, None, None),
        (None, Some(Asked::Link(link))) => (parse(&link, api_base(&app).as_deref())?.0, None, Some(link)),
        (None, Some(Asked::Recording { id, title })) => (Source::Local(id), Some(title), None),
        (None, None) => return None,
    };
    let stored = super::settings::load(&app);
    Some(GuideOffer {
        kind: match source {
            Source::Local(_) => "recording",
            Source::Youtube(_) => "youtube",
        },
        title,
        link,
        destination: super::settings::chosen_planner(&app, &stored).ok().map(|(_, to)| to),
        backup: super::check(&app).ok().and_then(|ready| ready.backup).map(|(_, to)| to),
        download: matches!(source, Source::Youtube(_)) && home(&app).is_some_and(|home| youtube::found(&home).is_none()),
    })
}

/// "Guide me" on a recording in the library: opens the box, which asks.
#[tauri::command]
pub async fn act_guide_recording(app: AppHandle, id: String) -> Result<(), String> {
    let recording = crate::local::live_guide::read(&app, &id).map_err(|e| format!("{e:#}"))?;
    let title = recording.title.unwrap_or_else(|| t("guide.untitled"));
    open(&app, Asked::Recording { id, title }).await
}

async fn open(app: &AppHandle, asked: Asked) -> Result<(), String> {
    *ASKED.lock() = Some(asked);
    let opened = super::open_box(app).await;
    if opened.is_err() && super::needs_setup(app) {
        let _ = super::act_open_settings(app.clone()).await;
    }
    opened
}

/// `clipy://guide?link=<address>`: the address of a tutorial.
fn asked_by(url: &Url) -> Option<String> {
    if url.scheme() != crate::edition::deep_link_scheme() || url.host_str() != Some("guide") {
        return None;
    }
    let link = url.query_pairs().find(|(key, _)| key == "link").map(|(_, link)| link.into_owned());
    Some(link.unwrap_or_default())
}

/// Opens the box for such a link. It never starts anything. False: another
/// kind of link.
pub(crate) fn open_from_link<R: Runtime>(app: &AppHandle<R>, url: &Url) -> bool {
    let Some(link) = asked_by(url) else { return false };
    // The caller is generic over the runtime; the app has one.
    let Some(app) = (app as &dyn std::any::Any).downcast_ref::<AppHandle>().cloned() else {
        return true;
    };
    if parse(&link, api_base(&app).as_deref()).is_none() {
        tracing::warn!("a guide link without a tutorial was ignored");
        return true;
    }
    tauri::async_runtime::spawn(async move {
        if let Err(message) = open(&app, Asked::Link(link)).await {
            super::notify(&app, &message);
        }
    });
    true
}

// ---------- The guide ----------

/// The button in the box. `text`: what is in the field, none for a recording
/// of the library.
#[tauri::command]
pub async fn act_start_guide(app: AppHandle, text: Option<String>) -> Result<(), String> {
    let (source, words) = match (text, ASKED.lock().clone()) {
        (Some(text), _) => parse(&text, api_base(&app).as_deref()),
        (None, Some(Asked::Recording { id, .. })) => Some((Source::Local(id), String::new())),
        _ => None,
    }
    .ok_or_else(|| t("errors.guideNoLink"))?;
    super::check(&app)?;
    super::act_close_box(app.clone()).await;
    if matches!(source, Source::Local(_)) {
        // It would cover the app the person is to work in.
        if let Some(window) = app.get_webview_window(crate::local::library::LABEL) {
            let _ = window.minimize();
        }
    }
    tauri::async_runtime::spawn(async move {
        if let Err(message) = guide(&app, source, words).await {
            show(&app, Phase::Failed, String::new(), Some(message));
        }
    });
    Ok(())
}

/// The bar, or with `failed` the card that says why there is no guide.
fn show(app: &AppHandle, phase: Phase, line: String, failed: Option<String>) {
    let card = failed.map(|summary| Card::Ended {
        how: "failed",
        summary,
        steps: Vec::new(),
        recording: false,
        guide: false,
        note: None,
        again_at_ms: None,
        saving: super::saved::Saving::No,
        finish: false,
    });
    overlay::set(
        app,
        Some(overlay::Ui {
            phase,
            mode: Some(Mode::Guide),
            task: t("guide.name"),
            line,
            card,
            ..overlay::Ui::default()
        }),
    );
}

async fn guide(app: &AppHandle, source: Source, words: String) -> Result<(), String> {
    let starting = Starting::take().ok_or_else(|| t("errors.doRunning"))?;
    show(app, Phase::Thinking, t("guide.reading"), None);
    // Esc twice works from here on, as the bar says.
    let (stop, mut stopped) = tokio::sync::mpsc::unbounded_channel();
    let watch = Watch::start(false, move |signal| {
        if matches!(signal, Signal::Stop) {
            let _ = stop.send(());
        }
    });
    let material = tokio::select! {
        material = read(app, &source) => material.map_err(Trouble::text)?,
        _ = stopped.recv() => {
            overlay::set(app, None);
            return Ok(());
        }
    };
    drop(watch);
    drop(starting);

    let title = t_with("guide.title", &[("title", material.title.as_str())]);
    let to_make = material.steps.is_empty();
    let front = Front(Arc::new(|| {
        let (pid, window_id) = crate::clipboard_history::target_ids(crate::clipboard_history::frontmost_target()?)?;
        Some(WindowRef {
            pid,
            window_id,
            ..WindowRef::default()
        })
    }));
    let guide = Guide {
        material,
        front: Some(front),
    };
    let app_too = app.clone();
    let before = move |to: &Destination, backup: Option<&Destination>| match &source {
        Source::Local(id) => crate::local::live_guide::note_sent(&app_too, id, &may_go(to, backup)).map_err(|e| format!("{e:#}")),
        _ => Ok(()),
    };
    begin_guide(app, title, task(&words), guide, before).await?;
    if to_make {
        overlay::update_run(app, |ui| {
            if ui.phase == Phase::Thinking && ui.card.is_none() {
                ui.line = t("guide.making");
            }
        });
    }
    Ok(())
}

/// The person's side of it, for the model. The title is a stranger's, so it is
/// not in here.
fn task(words: &str) -> String {
    let task = "Guide me through this tutorial, so that I do it myself on my own computer.";
    let words: String = words.trim().chars().take(MAX_TASK_CHARS / 2).collect();
    if words.is_empty() {
        task.into()
    } else {
        format!("{task} What I want to do: {words}")
    }
}

/// Where the words went, for the data statements.
fn went(to: &Destination, what: &str) -> String {
    match to.kind {
        DestinationKind::ClaudePlan => {
            format!("{what} sent to Anthropic through the Claude command line tool, on the user's own plan.")
        }
        DestinationKind::CodexPlan => {
            format!("{what} sent to OpenAI through the Codex command line tool, on the user's own plan.")
        }
        DestinationKind::Provider => format!("{what} sent to {} ({}) with the user's own key.", to.name, to.host),
        DestinationKind::ThisComputer => format!("{what} read by {}, a model app on this computer.", to.name),
    }
}

/// For the recording it is made from, written before anything goes out.
fn may_go(to: &Destination, backup: Option<&Destination>) -> String {
    let first = went(to, "It was");
    match backup {
        None => first,
        Some(backup) => format!(
            "{first} If the usage limit of {} was reached: {}",
            to.called(),
            went(backup, "It was instead, or as well,")
        ),
    }
}

/// For the statement of the run's own recording. `then`: the backup, when it
/// went on.
pub(super) fn statement(to: &Destination, then: Option<&Destination>) -> String {
    let first = went(to, "The title and the words of the tutorial it guided through were");
    match then {
        None => first,
        Some(then) => format!("{first} {}", went(then, "Then they were also")),
    }
}

async fn read(app: &AppHandle, source: &Source) -> Result<Material, Trouble> {
    let (title, steps, lines) = match source {
        Source::Local(id) => {
            let read = crate::local::live_guide::read(app, id).map_err(|e| {
                tracing::warn!("Do: a recording could not be read for a guide: {e:#}");
                Trouble::NotOpen
            })?;
            let steps = read.document.as_deref().map(steps_in).unwrap_or_default();
            (read.title.unwrap_or_default(), steps, read.lines)
        }
        Source::Youtube(id) => {
            let home = home(app).ok_or(Trouble::Helper)?;
            let program = match youtube::found(&home) {
                Some(program) => program,
                None => {
                    show(app, Phase::Thinking, t("guide.gettingHelper"), None);
                    let program = youtube::install(&home).await?;
                    show(app, Phase::Thinking, t("guide.reading"), None);
                    program
                }
            };
            let tutorial = youtube::read(&program, &home, id).await?;
            (tutorial.title, Vec::new(), tutorial.lines)
        }
    };
    if steps.is_empty() && lines.is_empty() {
        return Err(Trouble::NoWords);
    }
    Ok(Material {
        title: if title.is_empty() { t("guide.untitled") } else { title },
        steps,
        words: lines
            .into_iter()
            .map(|(at, text)| MaterialLine { at_ms: Some(at), text })
            .collect(),
        speak: Some(language(crate::i18n::locale()).into()),
    })
}

/// The English name of a language the app is shown in.
fn language(locale: &str) -> &'static str {
    match locale {
        "pt-BR" => "Brazilian Portuguese",
        "es" => "Spanish",
        "zh-CN" => "Simplified Chinese",
        "ja" => "Japanese",
        "hi" => "Hindi",
        _ => "English",
    }
}

fn home(app: &AppHandle) -> Option<PathBuf> {
    app.path().home_dir().ok()
}

/// The numbered steps of a how-to document, without its screenshots, its links
/// into the video and what is listed under a step.
fn steps_in(markdown: &str) -> Vec<String> {
    let mut steps = Vec::new();
    let mut step = String::new();
    // The lists that are open: numbered or not.
    let mut lists: Vec<bool> = Vec::new();
    let mut picture = false;
    let mut link = None;
    for event in Parser::new(markdown) {
        let in_a_step = lists == [true];
        match event {
            Event::Start(Tag::List(first)) => lists.push(first.is_some()),
            Event::End(TagEnd::List(_)) => {
                lists.pop();
            }
            Event::End(TagEnd::Item) if in_a_step => {
                let text = step.split_whitespace().collect::<Vec<_>>().join(" ");
                // What is left around a link into the video.
                let text = text.replace("()", "").replace("[]", "");
                let text = text.trim();
                steps.push(text.strip_suffix(" .").map_or(text.to_string(), |text| format!("{text}.")));
                step.clear();
            }
            Event::Start(Tag::Image { .. }) => picture = true,
            Event::End(TagEnd::Image) => picture = false,
            Event::Start(Tag::Link { .. }) => link = Some(step.len()),
            Event::End(TagEnd::Link) => {
                let from = link.take().unwrap_or(step.len()).min(step.len());
                // "0:42" is only where it is in the video.
                if step[from..].chars().all(|c| c.is_ascii_digit() || ":-– ".contains(c)) {
                    step.truncate(from);
                }
            }
            Event::Text(text) | Event::Code(text) if in_a_step && !picture => step.push_str(&text),
            Event::SoftBreak | Event::HardBreak | Event::End(TagEnd::Paragraph) if in_a_step => step.push(' '),
            _ => {}
        }
    }
    steps.retain(|step| !step.is_empty());
    steps
}

/// "Back" on the card.
#[tauri::command]
pub async fn act_back() {
    if let Some(run) = super::RUN.lock().as_ref() {
        run.handle.back();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "77FB-LS0Bjk";

    fn found(text: &str) -> Option<(Source, String)> {
        parse(text, Some("https://clipy.online"))
    }

    #[test]
    fn a_pasted_link_is_a_guide_and_a_task_with_one_is_not() {
        let video = |words: &str| Some((Source::Youtube(ID.into()), words.to_string()));
        for (text, words) in [
            ("https://youtu.be/77FB-LS0Bjk", ""),
            ("  youtube.com/watch?v=77FB-LS0Bjk ", ""),
            (r"https://www.youtube.com/watch\?v\=77FB-LS0Bjk", ""),
            ("<https://youtu.be/77FB-LS0Bjk>", ""),
            ("https://youtu.be/77FB-LS0Bjk but with my own list", "but with my own list"),
            ("Guide me through https://youtu.be/77FB-LS0Bjk", ""),
        ] {
            assert_eq!(found(text), video(words), "{text}");
        }
        for text in [
            "",
            "open Safari",
            "open https://youtu.be/77FB-LS0Bjk",
            "send Ada the link https://youtu.be/77FB-LS0Bjk",
            "https://www.youtube.com/@somebody",
            "https://example.com/watch?v=77FB-LS0Bjk",
        ] {
            assert_eq!(found(text), None, "{text}");
        }
    }

    /// The local edition never talks to clipy.online, so it does not offer to.
    #[test]
    fn a_link_to_a_clipy_recording_is_for_the_official_app() {
        let read = found("https://clipy.online/video/Ab3xYz9kQpLm");
        assert_eq!(read, None);
    }

    #[test]
    fn a_guide_link_only_names_a_tutorial() {
        let scheme = crate::edition::deep_link_scheme();
        let url = |rest: &str| Url::parse(&format!("{scheme}://{rest}")).unwrap();
        let link = "guide?link=https%3A%2F%2Fyoutu.be%2F77FB-LS0Bjk";
        assert_eq!(asked_by(&url(link)).as_deref(), Some("https://youtu.be/77FB-LS0Bjk"));
        assert_eq!(asked_by(&url("guide")).as_deref(), Some(""));
        assert_eq!(asked_by(&url("auth?code=1&state=2")), None);
        assert_eq!(asked_by(&Url::parse("https://guide/?link=x").unwrap()), None);
    }

    #[test]
    fn the_steps_of_a_document_are_its_numbered_ones() {
        let document = "# Make a table\n\nBefore you start:\n\n- Open a sheet\n\n\
            1. Choose **Insert** and `Table` ([0:42](https://clipy.online/video/x?t=42)).\n   - It is on the left.\n\n   ![Insert menu](../frames/a.jpg)\n\n\
            2. Press [OK](https://example.com).\n\n## Then\n\n1. Save it.\n";
        assert_eq!(
            steps_in(document),
            ["Choose Insert and Table.", "Press OK.", "Save it."]
        );
        assert!(steps_in("Nothing to do here.\n\n- one\n- two\n").is_empty());
        assert!(steps_in("").is_empty());
    }

    #[test]
    fn the_task_is_the_persons_and_never_holds_the_title() {
        assert_eq!(task(" "), "Guide me through this tutorial, so that I do it myself on my own computer.");
        assert!(task("with my list").ends_with("What I want to do: with my list"));
    }

    #[test]
    fn the_statement_says_where_the_words_went() {
        let to = |kind, name: &str, host: &str| Destination {
            kind,
            name: name.into(),
            host: host.into(),
            pictures: false,
        };
        let statement = |to: &Destination| statement(to, None);
        let went = statement(&to(DestinationKind::Provider, "OpenAI", "api.openai.com"));
        assert!(went.contains("words of the tutorial") && went.contains("sent to OpenAI (api.openai.com)"));
        let went = statement(&to(DestinationKind::ThisComputer, "Ollama", "localhost"));
        assert!(!went.contains("sent") && went.contains("read by Ollama, a model app on this computer"));
        let (claude, codex) = (to(DestinationKind::ClaudePlan, "Anthropic", ""), to(DestinationKind::CodexPlan, "OpenAI", ""));
        assert!(statement(&claude).contains("Claude command line tool"));
        // The backup had them too.
        let both = super::statement(&claude, Some(&codex));
        assert!(both.contains("sent to Anthropic") && both.contains("Then they were also sent to OpenAI through the Codex"), "{both}");
        assert!(!may_go(&claude, None).contains("limit"));
        let either = may_go(&claude, Some(&codex));
        assert!(either.contains("If the usage limit of Claude was reached: It was instead, or as well, sent to OpenAI"), "{either}");
    }

    /// Every reason has words, in every language.
    #[test]
    fn every_reason_is_said() {
        for locale in crate::i18n::LOCALES {
            for key in ["guideNoLink", "guideHelper", "guideOffline", "guideSignIn", "guideNotShared", "guideNoCaptions", "guideNotOpen", "guideNoWords"] {
                let key = format!("errors.{key}");
                assert_ne!(crate::i18n::text_in(locale, &key), key, "{locale}");
            }
        }
        assert_eq!(language("de"), "English");
    }
}
