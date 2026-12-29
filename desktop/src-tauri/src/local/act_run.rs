//! A finished run of Do or Guide (`act.rs`) as a Local recording: its video,
//! and each step as a note and a moment with a frame.
//!
//! Nothing of it is uploaded or sent to a model here, in either edition: the
//! video has no sound to transcribe and the moments are the steps
//! themselves. What the run's own model was sent while it worked is written
//! in the recording's data statement.

use super::*;

/// Present in a take that came from a run, with its data statement.
const FILE: &str = "act-run.json";
const BUSY_WAIT: Duration = Duration::from_secs(10 * 60);
const NO_SOUND: &str = "This video has no sound, so there is nothing to transcribe.";

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
struct Stored {
    statement: String,
}

pub(crate) struct Run {
    /// Moved into the recording, so deleting the recording deletes it.
    pub video: PathBuf,
    /// The task as the person said it.
    pub title: String,
    pub summary: String,
    pub notes: Vec<NarrationNote>,
    /// Where the run's data went.
    pub statement: String,
}

pub(super) fn is_one(dir: &Path) -> bool {
    dir.join(FILE).is_file()
}

/// The take's data statement, when it came from a run.
pub(super) fn boundary(dir: &Path) -> Option<String> {
    let stored: Stored = serde_json::from_slice(&std::fs::read(dir.join(FILE)).ok()?).unwrap_or_default();
    Some(format!(
        "This video shows a task Clipy did on this {DEVICE}. The video and its screenshots were saved on this {DEVICE} without being sent anywhere. {} The notes on each step come from the run itself and were not checked by Clipy.",
        stored.statement
    ))
}

/// Adds a run to the Local library and starts its processing. Blocking: call
/// it off the main thread. Returns the recording's id.
pub(crate) fn import<R: Runtime>(app: &AppHandle<R>, run: &Run) -> Result<String> {
    if !run.video.is_file() {
        bail!("the run has no video");
    }
    let id = crate::types::new_recording_id();
    let root = crate::recordings_location::prepare_root(app, crate::recordings_location::LOCAL_FOLDER)?;
    let dir = root.join(&id);
    std::fs::create_dir_all(&dir).context("create the recording's folder")?;
    let added = add(app, &dir, &id, run);
    if added.is_err() && !dir.join("status.json").exists() {
        // Nothing the library would show: leave no empty folder behind, and
        // give the video back.
        let video = dir.join("recording.mp4");
        if video.exists() && !run.video.exists() {
            let _ = move_file(&video, &run.video);
        }
        if !video.exists() {
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
    added.map(|()| id)
}

fn add<R: Runtime>(app: &AppHandle<R>, dir: &Path, id: &str, run: &Run) -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).ok();
    }
    write_json(
        &dir.join(FILE),
        &Stored {
            statement: run.statement.clone(),
        },
    )?;
    let mut notes = run.notes.clone();
    notes.truncate(MAX_AGENT_MARKS);
    save_agent_marks(dir, &notes)?;
    save_agent_details(
        dir,
        &AgentDetails {
            title: Some(run.title.clone()),
            description: Some(run.summary.clone()),
            ..Default::default()
        },
    )?;
    let video = dir.join("recording.mp4");
    move_file(&run.video, &video)?;
    let seconds = native(json!({"op":"duration", "video":video}))?["seconds"]
        .as_f64()
        .filter(|seconds| *seconds > 0.0)
        .context("the run's video could not be read")?;
    finish(
        dir,
        &crate::types::RecordingMetadata {
            recording_id: id.to_string(),
            bytes: std::fs::metadata(&video)?.len(),
            file_path: video,
            duration_ms: (seconds * 1000.0) as u64,
        },
    )?;
    // One recording is processed at a time. A person can be recording or
    // waiting for one: this can wait for them.
    let deadline = std::time::Instant::now() + BUSY_WAIT;
    while app.state::<LocalState>().busy.load(Ordering::SeqCst) && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(500));
    }
    if let Err(error) = start(app, dir.to_path_buf(), false) {
        // Saved, and in the library with its Retry button.
        status(app, dir, "failed", "Its steps were not added yet. Choose Retry to add them.")?;
        tracing::warn!("a run's recording was not processed: {error:#}");
    }
    Ok(())
}

/// A rename, or a copy and a delete across drives.
fn move_file(from: &Path, to: &Path) -> Result<()> {
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    std::fs::copy(from, to).context("copy the run's video")?;
    std::fs::remove_file(from).ok();
    Ok(())
}

/// The processing of a run's take: its steps become the transcript's notes
/// and the moments. No request is made.
pub(super) fn process<R: Runtime>(app: &AppHandle<R>, dir: &Path, cancel: &AtomicBool) -> Result<()> {
    status(app, dir, "extracting", "Extracting frames locally")?;
    let metadata: Value = serde_json::from_slice(&std::fs::read(dir.join("metadata.json"))?)?;
    let duration = metadata["duration_ms"].as_u64().unwrap_or_default();
    std::fs::create_dir_all(dir.join("frames"))?;
    let notes = read_agent_marks(dir);
    let mut transcript = Transcript {
        gaps: vec![NO_SOUND.to_string()],
        through_ms: duration,
        ..Transcript::default()
    };
    merge_narration(&mut transcript, &notes, duration);
    write_json(&dir.join("transcript.json"), &transcript)?;
    let mut moments = narration_moments(&notes, &[], duration);
    if moments.is_empty() {
        moments = overview_moments(duration);
    }
    write_json(&dir.join("moments.json"), &moments)?;
    complete(dir, &metadata, &transcript, &Value::Null, moments, cancel, true)?;
    write_status(app, dir, "ready", "Saved with its steps on this computer", false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_says_where_its_data_went_and_an_ordinary_take_does_not() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!is_one(dir.path()));
        assert_eq!(boundary(dir.path()), None);
        write_json(
            &dir.path().join(FILE),
            &Stored {
                statement: "Text went to Somewhere.".into(),
            },
        )
        .unwrap();
        assert!(is_one(dir.path()));
        let statement = boundary(dir.path()).unwrap();
        assert!(statement.contains("without being sent anywhere"));
        assert!(statement.contains("Text went to Somewhere."));
        assert!(statement.contains("not checked by Clipy"));
        assert_eq!(evidence_boundary(dir.path()), statement);
    }
}
