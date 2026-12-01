//! The meeting as Markdown: the notes, then the transcript with each line as
//! `**Name** [mm:ss]: text`.

use crate::model::Meeting;

/// `mm:ss`, or `h:mm:ss` from an hour on.
pub fn timestamp(ms: u64) -> String {
    let s = ms / 1000;
    let (h, m, s) = (s / 3600, (s / 60) % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// The transcript alone.
pub fn transcript_markdown(meeting: &Meeting) -> String {
    let mut out = String::new();
    for u in &meeting.utterances {
        out.push_str(&format!(
            "**{}** [{}]: {}\n\n",
            meeting.label(&u.speaker),
            timestamp(u.start_ms),
            u.text.trim()
        ));
    }
    out.trim_end().to_string()
}

/// The notes (when written) and the transcript, under a title.
pub fn markdown(meeting: &Meeting, fallback_title: &str) -> String {
    let title = meeting
        .notes
        .as_ref()
        .and_then(|n| n.title.as_deref())
        .or(meeting.title.as_deref())
        .unwrap_or(fallback_title);
    let mut out = format!("# {}\n\n", title.trim());
    if let Some(notes) = &meeting.notes {
        out.push_str(notes.markdown.trim());
        out.push_str("\n\n");
    }
    out.push_str("## Transcript\n\n");
    out.push_str(&transcript_markdown(meeting));
    out.push('\n');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Notes, NotesState, Speaker, Utterance, VERSION};

    #[test]
    fn timestamps() {
        assert_eq!(timestamp(0), "00:00");
        assert_eq!(timestamp(76_400), "01:16");
        assert_eq!(timestamp(3_725_000), "1:02:05");
    }

    #[test]
    fn exports_notes_then_transcript() {
        let mut m = Meeting {
            version: VERSION,
            title: None,
            app: None,
            duration_ms: 20_000,
            speakers: vec![Speaker::new("you"), Speaker::new("p1")],
            utterances: vec![
                Utterance {
                    start_ms: 1_000,
                    end_ms: 2_000,
                    speaker: "you".into(),
                    text: "Hi.".into(),
                },
                Utterance {
                    start_ms: 12_000,
                    end_ms: 13_000,
                    speaker: "p1".into(),
                    text: "Hello.".into(),
                },
            ],
            echo_dropped: 0,
            voices_split: true,
            notes: None,
            notes_state: NotesState::None,
        };
        m.rename("p1", "Elena");
        assert_eq!(
            markdown(&m, "Meeting"),
            "# Meeting\n\n## Transcript\n\n**You** [00:01]: Hi.\n\n**Elena** [00:12]: Hello.\n"
        );
        m.notes = Some(Notes {
            markdown: "## Summary\nShort.".into(),
            title: Some("Kickoff".into()),
            decisions: vec![],
            action_items: vec![],
            sources: vec![],
            written_by: "Ollama".into(),
            written_at_ms: 0,
        });
        assert!(
            markdown(&m, "Meeting").starts_with("# Kickoff\n\n## Summary\nShort.\n\n## Transcript")
        );
    }
}
