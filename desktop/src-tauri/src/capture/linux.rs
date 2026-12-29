//! Linux screen + audio capture (Clipy Local on Linux, #727).
//!
//! Same public surface as `capture::windows`, so `recording.rs` drives both
//! with one pump (`crate::capture::platform` names whichever is built):
//!
//!   * Video — X11. Each frame is read from the root window with MIT-SHM
//!     `ShmGetImage` (plain `GetImage` when shared memory is not available,
//!     e.g. a remote X server), cropped to the chosen display, region or
//!     window, with the pointer drawn in from XFixes, as WGC and
//!     ScreenCaptureKit include it. Frames go out as BGRA `VideoFrame`s at
//!     the requested rate, paced by a sleeping thread.
//!
//!     Why XShm and not FFmpeg's `x11grab`: a window take must follow the
//!     window as it moves (#596), so the rectangle changes from frame to
//!     frame. `x11grab` fixes its rectangle when it opens (it can only follow
//!     the mouse), while `ShmGetImage` takes a rectangle per request. It is
//!     the same request `x11grab` makes, so the cost is the same: one copy
//!     of the captured pixels out of shared memory.
//!
//!     Reading the root window (not the window itself) is deliberate and
//!     matches Windows and macOS: what is recorded is what is on screen in
//!     that rectangle, so the camera bubble and other overlays the user sees
//!     are in the take, and an obscured part of the window is never read
//!     from undefined contents.
//!   * Mic — cpal's ALSA host. PipeWire and PulseAudio both serve ALSA's
//!     `default` device, which follows the desktop's chosen input. Supervised
//!     and reopened the same way as on Windows (`capture::mic_reopen`).
//!   * System audio — the default sink's monitor, read through FFmpeg's
//!     `pulse` input (libavdevice is already linked). The PulseAudio name
//!     `@DEFAULT_MONITOR@` follows the default output, and PipeWire's pulse
//!     server answers it too, so no `pactl` child process is needed and
//!     nothing has to be installed beyond the sound server itself.
//!
//! Wayland: an X11 client cannot read Wayland windows (they record black), so
//! a Wayland session records through the ScreenCast portal and PipeWire
//! instead (`capture::linux_wayland`), whatever XWayland offers. The desktop's
//! own dialog picks the screen or window, so the picker shows one "Choose in
//! the system dialog" entry there. Without a portal the session is refused
//! with what to install ([`Backend`]).

#![cfg(target_os = "linux")]
#![allow(dead_code)]

use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc, Mutex as StdMutex,
};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use cpal::{
    traits::{DeviceTrait, HostTrait, StreamTrait},
    Sample, SampleFormat, Stream, StreamConfig, SupportedStreamConfigRange,
};
use tokio::sync::mpsc;
use x11rb::connection::Connection;
use x11rb::protocol::shm::ConnectionExt as _;
use x11rb::protocol::xfixes::ConnectionExt as _;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ClientMessageEvent, ConnectionExt as _, EventMask, ImageFormat, ImageOrder,
    MapState, Window,
};
use x11rb::rust_connection::RustConnection;

use crate::capture::failure::CaptureFailure;
use crate::cursor_track::CaptureViewport;
use crate::types::{CaptureSourceDto, CaptureSourcesDto};

const TARGET_SAMPLE_RATE: u32 = crate::encoder::SAMPLE_RATE as u32;
const TARGET_CHANNELS: u16 = crate::encoder::AUDIO_CHANNELS;

// ===========================================================================
// Backend selection
// ===========================================================================

/// Which capture backend this session can use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    /// An X11 session with a reachable X server.
    X11,
    /// A Wayland session with a ScreenCast portal: frames come from the
    /// portal's PipeWire stream (`capture::linux_wayland`).
    Wayland,
    /// A Wayland session with no ScreenCast portal on the session bus.
    WaylandNoPortal,
    /// No display server this process can reach (started from a TTY, SSH
    /// without forwarding, or `DISPLAY` unset).
    NoDisplay,
}

pub const WAYLAND_NO_PORTAL: &str = "Clipy records Wayland through the desktop's \
     screen-sharing portal, and this session has none. Install xdg-desktop-portal and the \
     backend for your desktop (xdg-desktop-portal-gnome, -kde, -wlr or -hyprland) and log in \
     again, or choose an \"X11\" or \"Xorg\" session on the login screen.";
pub const NO_DISPLAY: &str = "Clipy could not reach your X11 display, so it cannot record \
     the screen. Start Clipy from your desktop session (DISPLAY must be set), then try again.";

/// The backend for a session type (`linux_x11::session_type`) and whether an
/// X server answered. Pure so the decision is tested without a display.
///
/// A Wayland session never records through XWayland, even when it answers:
/// XWayland only sees X11 windows, so a take of a native Wayland window, or
/// of a display, would record black where those windows are. That includes
/// a compositor started from a console, where logind says `tty` but
/// `WAYLAND_DISPLAY` is set. Whether a portal answers is `backend`'s job.
pub fn backend_for(session_type: &str, x11_reachable: bool, wayland_display: bool) -> Backend {
    if session_type == "wayland" {
        return Backend::Wayland;
    }
    if wayland_display && session_type != "x11" {
        return Backend::Wayland;
    }
    if x11_reachable {
        return Backend::X11;
    }
    if wayland_display {
        return Backend::Wayland;
    }
    Backend::NoDisplay
}

/// Probes the session: connects to the X server, or on Wayland asks the
/// portal over D-Bus (which a hung portal can hold for up to five seconds).
fn probe_backend() -> Backend {
    let session = crate::linux_x11::session_type();
    let wayland_display = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|d| !d.is_empty());
    let wayland = session == "wayland" || (wayland_display && session != "x11");
    // Connecting is the only reliable test: DISPLAY can name a dead server.
    let x11 = !wayland && crate::linux_x11::x11_available();
    match backend_for(&session, x11, wayland_display) {
        Backend::Wayland if !crate::capture::linux_wayland::portal_screencast_available() => {
            Backend::WaylandNoPortal
        }
        other => other,
    }
}

/// What the backend decision depends on. A change (only tests change these
/// at run time) means the cached decision no longer applies.
fn backend_inputs() -> [Option<std::ffi::OsString>; 3] {
    ["XDG_SESSION_TYPE", "WAYLAND_DISPLAY", "DISPLAY"].map(std::env::var_os)
}

struct CachedBackend {
    inputs: [Option<std::ffi::OsString>; 3],
    backend: Backend,
    at: Instant,
}

static BACKEND: StdMutex<Option<CachedBackend>> = StdMutex::new(None);
/// A background re-probe of a portal-less Wayland session is running.
static BACKEND_REPROBING: AtomicBool = AtomicBool::new(false);
/// How long a "no portal" answer is served before it is asked again.
const NO_PORTAL_RECHECK: Duration = Duration::from_secs(5);

fn cached_backend() -> Option<(Backend, Instant)> {
    let inputs = backend_inputs();
    BACKEND
        .lock()
        .ok()?
        .as_ref()
        .filter(|c| c.inputs == inputs)
        .map(|c| (c.backend, c.at))
}

fn store_backend(backend: Backend) {
    if let Ok(mut cached) = BACKEND.lock() {
        *cached = Some(CachedBackend {
            inputs: backend_inputs(),
            backend,
            at: Instant::now(),
        });
    }
}

/// Probes now and remembers the answer.
fn reprobe_backend() -> Backend {
    let backend = probe_backend();
    store_backend(backend);
    backend
}

/// Forget the cached decision, after a start found the backend gone (the
/// portal went away, the X server stopped answering): the next call probes.
pub fn forget_backend() {
    if let Ok(mut cached) = BACKEND.lock() {
        *cached = None;
    }
}

/// Whether a cached decision can be served as it is, without probing.
#[derive(Debug, PartialEq, Eq)]
enum CacheUse {
    Serve,
    /// Serve it, and re-ask in the background.
    ServeAndRecheck,
    Probe,
}

fn cache_use(cached: Option<(Backend, Duration)>) -> CacheUse {
    match cached {
        None => CacheUse::Probe,
        Some((Backend::X11 | Backend::Wayland, _)) => CacheUse::Serve,
        // Cheap to ask again: a missing DISPLAY or a dead server fails at once.
        Some((Backend::NoDisplay, _)) => CacheUse::Probe,
        Some((Backend::WaylandNoPortal, age)) if age >= NO_PORTAL_RECHECK => {
            CacheUse::ServeAndRecheck
        }
        Some((Backend::WaylandNoPortal, _)) => CacheUse::Serve,
    }
}

/// The backend for this process's session. Decided once and remembered, so
/// the sync commands that ask (on the main thread) do not wait on the X
/// server or the portal every time. A portal-less Wayland session is asked
/// again in the background every few seconds, so installing the portal is
/// noticed; [`backend_rechecked`] asks again at once.
pub fn backend() -> Backend {
    let cached = cached_backend();
    match cache_use(cached.map(|(b, at)| (b, at.elapsed()))) {
        CacheUse::Serve => cached.map(|(b, _)| b).unwrap_or_else(reprobe_backend),
        CacheUse::ServeAndRecheck => {
            if !BACKEND_REPROBING.swap(true, Ordering::AcqRel) {
                let spawned = std::thread::Builder::new()
                    .name("clipy-backend-probe".into())
                    .spawn(|| {
                        reprobe_backend();
                        BACKEND_REPROBING.store(false, Ordering::Release);
                    });
                if spawned.is_err() {
                    BACKEND_REPROBING.store(false, Ordering::Release);
                }
            }
            cached.map(|(b, _)| b).unwrap_or(Backend::WaylandNoPortal)
        }
        CacheUse::Probe => reprobe_backend(),
    }
}

/// The backend, asked again unless a working one is remembered. Blocks (on
/// the portal, at worst for a few seconds): call it off the main thread and
/// off the async runtime.
pub fn backend_rechecked() -> Backend {
    match cached_backend() {
        Some((backend @ (Backend::X11 | Backend::Wayland), _)) => backend,
        _ => reprobe_backend(),
    }
}

/// What to tell the user when `backend` cannot record, or `None` when it can.
pub fn unsupported_reason(backend: Backend) -> Option<&'static str> {
    match backend {
        Backend::X11 | Backend::Wayland => None,
        Backend::WaylandNoPortal => Some(WAYLAND_NO_PORTAL),
        Backend::NoDisplay => Some(NO_DISPLAY),
    }
}

/// `capture::ensure_supported` on Linux.
pub fn ensure_supported() -> Result<(), String> {
    match unsupported_reason(backend()) {
        None => Ok(()),
        Some(reason) => Err(reason.to_string()),
    }
}

/// `ensure_supported` for the async commands: asks again when the last
/// answer was "cannot record" (the user may have installed the portal since),
/// on a blocking thread.
pub async fn ensure_supported_rechecked() -> Result<(), String> {
    let backend = tokio::task::spawn_blocking(backend_rechecked)
        .await
        .map_err(|e| format!("capture backend check failed: {e}"))?;
    match unsupported_reason(backend) {
        None => Ok(()),
        Some(reason) => Err(reason.to_string()),
    }
}

/// The backend, or the `linux_backend_unavailable` failure saying why none
/// can record.
fn ensure_backend() -> Result<Backend> {
    let backend = backend();
    match unsupported_reason(backend) {
        None => Ok(backend),
        Some(reason) => Err(anyhow::Error::new(CaptureFailure::new(
            "linux_backend_unavailable",
            reason,
        ))),
    }
}

fn ensure_x11() -> Result<()> {
    ensure_backend().map(|_| ())
}

/// Displays and windows for the source picker. On Wayland the desktop's
/// dialog picks, so there is one entry standing for it and no windows.
pub async fn list_sources() -> Result<CaptureSourcesDto> {
    // Both the backend probe and the X11 listing wait on servers.
    tokio::task::spawn_blocking(|| {
        if ensure_backend()? == Backend::Wayland {
            return Ok(wayland_sources());
        }
        crate::linux_x11::list_sources()
    })
    .await
    .context("join X11 source listing")?
}

/// The id of the picker's only entry on Wayland. Any display id is taken as
/// "what the user picks in the system dialog".
pub const WAYLAND_PORTAL_DISPLAY_ID: u32 = 1;

fn wayland_sources() -> CaptureSourcesDto {
    CaptureSourcesDto {
        displays: vec![crate::types::DisplayInfoDto {
            id: WAYLAND_PORTAL_DISPLAY_ID,
            name: crate::i18n::t("sources.chooseInSystemDialogLinux"),
            x: 0.0,
            y: 0.0,
            // Not known until the user picks; a common size keeps layouts sane.
            width: 1920,
            height: 1080,
        }],
        windows: Vec::new(),
    }
}

/// Bounds of a display id from the picker, in root-window pixels.
pub fn display_bounds(display_id: u32) -> Option<(i32, i32, u32, u32)> {
    crate::linux_x11::display_bounds(display_id)
}

/// Whether a compositing manager runs on this screen. Without one, X11 has
/// no translucent windows: an overlay meant to be transparent (the Flare
/// layer, a round camera bubble) is drawn as an opaque rectangle and would
/// cover the very pixels being recorded.
pub fn compositor_running() -> bool {
    let Ok((conn, screen)) = crate::linux_x11::connect() else {
        return false;
    };
    let name = format!("_NET_WM_CM_S{screen}");
    let Ok(atom) = intern(&conn, &name) else {
        return false;
    };
    conn.get_selection_owner(atom)
        .ok()
        .and_then(|c| c.reply().ok())
        .is_some_and(|r| r.owner != x11rb::NONE)
}

fn intern(conn: &RustConnection, name: &str) -> Result<Atom> {
    Ok(conn.intern_atom(false, name.as_bytes())?.reply()?.atom)
}

/// Refuse a start whose picked window or display has gone, before the
/// countdown. A minimised window is restored (picking it is a clear request
/// to record it), as on Windows; one that stays hidden is refused.
pub fn check_source_available(source: Option<&CaptureSourceDto>) -> Result<()> {
    if ensure_backend()? == Backend::Wayland {
        return wayland_source_supported(source);
    }
    match source {
        Some(CaptureSourceDto::Window { id }) => {
            if crate::linux_x11::window_geometry(*id).is_none() {
                return Err(window_gone());
            }
            if crate::linux_x11::window_minimized(*id) == Some(true) {
                restore_window(*id);
                let deadline = Instant::now() + Duration::from_secs(1);
                while crate::linux_x11::window_minimized(*id) == Some(true) {
                    if Instant::now() >= deadline {
                        return Err(anyhow::Error::new(CaptureFailure::new(
                            "window_minimized",
                            "That window is minimised. Restore it on screen, then retry.",
                        )));
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
            Ok(())
        }
        Some(CaptureSourceDto::Display { id })
        | Some(CaptureSourceDto::Area { display_id: id, .. }) => {
            display_bounds(*id).map(|_| ()).ok_or_else(display_gone)
        }
        _ => Ok(()),
    }
}

/// On Wayland the portal's dialog picks a screen or a window; a window id
/// or a region from elsewhere (an X11 id, an agent's request) can't be
/// honoured, so it is refused rather than silently recording something else.
fn wayland_source_supported(source: Option<&CaptureSourceDto>) -> Result<()> {
    match source {
        None | Some(CaptureSourceDto::Display { .. }) | Some(CaptureSourceDto::Camera { .. }) => {
            Ok(())
        }
        Some(CaptureSourceDto::Window { .. }) => Err(anyhow::Error::new(CaptureFailure::new(
            "wayland_pick_in_dialog",
            "On Wayland, windows are picked in the system dialog. Choose \"Choose in the \
             system dialog\", then pick the window there.",
        ))),
        Some(CaptureSourceDto::Area { .. }) => Err(anyhow::Error::new(CaptureFailure::new(
            "wayland_area_unsupported",
            "Recording part of the screen isn't available on Wayland yet. Record a screen or \
             a window instead.",
        ))),
    }
}

fn window_gone() -> anyhow::Error {
    anyhow::Error::new(CaptureFailure::new(
        "source_gone",
        "That window has closed or can no longer be recorded. Pick it again, then retry.",
    ))
}

fn display_gone() -> anyhow::Error {
    anyhow::Error::new(CaptureFailure::new(
        "source_gone",
        "That display is no longer connected. Pick a screen, then retry.",
    ))
}

/// Ask the window manager to bring a window back (`_NET_ACTIVE_WINDOW`, as a
/// pager would), and map it for a session with no window manager.
fn restore_window(id: u32) {
    let Ok((conn, screen)) = crate::linux_x11::connect() else {
        return;
    };
    let root = conn.setup().roots[screen].root;
    if let Ok(active) = intern(&conn, "_NET_ACTIVE_WINDOW") {
        // Source indication 2 = a pager: window managers honour it even when
        // Clipy is not the focused app.
        let event = ClientMessageEvent::new(32, id, active, [2, 0, 0, 0, 0]);
        let _ = conn.send_event(
            false,
            root,
            EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
            event,
        );
    }
    let _ = conn.map_window(id);
    let _ = conn.flush();
}

// ===========================================================================
// Frames and handles (same shape as `capture::windows`)
// ===========================================================================

/// One captured picture, BGRA, `width * height * 4` bytes with no padding.
/// `width`/`height` describe this buffer, as on Windows.
#[derive(Debug)]
pub struct VideoFrame {
    pub bgra: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub captured_at: Instant,
}

/// A camera-only take feeds the same pump as a screen take.
impl From<crate::capture::linux_camera::BgraFrame> for VideoFrame {
    fn from(frame: crate::capture::linux_camera::BgraFrame) -> Self {
        Self {
            bgra: frame.bgra,
            width: frame.width,
            height: frame.height,
            captured_at: frame.captured_at,
        }
    }
}

/// Interleaved f32 PCM from the mic or the system-audio monitor.
#[derive(Debug)]
pub struct AudioChunk {
    pub samples: Vec<f32>,
    pub sample_rate: u32,
    pub channels: u16,
    pub captured_at: Instant,
    /// When its first sample was recorded, as exactly as the system knows.
    pub recorded_at: Instant,
    /// Stream generation; counts up on each `MicSupervisor` rebuild.
    pub generation: u32,
}

/// When the first sample of this buffer was recorded, by the device's clock.
/// `captured_at` is when the buffer came, which is later and uneven.
pub(crate) fn recorded_at(info: &cpal::InputCallbackInfo) -> Instant {
    let stamp = info.timestamp();
    let ago = stamp.callback.duration_since(&stamp.capture).unwrap_or_default();
    let now = Instant::now();
    now.checked_sub(ago.min(std::time::Duration::from_secs(1))).unwrap_or(now)
}

/// Sub-rectangle of a frame to keep. The X11 capturer already reads only the
/// chosen rectangle, so it never sets one; the type exists so the shared
/// pump compiles unchanged.
#[derive(Debug, Clone, Copy)]
pub struct CropRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

pub struct ScreenCaptureHandles {
    pub video_rx: mpsc::Receiver<VideoFrame>,
    pub width: u32,
    pub height: u32,
    pub crop: Option<CropRect>,
    pub capture: Option<CaptureViewport>,
    pub started_at: Instant,
}

/// Why a capture ended by itself, in words for the user: the recorded
/// display was unplugged, the X server went away. Set by the capture thread
/// before it closes the frame channel; read by the recorder, which then ends
/// the take (`recording::stop_after_source_ended`).
#[derive(Clone, Default, Debug)]
pub struct EndReason(Arc<StdMutex<Option<String>>>);

impl EndReason {
    /// Keeps the first reason: it is the cause, later ones are effects.
    pub fn set(&self, why: impl Into<String>) {
        if let Ok(mut reason) = self.0.lock() {
            reason.get_or_insert_with(|| why.into());
        }
    }

    pub fn get(&self) -> Option<String> {
        self.0.lock().ok().and_then(|r| r.clone())
    }
}

/// Owns a running capture. `stop` (or drop) ends it.
pub struct ScreenCapturer {
    stop: Option<Box<dyn FnOnce() + Send>>,
    ended: EndReason,
    origin: Option<crate::cursor_track::SharedCaptureOrigin>,
    content: Option<crate::cursor_track::SharedContentPlacement>,
}

impl ScreenCapturer {
    /// A capture session owned by something other than the X11 grabber (the
    /// camera), so the recorder stops it the same way.
    pub(crate) fn from_stop(stop: Box<dyn FnOnce() + Send>) -> Self {
        Self {
            stop: Some(stop),
            ended: EndReason::default(),
            origin: None,
            content: None,
        }
    }

    /// Where this capture says why it ended by itself, if it does.
    pub fn end_reason(&self) -> EndReason {
        self.ended.clone()
    }

    /// Where an X11 display or region take's rectangle is on the root now
    /// (its top-left), updated when its display moves; `None` for windows,
    /// cameras and Wayland. The cursor tracker follows it.
    pub fn capture_origin(&self) -> Option<crate::cursor_track::SharedCaptureOrigin> {
        self.origin.clone()
    }

    /// Where an X11 window take's pixels sit inside the frame, in output
    /// pixels, while a resize has them letterboxed (`None` inside while the
    /// window fills the frame); `None` for every other take. The cursor
    /// tracker maps the window's bounds onto it (`window_capture_viewport`).
    pub fn content_placement(&self) -> Option<crate::cursor_track::SharedContentPlacement> {
        self.content.clone()
    }

    pub async fn list_sources() -> Result<CaptureSourcesDto> {
        list_sources().await
    }

    /// Start capturing `source` (the primary display when `None`) at `fps`.
    /// Returns once the first frame has been read, so a source that cannot
    /// be captured fails here rather than recording nothing.
    pub async fn start(
        fps: u32,
        source: Option<&CaptureSourceDto>,
        max_height: Option<u32>,
    ) -> Result<(Self, ScreenCaptureHandles)> {
        let source = source.cloned();
        tokio::task::spawn_blocking(move || {
            // The remembered decision; a portal or X server that has gone
            // since fails the start, which forgets it for the next take.
            // X11 keeps its own check inside `start_x11`.
            let started = if backend() == Backend::Wayland {
                start_wayland(fps, source.as_ref(), max_height)
            } else {
                start_x11(fps, source.as_ref(), max_height)
            };
            if let Err(err) = &started {
                if matches!(
                    crate::capture::failure::of(err).map(|f| f.reason),
                    Some("linux_backend_unavailable" | "x11_open_failed")
                ) {
                    forget_backend();
                }
            }
            started
        })
        .await
        .context("join screen capture start")?
    }

    pub async fn stop(mut self) -> Result<()> {
        if let Some(stop) = self.stop.take() {
            tokio::task::spawn_blocking(stop)
                .await
                .context("join capture stop")?;
        }
        Ok(())
    }
}

impl Drop for ScreenCapturer {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            stop();
        }
    }
}

// ===========================================================================
// Geometry (pure, tested)
// ===========================================================================

/// A rectangle in root-window pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

fn floor_even(v: u32) -> u32 {
    (v & !1).max(2)
}

/// A whole display, with even dimensions (H.264 needs them).
fn display_rect((x, y, width, height): (i32, i32, u32, u32)) -> Rect {
    Rect {
        x,
        y,
        width: floor_even(width),
        height: floor_even(height),
    }
}

/// A region picked on a display. `x`/`y` are local to that display, as on
/// Windows and macOS; the region is clamped into it and made even.
pub fn area_rect(display: (i32, i32, u32, u32), x: f64, y: f64, width: f64, height: f64) -> Rect {
    let (dx, dy, dw, dh) = display;
    let dw = dw.max(2);
    let dh = dh.max(2);
    let cx = (x.max(0.0) as u32).min(dw.saturating_sub(2));
    let cy = (y.max(0.0) as u32).min(dh.saturating_sub(2));
    let cw = floor_even((width.max(2.0) as u32).min(dw - cx));
    let ch = floor_even((height.max(2.0) as u32).min(dh - cy));
    Rect {
        x: dx + cx as i32,
        y: dy + cy as i32,
        width: cw,
        height: ch,
    }
}

/// The part of `rect` that lies on the root window, and where that part goes
/// in the frame: `(source rect on the root, x and y offset in the frame)`.
/// `None` when nothing of `rect` is on screen (a window dragged off it).
pub fn visible_part(rect: Rect, root_w: u32, root_h: u32) -> Option<(Rect, u32, u32)> {
    visible_within(
        rect,
        Rect {
            x: 0,
            y: 0,
            width: root_w,
            height: root_h,
        },
    )
}

/// `visible_part` against any `clip` on the root (a display's bounds): the
/// part of `rect` inside `clip`, and where it goes in the frame.
pub fn visible_within(rect: Rect, clip: Rect) -> Option<(Rect, u32, u32)> {
    let left = rect.x.max(clip.x);
    let top = rect.y.max(clip.y);
    let right = (rect.x + rect.width as i32).min(clip.x + clip.width as i32);
    let bottom = (rect.y + rect.height as i32).min(clip.y + clip.height as i32);
    if right <= left || bottom <= top {
        return None;
    }
    Some((
        Rect {
            x: left,
            y: top,
            width: (right - left) as u32,
            height: (bottom - top) as u32,
        },
        (left - rect.x) as u32,
        (top - rect.y) as u32,
    ))
}

/// Blacks out everything of a `w`x`h` BGRA frame outside `visible` (the
/// part that was read, from `visible_within`); all of it when `None`.
pub fn blank_outside(frame: &mut [u8], w: u32, h: u32, visible: Option<(Rect, u32, u32)>) {
    let row = w as usize * 4;
    let Some((part, off_x, off_y)) = visible else {
        frame.fill(0);
        return;
    };
    let (left, top) = (off_x as usize, off_y as usize);
    let (right, bottom) = (left + part.width as usize, top + part.height as usize);
    for (y, line) in frame.chunks_exact_mut(row).enumerate().take(h as usize) {
        if y < top || y >= bottom {
            line.fill(0);
        } else {
            line[..left * 4].fill(0);
            line[right * 4..].fill(0);
        }
    }
}

/// Where a `src_w`x`src_h` picture sits when scaled to fit `dst_w`x`dst_h`
/// keeping its shape, centred: `(x, y, width, height)`.
pub fn fit_inside(src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> (u32, u32, u32, u32) {
    let src_w = src_w.max(1) as f64;
    let src_h = src_h.max(1) as f64;
    let scale = (dst_w as f64 / src_w).min(dst_h as f64 / src_h);
    let w = ((src_w * scale).round() as u32).clamp(1, dst_w.max(1));
    let h = ((src_h * scale).round() as u32).clamp(1, dst_h.max(1));
    ((dst_w - w) / 2, (dst_h - h) / 2, w, h)
}

/// Draw an XFixes cursor image (premultiplied ARGB, one `u32` per pixel)
/// onto a BGRA frame whose top-left is at `frame_origin` on the root.
#[allow(clippy::too_many_arguments)]
pub fn composite_cursor(
    frame: &mut [u8],
    frame_w: u32,
    frame_h: u32,
    frame_origin: (i32, i32),
    cursor_pos: (i32, i32),
    hotspot: (u32, u32),
    cursor_w: u32,
    cursor_h: u32,
    pixels: &[u32],
) {
    let left = cursor_pos.0 - hotspot.0 as i32 - frame_origin.0;
    let top = cursor_pos.1 - hotspot.1 as i32 - frame_origin.1;
    for cy in 0..cursor_h as i32 {
        let fy = top + cy;
        if fy < 0 || fy >= frame_h as i32 {
            continue;
        }
        for cx in 0..cursor_w as i32 {
            let fx = left + cx;
            if fx < 0 || fx >= frame_w as i32 {
                continue;
            }
            let Some(&argb) = pixels.get((cy as u32 * cursor_w + cx as u32) as usize) else {
                continue;
            };
            let a = argb >> 24;
            if a == 0 {
                continue;
            }
            let idx = ((fy as u32 * frame_w + fx as u32) * 4) as usize;
            let Some(px) = frame.get_mut(idx..idx + 4) else {
                continue;
            };
            let inv = 255 - a;
            // Premultiplied "over": src + dst * (1 - alpha).
            let blend =
                |src: u32, dst: u8| -> u8 { (src + (dst as u32 * inv + 127) / 255).min(255) as u8 };
            px[0] = blend(argb & 0xff, px[0]);
            px[1] = blend((argb >> 8) & 0xff, px[1]);
            px[2] = blend((argb >> 16) & 0xff, px[2]);
            px[3] = 255;
        }
    }
}

// ===========================================================================
// X11 grabber
// ===========================================================================

/// A SysV shared-memory segment attached to the X server. Created with mode
/// 0600 (only this user can attach) and marked for removal as soon as the
/// server has attached it, so it cannot outlive Clipy even after a crash.
struct ShmSegment {
    seg: u32,
    addr: *mut u8,
    size: usize,
}

impl ShmSegment {
    fn new(conn: &RustConnection, size: usize) -> Result<Self> {
        // Before the segment exists: failing after `shmget` would leave it
        // behind, since nothing has marked it for removal yet.
        let seg = conn.generate_id()?;
        // SAFETY: plain SysV calls; every result is checked before use.
        unsafe {
            let id = libc::shmget(libc::IPC_PRIVATE, size, libc::IPC_CREAT | 0o600);
            if id < 0 {
                bail!("shmget: {}", std::io::Error::last_os_error());
            }
            let addr = libc::shmat(id, std::ptr::null(), 0);
            if addr as isize == -1 {
                let err = std::io::Error::last_os_error();
                libc::shmctl(id, libc::IPC_RMID, std::ptr::null_mut());
                bail!("shmat: {err}");
            }
            let attached = conn
                .shm_attach(seg, id as u32, false)
                .map_err(anyhow::Error::from)
                .and_then(|cookie| cookie.check().map_err(anyhow::Error::from));
            // Removed now whatever happened: it lives until both sides detach.
            libc::shmctl(id, libc::IPC_RMID, std::ptr::null_mut());
            if let Err(err) = attached {
                libc::shmdt(addr);
                return Err(err.context("the X server could not attach shared memory"));
            }
            Ok(Self {
                seg,
                addr: addr.cast(),
                size,
            })
        }
    }

    fn release(&mut self, conn: &RustConnection) {
        let _ = conn.shm_detach(self.seg);
        let _ = conn.flush();
        // SAFETY: `addr` came from `shmat` and is detached exactly once.
        unsafe {
            libc::shmdt(self.addr.cast());
        }
        self.addr = std::ptr::null_mut();
    }
}

/// Reads rectangles of the root window as BGRA. Owns its own X connection;
/// used from one thread at a time.
struct X11Grabber {
    conn: RustConnection,
    screen_num: usize,
    root: Window,
    /// The root's size, re-read when the screen layout may have changed
    /// (`refresh_root`): a monitor plugged in or out mid-take resizes it.
    root_w: u32,
    root_h: u32,
    shm: Option<ShmSegment>,
    /// MIT-SHM works with this server. Turned off for good the first time
    /// it fails, and plain `GetImage` is used instead.
    shm_ok: bool,
    cursor: bool,
    net_wm_state: Atom,
    net_wm_state_hidden: Atom,
}

// SAFETY: the raw shared-memory pointer is owned by the grabber and only
// touched through `&mut self`; the grabber moves to the capture thread once.
unsafe impl Send for X11Grabber {}

impl X11Grabber {
    fn open() -> Result<Self> {
        let (conn, screen_num) = crate::linux_x11::connect()?;
        let setup = conn.setup();
        let screen = &setup.roots[screen_num];
        let root = screen.root;
        let (root_w, root_h) = (
            screen.width_in_pixels as u32,
            screen.height_in_pixels as u32,
        );

        // The frame is handed on as BGRA, which is what a 24- or 32-bit
        // TrueColor screen stores (B, G, R, pad) in LSB-first order. Every
        // current desktop is like that; refuse anything else plainly.
        let depth = screen.root_depth;
        let bpp = setup
            .pixmap_formats
            .iter()
            .find(|f| f.depth == depth)
            .map(|f| f.bits_per_pixel);
        let visual = screen
            .allowed_depths
            .iter()
            .flat_map(|d| d.visuals.iter())
            .find(|v| v.visual_id == screen.root_visual);
        let masks_ok = visual.is_some_and(|v| {
            v.red_mask == 0xff_0000 && v.green_mask == 0xff00 && v.blue_mask == 0xff
        });
        if bpp != Some(32) || !masks_ok || setup.image_byte_order != ImageOrder::LSB_FIRST {
            return Err(anyhow::Error::new(CaptureFailure::new(
                "x11_unsupported_visual",
                format!(
                    "Clipy can only record a 24- or 32-bit colour X11 screen (this one is \
                     {depth}-bit). Change the display's colour depth, then try again."
                ),
            )));
        }

        let shm_ok = conn
            .shm_query_version()
            .ok()
            .and_then(|c| c.reply().ok())
            .is_some();
        let cursor = conn
            .xfixes_query_version(4, 0)
            .ok()
            .and_then(|c| c.reply().ok())
            .is_some();
        let net_wm_state = intern(&conn, "_NET_WM_STATE")?;
        let net_wm_state_hidden = intern(&conn, "_NET_WM_STATE_HIDDEN")?;
        // Layout changes (a mode switch, a monitor plugged or moved) arrive
        // as RandR events, so the capture loop re-reads the layout at once
        // rather than at its next once-a-second check, when a shrunk display
        // could already have shown its neighbour. Without them the
        // once-a-second check still runs.
        let randr_events = {
            use x11rb::protocol::randr::{ConnectionExt as _, NotifyMask};
            conn.randr_query_version(1, 5)
                .ok()
                .and_then(|c| c.reply().ok())
                .is_some()
                && conn
                    .randr_select_input(
                        root,
                        NotifyMask::SCREEN_CHANGE
                            | NotifyMask::CRTC_CHANGE
                            | NotifyMask::OUTPUT_CHANGE,
                    )
                    .ok()
                    .and_then(|c| c.check().ok())
                    .is_some()
        };
        if !randr_events {
            tracing::debug!("X11 capture: no RandR layout events; checking once a second");
        }
        Ok(Self {
            conn,
            screen_num,
            root,
            root_w,
            root_h,
            shm: None,
            shm_ok,
            cursor,
            net_wm_state,
            net_wm_state_hidden,
        })
    }

    /// The window's client area on the root, or `None` once it is gone.
    fn window_rect(&self, id: u32) -> Option<Rect> {
        let geometry = self.conn.get_geometry(id).ok()?.reply().ok()?;
        let origin = self
            .conn
            .translate_coordinates(id, self.root, 0, 0)
            .ok()?
            .reply()
            .ok()?;
        Some(Rect {
            x: origin.dst_x as i32,
            y: origin.dst_y as i32,
            width: geometry.width as u32,
            height: geometry.height as u32,
        })
    }

    /// Whether the window is on screen: mapped and not minimised. `None`
    /// once it no longer exists.
    fn window_visible(&self, id: u32) -> Option<bool> {
        let attrs = self.conn.get_window_attributes(id).ok()?.reply().ok()?;
        if attrs.map_state != MapState::VIEWABLE {
            return Some(false);
        }
        let hidden = self
            .conn
            .get_property(false, id, self.net_wm_state, AtomEnum::ATOM, 0, 64)
            .ok()
            .and_then(|c| c.reply().ok())
            .and_then(|r| {
                r.value32()
                    .map(|mut v| v.any(|a| a == self.net_wm_state_hidden))
            })
            .unwrap_or(false);
        Some(!hidden)
    }

    /// True when the X server sent a RandR layout event since the last call
    /// (the queue is drained). Never blocks.
    fn layout_changed(&self) -> bool {
        let mut changed = false;
        while let Ok(Some(event)) = self.conn.poll_for_event() {
            changed |= matches!(
                event,
                x11rb::protocol::Event::RandrScreenChangeNotify(_)
                    | x11rb::protocol::Event::RandrNotify(_)
            );
        }
        changed
    }

    /// Re-read the root window's size. `Ok(true)` when it changed.
    fn refresh_root(&mut self) -> Result<bool> {
        let geometry = self
            .conn
            .get_geometry(self.root)?
            .reply()
            .context("X11 GetGeometry of the root window")?;
        let size = (geometry.width as u32, geometry.height as u32);
        let changed = size != (self.root_w, self.root_h);
        if changed {
            tracing::info!(
                from = ?(self.root_w, self.root_h),
                to = ?size,
                "X11 screen size changed during the take"
            );
            (self.root_w, self.root_h) = size;
        }
        Ok(changed)
    }

    /// Read `rect` of the root as BGRA (`rect.width * rect.height * 4`
    /// bytes). Whatever lies off the root is black. The pointer is drawn in.
    fn grab(&mut self, rect: Rect) -> Result<Vec<u8>> {
        self.grab_within(rect, None)
    }

    /// `grab`, reading only what lies inside `clip` (a display's current
    /// bounds) as well as on the root; the rest of the frame is black, the
    /// pointer included, so a take never shows another display.
    fn grab_within(&mut self, rect: Rect, clip: Option<Rect>) -> Result<Vec<u8>> {
        let (w, h) = (rect.width, rect.height);
        let len = (w as usize) * (h as usize) * 4;
        let root = Rect {
            x: 0,
            y: 0,
            width: self.root_w,
            height: self.root_h,
        };
        let readable = match clip {
            Some(clip) => visible_within(clip, root).map(|(part, _, _)| part),
            None => Some(root),
        };
        let visible = readable.and_then(|readable| visible_within(rect, readable));
        let mut out = match visible {
            // The common case (a display, a region, a window wholly on
            // screen): the read is the frame, with no second copy.
            Some((part, _, _)) if part == rect => {
                let mut pixels = self.read_root(part)?;
                pixels.truncate(len);
                pixels
            }
            Some((part, off_x, off_y)) => {
                let pixels = self.read_root(part)?;
                let mut out = vec![0u8; len];
                let row = part.width as usize * 4;
                for y in 0..part.height as usize {
                    let d = ((y + off_y as usize) * w as usize + off_x as usize) * 4;
                    out[d..d + row].copy_from_slice(&pixels[y * row..y * row + row]);
                }
                out
            }
            None => vec![0u8; len],
        };
        if self.cursor {
            if let Some(c) = self
                .conn
                .xfixes_get_cursor_image()
                .ok()
                .and_then(|c| c.reply().ok())
            {
                composite_cursor(
                    &mut out,
                    w,
                    h,
                    (rect.x, rect.y),
                    (c.x as i32, c.y as i32),
                    (c.xhot as u32, c.yhot as u32),
                    c.width as u32,
                    c.height as u32,
                    &c.cursor_image,
                );
            }
        }
        // The pointer may have been drawn past what was read.
        if self.cursor && visible.is_none_or(|(part, _, _)| part != rect) {
            blank_outside(&mut out, w, h, visible);
        }
        Ok(out)
    }

    /// Read a rectangle that lies entirely on the root.
    fn read_root(&mut self, part: Rect) -> Result<Vec<u8>> {
        let bytes = part.width as usize * part.height as usize * 4;
        if self.shm_ok {
            match self.read_root_shm(part, bytes) {
                Ok(pixels) => return Ok(pixels),
                // The rectangle is no longer on the root (a monitor was
                // unplugged): not a shared-memory problem, so keep it on.
                Err(err) if self.refresh_root().unwrap_or(false) => {
                    return Err(err.context("the X11 screen layout changed"));
                }
                Err(err) => {
                    tracing::warn!("MIT-SHM capture failed; using plain GetImage: {err:#}");
                    self.shm_ok = false;
                    if let Some(mut shm) = self.shm.take() {
                        shm.release(&self.conn);
                    }
                }
            }
        }
        let reply = self
            .conn
            .get_image(
                ImageFormat::Z_PIXMAP,
                self.root,
                part.x as i16,
                part.y as i16,
                part.width as u16,
                part.height as u16,
                !0,
            )?
            .reply()
            .context("X11 GetImage")?;
        if reply.data.len() < bytes {
            bail!(
                "X11 GetImage returned {} bytes, expected {bytes}",
                reply.data.len()
            );
        }
        Ok(reply.data)
    }

    fn read_root_shm(&mut self, part: Rect, bytes: usize) -> Result<Vec<u8>> {
        if self.shm.as_ref().is_none_or(|s| s.size < bytes) {
            if let Some(mut old) = self.shm.take() {
                old.release(&self.conn);
            }
            // Room for the whole root, so a window that grows does not
            // reallocate on every frame.
            let size = bytes.max(self.root_w as usize * self.root_h as usize * 4);
            self.shm = Some(ShmSegment::new(&self.conn, size)?);
        }
        let shm = self.shm.as_ref().expect("segment created above");
        self.conn
            .shm_get_image(
                self.root,
                part.x as i16,
                part.y as i16,
                part.width as u16,
                part.height as u16,
                !0,
                ImageFormat::Z_PIXMAP.into(),
                shm.seg,
                0,
            )?
            .reply()
            .context("X11 ShmGetImage")?;
        // SAFETY: the server wrote `bytes` (<= size) bytes into the segment
        // and replied before we read; nothing else writes to it meanwhile.
        let pixels = unsafe { std::slice::from_raw_parts(shm.addr, bytes) };
        Ok(pixels.to_vec())
    }
}

impl Drop for X11Grabber {
    fn drop(&mut self) {
        if let Some(mut shm) = self.shm.take() {
            shm.release(&self.conn);
        }
    }
}

/// What a take records.
#[derive(Clone, Copy, Debug)]
enum Target {
    /// A display or a region: the same rectangle every frame, moved with
    /// its display when the screen layout changes (`DisplayAnchor`).
    Fixed(Rect),
    /// A window, followed as it moves. The frame keeps the size the window
    /// had at the start (made even); a resized window is scaled to fit
    /// inside it.
    Window { id: u32, width: u32, height: u32 },
}

/// The display a display or region take is on. Checked once a second, on
/// a RandR layout event and after a failed read: the take moves with the
/// display when the layout changes, and ends when the display is unplugged.
#[derive(Clone, Copy, Debug)]
struct DisplayAnchor {
    id: u32,
    origin: (i32, i32),
    /// The display's bounds now: the only part of the root the take reads.
    bounds: Rect,
}

/// A display or region take's rectangle after a layout change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Anchored {
    /// Where the take's rectangle is now: same size as before.
    pub rect: Rect,
    /// The display's bounds now; only the part of `rect` inside them is
    /// read (`visible_within`).
    pub bounds: Rect,
}

/// Where a fixed rectangle on a display is once that display's bounds are
/// `display` (`None`: the display is gone).
///
/// The rectangle keeps its size and its place on the display, and only what
/// lies on the display now is read: the rest of the frame is black. So a
/// display whose resolution dropped mid-take never shows the monitor beside
/// it. Clipping (rather than scaling the smaller display into the encoder's
/// fixed frame) keeps every pixel 1:1, so text stays sharp and the cursor
/// sidecar's mapping (a fixed viewport size) stays true.
pub fn reanchor(
    rect: Rect,
    old_origin: (i32, i32),
    display: Option<(i32, i32, u32, u32)>,
) -> Option<Anchored> {
    let (x, y, width, height) = display?;
    Some(Anchored {
        rect: Rect {
            x: rect.x - old_origin.0 + x,
            y: rect.y - old_origin.1 + y,
            ..rect
        },
        bounds: Rect {
            x,
            y,
            width,
            height,
        },
    })
}

/// True when a `src_w`x`src_h` picture is the take's `dst_w`x`dst_h` frame
/// plus at most the one odd row and column rounded off to make it even
/// (H.264 needs even sizes). Such a picture is cropped, never scaled: a
/// scaler would resample every pixel to drop one, and blur text.
pub fn within_rounding(src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> bool {
    let close = |src: u32, dst: u32| src.checked_sub(dst).is_some_and(|extra| extra <= 1);
    close(src_w, dst_w) && close(src_h, dst_h)
}

/// Where a window of `window` size lands when letterboxed into a `frame` of
/// the take's size (`fit_inside`), in output pixels (`output_scale` is output
/// pixels per frame pixel).
fn letterbox_placement(
    window: (u32, u32),
    frame: (u32, u32),
    output_scale: (f64, f64),
) -> crate::cursor_track::ContentPlacement {
    let (x, y, w, h) = fit_inside(window.0, window.1, frame.0, frame.1);
    crate::cursor_track::ContentPlacement {
        x: f64::from(x) * output_scale.0,
        y: f64::from(y) * output_scale.1,
        width: f64::from(w) * output_scale.0,
        height: f64::from(h) * output_scale.1,
    }
}

/// How a window's rectangle on screen becomes the take's frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WindowRead {
    /// Read exactly this rectangle (the window, less a rounded-off odd row
    /// or column): its pixels are the frame.
    Exact(Rect),
    /// The window was resized: read all of it and letterbox it.
    Scaled(Rect),
}

fn window_read(rect: Rect, width: u32, height: u32) -> WindowRead {
    if within_rounding(rect.width, rect.height, width, height) {
        WindowRead::Exact(Rect {
            width,
            height,
            ..rect
        })
    } else {
        WindowRead::Scaled(rect)
    }
}

/// How often the capture thread re-reads the screen layout.
const LAYOUT_CHECK_INTERVAL: Duration = Duration::from_secs(1);
/// How long a display must stay missing before the take ends: RandR can
/// briefly report no monitors while a layout change is applied.
const DISPLAY_GONE_GRACE: Duration = Duration::from_secs(1);

pub const DISPLAY_DISCONNECTED: &str = "The display being recorded was disconnected, so the \
     recording stopped. Everything up to that moment is saved.";
pub const X_SERVER_GONE: &str = "Clipy lost its connection to the X11 display, so the \
     recording stopped. Everything up to that moment is saved.";
pub const SCREEN_SHARE_ENDED: &str = "Screen sharing was stopped from the desktop, so the \
     recording stopped. Everything up to that moment is saved.";
pub const CAMERA_ENDED: &str = "The camera stopped sending pictures, so the recording \
     stopped. Everything up to that moment is saved.";

/// Scales a resized window's pixels into the take's fixed frame size with
/// black bars, keeping its shape.
struct Letterbox {
    ctx: Option<(u32, u32, ffmpeg::software::scaling::Context)>,
}

// SAFETY: same as `WinVideoScaler`: moved to the capture thread once and only
// used there.
unsafe impl Send for Letterbox {}

impl Letterbox {
    fn fit(
        &mut self,
        src: &[u8],
        src_w: u32,
        src_h: u32,
        dst_w: u32,
        dst_h: u32,
    ) -> Result<Vec<u8>> {
        use ffmpeg::format::Pixel;
        let (x, y, w, h) = fit_inside(src_w, src_h, dst_w, dst_h);
        if self
            .ctx
            .as_ref()
            .is_none_or(|(sw, sh, _)| (*sw, *sh) != (src_w, src_h))
        {
            crate::encoder::Mp4Encoder::init_global();
            let ctx = ffmpeg::software::scaling::Context::get(
                Pixel::BGRA,
                src_w,
                src_h,
                Pixel::BGRA,
                w,
                h,
                ffmpeg::software::scaling::flag::Flags::BILINEAR,
            )
            .map_err(|e| anyhow!("window letterbox scaler {src_w}x{src_h}: {e:?}"))?;
            self.ctx = Some((src_w, src_h, ctx));
        }
        let (_, _, ctx) = self.ctx.as_mut().expect("scaler built above");
        let mut input = ffmpeg::frame::Video::new(Pixel::BGRA, src_w, src_h);
        let stride = input.stride(0);
        let row = src_w as usize * 4;
        for (r, chunk) in src.chunks_exact(row).enumerate().take(src_h as usize) {
            input.data_mut(0)[r * stride..r * stride + row].copy_from_slice(chunk);
        }
        let mut scaled = ffmpeg::frame::Video::empty();
        ctx.run(&input, &mut scaled)
            .map_err(|e| anyhow!("window letterbox sws_scale: {e:?}"))?;
        let mut out = vec![0u8; dst_w as usize * dst_h as usize * 4];
        let s_stride = scaled.stride(0);
        let s_row = w as usize * 4;
        for r in 0..h as usize {
            let d = ((r + y as usize) * dst_w as usize + x as usize) * 4;
            out[d..d + s_row].copy_from_slice(&scaled.data(0)[r * s_stride..r * s_stride + s_row]);
        }
        Ok(out)
    }
}

/// Reads one frame of `target`. `last` is repeated while a window is
/// minimised, unmapped or closed, so the take shows the window as it last
/// was rather than whatever moved into its place on screen.
struct FrameSource {
    grabber: X11Grabber,
    target: Target,
    /// The display under a display or region take (`None` for a window).
    anchor: Option<DisplayAnchor>,
    /// Where a display or region take's rectangle is on the root now, for
    /// the cursor tracker (`ScreenCapturer::capture_origin`).
    origin: Option<crate::cursor_track::SharedCaptureOrigin>,
    /// When the anchored display was first seen missing.
    display_missing_since: Option<Instant>,
    letterbox: Letterbox,
    /// Where a window take's pixels sit in the output frame while a resize
    /// has them letterboxed, for the cursor tracker (`None` otherwise).
    content: Option<crate::cursor_track::SharedContentPlacement>,
    /// Output pixels per frame pixel, per axis: the encoder scales the frame
    /// to the take's size, and the tracker's placement is in output pixels.
    output_scale: (f64, f64),
    /// The last picture of a window take; display and region takes keep
    /// none (copying every 4K frame for nothing costs ~1 GB/s).
    last: Option<Vec<u8>>,
    /// Logged once per change, not once per frame.
    window_state: WindowState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WindowState {
    Visible,
    Hidden,
    Gone,
}

impl FrameSource {
    fn publish_content(&self, placement: Option<crate::cursor_track::ContentPlacement>) {
        if let Some(content) = &self.content {
            *content.lock() = placement;
        }
    }

    fn size(&self) -> (u32, u32) {
        match self.target {
            Target::Fixed(r) => (r.width, r.height),
            Target::Window { width, height, .. } => (width, height),
        }
    }

    fn next(&mut self) -> Result<Vec<u8>> {
        let (id, width, height) = match self.target {
            Target::Fixed(rect) => {
                let clip = self.anchor.map(|anchor| anchor.bounds);
                return self.grabber.grab_within(rect, clip);
            }
            Target::Window { id, width, height } => (id, width, height),
        };
        let state = match self.grabber.window_visible(id) {
            None => WindowState::Gone,
            Some(false) => WindowState::Hidden,
            Some(true) => WindowState::Visible,
        };
        let rect = (state == WindowState::Visible)
            .then(|| self.grabber.window_rect(id))
            .flatten();
        let state = if rect.is_none() && state == WindowState::Visible {
            WindowState::Gone
        } else {
            state
        };
        if state != self.window_state {
            tracing::info!(?state, "recorded window changed state");
            self.window_state = state;
        }
        let pixels = match rect {
            Some(rect) if rect.width >= 2 && rect.height >= 2 => {
                match window_read(rect, width, height) {
                    WindowRead::Exact(exact) => {
                        self.publish_content(None);
                        self.grabber.grab(exact)?
                    }
                    WindowRead::Scaled(whole) => {
                        let pixels = self.grabber.grab(whole)?;
                        self.publish_content(Some(letterbox_placement(
                            (whole.width, whole.height),
                            (width, height),
                            self.output_scale,
                        )));
                        self.letterbox
                            .fit(&pixels, whole.width, whole.height, width, height)?
                    }
                }
            }
            // Hidden or gone: hold the last picture.
            _ => {
                return Ok(match self.last.as_ref() {
                    Some(last) => last.clone(),
                    None => vec![0u8; width as usize * height as usize * 4],
                })
            }
        };
        self.last = Some(pixels.clone());
        Ok(pixels)
    }

    /// Re-reads the screen layout: the root's size, and where the take's
    /// display now is. A display or region take moves with its display;
    /// `Err` (the reason, for the user) once that display has been gone for
    /// `DISPLAY_GONE_GRACE`.
    fn follow_layout(&mut self, now: Instant) -> std::result::Result<(), &'static str> {
        if let Err(err) = self.grabber.refresh_root() {
            tracing::debug!("X11 root geometry: {err:#}");
        }
        let (Some(anchor), Target::Fixed(rect)) = (self.anchor, self.target) else {
            return Ok(());
        };
        let bounds = crate::linux_x11::display_bounds_on(
            &self.grabber.conn,
            self.grabber.screen_num,
            anchor.id,
        );
        match reanchor(rect, anchor.origin, bounds) {
            Some(Anchored {
                rect: moved,
                bounds,
            }) => {
                self.display_missing_since = None;
                if moved != rect || bounds != anchor.bounds {
                    tracing::info!(
                        from = ?rect,
                        to = ?moved,
                        display = ?bounds,
                        "recorded display moved or changed size"
                    );
                    self.target = Target::Fixed(moved);
                    self.anchor = Some(DisplayAnchor {
                        origin: (bounds.x, bounds.y),
                        bounds,
                        ..anchor
                    });
                    if let Some(origin) = &self.origin {
                        *origin.lock() = (moved.x as f64, moved.y as f64);
                    }
                }
                Ok(())
            }
            _ => {
                let since = *self.display_missing_since.get_or_insert(now);
                if now.saturating_duration_since(since) >= DISPLAY_GONE_GRACE {
                    Err(DISPLAY_DISCONNECTED)
                } else {
                    Ok(())
                }
            }
        }
    }
}

/// What to read for `source`: the target, its rectangle at the start, the
/// origin of its display (the viewport is local to it) and the display it
/// is anchored to (`None` for a window).
fn resolve_target(
    grabber: &X11Grabber,
    source: Option<&CaptureSourceDto>,
) -> Result<(Target, Rect, (i32, i32), Option<DisplayAnchor>)> {
    let primary = || -> Result<(u32, (i32, i32, u32, u32))> {
        let displays = crate::linux_x11::list_displays()?;
        displays
            .first()
            .map(|d| (d.id, (d.x, d.y, d.width, d.height)))
            .ok_or_else(|| anyhow!("no X11 display to record"))
    };
    let anchor = |id: u32, d: (i32, i32, u32, u32)| {
        Some(DisplayAnchor {
            id,
            origin: (d.0, d.1),
            bounds: Rect {
                x: d.0,
                y: d.1,
                width: d.2,
                height: d.3,
            },
        })
    };
    Ok(match source {
        None => {
            let (id, d) = primary()?;
            let r = display_rect(d);
            (Target::Fixed(r), r, (d.0, d.1), anchor(id, d))
        }
        Some(CaptureSourceDto::Display { id }) => {
            let d = display_bounds(*id).ok_or_else(display_gone)?;
            let r = display_rect(d);
            (Target::Fixed(r), r, (d.0, d.1), anchor(*id, d))
        }
        Some(CaptureSourceDto::Area {
            display_id,
            x,
            y,
            width,
            height,
        }) => {
            let d = display_bounds(*display_id).ok_or_else(display_gone)?;
            let r = area_rect(d, *x, *y, *width, *height);
            (Target::Fixed(r), r, (d.0, d.1), anchor(*display_id, d))
        }
        Some(CaptureSourceDto::Window { id }) => {
            match grabber.window_visible(*id) {
                None => return Err(window_gone()),
                Some(false) => {
                    return Err(anyhow::Error::new(CaptureFailure::new(
                        "window_minimized",
                        "That window is minimised. Restore it on screen, then retry.",
                    )))
                }
                Some(true) => {}
            }
            let r = grabber.window_rect(*id).ok_or_else(window_gone)?;
            if visible_part(r, grabber.root_w, grabber.root_h).is_none() {
                return Err(anyhow::Error::new(CaptureFailure::new(
                    "window_offscreen",
                    "That window is not on screen any more. Bring it into view, then retry.",
                )));
            }
            let width = floor_even(r.width);
            let height = floor_even(r.height);
            (
                Target::Window {
                    id: *id,
                    width,
                    height,
                },
                Rect { width, height, ..r },
                (0, 0),
                None,
            )
        }
        Some(CaptureSourceDto::Camera { .. }) => {
            bail!("camera sources are not recorded by the X11 screen capturer")
        }
    })
}

fn start_x11(
    fps: u32,
    source: Option<&CaptureSourceDto>,
    max_height: Option<u32>,
) -> Result<(ScreenCapturer, ScreenCaptureHandles)> {
    ensure_x11()?;
    let grabber = X11Grabber::open().map_err(|e| CaptureFailure::tag("x11_open_failed", e))?;
    let (target, rect, display_origin, anchor) = resolve_target(&grabber, source)?;
    let origin = anchor
        .is_some()
        .then(|| Arc::new(parking_lot::Mutex::new((rect.x as f64, rect.y as f64))));
    let mut frames = FrameSource {
        grabber,
        target,
        anchor,
        origin: origin.clone(),
        display_missing_since: None,
        letterbox: Letterbox { ctx: None },
        content: matches!(target, Target::Window { .. })
            .then(crate::cursor_track::SharedContentPlacement::default),
        output_scale: (1.0, 1.0),
        last: None,
        window_state: WindowState::Visible,
    };
    let (src_w, src_h) = frames.size();
    let (width, height) = crate::capture::output_size::fit_capture_size(src_w, src_h, max_height);
    frames.output_scale = (
        f64::from(width) / f64::from(src_w.max(1)),
        f64::from(height) / f64::from(src_h.max(1)),
    );
    let content = frames.content.clone();

    // The first frame is read here, so a capture that cannot work fails the
    // start instead of producing an empty take.
    let first = frames.next().map_err(|e| {
        CaptureFailure::tag("x11_capture_failed", e.context("read the first X11 frame"))
    })?;
    let started_at = Instant::now();

    // Shallow, as on Windows: each frame is a full BGRA copy.
    let (video_tx, video_rx) = mpsc::channel::<VideoFrame>(16);
    let _ = video_tx.try_send(VideoFrame {
        bgra: first,
        width: src_w,
        height: src_h,
        captured_at: started_at,
    });

    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = Arc::clone(&stop);
    let ended = EndReason::default();
    let thread_ended = ended.clone();
    let fps = fps.clamp(1, 120);
    let handle = std::thread::Builder::new()
        .name("x11-capture".into())
        .spawn(move || capture_loop(frames, fps, video_tx, thread_stop, thread_ended))
        .context("spawn X11 capture thread")?;
    let stop_fn: Box<dyn FnOnce() + Send> = Box::new(move || {
        stop.store(true, Ordering::Release);
        if handle.join().is_err() {
            tracing::warn!("X11 capture thread panicked");
        }
    });

    tracing::info!(
        ?target,
        src_w,
        src_h,
        width,
        height,
        fps,
        "X11 screen capture started"
    );
    Ok((
        ScreenCapturer {
            stop: Some(stop_fn),
            ended,
            origin,
            content,
        },
        ScreenCaptureHandles {
            video_rx,
            width,
            height,
            crop: None,
            capture: Some(CaptureViewport {
                // Local to the display, as on Windows; a window take's frame
                // is the window itself.
                x: (rect.x - display_origin.0) as f64,
                y: (rect.y - display_origin.1) as f64,
                width: src_w as f64,
                height: src_h as f64,
                output_width: width,
                output_height: height,
                screen_x: Some(rect.x as f64),
                screen_y: Some(rect.y as f64),
                screen_width: Some(src_w as f64),
                screen_height: Some(src_h as f64),
            }),
            started_at,
        },
    ))
}

// ===========================================================================
// Wayland (ScreenCast portal + PipeWire)
// ===========================================================================

/// Sends `frame`, waiting while the channel is full. `Err` when the recorder
/// stopped listening or the capture is stopping (so a recorder that holds
/// the channel without reading cannot block `stop`).
fn send_waiting(
    tx: &mpsc::Sender<VideoFrame>,
    mut frame: VideoFrame,
    stopping: &AtomicBool,
) -> Result<(), ()> {
    loop {
        match tx.try_send(frame) {
            Ok(()) => return Ok(()),
            Err(mpsc::error::TrySendError::Closed(_)) => return Err(()),
            Err(mpsc::error::TrySendError::Full(back)) => {
                if stopping.load(Ordering::Acquire) {
                    return Err(());
                }
                frame = back;
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
}

/// Starts a portal screencast: the desktop's dialog picks the screen or
/// window (skipped when the last take's restore token still holds), and the
/// stream's frames go out as BGRA `VideoFrame`s like the X11 ones. Blocks
/// until the user has answered and the first frame arrived.
///
/// The take's frame size is the first frame's (even, fitted under
/// `max_height`). A later size change (a resized window, a screen mode
/// change) is letterboxed into it, as a resized X11 window is. When the
/// shared surface goes away the channel closes and the pump ends the take.
fn start_wayland(
    fps: u32,
    source: Option<&CaptureSourceDto>,
    max_height: Option<u32>,
) -> Result<(ScreenCapturer, ScreenCaptureHandles)> {
    use crate::capture::linux_wayland::{
        cache_restore_token, cached_restore_token, WaylandCaptureError, WaylandCaptureOptions,
        WaylandScreenCast, WaylandSourceKind,
    };
    wayland_source_supported(source)?;
    let kind = WaylandSourceKind::Any;
    let fps = fps.clamp(1, 120);
    let opts = WaylandCaptureOptions {
        kind,
        fps,
        // Nothing draws a metadata pointer into the take yet, so the
        // compositor paints it, as WGC, ScreenCaptureKit and the X11 path do.
        cursor_metadata: false,
        restore_token: cached_restore_token(kind),
    };
    let (cast, frames) = WaylandScreenCast::start(opts).map_err(|err| {
        let reason = match err {
            WaylandCaptureError::Cancelled => "wayland_share_cancelled",
            WaylandCaptureError::PortalUnavailable(_) => "linux_backend_unavailable",
            WaylandCaptureError::Unsupported(_) => "wayland_source_unsupported",
            WaylandCaptureError::Portal(_) | WaylandCaptureError::PipeWire(_) => {
                "wayland_capture_failed"
            }
        };
        anyhow::Error::new(CaptureFailure::new(reason, err.to_string()))
    })?;
    // Portals hand out a fresh token per session; keep it for the next take
    // (the recorder copies it into the settings).
    cache_restore_token(kind, cast.restore_token());

    let first = frames.recv_timeout(Duration::from_secs(10)).map_err(|_| {
        anyhow::Error::new(CaptureFailure::new(
            "wayland_capture_failed",
            cast.end_reason()
                .unwrap_or_else(|| "The screen-sharing portal started but sent no picture.".into()),
        ))
    })?;
    let src_w = floor_even(first.width);
    let src_h = floor_even(first.height);
    if src_w < 2 || src_h < 2 {
        bail!(
            "the portal's first frame is too small: {}x{}",
            first.width,
            first.height
        );
    }
    let (width, height) = crate::capture::output_size::fit_capture_size(src_w, src_h, max_height);
    let origin = cast.started_at();

    let (video_tx, video_rx) = mpsc::channel::<VideoFrame>(16);
    let mut letterbox = Letterbox { ctx: None };
    let mut convert =
        move |mut frame: crate::capture::linux_wayland::WaylandFrame| -> Result<VideoFrame> {
            let bgra = if within_rounding(frame.width, frame.height, src_w, src_h) {
                // Only the odd row or column rounded off: read the top-left
                // `src_w`x`src_h` (rows keep their stride), never rescale.
                frame.width = src_w;
                frame.height = src_h;
                frame.to_bgra()
            } else {
                let bgra = frame.to_bgra();
                letterbox.fit(&bgra, frame.width, frame.height, src_w, src_h)?
            };
            Ok(VideoFrame {
                bgra,
                width: src_w,
                height: src_h,
                captured_at: origin + frame.pts,
            })
        };
    let first = convert(first)?;
    let started_at = first.captured_at;
    let _ = video_tx.try_send(first);

    let ended = EndReason::default();
    let thread_ended = ended.clone();
    let stopping = Arc::new(AtomicBool::new(false));
    let thread_stopping = Arc::clone(&stopping);
    let handle = std::thread::Builder::new()
        .name("wayland-capture-forward".into())
        .spawn(move || {
            let (mut sent, mut errors) = (1u64, 0u64);
            let mut recorder_gone = false;
            // Ends when the stream ends (the sender is dropped) or the
            // recorder stops listening.
            for frame in frames.iter() {
                match convert(frame) {
                    // Waits while the encoder is behind instead of dropping:
                    // a compositor sends nothing more once the screen is
                    // still, so a dropped last frame would never be
                    // replaced. Meanwhile the stream's pacer keeps the newest
                    // frame and retries it (`linux_wayland::Pacer`).
                    Ok(frame) => match send_waiting(&video_tx, frame, &thread_stopping) {
                        Ok(()) => sent += 1,
                        Err(()) => {
                            recorder_gone = true;
                            break;
                        }
                    },
                    Err(err) => {
                        errors += 1;
                        if errors == 1 || errors.is_multiple_of(300) {
                            tracing::warn!(errors, "Wayland frame conversion failed: {err:#}");
                        }
                    }
                }
            }
            // The stream ended under the take: the share was stopped from
            // the desktop's indicator, or the shared surface went away. (On
            // a normal stop nobody reads this.)
            if !recorder_gone {
                thread_ended.set(SCREEN_SHARE_ENDED);
            }
            tracing::info!(sent, errors, "Wayland screen capture forwarding stopped");
        })
        .context("spawn Wayland capture thread")?;
    let stop_fn: Box<dyn FnOnce() + Send> = Box::new(move || {
        stopping.store(true, Ordering::Release);
        if let Some(reason) = cast.end_reason() {
            tracing::info!(reason, "Wayland screen stream had ended");
        }
        let dropped_in_stream = cast.frames_dropped();
        cast.stop();
        if handle.join().is_err() {
            tracing::warn!("Wayland capture thread panicked");
        }
        tracing::info!(dropped_in_stream, "Wayland screen capture stopped");
    });

    tracing::info!(
        src_w,
        src_h,
        width,
        height,
        fps,
        "Wayland screen capture started"
    );
    Ok((
        ScreenCapturer {
            stop: Some(stop_fn),
            ended,
            origin: None,
            content: None,
        },
        ScreenCaptureHandles {
            video_rx,
            width,
            height,
            crop: None,
            // Where the shared surface sits on the desktop is not known on
            // Wayland, and the X11 pointer reads don't see Wayland windows,
            // so no viewport for the cursor track.
            capture: None,
            started_at,
        },
    ))
}

/// Copies the portal's restore tokens between the capture code's cache and
/// the settings store, so the next app run skips the dialog too. The
/// recorder calls `load` before starting a take and `save` after.
pub fn load_wayland_restore_tokens<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
    crate::capture::linux_wayland::load_restore_tokens_from_store(app);
}

pub fn save_wayland_restore_tokens<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
    crate::capture::linux_wayland::save_restore_tokens_to_store(app);
}

/// Reads a frame every `1/fps`, sleeping between them. When reading falls
/// behind (a huge display on a slow machine), it skips ticks rather than
/// queueing them, so the take stays in real time at a lower rate.
///
/// It also ends by itself, closing the channel with `ended` saying why, when
/// the recorded display is unplugged or the X server goes away; the recorder
/// then stops the take.
fn capture_loop(
    mut frames: FrameSource,
    fps: u32,
    tx: mpsc::Sender<VideoFrame>,
    stop: Arc<AtomicBool>,
    ended: EndReason,
) {
    let interval = Duration::from_secs_f64(1.0 / fps as f64);
    let (width, height) = frames.size();
    let mut next = Instant::now() + interval;
    let mut next_layout_check = Instant::now() + LAYOUT_CHECK_INTERVAL;
    let mut sent: u64 = 1;
    let mut dropped: u64 = 0;
    let mut errors: u64 = 0;
    loop {
        let now = Instant::now();
        if next > now {
            std::thread::sleep(next - now);
        }
        if stop.load(Ordering::Acquire) {
            break;
        }
        let captured_at = Instant::now();
        next += interval;
        if next < captured_at {
            next = captured_at + interval;
        }
        if captured_at >= next_layout_check || frames.grabber.layout_changed() {
            next_layout_check = captured_at + LAYOUT_CHECK_INTERVAL;
            if let Err(why) = frames.follow_layout(captured_at) {
                tracing::warn!("X11 capture ended: {why}");
                ended.set(why);
                break;
            }
        }
        match frames.next() {
            Ok(bgra) => {
                match tx.try_send(VideoFrame {
                    bgra,
                    width,
                    height,
                    captured_at,
                }) {
                    Ok(()) => sent += 1,
                    Err(mpsc::error::TrySendError::Full(_)) => {
                        dropped += 1;
                        if dropped % 30 == 1 {
                            tracing::warn!(dropped, "X11 video channel full; dropping frame");
                        }
                    }
                    Err(mpsc::error::TrySendError::Closed(_)) => break,
                }
            }
            Err(err) => {
                errors += 1;
                if errors == 1 || errors.is_multiple_of(300) {
                    tracing::warn!(errors, "X11 frame read failed: {err:#}");
                }
                // The X server went away: nothing more will come.
                if frames.grabber.conn.flush().is_err() {
                    tracing::warn!("X11 capture ended: the X server connection is gone");
                    ended.set(X_SERVER_GONE);
                    break;
                }
                // A read that fails is most often the layout changing under
                // the take (a monitor unplugged): look now, not in a second.
                let now = Instant::now();
                next_layout_check = now + LAYOUT_CHECK_INTERVAL;
                if let Err(why) = frames.follow_layout(now) {
                    tracing::warn!("X11 capture ended: {why}");
                    ended.set(why);
                    break;
                }
            }
        }
    }
    tracing::info!(sent, dropped, errors, "X11 screen capture stopped");
}

// ===========================================================================
// Mic capture (cpal ALSA host)
// ===========================================================================

pub struct MicCapturer {
    stream: Option<Stream>,
    stop_flag: Arc<AtomicBool>,
    delivered: Arc<AtomicU64>,
    pub device_name: String,
    pub sample_rate: u32,
    pub channels: u16,
}

// SAFETY: cpal makes `Stream` !Send on every platform. It is built and
// dropped on the same thread by every caller (the mic monitor thread, the
// mic check task), exactly as the Windows capturer relies on.
unsafe impl Send for MicCapturer {}

fn find_input_device(host: &cpal::Host, device_id: Option<&str>) -> Result<cpal::Device> {
    match device_id {
        Some(target) => host
            .input_devices()
            .context("enumerate input devices")?
            .find(|d| d.name().map(|n| n == target).unwrap_or(false))
            .ok_or_else(|| anyhow!("requested mic device not found: {target}")),
        None => host
            .default_input_device()
            .ok_or_else(|| anyhow!("no default input device available")),
    }
}

impl MicCapturer {
    pub fn start() -> Result<(Self, mpsc::Receiver<AudioChunk>)> {
        Self::start_with_device(None)
    }

    pub fn start_with_device(
        device_id: Option<&str>,
    ) -> Result<(Self, mpsc::Receiver<AudioChunk>)> {
        let host = cpal::default_host();
        let device = find_input_device(&host, device_id)?;
        let device_name = device.name().unwrap_or_else(|_| "<unknown>".into());
        let chosen = pick_input_config(&device)?;
        let sample_format = chosen.sample_format();
        let config: StreamConfig = chosen.into();
        let sample_rate = config.sample_rate.0;
        let channels = config.channels;
        tracing::info!(device = %device_name, sample_rate, channels, "Linux mic capture opening");

        let (tx_inner, rx_inner) = mpsc::unbounded_channel::<AudioChunk>();
        let (fwd_tx, fwd_rx) = mpsc::channel::<AudioChunk>(32);
        tokio::spawn(forward(rx_inner, fwd_tx));

        let stop_flag = Arc::new(AtomicBool::new(false));
        let delivered = Arc::new(AtomicU64::new(0));
        let err_fn = |err: cpal::StreamError| match err {
            cpal::StreamError::DeviceNotAvailable => tracing::warn!("cpal mic stream error: {err}"),
            _ => tracing::error!("cpal mic stream error: {err}"),
        };
        let stream = build_capture_stream(
            &device,
            &config,
            sample_format,
            tx_inner,
            stop_flag.clone(),
            Some(delivered.clone()),
            None,
            0,
            sample_rate,
            channels,
            err_fn,
        )?;
        stream.play().context("start mic cpal stream")?;
        Ok((
            Self {
                stream: Some(stream),
                stop_flag,
                delivered,
                device_name,
                sample_rate,
                channels,
            },
            fwd_rx,
        ))
    }

    pub fn delivered_chunks(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.delivered)
    }

    pub fn stop(mut self) -> Result<()> {
        self.stop_flag.store(true, Ordering::Release);
        drop(self.stream.take());
        tracing::info!("Linux mic capture stopped");
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Supervised mic for recordings. Same design as `capture::windows`: a thread
// owns the stream and rebuilds it when it errors, stalls, the picked device
// leaves and returns, the default changes, or it sends only digital silence.
// The decisions are `capture::mic_reopen`; this is the thread acting on them.
// ---------------------------------------------------------------------------

const MIC_SUPERVISOR_POLL: Duration = Duration::from_millis(250);
const MIC_SUPERVISOR_STOP_STEP: Duration = Duration::from_millis(50);
/// cpal's ALSA host opens every PCM to list input devices, so a picked
/// device's presence is checked this often, not on every poll.
const MIC_DEVICE_LIST_INTERVAL: Duration = Duration::from_secs(2);

struct SupervisedMicStream {
    stream: Stream,
    stop_flag: Arc<AtomicBool>,
    err_flag: Arc<AtomicBool>,
    device_name: String,
    opened_at_ms: u64,
    generation: u32,
}

impl SupervisedMicStream {
    fn close(self) {
        self.stop_flag.store(true, Ordering::Release);
        drop(self.stream);
    }
}

fn open_supervised_mic(
    device_id: Option<&str>,
    tx: &mpsc::UnboundedSender<AudioChunk>,
    delivered: &Arc<AtomicU64>,
    clock: &Arc<crate::capture::mic_reopen::MicSignalClock>,
    generation: u32,
    error_reported: &Arc<AtomicBool>,
) -> Result<SupervisedMicStream> {
    let host = cpal::default_host();
    let device = find_input_device(&host, device_id)?;
    let device_name = device.name().unwrap_or_else(|_| "<unknown>".into());
    let chosen = pick_input_config(&device)?;
    let sample_format = chosen.sample_format();
    let config: StreamConfig = chosen.into();
    let sample_rate = config.sample_rate.0;
    let channels = config.channels;

    let stop_flag = Arc::new(AtomicBool::new(false));
    let err_flag = Arc::new(AtomicBool::new(false));
    let err_stop = Arc::clone(&stop_flag);
    let err_seen = Arc::clone(&err_flag);
    let take_reported = Arc::clone(error_reported);
    let err_fn = move |err: cpal::StreamError| {
        err_stop.store(true, Ordering::Release);
        if !err_seen.swap(true, Ordering::AcqRel) {
            let first_in_take = !take_reported.swap(true, Ordering::AcqRel);
            match err {
                cpal::StreamError::DeviceNotAvailable => {
                    tracing::warn!("cpal mic stream error (supervisor will rebuild): {err}")
                }
                _ if first_in_take => {
                    tracing::error!("cpal mic stream error (supervisor will rebuild): {err}")
                }
                _ => tracing::warn!("cpal mic stream error again (supervisor will rebuild): {err}"),
            }
        }
    };
    let stream = build_capture_stream(
        &device,
        &config,
        sample_format,
        tx.clone(),
        Arc::clone(&stop_flag),
        Some(Arc::clone(delivered)),
        Some(Arc::clone(clock)),
        generation,
        sample_rate,
        channels,
        err_fn,
    )?;
    stream.play().context("start mic cpal stream")?;
    tracing::info!(device = %device_name, sample_rate, channels, generation, "Linux mic stream opened");
    Ok(SupervisedMicStream {
        stream,
        stop_flag,
        err_flag,
        device_name,
        opened_at_ms: clock.now_ms(),
        generation,
    })
}

/// The microphone for a recording, rebuilt when it stops working.
pub struct MicSupervisor {
    stop: Arc<AtomicBool>,
    delivered: Arc<AtomicU64>,
    stats: Arc<StdMutex<crate::capture::mic_reopen::MicReopenStats>>,
    worker_done: Option<std::sync::mpsc::Receiver<()>>,
}

impl MicSupervisor {
    /// Starts the supervisor thread and tries the first open on it. Runs even
    /// when that open fails, and keeps retrying; the first error comes back
    /// beside it. Blocks for the first open, so call it off the runtime.
    pub fn start(
        device_id: Option<&str>,
    ) -> Result<(Self, mpsc::Receiver<AudioChunk>, Option<anyhow::Error>)> {
        const FIRST_OPEN_WAIT: Duration = Duration::from_secs(10);
        let (tx_inner, rx_inner) = mpsc::unbounded_channel::<AudioChunk>();
        let (fwd_tx, fwd_rx) = mpsc::channel::<AudioChunk>(32);
        tokio::spawn(forward(rx_inner, fwd_tx));

        let stop = Arc::new(AtomicBool::new(false));
        let delivered = Arc::new(AtomicU64::new(0));
        let stats = Arc::new(StdMutex::new(
            crate::capture::mic_reopen::MicReopenStats::default(),
        ));
        let clock = Arc::new(crate::capture::mic_reopen::MicSignalClock::new());
        let error_reported = Arc::new(AtomicBool::new(false));
        let explicit = device_id.map(str::to_owned);

        let (init_tx, init_rx) = std::sync::mpsc::channel::<Option<anyhow::Error>>();
        let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
        {
            let stop = Arc::clone(&stop);
            let delivered = Arc::clone(&delivered);
            let stats = Arc::clone(&stats);
            std::thread::Builder::new()
                .name("mic-supervisor".into())
                .spawn(move || {
                    let initial = match open_supervised_mic(
                        explicit.as_deref(),
                        &tx_inner,
                        &delivered,
                        &clock,
                        0,
                        &error_reported,
                    ) {
                        Ok(initial) => {
                            let _ = init_tx.send(None);
                            Some(initial)
                        }
                        Err(err) => {
                            let _ = init_tx.send(Some(err));
                            None
                        }
                    };
                    supervise_mic(
                        initial,
                        explicit,
                        tx_inner,
                        delivered,
                        clock,
                        error_reported,
                        stop,
                        stats,
                    );
                    let _ = done_tx.send(());
                })
                .context("spawn mic supervisor thread")?;
        }

        let first_error = match init_rx.recv_timeout(FIRST_OPEN_WAIT) {
            Ok(result) => result,
            Err(_) => {
                tracing::warn!(
                    "Linux mic is slow to open; the take starts and the mic joins when it opens"
                );
                None
            }
        };
        Ok((
            Self {
                stop,
                delivered,
                stats,
                worker_done: Some(done_rx),
            },
            fwd_rx,
            first_error,
        ))
    }

    pub fn delivered_chunks(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.delivered)
    }

    pub fn reopen_stats(&self) -> Arc<StdMutex<crate::capture::mic_reopen::MicReopenStats>> {
        Arc::clone(&self.stats)
    }

    pub fn stop(mut self) -> Result<()> {
        self.stop.store(true, Ordering::Release);
        if self
            .worker_done
            .take()
            .is_some_and(|done| done.recv_timeout(Duration::from_secs(2)).is_err())
        {
            tracing::warn!("Linux mic supervisor stop timed out; worker remains cancelled");
        }
        tracing::info!("Linux mic capture stopped");
        Ok(())
    }
}

impl Drop for MicSupervisor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

#[allow(clippy::too_many_arguments)]
fn supervise_mic(
    initial: Option<SupervisedMicStream>,
    explicit: Option<String>,
    tx: mpsc::UnboundedSender<AudioChunk>,
    delivered: Arc<AtomicU64>,
    clock: Arc<crate::capture::mic_reopen::MicSignalClock>,
    error_reported: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    stats: Arc<StdMutex<crate::capture::mic_reopen::MicReopenStats>>,
) {
    use crate::capture::mic_reopen::{
        match_input_device, MicAction, MicObservation, MicReopenPolicy,
    };

    let mut next_generation = 1u32;
    let mut policy = MicReopenPolicy::new();
    if initial.is_none() {
        policy.record_first_open_failed(clock.now_ms());
    }
    let mut current = initial;
    let mut device_list: Option<(Instant, Vec<String>)> = None;
    'outer: loop {
        let mut waited = Duration::ZERO;
        while waited < MIC_SUPERVISOR_POLL {
            std::thread::sleep(MIC_SUPERVISOR_STOP_STEP);
            waited += MIC_SUPERVISOR_STOP_STEP;
            if stop.load(Ordering::Acquire) {
                break 'outer;
            }
        }

        let host = cpal::default_host();
        let current_name = current.as_ref().map(|c| c.device_name.clone());
        let (target_present, current_is_target, reopen_on) = match explicit.as_deref() {
            Some(target) => {
                let stale = device_list
                    .as_ref()
                    .is_none_or(|(at, _)| at.elapsed() >= MIC_DEVICE_LIST_INTERVAL);
                if stale {
                    let listed = host
                        .input_devices()
                        .map_err(|err| err.to_string())
                        .and_then(|devices| {
                            devices
                                .map(|d| d.name().map_err(|err| err.to_string()))
                                .collect::<std::result::Result<Vec<_>, _>>()
                        });
                    match listed {
                        Ok(devices) => device_list = Some((Instant::now(), devices)),
                        Err(err) => {
                            tracing::debug!("mic supervisor: listing input devices failed: {err}");
                            continue;
                        }
                    }
                }
                let devices = device_list
                    .as_ref()
                    .map(|(_, d)| d.as_slice())
                    .unwrap_or(&[]);
                let matched = match_input_device(devices, target).map(str::to_owned);
                (
                    matched.is_some(),
                    matched.is_some() && matched == current_name,
                    matched,
                )
            }
            None => {
                let default = host.default_input_device().and_then(|d| d.name().ok());
                (
                    default.is_some() || current.is_some(),
                    default.is_none() || default == current_name,
                    None,
                )
            }
        };

        let now = clock.now_ms();
        let opened_at_ms = current.as_ref().map_or(now, |c| c.opened_at_ms);
        let observation = MicObservation {
            now_ms: now,
            stream_open: current.is_some(),
            errored: current
                .as_ref()
                .is_some_and(|c| c.err_flag.load(Ordering::Acquire)),
            explicit: explicit.is_some(),
            target_present,
            current_is_target,
            // Linux has no per-app microphone switch (a Flatpak portal
            // permission would show up as an open failure instead).
            access_denied: false,
            opened_at_ms,
            last_delivery_ms: clock
                .last_delivery_ms()
                .filter(|at| current.is_some() && *at >= opened_at_ms),
            last_signal_ms: clock.last_signal_ms(),
        };

        match policy.decide(&observation) {
            MicAction::Keep => {}
            MicAction::Close => {
                if let Some(stream) = current.take() {
                    stream.close();
                }
                policy.record_close(now);
                tracing::warn!("selected microphone disconnected; waiting for it to return");
            }
            MicAction::Reopen(reason) => {
                if let Some(stream) = current.take() {
                    stream.close();
                }
                let opened = open_supervised_mic(
                    reopen_on.as_deref(),
                    &tx,
                    &delivered,
                    &clock,
                    next_generation,
                    &error_reported,
                );
                next_generation = next_generation.wrapping_add(1);
                let ok = opened.is_ok();
                match opened {
                    Ok(next) => {
                        if stop.load(Ordering::Acquire) {
                            next.close();
                            break 'outer;
                        }
                        tracing::info!(reason = reason.as_str(), "Linux mic stream reopened");
                        current = Some(next);
                    }
                    Err(err) => tracing::debug!(
                        reason = reason.as_str(),
                        "Linux mic reopen failed (retrying): {err:#}"
                    ),
                }
                policy.record_attempt(reason, ok, clock.now_ms());
                if let Ok(mut shared) = stats.lock() {
                    *shared = policy.stats().clone();
                }
            }
        }
    }
    if let Some(stream) = current.take() {
        stream.close();
    }
}

/// Result of a short pre-flight microphone test.
#[derive(Clone, Debug)]
pub struct MicSignalCheck {
    pub device_name: String,
    pub level: f32,
    pub has_input: bool,
}

/// Open the mic briefly and report the loudest level heard. A real test: a
/// muted or dead input reports `has_input: false`.
///
/// Runs on a blocking thread: opening an ALSA device (and, for a picked one,
/// listing every PCM) waits on the sound server, and cpal wants its stream
/// opened and closed on one thread, so the whole check stays on that thread.
pub async fn check_input_signal_with_updates<F>(
    device_id: Option<&str>,
    duration: Duration,
    on_level: F,
) -> Result<MicSignalCheck>
where
    F: FnMut(f32) + Send + 'static,
{
    let requested = device_id.map(str::to_owned);
    let runtime = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        runtime.block_on(check_input_signal_here(requested, duration, on_level))
    })
    .await
    .context("join mic check")?
}

async fn check_input_signal_here<F>(
    requested: Option<String>,
    duration: Duration,
    mut on_level: F,
) -> Result<MicSignalCheck>
where
    F: FnMut(f32) + Send,
{
    // `MicCapturer` spawns its forwarding task on the runtime `block_on`
    // entered.
    let (capturer, mut rx) = MicCapturer::start_with_device(requested.as_deref())?;
    let device_name = capturer.device_name.clone();
    let deadline = tokio::time::Instant::now() + duration;
    let mut max_level = 0.0f32;
    let mut last_update = tokio::time::Instant::now() - Duration::from_millis(100);
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(deadline) => break,
            maybe_chunk = rx.recv() => {
                let Some(chunk) = maybe_chunk else { break };
                let level = crate::capture::level::samples_level(&chunk.samples);
                max_level = max_level.max(level);
                if last_update.elapsed() >= Duration::from_millis(50) {
                    on_level(level);
                    last_update = tokio::time::Instant::now();
                }
            }
        }
    }
    if let Err(err) = capturer.stop() {
        tracing::warn!("mic signal check stop failed: {err:#}");
    }
    Ok(MicSignalCheck {
        device_name,
        level: max_level,
        has_input: crate::capture::level::level_has_input(max_level),
    })
}

// ===========================================================================
// System audio: the default sink's monitor through libavdevice `pulse`
// ===========================================================================

/// PulseAudio's name for the monitor of whatever the default output is.
/// PipeWire's pulse server resolves it the same way.
const DEFAULT_MONITOR: &str = "@DEFAULT_MONITOR@";
/// 20 ms of 48 kHz stereo s16: small enough to keep audio close to video.
const MONITOR_FRAGMENT_BYTES: u32 = 48_000 / 50 * 2 * 2;

pub struct LoopbackCapturer {
    stop: Arc<AtomicBool>,
    done: Option<std::sync::mpsc::Receiver<()>>,
    pub sample_rate: u32,
    pub channels: u16,
}

impl LoopbackCapturer {
    pub fn start() -> Result<(Self, mpsc::Receiver<AudioChunk>)> {
        Self::start_from(DEFAULT_MONITOR)
    }

    /// Record a PulseAudio source by name (`<sink>.monitor` for a sink).
    pub fn start_from(source: &str) -> Result<(Self, mpsc::Receiver<AudioChunk>)> {
        crate::encoder::Mp4Encoder::init_global();
        ffmpeg::device::register_all();
        let format = ffmpeg::device::input::audio()
            .find(|f| f.name() == "pulse")
            .ok_or_else(|| anyhow!("this FFmpeg has no PulseAudio input (libavdevice pulse)"))?;
        let mut options = ffmpeg::Dictionary::new();
        options.set("sample_rate", &TARGET_SAMPLE_RATE.to_string());
        options.set("channels", "2");
        options.set("fragment_size", &MONITOR_FRAGMENT_BYTES.to_string());
        // What the sound settings show for this stream.
        options.set("name", crate::edition::APP_NAME);
        options.set("stream_name", "System audio");
        let input = match ffmpeg::format::open_with(source, &format, options) {
            Ok(ffmpeg::format::context::Context::Input(input)) => input,
            Ok(_) => bail!("pulse opened as an output"),
            Err(err) => bail!(
                "could not record system audio from the sound server ({source}): {err}. \
                 Is PulseAudio or PipeWire running?"
            ),
        };
        let stream = input
            .streams()
            .best(ffmpeg::media::Type::Audio)
            .ok_or_else(|| anyhow!("system audio input has no audio stream"))?;
        let stream_index = stream.index();
        let params = stream.parameters();
        // SAFETY: reads plain fields of the stream's codec parameters, which
        // live as long as `input`.
        let (codec_id, sample_rate, channels) = unsafe {
            let p = params.as_ptr();
            (
                (*p).codec_id,
                (*p).sample_rate.max(1) as u32,
                (*p).ch_layout.nb_channels.max(1) as u16,
            )
        };
        if codec_id != ffmpeg::ffi::AVCodecID::AV_CODEC_ID_PCM_S16LE {
            bail!("system audio arrived as {codec_id:?}, expected 16-bit PCM");
        }

        let (tx, rx) = mpsc::channel::<AudioChunk>(64);
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
        std::thread::Builder::new()
            .name("system-audio".into())
            .spawn(move || {
                read_monitor(input, stream_index, sample_rate, channels, tx, thread_stop);
                let _ = done_tx.send(());
            })
            .context("spawn system audio thread")?;
        tracing::info!(
            source,
            sample_rate,
            channels,
            "Linux system audio capture started"
        );
        Ok((
            Self {
                stop,
                done: Some(done_rx),
                sample_rate,
                channels,
            },
            rx,
        ))
    }

    pub fn stop(mut self) -> Result<()> {
        self.stop.store(true, Ordering::Release);
        // A fragment arrives every 20 ms; the reader notices within one.
        if self
            .done
            .take()
            .is_some_and(|done| done.recv_timeout(Duration::from_millis(500)).is_err())
        {
            tracing::warn!("system audio reader did not stop in time; it exits on its next read");
        }
        tracing::info!("Linux system audio capture stopped");
        Ok(())
    }
}

impl Drop for LoopbackCapturer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

fn read_monitor(
    mut input: ffmpeg::format::context::Input,
    stream_index: usize,
    sample_rate: u32,
    channels: u16,
    tx: mpsc::Sender<AudioChunk>,
    stop: Arc<AtomicBool>,
) {
    let mut chunks: u64 = 0;
    let mut packet = ffmpeg::Packet::empty();
    while !stop.load(Ordering::Acquire) {
        if let Err(err) = packet.read(&mut input) {
            if !matches!(err, ffmpeg::Error::Other { errno } if errno == libc::EAGAIN) {
                tracing::warn!("system audio read ended: {err}");
                break;
            }
            continue;
        }
        if packet.stream() != stream_index {
            continue;
        }
        let Some(data) = packet.data() else { continue };
        let captured_at = Instant::now();
        let samples = s16le_to_f32(data);
        // The input stamps a packet with the clock on the wall, less how long
        // the sound server had it.
        // SAFETY: reads a clock.
        let wall = unsafe { ffmpeg::ffi::av_gettime() };
        let ago = packet.pts().map_or(0, |pts| (wall - pts).clamp(0, 1_000_000));
        let recorded_at = captured_at.checked_sub(Duration::from_micros(ago as u64)).unwrap_or(captured_at);
        if samples.is_empty() {
            continue;
        }
        match tx.try_send(AudioChunk {
            samples,
            sample_rate,
            channels,
            captured_at,
            recorded_at,
            generation: 0,
        }) {
            Ok(()) => chunks += 1,
            Err(mpsc::error::TrySendError::Full(_)) => {}
            Err(mpsc::error::TrySendError::Closed(_)) => break,
        }
    }
    tracing::info!(chunks, "system audio reader finished");
}

/// Interleaved signed 16-bit little-endian PCM to f32 in -1..1.
pub fn s16le_to_f32(data: &[u8]) -> Vec<f32> {
    data.chunks_exact(2)
        .map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32_768.0)
        .collect()
}

// ===========================================================================
// Shared cpal plumbing
// ===========================================================================

/// ALSA device names worth offering in the mic picker. ALSA lists every
/// plugin and every PCM of every card (`front:`, `surround51:`, `dmix:`,
/// `hw:`...); most are outputs, raw hardware the sound server already holds,
/// or duplicates. `default` follows the desktop's chosen input, `pulse` and
/// `pipewire` are the sound servers, and `sysdefault:CARD=...` is each card's
/// own input.
pub fn offered_input_device(name: &str) -> bool {
    matches!(name, "default" | "pulse" | "pipewire") || name.starts_with("sysdefault:")
}

pub fn list_input_devices() -> Result<Vec<(String, bool)>> {
    let host = cpal::default_host();
    let default_name = host
        .default_input_device()
        .and_then(|d| d.name().ok())
        .unwrap_or_default();
    let mut out: Vec<(String, bool)> = Vec::new();
    for device in host.input_devices().context("enumerate input devices")? {
        if let Ok(name) = device.name() {
            if !offered_input_device(&name) || out.iter().any(|(n, _)| *n == name) {
                continue;
            }
            let is_default = !default_name.is_empty() && name == default_name;
            out.push((name, is_default));
        }
    }
    // The default first, as the other platforms list it.
    out.sort_by_key(|(_, is_default)| !is_default);
    Ok(out)
}

async fn forward(mut rx: mpsc::UnboundedReceiver<AudioChunk>, tx: mpsc::Sender<AudioChunk>) {
    while let Some(chunk) = rx.recv().await {
        if tx.send(chunk).await.is_err() {
            break;
        }
    }
}

fn pick_input_config(device: &cpal::Device) -> Result<cpal::SupportedStreamConfig> {
    let mut ranges: Vec<SupportedStreamConfigRange> = device
        .supported_input_configs()
        .context("enumerate input configs")?
        .collect();
    if ranges.is_empty() {
        bail!("device exposes no input configs");
    }
    ranges.sort_by_key(|range| {
        let fmt_penalty = if range.sample_format() == SampleFormat::F32 {
            0
        } else {
            10
        };
        let chan_penalty = (range.channels() as i32 - TARGET_CHANNELS as i32).abs();
        let rate_penalty = if range.min_sample_rate().0 <= TARGET_SAMPLE_RATE
            && range.max_sample_rate().0 >= TARGET_SAMPLE_RATE
        {
            0
        } else {
            let mid = (range.min_sample_rate().0 + range.max_sample_rate().0) / 2;
            ((mid as i64) - (TARGET_SAMPLE_RATE as i64)).abs() as i32
        };
        fmt_penalty + chan_penalty + rate_penalty
    });
    let chosen = ranges.into_iter().next().expect("ranges is not empty");
    let rate = if chosen.min_sample_rate().0 <= TARGET_SAMPLE_RATE
        && chosen.max_sample_rate().0 >= TARGET_SAMPLE_RATE
    {
        cpal::SampleRate(TARGET_SAMPLE_RATE)
    } else {
        chosen.max_sample_rate()
    };
    Ok(chosen.with_sample_rate(rate))
}

#[allow(clippy::too_many_arguments)]
fn build_capture_stream<E>(
    device: &cpal::Device,
    config: &StreamConfig,
    sample_format: SampleFormat,
    tx: mpsc::UnboundedSender<AudioChunk>,
    stop_flag: Arc<AtomicBool>,
    delivered: Option<Arc<AtomicU64>>,
    signal: Option<Arc<crate::capture::mic_reopen::MicSignalClock>>,
    generation: u32,
    sample_rate: u32,
    channels: u16,
    err_fn: E,
) -> Result<Stream>
where
    E: FnMut(cpal::StreamError) + Send + 'static,
{
    macro_rules! build_typed {
        ($t:ty) => {{
            let tx = tx.clone();
            let stop_flag = stop_flag.clone();
            let delivered = delivered.clone();
            let signal = signal.clone();
            device
                .build_input_stream(
                    config,
                    move |data: &[$t], info: &cpal::InputCallbackInfo| {
                        if stop_flag.load(Ordering::Acquire) {
                            return;
                        }
                        let captured_at = Instant::now();
                        let recorded_at = recorded_at(info);
                        let samples: Vec<f32> = data.iter().map(|s| f32::from_sample(*s)).collect();
                        if let Some(signal) = signal.as_ref() {
                            signal.note(&samples);
                        }
                        let _ = tx.send(AudioChunk {
                            samples,
                            sample_rate,
                            channels,
                            captured_at,
                            recorded_at,
                            generation,
                        });
                        if let Some(delivered) = delivered.as_ref() {
                            delivered.fetch_add(1, Ordering::Relaxed);
                        }
                    },
                    err_fn,
                    None,
                )
                .context("build_input_stream")?
        }};
    }
    let stream = match sample_format {
        SampleFormat::F32 => build_typed!(f32),
        SampleFormat::I16 => build_typed!(i16),
        SampleFormat::U16 => build_typed!(u16),
        SampleFormat::I32 => build_typed!(i32),
        SampleFormat::U8 => build_typed!(u8),
        other => bail!("unsupported cpal sample format: {other:?}"),
    };
    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wayland_sessions_never_record_through_xwayland() {
        assert_eq!(backend_for("wayland", true, true), Backend::Wayland);
        assert_eq!(backend_for("x11", true, false), Backend::X11);
        // An X11 session wins even with a nested Wayland socket around.
        assert_eq!(backend_for("x11", true, true), Backend::X11);
        // A TTY or SSH session with an X server (Xvfb, forwarding) records.
        assert_eq!(backend_for("tty", true, false), Backend::X11);
        assert_eq!(backend_for("", true, false), Backend::X11);
        // A compositor started from a console (logind says tty), XWayland up.
        assert_eq!(backend_for("tty", true, true), Backend::Wayland);
        assert_eq!(backend_for("", false, true), Backend::Wayland);
        assert_eq!(backend_for("", false, false), Backend::NoDisplay);
    }

    #[test]
    fn wayland_takes_the_dialogs_pick_and_refuses_x11_ids() {
        let sources = wayland_sources();
        assert_eq!(sources.displays.len(), 1);
        assert!(sources.windows.is_empty());
        assert!(wayland_source_supported(None).is_ok());
        let id = sources.displays[0].id;
        assert!(wayland_source_supported(Some(&CaptureSourceDto::Display { id })).is_ok());
        for (source, code) in [
            (
                CaptureSourceDto::Window { id: 0x400001 },
                "wayland_pick_in_dialog",
            ),
            (
                CaptureSourceDto::Area {
                    display_id: id,
                    x: 0.0,
                    y: 0.0,
                    width: 10.0,
                    height: 10.0,
                },
                "wayland_area_unsupported",
            ),
        ] {
            let err = wayland_source_supported(Some(&source)).unwrap_err();
            assert_eq!(
                crate::capture::failure::of(&err).map(|f| f.reason),
                Some(code)
            );
        }
    }

    #[test]
    fn unsupported_backends_say_what_to_do() {
        assert_eq!(unsupported_reason(Backend::X11), None);
        assert_eq!(unsupported_reason(Backend::Wayland), None);
        let wayland = unsupported_reason(Backend::WaylandNoPortal).unwrap();
        assert!(wayland.contains("xdg-desktop-portal") && wayland.contains("X11"));
        let none = unsupported_reason(Backend::NoDisplay).unwrap();
        assert!(none.contains("DISPLAY"));
        for reason in [wayland, none] {
            assert!(!reason.contains("not supported on Linux yet"));
        }
    }

    #[test]
    fn an_area_is_local_to_its_display_and_clamped_even() {
        // Second display at x=1920.
        let display = (1920, 0, 1280, 1024);
        assert_eq!(
            area_rect(display, 100.0, 50.0, 641.0, 481.0),
            Rect {
                x: 2020,
                y: 50,
                width: 640,
                height: 480
            }
        );
        // Hanging off the right/bottom edge: clamped into the display.
        assert_eq!(
            area_rect(display, 1200.0, 1000.0, 500.0, 500.0),
            Rect {
                x: 3120,
                y: 1000,
                width: 80,
                height: 24
            }
        );
        // Negative origin clamps to the display's corner.
        assert_eq!(
            area_rect((0, 0, 1920, 1080), -10.0, -10.0, 100.0, 100.0),
            Rect {
                x: 0,
                y: 0,
                width: 100,
                height: 100
            }
        );
    }

    #[test]
    fn only_the_on_screen_part_of_a_rect_is_read() {
        let rect = Rect {
            x: -100,
            y: 50,
            width: 400,
            height: 300,
        };
        let (part, ox, oy) = visible_part(rect, 1920, 1080).unwrap();
        assert_eq!(
            part,
            Rect {
                x: 0,
                y: 50,
                width: 300,
                height: 300
            }
        );
        assert_eq!((ox, oy), (100, 0));
        let inside = Rect {
            x: 10,
            y: 10,
            width: 20,
            height: 20,
        };
        assert_eq!(visible_part(inside, 1920, 1080), Some((inside, 0, 0)));
        assert_eq!(
            visible_part(
                Rect {
                    x: 2000,
                    y: 0,
                    width: 10,
                    height: 10
                },
                1920,
                1080
            ),
            None
        );
    }

    #[test]
    fn a_full_video_channel_waits_for_the_recorder_or_for_stop() {
        use std::sync::atomic::AtomicBool;
        let frame = |n: u8| super::VideoFrame {
            bgra: vec![n; 4],
            width: 1,
            height: 1,
            captured_at: std::time::Instant::now(),
        };
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        tx.try_send(frame(1)).unwrap();
        let stopping = AtomicBool::new(false);
        let reader = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(30));
            let first = rx.try_recv().unwrap().bgra[0];
            (first, rx)
        });
        // Waits instead of dropping the newest frame.
        assert_eq!(super::send_waiting(&tx, frame(2), &stopping), Ok(()));
        let (first, mut rx) = reader.join().unwrap();
        assert_eq!(first, 1);
        assert_eq!(rx.try_recv().unwrap().bgra[0], 2);
        // Full and stopping: gives up rather than block `stop`.
        tx.try_send(frame(3)).unwrap();
        stopping.store(true, std::sync::atomic::Ordering::Release);
        assert_eq!(super::send_waiting(&tx, frame(4), &stopping), Err(()));
    }

    /// The start error and the source-ended notice show these through
    /// `i18n::localize_message`, which only translates a sentence that is a
    /// `native.errors` value word for word.
    #[test]
    fn failure_sentences_have_a_catalog_code() {
        for sentence in [
            super::WAYLAND_NO_PORTAL,
            super::NO_DISPLAY,
            super::DISPLAY_DISCONNECTED,
            super::X_SERVER_GONE,
            super::SCREEN_SHARE_ENDED,
            super::CAMERA_ENDED,
        ] {
            assert!(crate::i18n::has_error_code(sentence), "{sentence}");
        }
    }

    #[test]
    fn a_letterboxed_window_is_placed_in_output_pixels() {
        // A 1000x500 window letterboxed into an 800x600 frame encoded at
        // 400x300: full width, 100 px bars top and bottom in the frame.
        let placement = super::letterbox_placement((1000, 500), (800, 600), (0.5, 0.5));
        assert_eq!(
            placement,
            crate::cursor_track::ContentPlacement {
                x: 0.0,
                y: 50.0,
                width: 400.0,
                height: 200.0,
            }
        );
    }

    #[test]
    fn a_resized_window_fits_inside_the_frame_with_bars() {
        // Twice as wide: full width, bars top and bottom.
        assert_eq!(fit_inside(800, 300, 400, 300), (0, 75, 400, 150));
        // Same shape, smaller: scaled up to fill.
        assert_eq!(fit_inside(200, 150, 400, 300), (0, 0, 400, 300));
        // Taller: bars left and right.
        assert_eq!(fit_inside(300, 600, 400, 300), (125, 0, 150, 300));
    }

    #[test]
    fn an_odd_window_is_cropped_by_its_odd_pixel_not_scaled() {
        // 801x601 records as 800x600: the extra column and row are cut.
        assert!(within_rounding(801, 601, 800, 600));
        assert!(within_rounding(800, 600, 800, 600));
        assert!(within_rounding(801, 600, 800, 600));
        // A real resize (or a shrink) is scaled.
        assert!(!within_rounding(802, 600, 800, 600));
        assert!(!within_rounding(799, 600, 800, 600));
        assert!(!within_rounding(800, 599, 800, 600));
        let window = Rect {
            x: 13,
            y: 7,
            width: 801,
            height: 601,
        };
        assert_eq!(
            window_read(window, 800, 600),
            WindowRead::Exact(Rect {
                x: 13,
                y: 7,
                width: 800,
                height: 600
            })
        );
        let resized = Rect {
            width: 1001,
            ..window
        };
        assert_eq!(window_read(resized, 800, 600), WindowRead::Scaled(resized));
    }

    #[test]
    fn a_fixed_take_moves_with_its_display_and_ends_when_it_is_gone() {
        // A region at (100, 50) on a display at x=1920; the display on its
        // left was unplugged and it moved to x=0.
        let rect = Rect {
            x: 2020,
            y: 50,
            width: 640,
            height: 480,
        };
        let moved = reanchor(rect, (1920, 0), Some((0, 0, 1920, 1080))).unwrap();
        assert_eq!(
            moved.rect,
            Rect {
                x: 100,
                y: 50,
                ..rect
            }
        );
        assert_eq!(
            visible_within(moved.rect, moved.bounds),
            Some((moved.rect, 0, 0))
        );
        let same = reanchor(rect, (1920, 0), Some((1920, 0, 1280, 1024))).unwrap();
        assert_eq!(same.rect, rect);
        assert_eq!(reanchor(rect, (1920, 0), None), None);
    }

    #[test]
    fn a_shrunk_display_keeps_the_frame_size_and_reads_only_itself() {
        // A whole 1920x1080 display at x=0, with another display at x=1920.
        // Its mode drops to 1280x720 (the neighbour may move left to x=1280):
        // the frame stays 1920x1080, only the 1280x720 is read, the rest is
        // black.
        let whole = Rect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let shrunk = reanchor(whole, (0, 0), Some((0, 0, 1280, 720))).unwrap();
        assert_eq!(shrunk.rect, whole);
        assert_eq!(
            visible_within(shrunk.rect, shrunk.bounds),
            Some((
                Rect {
                    x: 0,
                    y: 0,
                    width: 1280,
                    height: 720
                },
                0,
                0
            ))
        );

        // A 600x400 region at (1000, 500) on a display at x=1920 that is
        // now 1280x720 and at x=2560: the region moves with it and is cut
        // at the display's new right and bottom edges.
        let region = Rect {
            x: 2920,
            y: 500,
            width: 600,
            height: 400,
        };
        let moved = reanchor(region, (1920, 0), Some((2560, 0, 1280, 720))).unwrap();
        assert_eq!(
            moved.rect,
            Rect {
                x: 3560,
                y: 500,
                ..region
            }
        );
        let (part, off_x, off_y) = visible_within(moved.rect, moved.bounds).unwrap();
        assert_eq!(
            part,
            Rect {
                x: 3560,
                y: 500,
                width: 280,
                height: 220
            }
        );
        assert_eq!((off_x, off_y), (0, 0));
        assert!(part.x + part.width as i32 <= 2560 + 1280);
        assert!(part.y + part.height as i32 <= 720);

        // A region wholly past the shrunk display's edge reads nothing.
        let past = reanchor(
            Rect {
                x: 1500,
                y: 800,
                width: 200,
                height: 200,
            },
            (0, 0),
            Some((0, 0, 1280, 720)),
        )
        .unwrap();
        assert_eq!(visible_within(past.rect, past.bounds), None);
    }

    #[test]
    fn only_what_was_read_survives_blanking() {
        let (w, h) = (4u32, 3u32);
        let mut frame = vec![9u8; (w * h * 4) as usize];
        let part = Rect {
            x: 10,
            y: 10,
            width: 2,
            height: 2,
        };
        blank_outside(&mut frame, w, h, Some((part, 1, 0)));
        let lit: Vec<(u32, u32)> = (0..h)
            .flat_map(|y| (0..w).map(move |x| (x, y)))
            .filter(|&(x, y)| frame[((y * w + x) * 4) as usize] != 0)
            .collect();
        assert_eq!(lit, vec![(1, 0), (2, 0), (1, 1), (2, 1)]);
        blank_outside(&mut frame, w, h, None);
        assert!(frame.iter().all(|&b| b == 0));
    }

    #[test]
    fn the_backend_is_probed_once_and_a_missing_portal_asked_again() {
        let fresh = Duration::from_millis(10);
        let stale = NO_PORTAL_RECHECK + Duration::from_secs(1);
        assert_eq!(cache_use(None), CacheUse::Probe);
        assert_eq!(cache_use(Some((Backend::X11, stale))), CacheUse::Serve);
        assert_eq!(cache_use(Some((Backend::Wayland, stale))), CacheUse::Serve);
        assert_eq!(
            cache_use(Some((Backend::NoDisplay, fresh))),
            CacheUse::Probe
        );
        assert_eq!(
            cache_use(Some((Backend::WaylandNoPortal, fresh))),
            CacheUse::Serve
        );
        assert_eq!(
            cache_use(Some((Backend::WaylandNoPortal, stale))),
            CacheUse::ServeAndRecheck
        );
    }

    #[test]
    fn an_end_reason_keeps_the_first_cause() {
        let ended = EndReason::default();
        assert_eq!(ended.get(), None);
        ended.clone().set(DISPLAY_DISCONNECTED);
        ended.set(X_SERVER_GONE);
        assert_eq!(ended.get().as_deref(), Some(DISPLAY_DISCONNECTED));
    }

    #[test]
    fn the_cursor_is_drawn_at_its_hotspot_with_alpha() {
        // 4x4 grey frame at root (10, 10); a 2x2 cursor, hotspot (1, 1), at
        // root (12, 12): its top-left lands on frame pixel (1, 1).
        let mut frame = vec![100u8; 4 * 4 * 4];
        let opaque_red = 0xff_ff_00_00u32;
        let half_white = 0x80_80_80_80u32; // premultiplied 50% white
        let transparent = 0u32;
        composite_cursor(
            &mut frame,
            4,
            4,
            (10, 10),
            (12, 12),
            (1, 1),
            2,
            2,
            &[opaque_red, half_white, transparent, opaque_red],
        );
        let px = |x: usize, y: usize| &frame[(y * 4 + x) * 4..(y * 4 + x) * 4 + 3];
        assert_eq!(px(1, 1), &[0, 0, 255], "opaque red over grey is red (BGR)");
        assert_eq!(px(2, 1), &[178, 178, 178], "50% white over 100 grey");
        assert_eq!(px(1, 2), &[100, 100, 100], "transparent leaves the frame");
        assert_eq!(px(2, 2), &[0, 0, 255]);
        assert_eq!(px(0, 0), &[100, 100, 100]);
    }

    #[test]
    fn a_cursor_partly_off_the_frame_is_clipped() {
        let mut frame = vec![0u8; 2 * 2 * 4];
        composite_cursor(
            &mut frame,
            2,
            2,
            (0, 0),
            (0, 0),
            (1, 1),
            3,
            3,
            &[0xffff_ffff; 9],
        );
        assert!(frame.iter().all(|&b| b == 255));
    }

    #[test]
    fn s16_pcm_converts_to_unit_floats() {
        let pcm = [0x00, 0x80, 0x00, 0x00, 0xff, 0x7f];
        let f = s16le_to_f32(&pcm);
        assert_eq!(f[0], -1.0);
        assert_eq!(f[1], 0.0);
        assert!((f[2] - 0.99997).abs() < 1e-4);
    }

    #[test]
    fn the_mic_picker_offers_inputs_not_every_alsa_pcm() {
        for name in ["default", "pulse", "pipewire", "sysdefault:CARD=PCH"] {
            assert!(offered_input_device(name), "{name}");
        }
        for name in [
            "hw:CARD=PCH,DEV=0",
            "plughw:CARD=PCH,DEV=0",
            "front:CARD=PCH,DEV=0",
            "dmix:CARD=PCH",
            "null",
        ] {
            assert!(!offered_input_device(name), "{name}");
        }
    }
}

/// Run against a real X server and sound server only when
/// `CLIPY_X11_TEST_DISPLAY` names one; skipped otherwise.
#[cfg(test)]
mod live_tests {
    use super::*;

    /// The live display, held for the whole test: every live X11 test in
    /// the crate shares one server, its windows and its pointer.
    fn live_display() -> Option<(String, parking_lot::MutexGuard<'static, ()>)> {
        let display = std::env::var("CLIPY_X11_TEST_DISPLAY").ok()?;
        let guard = crate::cursor_track::linux_input::live_x11_test_lock();
        std::env::set_var("DISPLAY", &display);
        Some((display, guard))
    }

    #[tokio::test]
    async fn captures_the_primary_display_at_the_requested_rate() {
        let Some(_live) = live_display() else {
            return;
        };
        let (capturer, mut handles) = ScreenCapturer::start(30, None, None).await.expect("start");
        assert!(handles.width >= 2 && handles.height >= 2);
        let deadline = Instant::now() + Duration::from_secs(1);
        let mut frames = 0;
        while Instant::now() < deadline {
            if let Ok(Some(frame)) =
                tokio::time::timeout(Duration::from_millis(200), handles.video_rx.recv()).await
            {
                assert_eq!(frame.bgra.len(), (frame.width * frame.height * 4) as usize);
                frames += 1;
            }
        }
        capturer.stop().await.unwrap();
        // ~30 in a second; allow for a loaded machine.
        assert!(frames >= 20, "only {frames} frames in a second");
    }

    /// How fast the X11 path reads the whole display, with a consumer that
    /// only takes the frames. `CLIPY_CAPTURE_BENCH=1` turns it on; it prints
    /// the rate reached when asked for 30 and for 120 frames a second.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn full_display_capture_rate() {
        if std::env::var_os("CLIPY_CAPTURE_BENCH").is_none() {
            return;
        }
        let Some(_live) = live_display() else {
            return;
        };
        for fps in [30, 120] {
            let (capturer, mut handles) =
                ScreenCapturer::start(fps, None, None).await.expect("start");
            while handles.video_rx.try_recv().is_ok() {}
            let started = Instant::now();
            let mut frames = 0u32;
            while started.elapsed() < Duration::from_secs(4) {
                if let Ok(Some(_)) =
                    tokio::time::timeout(Duration::from_millis(200), handles.video_rx.recv()).await
                {
                    frames += 1;
                }
            }
            let rate = frames as f64 / started.elapsed().as_secs_f64();
            capturer.stop().await.unwrap();
            eprintln!(
                "{}x{} asked {fps} fps: {rate:.1} fps",
                handles.width, handles.height
            );
        }
    }

    /// The default ALSA input (PulseAudio/PipeWire) delivers audio at its
    /// real rate: the samples received match the time elapsed.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_default_mic_delivers_audio_in_real_time() {
        if std::env::var_os("CLIPY_TEST_MIC").is_none() {
            return;
        }
        let Some(_live) = live_display() else {
            return;
        };
        let (mic, mut rx) = MicCapturer::start().expect("open the default mic");
        let started = Instant::now();
        let mut frames = 0usize;
        let mut chunks = 0;
        let mut peak = 0.0f32;
        let mut rate = 0;
        // Timed from the first buffer: opening the stream has its own delay.
        let mut first: Option<(Instant, usize)> = None;
        while started.elapsed() < Duration::from_secs(3) {
            if let Ok(Some(c)) = tokio::time::timeout(Duration::from_millis(500), rx.recv()).await {
                let len = c.samples.len() / c.channels as usize;
                first.get_or_insert((c.captured_at, len));
                frames += len;
                rate = c.sample_rate;
                peak = c.samples.iter().fold(peak, |p, s| p.max(s.abs()));
                chunks += 1;
            }
        }
        let (first_at, first_len) = first.expect("no mic audio at all");
        let elapsed = first_at.elapsed().as_secs_f64();
        mic.stop().unwrap();
        let seconds = (frames - first_len) as f64 / rate.max(1) as f64;
        eprintln!("{chunks} chunks, {seconds:.2} s of audio in {elapsed:.2} s, peak {peak}");
        assert!(
            (seconds - elapsed).abs() < 0.25,
            "{seconds:.2} s of audio in {elapsed:.2} s"
        );
        assert!(peak > 0.01, "the mic is silent");
    }

    /// A RandR monitor removed mid-take ends the capture with the reason
    /// instead of freezing it. Uses a virtual monitor (`xrandr
    /// --setmonitor`), so it needs `xrandr` and leaves the real layout alone.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_unplugged_display_ends_the_capture_with_a_reason() {
        let Some((display, _live)) = live_display() else {
            return;
        };
        let xrandr = |args: &[&str]| {
            std::process::Command::new("xrandr")
                .env("DISPLAY", &display)
                .args(args)
                .status()
                .is_ok_and(|s| s.success())
        };
        let name = "CLIPYTEST";
        let _ = xrandr(&["--delmonitor", name]);
        if !xrandr(&["--setmonitor", name, "640/100x360/60+0+0", "none"]) {
            eprintln!("xrandr --setmonitor unavailable; skipping");
            return;
        }
        let id = crate::linux_x11::list_displays()
            .unwrap()
            .into_iter()
            .find(|d| d.name == name)
            .expect("the virtual monitor is listed")
            .id;
        let (capturer, mut handles) =
            ScreenCapturer::start(30, Some(&CaptureSourceDto::Display { id }), None)
                .await
                .expect("start");
        assert_eq!((handles.width, handles.height), (640, 360));
        let ended = capturer.end_reason();
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(xrandr(&["--delmonitor", name]));
        // Grace + one layout check, with room for a loaded machine.
        let closed = tokio::time::timeout(Duration::from_secs(6), async {
            while handles.video_rx.recv().await.is_some() {}
        })
        .await;
        capturer.stop().await.unwrap();
        assert!(closed.is_ok(), "capture kept running without its display");
        assert_eq!(ended.get().as_deref(), Some(DISPLAY_DISCONNECTED));
    }

    /// A display whose size drops mid-take keeps the take's frame size and
    /// reads only itself: the monitor beside it never shows, the rest is
    /// black. A display that moves takes the capture origin (which the
    /// cursor tracker follows) with it. Uses virtual monitors (`xrandr
    /// --setmonitor`), so the real layout is left alone.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_shrunk_display_reads_only_itself_and_a_moved_one_moves_the_origin() {
        let Some((display, _live)) = live_display() else {
            return;
        };
        let run = |cmd: &str, args: &[&str]| {
            std::process::Command::new(cmd)
                .env("DISPLAY", &display)
                .args(args)
                .status()
                .is_ok_and(|s| s.success())
        };
        let (a, b) = ("CLIPYSHRINK", "CLIPYBESIDE");
        let _ = run("xrandr", &["--delmonitor", a]);
        let _ = run("xrandr", &["--delmonitor", b]);
        if !run("xrandr", &["--setmonitor", a, "640/100x360/60+0+0", "none"])
            || !run(
                "xrandr",
                &["--setmonitor", b, "640/100x360/60+640+0", "none"],
            )
        {
            let _ = run("xrandr", &["--delmonitor", a]);
            eprintln!("xrandr --setmonitor unavailable; skipping");
            return;
        }
        // Keep the pointer out of the sampled pixels.
        let _ = run("xdotool", &["mousemove", "1800", "1000"]);
        let id = crate::linux_x11::list_displays()
            .unwrap()
            .into_iter()
            .find(|d| d.name == a)
            .expect("the virtual monitor is listed")
            .id;
        let (capturer, mut handles) =
            ScreenCapturer::start(30, Some(&CaptureSourceDto::Display { id }), None)
                .await
                .expect("start");
        let origin = capturer
            .capture_origin()
            .expect("a display take has an origin");
        let px = |f: &VideoFrame, x: u32, y: u32| {
            let i = ((y * f.width + x) * 4) as usize;
            [f.bgra[i], f.bgra[i + 1], f.bgra[i + 2]]
        };
        let before = tokio::time::timeout(Duration::from_secs(2), handles.video_rx.recv())
            .await
            .ok()
            .flatten()
            .expect("a frame before the change");

        // Shrink the recorded display; the one beside it stays. (A virtual
        // monitor cannot be redefined in place: it is removed and added
        // again at once, well inside the take's grace for a missing display.)
        let redefine = |geometry: &str| {
            run("xrandr", &["--delmonitor", a])
                && run("xrandr", &["--setmonitor", a, geometry, "none"])
        };
        assert!(redefine("320/50x180/30+0+0"));
        let changed = Instant::now();
        let mut after = None;
        while changed.elapsed() < Duration::from_secs(5) {
            let Ok(Some(f)) =
                tokio::time::timeout(Duration::from_millis(500), handles.video_rx.recv()).await
            else {
                continue;
            };
            if px(&f, 620, 20) == [0, 0, 0] {
                after = Some((f, changed.elapsed()));
                break;
            }
        }

        // Move it: the origin the cursor tracker reads follows.
        assert!(redefine("320/50x180/30+100+50"));
        let moved_at = Instant::now();
        let mut moved = false;
        while moved_at.elapsed() < Duration::from_secs(5) {
            let _ = tokio::time::timeout(Duration::from_millis(200), handles.video_rx.recv()).await;
            if *origin.lock() == (100.0, 50.0) {
                moved = true;
                break;
            }
        }
        let ended = capturer.end_reason();
        capturer.stop().await.unwrap();
        let _ = run("xrandr", &["--delmonitor", a]);
        let _ = run("xrandr", &["--delmonitor", b]);

        assert_eq!((before.width, before.height), (640, 360));
        assert_ne!(px(&before, 620, 20), [0, 0, 0], "the take read nothing");
        let (after, took) = after.expect("the shrunk display still showed its neighbour");
        eprintln!("the shrunk display was clipped {took:?} after the change");
        assert_eq!((after.width, after.height), (640, 360));
        assert_ne!(
            px(&after, 100, 100),
            [0, 0, 0],
            "the display itself went black"
        );
        // Nothing past the display's new 320x180 was read.
        for (x, y) in [(330, 10), (639, 0), (10, 190), (639, 359), (400, 300)] {
            assert_eq!(
                px(&after, x, y),
                [0, 0, 0],
                "({x}, {y}) shows another display"
            );
        }
        assert!(
            moved,
            "the capture origin did not follow the display: {:?}",
            *origin.lock()
        );
        assert_eq!(ended.get(), None);
    }

    #[tokio::test]
    async fn a_closed_window_is_refused_before_the_countdown() {
        let Some(_live) = live_display() else {
            return;
        };
        let err = check_source_available(Some(&CaptureSourceDto::Window { id: 0x7fff_fff0 }))
            .expect_err("no such window");
        assert_eq!(
            crate::capture::failure::of(&err).map(|f| f.reason),
            Some("source_gone")
        );
    }
}
