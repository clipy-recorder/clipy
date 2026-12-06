//! X11 display and window discovery for Linux (Clipy Local on Linux, #727).
//!
//! The shared foundation the Linux capture, source picker, cursor tracker and
//! screenshot code build on. It talks to the X server directly with `x11rb`
//! (already in the dependency graph through Tauri), so it needs no `xrandr`,
//! `xprop` or `xwininfo` processes, and ports the fixed behaviour of
//! `packages/capture/src/sources.ts`, not its bugs:
//!
//! * #594: geometry comes from the server (`TranslateCoordinates` +
//!   `GetGeometry`), never parsed out of a window title.
//! * #474: titles are read as UTF-8 (`_NET_WM_NAME`), so non-ASCII titles are
//!   not shown as octal escapes.
//! * #412: an empty `_NET_WM_NAME` falls back to `WM_NAME`.
//!
//! Ids:
//! * A display id is the RandR monitor's name atom (stable while the X server
//!   runs, never 0). Without RandR 1.5 there is one display, id 1, covering
//!   the root window.
//! * A window id is the X11 window id (XID) of the client window.
//!
//! All coordinates are root-window pixels (X11 has no logical points).

#![allow(dead_code)]

use anyhow::{anyhow, Context, Result};
use x11rb::connection::Connection;
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::xproto::{Atom, AtomEnum, ConnectionExt as _, Window};
use x11rb::rust_connection::RustConnection;

use crate::types::{CaptureSourcesDto, DisplayInfoDto, WindowInfoDto};

/// Display id used when the server has no RandR 1.5 monitors.
pub const ROOT_DISPLAY_ID: u32 = 1;

#[derive(Clone, Debug, PartialEq)]
pub struct X11Display {
    pub id: u32,
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub primary: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct X11Window {
    /// The client window's XID.
    pub id: u32,
    pub title: String,
    /// `WM_CLASS` class (e.g. "Firefox"), else its instance, else "".
    pub app_name: String,
    pub pid: Option<u32>,
    /// Client area in root coordinates.
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub minimized: bool,
}

/// Whether an X server is reachable (`DISPLAY` set and connectable).
pub fn x11_available() -> bool {
    std::env::var_os("DISPLAY").is_some_and(|d| !d.is_empty()) && connect().is_ok()
}

/// The desktop session type: "x11", "wayland" or "" when unknown.
pub fn session_type() -> String {
    if let Ok(kind) = std::env::var("XDG_SESSION_TYPE") {
        if !kind.trim().is_empty() {
            return kind.trim().to_ascii_lowercase();
        }
    }
    if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|d| !d.is_empty()) {
        return "wayland".into();
    }
    if std::env::var_os("DISPLAY").is_some_and(|d| !d.is_empty()) {
        return "x11".into();
    }
    String::new()
}

pub fn connect() -> Result<(RustConnection, usize)> {
    match std::env::var("DISPLAY") {
        Ok(d) if !d.is_empty() => {}
        _ => return Err(anyhow!("no X display to record: DISPLAY is unset")),
    }
    x11rb::connect(None).context("connect to the X server")
}

struct Atoms {
    net_client_list: Atom,
    net_client_list_stacking: Atom,
    net_wm_name: Atom,
    net_wm_pid: Atom,
    net_wm_state: Atom,
    net_wm_state_hidden: Atom,
    net_wm_window_type: Atom,
    net_wm_window_type_dock: Atom,
    net_wm_window_type_desktop: Atom,
    utf8_string: Atom,
}

fn intern(conn: &RustConnection, name: &str) -> Result<Atom> {
    Ok(conn.intern_atom(false, name.as_bytes())?.reply()?.atom)
}

impl Atoms {
    fn new(conn: &RustConnection) -> Result<Self> {
        Ok(Self {
            net_client_list: intern(conn, "_NET_CLIENT_LIST")?,
            net_client_list_stacking: intern(conn, "_NET_CLIENT_LIST_STACKING")?,
            net_wm_name: intern(conn, "_NET_WM_NAME")?,
            net_wm_pid: intern(conn, "_NET_WM_PID")?,
            net_wm_state: intern(conn, "_NET_WM_STATE")?,
            net_wm_state_hidden: intern(conn, "_NET_WM_STATE_HIDDEN")?,
            net_wm_window_type: intern(conn, "_NET_WM_WINDOW_TYPE")?,
            net_wm_window_type_dock: intern(conn, "_NET_WM_WINDOW_TYPE_DOCK")?,
            net_wm_window_type_desktop: intern(conn, "_NET_WM_WINDOW_TYPE_DESKTOP")?,
            utf8_string: intern(conn, "UTF8_STRING")?,
        })
    }
}

fn property_u32s(conn: &RustConnection, window: Window, property: Atom, kind: Atom) -> Vec<u32> {
    conn.get_property(false, window, property, kind, 0, u32::MAX / 4)
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .and_then(|reply| reply.value32().map(|values| values.collect()))
        .unwrap_or_default()
}

fn property_bytes(conn: &RustConnection, window: Window, property: Atom, kind: Atom) -> Vec<u8> {
    conn.get_property(false, window, property, kind, 0, 1 << 16)
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .map(|reply| reply.value)
        .unwrap_or_default()
}

/// `WM_NAME` is STRING (Latin-1) or COMPOUND_TEXT. Latin-1 maps 1:1 onto the
/// first 256 code points; for compound text this is a readable best effort.
fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| b as char).collect()
}

/// The title a picker should show: `_NET_WM_NAME` (UTF-8) when it is not
/// empty, else `WM_NAME` (#412). Pure so the fallback is testable.
pub fn pick_title(net_wm_name: &[u8], wm_name: &[u8]) -> String {
    let utf8 = String::from_utf8_lossy(net_wm_name);
    let utf8 = utf8.trim_matches(char::from(0)).trim();
    if !utf8.is_empty() {
        return utf8.to_string();
    }
    // WM_NAME may itself be UTF-8 (many toolkits write it that way).
    match std::str::from_utf8(wm_name) {
        Ok(s) => s.trim_matches(char::from(0)).trim().to_string(),
        Err(_) => latin1(wm_name)
            .trim_matches(char::from(0))
            .trim()
            .to_string(),
    }
}

/// `WM_CLASS` is "instance\0class\0". Prefer the class.
pub fn pick_app_name(wm_class: &[u8]) -> String {
    let mut parts = wm_class
        .split(|&b| b == 0)
        .map(|p| String::from_utf8_lossy(p).trim().to_string());
    let instance = parts.next().unwrap_or_default();
    let class = parts.next().unwrap_or_default();
    if !class.is_empty() {
        class
    } else {
        instance
    }
}

/// RandR 1.5 monitors, else the root window as a single display.
pub fn list_displays() -> Result<Vec<X11Display>> {
    let (conn, screen_num) = connect()?;
    list_displays_on(&conn, screen_num)
}

fn list_displays_on(conn: &RustConnection, screen_num: usize) -> Result<Vec<X11Display>> {
    let screen = &conn.setup().roots[screen_num];
    let root = screen.root;
    let monitors = conn
        .randr_get_monitors(root, true)
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .map(|reply| reply.monitors)
        .unwrap_or_default();

    let mut displays: Vec<X11Display> = monitors
        .into_iter()
        .filter(|m| m.width > 0 && m.height > 0)
        .enumerate()
        .map(|(idx, m)| {
            let name = conn
                .get_atom_name(m.name)
                .ok()
                .and_then(|c| c.reply().ok())
                .map(|r| String::from_utf8_lossy(&r.name).to_string())
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| format!("Display {}", idx + 1));
            X11Display {
                id: if m.name == 0 { ROOT_DISPLAY_ID } else { m.name },
                name,
                x: m.x as i32,
                y: m.y as i32,
                width: m.width as u32,
                height: m.height as u32,
                primary: m.primary,
            }
        })
        .collect();

    if displays.is_empty() {
        displays.push(X11Display {
            id: ROOT_DISPLAY_ID,
            name: "Display 1".into(),
            x: 0,
            y: 0,
            width: screen.width_in_pixels as u32,
            height: screen.height_in_pixels as u32,
            primary: true,
        });
    }
    // Primary first, like the macOS and Windows pickers.
    displays.sort_by_key(|d| !d.primary);
    Ok(displays)
}

/// Bounds (x, y, width, height) of a display id from `list_displays`.
pub fn display_bounds(id: u32) -> Option<(i32, i32, u32, u32)> {
    let (conn, screen_num) = connect().ok()?;
    display_bounds_on(&conn, screen_num, id)
}

/// `display_bounds` on a connection the caller already holds (the capture
/// thread re-checks its display once a second).
pub fn display_bounds_on(
    conn: &RustConnection,
    screen_num: usize,
    id: u32,
) -> Option<(i32, i32, u32, u32)> {
    let displays = list_displays_on(conn, screen_num).ok()?;
    displays
        .iter()
        .find(|d| d.id == id)
        .or_else(|| (id == ROOT_DISPLAY_ID).then(|| displays.first()).flatten())
        .map(|d| (d.x, d.y, d.width, d.height))
}

/// The bounding box of all displays (the root window).
pub fn root_bounds() -> Option<(i32, i32, u32, u32)> {
    let (conn, screen_num) = connect().ok()?;
    let screen = &conn.setup().roots[screen_num];
    Some((
        0,
        0,
        screen.width_in_pixels as u32,
        screen.height_in_pixels as u32,
    ))
}

fn window_rect(
    conn: &RustConnection,
    root: Window,
    window: Window,
) -> Option<(i32, i32, u32, u32)> {
    let geometry = conn.get_geometry(window).ok()?.reply().ok()?;
    let origin = conn
        .translate_coordinates(window, root, 0, 0)
        .ok()?
        .reply()
        .ok()?;
    Some((
        origin.dst_x as i32,
        origin.dst_y as i32,
        geometry.width as u32,
        geometry.height as u32,
    ))
}

/// Client-area geometry of a window in root coordinates; `None` when the
/// window no longer exists.
pub fn window_geometry(id: u32) -> Option<(i32, i32, u32, u32)> {
    let (conn, screen_num) = connect().ok()?;
    let root = conn.setup().roots[screen_num].root;
    window_rect(&conn, root, id)
}

/// Whether the window is minimised (`_NET_WM_STATE_HIDDEN`) or unmapped.
pub fn window_minimized(id: u32) -> Option<bool> {
    let (conn, _) = connect().ok()?;
    let atoms = Atoms::new(&conn).ok()?;
    let attrs = conn.get_window_attributes(id).ok()?.reply().ok()?;
    let hidden = property_u32s(&conn, id, atoms.net_wm_state, AtomEnum::ATOM.into())
        .contains(&atoms.net_wm_state_hidden);
    Some(hidden || attrs.map_state != x11rb::protocol::xproto::MapState::VIEWABLE)
}

/// Client windows, front to back. Skips docks, desktops, windows with no
/// title or no size, and this process's own windows.
pub fn list_windows() -> Result<Vec<X11Window>> {
    let (conn, screen_num) = connect()?;
    let root = conn.setup().roots[screen_num].root;
    let atoms = Atoms::new(&conn)?;
    let own_pid = std::process::id();

    // Stacking order is bottom to top; reverse it for front to back.
    let mut ids = property_u32s(
        &conn,
        root,
        atoms.net_client_list_stacking,
        AtomEnum::WINDOW.into(),
    );
    if ids.is_empty() {
        ids = property_u32s(&conn, root, atoms.net_client_list, AtomEnum::WINDOW.into());
    }
    if ids.is_empty() {
        // No EWMH window manager: fall back to the root's mapped children.
        if let Ok(tree) = conn.query_tree(root)?.reply() {
            ids = tree.children;
        }
    }
    ids.reverse();

    let mut windows = Vec::new();
    for id in ids {
        let types = property_u32s(&conn, id, atoms.net_wm_window_type, AtomEnum::ATOM.into());
        if types.contains(&atoms.net_wm_window_type_dock)
            || types.contains(&atoms.net_wm_window_type_desktop)
        {
            continue;
        }
        let pid = property_u32s(&conn, id, atoms.net_wm_pid, AtomEnum::CARDINAL.into())
            .first()
            .copied();
        if pid == Some(own_pid) {
            continue;
        }
        let title = pick_title(
            &property_bytes(&conn, id, atoms.net_wm_name, atoms.utf8_string),
            &property_bytes(&conn, id, AtomEnum::WM_NAME.into(), AtomEnum::ANY.into()),
        );
        if title.is_empty() {
            continue;
        }
        let Some((x, y, width, height)) = window_rect(&conn, root, id) else {
            continue;
        };
        if width < 2 || height < 2 {
            continue;
        }
        let app_name = pick_app_name(&property_bytes(
            &conn,
            id,
            AtomEnum::WM_CLASS.into(),
            AtomEnum::STRING.into(),
        ));
        let hidden = property_u32s(&conn, id, atoms.net_wm_state, AtomEnum::ATOM.into())
            .contains(&atoms.net_wm_state_hidden);
        let viewable = conn
            .get_window_attributes(id)
            .ok()
            .and_then(|c| c.reply().ok())
            .is_some_and(|a| a.map_state == x11rb::protocol::xproto::MapState::VIEWABLE);
        windows.push(X11Window {
            id,
            title,
            app_name,
            pid,
            x,
            y,
            width,
            height,
            minimized: hidden || !viewable,
        });
    }
    Ok(windows)
}

/// Window ids front to back, for click-to-select hit testing.
pub fn window_ids_front_to_back() -> Vec<u32> {
    list_windows()
        .map(|w| w.into_iter().map(|w| w.id).collect())
        .unwrap_or_default()
}

/// The source picker's list, in the same shape as macOS and Windows.
/// Minimised windows are left out (they would record black).
pub fn list_sources() -> Result<CaptureSourcesDto> {
    let displays = list_displays()?
        .into_iter()
        .map(|d| DisplayInfoDto {
            id: d.id,
            name: d.name,
            x: d.x as f64,
            y: d.y as f64,
            width: d.width,
            height: d.height,
        })
        .collect();
    let windows = list_windows()
        .unwrap_or_default()
        .into_iter()
        .filter(|w| !w.minimized)
        .map(|w| WindowInfoDto {
            id: w.id,
            app_name: w.app_name,
            title: w.title,
            x: w.x as f64,
            y: w.y as f64,
            width: w.width,
            height: w.height,
        })
        .collect();
    Ok(CaptureSourcesDto { displays, windows })
}

// ---------- Helpers for input, paste and screenshots (appended) ----------

/// `window_geometry` on a connection the caller keeps open, for callers that
/// ask several times a second (the cursor tracker's window-follow sampler).
pub fn window_geometry_on(
    conn: &RustConnection,
    root: Window,
    id: u32,
) -> Option<(i32, i32, u32, u32)> {
    window_rect(conn, root, id)
}

fn intern_existing(conn: &RustConnection, name: &str) -> Option<Atom> {
    let atom = conn
        .intern_atom(true, name.as_bytes())
        .ok()?
        .reply()
        .ok()?
        .atom;
    (atom != 0).then_some(atom)
}

/// The window with keyboard focus as the window manager reports it
/// (`_NET_ACTIVE_WINDOW`), else the X input focus when no EWMH window manager
/// runs. `None` when nothing has focus.
pub fn active_window_on(conn: &RustConnection, root: Window) -> Option<u32> {
    if let Some(atom) = intern_existing(conn, "_NET_ACTIVE_WINDOW") {
        let active = property_u32s(conn, root, atom, AtomEnum::WINDOW.into());
        if let Some(&id) = active.first() {
            return (id != 0).then_some(id);
        }
    }
    let focus = conn.get_input_focus().ok()?.reply().ok()?.focus;
    // 0 is None, 1 is PointerRoot: neither names a window.
    (focus > 1 && focus != root).then_some(focus)
}

/// `active_window_on` on a fresh connection.
pub fn active_window() -> Option<u32> {
    let (conn, screen_num) = connect().ok()?;
    let root = conn.setup().roots[screen_num].root;
    active_window_on(&conn, root)
}

/// `_NET_WM_PID` of a window, when its client set one.
pub fn window_pid_on(conn: &RustConnection, id: u32) -> Option<u32> {
    let atom = intern_existing(conn, "_NET_WM_PID")?;
    property_u32s(conn, id, atom, AtomEnum::CARDINAL.into())
        .first()
        .copied()
}

/// `window_pid_on` on a fresh connection.
pub fn window_pid(id: u32) -> Option<u32> {
    let (conn, _) = connect().ok()?;
    window_pid_on(&conn, id)
}

/// `WM_CLASS` of a window as (instance, class), e.g. ("xterm", "XTerm").
pub fn window_class_on(conn: &RustConnection, id: u32) -> (String, String) {
    let raw = property_bytes(conn, id, AtomEnum::WM_CLASS.into(), AtomEnum::STRING.into());
    let mut parts = raw
        .split(|&b| b == 0)
        .map(|p| String::from_utf8_lossy(p).trim().to_string());
    let instance = parts.next().unwrap_or_default();
    let class = parts.next().unwrap_or_default();
    (instance, class)
}

/// Asks the window manager to raise and focus `id` (an EWMH
/// `_NET_ACTIVE_WINDOW` request, sent as a pager so focus-stealing prevention
/// lets it through), or sets the input focus directly when no EWMH window
/// manager runs. True when the request was sent; activation itself is
/// asynchronous, so callers poll `active_window` afterwards.
pub fn activate_window(id: u32) -> bool {
    use x11rb::protocol::xproto::{
        ClientMessageEvent, ConfigureWindowAux, EventMask, InputFocus, StackMode,
    };
    let Ok((conn, screen_num)) = connect() else {
        return false;
    };
    let root = conn.setup().roots[screen_num].root;
    let wm_check = intern_existing(&conn, "_NET_SUPPORTING_WM_CHECK")
        .map(|atom| property_u32s(&conn, root, atom, AtomEnum::WINDOW.into()))
        .is_some_and(|ids| !ids.is_empty());
    let sent =
        if let (true, Some(active)) = (wm_check, intern_existing(&conn, "_NET_ACTIVE_WINDOW")) {
            // data: source indication 2 (pager), timestamp 0 (CurrentTime), the
            // requester's currently active window (none).
            let event = ClientMessageEvent::new(32, id, active, [2u32, 0, 0, 0, 0]);
            conn.send_event(
                false,
                root,
                EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
                event,
            )
            .is_ok()
        } else {
            let raised = conn
                .configure_window(id, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE))
                .is_ok();
            raised
                && conn
                    .set_input_focus(InputFocus::PARENT, id, x11rb::CURRENT_TIME)
                    .is_ok()
        };
    // A round trip, so the request has reached the server (and any error for
    // a stale id has come back) before this returns.
    sent && conn
        .get_input_focus()
        .ok()
        .and_then(|c| c.reply().ok())
        .is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_prefers_net_wm_name_and_falls_back_when_empty() {
        assert_eq!(
            pick_title("Café – notes".as_bytes(), b"ignored"),
            "Café – notes"
        );
        // #412: an empty _NET_WM_NAME must not hide WM_NAME.
        assert_eq!(pick_title(b"", b"xterm"), "xterm");
        assert_eq!(pick_title(b"\0", b"xterm"), "xterm");
        // Latin-1 WM_NAME (0xE9 = é) is decoded, not escaped (#474).
        assert_eq!(pick_title(b"", &[b'C', b'a', b'f', 0xE9]), "Café");
        // UTF-8 written into WM_NAME is kept as UTF-8.
        assert_eq!(pick_title(b"", "日本語".as_bytes()), "日本語");
    }

    #[test]
    fn app_name_prefers_wm_class_class() {
        assert_eq!(pick_app_name(b"navigator\0Firefox\0"), "Firefox");
        assert_eq!(pick_app_name(b"xterm\0\0"), "xterm");
        assert_eq!(pick_app_name(b""), "");
    }

    #[test]
    fn session_type_reads_xdg_session_type() {
        // Only checks it never panics and returns lower case.
        let kind = session_type();
        assert_eq!(kind, kind.to_ascii_lowercase());
    }
}

/// Runs against a real X server only when `CLIPY_X11_TEST_DISPLAY` names one
/// (CI starts Xvfb for it); skipped otherwise.
#[cfg(test)]
mod live_tests {
    use super::*;

    #[test]
    fn lists_displays_and_windows_on_a_live_server() {
        let Ok(display) = std::env::var("CLIPY_X11_TEST_DISPLAY") else {
            return;
        };
        let _live = crate::cursor_track::linux_input::live_x11_test_lock();
        std::env::set_var("DISPLAY", display);
        let sources = list_sources().expect("list sources");
        assert!(!sources.displays.is_empty());
        let first = &sources.displays[0];
        assert!(first.width > 0 && first.height > 0);
        assert!(display_bounds(first.id).is_some());
        for window in &sources.windows {
            assert!(!window.title.is_empty());
            assert!(window_geometry(window.id).is_some());
        }
        eprintln!("live X11 sources: {sources:?}");
    }
}
