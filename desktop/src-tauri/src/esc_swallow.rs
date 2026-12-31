//! Takes Esc for Clipy while something of Clipy's is listening for it, so
//! the app in front never sees it.
//!
//! Talk (`talk.rs`) and the window picker (`commands.rs`) poll the keyboard
//! to notice Esc. Polling only observes the key, so the same press also
//! reached whatever app had focus: in Claude Code or the Claude app, Esc
//! interrupts the running turn, so throwing away a dictation also stopped
//! the work the user was dictating into (reported 2026-12-07).
//!
//! An [`EscSwallow`] exists for exactly as long as Clipy wants Esc: a Talk
//! take from its start until it pastes or is thrown away, the window picker
//! while it is open. Creating one starts a small thread that installs the
//! platform's filter; dropping it removes the filter. At every other time
//! nothing of this module touches the keyboard.
//!
//! - macOS: an active `CGEventTap` at the session level that drops keyDown
//!   and keyUp of Esc (keycode 0x35) and passes every other event unchanged.
//!   It is created only when Clipy already has Accessibility access (what
//!   Talk's paste needs), so it never asks for a permission.
//! - Windows: a `WH_KEYBOARD_LL` hook that drops `VK_ESCAPE` and passes every
//!   other key at once. It lives on its own thread, which does nothing but
//!   pump the hook's messages, so it never holds up anyone's typing.
//! - Linux (X11): a passive grab of the Esc key on the root window. The X
//!   server then sends Esc to Clipy instead of the focused window. Wayland
//!   gives apps no way to do that, so nothing changes there (Talk is off on
//!   Wayland anyway).
//!
//! Whatever filter cannot be set up (no Accessibility, a hook or grab the
//! system refuses) is logged and the caller keeps its old polling: Esc then
//! still works for Clipy and reaches the app as before. This never stops a
//! take from starting.
//!
//! The filter also reports what it took ([`EscSwallow::escape`]), because a
//! key the filter swallowed may not show up in the polled key state (on
//! Windows it never does: `GetAsyncKeyState` does not see a key a low-level
//! hook dropped).
//!
//! The same filter can take Space instead of Esc ([`SwallowKey::Space`],
//! [`EscSwallow::start_key`]): Talk holds one while a talk key is down on
//! its own, so talk key + Space starts or ends a hands-free take without the
//! app in front typing a space or running its own shortcut. Mac and Windows
//! only: on X11 a grab of Space would take the whole keyboard until Space is
//! let go (see `talk.rs`, `keep_space_filter`).
//!
//! No stuck keys: a keyUp is swallowed only when its keyDown was, and a press
//! that was already down when the filter started is let through whole. When
//! the filter is removed while a swallowed Esc is still held, it stays until
//! that key is let go (at most [`DRAIN_MAX`]), so the app never gets an Esc
//! keyUp it did not see go down, or the other way round.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// How long a removed filter waits for a swallowed Esc that is still held
/// to be let go, so its keyUp is swallowed too. Past this the filter goes
/// anyway and the app gets a lone keyUp, which apps ignore.
pub(crate) const DRAIN_MAX: Duration = Duration::from_secs(3);

/// What the filter knows about the Esc key. Pure, tested on every platform.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Gate {
    /// The owner still wants Esc.
    live: bool,
    /// Esc is down and its keyDown was swallowed.
    held_swallowed: bool,
    /// Esc is down and its keyDown went through (it was pressed before the
    /// filter went live, or after it stopped).
    held_passed: bool,
    /// A press was swallowed since the owner last asked.
    pressed: bool,
}

impl Gate {
    /// A live gate. `already_down`: Esc is held right now, so that press is
    /// the app's and its repeats and keyUp go through.
    pub(crate) fn new(already_down: bool) -> Self {
        Self {
            live: true,
            held_passed: already_down,
            ..Self::default()
        }
    }

    /// One Esc event; true to swallow it. Autorepeat keyDowns are read as
    /// keyDowns of a key already held.
    pub(crate) fn on_key(&mut self, down: bool) -> bool {
        if down {
            if self.held_swallowed {
                // A repeat of a press the app never saw.
                return true;
            }
            if self.held_passed {
                // A repeat of a press the app saw go down.
                return false;
            }
            if self.live {
                self.held_swallowed = true;
                self.pressed = true;
                true
            } else {
                self.held_passed = true;
                false
            }
        } else if self.held_swallowed {
            self.held_swallowed = false;
            true
        } else {
            self.held_passed = false;
            false
        }
    }

    /// Esc as the owner should see it: held now through the filter, or
    /// pressed since it last asked (a tap shorter than its poll).
    pub(crate) fn escape(&mut self) -> bool {
        std::mem::take(&mut self.pressed) || self.held_swallowed
    }

    /// The owner no longer wants Esc: new presses go through.
    pub(crate) fn finish(&mut self) {
        self.live = false;
        self.pressed = false;
    }

    pub(crate) fn is_live(&self) -> bool {
        self.live
    }

    /// The filter can go without leaving the app half a key press.
    pub(crate) fn removable(&self) -> bool {
        !self.live && !self.held_swallowed
    }
}

/// The key a filter takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SwallowKey {
    /// Esc, while a take or the window picker listens for it.
    Escape,
    /// Space, while a talk key is held on its own: talk key + Space starts
    /// or ends a hands-free take (`talk.rs`), and the app in front must not
    /// type a space or run its own Ctrl+Space, Option+Space shortcut.
    Space,
}

impl SwallowKey {
    /// macOS virtual keycode.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    fn mac_keycode(self) -> i64 {
        match self {
            Self::Escape => 0x35,
            Self::Space => 0x31,
        }
    }

    /// Windows virtual-key code.
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    fn vk(self) -> u16 {
        match self {
            Self::Escape => 0x1B,
            Self::Space => 0x20,
        }
    }

    /// X11 keysym.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    fn keysym(self) -> u32 {
        match self {
            Self::Escape => 0xff1b,
            Self::Space => 0x0020,
        }
    }
}

/// Shared by the owner and the filter's thread.
struct Shared {
    key: SwallowKey,
    gate: parking_lot::Mutex<Gate>,
    /// The filter is installed and swallowing.
    installed: AtomicBool,
    what: &'static str,
}

impl Shared {
    fn on_key(&self, down: bool) -> bool {
        let swallow = self.gate.lock().on_key(down);
        // A press taken here never reaches the watch a run of Do keeps on
        // Esc (`act::watch`), so a run is told: twice still stops it.
        if swallow && self.key == SwallowKey::Escape {
            crate::act::watch::escape_taken(down);
        }
        swallow
    }

    /// Whether the filter's thread should take the filter down: the owner is
    /// done and no swallowed press is waiting for its keyUp, or it waited
    /// [`DRAIN_MAX`] for one. `finished_at` is set the first time the owner
    /// is seen to be done.
    #[cfg_attr(not(any(target_os = "macos", target_os = "windows", target_os = "linux")), allow(dead_code))]
    fn should_remove(&self, finished_at: &mut Option<std::time::Instant>) -> bool {
        let gate = *self.gate.lock();
        if gate.is_live() {
            return false;
        }
        if gate.removable() {
            return true;
        }
        let since = *finished_at.get_or_insert_with(std::time::Instant::now);
        since.elapsed() >= DRAIN_MAX
    }
}

/// Esc belongs to Clipy while this is alive. See the module docs.
pub(crate) struct EscSwallow {
    shared: Arc<Shared>,
}

impl EscSwallow {
    /// Starts taking Esc. Never blocks and never fails: the filter is set up
    /// on its own thread, and a filter that cannot be set up is logged and
    /// leaves Esc as it was. `what` names the owner in the log.
    pub(crate) fn start(what: &'static str) -> Self {
        Self::start_key(what, SwallowKey::Escape)
    }

    /// Starts taking `key` instead of Esc. Same rules as [`Self::start`].
    pub(crate) fn start_key(what: &'static str, key: SwallowKey) -> Self {
        let shared = Arc::new(Shared {
            key,
            gate: parking_lot::Mutex::new(Gate::new(false)),
            installed: AtomicBool::new(false),
            what,
        });
        let thread_shared = shared.clone();
        if let Err(err) = std::thread::Builder::new()
            .name("clipy-key-filter".to_string())
            .spawn(move || backend::run(thread_shared))
        {
            tracing::warn!(what, ?key, "key filter thread did not start: {err}");
        }
        Self { shared }
    }

    /// Esc pressed since the last call, or held now, as the filter saw it.
    /// Callers combine this with their own polled key state.
    pub(crate) fn escape(&self) -> bool {
        self.pressed()
    }

    /// The filter's key pressed since the last call, or held now, as the
    /// filter saw it (a key it swallowed may not show in the polled state).
    pub(crate) fn pressed(&self) -> bool {
        self.shared.gate.lock().escape()
    }

    /// Whether the filter is in place (for tests and logs).
    #[allow(dead_code)]
    pub(crate) fn installed(&self) -> bool {
        self.shared.installed.load(Ordering::SeqCst)
    }
}

impl Drop for EscSwallow {
    fn drop(&mut self) {
        // The filter's thread sees this on its next turn (within about 50
        // ms) and removes the filter; new presses already go through.
        self.shared.gate.lock().finish();
    }
}

// ---------- macOS: an active event tap ----------

#[cfg(target_os = "macos")]
mod backend {
    use super::*;
    use std::ffi::c_void;
    use std::sync::atomic::AtomicPtr;

    const K_CG_SESSION_EVENT_TAP: u32 = 1;
    const K_CG_HEAD_INSERT_EVENT_TAP: u32 = 0;
    /// kCGEventTapOptionDefault: an active filter, not listen-only.
    const K_CG_EVENT_TAP_OPTION_DEFAULT: u32 = 0;
    const K_CG_EVENT_KEY_DOWN: u32 = 10;
    const K_CG_EVENT_KEY_UP: u32 = 11;
    const K_CG_EVENT_TAP_DISABLED_BY_TIMEOUT: u32 = 0xFFFF_FFFE;
    const K_CG_EVENT_TAP_DISABLED_BY_USER_INPUT: u32 = 0xFFFF_FFFF;
    const K_CG_KEYBOARD_EVENT_KEYCODE: i32 = 9;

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
        fn CGEventSourceKeyState(state_id: u32, key: u16) -> bool;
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

    /// What the tap's callback reads. Owned by the filter's thread, which
    /// is the only thread the callback runs on (it runs from that thread's
    /// run loop), and outlives the tap.
    struct Context {
        shared: Arc<Shared>,
        tap: AtomicPtr<c_void>,
    }

    unsafe extern "C" fn callback(
        _proxy: *mut c_void,
        event_type: u32,
        event: *mut c_void,
        user_info: *mut c_void,
    ) -> *mut c_void {
        // SAFETY: `user_info` is the thread's `Context`, alive while the tap is.
        let context = unsafe { &*(user_info as *const Context) };
        match event_type {
            // macOS turns off a tap it thinks is slow, or on secure input;
            // turn it back on while it is still wanted.
            K_CG_EVENT_TAP_DISABLED_BY_TIMEOUT | K_CG_EVENT_TAP_DISABLED_BY_USER_INPUT => {
                let tap = context.tap.load(Ordering::SeqCst);
                if !tap.is_null() {
                    unsafe { CGEventTapEnable(tap, true) };
                }
                event
            }
            K_CG_EVENT_KEY_DOWN | K_CG_EVENT_KEY_UP => {
                if event.is_null()
                    || unsafe { CGEventGetIntegerValueField(event, K_CG_KEYBOARD_EVENT_KEYCODE) }
                        != context.shared.key.mac_keycode()
                {
                    return event;
                }
                if context.shared.on_key(event_type == K_CG_EVENT_KEY_DOWN) {
                    // Returning NULL from an active tap drops the event.
                    std::ptr::null_mut()
                } else {
                    event
                }
            }
            _ => event,
        }
    }

    pub(super) fn run(shared: Arc<Shared>) {
        let what = shared.what;
        // An active keyboard tap needs Accessibility. Without it, creating
        // one could put up a permission prompt in the middle of a take.
        if !unsafe { AXIsProcessTrusted() } {
            tracing::info!(what, "key filter skipped: no Accessibility access, the key is polled only");
            return;
        }
        // Seeded before the tap is on: a press already down is the app's.
        // A press that lands between the two is seen by the tap.
        let already_down = unsafe { CGEventSourceKeyState(0, shared.key.mac_keycode() as u16) };
        {
            let mut gate = shared.gate.lock();
            if !gate.is_live() {
                return;
            }
            *gate = Gate::new(already_down);
        }
        let context = Box::new(Context {
            shared: shared.clone(),
            tap: AtomicPtr::new(std::ptr::null_mut()),
        });
        let context_ptr = &*context as *const Context as *mut c_void;
        let mask = (1u64 << K_CG_EVENT_KEY_DOWN) | (1u64 << K_CG_EVENT_KEY_UP);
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
                tracing::warn!(what, "key filter: event tap refused, the key is polled only");
                return;
            }
            let source = CFMachPortCreateRunLoopSource(std::ptr::null_mut(), tap, 0);
            let run_loop = CFRunLoopGetCurrent();
            if source.is_null() || run_loop.is_null() {
                tracing::warn!(what, "key filter: no run loop source, the key is polled only");
                CFMachPortInvalidate(tap);
                if !source.is_null() {
                    CFRelease(source);
                }
                CFRelease(tap);
                return;
            }
            context.tap.store(tap, Ordering::SeqCst);
            CFRunLoopAddSource(run_loop, source, kCFRunLoopDefaultMode);
            CGEventTapEnable(tap, true);
            shared.installed.store(true, Ordering::SeqCst);
            tracing::info!(what, key = ?shared.key, "key filter on");

            let mut finished_at = None;
            while !shared.should_remove(&mut finished_at) {
                CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.05, false);
            }

            shared.installed.store(false, Ordering::SeqCst);
            CGEventTapEnable(tap, false);
            context.tap.store(std::ptr::null_mut(), Ordering::SeqCst);
            CFRunLoopRemoveSource(run_loop, source, kCFRunLoopDefaultMode);
            CFMachPortInvalidate(tap);
            CFRelease(source);
            CFRelease(tap);
        }
        drop(context);
        tracing::info!(what, key = ?shared.key, "key filter off");
    }
}

// ---------- Windows: a low-level keyboard hook ----------

#[cfg(target_os = "windows")]
mod backend {
    use super::*;
    use std::cell::RefCell;
    use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, DispatchMessageW, GetMessageW, KillTimer, SetTimer, SetWindowsHookExW,
        TranslateMessage, UnhookWindowsHookEx, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT, MSG, WH_KEYBOARD_LL,
        WM_KEYDOWN, WM_SYSKEYDOWN,
    };

    thread_local! {
        /// The gate of the hook installed on this thread. A low-level hook
        /// runs on the thread that installed it, so each filter thread
        /// reads its own.
        static CURRENT: RefCell<Option<Arc<Shared>>> = const { RefCell::new(None) };
    }

    unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32 && lparam.0 != 0 {
            // SAFETY: for HC_ACTION, lParam points at a KBDLLHOOKSTRUCT.
            let info = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
            let down = matches!(wparam.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
            let swallow = CURRENT.with(|current| {
                current
                    .borrow()
                    .as_ref()
                    .filter(|shared| info.vkCode == u32::from(shared.key.vk()))
                    .is_some_and(|shared| shared.on_key(down))
            });
            if swallow {
                // A nonzero result drops the key for every other app.
                return LRESULT(1);
            }
        }
        unsafe { CallNextHookEx(HHOOK::default(), code, wparam, lparam) }
    }

    pub(super) fn run(shared: Arc<Shared>) {
        let what = shared.what;
        // SAFETY: reads the asynchronous key state only.
        let already_down = unsafe { GetAsyncKeyState(i32::from(shared.key.vk())) as u16 & 0x8000 != 0 };
        {
            let mut gate = shared.gate.lock();
            if !gate.is_live() {
                return;
            }
            *gate = Gate::new(already_down);
        }
        CURRENT.with(|current| *current.borrow_mut() = Some(shared.clone()));
        // SAFETY: plain Win32 calls; the hook and timer belong to this thread
        // and are removed before it ends.
        unsafe {
            let module = match GetModuleHandleW(None) {
                Ok(module) => module,
                Err(err) => {
                    tracing::warn!(what, "key filter: no module handle ({err}), the key is polled only");
                    return;
                }
            };
            let hook = match SetWindowsHookExW(
                WH_KEYBOARD_LL,
                Some(keyboard_proc),
                HINSTANCE(module.0),
                0,
            ) {
                Ok(hook) => hook,
                Err(err) => {
                    tracing::warn!(what, "key filter: keyboard hook refused ({err}), the key is polled only");
                    return;
                }
            };
            // A thread timer, so the loop below wakes to see when it is done.
            let timer = SetTimer(HWND::default(), 0, 50, None);
            shared.installed.store(true, Ordering::SeqCst);
            tracing::info!(what, key = ?shared.key, "key filter on");

            let mut finished_at = None;
            let mut msg = MSG::default();
            // The hook is called from inside GetMessageW, so this thread must
            // keep pumping while the hook is in place.
            while !shared.should_remove(&mut finished_at) {
                let got = GetMessageW(&mut msg, HWND::default(), 0, 0);
                if got.0 <= 0 {
                    break;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            shared.installed.store(false, Ordering::SeqCst);
            if let Err(err) = UnhookWindowsHookEx(hook) {
                tracing::warn!(what, "key filter: unhook failed: {err}");
            }
            if timer != 0 {
                let _ = KillTimer(HWND::default(), timer);
            }
        }
        CURRENT.with(|current| *current.borrow_mut() = None);
        tracing::info!(what, key = ?shared.key, "key filter off");
    }
}

// ---------- Linux (X11): a passive key grab ----------

#[cfg(target_os = "linux")]
mod backend {
    use super::*;
    use x11rb::connection::Connection;
    use x11rb::errors::ReplyError;
    use x11rb::protocol::xproto::{ConnectionExt as _, GrabMode, ModMask};
    use x11rb::protocol::{ErrorKind, Event};

    const POLL: Duration = Duration::from_millis(20);

    /// The keycodes that type Esc on this keyboard.
    pub(super) fn escape_keycodes(conn: &impl Connection) -> anyhow::Result<Vec<u8>> {
        keycodes_for(conn, SwallowKey::Escape.keysym())
    }

    /// The keycodes that type `keysym` on this keyboard.
    pub(super) fn keycodes_for(conn: &impl Connection, keysym: u32) -> anyhow::Result<Vec<u8>> {
        let setup = conn.setup();
        let (min, max) = (setup.min_keycode, setup.max_keycode);
        let mapping = conn
            .get_keyboard_mapping(min, max.saturating_sub(min).saturating_add(1))?
            .reply()?;
        let per = usize::from(mapping.keysyms_per_keycode.max(1));
        Ok(mapping
            .keysyms
            .chunks(per)
            .enumerate()
            .filter(|(_, syms)| syms.contains(&keysym))
            .filter_map(|(i, _)| u8::try_from(usize::from(min) + i).ok())
            .collect())
    }

    pub(super) fn run(shared: Arc<Shared>) {
        let what = shared.what;
        // Wayland shows no app the keys of another, and a grab through
        // XWayland would only cover X apps.
        if std::env::var("XDG_SESSION_TYPE").is_ok_and(|t| t == "wayland")
            || std::env::var_os("DISPLAY").is_none_or(|d| d.is_empty())
        {
            tracing::info!(what, "key filter skipped: not an X11 session, the key is polled only");
            return;
        }
        if let Err(err) = grab(&shared) {
            tracing::warn!(what, key = ?shared.key, "key filter: {err:#}, the key is polled only");
        }
    }

    fn grab(shared: &Arc<Shared>) -> anyhow::Result<()> {
        let what = shared.what;
        let (conn, screen) = x11rb::connect(None)?;
        let root = conn.setup().roots[screen].root;
        let keycodes = keycodes_for(&conn, shared.key.keysym())?;
        if keycodes.is_empty() {
            anyhow::bail!("no keycode types {:?}", shared.key);
        }
        // X tracks the press itself: a press already down when the grab is
        // made stays the focused app's, and a grabbed press stays Clipy's
        // until it is let go. The gate only follows what reaches Clipy.
        if !shared.gate.lock().is_live() {
            return Ok(());
        }
        // Esc is grabbed under each modifier combination on its own, not
        // with AnyModifier: X refuses an AnyModifier grab outright when any
        // client holds Esc under one combination, and window managers
        // commonly do (openbox, GNOME and Xfce bind Alt+Esc). Combinations
        // another client holds stay theirs; Esc itself must be Clipy's, with
        // or without CapsLock and NumLock on.
        let locks = u8::try_from(u16::from(ModMask::LOCK | ModMask::M2)).unwrap_or(0);
        let mut grabbed = Vec::new();
        let mut held_elsewhere = 0usize;
        for keycode in &keycodes {
            let mut cookies = Vec::with_capacity(256);
            for mask in 0..=u8::MAX {
                cookies.push((
                    mask,
                    conn.grab_key(
                        false,
                        root,
                        ModMask::from(u16::from(mask)),
                        *keycode,
                        GrabMode::ASYNC,
                        GrabMode::ASYNC,
                    )?,
                ));
            }
            grabbed.push(*keycode);
            let mut refused = None;
            for (mask, cookie) in cookies {
                let Err(err) = cookie.check() else { continue };
                let held =
                    matches!(&err, ReplyError::X11Error(e) if e.error_kind == ErrorKind::Access);
                if held && mask & !locks != 0 {
                    held_elsewhere += 1;
                } else if refused.is_none() {
                    refused = Some(err);
                }
            }
            if let Some(err) = refused {
                // Another client holds Esc itself (BadAccess): leave it alone.
                for keycode in &grabbed {
                    let _ = conn.ungrab_key(*keycode, root, ModMask::ANY);
                }
                let _ = conn.flush();
                anyhow::bail!("{:?} grab refused: {err}", shared.key);
            }
        }
        shared.installed.store(true, Ordering::SeqCst);
        tracing::info!(what, key = ?shared.key, held_elsewhere, "key filter on");

        let mut ungrabbed = false;
        let mut finished_at = None;
        loop {
            while let Some(event) = conn.poll_for_event()? {
                match event {
                    Event::KeyPress(e) if keycodes.contains(&e.detail) => {
                        shared.on_key(true);
                    }
                    Event::KeyRelease(e) if keycodes.contains(&e.detail) => {
                        shared.on_key(false);
                    }
                    _ => {}
                }
            }
            let live = shared.gate.lock().is_live();
            if !live && !ungrabbed {
                // No new press is taken from here; one already grabbed stays
                // Clipy's until let go, so keep the connection until then.
                for keycode in &grabbed {
                    conn.ungrab_key(*keycode, root, ModMask::ANY)?;
                }
                conn.flush()?;
                ungrabbed = true;
                shared.installed.store(false, Ordering::SeqCst);
            }
            if ungrabbed && shared.should_remove(&mut finished_at) {
                break;
            }
            std::thread::sleep(POLL);
        }
        tracing::info!(what, key = ?shared.key, "key filter off");
        Ok(())
    }
}

/// The keycodes that type Esc on this X keyboard, for `act::watch`.
#[cfg(target_os = "linux")]
pub(crate) fn x11_escape_keycodes(conn: &impl x11rb::connection::Connection) -> anyhow::Result<Vec<u8>> {
    backend::escape_keycodes(conn)
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
mod backend {
    use super::*;

    pub(super) fn run(_shared: Arc<Shared>) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_press_during_the_take_is_swallowed_whole_and_reported() {
        let mut gate = Gate::new(false);
        assert!(gate.on_key(true), "keyDown swallowed");
        assert!(gate.escape(), "reported while held");
        assert!(gate.on_key(true), "autorepeat swallowed");
        assert!(gate.on_key(false), "keyUp swallowed with its keyDown");
        assert!(!gate.escape(), "the press was already reported");
    }

    #[test]
    fn a_quick_tap_is_reported_once_after_it_is_over() {
        let mut gate = Gate::new(false);
        assert!(gate.on_key(true));
        assert!(gate.on_key(false));
        // The owner polls only now: the tap still counts, once.
        assert!(gate.escape());
        assert!(!gate.escape());
    }

    #[test]
    fn a_press_already_down_at_the_start_is_left_to_the_app() {
        let mut gate = Gate::new(true);
        assert!(!gate.on_key(true), "its autorepeat goes through");
        assert!(!gate.on_key(false), "and so does its keyUp");
        assert!(!gate.escape(), "not reported: the poll sees it");
        // The next press is Clipy's.
        assert!(gate.on_key(true));
        assert!(gate.on_key(false));
    }

    #[test]
    fn after_finish_new_presses_go_through() {
        let mut gate = Gate::new(false);
        gate.finish();
        assert!(gate.removable());
        assert!(!gate.on_key(true));
        assert!(!gate.on_key(true), "repeat of a press the app saw");
        assert!(!gate.on_key(false));
        assert!(!gate.escape());
    }

    #[test]
    fn a_held_swallowed_press_keeps_the_filter_until_its_key_up() {
        let mut gate = Gate::new(false);
        assert!(gate.on_key(true));
        gate.finish();
        assert!(!gate.removable(), "the app never saw this press go down");
        assert!(gate.on_key(true), "its repeats stay swallowed");
        assert!(gate.on_key(false), "so does its keyUp");
        assert!(gate.removable());
        // From here the key is the app's again.
        assert!(!gate.on_key(true));
        assert!(!gate.on_key(false));
    }

    #[test]
    fn a_lone_key_up_is_never_swallowed() {
        let mut gate = Gate::new(false);
        assert!(!gate.on_key(false));
        assert!(gate.on_key(true));
        assert!(gate.on_key(false));
        assert!(!gate.on_key(false));
    }

    fn shared() -> Arc<Shared> {
        Arc::new(Shared {
            key: SwallowKey::Escape,
            gate: parking_lot::Mutex::new(Gate::new(false)),
            installed: AtomicBool::new(false),
            what: "test",
        })
    }

    #[test]
    fn the_filter_stays_while_its_owner_wants_esc() {
        let shared = shared();
        let mut finished_at = None;
        assert!(!shared.should_remove(&mut finished_at));
        assert!(finished_at.is_none());
    }

    #[test]
    fn the_filter_goes_as_soon_as_nothing_is_held() {
        let shared = shared();
        shared.gate.lock().finish();
        assert!(shared.should_remove(&mut None));
    }

    #[test]
    fn a_held_press_delays_removal_at_most_drain_max() {
        let shared = shared();
        assert!(shared.on_key(true));
        shared.gate.lock().finish();
        let mut finished_at = None;
        assert!(!shared.should_remove(&mut finished_at));
        // Pretend the owner finished long ago.
        finished_at = Some(std::time::Instant::now() - DRAIN_MAX - Duration::from_millis(1));
        assert!(shared.should_remove(&mut finished_at), "never stuck past the cap");
        // Its keyUp arriving first removes it too.
        let shared = super::tests::shared();
        assert!(shared.on_key(true));
        shared.gate.lock().finish();
        assert!(shared.on_key(false));
        assert!(shared.should_remove(&mut None));
    }

    /// Live (`CLIPY_X11_TEST_DISPLAY` set, e.g. an `Xvfb :97`): the
    /// whole lifecycle against a real X server. A focused window sees Esc
    /// before the filter, not while it is on (Clipy does, once), not the
    /// keyUp of a press held across its removal, and every press after it.
    #[cfg(target_os = "linux")]
    #[test]
    fn x11_filter_takes_esc_only_while_it_lives() {
        use x11rb::connection::Connection;
        use x11rb::protocol::xproto::{
            ConnectionExt as _, CreateWindowAux, EventMask, InputFocus, WindowClass,
            KEY_PRESS_EVENT, KEY_RELEASE_EVENT,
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
            &CreateWindowAux::new().event_mask(EventMask::KEY_PRESS | EventMask::KEY_RELEASE),
        )
        .unwrap();
        app.map_window(window).unwrap();
        app.flush().unwrap();
        std::thread::sleep(Duration::from_millis(100));
        app.set_input_focus(InputFocus::POINTER_ROOT, window, x11rb::CURRENT_TIME)
            .unwrap();
        app.flush().unwrap();

        let (driver, _) = x11rb::connect(None).unwrap();
        let esc = backend::escape_keycodes(&driver).unwrap()[0];
        let key = |down: bool| {
            let kind = if down { KEY_PRESS_EVENT } else { KEY_RELEASE_EVENT };
            driver.xtest_fake_input(kind, esc, 0, root, 0, 0, 0).unwrap();
            driver.flush().unwrap();
            std::thread::sleep(Duration::from_millis(30));
        };
        let seen = || {
            std::thread::sleep(Duration::from_millis(150));
            let mut seen = Vec::new();
            while let Some(event) = app.poll_for_event().unwrap() {
                match event {
                    Event::KeyPress(e) if e.detail == esc => seen.push("down"),
                    Event::KeyRelease(e) if e.detail == esc => seen.push("up"),
                    _ => {}
                }
            }
            seen
        };
        let installed = |swallow: &EscSwallow| {
            (0..100).any(|_| {
                std::thread::sleep(Duration::from_millis(10));
                swallow.installed()
            })
        };

        key(true);
        key(false);
        assert_eq!(seen(), ["down", "up"], "no filter: the app gets Esc");

        let swallow = EscSwallow::start("test");
        assert!(installed(&swallow));
        key(true);
        key(false);
        assert_eq!(seen(), Vec::<&str>::new(), "filter on: the app gets nothing");
        assert!(swallow.escape(), "Clipy sees the press");
        assert!(!swallow.escape(), "once");

        key(true);
        drop(swallow);
        std::thread::sleep(Duration::from_millis(100));
        key(false);
        assert_eq!(seen(), Vec::<&str>::new(), "no lone keyUp after removal");

        std::thread::sleep(Duration::from_millis(100));
        key(true);
        key(false);
        assert_eq!(seen(), ["down", "up"], "removed: the app gets Esc again");
    }

    #[test]
    fn dropping_the_owner_ends_the_gate_and_its_reports() {
        let swallow = EscSwallow {
            shared: shared(),
        };
        let shared = swallow.shared.clone();
        assert!(shared.on_key(true));
        assert!(shared.on_key(false));
        drop(swallow);
        let mut gate = shared.gate.lock();
        assert!(!gate.is_live());
        assert!(!gate.escape(), "a press is not reported after the owner is gone");
        assert!(gate.removable());
    }
}
