//! Meeting notes in Clipy Local: a recording of a call becomes a transcript
//! of who said what, then notes (summary, decisions, action items) written
//! by the user's own model provider. No bot joins the call.
//!
//! - Settings → Meetings turns it on ([`enabled`]). From then on a local
//!   recording that captures system audio also writes the microphone and the
//!   call as separate tracks ([`tracks`]).
//! - After the recording is processed, [`process`] transcribes each track
//!   with the on-device model, splits the call side into voices
//!   (`clipy_local_stt::diarize`), drops the call heard through the speakers,
//!   and writes `meeting.json`; then it asks the model provider for notes and
//!   writes `meeting-notes.md` next to the AREC.
//! - [`detect`] notices a call app holding the microphone and offers to
//!   record.
//!
//! The pure parts (track format, transcript assembly, the notes prompt and
//! its parsing, links to the transcript, which apps are calls) are in the
//! `clipy-local-meetings` crate.

#[cfg(any(target_os = "macos", target_os = "windows"))]
pub(crate) mod detect;
#[cfg(any(target_os = "macos", target_os = "windows"))]
mod process;
pub(crate) mod tracks;

use std::path::Path;

use clipy_local_meetings::model::{self, Meeting};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Runtime};
use tauri_plugin_store::StoreExt;

use crate::commands::SETTINGS_STORE;

const ENABLED_KEY: &str = "meeting_notes";
const OFFER_KEY: &str = "meeting_offer_on_call";
/// Where the meeting work stands, next to `meeting.json`.
pub(crate) const STATUS_FILE: &str = "meeting-status.json";
/// The call app Clipy saw when the recording started.
pub(crate) const CALL_FILE: &str = "meeting-call.json";
/// Sent to every window when a meeting's files change; the payload is the
/// recording id.
pub(crate) const EVENT_MEETING_UPDATED: &str = "meeting-updated";
/// Sent while the voice models download: `{ fraction, state }`.
pub(crate) const EVENT_VOICES_PROGRESS: &str = "meeting-voices-progress";

/// Held while `meeting.json` is read, changed and written, so a rename in
/// the viewer and the notes arriving from the model never overwrite each
/// other.
pub(crate) static FILE_LOCK: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

/// Meetings being worked on now or waiting their turn. A stage left on disk
/// for a meeting not in here was cut short (Clipy quit or crashed).
static RUNNING: parking_lot::Mutex<Vec<std::path::PathBuf>> = parking_lot::Mutex::new(Vec::new());

/// Marks `dir` as being worked on; false if it already was.
pub(crate) fn mark_running(dir: &Path) -> bool {
    let mut running = RUNNING.lock();
    if running.iter().any(|d| d == dir) {
        return false;
    }
    running.push(dir.to_path_buf());
    true
}

pub(crate) fn mark_done(dir: &Path) {
    RUNNING.lock().retain(|d| d != dir);
}

fn is_running(dir: &Path) -> bool {
    RUNNING.lock().iter().any(|d| d == dir)
}

const INTERRUPTED: &str =
    "Clipy stopped before this meeting was finished. Choose Redo transcript to finish it.";
const NOTES_INTERRUPTED: &str =
    "Clipy stopped while the notes were being written. Choose Write notes to try again.";

/// Meeting notes need the on-device engine and system audio capture, which
/// Clipy Local has on macOS and Windows.
pub(crate) const SUPPORTED: bool = cfg!(any(target_os = "macos", target_os = "windows"));

/// Whether meeting notes are on. Off until the user turns them on: the two
/// extra tracks take about 115 MB per hour each.
pub(crate) fn enabled<R: Runtime>(app: &AppHandle<R>) -> bool {
    SUPPORTED
        && app
            .store(SETTINGS_STORE)
            .ok()
            .and_then(|s| s.get(ENABLED_KEY))
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
}

/// Whether Clipy offers to record when a call starts (meeting notes on).
pub(crate) fn offer_on_call<R: Runtime>(app: &AppHandle<R>) -> bool {
    enabled(app)
        && app
            .store(SETTINGS_STORE)
            .ok()
            .and_then(|s| s.get(OFFER_KEY))
            .and_then(|v| v.as_bool())
            .unwrap_or(true)
}

/// The meeting tracks for a recording about to start, when meeting notes are
/// on and it is a local recording that captures the computer's audio (the
/// call). `file_path` is the recording's MP4 inside its folder.
pub(crate) fn tracks_for_recording<R: Runtime>(
    app: &AppHandle<R>,
    file_path: &Path,
    local: bool,
    include_mic: bool,
    include_system_audio: bool,
) -> Option<tracks::MeetingTracks> {
    if !local || !include_system_audio || !enabled(app) {
        return None;
    }
    let dir = file_path.parent()?;
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    if let Some(app_name) = detect::current_call_app() {
        let _ = std::fs::write(
            dir.join(CALL_FILE),
            serde_json::json!({ "app": app_name }).to_string(),
        );
    }
    let tracks = tracks::MeetingTracks::create(dir, include_mic, true);
    if tracks.is_some() {
        tracing::info!(mic = include_mic, "meeting tracks recording");
    }
    tracks
}

/// Whether a recording folder holds meeting tracks.
pub(crate) fn has_tracks(dir: &Path) -> bool {
    dir.join(clipy_local_meetings::track::SYSTEM_FILE).is_file()
}

/// Starts the meeting work for a processed recording, on its own thread, if
/// the folder holds meeting tracks.
pub(crate) fn after_take<R: Runtime>(app: &AppHandle<R>, dir: &Path) {
    if !has_tracks(dir) {
        return;
    }
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    process::spawn(app.clone(), dir.to_path_buf(), process::Job::Everything);
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let _ = app;
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeetingStatusDto {
    /// `transcribing`, `voices`, `writing`, `ready` or `failed`.
    pub stage: String,
    pub message: String,
}

pub(crate) fn read_status(dir: &Path) -> Option<MeetingStatusDto> {
    std::fs::read(dir.join(STATUS_FILE))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
}

pub(crate) fn read_meeting(dir: &Path) -> Option<Meeting> {
    std::fs::read(dir.join(model::FILE))
        .ok()
        .and_then(|b| Meeting::from_json(&b).ok())
}

/// Writes `meeting.json` (atomically) and the Markdown copy next to it.
pub(crate) fn save_meeting(dir: &Path, meeting: &Meeting) -> anyhow::Result<()> {
    let temp = dir.join(format!("{}.tmp", model::FILE));
    std::fs::write(&temp, meeting.to_json())?;
    std::fs::rename(&temp, dir.join(model::FILE))?;
    let title = crate::local::normalized_title(dir).unwrap_or_else(|| "Meeting".into());
    let markdown = clipy_local_meetings::export::markdown(meeting, &title);
    let temp = dir.join(format!("{}.tmp", model::NOTES_FILE));
    std::fs::write(&temp, markdown)?;
    std::fs::rename(&temp, dir.join(model::NOTES_FILE))?;
    crate::local::link_meeting_notes_in_arec(dir);
    Ok(())
}

pub(crate) fn announce<R: Runtime>(app: &AppHandle<R>, dir: &Path) {
    if let Some(id) = dir.file_name().and_then(|n| n.to_str()) {
        let _ = app.emit(EVENT_MEETING_UPDATED, id);
    }
}

pub(crate) fn write_status<R: Runtime>(app: &AppHandle<R>, dir: &Path, stage: &str, message: &str) {
    let status = MeetingStatusDto {
        stage: stage.into(),
        message: message.into(),
    };
    if let Ok(bytes) = serde_json::to_vec(&status) {
        let _ = std::fs::write(dir.join(STATUS_FILE), bytes);
    }
    announce(app, dir);
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VoicesDto {
    pub installed: bool,
    pub downloading: bool,
    pub size_bytes: u64,
    /// The last download error, if it failed.
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MeetingSettingsDto {
    pub supported: bool,
    pub enabled: bool,
    pub offer_on_call: bool,
    pub voices: Option<VoicesDto>,
    /// The on-device transcription model the tracks will use, if one is ready.
    pub transcription_model: Option<String>,
    /// Who writes the notes ("Ollama (localhost)"), or why nobody can.
    pub notes_writer: Option<String>,
    pub notes_writer_problem: Option<String>,
}

#[tauri::command]
pub fn get_meeting_settings(app: AppHandle) -> MeetingSettingsDto {
    settings_dto(&app)
}

fn settings_dto<R: Runtime>(app: &AppHandle<R>) -> MeetingSettingsDto {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        let (writer, problem) = match process::notes_writer(app) {
            Ok((_, recipient, _)) => (
                Some(format!("{} ({})", recipient.name, recipient.host)),
                None,
            ),
            Err(message) => (None, Some(message)),
        };
        MeetingSettingsDto {
            supported: SUPPORTED,
            enabled: enabled(app),
            offer_on_call: offer_stored(app),
            voices: Some(process::voices_dto()),
            transcription_model: process::transcription_model_label(app),
            notes_writer: writer,
            notes_writer_problem: problem,
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let _ = app;
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    MeetingSettingsDto {
        supported: false,
        enabled: false,
        offer_on_call: false,
        voices: None,
        transcription_model: None,
        notes_writer: None,
        notes_writer_problem: None,
    }
}

fn offer_stored<R: Runtime>(app: &AppHandle<R>) -> bool {
    app.store(SETTINGS_STORE)
        .ok()
        .and_then(|s| s.get(OFFER_KEY))
        .and_then(|v| v.as_bool())
        .unwrap_or(true)
}

/// Turning meeting notes on downloads the voice models (47 MB) in the
/// background; the user agreed to that in the setting's description.
#[tauri::command]
pub fn set_meeting_settings(
    app: AppHandle,
    enabled: bool,
    offer_on_call: bool,
) -> Result<MeetingSettingsDto, String> {
    if enabled && !SUPPORTED {
        return Err("Meeting notes need Clipy Local on macOS or Windows.".into());
    }
    let store = app.store(SETTINGS_STORE).map_err(|e| e.to_string())?;
    store.set(ENABLED_KEY, serde_json::json!(enabled));
    store.set(OFFER_KEY, serde_json::json!(offer_on_call));
    store.save().map_err(|e| e.to_string())?;
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    if enabled {
        process::download_voices_in_background(app.clone());
    }
    Ok(settings_dto(&app))
}

/// A line of the notes as `notes::parse` reads it: the one place that decides
/// which lines are action items, so the viewer and `set_meeting_action_done`
/// always count them the same way.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteLineDto {
    pub text: String,
    /// Its index among the action items, when it is one.
    pub action: Option<usize>,
    pub done: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MeetingDto {
    pub meeting: Option<Meeting>,
    pub status: Option<MeetingStatusDto>,
    /// The notes' lines in order, for matching `meeting.notes.sources[].line`.
    pub note_lines: Vec<NoteLineDto>,
    /// True while this meeting is being worked on or waits its turn.
    pub running: bool,
    pub notes_path: Option<std::path::PathBuf>,
}

fn meeting_dto(dir: &Path) -> Option<MeetingDto> {
    let mut meeting = read_meeting(dir);
    let mut status = read_status(dir);
    if meeting.is_none() && status.is_none() && !has_tracks(dir) {
        return None;
    }
    let running = is_running(dir);
    if !running {
        if let Some(status) = status.as_mut() {
            if matches!(status.stage.as_str(), "transcribing" | "voices" | "writing") {
                status.stage = "failed".into();
                status.message = INTERRUPTED.into();
            }
        }
        if let Some(meeting) = meeting.as_mut() {
            if meeting.notes_state == model::NotesState::Writing {
                meeting.notes_state = model::NotesState::Failed {
                    message: NOTES_INTERRUPTED.into(),
                };
                if status.as_ref().is_some_and(|s| s.message == INTERRUPTED) {
                    status = Some(MeetingStatusDto {
                        stage: "ready".into(),
                        message: String::new(),
                    });
                }
            }
        }
    }
    let note_lines = meeting
        .as_ref()
        .and_then(|m| m.notes.as_ref())
        .map(|n| {
            clipy_local_meetings::notes::parse(&n.markdown)
                .lines
                .into_iter()
                .map(|l| NoteLineDto {
                    text: l.text,
                    action: l.action,
                    done: l.done,
                })
                .collect()
        })
        .unwrap_or_default();
    let notes_path = dir.join(model::NOTES_FILE);
    Some(MeetingDto {
        meeting,
        status,
        note_lines,
        running,
        notes_path: notes_path.is_file().then_some(notes_path),
    })
}

/// The meeting for a local recording, or `None` when it is not one.
#[tauri::command]
pub fn get_meeting(app: AppHandle, id: String) -> Result<Option<MeetingDto>, String> {
    let dir = crate::local::directory(&app, &id).map_err(|e| e.to_string())?;
    Ok(meeting_dto(&dir))
}

/// Names a speaker. The notes are updated to the new name too.
#[tauri::command]
pub fn rename_meeting_speaker(
    app: AppHandle,
    id: String,
    speaker: String,
    name: String,
) -> Result<Option<MeetingDto>, String> {
    let dir = crate::local::directory(&app, &id).map_err(|e| e.to_string())?;
    let _lock = FILE_LOCK.lock();
    let mut meeting = read_meeting(&dir).ok_or("This recording has no meeting transcript.")?;
    if !meeting.rename_everywhere(&speaker, &name) {
        return Err("That speaker is not in this meeting.".into());
    }
    save_meeting(&dir, &meeting).map_err(|e| e.to_string())?;
    announce(&app, &dir);
    Ok(meeting_dto(&dir))
}

/// Ticks or unticks an action item.
#[tauri::command]
pub fn set_meeting_action_done(
    app: AppHandle,
    id: String,
    index: usize,
    done: bool,
) -> Result<Option<MeetingDto>, String> {
    let dir = crate::local::directory(&app, &id).map_err(|e| e.to_string())?;
    let _lock = FILE_LOCK.lock();
    let mut meeting = read_meeting(&dir).ok_or("This recording has no meeting transcript.")?;
    if !meeting.set_action_done(index, done) {
        return Err("That action item is not in the notes.".into());
    }
    save_meeting(&dir, &meeting).map_err(|e| e.to_string())?;
    announce(&app, &dir);
    Ok(meeting_dto(&dir))
}

/// Writes the notes again (after choosing a model, or to get a new draft).
/// `transcript: true` also redoes the transcript from the tracks.
#[tauri::command]
pub fn redo_meeting(app: AppHandle, id: String, transcript: bool) -> Result<(), String> {
    let dir = crate::local::directory(&app, &id).map_err(|e| e.to_string())?;
    if !has_tracks(&dir) {
        return Err("This recording has no meeting tracks.".into());
    }
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        let job = if transcript || read_meeting(&dir).is_none() {
            process::Job::Everything
        } else {
            process::Job::Notes
        };
        if !process::spawn(app, dir, job) {
            return Err("Clipy is already working on this meeting.".into());
        }
        Ok(())
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (app, transcript);
        Err("Meeting notes need Clipy Local on macOS or Windows.".into())
    }
}

/// The notes and transcript as Markdown, for Copy.
#[tauri::command]
pub fn meeting_markdown(app: AppHandle, id: String) -> Result<String, String> {
    let dir = crate::local::directory(&app, &id).map_err(|e| e.to_string())?;
    let meeting = read_meeting(&dir).ok_or("This recording has no meeting transcript.")?;
    let title = crate::local::normalized_title(&dir).unwrap_or_else(|| "Meeting".into());
    Ok(clipy_local_meetings::export::markdown(&meeting, &title))
}

/// The offer to record a call that just started, if one stands.
#[tauri::command]
pub fn get_meeting_offer() -> Option<serde_json::Value> {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        detect::current_offer().and_then(|offer| serde_json::to_value(offer).ok())
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    None
}

/// Record or dismiss the offer made when a call started.
#[tauri::command]
pub fn answer_meeting_offer(app: AppHandle, record: bool) -> Result<(), String> {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        detect::answer(&app, record)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (app, record);
        Err("Meeting notes need Clipy Local on macOS or Windows.".into())
    }
}

/// Starts noticing calls, when meeting notes are on (checked on every look,
/// so turning the setting on or off needs no restart).
pub(crate) fn start_detection(app: &AppHandle) {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    detect::spawn(app.clone());
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let _ = app;
}
