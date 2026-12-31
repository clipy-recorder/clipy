//! Do mode: one tap of the Do key, and Clipy listens for one task after the
//! other. A task starts when the person pauses; once it is done, Clipy
//! listens again. It ends with another tap, Esc, a while without a word, or a
//! task that did not simply get done (its card stays on screen to be read).
//!
//! The microphone is closed while a task runs. The key loop in `talk.rs`
//! drives this; the capture threads feed [`Ear`].

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use clipy_local_act::Ending;
use parking_lot::Mutex;

/// A pause this long ends a task. People stop for less between words.
const END_PAUSE: usize = RATE * 7 / 10;
/// After "open the" people look for the word.
const OPEN_PAUSE: usize = RATE * 16 / 10;
/// A pause shorter than this is none: what was thought about the words before
/// it no longer holds.
const GOES_ON: usize = RATE * 2 / 10;
/// Without a word for this long, Do mode is over.
const NOBODY_TALKS: Duration = Duration::from_secs(15);
/// When no pause can be made out, a task starts after this long.
const LONGEST: Duration = Duration::from_secs(60);

const RATE: usize = crate::dictation::PCM_RATE as usize;
const LOOK_EVERY: usize = RATE / 10;
/// How far back a look goes. What was said before is known already.
const LOOK_BACK: usize = RATE * 20;

static ON: AtomicBool = AtomicBool::new(false);
/// Off only while the key is held to say something to the task that runs.
static LENT: AtomicBool = AtomicBool::new(false);
/// A task was handed over and has not ended.
static BUSY: AtomicBool = AtomicBool::new(false);
/// Do mode was just turned on: its first take has not begun.
static FIRST: AtomicBool = AtomicBool::new(false);
/// Takes in a row that had no words in them.
static EMPTY: AtomicU8 = AtomicU8::new(0);
/// Esc was pressed after the words were said and before their task began.
static DROPPED: AtomicBool = AtomicBool::new(false);
/// The take that is starting is for a task.
static FOR_A_TASK: AtomicBool = AtomicBool::new(false);
static HEARD: AtomicU8 = AtomicU8::new(NOTHING);
/// The pause that ends the task, in samples, by how its words end so far.
static PAUSE: AtomicUsize = AtomicUsize::new(END_PAUSE);
/// When the last word of the take was said, for the timings of its run.
static LAST_WORD: Mutex<Option<Instant>> = parking_lot::const_mutex(None);
/// This take follows a task that got done, so nothing was asked.
static AFTER_DONE: AtomicBool = AtomicBool::new(false);

const NOTHING: u8 = 0;
const TALKING: u8 = 1;
const PAUSED: u8 = 2;

pub(crate) fn on() -> bool {
    ON.load(Ordering::SeqCst)
}

pub(crate) fn turn_on() {
    if !ON.swap(true, Ordering::SeqCst) {
        FIRST.store(true, Ordering::SeqCst);
        AFTER_DONE.store(false, Ordering::SeqCst);
        EMPTY.store(0, Ordering::SeqCst);
        tracing::info!("Do mode on");
    }
}

pub(crate) fn off() {
    LENT.store(false, Ordering::SeqCst);
    if ON.swap(false, Ordering::SeqCst) {
        tracing::info!("Do mode off");
    }
}

/// The key is held during a task, to say something to it. A held key ends its
/// take itself, so Do mode is off for that, and on again after the task.
pub(crate) fn lend() {
    // It can be lent already: a task can be told more than one thing.
    let on = on() || LENT.load(Ordering::SeqCst);
    off();
    LENT.store(on, Ordering::SeqCst);
}

/// Esc while the words become text: they are not done, and Do mode is over.
pub(crate) fn drop_words() {
    if !DROPPED.swap(true, Ordering::SeqCst) {
        tracing::info!("Do: the words were dropped with Esc");
    }
    off();
}

pub(crate) fn words_dropped() -> bool {
    DROPPED.load(Ordering::SeqCst)
}

/// The words of a take became a task.
pub(crate) fn task_begins() {
    EMPTY.store(0, Ordering::SeqCst);
    BUSY.store(true, Ordering::SeqCst);
}

/// A take had a sound and no words. A cough is fine once; a noise that goes
/// on must not keep the microphone open.
pub(crate) fn heard_no_words() {
    if EMPTY.fetch_add(1, Ordering::SeqCst) >= 1 {
        off();
    }
}

/// It is over. Anything but done is for the person to read first.
pub(crate) fn task_over(done: bool) {
    AFTER_DONE.store(done, Ordering::SeqCst);
    if !done {
        off();
    } else if LENT.swap(false, Ordering::SeqCst) {
        ON.store(true, Ordering::SeqCst);
    }
    BUSY.store(false, Ordering::SeqCst);
}

/// Time to open the microphone again, if no take is on.
pub(crate) fn may_listen() -> bool {
    on() && !BUSY.load(Ordering::SeqCst)
}

/// Called before the microphone opens. True when the start sound plays: not
/// for the takes that Do mode begins by itself.
pub(crate) fn take_begins(for_a_task: bool) -> bool {
    FOR_A_TASK.store(for_a_task, Ordering::SeqCst);
    HEARD.store(NOTHING, Ordering::SeqCst);
    PAUSE.store(END_PAUSE, Ordering::SeqCst);
    *LAST_WORD.lock() = None;
    DROPPED.store(false, Ordering::SeqCst);
    !for_a_task || !on() || FIRST.swap(false, Ordering::SeqCst)
}

/// This take listens by itself after a task that got done.
pub(crate) fn after_a_done_task() -> bool {
    on() && AFTER_DONE.load(Ordering::SeqCst)
}

/// The words so far, at a short pause that still lasts: they say how long it
/// has to be to end the task.
pub(crate) fn words_end(ending: Ending) {
    PAUSE.store(pause_after(ending), Ordering::SeqCst);
}

fn pause_after(ending: Ending) -> usize {
    match ending {
        // The words are here, and that took a pause.
        Ending::Whole => GOES_ON,
        Ending::Open => OPEN_PAUSE,
        Ending::Unsure => END_PAUSE,
    }
}

/// When the last word of the take was said, as far as is known.
pub(crate) fn last_word() -> Option<Instant> {
    *LAST_WORD.lock()
}

/// Nothing was said in this take so far.
pub(crate) fn nothing_said() -> bool {
    HEARD.load(Ordering::SeqCst) == NOTHING
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    /// The task was said: end the take and do it.
    Run,
    /// Nobody talks: end the take and Do mode.
    Quiet,
}

/// What a hands-free take for a task does next, `elapsed` after it began.
pub(crate) fn step(elapsed: Duration) -> Option<Step> {
    next(HEARD.load(Ordering::SeqCst), elapsed)
}

fn next(heard: u8, elapsed: Duration) -> Option<Step> {
    match heard {
        PAUSED => Some(Step::Run),
        NOTHING if elapsed >= NOBODY_TALKS => Some(Step::Quiet),
        _ if elapsed >= LONGEST => Some(Step::Run),
        _ => None,
    }
}

/// Hears in the microphone's audio when a task has been said.
#[derive(Default)]
pub(crate) struct Ear {
    looked: usize,
}

impl Ear {
    /// Called with the whole take so far, 16 kHz mono, which is `behind_ms`
    /// behind the microphone; cheap between looks.
    pub(crate) fn offer(&mut self, pcm: &[f32], behind_ms: u64) {
        crate::act::pointing::audio(pcm.len() as u64 * 1000 / u64::from(crate::dictation::PCM_RATE) + behind_ms);
        if pcm.len() < self.looked + LOOK_EVERY || !FOR_A_TASK.load(Ordering::SeqCst) {
            return;
        }
        self.looked = pcm.len();
        let before = HEARD.load(Ordering::SeqCst);
        let recent = &pcm[pcm.len().saturating_sub(LOOK_BACK)..];
        let quiet = quiet(recent);
        if let Some(quiet) = quiet {
            let ago = Duration::from_millis(quiet as u64 * 1000 / RATE as u64 + behind_ms);
            *LAST_WORD.lock() = Instant::now().checked_sub(ago);
        }
        if quiet.is_some_and(|quiet| quiet < GOES_ON) {
            PAUSE.store(END_PAUSE, Ordering::SeqCst);
        }
        let now = judge(before, quiet, PAUSE.load(Ordering::SeqCst));
        if now != before {
            HEARD.store(now, Ordering::SeqCst);
        }
    }
}

/// How long nobody has talked, in samples.
fn quiet(recent: &[f32]) -> Option<usize> {
    crate::dictation::speech_end(recent).map(|end| recent.len() - end)
}

/// `quiet`: how long nobody has talked. `pause`: how long that has to be.
fn judge(before: u8, quiet: Option<usize>, pause: usize) -> u8 {
    match quiet {
        // Speech from before what is looked at, or a room too loud to tell.
        None => before,
        Some(quiet) if quiet >= pause => PAUSED,
        Some(_) => TALKING,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn audio(spans: &[(f64, f32)], room: f32) -> Vec<f32> {
        let mut pcm = Vec::new();
        for &(sec, loud) in spans {
            let from = pcm.len();
            let n = (sec * RATE as f64) as usize;
            pcm.extend((from..from + n).map(|i| {
                (i as f32 * 0.07).sin() * loud + (i as f32 * 0.9).sin() * room
            }));
        }
        pcm
    }

    /// What is known after each tenth of a second.
    fn hear(pcm: &[f32]) -> Vec<u8> {
        let mut heard = NOTHING;
        (LOOK_EVERY..=pcm.len())
            .step_by(LOOK_EVERY)
            .map(|end| {
                let recent = &pcm[end.saturating_sub(LOOK_BACK)..end];
                heard = judge(heard, quiet(recent), END_PAUSE);
                heard
            })
            .collect()
    }

    #[test]
    fn a_task_ends_at_a_pause_and_not_between_words() {
        for room in [0.0, 0.02, 0.08, 0.2] {
            let said = audio(&[(1.0, 0.0), (0.8, 0.5), (0.4, 0.0), (0.9, 0.5), (1.0, 0.0)], room);
            let heard = hear(&said);
            let first = |what| heard.iter().position(|h| *h == what).map(|i| (i + 1) * 100);
            assert!((1000..=1300).contains(&first(TALKING).unwrap()), "{room} {heard:?}");
            assert!((3700..=4000).contains(&first(PAUSED).unwrap()), "{room} {heard:?}");
        }
    }

    /// How the words end decides how long the pause has to be.
    #[test]
    fn a_whole_command_ends_sooner_and_an_open_one_later() {
        let said = audio(&[(1.0, 0.0), (0.8, 0.5), (1.8, 0.0)], 0.0);
        let ended = |ending| {
            let ends = (LOOK_EVERY..=said.len()).step_by(LOOK_EVERY).find(|&end| {
                // The words come 0.4 s after the last one was said.
                let pause = if end < RATE * 22 / 10 { END_PAUSE } else { pause_after(ending) };
                judge(TALKING, quiet(&said[..end]), pause) == PAUSED
            });
            ends.unwrap() * 1000 / RATE
        };
        assert!((2200..=2300).contains(&ended(Ending::Whole)));
        assert!((2400..=2700).contains(&ended(Ending::Unsure)));
        assert!((3300..=3600).contains(&ended(Ending::Open)));
    }

    #[test]
    fn silence_and_a_steady_noise_are_not_a_task() {
        assert!(hear(&audio(&[(3.0, 0.0)], 0.0)).iter().all(|h| *h == NOTHING));
        assert!(hear(&audio(&[(3.0, 0.0)], 0.2)).iter().all(|h| *h == NOTHING));
    }

    /// A hiss, as from a fan, and not a tone.
    fn hiss(pcm: &mut [f32], loud: f32) {
        let mut x = 1u32;
        for s in pcm {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            *s += (x as f32 / u32::MAX as f32 - 0.5) * 2.0 * loud;
        }
    }

    #[test]
    fn a_loud_fan_does_not_hide_the_voice_and_is_not_one() {
        let mut said = audio(&[(1.0, 0.0), (0.8, 0.4), (0.4, 0.0), (0.9, 0.4), (1.0, 0.0)], 0.0);
        hiss(&mut said, 0.25);
        let heard = hear(&said);
        let first = |what| heard.iter().position(|h| *h == what).map(|i| (i + 1) * 100);
        assert!((1000..=1300).contains(&first(TALKING).unwrap()), "{heard:?}");
        assert!((3700..=4100).contains(&first(PAUSED).unwrap()), "{heard:?}");
        let mut fan = vec![0.0; RATE * 16];
        hiss(&mut fan, 0.25);
        assert!(hear(&fan).iter().all(|h| *h == NOTHING));
    }

    #[test]
    fn it_gives_up_on_silence_and_on_a_room_without_pauses() {
        let sec = Duration::from_secs;
        assert_eq!(next(PAUSED, sec(1)), Some(Step::Run));
        assert_eq!(next(NOTHING, sec(14)), None);
        assert_eq!(next(NOTHING, sec(15)), Some(Step::Quiet));
        assert_eq!(next(TALKING, sec(59)), None);
        assert_eq!(next(TALKING, sec(60)), Some(Step::Run));
    }

    #[test]
    fn it_listens_again_only_after_a_task_that_got_done() {
        turn_on();
        assert!(take_begins(true), "the start sound");
        task_begins();
        assert!(!may_listen());
        task_over(true);
        assert!(may_listen());
        assert!(!take_begins(true));
        // Esc before the words became a task.
        drop_words();
        assert!(words_dropped() && !on());
        turn_on();
        take_begins(true);
        assert!(!words_dropped());
        // A cough, and then a noise that goes on.
        heard_no_words();
        assert!(on());
        task_begins();
        task_over(true);
        heard_no_words();
        assert!(on());
        heard_no_words();
        assert!(!on());
        turn_on();
        task_begins();
        task_over(false);
        assert!(!on() && !may_listen());
        // Something was said to the task that runs. After it, it goes on.
        turn_on();
        task_begins();
        lend();
        lend();
        assert!(!on());
        task_over(true);
        assert!(may_listen());
        // Stopped, or not done: it does not.
        for stopped in [true, false] {
            turn_on();
            task_begins();
            lend();
            if stopped {
                off();
            }
            task_over(stopped);
            assert!(!on());
        }
    }
}
