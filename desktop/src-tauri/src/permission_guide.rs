//! The helper that sits on top of the system's settings while setup waits for
//! a grant: "Drag Clipy into the list above" on the Mac, "Turn on these
//! switches" on Windows. It flies out of the row that asked for it, docks to
//! the bottom of the settings window, follows that window around, and goes
//! away once the grant lands, the settings close, or its back button is
//! pressed.
//!
//! One small Tauri window (`#permission-guide`, `src/routes/PermissionGuide.tsx`)
//! that never takes focus: the settings stay the front app, so their list keeps
//! accepting the drop. Linux has nothing to grant and never opens it.

use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

use crate::commands::PermissionStatusDto;

const LABEL: &str = "permission-guide";
const SETUP_LABEL: &str = "onboarding";
/// To the helper's page: what to ask for.
const EVENT_SHOW: &str = "permission-guide-show";
/// To the setup window: which permission is being granted, or null.
const EVENT_STATE: &str = "permission-guide-state";
/// To the helper's page: the drag out of it ended, with whether it was accepted.
#[cfg(target_os = "macos")]
const EVENT_DROPPED: &str = "permission-guide-dropped";

/// Follows the settings window this often; checks the grant less often.
const FOLLOW: Duration = Duration::from_millis(50);
/// Between looks for settings that are open but out of sight.
const OUT_OF_SIGHT: Duration = Duration::from_millis(350);
const CHECK_GRANT: Duration = Duration::from_millis(400);
/// The settings can take a few seconds to open cold.
const FIND_TIMEOUT: Duration = Duration::from_secs(12);
/// Missing this long after it was seen means closed, not switching panes.
const CLOSED_AFTER: Duration = Duration::from_millis(1500);
/// After an accepted drop macOS asks for a password over the same spot, so the
/// helper steps aside for this long.
const AFTER_DROP: Duration = Duration::from_secs(20);
const FLIGHT: Duration = Duration::from_millis(460);

/// Points on the Mac, unscaled pixels on Windows.
const HEIGHT: f64 = 104.0;
const GAP: f64 = 10.0;
const MAX_WIDTH: f64 = 620.0;
/// The settings' own sidebar, which the helper leaves uncovered.
const SIDEBAR: f64 = if cfg!(target_os = "windows") { 320.0 } else { 190.0 };
/// Narrower than this and the settings have no sidebar beside the list.
const SIDEBAR_FROM: f64 = if cfg!(target_os = "windows") { 1000.0 } else { 560.0 };

/// The run in progress. A new one, or a close, makes the older loop stop.
static RUN: AtomicU64 = AtomicU64::new(0);
static CURRENT: parking_lot::Mutex<Option<GuideDto>> = parking_lot::Mutex::new(None);
static DROPPED_AT: parking_lot::Mutex<Option<Instant>> = parking_lot::Mutex::new(None);
static DRAGGING: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GuidePermission {
    Screen,
    Accessibility,
    Camera,
    Microphone,
}

impl GuidePermission {
    fn pane(self) -> &'static str {
        match self {
            Self::Screen => "screen",
            Self::Accessibility => "accessibility",
            Self::Camera => "camera",
            Self::Microphone => "microphone",
        }
    }

    /// Only these two lists take an app dropped on them; the camera and
    /// microphone lists hold the apps that asked, with a switch each.
    fn takes_a_drop(self) -> bool {
        cfg!(target_os = "macos") && matches!(self, Self::Screen | Self::Accessibility)
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GuideDto {
    permission: GuidePermission,
    /// Show the app tile to drag, rather than pointing at a switch.
    draggable: bool,
    /// The app as the settings list names it ("Clipy", "Clipy Beta").
    app: String,
}

/// A rectangle in the setup page's CSS pixels: the row that was pressed.
#[derive(Clone, Copy, Debug, Deserialize)]
pub struct RowRect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

/// Top-left based, in points on the Mac and physical pixels on Windows.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Frame {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

#[derive(Clone, Copy, Debug)]
#[cfg_attr(not(any(target_os = "macos", target_os = "windows")), allow(dead_code))]
enum Settings {
    /// Not running, or without a window.
    Closed,
    /// Open but out of sight: minimised, hidden or on another desktop.
    Hidden,
    OnScreen(SettingsWindow),
}

/// The settings window on screen now.
#[derive(Clone, Copy, Debug)]
struct SettingsWindow {
    frame: Frame,
    /// Pixels per unit of the constants above: 1 on the Mac.
    scale: f64,
    front: bool,
}

/// Where the helper sits: along the bottom of the settings' content, clear of
/// their sidebar, centred when the content is wider than the helper gets.
fn dock(settings: Frame, scale: f64) -> Frame {
    let gap = GAP * scale;
    let sidebar = if settings.width >= SIDEBAR_FROM * scale { SIDEBAR * scale } else { 0.0 };
    let room = settings.width - sidebar - 2.0 * gap;
    let width = room.min(MAX_WIDTH * scale);
    let height = HEIGHT * scale;
    Frame {
        x: settings.x + sidebar + gap + (room - width) / 2.0,
        y: settings.y + settings.height - gap - height,
        width,
        height,
    }
}

/// The helper at its docked size, centred on the row it flies out of.
fn over_row(row: Frame, docked: Frame) -> Frame {
    Frame {
        x: row.x + (row.width - docked.width) / 2.0,
        y: row.y + (row.height - docked.height) / 2.0,
        ..docked
    }
}

/// `progress` of the way from `from` to `to`, slowing down on arrival.
fn along(from: Frame, to: Frame, progress: f64) -> Frame {
    let eased = 1.0 - (1.0 - progress.clamp(0.0, 1.0)).powi(3);
    Frame {
        x: from.x + (to.x - from.x) * eased,
        y: from.y + (to.y - from.y) * eased,
        ..to
    }
}

/// Whether the helper belongs on screen: over the settings only while they (or
/// the helper itself, just clicked) are what the person is looking at.
fn visible(settings_front: bool, clipy_front: bool, setup_focused: bool, stepped_aside: bool) -> bool {
    !stepped_aside && (settings_front || (clipy_front && !setup_focused))
}

/// Opens the right settings page with the helper over it. False when this
/// build or system has no helper; the caller then asks the ordinary way.
/// `from` is the row it flies out of; without one (or with reduced motion) it
/// appears in place.
#[tauri::command]
pub async fn open_permission_guide(
    app: AppHandle,
    permission: GuidePermission,
    from: Option<RowRect>,
) -> Result<bool, String> {
    let Some(name) = app_name() else {
        return Ok(false);
    };
    crate::commands::open_privacy_settings(Some(permission.pane().into())).await?;
    let run = RUN.fetch_add(1, Ordering::SeqCst) + 1;
    let dto = GuideDto {
        permission,
        draggable: permission.takes_a_drop(),
        app: name,
    };
    *CURRENT.lock() = Some(dto.clone());
    *DROPPED_AT.lock() = None;
    DRAGGING.store(false, Ordering::SeqCst);
    let _ = app.emit_to(SETUP_LABEL, EVENT_STATE, Some(permission));
    let row = from.and_then(|row| row_on_screen(&app, row));
    tauri::async_runtime::spawn(async move { follow(app, run, dto, row).await });
    Ok(true)
}

/// What the helper asks for now, for its page's first render.
#[tauri::command]
pub fn get_permission_guide() -> Option<GuideDto> {
    CURRENT.lock().clone()
}

/// The helper's back button: put it away and return to setup.
#[tauri::command]
pub async fn close_permission_guide(app: AppHandle) {
    let run = RUN.load(Ordering::SeqCst);
    stop(&app, run, true);
}

/// The Mac's drag of Clipy's bundle out of the helper, asked for by the page
/// while the button is held down. Does nothing on the others.
#[tauri::command]
pub async fn drag_app_to_settings(app: AppHandle) -> Result<bool, String> {
    #[cfg(target_os = "macos")]
    {
        mac::drag(&app)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = app;
        Ok(false)
    }
}

/// Setup is closing: nothing is left to come back to.
pub(crate) fn setup_closed(app: &AppHandle) {
    RUN.fetch_add(1, Ordering::SeqCst);
    *CURRENT.lock() = None;
    if let Some(window) = app.get_webview_window(LABEL) {
        let _ = window.close();
    }
}

/// Ends `run` (if it is still the current one) and hides the helper.
fn stop(app: &AppHandle, run: u64, back_to_setup: bool) {
    if RUN.compare_exchange(run, run + 1, Ordering::SeqCst, Ordering::SeqCst).is_err() {
        return;
    }
    *CURRENT.lock() = None;
    if let Some(window) = app.get_webview_window(LABEL) {
        let _ = window.hide();
    }
    let _ = app.emit_to(SETUP_LABEL, EVENT_STATE, Option::<GuidePermission>::None);
    if back_to_setup {
        crate::onboarding::focus_if_open(app);
    }
}

async fn follow(app: AppHandle, run: u64, dto: GuideDto, row: Option<Frame>) {
    let started = Instant::now();
    // Asked for although it reads as granted (a stale Screen Recording grant):
    // only the settings closing ends it then.
    let already = granted(dto.permission);
    let mut checked = Instant::now();
    let mut seen_at: Option<Instant> = None;
    let mut placed: Option<Frame> = None;
    let mut shown = false;
    // "Show me again" can find the last run's window still up.
    if let Some(window) = app.get_webview_window(LABEL) {
        let _ = window.hide();
    }
    loop {
        tokio::time::sleep(FOLLOW).await;
        if RUN.load(Ordering::SeqCst) != run {
            return;
        }
        if !already && checked.elapsed() >= CHECK_GRANT {
            checked = Instant::now();
            if granted(dto.permission) {
                tracing::info!(permission = dto.permission.pane(), "permission guide: granted");
                // macOS answers a new Screen Recording grant with its own
                // "Quit & Reopen" alert over the settings; coming forward now
                // would cover it.
                let alert_follows = dto.permission == GuidePermission::Screen && cfg!(target_os = "macos");
                return stop(&app, run, !alert_follows);
            }
        }
        let settings = match settings_window() {
            Settings::OnScreen(settings) => settings,
            // Coming forward now would pull the person back from wherever
            // they went, so wait for the settings with them.
            Settings::Hidden if seen_at.is_some() => {
                seen_at = Some(Instant::now());
                show(&app, &mut shown, false);
                tokio::time::sleep(OUT_OF_SIGHT).await;
                continue;
            }
            Settings::Hidden | Settings::Closed => {
                let gone = match seen_at {
                    Some(at) => at.elapsed() >= CLOSED_AFTER,
                    None => started.elapsed() >= FIND_TIMEOUT,
                };
                if gone {
                    return stop(&app, run, seen_at.is_some());
                }
                if seen_at.is_some() {
                    show(&app, &mut shown, false);
                }
                continue;
            }
        };
        seen_at = Some(Instant::now());
        let docked = dock(settings.frame, settings.scale);
        if placed.is_none() {
            if let Err(err) = open(&app, &dto).await {
                tracing::warn!("permission guide could not open: {err}");
                return stop(&app, run, false);
            }
            if let Some(row) = row {
                fly(&app, run, over_row(row, docked), docked).await;
                shown = true;
            }
        }
        if placed != Some(docked) {
            place(&app, docked, true);
            placed = Some(docked);
        }
        let setup_focused = app
            .get_webview_window(SETUP_LABEL)
            .is_some_and(|window| window.is_focused().unwrap_or(false));
        let stepped_aside = DROPPED_AT.lock().is_some_and(|at| at.elapsed() < AFTER_DROP);
        // Hiding the window a drag started from would cancel the drag.
        let wanted = DRAGGING.load(Ordering::SeqCst)
            || visible(settings.front, clipy_front(), setup_focused, stepped_aside);
        show(&app, &mut shown, wanted);
    }
}

fn show(app: &AppHandle, shown: &mut bool, wanted: bool) {
    if *shown == wanted {
        return;
    }
    if let Some(window) = app.get_webview_window(LABEL) {
        let _ = if wanted { window.show() } else { window.hide() };
        *shown = wanted;
    }
}

async fn fly(app: &AppHandle, run: u64, from: Frame, to: Frame) {
    place(app, from, true);
    if let Some(window) = app.get_webview_window(LABEL) {
        let _ = window.show();
    }
    let started = Instant::now();
    while started.elapsed() < FLIGHT && RUN.load(Ordering::SeqCst) == run {
        let progress = started.elapsed().as_secs_f64() / FLIGHT.as_secs_f64();
        place(app, along(from, to, progress), false);
        tokio::time::sleep(Duration::from_millis(8)).await;
    }
}

/// The helper's window, made hidden the first time and told what to say.
async fn open(app: &AppHandle, dto: &GuideDto) -> Result<(), String> {
    if let Some(window) = app.get_webview_window(LABEL) {
        return window.emit_to(LABEL, EVENT_SHOW, dto).map_err(|e| e.to_string());
    }
    let builder = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("index.html#permission-guide".into()))
        .title("Clipy")
        .inner_size(MAX_WIDTH, HEIGHT)
        .decorations(false)
        .transparent(true)
        // Windows draws an undecorated window's shadow as a square frame.
        .shadow(!cfg!(target_os = "windows"))
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false);
    #[cfg(target_os = "macos")]
    let builder = builder.accept_first_mouse(true);
    builder
        .focused(false)
        .focusable(false)
        .visible(false)
        .build()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

fn place(app: &AppHandle, frame: Frame, resize: bool) {
    let Some(window) = app.get_webview_window(LABEL) else {
        return;
    };
    #[cfg(target_os = "macos")]
    let (position, size) = (
        tauri::Position::Logical(tauri::LogicalPosition::new(frame.x, frame.y)),
        tauri::Size::Logical(tauri::LogicalSize::new(frame.width, frame.height)),
    );
    #[cfg(not(target_os = "macos"))]
    let (position, size) = (
        tauri::Position::Physical(tauri::PhysicalPosition::new(
            frame.x.round() as i32,
            frame.y.round() as i32,
        )),
        tauri::Size::Physical(tauri::PhysicalSize::new(
            frame.width.round() as u32,
            frame.height.round() as u32,
        )),
    );
    let _ = window.set_position(position);
    if resize {
        let _ = window.set_size(size);
        let _ = window.set_position(position);
    }
}

/// The pressed row on the screen, in `Frame`'s units.
fn row_on_screen(app: &AppHandle, row: RowRect) -> Option<Frame> {
    let window = app.get_webview_window(SETUP_LABEL)?;
    let origin = window.inner_position().ok()?;
    let scale = window.scale_factor().ok()?;
    let (x, y) = (f64::from(origin.x), f64::from(origin.y));
    Some(if cfg!(target_os = "macos") {
        Frame { x: x / scale + row.x, y: y / scale + row.y, width: row.width, height: row.height }
    } else {
        Frame {
            x: x + row.x * scale,
            y: y + row.y * scale,
            width: row.width * scale,
            height: row.height * scale,
        }
    })
}

#[cfg(not(target_os = "linux"))]
fn granted(permission: GuidePermission) -> bool {
    let Ok(now) = crate::commands::check_desktop_permissions() else {
        return false;
    };
    let status = match permission {
        GuidePermission::Screen => now.screen_recording,
        GuidePermission::Accessibility => now.accessibility,
        GuidePermission::Camera => now.camera,
        GuidePermission::Microphone => now.microphone,
    };
    matches!(status, PermissionStatusDto::Granted | PermissionStatusDto::NotNeeded)
}

#[cfg(target_os = "linux")]
fn granted(_permission: GuidePermission) -> bool {
    let _ = PermissionStatusDto::Granted;
    true
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn clipy_front() -> bool {
    crate::clipboard_history::clipy_is_frontmost()
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn clipy_front() -> bool {
    false
}

#[cfg(target_os = "macos")]
use mac::{app_name, settings_window};
#[cfg(target_os = "windows")]
use win::{app_name, settings_window};

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn app_name() -> Option<String> {
    None
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn settings_window() -> Settings {
    Settings::Closed
}

#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use std::ffi::{c_char, c_int, c_void, CString};
    use std::os::unix::ffi::OsStrExt;
    use std::path::PathBuf;
    use std::sync::OnceLock;

    extern "C" {
        fn clipy_settings_window(out: *mut f64, front: *mut c_int) -> c_int;
        fn clipy_drag_app(window: *mut c_void, path: *const c_char, ended: extern "C" fn(c_int)) -> c_int;
    }

    /// For the drag's end, which AppKit reports with no context of ours.
    static APP: OnceLock<AppHandle> = OnceLock::new();

    /// The running .app, or `None` for a bare `tauri dev` executable, which
    /// the privacy lists would not take.
    fn bundle() -> Option<PathBuf> {
        let exe = std::env::current_exe().ok()?;
        exe.ancestors()
            .find(|path| path.extension().is_some_and(|ext| ext == "app"))
            .map(|path| path.to_path_buf())
    }

    pub(super) fn app_name() -> Option<String> {
        Some(bundle()?.file_stem()?.to_string_lossy().into_owned())
    }

    pub(super) fn settings_window() -> Settings {
        let mut out = [0f64; 4];
        let mut front: c_int = 0;
        // SAFETY: writes four doubles and one int, both live for the call.
        match unsafe { clipy_settings_window(out.as_mut_ptr(), &mut front) } {
            0 => Settings::Closed,
            1 => Settings::Hidden,
            _ => Settings::OnScreen(SettingsWindow {
                frame: Frame { x: out[0], y: out[1], width: out[2], height: out[3] },
                scale: 1.0,
                front: front != 0,
            }),
        }
    }

    extern "C" fn drag_ended(dropped: c_int) {
        let dropped = dropped != 0;
        DRAGGING.store(false, Ordering::SeqCst);
        if dropped {
            *DROPPED_AT.lock() = Some(Instant::now());
        }
        if let Some(app) = APP.get() {
            let _ = app.emit_to(LABEL, EVENT_DROPPED, dropped);
        }
    }

    pub(super) fn drag(app: &AppHandle) -> Result<bool, String> {
        let _ = APP.set(app.clone());
        let path = bundle().ok_or("Clipy is not running from an app bundle")?;
        let path = CString::new(path.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
        crate::commands::run_on_main_thread_result(app, "drag Clipy to settings", move |app| {
            let window = app.get_webview_window(LABEL).ok_or("the permission guide is closed")?;
            let ns_window = window.ns_window().map_err(|e| e.to_string())?;
            // SAFETY: the live Tauri window owns this NSWindow, we are on the
            // main thread, and `path` outlives the call.
            let started = unsafe { clipy_drag_app(ns_window, path.as_ptr(), drag_ended) } != 0;
            DRAGGING.store(started, Ordering::SeqCst);
            Ok(started)
        })
    }
}

#[cfg(target_os = "windows")]
mod win {
    use super::*;
    use windows::core::{w, PCWSTR, PWSTR};
    use windows::Win32::Foundation::{CloseHandle, BOOL, HWND, LPARAM, RECT};
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS};
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, FindWindowExW, GetClassNameW, GetForegroundWindow, GetWindowThreadProcessId,
        IsIconic, IsWindowVisible,
    };

    pub(super) fn app_name() -> Option<String> {
        Some(crate::edition::APP_NAME.to_string())
    }

    /// Settings is a Store app: its top-level window belongs to the shared
    /// ApplicationFrameHost.exe, and only the CoreWindow inside it says which
    /// app that is. The window's title is translated, so it is no help.
    fn is_settings(hwnd: HWND) -> bool {
        let mut class = [0u16; 64];
        // SAFETY: `hwnd` comes from the live enumeration; every buffer is
        // passed with its own length and the process handle is closed.
        unsafe {
            let len = GetClassNameW(hwnd, &mut class);
            if String::from_utf16_lossy(&class[..len.max(0) as usize]) != "ApplicationFrameWindow" {
                return false;
            }
            let Ok(core) = FindWindowExW(hwnd, HWND::default(), w!("Windows.UI.Core.CoreWindow"), PCWSTR::null())
            else {
                return false;
            };
            let mut pid = 0u32;
            GetWindowThreadProcessId(core, Some(&mut pid));
            let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
                return false;
            };
            let mut path = [0u16; 1024];
            let mut len = path.len() as u32;
            let named =
                QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut len);
            let _ = CloseHandle(process);
            named.is_ok()
                && String::from_utf16_lossy(&path[..len as usize])
                    .to_ascii_lowercase()
                    .ends_with("\\systemsettings.exe")
        }
    }

    #[derive(Default)]
    struct Found {
        on_screen: HWND,
        hidden: bool,
    }

    unsafe extern "system" fn visit(hwnd: HWND, found: LPARAM) -> BOOL {
        // SAFETY: `found` is the pointer `settings_window` passes for the
        // length of the enumeration.
        let found = unsafe { &mut *(found.0 as *mut Found) };
        if !is_settings(hwnd) {
            return true.into();
        }
        let mut cloaked = 0u32;
        // SAFETY: reads window state; DWM writes one u32 of the stated size.
        let on_screen = unsafe {
            let _ = DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                (&mut cloaked as *mut u32).cast(),
                std::mem::size_of::<u32>() as u32,
            );
            IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() && cloaked == 0
        };
        if on_screen {
            found.on_screen = hwnd;
            return false.into();
        }
        found.hidden = true;
        true.into()
    }

    pub(super) fn settings_window() -> Settings {
        let mut found = Found::default();
        // SAFETY: the callback only runs during this call, and writes `found`.
        // Stopping the enumeration early reports an error; the result is in
        // `found` either way.
        unsafe {
            let _ = EnumWindows(Some(visit), LPARAM(&mut found as *mut Found as isize));
        }
        let hwnd = found.on_screen;
        if hwnd.is_invalid() {
            return if found.hidden { Settings::Hidden } else { Settings::Closed };
        }
        let mut rect = RECT::default();
        // SAFETY: `hwnd` was just enumerated; DWM writes one RECT.
        let (bounds, dpi, front) = unsafe {
            (
                DwmGetWindowAttribute(
                    hwnd,
                    DWMWA_EXTENDED_FRAME_BOUNDS,
                    (&mut rect as *mut RECT).cast(),
                    std::mem::size_of::<RECT>() as u32,
                ),
                GetDpiForWindow(hwnd),
                GetForegroundWindow() == hwnd,
            )
        };
        if bounds.is_err() {
            return Settings::Hidden;
        }
        Settings::OnScreen(SettingsWindow {
            frame: Frame {
                x: f64::from(rect.left),
                y: f64::from(rect.top),
                width: f64::from(rect.right - rect.left),
                height: f64::from(rect.bottom - rect.top),
            },
            scale: if dpi == 0 { 1.0 } else { f64::from(dpi) / 96.0 },
            front,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(x: f64, y: f64, width: f64, height: f64) -> Frame {
        Frame { x, y, width, height }
    }

    #[test]
    fn docks_inside_the_settings_clear_of_their_sidebar() {
        let settings = frame(100.0, 50.0, SIDEBAR_FROM + 40.0, 600.0);
        let docked = dock(settings, 1.0);
        assert!(docked.x >= settings.x + SIDEBAR);
        assert!(docked.x + docked.width <= settings.x + settings.width);
        assert_eq!(docked.y + docked.height + GAP, settings.y + settings.height);
        assert_eq!(docked.height, HEIGHT);
    }

    #[test]
    fn a_narrow_settings_window_gets_the_full_width() {
        let docked = dock(frame(0.0, 0.0, 420.0, 600.0), 1.0);
        assert_eq!(docked.x, GAP);
        assert_eq!(docked.width, 420.0 - 2.0 * GAP);
    }

    #[test]
    fn a_wide_one_keeps_it_readable_and_centred() {
        let settings = frame(0.0, 0.0, 2400.0, 1200.0);
        let docked = dock(settings, 1.0);
        assert_eq!(docked.width, MAX_WIDTH);
        let left = docked.x - SIDEBAR;
        let right = settings.width - docked.x - docked.width;
        assert!((left - right).abs() < 0.01);
    }

    #[test]
    fn the_dock_scales_with_the_display() {
        let one = dock(frame(0.0, 0.0, 1100.0, 800.0), 1.0);
        let two = dock(frame(0.0, 0.0, 2200.0, 1600.0), 2.0);
        assert_eq!(two, frame(one.x * 2.0, one.y * 2.0, one.width * 2.0, one.height * 2.0));
    }

    #[test]
    fn the_flight_starts_on_the_row_and_lands_docked() {
        let docked = frame(300.0, 700.0, 500.0, HEIGHT);
        let from = over_row(frame(100.0, 200.0, 460.0, 60.0), docked);
        assert_eq!(from.x + from.width / 2.0, 330.0);
        assert_eq!(from.y + from.height / 2.0, 230.0);
        assert_eq!(along(from, docked, 0.0), from);
        assert_eq!(along(from, docked, 1.0), docked);
        assert_eq!(along(from, docked, 3.0), docked);
    }

    #[test]
    fn shows_only_over_the_settings_the_person_is_looking_at() {
        assert!(visible(true, false, false, false));
        // Its own click made Clipy the front app.
        assert!(visible(false, true, false, false));
        // Back in setup, in another app, or while macOS asks for a password.
        assert!(!visible(false, true, true, false));
        assert!(!visible(false, false, false, false));
        assert!(!visible(true, false, false, true));
    }
}
