//! Secrets in a take, found before the AREC goes to an agent.
//!
//! A developer showing an agent a bug often has a secret on screen: an `.env`
//! open in the editor, `export OPENAI_API_KEY=…` in a terminal, a bearer
//! token in the browser's network tab. Clipy already drops typed keys from the
//! interaction sidecar; this crate covers the same secrets when they are
//! pixels in a frame or words in the transcript.
//!
//! - [`find_secrets`] matches one piece of text against a fixed, built-in list
//!   of secret shapes ([`patterns`]). There are no user-supplied patterns, and
//!   the `regex` crate matches in linear time.
//! - [`redact_text`] replaces each match with `[redacted: API key]` and the
//!   like, for transcript segments.
//! - [`frame_regions`] takes the lines that on-device text recognition read in
//!   one frame (with a box per whitespace-separated token) and returns the
//!   boxes to black out.
//! - [`Report`] is what a take records about it (`redactions.json`), and the
//!   lines the AREC prints, so the agent knows a gap is deliberate.
//!
//! Nothing here does I/O or touches a platform API, so it is tested anywhere.

mod frames;
mod patterns;
mod report;

pub use frames::{frame_regions, OcrLine, OcrToken, Rect, Region};
pub use patterns::{find_secrets, redact_text, Found, SecretKind};
pub use report::{FrameReport, Report, REPORT_FILE};
