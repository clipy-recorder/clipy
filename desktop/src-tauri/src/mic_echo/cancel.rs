//! Takes the sound of the speakers out of the microphone's, given what was
//! played. Pure arithmetic on 16 kHz mono samples, so it runs and is tested on
//! any computer.
//!
//! An adaptive filter learns how the room turns what is played into what the
//! microphone hears, and that is subtracted. It is a Kalman filter in the
//! frequency domain, cut into partitions (Enzner and Vary 2006; Kuech, Mabande
//! and Enzner 2014): it slows down by itself while the person talks, so their
//! voice does not spoil what it learned.
//!
//! What small speakers distort cannot be subtracted. That rest is still words
//! to a speech model, so while nobody talks over it, it is turned down as well.
//! [`Voice`] decides that, from how much more is left than the filter usually
//! leaves.

/// Samples per step: 16 ms.
pub const BLOCK: usize = 256;
const FFT: usize = BLOCK * 2;
const BINS: usize = BLOCK + 1;
/// The longest way from the player to the microphone, with the room's answer:
/// 512 ms. A Bluetooth speaker alone takes 150 to 250.
const PARTS: usize = 32;
/// The same in samples.
pub const REACH: usize = PARTS * BLOCK;

/// Below this (-72 dB) nothing is playing.
const AUDIBLE: f32 = 0.000_25;
/// The room can answer this long after the last sound: 0.6 s.
const TAIL: usize = 38;
/// The sound is held back this long, so that the start of a word is let
/// through before it is known to be one: 128 ms.
const HOLD: usize = 8;

/// How much of what was learned still holds a step later.
const KEEPS: f32 = 0.996;
const START: f32 = 0.05;
/// How much the parts beside one count for how unsure it is. The stamps of Linux
/// do not show that one device runs faster than the other (`FOLLOWS`), so there
/// the echo does wander from part to part. Simulated with 80 ppm between them, a
/// video came through in 35% of the seconds with 0.1, and in 8% with 1. That
/// costs the person's voice a little, elsewhere for nothing.
const BESIDE: f32 = if cfg!(target_os = "linux") { 1.0 } else { 0.1 };

// ---------- Fourier transform ----------

#[derive(Clone, Copy, Default)]
struct C {
    re: f32,
    im: f32,
}

impl C {
    fn mul(self, o: C) -> C {
        C {
            re: self.re * o.re - self.im * o.im,
            im: self.re * o.im + self.im * o.re,
        }
    }
    /// `conj(self) * o`
    fn conj_mul(self, o: C) -> C {
        C {
            re: self.re * o.re + self.im * o.im,
            im: self.re * o.im - self.im * o.re,
        }
    }
    fn power(self) -> f32 {
        self.re * self.re + self.im * self.im
    }
}

/// A plain radix-2 transform of [`FFT`] points.
struct Fourier {
    turns: Vec<C>,
    swap: Vec<usize>,
}

impl Fourier {
    fn new() -> Self {
        let bits = FFT.trailing_zeros();
        Self {
            turns: (0..FFT / 2)
                .map(|i| {
                    let a = -2.0 * std::f64::consts::PI * i as f64 / FFT as f64;
                    C {
                        re: a.cos() as f32,
                        im: a.sin() as f32,
                    }
                })
                .collect(),
            swap: (0..FFT)
                .map(|i| i.reverse_bits() >> (usize::BITS - bits))
                .collect(),
        }
    }

    fn run(&self, x: &mut [C; FFT]) {
        for (i, &j) in self.swap.iter().enumerate() {
            if i < j {
                x.swap(i, j);
            }
        }
        let mut half = 1;
        while half < FFT {
            let step = FFT / (2 * half);
            for start in (0..FFT).step_by(2 * half) {
                for k in 0..half {
                    let odd = x[start + k + half].mul(self.turns[k * step]);
                    let even = x[start + k];
                    x[start + k] = C {
                        re: even.re + odd.re,
                        im: even.im + odd.im,
                    };
                    x[start + k + half] = C {
                        re: even.re - odd.re,
                        im: even.im - odd.im,
                    };
                }
            }
            half *= 2;
        }
    }

    fn forward(&self, x: &[f32; FFT]) -> [C; BINS] {
        let mut all = [C::default(); FFT];
        for (c, &re) in all.iter_mut().zip(x) {
            c.re = re;
        }
        self.run(&mut all);
        let mut half = [C::default(); BINS];
        half.copy_from_slice(&all[..BINS]);
        half
    }

    fn back(&self, x: &[C; BINS]) -> [f32; FFT] {
        // The transform of the conjugate, which for real sound is the way back.
        let mut all = [C::default(); FFT];
        for i in 0..BINS {
            all[i] = C { re: x[i].re, im: -x[i].im };
        }
        for i in 1..BLOCK {
            all[FFT - i] = x[i];
        }
        self.run(&mut all);
        let mut out = [0.0; FFT];
        for (o, c) in out.iter_mut().zip(&all) {
            *o = c.re / FFT as f32;
        }
        out
    }
}

// ---------- The filter ----------

struct Filter {
    fourier: Fourier,
    /// The spectrum of what was played, newest first from `at`.
    played: Vec<[C; BINS]>,
    at: usize,
    last: [f32; BLOCK],
    room: Vec<[C; BINS]>,
    /// How unsure each part of `room` is.
    unsure: Vec<[f32; BINS]>,
    /// The power of everything that is not echo.
    other: [f32; BINS],
}

/// One step: the microphone less the echo, and the echo.
struct Step {
    left: [f32; BLOCK],
    echo: [f32; BLOCK],
}

impl Filter {
    fn new() -> Self {
        Self {
            fourier: Fourier::new(),
            played: vec![[C::default(); BINS]; PARTS],
            at: 0,
            last: [0.0; BLOCK],
            room: vec![[C::default(); BINS]; PARTS],
            unsure: vec![[START; BINS]; PARTS],
            other: [1e-4; BINS],
        }
    }

    /// Something is played.
    fn hear(&mut self, played: &[f32; BLOCK]) {
        let mut x = [0.0; FFT];
        x[..BLOCK].copy_from_slice(&self.last);
        x[BLOCK..].copy_from_slice(played);
        self.last = *played;
        self.at = (self.at + PARTS - 1) % PARTS;
        self.played[self.at] = self.fourier.forward(&x);
    }

    fn step(&mut self, heard: &[f32; BLOCK], played: &[f32; BLOCK]) -> Step {
        self.hear(played);

        let mut sum = [C::default(); BINS];
        for p in 0..PARTS {
            let x = &self.played[(self.at + p) % PARTS];
            for ((s, x), w) in sum.iter_mut().zip(x).zip(&self.room[p]) {
                let y = x.mul(*w);
                s.re += y.re;
                s.im += y.im;
            }
        }
        let y = self.fourier.back(&sum);
        let mut step = Step {
            left: [0.0; BLOCK],
            echo: [0.0; BLOCK],
        };
        let mut e = [0.0; FFT];
        for i in 0..BLOCK {
            step.echo[i] = y[BLOCK + i];
            step.left[i] = heard[i] - step.echo[i];
            e[BLOCK + i] = step.left[i];
        }
        let e = self.fourier.forward(&e);

        let mut total = [0.0f32; BINS];
        for p in 0..PARTS {
            let x = &self.played[(self.at + p) % PARTS];
            for ((t, x), u) in total.iter_mut().zip(x).zip(&self.unsure[p]) {
                *t += x.power() * u;
            }
        }
        for k in 0..BINS {
            self.other[k] = (0.8 * self.other[k] + 0.2 * e[k].power()).max(0.5 * e[k].power());
            total[k] = 0.5 * total[k] + self.other[k] + 1e-9;
        }
        for p in 0..PARTS {
            let x = &self.played[(self.at + p) % PARTS];
            let (w, u) = (&mut self.room[p], &mut self.unsure[p]);
            let mut change = [C::default(); BINS];
            for k in 0..BINS {
                let gain = u[k] / total[k];
                let c = x[k].conj_mul(e[k]);
                change[k] = C {
                    re: gain * c.re,
                    im: gain * c.im,
                };
                u[k] *= (1.0 - 0.5 * gain * x[k].power()).max(0.0);
            }
            // Only as long as the partition is.
            let mut t = self.fourier.back(&change);
            t[BLOCK..].fill(0.0);
            let change = self.fourier.forward(&t);
            for k in 0..BINS {
                w[k].re = KEEPS * (w[k].re + change[k].re);
                w[k].im = KEEPS * (w[k].im + change[k].im);
                u[k] *= KEEPS * KEEPS;
            }
        }
        // What is unsure of a part is as much as there is in it and beside it:
        // when one device runs faster than the other, the echo moves from one
        // part to the next.
        for p in 0..PARTS {
            for q in [p.wrapping_sub(1), p, p + 1] {
                let Some(w) = self.room.get(q) else { continue };
                let share = if p == q { 1.0 } else { BESIDE };
                for (u, w) in self.unsure[p].iter_mut().zip(w) {
                    *u += (1.0 - KEEPS * KEEPS) * share * w.power();
                }
            }
        }
        step
    }
}

// ---------- Does somebody talk? ----------

/// The bins that tell a voice: 300 to 4000 Hz.
const VOICE_BINS: std::ops::Range<usize> = 10..128;

/// Compares what is left of the microphone with the echo that was taken out.
struct Voice {
    /// The echo's power, which fades like the room.
    echo: f32,
    /// How much of the echo is usually left, in dB.
    usual: f32,
    /// The loudest it was lately.
    loudest: f32,
    /// The quiet room.
    quiet: f32,
    agreed: u32,
    hold: u32,
    /// Steps with something to learn from, up to [`LEARNS`].
    learned: u32,
}

/// A voice this much weaker than the echo, by power, is not one to act on:
/// what is left of a loud word can look like it.
const UNDER: f32 = 0.02;
/// Until the filter has heard the room for 0.6 s, everything is left over, and
/// none of it says that somebody talks.
const LEARNS: u32 = 38;
/// So much more than usual is a voice, in dB.
const OVER: f32 = 7.0;
/// Steps that have to agree.
const AGREE: u32 = 5;
/// And so much is enough for it to go on.
const STAYS: f32 = 4.0;
/// Then it is one for this long: 0.3 s, over the gaps between words.
const HOLD_VOICE: u32 = 19;

fn db(power: f32) -> f32 {
    10.0 * power.max(1e-12).log10()
}

impl Voice {
    fn new() -> Self {
        Self {
            echo: 0.0,
            loudest: 0.0,
            usual: 3.0,
            quiet: 1.0,
            agreed: 0,
            hold: 0,
            learned: 0,
        }
    }

    fn step(&mut self, left: &[C; BINS], echo: &[C; BINS], audible: bool) -> bool {
        let power = |x: &[C; BINS]| x[VOICE_BINS].iter().map(|c| c.power()).sum::<f32>();
        let left = power(left);
        self.echo = power(echo).max(self.echo * 0.7);
        self.loudest = self.echo.max(self.loudest * 0.995);
        self.quiet = (self.quiet * 1.005).min(left);
        let rest = db(left) - db(self.echo);
        let over = rest - self.usual;
        let loud = left > self.quiet * 6.0 && left > self.loudest * UNDER;
        let talking = self.hold > 0;
        self.usual += match over {
            o if o > STAYS => 0.02,
            o if o > 0.0 => 0.2,
            _ => -0.2,
        };
        if over > OVER && loud {
            self.agreed += 1;
        } else {
            // Too short for a word: a drum, or a click in a video.
            if (1..AGREE).contains(&self.agreed) && !talking {
                self.usual += 0.5 * self.agreed as f32;
            }
            self.agreed = 0;
        }
        self.usual = self.usual.clamp(-30.0, 10.0);
        if audible && self.learned < LEARNS {
            self.learned += 1;
            self.agreed = 0;
        }
        if self.agreed >= AGREE || (talking && over > STAYS && loud) {
            self.hold = HOLD_VOICE;
        }
        self.hold = self.hold.saturating_sub(1);
        self.hold > 0
    }
}

// ---------- Both together ----------

/// What is left of the echo while nobody talks over it: -40 dB.
const HUSH: f32 = 0.01;
/// And at least this much of each tone while somebody does: -14 dB.
const FLOOR: f32 = 0.1;
/// The rest of the echo is taken to be this much stronger than usual.
const MORE: f32 = 4.0;

pub struct Canceller {
    filter: Filter,
    voice: Voice,
    /// Steps since something was played.
    quiet: usize,
    held: std::collections::VecDeque<Held>,
    window: [f32; FFT],
    overlap: [f32; BLOCK],
    before: [f32; BLOCK],
    echo_before: [f32; BLOCK],
    /// The power of the sound and of the rest in it, smoothed.
    smooth: Vec<(f32, f32)>,
}

struct Held {
    /// With nothing to take out, as it was heard.
    sound: [f32; BLOCK],
    echo: [f32; BLOCK],
    /// The part of the echo's power that is usually left; 0: nothing to do.
    rest: f32,
    /// Only the echo, as far as is known.
    hush: bool,
    /// What was played is known.
    known: bool,
}

impl Default for Canceller {
    fn default() -> Self {
        let mut window = [0.0; FFT];
        for (i, w) in window.iter_mut().enumerate() {
            *w = (std::f32::consts::PI * (i as f32 + 0.5) / FFT as f32).sin();
        }
        Self {
            filter: Filter::new(),
            voice: Voice::new(),
            quiet: TAIL,
            held: std::collections::VecDeque::new(),
            window,
            overlap: [0.0; BLOCK],
            before: [0.0; BLOCK],
            echo_before: [0.0; BLOCK],
            smooth: vec![(0.0, 0.0); BINS],
        }
    }
}

impl Canceller {
    /// A new take: what was learned stays. `played` is what came before it.
    pub fn begin(&mut self, played: &[f32; REACH]) {
        self.voice.hold = 0;
        self.voice.agreed = 0;
        self.held.clear();
        self.overlap = [0.0; BLOCK];
        self.before = [0.0; BLOCK];
        self.echo_before = [0.0; BLOCK];
        self.smooth.fill((0.0, 0.0));
        self.quiet = TAIL;
        for piece in played.chunks_exact(BLOCK) {
            let mut block = [0.0; BLOCK];
            block.copy_from_slice(piece);
            self.filter.hear(&block);
            self.count(&block);
        }
    }

    /// Samples that were heard and not given out yet.
    pub fn held(&self) -> usize {
        self.held.len() * BLOCK
    }

    fn count(&mut self, played: &[f32; BLOCK]) {
        let audible = played.iter().any(|s| s.abs() > AUDIBLE);
        self.quiet = if audible { 0 } else { (self.quiet + 1).min(TAIL) };
    }

    /// The microphone without what was `played`, [`HOLD`] steps late. None:
    /// something played and it is not known what. That is turned down, for it
    /// would be taken for the person.
    pub fn step(&mut self, heard: &[f32; BLOCK], played: Option<&[f32; BLOCK]>) -> Option<[f32; BLOCK]> {
        let Some(played) = played else {
            self.filter.hear(&[0.0; BLOCK]);
            self.held.push_back(Held {
                sound: *heard,
                echo: [0.0; BLOCK],
                rest: 0.0,
                hush: true,
                known: false,
            });
            return (self.held.len() > HOLD).then(|| self.next()).flatten();
        };
        self.count(played);
        let echoes = self.quiet < TAIL;
        let step = if echoes {
            self.filter.step(heard, played)
        } else {
            // Nothing to learn from: it would only forget.
            self.filter.hear(played);
            Step {
                left: *heard,
                echo: [0.0; BLOCK],
            }
        };
        let mut e = [0.0; FFT];
        e[BLOCK..].copy_from_slice(&step.left);
        let left = self.filter.fourier.forward(&e);
        e[BLOCK..].copy_from_slice(&step.echo);
        let echo = self.filter.fourier.forward(&e);
        let talks = self.voice.step(&left, &echo, self.quiet == 0);
        if talks {
            // It began a little before it was noticed.
            self.held.iter_mut().for_each(|held| held.hush &= !held.known);
        }
        self.held.push_back(Held {
            sound: step.left,
            echo: step.echo,
            rest: if echoes { 10f32.powf(self.voice.usual / 10.0) } else { 0.0 },
            hush: echoes && !talks,
            known: true,
        });
        (self.held.len() > HOLD).then(|| self.next()).flatten()
    }

    /// Turns down the tones that the rest of the echo is in. One more step late.
    fn next(&mut self) -> Option<[f32; BLOCK]> {
        let held = self.held.pop_front()?;
        let mut sound = [0.0; FFT];
        let mut echo = [0.0; FFT];
        for i in 0..BLOCK {
            sound[i] = self.before[i] * self.window[i];
            sound[BLOCK + i] = held.sound[i] * self.window[BLOCK + i];
            echo[i] = self.echo_before[i] * self.window[i];
            echo[BLOCK + i] = held.echo[i] * self.window[BLOCK + i];
        }
        let mut sound = self.filter.fourier.forward(&sound);
        let echo = self.filter.fourier.forward(&echo);
        for k in 0..BINS {
            let power = 0.6 * self.smooth[k].0 + 0.4 * sound[k].power();
            let rest = 0.6 * self.smooth[k].1 + 0.4 * echo[k].power() * held.rest;
            self.smooth[k] = (power, rest);
            let gain = if held.hush { HUSH } else { (1.0 - MORE * rest / (power + 1e-12)).max(FLOOR) };
            sound[k].re *= gain;
            sound[k].im *= gain;
        }
        let sound = self.filter.fourier.back(&sound);
        let mut out = [0.0; BLOCK];
        for i in 0..BLOCK {
            out[i] = self.overlap[i] + sound[i] * self.window[i];
            self.overlap[i] = sound[BLOCK + i] * self.window[BLOCK + i];
        }
        self.before = held.sound;
        self.echo_before = held.echo;
        Some(out)
    }

    /// The end of the take: what is still held back.
    pub fn rest(&mut self) -> Vec<f32> {
        let mut out = Vec::new();
        // The last block comes out with the one after it.
        self.held.push_back(Held {
            sound: [0.0; BLOCK],
            echo: [0.0; BLOCK],
            rest: 0.0,
            hush: false,
            known: true,
        });
        while let Some(block) = self.next() {
            out.extend(block);
        }
        out
    }
}
