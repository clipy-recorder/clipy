//! Pure planning and merging for chunked transcription: where to cut a long
//! recording (inside silences, so no word is split) and how to put the
//! pieces' segments back on one timeline. Planning and grouping mirror
//! `packages/transcribe/src/chunking.ts`; keep the two in step.
//!
//! The planner always returns pieces that fit the engine's hard limit,
//! cutting mid-audio when a stretch has no silence at all: the local edition
//! has no fallback model without a length limit.

use crate::Segment;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SilenceSpan {
    pub start_sec: f64,
    pub end_sec: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChunkPlanOptions {
    /// Preferred length of a piece.
    pub target_sec: f64,
    /// Hard limit on the audio handed to the engine, overlap included.
    pub max_sec: f64,
    /// Padding added on both sides of every cut, so a word at a seam is whole in one piece.
    pub overlap_sec: f64,
    /// Never cut closer than this to the previous cut.
    pub min_sec: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChunkPlan {
    pub index: usize,
    /// Audio handed to the engine: [extract_start_sec, extract_start_sec + extract_dur_sec).
    pub extract_start_sec: f64,
    pub extract_dur_sec: f64,
    /// The core this piece owns; a token or segment is kept only when it falls inside.
    pub keep_start_sec: f64,
    pub keep_end_sec: f64,
    /// True when no silence was near and the piece was cut mid-audio.
    pub hard_cut: bool,
}

/// Plan pieces no longer than `max_sec`, cut at silence midpoints near
/// `target_sec`. A recording that fits in one piece is one piece.
pub fn plan_chunks(
    silences: &[SilenceSpan],
    total_sec: f64,
    opts: &ChunkPlanOptions,
) -> Vec<ChunkPlan> {
    let ChunkPlanOptions {
        target_sec,
        max_sec,
        overlap_sec,
        ..
    } = *opts;
    if total_sec.is_nan() || total_sec <= 0.0 {
        return Vec::new();
    }
    if total_sec <= max_sec {
        return vec![ChunkPlan {
            index: 0,
            extract_start_sec: 0.0,
            extract_dur_sec: total_sec,
            keep_start_sec: f64::NEG_INFINITY,
            keep_end_sec: f64::INFINITY,
            hard_cut: false,
        }];
    }
    // An inner piece carries overlap on both sides, the first and last on one.
    let inner_core = max_sec - 2.0 * overlap_sec;
    assert!(inner_core > 0.0, "chunk overlap leaves no room for audio");

    let mut mids: Vec<f64> = silences
        .iter()
        .filter(|s| s.end_sec > s.start_sec)
        .map(|s| (s.start_sec + s.end_sec) / 2.0)
        .filter(|m| *m > 0.0 && *m < total_sec)
        .collect();
    mids.sort_by(f64::total_cmp);

    let mut cuts: Vec<(f64, bool)> = Vec::new();
    let mut pos = 0.0f64;
    loop {
        let remaining = total_sec - pos;
        if pos > 0.0 && remaining + overlap_sec <= max_sec {
            break; // the rest is the last piece
        }
        let core_limit = if pos == 0.0 {
            max_sec - overlap_sec
        } else {
            inner_core
        };
        let min_sec = opts.min_sec.min(core_limit / 2.0);
        let lo = pos + min_sec;
        let hi = pos + core_limit;
        let target = pos + target_sec.min(core_limit);
        let mut best: Option<f64> = None;
        for &m in &mids {
            if m < lo || m > hi {
                continue;
            }
            if best.is_none_or(|b| (m - target).abs() < (b - target).abs()) {
                best = Some(m);
            }
        }
        let at = best.unwrap_or(target);
        cuts.push((at, best.is_none()));
        pos = at;
    }

    let mut bounds = vec![0.0];
    bounds.extend(cuts.iter().map(|c| c.0));
    bounds.push(total_sec);
    let last = bounds.len() - 2;
    (0..bounds.len() - 1)
        .map(|i| {
            let core_start = bounds[i];
            let core_end = bounds[i + 1];
            let extract_start_sec = (core_start - overlap_sec).max(0.0);
            let extract_end_sec = (core_end + overlap_sec).min(total_sec);
            ChunkPlan {
                index: i,
                extract_start_sec,
                extract_dur_sec: extract_end_sec - extract_start_sec,
                keep_start_sec: if i == 0 {
                    f64::NEG_INFINITY
                } else {
                    core_start
                },
                keep_end_sec: if i == last { f64::INFINITY } else { core_end },
                hard_cut: (i > 0 && cuts[i - 1].1) || (i < cuts.len() && cuts[i].1),
            }
        })
        .collect()
}

/// Seconds of [start_sec, end_sec) not covered by any silence.
pub fn speech_sec_in(silences: &[SilenceSpan], start_sec: f64, end_sec: f64) -> f64 {
    let mut silent = 0.0;
    for s in silences {
        let a = start_sec.max(s.start_sec);
        let b = end_sec.min(s.end_sec);
        if b > a {
            silent += b - a;
        }
    }
    (end_sec - start_sec - silent).max(0.0)
}

/// Shrink [start_sec, end_sec) past silences touching either edge.
pub fn trim_to_speech(silences: &[SilenceSpan], start_sec: f64, end_sec: f64) -> (f64, f64) {
    let mut a = start_sec;
    let mut b = end_sec;
    for s in silences {
        if s.start_sec <= a && s.end_sec > a {
            a = s.end_sec.min(b);
        }
        if s.start_sec < b && s.end_sec >= b {
            b = s.start_sec.max(a);
        }
    }
    (a, b)
}

/// A segment in seconds, relative to its piece's audio (or already on the
/// recording's timeline, for [`to_timeline`]).
#[derive(Clone, Debug, PartialEq)]
pub struct RelativeSegment {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

pub struct PieceResult {
    pub plan: ChunkPlan,
    pub segments: Vec<RelativeSegment>,
}

/// Put every piece's segments on the recording's timeline, keep each segment
/// only from the piece whose core holds its centre (so overlap is never
/// transcribed twice), then sort and nudge so segments never overlap.
///
/// Providers sometimes answer with times outside the audio they were sent (a
/// start just below 0, or an end past the last sample). Each segment is
/// clamped to its piece's audio, and to the recording's start, and a segment
/// that lies wholly outside that audio, zero-length ones included, is dropped.
pub fn merge_pieces(pieces: &[PieceResult]) -> Vec<Segment> {
    let mut kept: Vec<(f64, f64, String)> = Vec::new();
    for PieceResult { plan, segments } in pieces {
        let audio_start = plan.extract_start_sec.max(0.0);
        let audio_end = plan.extract_start_sec + plan.extract_dur_sec;
        let clamp = |t: f64| t.max(audio_start).min(audio_end);
        for s in segments {
            let raw_start = s.start + plan.extract_start_sec;
            let raw_end = s.end.max(s.start) + plan.extract_start_sec;
            if raw_end < audio_start || raw_start > audio_end {
                continue;
            }
            let start = clamp(raw_start);
            let end = clamp(raw_end);
            if end <= start && raw_end > raw_start {
                continue;
            }
            let centre = (start + end) / 2.0;
            if centre < plan.keep_start_sec || centre >= plan.keep_end_sec {
                continue;
            }
            let text = s.text.trim();
            if !text.is_empty() {
                kept.push((start, end, text.to_string()));
            }
        }
    }
    kept.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let mut out: Vec<Segment> = Vec::with_capacity(kept.len());
    for (start, end, text) in kept {
        let mut start_ms = to_ms(start);
        if let Some(prev) = out.last() {
            start_ms = start_ms.max(prev.end_ms);
        }
        let end_ms = to_ms(end).max(start_ms);
        out.push(Segment {
            start_ms,
            end_ms,
            text,
        });
    }
    out
}

fn to_ms(sec: f64) -> u64 {
    (sec * 1000.0).round().max(0.0) as u64
}

/// Split into a new segment after a pause this long, or once a segment runs this long.
pub const SEGMENT_GAP_SEC: f64 = 0.8;
pub const SEGMENT_MAX_SEC: f64 = 18.0;
/// The recognizer reports when a token starts; a word ends a short tail after its last token.
const TOKEN_TAIL_SEC: f64 = 0.4;

/// ECMAScript `\s` / `String.prototype.trim()` whitespace: Unicode whitespace
/// plus U+FEFF (BOM), excluding U+0085 (NEL) which Rust treats as whitespace
/// but JavaScript does not.
fn is_js_whitespace(c: char) -> bool {
    (c.is_whitespace() && c != '\u{0085}') || c == '\u{FEFF}'
}

fn js_trim(s: &str) -> &str {
    s.trim_matches(is_js_whitespace)
}

/// Matches JS `/[\p{L}\p{N}]/u`: Rust's `char::is_alphanumeric` includes
/// Unicode combining/spacing marks (`\p{M}`), which must be excluded so
/// standalone Indic vowel signs stay attached to their base consonant.
fn has_letter_or_digit(s: &str) -> bool {
    s.chars()
        .any(|c| c.is_alphanumeric() && !is_combining_mark(c))
}

fn collapse_ws(s: &str) -> String {
    s.split(is_js_whitespace)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Group sub-word tokens (with their start times) into segments, the way the
/// hosted service does: a long pause or a long run starts a new segment.
/// Punctuation never starts a segment (CTC models often emit the full stop
/// after the pause that follows it), and a long run is only split where a new
/// word begins.
pub fn group_tokens_into_segments(tokens: &[String], timestamps: &[f64]) -> Vec<RelativeSegment> {
    let mut segs: Vec<RelativeSegment> = Vec::new();
    let mut cur: Vec<&str> = Vec::new();
    let mut seg_start = timestamps
        .first()
        .copied()
        .filter(|t| t.is_finite())
        .unwrap_or(0.0);
    let mut prev = seg_start;
    let flush =
        |cur: &mut Vec<&str>, segs: &mut Vec<RelativeSegment>, seg_start: f64, prev: f64| {
            let text = collapse_ws(&cur.concat());
            if !text.is_empty() {
                segs.push(RelativeSegment {
                    start: seg_start,
                    end: (prev + TOKEN_TAIL_SEC).max(seg_start),
                    text,
                });
            }
            cur.clear();
        };
    for (i, token) in tokens.iter().enumerate() {
        let t = timestamps
            .get(i)
            .copied()
            .filter(|t| t.is_finite())
            .unwrap_or(prev);
        if cur.is_empty() && js_trim(token).is_empty() {
            continue;
        }
        if !cur.is_empty() && !has_letter_or_digit(token) {
            cur.push(token);
            continue;
        }
        let starts_word = token.chars().next().is_some_and(is_js_whitespace);
        if !cur.is_empty()
            && (t - prev > SEGMENT_GAP_SEC || (starts_word && t - seg_start > SEGMENT_MAX_SEC))
        {
            flush(&mut cur, &mut segs, seg_start, prev);
        }
        if cur.is_empty() {
            seg_start = t;
        }
        cur.push(token);
        prev = t;
    }
    flush(&mut cur, &mut segs, seg_start, prev);
    // The tail must not run into the next segment.
    for i in 0..segs.len().saturating_sub(1) {
        if segs[i].end > segs[i + 1].start {
            segs[i].end = segs[i].start.max(segs[i + 1].start);
        }
    }
    segs
}

/// The tokens a piece owns, on the recording's timeline: those whose start
/// falls in the piece's core. Merging at token level (rather than segment
/// level) means a sentence that runs across a cut is never kept twice.
pub fn tokens_in_core(
    plan: &ChunkPlan,
    tokens: &[String],
    timestamps: &[f64],
) -> Vec<(String, f64)> {
    tokens
        .iter()
        .zip(timestamps)
        .filter(|(_, rel)| rel.is_finite())
        .map(|(tok, rel)| (tok.clone(), rel + plan.extract_start_sec))
        .filter(|(_, t)| *t >= plan.keep_start_sec && *t < plan.keep_end_sec)
        .collect()
}

/// One successfully decoded piece, with timestamps relative to its extracted audio.
pub struct ChunkTokenResult<'a> {
    pub plan: ChunkPlan,
    pub tokens: &'a [String],
    pub timestamps: &'a [f64],
}

const MAX_ALIGN_TOKENS: usize = 256;
const MAX_TOKEN_DRIFT_SEC: f64 = 0.5;
type TimedToken = (String, f64);

/// Reconcile adjacent token streams in their actual shared audio. Adapted from
/// the TypeScript approach in clipy-recorder/clipy#1042: align a
/// bounded sequence, then switch streams after the match nearest the core cut.
/// Without a reliable match, retain each core as before. Never bridge a missing
/// piece (failed, skipped or using segment timestamps instead).
pub fn merge_chunk_tokens(chunks: &[ChunkTokenResult<'_>]) -> Vec<TimedToken> {
    let mut out = Vec::new();
    let mut pending: Vec<TimedToken> = Vec::new();
    let mut previous: Option<ChunkPlan> = None;
    for chunk in chunks {
        let plan = chunk.plan;
        let mut next: Vec<TimedToken> = chunk
            .tokens
            .iter()
            .zip(chunk.timestamps)
            .filter(|(_, t)| t.is_finite())
            .map(|(token, t)| (token.clone(), t + plan.extract_start_sec))
            .collect();
        let seam = previous.and_then(|prev| {
            (prev.index.checked_add(1) == Some(plan.index)
                && prev.keep_end_sec == plan.keep_start_sec)
                .then(|| token_seam(&pending, &next, &prev, &plan))
                .flatten()
        });
        if let Some((left, right)) = seam {
            out.extend(pending.drain(..=left));
            next.drain(..=right);
        } else {
            if let Some(prev) = previous {
                out.extend(pending.drain(..).filter(|(_, t)| *t < prev.keep_end_sec));
            }
            next.retain(|(_, t)| *t >= plan.keep_start_sec);
        }
        pending = next;
        previous = Some(plan);
    }
    if let Some(prev) = previous {
        out.extend(pending.into_iter().filter(|(_, t)| *t < prev.keep_end_sec));
    }
    // Preserve decoder sequence (including subwords), not a sort by jittered time.
    let mut last = f64::NEG_INFINITY;
    for (_, time) in &mut out {
        *time = time.max(last);
        last = *time;
    }
    out
}

/// Indices into the shared audio, capped around the cut. Two linear passes
/// avoid allocating an unbounded candidate list for an unusual decoder answer.
fn shared_tokens(tokens: &[TimedToken], from: f64, to: f64, cut: f64) -> Vec<usize> {
    let shared = || {
        tokens
            .iter()
            .enumerate()
            .filter(|(_, (_, t))| *t >= from && *t < to)
    };
    let (mut count, mut before) = (0usize, 0usize);
    for (_, (_, time)) in shared() {
        count += 1;
        before += usize::from(*time < cut);
    }
    let start = before
        .saturating_sub(MAX_ALIGN_TOKENS / 2)
        .min(count.saturating_sub(MAX_ALIGN_TOKENS));
    shared()
        .skip(start)
        .take(MAX_ALIGN_TOKENS)
        .map(|(i, _)| i)
        .collect()
}

fn token_seam(
    left: &[TimedToken],
    right: &[TimedToken],
    a: &ChunkPlan,
    b: &ChunkPlan,
) -> Option<(usize, usize)> {
    let from = a.extract_start_sec.max(b.extract_start_sec);
    let to = (a.extract_start_sec + a.extract_dur_sec).min(b.extract_start_sec + b.extract_dur_sec);
    if to <= from {
        return None;
    }
    let cut = b.keep_start_sec;
    let li = shared_tokens(left, from, to, cut);
    let ri = shared_tokens(right, from, to, cut);
    #[derive(Clone, Copy, Default)]
    struct Cell {
        count: usize,
        drift: f64,
        step: u8,
    }
    let better = |x: Cell, y: Cell| x.count > y.count || (x.count == y.count && x.drift < y.drift);
    let width = ri.len() + 1;
    let mut dp = vec![Cell::default(); (li.len() + 1) * width];
    for i in 1..=li.len() {
        for j in 1..=ri.len() {
            let up = dp[(i - 1) * width + j];
            let back = dp[i * width + j - 1];
            let mut best = if better(back, up) {
                Cell { step: 1, ..back }
            } else {
                Cell { step: 0, ..up }
            };
            let x = &left[li[i - 1]];
            let y = &right[ri[j - 1]];
            let drift = (x.1 - y.1).abs();
            if x.0 == y.0 && drift <= MAX_TOKEN_DRIFT_SEC {
                let diag = dp[(i - 1) * width + j - 1];
                let matched = Cell {
                    count: diag.count + 1,
                    drift: diag.drift + drift,
                    step: 2,
                };
                if better(matched, best) {
                    best = matched;
                }
            }
            dp[i * width + j] = best;
        }
    }
    let (mut i, mut j) = (li.len(), ri.len());
    let mut nearest = f64::INFINITY;
    let mut seam = None;
    while i > 0 && j > 0 {
        match dp[i * width + j].step {
            0 => i -= 1,
            1 => j -= 1,
            _ => {
                i -= 1;
                j -= 1;
                let x = &left[li[i]];
                let y = &right[ri[j]];
                let distance = ((x.1 + y.1) / 2.0 - cut).abs();
                // A repeated punctuation mark alone is not evidence of shared speech.
                if has_letter_or_digit(&x.0) && distance < nearest {
                    nearest = distance;
                    seam = Some((li[i], ri[j]));
                }
            }
        }
    }
    seam
}

/// Segments that are already on the recording's timeline (seconds) as sorted, non-overlapping ms segments.
pub fn to_timeline(segments: Vec<RelativeSegment>) -> Vec<Segment> {
    to_timeline_within(segments, f64::INFINITY)
}

/// As `to_timeline`, kept inside a recording of `total_sec` seconds.
pub fn to_timeline_within(segments: Vec<RelativeSegment>, total_sec: f64) -> Vec<Segment> {
    merge_pieces(&[PieceResult {
        plan: ChunkPlan {
            index: 0,
            extract_start_sec: 0.0,
            extract_dur_sec: total_sec,
            keep_start_sec: f64::NEG_INFINITY,
            keep_end_sec: f64::INFINITY,
            hard_cut: false,
        },
        segments,
    }])
}

/// A word with its times in seconds.
#[derive(Clone, Debug, PartialEq)]
pub struct TimedWord {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

/// Closing quotes and brackets that may follow a sentence end, and the
/// sentence ends themselves: the same sets as `SENTENCE_END` in
/// packages/transcribe/src/chunking.ts (ASCII, curly and CJK quotes, the
/// ellipsis, full-width marks, and Indic/Arabic/Armenian/Ethiopic/Myanmar/Khmer
/// sentence-ending punctuation).
const SENTENCE_CLOSERS: [char; 10] = [
    '"', '\'', '\u{2019}', '\u{201D}', ')', ']', '}', '\u{300D}', '\u{300F}', '\u{FF09}',
];
const SENTENCE_ENDS: [char; 16] = [
    '.', '!', '?', '\u{2026}', '\u{3002}', '\u{FF01}', '\u{FF1F}', '\u{0964}', '\u{0965}',
    '\u{061F}', '\u{06D4}', '\u{0589}', '\u{1362}', '\u{1367}', '\u{104B}', '\u{17D4}',
];

const OPENING_PUNCT: [char; 10] = [
    '(', '[', '{', '\u{201C}', '\u{2018}', '\u{300C}', '\u{300E}', '\u{FF08}', '\u{00BF}',
    '\u{00A1}',
];

fn starts_with_opening_punct(s: &str) -> bool {
    s.chars().next().is_some_and(|c| OPENING_PUNCT.contains(&c))
}

fn ends_sentence(s: &str) -> bool {
    // Strip at most one closing quote/bracket to match TS `SENTENCE_END` (`[... ]?$`).
    let stem = s
        .chars()
        .next_back()
        .filter(|c| SENTENCE_CLOSERS.contains(c))
        .map_or(s, |c| &s[..s.len() - c.len_utf8()]);
    stem.ends_with(SENTENCE_ENDS)
}

fn tidy_punctuation(s: &str) -> String {
    // " ," -> "," for a run of , . ! ? ; : that ends at whitespace or the end
    // (the TS regex /\s+([,.!?;:]+)(?=\s|$)/g). A word that only starts with a
    // dot (".env", ".NET", ".5") keeps its space.
    let is_punct = |c: char| matches!(c, ',' | '.' | '!' | '?' | ';' | ':');
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        if is_js_whitespace(chars[i]) {
            let ws_end = (i..chars.len())
                .find(|&j| !is_js_whitespace(chars[j]))
                .unwrap_or(chars.len());
            let run_end = (ws_end..chars.len())
                .find(|&j| !is_punct(chars[j]))
                .unwrap_or(chars.len());
            let stands_alone =
                run_end > ws_end && (run_end == chars.len() || is_js_whitespace(chars[run_end]));
            if !stands_alone {
                out.extend(&chars[i..ws_end]);
            }
            i = ws_end;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// Group words into readable segments: break at a sentence end once a segment
/// has a few seconds in it, at a long pause, or once it runs too long.
pub fn group_words_into_segments(words: &[TimedWord], joiner: &str) -> Vec<RelativeSegment> {
    let placed: Vec<Placed> = words
        .iter()
        .map(|word| Placed {
            word: word.clone(),
            before: None,
        })
        .collect();
    group_placed(&placed, |cur| {
        let joined = cur
            .iter()
            .map(|p| js_trim(&p.word.text))
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join(joiner);
        tidy_punctuation(&joined)
    })
}

/// `group_words_into_segments` for a transcript in `language`: scripts written
/// without spaces between words (Japanese, Chinese, Thai, Lao, Khmer, Burmese)
/// take the spacing of the provider's display `transcript` when every word
/// matches it in order, and otherwise only a space between two Latin words
/// ("GitHub Actions"). Every other language is joined with spaces.
/// `groupWordsForLanguage` in packages/transcribe/src/chunking.ts.
pub fn group_words_for_language(
    words: &[TimedWord],
    language: Option<&str>,
    transcript: Option<&str>,
) -> Vec<RelativeSegment> {
    if !is_unspaced_language(language) {
        return group_words_into_segments(words, " ");
    }
    let aligned = transcript.and_then(|t| words_with_transcript_spacing(words, t));
    let placed: Vec<Placed> = match &aligned {
        Some(a) => a
            .iter()
            .map(|(word, before)| Placed {
                word: (*word).clone(),
                before: Some(before.as_str()),
            })
            .collect(),
        None => words
            .iter()
            .map(|word| Placed {
                word: word.clone(),
                before: None,
            })
            .collect(),
    };
    group_placed(&placed, |cur| {
        let mut out = String::new();
        for (i, p) in cur.iter().enumerate() {
            if i > 0 {
                out.push_str(unspaced_separator(&cur[i - 1], p));
            }
            out.push_str(&p.word.text);
        }
        out
    })
}

/// A word and, when the display transcript gave it, the whitespace before it.
#[derive(Clone)]
struct Placed<'w> {
    word: TimedWord,
    before: Option<&'w str>,
}

fn group_placed<'w>(
    words: &[Placed<'w>],
    join: impl Fn(&[Placed<'w>]) -> String,
) -> Vec<RelativeSegment> {
    let mut segs = Vec::new();
    let mut cur: Vec<Placed<'w>> = Vec::new();
    let mut segment_end = 0.0_f64;
    let mut sentence_ended = false;
    let flush = |cur: &mut Vec<Placed<'w>>,
                 segment_end: f64,
                 sentence_ended: &mut bool,
                 segs: &mut Vec<RelativeSegment>| {
        if cur.is_empty() {
            return;
        }
        let text = js_trim(&join(cur)).to_string();
        if !text.is_empty() {
            segs.push(RelativeSegment {
                start: cur[0].word.start,
                end: segment_end,
                text,
            });
        }
        cur.clear();
        *sentence_ended = false;
    };
    for p in words {
        let w = &p.word;
        let trimmed = js_trim(&w.text);
        if trimmed.is_empty() {
            continue;
        }
        let would_split = !cur.is_empty()
            && (sentence_ended
                || w.start - segment_end > SEGMENT_GAP_SEC
                || w.end - cur[0].word.start > SEGMENT_MAX_SEC);
        if would_split {
            if !has_letter_or_digit(trimmed) && !starts_with_opening_punct(trimmed) {
                let first_start = cur[0].word.start;
                if let Some(last) = cur.last_mut() {
                    let merged = format!("{}{}", js_trim(&last.word.text), trimmed);
                    if ends_sentence(&merged) && last.word.end - first_start >= 3.0 {
                        sentence_ended = true;
                    }
                    last.word.text = merged;
                }
                continue;
            }
            flush(&mut cur, segment_end, &mut sentence_ended, &mut segs);
        }
        // Overlapping word timestamps can end out of order.
        let word_end = w.start.max(w.end);
        segment_end = if cur.is_empty() {
            word_end
        } else {
            segment_end.max(word_end)
        };
        cur.push(p.clone());
        if ends_sentence(trimmed) && w.end - cur[0].word.start >= 3.0 {
            sentence_ended = true;
        }
    }
    flush(&mut cur, segment_end, &mut sentence_ended, &mut segs);
    segs
}

/// ISO 639-1 or 639-3 tags of scripts written without spaces, with or without
/// a region or script subtag (`UNSPACED_LANGUAGE` in chunking.ts).
fn is_unspaced_language(language: Option<&str>) -> bool {
    let tag = language.unwrap_or("").trim().to_ascii_lowercase();
    let base = tag.split(['-', '_']).next().unwrap_or("");
    matches!(
        base,
        "ja" | "jpn"
            | "zh"
            | "zho"
            | "chi"
            | "cmn"
            | "yue"
            | "th"
            | "tha"
            | "lo"
            | "lao"
            | "km"
            | "khm"
            | "my"
            | "mya"
            | "bur"
    )
}

/// The words with the whitespace the display transcript puts before each, or
/// None when a word does not match the transcript in order.
fn words_with_transcript_spacing(
    words: &[TimedWord],
    text: &str,
) -> Option<Vec<(TimedWord, String)>> {
    let mut aligned = Vec::new();
    let mut offset = 0;
    for word in words {
        let token = word.text.trim();
        if token.is_empty() {
            continue;
        }
        let gap = offset;
        offset += text[offset..].len() - text[offset..].trim_start().len();
        if !text[offset..].starts_with(token) {
            return None;
        }
        aligned.push((
            TimedWord {
                start: word.start,
                end: word.end,
                text: token.to_string(),
            },
            text[gap..offset].to_string(),
        ));
        offset += token.len();
    }
    text[offset..].trim().is_empty().then_some(aligned)
}

/// A letter of the Latin script (`\p{Script=Latin}` in chunking.ts, fullwidth
/// forms included) or an ASCII digit.
fn is_latin_or_digit(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || matches!(
            c,
            '\u{AA}'
                | '\u{BA}'
                | '\u{C0}'..='\u{D6}'
                | '\u{D8}'..='\u{F6}'
                | '\u{F8}'..='\u{2AF}'
                | '\u{1E00}'..='\u{1EFF}'
                | '\u{2C60}'..='\u{2C7F}'
                | '\u{A720}'..='\u{A7FF}'
                | '\u{AB30}'..='\u{AB64}'
                | '\u{FF21}'..='\u{FF3A}'
                | '\u{FF41}'..='\u{FF5A}'
        )
}

fn is_combining_mark(c: char) -> bool {
    // Unicode combining & spacing marks (\p{M}) across Latin, Greek/Cyrillic,
    // Semitic, Indic (Devanagari, Bengali, Gurmukhi, Gujarati, Oriya, Tamil,
    // Telugu, Kannada, Malayalam, Sinhala), Southeast Asian (Thai, Lao,
    // Tibetan, Myanmar, Khmer), and CJK/variation selectors.
    matches!(
        c,
        '\u{0300}'..='\u{036F}'
            | '\u{0483}'..='\u{0489}'
            | '\u{0591}'..='\u{05BD}'
            | '\u{05BF}'
            | '\u{05C1}'..='\u{05C2}'
            | '\u{05C4}'..='\u{05C5}'
            | '\u{05C7}'
            | '\u{0610}'..='\u{061A}'
            | '\u{064B}'..='\u{065F}'
            | '\u{0670}'
            | '\u{06D6}'..='\u{06DC}'
            | '\u{06DF}'..='\u{06E4}'
            | '\u{06E7}'..='\u{06E8}'
            | '\u{06EA}'..='\u{06ED}'
            | '\u{0900}'..='\u{0903}'
            | '\u{093A}'..='\u{094F}'
            | '\u{0951}'..='\u{0957}'
            | '\u{0962}'..='\u{0963}'
            | '\u{0981}'..='\u{0983}'
            | '\u{09BC}'
            | '\u{09BE}'..='\u{09C4}'
            | '\u{09C7}'..='\u{09C8}'
            | '\u{09CB}'..='\u{09CD}'
            | '\u{09D7}'
            | '\u{09E2}'..='\u{09E3}'
            | '\u{0A01}'..='\u{0A03}'
            | '\u{0A3C}'
            | '\u{0A3E}'..='\u{0A42}'
            | '\u{0A47}'..='\u{0A48}'
            | '\u{0A4B}'..='\u{0A4D}'
            | '\u{0A70}'..='\u{0A71}'
            | '\u{0A81}'..='\u{0A83}'
            | '\u{0ABC}'
            | '\u{0ABE}'..='\u{0AC5}'
            | '\u{0AC7}'..='\u{0AC9}'
            | '\u{0ACB}'..='\u{0ACD}'
            | '\u{0AE2}'..='\u{0AE3}'
            | '\u{0B01}'..='\u{0B03}'
            | '\u{0B3C}'
            | '\u{0B3E}'..='\u{0B44}'
            | '\u{0B47}'..='\u{0B48}'
            | '\u{0B4B}'..='\u{0B4D}'
            | '\u{0B55}'..='\u{0B57}'
            | '\u{0B62}'..='\u{0B63}'
            | '\u{0B82}'
            | '\u{0BBE}'..='\u{0BC2}'
            | '\u{0BC6}'..='\u{0BC8}'
            | '\u{0BCA}'..='\u{0BCD}'
            | '\u{0BD7}'
            | '\u{0C00}'..='\u{0C04}'
            | '\u{0C3E}'..='\u{0C44}'
            | '\u{0C46}'..='\u{0C48}'
            | '\u{0C4A}'..='\u{0C4D}'
            | '\u{0C55}'..='\u{0C56}'
            | '\u{0C62}'..='\u{0C63}'
            | '\u{0C81}'..='\u{0C83}'
            | '\u{0CBC}'
            | '\u{0CBE}'..='\u{0CC4}'
            | '\u{0CC6}'..='\u{0CC8}'
            | '\u{0CCA}'..='\u{0CCD}'
            | '\u{0CD5}'..='\u{0CD6}'
            | '\u{0CE2}'..='\u{0CE3}'
            | '\u{0D00}'..='\u{0D03}'
            | '\u{0D3B}'..='\u{0D3C}'
            | '\u{0D3E}'..='\u{0D44}'
            | '\u{0D46}'..='\u{0D48}'
            | '\u{0D4A}'..='\u{0D4D}'
            | '\u{0D57}'
            | '\u{0D62}'..='\u{0D63}'
            | '\u{0D81}'..='\u{0D83}'
            | '\u{0DCA}'
            | '\u{0DCF}'..='\u{0DD4}'
            | '\u{0DD6}'
            | '\u{0DD8}'..='\u{0DDF}'
            | '\u{0E31}'
            | '\u{0E34}'..='\u{0E3A}'
            | '\u{0E47}'..='\u{0E4E}'
            | '\u{0EB1}'
            | '\u{0EB4}'..='\u{0EBC}'
            | '\u{0EC8}'..='\u{0ECE}'
            | '\u{0F71}'..='\u{0F84}'
            | '\u{102B}'..='\u{103E}'
            | '\u{17B4}'..='\u{17D3}'
            | '\u{1AB0}'..='\u{1AFF}'
            | '\u{1DC0}'..='\u{1DFF}'
            | '\u{20D0}'..='\u{20FF}'
            | '\u{302A}'..='\u{302F}'
            | '\u{3099}'..='\u{309A}'
            | '\u{FE00}'..='\u{FE0F}'
            | '\u{FE20}'..='\u{FE2F}'
    )
}

/// The separator between two words in an unspaced script (`unspacedSeparator`):
/// the transcript's own, else nothing between single letters or digits
/// ("80%"), a space between two Latin words, and nothing otherwise.
fn unspaced_separator<'w>(previous: &Placed<'_>, next: &Placed<'w>) -> &'w str {
    if let Some(before) = next.before {
        return before;
    }
    let single = |t: &str| {
        let mut chars = t.chars();
        chars.next().is_some_and(is_latin_or_digit) && chars.next().is_none()
    };
    let (prev, next) = (previous.word.text.as_str(), next.word.text.as_str());
    if single(prev) && single(next) {
        return "";
    }
    let ends_latin = prev
        .trim_end_matches([',', '.', ';', ':', '!', '?'])
        .trim_end_matches(is_combining_mark)
        .chars()
        .next_back()
        .is_some_and(is_latin_or_digit);
    let starts_latin = next.chars().next().is_some_and(is_latin_or_digit);
    if ends_latin && starts_latin {
        " "
    } else {
        ""
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sil(a: f64, b: f64) -> SilenceSpan {
        SilenceSpan {
            start_sec: a,
            end_sec: b,
        }
    }

    const PARAKEET: ChunkPlanOptions = ChunkPlanOptions {
        target_sec: 130.0,
        max_sec: 180.0,
        overlap_sec: 2.5,
        min_sec: 15.0,
    };
    const WHISPER: ChunkPlanOptions = ChunkPlanOptions {
        target_sec: 24.0,
        max_sec: 28.0,
        overlap_sec: 0.0,
        min_sec: 5.0,
    };

    #[test]
    fn short_audio_is_one_piece() {
        let p = plan_chunks(&[], 120.0, &PARAKEET);
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].extract_dur_sec, 120.0);
        assert!(p[0].keep_start_sec.is_infinite() && p[0].keep_end_sec.is_infinite());
        assert!(plan_chunks(&[], 0.0, &PARAKEET).is_empty());
    }

    #[test]
    fn cuts_land_in_silences_near_the_target() {
        let silences = [
            sil(100.0, 101.0),
            sil(128.0, 130.0),
            sil(250.0, 251.0),
            sil(262.0, 264.0),
        ];
        let p = plan_chunks(&silences, 400.0, &PARAKEET);
        assert_eq!(p.len(), 3);
        assert_eq!(p[0].keep_end_sec, 129.0);
        assert_eq!(p[1].keep_start_sec, 129.0);
        assert_eq!(p[1].keep_end_sec, 263.0);
        assert!(!p[0].hard_cut && !p[1].hard_cut);
        assert_eq!(p[1].extract_start_sec, 126.5);
        for c in &p {
            assert!(c.extract_dur_sec <= PARAKEET.max_sec + 1e-9, "{c:?}");
        }
    }

    #[test]
    fn no_silence_still_fits_the_hard_limit() {
        let total = 3600.0;
        let p = plan_chunks(&[], total, &PARAKEET);
        assert!(p.len() > 20);
        assert!(p.iter().all(|c| c.extract_dur_sec <= 180.0 + 1e-9));
        assert!(p.iter().all(|c| c.hard_cut));
        assert_eq!(
            p.last().unwrap().extract_start_sec + p.last().unwrap().extract_dur_sec,
            total
        );
        let w = plan_chunks(&[], 100.0, &WHISPER);
        assert!(w.iter().all(|c| c.extract_dur_sec <= 28.0 + 1e-9));
        // Whisper pieces do not overlap.
        for pair in w.windows(2) {
            assert!(
                (pair[0].extract_start_sec + pair[0].extract_dur_sec - pair[1].extract_start_sec)
                    .abs()
                    < 1e-9
            );
        }
    }

    #[test]
    fn speech_and_trim_follow_silences() {
        let s = [sil(0.0, 2.0), sil(8.0, 10.0)];
        assert_eq!(speech_sec_in(&s, 0.0, 10.0), 6.0);
        assert_eq!(trim_to_speech(&s, 0.0, 10.0), (2.0, 8.0));
        assert_eq!(speech_sec_in(&[sil(0.0, 10.0)], 0.0, 10.0), 0.0);
    }

    #[test]
    fn merge_keeps_overlap_once_and_never_overlaps() {
        let plans = plan_chunks(&[sil(129.0, 131.0)], 250.0, &PARAKEET);
        assert_eq!(plans.len(), 2);
        let seam = plans[0].keep_end_sec; // 130
        let a = PieceResult {
            plan: plans[0],
            segments: vec![
                RelativeSegment {
                    start: 120.0,
                    end: 129.0,
                    text: "first".into(),
                },
                RelativeSegment {
                    start: 129.6,
                    end: 131.0,
                    text: "dup".into(),
                }, // centre 130.3: belongs to piece 2
            ],
        };
        let off = plans[1].extract_start_sec; // 127.5
        let b = PieceResult {
            plan: plans[1],
            segments: vec![
                RelativeSegment {
                    start: 129.6 - off,
                    end: 131.0 - off,
                    text: "dup".into(),
                },
                RelativeSegment {
                    start: 128.0 - off,
                    end: 129.5 - off,
                    text: "early".into(),
                }, // centre 128.75: belongs to piece 1
            ],
        };
        assert_eq!(seam, 130.0);
        let m = merge_pieces(&[a, b]);
        let texts: Vec<_> = m.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(texts, vec!["first", "dup"]);
        assert_eq!(m[1].start_ms, 129_600);
    }

    #[test]
    fn merge_nudges_overlapping_segments() {
        let m = to_timeline(vec![
            RelativeSegment {
                start: 1.0,
                end: 3.0,
                text: " a ".into(),
            },
            RelativeSegment {
                start: 2.0,
                end: 2.5,
                text: "b".into(),
            },
            RelativeSegment {
                start: 4.0,
                end: 5.0,
                text: "  ".into(),
            },
        ]);
        assert_eq!(
            m,
            vec![
                Segment {
                    start_ms: 1000,
                    end_ms: 3000,
                    text: "a".into()
                },
                Segment {
                    start_ms: 3000,
                    end_ms: 3000,
                    text: "b".into()
                },
            ]
        );
    }

    fn toks(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn tokens_group_on_pauses_and_punctuation_stays() {
        let t = toks(&[" Hello", " world", ".", " Next", " one"]);
        let ts = [0.0, 0.3, 1.5, 1.6, 1.9];
        let g = group_tokens_into_segments(&t, &ts);
        assert_eq!(g.len(), 2);
        assert_eq!(g[0].text, "Hello world.");
        assert_eq!(g[1].text, "Next one");
        assert_eq!(g[0].end, 0.7); // 0.3 + tail, the "." did not move it
        assert!(g[0].end <= g[1].start);
    }

    #[test]
    fn long_runs_split_only_at_word_starts() {
        let mut t = Vec::new();
        let mut ts = Vec::new();
        for i in 0..50 {
            t.push(if i % 2 == 0 {
                " wo".to_string()
            } else {
                "rd".to_string()
            });
            ts.push(i as f64 * 0.5);
        }
        let g = group_tokens_into_segments(&t, &ts);
        assert!(g.len() >= 2);
        assert!(g
            .iter()
            .all(|s| s.text.starts_with("wo") && s.text.ends_with("rd")));
    }

    #[test]
    fn token_merge_across_a_cut_keeps_a_sentence_once() {
        let plans = plan_chunks(&[], 300.0, &PARAKEET);
        let seam = plans[0].keep_end_sec;
        let tokens = toks(&[" a", " b", " c"]);
        // The same three tokens seen by both pieces, straddling the seam.
        let abs = [seam - 1.0, seam - 0.5, seam + 0.2];
        let rel0: Vec<f64> = abs.iter().map(|t| t - plans[0].extract_start_sec).collect();
        let rel1: Vec<f64> = abs.iter().map(|t| t - plans[1].extract_start_sec).collect();
        let mut all = tokens_in_core(&plans[0], &tokens, &rel0);
        all.extend(tokens_in_core(&plans[1], &tokens, &rel1));
        all.sort_by(|a, b| a.1.total_cmp(&b.1));
        let (tk, tt): (Vec<String>, Vec<f64>) = all.into_iter().unzip();
        let segs = to_timeline(group_tokens_into_segments(&tk, &tt));
        assert_eq!(segs.len(), 1);
        assert_eq!(segs[0].text, "a b c");
    }

    #[test]
    fn words_group_into_sentences() {
        let w = |s: f64, e: f64, t: &str| TimedWord {
            start: s,
            end: e,
            text: t.into(),
        };
        let words = vec![
            w(0.0, 0.5, "This"),
            w(0.5, 1.0, "is"),
            w(1.0, 3.2, "fine."),
            w(3.3, 3.6, "Then"),
            w(3.6, 3.9, ","),
            w(5.0, 5.5, "later"),
        ];
        let g = group_words_into_segments(&words, " ");
        let texts: Vec<_> = g.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(texts, vec!["This is fine.", "Then,", "later"]);
    }

    fn word(start: f64, end: f64, text: &str) -> TimedWord {
        TimedWord {
            start,
            end,
            text: text.into(),
        }
    }

    #[test]
    fn word_group_preserves_the_furthest_end() {
        let words = [word(0.0, 2.4, "Save"), word(0.5, 0.8, "it")];
        let segments = to_timeline(group_words_into_segments(&words, " "));

        assert_eq!(
            segments,
            vec![Segment {
                start_ms: 0,
                end_ms: 2400,
                text: "Save it".into(),
            }]
        );
    }

    #[test]
    fn word_groups_split_at_real_pauses() {
        let words = [
            word(0.0, 2.4, "Save"),
            word(0.5, 0.8, "it"),
            word(2.6, 2.8, "now"),
            word(4.0, 4.2, "Done"),
        ];
        let segments = group_words_into_segments(&words, " ");

        assert_eq!(segments.len(), 2);
        assert_eq!(segments[0].text, "Save it now");
        assert_eq!(segments[0].end, 2.8);
        assert_eq!(segments[1].text, "Done");
        assert_eq!(segments[1].start, 4.0);
    }

    fn rel(start: f64, end: f64, text: &str) -> RelativeSegment {
        RelativeSegment {
            start,
            end,
            text: text.into(),
        }
    }

    fn whole(total: f64) -> ChunkPlan {
        ChunkPlan {
            index: 0,
            extract_start_sec: 0.0,
            extract_dur_sec: total,
            keep_start_sec: f64::NEG_INFINITY,
            keep_end_sec: f64::INFINITY,
            hard_cut: false,
        }
    }

    #[test]
    fn merge_clamps_segments_to_the_audio_each_piece_was_given() {
        let m = merge_pieces(&[PieceResult {
            plan: whole(4.0),
            segments: vec![
                rel(-0.2, 1.0, "before zero"),
                rel(3.5, 30.0, "past the end"),
            ],
        }]);
        let times: Vec<_> = m.iter().map(|s| (s.start_ms, s.end_ms)).collect();
        assert_eq!(times, vec![(0, 1000), (3500, 4000)]);
    }

    #[test]
    fn merge_drops_segments_wholly_outside_the_audio_zero_length_included() {
        let m = merge_pieces(&[PieceResult {
            plan: whole(4.0),
            segments: vec![
                rel(-3.0, -1.0, "before"),
                rel(-1.0, -1.0, "point before"),
                rel(1.0, 2.0, "inside"),
                rel(11.0, 12.0, "after"),
                rel(30.0, 30.0, "Thank you."),
                rel(31.0, 30.0, "reversed"),
            ],
        }]);
        let texts: Vec<_> = m.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(texts, vec!["inside"]);
    }

    #[test]
    fn merge_keeps_zero_length_segments_inside_the_audio_and_at_its_edges() {
        let m = merge_pieces(&[PieceResult {
            plan: whole(4.0),
            segments: vec![
                rel(0.0, 0.0, "at the start"),
                rel(2.0, 2.0, "inside"),
                rel(4.0, 4.0, "at the end"),
            ],
        }]);
        let texts: Vec<_> = m.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(texts, vec!["at the start", "inside", "at the end"]);
    }

    #[test]
    fn to_timeline_within_stays_inside_the_recording() {
        let segs = vec![rel(-0.25, 1.0, "a"), rel(4.0, 5.5, "b"), rel(6.0, 7.0, "c")];
        let times: Vec<_> = to_timeline_within(segs.clone(), 5.0)
            .iter()
            .map(|s| (s.start_ms, s.end_ms))
            .collect();
        assert_eq!(times, vec![(0, 1000), (4000, 5000)]);
        // Unbounded, only the start of the recording applies.
        let times: Vec<_> = to_timeline(segs)
            .iter()
            .map(|s| (s.start_ms, s.end_ms))
            .collect();
        assert_eq!(times, vec![(0, 1000), (4000, 5500), (6000, 7000)]);
    }

    /// The same sentence ends as `groupWordsIntoSegments` in
    /// packages/transcribe (its test "breaks after viewer-supported sentence
    /// ending"), so the desktop app and the CLI cut a transcript alike.
    #[test]
    fn words_break_after_every_sentence_end_the_ts_grouper_knows() {
        let ends = [
            "done.",
            "done!",
            "done?",
            "終わり。",
            "終わり！",
            "終わり？",
            "wait…",
            "done.\u{201D}",
            "done.\u{2019}",
            "done.\"",
            "done.)",
            "done.]",
            "done.}",
            "「終わり。」",
            "『終わり。』",
            "（終わり。）",
            "ठीक है\u{0964}",
            "नमस्ते\u{0965}",
            "كيف حالك\u{061F}",
            "ٹھیک ہے\u{06D4}",
            "Ավարտ\u{0589}",
            "ተፈጸመ\u{1362}",
            "እንዴት\u{1367}",
            "ပြီးပြီ\u{104B}",
            "ចប់\u{17D4}",
        ];
        let missed: Vec<&str> = ends
            .into_iter()
            .filter(|text| {
                let words = vec![
                    TimedWord {
                        start: 0.0,
                        end: 3.0,
                        text: (*text).into(),
                    },
                    TimedWord {
                        start: 3.1,
                        end: 3.5,
                        text: "Next".into(),
                    },
                ];
                let g = group_words_into_segments(&words, " ");
                let texts: Vec<_> = g.iter().map(|s| s.text.as_str()).collect();
                texts != vec![*text, "Next"]
            })
            .collect();
        assert!(missed.is_empty(), "no segment break after {missed:?}");
    }

    fn joined(texts: &[&str]) -> String {
        let words: Vec<TimedWord> = texts
            .iter()
            .enumerate()
            .map(|(i, t)| TimedWord {
                start: i as f64 * 0.3,
                end: i as f64 * 0.3 + 0.3,
                text: (*t).into(),
            })
            .collect();
        group_words_into_segments(&words, " ")[0].text.clone()
    }

    #[test]
    fn words_starting_with_a_dot_keep_their_space() {
        assert_eq!(
            joined(&["Open", "the", ".env", "file"]),
            "Open the .env file"
        );
        assert_eq!(joined(&["It's", "a", ".NET", "app."]), "It's a .NET app.");
        assert_eq!(joined(&["about", ".5", "seconds"]), "about .5 seconds");
        assert_eq!(joined(&["rename", "it", ".tsx"]), "rename it .tsx");
    }

    #[test]
    fn punctuation_words_still_join() {
        assert_eq!(joined(&["Yes", ",", "and", "no", "."]), "Yes, and no.");
        assert_eq!(joined(&["wait", "...", "what", "?!"]), "wait... what?!");
        assert_eq!(
            joined(&["Note", ":", "done", ";", "next"]),
            "Note: done; next"
        );
    }

    // The same cases as groupWordsForLanguage in packages/transcribe/test/chunking.test.ts.
    fn timed(texts: &[&str]) -> Vec<TimedWord> {
        let step = 1.0 / texts.len() as f64;
        texts
            .iter()
            .enumerate()
            .map(|(i, t)| TimedWord {
                start: i as f64 * step,
                end: (i + 1) as f64 * step,
                text: (*t).into(),
            })
            .collect()
    }

    fn for_language(texts: &[&str], language: &str, transcript: Option<&str>) -> String {
        let segs = group_words_for_language(&timed(texts), Some(language), transcript);
        assert_eq!(segs.len(), 1, "{segs:?}");
        segs[0].text.clone()
    }

    #[test]
    fn unspaced_scripts_join_words_without_spaces() {
        for (language, first, second, expected) in [
            ("ja-JP", "画面を", "開く", "画面を開く"),
            ("lo", "ຂອບ", "ໃຈ", "ຂອບໃຈ"),
            ("khm", "អរ", "គុណ", "អរគុណ"),
            ("mya", "ကျေးဇူး", "တင်ပါတယ်", "ကျေးဇူးတင်ပါတယ်"),
            ("th", "ขอบ", "คุณ", "ขอบคุณ"),
            ("ko-KR", "화면을", "여세요", "화면을 여세요"),
            ("und", "read", "on", "read on"),
            ("en", "Hello", "world", "Hello world"),
        ] {
            assert_eq!(
                for_language(&[first, second], language, None),
                expected,
                "{language}"
            );
        }
    }

    #[test]
    fn unspaced_scripts_keep_spaces_between_latin_words_and_none_inside_numbers() {
        assert_eq!(
            for_language(&["GitHub", "Actions", "を", "使う"], "ja", None),
            "GitHub Actionsを使う"
        );
        assert_eq!(
            for_language(&["省", "下", "8", "0", "%"], "zh", None),
            "省下80%"
        );
    }

    #[test]
    fn unspaced_scripts_take_the_transcript_spacing_only_when_every_word_matches() {
        assert_eq!(
            for_language(
                &["GitHub", "Actions", "を", "使う"],
                "ja",
                Some("GitHub Actions を使う")
            ),
            "GitHub Actions を使う"
        );
        for language in ["ZH_hant", "cmn", "yue"] {
            assert_eq!(
                for_language(&["省", "下", "8", "0", "%"], language, Some("省 下80%额外")),
                "省下80%"
            );
        }
    }

    #[test]
    fn unspaced_scripts_still_break_at_a_sentence_end() {
        let words = vec![
            TimedWord {
                start: 0.1,
                end: 1.1,
                text: "まだ".into(),
            },
            TimedWord {
                start: 1.1,
                end: 3.2,
                text: "です。".into(),
            },
            TimedWord {
                start: 3.3,
                end: 3.8,
                text: "次".into(),
            },
        ];
        let texts: Vec<String> = group_words_for_language(&words, Some("ja-JP"), None)
            .into_iter()
            .map(|s| s.text)
            .collect();
        assert_eq!(texts, vec!["まだです。", "次"]);
    }
}

#[cfg(test)]
mod overlap_tests {
    use super::*;

    fn plans() -> Vec<ChunkPlan> {
        plan_chunks(
            &[],
            400.0,
            &ChunkPlanOptions {
                target_sec: 130.0,
                max_sec: 180.0,
                overlap_sec: 2.5,
                min_sec: 15.0,
            },
        )
    }

    fn merge(plans: &[ChunkPlan], words: &[Vec<(&str, f64)>]) -> Vec<TimedToken> {
        let tokens: Vec<Vec<String>> = words
            .iter()
            .map(|w| w.iter().map(|(s, _)| s.to_string()).collect())
            .collect();
        let times: Vec<Vec<f64>> = plans
            .iter()
            .zip(words)
            .map(|(p, w)| w.iter().map(|(_, t)| t - p.extract_start_sec).collect())
            .collect();
        let pieces: Vec<_> = plans
            .iter()
            .enumerate()
            .map(|(i, p)| ChunkTokenResult {
                plan: *p,
                tokens: &tokens[i],
                timestamps: &times[i],
            })
            .collect();
        merge_chunk_tokens(&pieces)
    }

    fn text(tokens: &[TimedToken]) -> String {
        tokens
            .iter()
            .map(|(s, _)| s.as_str())
            .collect::<String>()
            .trim()
            .into()
    }

    #[test]
    fn repeated_words_are_not_blindly_deduplicated() {
        let p = plans();
        let out = merge(
            &p[..2],
            &[
                vec![(" yes", 129.8), (" yes", 130.2), (" now", 130.5)],
                vec![(" yes", 129.82), (" yes", 130.22), (" now", 130.52)],
            ],
        );
        assert_eq!(text(&out), "yes yes now");
        assert!(out.windows(2).all(|w| w[0].1 <= w[1].1));
    }

    #[test]
    fn subwords_and_punctuation_stay_in_decoder_order_despite_drift() {
        let p = plans();
        let out = merge(
            &p[..2],
            &[
                vec![
                    (" Click", 129.5),
                    (" Sav", 130.02),
                    ("e", 130.03),
                    (" now", 130.5),
                    ("!", 130.6),
                ],
                vec![
                    (" Click", 129.5),
                    (" Sav", 129.98),
                    ("e", 129.99),
                    (" now", 130.5),
                    ("!", 130.6),
                ],
            ],
        );
        assert_eq!(text(&out), "Click Save now!");
        assert!(out.windows(2).all(|w| w[0].1 <= w[1].1));
    }

    #[test]
    fn three_chunks_reconcile_each_boundary() {
        let p = plans();
        let out = merge(
            &p,
            &[
                vec![(" Click", 129.5), (" Save", 130.02), (" now", 130.5)],
                vec![
                    (" Click", 129.5),
                    (" Save", 129.98),
                    (" now", 130.5),
                    (" Then", 259.5),
                    (" stop", 259.98),
                    (" here", 260.5),
                ],
                vec![(" Then", 259.5), (" stop", 260.02), (" here", 260.5)],
            ],
        );
        assert_eq!(text(&out), "Click Save now Then stop here");
    }

    #[test]
    fn unrelated_or_distant_tokens_fall_back_to_owned_intervals() {
        let p = plans();
        for right in [" different", " same"] {
            let out = merge(
                &p[..2],
                &[
                    vec![(" same", 129.1), (" padding", 130.9)],
                    vec![(" padding", 129.1), (right, 130.9)],
                ],
            );
            assert_eq!(text(&out), format!("same{right}"));
        }
    }

    #[test]
    fn missing_chunk_and_nonoverlapping_audio_cannot_match() {
        let mut p = plans();
        let words = [
            vec![(" left", 129.5), (" seam", 130.02), (" tail", 130.5)],
            vec![(" left", 129.5), (" seam", 129.98), (" tail", 130.5)],
        ];
        p[1].index = 2;
        assert_eq!(text(&merge(&p[..2], &words)), "left tail");
        // Remove actual shared audio, without changing the ownership cut.
        p[1].index = 1;
        p[0].extract_dur_sec = 130.0;
        p[1].extract_start_sec = 130.0;
        assert_eq!(text(&merge(&p[..2], &words)), "left tail");
    }

    #[test]
    fn missing_piece_does_not_recover_tokens_from_its_neighbors_padding() {
        let p = plans();
        assert_eq!(
            text(&merge(
                &[p[0], p[2]],
                &[
                    vec![(" before", 129.0), (" lost", 130.02)],
                    vec![(" lost", 259.98), (" after", 261.0)],
                ]
            )),
            "before after"
        );
    }

    #[test]
    fn alignment_candidates_are_bounded_even_for_dense_decoder_output() {
        let tokens: Vec<_> = (0..2000)
            .map(|i| (format!(" w{i}"), 128.0 + i as f64 / 500.0))
            .collect();
        let shared = shared_tokens(&tokens, 127.5, 132.5, 130.0);
        assert_eq!(shared.len(), MAX_ALIGN_TOKENS);
        assert!(shared.iter().any(|i| tokens[*i].1 == 130.0));
        let p = plans();
        let words: Vec<_> = tokens.iter().map(|(s, t)| (s.as_str(), *t)).collect();
        let out = merge(&p[..2], &[words.clone(), words]);
        assert_eq!(out, tokens);
    }

    #[test]
    fn punctuation_alone_does_not_justify_a_seam() {
        let p = plans();
        assert_eq!(
            text(&merge(
                &p[..2],
                &[
                    vec![(" before", 129.5), (".", 130.02)],
                    vec![(".", 129.98), (" after", 130.5)],
                ]
            )),
            "before after"
        );
    }

    #[test]
    fn single_piece_retains_the_existing_core_timestamp_policy() {
        let p = plan_chunks(
            &[],
            1.0,
            &ChunkPlanOptions {
                target_sec: 130.0,
                max_sec: 180.0,
                overlap_sec: 2.5,
                min_sec: 15.0,
            },
        );
        let tokens = vec![" head".to_string(), " tail".to_string()];
        let times = vec![-0.01, 1.01];
        assert_eq!(
            merge_chunk_tokens(&[ChunkTokenResult {
                plan: p[0],
                tokens: &tokens,
                timestamps: &times,
            }]),
            tokens_in_core(&p[0], &tokens, &times)
        );
    }

    #[test]
    fn empty_and_invalid_token_times_are_not_alignment_evidence() {
        let p = plans();
        assert!(merge_chunk_tokens(&[]).is_empty());
        let out = merge(
            &p[..2],
            &[
                vec![(" before", 129.0), (" invalid", f64::NAN)],
                vec![(" after", 131.0), (" invalid", f64::INFINITY)],
            ],
        );
        assert_eq!(text(&out), "before after");
        let out = merge(&p[..2], &[vec![], vec![(" after", 131.0)]]);
        assert_eq!(text(&out), "after");
    }

    #[test]
    fn token_and_word_grouping_match_chunking_ts_edge_cases() {
        // 1. Leading blank token must not open a segment at its earlier timestamp.
        let toks: Vec<String> = [" ", ",", " the", ","]
            .iter()
            .map(|s| (*s).into())
            .collect();
        let segs = group_tokens_into_segments(&toks, &[0.8, 7.6, 7.9, 9.2]);
        assert_eq!(segs.len(), 1);
        assert_eq!(segs[0].text, ", the,");
        assert!((segs[0].start - 7.6).abs() < 1e-9);

        // 2. NaN first timestamp falls back to 0.0 so subsequent pause splits still work.
        let toks: Vec<String> = [".", ",", "re"].iter().map(|s| (*s).into()).collect();
        let segs = group_tokens_into_segments(&toks, &[f64::NAN, 2.26, 2.97]);
        assert_eq!(segs.len(), 2);
        assert_eq!(segs[0].text, ".,");
        assert_eq!(segs[0].start, 0.0);
        assert_eq!(segs[1].text, "re");

        // 3. Devanagari vowel sign (U+093F) stays attached to its consonant, never splits syllable.
        let toks: Vec<String> = [" क", "ि", " स"].iter().map(|s| (*s).into()).collect();
        let segs = group_tokens_into_segments(&toks, &[0.0, 1.5, 1.6]);
        assert_eq!(segs.len(), 2);
        assert_eq!(segs[0].text, "कि");
        assert_eq!(segs[1].text, "स");

        // 4. ends_sentence strips at most one closer, matching TS SENTENCE_END.
        let words = vec![
            TimedWord {
                text: "He".into(),
                start: 0.0,
                end: 0.5,
            },
            TimedWord {
                text: "said".into(),
                start: 0.5,
                end: 1.0,
            },
            TimedWord {
                text: "(\"stop.\")".into(),
                start: 1.0,
                end: 3.5,
            },
            TimedWord {
                text: "Then".into(),
                start: 3.6,
                end: 4.0,
            },
        ];
        let segs = group_words_into_segments(&words, " ");
        assert_eq!(segs.len(), 1);
        assert_eq!(segs[0].text, "He said (\"stop.\") Then");

        // 5. U+FEFF (BOM) is whitespace to JS trim, U+0085 (NEL) is not.
        let bom_words = vec![
            TimedWord {
                text: "Hi".into(),
                start: 0.0,
                end: 0.2,
            },
            TimedWord {
                text: "\u{feff}".into(),
                start: 0.2,
                end: 0.3,
            },
            TimedWord {
                text: "there".into(),
                start: 0.3,
                end: 0.5,
            },
        ];
        let segs = group_words_into_segments(&bom_words, " ");
        assert_eq!(segs.len(), 1);
        assert_eq!(segs[0].text, "Hi there");

        let nel_words = vec![
            TimedWord {
                text: "Yes".into(),
                start: 0.0,
                end: 0.2,
            },
            TimedWord {
                text: "\u{0085},".into(),
                start: 0.2,
                end: 0.3,
            },
            TimedWord {
                text: "ok".into(),
                start: 0.3,
                end: 0.5,
            },
        ];
        let segs = group_words_into_segments(&nel_words, " ");
        assert_eq!(segs.len(), 1);
        assert_eq!(segs[0].text, "Yes \u{0085}, ok");
    }
}
