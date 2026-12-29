//! What the Mac plays, all apps together, Clipy's own sounds included.
//!
//! ScreenCaptureKit captures it under the Screen Recording permission Clipy
//! has anyway (never asked for here). macOS shows its recording sign for it, so
//! it runs only while a take listens and another app plays, and a moment longer:
//! Do mode listens again after each task.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use cidre::{arc, cm, core_audio::hardware::System, ns, sc};
use parking_lot::Mutex;

use super::align::{Hears, Played, To16k};
use crate::capture::sck_stream::{SckStream, StreamSample};

/// It goes on for this long after a take, or after the last sound.
const LINGERS: Duration = Duration::from_secs(10);
const LOOKS_EVERY: Duration = Duration::from_millis(250);
/// After a capture that did not start or ended by itself.
const TRIES_AGAIN: Duration = Duration::from_secs(5);
/// A capture that takes longer to begin must not keep the person unheard.
const GIVES_UP: Duration = Duration::from_millis(1_500);

struct Shared {
    played: Played,
    hears: Hears,
    /// Since when it is [`Hears::Soon`].
    asked: Instant,
    /// Takes that listen.
    takes: usize,
    last: Option<Instant>,
}

static SHARED: Mutex<Option<Shared>> = parking_lot::const_mutex(None);
static WATCHER: Mutex<Option<std::thread::Thread>> = parking_lot::const_mutex(None);
static WATCHING: AtomicBool = AtomicBool::new(false);
/// The capture ended by itself.
static BROKE: AtomicBool = AtomicBool::new(false);

fn change<T>(with: impl FnOnce(&mut Shared) -> T) -> T {
    with(SHARED.lock().get_or_insert_with(|| Shared {
        played: Played::default(),
        hears: Hears::Nothing,
        asked: Instant::now(),
        takes: 0,
        last: None,
    }))
}

fn soon(shared: &mut Shared) {
    if shared.hears == Hears::Nothing {
        shared.hears = Hears::Soon;
        shared.asked = Instant::now();
        shared.played = Played::default();
    }
}

pub(super) fn with<T>(read: impl FnOnce(&Played, Hears) -> T) -> T {
    change(|shared| {
        let late = shared.hears == Hears::Soon && shared.asked.elapsed() > GIVES_UP;
        read(&shared.played, if late { Hears::Nothing } else { shared.hears })
    })
}

fn can_hear() -> bool {
    scap_screencapturekit::is_system_audio_supported() && scap_screencapturekit::has_permission()
}

/// A take listens from now on.
pub(super) fn want() {
    let can_hear = can_hear();
    let plays = can_hear && others_play();
    change(|shared| {
        shared.takes += 1;
        if plays {
            soon(shared);
        }
    });
    if let Some(watcher) = WATCHER.lock().as_ref() {
        watcher.unpark();
    }
    if !can_hear || WATCHING.swap(true, Ordering::SeqCst) {
        return;
    }
    let spawned = std::thread::Builder::new().name("clipy-played".into()).spawn(watch);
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

/// Does another app play sound? Asked of the apps, not of the speakers: those
/// also run for Clipy's own start sound. Before macOS 14.2 only they can tell.
fn others_play() -> bool {
    let me = std::process::id() as i32;
    match System::processes() {
        Ok(apps) => apps
            .iter()
            .any(|app| app.is_running_output().unwrap_or(false) && app.pid().is_ok_and(|pid| pid != me)),
        Err(_) => speakers_run(),
    }
}

fn speakers_run() -> bool {
    use cidre::core_audio::PropSelector;
    // kAudioDevicePropertyDeviceIsRunningSomewhere
    let running = PropSelector(u32::from_be_bytes(*b"gone")).global_addr();
    System::default_output_device().is_ok_and(|device| device.prop::<u32>(&running).is_ok_and(|on| on != 0))
}

/// Opens and closes the capture. Ends once nobody needs it.
fn watch() {
    *WATCHER.lock() = Some(std::thread::current());
    let mut stream: Option<SckStream> = None;
    let mut sounded = Instant::now();
    let mut failed: Option<Instant> = None;
    loop {
        let plays = others_play();
        if plays {
            sounded = Instant::now();
        }
        let (takes, last) = change(|shared| (shared.takes, shared.last));
        if BROKE.swap(false, Ordering::SeqCst) {
            stream = None;
            failed = Some(Instant::now());
            change(|shared| shared.hears = Hears::Nothing);
        }
        let rests = failed.is_some_and(|at| at.elapsed() < TRIES_AGAIN);
        if stream.is_none() && takes > 0 && plays && !rests {
            change(soon);
            match tauri::async_runtime::block_on(open()) {
                Ok(opened) => stream = Some(opened),
                Err(error) => {
                    tracing::warn!("what the Mac plays could not be captured: {error:#}");
                    failed = Some(Instant::now());
                    change(|shared| shared.hears = Hears::Nothing);
                }
            }
        }
        let over = takes == 0 && last.is_none_or(|at| at.elapsed() > LINGERS);
        if over || (stream.is_some() && sounded.elapsed() > LINGERS) {
            change(|shared| shared.hears = Hears::Nothing);
            if let Some(stream) = stream.take() {
                if let Err(error) = tauri::async_runtime::block_on(stream.stop()) {
                    tracing::debug!("the capture of what the Mac plays did not stop: {error:?}");
                }
            }
        }
        if over {
            WATCHING.store(false, Ordering::SeqCst);
            // A take that began meanwhile found this thread still there.
            if change(|shared| shared.takes) == 0 || WATCHING.swap(true, Ordering::SeqCst) {
                return;
            }
        }
        std::thread::park_timeout(LOOKS_EVERY);
    }
}

async fn open() -> Result<SckStream> {
    let content = sc::ShareableContent::current().await.map_err(|e| anyhow!("content: {e:?}"))?;
    let displays = content.displays();
    let display = displays.iter().next().ok_or_else(|| anyhow!("no display"))?;
    let none = ns::Array::<sc::Window>::new();
    let filter = sc::ContentFilter::with_display_excluding_windows(display, &none);
    let mut config = sc::StreamCfg::new();
    // There is no capture without pictures: the smallest and fewest, and
    // nobody reads them.
    config.set_width(2);
    config.set_height(2);
    config.set_minimum_frame_interval(cm::Time::new(10, 1));
    // SAFETY: `can_hear` checked for macOS 13, which these need.
    unsafe {
        config.set_captures_audio(true);
        config.set_sample_rate(16_000);
        config.set_channel_count(1);
        config.set_excludes_current_process_audio(false);
    }
    let mut to16k = To16k::default();
    let heard = move |sample: StreamSample<'_>| {
        let StreamSample::Audio(sound) = sample else { return };
        let at = sound.pts().as_secs();
        let Some((mono, rate)) = mono(sound) else { return };
        let (samples, older) = to16k.push(&mono, rate);
        change(|shared| {
            if shared.hears != Hears::Nothing {
                shared.hears = Hears::Yes;
                shared.played.add(samples, at - older);
            }
        });
    };
    let ended = |error: &ns::Error| {
        tracing::warn!("the capture of what the Mac plays ended: {error:?}");
        BROKE.store(true, Ordering::SeqCst);
    };
    BROKE.store(false, Ordering::SeqCst);
    let stream = SckStream::build(&filter, &config, true, heard, ended).map_err(|e: arc::R<ns::Error>| anyhow!("build: {e:?}"))?;
    stream.start().await.map_err(|e| anyhow!("start: {e:?}"))?;
    Ok(stream)
}

/// The samples of one buffer as mono, and their rate.
fn mono(sound: &cm::SampleBuf) -> Option<(Vec<f32>, u32)> {
    let format = sound.format_desc()?.stream_basic_desc()?;
    if format.bits_per_channel != 32 {
        return None;
    }
    let rate = format.sample_rate.round() as u32;
    let buffers = sound.audio_buf_list::<2>().ok()?;
    let list = buffers.list();
    let count = (list.number_buffers as usize).min(list.buffers.len());
    let mut sum: Vec<f32> = Vec::new();
    for buffer in &list.buffers[..count] {
        if buffer.data.is_null() {
            return None;
        }
        // SAFETY: Core Audio says that it points to so many bytes, aligned for
        // f32, and `buffers` keeps them.
        let samples = unsafe {
            std::slice::from_raw_parts(buffer.data as *const f32, buffer.data_bytes_size as usize / 4)
        };
        let part = crate::dictation::downmix(samples, buffer.number_channels as u16);
        if sum.is_empty() {
            sum = part;
        } else {
            sum.iter_mut().zip(&part).for_each(|(a, b)| *a += b);
        }
    }
    sum.iter_mut().for_each(|s| *s /= count.max(1) as f32);
    Some((sum, rate))
}
