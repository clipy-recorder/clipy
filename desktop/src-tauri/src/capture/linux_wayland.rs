//! Screen capture on Wayland, through xdg-desktop-portal and PipeWire.
//!
//! Wayland gives no app a way to read the screen by itself. The supported
//! route is the ScreenCast portal: we ask for a session, the desktop shows
//! its own picker (which replaces our window picker, and is why windows the
//! X11 picker never saw are recordable here: #432), and the frames of what
//! the user picked arrive as a PipeWire video stream.
//!
//! This module is self-contained so the X11 backend's frame loop can take
//! it as a second source: `WaylandScreenCast::start` hands back a channel of
//! `WaylandFrame`s (packed 32-bit pixels, see `WaylandFrame::to_bgra` for
//! the encoder's BGRA), and `pick_backend` says which of the two backends a
//! session should use.
//!
//! Choices worth knowing:
//!   * Only shared-memory buffers (MemFd/MemPtr) are negotiated, in BGRx,
//!     BGRA, RGBx or RGBA. We never advertise DMA-BUF modifiers, so the
//!     compositor copies into memory we can map, and the frames are already
//!     on the CPU where the encoder's converter runs.
//!   * The session is asked to persist until revoked; the portal's restore
//!     token lets the next take start without the dialog
//!     (`load_restore_token`/`save_restore_token` keep it in the settings).
//!   * The pointer comes as stream metadata where the portal offers it, so
//!     it can be drawn (and zoomed to) by us; otherwise it is embedded in the
//!     pixels by the compositor.

use std::cell::RefCell;
use std::os::fd::OwnedFd;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use ashpd::desktop::screencast::{
    CursorMode, Screencast, SelectSourcesOptions, SourceType, StartCastOptions,
};
use ashpd::desktop::{PersistMode, Session};
use ashpd::enumflags2::BitFlags;
use pipewire as pw;
use pw::spa;
use pw::spa::pod::Value;

/// What the portal's picker should offer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaylandSourceKind {
    /// A whole screen.
    Monitor,
    /// A single window.
    Window,
    /// Whatever the desktop can share; the user chooses in the dialog.
    Any,
}

impl WaylandSourceKind {
    /// Settings-store key part, so a screen's token is never replayed for a
    /// window take (the portal would show the dialog again anyway, but the
    /// stored token would then be lost).
    fn key(self) -> &'static str {
        match self {
            Self::Monitor => "monitor",
            Self::Window => "window",
            Self::Any => "any",
        }
    }
}

#[derive(Debug, Clone)]
pub struct WaylandCaptureOptions {
    pub kind: WaylandSourceKind,
    /// The highest frame rate wanted. The compositor may send fewer (most
    /// send a frame only when something on screen changed).
    pub fps: u32,
    /// Ask for the pointer as metadata (`WaylandFrame::cursor`) instead of
    /// painted into the pixels. Falls back to painted when the portal can't.
    pub cursor_metadata: bool,
    /// A token from an earlier take's `restore_token()`, to skip the dialog.
    pub restore_token: Option<String>,
}

impl Default for WaylandCaptureOptions {
    fn default() -> Self {
        Self {
            kind: WaylandSourceKind::Monitor,
            fps: 30,
            cursor_metadata: true,
            restore_token: None,
        }
    }
}

/// The byte order of a frame's 32-bit pixels, as PipeWire names them
/// (memory order: `Bgrx` is B, G, R, unused).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaylandPixelFormat {
    Bgra,
    Bgrx,
    Rgba,
    Rgbx,
}

impl WaylandPixelFormat {
    fn from_spa(format: spa::param::video::VideoFormat) -> Option<Self> {
        use spa::param::video::VideoFormat;
        match format {
            VideoFormat::BGRA => Some(Self::Bgra),
            VideoFormat::BGRx => Some(Self::Bgrx),
            VideoFormat::RGBA => Some(Self::Rgba),
            VideoFormat::RGBx => Some(Self::Rgbx),
            _ => None,
        }
    }

    /// Red and blue sit swapped relative to BGRA.
    fn is_rgb_order(self) -> bool {
        matches!(self, Self::Rgba | Self::Rgbx)
    }

    /// The fourth byte is padding, not alpha.
    fn has_padding(self) -> bool {
        matches!(self, Self::Bgrx | Self::Rgbx)
    }
}

/// One captured frame.
#[derive(Debug, Clone)]
pub struct WaylandFrame {
    pub width: u32,
    pub height: u32,
    /// Bytes per row of `data`. Rows are packed today (`width * 4`), but
    /// read it rather than assume it.
    pub stride: u32,
    pub format: WaylandPixelFormat,
    pub data: Vec<u8>,
    /// When the frame arrived, measured from `WaylandScreenCast::started_at`,
    /// so `started_at() + pts` is its `Instant` on the recording's clock.
    pub pts: Duration,
    /// Pointer hotspot in frame pixels, when the session carries the pointer
    /// as metadata and it is over the shared surface. `None` otherwise (in
    /// painted mode the pointer is already in `data`).
    pub cursor: Option<(i32, i32)>,
}

impl WaylandFrame {
    /// The frame as packed BGRA (`width * 4` bytes per row), the layout the
    /// encoder's converter takes (`ffmpeg::format::Pixel::BGRA`). Padding
    /// bytes become opaque alpha.
    pub fn to_bgra(&self) -> Vec<u8> {
        let width = self.width as usize;
        let height = self.height as usize;
        let stride = self.stride as usize;
        let row_bytes = width * 4;
        let mut out = vec![0u8; row_bytes * height];
        if stride < row_bytes || self.data.len() < stride * height.saturating_sub(1) + row_bytes {
            // A malformed frame becomes black instead of a panic.
            return out;
        }
        for y in 0..height {
            let src = &self.data[y * stride..y * stride + row_bytes];
            let dst = &mut out[y * row_bytes..(y + 1) * row_bytes];
            if !self.format.is_rgb_order() && !self.format.has_padding() {
                dst.copy_from_slice(src);
                continue;
            }
            for (d, s) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
                if self.format.is_rgb_order() {
                    d[0] = s[2];
                    d[1] = s[1];
                    d[2] = s[0];
                } else {
                    d[..3].copy_from_slice(&s[..3]);
                }
                d[3] = if self.format.has_padding() { 255 } else { s[3] };
            }
        }
        out
    }
}

/// Why a Wayland capture could not start.
#[derive(Debug, thiserror::Error)]
pub enum WaylandCaptureError {
    /// The user closed or cancelled the desktop's share dialog.
    #[error("Screen sharing was cancelled in the system dialog.")]
    Cancelled,
    /// No portal, or one without the ScreenCast interface.
    #[error("{0}")]
    PortalUnavailable(String),
    /// The desktop can't share what was asked (e.g. single windows).
    #[error("{0}")]
    Unsupported(String),
    /// The portal refused or failed.
    #[error("The screen-sharing portal failed: {0}")]
    Portal(String),
    /// The PipeWire stream could not be opened.
    #[error("Could not open the PipeWire screen stream: {0}")]
    PipeWire(String),
}

const NO_PORTAL: &str = "This Wayland desktop has no screen-sharing portal. Install \
     xdg-desktop-portal and the backend for your desktop (xdg-desktop-portal-gnome, \
     -kde, -wlr or -hyprland), then log out and back in.";

fn portal_error(err: ashpd::Error) -> WaylandCaptureError {
    use ashpd::desktop::ResponseError;
    match err {
        ashpd::Error::Response(ResponseError::Cancelled) => WaylandCaptureError::Cancelled,
        ashpd::Error::PortalNotFound(_) => WaylandCaptureError::PortalUnavailable(NO_PORTAL.into()),
        other => WaylandCaptureError::Portal(other.to_string()),
    }
}

/// Whether a ScreenCast portal answers on the session bus. Never blocks for
/// long (a missing bus fails at once; a portal that hangs while starting is
/// given a few seconds) and never panics.
pub fn portal_screencast_available() -> bool {
    run_with_timeout(Duration::from_secs(5), || {
        futures_lite::future::block_on(async {
            let proxy = Screencast::new().await.ok()?;
            // `Screencast::new` succeeds even when nothing implements the
            // interface; reading a property is what proves it is there.
            let types = proxy.available_source_types().await.ok()?;
            Some(!types.is_empty())
        })
    })
    .flatten()
    .unwrap_or(false)
}

/// Runs `f` on its own thread and gives up on it after `timeout`. A thread
/// that overruns is left to finish on its own; it holds nothing of ours.
fn run_with_timeout<T: Send + 'static>(
    timeout: Duration,
    f: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("clipy-portal-probe".into())
        .spawn(move || {
            let _ = tx.send(f());
        })
        .ok()?;
    rx.recv_timeout(timeout).ok()
}

/// A running portal screencast. Dropping it stops it, like `stop`.
pub struct WaylandScreenCast {
    session: Option<Session<Screencast>>,
    restore_token: Option<String>,
    started_at: Instant,
    cursor_metadata: bool,
    source_size: Option<(u32, u32)>,
    stop_tx: Option<pw::channel::Sender<()>>,
    thread: Option<JoinHandle<()>>,
    end_reason: Arc<Mutex<Option<String>>>,
    dropped: Arc<AtomicU64>,
}

impl WaylandScreenCast {
    /// Opens a portal session (showing the desktop's dialog unless
    /// `restore_token` still holds) and starts streaming. Blocks until the
    /// user has answered the dialog, so call it off the async runtime
    /// (`spawn_blocking`).
    ///
    /// The receiver disconnects when the stream ends: `stop`, the shared
    /// window closed, the screen unplugged or the share revoked from the
    /// desktop's indicator (`end_reason` says which, when known). Frames the
    /// consumer is too slow for are dropped, never queued without bound.
    pub fn start(
        opts: WaylandCaptureOptions,
    ) -> Result<(WaylandScreenCast, Receiver<WaylandFrame>), WaylandCaptureError> {
        let fps = opts.fps.clamp(1, 240);
        let negotiated = futures_lite::future::block_on(open_portal_session(&opts))?;
        let PortalSession {
            session,
            node_id,
            fd,
            restore_token,
            cursor_metadata,
            source_size,
        } = negotiated;

        let started_at = Instant::now();
        // A few frames of slack: enough to ride out a slow encode, little
        // enough that a stalled consumer costs ~32 MB at 1080p, not all RAM.
        let (frame_tx, frame_rx) = mpsc::sync_channel::<WaylandFrame>(4);
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
        let (stop_tx, stop_rx) = pw::channel::channel::<()>();
        let end_reason = Arc::new(Mutex::new(None));
        let thread_end_reason = end_reason.clone();
        let dropped = Arc::new(AtomicU64::new(0));
        let stream = StreamConfig {
            node_id,
            fps,
            cursor_metadata,
            started_at,
            dropped: dropped.clone(),
        };
        let thread = std::thread::Builder::new()
            .name("clipy-wayland-capture".into())
            .spawn(move || run_pipewire(fd, stream, frame_tx, ready_tx, stop_rx, thread_end_reason))
            .map_err(|e| WaylandCaptureError::PipeWire(e.to_string()))?;

        let mut cast = WaylandScreenCast {
            session: Some(session),
            restore_token,
            started_at,
            cursor_metadata,
            source_size,
            stop_tx: Some(stop_tx),
            thread: Some(thread),
            end_reason,
            dropped,
        };
        match ready_rx.recv() {
            Ok(Ok(())) => Ok((cast, frame_rx)),
            Ok(Err(err)) => {
                cast.shutdown();
                Err(WaylandCaptureError::PipeWire(err))
            }
            Err(_) => {
                cast.shutdown();
                Err(WaylandCaptureError::PipeWire(
                    "the capture thread ended while starting".into(),
                ))
            }
        }
    }

    /// The token that lets the next take skip the dialog, when the portal
    /// gave one (portals that can't persist, or a user who declined to
    /// remember the choice, give none). Store it with `save_restore_token`.
    pub fn restore_token(&self) -> Option<String> {
        self.restore_token.clone()
    }

    /// The origin of every frame's `pts`.
    pub fn started_at(&self) -> Instant {
        self.started_at
    }

    /// Whether frames carry the pointer as metadata (`WaylandFrame::cursor`)
    /// rather than painted into the pixels.
    pub fn cursor_is_metadata(&self) -> bool {
        self.cursor_metadata
    }

    /// The shared surface's size in logical pixels, as the portal reported
    /// it. Frames are in buffer pixels, which differ on scaled outputs.
    pub fn source_size(&self) -> Option<(u32, u32)> {
        self.source_size
    }

    /// Why the stream ended, once it has (the frame channel disconnected).
    pub fn end_reason(&self) -> Option<String> {
        self.end_reason.lock().ok().and_then(|r| r.clone())
    }

    /// Frames dropped because the consumer had not taken the previous ones
    /// (the channel holds four). For capture-health reporting.
    pub fn frames_dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    /// Stops the stream and closes the portal session.
    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        if let Some(stop) = self.stop_tx.take() {
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        if let Some(session) = self.session.take() {
            // Ends the desktop's "sharing your screen" indicator. Best
            // effort: a dead bus or an already closed session is fine.
            let _ = run_with_timeout(Duration::from_secs(2), move || {
                futures_lite::future::block_on(session.close())
            });
        }
    }
}

impl Drop for WaylandScreenCast {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct PortalSession {
    session: Session<Screencast>,
    node_id: u32,
    fd: OwnedFd,
    restore_token: Option<String>,
    cursor_metadata: bool,
    source_size: Option<(u32, u32)>,
}

/// Source types to request: what was asked, limited to what the portal
/// offers. Pure, so the rules are unit-tested.
fn source_types_for(
    kind: WaylandSourceKind,
    available: BitFlags<SourceType>,
) -> Result<BitFlags<SourceType>, WaylandCaptureError> {
    let wanted: BitFlags<SourceType> = match kind {
        WaylandSourceKind::Monitor => SourceType::Monitor.into(),
        WaylandSourceKind::Window => SourceType::Window.into(),
        WaylandSourceKind::Any => SourceType::Monitor | SourceType::Window,
    };
    // An old portal that reports nothing: ask anyway and let it decide.
    if available.is_empty() {
        return Ok(wanted);
    }
    let types = wanted & available;
    if types.is_empty() {
        return Err(WaylandCaptureError::Unsupported(match kind {
            WaylandSourceKind::Window => {
                "This desktop's screen-sharing portal can't share a single window. \
                 Record the whole screen instead."
                    .into()
            }
            _ => "This desktop's screen-sharing portal can't share a screen.".into(),
        }));
    }
    Ok(types)
}

/// The cursor mode to request, and whether it is metadata. Pure.
fn cursor_mode_for(want_metadata: bool, available: BitFlags<CursorMode>) -> Option<CursorMode> {
    if want_metadata && available.contains(CursorMode::Metadata) {
        Some(CursorMode::Metadata)
    } else if available.contains(CursorMode::Embedded) {
        Some(CursorMode::Embedded)
    } else if available.is_empty() {
        // Version 1 portals have no cursor modes; leave it to them.
        None
    } else {
        Some(CursorMode::Hidden)
    }
}

async fn open_portal_session(
    opts: &WaylandCaptureOptions,
) -> Result<PortalSession, WaylandCaptureError> {
    let proxy = Screencast::new().await.map_err(|err| match err {
        ashpd::Error::Zbus(e) => WaylandCaptureError::PortalUnavailable(format!(
            "Can't reach the desktop's session bus to ask for screen sharing ({e})."
        )),
        other => portal_error(other),
    })?;
    let available = proxy.available_source_types().await.map_err(|err| {
        tracing::debug!("ScreenCast AvailableSourceTypes failed: {err}");
        WaylandCaptureError::PortalUnavailable(NO_PORTAL.into())
    })?;
    let types = source_types_for(opts.kind, available)?;
    let cursor_modes = proxy.available_cursor_modes().await.unwrap_or_default();
    let cursor_mode = cursor_mode_for(opts.cursor_metadata, cursor_modes);
    tracing::info!(
        ?available,
        ?cursor_modes,
        ?cursor_mode,
        version = proxy.version(),
        "starting a portal screencast"
    );

    let session = proxy
        .create_session(Default::default())
        .await
        .map_err(portal_error)?;
    let mut select = SelectSourcesOptions::default()
        .set_sources(types)
        .set_multiple(false)
        .set_cursor_mode(cursor_mode);
    // Persistence arrived in version 4 of the interface; older portals
    // reject the unknown options' session outright.
    if proxy.version() >= 4 {
        select = select
            .set_persist_mode(PersistMode::ExplicitlyRevoked)
            .set_restore_token(opts.restore_token.as_deref());
    }
    let result = async {
        proxy
            .select_sources(&session, select)
            .await
            .map_err(portal_error)?
            .response()
            .map_err(portal_error)?;
        let streams = proxy
            .start(&session, None, StartCastOptions::default())
            .await
            .map_err(portal_error)?
            .response()
            .map_err(portal_error)?;
        let stream = streams.streams().first().ok_or_else(|| {
            WaylandCaptureError::Portal("the portal started a session with no stream".into())
        })?;
        let node_id = stream.pipe_wire_node_id();
        let source_size = stream
            .size()
            .and_then(|(w, h)| Some((u32::try_from(w).ok()?, u32::try_from(h).ok()?)));
        let restore_token = streams.restore_token().map(str::to_owned);
        tracing::info!(
            node_id,
            ?source_size,
            source_type = ?stream.source_type(),
            has_restore_token = restore_token.is_some(),
            "portal screencast started"
        );
        let fd = proxy
            .open_pipe_wire_remote(&session, Default::default())
            .await
            .map_err(portal_error)?;
        Ok::<_, WaylandCaptureError>((node_id, fd, restore_token, source_size))
    }
    .await;
    match result {
        Ok((node_id, fd, restore_token, source_size)) => Ok(PortalSession {
            session,
            node_id,
            fd,
            restore_token,
            cursor_metadata: cursor_mode == Some(CursorMode::Metadata),
            source_size,
        }),
        Err(err) => {
            let _ = session.close().await;
            Err(err)
        }
    }
}

struct StreamConfig {
    node_id: u32,
    fps: u32,
    cursor_metadata: bool,
    started_at: Instant,
    dropped: Arc<AtomicU64>,
}

/// State the PipeWire callbacks share on the capture thread.
struct StreamState {
    cfg: StreamConfig,
    format: Option<(WaylandPixelFormat, u32, u32)>,
    last_cursor: Option<(i32, i32)>,
    pacer: Rc<RefCell<Pacer>>,
}

/// Holds frames to the requested rate without ever losing the newest
/// picture. Compositors send a frame only when something changed, and
/// wlroots ones as fast as the screen redraws, so frames arriving early are
/// kept as `pending` (a newer one replaces it) and sent once due, by the
/// next frame or by the loop's timer (`tick`). Dropping them outright could
/// leave a stale picture in the recording until the next change.
struct Pacer {
    interval: Duration,
    next_due: Option<Instant>,
    pending: Option<WaylandFrame>,
    /// The last frame sent, kept only in cursor-metadata mode, where a
    /// buffer can carry a pointer move and no pixels: the picture is re-sent
    /// with the new position so the cursor track keeps moving.
    last: Option<WaylandFrame>,
    keep_last: bool,
    frames: SyncSender<WaylandFrame>,
    dropped: Arc<AtomicU64>,
    /// `pending` is a frame the full channel turned away. It stays until it
    /// is sent or a newer frame replaces it (then it counts as dropped): a
    /// compositor stops sending frames once the screen is still, so the
    /// last picture must not be lost to a moment of back-pressure.
    held_back: bool,
    sent: u64,
    disconnected: bool,
}

impl Pacer {
    fn new(
        fps: u32,
        keep_last: bool,
        frames: SyncSender<WaylandFrame>,
        dropped: Arc<AtomicU64>,
    ) -> Self {
        Self {
            interval: Duration::from_secs_f64(1.0 / f64::from(fps.max(1))),
            next_due: None,
            pending: None,
            last: None,
            keep_last,
            frames,
            dropped,
            held_back: false,
            sent: 0,
            disconnected: false,
        }
    }

    fn offer(&mut self, frame: WaylandFrame, now: Instant) {
        if self.pending.replace(frame).is_some() && std::mem::take(&mut self.held_back) {
            self.count_drop();
        }
        self.tick(now);
    }

    fn count_drop(&self) {
        let dropped = self.dropped.fetch_add(1, Ordering::Relaxed) + 1;
        if dropped.is_power_of_two() {
            tracing::debug!(dropped, "Wayland capture consumer is behind; frame dropped");
        }
    }

    /// A buffer with a pointer position and no pixels.
    fn cursor_moved(&mut self, cursor: Option<(i32, i32)>, pts: Duration, now: Instant) {
        if let Some(pending) = self.pending.as_mut() {
            pending.cursor = cursor;
        } else if let Some(last) = self.last.as_ref().filter(|l| l.cursor != cursor) {
            self.pending = Some(WaylandFrame {
                cursor,
                pts,
                ..last.clone()
            });
        }
        self.tick(now);
    }

    /// A geometry change makes the held frames the wrong size.
    fn reset(&mut self) {
        self.pending = None;
        self.held_back = false;
        self.last = None;
    }

    /// Sends the pending frame if it is due.
    fn tick(&mut self, now: Instant) {
        if self.disconnected || self.next_due.is_some_and(|due| now < due) {
            return;
        }
        let Some(frame) = self.pending.take() else {
            return;
        };
        // Due times advance by whole intervals so the average rate holds
        // even though frames arrive at the compositor's own cadence; after
        // an idle spell they restart from now.
        self.next_due = Some(match self.next_due {
            Some(due) => (due + self.interval).max(now + self.interval / 2),
            None => now + self.interval,
        });
        if self.keep_last {
            self.last = Some(frame.clone());
        }
        match self.frames.try_send(frame) {
            Ok(()) => {
                self.sent += 1;
                self.held_back = false;
            }
            // Keep it for the next tick (the timer retries while nothing
            // newer arrives).
            Err(TrySendError::Full(frame)) => {
                self.pending = Some(frame);
                self.held_back = true;
            }
            Err(TrySendError::Disconnected(_)) => self.disconnected = true,
        }
    }
}

/// Most bytes of cursor bitmap we leave room for in the cursor metadata:
/// a 256x256 RGBA image, larger than any pointer theme ships.
const CURSOR_BITMAP_MAX: u32 = 256;

fn cursor_meta_size(side: u32) -> i32 {
    (std::mem::size_of::<spa::sys::spa_meta_cursor>()
        + std::mem::size_of::<spa::sys::spa_meta_bitmap>()
        + (side * side * 4) as usize) as i32
}

fn serialize_pod(object: spa::pod::Object) -> Result<Vec<u8>, String> {
    spa::pod::serialize::PodSerializer::serialize(
        std::io::Cursor::new(Vec::new()),
        &spa::pod::Value::Object(object),
    )
    .map(|(cursor, _)| cursor.into_inner())
    .map_err(|e| format!("serialize pod: {e:?}"))
}

/// The formats we take: 32-bit RGB in memory, any size, up to `fps`. No
/// `VideoModifier` property, so only shared-memory variants match.
fn enum_format_pod(fps: u32) -> Result<Vec<u8>, String> {
    use spa::param::format::{FormatProperties, MediaSubtype, MediaType};
    use spa::param::video::VideoFormat;
    use spa::pod::{property, Property};
    use spa::utils::{Choice, ChoiceEnum, ChoiceFlags, Fraction, Rectangle};
    let object = spa::pod::Object {
        type_: spa::utils::SpaTypes::ObjectParamFormat.as_raw(),
        id: spa::param::ParamType::EnumFormat.as_raw(),
        properties: vec![
            property!(FormatProperties::MediaType, Id, MediaType::Video),
            property!(FormatProperties::MediaSubtype, Id, MediaSubtype::Raw),
            property!(
                FormatProperties::VideoFormat,
                Choice,
                Enum,
                Id,
                VideoFormat::BGRx,
                VideoFormat::BGRx,
                VideoFormat::BGRA,
                VideoFormat::RGBx,
                VideoFormat::RGBA
            ),
            Property::new(
                FormatProperties::VideoSize.as_raw(),
                Value::Choice(spa::pod::ChoiceValue::Rectangle(Choice(
                    ChoiceFlags::empty(),
                    ChoiceEnum::Range {
                        default: Rectangle {
                            width: 1920,
                            height: 1080,
                        },
                        min: Rectangle {
                            width: 1,
                            height: 1,
                        },
                        max: Rectangle {
                            width: 16384,
                            height: 16384,
                        },
                    },
                ))),
            ),
            Property::new(
                FormatProperties::VideoFramerate.as_raw(),
                Value::Choice(spa::pod::ChoiceValue::Fraction(Choice(
                    ChoiceFlags::empty(),
                    ChoiceEnum::Range {
                        default: Fraction { num: fps, denom: 1 },
                        min: Fraction { num: 0, denom: 1 },
                        max: Fraction {
                            num: 1000,
                            denom: 1,
                        },
                    },
                ))),
            ),
            // Producers that send frames on damage (mutter, wlroots) take
            // their pacing from this: no more than `fps` a second.
            Property::new(
                FormatProperties::VideoMaxFramerate.as_raw(),
                Value::Choice(spa::pod::ChoiceValue::Fraction(Choice(
                    ChoiceFlags::empty(),
                    ChoiceEnum::Range {
                        default: Fraction { num: fps, denom: 1 },
                        min: Fraction { num: 1, denom: 1 },
                        max: Fraction { num: fps, denom: 1 },
                    },
                ))),
            ),
        ],
    };
    serialize_pod(object)
}

/// Buffers in memory we can map (MemFd or MemPtr), never DMA-BUF.
fn buffers_pod() -> Result<Vec<u8>, String> {
    use spa::pod::Property;
    use spa::utils::{Choice, ChoiceEnum, ChoiceFlags};
    let mask = (1i32 << spa::sys::SPA_DATA_MemFd) | (1i32 << spa::sys::SPA_DATA_MemPtr);
    serialize_pod(spa::pod::Object {
        type_: spa::sys::SPA_TYPE_OBJECT_ParamBuffers,
        id: spa::sys::SPA_PARAM_Buffers,
        properties: vec![Property::new(
            spa::sys::SPA_PARAM_BUFFERS_dataType,
            Value::Choice(spa::pod::ChoiceValue::Int(Choice(
                ChoiceFlags::empty(),
                ChoiceEnum::Flags {
                    default: mask,
                    flags: vec![mask],
                },
            ))),
        )],
    })
}

fn meta_pod(meta_type: u32, size: Value) -> Result<Vec<u8>, String> {
    use spa::pod::Property;
    serialize_pod(spa::pod::Object {
        type_: spa::sys::SPA_TYPE_OBJECT_ParamMeta,
        id: spa::sys::SPA_PARAM_Meta,
        properties: vec![
            Property::new(
                spa::sys::SPA_PARAM_META_type,
                Value::Id(spa::utils::Id(meta_type)),
            ),
            Property::new(spa::sys::SPA_PARAM_META_size, size),
        ],
    })
}

fn negotiation_pods(cursor_metadata: bool) -> Result<Vec<Vec<u8>>, String> {
    use spa::utils::{Choice, ChoiceEnum, ChoiceFlags};
    let mut pods = vec![
        buffers_pod()?,
        meta_pod(
            spa::sys::SPA_META_Header,
            Value::Int(std::mem::size_of::<spa::sys::spa_meta_header>() as i32),
        )?,
        meta_pod(
            spa::sys::SPA_META_VideoCrop,
            Value::Int(std::mem::size_of::<spa::sys::spa_meta_region>() as i32),
        )?,
    ];
    if cursor_metadata {
        pods.push(meta_pod(
            spa::sys::SPA_META_Cursor,
            Value::Choice(spa::pod::ChoiceValue::Int(Choice(
                ChoiceFlags::empty(),
                ChoiceEnum::Range {
                    default: cursor_meta_size(64),
                    min: cursor_meta_size(1),
                    max: cursor_meta_size(CURSOR_BITMAP_MAX),
                },
            ))),
        )?);
    }
    Ok(pods)
}

/// The capture thread: owns every PipeWire object (they are not `Send`)
/// and runs the PipeWire loop until stopped or the stream ends.
fn run_pipewire(
    fd: OwnedFd,
    cfg: StreamConfig,
    frames: SyncSender<WaylandFrame>,
    ready: mpsc::Sender<Result<(), String>>,
    stop: pw::channel::Receiver<()>,
    end_reason: Arc<Mutex<Option<String>>>,
) {
    if let Err(err) = run_pipewire_inner(fd, cfg, frames, &ready, stop, end_reason.clone()) {
        tracing::warn!("Wayland capture stream failed: {err}");
        if let Ok(mut reason) = end_reason.lock() {
            reason.get_or_insert(err.clone());
        }
        // Only the first message is read; later ones (after a successful
        // start) are ignored, which is what we want.
        let _ = ready.send(Err(err));
    }
}

fn run_pipewire_inner(
    fd: OwnedFd,
    cfg: StreamConfig,
    frames: SyncSender<WaylandFrame>,
    ready: &mpsc::Sender<Result<(), String>>,
    stop: pw::channel::Receiver<()>,
    end_reason: Arc<Mutex<Option<String>>>,
) -> Result<(), String> {
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None).map_err(|e| e.to_string())?;
    let context = pw::context::ContextRc::new(&mainloop, None).map_err(|e| e.to_string())?;
    let core = context
        .connect_fd_rc(fd, None)
        .map_err(|e| format!("connect to the portal's PipeWire remote: {e}"))?;

    let set_reason = {
        let end_reason = end_reason.clone();
        move |why: String| {
            if let Ok(mut reason) = end_reason.lock() {
                reason.get_or_insert(why);
            }
        }
    };

    let _core_listener = core
        .add_listener_local()
        .error({
            let mainloop = mainloop.clone();
            let set_reason = set_reason.clone();
            move |id, _seq, res, message| {
                tracing::warn!(id, res, message, "PipeWire core error");
                if id == pw::core::PW_ID_CORE {
                    set_reason(format!("PipeWire connection failed: {message}"));
                    mainloop.quit();
                }
            }
        })
        .register();

    // The portal removes its node when the shared window closes, the screen
    // is unplugged or the share is revoked. Our stream then only pauses, so
    // watch the node itself.
    let registry = core.get_registry_rc().map_err(|e| e.to_string())?;
    let _registry_listener = registry
        .add_listener_local()
        .global_remove({
            let mainloop = mainloop.clone();
            let set_reason = set_reason.clone();
            let node_id = cfg.node_id;
            move |id| {
                if id == node_id {
                    set_reason(
                        "The shared screen or window went away (closed, unplugged or \
                         sharing stopped from the desktop)."
                            .into(),
                    );
                    mainloop.quit();
                }
            }
        })
        .register();

    let stream = pw::stream::StreamBox::new(
        &core,
        "clipy-screencast",
        pw::properties::properties! {
            *pw::keys::MEDIA_TYPE => "Video",
            *pw::keys::MEDIA_CATEGORY => "Capture",
            *pw::keys::MEDIA_ROLE => "Screen",
        },
    )
    .map_err(|e| e.to_string())?;

    let node_id = cfg.node_id;
    let fps = cfg.fps;
    let pacer = Rc::new(RefCell::new(Pacer::new(
        fps,
        cfg.cursor_metadata,
        frames,
        cfg.dropped.clone(),
    )));
    let state = StreamState {
        cfg,
        format: None,
        last_cursor: None,
        pacer: pacer.clone(),
    };

    let _listener = stream
        .add_local_listener_with_user_data(state)
        .state_changed({
            let mainloop = mainloop.clone();
            let set_reason = set_reason.clone();
            move |_, st, old, new| {
                tracing::debug!(?old, ?new, "Wayland capture stream state");
                match new {
                    pw::stream::StreamState::Error(message) => {
                        set_reason(format!("The screen stream failed: {message}"));
                        mainloop.quit();
                    }
                    // The portal removed the node: window closed, screen
                    // unplugged, or the share revoked from the desktop.
                    pw::stream::StreamState::Unconnected => {
                        set_reason(format!(
                            "The shared screen or window went away ({} frames captured).",
                            st.pacer.borrow().sent
                        ));
                        mainloop.quit();
                    }
                    _ => {}
                }
            }
        })
        .param_changed(|stream, st, id, param| {
            let Some(param) = param else { return };
            if id != spa::param::ParamType::Format.as_raw() {
                return;
            }
            if let Err(err) = on_format(stream, st, param) {
                tracing::warn!("Wayland capture format negotiation failed: {err}");
            }
        })
        .process({
            let mainloop = mainloop.clone();
            move |stream, st| {
                if !on_process(stream, st) {
                    mainloop.quit();
                }
            }
        })
        .register()
        .map_err(|e| e.to_string())?;

    let format = enum_format_pod(fps)?;
    let mut params = [spa::pod::Pod::from_bytes(&format).ok_or("bad format pod")?];
    stream
        .connect(
            spa::utils::Direction::Input,
            Some(node_id),
            pw::stream::StreamFlags::AUTOCONNECT | pw::stream::StreamFlags::MAP_BUFFERS,
            &mut params,
        )
        .map_err(|e| format!("connect to the screen stream: {e}"))?;

    let _stop = stop.attach(mainloop.loop_(), {
        let mainloop = mainloop.clone();
        let set_reason = set_reason.clone();
        move |()| {
            set_reason("Stopped.".into());
            mainloop.quit();
        }
    });

    // Sends a held frame once it is due when no newer one comes along.
    let tick = Duration::from_secs_f64(0.5 / f64::from(fps));
    let timer = mainloop.loop_().add_timer({
        let mainloop = mainloop.clone();
        move |_| {
            let mut pacer = pacer.borrow_mut();
            pacer.tick(Instant::now());
            if pacer.disconnected {
                mainloop.quit();
            }
        }
    });
    timer
        .update_timer(Some(tick), Some(tick))
        .into_sync_result()
        .map_err(|e| format!("arm the frame timer: {e}"))?;

    let _ = ready.send(Ok(()));
    mainloop.run();
    let _ = stream.disconnect();
    Ok(())
}

/// The producer fixed (or changed, on a resize) the format: remember it and
/// ask for mappable buffers plus the metadata we read.
fn on_format(
    stream: &pw::stream::Stream,
    st: &mut StreamState,
    param: &spa::pod::Pod,
) -> Result<(), String> {
    use spa::param::format::{MediaSubtype, MediaType};
    let (media_type, media_subtype) =
        spa::param::format_utils::parse_format(param).map_err(|e| format!("{e:?}"))?;
    if media_type != MediaType::Video || media_subtype != MediaSubtype::Raw {
        return Err(format!("not raw video: {media_type:?}/{media_subtype:?}"));
    }
    let mut info = spa::param::video::VideoInfoRaw::new();
    info.parse(param).map_err(|e| format!("{e:?}"))?;
    let size = info.size();
    let pixel = WaylandPixelFormat::from_spa(info.format());
    tracing::info!(
        format = ?info.format(),
        width = size.width,
        height = size.height,
        framerate = ?info.framerate(),
        max_framerate = ?info.max_framerate(),
        "Wayland capture format"
    );
    let Some(pixel) = pixel else {
        st.format = None;
        return Err(format!("unsupported pixel format {:?}", info.format()));
    };
    st.format = Some((pixel, size.width, size.height));
    st.pacer.borrow_mut().reset();

    let pods = negotiation_pods(st.cfg.cursor_metadata)?;
    let mut params: Vec<&spa::pod::Pod> = pods
        .iter()
        .map(|bytes| spa::pod::Pod::from_bytes(bytes).ok_or("bad negotiation pod"))
        .collect::<Result<_, _>>()?;
    stream
        .update_params(&mut params)
        .map_err(|e| format!("update_params: {e}"))
}

/// Takes the newest buffer and forwards it. Returns false once nobody is
/// listening any more, which ends the stream.
fn on_process(stream: &pw::stream::Stream, st: &mut StreamState) -> bool {
    use spa::buffer::meta::{MetaCursor, MetaHeader, MetaHeaderFlags, MetaVideoCrop};

    // Older buffers are handed straight back (on drop): only the newest
    // matters for a recording.
    let mut newest = None;
    while let Some(buffer) = stream.dequeue_buffer() {
        newest = Some(buffer);
    }
    let Some(mut buffer) = newest else {
        return true;
    };
    let Some((format, fmt_w, fmt_h)) = st.format else {
        return true;
    };

    if buffer
        .find_meta::<MetaHeader>()
        .is_some_and(|h| h.flags().contains(MetaHeaderFlags::CORRUPTED))
    {
        return true;
    }
    if st.cfg.cursor_metadata {
        if let Some(cursor) = buffer.find_meta::<MetaCursor>() {
            // Id 0 means the pointer is not over the shared surface.
            st.last_cursor = if cursor.id() != 0 {
                let p = cursor.position();
                Some((p.x, p.y))
            } else {
                None
            };
        }
    }
    let crop = buffer
        .find_meta::<MetaVideoCrop>()
        .map(|c| c.meta_region())
        .filter(|r| r.is_valid())
        .map(|r| (r.position(), r.size()))
        .map(|(p, s)| (p.x.max(0) as u32, p.y.max(0) as u32, s.width, s.height));

    // No thinning here: compositors send a frame only when the picture
    // changed (paced to the negotiated maximum rate), so a frame dropped
    // now could leave a stale picture on screen until the next change.
    let now = Instant::now();

    let datas = buffer.datas_mut();
    let Some(data) = datas.first_mut() else {
        return true;
    };
    let chunk = data.chunk();
    let (offset, size, stride, corrupted) = (
        chunk.offset() as usize,
        chunk.size() as usize,
        chunk.stride(),
        chunk.flags().contains(spa::buffer::ChunkFlags::CORRUPTED),
    );
    if corrupted {
        return true;
    }

    let pts = now.duration_since(st.cfg.started_at);
    if size == 0 {
        if st.cfg.cursor_metadata {
            st.pacer.borrow_mut().cursor_moved(st.last_cursor, pts, now);
        }
        return !st.pacer.borrow().disconnected;
    }
    let Some(bytes) = data.data() else {
        return true;
    };
    let stride = if stride > 0 {
        stride as usize
    } else {
        fmt_w as usize * 4
    };
    let (x, y, width, height) = match crop {
        Some((x, y, w, h))
            if w > 0 && h > 0 && x.saturating_add(w) <= fmt_w && y.saturating_add(h) <= fmt_h =>
        {
            (x, y, w, h)
        }
        _ => (0, 0, fmt_w, fmt_h),
    };
    let Some(packed) = copy_packed(bytes, offset, size, stride, x, y, width, height) else {
        tracing::debug!(
            offset,
            size,
            stride,
            fmt_w,
            fmt_h,
            "Wayland capture buffer smaller than its format; skipped"
        );
        return true;
    };
    let frame = WaylandFrame {
        width,
        height,
        stride: width * 4,
        format,
        data: packed,
        pts,
        cursor: st
            .last_cursor
            .map(|(cx, cy)| (cx - x as i32, cy - y as i32)),
    };
    let mut pacer = st.pacer.borrow_mut();
    pacer.offer(frame, now);
    !pacer.disconnected
}

/// Copies the `width`x`height` rectangle at (`x`, `y`) out of a mapped
/// buffer into packed rows, or `None` if the buffer is too small for it.
#[allow(clippy::too_many_arguments)]
fn copy_packed(
    bytes: &[u8],
    offset: usize,
    size: usize,
    stride: usize,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
) -> Option<Vec<u8>> {
    let region = bytes.get(offset..offset.checked_add(size)?)?;
    let row_bytes = width as usize * 4;
    let x_bytes = x as usize * 4;
    if height == 0 || x_bytes + row_bytes > stride {
        return None;
    }
    let last_row_end = (y as usize + height as usize - 1) * stride + x_bytes + row_bytes;
    if last_row_end > region.len() {
        return None;
    }
    let mut out = Vec::with_capacity(row_bytes * height as usize);
    for row in y as usize..(y + height) as usize {
        let start = row * stride + x_bytes;
        out.extend_from_slice(&region[start..start + row_bytes]);
    }
    Some(out)
}

// ---------------------------------------------------------------------------
// Restore token persistence.
// ---------------------------------------------------------------------------

/// Settings-store key holding `{kind: token}` for the portal session.
const RESTORE_TOKENS_KEY: &str = "wayland_screencast_restore_tokens";

/// The tokens of this run, so the capture code (which has no `AppHandle`)
/// can reuse and refresh them; `load_restore_tokens_from_store` and
/// `save_restore_tokens_to_store` move them to and from the settings.
static TOKEN_CACHE: Mutex<Vec<(WaylandSourceKind, String)>> = Mutex::new(Vec::new());

/// The cached token for `kind`.
pub fn cached_restore_token(kind: WaylandSourceKind) -> Option<String> {
    let cache = TOKEN_CACHE.lock().ok()?;
    cache
        .iter()
        .find(|(k, _)| *k == kind)
        .map(|(_, t)| t.clone())
}

/// Replaces (or with `None`, forgets) the cached token for `kind`.
pub fn cache_restore_token(kind: WaylandSourceKind, token: Option<String>) {
    if let Ok(mut cache) = TOKEN_CACHE.lock() {
        cache.retain(|(k, _)| *k != kind);
        if let Some(token) = token {
            cache.push((kind, token));
        }
    }
}

const ALL_KINDS: [WaylandSourceKind; 3] = [
    WaylandSourceKind::Monitor,
    WaylandSourceKind::Window,
    WaylandSourceKind::Any,
];

/// Fills the cache from the settings, for kinds not cached yet. Call before
/// a take starts.
pub fn load_restore_tokens_from_store<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
    for kind in ALL_KINDS {
        if cached_restore_token(kind).is_none() {
            if let Some(token) = load_restore_token(app, kind) {
                cache_restore_token(kind, Some(token));
            }
        }
    }
}

/// Writes the cache to the settings. Call after a take started: portals
/// hand out a new token with each session.
pub fn save_restore_tokens_to_store<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
    for kind in ALL_KINDS {
        if let Some(token) = cached_restore_token(kind) {
            if load_restore_token(app, kind).as_deref() != Some(token.as_str()) {
                if let Err(err) = save_restore_token(app, kind, Some(&token)) {
                    tracing::warn!("could not save the screen-sharing restore token: {err}");
                }
            }
        }
    }
}

/// The restore token saved after the last take of this kind, if any.
pub fn load_restore_token<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    kind: WaylandSourceKind,
) -> Option<String> {
    use tauri_plugin_store::StoreExt;
    app.store(crate::commands::SETTINGS_STORE)
        .ok()?
        .get(RESTORE_TOKENS_KEY)?
        .get(kind.key())?
        .as_str()
        .map(str::to_owned)
}

/// Saves (or, with `None`, forgets) the token for the next take of this kind.
/// Portals hand out a fresh token with every session, so save after each.
pub fn save_restore_token<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    kind: WaylandSourceKind,
    token: Option<&str>,
) -> Result<(), String> {
    use tauri_plugin_store::StoreExt;
    let store = app
        .store(crate::commands::SETTINGS_STORE)
        .map_err(|e| e.to_string())?;
    let mut tokens = store
        .get(RESTORE_TOKENS_KEY)
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    match token {
        Some(token) => {
            tokens.insert(kind.key().into(), serde_json::json!(token));
        }
        None => {
            tokens.remove(kind.key());
        }
    }
    store.set(RESTORE_TOKENS_KEY, serde_json::Value::Object(tokens));
    store.save().map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// Backend selection.
// ---------------------------------------------------------------------------

/// Which capture backend a Linux session should use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinuxBackend {
    /// Read the X server directly (XShm / XFixes).
    X11,
    /// The ScreenCast portal over PipeWire.
    WaylandPortal,
    /// Neither works; the message says what to do about it.
    Unavailable(String),
}

/// The environment `decide_backend` looks at, captured so the decision is a
/// pure function the tests can drive.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionEnv {
    /// `XDG_SESSION_TYPE`, trimmed and lower-cased; empty when unset.
    pub session_type: String,
    /// `WAYLAND_DISPLAY` is set and non-empty.
    pub wayland_display: bool,
    /// `DISPLAY` is set and non-empty (on Wayland, that is XWayland).
    pub x_display: bool,
}

impl SessionEnv {
    pub fn from_env() -> Self {
        let set = |name: &str| std::env::var_os(name).is_some_and(|v| !v.is_empty());
        Self {
            session_type: std::env::var("XDG_SESSION_TYPE")
                .map(|s| s.trim().to_ascii_lowercase())
                .unwrap_or_default(),
            wayland_display: set("WAYLAND_DISPLAY"),
            x_display: set("DISPLAY"),
        }
    }
}

/// The backend for this session. Probes the portal over D-Bus only when the
/// session is Wayland, so X11 sessions pay nothing.
pub fn pick_backend() -> LinuxBackend {
    decide_backend(&SessionEnv::from_env(), portal_screencast_available)
}

/// The decision behind `pick_backend`:
///   * `XDG_SESSION_TYPE=wayland` (or no usable session type but a
///     `WAYLAND_DISPLAY`, as when sway is started from a tty, where logind
///     says `tty`): the portal, even when XWayland sets `DISPLAY`, because
///     XWayland only sees X clients and records native windows as black.
///     No portal there is an error that says what to install; we never fall
///     back to XWayland's half-empty picture.
///   * `XDG_SESSION_TYPE=x11`, or no session type and only `DISPLAY`: X11.
///   * Nothing: no graphical session to record.
pub fn decide_backend(env: &SessionEnv, portal_available: impl FnOnce() -> bool) -> LinuxBackend {
    let wayland = match env.session_type.as_str() {
        "wayland" => true,
        "x11" => false,
        // "tty", "mir", "unspecified", empty...: go by the sockets.
        _ => env.wayland_display,
    };
    if wayland {
        return if portal_available() {
            LinuxBackend::WaylandPortal
        } else {
            LinuxBackend::Unavailable(NO_PORTAL.into())
        };
    }
    if env.x_display {
        return LinuxBackend::X11;
    }
    LinuxBackend::Unavailable(if env.session_type == "x11" {
        "This is an X11 session but DISPLAY is not set, so there is no screen to record. \
         Start Clipy from your desktop session rather than a terminal or service."
            .into()
    } else {
        "No graphical session found (neither WAYLAND_DISPLAY nor DISPLAY is set). \
         Start Clipy from inside your desktop session."
            .into()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(session_type: &str, wayland: bool, x: bool) -> SessionEnv {
        SessionEnv {
            session_type: session_type.into(),
            wayland_display: wayland,
            x_display: x,
        }
    }

    #[test]
    fn backend_decision_table() {
        use LinuxBackend::*;
        // (XDG_SESSION_TYPE, WAYLAND_DISPLAY, DISPLAY, portal) -> backend
        let cases: &[(&str, bool, bool, bool, Option<LinuxBackend>)] = &[
            // Wayland with a portal: the portal, XWayland or not.
            ("wayland", true, false, true, Some(WaylandPortal)),
            ("wayland", true, true, true, Some(WaylandPortal)),
            ("wayland", false, false, true, Some(WaylandPortal)),
            // Wayland without a portal: never XWayland's partial picture.
            ("wayland", true, true, false, None),
            ("wayland", true, false, false, None),
            // X11 sessions: X11, even with a nested Wayland socket.
            ("x11", false, true, true, Some(X11)),
            ("x11", true, true, true, Some(X11)),
            ("x11", false, false, true, None),
            // logind says tty (sway from a console) or nothing: sockets decide.
            ("tty", true, true, true, Some(WaylandPortal)),
            ("tty", true, true, false, None),
            ("tty", false, true, false, Some(X11)),
            ("", true, false, true, Some(WaylandPortal)),
            ("", false, true, true, Some(X11)),
            ("", false, false, true, None),
            ("mir", false, false, false, None),
        ];
        for (kind, wayland, x, portal, want) in cases {
            let got = decide_backend(&env(kind, *wayland, *x), || *portal);
            match want {
                Some(want) => assert_eq!(&got, want, "{kind:?} w={wayland} x={x} p={portal}"),
                None => assert!(
                    matches!(got, Unavailable(ref m) if !m.is_empty()),
                    "{kind:?} w={wayland} x={x} p={portal}: {got:?}"
                ),
            }
        }
    }

    #[test]
    fn portal_is_not_probed_on_x11() {
        let got = decide_backend(&env("x11", false, true), || panic!("probed"));
        assert_eq!(got, LinuxBackend::X11);
    }

    #[test]
    fn unavailable_messages_say_what_to_do() {
        let LinuxBackend::Unavailable(msg) = decide_backend(&env("wayland", true, true), || false)
        else {
            panic!("expected unavailable");
        };
        assert!(msg.contains("xdg-desktop-portal"), "{msg}");
        let LinuxBackend::Unavailable(msg) = decide_backend(&env("", false, false), || true) else {
            panic!("expected unavailable");
        };
        assert!(msg.contains("WAYLAND_DISPLAY"), "{msg}");
    }

    #[test]
    fn source_types_follow_what_the_portal_offers() {
        let both = SourceType::Monitor | SourceType::Window;
        let monitor: BitFlags<SourceType> = SourceType::Monitor.into();
        assert_eq!(
            source_types_for(WaylandSourceKind::Any, both).unwrap(),
            both
        );
        assert_eq!(
            source_types_for(WaylandSourceKind::Any, monitor).unwrap(),
            monitor
        );
        assert_eq!(
            source_types_for(WaylandSourceKind::Monitor, both).unwrap(),
            monitor
        );
        assert!(matches!(
            source_types_for(WaylandSourceKind::Window, monitor),
            Err(WaylandCaptureError::Unsupported(_))
        ));
        // A portal that reports nothing is asked anyway.
        assert_eq!(
            source_types_for(WaylandSourceKind::Window, BitFlags::empty()).unwrap(),
            SourceType::Window
        );
    }

    #[test]
    fn cursor_mode_prefers_metadata_then_embedded() {
        let all = CursorMode::Hidden | CursorMode::Embedded | CursorMode::Metadata;
        let no_meta = CursorMode::Hidden | CursorMode::Embedded;
        assert_eq!(cursor_mode_for(true, all), Some(CursorMode::Metadata));
        assert_eq!(cursor_mode_for(false, all), Some(CursorMode::Embedded));
        assert_eq!(cursor_mode_for(true, no_meta), Some(CursorMode::Embedded));
        assert_eq!(
            cursor_mode_for(true, CursorMode::Hidden.into()),
            Some(CursorMode::Hidden)
        );
        assert_eq!(cursor_mode_for(true, BitFlags::empty()), None);
    }

    #[test]
    fn to_bgra_swaps_and_fills_alpha() {
        let frame = |format, data: Vec<u8>, stride| WaylandFrame {
            width: 2,
            height: 1,
            stride,
            format,
            data,
            pts: Duration::ZERO,
            cursor: None,
        };
        let px = vec![1, 2, 3, 4, 5, 6, 7, 8];
        assert_eq!(frame(WaylandPixelFormat::Bgra, px.clone(), 8).to_bgra(), px);
        assert_eq!(
            frame(WaylandPixelFormat::Bgrx, px.clone(), 8).to_bgra(),
            vec![1, 2, 3, 255, 5, 6, 7, 255]
        );
        assert_eq!(
            frame(WaylandPixelFormat::Rgba, px.clone(), 8).to_bgra(),
            vec![3, 2, 1, 4, 7, 6, 5, 8]
        );
        assert_eq!(
            frame(WaylandPixelFormat::Rgbx, px.clone(), 8).to_bgra(),
            vec![3, 2, 1, 255, 7, 6, 5, 255]
        );
        // Padded rows: the padding is dropped.
        let mut padded = px.clone();
        padded.extend([0, 0, 0, 0]);
        assert_eq!(frame(WaylandPixelFormat::Bgra, padded, 12).to_bgra(), px);
        // Short data is black, not a panic.
        assert_eq!(
            frame(WaylandPixelFormat::Bgra, vec![1, 2], 8).to_bgra(),
            vec![0; 8]
        );
    }

    #[test]
    fn copy_packed_crops_and_bounds_checks() {
        // 3x2 pixels, stride 16 (one pixel of padding per row).
        let mut buf = Vec::new();
        for row in 0..2u8 {
            for col in 0..4u8 {
                buf.extend([row * 10 + col; 4]);
            }
        }
        let full = copy_packed(&buf, 0, buf.len(), 16, 0, 0, 3, 2).unwrap();
        assert_eq!(full.len(), 3 * 2 * 4);
        assert_eq!(full[12], 10);
        let crop = copy_packed(&buf, 0, buf.len(), 16, 1, 1, 2, 1).unwrap();
        assert_eq!(crop, vec![11, 11, 11, 11, 12, 12, 12, 12]);
        assert!(copy_packed(&buf, 0, buf.len(), 16, 0, 0, 3, 3).is_none());
        assert!(copy_packed(&buf, 0, buf.len(), 8, 0, 0, 3, 1).is_none());
        assert!(copy_packed(&buf, 4, buf.len(), 16, 0, 0, 1, 1).is_none());
    }

    fn test_frame(pts_ms: u64, cursor: Option<(i32, i32)>) -> WaylandFrame {
        WaylandFrame {
            width: 1,
            height: 1,
            stride: 4,
            format: WaylandPixelFormat::Bgrx,
            data: vec![pts_ms as u8; 4],
            pts: Duration::from_millis(pts_ms),
            cursor,
        }
    }

    #[test]
    fn pacer_holds_the_rate_and_keeps_the_newest_frame() {
        let (tx, rx) = mpsc::sync_channel(1000);
        let mut pacer = Pacer::new(30, false, tx, Arc::new(AtomicU64::new(0)));
        let t0 = Instant::now();
        // 60 frames a second for 2 s: about 30 a second come out.
        for i in 0..120u64 {
            let now = t0 + Duration::from_micros(i * 16_667);
            pacer.offer(test_frame(i * 17, None), now);
            pacer.tick(now + Duration::from_millis(8));
        }
        let sent: Vec<_> = rx.try_iter().collect();
        assert!((58..=62).contains(&sent.len()), "{}", sent.len());
        assert!(sent.windows(2).all(|w| w[0].pts < w[1].pts));

        // A frame that arrives early is not lost: the timer sends it once due.
        let (tx, rx) = mpsc::sync_channel(10);
        let mut pacer = Pacer::new(10, false, tx, Arc::new(AtomicU64::new(0)));
        pacer.offer(test_frame(0, None), t0);
        pacer.offer(test_frame(10, None), t0 + Duration::from_millis(10));
        pacer.offer(test_frame(20, None), t0 + Duration::from_millis(20));
        assert_eq!(
            rx.try_iter().map(|f| f.pts.as_millis()).collect::<Vec<_>>(),
            [0]
        );
        pacer.tick(t0 + Duration::from_millis(60));
        assert!(rx.try_recv().is_err(), "sent before it was due");
        pacer.tick(t0 + Duration::from_millis(101));
        // The newest of the held frames, with its own timestamp.
        assert_eq!(rx.try_recv().unwrap().pts.as_millis(), 20);
        pacer.tick(t0 + Duration::from_millis(300));
        assert!(rx.try_recv().is_err(), "nothing new to send");
    }

    #[test]
    fn pacer_resends_the_picture_for_pointer_only_updates() {
        let (tx, rx) = mpsc::sync_channel(10);
        let mut pacer = Pacer::new(10, true, tx, Arc::new(AtomicU64::new(0)));
        let t0 = Instant::now();
        pacer.offer(test_frame(0, Some((1, 1))), t0);
        assert_eq!(rx.try_recv().unwrap().cursor, Some((1, 1)));
        let later = t0 + Duration::from_millis(150);
        pacer.cursor_moved(Some((5, 6)), Duration::from_millis(150), later);
        let moved = rx.try_recv().unwrap();
        assert_eq!(
            (moved.cursor, moved.pts.as_millis(), moved.data[0]),
            (Some((5, 6)), 150, 0)
        );
        // Same position again: nothing to send.
        pacer.cursor_moved(
            Some((5, 6)),
            Duration::from_millis(300),
            later + Duration::from_millis(150),
        );
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn pacer_counts_drops_and_notices_a_gone_consumer() {
        let dropped = Arc::new(AtomicU64::new(0));
        let (tx, rx) = mpsc::sync_channel(1);
        let mut pacer = Pacer::new(1000, false, tx, dropped.clone());
        let t0 = Instant::now();
        for i in 0..3u64 {
            pacer.offer(test_frame(i, None), t0 + Duration::from_millis(i * 10));
        }
        // Frame 0 went out; frame 1 was held back, then replaced by frame 2.
        assert_eq!(dropped.load(Ordering::Relaxed), 1);
        drop(rx);
        pacer.offer(test_frame(50, None), t0 + Duration::from_millis(50));
        assert!(pacer.disconnected);
    }

    #[test]
    fn portal_failure_sentences_have_a_catalog_code() {
        for sentence in [
            super::NO_PORTAL.to_string(),
            super::WaylandCaptureError::Cancelled.to_string(),
        ] {
            assert!(crate::i18n::has_error_code(&sentence), "{sentence}");
        }
    }

    #[test]
    fn pacer_keeps_the_newest_frame_while_the_channel_is_full() {
        let dropped = Arc::new(AtomicU64::new(0));
        let (tx, rx) = mpsc::sync_channel(1);
        let mut pacer = Pacer::new(1000, false, tx, dropped.clone());
        let t0 = Instant::now();
        pacer.offer(test_frame(0, None), t0);
        // The last change before the screen goes still meets a full channel.
        pacer.offer(test_frame(1, None), t0 + Duration::from_millis(10));
        assert_eq!(rx.try_recv().unwrap().pts, Duration::from_millis(0));
        // No new frame comes; the timer's next tick delivers the held one.
        pacer.tick(t0 + Duration::from_millis(20));
        assert_eq!(rx.try_recv().unwrap().pts, Duration::from_millis(1));
        assert_eq!(dropped.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn negotiation_pods_serialize() {
        assert!(!enum_format_pod(30).unwrap().is_empty());
        assert_eq!(negotiation_pods(false).unwrap().len(), 3);
        assert_eq!(negotiation_pods(true).unwrap().len(), 4);
        for pod in negotiation_pods(true).unwrap() {
            assert!(spa::pod::Pod::from_bytes(&pod).is_some());
        }
    }

    #[test]
    fn start_without_a_session_bus_is_an_error() {
        // Only where there is no bus at all: on a desktop this would open
        // the real share dialog.
        let bus_socket = std::env::var_os("XDG_RUNTIME_DIR")
            .map(|d| std::path::Path::new(&d).join("bus").exists())
            .unwrap_or(false);
        if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some() || bus_socket {
            return;
        }
        match WaylandScreenCast::start(WaylandCaptureOptions::default()) {
            Err(WaylandCaptureError::PortalUnavailable(msg)) => assert!(!msg.is_empty()),
            Err(other) => panic!("unexpected error: {other:?}"),
            Ok(_) => panic!("started without a session bus"),
        }
    }

    #[test]
    fn restore_token_cache_replaces_and_forgets() {
        cache_restore_token(WaylandSourceKind::Window, Some("a".into()));
        cache_restore_token(WaylandSourceKind::Window, Some("b".into()));
        assert_eq!(
            cached_restore_token(WaylandSourceKind::Window).as_deref(),
            Some("b")
        );
        cache_restore_token(WaylandSourceKind::Window, None);
        assert_eq!(cached_restore_token(WaylandSourceKind::Window), None);
    }

    #[test]
    fn availability_probe_never_panics() {
        // With or without a session bus, it answers.
        let _ = portal_screencast_available();
    }
}

/// Runs against a real compositor, portal and PipeWire only when
/// `scripts/wayland-headless-test.sh` starts them (headless sway with
/// xdg-desktop-portal-wlr) and sets `CLIPY_WAYLAND_LIVE`; ignored otherwise.
#[cfg(test)]
mod live_tests {
    use super::*;
    use std::process::Command;
    use std::sync::mpsc::RecvTimeoutError;

    fn env(name: &str) -> Option<String> {
        std::env::var(name).ok().filter(|v| !v.is_empty())
    }

    fn expected_size() -> (u32, u32) {
        let size = env("CLIPY_WAYLAND_EXPECT_SIZE").unwrap_or_else(|| "1280x720".into());
        let (w, h) = size.split_once('x').expect("WxH");
        (w.parse().unwrap(), h.parse().unwrap())
    }

    fn expected_rgb() -> [u8; 3] {
        let hex = env("CLIPY_WAYLAND_EXPECT_RGB").unwrap_or_else(|| "ff0000".into());
        let v = u32::from_str_radix(&hex, 16).unwrap();
        [(v >> 16) as u8, (v >> 8) as u8, v as u8]
    }

    /// RGB at (x, y) of a frame, whatever its byte order.
    fn rgb_at(frame: &WaylandFrame, x: u32, y: u32) -> [u8; 3] {
        let i = (y * frame.stride + x * 4) as usize;
        let p = &frame.data[i..i + 4];
        if frame.format.is_rgb_order() {
            [p[0], p[1], p[2]]
        } else {
            [p[2], p[1], p[0]]
        }
    }

    fn close(a: [u8; 3], b: [u8; 3]) -> bool {
        a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 8)
    }

    fn swaymsg(args: &[&str]) {
        let out = Command::new("swaymsg")
            .args(args)
            .output()
            .expect("swaymsg");
        eprintln!(
            "swaymsg {}: {} {}",
            args.join(" "),
            out.status,
            String::from_utf8_lossy(&out.stdout).trim()
        );
    }

    /// Frames received in `window`, handed to `each`.
    fn collect(
        rx: &Receiver<WaylandFrame>,
        window: Duration,
        mut each: impl FnMut(&WaylandFrame),
    ) -> usize {
        let deadline = Instant::now() + window;
        let mut n = 0;
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            match rx.recv_timeout(left) {
                Ok(frame) => {
                    n += 1;
                    each(&frame);
                }
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => panic!("stream ended early"),
            }
        }
        n
    }

    /// Feeds frames into the app's real encoder.
    struct Mp4Sink {
        encoder: crate::encoder::Mp4Encoder,
        first_pts: Option<Duration>,
        frames: u64,
    }

    impl Mp4Sink {
        fn open(path: &std::path::Path, width: u32, height: u32, fps: u32) -> Self {
            let encoder = crate::encoder::Mp4Encoder::open(
                path,
                crate::encoder::Config {
                    width,
                    height,
                    fps,
                    video_bitrate_bps: 3_000_000,
                },
            )
            .expect("open encoder");
            Self {
                encoder,
                first_pts: None,
                frames: 0,
            }
        }

        /// The same conversion capture/linux.rs is expected to do: packed
        /// BGRA into an `ffmpeg` BGRA frame with the PTS in microseconds.
        fn push(&mut self, frame: &WaylandFrame) {
            let bgra = frame.to_bgra();
            let mut ff =
                ffmpeg::frame::Video::new(ffmpeg::format::Pixel::BGRA, frame.width, frame.height);
            let row = frame.width as usize * 4;
            let stride = ff.stride(0);
            let dst = ff.data_mut(0);
            for y in 0..frame.height as usize {
                dst[y * stride..y * stride + row].copy_from_slice(&bgra[y * row..(y + 1) * row]);
            }
            let first = *self.first_pts.get_or_insert(frame.pts);
            ff.set_pts(Some(crate::encoder::Mp4Encoder::video_pts(
                frame.pts.saturating_sub(first),
            )));
            self.encoder.queue_video(ff).expect("queue video");
            self.frames += 1;
        }

        fn finish(mut self) -> u64 {
            self.encoder.finish().expect("finish encoder");
            self.frames
        }
    }

    #[test]
    #[ignore = "needs scripts/wayland-headless-test.sh (sway + portal + PipeWire)"]
    fn live_portal_capture() {
        if env("CLIPY_WAYLAND_LIVE").is_none() {
            eprintln!("CLIPY_WAYLAND_LIVE unset; skipping");
            return;
        }
        let _ = tracing_subscriber::fmt()
            .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
            .with_test_writer()
            .try_init();
        let (want_w, want_h) = expected_size();
        let want_rgb = expected_rgb();
        let fps = 30;
        assert!(portal_screencast_available(), "portal not available");
        assert_eq!(pick_backend(), LinuxBackend::WaylandPortal);

        // 1. Start, then ~3 s of frames: size, rate, colour, and an MP4.
        let t0 = Instant::now();
        let (cast, rx) = WaylandScreenCast::start(WaylandCaptureOptions {
            kind: WaylandSourceKind::Monitor,
            fps,
            cursor_metadata: true,
            restore_token: None,
        })
        .expect("start screencast");
        eprintln!(
            "started in {:?}; cursor metadata: {}; source size {:?}; restore token: {:?}",
            t0.elapsed(),
            cast.cursor_is_metadata(),
            cast.source_size(),
            cast.restore_token()
        );
        let first = rx
            .recv_timeout(Duration::from_secs(10))
            .expect("first frame");
        eprintln!(
            "first frame after {:?}: {}x{} stride {} {:?} cursor {:?}",
            t0.elapsed(),
            first.width,
            first.height,
            first.stride,
            first.format,
            first.cursor
        );
        assert_eq!((first.width, first.height), (want_w, want_h));
        let probe = (want_w * 3 / 4, want_h * 3 / 4);
        let got = rgb_at(&first, probe.0, probe.1);
        assert!(close(got, want_rgb), "pixel {got:?} != {want_rgb:?}");

        let mut sink = env("CLIPY_WAYLAND_MP4")
            .map(|p| Mp4Sink::open(std::path::Path::new(&p), want_w, want_h, fps));
        if let Some(sink) = sink.as_mut() {
            sink.push(&first);
        }
        let window = Duration::from_secs(3);
        let dropped_before = cast.frames_dropped();
        let mut wrong_size = 0;
        let mut wrong_colour = 0;
        let mut last_pts = first.pts;
        let mut non_monotonic = 0;
        let n = collect(&rx, window, |f| {
            if (f.width, f.height) != (want_w, want_h) {
                wrong_size += 1;
            }
            if !close(rgb_at(f, probe.0, probe.1), want_rgb) {
                wrong_colour += 1;
            }
            if f.pts <= last_pts {
                non_monotonic += 1;
            }
            last_pts = f.pts;
            if let Some(sink) = sink.as_mut() {
                sink.push(f);
            }
        });
        // What the stream delivered, counting frames this (debug-build,
        // encoding) consumer was too slow for and the channel dropped.
        let dropped = cast.frames_dropped() - dropped_before;
        let rate = (n as u64 + dropped) as f64 / window.as_secs_f64();
        eprintln!(
            "{n} frames received + {dropped} dropped in {window:?} = {rate:.1} fps (asked {fps}); \
             wrong size {wrong_size}, wrong colour {wrong_colour}, non-monotonic pts {non_monotonic}"
        );
        assert_eq!(wrong_size, 0);
        assert_eq!(wrong_colour, 0);
        assert_eq!(non_monotonic, 0);
        assert!(
            rate >= fps as f64 * 0.5 && rate <= fps as f64 * 1.2,
            "rate {rate:.1} not near {fps}"
        );
        if let Some(sink) = sink.take() {
            let frames = sink.finish();
            eprintln!("encoded {frames} frames to {:?}", env("CLIPY_WAYLAND_MP4"));
        }

        // 2. Resize the output mid-stream: the stream renegotiates.
        swaymsg(&["output", "HEADLESS-1", "resolution", "1024x768"]);
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut resized = None;
        while Instant::now() < deadline {
            match rx.recv_timeout(Duration::from_millis(500)) {
                Ok(f) if (f.width, f.height) == (1024, 768) => {
                    resized = Some(f);
                    break;
                }
                Ok(_) | Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => panic!("stream ended on resize"),
            }
        }
        let resized = resized.expect("a 1024x768 frame after the resize");
        let got = rgb_at(&resized, 1024 * 3 / 4, 768 * 3 / 4);
        assert!(close(got, want_rgb), "resized pixel {got:?}");
        eprintln!("resize renegotiated: {}x{}", resized.width, resized.height);
        swaymsg(&[
            "output",
            "HEADLESS-1",
            "resolution",
            &format!("{want_w}x{want_h}"),
        ]);

        // 3. Stop, then start again with the restore token.
        let token = cast.restore_token();
        let t = Instant::now();
        cast.stop();
        eprintln!("stopped in {:?}", t.elapsed());
        assert!(
            rx.recv_timeout(Duration::from_secs(2)).is_err() || rx.try_iter().count() < 8,
            "frames kept coming after stop"
        );

        let (cast, rx) = WaylandScreenCast::start(WaylandCaptureOptions {
            kind: WaylandSourceKind::Monitor,
            fps,
            cursor_metadata: false,
            restore_token: token.clone(),
        })
        .expect("restart with token");
        let again = rx
            .recv_timeout(Duration::from_secs(10))
            .expect("frame after restart");
        eprintln!(
            "restarted with token {:?}: {}x{}, new token {:?}",
            token.is_some(),
            again.width,
            again.height,
            cast.restore_token()
        );

        // 4. Unplug the shared output: the channel disconnects.
        swaymsg(&["create_output"]);
        std::thread::sleep(Duration::from_millis(300));
        swaymsg(&["output", "HEADLESS-1", "unplug"]);
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut ended = false;
        while Instant::now() < deadline {
            if let Err(RecvTimeoutError::Disconnected) = rx.recv_timeout(Duration::from_millis(500))
            {
                ended = true;
                break;
            }
        }
        eprintln!(
            "after unplug: ended={ended}, reason={:?}",
            cast.end_reason()
        );
        assert!(ended, "stream did not end when its output was unplugged");
        cast.stop();
    }

    #[test]
    #[ignore = "needs scripts/wayland-headless-test.sh with a chooser that picks nothing"]
    fn live_portal_cancel() {
        if env("CLIPY_WAYLAND_LIVE_CANCEL").is_none() {
            eprintln!("CLIPY_WAYLAND_LIVE_CANCEL unset; skipping");
            return;
        }
        match WaylandScreenCast::start(WaylandCaptureOptions::default()) {
            Err(err) => {
                eprintln!("start failed as expected: {err:?} / {err}");
                assert!(
                    matches!(err, WaylandCaptureError::Cancelled),
                    "expected Cancelled, got {err:?}"
                );
            }
            Ok(_) => panic!("started although the chooser picked nothing"),
        }
    }
}
