//! Webcams on Linux: V4L2 discovery and camera capture through FFmpeg's
//! `video4linux2` input, the counterpart of `capture::windows_camera`.
//!
//! The camera is read natively, not through the webview, for the reasons the
//! other platforms give: a recording must not depend on a window staying
//! open, and WebKitGTK has no camera access unless the distribution built it
//! with GStreamer media streams, which Tauri does not turn on. The bubble
//! therefore gets JPEG preview frames from here (`native-webcam-frame`), the
//! same events the Windows camera recorder sends.
//!
//! Discovery reads sysfs for names and asks each `/dev/videoN` node for its
//! capabilities, keeping only video-capture nodes (a UVC camera also exposes
//! a metadata node that cannot stream pictures). The id is the node's
//! `/dev/v4l/by-id` link when udev made one, so a camera keeps its id across
//! reboots and replugs instead of following whichever `videoN` number it got.
//!
//! Capture opens the node with libavdevice, picks a mode the same way the
//! Windows reader does (smooth frame rate first, then the largest height
//! within the cap), decodes (MJPEG or raw YUV) and converts to BGRA at the
//! recording size in one swscale pass. Frames leave as [`BgraFrame`], the
//! shape the Windows pump already scales and encodes.
//!
//! The input is injectable ([`CameraInput`]): tests drive the very same
//! open, decode, convert and delivery code with FFmpeg's `lavfi` test source
//! standing in for `video4linux2`, since CI machines have no camera.
//!
//! Background effects are not applied on Linux yet; `camera_effects` refuses
//! anything but the original background here, so recordings and the bubble
//! always show the camera as it is.

#![cfg(target_os = "linux")]

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    mpsc as std_mpsc, Arc,
};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use ffmpeg::{format::Pixel, frame, software::scaling};
use tauri::{AppHandle, Emitter, Manager, Runtime};
use tokio::sync::mpsc;

use crate::native_webcam::{
    NativeWebcamFrameDto, EVENT_NATIVE_WEBCAM_FRAME, EVENT_NATIVE_WEBCAM_START,
    EVENT_NATIVE_WEBCAM_STOP,
};
use crate::types::WebcamDeviceDto;

/// How long a start waits for the first frame. UVC cameras usually deliver
/// within a second; some take a few to settle exposure.
pub(crate) const START_TIMEOUT: Duration = Duration::from_secs(12);
/// A camera that stops sending for this long during a take is treated as
/// gone. A working camera never pauses this long, even in the dark (UVC
/// lowers the frame rate to about 5 fps at worst).
pub(crate) const STALL_TIMEOUT: Duration = Duration::from_secs(4);
/// How long a failed start waits for the camera thread before returning
/// without it.
const STOP_TIMEOUT: Duration = Duration::from_secs(3);
/// Poll interval while the non-blocking device has no frame ready.
const IDLE_POLL: Duration = Duration::from_millis(4);
/// Only thins cameras running faster than ~50 fps, as on Windows.
const MIN_FRAME_GAP: Duration = Duration::from_millis(20);
/// Used when the user has no resolution cap: 1080p, like the screen path.
const DEFAULT_MAX_HEIGHT: u32 = 1080;
/// The bubble shows at most 960x540, so its own session does not need more
/// than 720p from the camera (less USB bandwidth, less decoding).
pub(crate) const PREVIEW_CAPTURE_HEIGHT: u32 = 720;
/// Same bounding box and quantiser as the Windows and macOS previews.
const PREVIEW_MAX_WIDTH: u32 = 960;
const PREVIEW_MAX_HEIGHT: u32 = 540;
const PREVIEW_JPEG_QUALITY: i32 = 5;
/// Frame rate asked of the camera when it lists none.
const PREFERRED_FPS: f64 = 30.0;

pub(crate) const CAMERA_UNAVAILABLE: &str =
    "Selected camera is unavailable. Reconnect it or choose another camera.";
pub(crate) const CAMERA_NOT_FOUND: &str = "No camera found. Connect a camera and try again.";
pub(crate) const CAMERA_DISCONNECTED: &str =
    "Camera disconnected. Reconnect it or choose another camera.";
const CAMERA_PERMISSION: &str = "Clipy can't open the camera. Make sure your user can use video \
     devices (on most systems, the \"video\" group), then try again.";
const CAMERA_BUSY: &str = "The camera is in use by another app. Close it there, then try again.";

/// Set while a camera-only recording owns the camera.
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// Counts recording starts, so a thread left behind by a failed start never
/// hides a later session's bubble.
static SESSION: AtomicU64 = AtomicU64::new(0);

pub fn is_active() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

// ===========================================================================
// Discovery
// ===========================================================================

/// Where discovery looks. The real tree is `/sys/class/video4linux` and
/// `/dev`; tests point it at a fixture in a temporary directory.
#[derive(Clone, Debug)]
pub(crate) struct V4l2Tree {
    /// Holds one `videoN` directory per node, each with a `name` file.
    pub sys_class: PathBuf,
    /// Holds the `videoN` device nodes and the `v4l/by-id` and
    /// `v4l/by-path` link directories udev maintains.
    pub dev: PathBuf,
}

impl V4l2Tree {
    pub(crate) fn system() -> Self {
        Self {
            sys_class: PathBuf::from("/sys/class/video4linux"),
            dev: PathBuf::from("/dev"),
        }
    }
}

/// Reads a node's V4L2 capability bits. The real probe is an ioctl on the
/// device; tests answer from a table.
pub(crate) trait CapsProbe {
    fn device_caps(&self, node: &Path) -> io::Result<u32>;
}

/// `VIDIOC_QUERYCAP` on the real device node.
pub(crate) struct IoctlProbe;

impl CapsProbe for IoctlProbe {
    fn device_caps(&self, node: &Path) -> io::Result<u32> {
        v4l2::query_caps(node)
    }
}

/// Webcams on this machine, in `videoN` order. An empty list (no V4L2 at
/// all, as in containers) is not an error.
pub fn list_devices() -> Vec<WebcamDeviceDto> {
    list_devices_in(&V4l2Tree::system(), &IoctlProbe)
}

/// One capture node found by discovery.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CameraNode {
    /// What the app stores and sends back: the stable link when there is one.
    pub id: String,
    pub name: String,
    /// The `/dev/videoN` node itself.
    pub node: PathBuf,
}

pub(crate) fn list_devices_in(tree: &V4l2Tree, probe: &dyn CapsProbe) -> Vec<WebcamDeviceDto> {
    capture_nodes(tree, probe)
        .into_iter()
        .map(|node| WebcamDeviceDto {
            id: node.id,
            name: node.name,
        })
        .collect()
}

pub(crate) fn capture_nodes(tree: &V4l2Tree, probe: &dyn CapsProbe) -> Vec<CameraNode> {
    let Ok(entries) = std::fs::read_dir(&tree.sys_class) else {
        return Vec::new();
    };
    let mut nodes: Vec<(u32, String)> = entries
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| {
            let name = entry.file_name().to_str()?.to_string();
            let number = name.strip_prefix("video")?.parse::<u32>().ok()?;
            Some((number, name))
        })
        .collect();
    nodes.sort();

    let stable = stable_links(&tree.dev);
    let mut cameras: Vec<CameraNode> = Vec::new();
    for (number, node_name) in nodes {
        let node = tree.dev.join(&node_name);
        if !node.exists() {
            continue;
        }
        let sys = tree.sys_class.join(&node_name);
        let capture = match probe.device_caps(&node) {
            Ok(caps) => v4l2::is_video_capture(caps),
            // Listed anyway so the user sees the camera and gets the clear
            // permission message when it is opened, but only the primary
            // node: a UVC camera's second node is its metadata stream.
            Err(err) if err.kind() == io::ErrorKind::PermissionDenied => {
                read_trimmed(&sys.join("index")).is_none_or(|index| index == "0")
            }
            Err(_) => false,
        };
        if !capture {
            continue;
        }
        let name = read_trimmed(&sys.join("name"))
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| format!("Camera {}", number + 1));
        let id = canonical(&node)
            .and_then(|real| stable.get(&real).cloned())
            .unwrap_or_else(|| node.clone());
        cameras.push(CameraNode {
            id: id.to_string_lossy().into_owned(),
            name,
            node,
        });
    }
    disambiguate_names(&mut cameras);
    cameras
}

/// Two identical cameras would otherwise be indistinguishable in the picker.
fn disambiguate_names(cameras: &mut [CameraNode]) {
    let mut totals: HashMap<String, usize> = HashMap::new();
    for camera in cameras.iter() {
        *totals.entry(camera.name.clone()).or_default() += 1;
    }
    let mut seen: HashMap<String, usize> = HashMap::new();
    for camera in cameras.iter_mut() {
        if totals[&camera.name] < 2 {
            continue;
        }
        let count = seen.entry(camera.name.clone()).or_default();
        *count += 1;
        if *count > 1 {
            camera.name = format!("{} ({count})", camera.name);
        }
    }
}

/// Maps each real node to its preferred stable link: `by-id` over
/// `by-path`, and the first name in sort order when a node has several.
fn stable_links(dev: &Path) -> HashMap<PathBuf, PathBuf> {
    let mut links = HashMap::new();
    for kind in ["by-path", "by-id"] {
        let dir = dev.join("v4l").join(kind);
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut paths: Vec<PathBuf> = entries.filter_map(|e| e.ok()).map(|e| e.path()).collect();
        // Reverse, so the first name in order is the one left in the map.
        paths.sort();
        paths.reverse();
        for link in paths {
            if let Some(real) = canonical(&link) {
                links.insert(real, link);
            }
        }
    }
    links
}

fn canonical(path: &Path) -> Option<PathBuf> {
    std::fs::canonicalize(path).ok()
}

fn read_trimmed(path: &Path) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()
        .map(|text| text.trim().to_string())
}

/// The device node for a stored id: the first camera when `device_id` is
/// empty. Only V4L2 nodes listed by discovery are accepted, so an id from
/// the webview can never make FFmpeg open anything else.
pub(crate) fn resolve_device(
    tree: &V4l2Tree,
    probe: &dyn CapsProbe,
    device_id: &str,
) -> Result<CameraNode, String> {
    let nodes = capture_nodes(tree, probe);
    if device_id.trim().is_empty() {
        return nodes
            .into_iter()
            .next()
            .ok_or_else(|| CAMERA_NOT_FOUND.to_string());
    }
    let wanted = Path::new(device_id);
    if let Some(node) = nodes.iter().find(|node| Path::new(&node.id) == wanted) {
        return Ok(node.clone());
    }
    // Ids saved before a `by-id` link existed, or another link to the same
    // camera, still name the same node.
    let real = canonical(wanted).ok_or_else(|| CAMERA_UNAVAILABLE.to_string())?;
    nodes
        .into_iter()
        .find(|node| canonical(&node.node).as_ref() == Some(&real))
        .ok_or_else(|| CAMERA_UNAVAILABLE.to_string())
}

// ===========================================================================
// Camera modes
// ===========================================================================

/// The V4L2 pixel formats this reader asks for, by FFmpeg `input_format`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PixelKind {
    Yuyv,
    Mjpeg,
    Nv12,
    Yuv420,
}

impl PixelKind {
    pub(crate) fn from_fourcc(fourcc: u32) -> Option<Self> {
        match &fourcc.to_le_bytes() {
            b"YUYV" => Some(Self::Yuyv),
            b"MJPG" | b"JPEG" => Some(Self::Mjpeg),
            b"NV12" => Some(Self::Nv12),
            b"YU12" => Some(Self::Yuv420),
            _ => None,
        }
    }

    fn ffmpeg_name(self) -> &'static str {
        match self {
            Self::Yuyv => "yuyv422",
            Self::Mjpeg => "mjpeg",
            Self::Nv12 => "nv12",
            Self::Yuv420 => "yuv420p",
        }
    }

    fn compressed(self) -> bool {
        self == Self::Mjpeg
    }
}

/// One mode a camera offers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Mode {
    pub kind: PixelKind,
    pub width: u32,
    pub height: u32,
    /// Frame interval as V4L2 gives it (seconds = num / den); `None` when
    /// the driver lists none.
    pub interval: Option<(u32, u32)>,
}

impl Mode {
    fn fps(&self) -> f64 {
        match self.interval {
            Some((num, den)) if num > 0 => den as f64 / num as f64,
            _ => PREFERRED_FPS,
        }
    }
}

/// Ordering key for a camera mode, the same policy as the Windows reader:
/// smooth frame rate first, then the largest height that fits the cap (or
/// the smallest above it), then closest to 30 fps, then a layout that needs
/// no decoder.
fn mode_score(mode: &Mode, target_height: u32) -> (bool, bool, u32, i64, bool) {
    let fps = mode.fps();
    let smooth = fps >= 23.5;
    let fits = mode.height <= target_height;
    let size = if fits {
        mode.height
    } else {
        u32::MAX - mode.height
    };
    (
        smooth,
        fits,
        size,
        -((fps - PREFERRED_FPS).abs() * 100.0) as i64,
        !mode.kind.compressed(),
    )
}

pub(crate) fn pick_mode(modes: &[Mode], target_height: u32) -> Option<Mode> {
    modes
        .iter()
        .copied()
        .filter(|mode| mode.width >= 2 && mode.height >= 2)
        .max_by_key(|mode| mode_score(mode, target_height))
}

/// Sizes offered from a stepwise or continuous range: the common camera
/// sizes inside it, plus its largest.
pub(crate) fn sizes_in_range(range: v4l2::SizeRange) -> Vec<(u32, u32)> {
    const COMMON: [(u32, u32); 6] = [
        (640, 480),
        (800, 600),
        (1280, 720),
        (1280, 960),
        (1920, 1080),
        (3840, 2160),
    ];
    let on_step = |value: u32, min: u32, step: u32| step <= 1 || (value - min).is_multiple_of(step);
    let mut sizes: Vec<(u32, u32)> = COMMON
        .into_iter()
        .filter(|&(w, h)| {
            (range.min_width..=range.max_width).contains(&w)
                && (range.min_height..=range.max_height).contains(&h)
                && on_step(w, range.min_width, range.step_width)
                && on_step(h, range.min_height, range.step_height)
        })
        .collect();
    if range.max_width >= 2 && range.max_height >= 2 {
        sizes.push((range.max_width, range.max_height));
    }
    sizes.dedup();
    sizes
}

/// The interval to ask for within a stepwise range: 1/30 s when allowed,
/// otherwise the fastest the camera can go.
pub(crate) fn interval_in_range(min: (u32, u32), max: (u32, u32)) -> Option<(u32, u32)> {
    let seconds = |(num, den): (u32, u32)| (den > 0).then(|| num as f64 / den as f64);
    let (fastest, slowest) = (seconds(min)?, seconds(max)?);
    let wanted = 1.0 / PREFERRED_FPS;
    if (fastest..=slowest).contains(&wanted) {
        Some((1, PREFERRED_FPS as u32))
    } else {
        Some(min)
    }
}

// ===========================================================================
// Capture
// ===========================================================================

/// What FFmpeg opens: a URL, the input format that reads it, and its
/// options. `video4linux2` for cameras; tests use `lavfi`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CameraInput {
    pub url: String,
    pub format: String,
    pub options: Vec<(String, String)>,
}

impl CameraInput {
    /// A V4L2 node in `mode` (FFmpeg's driver default when `None`).
    pub(crate) fn v4l2(node: &Path, mode: Option<Mode>) -> Self {
        // Non-blocking reads let the loop notice a stop request and a
        // stalled camera instead of waiting in the driver forever.
        let mut options = vec![("fflags".to_string(), "nonblock".to_string())];
        match mode {
            Some(mode) => {
                options.push(("input_format".into(), mode.kind.ffmpeg_name().into()));
                options.push((
                    "video_size".into(),
                    format!("{}x{}", mode.width, mode.height),
                ));
                if let Some((num, den)) = mode.interval.filter(|(num, den)| *num > 0 && *den > 0) {
                    options.push(("framerate".into(), format!("{den}/{num}")));
                }
            }
            None => options.push(("framerate".into(), (PREFERRED_FPS as u32).to_string())),
        }
        Self {
            url: node.to_string_lossy().into_owned(),
            format: "video4linux2".to_string(),
            options,
        }
    }

    /// FFmpeg's `lavfi` virtual input, the stand-in camera for tests.
    #[cfg(test)]
    pub(crate) fn lavfi(graph: &str) -> Self {
        Self {
            url: graph.to_string(),
            format: "lavfi".to_string(),
            options: Vec::new(),
        }
    }
}

/// The input for a camera at `target_height`: its best mode when the driver
/// lists them, FFmpeg's default otherwise.
pub(crate) fn camera_input(node: &Path, target_height: u32) -> CameraInput {
    let modes = v4l2::list_modes(node).unwrap_or_else(|err| {
        tracing::info!("camera modes unavailable, using the driver default: {err}");
        Vec::new()
    });
    let mode = pick_mode(&modes, target_height);
    if let Some(mode) = mode {
        tracing::info!(
            width = mode.width,
            height = mode.height,
            fps = mode.fps(),
            format = mode.kind.ffmpeg_name(),
            "camera mode"
        );
    }
    CameraInput::v4l2(node, mode)
}

/// A camera frame as the recording pump takes it: tightly packed BGRA at
/// the recording size.
#[derive(Clone, Debug)]
pub struct BgraFrame {
    pub bgra: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// When the frame was read. Subtract `CameraHandles::started_at` for the
    /// encoder's PTS.
    pub captured_at: Instant,
}

pub(crate) enum Read {
    Frame(BgraFrame),
    Stopped,
}

/// An open camera: demuxer, decoder and BGRA converter.
pub(crate) struct CameraReader {
    input: ffmpeg::format::context::Input,
    stream: usize,
    decoder: ffmpeg::decoder::Video,
    max_height: Option<u32>,
    converter: Option<Converter>,
    decoded: frame::Video,
    last_frame: Instant,
}

struct Converter {
    key: (Pixel, u32, u32),
    output: (u32, u32),
    scaler: scaling::Context,
    target: frame::Video,
}

// SAFETY: Category 9 — thread confinement. The reader is created on one
// thread and moved once, before first use, to the camera thread that owns it
// for the rest of its life; FFmpeg contexts are safe to use from any single
// thread at a time.
unsafe impl Send for CameraReader {}

impl CameraReader {
    /// Open `input`. Frames come out scaled to fit `max_height` (by the same
    /// rule as screen capture), never upscaled.
    pub(crate) fn open(input: &CameraInput, max_height: Option<u32>) -> Result<Self, String> {
        crate::encoder::Mp4Encoder::init_global();
        let format = find_input_format(&input.format)
            .ok_or_else(|| format!("FFmpeg has no `{}` input", input.format))?;
        let mut options = ffmpeg::Dictionary::new();
        for (key, value) in &input.options {
            options.set(key, value);
        }
        let context = ffmpeg::format::open_with(&input.url, &format, options)
            .map_err(|err| open_error(&input.url, err))?;
        let ffmpeg::format::context::Context::Input(input_context) = context else {
            return Err("camera opened as an output".to_string());
        };
        let stream = input_context
            .streams()
            .best(ffmpeg::media::Type::Video)
            .ok_or("camera has no video stream")?;
        let index = stream.index();
        let decoder = ffmpeg::codec::context::Context::from_parameters(stream.parameters())
            .and_then(|context| context.decoder().video())
            .map_err(|err| format!("camera decoder: {err}"))?;
        Ok(Self {
            input: input_context,
            stream: index,
            decoder,
            max_height,
            converter: None,
            decoded: frame::Video::empty(),
            last_frame: Instant::now(),
        })
    }

    /// The next picture. Waits at most `timeout` for it; returns
    /// `Read::Stopped` as soon as `stop` returns true (polled between reads).
    pub(crate) fn next_frame(
        &mut self,
        stop: &dyn Fn() -> bool,
        timeout: Duration,
    ) -> Result<Read, String> {
        let started = Instant::now();
        let mut packet = ffmpeg::Packet::empty();
        loop {
            if stop() {
                return Ok(Read::Stopped);
            }
            // A decoder may hold a picture back until its next packet.
            match self.decoder.receive_frame(&mut self.decoded) {
                Ok(()) => return self.convert().map(Read::Frame),
                Err(ffmpeg::Error::Other { errno }) if errno == ffmpeg::error::EAGAIN => {}
                Err(ffmpeg::Error::Eof) => return Err(CAMERA_DISCONNECTED.to_string()),
                Err(err) => return Err(format!("camera decode: {err}")),
            }
            match packet.read(&mut self.input) {
                Ok(()) => {}
                Err(ffmpeg::Error::Other { errno }) if errno == ffmpeg::error::EAGAIN => {
                    if started.elapsed() >= timeout {
                        return Err(CAMERA_DISCONNECTED.to_string());
                    }
                    std::thread::sleep(IDLE_POLL);
                    continue;
                }
                Err(ffmpeg::Error::Eof) => return Err(CAMERA_DISCONNECTED.to_string()),
                // ENODEV and friends: the camera was unplugged.
                Err(err) => {
                    tracing::warn!("camera read failed: {err}");
                    return Err(CAMERA_DISCONNECTED.to_string());
                }
            }
            if packet.stream() != self.stream {
                continue;
            }
            if let Err(err) = self.decoder.send_packet(&packet) {
                // One corrupt MJPEG frame is common on a busy USB bus; skip it.
                tracing::debug!("camera packet skipped: {err}");
            }
        }
    }

    fn convert(&mut self) -> Result<BgraFrame, String> {
        let captured_at = Instant::now();
        self.last_frame = captured_at;
        let (width, height) = (self.decoded.width(), self.decoded.height());
        if width < 2 || height < 2 {
            return Err("camera delivered an empty frame".to_string());
        }
        let key = (self.decoded.format(), width, height);
        if self.converter.as_ref().map(|c| c.key) != Some(key) {
            let (out_w, out_h) = output_size(width, height, self.max_height);
            let flags = if out_h < height {
                scaling::flag::Flags::AREA
            } else {
                scaling::flag::Flags::BILINEAR
            };
            let scaler =
                scaling::Context::get(key.0, width, height, Pixel::BGRA, out_w, out_h, flags)
                    .map_err(|err| format!("camera converter: {err}"))?;
            self.converter = Some(Converter {
                key,
                output: (out_w, out_h),
                scaler,
                target: frame::Video::new(Pixel::BGRA, out_w, out_h),
            });
        }
        let converter = self.converter.as_mut().ok_or("camera converter missing")?;
        converter
            .scaler
            .run(&self.decoded, &mut converter.target)
            .map_err(|err| format!("camera convert: {err}"))?;
        let (out_w, out_h) = converter.output;
        Ok(BgraFrame {
            bgra: tight_rows(&converter.target, out_w, out_h),
            width: out_w,
            height: out_h,
            captured_at,
        })
    }
}

/// The recording size for a camera frame: the screen path's rule, which
/// keeps even dimensions and never upscales.
pub(crate) fn output_size(width: u32, height: u32, max_height: Option<u32>) -> (u32, u32) {
    crate::capture::output_size::fit_capture_size(width, height, max_height)
}

/// An FFmpeg input format by name (`video4linux2`, `lavfi`). libavdevice's
/// formats are registered by `ffmpeg::init`.
fn find_input_format(name: &str) -> Option<ffmpeg::Format> {
    let name = std::ffi::CString::new(name).ok()?;
    // SAFETY: Category 8 — FFI contract. `name` is NUL-terminated and
    // outlives the call; the returned format is a static FFmpeg table entry.
    let format = unsafe { ffmpeg::ffi::av_find_input_format(name.as_ptr()) };
    if format.is_null() {
        return None;
    }
    // SAFETY: Category 8 — FFI contract. Non-null static entry, never freed.
    Some(ffmpeg::Format::Input(unsafe {
        ffmpeg::format::Input::wrap(format as *mut _)
    }))
}

fn tight_rows(frame: &frame::Video, width: u32, height: u32) -> Vec<u8> {
    let row = width as usize * 4;
    let stride = frame.stride(0);
    let data = frame.data(0);
    let mut out = Vec::with_capacity(row * height as usize);
    for y in 0..height as usize {
        out.extend_from_slice(&data[y * stride..y * stride + row]);
    }
    out
}

fn open_error(url: &str, err: ffmpeg::Error) -> String {
    tracing::warn!("camera open failed: {err}");
    match err {
        ffmpeg::Error::Other { errno } if errno == libc::EACCES || errno == libc::EPERM => {
            crate::i18n::localize_message(CAMERA_PERMISSION)
        }
        ffmpeg::Error::Other { errno } if errno == libc::EBUSY => {
            crate::i18n::localize_message(CAMERA_BUSY)
        }
        ffmpeg::Error::Other { errno } if errno == libc::ENOENT || errno == libc::ENODEV => {
            CAMERA_UNAVAILABLE.to_string()
        }
        _ if url.starts_with("/dev/") => format!("Camera failed to start: {err}"),
        _ => format!("camera input failed to open: {err}"),
    }
}

// ===========================================================================
// Recording session
// ===========================================================================

/// Stops a running camera capture: joins the camera thread so the device is
/// released before a following recording opens it. Dropping it stops too.
pub struct CameraCapturer {
    stop: Option<Box<dyn FnOnce() + Send>>,
}

impl CameraCapturer {
    fn new(stop: Box<dyn FnOnce() + Send>) -> Self {
        Self { stop: Some(stop) }
    }

    /// The stop action on its own, for wrapping in the pump's own capturer
    /// type (`ScreenCapturer::from_stop` on Windows).
    pub fn into_stop(mut self) -> Box<dyn FnOnce() + Send> {
        self.stop.take().unwrap_or_else(|| Box::new(|| {}))
    }

    pub fn stop(mut self) {
        if let Some(stop) = self.stop.take() {
            stop();
        }
    }
}

impl Drop for CameraCapturer {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            stop();
        }
    }
}

/// What a started camera hands the pump, shaped like the screen handles.
pub struct CameraHandles<V> {
    /// Frames in capture order. Closes when the camera stops or is unplugged.
    pub video_rx: mpsc::Receiver<V>,
    pub width: u32,
    pub height: u32,
    /// The first frame's capture time: the PTS anchor.
    pub started_at: Instant,
}

type Ready = Result<(u32, u32, Instant), String>;

/// Start recording from the camera whose id is `device_id` (the first
/// camera when empty). Frames are converted to the pump's own frame type
/// `V` (its `VideoFrame`) on the camera thread.
pub async fn start<R: Runtime, V: From<BgraFrame> + Send + 'static>(
    app: &AppHandle<R>,
    device_id: &str,
    max_height: Option<u32>,
) -> Result<(CameraCapturer, CameraHandles<V>)> {
    crate::encoder::Mp4Encoder::init_global();
    // Takes the camera from the bubble's preview session (stopped on the
    // camera thread below) and keeps new previews off it for the take.
    let reservation =
        crate::native_webcam::reserve_camera_recording().map_err(|err| anyhow!(err))?;
    // The bubble keeps its last picture while the preview hands over.
    let _ = app.emit_to("webcam", EVENT_NATIVE_WEBCAM_START, ());
    let session = SESSION.fetch_add(1, Ordering::AcqRel) + 1;

    let (preview_tx, preview_rx) = std_mpsc::sync_channel::<BgraFrame>(1);
    let preview_app = app.clone();
    let preview = std::thread::Builder::new()
        .name("clipy-camera-preview".to_string())
        .spawn(move || run_preview(&preview_app, preview_rx))
        .map_err(|e| anyhow!("camera preview thread: {e}"))?;

    let exit_app = app.clone();
    let device_id = device_id.to_string();
    let target_height = max_height.unwrap_or(DEFAULT_MAX_HEIGHT);
    let prepare = move || {
        let mut reservation = reservation;
        // Joining the preview session releases the device before we open it.
        reservation.stop_previous_preview();
        let gate = crate::native_webcam::lock_camera_device();
        let node = resolve_device(&V4l2Tree::system(), &IoctlProbe, &device_id)?;
        Ok((camera_input(&node.node, target_height), (reservation, gate)))
    };
    let on_exit = move || {
        // Closing the channel ends the preview thread.
        let _ = preview.join();
        if SESSION.load(Ordering::Acquire) == session {
            ACTIVE.store(false, Ordering::Release);
            hide_preview(&exit_app);
        }
    };
    let started = tokio::task::spawn_blocking(move || {
        start_capture::<V, _, _>(prepare, max_height, Some(preview_tx), on_exit)
    })
    .await
    .map_err(|e| anyhow!("camera start: {e}"))?
    .map_err(|message| anyhow!(message))?;

    ACTIVE.store(true, Ordering::Release);
    show_preview(app);
    Ok(started)
}

/// The capture session behind [`start`], without the app: opens the input
/// `prepare` returns on a camera thread, delivers frames until stopped, and
/// returns once the first frame arrived (or the start failed).
///
/// `prepare` runs on the camera thread and may return a value that must
/// live as long as the capture (device locks); `on_exit` runs on that thread
/// after the camera is closed.
pub(crate) fn start_capture<V, P, H>(
    prepare: P,
    max_height: Option<u32>,
    preview_tx: Option<std_mpsc::SyncSender<BgraFrame>>,
    on_exit: impl FnOnce() + Send + 'static,
) -> Result<(CameraCapturer, CameraHandles<V>), String>
where
    V: From<BgraFrame> + Send + 'static,
    P: FnOnce() -> Result<(CameraInput, H), String> + Send + 'static,
    H: 'static,
{
    let (video_tx, video_rx) = mpsc::channel::<V>(8);
    let (ready_tx, ready_rx) = std_mpsc::sync_channel::<Ready>(1);
    let stop = Arc::new(AtomicBool::new(false));
    let worker_stop = Arc::clone(&stop);
    let worker = std::thread::Builder::new()
        .name("clipy-camera".to_string())
        .spawn(move || {
            let outcome = prepare().and_then(|(input, held)| {
                let result = run_capture(
                    &input,
                    max_height,
                    &video_tx,
                    preview_tx,
                    &worker_stop,
                    &ready_tx,
                );
                drop(held);
                result
            });
            if let Err(err) = outcome {
                // Before the first frame this is the start error; after it
                // nobody listens and the closed channel ends the track.
                let _ = ready_tx.try_send(Err(err));
            }
            on_exit();
        })
        .map_err(|e| format!("camera thread: {e}"))?;

    let ready = match ready_rx.recv_timeout(START_TIMEOUT) {
        Ok(ready) => ready,
        Err(std_mpsc::RecvTimeoutError::Disconnected) => {
            Err("Camera stopped before delivering a frame.".to_string())
        }
        Err(std_mpsc::RecvTimeoutError::Timeout) => Err(
            "Camera did not deliver a frame. Reconnect it or choose another camera.".to_string(),
        ),
    };
    let (width, height, started_at) = match ready {
        Ok(ready) => ready,
        Err(message) => {
            stop.store(true, Ordering::Release);
            join_bounded(worker, STOP_TIMEOUT);
            return Err(message);
        }
    };
    let capturer = CameraCapturer::new(Box::new(move || {
        stop.store(true, Ordering::Release);
        if worker.join().is_err() {
            tracing::warn!("camera thread panicked while stopping");
        }
    }));
    Ok((
        capturer,
        CameraHandles {
            video_rx,
            width,
            height,
            started_at,
        },
    ))
}

/// Waits for a camera thread that was asked to stop, but not forever: it
/// only sees the flag between reads.
fn join_bounded(worker: std::thread::JoinHandle<()>, limit: Duration) {
    let deadline = Instant::now() + limit;
    while !worker.is_finished() {
        if Instant::now() >= deadline {
            tracing::warn!("camera thread did not stop after a failed start; leaving it to finish");
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let _ = worker.join();
}

/// Runs an open-to-close camera session on this thread. An error means it
/// never started; once the first frame is out it runs until stopped, the
/// pump goes away, or the camera is unplugged, and returns `Ok`.
fn run_capture<V: From<BgraFrame>>(
    input: &CameraInput,
    max_height: Option<u32>,
    video_tx: &mpsc::Sender<V>,
    preview_tx: Option<std_mpsc::SyncSender<BgraFrame>>,
    stop: &AtomicBool,
    ready: &std_mpsc::SyncSender<Ready>,
) -> Result<(), String> {
    let mut reader = CameraReader::open(input, max_height)?;
    let stop = || stop.load(Ordering::Acquire);
    let first = match reader.next_frame(&stop, START_TIMEOUT)? {
        Read::Frame(frame) => frame,
        Read::Stopped => return Ok(()),
    };
    let _ = ready.try_send(Ok((first.width, first.height, first.captured_at)));

    let deliver = |frame: BgraFrame| -> bool {
        if let Some(preview) = &preview_tx {
            // Dropped while the preview thread is still busy with the last one.
            let _ = preview.try_send(frame.clone());
        }
        match video_tx.try_send(V::from(frame)) {
            Ok(()) => true,
            Err(mpsc::error::TrySendError::Full(_)) => {
                tracing::debug!("camera frame dropped: encoder is behind");
                true
            }
            Err(mpsc::error::TrySendError::Closed(_)) => false,
        }
    };

    let mut last = first.captured_at;
    if !deliver(first) {
        return Ok(());
    }
    loop {
        match reader.next_frame(&stop, STALL_TIMEOUT) {
            Ok(Read::Frame(frame)) => {
                if frame.captured_at.duration_since(last) < MIN_FRAME_GAP {
                    continue;
                }
                last = frame.captured_at;
                if !deliver(frame) {
                    break;
                }
            }
            Ok(Read::Stopped) => break,
            Err(err) => {
                tracing::warn!("camera ended during recording: {err}");
                break;
            }
        }
    }
    Ok(())
}

// ===========================================================================
// Bubble preview
// ===========================================================================

/// Encodes the latest frame for the bubble until the channel closes.
fn run_preview<R: Runtime>(app: &AppHandle<R>, frames: std_mpsc::Receiver<BgraFrame>) {
    let mut encoder = PreviewEncoder::default();
    let mut reported = false;
    while let Ok(frame) = frames.recv() {
        match encoder.encode(&frame) {
            Ok(preview) => {
                let _ = app.emit_to("webcam", EVENT_NATIVE_WEBCAM_FRAME, preview);
            }
            Err(err) if !reported => {
                reported = true;
                tracing::warn!("camera preview frame failed: {err}");
            }
            Err(_) => {}
        }
    }
}

/// Turns BGRA frames into the bubble's JPEG preview events.
#[derive(Default)]
pub(crate) struct PreviewEncoder {
    state: Option<PreviewState>,
}

struct PreviewState {
    input: (u32, u32),
    scaler: scaling::Context,
    encoder: ffmpeg::encoder::Video,
    source: frame::Video,
    scaled: frame::Video,
    next_pts: i64,
}

// SAFETY: Category 9 — thread confinement. Built and used on one preview
// thread at a time; moved between threads only while idle.
unsafe impl Send for PreviewEncoder {}

/// The preview size inside the budget, even-sized for 4:2:0 JPEG.
pub(crate) fn preview_size(width: u32, height: u32) -> (u32, u32) {
    let scale = (PREVIEW_MAX_WIDTH as f64 / width as f64)
        .min(PREVIEW_MAX_HEIGHT as f64 / height as f64)
        .min(1.0);
    let even = |value: f64| ((value.round() as u32) & !1).max(2);
    (even(width as f64 * scale), even(height as f64 * scale))
}

impl PreviewEncoder {
    pub(crate) fn encode(&mut self, frame: &BgraFrame) -> Result<NativeWebcamFrameDto, String> {
        let input = (frame.width, frame.height);
        if self.state.as_ref().map(|state| state.input) != Some(input) {
            self.state = Some(PreviewState::new(input)?);
        }
        let state = self
            .state
            .as_mut()
            .ok_or("camera preview encoder missing")?;
        let row_bytes = frame.width as usize * 4;
        if frame.bgra.len() < row_bytes * frame.height as usize {
            return Err("camera preview frame is truncated".to_string());
        }
        let stride = state.source.stride(0);
        let data = state.source.data_mut(0);
        for (y, row) in frame
            .bgra
            .chunks_exact(row_bytes)
            .take(frame.height as usize)
            .enumerate()
        {
            data[y * stride..y * stride + row_bytes].copy_from_slice(row);
        }
        state
            .scaler
            .run(&state.source, &mut state.scaled)
            .map_err(|e| format!("camera preview scale: {e}"))?;
        state.scaled.set_color_range(ffmpeg::color::Range::JPEG);
        state.scaled.set_pts(Some(state.next_pts));
        state.next_pts += 1;
        state
            .encoder
            .send_frame(&state.scaled)
            .map_err(|e| format!("camera JPEG frame: {e}"))?;
        let mut packet = ffmpeg::Packet::empty();
        state
            .encoder
            .receive_packet(&mut packet)
            .map_err(|e| format!("camera JPEG packet: {e}"))?;
        let jpeg = packet.data().ok_or("camera JPEG packet is empty")?;
        Ok(NativeWebcamFrameDto::from_jpeg(
            jpeg,
            state.scaled.width(),
            state.scaled.height(),
        ))
    }
}

impl PreviewState {
    fn new((width, height): (u32, u32)) -> Result<Self, String> {
        let (out_w, out_h) = preview_size(width, height);
        let codec = ffmpeg::encoder::find(ffmpeg::codec::Id::MJPEG)
            .ok_or("camera JPEG encoder is unavailable")?;
        let mut encoder = ffmpeg::codec::context::Context::new_with_codec(codec)
            .encoder()
            .video()
            .map_err(|e| format!("camera JPEG context: {e}"))?;
        encoder.set_width(out_w);
        encoder.set_height(out_h);
        encoder.set_format(Pixel::YUVJ420P);
        encoder.set_color_range(ffmpeg::color::Range::JPEG);
        encoder.set_time_base((1, 30));
        encoder.set_qmin(PREVIEW_JPEG_QUALITY);
        encoder.set_qmax(PREVIEW_JPEG_QUALITY);
        let encoder = encoder
            .open_as(codec)
            .map_err(|e| format!("camera JPEG encoder: {e}"))?;
        // A reduction, so AREA averages instead of aliasing.
        let scaler = scaling::Context::get(
            Pixel::BGRA,
            width,
            height,
            Pixel::YUVJ420P,
            out_w,
            out_h,
            scaling::flag::Flags::AREA,
        )
        .map_err(|e| format!("camera preview scaler: {e}"))?;
        Ok(Self {
            input: (width, height),
            scaler,
            encoder,
            source: frame::Video::new(Pixel::BGRA, width, height),
            scaled: frame::Video::new(Pixel::YUVJ420P, out_w, out_h),
            next_pts: 0,
        })
    }
}

fn show_preview<R: Runtime>(app: &AppHandle<R>) {
    let show_app = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Some(window) = show_app.get_webview_window("webcam") {
            let _ = window.show();
        }
        let _ = show_app.emit_to("webcam", EVENT_NATIVE_WEBCAM_START, ());
    });
}

fn hide_preview<R: Runtime>(app: &AppHandle<R>) {
    let hide_app = app.clone();
    let _ = app.run_on_main_thread(move || {
        let _ = hide_app.emit_to("webcam", EVENT_NATIVE_WEBCAM_STOP, ());
        for label in ["webcam", "webcam-controls"] {
            if let Some(window) = hide_app.get_webview_window(label) {
                let _ = window.hide();
            }
        }
    });
}

// ===========================================================================
// V4L2 ioctls
// ===========================================================================

/// The few V4L2 ioctls discovery and mode selection need. Layouts and
/// request numbers are from `linux/videodev2.h`; they are part of the
/// kernel's stable userspace ABI.
pub(crate) mod v4l2 {
    use std::io;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    use std::path::Path;

    use super::{interval_in_range, sizes_in_range, Mode, PixelKind};

    pub const CAP_VIDEO_CAPTURE: u32 = 0x0000_0001;
    pub const CAP_VIDEO_CAPTURE_MPLANE: u32 = 0x0000_1000;
    pub const CAP_META_CAPTURE: u32 = 0x0080_0000;
    pub const CAP_DEVICE_CAPS: u32 = 0x8000_0000;

    const VIDIOC_QUERYCAP: u64 = 0x8068_5600;
    const VIDIOC_ENUM_FMT: u64 = 0xC040_5602;
    const VIDIOC_ENUM_FRAMESIZES: u64 = 0xC02C_564A;
    const VIDIOC_ENUM_FRAMEINTERVALS: u64 = 0xC034_564B;
    const BUF_TYPE_VIDEO_CAPTURE: u32 = 1;
    const FRMSIZE_TYPE_DISCRETE: u32 = 1;
    const FRMIVAL_TYPE_DISCRETE: u32 = 1;
    /// Nobody lists more; a broken driver that never says "done" stops here.
    const ENUM_LIMIT: u32 = 64;

    #[repr(C)]
    struct Capability {
        driver: [u8; 16],
        card: [u8; 32],
        bus_info: [u8; 32],
        version: u32,
        capabilities: u32,
        device_caps: u32,
        reserved: [u32; 3],
    }

    #[repr(C)]
    struct FmtDesc {
        index: u32,
        kind: u32,
        flags: u32,
        description: [u8; 32],
        pixelformat: u32,
        mbus_code: u32,
        reserved: [u32; 3],
    }

    #[repr(C)]
    struct FrmSizeEnum {
        index: u32,
        pixel_format: u32,
        kind: u32,
        /// `discrete {width, height}` or `stepwise {min_w, max_w, step_w,
        /// min_h, max_h, step_h}`.
        data: [u32; 6],
        reserved: [u32; 2],
    }

    #[repr(C)]
    struct FrmIvalEnum {
        index: u32,
        pixel_format: u32,
        width: u32,
        height: u32,
        kind: u32,
        /// `discrete {num, den}` or `stepwise {min, max, step}` fractions.
        data: [u32; 6],
        reserved: [u32; 2],
    }

    const _: () = assert!(std::mem::size_of::<Capability>() == 104);
    const _: () = assert!(std::mem::size_of::<FmtDesc>() == 64);
    const _: () = assert!(std::mem::size_of::<FrmSizeEnum>() == 44);
    const _: () = assert!(std::mem::size_of::<FrmIvalEnum>() == 52);

    /// A stepwise or continuous size range.
    #[derive(Clone, Copy, Debug)]
    pub struct SizeRange {
        pub min_width: u32,
        pub max_width: u32,
        pub step_width: u32,
        pub min_height: u32,
        pub max_height: u32,
        pub step_height: u32,
    }

    /// True for nodes that stream pictures: not metadata, output or radio.
    ///
    /// Single-planar capture only. libavdevice's `v4l2` input refuses a node
    /// without `V4L2_CAP_VIDEO_CAPTURE` and only ever asks for
    /// `V4L2_BUF_TYPE_VIDEO_CAPTURE` buffers, so a multi-planar-only node
    /// (an ISP or codec pipeline, not a webcam) would be listed and then fail
    /// to open.
    pub fn is_video_capture(caps: u32) -> bool {
        caps & CAP_VIDEO_CAPTURE != 0
    }

    fn open(node: &Path) -> io::Result<std::fs::File> {
        // Non-blocking: querying never waits on a camera another app streams.
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(node)
    }

    /// `ioctl` with EINTR retried. `Ok(false)` is EINVAL, which V4L2 uses to
    /// end an enumeration.
    fn ioctl<T>(fd: &std::fs::File, request: u64, arg: &mut T) -> io::Result<bool> {
        loop {
            // SAFETY: Category 8 — FFI contract. `arg` is the `#[repr(C)]`
            // struct this request reads and writes (sizes asserted above),
            // and `fd` stays open for the call.
            let result = unsafe { libc::ioctl(fd.as_raw_fd(), request as _, arg as *mut T) };
            if result >= 0 {
                return Ok(true);
            }
            let err = io::Error::last_os_error();
            match err.raw_os_error() {
                Some(libc::EINTR) => continue,
                Some(libc::EINVAL) => return Ok(false),
                _ => return Err(err),
            }
        }
    }

    /// The node's own capability bits (`device_caps` when the driver
    /// reports per-node caps, as every modern one does).
    pub fn query_caps(node: &Path) -> io::Result<u32> {
        let fd = open(node)?;
        // SAFETY: Category 2 — plain-old-data. All-zero is a valid
        // `v4l2_capability`.
        let mut cap: Capability = unsafe { std::mem::zeroed() };
        if !ioctl(&fd, VIDIOC_QUERYCAP, &mut cap)? {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "not a V4L2 device",
            ));
        }
        Ok(if cap.capabilities & CAP_DEVICE_CAPS != 0 {
            cap.device_caps
        } else {
            cap.capabilities
        })
    }

    /// Every mode the camera lists in a pixel format this reader handles.
    pub fn list_modes(node: &Path) -> io::Result<Vec<Mode>> {
        let fd = open(node)?;
        let mut modes = Vec::new();
        for format_index in 0..ENUM_LIMIT {
            // SAFETY: Category 2 — plain-old-data; all-zero is valid.
            let mut desc: FmtDesc = unsafe { std::mem::zeroed() };
            desc.index = format_index;
            desc.kind = BUF_TYPE_VIDEO_CAPTURE;
            if !ioctl(&fd, VIDIOC_ENUM_FMT, &mut desc)? {
                break;
            }
            let Some(kind) = PixelKind::from_fourcc(desc.pixelformat) else {
                continue;
            };
            for (width, height) in sizes(&fd, desc.pixelformat)? {
                let intervals = intervals(&fd, desc.pixelformat, width, height)?;
                if intervals.is_empty() {
                    modes.push(Mode {
                        kind,
                        width,
                        height,
                        interval: None,
                    });
                }
                for interval in intervals {
                    modes.push(Mode {
                        kind,
                        width,
                        height,
                        interval: Some(interval),
                    });
                }
            }
        }
        Ok(modes)
    }

    fn sizes(fd: &std::fs::File, pixel_format: u32) -> io::Result<Vec<(u32, u32)>> {
        let mut sizes = Vec::new();
        for index in 0..ENUM_LIMIT {
            // SAFETY: Category 2 — plain-old-data; all-zero is valid.
            let mut size: FrmSizeEnum = unsafe { std::mem::zeroed() };
            size.index = index;
            size.pixel_format = pixel_format;
            if !ioctl(fd, VIDIOC_ENUM_FRAMESIZES, &mut size)? {
                break;
            }
            if size.kind == FRMSIZE_TYPE_DISCRETE {
                sizes.push((size.data[0], size.data[1]));
                continue;
            }
            let [min_width, max_width, step_width, min_height, max_height, step_height] = size.data;
            sizes.extend(sizes_in_range(SizeRange {
                min_width,
                max_width,
                step_width,
                min_height,
                max_height,
                step_height,
            }));
            break;
        }
        Ok(sizes)
    }

    fn intervals(
        fd: &std::fs::File,
        pixel_format: u32,
        width: u32,
        height: u32,
    ) -> io::Result<Vec<(u32, u32)>> {
        let mut intervals = Vec::new();
        for index in 0..ENUM_LIMIT {
            // SAFETY: Category 2 — plain-old-data; all-zero is valid.
            let mut ival: FrmIvalEnum = unsafe { std::mem::zeroed() };
            ival.index = index;
            ival.pixel_format = pixel_format;
            ival.width = width;
            ival.height = height;
            if !ioctl(fd, VIDIOC_ENUM_FRAMEINTERVALS, &mut ival)? {
                break;
            }
            if ival.kind == FRMIVAL_TYPE_DISCRETE {
                intervals.push((ival.data[0], ival.data[1]));
                continue;
            }
            intervals.extend(interval_in_range(
                (ival.data[0], ival.data[1]),
                (ival.data[2], ival.data[3]),
            ));
            break;
        }
        Ok(intervals)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    /// A fake sysfs + /dev tree. `nodes` are (videoN, name, caps, index).
    struct Fixture {
        _dir: tempfile::TempDir,
        tree: V4l2Tree,
        caps: HashMap<String, io::Result<u32>>,
    }

    impl CapsProbe for Fixture {
        fn device_caps(&self, node: &Path) -> io::Result<u32> {
            let name = node
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default();
            match self.caps.get(name) {
                Some(Ok(caps)) => Ok(*caps),
                Some(Err(err)) => Err(io::Error::new(err.kind(), err.to_string())),
                None => Err(io::Error::from(io::ErrorKind::NotFound)),
            }
        }
    }

    const CAPTURE: u32 = v4l2::CAP_VIDEO_CAPTURE;
    const META: u32 = v4l2::CAP_META_CAPTURE;

    fn fixture(nodes: &[(&str, &str, io::Result<u32>, u32)]) -> Fixture {
        let dir = tempfile::tempdir().expect("tempdir");
        let sys = dir.path().join("sys/class/video4linux");
        let dev = dir.path().join("dev");
        std::fs::create_dir_all(&sys).unwrap();
        std::fs::create_dir_all(dev.join("v4l/by-id")).unwrap();
        std::fs::create_dir_all(dev.join("v4l/by-path")).unwrap();
        let mut caps = HashMap::new();
        for (node, name, cap, index) in nodes {
            let node_dir = sys.join(node);
            std::fs::create_dir_all(&node_dir).unwrap();
            std::fs::write(node_dir.join("name"), format!("{name}\n")).unwrap();
            std::fs::write(node_dir.join("index"), format!("{index}\n")).unwrap();
            std::fs::write(dev.join(node), b"").unwrap();
            let cap = match cap {
                Ok(c) => Ok(*c),
                Err(e) => Err(io::Error::new(e.kind(), e.to_string())),
            };
            caps.insert(node.to_string(), cap);
        }
        Fixture {
            _dir: dir,
            tree: V4l2Tree {
                sys_class: sys,
                dev,
            },
            caps,
        }
    }

    fn link(fixture: &Fixture, kind: &str, name: &str, node: &str) {
        symlink(
            format!("../../{node}"),
            fixture.tree.dev.join("v4l").join(kind).join(name),
        )
        .unwrap();
    }

    #[test]
    fn lists_only_capture_nodes_with_stable_ids() {
        let fx = fixture(&[
            ("video0", "Integrated Camera: Integrated C", Ok(CAPTURE), 0),
            ("video1", "Integrated Camera: Integrated C", Ok(META), 1),
            ("video2", "HD Pro Webcam C920", Ok(CAPTURE), 0),
            ("video3", "HD Pro Webcam C920", Ok(META), 1),
        ]);
        link(
            &fx,
            "by-id",
            "usb-Chicony_Integrated_Camera-video-index0",
            "video0",
        );
        link(
            &fx,
            "by-id",
            "usb-Chicony_Integrated_Camera-video-index1",
            "video1",
        );
        link(
            &fx,
            "by-path",
            "pci-0000:00:14.0-usb-0:5:1.0-video-index0",
            "video0",
        );
        link(
            &fx,
            "by-path",
            "pci-0000:00:14.0-usb-0:1:1.0-video-index0",
            "video2",
        );

        let devices: Vec<(String, String)> = list_devices_in(&fx.tree, &fx)
            .into_iter()
            .map(|device| (device.id, device.name))
            .collect();
        let by_id = fx
            .tree
            .dev
            .join("v4l/by-id/usb-Chicony_Integrated_Camera-video-index0");
        let by_path = fx
            .tree
            .dev
            .join("v4l/by-path/pci-0000:00:14.0-usb-0:1:1.0-video-index0");
        assert_eq!(
            devices,
            vec![
                (
                    by_id.to_string_lossy().into_owned(),
                    "Integrated Camera: Integrated C".to_string(),
                ),
                // No by-id link: by-path is still stable across reboots.
                (
                    by_path.to_string_lossy().into_owned(),
                    "HD Pro Webcam C920".to_string()
                ),
            ]
        );
    }

    #[test]
    fn falls_back_to_the_node_and_orders_numerically() {
        let fx = fixture(&[
            ("video10", "Loopback B", Ok(CAPTURE), 0),
            (
                "video2",
                "Loopback A",
                Ok(CAPTURE | v4l2::CAP_DEVICE_CAPS),
                0,
            ),
            ("video4", "Output only", Ok(0x0000_0002), 0),
            // Multi-planar only (an ISP or codec node): FFmpeg cannot open it.
            (
                "video6",
                "Multiplanar only",
                Ok(v4l2::CAP_VIDEO_CAPTURE_MPLANE),
                0,
            ),
        ]);
        let devices = list_devices_in(&fx.tree, &fx);
        let ids: Vec<_> = devices.iter().map(|d| d.id.clone()).collect();
        assert_eq!(
            ids,
            vec![
                fx.tree.dev.join("video2").to_string_lossy().into_owned(),
                fx.tree.dev.join("video10").to_string_lossy().into_owned(),
            ]
        );
    }

    #[test]
    fn identical_cameras_get_distinct_names() {
        let fx = fixture(&[
            ("video0", "USB Camera", Ok(CAPTURE), 0),
            ("video2", "USB Camera", Ok(CAPTURE), 0),
            ("video4", "Other", Ok(CAPTURE), 0),
        ]);
        let names: Vec<_> = list_devices_in(&fx.tree, &fx)
            .into_iter()
            .map(|d| d.name)
            .collect();
        assert_eq!(names, vec!["USB Camera", "USB Camera (2)", "Other"]);
    }

    #[test]
    fn unreadable_nodes_list_only_the_primary_one() {
        let denied = || Err(io::Error::from(io::ErrorKind::PermissionDenied));
        let fx = fixture(&[
            ("video0", "Locked Camera", denied(), 0),
            ("video1", "Locked Camera", denied(), 1),
            ("video2", "Broken", Err(io::Error::other("I/O error")), 0),
        ]);
        let names: Vec<_> = list_devices_in(&fx.tree, &fx)
            .into_iter()
            .map(|d| d.name)
            .collect();
        assert_eq!(names, vec!["Locked Camera"]);
    }

    #[test]
    fn missing_tree_or_nodes_list_nothing() {
        let missing = V4l2Tree {
            sys_class: PathBuf::from("/nonexistent/sys/class/video4linux"),
            dev: PathBuf::from("/nonexistent/dev"),
        };
        assert!(list_devices_in(&missing, &IoctlProbe).is_empty());

        let fx = fixture(&[("video0", "Ghost", Ok(CAPTURE), 0)]);
        std::fs::remove_file(fx.tree.dev.join("video0")).unwrap();
        assert!(list_devices_in(&fx.tree, &fx).is_empty());
    }

    #[test]
    fn this_machine_lists_without_error() {
        // Containers and CI have no /dev/video*; the list is then empty,
        // never an error. On a desktop with a camera this lists it.
        let devices = list_devices();
        for device in &devices {
            assert!(device.id.starts_with("/dev/"), "{device:?}");
            assert!(!device.name.is_empty());
        }
    }

    #[test]
    fn resolves_ids_to_capture_nodes_only() {
        let fx = fixture(&[
            ("video0", "Cam", Ok(CAPTURE), 0),
            ("video1", "Cam", Ok(META), 1),
        ]);
        link(&fx, "by-id", "usb-Cam-video-index0", "video0");
        let node0 = fx.tree.dev.join("video0");
        let by_id = fx.tree.dev.join("v4l/by-id/usb-Cam-video-index0");

        let first = resolve_device(&fx.tree, &fx, "").unwrap();
        assert_eq!(first.node, node0);
        assert_eq!(first.id, by_id.to_string_lossy());
        // The stable id and the raw node both name the camera.
        let by_stable = resolve_device(&fx.tree, &fx, &by_id.to_string_lossy()).unwrap();
        assert_eq!(by_stable.node, node0);
        let by_node = resolve_device(&fx.tree, &fx, &node0.to_string_lossy()).unwrap();
        assert_eq!(by_node.node, node0);
        // The metadata node and anything outside discovery are refused.
        let meta = fx.tree.dev.join("video1");
        assert_eq!(
            resolve_device(&fx.tree, &fx, &meta.to_string_lossy()).unwrap_err(),
            CAMERA_UNAVAILABLE
        );
        assert_eq!(
            resolve_device(&fx.tree, &fx, "/etc/passwd").unwrap_err(),
            CAMERA_UNAVAILABLE
        );
        assert_eq!(
            resolve_device(&fx.tree, &fx, "/dev/v4l/by-id/unplugged").unwrap_err(),
            CAMERA_UNAVAILABLE
        );

        let empty = fixture(&[]);
        assert_eq!(
            resolve_device(&empty.tree, &empty, "").unwrap_err(),
            CAMERA_NOT_FOUND
        );
    }

    fn mode(kind: PixelKind, width: u32, height: u32, fps: u32) -> Mode {
        Mode {
            kind,
            width,
            height,
            interval: Some((1, fps)),
        }
    }

    #[test]
    fn modes_prefer_smooth_then_largest_within_the_cap() {
        use PixelKind::*;
        // A typical USB 2 webcam: raw YUYV is slow above 480p, MJPEG is not.
        let modes = [
            mode(Yuyv, 640, 480, 30),
            mode(Yuyv, 1280, 720, 10),
            mode(Yuyv, 1920, 1080, 5),
            mode(Mjpeg, 640, 480, 30),
            mode(Mjpeg, 1280, 720, 30),
            mode(Mjpeg, 1920, 1080, 30),
        ];
        assert_eq!(pick_mode(&modes, 1080), Some(mode(Mjpeg, 1920, 1080, 30)));
        assert_eq!(pick_mode(&modes, 720), Some(mode(Mjpeg, 1280, 720, 30)));
        // Same size and rate: the layout that needs no decoder wins.
        assert_eq!(pick_mode(&modes, 480), Some(mode(Yuyv, 640, 480, 30)));
        // Nothing fits: the smallest above the cap, scaled down later.
        assert_eq!(
            pick_mode(&modes[4..], 360),
            Some(mode(Mjpeg, 1280, 720, 30))
        );
        // Closest to 30 fps among equal sizes.
        let rates = [mode(Mjpeg, 1280, 720, 60), mode(Mjpeg, 1280, 720, 30)];
        assert_eq!(pick_mode(&rates, 720), Some(mode(Mjpeg, 1280, 720, 30)));
        assert_eq!(pick_mode(&[], 720), None);
    }

    #[test]
    fn v4l2_input_carries_the_mode() {
        let input = CameraInput::v4l2(
            Path::new("/dev/video0"),
            Some(mode(PixelKind::Mjpeg, 1280, 720, 30)),
        );
        assert_eq!(input.format, "video4linux2");
        assert_eq!(input.url, "/dev/video0");
        let options: HashMap<_, _> = input.options.into_iter().collect();
        assert_eq!(options["input_format"], "mjpeg");
        assert_eq!(options["video_size"], "1280x720");
        assert_eq!(options["framerate"], "30/1");
        assert_eq!(options["fflags"], "nonblock");

        let fallback = CameraInput::v4l2(Path::new("/dev/video0"), None);
        let options: HashMap<_, _> = fallback.options.into_iter().collect();
        assert_eq!(options["framerate"], "30");
        assert!(!options.contains_key("video_size"));
    }

    #[test]
    fn fourcc_and_ranges() {
        let fourcc = |s: &[u8; 4]| u32::from_le_bytes(*s);
        assert_eq!(
            PixelKind::from_fourcc(fourcc(b"YUYV")),
            Some(PixelKind::Yuyv)
        );
        assert_eq!(
            PixelKind::from_fourcc(fourcc(b"MJPG")),
            Some(PixelKind::Mjpeg)
        );
        assert_eq!(PixelKind::from_fourcc(fourcc(b"H264")), None);

        let range = v4l2::SizeRange {
            min_width: 160,
            max_width: 1920,
            step_width: 16,
            min_height: 120,
            max_height: 1080,
            step_height: 8,
        };
        assert_eq!(
            sizes_in_range(range),
            vec![
                (640, 480),
                (800, 600),
                (1280, 720),
                (1280, 960),
                (1920, 1080)
            ]
        );
        assert_eq!(interval_in_range((1, 60), (1, 1)), Some((1, 30)));
        assert_eq!(interval_in_range((1, 15), (1, 1)), Some((1, 15)));
        assert_eq!(interval_in_range((1, 0), (1, 1)), None);
    }

    #[test]
    fn preview_and_output_sizes() {
        assert_eq!(preview_size(1920, 1080), (960, 540));
        assert_eq!(preview_size(640, 480), (640, 480));
        assert_eq!(preview_size(1280, 960), (720, 540));
        assert_eq!(output_size(1920, 1080, Some(720)), (1280, 720));
        assert_eq!(output_size(1280, 720, Some(1080)), (1280, 720));
        assert_eq!(output_size(1280, 720, Some(480)), (852, 480));
    }

    // -- The capture path, driven by FFmpeg's lavfi test source -------------
    //
    // `realtime` paces the source like a camera; without it lavfi produces
    // frames as fast as it can.

    fn testsrc(extra: &str) -> CameraInput {
        CameraInput::lavfi(&format!("testsrc2=size=1280x720:rate=30{extra},realtime"))
    }

    fn start_test_capture(
        input: CameraInput,
        max_height: Option<u32>,
        preview: Option<std_mpsc::SyncSender<BgraFrame>>,
    ) -> Result<(CameraCapturer, CameraHandles<BgraFrame>), String> {
        start_capture::<BgraFrame, _, _>(move || Ok((input, ())), max_height, preview, || {})
    }

    /// Frames received within `window`, after the first.
    fn drain_for(rx: &mut mpsc::Receiver<BgraFrame>, window: Duration) -> Vec<BgraFrame> {
        let deadline = Instant::now() + window;
        let mut frames = Vec::new();
        while Instant::now() < deadline {
            match rx.try_recv() {
                Ok(frame) => frames.push(frame),
                Err(mpsc::error::TryRecvError::Empty) => {
                    std::thread::sleep(Duration::from_millis(2))
                }
                Err(mpsc::error::TryRecvError::Disconnected) => break,
            }
        }
        frames
    }

    #[test]
    fn lavfi_camera_delivers_frames_at_size_and_rate() {
        let (capturer, mut handles) = start_test_capture(testsrc(""), Some(1080), None).unwrap();
        assert_eq!((handles.width, handles.height), (1280, 720));
        let frames = drain_for(&mut handles.video_rx, Duration::from_secs(3));
        capturer.stop();

        // Loose bounds: a loaded CI machine runs late, never early.
        let fps = frames.len() as f64 / 3.0;
        eprintln!(
            "lavfi camera: {} frames in 3 s ({fps:.1} fps) at {}x{}",
            frames.len(),
            handles.width,
            handles.height
        );
        assert!(
            (20.0..=33.0).contains(&fps),
            "{} frames in 3 s",
            frames.len()
        );
        for frame in &frames {
            assert_eq!((frame.width, frame.height), (1280, 720));
            assert_eq!(frame.bgra.len(), 1280 * 720 * 4);
            assert!(frame.captured_at >= handles.started_at);
        }
        // testsrc2 is colourful and opaque: real pixels, not a blank buffer.
        let first = &frames[0].bgra;
        assert!(first.chunks_exact(4).all(|px| px[3] == 255));
        assert!(first
            .chunks_exact(4)
            .any(|px| px[0] != px[1] || px[1] != px[2]));
        // Monotonic capture times.
        assert!(frames
            .windows(2)
            .all(|w| w[1].captured_at > w[0].captured_at));
    }

    #[test]
    fn lavfi_camera_honours_the_height_cap() {
        let (capturer, mut handles) = start_test_capture(testsrc(""), Some(480), None).unwrap();
        assert_eq!((handles.width, handles.height), (852, 480));
        let frames = drain_for(&mut handles.video_rx, Duration::from_millis(500));
        drop(capturer);
        assert!(!frames.is_empty());
        assert!(frames
            .iter()
            .all(|f| (f.width, f.height) == (852, 480) && f.bgra.len() == 852 * 480 * 4));
    }

    #[test]
    fn camera_that_goes_away_closes_the_track() {
        // The stream ends after a second, as an unplugged camera does.
        let (capturer, mut handles) =
            start_test_capture(testsrc(":duration=1"), Some(720), None).unwrap();
        let started = Instant::now();
        let frames = drain_for(&mut handles.video_rx, Duration::from_secs(5));
        assert!(
            started.elapsed() < Duration::from_secs(4),
            "channel closed after the stream ended"
        );
        assert!(frames.len() >= 20, "{} frames before the end", frames.len());
        assert!(handles.video_rx.try_recv().is_err());
        // Stopping a camera that already ended is fine.
        capturer.stop();
    }

    #[test]
    fn failed_open_reports_a_start_error() {
        let missing = CameraInput {
            url: "/nonexistent/video0".into(),
            format: "video4linux2".into(),
            options: Vec::new(),
        };
        let err = start_test_capture(missing, Some(720), None).err().unwrap();
        assert_eq!(err, CAMERA_UNAVAILABLE);

        let prepare_failed = start_capture::<BgraFrame, _, ()>(
            || Err(CAMERA_NOT_FOUND.to_string()),
            None,
            None,
            || {},
        );
        assert_eq!(prepare_failed.err().unwrap(), CAMERA_NOT_FOUND);
    }

    #[test]
    fn preview_frames_become_bubble_jpegs() {
        let (preview_tx, preview_rx) = std_mpsc::sync_channel(1);
        let (capturer, _handles) =
            start_test_capture(testsrc(""), Some(1080), Some(preview_tx)).unwrap();
        let frame = preview_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        drop(capturer);
        let preview = PreviewEncoder::default().encode(&frame).unwrap();
        let json = serde_json::to_value(&preview).unwrap();
        assert_eq!(json["width"], 960);
        assert_eq!(json["height"], 540);
        let url = json["dataUrl"].as_str().unwrap();
        assert!(
            url.starts_with("data:image/jpeg;base64,/9j/"),
            "{}",
            &url[..40]
        );
    }

    #[test]
    fn lavfi_camera_records_an_mp4_camera_track() {
        use crate::encoder::{Config, Mp4Encoder};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("camera.mp4");
        let (capturer, mut handles) = start_test_capture(testsrc(""), Some(720), None).unwrap();
        let mut encoder = Mp4Encoder::open(
            &path,
            Config {
                width: handles.width,
                height: handles.height,
                fps: 30,
                video_bitrate_bps: 2_500_000,
            },
        )
        .unwrap();
        let frames = drain_for(&mut handles.video_rx, Duration::from_secs(3));
        capturer.stop();
        for frame in &frames {
            let mut ff = frame::Video::new(Pixel::BGRA, frame.width, frame.height);
            let row = frame.width as usize * 4;
            let stride = ff.stride(0);
            let data = ff.data_mut(0);
            for (y, src) in frame.bgra.chunks_exact(row).enumerate() {
                data[y * stride..y * stride + row].copy_from_slice(src);
            }
            let since = frame.captured_at.duration_since(handles.started_at);
            ff.set_pts(Some(Mp4Encoder::video_pts(since)));
            encoder.queue_video(ff).unwrap();
        }
        encoder.finish().unwrap();

        let Ok(probe) = std::process::Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-select_streams",
                "v:0",
                "-count_frames",
                "-show_entries",
                "stream=codec_name,width,height,nb_read_frames:format=duration",
                "-of",
                "default=noprint_wrappers=1",
            ])
            .arg(&path)
            .output()
        else {
            eprintln!("ffprobe not installed; MP4 written but not probed");
            return;
        };
        let text = String::from_utf8_lossy(&probe.stdout).to_string();
        eprintln!("ffprobe: {text}");
        assert!(text.contains("codec_name=h264"), "{text}");
        assert!(
            text.contains("width=1280") && text.contains("height=720"),
            "{text}"
        );
        let field = |name: &str| {
            text.lines()
                .find_map(|line| line.strip_prefix(&format!("{name}=")))
                .and_then(|value| value.trim().parse::<f64>().ok())
                .unwrap_or(0.0)
        };
        assert!(field("nb_read_frames") >= 60.0, "{text}");
        assert!((2.0..=3.6).contains(&field("duration")), "{text}");
    }
}
