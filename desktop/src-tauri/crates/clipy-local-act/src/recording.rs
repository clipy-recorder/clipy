//! The run's video. The driver records the main display; what is kept is only
//! the area of the windows the run worked in.
//!
//! The driver also writes one folder per action, with the typed text and
//! pictures in it. Those are deleted after every step.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::json;

use crate::config::find_program;
use crate::desk::Desk;
use crate::event::{Bounds, RecordingScope};
use crate::folder::private_dir;

/// Where the driver writes, inside the run folder.
const RAW: &str = ".recording";

pub(crate) struct Recording {
    pub scope: RecordingScope,
    raw: PathBuf,
    run_dir: PathBuf,
    ffmpeg: Option<PathBuf>,
    screen: (f64, f64),
    /// Left, top, right, bottom of everything the run worked in.
    area: Option<(f64, f64, f64, f64)>,
}

impl Recording {
    /// What can be recorded, or None. With a window to work in, that is its
    /// area or nothing: never the whole display instead.
    pub async fn plan(
        desk: &Desk,
        run_dir: &Path,
        ffmpeg: Option<PathBuf>,
        window: Option<Bounds>,
    ) -> Option<Recording> {
        let screen = desk.screen().await?;
        let ffmpeg = ffmpeg.or_else(|| find_program("ffmpeg"));
        let mut recording = Recording {
            scope: RecordingScope::Display,
            raw: run_dir.join(RAW),
            run_dir: run_dir.to_path_buf(),
            ffmpeg,
            screen,
            area: None,
        };
        if let Some(window) = window {
            recording.scope = RecordingScope::Window;
            recording.add(window);
            // On another display, or nothing to cut the video with.
            recording.area.filter(|_| recording.ffmpeg.is_some())?;
        }
        Some(recording)
    }

    /// Starts it. Returns when the video began, in Unix milliseconds.
    pub async fn start(&self, desk: &Desk) -> Option<i64> {
        private_dir(&self.raw).ok()?;
        let args = json!({"output_dir": self.raw, "record_video": true,
                          "include_accessibility_tree": false});
        desk.client.call("start_recording", args).await.ok()?;
        let session = std::fs::read(self.raw.join("session.json")).ok()?;
        let session: serde_json::Value = serde_json::from_slice(&session).ok()?;
        session["started_at_unix_ms"].as_i64()
    }

    /// The run works here too.
    pub fn add(&mut self, b: Bounds) {
        let (w, h) = self.screen;
        let new = (
            b.x.max(0.0),
            b.y.max(0.0),
            (b.x + b.w).min(w),
            (b.y + b.h).min(h),
        );
        if new.2 - new.0 < 16.0 || new.3 - new.1 < 16.0 {
            return;
        }
        self.area = Some(match self.area {
            None => new,
            Some(a) => (
                a.0.min(new.0),
                a.1.min(new.1),
                a.2.max(new.2),
                a.3.max(new.3),
            ),
        });
    }

    /// Deletes what the driver wrote about single actions.
    pub fn purge(&self) {
        for entry in std::fs::read_dir(&self.raw).into_iter().flatten().flatten() {
            if entry.path().is_dir() {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }

    /// Ends it and cuts it. The raw video goes in any case: when it cannot be
    /// cut down to the window, there is no video.
    pub async fn finish(self, desk: &Desk) -> Option<PathBuf> {
        let stopped = desk.client.call("stop_recording", json!({})).await;
        let raw = self.raw.join("recording.mp4");
        let out = self.run_dir.join("recording.mp4");
        let made = if stopped.is_err() || !raw.is_file() {
            false
        } else if self.scope == RecordingScope::Display {
            std::fs::rename(&raw, &out).is_ok()
        } else {
            self.cut(&raw, &out).await
        };
        let _ = std::fs::remove_dir_all(&self.raw);
        if !made {
            let _ = std::fs::remove_file(&out);
        }
        made.then_some(out)
    }

    async fn cut(&self, raw: &Path, out: &Path) -> bool {
        let (Some(ffmpeg), Some((x1, y1, x2, y2))) = (&self.ffmpeg, self.area) else {
            return false;
        };
        let (w, h) = self.screen;
        // As parts of the picture: a display can have more pixels than points.
        let crop = format!(
            "crop=trunc(iw*{:.6}/2)*2:trunc(ih*{:.6}/2)*2:trunc(iw*{:.6}):trunc(ih*{:.6})",
            (x2 - x1) / w,
            (y2 - y1) / h,
            x1 / w,
            y1 / h
        );
        let run = |codec: &'static [&'static str]| {
            tokio::process::Command::new(ffmpeg)
                .args(["-nostdin", "-v", "error", "-y", "-i"])
                .arg(raw)
                .args(["-vf", &crop, "-an"])
                .args(codec)
                .args(["-pix_fmt", "yuv420p", "-movflags", "+faststart"])
                .arg(out)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .status()
        };
        let fast: &[&str] = &["-c:v", "libx264", "-preset", "veryfast", "-crf", "23"];
        for codec in [fast, &[]] {
            let status = tokio::time::timeout(Duration::from_secs(120), run(codec)).await;
            if matches!(status, Ok(Ok(s)) if s.success()) {
                return true;
            }
        }
        false
    }
}

/// A run that broke off can leave the whole display's video behind.
pub(crate) fn clean_up(runs: &Path) {
    for run in std::fs::read_dir(runs).into_iter().flatten().flatten() {
        let raw = run.path().join(RAW);
        let old = std::fs::metadata(&raw)
            .and_then(|m| m.modified())
            .is_ok_and(|t| t.elapsed().is_ok_and(|age| age > Duration::from_secs(3600)));
        if old {
            let _ = std::fs::remove_dir_all(raw);
        }
    }
}
