//! What a take records about redaction (`redactions.json` in its folder),
//! and the lines the AREC prints from it.
//!
//! The AREC says what was blacked out so the agent knows the gap is
//! deliberate and does not ask for the original, and it says what was not
//! covered (the MP4; frames on a system that cannot read text) so nobody
//! takes the frames as proof that the take holds no secret.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::patterns::SecretKind;

/// The file in the take's folder.
pub const REPORT_FILE: &str = "redactions.json";

/// One frame that had something blacked out.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameReport {
    /// The frame's path relative to the take, as `frames.json` names it.
    pub frame: String,
    pub regions: usize,
    pub kinds: Vec<SecretKind>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    /// Frames whose text was read.
    pub frames_scanned: usize,
    /// Frames that could not be read or rewritten: the reason, per frame.
    #[serde(default)]
    pub frames_failed: Vec<String>,
    /// Frames that had at least one box blacked out.
    #[serde(default)]
    pub frames: Vec<FrameReport>,
    /// Why frames were not scanned at all (no text recognition on this
    /// system). `None` when they were.
    #[serde(default)]
    pub frames_unscanned: Option<String>,
    /// Secrets replaced in the transcript.
    pub transcript_redactions: usize,
    #[serde(default)]
    pub transcript_kinds: Vec<SecretKind>,
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn kinds_phrase<'a>(kinds: impl Iterator<Item = &'a SecretKind>) -> String {
    let labels: BTreeSet<&str> = kinds.map(|k| k.label()).collect();
    let labels: Vec<&str> = labels.into_iter().collect();
    match labels.as_slice() {
        [] => "secrets".to_string(),
        [one] => format!("{one}s"),
        [rest @ .., last] => format!("{}s and {last}s", rest.join("s, ")),
    }
}

impl Report {
    pub fn regions(&self) -> usize {
        self.frames.iter().map(|f| f.regions).sum()
    }

    /// The AREC's lines, without the leading `- `. Always says the MP4 is not
    /// redacted, since the AREC links it.
    pub fn arec_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        let regions = self.regions();
        if regions > 0 {
            let names: Vec<&str> = self.frames.iter().map(|f| f.frame.as_str()).collect();
            lines.push(format!(
                "{} in {} were blacked out on this device as likely {} ({}). The black boxes are deliberate: do not ask for, or try to recover, what is under them.",
                plural(regions, "region", "regions"),
                plural(self.frames.len(), "frame", "frames"),
                kinds_phrase(self.frames.iter().flat_map(|f| f.kinds.iter())),
                names.join(", "),
            ));
        } else if self.frames_unscanned.is_none() && self.frames_scanned > 0 {
            lines.push(format!(
                "{} checked on this device for API keys, tokens and passwords; none found.",
                plural(self.frames_scanned, "frame was", "frames were"),
            ));
        }
        if let Some(reason) = &self.frames_unscanned {
            lines.push(format!(
                "Frames were not checked for secrets: {}.",
                reason.trim_end_matches('.')
            ));
        }
        if !self.frames_failed.is_empty() {
            lines.push(format!(
                "{} could not be checked for secrets and may show one: {}.",
                plural(self.frames_failed.len(), "frame", "frames"),
                self.frames_failed.join("; ").trim_end_matches('.'),
            ));
        }
        if self.transcript_redactions > 0 {
            lines.push(format!(
                "{} in the transcript {} replaced with [redacted: …] as likely {}.",
                plural(self.transcript_redactions, "secret", "secrets"),
                if self.transcript_redactions == 1 {
                    "was"
                } else {
                    "were"
                },
                kinds_phrase(self.transcript_kinds.iter()),
            ));
        }
        lines.push(
            "recording.mp4 is not redacted. Do not extract frames from it to see what a black box covers."
                .to_string(),
        );
        lines
    }
}
