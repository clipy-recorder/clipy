//! What a Windows or Linux computer plays, all apps together, Clipy's own
//! sounds included: the loopback that recordings use for system audio.
//!
//! Neither system shows a sign for it, so it is open during every take and for
//! a moment longer. The microphone's audio is only touched while something can
//! be heard in it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use tokio::sync::mpsc::error::TryRecvError;

use super::align::{Hears, Played, To16k};
#[cfg(target_os = "linux")]
use crate::capture::linux::LoopbackCapturer;
#[cfg(target_os = "windows")]
use crate::capture::windows::LoopbackCapturer;

/// It goes on for this long after a take: Do mode listens again after a task.
const LINGERS: Duration = Duration::from_secs(10);
/// The speakers can be others by now, and it stays with the old ones.
const STALE: Duration = Duration::from_secs(60);
/// After a capture that did not start or ended by itself.
const TRIES_AGAIN: Duration = Duration::from_secs(5);
/// A capture that takes longer to begin must not keep the person unheard.
const GIVES_UP: Duration = Duration::from_millis(1_500);
/// Windows sends nothing at all while nothing plays.
const SILENT: Duration = Duration::from_millis(100);
/// Quiet for this long, the microphone goes on as it is. Longer than a room
/// echoes, and than most pauses in a video.
const QUIET: Duration = Duration::from_millis(1_500);
/// -60 dB: quieter than that no microphone hears the speakers.
const AUDIBLE: f32 = 0.001;
const LOOKS_EVERY: Duration = Duration::from_millis(5);

struct Shared {
    played: Played,
    hears: Hears,
    /// Since when it is [`Hears::Soon`].
    asked: Instant,
    /// Takes that listen.
    takes: usize,
    last: Option<Instant>,
    /// The last capture did not start or ended by itself. No take waits for
    /// the next one: a computer without a sound server never has any.
    broke: bool,
}

static SHARED: Mutex<Option<Shared>> = parking_lot::const_mutex(None);
static WATCHING: AtomicBool = AtomicBool::new(false);
/// The capture runs.
static OPEN: AtomicBool = AtomicBool::new(false);

fn change<T>(with: impl FnOnce(&mut Shared) -> T) -> T {
    with(SHARED.lock().get_or_insert_with(|| Shared {
        played: Played::default(),
        hears: Hears::Nothing,
        asked: Instant::now(),
        takes: 0,
        last: None,
        broke: false,
    }))
}

fn soon(shared: &mut Shared) {
    if shared.broke {
        return;
    }
    shared.hears = Hears::Soon;
    shared.asked = Instant::now();
    shared.played = Played::default();
}

pub(super) fn with<T>(read: impl FnOnce(&Played, Hears) -> T) -> T {
    change(|shared| {
        let late = shared.hears == Hears::Soon && shared.asked.elapsed() > GIVES_UP;
        read(&shared.played, if late { Hears::Nothing } else { shared.hears })
    })
}

/// A take listens from now on.
pub(super) fn want() {
    change(|shared| {
        shared.takes += 1;
        if !OPEN.load(Ordering::SeqCst) {
            soon(shared);
        }
    });
    if WATCHING.swap(true, Ordering::SeqCst) {
        return;
    }
    let spawned = std::thread::Builder::new().name("clipy-played".into()).spawn(|| {
        // The capture hands its audio on in a task.
        let runtime = tauri::async_runtime::handle();
        let _inside = runtime.inner().enter();
        watch();
    });
    if spawned.is_err() {
        WATCHING.store(false, Ordering::SeqCst);
        change(|shared| shared.hears = Hears::Nothing);
    }
}

/// It is over.
pub(super) fn enough() {
    change(|shared| {
        shared.takes = shared.takes.saturating_sub(1);
        shared.last = Some(Instant::now());
    });
}

/// Keeps the capture open while a take listens. Ends once nobody needs it.
fn watch() {
    loop {
        match LoopbackCapturer::start() {
            Ok((capturer, chunks)) => {
                OPEN.store(true, Ordering::SeqCst);
                change(|shared| shared.broke = false);
                let whole = listen(chunks);
                OPEN.store(false, Ordering::SeqCst);
                change(|shared| shared.broke = !whole);
                let _ = capturer.stop();
            }
            Err(error) => {
                tracing::warn!("what the computer plays could not be captured: {error:#}");
                change(|shared| shared.broke = true);
            }
        }
        let wanted = change(|shared| {
            shared.hears = Hears::Nothing;
            shared.takes > 0
        });
        if !wanted {
            WATCHING.store(false, Ordering::SeqCst);
            // A take that began meanwhile found this thread still there.
            if change(|shared| shared.takes) == 0 || WATCHING.swap(true, Ordering::SeqCst) {
                return;
            }
        } else if change(|shared| shared.broke) {
            std::thread::sleep(TRIES_AGAIN);
        }
        change(|shared| {
            if shared.takes > 0 {
                soon(shared);
            }
        });
    }
}

/// Until nobody needs it, or it is an old one and no take is on. False: it
/// broke.
fn listen(mut chunks: tokio::sync::mpsc::Receiver<super::PlayedChunk>) -> bool {
    let mut to16k = To16k::default();
    let opened = Instant::now();
    let mut sounded: Option<Instant> = None;
    loop {
        let mut came = false;
        loop {
            let chunk = match chunks.try_recv() {
                Ok(chunk) => chunk,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return false,
            };
            came = true;
            let mono = crate::dictation::downmix(&chunk.samples, chunk.channels);
            if mono.iter().any(|s| s.abs() > AUDIBLE) {
                sounded = Some(Instant::now());
            }
            let (samples, older) = to16k.push(&mono, chunk.sample_rate);
            let at = super::secs(chunk.recorded_at) - older;
            change(|shared| shared.played.add(samples, at));
        }
        let over = change(|shared| {
            let sounds = sounded.is_some_and(|at| at.elapsed() < QUIET);
            if sounds {
                shared.hears = Hears::Yes;
            } else if came || opened.elapsed() > SILENT {
                shared.hears = Hears::Nothing;
            }
            let since = shared.last.map_or(Duration::ZERO, |at| at.elapsed());
            shared.takes == 0 && (since > LINGERS || opened.elapsed() > STALE)
        });
        if over {
            return true;
        }
        std::thread::sleep(LOOKS_EVERY);
    }
}
