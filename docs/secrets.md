# Secrets in a take: what Clipy Local blacks out

A developer showing an agent a bug often has a secret on screen: an `.env`
open in the editor, `export OPENAI_API_KEY=…` in a terminal, a connection
string in a log, a bearer token in the browser's network tab. The AREC tells
the agent to open the screenshots under `frames/`, and Claude Code, Codex and
Cursor send those images to their model provider. Clipy already drops typed
keys from the interaction sidecar; this covers the same secrets when they are
pixels in a screenshot or words in the transcript.

It is **on by default**. Turn it off in Settings → **Black out secrets in
frames**.

## What happens to a take

After the screenshots are extracted and before the AREC is final:

1. **Screenshots (macOS).** Clipy reads the text in each screenshot with
   Apple's Vision framework on your Mac (accurate recognition, no language
   correction, so a key is not "corrected" into words). Each line is checked
   against the fixed list of secret shapes below. Where a line holds one, every
   word of that line the secret touches is covered with a solid black box, in
   the JPEG itself. The file is replaced, so no unredacted copy of the
   screenshot is left beside it.
2. **Transcript (macOS and Windows).** The same rules run on the transcript.
   A match is replaced with `[redacted: API key]`, `[redacted: token]` and so
   on, in `transcript.json` and in the AREC. Moment captions that quote the
   transcript get the same treatment.
3. **The AREC says so**, under *Capture gaps*, for example:

   > 3 regions in 2 frames were blacked out on this device as likely API keys
   > and passwords (frames/000000001500.jpg, frames/000000004200.jpg). The
   > black boxes are deliberate: do not ask for, or try to recover, what is
   > under them.

   so the agent knows the gap is on purpose and does not ask for the original.
   When nothing was found it says the frames were checked; when they could not
   be checked it says that instead.
4. `redactions.json` in the take's folder records which frames had boxes, how
   many, and of what kind. It never holds the secret itself.

Nothing new leaves your computer: no model call, no download.

## What counts as a secret

The list is built in and fixed. There are no user-supplied patterns, so no
regular expression from a config file can make processing slow, and Rust's
`regex` crate matches in linear time anyway.

| Shape | Example (made up) |
|---|---|
| OpenAI keys | `sk-…`, `sk-proj-…` |
| Anthropic keys | `sk-ant-…` |
| GitHub tokens | `ghp_…`, `gho_…`, `ghs_…`, `github_pat_…` |
| Slack tokens | `xoxb-…`, `xoxp-…`, `xoxa-…` |
| AWS access key ids | `AKIA…`, `ASIA…` (20 characters) |
| Google API keys | `AIza…` |
| Stripe live keys | `sk_live_…`, `rk_live_…` |
| JWTs | three base64url parts whose first decodes to a JSON header |
| Bearer tokens | `Authorization: Bearer …` |
| PEM private keys | `-----BEGIN … PRIVATE KEY-----` and the base64 lines under it |
| A password in a URL | `postgres://app:hunter2@db:5432/app` (only the password) |
| Named secrets | `NAME=value`, `name: value`, `"name": "value"` where the name contains key, token, secret or password, and the value is long and random-looking (8+ characters with two kinds of character for a password) |

Left alone on purpose, so ordinary code and output stay readable: git SHAs,
UUIDs, hex colours, placeholders (`${DB_PASSWORD}`, `<your-api-key>`,
`{{ token }}`, `****`), code (`process.env.API_KEY`, `getToken()`,
`GITHUB_TOKEN`), paths (`KEY_PATH=/etc/ssl/…`, `PWD=/Users/…`), URLs held by a
`token_url`, and hyphenated words such as `sk-loading-spinner`.

The rules lean towards covering too much: a false positive hides a few
characters, a miss sends a live key to a third party. Each shape has a test in
`desktop/src-tauri/crates/clipy-local-redact/tests/shapes.rs`, alongside the
ordinary text that must not match.

## What is not covered

- **`recording.mp4` is not redacted.** Redacting video is a much bigger job.
  The AREC says so, and asks the agent not to extract frames from the video to
  see what a box covers. If a take shows a live key, rotate the key.
- **Screenshots on Windows are not checked yet.** Windows has
  `Windows.Media.Ocr`; using it is a follow-up. Until then the AREC says the
  frames were not checked. The transcript is redacted on Windows too.
- **A frame Vision cannot read** (a timeout, an unreadable file) is kept and
  named in the AREC as not checked.
- **Click labels** in `recording.cursor.json` are not run through the rules.
  They already never include a field's value (`AXValue`), only its title or
  description.
- **Text Vision misreads** cannot be matched. Very small, blurred or stylised
  text may be missed.

## Design choices

These answer the open questions on
[#955](https://github.com/clipy-recorder/clipy/issues/955):

1. **On by default**, with a switch in Settings, because the harm is
   one-sided.
2. **The MP4** is not redacted in this first version, and the AREC says so
   plainly.
3. **Originals** are not kept: the screenshot is replaced in place. The
   unredacted pixels exist only in the video, which stays on your computer.
4. **Click labels** are left to the existing `AXValue` rule.
5. **macOS first**; Windows screenshots are a follow-up.
