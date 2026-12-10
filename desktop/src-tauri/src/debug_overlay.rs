//! Advanced mode's debug overlay: live recorder numbers, drawn into the take.
//!
//! When support asks someone to show a problem with Clipy itself, a video of
//! the problem says what the user saw, not what the recorder saw. With
//! Settings → Advanced → "Show a debug overlay in recordings" on, a small
//! panel sits in the top-right corner of the recorded area for the whole
//! take and is recorded with it. It reads, once a second:
//!
//! - the app version, OS, recording id, mode and what is being recorded;
//! - new screen frames per second, how long ago the last one arrived, and
//!   frames that arrived but could not be encoded;
//! - microphone and system audio chunks per second, whether the mic opened
//!   and whether it is muted;
//! - bytes on disk, bytes the server acknowledged, the backlog, and whether
//!   the upload is backed up or failed;
//! - the app's memory and CPU, read the same way as the once-a-minute
//!   `recording_health` sample.
//!
//! Problems are flagged in colour (`warnings`): no screen frame at all
//! after a few seconds, frames that could not be encoded, a microphone that
//! was asked for but did not open or stopped delivering, and an upload that
//! is backed up or failed. A still
//! screen is not a problem: ScreenCaptureKit sends a frame only when
//! something changes, so a quiet desktop shows few new frames a second.
//!
//! Rules this keeps:
//! - Off unless the user turned it on, and never during a window-only Mac
//!   take (it would sit over the screen without being in the recording).
//! - Its own tokio task on a one-second timer, sharing no lock with the
//!   pump: it reads atomics (`PumpSnapshot`), the controller's state, the
//!   uploader's progress and the file's length. OS reads run on a blocking
//!   thread every other second.
//! - Numbers, the recording id and the app's own facts only: no window
//!   titles, paths, app names, words or anything from the screen.
//! - English on purpose: it is a readout for support, like the app log, and
//!   its labels are the same in every recording whatever the app's language.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, Runtime, WebviewUrl, WebviewWindowBuilder};
use tokio::task::JoinHandle;

use crate::capture_health::UploadHealth;
use crate::recording::PauseState;
use crate::types::{RecordingId, RecordingPhase, RecordingStateDto, SourceHighlightRectDto};

pub(crate) const LABEL: &str = "debug-overlay";
const EVENT_STATS: &str = "debug-overlay:stats";
const WIDTH: f64 = 340.0;
const HEIGHT: f64 = 300.0;
/// Inside the recorded area, clear of its edge.
const MARGIN: f64 = 16.0;
const TICK: Duration = Duration::from_secs(1);
/// Memory and CPU every other tick: they move slowly and cost syscalls.
const RESOURCE_TICKS: u32 = 2;
/// How long a take may run with no screen frame at all before it is
/// flagged. The Mac start path stops a take with none after 3 s anyway.
const NO_FRAMES_AFTER_MS: u64 = 3_000;
/// Ticks without a microphone chunk before the mic is flagged.
const MIC_STALLED_TICKS: u32 = 3;

/// What the capture pump has counted so far, read from its atomics.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PumpSnapshot {
    /// Real captured frames that reached the encoder (not repeats).
    pub source_video_frames: u64,
    /// Frames that arrived but could not be converted or encoded.
    pub rejected_source_frames: u64,
    /// When the last real frame arrived, in ms since the pump started.
    pub last_source_frame_ms: Option<u64>,
    pub mic_chunks: u64,
    /// System audio on macOS, loopback on Windows and Linux.
    pub system_audio_chunks: u64,
}

/// What stays the same for the whole take.
#[derive(Clone, Debug, PartialEq)]
pub struct TakeInfo {
    /// `instant` (uploads) or `local`.
    pub mode: &'static str,
    /// `display`, `window`, `area` or `camera`.
    pub source: &'static str,
    pub width: u32,
    pub height: u32,
    pub target_fps: u32,
    pub mic: bool,
    pub system_audio: bool,
}

impl TakeInfo {
    pub fn new(
        mode: crate::types::RecordingMode,
        source: Option<&crate::types::CaptureSourceDto>,
        width: u32,
        height: u32,
        target_fps: u32,
        audio: &crate::types::AudioOptionsDto,
    ) -> Self {
        use crate::types::CaptureSourceDto;
        Self {
            mode: match mode {
                crate::types::RecordingMode::Local => "local",
                _ => "instant",
            },
            source: match source {
                Some(CaptureSourceDto::Window { .. }) => "window",
                Some(CaptureSourceDto::Area { .. }) => "area",
                Some(CaptureSourceDto::Camera { .. }) => "camera",
                _ => "display",
            },
            width,
            height,
            target_fps,
            mic: audio.include_mic,
            system_audio: audio.include_system_audio,
        }
    }

    /// A camera-only take records the camera, not the screen, so an overlay
    /// on the screen would never be in it.
    fn draws_into_take(&self) -> bool {
        self.source != "camera"
    }
}

/// One update of the overlay, as the page receives it.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OverlayStats {
    pub version: String,
    pub os: String,
    pub recording_id: String,
    pub elapsed_ms: u64,
    pub paused: bool,
    pub mode: &'static str,
    pub source: &'static str,
    pub width: u32,
    pub height: u32,
    pub target_fps: u32,
    /// New screen frames a second over the last tick.
    pub frames_per_sec: Option<f64>,
    pub source_frames: u64,
    pub rejected_frames: u64,
    /// How long ago the last new screen frame arrived.
    pub last_frame_ago_ms: Option<u64>,
    /// The take asked for the microphone.
    pub mic: bool,
    /// A microphone is open for the take (Windows carries on without one
    /// that failed to open).
    pub mic_open: bool,
    pub mic_muted: bool,
    pub mic_chunks_per_sec: Option<f64>,
    pub system_audio: bool,
    pub system_audio_chunks_per_sec: Option<f64>,
    pub recorded_bytes: Option<u64>,
    pub uploaded_bytes: Option<u64>,
    pub backlog_bytes: Option<u64>,
    /// `none` (a local take), `ok`, `backpressure` or `failed`.
    pub upload: &'static str,
    pub memory_mb: Option<f64>,
    pub cpu_percent: Option<f64>,
    /// Codes the page shows in colour; see `warnings`.
    pub warnings: Vec<&'static str>,
}

/// What a tick reads besides the fixed take info.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Reading {
    elapsed_ms: u64,
    paused: bool,
    mic_open: bool,
    mic_muted: bool,
    /// Milliseconds since the pump started.
    pump_ms: u64,
    pump: PumpSnapshot,
    recorded_bytes: Option<u64>,
    upload: Option<UploadHealth>,
    memory_mb: Option<f64>,
    cpu_percent: Option<f64>,
}

/// The previous tick, for rates and stalls.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Previous {
    at_ms: u64,
    pump: PumpSnapshot,
    /// Ticks in a row, while recording, with no new microphone chunk.
    mic_stalled_ticks: u32,
}

fn per_second(now: u64, before: u64, elapsed_ms: u64) -> Option<f64> {
    if elapsed_ms == 0 {
        return None;
    }
    let rate = now.saturating_sub(before) as f64 * 1_000.0 / elapsed_ms as f64;
    Some((rate * 10.0).round() / 10.0)
}

/// Which problems to flag, as codes the page knows.
fn warnings(take: &TakeInfo, reading: &Reading, mic_stalled_ticks: u32) -> Vec<&'static str> {
    let mut found = Vec::new();
    if !reading.paused
        && reading.pump.source_video_frames == 0
        && reading.elapsed_ms >= NO_FRAMES_AFTER_MS
    {
        found.push("noFrames");
    }
    if reading.pump.rejected_source_frames > 0 {
        found.push("rejectedFrames");
    }
    if take.mic && !reading.mic_open {
        found.push("micNotOpen");
    } else if take.mic && !reading.paused && mic_stalled_ticks >= MIC_STALLED_TICKS {
        found.push("micStalled");
    }
    match reading.upload {
        Some(upload) if upload.failed => found.push("uploadFailed"),
        Some(upload) if upload.backpressure => found.push("uploadBackedUp"),
        _ => {}
    }
    found
}

/// Builds one update and the state the next tick compares against.
fn build(
    take: &TakeInfo,
    fixed: &(String, String, String),
    reading: Reading,
    previous: Option<Previous>,
) -> (OverlayStats, Previous) {
    let window_ms = previous.map(|p| reading.pump_ms.saturating_sub(p.at_ms));
    let rate = |now: u64, before: fn(&PumpSnapshot) -> u64| {
        previous.and_then(|p| per_second(now, before(&p.pump), window_ms.unwrap_or(0)))
    };
    let frames_per_sec = rate(reading.pump.source_video_frames, |p| p.source_video_frames);
    let mic_chunks_per_sec = rate(reading.pump.mic_chunks, |p| p.mic_chunks);
    let system_audio_chunks_per_sec =
        rate(reading.pump.system_audio_chunks, |p| p.system_audio_chunks);

    let mic_stalled_ticks = match previous {
        Some(p) if !reading.paused && reading.pump.mic_chunks == p.pump.mic_chunks => {
            p.mic_stalled_ticks + 1
        }
        _ => 0,
    };

    let upload = match reading.upload {
        None => "none",
        Some(upload) if upload.failed => "failed",
        Some(upload) if upload.backpressure => "backpressure",
        Some(_) => "ok",
    };
    let backlog_bytes = match (reading.recorded_bytes, reading.upload) {
        (Some(recorded), Some(upload)) => Some(recorded.saturating_sub(upload.bytes_uploaded)),
        _ => None,
    };

    let stats = OverlayStats {
        version: fixed.0.clone(),
        os: fixed.1.clone(),
        recording_id: fixed.2.clone(),
        elapsed_ms: reading.elapsed_ms,
        paused: reading.paused,
        mode: take.mode,
        source: take.source,
        width: take.width,
        height: take.height,
        target_fps: take.target_fps,
        frames_per_sec,
        source_frames: reading.pump.source_video_frames,
        rejected_frames: reading.pump.rejected_source_frames,
        last_frame_ago_ms: reading
            .pump
            .last_source_frame_ms
            .map(|at| reading.pump_ms.saturating_sub(at)),
        mic: take.mic,
        mic_open: reading.mic_open,
        mic_muted: reading.mic_muted,
        mic_chunks_per_sec,
        system_audio: take.system_audio,
        system_audio_chunks_per_sec,
        recorded_bytes: reading.recorded_bytes,
        uploaded_bytes: reading.upload.map(|u| u.bytes_uploaded),
        backlog_bytes,
        upload,
        memory_mb: reading.memory_mb,
        cpu_percent: reading.cpu_percent,
        warnings: warnings(take, &reading, mic_stalled_ticks),
    };
    let next = Previous {
        at_ms: reading.pump_ms,
        pump: reading.pump,
        mic_stalled_ticks,
    };
    (stats, next)
}

/// What a tick should do for this take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tick {
    Show {
        paused: bool,
        mic_open: bool,
        mic_muted: bool,
    },
    Wait,
    End,
}

fn tick_for(state: &RecordingStateDto, recording_id: &str) -> Tick {
    if state.recording_id.as_deref() != Some(recording_id) {
        return Tick::End;
    }
    let show = |paused| Tick::Show {
        paused,
        mic_open: state.mic_active,
        mic_muted: state.mic_muted,
    };
    match state.phase {
        RecordingPhase::Recording => show(false),
        RecordingPhase::Paused => show(true),
        RecordingPhase::Countdown => Tick::Wait,
        _ => Tick::End,
    }
}

/// The recorded area the dock was last laid out for, in logical points.
/// The overlay sits in its top-right corner; `None` means the primary
/// display.
static SOURCE_RECT: Mutex<Option<SourceHighlightRectDto>> = parking_lot::const_mutex(None);

/// Called with the rect the recording controls are laid out for, which
/// the recorder sends for every take before it starts.
pub(crate) fn remember_source_rect(rect: Option<SourceHighlightRectDto>) {
    *SOURCE_RECT.lock() = rect.filter(|r| r.width >= 2.0 && r.height >= 2.0);
}

/// Top-left of the overlay for a recorded area: its top-right corner, or
/// its top-left when the area is narrower than the overlay.
fn place_in(rect: SourceHighlightRectDto) -> (f64, f64) {
    let x = if rect.width >= WIDTH + 2.0 * MARGIN {
        rect.x + rect.width - WIDTH - MARGIN
    } else {
        rect.x
    };
    let y = if rect.height >= HEIGHT + 2.0 * MARGIN {
        rect.y + MARGIN
    } else {
        rect.y
    };
    (x, y)
}

/// Start the overlay for a take. Ends by itself, hiding the window, on the
/// first tick after the take leaves Recording/Paused.
#[allow(clippy::too_many_arguments)]
pub fn spawn<R: Runtime>(
    app: AppHandle<R>,
    recording_id: RecordingId,
    state: Arc<Mutex<RecordingStateDto>>,
    pause: Arc<PauseState>,
    started_at: Instant,
    file_path: PathBuf,
    upload: Option<Arc<dyn Fn() -> UploadHealth + Send + Sync>>,
    pump: Arc<dyn Fn() -> PumpSnapshot + Send + Sync>,
    take: TakeInfo,
) -> JoinHandle<()> {
    if !take.draws_into_take() {
        return tokio::spawn(async {});
    }
    let rect = *SOURCE_RECT.lock();
    let os = format!(
        "{} {}",
        crate::capture_health::upload_source_platform(),
        crate::capture_health::reported_os_version().unwrap_or_default()
    )
    .trim()
    .to_string();
    let fixed = (
        app.package_info().version.to_string(),
        os,
        recording_id.to_string(),
    );
    tracing::info!(
        source = take.source,
        mode = take.mode,
        "debug overlay on for this take"
    );
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut previous: Option<Previous> = None;
        let mut shown = false;
        let mut ticks = 0u32;
        let mut previous_cpu: Option<(Instant, Duration)> = None;
        let mut resources: (Option<f64>, Option<f64>) = (None, None);
        loop {
            tick.tick().await;
            let now = {
                let state = state.lock();
                tick_for(&state, &recording_id)
            };
            let (paused, mic_open, mic_muted) = match now {
                Tick::Show {
                    paused,
                    mic_open,
                    mic_muted,
                } => (paused, mic_open, mic_muted),
                Tick::Wait => continue,
                Tick::End => break,
            };
            if !shown {
                shown = true;
                if let Err(error) = show(&app, rect) {
                    tracing::warn!("debug overlay not shown: {error}");
                }
            }
            if ticks.is_multiple_of(RESOURCE_TICKS) {
                let snapshot = tokio::task::spawn_blocking(crate::recording_health::read_resources)
                    .await
                    .unwrap_or_default();
                let read_at = Instant::now();
                let cpu = crate::recording_health::cpu_percent(
                    previous_cpu,
                    (read_at, snapshot.process_cpu_time),
                );
                if let Some(cpu_time) = snapshot.process_cpu_time {
                    previous_cpu = Some((read_at, cpu_time));
                }
                resources = (
                    snapshot
                        .process_memory_bytes
                        .map(|b| (b as f64 / (1024.0 * 1024.0)).round()),
                    cpu.or(resources.1),
                );
            }
            ticks = ticks.wrapping_add(1);

            let reading = Reading {
                elapsed_ms: pause.effective_elapsed_us(&started_at) / 1_000,
                paused,
                mic_open,
                mic_muted,
                pump_ms: u64::try_from(started_at.elapsed().as_millis()).unwrap_or(u64::MAX),
                pump: pump(),
                recorded_bytes: tokio::fs::metadata(&file_path).await.ok().map(|m| m.len()),
                upload: upload.as_ref().map(|read| read()),
                memory_mb: resources.0,
                cpu_percent: resources.1,
            };
            let (stats, next) = build(&take, &fixed, reading, previous);
            previous = Some(next);
            let _ = app.emit_to(LABEL, EVENT_STATS, &stats);
        }
        hide(&app);
    })
}

fn show<R: Runtime>(
    app: &AppHandle<R>,
    rect: Option<SourceHighlightRectDto>,
) -> Result<(), String> {
    if app.get_webview_window(LABEL).is_none() {
        WebviewWindowBuilder::new(
            app,
            LABEL,
            WebviewUrl::App("index.html#debug-overlay".into()),
        )
        .title("Clipy debug overlay")
        .inner_size(WIDTH, HEIGHT)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .focused(false)
        .focusable(false)
        .visible(false)
        .build()
        .map_err(|e| format!("create debug overlay: {e}"))?;
    }
    crate::commands::run_on_main_thread_result(app, "show debug overlay", move |app| {
        use tauri::{LogicalPosition, LogicalSize};
        let window = app
            .get_webview_window(LABEL)
            .ok_or_else(|| "debug overlay missing".to_string())?;
        // The Flare window covers exactly the recorded area on every
        // platform while the take owns it, so it is the best guide (and
        // the only one for takes Home did not start: Talk, agents). Placed
        // in physical pixels at that window's scale, so a display with
        // another scale than the overlay's last one still lines up.
        if let Some((position, size, scale)) = recorded_area(&app) {
            let scale = scale.max(f64::MIN_POSITIVE);
            let (x, y) = place_in(SourceHighlightRectDto {
                x: f64::from(position.x) / scale,
                y: f64::from(position.y) / scale,
                width: f64::from(size.width) / scale,
                height: f64::from(size.height) / scale,
            });
            window
                .set_position(tauri::PhysicalPosition::new(
                    (x * scale).round() as i32,
                    (y * scale).round() as i32,
                ))
                .map_err(|e| format!("debug overlay position: {e}"))?;
            window
                .set_size(tauri::PhysicalSize::new(
                    (WIDTH * scale).round() as u32,
                    (HEIGHT * scale).round() as u32,
                ))
                .map_err(|e| format!("debug overlay size: {e}"))?;
            return finish_show(&window);
        }
        let (x, y) = match rect {
            Some(rect) => place_in(rect),
            None => {
                let monitor = window
                    .primary_monitor()
                    .ok()
                    .flatten()
                    .ok_or_else(|| "no display for the debug overlay".to_string())?;
                let scale = monitor.scale_factor().max(f64::MIN_POSITIVE);
                place_in(SourceHighlightRectDto {
                    x: f64::from(monitor.position().x) / scale,
                    y: f64::from(monitor.position().y) / scale,
                    width: f64::from(monitor.size().width) / scale,
                    height: f64::from(monitor.size().height) / scale,
                })
            }
        };
        window
            .set_size(LogicalSize::new(WIDTH, HEIGHT))
            .map_err(|e| format!("debug overlay size: {e}"))?;
        window
            .set_position(LogicalPosition::new(x.round(), y.round()))
            .map_err(|e| format!("debug overlay position: {e}"))?;
        finish_show(&window)
    })
}

/// The recorded area, from the Flare window the take placed over it, in
/// physical pixels with that window's scale. None when no take owns it
/// (Linux without a compositor, a take that keeps Flare off).
/// Position and size in physical pixels, and the scale they were read at.
type PhysicalFrame = (tauri::PhysicalPosition<i32>, tauri::PhysicalSize<u32>, f64);

fn recorded_area<R: Runtime>(app: &AppHandle<R>) -> Option<PhysicalFrame> {
    if !crate::commands::recording_owns_cursor_trail() {
        return None;
    }
    let trail = app.get_webview_window("cursor-trail")?;
    if !trail.is_visible().unwrap_or(false) {
        return None;
    }
    let size = trail.outer_size().ok()?;
    if size.width < 2 || size.height < 2 {
        return None;
    }
    Some((
        trail.outer_position().ok()?,
        size,
        trail.scale_factor().ok()?,
    ))
}

fn finish_show<R: Runtime>(window: &tauri::WebviewWindow<R>) -> Result<(), String> {
    window.set_focusable(false).map_err(|e| e.to_string())?;
    // X11 click-through is not built; the overlay stays clickable there.
    if let Err(error) = crate::cursor_track::set_ignore_cursor_events(window, true) {
        tracing::debug!("debug overlay stays clickable: {error}");
    }
    window
        .set_always_on_top(true)
        .map_err(|e| format!("debug overlay always-on-top: {e}"))?;
    #[cfg(target_os = "macos")]
    if let Ok(ns_window) = window.ns_window() {
        // SAFETY: the live Tauri window owns this NSWindow, and AppKit
        // is called on the main thread.
        unsafe {
            crate::annotation::join_all_spaces_including_fullscreen(ns_window);
            crate::capture_visibility::apply_sharing(
                ns_window,
                crate::capture_visibility::Surface::DebugOverlay,
            );
        }
    }
    #[cfg(target_os = "windows")]
    crate::capture_visibility::apply_affinity(
        window,
        crate::capture_visibility::Surface::DebugOverlay,
    );
    window
        .show()
        .map_err(|e| format!("debug overlay show: {e}"))?;
    Ok(())
}

fn hide<R: Runtime>(app: &AppHandle<R>) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Some(window) = handle.get_webview_window(LABEL) {
            let _ = window.hide();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn take() -> TakeInfo {
        TakeInfo {
            mode: "instant",
            source: "display",
            width: 1920,
            height: 1080,
            target_fps: 30,
            mic: true,
            system_audio: true,
        }
    }

    #[test]
    fn a_camera_only_take_gets_no_overlay() {
        assert!(take().draws_into_take());
        assert!(TakeInfo {
            source: "area",
            ..take()
        }
        .draws_into_take());
        assert!(!TakeInfo {
            source: "camera",
            ..take()
        }
        .draws_into_take());
    }

    fn fixed() -> (String, String, String) {
        ("1.2.3".into(), "mac 15.2".into(), "rec-1".into())
    }

    fn reading(pump_ms: u64, frames: u64, mic: u64) -> Reading {
        Reading {
            elapsed_ms: pump_ms,
            pump_ms,
            pump: PumpSnapshot {
                source_video_frames: frames,
                last_source_frame_ms: (frames > 0).then_some(pump_ms),
                mic_chunks: mic,
                system_audio_chunks: mic,
                ..PumpSnapshot::default()
            },
            mic_open: true,
            recorded_bytes: Some(5_000),
            upload: Some(UploadHealth {
                bytes_uploaded: 4_000,
                backpressure: false,
                failed: false,
            }),
            ..Reading::default()
        }
    }

    #[test]
    fn rates_come_from_the_previous_tick() {
        let (first, previous) = build(&take(), &fixed(), reading(1_000, 30, 50), None);
        assert_eq!(first.frames_per_sec, None);
        let (second, _) = build(&take(), &fixed(), reading(2_000, 60, 100), Some(previous));
        assert_eq!(second.frames_per_sec, Some(30.0));
        assert_eq!(second.mic_chunks_per_sec, Some(50.0));
        assert_eq!(second.system_audio_chunks_per_sec, Some(50.0));
        assert_eq!(second.backlog_bytes, Some(1_000));
        assert_eq!(second.upload, "ok");
        assert!(second.warnings.is_empty());
    }

    #[test]
    fn a_take_with_no_frame_is_flagged_after_a_few_seconds() {
        let (early, _) = build(&take(), &fixed(), reading(2_000, 0, 10), None);
        assert!(!early.warnings.contains(&"noFrames"));
        let (late, _) = build(&take(), &fixed(), reading(3_000, 0, 10), None);
        assert!(late.warnings.contains(&"noFrames"));
        let paused = Reading {
            paused: true,
            ..reading(3_000, 0, 10)
        };
        let (paused, _) = build(&take(), &fixed(), paused, None);
        assert!(!paused.warnings.contains(&"noFrames"));
    }

    #[test]
    fn a_still_screen_is_not_a_problem() {
        let (_, previous) = build(&take(), &fixed(), reading(1_000, 5, 50), None);
        let (still, _) = build(&take(), &fixed(), reading(2_000, 5, 100), Some(previous));
        assert_eq!(still.frames_per_sec, Some(0.0));
        assert!(still.warnings.is_empty());
    }

    #[test]
    fn a_microphone_that_stops_is_flagged_after_three_ticks() {
        let mut previous = build(&take(), &fixed(), reading(1_000, 30, 50), None).1;
        for (second, flagged) in [(2_000, false), (3_000, false), (4_000, true)] {
            let (stats, next) = build(&take(), &fixed(), reading(second, 30, 50), Some(previous));
            assert_eq!(
                stats.warnings.contains(&"micStalled"),
                flagged,
                "at {second}"
            );
            previous = next;
        }
        // Chunks again: cleared at once.
        let (stats, _) = build(&take(), &fixed(), reading(5_000, 30, 60), Some(previous));
        assert!(!stats.warnings.contains(&"micStalled"));
    }

    #[test]
    fn a_microphone_that_did_not_open_is_flagged_at_once() {
        let closed = Reading {
            mic_open: false,
            ..reading(1_000, 30, 0)
        };
        let (stats, _) = build(&take(), &fixed(), closed, None);
        assert_eq!(stats.warnings, vec!["micNotOpen"]);
    }

    #[test]
    fn no_microphone_means_no_microphone_warning() {
        let no_mic = TakeInfo {
            mic: false,
            ..take()
        };
        let without = |ms| Reading {
            mic_open: false,
            ..reading(ms, 30, 0)
        };
        let mut previous = build(&no_mic, &fixed(), without(1_000), None).1;
        for second in [2_000, 3_000, 4_000, 5_000] {
            let (stats, next) = build(&no_mic, &fixed(), without(second), Some(previous));
            assert!(stats.warnings.is_empty());
            previous = next;
        }
    }

    #[test]
    fn upload_trouble_and_rejected_frames_are_flagged() {
        let mut backed_up = reading(1_000, 30, 50);
        backed_up.upload = Some(UploadHealth {
            bytes_uploaded: 0,
            backpressure: true,
            failed: false,
        });
        backed_up.pump.rejected_source_frames = 2;
        let (stats, _) = build(&take(), &fixed(), backed_up, None);
        assert_eq!(stats.upload, "backpressure");
        assert_eq!(stats.warnings, vec!["rejectedFrames", "uploadBackedUp"]);

        let mut failed = reading(1_000, 30, 50);
        failed.upload = Some(UploadHealth {
            bytes_uploaded: 0,
            backpressure: false,
            failed: true,
        });
        let (stats, _) = build(&take(), &fixed(), failed, None);
        assert_eq!(stats.upload, "failed");
        assert_eq!(stats.warnings, vec!["uploadFailed"]);

        let mut local = reading(1_000, 30, 50);
        local.upload = None;
        let (stats, _) = build(&take(), &fixed(), local, None);
        assert_eq!(stats.upload, "none");
        assert_eq!(stats.backlog_bytes, None);
    }

    #[test]
    fn the_overlay_sits_in_the_top_right_of_the_recorded_area() {
        let area = SourceHighlightRectDto {
            x: 100.0,
            y: 50.0,
            width: 1280.0,
            height: 720.0,
        };
        assert_eq!(
            place_in(area),
            (100.0 + 1280.0 - WIDTH - MARGIN, 50.0 + MARGIN)
        );
        // Smaller than the overlay: its top-left, so it starts inside.
        let small = SourceHighlightRectDto {
            x: 10.0,
            y: 20.0,
            width: 200.0,
            height: 150.0,
        };
        assert_eq!(place_in(small), (10.0, 20.0));
    }

    #[test]
    fn stats_are_sent_in_camel_case() {
        let (stats, _) = build(&take(), &fixed(), reading(1_000, 30, 50), None);
        let json = serde_json::to_value(stats).unwrap();
        assert_eq!(json["recordingId"], "rec-1");
        assert_eq!(json["targetFps"], 30);
        assert_eq!(json["lastFrameAgoMs"], 0);
        assert_eq!(json["warnings"], serde_json::json!([]));
    }

    #[test]
    fn the_overlay_follows_the_take() {
        let mut state = RecordingStateDto::idle();
        state.recording_id = Some("rec-1".into());
        state.mic_active = true;
        state.phase = RecordingPhase::Countdown;
        assert_eq!(tick_for(&state, "rec-1"), Tick::Wait);
        state.phase = RecordingPhase::Recording;
        assert_eq!(
            tick_for(&state, "rec-1"),
            Tick::Show {
                paused: false,
                mic_open: true,
                mic_muted: false
            }
        );
        state.phase = RecordingPhase::Paused;
        state.mic_muted = true;
        assert_eq!(
            tick_for(&state, "rec-1"),
            Tick::Show {
                paused: true,
                mic_open: true,
                mic_muted: true
            }
        );
        assert_eq!(tick_for(&state, "rec-2"), Tick::End);
        state.phase = RecordingPhase::Idle;
        assert_eq!(tick_for(&state, "rec-1"), Tick::End);
    }
}
