//! Watches the person's own keyboard and mouse while a run works:
//!
//! - Esc twice within a second stops the run, wherever the person is. Every
//!   press still reaches the app in front: this only looks, it never takes a
//!   key ([`crate::esc_swallow`] does that for Talk, and reports the presses
//!   it takes here, so they count too).
//! - In Drive, the person typing or moving the mouse pauses the run.
//! - "Allow" on the confirm card counts only when the person's own mouse
//!   pressed there. A click sent by a program, the driver included, does not
//!   ([`Watch::person_clicked`]).
//!
//! It exists only while a run does. What tells a real press from a sent one:
//!
//! - macOS: a `CGEventTap`, and the event's source: the hardware state
//!   (`kCGEventSourceStateHIDSystemState`) and no posting process. Needs
//!   Accessibility, which a run needs anyway. Events posted straight to one
//!   process never reach the tap, so they can only be missing, never real.
//! - Windows: low-level hooks, and the injected flags in what they report.
//! - Linux (X11): XInput2 raw events, and the device they came from. Sent
//!   input comes from the XTEST devices. Wayland shows no app the input of
//!   another, so Do is not offered there (`act::supported`).
//!
//! A person using this computer through remote desktop software may only
//! send "sent" input: Esc still stops the run then, but "Allow" is refused.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use parking_lot::Mutex;

/// Two presses of Esc this close together stop a run.
const DOUBLE_ESC: Duration = Duration::from_secs(1);

/// Tells two presses of Esc from one held down. Pure.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct DoubleEsc {
    held: bool,
    last: Option<Instant>,
}

impl DoubleEsc {
    /// One Esc event; true when it is the second press within the time. A
    /// key held down repeats its keyDown: only the first one is a press.
    pub(crate) fn on_key(&mut self, down: bool, now: Instant) -> bool {
        if !down {
            self.held = false;
            return false;
        }
        if std::mem::replace(&mut self.held, true) {
            return false;
        }
        let second = self
            .last
            .is_some_and(|last| now.saturating_duration_since(last) <= DOUBLE_ESC);
        self.last = if second { None } else { Some(now) };
        second
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Signal {
    /// Esc twice.
    Stop,
    /// The person typed or moved the mouse.
    PersonInput,
}

/// Something the platform saw. `x`/`y` are screen coordinates: points on a
/// Mac, pixels elsewhere.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Input {
    Escape { down: bool },
    Key,
    Moved,
    Press { x: f64, y: f64 },
}

/// A real mouse press.
#[derive(Clone, Copy, Debug)]
struct Click {
    at: Instant,
    x: f64,
    y: f64,
}

struct Shared {
    live: AtomicBool,
    installed: AtomicBool,
    failed: AtomicBool,
    /// Also watch the mouse move (Drive only: nothing else needs it).
    movement: bool,
    /// The run is pressing keys itself: an Esc it sends is not the person's.
    run_types: AtomicBool,
    esc: Mutex<DoubleEsc>,
    click: Mutex<Option<Click>>,
    on: Box<dyn Fn(Signal) + Send + Sync>,
}

impl Shared {
    /// `real`: from the person's own keyboard or mouse, not from a program.
    fn input(&self, input: Input, real: bool, now: Instant) {
        if !self.live.load(Ordering::SeqCst) {
            return;
        }
        match input {
            Input::Escape { down } => {
                // Remote desktop input counts too: stopping is the safe side.
                // Only the run's own keys are left out.
                if !real && self.run_types.load(Ordering::SeqCst) {
                    return;
                }
                if self.esc.lock().on_key(down, now) {
                    (self.on)(Signal::Stop);
                } else if real && down {
                    (self.on)(Signal::PersonInput);
                }
            }
            Input::Key | Input::Moved => {
                if real {
                    (self.on)(Signal::PersonInput);
                }
            }
            Input::Press { x, y } => {
                if real {
                    *self.click.lock() = Some(Click { at: now, x, y });
                    (self.on)(Signal::PersonInput);
                }
            }
        }
    }
}

/// The watch of the run in progress, for [`escape_taken`].
static CURRENT: Mutex<Option<Weak<Shared>>> = parking_lot::const_mutex(None);

/// `esc_swallow` took an Esc event no other app will see.
pub(crate) fn escape_taken(down: bool) {
    // Linux: raw events show it to the watch as well.
    if cfg!(target_os = "linux") {
        return;
    }
    let current = CURRENT.lock().as_ref().and_then(Weak::upgrade);
    if let Some(shared) = current {
        shared.input(Input::Escape { down }, true, Instant::now());
    }
}

/// Watches while it is alive.
pub(crate) struct Watch {
    shared: Arc<Shared>,
}

impl Watch {
    /// `on` runs on the watching thread and must return at once.
    pub(crate) fn start(movement: bool, on: impl Fn(Signal) + Send + Sync + 'static) -> Self {
        let shared = Arc::new(Shared {
            live: AtomicBool::new(true),
            installed: AtomicBool::new(false),
            failed: AtomicBool::new(false),
            movement,
            run_types: AtomicBool::new(false),
            esc: Mutex::new(DoubleEsc::default()),
            click: Mutex::new(None),
            on: Box::new(on),
        });
        *CURRENT.lock() = Some(Arc::downgrade(&shared));
        let thread_shared = shared.clone();
        let spawned = std::thread::Builder::new().name("clipy-act-watch".into()).spawn(move || {
            if let Err(error) = backend::run(&thread_shared) {
                tracing::warn!("Do: the stop key cannot be watched: {error:#}");
            }
            thread_shared.installed.store(false, Ordering::SeqCst);
            thread_shared.failed.store(true, Ordering::SeqCst);
        });
        if spawned.is_err() {
            shared.failed.store(true, Ordering::SeqCst);
        }
        Self { shared }
    }

    /// Waits until the watch is in place. A run never starts without it:
    /// Esc must always be able to stop it.
    pub(crate) async fn ready(&self) -> bool {
        for _ in 0..200 {
            if self.shared.installed.load(Ordering::SeqCst) {
                return true;
            }
            if self.shared.failed.load(Ordering::SeqCst) {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        false
    }

    /// Still watching. False once the platform took the watch away.
    pub(crate) fn alive(&self) -> bool {
        self.shared.installed.load(Ordering::SeqCst)
    }

    /// The run is about to press keys, or is done with it.
    pub(crate) fn run_types(&self, typing: bool) {
        self.shared.run_types.store(typing, Ordering::SeqCst);
    }

    /// The person's own mouse pressed inside `rect` (x, y, w, h) after
    /// `since`, and just now.
    pub(crate) fn person_clicked(&self, rect: (f64, f64, f64, f64), since: Instant) -> bool {
        const JUST_NOW: Duration = Duration::from_secs(3);
        let (x, y, w, h) = rect;
        self.shared.click.lock().take().is_some_and(|click| {
            click.at >= since
                && click.at.elapsed() <= JUST_NOW
                && click.x >= x
                && click.x < x + w
                && click.y >= y
                && click.y < y + h
        })
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        // The watching thread sees this on its next turn and takes the
        // filter down.
        self.shared.live.store(false, Ordering::SeqCst);
    }
}

// ---------- macOS: an event tap that lets everything through ----------

#[cfg(target_os = "macos")]
mod backend {
    use super::*;
    use std::ffi::c_void;
    use std::sync::atomic::AtomicPtr;

    const K_CG_SESSION_EVENT_TAP: u32 = 1;
    const K_CG_HEAD_INSERT_EVENT_TAP: u32 = 0;
    // The same kind of tap as `esc_swallow`: it needs Accessibility only. A
    // listen-only keyboard tap would ask for Input Monitoring as well.
    const K_CG_EVENT_TAP_OPTION_DEFAULT: u32 = 0;
    const LEFT_MOUSE_DOWN: u32 = 1;
    const RIGHT_MOUSE_DOWN: u32 = 3;
    const MOUSE_MOVED: u32 = 5;
    const LEFT_MOUSE_DRAGGED: u32 = 6;
    const KEY_DOWN: u32 = 10;
    const KEY_UP: u32 = 11;
    const TAP_DISABLED_BY_TIMEOUT: u32 = 0xFFFF_FFFE;
    const TAP_DISABLED_BY_USER_INPUT: u32 = 0xFFFF_FFFF;
    const FIELD_KEYCODE: i32 = 9;
    /// kCGEventSourceUnixProcessID: who posted it, 0 for hardware.
    const FIELD_SOURCE_PID: i32 = 41;
    /// kCGEventSourceStateID.
    const FIELD_SOURCE_STATE: i32 = 45;
    /// kCGEventSourceStateHIDSystemState.
    const HID_STATE: i64 = 1;
    const ESCAPE: i64 = 0x35;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGPoint {
        x: f64,
        y: f64,
    }

    type TapCallback = unsafe extern "C" fn(
        proxy: *mut c_void,
        event_type: u32,
        event: *mut c_void,
        user_info: *mut c_void,
    ) -> *mut c_void;

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGEventTapCreate(
            tap: u32,
            place: u32,
            options: u32,
            events_of_interest: u64,
            callback: TapCallback,
            user_info: *mut c_void,
        ) -> *mut c_void;
        fn CGEventTapEnable(tap: *mut c_void, enable: bool);
        fn CGEventGetIntegerValueField(event: *mut c_void, field: i32) -> i64;
        fn CGEventGetLocation(event: *mut c_void) -> CGPoint;
    }

    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXIsProcessTrusted() -> bool;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        static kCFRunLoopDefaultMode: *const c_void;
        fn CFMachPortCreateRunLoopSource(
            allocator: *mut c_void,
            port: *mut c_void,
            order: isize,
        ) -> *mut c_void;
        fn CFMachPortInvalidate(port: *mut c_void);
        fn CFRunLoopGetCurrent() -> *mut c_void;
        fn CFRunLoopAddSource(run_loop: *mut c_void, source: *mut c_void, mode: *const c_void);
        fn CFRunLoopRemoveSource(run_loop: *mut c_void, source: *mut c_void, mode: *const c_void);
        fn CFRunLoopRunInMode(mode: *const c_void, seconds: f64, return_after_source_handled: bool) -> i32;
        fn CFRelease(cf: *const c_void);
    }

    /// Owned by the watching thread, the only one the callback runs on.
    struct Context {
        shared: Arc<Shared>,
        tap: AtomicPtr<c_void>,
    }

    /// Always returns the event: nothing is ever taken from the app in front.
    unsafe extern "C" fn callback(
        _proxy: *mut c_void,
        event_type: u32,
        event: *mut c_void,
        user_info: *mut c_void,
    ) -> *mut c_void {
        // SAFETY: `user_info` is the thread's `Context`, alive while the tap is.
        let context = unsafe { &*(user_info as *const Context) };
        if matches!(event_type, TAP_DISABLED_BY_TIMEOUT | TAP_DISABLED_BY_USER_INPUT) {
            let tap = context.tap.load(Ordering::SeqCst);
            if !tap.is_null() {
                unsafe { CGEventTapEnable(tap, true) };
            }
            return event;
        }
        if event.is_null() {
            return event;
        }
        let field = |field| unsafe { CGEventGetIntegerValueField(event, field) };
        let real = field(FIELD_SOURCE_PID) == 0 && field(FIELD_SOURCE_STATE) == HID_STATE;
        let input = match event_type {
            KEY_DOWN | KEY_UP if field(FIELD_KEYCODE) == ESCAPE => Some(Input::Escape {
                down: event_type == KEY_DOWN,
            }),
            KEY_DOWN => Some(Input::Key),
            LEFT_MOUSE_DOWN | RIGHT_MOUSE_DOWN => {
                let at = unsafe { CGEventGetLocation(event) };
                Some(Input::Press { x: at.x, y: at.y })
            }
            MOUSE_MOVED | LEFT_MOUSE_DRAGGED => Some(Input::Moved),
            _ => None,
        };
        if let Some(input) = input {
            context.shared.input(input, real, Instant::now());
        }
        event
    }

    pub(super) fn run(shared: &Arc<Shared>) -> anyhow::Result<()> {
        if !unsafe { AXIsProcessTrusted() } {
            anyhow::bail!("no Accessibility access");
        }
        let context = Box::new(Context {
            shared: shared.clone(),
            tap: AtomicPtr::new(std::ptr::null_mut()),
        });
        let context_ptr = &*context as *const Context as *mut c_void;
        let mut mask =
            (1u64 << KEY_DOWN) | (1u64 << KEY_UP) | (1u64 << LEFT_MOUSE_DOWN) | (1u64 << RIGHT_MOUSE_DOWN);
        if shared.movement {
            mask |= (1u64 << MOUSE_MOVED) | (1u64 << LEFT_MOUSE_DRAGGED);
        }
        // SAFETY: plain CoreGraphics/CoreFoundation calls; every object made
        // here is released below, after the tap is invalidated, and the
        // context outlives the tap.
        unsafe {
            let tap = CGEventTapCreate(
                K_CG_SESSION_EVENT_TAP,
                K_CG_HEAD_INSERT_EVENT_TAP,
                K_CG_EVENT_TAP_OPTION_DEFAULT,
                mask,
                callback,
                context_ptr,
            );
            if tap.is_null() {
                anyhow::bail!("event tap refused");
            }
            let source = CFMachPortCreateRunLoopSource(std::ptr::null_mut(), tap, 0);
            let run_loop = CFRunLoopGetCurrent();
            if source.is_null() || run_loop.is_null() {
                CFMachPortInvalidate(tap);
                if !source.is_null() {
                    CFRelease(source);
                }
                CFRelease(tap);
                anyhow::bail!("no run loop source");
            }
            context.tap.store(tap, Ordering::SeqCst);
            CFRunLoopAddSource(run_loop, source, kCFRunLoopDefaultMode);
            CGEventTapEnable(tap, true);
            shared.installed.store(true, Ordering::SeqCst);

            while shared.live.load(Ordering::SeqCst) {
                CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.05, false);
            }

            CGEventTapEnable(tap, false);
            context.tap.store(std::ptr::null_mut(), Ordering::SeqCst);
            CFRunLoopRemoveSource(run_loop, source, kCFRunLoopDefaultMode);
            CFMachPortInvalidate(tap);
            CFRelease(source);
            CFRelease(tap);
        }
        drop(context);
        Ok(())
    }
}

// ---------- Windows: low-level hooks that let everything through ----------

#[cfg(target_os = "windows")]
mod backend {
    use super::*;
    use anyhow::Context as _;
    use std::cell::RefCell;
    use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, DispatchMessageW, GetMessageW, KillTimer, SetTimer, SetWindowsHookExW,
        TranslateMessage, UnhookWindowsHookEx, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT, MSG, MSLLHOOKSTRUCT,
        WH_KEYBOARD_LL, WH_MOUSE_LL, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_RBUTTONDOWN,
        WM_SYSKEYDOWN,
    };

    const VK_ESCAPE: u32 = 0x1B;
    /// LLKHF_INJECTED and LLKHF_LOWER_IL_INJECTED.
    const KEY_INJECTED: u32 = 0x10 | 0x02;
    /// LLMHF_INJECTED and LLMHF_LOWER_IL_INJECTED.
    const MOUSE_INJECTED: u32 = 0x01 | 0x02;

    thread_local! {
        /// Low-level hooks run on the thread that installed them.
        static CURRENT: RefCell<Option<Arc<Shared>>> = const { RefCell::new(None) };
    }

    fn report(input: Input, real: bool) {
        CURRENT.with(|current| {
            if let Some(shared) = current.borrow().as_ref() {
                shared.input(input, real, Instant::now());
            }
        });
    }

    unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32 && lparam.0 != 0 {
            // SAFETY: for HC_ACTION, lParam points at a KBDLLHOOKSTRUCT.
            let info = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
            let down = matches!(wparam.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
            let real = info.flags.0 & KEY_INJECTED == 0;
            if info.vkCode == VK_ESCAPE {
                report(Input::Escape { down }, real);
            } else if down {
                report(Input::Key, real);
            }
        }
        unsafe { CallNextHookEx(HHOOK::default(), code, wparam, lparam) }
    }

    unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32 && lparam.0 != 0 {
            // SAFETY: for HC_ACTION, lParam points at an MSLLHOOKSTRUCT.
            let info = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
            let real = info.flags & MOUSE_INJECTED == 0;
            match wparam.0 as u32 {
                WM_LBUTTONDOWN | WM_RBUTTONDOWN => report(
                    Input::Press {
                        x: f64::from(info.pt.x),
                        y: f64::from(info.pt.y),
                    },
                    real,
                ),
                WM_MOUSEMOVE => {
                    let wanted = CURRENT
                        .with(|current| current.borrow().as_ref().is_some_and(|shared| shared.movement));
                    if wanted {
                        report(Input::Moved, real);
                    }
                }
                _ => {}
            }
        }
        unsafe { CallNextHookEx(HHOOK::default(), code, wparam, lparam) }
    }

    pub(super) fn run(shared: &Arc<Shared>) -> anyhow::Result<()> {
        CURRENT.with(|current| *current.borrow_mut() = Some(shared.clone()));
        // SAFETY: plain Win32 calls; the hooks and timer belong to this
        // thread and are removed before it ends.
        let result = unsafe { hooks(shared) };
        CURRENT.with(|current| *current.borrow_mut() = None);
        result
    }

    unsafe fn hooks(shared: &Arc<Shared>) -> anyhow::Result<()> {
        unsafe {
            let module = HINSTANCE(GetModuleHandleW(None).context("module handle")?.0);
            let keyboard = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), module, 0)
                .context("keyboard hook")?;
            let mouse = match SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), module, 0) {
                Ok(mouse) => mouse,
                Err(error) => {
                    let _ = UnhookWindowsHookEx(keyboard);
                    return Err(error).context("mouse hook");
                }
            };
            // A thread timer, so the loop below wakes to see when it is done.
            let timer = SetTimer(HWND::default(), 0, 50, None);
            shared.installed.store(true, Ordering::SeqCst);
            let mut msg = MSG::default();
            // The hooks are called from inside GetMessageW.
            while shared.live.load(Ordering::SeqCst) {
                if GetMessageW(&mut msg, HWND::default(), 0, 0).0 <= 0 {
                    break;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let _ = UnhookWindowsHookEx(mouse);
            let _ = UnhookWindowsHookEx(keyboard);
            if timer != 0 {
                let _ = KillTimer(HWND::default(), timer);
            }
        }
        Ok(())
    }
}

// ---------- Linux (X11): raw events and the device they came from ----------

#[cfg(target_os = "linux")]
mod backend {
    use super::*;
    use anyhow::Context as _;
    use std::os::fd::AsRawFd;
    use x11rb::connection::Connection;
    use x11rb::protocol::xinput::{self, ConnectionExt as _, XIEventMask};
    use x11rb::protocol::xproto::ConnectionExt as _;
    use x11rb::protocol::Event;

    const TICK_MS: i32 = 50;
    /// XIAllDevices, in a device query.
    const ALL_DEVICES: u16 = 0;
    /// XIAllMasterDevices: one event per press, whichever device sent it.
    const ALL_MASTERS: u16 = 1;

    /// The devices input sent by programs comes from.
    fn sending_devices(conn: &impl Connection) -> anyhow::Result<Vec<u16>> {
        Ok(conn
            .xinput_xi_query_device(ALL_DEVICES)?
            .reply()?
            .infos
            .iter()
            .filter(|device| String::from_utf8_lossy(&device.name).contains("XTEST"))
            .map(|device| device.deviceid)
            .collect())
    }

    pub(super) fn run(shared: &Arc<Shared>) -> anyhow::Result<()> {
        let (conn, screen) = crate::linux_x11::connect()?;
        let root = conn.setup().roots[screen].root;
        let version = conn.xinput_xi_query_version(2, 2)?.reply()?;
        // The sending device is reported since XInput 2.1.
        if (version.major_version, version.minor_version) < (2, 1) {
            anyhow::bail!("XInput {}.{}", version.major_version, version.minor_version);
        }
        let mut escape = crate::esc_swallow::x11_escape_keycodes(&conn)?;
        if escape.is_empty() {
            anyhow::bail!("no keycode types Esc");
        }
        let mut sending = sending_devices(&conn)?;
        let mut mask = XIEventMask::RAW_KEY_PRESS | XIEventMask::RAW_KEY_RELEASE | XIEventMask::RAW_BUTTON_PRESS;
        if shared.movement {
            mask = mask | XIEventMask::RAW_MOTION;
        }
        conn.xinput_xi_select_events(
            root,
            &[
                xinput::EventMask { deviceid: ALL_MASTERS, mask: vec![mask] },
                xinput::EventMask { deviceid: ALL_DEVICES, mask: vec![XIEventMask::HIERARCHY] },
            ],
        )?
        .check()
        .context("select raw input")?;
        // The UI tests drive the app with XTest, the only input a virtual
        // display has. Not in a release build.
        #[cfg(feature = "act-fake")]
        if std::env::var_os("CLIPY_ACT_TRUST_SENT_INPUT").is_some() {
            sending.clear();
        }
        shared.installed.store(true, Ordering::SeqCst);

        let real = |sending: &[u16], source: u16| !sending.contains(&source);
        while shared.live.load(Ordering::SeqCst) {
            let Some(event) = conn.poll_for_event()? else {
                let mut fd = libc::pollfd {
                    fd: conn.stream().as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                };
                // SAFETY: one valid pollfd, on a socket the connection keeps open.
                unsafe { libc::poll(&mut fd, 1, TICK_MS) };
                continue;
            };
            let now = Instant::now();
            match event {
                Event::XinputRawKeyPress(e) => {
                    let input = if escape.iter().any(|code| u32::from(*code) == e.detail) {
                        Input::Escape { down: true }
                    } else {
                        Input::Key
                    };
                    shared.input(input, real(&sending, e.sourceid), now);
                }
                Event::XinputRawKeyRelease(e) => {
                    if escape.iter().any(|code| u32::from(*code) == e.detail) {
                        shared.input(Input::Escape { down: false }, real(&sending, e.sourceid), now);
                    }
                }
                // Raw events carry no position: ask for it now.
                Event::XinputRawButtonPress(e) if matches!(e.detail, 1 | 3) => {
                    let at = conn.query_pointer(root)?.reply()?;
                    shared.input(
                        Input::Press {
                            x: f64::from(at.root_x),
                            y: f64::from(at.root_y),
                        },
                        real(&sending, e.sourceid),
                        now,
                    );
                }
                Event::XinputRawMotion(e) => {
                    shared.input(Input::Moved, real(&sending, e.sourceid), now);
                }
                // A keyboard or mouse came or went.
                Event::XinputHierarchy(_) => {
                    #[cfg(feature = "act-fake")]
                    if std::env::var_os("CLIPY_ACT_TRUST_SENT_INPUT").is_some() {
                        continue;
                    }
                    sending = sending_devices(&conn)?;
                }
                Event::MappingNotify(_) => {
                    if let Ok(fresh) = crate::esc_swallow::x11_escape_keycodes(&conn) {
                        if !fresh.is_empty() {
                            escape = fresh;
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
mod backend {
    use super::*;

    pub(super) fn run(_shared: &Arc<Shared>) -> anyhow::Result<()> {
        anyhow::bail!("not supported on this platform")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn two_presses_within_a_second_stop() {
        let start = Instant::now();
        let mut esc = DoubleEsc::default();
        assert!(!esc.on_key(true, start));
        assert!(!esc.on_key(false, start + ms(60)));
        assert!(esc.on_key(true, start + ms(400)));
        assert!(!esc.on_key(false, start + ms(450)));
        // A third press starts over, it does not stop twice.
        assert!(!esc.on_key(true, start + ms(600)));
    }

    #[test]
    fn two_slow_presses_do_not() {
        let start = Instant::now();
        let mut esc = DoubleEsc::default();
        assert!(!esc.on_key(true, start));
        assert!(!esc.on_key(false, start + ms(60)));
        assert!(!esc.on_key(true, start + ms(1_200)));
        assert!(!esc.on_key(false, start + ms(1_260)));
        // The second one is the first of a new pair.
        assert!(esc.on_key(true, start + ms(1_700)));
    }

    #[test]
    fn holding_esc_is_one_press() {
        let start = Instant::now();
        let mut esc = DoubleEsc::default();
        assert!(!esc.on_key(true, start));
        for n in 1..10 {
            assert!(!esc.on_key(true, start + ms(n * 40)), "autorepeat");
        }
        assert!(!esc.on_key(false, start + ms(500)));
    }

    fn shared(seen: &Arc<Mutex<Vec<Signal>>>) -> Shared {
        let seen = seen.clone();
        Shared {
            live: AtomicBool::new(true),
            installed: AtomicBool::new(true),
            failed: AtomicBool::new(false),
            movement: true,
            run_types: AtomicBool::new(false),
            esc: Mutex::new(DoubleEsc::default()),
            click: Mutex::new(None),
            on: Box::new(move |signal| seen.lock().push(signal)),
        }
    }

    #[test]
    fn only_the_persons_own_input_pauses() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let shared = shared(&seen);
        let now = Instant::now();
        shared.input(Input::Moved, false, now);
        shared.input(Input::Key, false, now);
        shared.input(Input::Press { x: 1.0, y: 1.0 }, false, now);
        assert!(seen.lock().is_empty(), "the driver's own input");
        shared.input(Input::Moved, true, now);
        shared.input(Input::Key, true, now);
        assert_eq!(*seen.lock(), [Signal::PersonInput; 2]);
    }

    #[test]
    fn esc_sent_by_the_run_does_not_stop_it() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let shared = shared(&seen);
        let now = Instant::now();
        let twice = |real| {
            for n in 0..2 {
                shared.input(Input::Escape { down: true }, real, now + ms(n * 200));
                shared.input(Input::Escape { down: false }, real, now + ms(n * 200 + 50));
            }
        };
        shared.run_types.store(true, Ordering::SeqCst);
        twice(false);
        assert!(seen.lock().is_empty());
        // The person's own Esc does, also while the run types.
        twice(true);
        assert_eq!(seen.lock().last(), Some(&Signal::Stop));
        // And so does one from remote desktop software when it does not.
        seen.lock().clear();
        shared.run_types.store(false, Ordering::SeqCst);
        twice(false);
        assert_eq!(*seen.lock(), [Signal::Stop]);
    }

    #[test]
    fn allow_needs_a_real_press_on_the_card() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let watch = Watch { shared: Arc::new(shared(&seen)) };
        let shown = Instant::now();
        let card = (100.0, 100.0, 300.0, 200.0);
        assert!(!watch.person_clicked(card, shown), "no press at all");
        watch.shared.input(Input::Press { x: 200.0, y: 200.0 }, false, Instant::now());
        assert!(!watch.person_clicked(card, shown), "sent by a program");
        watch.shared.input(Input::Press { x: 50.0, y: 200.0 }, true, Instant::now());
        assert!(!watch.person_clicked(card, shown), "beside the card");
        watch.shared.input(Input::Press { x: 200.0, y: 200.0 }, true, Instant::now());
        assert!(!watch.person_clicked(card, Instant::now() + ms(5)), "before the card was up");
        watch.shared.input(Input::Press { x: 200.0, y: 200.0 }, true, Instant::now());
        assert!(watch.person_clicked(card, shown));
        assert!(!watch.person_clicked(card, shown), "one press answers once");
    }

    /// Live (`CLIPY_X11_TEST_DISPLAY` set): Esc twice is seen, both presses
    /// still reach the focused window, and a press sent through XTest does
    /// not count as the person's.
    #[cfg(target_os = "linux")]
    #[test]
    fn x11_esc_twice_is_seen_and_still_reaches_the_app() {
        use x11rb::connection::Connection;
        use x11rb::protocol::xproto::{
            ConnectionExt as _, CreateWindowAux, EventMask, InputFocus, WindowClass, BUTTON_PRESS_EVENT,
            BUTTON_RELEASE_EVENT, KEY_PRESS_EVENT, KEY_RELEASE_EVENT,
        };
        use x11rb::protocol::xtest::ConnectionExt as _;
        use x11rb::protocol::Event;

        let Ok(display) = std::env::var("CLIPY_X11_TEST_DISPLAY") else {
            return;
        };
        std::env::set_var("DISPLAY", display);
        let _x11 = crate::cursor_track::linux_input::live_x11_test_lock();
        let (app, screen) = x11rb::connect(None).unwrap();
        let root = app.setup().roots[screen].root;
        let window = app.generate_id().unwrap();
        app.create_window(
            x11rb::COPY_DEPTH_FROM_PARENT,
            window,
            root,
            0,
            0,
            100,
            100,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &CreateWindowAux::new().event_mask(EventMask::KEY_PRESS),
        )
        .unwrap();
        app.map_window(window).unwrap();
        app.flush().unwrap();
        std::thread::sleep(ms(150));
        app.set_input_focus(InputFocus::POINTER_ROOT, window, x11rb::CURRENT_TIME).unwrap();
        app.flush().unwrap();

        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = seen.clone();
        let watch = Watch::start(false, move |signal| sink.lock().push(signal));
        let ready = (0..200).any(|_| {
            std::thread::sleep(ms(10));
            watch.alive()
        });
        assert!(ready);
        let esc = crate::esc_swallow::x11_escape_keycodes(&app).unwrap()[0];
        let send = |kind: u8, detail: u8| {
            app.xtest_fake_input(kind, detail, 0, root, 0, 0, 0).unwrap();
            app.flush().unwrap();
            std::thread::sleep(ms(40));
        };
        for _ in 0..2 {
            send(KEY_PRESS_EVENT, esc);
            send(KEY_RELEASE_EVENT, esc);
        }
        send(BUTTON_PRESS_EVENT, 1);
        send(BUTTON_RELEASE_EVENT, 1);
        std::thread::sleep(ms(200));
        assert_eq!(*seen.lock(), [Signal::Stop]);
        let mut reached = 0;
        while let Some(event) = app.poll_for_event().unwrap() {
            if matches!(event, Event::KeyPress(e) if e.detail == esc) {
                reached += 1;
            }
        }
        assert_eq!(reached, 2, "the app in front got both presses");
        assert!(
            !watch.person_clicked((-1.0, -1.0, 100_000.0, 100_000.0), Instant::now() - ms(2_000)),
            "a click sent through XTest is not the person's"
        );
    }
}
