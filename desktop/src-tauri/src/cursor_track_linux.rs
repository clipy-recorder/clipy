//! X11 input for the cursor tracker, the Flare/pointer keys, click-to-select
//! and paste on Linux (Clipy Local on Linux, #727).
//!
//! Two sources, each used for what it is good at:
//!
//! * State ("what is held right now"): `QueryPointer` and `QueryKeymap` on a
//!   cached connection ([`Probe`]). One round trip each, answered from the
//!   server's own state, so they never drift.
//! * Edges ("what happened since the last poll"): XInput2 raw events on the
//!   root window, read by one background thread ([`Monitor`]). The tracker
//!   polls at 60 Hz, and a click from a fast finger, a trackpad tap or
//!   `xdotool click` is often a press and release less than one poll period
//!   apart, which state polling never sees. Raw events arrive for every
//!   press, whichever window has focus, and are stamped as they are read.
//!
//! Why XInput2 raw events and not the alternatives:
//! * Core or XI2 device events on the root window only arrive when no window
//!   under the pointer selects them, so most clicks would be swallowed.
//! * XRecord also sees every event, but needs two connections, is turned off
//!   on some servers, and hands back core events we would have to parse.
//! * `/dev/input` needs extra permissions and reads every keyboard on the
//!   machine, including other sessions'. Clipy never opens it.
//!
//! Raw events are what a normal X client may select on its own connection;
//! they carry a device's button number or keycode, never text. The tracker
//! keeps only what the sidecar already stores on macOS and Windows (which
//! modifier, or "a key that is not a modifier", see
//! `cursor_track::sidecar_key_code`).
//!
//! The cursor's shape comes from XFixes: the name of the displayed cursor
//! ("xterm", "hand2", "left_ptr"...), followed through `CursorNotify` events
//! and mapped onto the names the macOS tracker records.
//!
//! All coordinates are root-window pixels, the space `linux_x11` reports
//! displays and windows in and the space captured frames are cut from, so on
//! a multi-monitor layout a point on the second monitor is simply offset by
//! that monitor's origin.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use x11rb::connection::Connection;
use x11rb::protocol::xfixes::ConnectionExt as _;
use x11rb::protocol::xinput::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{self, ConnectionExt as _, KeyButMask, Window};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;

use super::KEY_STATES;

/// How long a press stays visible to the polling helpers
/// (`current_escape_key_active`, `current_primary_button_active`) after it
/// happened. Longer than the slowest poller (the idle pointer polls every
/// 40 ms), so a tap shorter than a poll period is still seen once.
pub(crate) const PRESS_LATCH: Duration = Duration::from_millis(120);

/// Most edges a subscriber keeps unread. Past it the oldest are dropped; the
/// tracker drains every 16 ms, so this only bounds a stalled reader.
const MAX_QUEUED_EDGES: usize = 4096;

// Keysyms (X11/keysymdef.h).
const XK_ESCAPE: u32 = 0xff1b;
const XK_SHIFT_L: u32 = 0xffe1;
const XK_SHIFT_R: u32 = 0xffe2;
const XK_CONTROL_L: u32 = 0xffe3;
const XK_CONTROL_R: u32 = 0xffe4;
const XK_CAPS_LOCK: u32 = 0xffe5;
const XK_SHIFT_LOCK: u32 = 0xffe6;
const XK_META_L: u32 = 0xffe7;
const XK_META_R: u32 = 0xffe8;
const XK_ALT_L: u32 = 0xffe9;
const XK_ALT_R: u32 = 0xffea;
const XK_SUPER_L: u32 = 0xffeb;
const XK_SUPER_R: u32 = 0xffec;
const XK_HYPER_L: u32 = 0xffed;
const XK_HYPER_R: u32 = 0xffee;
const XK_ISO_LEVEL3_SHIFT: u32 = 0xfe03;
const XK_ISO_LEVEL5_SHIFT: u32 = 0xfe11;
const XK_MODE_SWITCH: u32 = 0xff7e;
const XK_LOWER_V: u32 = 0x0076;
const XK_UPPER_V: u32 = 0x0056;

/// What a key is, as far as Clipy cares.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum KeyKind {
    Shift,
    Control,
    /// Alt or Meta: Option on a Mac keyboard.
    Alt,
    /// Super or Hyper: the Windows / Command key.
    Super,
    CapsLock,
    /// AltGr (ISO_Level3_Shift) and friends: right Option on a Mac.
    AltGr,
    Escape,
    #[default]
    Other,
}

impl KeyKind {
    pub(crate) fn is_modifier(self) -> bool {
        !matches!(self, KeyKind::Escape | KeyKind::Other)
    }
}

/// The kind of a key from its keysym row (`GetKeyboardMapping`): the first
/// keysym that is set decides, as it is what the key types unshifted.
pub(crate) fn kind_from_keysyms(row: &[u32]) -> KeyKind {
    let Some(&keysym) = row.iter().find(|&&k| k != 0) else {
        return KeyKind::Other;
    };
    match keysym {
        XK_SHIFT_L | XK_SHIFT_R => KeyKind::Shift,
        XK_CONTROL_L | XK_CONTROL_R => KeyKind::Control,
        XK_META_L | XK_META_R | XK_ALT_L | XK_ALT_R => KeyKind::Alt,
        XK_SUPER_L | XK_SUPER_R | XK_HYPER_L | XK_HYPER_R => KeyKind::Super,
        XK_CAPS_LOCK | XK_SHIFT_LOCK => KeyKind::CapsLock,
        XK_ISO_LEVEL3_SHIFT | XK_ISO_LEVEL5_SHIFT | XK_MODE_SWITCH => KeyKind::AltGr,
        XK_ESCAPE => KeyKind::Escape,
        _ => KeyKind::Other,
    }
}

/// The slot an X keycode takes in the tracker's 128-slot key map. Modifiers
/// take their macOS virtual key code (54 to 63), which the sidecar keeps, so
/// a Flare is a held 59 on every platform; left and right share a code, as on
/// Windows. Every other key takes a slot outside 54..=63, which
/// `sidecar_key_code` then records as "a key that is not a modifier".
pub(crate) fn key_slot(keycode: u8, kind: KeyKind) -> usize {
    match kind {
        KeyKind::Shift => 56,
        KeyKind::Control => 59,
        KeyKind::Alt => 58,
        KeyKind::Super => 55,
        KeyKind::CapsLock => 57,
        KeyKind::AltGr => 61,
        KeyKind::Escape | KeyKind::Other => {
            let index = keycode as usize;
            let slot = if index < 54 { index } else { index + 10 };
            slot.min(KEY_STATES - 1)
        }
    }
}

/// Keycode to keysym row, from `GetKeyboardMapping`.
#[derive(Clone, Debug, Default)]
pub(crate) struct KeyMap {
    rows: HashMap<u8, Vec<u32>>,
}

impl KeyMap {
    fn load(conn: &RustConnection) -> Option<Self> {
        let setup = conn.setup();
        let (min, max) = (setup.min_keycode, setup.max_keycode);
        let reply = conn
            .get_keyboard_mapping(min, max - min + 1)
            .ok()?
            .reply()
            .ok()?;
        let per = reply.keysyms_per_keycode.max(1) as usize;
        let rows = reply
            .keysyms
            .chunks(per)
            .enumerate()
            .map(|(i, row)| (min.wrapping_add(i as u8), row.to_vec()))
            .collect();
        Some(Self { rows })
    }

    pub(crate) fn kind(&self, keycode: u8) -> KeyKind {
        self.rows
            .get(&keycode)
            .map_or(KeyKind::Other, |row| kind_from_keysyms(row))
    }

    /// The lowest keycode that types `keysym` at any level.
    fn keycode_for(&self, keysym: u32) -> Option<u8> {
        let mut codes: Vec<u8> = self
            .rows
            .iter()
            .filter(|(_, row)| row.contains(&keysym))
            .map(|(&code, _)| code)
            .collect();
        codes.sort_unstable();
        codes.first().copied()
    }
}

/// Bit `keycode` of a `QueryKeymap` reply.
fn keymap_bit(keys: &[u8], keycode: u8) -> bool {
    keys.get(keycode as usize / 8)
        .is_some_and(|byte| byte & (1 << (keycode % 8)) != 0)
}

// ---------- State queries on a cached connection ----------

struct Probe {
    conn: RustConnection,
    root: Window,
    keymap: KeyMap,
    xfixes: bool,
}

impl Probe {
    fn connect() -> Option<Self> {
        let (conn, screen_num) = crate::linux_x11::connect().ok()?;
        let root = conn.setup().roots[screen_num].root;
        let keymap = KeyMap::load(&conn).unwrap_or_default();
        let xfixes = conn
            .xfixes_query_version(5, 0)
            .ok()
            .and_then(|c| c.reply().ok())
            .is_some();
        Some(Self {
            conn,
            root,
            keymap,
            xfixes,
        })
    }

    /// Picks up keyboard layout changes (`MappingNotify` reaches every
    /// client without selecting it).
    fn drain_events(&mut self) {
        let mut reload = false;
        while let Ok(Some(event)) = self.conn.poll_for_event() {
            if matches!(event, Event::MappingNotify(_)) {
                reload = true;
            }
        }
        if reload {
            if let Some(keymap) = KeyMap::load(&self.conn) {
                self.keymap = keymap;
            }
        }
    }
}

static PROBE: Mutex<Option<Probe>> = parking_lot::const_mutex(None);
/// When the last connection attempt failed, so a machine with no X server
/// (Wayland without XWayland, a headless box) is not asked 60 times a second.
static PROBE_FAILED_AT: Mutex<Option<Instant>> = parking_lot::const_mutex(None);
const RECONNECT_AFTER: Duration = Duration::from_secs(2);

fn with_probe<T>(f: impl FnOnce(&mut Probe) -> Option<T>) -> Option<T> {
    let mut guard = PROBE.lock();
    if guard.is_none() {
        if PROBE_FAILED_AT
            .lock()
            .is_some_and(|at| at.elapsed() < RECONNECT_AFTER)
        {
            return None;
        }
        *guard = Probe::connect();
        *PROBE_FAILED_AT.lock() = guard.is_none().then(Instant::now);
    }
    let probe = guard.as_mut()?;
    probe.drain_events();
    let result = f(probe);
    if result.is_none() {
        // A lost X connection fails every request from then on: drop it so
        // the next call reconnects instead of failing forever.
        let alive = probe
            .conn
            .get_input_focus()
            .ok()
            .and_then(|c| c.reply().ok())
            .is_some();
        if !alive {
            *guard = None;
        }
    }
    result
}

/// The pointer right now, in root pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PointerState {
    pub x: i32,
    pub y: i32,
    /// Left, right, middle, back, forward: the order the tracker records
    /// buttons in on every platform. X's button mask has no back/forward.
    pub buttons: [bool; 5],
}

pub(crate) fn buttons_from_mask(mask: KeyButMask) -> [bool; 5] {
    [
        mask.contains(KeyButMask::BUTTON1),
        mask.contains(KeyButMask::BUTTON3),
        mask.contains(KeyButMask::BUTTON2),
        false,
        false,
    ]
}

pub(crate) fn query_pointer() -> Option<PointerState> {
    with_probe(|probe| {
        let reply = probe.conn.query_pointer(probe.root).ok()?.reply().ok()?;
        Some(PointerState {
            x: reply.root_x as i32,
            y: reply.root_y as i32,
            buttons: buttons_from_mask(reply.mask),
        })
    })
}

/// Every key held right now, with its kind.
pub(crate) fn held_keys() -> Option<Vec<(u8, KeyKind)>> {
    with_probe(|probe| {
        let keys = probe.conn.query_keymap().ok()?.reply().ok()?.keys;
        Some(
            (8..=255u8)
                .filter(|&code| keymap_bit(&keys, code))
                .map(|code| (code, probe.keymap.kind(code)))
                .collect(),
        )
    })
}

/// The 128-slot key map the tracker diffs when raw events are unavailable.
pub(crate) fn keyboard_state() -> Option<[bool; KEY_STATES]> {
    let mut slots = [false; KEY_STATES];
    for (code, kind) in held_keys()? {
        slots[key_slot(code, kind)] = true;
    }
    Some(slots)
}

/// Client-area bounds of a window, for the window-follow sampler.
pub(crate) fn window_bounds(window_id: u32) -> Option<(f64, f64, f64, f64)> {
    with_probe(|probe| {
        let (x, y, w, h) =
            crate::linux_x11::window_geometry_on(&probe.conn, probe.root, window_id)?;
        Some((x as f64, y as f64, w as f64, h as f64))
    })
}

/// The focused window (`_NET_ACTIVE_WINDOW`).
pub(crate) fn active_window() -> Option<u32> {
    with_probe(|probe| crate::linux_x11::active_window_on(&probe.conn, probe.root))
}

/// The displayed cursor's XFixes name, read directly. The tracker prefers
/// the [`Monitor`]'s copy, which costs no round trip.
fn probe_cursor_name() -> Option<String> {
    with_probe(|probe| {
        if !probe.xfixes {
            return Some(String::new());
        }
        let reply = probe
            .conn
            .xfixes_get_cursor_image_and_name()
            .ok()?
            .reply()
            .ok()?;
        Some(String::from_utf8_lossy(&reply.name).into_owned())
    })
}

/// The tracker's cursor type for an X cursor name, in the macOS tracker's
/// vocabulary (`NS_CURSOR_TYPE_MAPPINGS`). Covers the core cursor-font names
/// and the CSS / freedesktop names themes and toolkits use. Anything unnamed
/// or unknown is the arrow, as macOS reports for a cursor it cannot name.
pub(crate) fn cursor_type_for_name(name: &str) -> &'static str {
    match name.trim().to_ascii_lowercase().as_str() {
        "xterm" | "text" | "ibeam" | "vertical-text" | "152933" => "textcursor",
        "hand1" | "hand2" | "hand" | "pointer" | "pointing_hand" | "alias" | "copy"
        | "dnd-copy" | "dnd-link" | "link" | "context-menu" => "handpointing",
        "grabbing" | "closedhand" | "dnd-move" | "dnd-none" | "fleur" | "move" | "all-scroll"
        | "size_all" => "handgrabbing",
        "grab" | "openhand" => "handopen",
        "crosshair" | "cross" | "tcross" | "cross_reverse" | "diamond_cross" | "cell" => "cross",
        "sb_h_double_arrow" | "h_double_arrow" | "ew-resize" | "col-resize" | "size_hor"
        | "split_h" | "left_right" => "resizeleftright",
        "sb_v_double_arrow" | "v_double_arrow" | "ns-resize" | "row-resize" | "size_ver"
        | "split_v" | "up_down" => "resizeupdown",
        "left_side" | "w-resize" | "sb_left_arrow" => "resizewest",
        "right_side" | "e-resize" | "sb_right_arrow" => "resizeeast",
        "top_side" | "n-resize" | "sb_up_arrow" => "resizenorth",
        "bottom_side" | "s-resize" | "sb_down_arrow" => "resizesouth",
        "not-allowed" | "crossed_circle" | "forbidden" | "no-drop" | "circle" | "pirate"
        | "x_cursor" => "notallowed",
        _ => "cursor",
    }
}

/// The displayed cursor's type right now.
pub(crate) fn current_cursor_type() -> Option<String> {
    let name = match monitor() {
        Some(monitor) => monitor.shared.lock().cursor_name.clone(),
        None => probe_cursor_name()?,
    };
    Some(cursor_type_for_name(&name).to_string())
}

// ---------- Edges: the XInput2 raw-event monitor ----------

/// One press or release, in the order the server delivered them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EdgeKind {
    /// `button` is X's number: 1 left, 2 middle, 3 right, 4-7 the wheel,
    /// 8 back, 9 forward. `x`/`y` is where the pointer was (root pixels).
    Button {
        button: u8,
        pressed: bool,
        x: i32,
        y: i32,
    },
    Key {
        keycode: u8,
        kind: KeyKind,
        pressed: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Edge {
    /// When the event was read off the connection.
    pub at: Instant,
    pub kind: EdgeKind,
}

/// The tracker's button index (0 left, 1 right, 2 middle, 3 back, 4 forward)
/// for an X button, or `None` for the wheel and anything past forward.
pub(crate) fn tracker_button_index(button: u8) -> Option<usize> {
    match button {
        1 => Some(0),
        3 => Some(1),
        2 => Some(2),
        8 => Some(3),
        9 => Some(4),
        _ => None,
    }
}

/// Wheel buttons as one scroll step: (delta_x, delta_y), with the macOS
/// signs (positive y is up, positive x is left).
pub(crate) fn wheel_delta(button: u8) -> Option<(i32, i32)> {
    match button {
        4 => Some((0, 1)),
        5 => Some((0, -1)),
        6 => Some((1, 0)),
        7 => Some((-1, 0)),
        _ => None,
    }
}

type EdgeQueue = Arc<Mutex<VecDeque<Edge>>>;

#[derive(Default)]
struct Shared {
    subscribers: Vec<Weak<Mutex<VecDeque<Edge>>>>,
    last_escape_press: Option<Instant>,
    last_primary_press: Option<Instant>,
    cursor_name: String,
}

pub(crate) struct Monitor {
    shared: Mutex<Shared>,
    alive: AtomicBool,
}

static MONITOR: Mutex<Option<Arc<Monitor>>> = parking_lot::const_mutex(None);
static MONITOR_FAILED_AT: Mutex<Option<Instant>> = parking_lot::const_mutex(None);

/// The process-wide raw-event monitor, started on first use. `None` when the
/// server has no XInput 2.0 (then callers fall back to polling state).
fn monitor() -> Option<Arc<Monitor>> {
    let mut guard = MONITOR.lock();
    if let Some(monitor) = guard.as_ref() {
        if monitor.alive.load(Ordering::SeqCst) {
            return Some(monitor.clone());
        }
        *guard = None;
    }
    if MONITOR_FAILED_AT
        .lock()
        .is_some_and(|at| at.elapsed() < RECONNECT_AFTER)
    {
        return None;
    }
    match Monitor::start() {
        Ok(monitor) => {
            *guard = Some(monitor.clone());
            *MONITOR_FAILED_AT.lock() = None;
            Some(monitor)
        }
        Err(error) => {
            tracing::debug!("X11 input monitor unavailable, polling instead: {error:#}");
            *MONITOR_FAILED_AT.lock() = Some(Instant::now());
            None
        }
    }
}

impl Monitor {
    fn start() -> anyhow::Result<Arc<Self>> {
        use anyhow::Context;
        let (conn, screen_num) = crate::linux_x11::connect()?;
        let root = conn.setup().roots[screen_num].root;
        let version = conn
            .xinput_xi_query_version(2, 2)
            .context("XInput2")?
            .reply()
            .context("XInput2 version")?;
        if version.major_version < 2 {
            anyhow::bail!(
                "XInput {}.{} has no raw events",
                version.major_version,
                version.minor_version
            );
        }
        let mask = xinput::XIEventMask::RAW_KEY_PRESS
            | xinput::XIEventMask::RAW_KEY_RELEASE
            | xinput::XIEventMask::RAW_BUTTON_PRESS
            | xinput::XIEventMask::RAW_BUTTON_RELEASE;
        conn.xinput_xi_select_events(
            root,
            // XIAllMasterDevices: one event per physical action, whichever
            // keyboard or mouse it came from (XTest included).
            &[xinput::EventMask {
                deviceid: 1,
                mask: vec![mask],
            }],
        )?
        .check()
        .context("select XInput2 raw events")?;

        let mut cursor_name = String::new();
        let xfixes = conn
            .xfixes_query_version(5, 0)
            .ok()
            .and_then(|c| c.reply().ok())
            .is_some();
        if xfixes {
            let _ = conn.xfixes_select_cursor_input(
                root,
                x11rb::protocol::xfixes::CursorNotifyMask::DISPLAY_CURSOR,
            );
            if let Some(reply) = conn
                .xfixes_get_cursor_image_and_name()
                .ok()
                .and_then(|c| c.reply().ok())
            {
                cursor_name = String::from_utf8_lossy(&reply.name).into_owned();
            }
        }
        conn.flush()?;
        let keymap = KeyMap::load(&conn).unwrap_or_default();

        let monitor = Arc::new(Self {
            shared: Mutex::new(Shared {
                cursor_name,
                ..Shared::default()
            }),
            alive: AtomicBool::new(true),
        });
        let thread_monitor = monitor.clone();
        std::thread::Builder::new()
            .name("clipy-x11-input".into())
            .spawn(move || {
                thread_monitor.run(conn, root, keymap);
                thread_monitor.alive.store(false, Ordering::SeqCst);
            })
            .context("spawn the X11 input thread")?;
        Ok(monitor)
    }

    fn run(&self, conn: RustConnection, root: Window, mut keymap: KeyMap) {
        let mut atom_names: HashMap<u32, String> = HashMap::new();
        loop {
            let event = match conn.wait_for_event() {
                Ok(event) => event,
                Err(error) => {
                    tracing::debug!("X11 input monitor stopped: {error}");
                    return;
                }
            };
            let at = Instant::now();
            let edge = match event {
                Event::XinputRawButtonPress(e) => button_edge(&conn, root, e.detail, true),
                Event::XinputRawButtonRelease(e) => button_edge(&conn, root, e.detail, false),
                Event::XinputRawKeyPress(e) => key_edge(&keymap, e.detail, true),
                Event::XinputRawKeyRelease(e) => key_edge(&keymap, e.detail, false),
                Event::XfixesCursorNotify(e) => {
                    let name = if e.name == 0 {
                        String::new()
                    } else {
                        atom_names
                            .entry(e.name)
                            .or_insert_with(|| {
                                conn.get_atom_name(e.name)
                                    .ok()
                                    .and_then(|c| c.reply().ok())
                                    .map(|r| String::from_utf8_lossy(&r.name).into_owned())
                                    .unwrap_or_default()
                            })
                            .clone()
                    };
                    self.shared.lock().cursor_name = name;
                    None
                }
                Event::MappingNotify(_) => {
                    if let Some(fresh) = KeyMap::load(&conn) {
                        keymap = fresh;
                    }
                    None
                }
                _ => None,
            };
            if let Some(kind) = edge {
                self.publish(Edge { at, kind });
            }
        }
    }

    fn publish(&self, edge: Edge) {
        let mut shared = self.shared.lock();
        match edge.kind {
            EdgeKind::Key {
                kind: KeyKind::Escape,
                pressed: true,
                ..
            } => shared.last_escape_press = Some(edge.at),
            EdgeKind::Button {
                button: 1,
                pressed: true,
                ..
            } => shared.last_primary_press = Some(edge.at),
            _ => {}
        }
        shared.subscribers.retain(|queue| {
            let Some(queue) = queue.upgrade() else {
                return false;
            };
            let mut queue = queue.lock();
            if queue.len() >= MAX_QUEUED_EDGES {
                queue.pop_front();
            }
            queue.push_back(edge);
            true
        });
    }
}

fn button_edge(
    conn: &RustConnection,
    root: Window,
    detail: u32,
    pressed: bool,
) -> Option<EdgeKind> {
    let button = u8::try_from(detail).ok()?;
    // Raw events carry no position: ask for it now, a fraction of a
    // millisecond after the press.
    let (x, y) = conn
        .query_pointer(root)
        .ok()
        .and_then(|c| c.reply().ok())
        .map(|r| (r.root_x as i32, r.root_y as i32))?;
    Some(EdgeKind::Button {
        button,
        pressed,
        x,
        y,
    })
}

fn key_edge(keymap: &KeyMap, detail: u32, pressed: bool) -> Option<EdgeKind> {
    let keycode = u8::try_from(detail).ok()?;
    Some(EdgeKind::Key {
        keycode,
        kind: keymap.kind(keycode),
        pressed,
    })
}

/// An ordered feed of presses and releases for one reader (the cursor
/// tracker). Edges before `subscribe` are not included.
pub(crate) struct Subscription {
    queue: EdgeQueue,
    _monitor: Arc<Monitor>,
}

impl Subscription {
    pub(crate) fn drain(&self) -> Vec<Edge> {
        self.queue.lock().drain(..).collect()
    }
}

pub(crate) fn subscribe() -> Option<Subscription> {
    let monitor = monitor()?;
    let queue: EdgeQueue = Arc::new(Mutex::new(VecDeque::new()));
    monitor
        .shared
        .lock()
        .subscribers
        .push(Arc::downgrade(&queue));
    Some(Subscription {
        queue,
        _monitor: monitor,
    })
}

/// Escape was pressed within the last [`PRESS_LATCH`].
pub(crate) fn escape_pressed_recently() -> bool {
    monitor().is_some_and(|m| {
        m.shared
            .lock()
            .last_escape_press
            .is_some_and(|at| at.elapsed() < PRESS_LATCH)
    })
}

/// The primary button was pressed within the last [`PRESS_LATCH`].
pub(crate) fn primary_pressed_recently() -> bool {
    monitor().is_some_and(|m| {
        m.shared
            .lock()
            .last_primary_press
            .is_some_and(|at| at.elapsed() < PRESS_LATCH)
    })
}

/// Starts the monitor ahead of the first poll, so the first tap a polling
/// caller cares about is not the one that starts it.
pub(crate) fn warm_up() {
    let _ = monitor();
}

/// Folds key edges into held state: one press per physical key (autorepeat
/// and duplicates ignored), and a slot is held while any key mapped to it is
/// (left and right Control share slot 59). `apply` returns the slot whose
/// held state changed.
pub(crate) struct KeyEdges {
    keys_down: [bool; 256],
    slot_counts: [u8; KEY_STATES],
}

impl Default for KeyEdges {
    fn default() -> Self {
        Self {
            keys_down: [false; 256],
            slot_counts: [0; KEY_STATES],
        }
    }
}

impl KeyEdges {
    pub(crate) fn apply(
        &mut self,
        keycode: u8,
        kind: KeyKind,
        pressed: bool,
    ) -> Option<(usize, bool)> {
        let down = &mut self.keys_down[keycode as usize];
        if *down == pressed {
            return None;
        }
        *down = pressed;
        let slot = key_slot(keycode, kind);
        let count = &mut self.slot_counts[slot];
        if pressed {
            *count = count.saturating_add(1);
            (*count == 1).then_some((slot, true))
        } else {
            let was = *count;
            *count = count.saturating_sub(1);
            (was == 1).then_some((slot, false))
        }
    }
}

// ---------- Window-only evidence ----------

/// Keeps a window-only take's clicks and keys to the recorded window, as the
/// macOS tracker does: a press counts when the topmost window under it is
/// the recorded one, keys when the recorded window has focus. The window
/// list is read at most once per poll, and only when an edge needs it.
pub(crate) struct WindowEvidenceScope {
    window_id: u32,
    listed: Option<Vec<super::ListedWindow>>,
    active: Option<Option<u32>>,
}

impl WindowEvidenceScope {
    pub(crate) fn new(window_id: u32) -> Self {
        Self {
            window_id,
            listed: None,
            active: None,
        }
    }

    pub(crate) fn next_poll(&mut self) {
        self.listed = None;
        self.active = None;
    }

    fn windows(&mut self) -> &[super::ListedWindow] {
        self.listed.get_or_insert_with(|| {
            crate::linux_x11::list_windows()
                .unwrap_or_default()
                .into_iter()
                .map(|w| super::ListedWindow {
                    number: w.id,
                    owner_pid: w.pid.map_or(0, i64::from),
                    layer: 0,
                    // A minimised window takes no part in hit testing.
                    alpha: if w.minimized { 0.0 } else { 1.0 },
                    bounds: (w.x as f64, w.y as f64, w.width as f64, w.height as f64),
                })
                .collect()
        })
    }

    pub(crate) fn admits_press(&mut self, x: i32, y: i32) -> bool {
        let window_id = self.window_id;
        // `list_windows` already leaves Clipy's own windows out.
        let own_pid = i64::from(std::process::id());
        super::press_lands_on_window(self.windows(), window_id, own_pid, x as f64, y as f64)
    }

    pub(crate) fn admits_keys(&mut self) -> bool {
        let active = *self.active.get_or_insert_with(active_window);
        let Some(active) = active else {
            return false;
        };
        if active == self.window_id {
            return true;
        }
        // Another window of the same app (a dialog) has the keys too.
        let window_id = self.window_id;
        let windows = self.windows();
        let owner = |id: u32| {
            windows
                .iter()
                .find(|w| w.number == id)
                .map(|w| w.owner_pid)
                .filter(|&pid| pid != 0)
        };
        owner(window_id).is_some_and(|pid| owner(active) == Some(pid))
    }
}

// ---------- Paste: Ctrl+V through XTest ----------

/// Terminals take Ctrl+Shift+V for paste (Ctrl+V is "insert the next key
/// literally" in a shell). Matched against the focused window's `WM_CLASS`.
const TERMINAL_CLASSES: &[&str] = &[
    "gnome-terminal",
    "gnome-terminal-server",
    "kgx",
    "konsole",
    "xfce4-terminal",
    "mate-terminal",
    "tilix",
    "terminator",
    "kitty",
    "alacritty",
    "wezterm",
    "org.wezfurlong.wezterm",
    "foot",
    "lxterminal",
    "qterminal",
    "terminology",
    "guake",
    "tilda",
    "sakura",
    "ptyxis",
    "com.mitchellh.ghostty",
    "ghostty",
];

/// Whether a window with this `WM_CLASS` is a terminal that pastes on
/// Ctrl+Shift+V.
pub(crate) fn is_terminal_class(instance: &str, class: &str) -> bool {
    [instance, class].iter().any(|name| {
        let name = name.to_ascii_lowercase();
        TERMINAL_CLASSES.iter().any(|t| *t == name)
    })
}

/// The keystrokes for a paste, as (keycode, press) pairs: modifiers the user
/// is still holding are let go first (a held Alt from a talk key would turn
/// Ctrl+V into Ctrl+Alt+V), then Ctrl(+Shift)+V is pressed and released.
pub(crate) fn paste_sequence(
    held_modifiers: &[u8],
    control: u8,
    shift: Option<u8>,
    v: u8,
) -> Vec<(u8, bool)> {
    let mut steps: Vec<(u8, bool)> = held_modifiers
        .iter()
        .filter(|&&code| code != control && Some(code) != shift)
        .map(|&code| (code, false))
        .collect();
    steps.push((control, true));
    if let Some(shift) = shift {
        steps.push((shift, true));
    }
    steps.push((v, true));
    steps.push((v, false));
    if let Some(shift) = shift {
        steps.push((shift, false));
    }
    steps.push((control, false));
    steps
}

/// Presses Ctrl+V (Ctrl+Shift+V in a terminal) in the focused window with
/// XTest, the X server's own synthetic-input extension. False when XTest is
/// missing or the keys are not on the keyboard map.
pub(crate) fn send_paste_keystroke() -> bool {
    let sent = with_probe(|probe| {
        probe.conn.xtest_get_version(2, 2).ok()?.reply().ok()?;
        let control = probe.keymap.keycode_for(XK_CONTROL_L)?;
        let v = probe
            .keymap
            .keycode_for(XK_LOWER_V)
            .or_else(|| probe.keymap.keycode_for(XK_UPPER_V))?;
        let terminal = crate::linux_x11::active_window_on(&probe.conn, probe.root)
            .map(|id| crate::linux_x11::window_class_on(&probe.conn, id))
            .is_some_and(|(instance, class)| is_terminal_class(&instance, &class));
        let shift = if terminal {
            Some(probe.keymap.keycode_for(XK_SHIFT_L)?)
        } else {
            None
        };
        let keys = probe.conn.query_keymap().ok()?.reply().ok()?.keys;
        let held_modifiers: Vec<u8> = (8..=255u8)
            .filter(|&code| keymap_bit(&keys, code) && probe.keymap.kind(code).is_modifier())
            .collect();
        for (keycode, press) in paste_sequence(&held_modifiers, control, shift, v) {
            let kind = if press {
                xproto::KEY_PRESS_EVENT
            } else {
                xproto::KEY_RELEASE_EVENT
            };
            probe
                .conn
                .xtest_fake_input(kind, keycode, x11rb::CURRENT_TIME, x11rb::NONE, 0, 0, 0)
                .ok()?;
        }
        // A round trip: the keys have reached the server when this returns.
        probe.conn.get_input_focus().ok()?.reply().ok()?;
        Some(())
    });
    sent.is_some()
}

/// Serializes the live X11 tests across modules: they share one display,
/// its pointer, its focus and its windows.
#[cfg(test)]
pub(crate) fn live_x11_test_lock() -> parking_lot::MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = parking_lot::const_mutex(());
    LOCK.lock()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keysym_rows_classify_modifiers_escape_and_typing() {
        assert_eq!(kind_from_keysyms(&[XK_CONTROL_L, 0]), KeyKind::Control);
        assert_eq!(kind_from_keysyms(&[XK_CONTROL_R]), KeyKind::Control);
        assert_eq!(kind_from_keysyms(&[XK_SHIFT_R, 0]), KeyKind::Shift);
        assert_eq!(kind_from_keysyms(&[XK_ALT_L, XK_META_L]), KeyKind::Alt);
        assert_eq!(kind_from_keysyms(&[XK_SUPER_L]), KeyKind::Super);
        assert_eq!(kind_from_keysyms(&[XK_CAPS_LOCK]), KeyKind::CapsLock);
        assert_eq!(kind_from_keysyms(&[XK_ISO_LEVEL3_SHIFT]), KeyKind::AltGr);
        assert_eq!(kind_from_keysyms(&[XK_ESCAPE]), KeyKind::Escape);
        assert_eq!(kind_from_keysyms(&[XK_LOWER_V, XK_UPPER_V]), KeyKind::Other);
        // An unset first level falls through to the next one.
        assert_eq!(kind_from_keysyms(&[0, XK_CONTROL_L]), KeyKind::Control);
        assert_eq!(kind_from_keysyms(&[]), KeyKind::Other);
    }

    #[test]
    fn modifiers_take_their_mac_codes_and_typing_never_lands_in_the_modifier_range() {
        assert_eq!(key_slot(37, KeyKind::Control), 59);
        assert_eq!(key_slot(105, KeyKind::Control), 59);
        assert_eq!(key_slot(50, KeyKind::Shift), 56);
        assert_eq!(key_slot(64, KeyKind::Alt), 58);
        assert_eq!(key_slot(133, KeyKind::Super), 55);
        assert_eq!(key_slot(66, KeyKind::CapsLock), 57);
        assert_eq!(key_slot(108, KeyKind::AltGr), 61);
        for code in 8..=255u8 {
            for kind in [KeyKind::Other, KeyKind::Escape] {
                let slot = key_slot(code, kind);
                assert!(slot < KEY_STATES);
                assert!(
                    !(54..=63).contains(&slot),
                    "keycode {code} took slot {slot}"
                );
                assert_eq!(
                    crate::cursor_track::sidecar_key_code(slot as u16),
                    crate::cursor_track::TYPED_KEY_CODE
                );
            }
        }
    }

    #[test]
    fn keymap_bits_follow_the_x_layout() {
        let mut keys = [0u8; 32];
        keys[9 / 8] |= 1 << (9 % 8);
        keys[37 / 8] |= 1 << (37 % 8);
        assert!(keymap_bit(&keys, 9));
        assert!(keymap_bit(&keys, 37));
        assert!(!keymap_bit(&keys, 38));
        assert!(!keymap_bit(&keys[..2], 255));
    }

    #[test]
    fn x_buttons_map_onto_the_tracker_order() {
        assert_eq!(tracker_button_index(1), Some(0));
        assert_eq!(tracker_button_index(3), Some(1));
        assert_eq!(tracker_button_index(2), Some(2));
        assert_eq!(tracker_button_index(8), Some(3));
        assert_eq!(tracker_button_index(9), Some(4));
        for wheel in 4..=7 {
            assert_eq!(tracker_button_index(wheel), None);
            assert!(wheel_delta(wheel).is_some());
        }
        assert_eq!(wheel_delta(4), Some((0, 1)));
        assert_eq!(wheel_delta(5), Some((0, -1)));
        assert_eq!(wheel_delta(1), None);
        let mask = KeyButMask::BUTTON1 | KeyButMask::BUTTON3;
        assert_eq!(buttons_from_mask(mask), [true, true, false, false, false]);
    }

    #[test]
    fn cursor_names_map_onto_the_mac_vocabulary() {
        assert_eq!(cursor_type_for_name("xterm"), "textcursor");
        assert_eq!(cursor_type_for_name("text"), "textcursor");
        assert_eq!(cursor_type_for_name("hand2"), "handpointing");
        assert_eq!(cursor_type_for_name("pointer"), "handpointing");
        assert_eq!(cursor_type_for_name("grabbing"), "handgrabbing");
        assert_eq!(cursor_type_for_name("openhand"), "handopen");
        assert_eq!(cursor_type_for_name("crosshair"), "cross");
        assert_eq!(cursor_type_for_name("sb_h_double_arrow"), "resizeleftright");
        assert_eq!(cursor_type_for_name("ns-resize"), "resizeupdown");
        assert_eq!(cursor_type_for_name("left_side"), "resizewest");
        assert_eq!(cursor_type_for_name("not-allowed"), "notallowed");
        assert_eq!(cursor_type_for_name("left_ptr"), "cursor");
        assert_eq!(cursor_type_for_name(""), "cursor");
    }

    #[test]
    fn paste_lets_go_of_held_modifiers_then_presses_ctrl_v() {
        // Alt (64) still held from a talk key; Control (37) also held.
        assert_eq!(
            paste_sequence(&[37, 64], 37, None, 55),
            vec![
                (64, false),
                (37, true),
                (55, true),
                (55, false),
                (37, false)
            ]
        );
        assert_eq!(
            paste_sequence(&[], 37, Some(50), 55),
            vec![
                (37, true),
                (50, true),
                (55, true),
                (55, false),
                (50, false),
                (37, false)
            ]
        );
    }

    #[test]
    fn key_edges_fold_repeats_and_shared_slots() {
        let mut edges = KeyEdges::default();
        // Left Control down, autorepeat, right Control down: one hold.
        assert_eq!(edges.apply(37, KeyKind::Control, true), Some((59, true)));
        assert_eq!(edges.apply(37, KeyKind::Control, true), None);
        assert_eq!(edges.apply(105, KeyKind::Control, true), None);
        // Released only when both are up.
        assert_eq!(edges.apply(37, KeyKind::Control, false), None);
        assert_eq!(edges.apply(105, KeyKind::Control, false), Some((59, false)));
        // A release never seen pressed changes nothing.
        assert_eq!(edges.apply(38, KeyKind::Other, false), None);
        // Rolled-over typing on different keys is two presses.
        assert_eq!(edges.apply(38, KeyKind::Other, true), Some((38, true)));
        assert_eq!(edges.apply(39, KeyKind::Other, true), Some((39, true)));
    }

    #[test]
    fn terminals_are_told_apart_by_wm_class() {
        assert!(is_terminal_class("gnome-terminal-server", "Gnome-terminal"));
        assert!(is_terminal_class("konsole", "konsole"));
        assert!(is_terminal_class("Alacritty", "Alacritty"));
        assert!(!is_terminal_class("navigator", "firefox"));
        assert!(!is_terminal_class("", ""));
    }
}

/// Runs against a real X server only when `CLIPY_X11_TEST_DISPLAY` names one
/// (with `xdotool` installed to drive it); skipped otherwise. Moves the real
/// pointer and presses real keys on that display, so point it at a throwaway
/// Xvfb.
#[cfg(test)]
mod live_tests {
    use super::*;
    use crate::cursor_track::{CursorEvent, CursorTracker};
    use std::process::Command;

    fn live_display() -> Option<String> {
        let display = std::env::var("CLIPY_X11_TEST_DISPLAY").ok()?;
        std::env::set_var("DISPLAY", &display);
        Some(display)
    }

    fn xdotool(args: &[&str]) {
        let status = Command::new("xdotool")
            .args(args)
            .status()
            .expect("xdotool is needed for the live X11 input tests");
        assert!(status.success(), "xdotool {args:?}");
    }

    fn settle() {
        std::thread::sleep(Duration::from_millis(120));
    }

    fn downs(events: &[CursorEvent], button: u8) -> Vec<(i32, i32)> {
        events
            .iter()
            .filter_map(|e| match e {
                CursorEvent::Down {
                    button: b, x, y, ..
                } if *b == button => Some((*x, *y)),
                _ => None,
            })
            .collect()
    }

    fn ups(events: &[CursorEvent], button: u8) -> usize {
        events
            .iter()
            .filter(|e| matches!(e, CursorEvent::Up { button: b, .. } if *b == button))
            .count()
    }

    #[test]
    fn tracker_records_fast_clicks_keys_and_scrolls_at_root_coordinates() {
        let Some(display) = live_display() else {
            return;
        };
        let _x11 = live_x11_test_lock();
        warm_up();
        assert!(monitor().is_some(), "XInput2 raw events on {display}");
        let tracker = CursorTracker::start();
        settle();

        let displays = crate::linux_x11::list_displays().expect("displays");
        // A point inside every display, offset from its origin, so a
        // two-monitor layout proves points on the second one carry its origin.
        let mut expected = Vec::new();
        for d in &displays {
            let (x, y) = (d.x + 50 + d.id as i32 % 7, d.y + 60);
            xdotool(&["mousemove", &x.to_string(), &y.to_string()]);
            settle();
            // Press and release back to back: far shorter than a 16 ms poll.
            xdotool(&["click", "1"]);
            settle();
            expected.push((x, y));
        }
        // A rapid double click.
        xdotool(&["click", "--repeat", "2", "--delay", "1", "1"]);
        settle();
        // A window's offset: a point 10,20 inside the first listed window.
        let window = crate::linux_x11::list_windows()
            .unwrap_or_default()
            .into_iter()
            .find(|w| !w.minimized);
        if let Some(window) = &window {
            xdotool(&["mousemove", "--window", &window.id.to_string(), "10", "20"]);
            settle();
            xdotool(&["click", "3"]);
            settle();
        }
        xdotool(&["click", "4"]);
        xdotool(&["keydown", "Control_L"]);
        settle();
        assert!(crate::cursor_track::current_control_key_active());
        xdotool(&["keyup", "Control_L"]);
        xdotool(&["key", "Escape"]);
        // The tap is over long before this poll, and is still seen.
        assert!(crate::cursor_track::current_escape_key_active());
        xdotool(&["key", "a"]);
        settle();
        let track = tracker.stop();
        let events = track.events;

        let lefts = downs(&events, 1);
        for point in &expected {
            assert!(
                lefts.contains(point),
                "left click at {point:?} in {lefts:?}"
            );
        }
        assert_eq!(lefts.len(), expected.len() + 2, "{lefts:?}");
        assert_eq!(ups(&events, 1), lefts.len());
        if let Some(window) = &window {
            let rights = downs(&events, 2);
            assert_eq!(rights, vec![(window.x + 10, window.y + 20)]);
        }
        assert!(events.iter().any(|e| matches!(
            e,
            CursorEvent::Scroll {
                delta_x: 0,
                delta_y: 1,
                ..
            }
        )));
        let key = |down: bool, code: u16| {
            events.iter().any(|e| match e {
                CursorEvent::KeyDown { key_code, .. } if down => *key_code == code,
                CursorEvent::KeyUp { key_code, .. } if !down => *key_code == code,
                _ => false,
            })
        };
        assert!(key(true, 59) && key(false, 59), "Control as 59");
        // Escape and "a" are typed keys: recorded as 127, never by name.
        assert!(key(true, 127) && key(false, 127), "typed keys as 127");
        let times: Vec<f64> = events.iter().map(CursorEvent::time_ms).collect();
        assert!(
            times.windows(2).all(|w| w[0] <= w[1] + 1.0),
            "events in time order: {times:?}"
        );
        eprintln!(
            "live X11 tracker: {} events on {} display(s), lefts {lefts:?}",
            events.len(),
            displays.len()
        );
    }

    #[test]
    fn pointer_queries_report_root_coordinates() {
        if live_display().is_none() {
            return;
        }
        let _x11 = live_x11_test_lock();
        xdotool(&["mousemove", "321", "234"]);
        settle();
        assert_eq!(
            crate::cursor_track::current_cursor_position(),
            Some((321, 234))
        );
        assert!(current_cursor_type().is_some());
        // Over an xterm the displayed cursor is its I-beam, which XFixes
        // names "xterm" when it comes from a cursor theme (as on every
        // desktop; a bare Xvfb has none unless one is named).
        if std::path::Path::new("/usr/share/icons/Adwaita/cursors").exists() {
            let mut term = Command::new("xterm")
                .env("XCURSOR_THEME", "Adwaita")
                .args(["-geometry", "30x6+40+700", "-title", "clipy-cursor-shape"])
                .args(["-e", "sleep", "20"])
                .spawn()
                .expect("xterm");
            let mut window = None;
            for _ in 0..50 {
                window = crate::linux_x11::list_windows()
                    .unwrap_or_default()
                    .into_iter()
                    .find(|w| w.title == "clipy-cursor-shape");
                if window.is_some() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            let window = window.expect("themed xterm");
            let (x, y) = (window.x + 20, window.y + 20);
            xdotool(&["mousemove", &x.to_string(), &y.to_string()]);
            settle();
            let over_text = current_cursor_type();
            xdotool(&["mousemove", "5", "5"]);
            settle();
            let _ = term.kill();
            let _ = term.wait();
            assert_eq!(over_text.as_deref(), Some("textcursor"));
        }
        xdotool(&["mousedown", "1"]);
        settle();
        assert!(crate::cursor_track::current_primary_button_active());
        xdotool(&["mouseup", "1"]);
        std::thread::sleep(PRESS_LATCH + Duration::from_millis(50));
        assert!(!crate::cursor_track::current_primary_button_active());
        xdotool(&["keydown", "Control_L", "keydown", "Shift_L"]);
        settle();
        let keys = crate::cursor_track::current_pointer_keys();
        assert!(keys.control_shift && !keys.other_key, "{keys:?}");
        xdotool(&["keydown", "t"]);
        settle();
        assert!(crate::cursor_track::current_pointer_keys().other_key);
        xdotool(&["keyup", "t", "keyup", "Shift_L", "keyup", "Control_L"]);
        settle();
        assert_eq!(
            crate::cursor_track::current_pointer_keys(),
            crate::cursor_track::PointerKeys::default()
        );
    }
}
