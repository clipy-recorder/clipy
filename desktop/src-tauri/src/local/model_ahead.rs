//! A Show take's downloaded model, run while the take records.
//!
//! With a model chosen in Settings, a Local take's words come from that model
//! after Stop (`transcribe_with_model`), which used to decode the sealed MP4
//! and transcribe all of it then: the paste of a Show take waited for both.
//! Now the recording's mixed audio (the same tap that feeds Apple's live
//! session, so exactly what the MP4 holds) is copied at 16 kHz while the take
//! runs, and `dictation::ahead::Ahead` transcribes it at each pause. At Stop
//! only the words after the last pause are left.
//!
//! Only for a Talk show take, and only as a shortcut: any doubt (a chunk the
//! queue could not take, a jump in the audio clock, a take longer than the
//! copy holds, a piece the model could not transcribe, another model chosen
//! since) and `finish` returns `None`, so the take is transcribed from its
//! file exactly as before.
//!
//! The capture pump only ever calls `push`, which never blocks: a full queue
//! or a lock someone else holds marks the copy broken instead of waiting.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};
use std::sync::{Mutex, TryLockError};
use std::thread::JoinHandle;

use crate::dictation::ahead::Ahead;
use crate::dictation::{Pcm16k, PCM_RATE};
use crate::transcription_models::ChosenModel;

/// Chunks waiting for the copy thread. The mixer hands over about 1,024
/// samples at a time (about 21 ms at 48 kHz), so this holds about 10 s: far
/// more than downsampling ever falls behind, since the model works on its
/// own thread.
const QUEUE_DEPTH: usize = 512;

/// The longest take the copy holds: the talk take's own limit plus a margin.
/// A longer take (a Local recording started while a talk key was held, say)
/// falls back to the file.
const MAX_SECONDS: u64 = crate::talk::MAX_TAKE.as_secs() + 10;

/// How far a chunk may start from where the last one ended before the copy
/// stops trusting its clock, in input samples: 10 ms at 48 kHz.
const PTS_TOLERANCE: u64 = 480;

/// The longest silence the copy fills in for a gap in the audio clock (the
/// start of the take included). A longer one falls back to the file.
const MAX_PAD_SECONDS: u64 = 2;

/// True while a take's audio is being copied, so the mixer skips the copy
/// (and the mono mix) for every other recording.
static ACTIVE: AtomicBool = AtomicBool::new(false);

/// Set when the pump could not hand a chunk over (full queue, busy lock).
static DROPPED: AtomicBool = AtomicBool::new(false);

struct Chunk {
    samples: Vec<f32>,
    rate: u32,
    /// Where the chunk starts on the recording's audio clock, in samples at
    /// `rate`.
    pts: u64,
}

struct Running {
    model: ChosenModel,
    tx: SyncSender<Chunk>,
    join: JoinHandle<Fed>,
}

struct Fed {
    pcm: Vec<f32>,
    ahead: Option<Ahead>,
    broken: bool,
}

fn slot() -> &'static Mutex<Option<Running>> {
    static SLOT: Mutex<Option<Running>> = Mutex::new(None);
    &SLOT
}

/// Whether the mixer should hand its audio to `push`.
pub(crate) fn is_active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

/// Starts copying the next take's audio for `model`, which transcribes it at
/// each pause. A take already being copied is dropped first. Any failure
/// leaves nothing running, and the take is transcribed from its file.
pub(crate) fn begin(model: ChosenModel, words: Vec<String>) {
    abort();
    let ahead = match Ahead::start(model, words) {
        Ok(ahead) => ahead,
        Err(error) => {
            tracing::warn!("show take transcriber did not start: {error}");
            return;
        }
    };
    let (tx, rx) = sync_channel::<Chunk>(QUEUE_DEPTH);
    let join = match std::thread::Builder::new()
        .name("clipy-take-ahead".into())
        .spawn(move || feed(rx, ahead))
    {
        Ok(join) => join,
        Err(error) => {
            tracing::warn!("show take transcriber thread did not start: {error}");
            return;
        }
    };
    let Ok(mut guard) = slot().lock() else { return };
    *guard = Some(Running { model, tx, join });
    DROPPED.store(false, Ordering::Relaxed);
    ACTIVE.store(true, Ordering::Relaxed);
}

/// Hands one chunk of the recording's mixed mono audio over. Called from the
/// capture pump: never blocks, and anything it cannot hand over at once
/// marks the copy broken.
pub(crate) fn push(samples: &[f32], rate: u32, pts: u64) {
    if !ACTIVE.load(Ordering::Relaxed) || samples.is_empty() || rate == 0 {
        return;
    }
    let guard = match slot().try_lock() {
        Ok(guard) => guard,
        Err(TryLockError::WouldBlock) => {
            DROPPED.store(true, Ordering::Relaxed);
            return;
        }
        Err(TryLockError::Poisoned(_)) => return,
    };
    let Some(running) = guard.as_ref() else { return };
    let chunk = Chunk {
        samples: samples.to_vec(),
        rate,
        pts,
    };
    match running.tx.try_send(chunk) {
        Ok(()) => {}
        Err(TrySendError::Full(_)) => DROPPED.store(true, Ordering::Relaxed),
        Err(TrySendError::Disconnected(_)) => {}
    }
}

/// The take's 16 kHz audio and the transcriber that worked through it, when
/// both are complete and the transcriber used `model`. Call once the capture
/// pump has stopped (after `metadata.json` exists). Blocking: waits for the
/// copy thread to take the last chunks. `None` means transcribe the file.
pub(crate) fn finish(model: ChosenModel) -> Option<(Vec<f32>, Ahead)> {
    let running = slot().lock().ok()?.take()?;
    ACTIVE.store(false, Ordering::Relaxed);
    let Running { model: used, tx, join } = running;
    drop(tx);
    let fed = join.join().ok()?;
    let dropped = DROPPED.swap(false, Ordering::Relaxed);
    if fed.broken || dropped || used != model {
        tracing::info!(
            broken = fed.broken,
            dropped,
            same_model = used == model,
            "show take transcribed from its file"
        );
        return None;
    }
    Some((fed.pcm, fed.ahead?))
}

/// Drops the copy and its transcriber without waiting (a discarded take, or
/// the end of its processing job). A no-op when nothing runs.
pub(crate) fn abort() {
    ACTIVE.store(false, Ordering::Relaxed);
    let running = match slot().lock() {
        Ok(mut guard) => guard.take(),
        Err(_) => None,
    };
    // Dropping the sender ends the copy thread, which drops the transcriber;
    // its `Drop` cancels the piece in progress. Not joined: nothing waits.
    drop(running);
}

/// The copy thread: downsamples each chunk into the 16 kHz copy, in order,
/// and offers the copy to the transcriber.
fn feed(rx: Receiver<Chunk>, ahead: Ahead) -> Fed {
    let mut pcm = Pcm16k::new(MAX_SECONDS);
    let mut ahead = Some(ahead);
    let mut clock = AudioClock::default();
    let mut broken = false;
    let cap = (MAX_SECONDS * u64::from(PCM_RATE)) as usize;
    for chunk in rx {
        if broken {
            // Keep taking chunks so the pump never fills the queue.
            continue;
        }
        match clock.place(chunk.pts, chunk.samples.len() as u64, chunk.rate) {
            Place::Next => {}
            Place::Pad(silence) => pcm.push(&vec![0.0; silence as usize], chunk.rate),
            Place::Broken => {
                broken = true;
                // Stops the transcriber's work on a copy that is no longer used.
                ahead = None;
                continue;
            }
        }
        pcm.push(&chunk.samples, chunk.rate);
        if pcm.samples().len() >= cap {
            broken = true;
            ahead = None;
            continue;
        }
        if let Some(ahead) = ahead.as_mut() {
            ahead.offer(pcm.samples());
        }
    }
    let (pcm, truncated) = pcm.finish();
    Fed {
        pcm,
        ahead,
        broken: broken || truncated,
    }
}

/// Where a chunk goes on the copy's timeline.
#[derive(Debug, PartialEq, Eq)]
enum Place {
    /// Right after the last chunk.
    Next,
    /// After this many samples of silence (a gap in the audio clock).
    Pad(u64),
    /// The clock went backwards, jumped too far or changed rate.
    Broken,
}

/// Keeps the copy on the recording's audio clock, so a word in the copy is
/// at the same time as in the file.
#[derive(Debug, Default)]
struct AudioClock {
    /// The input sample the next chunk should start at, and the rate.
    next: Option<(u64, u32)>,
}

impl AudioClock {
    fn place(&mut self, pts: u64, len: u64, rate: u32) -> Place {
        // The take's audio starts at 0: anything before its first chunk is
        // silence in the file too.
        let expected = match self.next {
            None => 0,
            Some((_, known)) if known != rate => return Place::Broken,
            Some((expected, _)) => expected,
        };
        let place = if pts + PTS_TOLERANCE < expected {
            return Place::Broken;
        } else if pts > expected + PTS_TOLERANCE {
            let gap = pts - expected;
            if gap > MAX_PAD_SECONDS * u64::from(rate) {
                return Place::Broken;
            }
            Place::Pad(gap)
        } else {
            // Jitter within the tolerance is ignored: the copy keeps its own
            // contiguous count, which is what the mixer's frames are.
            Place::Next
        };
        let gap = match place {
            Place::Pad(gap) => gap,
            _ => 0,
        };
        self.next = Some((expected + gap + len, rate));
        place
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    #[test]
    fn contiguous_chunks_follow_each_other() {
        let mut clock = AudioClock::default();
        assert_eq!(clock.place(0, 1024, RATE), Place::Next);
        assert_eq!(clock.place(1024, 1024, RATE), Place::Next);
        assert_eq!(clock.place(2048, 1024, RATE), Place::Next);
    }

    #[test]
    fn a_late_first_chunk_is_padded_from_zero() {
        let mut clock = AudioClock::default();
        assert_eq!(clock.place(4800, 1024, RATE), Place::Pad(4800));
        assert_eq!(clock.place(5824, 1024, RATE), Place::Next);
    }

    #[test]
    fn jitter_within_the_tolerance_is_ignored() {
        let mut clock = AudioClock::default();
        assert_eq!(clock.place(0, 1024, RATE), Place::Next);
        assert_eq!(clock.place(1024 + 100, 1024, RATE), Place::Next);
        assert_eq!(clock.place(2048 - 100, 1024, RATE), Place::Next);
    }

    #[test]
    fn a_gap_is_filled_with_silence() {
        let mut clock = AudioClock::default();
        assert_eq!(clock.place(0, 1024, RATE), Place::Next);
        assert_eq!(clock.place(1024 + 9600, 1024, RATE), Place::Pad(9600));
        assert_eq!(clock.place(1024 + 9600 + 1024, 1024, RATE), Place::Next);
    }

    #[test]
    fn a_long_gap_a_step_back_or_a_new_rate_breaks_the_copy() {
        let mut clock = AudioClock::default();
        assert_eq!(clock.place(0, 1024, RATE), Place::Next);
        assert_eq!(clock.place(1024 + 3 * 48_000, 1024, RATE), Place::Broken);

        let mut clock = AudioClock::default();
        assert_eq!(clock.place(48_000, 1024, RATE), Place::Pad(48_000));
        assert_eq!(clock.place(10_000, 1024, RATE), Place::Broken);

        let mut clock = AudioClock::default();
        assert_eq!(clock.place(0, 1024, RATE), Place::Next);
        assert_eq!(clock.place(1024, 1024, 44_100), Place::Broken);

        let mut clock = AudioClock::default();
        assert_eq!(clock.place(5 * 48_000, 1024, RATE), Place::Broken, "a start far past zero");
    }
}
