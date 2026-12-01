//! Meeting notes on this computer, without a bot in the call.
//!
//! A meeting recording keeps two audio tracks next to the video: the
//! microphone (you) and the computer's own output (everyone else on the call).
//! Everything that does not need the app lives here, pure and tested on any
//! machine:
//!
//! - [`track`]: writes each track as 16 kHz mono WAV while recording, on the
//!   recording's own timeline, and reads it back.
//! - [`level`]: 20 ms level envelopes, and how closely the microphone follows
//!   the call audio (the call leaking from your speakers into your mic).
//! - [`assemble`]: the two tracks' transcripts and the call track's speaker
//!   turns into one transcript of who said what, without the leaked lines.
//! - [`notes`]: the prompt for the notes (summary, decisions, action items),
//!   long meetings condensed in parts, and the answer read back.
//! - [`sources`]: which transcript lines each line of the notes came from,
//!   only where the evidence is clear.
//! - [`export`]: the notes and transcript as Markdown.
//! - [`detect`]: which apps are calls, and when one starts and ends, from the
//!   apps using the microphone.
//! - [`model`]: the saved meeting (`meeting.json`).

pub mod assemble;
pub mod detect;
pub mod export;
pub mod level;
pub mod model;
pub mod notes;
pub mod sources;
mod text;
pub mod track;

pub use model::{Meeting, Speaker, Utterance};
