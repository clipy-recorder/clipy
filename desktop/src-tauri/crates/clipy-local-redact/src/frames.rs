//! From the text read in one frame to the boxes to black out.
//!
//! The native side (Vision on macOS) returns each recognised line with its
//! box and a box per whitespace-separated token, offsets in UTF-16 code units
//! as `NSString` counts them. A secret is blacked out token by token: the
//! whole of every token it touches, so `OPENAI_API_KEY=sk-…` loses its name as
//! well as its value. Covering a little more than the secret is the safe side;
//! splitting a token's box by character count would under-cover proportional
//! fonts.

use serde::{Deserialize, Serialize};

use crate::patterns::{find_secrets, SecretKind};

/// A box in the frame, normalised to 0..1, origin at the top left.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    fn union(self, other: Rect) -> Rect {
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        let right = (self.x + self.width).max(other.x + other.width);
        let bottom = (self.y + self.height).max(other.y + other.height);
        Rect {
            x,
            y,
            width: right - x,
            height: bottom - y,
        }
    }

    /// Grown by a share of the line height on every side, so antialiased
    /// glyph edges and a slightly tight OCR box are covered too; clamped to
    /// the frame.
    fn padded(self, line_height: f64) -> Rect {
        let dx = line_height * 0.35;
        let dy = line_height * 0.2;
        let x = (self.x - dx).max(0.0);
        let y = (self.y - dy).max(0.0);
        let right = (self.x + self.width + dx).min(1.0);
        let bottom = (self.y + self.height + dy).min(1.0);
        Rect {
            x,
            y,
            width: (right - x).max(0.0),
            height: (bottom - y).max(0.0),
        }
    }

    fn is_valid(&self) -> bool {
        [self.x, self.y, self.width, self.height]
            .iter()
            .all(|v| v.is_finite())
            && self.width > 0.0
            && self.height > 0.0
    }
}

/// One whitespace-separated token of a line: `[start, end)` in UTF-16 units.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OcrToken {
    pub start: usize,
    pub end: usize,
    #[serde(rename = "box")]
    pub rect: Rect,
}

/// One line as text recognition read it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OcrLine {
    pub text: String,
    #[serde(rename = "box")]
    pub rect: Rect,
    #[serde(default)]
    pub tokens: Vec<OcrToken>,
}

/// A box to black out, and what was under it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Region {
    #[serde(rename = "box")]
    pub rect: Rect,
    pub kind: SecretKind,
}

/// Most lines below a `BEGIN … PRIVATE KEY` line that are blacked out as its
/// body. A 4096-bit RSA key is about 50 lines of base64.
const MAX_KEY_BODY_LINES: usize = 60;

fn begins_private_key(text: &str) -> bool {
    text.contains("-----BEGIN") && text.contains("PRIVATE KEY")
}

fn ends_private_key(text: &str) -> bool {
    text.contains("-----END") && text.contains("PRIVATE KEY")
}

/// A line of a PEM body: base64 only, with a digit, `+` or `/` in it (so a
/// line of prose is not one). OCR may split it with a stray space.
fn is_key_body(text: &str) -> bool {
    let text = text.trim();
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    text.chars().filter(|c| c.is_whitespace()).count() <= 1
        && compact.len() >= 4
        && compact
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '='))
        && compact
            .chars()
            .any(|c| c.is_ascii_digit() || matches!(c, '+' | '/'))
}

/// UTF-16 offset of byte offset `byte` in `text`.
fn utf16_at(text: &str, byte: usize) -> usize {
    text[..byte].encode_utf16().count()
}

/// The boxes to black out in one frame, given its recognised lines in
/// reading order (top to bottom).
pub fn frame_regions(lines: &[OcrLine]) -> Vec<Region> {
    let mut regions = Vec::new();
    // Inside a PEM block whose BEGIN line was on an earlier line: each body
    // line is blacked out whole until the END line, a line that is not
    // base64, or the cap.
    let mut key_body_left = 0usize;
    for line in lines.iter().filter(|line| line.rect.is_valid()) {
        let height = line.rect.height;
        if key_body_left > 0 {
            if ends_private_key(&line.text) || is_key_body(&line.text) {
                regions.push(Region {
                    rect: line.rect.padded(height),
                    kind: SecretKind::PrivateKey,
                });
                key_body_left = if ends_private_key(&line.text) {
                    0
                } else {
                    key_body_left - 1
                };
                continue;
            }
            key_body_left = 0;
        }
        if begins_private_key(&line.text) && !ends_private_key(&line.text) {
            key_body_left = MAX_KEY_BODY_LINES;
        }
        for secret in find_secrets(&line.text) {
            let start = utf16_at(&line.text, secret.start);
            let end = utf16_at(&line.text, secret.end);
            let covered = line
                .tokens
                .iter()
                .filter(|token| token.rect.is_valid() && token.start < end && start < token.end)
                .map(|token| token.rect)
                .reduce(Rect::union)
                // No token boxes (or none overlap): the whole line.
                .unwrap_or(line.rect);
            regions.push(Region {
                rect: covered.padded(height),
                kind: secret.kind,
            });
        }
    }
    regions
}
