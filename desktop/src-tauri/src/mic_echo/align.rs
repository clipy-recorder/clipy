//! Puts the microphone and what the computer plays side by side, by the time
//! of each sample, and has the one taken out of the other (`cancel`).
//!
//! The two come from clocks of their own, in pieces of different sizes, and
//! what was played is known a few hundredths of a second later than what was
//! heard. So the microphone waits for it. Pure: times are seconds of one clock
//! that both sides are stamped with.

use std::collections::VecDeque;

use super::cancel::{Canceller, BLOCK, REACH};

pub const RATE: f64 = 16_000.0;
/// What was played is taken this much too early, so that its echo never comes
/// before it, however the two sides are stamped.
const LEAD: f64 = 0.03;
/// The longest the microphone waits for what was played.
const PATIENCE: f64 = 0.2;
/// How much of what was played is kept.
const KEPT: f64 = 2.0;
/// More than this and pieces do not follow each other: it is a gap.
const GAP: f64 = if cfg!(target_os = "linux") { 0.1 } else { 0.03 };

// ---------- To 16 kHz ----------

/// Any rate to 16 kHz, with what is above 7.5 kHz filtered out: a tone folded
/// down from there is one that the canceller cannot find in the other sound.
pub struct To16k {
    rate: u32,
    kernel: Vec<f32>,
    /// Steps of the kernel per input sample.
    fine: usize,
    input: Vec<f32>,
    /// Where the next output sample is, in input samples from `input`'s start.
    at: f64,
}

/// Half the kernel's length, in samples of the lower rate.
const HALF: f64 = 16.0;

impl Default for To16k {
    fn default() -> Self {
        Self {
            rate: 0,
            kernel: Vec::new(),
            fine: 64,
            input: Vec::new(),
            at: 0.0,
        }
    }
}

impl To16k {
    fn open(&mut self, rate: u32) {
        self.rate = rate;
        let ratio = (f64::from(rate) / RATE).max(1.0);
        let cut = (0.94 / ratio).min(0.94);
        let half = HALF * ratio;
        let steps = (half * self.fine as f64) as usize;
        self.kernel = (0..=steps)
            .map(|i| {
                let x = i as f64 / self.fine as f64;
                let turn = std::f64::consts::PI * x * cut;
                let sinc = if i == 0 { 1.0 } else { turn.sin() / turn };
                let window = 0.5 + 0.5 * (std::f64::consts::PI * x / half).cos();
                (cut * sinc * window) as f32
            })
            .collect();
        // As if there had been silence before.
        self.input = vec![0.0; half.ceil() as usize];
        self.at = self.input.len() as f64;
    }

    /// What `mono` adds, and how much older than its first sample the first
    /// one of the result is, in seconds.
    pub fn push(&mut self, mono: &[f32], rate: u32) -> (Vec<f32>, f64) {
        if rate == 0 || mono.is_empty() {
            return (Vec::new(), 0.0);
        }
        if rate == RATE as u32 {
            self.rate = 0;
            return (mono.to_vec(), 0.0);
        }
        if rate != self.rate {
            self.open(rate);
        }
        let step = f64::from(rate) / RATE;
        let half = (self.kernel.len() - 1) as f64 / self.fine as f64;
        let older = (self.input.len() as f64 - self.at) / f64::from(rate);
        self.input.extend_from_slice(mono);
        let mut out = Vec::with_capacity((mono.len() as f64 / step) as usize + 1);
        while self.at + half < self.input.len() as f64 {
            let from = (self.at - half).ceil().max(0.0) as usize;
            let to = (self.at + half).floor() as usize;
            let mut sum = 0.0;
            for (i, s) in self.input[from..=to].iter().enumerate() {
                let far = ((from + i) as f64 - self.at).abs() * self.fine as f64;
                sum += s * self.kernel[(far.round() as usize).min(self.kernel.len() - 1)];
            }
            out.push(sum);
            self.at += step;
        }
        let gone = (self.at - half - 1.0).floor().max(0.0) as usize;
        self.input.drain(..gone.min(self.input.len()));
        self.at -= gone as f64;
        (out, older)
    }
}

// ---------- Time ----------

/// How much of a piece's own stamp counts. A Mac and Windows stamp well, and
/// that shows how much faster one device runs than the other. The stamps of a
/// Linux sound server wander by up to 20 ms: followed, they moved the echo away
/// from the filter (measured with PulseAudio, 2026-12-26).
const FOLLOWS: f64 = if cfg!(target_os = "linux") { 0.0 } else { 0.001 };

/// Times of pieces that follow each other. They are stamped at slightly uneven
/// moments, and the sound itself is even: a jump of one sample moves the echo.
#[derive(Default)]
struct Steady {
    next: Option<f64>,
}

impl Steady {
    /// The time for a piece stamped `at`, and whether it follows the last one.
    fn place(&mut self, at: f64, count: usize) -> (f64, bool) {
        let (at, follows) = match self.next {
            Some(next) if (at - next).abs() < GAP => (next + (at - next) * FOLLOWS, true),
            _ => (at, false),
        };
        self.next = Some(at + count as f64 / RATE);
        (at, follows)
    }
}

struct Piece {
    at: f64,
    samples: Vec<f32>,
}

impl Piece {
    fn end(&self) -> f64 {
        self.at + self.samples.len() as f64 / RATE
    }
}

/// What was played lately, by when.
#[derive(Default)]
pub struct Played {
    clock: Steady,
    pieces: VecDeque<Piece>,
}

impl Played {
    /// 16 kHz samples; `at` is when the first was played.
    pub fn add(&mut self, samples: Vec<f32>, at: f64) {
        if samples.is_empty() {
            return;
        }
        let (at, _) = self.clock.place(at, samples.len());
        self.pieces.push_back(Piece { at, samples });
        while self.pieces.front().is_some_and(|p| p.end() < at - KEPT) {
            self.pieces.pop_front();
        }
    }

    /// Up to when it is known. None: nothing is.
    pub fn end(&self) -> Option<f64> {
        self.pieces.back().map(Piece::end)
    }

    fn begin(&self) -> Option<f64> {
        self.pieces.front().map(|p| p.at)
    }

    /// `N` samples from `at` on. Silence where nothing is known.
    fn read<const N: usize>(&self, at: f64) -> [f32; N] {
        let mut out = [0.0; N];
        let mut pieces = self.pieces.iter().peekable();
        let mut before = 0.0;
        for (i, out) in out.iter_mut().enumerate() {
            let t = at + i as f64 / RATE;
            while pieces.peek().is_some_and(|p| p.end() <= t) {
                before = pieces.next().and_then(|p| p.samples.last().copied()).unwrap_or(0.0);
            }
            let Some(piece) = pieces.peek() else { break };
            let place = (t - piece.at) * RATE;
            if place < 0.0 {
                // Between two pieces, or before the first.
                continue;
            }
            // A curve through four samples: a line would dull the high tones.
            let n = place as usize;
            let part = (place - n as f64) as f32;
            let get = |i: usize| piece.samples.get(i).copied();
            let b = get(n).unwrap_or(0.0);
            let a = if n > 0 { get(n - 1).unwrap_or(b) } else { before };
            let after = || {
                let next = self.pieces.iter().find(|p| p.at > piece.at)?;
                ((next.at - piece.end()).abs() < 0.5 / RATE).then(|| next.samples.clone())
            };
            let (c, d) = match (get(n + 1), get(n + 2)) {
                (Some(c), Some(d)) => (c, d),
                (c, _) => {
                    let next = after().unwrap_or_default();
                    let at = |i: usize| next.get(i).copied().unwrap_or(b);
                    match c {
                        Some(c) => (c, at(0)),
                        None => (at(0), at(1)),
                    }
                }
            };
            *out = b + 0.5 * part * (c - a + part * (2.0 * a - 5.0 * b + 4.0 * c - d + part * (3.0 * (b - c) + d - a)));
        }
        out
    }
}

/// Whether what is played is being listened to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hears {
    /// Nothing plays, or it cannot be listened to.
    Nothing,
    /// Something plays; its sound is not here yet.
    Soon,
    Yes,
}

/// The microphone's side, for one take.
pub struct Aligner {
    canceller: Box<Canceller>,
    clock: Steady,
    waiting: VecDeque<f32>,
    /// When the first of `waiting` was heard.
    at: f64,
    /// Some of the take was given out.
    began: bool,
}

impl Aligner {
    /// With what an earlier take learned about the room.
    pub fn new(canceller: Option<Box<Canceller>>) -> Self {
        Self {
            canceller: canceller.unwrap_or_default(),
            clock: Steady::default(),
            waiting: VecDeque::new(),
            at: 0.0,
            began: false,
        }
    }

    pub fn heard(&mut self, samples: &[f32], at: f64) {
        if samples.is_empty() {
            return;
        }
        let (at, _) = self.clock.place(at, samples.len());
        // The front, from the newest piece backwards: gaps are small.
        self.at = at - self.waiting.len() as f64 / RATE;
        self.waiting.extend(samples);
    }

    /// How much was heard and not given out yet, in milliseconds.
    pub fn behind_ms(&self) -> u64 {
        ((self.waiting.len() + self.canceller.held()) as f64 / RATE * 1000.0) as u64
    }

    /// What can be cleaned by now.
    pub fn ready(&mut self, played: &Played, hears: Hears) -> Vec<f32> {
        self.take(played, hears, false)
    }

    /// Everything, at the end of the take.
    pub fn rest(&mut self, played: &Played, hears: Hears) -> Vec<f32> {
        let missing = (BLOCK - self.waiting.len() % BLOCK) % BLOCK;
        self.waiting.extend(std::iter::repeat_n(0.0, missing));
        let mut out = self.take(played, hears, true);
        out.extend(self.canceller.rest());
        out
    }

    /// Is all known that `rest` needs?
    pub fn can_finish(&self, played: &Played, hears: Hears) -> bool {
        let end = self.at + self.waiting.len() as f64 / RATE + LEAD;
        hears == Hears::Nothing || played.end().is_some_and(|known| known >= end)
    }

    pub fn canceller(self) -> Box<Canceller> {
        self.canceller
    }

    fn take(&mut self, played: &Played, hears: Hears, all: bool) -> Vec<f32> {
        let mut out = Vec::new();
        while self.waiting.len() >= BLOCK {
            let length = BLOCK as f64 / RATE;
            let from = self.at + LEAD;
            let waited = self.waiting.len() as f64 / RATE - length;
            let begins = played.begin().filter(|_| hears == Hears::Yes);
            let known = begins.and(played.end()).is_some_and(|end| end >= from + length);
            // Before the first of it is here it can still turn out that it
            // cannot be known, so nothing is given out: `Soon` does not last.
            let soon = hears == Hears::Soon || (hears == Hears::Yes && begins.is_none());
            if !all && (soon || (hears == Hears::Yes && !known && waited < PATIENCE)) {
                break;
            }
            let mut heard = [0.0; BLOCK];
            for (to, s) in heard.iter_mut().zip(self.waiting.drain(..BLOCK)) {
                *to = s;
            }
            if !std::mem::replace(&mut self.began, true) {
                // What still sounds in the room from before the take.
                let mut early = [0.0; REACH];
                if begins.is_some() {
                    early = played.read(from - REACH as f64 / RATE);
                }
                self.canceller.begin(&early);
            }
            self.at += length;
            let sound = match begins {
                // What did not come in time reads as silence.
                Some(begins) if begins < from + length => Some(played.read::<BLOCK>(from)),
                // Something played, and what it was came too late for this one.
                Some(_) => None,
                // It cannot be known: the person must not be lost with it.
                None => Some([0.0; BLOCK]),
            };
            if let Some(block) = self.canceller.step(&heard, sound.as_ref()) {
                out.extend(block);
            }
        }
        out
    }
}
