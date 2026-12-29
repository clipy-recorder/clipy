//! Names a finished recording that nobody named, so the Local library reads
//! "Checkout button overlaps the footer" instead of "Recording from 23 Dec".
//!
//! A take whose text already went to Clipy to pick its key moments gets its
//! title from Clipy (`/api/desktop/local-title`): the start of the transcript
//! and the reasons of its moments, nothing it did not send before. Every
//! other take (signed out, Clipy Local) is named on this computer from its
//! first words. Naming runs after the take is ready and never holds it up or
//! fails it: without an answer the recording keeps its date.
//!
//! A title a person or an agent gave is never replaced, and a person who
//! clears a title keeps the date (`AgentDetails::named_by_person`).

use super::*;

/// The longest title made from a recording's own words, in characters.
const SPOKEN_TITLE_MAX_CHARS: usize = 60;
const SPOKEN_TITLE_MAX_WORDS: usize = 9;
/// Fewer words than this say too little to name a recording by.
const SPOKEN_TITLE_MIN_WORDS: usize = 3;

/// Words people start talking with that say nothing about the recording.
const OPENERS: &[&str] = &[
    "um", "uh", "uhm", "er", "ah", "hmm", "so", "okay", "ok", "well", "yeah", "yes", "hey", "hi", "hello",
    "like", "alright", "right", "now", "and", "but", "basically", "actually", "just",
];

/// What was said, joined into one line and cut at `max` characters. An
/// agent's narration counts: it describes the take.
fn spoken_text(transcript: &Transcript, max: usize) -> String {
    let mut text = String::new();
    let mut length = 0;
    for segment in &transcript.segments {
        let part = segment["text"].as_str().unwrap_or_default();
        let part = part.strip_prefix(NARRATION_PREFIX).unwrap_or(part);
        for word in part.split_whitespace() {
            let size = word.chars().count() + usize::from(length > 0);
            if length + size > max {
                return text;
            }
            if length > 0 {
                text.push(' ');
            }
            text.push_str(word);
            length += size;
        }
    }
    text
}

/// Chinese and Japanese are written without spaces between words.
fn is_cjk(c: char) -> bool {
    matches!(c, '\u{3040}'..='\u{30FF}' | '\u{4E00}'..='\u{9FFF}')
}

/// The first clause of a Chinese or Japanese transcript. The recognizer puts
/// each word in its own segment, so the spaces between them go.
fn title_from_clause(text: &str) -> Option<String> {
    let joined: String = text.split_whitespace().collect();
    let clause = joined
        .split(['。', '、', '，', '？', '！'])
        .find(|clause| clause.chars().count() >= 4)?;
    let mut title: String = clause.chars().take(SPOKEN_TITLE_MAX_CHARS / 2).collect();
    if clause.chars().count() > SPOKEN_TITLE_MAX_CHARS / 2 {
        title.push('…');
    }
    Some(title)
}

/// A title from the first thing said: its opening words without the "um, so,
/// okay" most recordings start with. `None` when too little was said.
pub(super) fn title_from_words(transcript: &Transcript) -> Option<String> {
    let text = spoken_text(transcript, 400);
    let letters = text.chars().filter(|c| c.is_alphanumeric()).count();
    if text.chars().filter(|c| is_cjk(*c)).count() * 2 > letters {
        return title_from_clause(&text);
    }
    let mut words = text
        .split(' ')
        .skip_while(|word| {
            let bare: String = word.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
            bare.is_empty() || OPENERS.contains(&bare.as_str())
        })
        .peekable();
    words.peek()?;
    let mut title = String::new();
    let mut count = 0;
    let mut cut = false;
    for word in words {
        if count == SPOKEN_TITLE_MAX_WORDS
            || title.chars().count() + word.chars().count() + 1 > SPOKEN_TITLE_MAX_CHARS
        {
            cut = true;
            break;
        }
        if count > 0 {
            title.push(' ');
        }
        title.push_str(word);
        count += 1;
        if count >= SPOKEN_TITLE_MIN_WORDS && word.ends_with(['.', '?', '!']) {
            break;
        }
    }
    if count < SPOKEN_TITLE_MIN_WORDS {
        return None;
    }
    let trimmed = title.trim_end_matches(|c: char| ",.;:!?-".contains(c)).trim();
    let mut letters = trimmed.chars();
    let first = letters.next()?;
    let mut title: String = first.to_uppercase().chain(letters).collect();
    if cut {
        title.push('…');
    }
    Some(title)
}

/// Whether Clipy may name this take: nobody named it, and nobody cleared it.
fn wants_title(dir: &Path) -> bool {
    let details = read_agent_details(dir);
    !details.named_by_person && details.title.as_deref().and_then(normalize_title).is_none()
}

/// Saves the title unless one arrived meanwhile, or a Retry is rewriting the
/// AREC (it runs this again when it ends).
fn apply<R: Runtime>(app: &AppHandle<R>, dir: &Path, title: &str) -> Result<()> {
    let _guard = TITLE_LOCK.lock();
    if !wants_title(dir) || is_recording_processing(app, dir) {
        return Ok(());
    }
    let Some(id) = dir.file_name().and_then(|name| name.to_str()) else {
        return Ok(());
    };
    let saved = store_title(dir, title, false)?;
    emit_renamed(app, id, saved.as_deref());
    Ok(())
}

/// Names one take on its own thread. Called when its processing ends.
pub(super) fn after_take<R: Runtime>(app: &AppHandle<R>, dir: &Path) {
    if !wants_title(dir) {
        return;
    }
    let (app, dir) = (app.clone(), dir.to_path_buf());
    tauri::async_runtime::spawn(async move {
        let named = name(&app, &dir).await;
        if let Err(err) = named {
            tracing::info!("recording keeps its date as its name: {err:#}");
        }
    });
}

fn name_from_words<R: Runtime>(app: &AppHandle<R>, dir: &Path, transcript: &Transcript) -> Result<()> {
    match title_from_words(transcript) {
        Some(title) => apply(app, dir, &title),
        None => Ok(()),
    }
}

async fn name<R: Runtime>(app: &AppHandle<R>, dir: &Path) -> Result<()> {
    name_from_words(app, dir, &read_transcript(dir).unwrap_or_default())
}

/// Names the recordings made before Clipy named them itself, and any whose
/// request did not get through. Runs when the Local library opens, once per
/// recording for each run of the app.
pub(super) fn backfill<R: Runtime>(app: &AppHandle<R>) {
    static RUNNING: AtomicBool = AtomicBool::new(false);
    static TRIED: parking_lot::Mutex<Vec<PathBuf>> = parking_lot::Mutex::new(Vec::new());
    if RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let found = {
            let app = app.clone();
            tauri::async_runtime::spawn_blocking(move || sweep(&app).map(|listing| listing.recordings)).await
        };
        let untitled = match found {
            Ok(Ok(recordings)) => recordings
                .into_iter()
                .filter(|row| matches!(row.stage.as_str(), "ready" | "failed"))
                .map(|row| row.directory)
                .filter(|dir| wants_title(dir) && !TRIED.lock().contains(dir))
                .collect::<Vec<_>>(),
            _ => Vec::new(),
        };
        for dir in untitled {
            if let Err(err) = name(&app, &dir).await {
                tracing::info!("an older recording keeps its date: {err:#}");
            }
            TRIED.lock().push(dir);
        }
        RUNNING.store(false, Ordering::SeqCst);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(text: &str) -> Transcript {
        // Apple's recognizer writes one segment per word.
        Transcript {
            segments: text
                .split(' ')
                .map(|word| json!({"startMs": 0, "endMs": 1, "text": word}))
                .collect(),
            ..Transcript::default()
        }
    }

    #[test]
    fn a_title_starts_at_the_first_word_that_says_something() {
        assert_eq!(
            title_from_words(&said("Um, so okay the checkout button overlaps the footer. Then more.")).as_deref(),
            Some("The checkout button overlaps the footer")
        );
    }

    #[test]
    fn a_long_opening_is_cut_between_words() {
        assert_eq!(
            title_from_words(&said("the invoice page shows last month's total when I switch the account")).as_deref(),
            Some("The invoice page shows last month's total when I…")
        );
    }

    #[test]
    fn too_little_speech_names_nothing() {
        for text in ["", "um", "okay so", "hello there"] {
            assert_eq!(title_from_words(&said(text)), None, "{text:?}");
        }
    }

    #[test]
    fn languages_without_spaces_get_their_first_clause() {
        assert_eq!(
            title_from_words(&said("请求 页面 打不开，点击 按钮 没有 反应。")).as_deref(),
            Some("请求页面打不开")
        );
    }

    #[test]
    fn one_foreign_word_keeps_the_spaces() {
        assert_eq!(
            title_from_words(&said("the button says 保存 instead of save.")).as_deref(),
            Some("The button says 保存 instead of save")
        );
    }

    #[test]
    fn a_person_who_clears_a_title_keeps_the_date() {
        let dir = tempfile::tempdir().unwrap();
        assert!(wants_title(dir.path()));
        store_title(dir.path(), "Checkout bug", false).unwrap();
        assert!(!wants_title(dir.path()));
        rename_in_dir(dir.path(), false, "").unwrap();
        assert!(!wants_title(dir.path()), "cleared by a person");
    }
}
