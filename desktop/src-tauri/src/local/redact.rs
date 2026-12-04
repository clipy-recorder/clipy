//! Secrets in a take, blacked out before the AREC goes to an agent.
//!
//! The AREC tells the agent to open the frames under `frames/` and quotes the
//! transcript; Claude Code, Codex and Cursor then send both to their model
//! provider. So after frames are extracted and before the final AREC is
//! written:
//!
//! - each frame's text is read on this Mac (Vision, `frame_secrets.m`), the
//!   `clipy-local-redact` rules pick the lines that hold an API key, token,
//!   private key or password, and those boxes are filled with black in the
//!   JPEG itself (the file is replaced, so no unredacted copy is left beside
//!   it);
//! - the transcript's segments get `[redacted: API key]` in place of a match;
//! - `redactions.json` records what was done, and the AREC's capture gaps say
//!   so, including that `recording.mp4` is not redacted.
//!
//! On by default; Settings → "Black out secrets" turns it off. Windows has no
//! text recognition here yet: its frames are left as they are and the AREC
//! says they were not checked. The transcript is redacted on every platform.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use clipy_local_redact::{FrameReport, Report, SecretKind, REPORT_FILE};
use serde_json::Value;

/// Settings-store key. Absent means on.
pub(crate) const REDACT_SECRETS_KEY: &str = "redact_secrets";

/// The setting, mirrored here so the processing thread (which has no app
/// handle in `complete`) and every AREC write read the same value. Set at
/// launch and whenever Settings changes it.
static ENABLED: AtomicBool = AtomicBool::new(true);

pub(crate) fn enabled() -> bool {
    ENABLED.load(Ordering::SeqCst)
}

pub(crate) fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::SeqCst);
}

/// Reads the stored setting into [`enabled`]. Called once at launch.
pub(crate) fn sync_from_store<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
    use tauri_plugin_store::StoreExt;
    let on = app
        .store(crate::commands::SETTINGS_STORE)
        .ok()
        .and_then(|store| store.get(REDACT_SECRETS_KEY))
        .and_then(|value| value.as_bool())
        .unwrap_or(true);
    set_enabled(on);
}

/// The take's report, if redaction ran for it.
pub(crate) fn read_report(dir: &Path) -> Option<Report> {
    let bytes = std::fs::read(dir.join(REPORT_FILE)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn update_report(dir: &Path, change: impl FnOnce(&mut Report)) {
    let mut report = read_report(dir).unwrap_or_default();
    change(&mut report);
    let path = dir.join(REPORT_FILE);
    let temp = dir.join(format!("{REPORT_FILE}.tmp"));
    let saved = serde_json::to_vec_pretty(&report)
        .ok()
        .is_some_and(|bytes| {
            std::fs::write(&temp, bytes).is_ok() && std::fs::rename(&temp, &path).is_ok()
        });
    if !saved {
        tracing::warn!("could not save the take's redaction report");
    }
}

/// What [`clipy_local_redact::redact_text`] leaves in place of a secret.
const MARK: &str = "[redacted: ";

/// Replaces secrets in each segment's `text`. Returns how many were replaced
/// by this call. The report's count is the number of marks in the whole
/// transcript, so running this again (after narration is merged, or on a
/// retry) never counts a secret twice.
pub(crate) fn redact_transcript(dir: &Path, segments: &mut [Value]) -> usize {
    if !enabled() {
        return 0;
    }
    let mut count = 0;
    let mut kinds: Vec<SecretKind> = Vec::new();
    for segment in segments.iter_mut() {
        let Some(text) = segment.get("text").and_then(Value::as_str) else {
            continue;
        };
        let found = clipy_local_redact::find_secrets(text);
        if found.is_empty() {
            continue;
        }
        kinds.extend(found.iter().map(|f| f.kind));
        let (redacted, replaced) = clipy_local_redact::redact_text(text);
        count += replaced;
        segment["text"] = Value::String(redacted);
    }
    if count > 0 {
        tracing::info!(count, "transcript secrets replaced before the AREC");
        let total = segments
            .iter()
            .filter_map(|s| s.get("text").and_then(Value::as_str))
            .map(|text| text.matches(MARK).count())
            .sum();
        update_report(dir, |report| {
            report.transcript_redactions = total;
            for kind in kinds {
                if !report.transcript_kinds.contains(&kind) {
                    report.transcript_kinds.push(kind);
                }
            }
            report.transcript_kinds.sort_by_key(|k| k.label());
        });
    }
    count
}

/// One transcript line as the AREC prints it: redacted when the setting is
/// on, for text that reached the AREC without passing through
/// [`redact_transcript`] (live transcription while a take is Preparing).
pub(crate) fn transcript_line(text: &str) -> String {
    if enabled() {
        clipy_local_redact::redact_text(text).0
    } else {
        text.to_string()
    }
}

/// Seconds Vision may spend on one frame before it is reported as unchecked.
#[cfg(target_os = "macos")]
const FRAME_TIMEOUT_SECONDS: f64 = 15.0;

/// Blacks out secrets in each extracted frame (`frames` as `frames.json`
/// lists them, paths relative to `dir`) and records the result. Never fails
/// the take: a frame that cannot be read is kept and named in the AREC as
/// unchecked.
pub(crate) fn redact_frames(dir: &Path, frames: &[Value]) {
    if !enabled() || frames.is_empty() {
        return;
    }
    let paths: Vec<&str> = frames.iter().filter_map(|f| f["frame"].as_str()).collect();
    let (scanned, redacted, failed, unscanned) = scan(dir, &paths);
    update_report(dir, |report| {
        report.frames_scanned = scanned;
        report.frames = redacted;
        report.frames_failed = failed;
        report.frames_unscanned = unscanned;
    });
}

#[cfg(target_os = "macos")]
fn scan(dir: &Path, paths: &[&str]) -> (usize, Vec<FrameReport>, Vec<String>, Option<String>) {
    let started = std::time::Instant::now();
    let mut scanned = 0;
    let mut redacted = Vec::new();
    let mut failed = Vec::new();
    for relative in paths {
        match redact_one(&dir.join(relative)) {
            Ok(None) => scanned += 1,
            Ok(Some((regions, kinds))) => {
                scanned += 1;
                redacted.push(FrameReport {
                    frame: relative.to_string(),
                    regions,
                    kinds,
                });
            }
            Err(reason) => {
                tracing::warn!(frame = relative, reason, "frame not checked for secrets");
                failed.push(format!("{relative}: {reason}"));
            }
        }
    }
    tracing::info!(
        frames = paths.len(),
        redacted = redacted.len(),
        ms = started.elapsed().as_millis() as u64,
        "frames checked for secrets on this Mac"
    );
    (scanned, redacted, failed, None)
}

#[cfg(not(target_os = "macos"))]
fn scan(_dir: &Path, _paths: &[&str]) -> (usize, Vec<FrameReport>, Vec<String>, Option<String>) {
    let reason = if cfg!(target_os = "windows") {
        "text recognition for this is not available on Windows yet"
    } else {
        "text recognition for this is not available on this system"
    };
    (0, Vec::new(), Vec::new(), Some(reason.to_string()))
}

#[cfg(target_os = "macos")]
extern "C" {
    fn clipy_frame_text(
        path: *const std::ffi::c_char,
        timeout_seconds: f64,
    ) -> *mut std::ffi::c_char;
    fn clipy_frame_blackout(
        path: *const std::ffi::c_char,
        regions_json: *const std::ffi::c_char,
    ) -> *mut std::ffi::c_char;
    fn clipy_frame_secrets_free(value: *mut std::ffi::c_char);
}

/// Calls one of `frame_secrets.m`'s functions and parses its owned JSON.
#[cfg(target_os = "macos")]
fn call_native(call: impl FnOnce() -> *mut std::ffi::c_char) -> Result<Value, String> {
    let raw = call();
    if raw.is_null() {
        return Err("no result".into());
    }
    // SAFETY: the native side returns an owned NUL-terminated string from
    // strdup, read once here and freed exactly once.
    let bytes = unsafe { std::ffi::CStr::from_ptr(raw) }.to_bytes().to_vec();
    unsafe { clipy_frame_secrets_free(raw) };
    let value: Value =
        serde_json::from_slice(&bytes).map_err(|_| "unreadable result".to_string())?;
    match value["error"].as_str() {
        Some(reason) => Err(reason.to_string()),
        None => Ok(value),
    }
}

/// `Ok(None)`: read, nothing to black out. `Ok(Some(..))`: blacked out.
#[cfg(target_os = "macos")]
fn redact_one(path: &Path) -> Result<Option<(usize, Vec<SecretKind>)>, String> {
    use std::ffi::CString;
    let c_path = CString::new(path.to_string_lossy().as_bytes()).map_err(|_| "path".to_string())?;
    let read = call_native(|| unsafe { clipy_frame_text(c_path.as_ptr(), FRAME_TIMEOUT_SECONDS) })?;
    let lines: Vec<clipy_local_redact::OcrLine> =
        serde_json::from_value(read["lines"].clone()).map_err(|_| "unreadable text".to_string())?;
    let regions = clipy_local_redact::frame_regions(&lines);
    if regions.is_empty() {
        return Ok(None);
    }
    let rects: Vec<_> = regions.iter().map(|r| r.rect).collect();
    let c_rects = CString::new(serde_json::to_string(&rects).map_err(|_| "regions".to_string())?)
        .map_err(|_| "regions".to_string())?;
    call_native(|| unsafe { clipy_frame_blackout(c_path.as_ptr(), c_rects.as_ptr()) })?;
    let mut kinds: Vec<SecretKind> = regions.iter().map(|r| r.kind).collect();
    kinds.sort_by_key(|k| k.label());
    kinds.dedup();
    Ok(Some((regions.len(), kinds)))
}

/// The AREC's capture-gap lines for this take, when the setting is on and
/// redaction ran.
pub(crate) fn arec_lines(dir: &Path) -> Vec<String> {
    if !enabled() {
        return Vec::new();
    }
    read_report(dir).map(|r| r.arec_lines()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn transcript_secrets_are_replaced_and_recorded() {
        let dir = tempfile::tempdir().unwrap();
        let key = format!("{}{}", "sk-", "Ab3dEf6hIj9kLm2nOp5qRs8tUv1wXy4zAb7cDe0f");
        let mut segments = vec![
            json!({"startMs": 0, "endMs": 900, "text": "here is the bug"}),
            json!({"startMs": 900, "endMs": 2000, "text": format!("my key is {key}")}),
        ];
        assert_eq!(redact_transcript(dir.path(), &mut segments), 1);
        assert_eq!(segments[0]["text"], "here is the bug");
        assert_eq!(segments[1]["text"], "my key is [redacted: API key]");
        let report = read_report(dir.path()).unwrap();
        assert_eq!(report.transcript_redactions, 1);
        assert_eq!(report.transcript_kinds, vec![SecretKind::ApiKey]);
        assert!(arec_lines(dir.path())
            .iter()
            .any(|l| l.contains("in the transcript")));
        // Run again (narration merged, or a retry): nothing counted twice.
        segments.push(json!({"startMs": 2000, "endMs": 2500, "text": "postgres://a:Xy7pQ2rL9@h"}));
        assert_eq!(redact_transcript(dir.path(), &mut segments), 1);
        let report = read_report(dir.path()).unwrap();
        assert_eq!(report.transcript_redactions, 2);
        assert_eq!(
            report.transcript_kinds,
            vec![SecretKind::ApiKey, SecretKind::Password]
        );
    }

    #[test]
    fn a_clean_transcript_writes_no_report() {
        let dir = tempfile::tempdir().unwrap();
        let mut segments = vec![json!({"startMs": 0, "endMs": 900, "text": "nothing secret"})];
        assert_eq!(redact_transcript(dir.path(), &mut segments), 0);
        assert!(read_report(dir.path()).is_none());
        assert!(arec_lines(dir.path()).is_empty());
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn frames_off_macos_are_reported_as_not_checked() {
        let dir = tempfile::tempdir().unwrap();
        redact_frames(dir.path(), &[json!({"frame": "frames/000000001000.jpg"})]);
        let lines = arec_lines(dir.path());
        assert!(
            lines[0].starts_with("Frames were not checked for secrets"),
            "{lines:?}"
        );
        assert!(lines
            .last()
            .unwrap()
            .starts_with("recording.mp4 is not redacted"));
    }
}
