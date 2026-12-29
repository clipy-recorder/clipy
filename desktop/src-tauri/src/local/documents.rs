//! Generate for a recording saved on this computer: an SOP, how-to guide,
//! bug report, QA steps, PR description or code doc, written by Clipy from
//! the transcript, the key moments' captions and the clicked elements'
//! labels. Video, audio and screenshots are not sent; the document names the
//! screenshots by their path in this folder (`frames/<name>.jpg`).
//!
//! Each document is saved as `documents/<type>.md` beside the AREC, and the
//! AREC lists it, so an agent reading the recording finds it too. The AREC
//! says what generating sends before the first request goes out.

use anyhow::{anyhow, bail, Context, Result};
use pulldown_cmark::{Event, Parser, Tag, TagEnd};
use serde::Serialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use super::docx;

pub const DOCUMENTS_DIR: &str = "documents";

/// The kinds a local recording can generate, with the label the AREC uses.
/// Slack and email drafts are web-only: both are built around a watch link.
pub const DOC_TYPES: [(&str, &str); 6] = [
    ("sop", "SOP"),
    ("how_to_guide", "How-to guide"),
    ("bug_report", "Bug report"),
    ("qa_steps", "QA steps"),
    ("pr_description", "PR description"),
    ("code_doc", "Code doc"),
];

/// Largest document kept; a generated one is a few kilobytes.
const MAX_DOCUMENT_BYTES: usize = 512 * 1024;
/// What the server accepts per field (`lib/documents/localDocument.ts`).
const MAX_SEGMENT_CHARS: usize = 10_000;
const MAX_REASON_CHARS: usize = 1_000;
const MAX_MOMENTS: usize = 200;
const SOURCES: [&str; 7] = [
    "spoken",
    "narration",
    "fused",
    "flare",
    "draw",
    "click",
    "hover",
];

const SECTION_HEADING: &str = "## Generated documents";
const SECTION_STATEMENT: &str = "Generating a document sends this recording's transcript, key-moment captions and clicked-element labels to Clipy, which writes it through OpenRouter. Video, audio and screenshots are not sent for this. Each document is saved in this folder and names its screenshots by their path here.";

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalDocumentDto {
    doc_type: String,
    markdown: String,
    html: String,
    generated_at_ms: u64,
}

fn label(doc_type: &str) -> Option<&'static str> {
    DOC_TYPES
        .iter()
        .find(|(id, _)| *id == doc_type)
        .map(|(_, label)| *label)
}

fn document_path(dir: &Path, doc_type: &str) -> Result<PathBuf> {
    label(doc_type).ok_or_else(|| anyhow!("Unknown document type"))?;
    Ok(dir.join(DOCUMENTS_DIR).join(format!("{doc_type}.md")))
}

/// A frame the document may show: `frames/<name>.jpg` in this recording.
fn is_frame_url(url: &str) -> bool {
    let Some(name) = url
        .strip_prefix("frames/")
        .and_then(|n| n.strip_suffix(".jpg"))
    else {
        return false;
    };
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// A frame named as the generator writes it (`frames/<name>.jpg`) or as a
/// saved document does, from inside `documents/` (`../frames/<name>.jpg`).
pub fn frame_path(dir: &Path, url: &str) -> Option<PathBuf> {
    let url = url.strip_prefix("../").unwrap_or(url);
    is_frame_url(url)
        .then(|| dir.join(url))
        .filter(|path| path.is_file())
}

/// The document as HTML for the library: raw HTML in the markdown is shown
/// as text, links must be web links, and an image must be one of this
/// recording's frames. The page swaps each frame's relative `src` for the
/// file's asset URL.
pub fn render_html(markdown: &str, dir: &Path) -> String {
    let mut links: Vec<bool> = Vec::new();
    let mut skipping_image = false;
    let events = Parser::new(markdown).filter_map(|event| {
        if skipping_image {
            if matches!(event, Event::End(TagEnd::Image)) {
                skipping_image = false;
            }
            return None;
        }
        match event {
            Event::Html(text) | Event::InlineHtml(text) => Some(Event::Text(text)),
            Event::Start(Tag::Link { ref dest_url, .. }) => {
                let keep = docx::is_web_link(dest_url);
                links.push(keep);
                keep.then_some(event)
            }
            Event::End(TagEnd::Link) => links.pop().unwrap_or(false).then_some(event),
            Event::Start(Tag::Image { ref dest_url, .. }) => {
                if frame_path(dir, dest_url).is_some() {
                    Some(event)
                } else {
                    skipping_image = true;
                    None
                }
            }
            other => Some(other),
        }
    });
    let mut html = String::new();
    pulldown_cmark::html::push_html(&mut html, events);
    html
}

fn modified_ms(path: &Path) -> u64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis() as u64)
}

pub fn read_documents(dir: &Path) -> Vec<LocalDocumentDto> {
    DOC_TYPES
        .iter()
        .filter_map(|(doc_type, _)| {
            let path = document_path(dir, doc_type).ok()?;
            let markdown = std::fs::read_to_string(&path).ok()?;
            Some(LocalDocumentDto {
                doc_type: (*doc_type).to_string(),
                html: render_html(&markdown, dir),
                generated_at_ms: modified_ms(&path),
                markdown,
            })
        })
        .collect()
}

fn truncate(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

fn unit(value: &Value) -> Value {
    match value.as_f64() {
        Some(n) if n.is_finite() && (0.0..=1.0).contains(&n) => json!(n),
        _ => Value::Null,
    }
}

/// What the server reads (`localDocumentInput`): the transcript, the moments
/// with frames on disk, and clicked elements. Nothing else from the folder.
pub fn evidence(dir: &Path, doc_type: &str) -> Result<Value> {
    label(doc_type).ok_or_else(|| anyhow!("Unknown document type"))?;
    let metadata = super::viewer::read_json(&dir.join("metadata.json"));
    let duration = metadata["duration_ms"]
        .as_u64()
        .filter(|&d| d > 0)
        .context("This recording has no duration yet")?;
    let transcript = super::read_transcript(dir)?;
    let segments: Vec<Value> = transcript
        .segments
        .iter()
        .filter_map(|segment| {
            let start = segment["startMs"].as_u64()?;
            let end = segment["endMs"].as_u64()?.min(duration);
            let text = segment["text"].as_str()?.trim();
            (start <= end && !text.is_empty())
                .then(|| json!({"startMs": start, "endMs": end, "text": truncate(text, MAX_SEGMENT_CHARS)}))
        })
        .collect();
    let frames = super::viewer::read_json(&dir.join("frames.json"));
    let moments: Vec<Value> = frames
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|frame| {
            let url = frame["frame"].as_str()?;
            frame_path(dir, url)?;
            let timestamp = frame["timestampMs"].as_u64().filter(|&t| t < duration)?;
            let reason = frame["reason"].as_str()?.trim();
            if reason.is_empty() {
                return None;
            }
            let source = frame["source"].as_str().filter(|s| SOURCES.contains(s));
            Some(json!({
                "timestampMs": timestamp,
                "frame": url,
                "reason": truncate(reason, MAX_REASON_CHARS),
                "source": source,
                "x": unit(&frame["x"]),
                "y": unit(&frame["y"]),
            }))
        })
        .take(MAX_MOMENTS)
        .collect();
    if segments.is_empty() && moments.is_empty() {
        bail!("This recording has no transcript or key moments to write from");
    }
    // Presses and their labels go through the same sample moment selection
    // sends, with the capture geometry, so the server drops a click outside
    // the recorded picture exactly as it does for key moments.
    let sample = super::moment_input(&transcript, &super::read_interactions(dir)?, duration);
    let presses: Vec<Value> = sample["interactions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|event| event["kind"] == "down")
        .map(|event| {
            let mut press = serde_json::Map::new();
            for key in ["kind", "time_ms", "x", "y", "button"] {
                if let Some(value) = event.get(key) {
                    press.insert(key.into(), value.clone());
                }
            }
            Value::Object(press)
        })
        .collect();
    let title = super::read_agent_details(dir)
        .title
        .as_deref()
        .and_then(super::normalize_title)
        .map(|t| truncate(&t, 200));
    Ok(json!({
        "docType": doc_type,
        "title": title,
        "durationMs": duration,
        "transcript": segments,
        "moments": moments,
        "interactions": presses,
        "clickElements": sample["clickElements"],
        "capture": sample.get("capture").cloned().unwrap_or(Value::Null),
    }))
}

/// The AREC's "Generated documents" section, or `None` when nothing was
/// ever generated. Present from the moment the first request is about to be
/// sent, so the AREC never understates what left the computer.
pub fn arec_section(dir: &Path) -> Option<String> {
    if !dir.join(DOCUMENTS_DIR).is_dir() {
        return None;
    }
    let mut section = format!("{SECTION_HEADING}\n\n{SECTION_STATEMENT}\n\n");
    let mut listed = false;
    for (doc_type, label) in DOC_TYPES {
        let file = format!("{DOCUMENTS_DIR}/{doc_type}.md");
        if dir.join(&file).is_file() {
            section.push_str(&format!("- {label}: [{file}]({file})\n"));
            listed = true;
        }
    }
    if !listed {
        section.push_str("- No document has been saved yet.\n");
    }
    section.push('\n');
    Some(section)
}

/// Puts the current section under `heading` into an AREC: replaces the old one,
/// or adds it before "How to use this recording" (at the end if that heading
/// is gone).
pub fn with_section(doc: &str, heading: &str, section: Option<&str>) -> String {
    let mut out = String::with_capacity(doc.len() + 512);
    let mut skipping = false;
    let mut inserted = section.is_none();
    for line in doc.split_inclusive('\n') {
        let trimmed = line.trim_end();
        if trimmed == heading {
            skipping = true;
            continue;
        }
        if skipping && trimmed.starts_with("## ") {
            skipping = false;
        }
        if skipping {
            continue;
        }
        if !inserted && trimmed == "## How to use this recording" {
            out.push_str(section.unwrap_or_default());
            inserted = true;
        }
        out.push_str(line);
    }
    if !inserted {
        if !out.ends_with("\n\n") {
            out.push_str(if out.ends_with('\n') { "\n" } else { "\n\n" });
        }
        out.push_str(section.unwrap_or_default());
    }
    out
}

pub fn refresh_arec(dir: &Path) -> Result<()> {
    put_section(dir, SECTION_HEADING, arec_section(dir).as_deref())
}

/// The recording's AREC with this section under `heading`.
pub(super) fn put_section(dir: &Path, heading: &str, section: Option<&str>) -> Result<()> {
    let path = dir.join("recording.arec");
    let doc = match std::fs::read_to_string(&path) {
        Ok(doc) => doc,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error).context("read recording.arec"),
    };
    let updated = with_section(&doc, heading, section);
    if updated != doc {
        let temp = dir.join("recording.arec.tmp");
        std::fs::write(&temp, updated).context("update recording.arec")?;
        std::fs::rename(&temp, &path).context("update recording.arec")?;
    }
    Ok(())
}

/// The generator names frames from the recording folder; the saved file
/// lives one level down, so any Markdown viewer (or an exported ZIP) finds
/// the screenshots only through `../frames/`.
fn for_documents_folder(markdown: &str) -> String {
    markdown.replace("](frames/", "](../frames/")
}

fn save_markdown(dir: &Path, doc_type: &str, markdown: &str) -> Result<PathBuf> {
    let path = document_path(dir, doc_type)?;
    let temp = path.with_extension("md.tmp");
    std::fs::write(&temp, for_documents_folder(markdown)).context("save the document")?;
    std::fs::rename(&temp, &path).context("save the document")?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn take() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        std::fs::create_dir(path.join("frames")).unwrap();
        image::RgbImage::new(4, 4)
            .save(path.join("frames/000000002000.jpg"))
            .unwrap();
        std::fs::write(
            path.join("metadata.json"),
            r#"{"duration_ms": 20000, "recording_id": "x"}"#,
        )
        .unwrap();
        std::fs::write(
            path.join("transcript.json"),
            r#"{"through_ms":20000,"segments":[{"startMs":1000,"endMs":25000,"text":"Click Invite","words":[]},{"startMs":3000,"endMs":4000,"text":"  "}],"gaps":[]}"#,
        )
        .unwrap();
        std::fs::write(
            path.join("frames.json"),
            r#"[{"frame":"frames/000000002000.jpg","timestampMs":2000,"reason":"Clicks Invite","source":"click","x":0.4,"y":2.0},
                {"frame":"frames/missing.jpg","timestampMs":3000,"reason":"Gone","source":"click"},
                {"frame":"../secret.jpg","timestampMs":3000,"reason":"Escape","source":"click"},
                {"frame":"frames/000000002000.jpg","timestampMs":2500,"reason":"Overview","source":"overview"}]"#,
        )
        .unwrap();
        std::fs::write(
            path.join("recording.cursor.json"),
            r#"{"capture":{"x":0,"y":0,"width":1000,"height":800,"output_width":2000,"output_height":1600,"display_id":7},
                "events":[{"kind":"move","time_ms":1900,"x":10,"y":10},
                          {"kind":"down","time_ms":2000.5,"x":400,"y":160,"button":0},
                          {"kind":"up","time_ms":2100,"x":400,"y":160,"button":0},
                          {"kind":"key_down","time_ms":2200,"key_code":56}],
                "click_elements":[{"time_ms":2000.5,"role":"AXButton","label":"Invite","bounds":[1,2]}]}"#,
        )
        .unwrap();
        dir
    }

    #[test]
    fn evidence_sends_only_what_the_server_accepts() {
        let dir = take();
        let body = evidence(dir.path(), "sop").unwrap();
        assert_eq!(body["docType"], "sop");
        assert_eq!(body["durationMs"], 20000);
        // Clamped to the recording, extra keys and blank segments dropped.
        assert_eq!(
            body["transcript"],
            json!([{"startMs":1000,"endMs":20000,"text":"Click Invite"}])
        );
        let moments = body["moments"].as_array().unwrap();
        assert_eq!(moments.len(), 2);
        assert_eq!(
            moments[0],
            json!({"timestampMs":2000,"frame":"frames/000000002000.jpg","reason":"Clicks Invite","source":"click","x":0.4,"y":null})
        );
        // An unknown source is sent as none rather than refused.
        assert_eq!(moments[1]["source"], Value::Null);
        assert_eq!(
            body["clickElements"],
            json!([{"time_ms":2000.5,"role":"AXButton","label":"Invite"}])
        );
        // Only presses, with the geometry the server needs to drop a click
        // outside the recorded picture; no moves, keys or source metadata.
        assert_eq!(
            body["interactions"],
            json!([{"kind":"down","time_ms":2000.5,"x":400,"y":160,"button":0}])
        );
        assert_eq!(
            body["capture"],
            json!({"x":0,"y":0,"width":1000,"height":800,"output_width":2000,"output_height":1600})
        );
        assert!(evidence(dir.path(), "email").is_err());
    }

    #[test]
    fn html_keeps_frames_and_web_links_only() {
        let dir = take();
        let html = render_html(
            "# SOP\n\n![ok](frames/000000002000.jpg)\n\n![no](frames/missing.jpg) ![no](https://evil.example/a.png)\n\n[web](https://clipy.online) [bad](javascript:alert(1)) <img src=x onerror=alert(1)>\n",
            dir.path(),
        );
        assert!(html.contains("<img src=\"frames/000000002000.jpg\" alt=\"ok\""));
        assert!(!html.contains("missing.jpg"));
        assert!(!html.contains("evil.example"));
        assert!(html.contains("<a href=\"https://clipy.online\">web</a>"));
        assert!(!html.contains("javascript"));
        assert!(html.contains("bad"));
        assert!(html.contains("&lt;img src=x onerror=alert(1)&gt;"));
    }

    #[test]
    fn arec_section_is_written_before_and_after_a_document() {
        let dir = take();
        let arec = "# Local recording\n\n## Evidence boundaries\n\nStays here.\n\n## How to use this recording\n\n1. Read.\n";
        std::fs::write(dir.path().join("recording.arec"), arec).unwrap();
        refresh_arec(dir.path()).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("recording.arec")).unwrap(),
            arec
        );

        std::fs::create_dir(dir.path().join(DOCUMENTS_DIR)).unwrap();
        refresh_arec(dir.path()).unwrap();
        let pending = std::fs::read_to_string(dir.path().join("recording.arec")).unwrap();
        assert!(pending
            .contains("Stays here.\n\n## Generated documents\n\nGenerating a document sends"));
        assert!(
            pending.contains("- No document has been saved yet.\n\n## How to use this recording")
        );

        save_markdown(dir.path(), "sop", "# SOP\n").unwrap();
        save_markdown(dir.path(), "qa_steps", "# QA\n").unwrap();
        refresh_arec(dir.path()).unwrap();
        let listed = std::fs::read_to_string(dir.path().join("recording.arec")).unwrap();
        assert_eq!(listed.matches(SECTION_HEADING).count(), 1);
        assert!(listed.contains("- SOP: [documents/sop.md](documents/sop.md)\n- QA steps: [documents/qa_steps.md](documents/qa_steps.md)\n\n## How to use"));
        assert!(!listed.contains("No document has been saved yet"));

        let docs = read_documents(dir.path());
        assert_eq!(
            docs.iter().map(|d| d.doc_type.as_str()).collect::<Vec<_>>(),
            ["sop", "qa_steps"]
        );

        // Saved one level down, a screenshot still resolves from the file itself.
        save_markdown(
            dir.path(),
            "sop",
            "1. Click.\n\n![Invite](frames/000000002000.jpg)\n",
        )
        .unwrap();
        let saved = std::fs::read_to_string(dir.path().join("documents/sop.md")).unwrap();
        assert!(saved.contains("![Invite](../frames/000000002000.jpg)"));
        assert!(dir
            .path()
            .join("documents/../frames/000000002000.jpg")
            .is_file());
        let docs = read_documents(dir.path());
        assert!(docs[0]
            .html
            .contains("<img src=\"../frames/000000002000.jpg\""));
        assert!(frame_path(dir.path(), "../frames/000000002000.jpg").is_some());
        assert!(frame_path(dir.path(), "../../frames/000000002000.jpg").is_none());
    }

    #[test]
    fn section_goes_at_the_end_when_the_arec_has_no_usage_heading() {
        let out = with_section("# A\n\nText", SECTION_HEADING, Some("## Generated documents\n\nX\n\n"));
        assert_eq!(out, "# A\n\nText\n\n## Generated documents\n\nX\n\n");
        assert_eq!(with_section(&out, SECTION_HEADING, None), "# A\n\nText\n\n");
    }
}
