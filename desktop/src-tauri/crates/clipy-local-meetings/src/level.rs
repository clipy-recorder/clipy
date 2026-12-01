//! Level envelopes, and the test for the call leaking into the microphone.
//!
//! On a call without headphones the microphone also hears the other people
//! through the speakers. Transcribed, that would put their words in your
//! mouth. When the microphone is only hearing the speakers its level rises
//! and falls with the call track's, a fraction of a second later, so the two
//! envelopes correlate strongly at some small lag. Your own voice does not
//! follow the call track, so it does not.

/// One envelope value per 20 ms at 16 kHz.
pub const FRAME: usize = 320;
pub const FRAME_MS: u64 = 20;
/// Envelope floor, dB.
const FLOOR_DB: f32 = -90.0;
/// A call frame counts as active above this level, dB.
const ACTIVE_DB: f32 = -50.0;
/// The mic may lag the call by up to this many frames (500 ms): output
/// buffering plus the trip through the room.
const MAX_LAG: usize = 25;
/// The mic may lead the call by a little: the two tracks' clocks are not
/// perfectly aligned.
const MAX_LEAD: usize = 3;
/// At least this share of the window's call frames must be active to judge.
const MIN_ACTIVE_SHARE: f32 = 0.3;
/// Correlation at or above which the mic is taken to be hearing the call.
pub const ECHO_CORRELATION: f32 = 0.8;

/// RMS level in dB of each 20 ms frame of 16 kHz mono audio.
pub fn envelope(pcm: &[f32]) -> Vec<f32> {
    pcm.chunks(FRAME)
        .map(|frame| {
            let energy = frame.iter().map(|s| s * s).sum::<f32>() / frame.len() as f32;
            if energy <= 0.0 {
                FLOOR_DB
            } else {
                (10.0 * energy.log10()).max(FLOOR_DB)
            }
        })
        .collect()
}

fn frame_of(ms: u64) -> usize {
    (ms / FRAME_MS) as usize
}

/// How closely the mic follows the call between `start_ms` and `end_ms`:
/// the best Pearson correlation of the two envelopes over the allowed lags,
/// counting only frames where the call is active. `None` when the call is
/// mostly quiet there (nothing could have leaked) or the window is too short
/// to judge.
pub fn follow_score(mic: &[f32], call: &[f32], start_ms: u64, end_ms: u64) -> Option<f32> {
    let start = frame_of(start_ms);
    let end = frame_of(end_ms).min(mic.len());
    if end <= start + 10 {
        return None;
    }
    let active = (start..end)
        .filter(|&t| call.get(t).is_some_and(|v| *v > ACTIVE_DB))
        .count();
    if (active as f32) < MIN_ACTIVE_SHARE * (end - start) as f32 {
        return None;
    }
    let mut best: Option<f32> = None;
    let lags = (-(MAX_LEAD as i64))..=(MAX_LAG as i64);
    for lag in lags {
        let mut xs = Vec::with_capacity(end - start);
        let mut ys = Vec::with_capacity(end - start);
        for (t, &mv) in mic.iter().enumerate().take(end).skip(start) {
            let c = t as i64 - lag;
            if c < 0 {
                continue;
            }
            let Some(&cv) = call.get(c as usize) else {
                continue;
            };
            if cv <= ACTIVE_DB {
                continue;
            }
            xs.push(mv);
            ys.push(cv);
        }
        if xs.len() < 10 {
            continue;
        }
        if let Some(r) = pearson(&xs, &ys) {
            best = Some(best.map_or(r, |b: f32| b.max(r)));
        }
    }
    best
}

fn pearson(xs: &[f32], ys: &[f32]) -> Option<f32> {
    let n = xs.len() as f64;
    let mx = xs.iter().map(|v| *v as f64).sum::<f64>() / n;
    let my = ys.iter().map(|v| *v as f64).sum::<f64>() / n;
    let (mut sxy, mut sxx, mut syy) = (0.0, 0.0, 0.0);
    for (x, y) in xs.iter().zip(ys) {
        let dx = *x as f64 - mx;
        let dy = *y as f64 - my;
        sxy += dx * dy;
        sxx += dx * dx;
        syy += dy * dy;
    }
    if sxx < 1e-9 || syy < 1e-9 {
        return None;
    }
    Some((sxy / (sxx * syy).sqrt()) as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Speech-like audio: noise bursts with a syllable rhythm, seeded.
    fn speechy(seconds: f32, seed: u64) -> Vec<f32> {
        let mut state = seed;
        let mut rand = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % 10_000) as f32 / 5_000.0 - 1.0
        };
        let n = (seconds * 16_000.0) as usize;
        let mut gain = 0.0f32;
        (0..n)
            .map(|i| {
                if i % 2_400 == 0 {
                    gain = (rand() + 1.0) * 0.3;
                }
                rand() * gain
            })
            .collect()
    }

    #[test]
    fn the_call_heard_through_the_speakers_follows_the_call_track() {
        let call = speechy(6.0, 7);
        // The mic hears the call 120 ms later, quieter, plus a little room noise.
        let delay = 16 * 120;
        let noise = speechy(6.0, 99);
        let mic: Vec<f32> = (0..call.len())
            .map(|i| {
                let leaked = if i >= delay {
                    call[i - delay] * 0.2
                } else {
                    0.0
                };
                leaked + noise[i] * 0.002
            })
            .collect();
        let score = follow_score(&envelope(&mic), &envelope(&call), 0, 6_000).unwrap();
        assert!(score >= ECHO_CORRELATION, "score {score}");
    }

    #[test]
    fn your_own_voice_over_the_call_does_not_follow_it() {
        let call = speechy(6.0, 7);
        let you = speechy(6.0, 12345);
        let score = follow_score(&envelope(&you), &envelope(&call), 0, 6_000).unwrap();
        assert!(score < ECHO_CORRELATION, "score {score}");
    }

    #[test]
    fn a_quiet_call_cannot_have_leaked() {
        let call = vec![0.0f32; 16_000 * 4];
        let you = speechy(4.0, 3);
        assert_eq!(
            follow_score(&envelope(&you), &envelope(&call), 0, 4_000),
            None
        );
    }

    #[test]
    fn silence_is_the_floor() {
        assert_eq!(envelope(&[0.0; 640]), vec![FLOOR_DB, FLOOR_DB]);
    }
}
