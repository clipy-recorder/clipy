//! Dictate and Do hear the person, not the computer.
//!
//! With speakers on, the microphone also hears what they play: a video's words
//! became a task for Do. While another app plays sound,
//! that sound is captured as well (`played`: ScreenCaptureKit on a Mac, the
//! loopback of the speakers elsewhere) and taken out of the microphone's
//! (`align`, `cancel`). When nothing plays, or its sound cannot be captured,
//! the microphone's audio goes on untouched.
//!
//! Not macOS's own voice processing: opening it can take seconds, which would
//! cost the first words of every take, it turns other apps down, and it only
//! works with the microphone of the Sound settings. Skyfall (MIT) does the
//! same in its own way for the other microphones, and showed that it works.
//!
//! What was captured is used for this and never kept, transcribed or sent.
//! Recordings are not touched: their system sound is a choice of its own.

pub mod align;
pub mod cancel;
#[cfg(target_os = "macos")]
mod played;
#[cfg(any(target_os = "windows", target_os = "linux"))]
#[path = "loopback.rs"]
mod played;

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
pub(crate) use take::Take;

/// A time of the Mac's own clock in seconds, as the captures stamp it.
#[cfg(target_os = "macos")]
pub(crate) fn secs(mach: u64) -> f64 {
    static TICK: std::sync::OnceLock<f64> = std::sync::OnceLock::new();
    let tick = TICK.get_or_init(|| {
        let base = cidre::mach::TimeBaseInfo::new();
        f64::from(base.numer.max(1)) / f64::from(base.denom.max(1)) / 1e9
    });
    mach as f64 * tick
}

#[cfg(target_os = "linux")]
use crate::capture::linux::AudioChunk as PlayedChunk;
#[cfg(target_os = "windows")]
use crate::capture::windows::AudioChunk as PlayedChunk;

/// A time in seconds, on one clock for both captures.
#[cfg(any(target_os = "windows", target_os = "linux"))]
pub(crate) fn secs(at: std::time::Instant) -> f64 {
    static ZERO: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let zero = *ZERO.get_or_init(std::time::Instant::now);
    match at.checked_duration_since(zero) {
        Some(since) => since.as_secs_f64(),
        None => -zero.duration_since(at).as_secs_f64(),
    }
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
mod take {
    use std::time::{Duration, Instant};

    use parking_lot::Mutex;

    use super::align::{Aligner, Hears, To16k, RATE};
    use super::cancel::Canceller;
    use super::played;

    /// What the last take learned about the room. The next one starts with it.
    static ROOM: Mutex<Option<Box<Canceller>>> = parking_lot::const_mutex(None);
    /// The end of a take waits this long for what was played last.
    const LAST_WAIT: Duration = Duration::from_millis(150);

    /// One take's microphone.
    pub(crate) struct Take {
        /// Something played since the take began.
        aligner: Option<Aligner>,
        to16k: To16k,
    }

    impl Take {
        /// Call it before the microphone opens.
        pub(crate) fn begin() -> Self {
            played::want();
            Self {
                aligner: None,
                to16k: To16k::default(),
            }
        }

        /// What the microphone heard at `at` (`secs`). None: use it as it is.
        /// Else 16 kHz mono without what the computer played, a little later.
        pub(crate) fn heard(&mut self, mono: &[f32], rate: u32, at: f64) -> Option<Vec<f32>> {
            played::with(|played, hears| {
                if self.aligner.is_none() {
                    if hears == Hears::Nothing {
                        return None;
                    }
                    tracing::info!("the computer plays sound: it is taken out of the microphone's");
                    self.aligner = Some(Aligner::new(ROOM.lock().take()));
                }
                let aligner = self.aligner.as_mut()?;
                let (samples, older) = self.to16k.push(mono, rate);
                aligner.heard(&samples, at - older);
                if hears != Hears::Nothing {
                    return Some(aligner.ready(played, hears));
                }
                // It is quiet again: the words need not come later any more.
                let rest = aligner.rest(played, hears);
                *ROOM.lock() = self.aligner.take().map(Aligner::canceller);
                self.to16k = To16k::default();
                Some(rest)
            })
        }

        /// How much later than the microphone it is, in milliseconds.
        pub(crate) fn behind_ms(&self) -> u64 {
            self.aligner.as_ref().map_or(0, Aligner::behind_ms)
        }

        /// The end of the take, once the microphone is closed. Blocking, for a
        /// moment.
        pub(crate) fn finish(&mut self) -> Vec<f32> {
            let Some(mut aligner) = self.aligner.take() else {
                return Vec::new();
            };
            let began = Instant::now();
            while began.elapsed() < LAST_WAIT && !played::with(|played, hears| aligner.can_finish(played, hears)) {
                std::thread::sleep(Duration::from_millis(5));
            }
            let rest = played::with(|played, hears| aligner.rest(played, hears));
            tracing::info!(
                waited_ms = began.elapsed().as_millis() as u64,
                seconds = rest.len() as f64 / RATE,
                "the computer's sound was taken out"
            );
            *ROOM.lock() = Some(aligner.canceller());
            rest
        }
    }

    impl Drop for Take {
        fn drop(&mut self) {
            if let Some(aligner) = self.aligner.take() {
                *ROOM.lock() = Some(aligner.canceller());
            }
            played::enough();
        }
    }
}

#[cfg(test)]
mod tests;
