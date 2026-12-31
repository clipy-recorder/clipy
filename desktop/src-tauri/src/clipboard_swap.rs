//! Lends the clipboard to a Talk paste and gives it back.
//!
//! Pasting means putting the dictated words on the clipboard and pressing
//! ⌘V / Ctrl+V. What the user had copied (an image, files, styled text) is
//! saved first and put back once the paste is done, so dictating never costs
//! them their copy. The words stay on the clipboard only when they did not
//! land, for the user to paste by hand (`paste_fallback`). VoiceInk behaves
//! the same way.
//!
//! One paste, in order:
//! 1. `begin` saves the clipboard and writes the words, marked transient so
//!    clipboard managers (Windows' own history and cloud sync included) skip
//!    them. Clipy's own clipboard history gets them directly.
//! 2. The caller presses the paste key.
//! 3. `wait_until_taken` says whether the app read the words. Only macOS can
//!    tell: the words go up as a promise, and the app's read asks for them.
//! 4. `settle` puts the old clipboard back a moment later when the paste
//!    landed, or leaves the words as an ordinary copy when it did not.
//!
//! Rules that keep it safe:
//! - Nothing is put back once anything else was copied: the newer copy wins.
//! - A second paste before the first gave the clipboard back takes over what
//!   the first one saved, so the user's copy is never swapped for old words.
//! - A clipboard that cannot be saved in full (too large, an app that does
//!   not hand over its data in time) is not put back in part: the words stay,
//!   as an ordinary copy.
//! - The history watcher skips Clipy's own writes (`observe`), so the item put
//!   back does not jump to the top of the history as if copied again.
//!
//! Linux saves an image or plain text only, because its clipboard library
//! holds one kind at a time: copied files come back as their paths. A
//! password there is cleared rather than put back, since the mark that keeps
//! other clipboard managers from storing it cannot be written.

use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use tauri::AppHandle;

use crate::clipboard_history::PasteTarget;

/// After the app was seen to read the words, the old clipboard waits this
/// much longer: some apps read a second format a beat after the first.
const RESTORE_AFTER_READ: Duration = Duration::from_millis(1000);
/// With no way to see the read, long enough for a slow app to have pasted.
const RESTORE_BLIND: Duration = Duration::from_millis(2000);
/// How long saving the clipboard may hold up the paste. Data another app
/// promised (or a nearby iPhone's copy) is fetched during the save.
const SAVE_LIMIT: Duration = Duration::from_millis(1500);
/// How much longer to wait for a slow save to let go of the clipboard, where
/// reading it keeps everyone else out (Windows). Until then the words cannot
/// be written either.
const RELEASE_LIMIT: Duration = Duration::from_secs(10);
/// A larger clipboard is not copied aside.
#[cfg_attr(target_os = "linux", allow(dead_code))]
const MAX_SAVED_BYTES: usize = 256 * 1024 * 1024;

/// Whether the app took the words after the paste key.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Taken {
    /// It read them.
    Yes,
    /// It was responding and never read them, or it is frozen.
    No,
    /// Not known: this platform cannot tell, or something else (a clipboard
    /// manager) read them before the paste key.
    #[default]
    Unknown,
}

/// The paste that holds the clipboard now.
struct Lent {
    id: u64,
    saved: native::Saved,
    /// The change counter after the words were written.
    count: i64,
    /// The history watcher had already handled what was saved.
    seen: bool,
}

static LENT: Mutex<Option<Lent>> = Mutex::new(None);
static IDS: AtomicU64 = AtomicU64::new(0);
/// Held while Clipy writes and reads back the counter, so the watcher never
/// sees a write of Clipy's before it is known to be one.
static WRITING: Mutex<()> = Mutex::new(());
/// The change counter of Clipy's own latest swap write.
static OWN_COUNT: AtomicI64 = AtomicI64::new(i64::MIN);
/// The change counter the history watcher last finished with.
static SEEN_COUNT: AtomicI64 = AtomicI64::new(i64::MIN);

/// A paste in progress; hand it to `settle`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Paste {
    /// `None` when nothing was saved, so nothing is put back.
    id: Option<u64>,
}

/// The change counter for the history watcher, and whether that change was
/// one of Clipy's own swap writes.
pub(crate) fn observe() -> (i64, bool) {
    let _writing = WRITING.lock();
    let count = crate::clipboard_history::change_count();
    (count, count == OWN_COUNT.load(Ordering::SeqCst))
}

/// The history watcher is done with `count`.
pub(crate) fn seen(count: i64) {
    SEEN_COUNT.store(count, Ordering::SeqCst);
}

/// Runs a clipboard write and returns the counter after it. `own` marks the
/// change as Clipy's, for the watcher to skip.
fn write(
    own: bool,
    write: impl FnOnce() -> Result<(), String>,
) -> Result<i64, String> {
    let _writing = WRITING.lock();
    let before = crate::clipboard_history::change_count();
    write()?;
    let count = native::count_after_write(before);
    if own {
        OWN_COUNT.store(count, Ordering::SeqCst);
    }
    Ok(count)
}

/// Saves the clipboard and puts `text` on it for the paste key.
pub(crate) async fn begin(app: &AppHandle, text: &str) -> Result<Paste, String> {
    crate::clipboard_history::record_dictated(app, text);
    // The previous paste has not given the clipboard back yet: what it saved
    // is the user's copy, and its words are not.
    let earlier = blocking(|| Ok(LENT.lock().take()))
        .await?
        .filter(|lent| native::still_ours(lent.count));
    let (saved, seen) = match earlier {
        Some(lent) => (Some(lent.saved), lent.seen),
        None => save(app).await,
    };
    let Some(saved) = saved else {
        tracing::info!("clipboard could not be saved; the pasted words stay on it");
        let (app, words) = (app.clone(), text.to_string());
        blocking(move || keep(&app, &words)).await?;
        return Ok(Paste { id: None });
    };
    let id = IDS.fetch_add(1, Ordering::SeqCst) + 1;
    let (writer, words) = (app.clone(), text.to_string());
    let written = blocking(move || write(true, || native::lend(&writer, &words))).await;
    match written {
        Ok(count) => {
            *LENT.lock() = Some(Lent { id, saved, count, seen });
            Ok(Paste { id: Some(id) })
        }
        Err(error) => {
            // A failed write can leave the clipboard emptied.
            let app = app.clone();
            let _ = blocking(move || write(seen, || native::put_back(&app, &saved, seen))).await;
            Err(error)
        }
    }
}

/// What is on the clipboard now, and whether the history already has it.
async fn save(app: &AppHandle) -> (Option<native::Saved>, bool) {
    let app = app.clone();
    let until = Instant::now() + SAVE_LIMIT;
    let task = tauri::async_runtime::spawn_blocking(move || match native::save(&app, until) {
        Some((saved, count)) => (Some(saved), SEEN_COUNT.load(Ordering::SeqCst) == count),
        None => (None, false),
    });
    let release = native::SAVING_LOCKS.then_some(RELEASE_LIMIT);
    finished(task, SAVE_LIMIT, release)
        .await
        .unwrap_or((None, false))
}

/// The task's result if it ends within `limit`, or within `release` more when
/// what it holds is needed next. The task itself cannot be stopped.
async fn finished<T>(
    mut task: tauri::async_runtime::JoinHandle<T>,
    limit: Duration,
    release: Option<Duration>,
) -> Option<T> {
    if let Ok(result) = tokio::time::timeout(limit, &mut task).await {
        return result.ok();
    }
    match tokio::time::timeout(release?, task).await {
        Ok(result) => result.ok(),
        Err(_) => None,
    }
}

/// Puts the words on the clipboard to stay, as an ordinary copy.
fn keep(app: &AppHandle, text: &str) -> Result<i64, String> {
    use tauri_plugin_clipboard_manager::ClipboardExt;
    write(true, || app.clipboard().write_text(text).map_err(|e| e.to_string()))
}

/// Reads the clipboard, with the change counter it was read at. `None` when
/// something was copied meanwhile, since the pieces may not match.
#[cfg(not(target_os = "windows"))]
fn read_whole<T>(read: impl FnOnce() -> Option<T>) -> Option<(T, i64)> {
    let count = crate::clipboard_history::change_count();
    let saved = read()?;
    (crate::clipboard_history::change_count() == count).then_some((saved, count))
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|e| e.to_string())?
}

/// Call right before the paste key: reads before it are not the paste.
pub(crate) fn paste_key_next() {
    native::paste_key_next();
}

/// Waits until the app pasted into has read the words, or until it plainly
/// will not. Returns at once where that cannot be seen.
pub(crate) async fn wait_until_taken(paste: Paste, target: Option<PasteTarget>) -> Taken {
    if paste.id.is_none() || !native::SEES_READS {
        return Taken::Unknown;
    }
    let start = Instant::now();
    let mut patience = Patience::default();
    let mut next_probe = Duration::ZERO;
    loop {
        match native::read_state() {
            native::Read::AfterKey => return Taken::Yes,
            native::Read::BeforeKey => return Taken::Unknown,
            native::Read::NotYet => {}
        }
        let elapsed = start.elapsed();
        let Some(target) = target else {
            if elapsed >= Patience::MINIMUM {
                return Taken::Unknown;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
            continue;
        };
        if elapsed >= next_probe {
            next_probe = elapsed + Patience::PROBE_EVERY;
            let answers = tauri::async_runtime::spawn_blocking(move || native::app_answers(target))
                .await
                .unwrap_or(false);
            // The read may have arrived during the probe.
            if native::read_state() == native::Read::NotYet
                && patience.gives_up(elapsed, start.elapsed(), answers)
            {
                return Taken::No;
            }
        } else {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

/// When to stop waiting for the app to read the words. An app that is busy
/// or frozen has not refused them yet, so only time during which it answers
/// counts against it.
#[derive(Default)]
struct Patience {
    answering_since: Option<Duration>,
}

impl Patience {
    const MINIMUM: Duration = Duration::from_millis(1000);
    const ANSWERING: Duration = Duration::from_millis(500);
    const MAXIMUM: Duration = Duration::from_millis(3000);
    const PROBE_EVERY: Duration = Duration::from_millis(100);

    /// `asked` and `now` are measured from the paste key.
    fn gives_up(&mut self, asked: Duration, now: Duration, answers: bool) -> bool {
        if !answers {
            self.answering_since = None;
        } else if self.answering_since.is_none() {
            self.answering_since = Some(asked);
        }
        now >= Self::MAXIMUM
            || (now >= Self::MINIMUM
                && self
                    .answering_since
                    .is_some_and(|since| now.saturating_sub(since) >= Self::ANSWERING))
    }
}

/// Ends the paste. `landed`: the old clipboard comes back shortly, in the
/// background. Otherwise the words stay as an ordinary copy. Either way
/// nothing happens if something else was copied since.
pub(crate) async fn settle(app: &AppHandle, paste: Paste, text: &str, landed: bool, taken: Taken) {
    let Some(id) = paste.id else { return };
    if landed {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(match taken {
                Taken::Yes => RESTORE_AFTER_READ,
                _ => RESTORE_BLIND,
            })
            .await;
            let _ = blocking(move || {
                give_back(&app, Some(id));
                Ok(())
            })
            .await;
        });
        return;
    }
    let (app, text) = (app.clone(), text.to_string());
    let kept = blocking(move || {
        let mut held = LENT.lock();
        match take(&mut held, Some(id)) {
            Some(lent) if native::still_ours(lent.count) => keep(&app, &text).map(|_| ()),
            _ => Ok(()),
        }
    })
    .await;
    if let Err(error) = kept {
        tracing::warn!("pasted words could not be left on the clipboard: {error}");
    }
}

/// Takes the lent clipboard, if `id` (or, with `None`, anyone) still holds
/// it. The lock stays held while the caller writes, so a new paste never
/// saves the clipboard halfway through that.
fn take(held: &mut Option<Lent>, id: Option<u64>) -> Option<Lent> {
    held.take_if(|lent| id.is_none_or(|id| lent.id == id))
}

fn give_back(app: &AppHandle, id: Option<u64>) {
    let mut held = LENT.lock();
    let Some(lent) = take(&mut held, id) else { return };
    if !native::still_ours(lent.count) {
        tracing::info!("clipboard not put back: something else was copied");
        return;
    }
    match write(lent.seen, || native::put_back(app, &lent.saved, lent.seen)) {
        Ok(_) => tracing::info!("clipboard put back after the paste"),
        Err(error) => tracing::warn!("clipboard could not be put back: {error}"),
    }
}

/// Clipy is quitting: the copy comes back now rather than never.
pub(crate) fn on_exit(app: &AppHandle) {
    give_back(app, None);
}

#[cfg(target_os = "macos")]
mod native {
    use super::PasteTarget;
    use std::ffi::{c_char, c_int, c_long, c_void};
    use std::time::Instant;
    use tauri::AppHandle;

    extern "C" {
        fn clipy_pasteboard_save(max_bytes: usize) -> *mut c_void;
        fn clipy_pasteboard_saved_free(saved: *mut c_void);
        fn clipy_pasteboard_put_back(saved: *const c_void) -> c_int;
        fn clipy_pasteboard_lend(text: *const c_char, len: usize) -> c_int;
        fn clipy_pasteboard_paste_key_next();
        fn clipy_pasteboard_read_state() -> c_int;
        fn clipy_app_answers(pid: c_int) -> c_int;
        fn clipy_pasteboard_change_count() -> c_long;
    }

    /// Every item on the pasteboard with every type's data, held natively.
    pub struct Saved(*mut c_void);
    // SAFETY: an immutable, retained NSArray of NSData and NSString.
    unsafe impl Send for Saved {}
    unsafe impl Sync for Saved {}
    impl Drop for Saved {
        fn drop(&mut self) {
            // SAFETY: the one +1 reference `clipy_pasteboard_save` returned.
            unsafe { clipy_pasteboard_saved_free(self.0) }
        }
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    pub enum Read {
        NotYet,
        BeforeKey,
        AfterKey,
    }

    pub const SEES_READS: bool = true;
    pub const SAVING_LOCKS: bool = false;

    pub fn save(_: &AppHandle, _: Instant) -> Option<(Saved, i64)> {
        super::read_whole(|| {
            // SAFETY: returns a +1 reference or NULL.
            let saved = unsafe { clipy_pasteboard_save(super::MAX_SAVED_BYTES) };
            (!saved.is_null()).then(|| Saved(saved))
        })
    }

    /// The words go up as a promise, answered on the main thread's run loop.
    pub fn lend(app: &AppHandle, text: &str) -> Result<(), String> {
        let text = text.to_string();
        crate::commands::run_on_main_thread_result(app, "paste words", move |_| {
            // SAFETY: the native side copies `text` before returning.
            match unsafe { clipy_pasteboard_lend(text.as_ptr().cast(), text.len()) } {
                0 => Err("the pasteboard refused the words".into()),
                _ => Ok(()),
            }
        })
    }

    pub fn put_back(_: &AppHandle, saved: &Saved, _quiet: bool) -> Result<(), String> {
        // SAFETY: `saved` is alive for the call, which only reads it.
        match unsafe { clipy_pasteboard_put_back(saved.0) } {
            0 => Err("the pasteboard refused the saved items".into()),
            _ => Ok(()),
        }
    }

    pub fn count_after_write(_before: i64) -> i64 {
        crate::clipboard_history::change_count()
    }

    pub fn still_ours(count: i64) -> bool {
        // SAFETY: no arguments.
        unsafe { clipy_pasteboard_change_count() as i64 == count }
    }

    pub fn paste_key_next() {
        // SAFETY: no arguments.
        unsafe { clipy_pasteboard_paste_key_next() }
    }

    pub fn read_state() -> Read {
        // SAFETY: no arguments.
        match unsafe { clipy_pasteboard_read_state() } {
            1 => Read::BeforeKey,
            2 => Read::AfterKey,
            _ => Read::NotYet,
        }
    }

    /// Blocking AX IPC, at most a tenth of a second. Foreign pids only.
    pub fn app_answers(target: PasteTarget) -> bool {
        let PasteTarget::Pid(pid) = target;
        // SAFETY: only an integer crosses.
        unsafe { clipy_app_answers(pid) != 0 }
    }
}

/// Parts Windows and Linux share: neither shows who read the clipboard.
#[cfg(not(target_os = "macos"))]
mod blind {
    use super::PasteTarget;

    #[derive(Clone, Copy, PartialEq, Eq)]
    #[allow(dead_code)]
    pub enum Read {
        NotYet,
        BeforeKey,
        AfterKey,
    }

    pub const SEES_READS: bool = false;

    pub fn paste_key_next() {}
    pub fn read_state() -> Read {
        Read::NotYet
    }
    pub fn app_answers(_: PasteTarget) -> bool {
        false
    }
}

#[cfg(target_os = "windows")]
mod native {
    pub use super::blind::*;
    use std::time::Instant;
    use tauri::AppHandle;
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{HGLOBAL, HWND};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EnumClipboardFormats, GetClipboardData, GetClipboardFormatNameW,
        IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW,
    };
    use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    use windows::Win32::System::Ole::CF_UNICODETEXT;

    /// `save` keeps the clipboard open, so nothing can write to it meanwhile.
    pub const SAVING_LOCKS: bool = true;

    /// Every format that is plain memory, in the order the app offered them.
    pub struct Saved(Vec<(u32, Vec<u8>)>);

    /// Marks the words as a paste in progress: present, they are still ours.
    const SESSION: PCWSTR = w!("Clipy Paste Session");
    /// Another app may hold the clipboard open for a moment.
    const OPEN_ATTEMPTS: u32 = 10;

    struct Open;
    impl Open {
        fn new() -> Option<Self> {
            for attempt in 0..OPEN_ATTEMPTS {
                if attempt > 0 {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                // SAFETY: closed by Drop.
                if unsafe { OpenClipboard(HWND::default()) }.is_ok() {
                    return Some(Self);
                }
            }
            None
        }
    }
    impl Drop for Open {
        fn drop(&mut self) {
            // SAFETY: opened by `new` on this thread.
            unsafe {
                let _ = CloseClipboard();
            }
        }
    }

    fn registered(name: PCWSTR) -> u32 {
        // SAFETY: a static NUL-terminated name.
        unsafe { RegisterClipboardFormatW(name) }
    }

    /// Nothing else can be copied while the clipboard is open here, so what
    /// is read always belongs together. The counter is read first and not
    /// compared afterwards: asking for a format its app renders on demand
    /// (Office does) moves it without anything new being copied.
    ///
    /// An app slow to render one keeps the clipboard locked here, so no
    /// further format is asked for after `until`.
    pub fn save(_: &AppHandle, until: Instant) -> Option<(Saved, i64)> {
        let _open = Open::new()?;
        let count = crate::clipboard_history::change_count();
        let (mut formats, mut offered, mut total) = (Vec::new(), 0usize, 0usize);
        let mut format = 0;
        loop {
            // SAFETY: the clipboard is open on this thread.
            format = unsafe { EnumClipboardFormats(format) };
            if format == 0 {
                break;
            }
            if Instant::now() >= until {
                return None;
            }
            offered += 1;
            if !super::is_plain_memory(format, &name_of(format)) {
                continue;
            }
            let Some(bytes) = read(format, super::MAX_SAVED_BYTES.saturating_sub(total)) else {
                continue;
            };
            let bytes = bytes?;
            total += bytes.len();
            formats.push((format, bytes));
        }
        // Something is there and none of it can be kept.
        if offered > 0 && formats.is_empty() {
            return None;
        }
        Some((Saved(formats), count))
    }

    fn name_of(format: u32) -> String {
        let mut name = [0u16; 128];
        // SAFETY: the buffer's length is the slice's. Fails (0) for the
        // predefined formats, which have no name.
        let len = unsafe { GetClipboardFormatNameW(format, &mut name) };
        String::from_utf16_lossy(&name[..len.max(0) as usize])
    }

    /// The format's bytes. `None` when its owner did not provide it, and
    /// `Some(None)` when it is over `limit`.
    fn read(format: u32, limit: usize) -> Option<Option<Vec<u8>>> {
        // SAFETY: the clipboard is open; the format is a global memory
        // handle; it is unlocked after the copy, which stays within its size.
        unsafe {
            let global = HGLOBAL(GetClipboardData(format).ok()?.0);
            let size = GlobalSize(global);
            if size > limit {
                return Some(None);
            }
            let data = GlobalLock(global) as *const u8;
            if data.is_null() {
                return None;
            }
            let bytes = std::slice::from_raw_parts(data, size).to_vec();
            let _ = GlobalUnlock(global);
            Some(Some(bytes))
        }
    }

    /// Keeps Windows' clipboard history (Win+V) and cloud sync from storing
    /// this write.
    fn quiet_formats() -> [(u32, Vec<u8>); 2] {
        [
            (registered(w!("CanIncludeInClipboardHistory")), vec![0; 4]),
            (registered(w!("CanUploadToCloudClipboard")), vec![0; 4]),
        ]
    }

    fn write(formats: &[(u32, Vec<u8>)]) -> Result<(), String> {
        let formats: Vec<(u32, &[u8])> = formats
            .iter()
            .filter(|(format, _)| *format != 0)
            .map(|(format, bytes)| (*format, bytes.as_slice()))
            .collect();
        let mut result = Ok(());
        for attempt in 0..OPEN_ATTEMPTS {
            if attempt > 0 {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            // SAFETY: every buffer is complete and copied by the call.
            result = unsafe { crate::screenshot_win::set_clipboard(&formats) };
            if result.is_ok() {
                break;
            }
        }
        result
    }

    pub fn lend(_: &AppHandle, text: &str) -> Result<(), String> {
        let unicode = text
            .encode_utf16()
            .chain(std::iter::once(0))
            .flat_map(u16::to_le_bytes)
            .collect();
        let mut formats = vec![
            (CF_UNICODETEXT.0 as u32, unicode),
            (registered(SESSION), vec![1]),
            (
                registered(w!("ExcludeClipboardContentFromMonitorProcessing")),
                vec![1],
            ),
        ];
        formats.extend(quiet_formats());
        write(&formats)
    }

    pub fn put_back(_: &AppHandle, saved: &Saved, quiet: bool) -> Result<(), String> {
        let mut formats = saved.0.clone();
        // Windows' history has this item already; without these it would be
        // listed again after every dictation.
        if quiet && !formats.is_empty() {
            for (format, bytes) in quiet_formats() {
                formats.retain(|(kept, _)| *kept != format);
                formats.push((format, bytes));
            }
        }
        write(&formats)
    }

    pub fn count_after_write(_before: i64) -> i64 {
        crate::clipboard_history::change_count()
    }

    /// By the marker, not the counter, which can also move when Windows
    /// renders a converted format for a reader.
    pub fn still_ours(_count: i64) -> bool {
        // SAFETY: a format query only reads.
        unsafe { IsClipboardFormatAvailable(registered(SESSION)).is_ok() }
    }
}

/// Whether a Windows clipboard format is a block of memory that means the
/// same thing when put back later. Not so: GDI handles (Windows makes the
/// bitmap again from `CF_DIB`), ranges private to an app, and OLE formats
/// that point into the app that copied.
#[cfg(any(target_os = "windows", test))]
fn is_plain_memory(format: u32, name: &str) -> bool {
    let handle = matches!(
        format,
        // CF_BITMAP, CF_METAFILEPICT, CF_PALETTE, CF_ENHMETAFILE,
        // CF_OWNERDISPLAY and the CF_DSP* formats, CF_PRIVATEFIRST..LAST,
        // CF_GDIOBJFIRST..LAST.
        2 | 3 | 9 | 14 | 0x80..=0x8F | 0x200..=0x3FF
    );
    !handle
        && !matches!(
            name,
            "DataObject"
                | "Ole Private Data"
                | "FileContents"
                | "FileGroupDescriptor"
                | "FileGroupDescriptorW"
        )
}

#[cfg(target_os = "linux")]
mod native {
    pub use super::blind::*;
    use std::time::{Duration, Instant};
    use tauri::AppHandle;
    use tauri_plugin_clipboard_manager::ClipboardExt;

    pub const SAVING_LOCKS: bool = false;

    pub enum Saved {
        /// Nothing was copied, or a password that must not be written back
        /// without its mark.
        Nothing,
        Text(String),
        Image { rgba: Vec<u8>, width: u32, height: u32 },
    }

    pub fn save(app: &AppHandle, _: Instant) -> Option<(Saved, i64)> {
        super::read_whole(|| read(app))
    }

    fn read(app: &AppHandle) -> Option<Saved> {
        if !crate::clipboard_history::has_owner() {
            return Some(Saved::Nothing);
        }
        match crate::clipboard_history::is_private() {
            Some(false) => {}
            Some(true) => return Some(Saved::Nothing),
            None => return None,
        }
        if let Ok(image) = app.clipboard().read_image() {
            return Some(Saved::Image {
                rgba: image.rgba().to_vec(),
                width: image.width(),
                height: image.height(),
            });
        }
        app.clipboard().read_text().ok().map(Saved::Text)
    }

    pub fn lend(app: &AppHandle, text: &str) -> Result<(), String> {
        app.clipboard().write_text(text).map_err(|e| e.to_string())
    }

    pub fn put_back(app: &AppHandle, saved: &Saved, _quiet: bool) -> Result<(), String> {
        let clipboard = app.clipboard();
        match saved {
            Saved::Nothing => clipboard.clear(),
            Saved::Text(text) => clipboard.write_text(text),
            Saved::Image { rgba, width, height } => {
                clipboard.write_image(&tauri::image::Image::new(rgba, *width, *height))
            }
        }
        .map_err(|e| e.to_string())
    }

    /// The X server reports the change a moment after the write.
    pub fn count_after_write(before: i64) -> i64 {
        let deadline = Instant::now() + Duration::from_millis(300);
        while crate::clipboard_history::change_count() <= before && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(2));
        }
        // One write is one change; anything past it is someone else's.
        before + 1
    }

    pub fn still_ours(count: i64) -> bool {
        crate::clipboard_history::change_count() == count
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
mod native {
    pub use super::blind::*;
    use std::time::Instant;
    use tauri::AppHandle;

    pub const SAVING_LOCKS: bool = false;

    pub struct Saved;

    pub fn save(_: &AppHandle, _: Instant) -> Option<(Saved, i64)> {
        None
    }
    pub fn lend(_: &AppHandle, _: &str) -> Result<(), String> {
        Err("not supported here".into())
    }
    pub fn put_back(_: &AppHandle, _: &Saved, _: bool) -> Result<(), String> {
        Ok(())
    }
    pub fn count_after_write(before: i64) -> i64 {
        before
    }
    pub fn still_ours(_: i64) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    #[test]
    fn a_slow_save_is_waited_for_only_where_it_locks_the_clipboard() {
        let slow = || {
            tauri::async_runtime::spawn_blocking(|| {
                std::thread::sleep(ms(300));
                7
            })
        };
        tauri::async_runtime::block_on(async {
            assert_eq!(finished(slow(), ms(5000), None).await, Some(7));
            assert_eq!(finished(slow(), ms(20), None).await, None);
            assert_eq!(finished(slow(), ms(20), Some(ms(5000))).await, Some(7));
            assert_eq!(finished(slow(), ms(20), Some(ms(20))).await, None);
        });
    }

    #[test]
    fn an_app_that_answers_and_never_reads_gets_a_second() {
        let mut patience = Patience::default();
        for tick in 0..10 {
            let now = ms(tick * 100);
            assert!(!patience.gives_up(now, now, true), "{now:?}");
        }
        assert!(patience.gives_up(ms(1000), ms(1000), true));
    }

    #[test]
    fn an_app_that_was_busy_gets_time_once_it_answers_again() {
        let mut patience = Patience::default();
        assert!(!patience.gives_up(ms(0), ms(0), true));
        // Busy past the minimum: it may still be about to paste.
        assert!(!patience.gives_up(ms(900), ms(1000), false));
        assert!(!patience.gives_up(ms(1100), ms(1100), true));
        assert!(!patience.gives_up(ms(1500), ms(1500), true));
        assert!(patience.gives_up(ms(1600), ms(1600), true));
    }

    #[test]
    fn a_frozen_app_is_given_up_after_three_seconds() {
        let mut patience = Patience::default();
        assert!(!patience.gives_up(ms(2800), ms(2900), false));
        assert!(patience.gives_up(ms(2900), ms(3000), false));
    }

    #[test]
    fn only_formats_that_are_plain_memory_are_saved() {
        // CF_UNICODETEXT, CF_DIB, CF_HDROP, CF_DIBV5.
        for format in [13, 8, 15, 17] {
            assert!(is_plain_memory(format, ""), "{format}");
        }
        assert!(is_plain_memory(0xC0F3, "HTML Format"));
        assert!(is_plain_memory(0xC0F4, "PNG"));
        // Handles Windows owns, and formats private to the app that copied.
        for format in [2, 3, 9, 14, 0x80, 0x82, 0x8E, 0x200, 0x3FF] {
            assert!(!is_plain_memory(format, ""), "{format}");
        }
        assert!(!is_plain_memory(0xC009, "DataObject"));
        assert!(!is_plain_memory(0xC00A, "FileGroupDescriptorW"));
    }
}

/// The whole path against a real X server: a copy, a Talk paste into xterm
/// with Ctrl+V, and what the clipboard and Clipy's history hold afterwards.
/// Needs its own process (it owns the app's event loop and HOME):
/// `Xvfb :97 & CLIPY_X11_TEST_DISPLAY=:97 cargo test --lib
/// clipboard_swap::linux_live_tests -- --ignored`, with a window manager
/// (openbox) and xterm.
#[cfg(all(test, target_os = "linux"))]
mod linux_live_tests {
    use super::*;
    use crate::clipboard_history::{paste_text_reporting, test_history};
    use tauri::image::Image;
    use tauri_plugin_clipboard_manager::ClipboardExt;

    fn wait_for(what: &str, limit: Duration, mut ok: impl FnMut() -> bool) {
        let deadline = Instant::now() + limit;
        while !ok() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn text(app: &AppHandle) -> Option<String> {
        app.clipboard().read_text().ok()
    }

    fn paste(app: &AppHandle, target: PasteTarget, words: &str) -> Paste {
        let report = tauri::async_runtime::block_on(paste_text_reporting(app, words, Some(target)));
        assert!(report.clipboard_written && report.can_paste && report.keystroke_sent);
        report.paste.expect("a paste to settle")
    }

    fn end(app: &AppHandle, paste: Paste, words: &str, landed: bool) {
        tauri::async_runtime::block_on(settle(app, paste, words, landed, Taken::Unknown));
    }

    const SOON: Duration = Duration::from_secs(5);

    fn run(app: &AppHandle) {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("pasted.txt");
        let mut xterm = std::process::Command::new("xterm")
            .args([
                "-title",
                "clipy-swap-target",
                "-xrm",
                "XTerm*VT100.translations: #override Ctrl<Key>v: insert-selection(CLIPBOARD)",
                "-e",
                "sh",
                "-c",
            ])
            .arg(format!("stty -echo; cat > '{}'", out.display()))
            .spawn()
            .expect("xterm");
        let mut target = None;
        wait_for("the xterm window", SOON, || {
            target = crate::linux_x11::list_windows()
                .unwrap_or_default()
                .into_iter()
                .find(|w| w.title == "clipy-swap-target")
                .map(|w| PasteTarget::Window(w.id));
            target.is_some()
        });
        let target = target.unwrap();
        let pasted = |words: &str| std::fs::read_to_string(&out).is_ok_and(|t| t.contains(words));

        // A copied image is still what Ctrl+V gives after a dictation.
        let pixels: Vec<u8> = (0..4 * 3 * 4).map(|i| if i % 4 == 3 { 255 } else { i as u8 * 5 }).collect();
        app.clipboard().write_image(&Image::new(&pixels, 4, 3)).unwrap();
        wait_for("the image in the history", SOON, || test_history(app) == ["[image]"]);
        let first = paste(app, target, "first words\n");
        end(app, first, "first words\n", true);
        wait_for("the first paste", SOON, || pasted("first words"));
        wait_for("the image to come back", SOON, || {
            app.clipboard().read_image().is_ok_and(|i| i.rgba() == pixels)
        });
        assert_eq!(text(app), None);
        // The words were kept in the history; putting the image back is not
        // a new copy of it.
        std::thread::sleep(Duration::from_secs(1));
        assert_eq!(test_history(app), ["first words\n", "[image]"]);

        // Two dictations in a row: the second must not save the first's words.
        let second = paste(app, target, "second words\n");
        end(app, second, "second words\n", true);
        let third = paste(app, target, "third words\n");
        end(app, third, "third words\n", true);
        wait_for("the third paste", SOON, || pasted("third words"));
        wait_for("the image to come back again", SOON, || {
            app.clipboard().read_image().is_ok_and(|i| i.rgba() == pixels)
        });
        std::thread::sleep(RESTORE_BLIND);
        assert!(app.clipboard().read_image().is_ok_and(|i| i.rgba() == pixels));

        // Words that did not land stay, as an ordinary copy.
        let lost = paste(app, target, "lost words\n");
        end(app, lost, "lost words\n", false);
        std::thread::sleep(RESTORE_BLIND + Duration::from_millis(500));
        assert_eq!(text(app).as_deref(), Some("lost words\n"));

        // Something copied right after a paste is never replaced.
        let fourth = paste(app, target, "fourth words\n");
        end(app, fourth, "fourth words\n", true);
        wait_for("the fourth paste", SOON, || pasted("fourth words"));
        app.clipboard().write_text("copied meanwhile").unwrap();
        std::thread::sleep(RESTORE_BLIND + Duration::from_millis(500));
        assert_eq!(text(app).as_deref(), Some("copied meanwhile"));
        assert_eq!(test_history(app)[0], "copied meanwhile");

        // Quitting right after a paste gives the copy back at once.
        let fifth = paste(app, target, "fifth words\n");
        end(app, fifth, "fifth words\n", true);
        wait_for("the fifth paste", SOON, || pasted("fifth words"));
        on_exit(app);
        assert_eq!(text(app).as_deref(), Some("copied meanwhile"));

        // An empty clipboard is empty again.
        app.clipboard().clear().unwrap();
        wait_for("an empty clipboard", SOON, || text(app).is_none());
        let sixth = paste(app, target, "sixth words\n");
        end(app, sixth, "sixth words\n", true);
        wait_for("the sixth paste", SOON, || pasted("sixth words"));
        wait_for("the words to go", SOON, || text(app).is_none());

        let _ = xterm.kill();
        let _ = xterm.wait();
    }

    #[test]
    #[ignore = "needs its own process, an X display with a window manager, and xterm"]
    fn a_dictation_gives_back_what_was_copied() {
        let display = std::env::var("CLIPY_X11_TEST_DISPLAY").expect("CLIPY_X11_TEST_DISPLAY");
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("DISPLAY", display);
        std::env::set_var("HOME", home.path());
        std::env::set_var("XDG_DATA_HOME", home.path().join("data"));
        std::env::set_var("XDG_CONFIG_HOME", home.path().join("config"));
        let mut context = tauri::generate_context!();
        context.config_mut().app.windows.clear();
        let app = tauri::Builder::default()
            .any_thread()
            .plugin(tauri_plugin_clipboard_manager::init())
            .plugin(tauri_plugin_store::Builder::default().build())
            .plugin(tauri_plugin_global_shortcut::Builder::new().build())
            .build(context)
            .expect("tauri app under X");
        let handle = app.handle().clone();
        let worker = std::thread::spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                crate::recorder_actions::init(&handle, "");
                crate::clipboard_history::init(&handle);
                run(&handle);
            }));
            handle.exit(0);
            result
        });
        app.run_return(|_, _| {});
        if let Err(panic) = worker.join().unwrap() {
            std::panic::resume_unwind(panic);
        }
    }
}
