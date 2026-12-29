//! The Local library window (`#library`): every local recording on this Mac
//! or PC in one place, the desktop counterpart of the Chrome extension's
//! Local library page. A list on the left (thumbnail, what was said, how
//! long, when it clears), the selected recording on the right (player, key
//! moments, transcript) with the actions people need to get it out: Copy
//! AREC path for an agent, Save video… and Export as ZIP… for a person.
//!
//! The list reuses the panel's sweep (`list_local_recordings`), so expiry and
//! the interrupted-take rule stay in one place, and adds only what a row
//! shows. Nothing here uploads anything by itself; Upload to Clipy
//! (`cloud_upload.rs`, official app only) runs only when the user asks.

use super::export;
use anyhow::{bail, Context, Result};
use serde::Serialize;
use serde_json::Value;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::Ordering;
use tauri::{
    AppHandle, Emitter, Manager, Runtime, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
};
use tauri_plugin_dialog::DialogExt;

pub const LABEL: &str = "local-library";
/// Asks an open library window to select a recording.
const EVENT_SELECT: &str = "local-library:select";
/// What a row shows of the transcript: enough for two lines.
const PREVIEW_CHARS: usize = 180;
/// What search reads of one recording. A long take's whole transcript fits
/// (an hour of speech is about 60,000 characters); the cap only keeps one
/// runaway file from slowing every search.
const SEARCH_CHARS: usize = 1_000_000;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryRow {
    id: String,
    stage: String,
    message: String,
    updated_at_ms: u64,
    recorded_at_ms: u64,
    bytes: u64,
    kept: bool,
    expires_at_ms: Option<u64>,
    arec_path: Option<PathBuf>,
    video_path: Option<PathBuf>,
    duration_ms: u64,
    /// The title a person or an agent gave, or the one Clipy made from what
    /// was said (`auto_title.rs`). The page names a take without one by date.
    title: Option<String>,
    /// The start of what was said, for the row and for search.
    preview: Option<String>,
    thumbnail_path: Option<PathBuf>,
    moment_count: usize,
    /// The video is finished: Stop sealed it (see `sealed`). Until then the
    /// MP4 is still growing and must not be saved or exported.
    sealed: bool,
    /// "agent", "talk" or "user": who started the take.
    origin: &'static str,
    /// A ready take whose transcript can be made again once a setting is
    /// fixed (`Status::transcript_retry`): the page offers Retry.
    transcript_retry: bool,
    /// Size of `recording.mp4`, for upload progress.
    video_bytes: u64,
}

fn read_json(path: &Path) -> Value {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or(Value::Null)
}

/// The transcript's opening words on one line. Apple's recognizer writes a
/// segment per word, so segments are joined, not listed.
fn preview(transcript: &Value) -> Option<String> {
    let mut text = String::new();
    for segment in transcript["segments"].as_array().into_iter().flatten() {
        let Some(part) = segment["text"].as_str() else {
            continue;
        };
        for word in part.split_whitespace() {
            if !text.is_empty() {
                text.push(' ');
            }
            text.push_str(word);
        }
        if text.chars().count() >= PREVIEW_CHARS {
            break;
        }
    }
    if text.is_empty() {
        return None;
    }
    if text.chars().count() > PREVIEW_CHARS {
        text = text
            .chars()
            .take(PREVIEW_CHARS)
            .collect::<String>()
            .trim_end()
            .to_string();
        text.push('…');
    }
    Some(text)
}

/// Lower case, with curly quotes and every run of white space made plain,
/// so "don’t" typed on a phone-style keyboard finds "don't". The page's
/// `normalizeSearch` does the same; keep the two in step.
fn normalize_search(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for word in text.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        for c in word.chars() {
            match c {
                '\u{2018}' | '\u{2019}' | '\u{02BC}' => out.push('\''),
                '\u{201C}' | '\u{201D}' => out.push('"'),
                _ => out.extend(c.to_lowercase()),
            }
        }
    }
    out
}

/// Everything search reads for one recording: its title, the whole
/// transcript and what each key moment says, normalized.
fn search_text(dir: &Path) -> String {
    let mut text = String::new();
    let mut push = |part: &str| {
        if text.len() < SEARCH_CHARS && !part.trim().is_empty() {
            text.push(' ');
            text.push_str(part);
        }
    };
    if let Some(title) = super::read_agent_details(dir).title {
        push(&title);
    }
    let transcript = read_json(&dir.join("transcript.json"));
    for segment in transcript["segments"].as_array().into_iter().flatten() {
        if let Some(part) = segment["text"].as_str() {
            push(part);
        }
    }
    let frames = read_json(&dir.join("frames.json"));
    for frame in frames.as_array().into_iter().flatten() {
        if let Some(reason) = frame["reason"].as_str() {
            push(reason);
        }
    }
    normalize_search(&text)
}

/// Every word of the query is somewhere in the text (both normalized).
/// Which words of the query (by position, counted after `normalize_search`)
/// the haystack holds. The page joins this with what the row itself shows
/// (the time and day it is named by), so a query can mix the two.
fn matched_words(haystack: &str, query: &str) -> Vec<usize> {
    normalize_search(query)
        .split(' ')
        .filter(|w| !w.is_empty())
        .enumerate()
        .filter(|(_, word)| haystack.contains(word))
        .map(|(at, _)| at)
        .collect()
}

#[cfg(test)]
fn matches_all_words(haystack: &str, query: &str) -> bool {
    let count = normalize_search(query)
        .split(' ')
        .filter(|w| !w.is_empty())
        .count();
    count > 0 && matched_words(haystack, query).len() == count
}

/// One recording the whole-library search found something in: its id and
/// the positions of the query words it holds.
#[derive(Serialize)]
pub struct SearchHit {
    id: String,
    words: Vec<usize>,
}

fn row(status: super::Status) -> LibraryRow {
    let dir = status.directory.clone();
    let frames = read_json(&dir.join("frames.json"));
    let frames = frames.as_array().map(Vec::as_slice).unwrap_or(&[]);
    // The first moment's screenshot that is really on disk: a frame whose
    // decode failed is listed but has no file.
    let thumbnail_path = frames
        .iter()
        .filter_map(|f| f["frame"].as_str())
        .filter(|name| {
            Path::new(name)
                .components()
                .all(|c| matches!(c, Component::Normal(_)))
        })
        .map(|name| dir.join(name))
        .find(|path| path.is_file());
    let video = dir.join("recording.mp4");
    let origin = if dir.join(super::AGENT_TAKE).exists() {
        "agent"
    } else if dir.join(super::TALK_TAKE).exists() {
        "talk"
    } else {
        "user"
    };
    let title = super::read_agent_details(&dir)
        .title
        .map(|t| super::one_line(&t))
        .filter(|t| !t.is_empty());
    let video_bytes = std::fs::metadata(&video).map(|m| m.len()).unwrap_or(0);
    LibraryRow {
        video_bytes,
        duration_ms: read_json(&dir.join("metadata.json"))["duration_ms"]
            .as_u64()
            .unwrap_or(0),
        preview: preview(&read_json(&dir.join("transcript.json"))),
        moment_count: frames.len(),
        sealed: sealed(&dir),
        video_path: video.is_file().then_some(video),
        thumbnail_path,
        origin,
        title,
        transcript_retry: status.transcript_retry,
        id: status.id,
        stage: status.stage,
        message: status.message,
        updated_at_ms: status.updated_at_ms,
        recorded_at_ms: status.recorded_at_ms,
        bytes: status.bytes,
        kept: status.kept,
        expires_at_ms: status.expires_at_ms,
        arec_path: status.arec_path,
    }
}

#[tauri::command]
pub async fn list_local_library(app: AppHandle) -> Result<Vec<LibraryRow>, String> {
    // A pass stats every file and the window polls it: off the main thread.
    tauri::async_runtime::spawn_blocking(move || {
        super::sweep(&app).map(|listing| {
            let mut rows: Vec<_> = listing.recordings.into_iter().map(row).collect();
            // The page groups takes under the day they were made, so a retry
            // must not move an old take to the top.
            rows.sort_by_key(|row| std::cmp::Reverse(row.recorded_at_ms));
            rows
        })
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| format!("{e:#}"))
}

/// The recordings whose title, whole transcript or key moments hold any word
/// of `query`, with which words. The list itself only carries the first words
/// of each transcript (it is polled), so the page asks here for everything
/// else and requires every word across both. An empty query matches nothing;
/// the page shows all rows.
#[tauri::command]
pub async fn search_local_library(app: AppHandle, query: String) -> Result<Vec<SearchHit>, String> {
    if normalize_search(&query).is_empty() {
        return Ok(Vec::new());
    }
    tauri::async_runtime::spawn_blocking(move || {
        super::sweep(&app).map(|listing| {
            listing
                .recordings
                .into_iter()
                .filter_map(|status| {
                    let words = matched_words(&search_text(&status.directory), &query);
                    (!words.is_empty()).then_some(SearchHit {
                        id: status.id,
                        words,
                    })
                })
                .collect::<Vec<_>>()
        })
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
pub async fn show_local_library(app: AppHandle, id: Option<String>) -> Result<(), String> {
    open_window(&app, id).map_err(|e| format!("{e:#}"))
}

/// The tray menu's entry. Spawned: a window must not be built on the main
/// thread (see `whats_new::open_from_menu`).
pub fn open_from_menu<R: Runtime>(app: &AppHandle<R>) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(err) = open_window(&app, None) {
            tracing::warn!("open Local library: {err:#}");
        }
    });
}

pub fn open_window<R: Runtime>(app: &AppHandle<R>, id: Option<String>) -> Result<()> {
    // Nothing comes forward over a live capture (same rule as Settings).
    if crate::tray::capture_in_progress(app) {
        bail!("Finish the recording first.");
    }
    // Only a real recording id ever reaches the page's URL.
    let id = match id {
        Some(id) => Some(
            uuid::Uuid::parse_str(&id)
                .context("Invalid local recording id")?
                .to_string(),
        ),
        None => None,
    };
    super::auto_title::backfill(app);
    if let Some(window) = app.get_webview_window(LABEL) {
        window.show()?;
        window.unminimize().ok();
        window.set_focus().ok();
        if let Some(id) = id {
            let _ = app.emit_to(LABEL, EVENT_SELECT, id);
        }
        return Ok(());
    }
    let route = match &id {
        Some(id) => format!("index.html#library?id={id}"),
        None => "index.html#library".to_string(),
    };
    let builder = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App(route.into()))
        .title(crate::i18n::t("windowTitles.localLibrary"))
        .inner_size(1240.0, 800.0)
        .min_inner_size(900.0, 600.0)
        .resizable(true)
        .accept_first_mouse(true)
        .center();
    // Full-height layout like Settings: the page leaves room for the traffic
    // lights and makes its header a drag region.
    #[cfg(target_os = "macos")]
    let builder = builder
        .title_bar_style(tauri::TitleBarStyle::Overlay)
        .hidden_title(true);
    match builder.build() {
        Ok(window) => {
            window.set_focus().ok();
            Ok(())
        }
        // Two callers raced to create it: use the one that won.
        Err(err) => match app.get_webview_window(LABEL) {
            Some(window) => {
                window.show()?;
                window.set_focus().ok();
                Ok(())
            }
            None => Err(err).context("open Local library"),
        },
    }
}

/// Stop has sealed the video: `capture.json` (the finalized capture) or
/// `metadata.json` (which processing waits for) exists. Processing starts
/// while the capture still runs, so the stage alone cannot say this.
pub(super) fn sealed(dir: &Path) -> bool {
    dir.join("capture.json").is_file() || dir.join("metadata.json").is_file()
}

/// A recording still being processed by this run of the app: its AREC is
/// still being written, so it cannot be exported yet. A take that stopped
/// part way (status not final, nothing processing) can be.
pub(super) fn still_processing<R: Runtime>(app: &AppHandle<R>, dir: &Path) -> bool {
    stage_still_processing(
        &stage_of(dir),
        app.state::<super::LocalState>().busy.load(Ordering::SeqCst),
    )
}

fn stage_of(dir: &Path) -> String {
    read_json(&dir.join("status.json"))["stage"]
        .as_str()
        .unwrap_or("")
        .to_string()
}

/// Processing is running and this take has not reached a final stage.
fn stage_still_processing(stage: &str, busy: bool) -> bool {
    stage != "ready" && stage != "failed" && busy
}

/// What Save video… and Export as ZIP… offer to save.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ExportKind {
    Video,
    Zip,
}

/// Why a take cannot be saved or exported yet, as the sentence the user
/// sees, or `None` when it can. A video needs only a sealed MP4 (Stop has
/// finished writing it); a ZIP also waits for processing, because its AREC
/// and screenshots are still being written until then.
pub(super) fn export_refusal(kind: ExportKind, dir: &Path, busy: bool) -> Option<String> {
    match kind {
        ExportKind::Video => {
            if !dir.join("recording.mp4").is_file() {
                return Some(format!(
                    "This recording's video is no longer on this {}",
                    super::DEVICE
                ));
            }
            if !sealed(dir) {
                return Some("Stop the recording first, then save the video".into());
            }
        }
        ExportKind::Zip => {
            if !dir.is_dir() {
                return Some(format!(
                    "That recording is no longer on this {}",
                    super::DEVICE
                ));
            }
            if !sealed(dir) || stage_still_processing(&stage_of(dir), busy) {
                return Some("Wait for this recording to finish processing, then export it".into());
            }
        }
    }
    None
}

fn local_busy<R: Runtime>(app: &AppHandle<R>) -> bool {
    app.state::<super::LocalState>().busy.load(Ordering::SeqCst)
}

/// Asks where to save, starting in Downloads, as a sheet on the window
/// that asked (the library or a viewer). Runs on a blocking thread:
/// the dialog plugin's blocking call must never run on the main thread.
pub(super) fn ask_destination<R: Runtime>(
    app: &AppHandle<R>,
    parent: &WebviewWindow<R>,
    title: String,
    file_name: String,
    filter: String,
    extension: &'static str,
) -> Option<PathBuf> {
    let mut dialog = app
        .dialog()
        .file()
        .set_parent(parent)
        .set_title(title)
        .set_file_name(file_name)
        .add_filter(filter, &[extension]);
    if let Ok(downloads) = app.path().download_dir() {
        dialog = dialog.set_directory(downloads);
    }
    let picked = dialog.blocking_save_file()?.into_path().ok()?;
    Some(export::with_extension(picked, extension))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedFile {
    path: PathBuf,
    bytes: u64,
}

impl SavedFile {
    #[allow(dead_code)]
    pub(super) fn new(path: PathBuf, bytes: u64) -> Self {
        Self { path, bytes }
    }
}

/// "Save video…": the MP4 under a name a person can read, wherever they
/// pick. `name` is the page's suggestion (title and date in their language);
/// it only ever becomes a file name, never a folder. `None` when the user
/// cancelled the dialog.
#[tauri::command]
pub async fn save_local_recording_video(
    app: AppHandle,
    window: WebviewWindow,
    id: String,
    name: String,
) -> Result<Option<SavedFile>, String> {
    let dir = super::directory(&app, &id).map_err(|e| e.to_string())?;
    let src = dir.join("recording.mp4");
    if let Some(reason) = export_refusal(ExportKind::Video, &dir, local_busy(&app)) {
        return Err(reason);
    }
    let stem = export::file_stem(&name, "Clipy recording");
    tauri::async_runtime::spawn_blocking(move || -> Result<Option<SavedFile>> {
        let Some(dest) = ask_destination(
            &app,
            &window,
            crate::i18n::t("localExport.saveVideoTitle"),
            format!("{stem}.mp4"),
            crate::i18n::t("localExport.videoFilter"),
            "mp4",
        ) else {
            return Ok(None);
        };
        let bytes = export::copy_file(&src, &dest)?;
        tracing::info!(bytes, "local recording video saved");
        Ok(Some(SavedFile { path: dest, bytes }))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| format!("{e:#}"))
}

/// "Export as ZIP…": the whole recording folder (AREC, screenshots,
/// transcript, video) as one archive that unzips into one folder, for
/// someone who wants to hand the recording to their own agent.
#[tauri::command]
pub async fn export_local_recording_zip(
    app: AppHandle,
    window: WebviewWindow,
    id: String,
    name: String,
) -> Result<Option<SavedFile>, String> {
    let dir = super::directory(&app, &id).map_err(|e| e.to_string())?;
    if let Some(reason) = export_refusal(ExportKind::Zip, &dir, local_busy(&app)) {
        return Err(reason);
    }
    let stem = export::file_stem(&name, "Clipy recording");
    tauri::async_runtime::spawn_blocking(move || -> Result<Option<SavedFile>> {
        let Some(dest) = ask_destination(
            &app,
            &window,
            crate::i18n::t("localExport.exportZipTitle"),
            format!("{stem}.zip"),
            crate::i18n::t("localExport.zipFilter"),
            "zip",
        ) else {
            return Ok(None);
        };
        let bytes = export::write_zip(&dir, &dest, &stem)?;
        tracing::info!(bytes, "local recording exported as zip");
        Ok(Some(SavedFile { path: dest, bytes }))
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| format!("{e:#}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn take(stage: Option<&str>, sealed: bool) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("recording.mp4"), b"video").unwrap();
        if sealed {
            std::fs::write(dir.path().join("capture.json"), b"{}").unwrap();
        }
        if let Some(stage) = stage {
            std::fs::write(
                dir.path().join("status.json"),
                json!({ "stage": stage }).to_string(),
            )
            .unwrap();
        }
        dir
    }

    #[test]
    fn a_take_still_recording_cannot_be_saved_or_exported() {
        let dir = take(Some("recording"), false);
        let video = export_refusal(ExportKind::Video, dir.path(), true).unwrap();
        assert!(video.starts_with("Stop the recording first"), "{video}");
        let zip = export_refusal(ExportKind::Zip, dir.path(), true).unwrap();
        assert!(zip.starts_with("Wait for this recording"), "{zip}");
    }

    #[test]
    fn a_sealed_take_saves_its_video_while_the_zip_waits_for_processing() {
        let dir = take(Some("transcribing"), true);
        assert_eq!(export_refusal(ExportKind::Video, dir.path(), true), None);
        assert!(export_refusal(ExportKind::Zip, dir.path(), true).is_some());
    }

    #[test]
    fn a_ready_or_failed_take_exports_both_ways() {
        for stage in ["ready", "failed"] {
            let dir = take(Some(stage), true);
            assert_eq!(export_refusal(ExportKind::Video, dir.path(), true), None);
            assert_eq!(export_refusal(ExportKind::Zip, dir.path(), true), None);
        }
    }

    #[test]
    fn a_take_that_stopped_part_way_exports_once_nothing_is_processing() {
        // Status never reached a final stage, but no job is running for it.
        let dir = take(Some("selecting"), true);
        assert_eq!(export_refusal(ExportKind::Zip, dir.path(), false), None);
        assert!(export_refusal(ExportKind::Zip, dir.path(), true).is_some());
    }

    #[test]
    fn a_take_whose_files_are_gone_is_refused() {
        let dir = take(Some("ready"), true);
        std::fs::remove_file(dir.path().join("recording.mp4")).unwrap();
        let video = export_refusal(ExportKind::Video, dir.path(), false).unwrap();
        assert!(video.contains("no longer on this"), "{video}");
        let gone = dir.path().join("missing");
        let zip = export_refusal(ExportKind::Zip, &gone, false).unwrap();
        assert!(zip.contains("no longer on this"), "{zip}");
    }

    #[test]
    fn a_take_is_sealed_only_once_stop_wrote_its_checkpoint() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("recording.mp4"), b"growing").unwrap();
        assert!(!sealed(dir.path()));
        std::fs::write(dir.path().join("capture.json"), b"{}").unwrap();
        assert!(sealed(dir.path()));
    }

    #[test]
    fn the_preview_joins_word_segments_and_stops_at_a_line() {
        let words =
            json!({"segments": [{"text": "The"}, {"text": " login "}, {"text": "button\nbreaks"}]});
        assert_eq!(preview(&words).as_deref(), Some("The login button breaks"));
        assert_eq!(preview(&json!({"segments": []})), None);
        assert_eq!(preview(&Value::Null), None);
        let long = json!({"segments": [{"text": "word ".repeat(100)}]});
        let text = preview(&long).unwrap();
        assert!(text.ends_with('…'));
        assert!(text.chars().count() <= PREVIEW_CHARS + 1);
    }

    #[test]
    fn search_reads_the_whole_transcript_and_the_moments() {
        let dir = tempfile::tempdir().unwrap();
        // Far past what the row preview shows.
        let early = "word ".repeat(400);
        let transcript = json!({"segments": [
            {"text": early},
            {"text": "then the Checkout button"},
            {"text": "does nothing on Safari"}
        ]});
        std::fs::write(dir.path().join("transcript.json"), transcript.to_string()).unwrap();
        std::fs::write(
            dir.path().join("frames.json"),
            json!([{"frame": "frames/0001.jpg", "reason": "Highlights the console error"}])
                .to_string(),
        )
        .unwrap();
        let text = search_text(dir.path());
        assert!(matches_all_words(&text, "checkout safari"));
        assert!(matches_all_words(&text, "  CONSOLE   error "));
        assert!(!matches_all_words(&text, "checkout chrome"));
        assert!(!matches_all_words(&text, "   "));
        // A word only the row's date holds is left for the page to match.
        assert_eq!(matched_words(&text, "today safari"), vec![1]);
    }

    #[test]
    fn search_folds_case_quotes_and_spacing() {
        assert_eq!(
            normalize_search("  Don\u{2019}t\n  Click \u{201C}Save\u{201D} "),
            "don't click \"save\""
        );
        assert!(matches_all_words(
            &normalize_search("I don't know"),
            "DON\u{2019}T"
        ));
    }

    #[test]
    fn search_of_an_empty_folder_matches_nothing() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(search_text(dir.path()), "");
        assert!(!matches_all_words(&search_text(dir.path()), "anything"));
    }
}
