//! What a live guide (`act/guide.rs`) needs from a recording on this computer,
//! and the note in the recording that says where its words went.

use super::*;

/// Present once a guide was started from the recording: where its words went,
/// one sentence each.
const FILE: &str = "live-guides.json";
const HEADING: &str = "## Live guides";
/// A how-to guide or an SOP is a list of steps already.
const DOCUMENTS: [&str; 2] = ["how_to_guide", "sop"];

pub(crate) struct Words {
    pub title: Option<String>,
    /// The how-to document made from it, in Markdown.
    pub document: Option<String>,
    /// What is said and pressed, with its time, in order.
    pub lines: Vec<(u64, String)>,
}

pub(crate) fn read<R: Runtime>(app: &AppHandle<R>, id: &str) -> Result<Words> {
    read_in(&directory(app, id)?)
}

fn read_in(dir: &Path) -> Result<Words> {
    if !dir.is_dir() {
        bail!("That recording is no longer on this {DEVICE}");
    }
    let document = DOCUMENTS
        .iter()
        .find_map(|name| std::fs::read_to_string(dir.join(documents::DOCUMENTS_DIR).join(format!("{name}.md"))).ok());
    let mut lines: Vec<(u64, String)> = read_transcript(dir)?
        .segments
        .iter()
        .filter_map(|segment| Some((segment["startMs"].as_u64()?, segment["text"].as_str()?.trim().to_string())))
        .collect();
    let interactions = read_interactions(dir).unwrap_or_default();
    lines.extend(
        interactions["click_elements"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|element| {
                let label = element["label"].as_str().map(str::trim).filter(|label| !label.is_empty())?;
                Some((element["time_ms"].as_f64()? as u64, format!("(clicks \"{label}\")")))
            }),
    );
    lines.retain(|(_, text)| !text.is_empty());
    lines.sort_by_key(|(at, _)| *at);
    Ok(Words {
        title: normalized_title(dir),
        document,
        lines,
    })
}

/// Writes down where the words go, before they do.
pub(crate) fn note_sent<R: Runtime>(app: &AppHandle<R>, id: &str, went: &str) -> Result<()> {
    note_sent_in(&directory(app, id)?, went)
}

fn note_sent_in(dir: &Path, went: &str) -> Result<()> {
    let mut sent = sent(dir);
    if !sent.iter().any(|s| s == went) {
        sent.push(went.to_string());
        write_json(&dir.join(FILE), &sent)?;
    }
    documents::put_section(dir, HEADING, arec_section(dir).as_deref())
}

fn sent(dir: &Path) -> Vec<String> {
    std::fs::read(dir.join(FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// The AREC's section about it. None: no guide was started from it.
pub(super) fn arec_section(dir: &Path) -> Option<String> {
    let sent = sent(dir);
    if sent.is_empty() {
        return None;
    }
    let sent: String = sent.iter().map(|went| format!("- {went}\n")).collect();
    Some(format!(
        "{HEADING}\n\nAfter it was made, a live guide was started from this recording: it shows the steps on screen, one at a time. To make them, the title, the transcript, the labels of clicked elements and the how-to document of this recording were used. Video, audio and screenshots were not sent for this.\n\n{sent}\n"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_is_said_and_pressed_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, value: Value| write_json(&dir.path().join(name), &value).unwrap();
        assert!(read_in(dir.path()).unwrap().lines.is_empty());
        write(
            "transcript.json",
            json!({"through_ms": 9000, "gaps": [], "segments": [
                {"startMs": 5000, "endMs": 6000, "text": " and save it "},
                {"startMs": 100, "endMs": 900, "text": "Open the file menu"},
                {"startMs": 7000, "endMs": 7100, "text": " "},
            ]}),
        );
        write(
            "recording.cursor.json",
            json!({"events": [], "click_elements": [
                {"time_ms": 950.4, "role": "AXMenuItem", "label": "File"},
                {"time_ms": 2000, "role": "AXButton", "label": ""},
            ]}),
        );
        let words = read_in(dir.path()).unwrap();
        assert_eq!(
            words.lines,
            [
                (100, "Open the file menu".to_string()),
                (950, "(clicks \"File\")".to_string()),
                (5000, "and save it".to_string()),
            ]
        );
        assert!(words.document.is_none() && words.title.is_none());

        std::fs::create_dir(dir.path().join("documents")).unwrap();
        std::fs::write(dir.path().join("documents/sop.md"), "1. Open it").unwrap();
        assert_eq!(read_in(dir.path()).unwrap().document.as_deref(), Some("1. Open it"));
        assert!(read_in(&dir.path().join("gone")).is_err());
    }

    #[test]
    fn the_recording_says_where_its_words_went() {
        let dir = tempfile::tempdir().unwrap();
        let arec = dir.path().join("recording.arec");
        std::fs::write(&arec, "# Take\n\n## Evidence boundaries\n\nHere.\n\n## How to use this recording\n\n1. Read.\n").unwrap();
        assert_eq!(arec_section(dir.path()), None);
        note_sent_in(dir.path(), "It went to Somewhere.").unwrap();
        note_sent_in(dir.path(), "It went to Somewhere.").unwrap();
        note_sent_in(dir.path(), "It went elsewhere.").unwrap();
        let doc = std::fs::read_to_string(&arec).unwrap();
        assert_eq!(doc.matches(HEADING).count(), 1);
        assert_eq!(doc.matches("- It went to Somewhere.").count(), 1);
        assert!(doc.contains("- It went elsewhere.\n\n## How to use this recording\n\n1. Read.\n"));
        assert!(doc.contains("screenshots were not sent for this"));
    }
}
