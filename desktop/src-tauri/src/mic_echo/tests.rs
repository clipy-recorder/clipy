use super::align::{Aligner, Hears, Played, To16k, RATE};

/// Even numbers that look random, from -1 to 1.
struct Dice(u32);

impl Dice {
    fn roll(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        self.0 as f32 / u32::MAX as f32 * 2.0 - 1.0
    }
}

/// Something like speech: bursts of a buzz with a changing tone, and pauses.
/// `seed` makes another speaker.
fn speech(seconds: f64, seed: u32) -> Vec<f32> {
    let mut dice = Dice(seed);
    let mut out = Vec::new();
    while out.len() < (seconds * RATE) as usize {
        let (long, pitch) = (1_600.0 + 1_600.0 * dice.roll().abs(), 90.0 + 160.0 * dice.roll().abs());
        let tones: Vec<(f32, f32)> = (1..24)
            .map(|n| (n as f32 * pitch, dice.roll() / (1.0 + n as f32 * 0.15)))
            .collect();
        for i in 0..long as usize {
            let t = i as f32 / RATE as f32;
            let shape = (std::f32::consts::PI * i as f32 / long).sin();
            let sum: f32 = tones.iter().map(|(f, a)| a * (std::f32::consts::TAU * f * t).sin()).sum();
            out.push(0.05 * shape * (sum + 0.3 * dice.roll()));
        }
        out.extend(std::iter::repeat_n(0.0, (900.0 * dice.roll().abs()) as usize));
    }
    out.truncate((seconds * RATE) as usize);
    out
}

/// What the microphone hears of it: late, through a room, from a small
/// speaker that distorts.
fn in_the_room(played: &[f32], late_ms: usize) -> Vec<f32> {
    let mut dice = Dice(7);
    let late = late_ms * 16;
    let room: Vec<f32> = (0..1_200)
        .map(|i| if i == 0 { 0.6 } else { 0.12 * dice.roll() * (-(i as f32) / 260.0).exp() })
        .collect();
    let spoiled: Vec<f32> = played.iter().map(|s| (s * 2.0).tanh() / 2.0).collect();
    (0..played.len())
        .map(|i| {
            let paths = room.iter().enumerate().take((i + 1).saturating_sub(late));
            paths.map(|(k, r)| r * spoiled[i - late - k]).sum::<f32>()
        })
        .collect()
}

fn loud(samples: &[f32]) -> f32 {
    10.0 * (samples.iter().map(|s| s * s).sum::<f32>() / samples.len().max(1) as f32 + 1e-12).log10()
}

fn seconds(sound: &[f32], from: f64, to: f64) -> &[f32] {
    &sound[(from * RATE) as usize..((to * RATE) as usize).min(sound.len())]
}

/// Runs a take the way the app does: pieces of different sizes, what is played
/// known later than what is heard, and only from `opens` on.
fn take(heard: &[f32], played: &[f32], opens: f64) -> Vec<f32> {
    take_drifting(heard, played, opens, 0.0)
}

/// The same with a microphone that takes this much longer for its samples than
/// the speakers. A Mac and Windows stamp them by one clock, which shows it. The
/// stamps of a Linux sound server are too uneven for that, and `align` does not
/// follow them.
fn take_drifting(heard: &[f32], played: &[f32], opens: f64, longer: f64) -> Vec<f32> {
    let shown = if cfg!(target_os = "linux") { 1.0 } else { 1.0 + longer };
    let (mut aligner, mut known) = (Aligner::new(None), Played::default());
    let mut dice = Dice(3);
    let (mic, block) = (170, 320);
    let mut out = Vec::new();
    let mut fed = 0;
    for (n, piece) in heard.chunks(mic).enumerate() {
        let now = ((n + 1) * mic) as f64 / RATE * shown;
        while (fed + block) as f64 / RATE + 0.05 < now {
            let at = fed as f64 / RATE;
            if at >= opens {
                known.add(played[fed..fed + block].to_vec(), at + f64::from(dice.roll()) * 0.000_2);
            }
            fed += block;
        }
        let hears = if known.end().is_some() { Hears::Yes } else { Hears::Soon };
        aligner.heard(piece, (n * mic) as f64 / RATE * shown + f64::from(dice.roll()) * 0.000_2);
        out.extend(aligner.ready(&known, hears));
        assert!(aligner.behind_ms() < 900);
    }
    while fed + block <= played.len() {
        known.add(played[fed..fed + block].to_vec(), fed as f64 / RATE);
        fed += block;
    }
    out.extend(aligner.rest(&known, Hears::Yes));
    out
}

#[test]
fn a_video_alone_is_not_heard() {
    let video = speech(8.0, 11);
    for late_ms in [5, 60, 230] {
        let heard = in_the_room(&video, late_ms);
        let out = take(&heard, &video, 0.3);
        assert!(out.len() >= heard.len() && out.len() < heard.len() + 1_024, "{}", out.len());
        // Also the beginning, before the room is known.
        let (before, after) = (loud(&heard), loud(&out));
        assert!(before - after > 18.0, "{late_ms}: {before} to {after}");
        let (before, after) = (loud(seconds(&heard, 4.0, 8.0)), loud(seconds(&out, 4.0, 8.0)));
        assert!(before - after > 24.0, "{late_ms}: {before} to {after}");
    }
}

#[test]
fn the_person_is_heard_over_a_video() {
    let video = speech(9.0, 11);
    let mut heard = in_the_room(&video, 40);
    // As loud as the video.
    let words = speech(2.0, 99);
    let level = 10f32.powf((loud(&heard) - loud(&words)) / 20.0);
    let from = (6.0 * RATE) as usize;
    for (h, w) in heard[from..].iter_mut().zip(&words) {
        *h += w * level;
    }
    let out = take(&heard, &video, 0.0);
    let said: Vec<f32> = words.iter().map(|w| w * level).collect();
    // Put out one step late.
    let got = &out[from + super::cancel::BLOCK..][..said.len()];
    let same = said.iter().zip(got).map(|(a, b)| a * b).sum::<f32>();
    let same = same / (said.iter().map(|a| a * a).sum::<f32>() * got.iter().map(|b| b * b).sum::<f32>()).sqrt();
    assert!(same > 0.9, "{same}");
    let quiet = loud(seconds(&out, 3.0, 5.8));
    assert!(loud(got) - quiet > 18.0, "{} over {quiet}", loud(got));
}

#[test]
fn without_anything_played_it_is_as_it_was() {
    let words = speech(3.0, 5);
    let silence = vec![0.0; words.len()];
    let out = take(&words, &silence, 0.0);
    let out = &out[super::cancel::BLOCK..];
    let off = words.iter().zip(out).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
    assert!(off < 1e-3, "{off}");
}

#[test]
fn a_sound_that_cannot_be_known_goes_on_as_it_was() {
    let words = speech(2.0, 5);
    let mut aligner = Aligner::new(None);
    let nothing = Played::default();
    aligner.heard(&words, 10.0);
    assert!(aligner.can_finish(&nothing, Hears::Nothing));
    let mut out = aligner.ready(&nothing, Hears::Nothing);
    out.extend(aligner.rest(&nothing, Hears::Nothing));
    let same = words.iter().zip(&out[super::cancel::BLOCK..]).all(|(a, b)| (a - b).abs() < 1e-3);
    assert!(same);
}

/// A USB microphone runs a little faster or slower than the speakers, so the
/// echo wanders from one part of the filter to the next.
#[test]
fn two_devices_that_drift_apart_stay_together() {
    let video = &speech(26.0, 11);
    std::thread::scope(|takes| {
        for (late_ms, longer) in [(20, 80e-6), (20, -80e-6), (50, 80e-6)] {
            takes.spawn(move || {
                let room = in_the_room(video, late_ms);
                let heard: Vec<f32> = (0..room.len() - 64)
                    .map(|i| {
                        let at = i as f64 * (1.0 + longer);
                        let (n, part) = (at as usize, at.fract() as f32);
                        room[n] * (1.0 - part) + room[n + 1] * part
                    })
                    .collect();
                let out = take_drifting(&heard, video, 0.0, longer);
                for from in [8.0, 16.0, 22.0] {
                    let of = |x: &[f32]| loud(seconds(x, from, from + 3.0));
                    let (before, after) = (of(&heard), of(&out));
                    assert!(before - after > 30.0, "{late_ms}, {longer} at {from}: {before} to {after}");
                }
            });
        }
    });
}

/// The capture is asked for and never comes, or stops in the middle.
#[test]
fn a_capture_that_does_not_come_costs_no_word() {
    let words = speech(4.0, 5);
    let as_said = |out: &[f32], from: f64| {
        let from = (from * RATE) as usize;
        let same = |(a, b): (&f32, &f32)| (a - b).abs() < 1e-3;
        words[from..].iter().zip(&out[from + super::cancel::BLOCK..]).all(same)
    };
    let nothing = Played::default();
    let mut aligner = Aligner::new(None);
    let mut out = Vec::new();
    for (n, piece) in words.chunks(160).enumerate() {
        let at = n as f64 * 0.01;
        aligner.heard(piece, at);
        let hears = if at < 1.5 { Hears::Soon } else { Hears::Nothing };
        out.extend(aligner.ready(&nothing, hears));
        assert!(at < 1.5 || aligner.behind_ms() < 200);
    }
    out.extend(aligner.rest(&nothing, Hears::Nothing));
    assert!(as_said(&out, 0.0));
    // The take is over before it is known.
    let mut aligner = Aligner::new(None);
    aligner.heard(&words, 0.0);
    assert!(aligner.ready(&nothing, Hears::Soon).is_empty());
    assert!(as_said(&aligner.rest(&nothing, Hears::Soon), 0.0));
    // It stops after a second.
    let mut stops = Played::default();
    stops.add(vec![0.0; RATE as usize], 0.0);
    let mut aligner = Aligner::new(None);
    aligner.heard(&words, 0.0);
    let mut out = aligner.ready(&stops, Hears::Yes);
    out.extend(aligner.rest(&stops, Hears::Yes));
    assert!(as_said(&out, 1.7));
}

#[test]
fn what_the_room_was_like_is_kept_for_the_next_take() {
    let video = speech(12.0, 21);
    let heard = in_the_room(&video, 30);
    let mut known = Played::default();
    known.add(video.clone(), 0.0);
    let half = heard.len() / 2;
    let mut first = Aligner::new(None);
    first.heard(&heard[..half], 0.0);
    first.rest(&known, Hears::Yes);
    let mut second = Aligner::new(Some(first.canceller()));
    second.heard(&heard[half..], half as f64 / RATE);
    let out = second.rest(&known, Hears::Yes);
    let (before, after) = (loud(&heard[half..][..8_000]), loud(&out[..8_000]));
    assert!(before - after > 24.0, "{before} to {after}");
}

#[test]
fn any_rate_becomes_16_khz_without_folding_high_tones() {
    for rate in [8_000u32, 24_000, 44_100, 48_000, 96_000] {
        let tone = |hz: f64| -> Vec<f32> {
            let mut to16k = To16k::default();
            let input: Vec<f32> = (0..rate)
                .map(|i| (std::f64::consts::TAU * hz * f64::from(i) / f64::from(rate)).sin() as f32)
                .collect();
            let mut out = Vec::new();
            for piece in input.chunks(rate as usize / 97) {
                let (samples, older) = to16k.push(piece, rate);
                assert!((0.0..0.005).contains(&older), "{older}");
                out.extend(samples);
            }
            assert!((15_900..=16_000).contains(&out.len()), "{rate}: {}", out.len());
            out
        };
        let low = tone(1_000.0);
        for (i, s) in low.iter().enumerate().skip(400).take(15_000) {
            let want = (std::f64::consts::TAU * 1_000.0 * i as f64 / RATE).sin() as f32;
            assert!((s - want).abs() < 0.02, "{rate} {i}: {s} {want}");
        }
        if rate > 24_000 {
            assert!(loud(&tone(10_000.0)[400..15_000]) < -45.0, "{rate}");
        }
    }
}
