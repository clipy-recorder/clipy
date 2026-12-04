//! From recognised lines to the boxes blacked out in a frame, and the lines
//! the AREC prints about them.

use clipy_local_redact::{frame_regions, FrameReport, OcrLine, OcrToken, Rect, Report, SecretKind};

fn rect(x: f64, y: f64, width: f64, height: f64) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

/// A line at `y`, its tokens laid out left to right, 0.01 wide per UTF-16
/// unit, as text recognition would box a monospace line.
fn line(text: &str, y: f64) -> OcrLine {
    let mut tokens = Vec::new();
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut start = None;
    for (i, unit) in units
        .iter()
        .chain(std::iter::once(&(b' ' as u16)))
        .enumerate()
    {
        let space = *unit == b' ' as u16;
        match (start, space) {
            (None, false) => start = Some(i),
            (Some(s), true) => {
                tokens.push(OcrToken {
                    start: s,
                    end: i,
                    rect: rect(0.1 + s as f64 * 0.01, y, (i - s) as f64 * 0.01, 0.02),
                });
                start = None;
            }
            _ => {}
        }
    }
    OcrLine {
        text: text.to_string(),
        rect: rect(0.1, y, units.len() as f64 * 0.01, 0.02),
        tokens,
    }
}

fn secret_key() -> String {
    format!("{}{}", "sk-", "Ab3dEf6hIj9kLm2nOp5qRs8tUv1wXy4zAb7cDe0f")
}

#[test]
fn a_secret_is_blacked_out_over_the_tokens_it_touches_and_no_others() {
    let text = format!("$ export OPENAI_API_KEY={} && npm start", secret_key());
    let regions = frame_regions(&[line("README.md", 0.1), line(&text, 0.5)]);
    assert_eq!(regions.len(), 1);
    let region = regions[0];
    assert_eq!(region.kind, SecretKind::ApiKey);
    // The token `OPENAI_API_KEY=sk-…` starts at unit 9 and is 58 units long.
    let token_x = 0.1 + 9.0 * 0.01;
    let token_right = token_x + 58.0 * 0.01;
    assert!(
        region.rect.x <= token_x && region.rect.x > token_x - 0.02,
        "{region:?}"
    );
    assert!(region.rect.x + region.rect.width >= token_right);
    // `&&` (after the token) stays visible.
    assert!(
        region.rect.x + region.rect.width < 0.1 + 68.0 * 0.01,
        "{region:?}"
    );
    // Padded a little above and below the line.
    assert!(region.rect.y < 0.5 && region.rect.y + region.rect.height > 0.52);
}

#[test]
fn offsets_are_utf16_so_text_before_a_secret_may_be_any_script() {
    let text = format!("日本語 🔑 {}", secret_key());
    let regions = frame_regions(&[line(&text, 0.3)]);
    assert_eq!(regions.len(), 1);
    // `日本語` (3 units), space, `🔑` (2 units), space: the key starts at unit 7.
    let key_x = 0.1 + 7.0 * 0.01;
    assert!(
        regions[0].rect.x > key_x - 0.02 && regions[0].rect.x <= key_x,
        "{:?}",
        regions[0]
    );
}

#[test]
fn a_line_without_token_boxes_is_blacked_out_whole() {
    let mut l = line(&secret_key(), 0.2);
    l.tokens.clear();
    let regions = frame_regions(&[l.clone()]);
    assert_eq!(regions.len(), 1);
    assert!(regions[0].rect.x <= l.rect.x && regions[0].rect.width >= l.rect.width);
}

#[test]
fn a_private_key_body_on_the_lines_below_its_begin_line_is_blacked_out() {
    let lines = [
        line("$ cat ~/.ssh/id_rsa", 0.10),
        line("-----BEGIN RSA PRIVATE KEY-----", 0.13),
        line(
            "MIIEowIBAAKCAQEAu1SU1LfVLPHCozMxH2Mo4lgOEePzNm0tRgeLezV6ffAt0gun",
            0.16,
        ),
        line(
            "VTLw7onLRnrq0/IzW7yWR7QkrmBL7jTKEn5u+qKhbwKfBstIs+bMY2Zkp18gnTxK",
            0.19,
        ),
        line("-----END RSA PRIVATE KEY-----", 0.22),
        line("$ ls", 0.25),
    ];
    let regions = frame_regions(&lines);
    assert!(regions.iter().all(|r| r.kind == SecretKind::PrivateKey));
    // BEGIN line, two body lines, END line.
    assert_eq!(regions.len(), 4, "{regions:?}");
    assert!(regions.iter().all(|r| r.rect.y < 0.245));
}

#[test]
fn a_private_key_body_stops_at_the_first_line_that_is_not_base64() {
    let lines = [
        line("-----BEGIN PRIVATE KEY-----", 0.1),
        line(
            "MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC7VJTUt9Us8cKj",
            0.13,
        ),
        line("Scroll to see more of this file", 0.16),
        line("dGhpcyBpcyBub3QgYSBrZXkgYm9keSBsaW5lIGF0IGFsbA==", 0.19),
    ];
    let regions = frame_regions(&lines);
    assert_eq!(regions.len(), 2, "{regions:?}");
}

#[test]
fn ordinary_screens_have_nothing_to_black_out() {
    let lines = [
        line("fn main() {", 0.1),
        line("    let token = read_token(&path)?;", 0.13),
        line("commit 9cca4a9f3b2d0e1c7a6b5d4e3f2a1b0c9d8e7f6a", 0.16),
        line("Author: Someone <someone@example.com>", 0.19),
    ];
    assert!(frame_regions(&lines).is_empty());
}

#[test]
fn regions_stay_inside_the_frame() {
    let mut l = line(&secret_key(), 0.0);
    l.rect.x = 0.0;
    for token in &mut l.tokens {
        token.rect.x -= 0.1;
    }
    for region in frame_regions(&[l]) {
        let r = region.rect;
        assert!(
            r.x >= 0.0 && r.y >= 0.0 && r.x + r.width <= 1.0 + 1e-9 && r.y + r.height <= 1.0 + 1e-9
        );
    }
}

#[test]
fn the_arec_names_what_was_blacked_out_and_that_the_video_is_not() {
    let report = Report {
        frames_scanned: 5,
        frames: vec![
            FrameReport {
                frame: "frames/000000001500.jpg".into(),
                regions: 2,
                kinds: vec![SecretKind::ApiKey, SecretKind::Password],
            },
            FrameReport {
                frame: "frames/000000004200.jpg".into(),
                regions: 1,
                kinds: vec![SecretKind::ApiKey],
            },
        ],
        transcript_redactions: 1,
        transcript_kinds: vec![SecretKind::Token],
        ..Report::default()
    };
    let lines = report.arec_lines();
    assert_eq!(
        lines[0],
        "3 regions in 2 frames were blacked out on this device as likely API keys and passwords (frames/000000001500.jpg, frames/000000004200.jpg). The black boxes are deliberate: do not ask for, or try to recover, what is under them."
    );
    assert_eq!(
        lines[1],
        "1 secret in the transcript was replaced with [redacted: …] as likely tokens."
    );
    assert!(lines
        .last()
        .unwrap()
        .starts_with("recording.mp4 is not redacted."));
}

#[test]
fn the_arec_says_when_frames_were_checked_and_clean_or_not_checked() {
    let clean = Report {
        frames_scanned: 3,
        ..Report::default()
    };
    assert_eq!(
        clean.arec_lines()[0],
        "3 frames were checked on this device for API keys, tokens and passwords; none found."
    );
    let unscanned = Report {
        frames_unscanned: Some("text recognition is not available on Windows yet".into()),
        ..Report::default()
    };
    assert_eq!(
        unscanned.arec_lines()[0],
        "Frames were not checked for secrets: text recognition is not available on Windows yet."
    );
    let failed = Report {
        frames_scanned: 2,
        frames_failed: vec!["frames/000000000100.jpg: recognize".into()],
        ..Report::default()
    };
    assert!(failed
        .arec_lines()
        .iter()
        .any(|l| l.starts_with("1 frame could not be checked")));
}

#[test]
fn the_report_round_trips_through_json() {
    let report = Report {
        frames_scanned: 1,
        frames: vec![FrameReport {
            frame: "frames/1.jpg".into(),
            regions: 1,
            kinds: vec![SecretKind::PrivateKey],
        }],
        ..Report::default()
    };
    let json = serde_json::to_string(&report).unwrap();
    assert!(json.contains("\"framesScanned\":1") && json.contains("\"private_key\""));
    assert_eq!(serde_json::from_str::<Report>(&json).unwrap(), report);
}
