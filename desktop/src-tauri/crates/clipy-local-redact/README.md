# clipy-local-redact

Finds API keys, tokens, private keys and passwords in text read from a local
take's screenshots and transcript, so the desktop app can black them out
before the AREC reaches an agent. Pure Rust: no I/O, no platform API, tested
anywhere.

[What Clipy Local blacks out](../../../../docs/secrets.md) explains the
feature for people recording.

## API

```rust
use clipy_local_redact::{find_secrets, redact_text, frame_regions, OcrLine, Report};

// Byte ranges and kinds, overlapping matches merged.
let found = find_secrets("export OPENAI_API_KEY=sk-…");

// Transcript text with `[redacted: API key]` in place of each match.
let (text, replaced) = redact_text(segment_text);

// Boxes (normalised, top-left origin) to black out in one frame, from the
// lines text recognition read in it, with a box per whitespace token.
let lines: Vec<OcrLine> = serde_json::from_value(native_result["lines"].clone())?;
let regions = frame_regions(&lines);

// What the take records in `redactions.json`, and the AREC's capture-gap lines.
let lines_for_arec = report.arec_lines();
```

The rules are fixed and built in (`src/patterns.rs`); there is no way to add a
pattern from configuration. A secret in a frame is covered over every
whitespace-separated token it touches, so the box errs on covering more.

## Test

```bash
cargo test --locked
```

`tests/shapes.rs` has one test per secret shape and the ordinary text (git
SHAs, UUIDs, placeholders, code) that must not match. `tests/frames.rs` covers
the boxes and the AREC lines. Keys in the tests are made up, and their prefixes
are joined at run time so the files do not look like they hold credentials.
